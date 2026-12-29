//! Resolve product resources to the selected BSP's NuttX settings and VFS paths.
//! NuttX owns pin encoding, controller initialization and endpoint registration.
use crate::{read, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Board {
    resources: BTreeMap<String, Binding>,
    // Pin settings and reservations use this BSP's native numbering.
    // No port arithmetic, mux encoding or chip pin catalogue belongs here.
    #[serde(default)]
    pin_namespace: String,
    #[serde(default)]
    kconfig: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Binding {
    kind: String,
    device: String,
    #[serde(default)]
    kconfig: BTreeMap<String, String>,
    #[serde(default)]
    pin_settings: BTreeSet<String>,
    #[serde(default)]
    reserved_pins: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fixed_pin: Option<u64>,
    // Presence admits PWM pad readback. The map contains any native settings
    // needed specifically when a GPIO interrupt observes this output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    readback: Option<BTreeMap<String, String>>,
    #[serde(default)]
    values: BTreeMap<String, String>,
    #[serde(default)]
    properties: BTreeMap<String, Value>,
    #[serde(default)]
    chip_selects: Option<Vec<u64>>,
}

fn read_board(path: &Path) -> Result<Board> {
    toml::from_str(&read(path)?).map_err(|error| format!("{}: {error}", path.display()))
}

pub(crate) fn describe(path: &Path) -> Result<Value> {
    serde_json::to_value(read_board(path)?).map_err(|error| error.to_string())
}

pub(crate) fn resolve(data: &mut Value, path: &Path) -> Result<()> {
    let board = read_board(path)?;
    if board.pin_namespace.is_empty()
        && board
            .resources
            .values()
            .any(|b| !b.pin_settings.is_empty() || !b.reserved_pins.is_empty() || b.fixed_pin.is_some())
    {
        return Err(format!(
            "{}: pin settings require an explicit native pin-namespace",
            path.display()
        ));
    }
    let mut settings = board.kconfig;
    let mut selections = BTreeMap::new();
    let mut pin_owners = BTreeMap::new();
    let devices = data.get("devices").cloned().unwrap_or(json!({}));
    let resources = data["resources"]
        .as_object_mut()
        .ok_or("resources must be a table")?;
    let readbacks = readback_claims(resources, &board.resources, &mut settings)?;
    for (id, raw) in resources {
        let record = raw.as_object_mut().ok_or("resource must be a table")?;
        let selected = record.remove("binding").ok_or_else(|| {
            format!("resources.{id}: select a BSP binding instead of a raw device path")
        })?;
        let name = selected
            .as_str()
            .ok_or("resource binding must be a string")?;
        let binding = board.resources.get(name).ok_or_else(|| {
            format!(
                "resources.{id}: unsupported BSP resource {name} in {}",
                path.display()
            )
        })?;
        if let Some(selects) = &binding.chip_selects {
            for (device_id, device) in devices.as_object().ok_or("devices must be a table")? {
                if device["bus"] == *id
                    && !device["chip-select"]
                        .as_u64()
                        .is_some_and(|cs| selects.contains(&cs))
                {
                    return Err(format!("devices.{device_id}: BSP resource {name} only supports chip-selects {selects:?}"));
                }
            }
        }
        if record.contains_key("device") || record.contains_key("kind") {
            return Err(format!(
                "resources.{id}: binding owns kind and device; remove the duplicate fields"
            ));
        }
        if ["pins", "pinctrl", "gpio"]
            .iter()
            .any(|field| record.contains_key(*field))
        {
            return Err(format!("resources.{id}: replace pins/pinctrl/gpio with the binding's native kconfig pin settings"));
        }
        let pins = record.remove("kconfig").unwrap_or(json!({}));
        let pins = pins.as_object().ok_or("resource kconfig must be a table")?;
        if pins.keys().cloned().collect::<BTreeSet<_>>() != binding.pin_settings {
            return Err(format!(
                "resources.{id}.kconfig: expected exactly the native pin settings {:?}",
                binding.pin_settings
            ));
        }
        for pin in &binding.reserved_pins {
            claim_pin(
                &mut pin_owners,
                *pin,
                &format!("{name} BSP reservation"),
                id,
                &board.pin_namespace,
            )?;
        }
        let readback = readbacks.get(id);
        if let Some(pin) = binding.fixed_pin {
            let owner = format!("{name} fixed pin");
            let owner = readback.filter(|(shared, _)| *shared == pin)
                .map_or(owner.as_str(), |(_, owner)| owner.as_str());
            claim_pin(&mut pin_owners, pin, owner, id, &board.pin_namespace)?;
        }
        for (symbol, value) in pins {
            let pin = value.as_u64().ok_or_else(|| {
                format!("resources.{id}.kconfig.{symbol}: expected an unsigned native pin number")
            })?;
            let owner = readback.filter(|(shared, _)| *shared == pin)
                .map_or(symbol.as_str(), |(_, owner)| owner.as_str());
            claim_pin(&mut pin_owners, pin, owner, id, &board.pin_namespace)?;
            insert(&mut settings, symbol, &pin.to_string(), id)?;
        }
        for (field, symbol) in &binding.values {
            let value = record
                .get(field)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("resources.{id}.{field}: expected an unsigned integer"))?;
            insert(&mut settings, symbol, &value.to_string(), id)?;
        }
        for (symbol, value) in &binding.kconfig {
            insert(&mut settings, symbol, value, id)?;
        }
        for (field, value) in &binding.properties {
            if record
                .get(field)
                .is_some_and(|requested| requested != value)
            {
                return Err(format!(
                    "resources.{id}.{field}: BSP binding requires {value}"
                ));
            }
            record.insert(field.clone(), value.clone());
        }
        record.insert("kind".into(), json!(binding.kind));
        record.insert("device".into(), json!(binding.device));
        selections.insert(
            id.clone(),
            json!({"binding": name, "device": binding.device, "kconfig": pins}),
        );
    }
    for (key, value) in data["kconfig"]["values"].as_object().into_iter().flatten() {
        check(&settings, key, &crate::profile::kconfig_literal(value).ok_or("invalid Kconfig literal")?)?;
    }
    data["resolved-nuttx-resources"] = json!({"selections": selections, "kconfig": settings, "pin-namespace": board.pin_namespace});
    Ok(())
}

// A GPIO interrupt may observe one PWM output on the same pad. All other
// pin claims, including board reservations, retain the normal conflict checks.
fn readback_claims(
    resources: &serde_json::Map<String, Value>,
    bindings: &BTreeMap<String, Binding>,
    settings: &mut BTreeMap<String, String>,
) -> Result<BTreeMap<String, (u64, String)>> {
    let binding = |id: &str, value: &Value| {
        value["binding"].as_str().and_then(|name| bindings.get(name))
            .ok_or_else(|| format!("resources.{id}: select a supported BSP binding"))
    };
    let mut claims = BTreeMap::new();
    for (id, resource) in resources {
        let Some(output) = resource.get("readback-of") else { continue };
        let output_id = output.as_str().ok_or("readback-of must name a PWM resource")?;
        let output = resources.get(output_id)
            .ok_or_else(|| format!("resources.{id}.readback-of: missing resource {output_id}"))?;
        let input_binding = binding(id, resource)?;
        let output_binding = binding(output_id, output)?;
        if input_binding.kind != "gpio-interrupt" || output_binding.kind != "pwm" {
            return Err(format!("resources.{id}.readback-of requires a GPIO interrupt and a PWM output"));
        }
        let native = output_binding.readback.as_ref()
            .ok_or_else(|| format!("resources.{id}.readback-of: PWM resource {output_id} does not support pad readback"))?;
        let pin = signal_pin(id, resource, input_binding)?;
        if signal_pin(output_id, output, output_binding)? != pin {
            return Err(format!("resources.{id}.readback-of: GPIO and PWM must use the same native pin"));
        }
        let owner = format!("{output_id} pad readback");
        if claims.insert(output_id.to_owned(), (pin, owner.clone())).is_some() {
            return Err(format!("resources.{id}.readback-of: PWM resource {output_id} already has an input"));
        }
        claims.insert(id.clone(), (pin, owner));
        for (key, value) in native {
            insert(settings, key, value, id)?;
        }
    }
    Ok(claims)
}

fn signal_pin(id: &str, resource: &Value, binding: &Binding) -> Result<u64> {
    match (binding.fixed_pin, binding.pin_settings.len()) {
        (Some(pin), 0) => Ok(pin),
        (None, 1) => resource["kconfig"][binding.pin_settings.iter().next().unwrap()].as_u64()
            .ok_or_else(|| format!("resources.{id}: a native signal pin is required")),
        _ => Err(format!("resources.{id}: pad readback requires exactly one native signal pin")),
    }
}

fn claim_pin(
    owners: &mut BTreeMap<u64, String>,
    pin: u64,
    owner: &str,
    id: &str,
    namespace: &str,
) -> Result<()> {
    if let Some(previous) = owners.insert(pin, owner.into()) {
        if previous != owner {
            return Err(format!(
                "resources.{id}: {namespace} pin {pin} is assigned to both {previous} and {owner}"
            ));
        }
    }
    Ok(())
}

fn insert(settings: &mut BTreeMap<String, String>, key: &str, value: &str, id: &str) -> Result<()> {
    if let Some(previous) = settings.insert(key.into(), value.into()) {
        if previous != value {
            return Err(format!(
                "resources.{id}: conflicting BSP setting {key}: {previous} versus {value}"
            ));
        }
    }
    Ok(())
}

fn assignment(line: &str) -> Option<(&str, &str)> {
    if let Some(symbol) = line
        .strip_prefix("# CONFIG_")
        .and_then(|s| s.strip_suffix(" is not set"))
    {
        Some((symbol, "n"))
    } else {
        line.strip_prefix("CONFIG_").unwrap_or(line).split_once('=')
    }
}

fn check(settings: &BTreeMap<String, String>, key: &str, value: &str) -> Result<()> {
    if let Some(required) = settings.get(key) {
        if required != value {
            return Err(format!("Kconfig {key}={value} conflicts with BSP resource requirement {key}={required}; change the resource selection"));
        }
    }
    Ok(())
}

/// Qualification overrides may add diagnostics, but cannot contradict resource wiring.
pub fn validate_overrides(data: &Value, enable: &[String], disable: &[String]) -> Result<()> {
    let Some(settings) = data.pointer("/resolved-nuttx-resources/kconfig") else {
        return Ok(());
    };
    let settings = serde_json::from_value(settings.clone())
        .map_err(|e| format!("invalid BSP settings: {e}"))?;
    for (symbols, value) in [(enable, "y"), (disable, "n")] {
        for symbol in symbols {
            check(&settings, symbol, value)?;
        }
    }
    Ok(())
}

/// Check the effective configuration after olddefconfig, including disabled dependencies.
pub fn validate_config(data: &Value, config: &str) -> Result<()> {
    let Some(settings) = data
        .pointer("/resolved-nuttx-resources/kconfig")
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let actual: BTreeMap<_, _> = config.lines().filter_map(assignment).collect();
    for (key, expected) in settings {
        let expected = expected.as_str().ok_or("invalid BSP setting")?;
        if actual.get(key.as_str()).copied().unwrap_or("n") != expected {
            return Err(format!(
                "unresolved BSP resource requirement: CONFIG_{key}={expected}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::{manifest, Profile},
        TempDir,
    };
    use std::fs;

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }
    fn raw() -> Value {
        manifest(&root().join("tests/profiles/esp32s3-devkit-imu.toml"))
            .unwrap()
    }
    fn resolve_devkit(value: &mut Value) -> Result<()> {
        resolve(
            value,
            &root().join("platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml"),
        )
    }

    #[test]
    fn pwm_and_gpio_readback_are_independent_resources_with_an_explicit_shared_pad() {
        let profile = manifest(&root().join("tests/profiles/esp32s3-peripherals.toml")).unwrap();
        let mut paired = profile.clone();
        resolve_devkit(&mut paired).unwrap();
        let settings = &paired["resolved-nuttx-resources"]["kconfig"];
        assert_eq!(settings["ESP32S3_DEVKIT_GPIO_IRQ_PIN"], "14");
        assert_eq!(settings["ESPRESSIF_LEDC_CHANNEL0_PIN"], "14");
        assert_eq!(settings["ESPRESSIF_LEDC_GPIO_READBACK"], "y");

        let mut independent = profile.clone();
        independent["resources"].as_object_mut().unwrap().remove("gpio");
        resolve_devkit(&mut independent).unwrap();
        assert!(independent["resolved-nuttx-resources"]["kconfig"]
            .get("ESPRESSIF_LEDC_GPIO_READBACK").is_none());

        let mut separate = profile.clone();
        separate["resources"]["gpio"].as_object_mut().unwrap().remove("readback-of");
        separate["resources"]["gpio"]["kconfig"]["ESP32S3_DEVKIT_GPIO_IRQ_PIN"] = json!(13);
        resolve_devkit(&mut separate).unwrap();
        assert!(separate["resolved-nuttx-resources"]["kconfig"]
            .get("ESPRESSIF_LEDC_GPIO_READBACK").is_none());

        let tmp = TempDir::new(&std::env::temp_dir()).unwrap();
        let overlay = tmp.0.join("pins.toml");
        fs::write(&overlay, "[resources.pwm]\nkconfig={ESPRESSIF_LEDC_CHANNEL0_PIN=13}\n[resources.gpio]\nkconfig={ESP32S3_DEVKIT_GPIO_IRQ_PIN=13}\n").unwrap();
        let variant = Profile::resolve_with_overlays(&root(), "wroom-pulse", &[overlay]).unwrap();
        let settings = &variant.data["resolved-nuttx-resources"]["kconfig"];
        assert_eq!(settings["ESPRESSIF_LEDC_CHANNEL0_PIN"], "13");
        assert_eq!(settings["ESP32S3_DEVKIT_GPIO_IRQ_PIN"], "13");
        assert_eq!(settings["ESPRESSIF_LEDC_GPIO_READBACK"], "y");

        let mut unspecified = profile.clone();
        unspecified["resources"]["gpio"].as_object_mut().unwrap().remove("readback-of");
        assert!(resolve_devkit(&mut unspecified).unwrap_err().contains("assigned to both"));

        let mut different_pin = profile.clone();
        different_pin["resources"]["pwm"]["kconfig"]["ESPRESSIF_LEDC_CHANNEL0_PIN"] = json!(13);
        assert!(resolve_devkit(&mut different_pin).unwrap_err().contains("same native pin"));

        let mut conflict = profile.clone();
        conflict["resources"]["sensor_bus"] = json!({
            "binding":"i2c0", "frequency":400000,
            "kconfig":{"ESP32S3_I2C0_SDAPIN":14, "ESP32S3_I2C0_SCLPIN":11}
        });
        assert!(resolve_devkit(&mut conflict).unwrap_err().contains("assigned to both"));

        let mut unsupported = read_board(&root().join("platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml")).unwrap();
        unsupported.resources.get_mut("pwm0").unwrap().readback = None;
        assert!(readback_claims(profile["resources"].as_object().unwrap(),
            &unsupported.resources, &mut BTreeMap::new()).unwrap_err().contains("does not support pad readback"));
    }

    #[test]
    fn fixed_gpio_input_uses_the_pwm_pad_selected_by_the_profile() {
        let path = root().join("platform/nuttx/rp2350/pico2w/resources/raspberrypi-pico-2.toml");
        let profile = manifest(&root().join("tests/profiles/pico2w-peripherals.toml")).unwrap();
        let mut paired = profile.clone();
        resolve(&mut paired, &path).unwrap();
        assert_eq!(paired["resources"]["gpio"]["device"], "/dev/gpio14");
        assert_eq!(paired["resolved-nuttx-resources"]["kconfig"]["RP23XX_PWM7A_GPIO"], "14");

        let mut incompatible = profile;
        incompatible["resources"]["pwm"]["kconfig"]["RP23XX_PWM7A_GPIO"] = json!(30);
        assert!(resolve(&mut incompatible, &path).unwrap_err().contains("same native pin"));
    }

    #[test]
    fn overlay_updates_native_pins_path_and_bringup_without_stale_settings() {
        let tmp = TempDir::new(&std::env::temp_dir()).unwrap();
        let overlay = tmp.0.join("bus.toml");
        let base = Profile::resolve(&root(), "esp32s3-devkit-imu-qualification").unwrap();
        // No catalogue entry for the complete SDA/SCL combination is needed.
        fs::write(&overlay, "[resources.sensor_bus]\nkconfig = { ESP32S3_I2C0_SDAPIN = 8, ESP32S3_I2C0_SCLPIN = 11 }\n").unwrap();
        let changed = Profile::resolve_with_overlays(
            &root(),
            "esp32s3-devkit-imu-qualification",
            std::slice::from_ref(&overlay),
        )
        .unwrap();
        assert_eq!(base.composition().unwrap(), changed.composition().unwrap());
        assert_eq!(
            changed.data["resolved-nuttx-resources"]["kconfig"]["ESP32S3_I2C0_SCLPIN"],
            "11"
        );
        assert_ne!(
            base.json().unwrap()["resolved-composition"]["semantic-digest"],
            changed.json().unwrap()["resolved-composition"]["semantic-digest"]
        );
        fs::write(&overlay, "remove-resources = [\"imu_irq\"]\n[resources.sensor_bus]\nbinding = \"i2c1\"\nkconfig = { ESP32S3_I2C1_SDAPIN = 38, ESP32S3_I2C1_SCLPIN = 39 }\nfrequency = 400000\n[devices.imu.wake]\nkind = \"periodic\"\n").unwrap();
        let p =
            Profile::resolve_with_overlays(&root(), "esp32s3-devkit-imu-qualification", &[overlay])
                .unwrap();
        assert_eq!(
            p.composition().unwrap().unwrap().imu().unwrap().path,
            "/dev/i2c1"
        );
        let report = p.json().unwrap();
        let hardware = &report["hardware"];
        assert!(hardware["controllers"].get("/dev/i2c0").is_none());
        assert_eq!(hardware["signals"], json!({}));
        let bus = &hardware["controllers"]["/dev/i2c1"];
        assert_eq!(bus["resources"]["sensor_bus"]["binding"], "i2c1");
        assert_eq!(bus["resources"]["sensor_bus"]["kconfig"]["ESP32S3_I2C1_SDAPIN"], 38);
        assert_eq!(bus["devices"]["imu"]["aliases"], json!(["imu"]));
        let config = &p.data["resolved-nuttx-resources"]["kconfig"];
        assert_eq!(config["ESP32S3_I2C1"], "y");
        assert_eq!(config["ESP32S3_I2C1_SDAPIN"], "38");
        assert_eq!(config["ESP32S3_I2C1_SCLPIN"], "39");
        assert!(config.get("ESP32S3_I2C0").is_none());
        assert!(config.get("DEV_GPIO").is_none());
        assert!(p.data["kconfig"]["values"].get("ESP32S3_I2C1_SDAPIN").is_none());
        assert!(p
            .source_paths()
            .any(|p| p.ends_with("resources/esp32s3-devkit.toml")));
    }

    #[test]
    fn rejects_incomplete_foreign_or_conflicting_native_settings() {
        for (pointer, value, message) in [
            (
                "/resources/sensor_bus/binding",
                json!("missing"),
                "unsupported BSP resource",
            ),
            (
                "/resources/sensor_bus/device",
                json!("/dev/i2c1"),
                "binding owns kind and device",
            ),
            (
                "/resources/sensor_bus/pins",
                json!({"sda":8,"scl":9}),
                "replace pins/pinctrl/gpio",
            ),
            (
                "/resources/sensor_bus/pinctrl",
                json!("gpio8_gpio9"),
                "replace pins/pinctrl/gpio",
            ),
            (
                "/resources/imu_irq/gpio",
                json!({"controller":"gpio0","pin":16}),
                "replace pins/pinctrl/gpio",
            ),
            (
                "/resources/sensor_bus/kconfig",
                json!({"ESP32S3_I2C0_SDAPIN":8}),
                "expected exactly",
            ),
            (
                "/resources/sensor_bus/kconfig",
                json!({"ESP32S3_I2C1_SDAPIN":8,"ESP32S3_I2C1_SCLPIN":9}),
                "expected exactly",
            ),
            (
                "/resources/sensor_bus/kconfig/ESP32S3_I2C0_SCLPIN",
                json!(-1),
                "unsigned native pin",
            ),
            (
                "/resources/sensor_bus/kconfig/ESP32S3_I2C0_SCLPIN",
                json!("PB9"),
                "unsigned native pin",
            ),
            (
                "/resources/sensor_bus/kconfig/DEBUG_FEATURES",
                json!(1),
                "expected exactly",
            ),
            (
                "/resources/imu_irq/trigger",
                json!("falling"),
                "BSP binding requires",
            ),
            (
                "/kconfig/values",
                json!({"I2C_DRIVER":false}),
                "conflicts with BSP",
            ),
            (
                "/kconfig/values",
                json!({"ESP32S3_I2C0_SDAPIN":7}),
                "conflicts with BSP",
            ),
            (
                "/kconfig/values",
                json!({"ESP32S3_I2C0":false}),
                "conflicts with BSP",
            ),
        ] {
            let mut data = raw();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            data.pointer_mut(parent).unwrap()[key] = value;
            let error = resolve_devkit(&mut data).unwrap_err();
            assert!(error.contains(message), "{pointer}: {error}");
        }
        for (resource, field, error) in [
            ("sensor_bus", "binding", "select a BSP binding"),
            ("sensor_bus", "kconfig", "expected exactly"),
            ("imu_irq", "kconfig", "expected exactly"),
        ] {
            let mut data = raw();
            data["resources"][resource]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(resolve_devkit(&mut data).unwrap_err().contains(error));
        }
    }

    #[test]
    fn native_pin_conflicts_cover_bus_signals_irq_and_bsp_reservations() {
        for (resource, symbol, pin) in [
            ("sensor_bus", "ESP32S3_I2C0_SCLPIN", 8),
            ("sensor_bus", "ESP32S3_I2C0_SCLPIN", 16),
            ("imu_irq", "ESP32S3_DEVKIT_GPIO_IRQ_PIN", 15),
        ] {
            let mut data = raw();
            data["resources"][resource]["kconfig"][symbol] = json!(pin);
            assert!(resolve_devkit(&mut data)
                .unwrap_err()
                .contains(&format!("esp32s3-gpio pin {pin} is assigned")));
        }
        let mut data = raw();
        data["resources"]["same_bus"] = data["resources"]["sensor_bus"].clone();
        resolve_devkit(&mut data).unwrap(); // Reusing one physical bus is permitted.
        let mut data = raw();
        data["resources"]["same_bus"] = data["resources"]["sensor_bus"].clone();
        data["resources"]["same_bus"]["kconfig"]["ESP32S3_I2C0_SDAPIN"] = json!(10);
        assert!(resolve_devkit(&mut data)
            .unwrap_err()
            .contains("conflicting BSP setting"));

        let tmp = TempDir::new(&std::env::temp_dir()).unwrap();
        let path = tmp.0.join("missing-namespace.toml");
        let bsp = read(&root().join("platform/nuttx/esp32s3/wroom/resources/esp32s3-devkit.toml")).unwrap();
        fs::write(&path, bsp.replace("pin-namespace = \"esp32s3-gpio\"", "")).unwrap();
        assert!(resolve(&mut raw(), &path)
            .unwrap_err()
            .contains("explicit native pin-namespace"));
    }

    #[test]
    fn actual_config_and_diagnostic_overrides_must_preserve_resource_contract() {
        let mut data = raw();
        resolve_devkit(&mut data).unwrap();
        let config = data["resolved-nuttx-resources"]["kconfig"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, v)| *v != "n")
            .map(|(k, v)| format!("CONFIG_{k}={}\n", v.as_str().unwrap()))
            .collect::<String>();
        validate_config(&data, &config).unwrap();
        assert!(validate_config(&data, &config.replace("CONFIG_I2C_DRIVER=y\n", "")).is_err());
        assert!(validate_config(
            &data,
            &config.replace(
                "CONFIG_ESP32S3_I2C0_SDAPIN=8",
                "CONFIG_ESP32S3_I2C0_SDAPIN=1"
            )
        )
        .is_err());
        assert!(validate_config(&data, &(config + "CONFIG_I2C_POLLED=y\n")).is_err());
        validate_overrides(&data, &["DEBUG_I2C_ERROR".into()], &[]).unwrap();
        assert!(validate_overrides(&data, &[], &["I2C_DRIVER".into()]).is_err());
    }

    #[test]
    fn uart_numbering_and_baud_follow_the_same_bsp_contract() {
        let mut data =
            manifest(&root().join("platform/nuttx/esp32s3/cores3/profiles/gnss-imu.overlay.toml"))
                .unwrap();
        data["resources"]["receiver_uart"]["baud"] = json!(115200);
        resolve(
            &mut data,
            &root().join("platform/nuttx/esp32s3/cores3/resources/esp32s3-m5-cores3.toml"),
        )
        .unwrap();
        assert_eq!(data["resources"]["receiver_uart"]["device"], "/dev/ttyS1");
        let settings = &data["resolved-nuttx-resources"]["kconfig"];
        assert_eq!(settings["UART1_BAUD"], "115200");
        assert_eq!(settings["ESP32S3_UART0"], "y");
        assert!(validate_overrides(&data, &["UART1_SERIAL_CONSOLE".into()], &[]).is_err());
        assert!(validate_overrides(&data, &[], &["ESP32S3_UART0".into()]).is_err());
    }

    #[test]
    fn spi_requires_a_bsp_that_registers_it_and_its_supported_chip_select() {
        let overlay = root().join("tests/nuttx-std/imu-qualification/overlays/bmi270-spi.toml");
        let devkit = Profile::resolve_with_overlays(
            &root(),
            "esp32s3-devkit-imu-qualification",
            std::slice::from_ref(&overlay),
        )
        .unwrap();
        assert_eq!(
            devkit.composition().unwrap().unwrap().imu().unwrap().path,
            "/dev/spi2"
        );
        assert_eq!(
            devkit.data["resolved-nuttx-resources"]["kconfig"]["SPI_DRIVER"],
            "y"
        );
        assert!(
            Profile::resolve_with_overlays(&root(), "m5stack-cores3-gnss", &[overlay])
                .unwrap_err()
                .contains("unsupported BSP resource spi2")
        );
        let mut data = raw();
        data["resources"]["sensor_bus"] = json!({"binding":"spi2", "kconfig":{
            "ESP32S3_SPI2_CLKPIN":4,"ESP32S3_SPI2_MOSIPIN":5,"ESP32S3_SPI2_MISOPIN":6,"ESP32S3_SPI2_CSPIN":10}, "frequency":4000000});
        data["devices"]["imu"]["chip-select"] = json!(1);
        assert!(resolve_devkit(&mut data)
            .unwrap_err()
            .contains("only supports chip-selects [0]"));
    }
}
