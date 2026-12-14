//! Host-only view of declared device connections. No runtime device discovery.
use crate::{
    bindings::Catalogs,
    composition::{Composition, NativeEndpoint, Resource},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(crate) fn report(
    data: &Value,
    graph: Option<&Composition>,
    native_endpoints: &BTreeMap<String, NativeEndpoint>,
    catalogs: &Catalogs,
) -> Value {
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
        for (capability, _) in catalogs.packages() {
            for (id, device) in graph.devices_for(catalogs, capability) {
                let mut entry = json!(device);
                entry["capability"] = json!(capability);
                entry["aliases"] = json!(aliases(graph, id));
                let path = graph.resources[&device.bus].path();
                controllers.get_mut(path).unwrap()["devices"][id] = entry;
            }
        }
    }
    let connections = data["resolved-nuttx-resources"]["native-endpoints"].as_object();
    for connection in connections.into_iter().flat_map(|entries| entries.values()) {
        let path = connection["device"].as_str().unwrap();
        let controller = controllers
            .entry(path)
            .or_insert_with(|| json!({"kind": connection["kind"], "resources": {}, "devices": {}}));
        controller["kconfig"] = connection["kconfig"].clone();
        controller["reserved-pins"] = connection["reserved-pins"].clone();
    }
    for (id, endpoint) in native_endpoints {
        let mut entry = json!(endpoint);
        entry["aliases"] = json!(match graph {
            Some(graph) => aliases(graph, id),
            None => vec![id.as_str()],
        });
        if connections
            .and_then(|connections| connections.get(id))
            .is_some_and(|connection| connection["device"] == endpoint.device)
        {
            controllers.get_mut(endpoint.device.as_str()).unwrap()["devices"][id] = entry;
        } else {
            native.insert(id, entry);
        }
    }
    let mut report = json!({
        "scope": "declared",
        "controllers": controllers,
        "signals": signals,
        "native-endpoints": native,
    });
    if let Some(namespace) = data["resolved-nuttx-resources"].get("pin-namespace") {
        report["pin-namespace"] = namespace.clone();
    }
    report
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
        assert_eq!(hardware["pin-namespace"], "esp32s3-gpio");
        let controllers = hardware["controllers"].as_object().unwrap();
        assert_eq!(controllers.len(), 3);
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
            controllers["/dev/spi2"]["devices"]["display"]["device"],
            "/dev/spi2"
        );
        assert_eq!(controllers["/dev/spi2"]["kind"], "spi");
        assert_eq!(controllers["/dev/spi2"]["reserved-pins"], json!([4, 35]));
        assert_eq!(
            controllers["/dev/spi2"]["kconfig"]["ESP32S3_SPI2_CLKPIN"],
            "36"
        );
        assert!(hardware["native-endpoints"].get("display").is_none());
        assert_eq!(
            hardware["native-endpoints"]["touch"]["device"],
            "/dev/input0"
        );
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
    fn native_only_profile_uses_checked_bsp_connections_without_composition() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-display").unwrap();
        let report = profile.json().unwrap();
        assert!(report.get("resolved-composition").is_none());
        assert!(report.get("resources").is_none());
        assert_eq!(report["hardware"]["native-endpoints"], json!({}));
        let controller = &report["hardware"]["controllers"]["/dev/spi2"];
        assert_eq!(controller["kind"], "spi");
        assert_eq!(controller["resources"], json!({}));
        assert_eq!(
            controller["devices"],
            json!({
                "display": {"capability": "display", "device": "/dev/spi2", "aliases": ["display"]}
            })
        );
        assert!(profile
            .source_paths()
            .any(|path| path.ends_with("resources/esp32s3-m5-cores3.toml")));
    }

    #[test]
    fn different_native_path_stays_a_leaf_while_active_bsp_pins_remain_reported() {
        let mut profile = Profile::resolve(&root(), "m5stack-cores3-display").unwrap();
        profile.data["display"]["device"] = json!("/dev/another-display");
        let hardware = profile.json().unwrap()["hardware"].clone();
        assert_eq!(hardware["controllers"]["/dev/spi2"]["devices"], json!({}));
        assert_eq!(
            hardware["controllers"]["/dev/spi2"]["reserved-pins"],
            json!([4, 35])
        );
        assert_eq!(
            hardware["native-endpoints"]["display"]["device"],
            "/dev/another-display"
        );
    }

    #[test]
    fn unknown_native_connection_stays_a_leaf() {
        let profile = Profile::resolve(&root(), "esp32s3-camera").unwrap();
        let hardware = profile.json().unwrap()["hardware"].clone();
        assert_eq!(hardware["controllers"], json!({}));
        assert_eq!(
            hardware["native-endpoints"]["camera"]["device"],
            "/dev/video0"
        );
    }
}
