//! Host-only view of declared device connections. No runtime device discovery.
use crate::{
    bindings::Catalogs,
    composition::{Composition, NativeEndpoint, Resource},
    Result,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(crate) fn report(
    data: &Value,
    graph: Option<&Composition>,
    native_endpoints: &BTreeMap<String, NativeEndpoint>,
    catalogs: &Catalogs,
) -> Result<Value> {
    let mut hal: BTreeMap<_, _> = data["hal"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(capability, provider)| (capability.as_str(), json!({"provider": provider})))
        .collect();
    let mut controllers = BTreeMap::<&str, Value>::new();
    let mut signals = BTreeMap::new();
    let mut native = BTreeMap::new();
    if let Some(graph) = graph {
        for (id, resource) in &graph.resources {
            let mut settings = json!(resource);
            if let Some(selection) = data["resolved-nuttx-resources"]["selections"].get(id) {
                for key in ["binding", "kconfig"] {
                    if let Some(value) = selection.get(key) {
                        settings[key] = value.clone();
                    }
                }
            }
            if matches!(resource, Resource::GpioInterrupt { .. }) {
                signals.insert(id, settings);
                continue;
            }
            let fields = settings.as_object_mut().unwrap();
            fields.remove("kind");
            fields.remove("device");
            let controller = controllers.entry(resource.path()).or_insert_with(
                || json!({"kind": resource.kind(), "resources": {}, "devices": {}}),
            );
            controller["resources"][id] = settings;
        }
        for (capability, package) in catalogs.packages() {
            for (id, device) in graph.devices_for(catalogs, capability) {
                let resource = &graph.resources[&device.bus];
                let binding = catalogs.binding(capability, &device.compatible, resource.kind())?;
                let provider = hal
                    .entry(capability)
                    .or_insert_with(|| json!({"provider": "none"}));
                provider["devices"][id] = json!({
                    "compatible": device.compatible,
                    "dependency": package.drivers.get(&device.compatible).map(|driver| &driver.dependency),
                    "implementation": binding["implementation"],
                });
                let mut entry = json!(device);
                entry["capability"] = json!(capability);
                entry["aliases"] = json!(aliases(graph, id));
                controllers.get_mut(resource.path()).unwrap()["devices"][id] = entry;
            }
        }
    }
    for (id, endpoint) in native_endpoints {
        let mut entry = json!(endpoint);
        entry["aliases"] = json!(match graph {
            Some(graph) => aliases(graph, id),
            None => vec![id.as_str()],
        });
        native.insert(id, entry);
    }
    let mut report = json!({
        "scope": "declared",
        "hal": hal,
        "controllers": controllers,
        "signals": signals,
        "native-endpoints": native,
    });
    if let Some(namespace) = data["resolved-nuttx-resources"].get("pin-namespace") {
        report["pin-namespace"] = namespace.clone();
    }
    if let Some(reservations) = data["resolved-nuttx-resources"].get("native-reservations") {
        report["native-reservations"] = reservations.clone();
    }
    Ok(report)
}

fn aliases<'a>(graph: &'a Composition, device: &str) -> Vec<&'a str> {
    graph
        .aliases
        .iter()
        .filter(|(_, target)| target.as_str() == device)
        .map(|(alias, _)| alias.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn shared_bus_devices_keep_their_names_aliases_and_signal_references() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-dual-imu").unwrap();
        let report = profile.json().unwrap();
        let hardware = &report["hardware"];
        assert_eq!(hardware["scope"], "declared");
        assert_eq!(hardware["hal"]["imu"]["provider"], "nuttx");
        assert_eq!(
            hardware["hal"]["imu"]["devices"]["onboard"]["implementation"],
            "Bmi270"
        );
        assert_eq!(hardware["pin-namespace"], "esp32s3-gpio");
        let controllers = hardware["controllers"].as_object().unwrap();
        assert_eq!(controllers.len(), 2);
        let bus = &controllers["/dev/i2c0"];
        assert_eq!(bus["kind"], "i2c");
        assert_eq!(bus["resources"]["sensor_bus"]["binding"], "i2c0");
        assert_eq!(
            bus["resources"]["sensor_bus"]["kconfig"]["ESP32S3_I2C0_SDAPIN"],
            12
        );
        let devices = bus["devices"].as_object().unwrap();
        assert_eq!(devices.len(), 3);
        for (id, capability, address, alias) in [
            ("onboard", "imu", 0x69, "imu"),
            ("imu", "imu", 0x68, "imu_secondary"),
            ("fuel_gauge", "battery", 0x34, "battery"),
        ] {
            assert_eq!(devices[id]["capability"], capability);
            assert_eq!(devices[id]["address"], address);
            assert_eq!(devices[id]["bus"], "sensor_bus");
            assert_eq!(devices[id]["aliases"], json!([alias]));
        }
        let receiver = &controllers["/dev/ttyS1"]["devices"]["navigation"];
        assert_eq!(receiver["aliases"], json!(["gnss"]));
        assert_eq!(receiver["pps"], "gnss_pps");
        assert_eq!(hardware["signals"]["gnss_pps"]["device"], "/dev/gpio10");
        assert!(hardware["signals"]["gnss_pps"].get("devices").is_none());
        assert_eq!(
            hardware["native-endpoints"]["display"]["device"],
            "/dev/spi2"
        );
        assert!(!controllers.contains_key("/dev/spi2"));
    }

    #[test]
    fn shared_paths_preserve_each_spi_rate_and_unselected_device() {
        let mut profile = Profile::from_data(
            json!({
                "composition": {"version": 1, "mode": "hardware"},
                "hal": {"imu": "none"},
                "resources": {
                    "fast": {"kind": "spi", "device": "/dev//./spi2", "frequency": 8_000_000},
                    "slow": {"kind": "spi", "device": "/dev/spi2", "frequency": 1_000_000},
                    "irq": {"kind": "gpio-interrupt", "device": "/dev/gpio2", "trigger": "rising"}
                },
                "devices": {
                    "front": {"compatible": "bosch,bmi270", "bus": "fast", "chip-select": 0,
                        "spi-mode": 3, "wake": {"kind": "interrupt", "resource": "irq"}},
                    "rear": {"compatible": "bosch,bmi270", "bus": "slow", "chip-select": 1,
                        "spi-mode": 0, "wake": {"kind": "periodic"}}
                }
            }),
            Vec::new(),
        );
        profile.load_catalogs(&root()).unwrap();
        let report = profile.json().unwrap();
        let hardware = &report["hardware"];
        assert_eq!(hardware["controllers"].as_object().unwrap().len(), 1);
        let controller = &hardware["controllers"]["/dev/spi2"];
        assert_eq!(controller["resources"]["fast"]["frequency"], 8_000_000);
        assert_eq!(controller["resources"]["slow"]["frequency"], 1_000_000);
        let front = &controller["devices"]["front"];
        assert_eq!(front["bus"], "fast");
        assert_eq!(front["chip-select"], 0);
        assert_eq!(front["wake"]["resource"], "irq");
        assert_eq!(front["aliases"], json!([]));
        assert_eq!(controller["devices"]["rear"]["chip-select"], 1);
        assert_eq!(hardware["signals"]["irq"]["device"], "/dev/gpio2");
        assert_eq!(profile.json().unwrap()["hardware"], *hardware);
    }

    #[test]
    fn unversioned_native_endpoints_are_leaves_without_an_inferred_bus() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-display").unwrap();
        let report = profile.json().unwrap();
        assert!(report.get("resolved-composition").is_none());
        assert_eq!(report["hardware"]["controllers"], json!({}));
        assert_eq!(
            report["hardware"]["native-endpoints"],
            json!({
                "display": {"capability": "display", "device": "/dev/spi2", "aliases": ["display"]}
            })
        );
    }
}
