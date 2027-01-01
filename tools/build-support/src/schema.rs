//! Authored profile schema and discovery. The resolver remains responsible for
//! inherited values, graph ownership, driver/BSP compatibility and native Kconfig.
use crate::{
    bindings::Catalogs,
    profile::{self, Profile},
    Result,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::OnceLock,
};

fn fields() -> &'static Value {
    static FIELDS: OnceLock<Value> = OnceLock::new();
    FIELDS.get_or_init(|| {
        serde_json::from_str(include_str!("../schema/fields.json"))
            .expect("valid checked-in profile schema")
    })
}

fn admitted(field: &Value, overlay: bool) -> bool {
    if overlay {
        field["x-nxrs-overlay"] == true
    } else {
        field["x-nxrs-overlay-only"] != true
    }
}

/// Validate each authored layer before inheritance can hide errors.
pub(crate) fn validate_authored(value: &Value, overlay: bool) -> Result<()> {
    let object = value.as_object().ok_or("profile must be a table")?;
    for (key, value) in object {
        match key.as_str() {
            "imu" | "gnss" => return Err(format!("{key}: composition uses resources and devices for physical bindings. Acquisition stack budgets belong to the HAL.")),
            "roles" => return Err("rename roles to aliases".into()),
            "remove-roles" => return Err("rename remove-roles to remove-aliases".into()),
            "hal-features" => {
                return Err("retired hal-features; platform must own [hal] bindings".into())
            }
            _ => {}
        }
        let field = fields()["properties"].get(key).ok_or_else(|| {
            format!("unknown profile field {key}; product annotations belong under [metadata]")
        })?;
        if !admitted(field, overlay) {
            return Err(if overlay {
                format!("{key}: field is not allowed in an overlay")
            } else {
                format!("{key} belongs in an overlay")
            });
        }
        validate(field, value, key)?;
    }
    Ok(())
}

pub(crate) fn validate_build(value: &Value) -> Result<()> {
    if value.is_null() {
        return Ok(());
    }
    validate(&fields()["properties"]["build"], value, "build")
}

// The authored schema uses a small set of JSON Schema structural keywords.
// Binding selection and graph constraints use the existing typed resolver.
fn validate(schema: &Value, value: &Value, path: &str) -> Result<()> {
    let error = |why: &str| format!("invalid {path}: {why}");
    let is_type = |kind: &str| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        _ => unreachable!("unsupported schema type {kind}"),
    };
    let kinds = &schema["type"];
    if !(kinds.as_str().is_some_and(is_type)
        || kinds.as_array().is_some_and(|types| {
            types
                .iter()
                .any(|kind| is_type(kind.as_str().expect("schema type")))
        }))
    {
        return Err(if kinds == "boolean" {
            format!("{path} must be a boolean")
        } else {
            error(&format!("expected {kinds}"))
        });
    }
    if let Some(choices) = schema["enum"].as_array() {
        if !choices.contains(value) {
            return Err(error(&format!("expected one of {}", schema["enum"])));
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema["required"].as_array() {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return Err(format!("missing profile field {path}.{name}"));
                }
            }
        }
        for (key, child) in object {
            let child_path = format!("{path}.{key}");
            if let Some(pattern) = schema["propertyNames"]["pattern"].as_str() {
                if !regex::Regex::new(pattern)
                    .expect("schema pattern")
                    .is_match(key)
                {
                    return Err(format!("invalid {child_path}: invalid name"));
                }
            }
            if let Some(property) = schema["properties"].get(key) {
                validate(property, child, &child_path)?;
            } else if schema["additionalProperties"].is_object() {
                validate(&schema["additionalProperties"], child, &child_path)?;
            } else if schema["additionalProperties"] == false {
                let hint = if matches!(path, "imu" | "gnss") {
                    "; composition v1 uses resources and devices for physical sensor bindings"
                } else {
                    ""
                };
                return Err(format!("unknown profile field {child_path}{hint}"));
            }
        }
    } else if let Some(array) = value.as_array() {
        length(schema, array.len(), "Items").map_err(|why| error(&why))?;
        if schema["uniqueItems"] == true
            && array
                .iter()
                .enumerate()
                .any(|(i, value)| array[..i].contains(value))
        {
            return Err(error("items must be unique"));
        }
        for (i, child) in array.iter().enumerate() {
            validate(&schema["items"], child, &format!("{path}[{i}]"))?;
        }
    } else if let Some(string) = value.as_str() {
        length(schema, string.chars().count(), "Length").map_err(|why| error(&why))?;
        if let Some(pattern) = schema["pattern"].as_str() {
            if !regex::Regex::new(pattern)
                .expect("schema pattern")
                .is_match(string)
            {
                return Err(error("invalid string format"));
            }
        }
    } else if let Some(number) = value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
    {
        let bound = |key: &str| {
            schema[key]
                .as_i64()
                .map(i128::from)
                .or_else(|| schema[key].as_u64().map(i128::from))
        };
        if bound("minimum").is_some_and(|min| number < min)
            || bound("maximum").is_some_and(|max| number > max)
        {
            return Err(error(&format!(
                "outside permitted range {} to {}",
                schema["minimum"], schema["maximum"]
            )));
        }
        if bound("multipleOf").is_some_and(|step| number % step != 0) {
            return Err(error(&format!(
                "must be a multiple of {}",
                schema["multipleOf"]
            )));
        }
    }
    Ok(())
}

fn length(schema: &Value, length: usize, suffix: &str) -> Result<()> {
    for (prefix, too_short) in [("min", true), ("max", false)] {
        if let Some(bound) = schema[&format!("{prefix}{suffix}")].as_u64() {
            if (too_short && (length as u64) < bound) || (!too_short && length as u64 > bound) {
                return Err(format!("{prefix}imum length is {bound}"));
            }
        }
    }
    Ok(())
}

/// Discover every SDK binding, or the board and product catalogue selected by a profile.
/// This reads the same board and package declarations used during build preparation.
pub fn discover(root: &Path, selected: Option<&Profile>, manifest: Option<&Path>) -> Result<Value> {
    let mut providers = BTreeMap::new();
    for &capability in profile::CAPABILITIES {
        let data = profile::manifest(&profile::capability_directory(root, capability)?.join("Cargo.toml"))?;
        let declared = data["package"]["metadata"]["nxrs"]["platforms"]
            .as_array()
            .ok_or("HAL has no platforms")?;
        let values = std::iter::once(json!("none"))
            .chain(declared.iter().cloned())
            .collect::<Vec<_>>();
        providers.insert(capability, values);
    }
    // Discover all capability declarations so an overlay can add an unbound capability.
    let manifest =
        manifest.or_else(|| selected.and_then(|profile| profile.product_manifest.as_deref()));
    let catalogs = Catalogs::load(root, profile::CAPABILITIES.iter().copied(), manifest)?;
    let drivers = catalogs
        .packages()
        .flat_map(|(capability, _)| {
            catalogs.values(capability).map(move |binding| {
                let mut binding = binding.clone();
                binding["capability"] = json!(capability);
                binding
            })
        })
        .collect::<Vec<_>>();
    let board = selected
        .and_then(|p| p.data["board"].as_str())
        .and_then(|board| board.split_once(':').map(|(name, _)| name));
    let mut boards = BTreeMap::new();
    for (name, path) in profile::board_resources(root)? {
        if selected.is_none() || board == Some(name.as_str()) {
            boards.insert(name, crate::nuttx_resources::describe(&path)?);
        }
    }
    let mut result = json!({"providers": providers, "drivers": drivers, "boards": boards});
    if let Some(profile) = selected {
        result["profile"] = json!(profile.name());
        result["board"] = json!(board);
        result["resource-ids"] = json!(profile.data["resources"]
            .as_object()
            .into_iter()
            .flat_map(|v| v.keys())
            .collect::<Vec<_>>());
        result["selected-devices"] = profile.data["devices"].clone();
        result["selected-resources"] =
            profile.data["resolved-nuttx-resources"]["selections"].clone();
        result["device-ids"] = json!(profile.data["devices"]
            .as_object()
            .into_iter()
            .flat_map(|v| v.keys())
            .collect::<Vec<_>>());
    }
    Ok(result)
}

/// JSON Schema for Taplo and other editors. Partial authored layers are valid;
/// the actual resolved profile must still pass the ordinary build validation.
pub fn editor_schema(options: &Value, overlay: bool) -> Value {
    let mut schema = fields().clone();
    // Use the same authored-layer rules as the resolver.
    let properties = schema["properties"]
        .as_object_mut()
        .expect("profile fields");
    properties.retain(|_, field| admitted(field, overlay));
    for field in properties.values_mut() {
        let entry = field.as_object_mut().unwrap();
        entry.remove("x-nxrs-overlay");
        entry.remove("x-nxrs-overlay-only");
    }
    if overlay {
        schema["title"] = json!("NXRS overlay");
    }
    let providers = options["providers"].as_object().unwrap();
    let provider = schema["properties"]["hal"]["additionalProperties"].clone();
    let hal = &mut schema["properties"]["hal"];
    hal["additionalProperties"] = json!(false);
    hal["properties"] = json!(providers
        .iter()
        .filter(|(name, _)| !overlay || *name != "execution")
        .map(|(name, choices)| {
            let mut property = provider.clone();
            property["enum"] = choices.clone();
            (name, property)
        })
        .collect::<BTreeMap<_, _>>());
    let resources = &mut schema["properties"]["resources"]["additionalProperties"]["properties"];
    let mut bindings = BTreeSet::new();
    let mut pins = BTreeSet::new();
    for board in options["boards"].as_object().unwrap().values() {
        for (name, binding) in board["resources"].as_object().unwrap() {
            bindings.insert(name);
            let symbols = binding["pin-settings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str);
            pins.extend(symbols);
        }
    }
    if !bindings.is_empty() {
        resources["binding"]["enum"] = json!(bindings);
    }
    let pin = resources["kconfig"]["additionalProperties"].clone();
    resources["kconfig"]["properties"] = json!(pins
        .into_iter()
        .map(|name| (name, pin.clone()))
        .collect::<BTreeMap<_, _>>());
    let drivers = options["drivers"].as_array().unwrap();
    for (field, key) in [("frequency", "frequencies"), ("baud", "bauds")] {
        let values = drivers
            .iter()
            .flat_map(|driver| {
                driver[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
            })
            .collect::<BTreeSet<_>>();
        if !values.is_empty() {
            resources[field]["examples"] = json!(values);
        }
    }
    let camera_sensors = drivers.iter()
        .filter(|driver| driver["capability"] == "camera")
        .filter_map(|driver| driver["compatible"].as_str())
        .collect::<BTreeSet<_>>();
    if !camera_sensors.is_empty() {
        schema["properties"]["camera"]["properties"]["sensor"]["enum"] = json!(camera_sensors);
    }
    let drivers = drivers.iter()
        .filter(|driver| driver["capability"] != "camera")
        .collect::<Vec<_>>();
    let devices = &mut schema["properties"]["devices"]["additionalProperties"];
    let compatibles = drivers
        .iter()
        .filter_map(|driver| driver["compatible"].as_str())
        .collect::<BTreeSet<_>>();
    if !compatibles.is_empty() {
        devices["properties"]["compatible"]["enum"] = json!(&compatibles);
    }
    // Provide completion candidates even in language servers that do not use
    // conditional schemas for completion. The conditional still narrows validation.
    for (property, key) in [("address", "addresses"), ("spi-mode", "modes")] {
        let choices = drivers
            .iter()
            .flat_map(|driver| {
                driver[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
            })
            .collect::<BTreeSet<_>>();
        if !choices.is_empty() {
            devices["properties"][property]["enum"] = json!(choices);
        }
    }
    // Match a device's compatible value to the union of its declared addresses and modes.
    // The final graph also checks the selected bus and driver-specific constraints.
    let conditional = compatibles.into_iter().map(|compatible| {
        let entries = drivers.iter().filter(|driver| driver["compatible"] == compatible);
        let addresses = entries.clone().flat_map(|driver| driver["addresses"].as_array().into_iter().flatten().filter_map(Value::as_u64)).collect::<BTreeSet<_>>();
        let modes = entries.flat_map(|driver| driver["modes"].as_array().into_iter().flatten().filter_map(Value::as_u64)).collect::<BTreeSet<_>>();
        let mut constraints = json!({});
        if !addresses.is_empty() { constraints["address"] = json!({"enum": addresses}); }
        if !modes.is_empty() { constraints["spi-mode"] = json!({"enum": modes}); }
        json!({"if":{"required":["compatible"],"properties":{"compatible":{"const":compatible}},"additionalProperties":true},"then":{"properties":constraints,"additionalProperties":true}})
    }).collect::<Vec<_>>();
    devices["allOf"] = json!(conditional);
    if let Some(ids) = options.get("resource-ids") {
        devices["properties"]["bus"]["examples"] = ids.clone();
        devices["properties"]["pps"]["examples"] = ids.clone();
        devices["properties"]["wake"]["properties"]["resource"]["examples"] = ids.clone();
    }
    if let Some(ids) = options.get("device-ids") {
        schema["properties"]["aliases"]["additionalProperties"]["examples"] = ids.clone();
    }
    schema
}

/// Definitions before board and driver choices are added.
pub fn declared_field(path: &str) -> Option<&'static Value> {
    field_at(fields(), path)
}

pub fn default_value(path: &str) -> &'static Value {
    declared_field(path)
        .and_then(|field| field.get("default"))
        .expect("declared profile default")
}

pub(crate) fn validate_field(path: &str, value: &Value) -> Result<()> {
    validate(
        declared_field(path).expect("declared profile field"),
        value,
        path,
    )
}

/// Look up a field by its authored dotted path, including product-defined IDs.
pub fn field_at<'a>(schema: &'a Value, path: &str) -> Option<&'a Value> {
    let mut node = schema;
    for part in path.split('.') {
        node = node["properties"].get(part).or_else(|| {
            node["additionalProperties"]
                .as_object()
                .map(|_| &node["additionalProperties"])
        })?;
    }
    Some(node)
}

/// Narrow field choices using the currently resolved resource/device name, when available.
pub fn discover_field(schema: &Value, options: &Value, path: &str) -> Option<Value> {
    let mut field = field_at(schema, path)?.clone();
    let parts = path.split('.').collect::<Vec<_>>();
    if let ["devices", id, property @ ("address" | "spi-mode")] = parts.as_slice() {
        let device = &options["selected-devices"][id];
        let compatible = device["compatible"].as_str();
        let bus = if *property == "address" { "i2c" } else { "spi" };
        let values = if *property == "address" {
            "addresses"
        } else {
            "modes"
        };
        if let Some(compatible) = compatible {
            if let Some(binding) = options["drivers"]
                .as_array()?
                .iter()
                .find(|driver| driver["compatible"] == compatible && driver["bus"] == bus)
            {
                field["enum"] = binding[values].clone();
            }
        }
    }
    if let ["resources", id, property @ ("frequency" | "baud")] = parts.as_slice() {
        if let (Some(board), Some(binding)) = (
            options["board"].as_str(),
            options["selected-resources"][id]["binding"].as_str(),
        ) {
            let bus = &options["boards"][board]["resources"][binding]["kind"];
            let key = if *property == "baud" {
                "bauds"
            } else {
                "frequencies"
            };
            let mut possible: Option<BTreeSet<u64>> = None;
            for device in options["selected-devices"]
                .as_object()
                .into_iter()
                .flat_map(|devices| devices.values())
                .filter(|device| device["bus"] == *id)
            {
                if let Some(binding) = options["drivers"].as_array()?.iter().find(|driver| {
                    driver["compatible"] == device["compatible"] && driver["bus"] == *bus
                }) {
                    let speeds = binding[key]
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_u64)
                        .collect::<BTreeSet<_>>();
                    possible = Some(match possible {
                        Some(previous) => previous.intersection(&speeds).copied().collect(),
                        None => speeds,
                    });
                }
            }
            if let Some(possible) = possible {
                field["enum"] = json!(possible);
                field.as_object_mut()?.remove("examples");
            }
        }
    }
    if let ["resources", id, "kconfig"] = parts.as_slice() {
        if let Some(binding) = options["selected-resources"][id]["binding"].as_str() {
            let board = options["board"].as_str()?;
            let pins = options["boards"][board]["resources"][binding]["pin-settings"].as_array()?;
            let pin = field["additionalProperties"].clone();
            field["properties"] = json!(pins
                .iter()
                .filter_map(Value::as_str)
                .map(|name| (name, pin.clone()))
                .collect::<BTreeMap<_, _>>());
            field["additionalProperties"] = json!(false);
        }
    }
    Some(field)
}

pub fn field_help(schema: &Value) -> String {
    let mut parts = Vec::new();
    for (key, label) in [
        ("enum", "Allowed"),
        ("required", "Required fields"),
        ("minimum", "Minimum"),
        ("maximum", "Maximum"),
        ("multipleOf", "Multiple of"),
        ("default", "Default"),
        ("examples", "Examples"),
    ] {
        if let Some(value) = schema.get(key) {
            parts.push(format!("{label} {}", inline(value)));
        }
    }
    parts.join(". ")
}

fn inline(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(inline).collect::<Vec<_>>().join(", "),
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

/// Render the website's configuration reference from the same schema and discovery data.
pub fn reference(options: &Value) -> String {
    use std::fmt::Write;
    let mut schema = editor_schema(options, false);
    schema["properties"]["resources"]["additionalProperties"]["properties"]["kconfig"]
        ["properties"] = json!({});
    let mut output = String::from("# Profile settings reference\n\nFind the configuration keys you can use in an NXRS TOML profile or overlay. These tables and the editor schemas are generated from the build system's field definitions, HAL manifests, driver bindings and board resource mappings. Start with [Profiles and overlays](../website/guide/profiles.md) to learn how inheritance works.\n\nNames such as `resources.sensor_bus` and `devices.imu_spi` are chosen by the product. The `*` in a field path below stands for such a name. Values are optional in an authored layer when another layer supplies them. The resolved configuration must still satisfy the device bindings, ownership rules, native Kconfig and application requirements.\n\nUse `cargo nxrs profile discover --platform cores3` for board and device options, `cargo nxrs profile discover --field resources.sensor_bus.frequency` for a single field, and `cargo nxrs profile schema --platform cores3` for a board-specific JSON Schema. A driver can constrain the bus frequency, SPI mode or address further. Native `CONFIG_*` settings are discovered through `cargo nxrs config`.\n\n## Profile fields\n\n| Setting | Type and limits | Purpose |\n| --- | --- | --- |\n");
    fn rows(out: &mut String, schema: &Value, prefix: &str) {
        use std::fmt::Write;
        for (key, field) in schema["properties"].as_object().into_iter().flatten() {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            row(out, field, &path);
        }
        if schema["additionalProperties"].is_object() {
            row(out, &schema["additionalProperties"], &format!("{prefix}.*"));
        }
        fn row(out: &mut String, field: &Value, path: &str) {
            let mut kind = inline(&field["type"]);
            if field["type"] == "array" {
                kind = format!("array of {}", inline(&field["items"]["type"]));
            }
            let help = field_help(field);
            if !help.is_empty() {
                kind.push_str(&format!(". {help}"));
            }
            let description = field["description"].as_str().unwrap_or_default();
            writeln!(
                out,
                "| `{path}` | {} | {} |",
                kind.replace('|', "\\|"),
                description.replace('|', "\\|")
            )
            .unwrap();
            rows(out, field, path);
        }
    }
    rows(&mut output, &schema, "");
    output.push_str("\n## Overlay fields\n\nThese top-level fields are admitted by an overlay, subject to the merge and ownership rules in the guide. Removal lists name inherited IDs.\n\n");
    let overlay = editor_schema(options, true);
    for key in overlay["properties"].as_object().unwrap().keys() {
        let desc = overlay["properties"][key]["description"]
            .as_str()
            .unwrap_or_default();
        writeln!(output, "- `{key}` — {desc}").unwrap();
    }
    output.push_str("\n## Driver bindings\n\nThe selected product catalogue determines the available drivers. The SDK catalogue declares the following combinations. Select native Rust camera sensors with `camera.sensor`; other device bindings use `devices.*.compatible`. Frequencies are in Hz and UART speeds are in bits per second.\n\n| Capability | Compatible | Bus | Addresses / modes | Speeds | IRQ wake |\n| --- | --- | --- | --- | --- | --- |\n");
    for driver in options["drivers"].as_array().unwrap() {
        let addresses = driver["addresses"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_u64)
                    .map(|n| format!("0x{n:02x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let modes = inline(&driver["modes"]);
        let settings = [addresses, modes]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" / ");
        let speeds = if driver["frequencies"].is_array() {
            &driver["frequencies"]
        } else {
            &driver["bauds"]
        };
        writeln!(
            output,
            "| {} | `{}` | {} | {} | {} | {} |",
            inline(&driver["capability"]),
            inline(&driver["compatible"]),
            inline(&driver["bus"]),
            settings,
            inline(speeds),
            inline(&driver["interrupt"])
        )
        .unwrap();
    }
    output.push_str("\n## Board resource bindings\n\nUse a binding available for the selected NuttX board. Its native pin symbols identify the pins the profile may configure. A fixed pin is part of the BSP registration. The build checks pin conflicts, fixed reservations and native configuration. PWM bindings with readback support can be discovered with `cargo nxrs profile discover`.\n\n");
    for (name, board) in options["boards"].as_object().unwrap() {
        writeln!(output,"### {name}\n\n| Binding | Kind | Native endpoint | Pins | Chip selects |\n| --- | --- | --- | --- | --- |").unwrap();
        for (name, resource) in board["resources"].as_object().unwrap() {
            writeln!(
                output,
                "| `{name}` | {} | `{}` | {} | {} |",
                inline(&resource["kind"]),
                inline(&resource["device"]),
                resource["fixed-pin"].as_u64().map_or_else(
                    || inline(&resource["pin-settings"]),
                    |pin| format!("fixed {pin}"),
                ),
                inline(&resource["chip-selects"])
            )
            .unwrap();
        }
        output.push('\n');
    }
    output.truncate(output.trim_end().len());
    output.push('\n');
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn authored_layers_check_nested_fields_without_requiring_inherited_device_properties() {
        assert!(
            validate_authored(&json!({"resources":{"my_bus":{"frequency":400000}}}), true).is_ok()
        );
        assert!(
            validate_authored(&json!({"resources":{"my_bus":{"frequncy":400000}}}), true)
                .unwrap_err()
                .contains("resources.my_bus.frequncy")
        );
        assert!(
            validate_authored(&json!({"devices":{"my_sensor":{"spi-mode":4}}}), false).is_err()
        );
        assert!(
            validate_authored(&json!({"build":{"diagnostics-trace-bytes":4097}}), false).is_err()
        );
        assert!(validate_authored(&json!({"cpus":2}), true).is_err());
    }

    #[test]
    fn generated_schemas_and_reference_follow_current_declarations() {
        let root = root();
        let options = discover(&root, None, None).unwrap();
        for (name, overlay) in [("profile", false), ("overlay", true)] {
            let expected = editor_schema(&options, overlay);
            let path = root.join(format!("tools/build-support/schema/{name}.schema.json"));
            let actual = serde_json::from_str::<Value>(&crate::read(&path).unwrap()).unwrap();
            assert!(
                actual == expected,
                "{} is stale. Run cargo nxrs profile generate.",
                path.display()
            );
        }
        assert!(
            crate::read(&root.join("docs/profile-settings.md")).unwrap() == reference(&options),
            "profile settings reference is stale. Run cargo nxrs profile generate."
        );
        let profile = Profile::resolve(&root, "m5stack-cores3-gnss").unwrap();
        let selected = discover(&root, Some(&profile), None).unwrap();
        let schema = editor_schema(&selected, false);
        let bindings = field_at(&schema, "resources.custom_bus.binding").unwrap()["enum"]
            .as_array()
            .unwrap();
        assert!(bindings.contains(&json!("i2c0")) && !bindings.contains(&json!("qemu_spi")));
        assert_eq!(
            discover_field(&schema, &selected, "devices.imu.address").unwrap()["enum"],
            json!([104, 105])
        );
        assert_eq!(
            discover_field(&schema, &selected, "resources.sensor_bus.frequency").unwrap()["enum"],
            json!([100000, 400000])
        );
        assert_eq!(
            schema["properties"]["hal"]["properties"]["imu"]["enum"],
            selected["providers"]["imu"]
        );
    }
}
