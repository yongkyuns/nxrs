//! Cargo itself selects these fixture graphs; no SDK, registry, or native linker is needed.
use nxrs_build::{cargo_graph, profile::Profile};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(dependencies: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "nxrs-cargo-graph-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let fixture = Self(directory);
        fixture.write(
            "sdk/Cargo.toml",
            "[workspace]\nmembers=[\"hal/detector\",\"service\"]\nresolver=\"2\"\n",
        );
        fixture.write("sdk/hal/detector/Cargo.toml", "[package]\nname=\"detector\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[package.metadata.nxrs]\nkind=\"capability\"\n[features]\npico-model=[]\nperson-model=[]\n");
        fixture.write("sdk/hal/detector/src/lib.rs", "#[cfg(not(any(feature=\"pico-model\",feature=\"person-model\")))]\ncompile_error!(\"a selected detector must receive its profile model\");\npub fn detector() {}\n");
        fixture.write("sdk/service/Cargo.toml", "[package]\nname=\"detection-service\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\ninternal_detector={package=\"detector\",path=\"../hal/detector\"}\n");
        fixture.write("sdk/service/src/lib.rs", "pub fn detection() {}\n");
        fixture.write(
            "consumer/Cargo.toml",
            "[workspace]\nmembers=[\"app\"]\nresolver=\"2\"\n",
        );
        fixture.write(
            "consumer/app/Cargo.toml",
            &format!(
                "[package]\nname=\"consumer\"\nversion=\"0.1.0\"\nedition=\"2024\"\n{dependencies}"
            ),
        );
        fixture.write("consumer/app/src/main.rs", "fn main() {}\n");
        fixture
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn write_catalogue(&self, contents: &str) {
        let template: toml_edit::DocumentMut = include_str!("../../../platform/device/Cargo.toml").parse().unwrap();
        let mut manifest: toml_edit::DocumentMut = contents.parse().unwrap();
        manifest["package"]["metadata"]["nxrs"] = template["package"]["metadata"]["nxrs"].clone();
        self.write("sdk/devices/Cargo.toml", &manifest.to_string());
    }
    fn manifest(&self) -> PathBuf {
        self.0.join("consumer/app/Cargo.toml")
    }
    fn lock(&self) {
        succeeded(
            Command::new(env!("CARGO"))
                .current_dir(&self.0)
                .args(["generate-lockfile", "--offline", "--manifest-path"])
                .arg(self.manifest()),
        );
    }
    fn build(&self) -> Command {
        let mut command = Command::new(env!("CARGO"));
        command
            .current_dir(&self.0)
            .args(["build", "--offline", "--locked", "--manifest-path"])
            .arg(self.manifest())
            .args(["--bin", "consumer"])
            .env("CARGO_TARGET_DIR", self.0.join("target"));
        command
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn succeeded(command: &mut Command) {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
fn profile() -> Profile {
    Profile::from_data(
        json!({"name":"fixture","hal":{"detector":"mock"},"detector":{"model":"pico","sample-ms":100}}),
        vec![],
    )
}
fn contains(selection: &cargo_graph::Selection, name: &str) -> bool {
    selection
        .packages
        .iter()
        .any(|package| package.starts_with(&format!("{name} v")))
}

#[test]
fn playback_requires_both_consumed_capabilities_before_adding_its_feature() {
    let fixture = Fixture::new(
        "[dependencies]\ndevices={package=\"device\",path=\"../../sdk/devices\",features=[\"imu\",\"gnss\"]}\n",
    );
    fixture.write(
        "sdk/Cargo.toml",
        "[workspace]\nmembers=[\"devices\"]\nresolver=\"2\"\n",
    );
    fixture.write_catalogue(
        "[package]\nname=\"device\"\nversion=\"0.1.0\"\nedition=\"2021\"\n\
         [features]\nimu=[]\ngnss=[]\nplayback=[]\nbmi270=[]\nubx=[]\ni2c=[]\n",
    );
    fixture.write("sdk/devices/src/lib.rs", "");
    let mut recording = vec![0_u8; 64 + 28 + 64];
    recording[..8].copy_from_slice(b"NXRSPL01");
    recording[8..10].copy_from_slice(&1_u16.to_le_bytes());
    recording[10..12].copy_from_slice(&64_u16.to_le_bytes());
    for (offset, value) in [
        (16, 1_u32),
        (20, 1),
        (24, 10_000),
        (28, 28),
        (32, 64),
        (36, 10_000),
    ] {
        recording[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    recording[48..56].copy_from_slice(&64_u64.to_le_bytes());
    recording[56..64].copy_from_slice(&92_u64.to_le_bytes());
    fs::write(fixture.0.join("recording.bin"), recording).unwrap();
    fixture.write("playback.toml", "[playback]\ndataset = 'recording.bin'\n");
    let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let profile = Profile::resolve_with_overlays(
        &sdk,
        "m5stack-cores3-dual-imu",
        &[fixture.0.join("playback.toml")],
    )
    .unwrap();
    fixture.lock();
    let mut build = fixture.build();
    let selected = cargo_graph::resolve(&mut build, &profile).unwrap();
    assert_eq!(selected.driver_features, ["devices/playback"]);
    let (_, _, features) = selected
        .path_packages()
        .find(|(identity, _, _)| identity.starts_with("device v"))
        .unwrap();
    assert!(features.contains("imu") && features.contains("gnss") && features.contains("playback"));
    assert!(!features.contains("bmi270") && !features.contains("ubx") && !features.contains("i2c"));
    succeeded(&mut build);

    // A local library with the same generic name and feature list is not a
    // catalogue unless its metadata matches the selected declaration.
    let path = "sdk/devices/Cargo.toml";
    let original_catalogue = fs::read_to_string(fixture.0.join(path)).unwrap();
    let mut foreign: toml_edit::DocumentMut = original_catalogue.parse().unwrap();
    foreign["package"].as_table_mut().unwrap().remove("metadata");
    fixture.write(path, &foreign.to_string());
    let error = cargo_graph::resolve(&mut fixture.build(), &profile).unwrap_err();
    assert!(error.contains("consume both IMU and GNSS"), "{error}");
    fixture.write(path, &original_catalogue);

    let manifest = fs::read_to_string(fixture.manifest()).unwrap();
    for replacement in ["features=[\"imu\"]", "features=[\"gnss\"]", "optional=true"] {
        fixture.write(
            "consumer/app/Cargo.toml",
            &manifest.replace("features=[\"imu\",\"gnss\"]", replacement),
        );
        fixture.lock();
        let mut build = fixture.build();
        let original: Vec<_> = build.get_args().map(|arg| arg.to_owned()).collect();
        let error = cargo_graph::resolve(&mut build, &profile).unwrap_err();
        assert!(error.contains("consume both IMU and GNSS"), "{error}");
        assert_eq!(
            original,
            build
                .get_args()
                .map(|arg| arg.to_owned())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn optional_detector_follows_default_and_explicit_cargo_features() {
    let fixture = Fixture::new(
        "[dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\",optional=true}\n[features]\ndefault=[\"detect\"]\ndetect=[\"dep:vision\"]\n",
    );
    fixture.lock();
    let mut disabled = fixture.build();
    disabled.arg("--no-default-features");
    let selection = cargo_graph::resolve(&mut disabled, &profile()).unwrap();
    assert!(!contains(&selection, "detector"));
    assert!(selection.model_features.is_empty());
    succeeded(&mut disabled);

    let mut explicit = fixture.build();
    explicit.args(["--no-default-features", "--features", "detect"]);
    let selection = cargo_graph::resolve(&mut explicit, &profile()).unwrap();
    assert!(contains(&selection, "detector"));
    assert_eq!(selection.model_features, ["vision?/pico-model"]);
    succeeded(&mut explicit);

    let mut defaults = fixture.build();
    let selection = cargo_graph::resolve(&mut defaults, &profile()).unwrap();
    assert_eq!(selection.model_features, ["vision?/pico-model"]);
    succeeded(&mut defaults);
}

#[test]
fn target_and_cargo_configuration_select_the_real_dependency_branch() {
    let fixture = Fixture::new(
        "[target.'cfg(target_os = \"windows\")'.dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\"}\n",
    );
    fixture.lock();
    let mut inactive = fixture.build();
    inactive.args(["--target", "x86_64-unknown-linux-gnu"]);
    assert!(!contains(
        &cargo_graph::resolve(&mut inactive, &profile()).unwrap(),
        "detector"
    ));

    let mut active = fixture.build();
    active.args(["--target", "x86_64-pc-windows-gnu"]);
    assert_eq!(
        cargo_graph::resolve(&mut active, &profile())
            .unwrap()
            .model_features,
        ["vision/pico-model"]
    );

    let mut configured = fixture.build();
    configured.args(["--config", "build.target=\"x86_64-pc-windows-gnu\""]);
    assert_eq!(
        cargo_graph::resolve(&mut configured, &profile())
            .unwrap()
            .model_features,
        ["vision/pico-model"]
    );

    let mut environment = fixture.build();
    environment.env("CARGO_BUILD_TARGET", "x86_64-pc-windows-gnu");
    assert_eq!(
        cargo_graph::resolve(&mut environment, &profile())
            .unwrap()
            .model_features,
        ["vision/pico-model"]
    );
}

#[test]
fn consumer_workspace_aliases_are_resolved_without_sdk_workspace_assumptions() {
    let fixture = Fixture::new(
        "[dependencies]\nvision={workspace=true,optional=true}\n[features]\ndetect=[\"dep:vision\"]\n",
    );
    fixture.write("consumer/Cargo.toml", "[workspace]\nmembers=[\"app\",\"unrelated\"]\nresolver=\"2\"\n[workspace.dependencies]\nvision={package=\"detector\",path=\"../sdk/hal/detector\"}\n");
    fixture.write("consumer/unrelated/Cargo.toml", "[package]\nname=\"unrelated\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\nvision={workspace=true,features=[\"person-model\"]}\n");
    fixture.write("consumer/unrelated/src/lib.rs", "pub fn unrelated() {}\n");
    fixture.lock();
    let mut disabled = fixture.build();
    assert!(!contains(
        &cargo_graph::resolve(&mut disabled, &profile()).unwrap(),
        "detector"
    ));
    let mut selected = fixture.build();
    selected.args(["--features", "detect", "-p", "consumer"]);
    assert_eq!(
        cargo_graph::resolve(&mut selected, &profile())
            .unwrap()
            .model_features,
        ["vision?/pico-model"]
    );
    succeeded(&mut selected);
}

#[test]
fn dev_build_and_proc_macro_dependencies_do_not_enable_product_models() {
    let fixture = Fixture::new(
        "[dev-dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\"}\n[build-dependencies]\nbuild-vision={package=\"detector\",path=\"../../sdk/hal/detector\"}\n",
    );
    fixture.write("consumer/macros/Cargo.toml", "[package]\nname=\"host-macros\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[lib]\nproc-macro=true\n[dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\"}\n");
    fixture.write("consumer/macros/src/lib.rs", "extern crate proc_macro;\n");
    let manifest = fixture.manifest();
    fs::write(
        &manifest,
        format!(
            "{}\n[dependencies]\nhost-macros={{path=\"../macros\"}}\n",
            fs::read_to_string(&manifest).unwrap()
        ),
    )
    .unwrap();
    fixture.lock();
    let selection = cargo_graph::resolve(&mut fixture.build(), &profile()).unwrap();
    assert!(!contains(&selection, "detector"));
    assert!(selection.model_features.is_empty());
}

#[test]
fn transitive_only_model_selection_reports_cargos_direct_dependency_requirement() {
    let fixture = Fixture::new("[dependencies]\ndetection-service={path=\"../../sdk/service\"}\n");
    fixture.lock();
    let mut build = fixture.build();
    let before: Vec<_> = build.get_args().map(ToOwned::to_owned).collect();
    let error = cargo_graph::resolve(&mut build, &profile()).unwrap_err();
    assert!(error.contains("direct application dependency"), "{error}");
    assert_eq!(
        before,
        build.get_args().map(ToOwned::to_owned).collect::<Vec<_>>()
    );
}

#[test]
fn conflicting_manifest_model_fails_before_compilation() {
    let fixture = Fixture::new(
        "[dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\",features=[\"person-model\"]}\n",
    );
    fixture.lock();
    let error = cargo_graph::resolve(&mut fixture.build(), &profile()).unwrap_err();
    assert!(
        error.contains("requires pico-model, but Cargo selected person-model"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn queries_use_the_configured_compiler_environment_and_custom_target() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(
        "[target.'cfg(target_os = \"nuttx\")'.dependencies]\nvision={package=\"detector\",path=\"../../sdk/hal/detector\"}\n",
    );
    fixture.lock();
    let rustc = Command::new("rustup")
        .args(["which", "rustc"])
        .output()
        .unwrap();
    assert!(rustc.status.success());
    let rustc = String::from_utf8(rustc.stdout).unwrap().trim().to_owned();
    // A host-architecture spec avoids needing a target std installation. Its OS
    // differs from the host, so Cargo must query this compiler/spec to choose it.
    let spec = Command::new(&rustc)
        .env("RUSTC_BOOTSTRAP", "1")
        .args([
            "--print",
            "target-spec-json",
            "-Z",
            "unstable-options",
            "--target",
            "x86_64-unknown-linux-gnu",
        ])
        .output()
        .unwrap();
    assert!(
        spec.status.success(),
        "{}",
        String::from_utf8_lossy(&spec.stderr)
    );
    let mut spec: serde_json::Value = serde_json::from_slice(&spec.stdout).unwrap();
    spec["os"] = json!("nuttx");
    fixture.write("custom.json", &serde_json::to_string(&spec).unwrap());
    fixture.write("compiler", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$NXRS_TEST_COMPILER_LOG\"\nexec \"$NXRS_TEST_REAL_RUSTC\" \"$@\"\n");
    let compiler = fixture.0.join("compiler");
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    let log = fixture.0.join("compiler.log");
    let mut build = fixture.build();
    build
        .arg("--target")
        .arg(fixture.0.join("custom.json"))
        .arg("-Zjson-target-spec")
        .env("RUSTFLAGS", "-Zunstable-options")
        .env("RUSTC", &compiler)
        .env("CARGO_BUILD_RUSTC", &compiler)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("NXRS_TEST_REAL_RUSTC", rustc)
        .env("NXRS_TEST_COMPILER_LOG", &log);
    assert_eq!(
        cargo_graph::resolve(&mut build, &profile())
            .unwrap()
            .model_features,
        ["vision/pico-model"]
    );
    let invocations = fs::read_to_string(log).unwrap();
    assert!(invocations.contains("custom.json"), "{invocations}");
    assert!(invocations.contains("--print=cfg"), "{invocations}");
}

#[test]
fn an_unknown_frontend_option_cannot_silently_change_the_resolved_graph() {
    let fixture = Fixture::new("");
    fixture.lock();
    let mut build = fixture.build();
    build.arg("--all-targets");
    let error = cargo_graph::resolve(&mut build, &profile()).unwrap_err();
    assert!(error.contains("unsupported Cargo build option"), "{error}");
}

#[test]
fn profile_driver_features_are_additive_and_unused_drivers_leave_the_graph() {
    let fixture = Fixture::new(
        "[dependencies]\ndevices={package=\"device\",path=\"../../sdk/devices\",features=[\"imu\"]}\n\
         model={package=\"detector\",path=\"../../sdk/hal/detector\"}\n",
    );
    fixture.write(
        "sdk/Cargo.toml",
        "[workspace]\nmembers=[\"devices\",\"bmi270\",\"lsm6dso\",\"ubx\",\"hal/detector\"]\nresolver=\"2\"\n",
    );
    fixture.write_catalogue(
        r#"
[package]
name = "device"
version = "0.1.0"
edition = "2021"
[features]
imu = []
gnss = []
i2c = []
spi = []
[dependencies]
ubx = { package = "ubx", path = "../ubx", optional = true }
bmi270 = { package = "bmi270", path = "../bmi270", optional = true }
lsm6dso = { package = "lsm6dso", path = "../lsm6dso", optional = true }
"#,
    );
    fixture.write("sdk/devices/src/lib.rs", "");
    for chip in ["bmi270", "lsm6dso", "ubx"] {
        fixture.write(
            &format!("sdk/{chip}/Cargo.toml"),
            &format!("[package]\nname=\"{chip}\"\nversion=\"0.1.0\"\nedition=\"2021\"\n"),
        );
        fixture.write(&format!("sdk/{chip}/src/lib.rs"), "");
    }
    fixture.lock();
    let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut profile = Profile::resolve(&sdk, "m5stack-cores3-gnss").unwrap();
    profile.data["hal"]["detector"] = json!("nuttx");
    profile.data["detector"] = json!({"model":"pico", "sample-ms":100});
    for chips in [vec!["bmi270"], vec!["lsm6dso"], vec!["bmi270", "lsm6dso"]] {
        // Keep the real driver declarations, replacing only physical graph values.
        let mut data = profile.data.clone();
        data["aliases"]["imu"] = json!("first");
        data["devices"]
            .as_object_mut()
            .unwrap()
            .retain(|_, device| device["bus"] != "sensor_bus");
        for (index, chip) in chips.iter().enumerate() {
            data["devices"][if index == 0 { "first" } else { "second" }] = json!({
                "compatible": if *chip == "bmi270" { "bosch,bmi270" } else { "st,lsm6dso" },
                "bus":"sensor_bus", "address":if *chip == "bmi270" {104} else {106}, "wake":{"kind":"periodic"}
            });
        }
        data["resources"]["sensor_bus"] =
            json!({"kind":"i2c","device":"/dev/i2c0","frequency":400000});
        profile = Profile::from_data_with_catalogs(data, vec![], profile.catalogs().clone());
        let mut build = fixture.build();
        let selection = cargo_graph::resolve(&mut build, &profile).unwrap();
        assert_eq!(selection.model_features, ["model/pico-model"]);
        let (_, _, features) = selection
            .path_packages()
            .find(|(identity, _, _)| identity.starts_with("detector v"))
            .unwrap();
        assert!(features.contains("pico-model"));
        assert!(!features.contains("person-model"));
        assert!(!selection
            .packages
            .iter()
            .any(|name| name.starts_with("ubx v")));
        for chip in ["bmi270", "lsm6dso"] {
            assert_eq!(
                selection
                    .packages
                    .iter()
                    .any(|name| name.starts_with(&format!("{chip} v"))),
                chips.contains(&chip)
            );
        }
        succeeded(&mut build);
    }
    let manifest = fs::read_to_string(fixture.manifest()).unwrap();
    fixture.write(
        "consumer/app/Cargo.toml",
        &manifest.replace("features=[\"imu\"]", "features=[\"gnss\"]"),
    );
    fixture.lock();
    let mut build = fixture.build();
    let gnss = cargo_graph::resolve(&mut build, &profile).unwrap();
    assert_eq!(gnss.driver_features, ["devices/ubx"]);
    assert!(!gnss
        .packages
        .iter()
        .any(|name| name.starts_with("bmi270 v") || name.starts_with("lsm6dso v")));

    // Board records cannot activate an optional composition dependency.
    fixture.write(
        "consumer/app/Cargo.toml",
        &manifest.replace(
            "path=\"../../sdk/devices\"",
            "path=\"../../sdk/devices\",optional=true",
        ),
    );
    fixture.lock();
    let mut build = fixture.build();
    let unconsumed = cargo_graph::resolve(&mut build, &profile).unwrap();
    assert!(unconsumed.driver_features.is_empty());
    assert!(!unconsumed
        .packages
        .iter()
        .any(|p| p.starts_with("device v")));
    // A missing second feature must not partially modify the original command.
    fixture.write("consumer/app/Cargo.toml", &manifest);
    let catalogue = fs::read_to_string(fixture.0.join("sdk/devices/Cargo.toml")).unwrap();
    fixture.write(
        "sdk/devices/Cargo.toml",
        &catalogue
            .lines()
            .filter(|line| !line.starts_with("lsm6dso = "))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    fixture.lock();
    let mut build = fixture.build();
    let original: Vec<_> = build.get_args().map(|a| a.to_owned()).collect();
    assert!(cargo_graph::resolve(&mut build, &profile).is_err());
    assert_eq!(
        original,
        build.get_args().map(|a| a.to_owned()).collect::<Vec<_>>()
    );
}

#[test]
fn physical_resource_features_follow_only_consumed_device_buses() {
    use nxrs_build_support::prepared_resource;
    use std::collections::BTreeSet;

    let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let catalogue = sdk.join("platform/device");
    let fixture = Fixture::new(&format!(
        "[dependencies]\ndevices={{package=\"device\",path={catalogue:?},features=[\"imu\"]}}\n"
    ));
    fixture.lock();
    let base = Profile::resolve(&sdk, "m5stack-cores3-gnss").unwrap();
    let manifest = fs::read_to_string(fixture.manifest()).unwrap();
    for (case, buses, consumed, expected) in [
        ("i2c", &["i2c"][..], "imu", &["i2c"][..]),
        ("spi", &["spi"][..], "imu", &["spi"][..]),
        ("mixed", &["i2c", "spi"][..], "imu", &["i2c", "spi"][..]),
        // Both physical sensor records remain available in the board profile.
        ("gnss-only", &["i2c", "spi"][..], "gnss", &[][..]),
    ] {
        fixture.write(
            "consumer/app/Cargo.toml",
            &manifest.replace("features=[\"imu\"]", &format!("features=[{consumed:?}]")),
        );
        fixture.lock();
        let mut data = json!({
            "name":"resource-fixture", "target-os":["nuttx"],
            "hal":{"imu":"nuttx", "gnss":"nuttx"},
            "composition":{"version":1, "mode":"hardware"},
            "resources":{
                "i2c":{"kind":"i2c", "device":"/dev/i2c0", "frequency":400000},
                "spi":{"kind":"spi", "device":"/dev/spi2", "frequency":4000000},
                "uart":{"kind":"uart", "device":"/dev/ttyS1", "baud":38400}
            },
            "devices":{"receiver":{"compatible":"u-blox,neo-m9n", "bus":"uart"}},
            "aliases":{"imu":"first", "gnss":"receiver"}
        });
        for (index, bus) in buses.iter().enumerate() {
            let id = if index == 0 { "first" } else { "second" };
            data["devices"][id] = if *bus == "i2c" {
                json!({"compatible":"bosch,bmi270", "bus":bus, "address":104, "wake":{"kind":"periodic"}})
            } else {
                json!({"compatible":"bosch,bmi270", "bus":bus, "chip-select":0, "spi-mode":3, "wake":{"kind":"periodic"}})
            };
        }
        let profile = Profile::from_data_with_catalogs(data, vec![], base.catalogs().clone());
        let mut build = fixture.build();
        // The target graph needs no cross std or target linker. The actual
        // NuttX target_os selects the production manifests and dependency edges.
        let target = "thumbv7em-nuttx-eabi";
        build.args(["--target", target]);
        let selected = cargo_graph::resolve(&mut build, &profile).unwrap();
        for bus in ["i2c", "spi"] {
            assert_eq!(
                contains(&selected, bus),
                expected.contains(&bus),
                "{case}: wrong {bus} resource dependency"
            );
        }
        assert_eq!(contains(&selected, "imu"), consumed == "imu");
        assert_eq!(contains(&selected, "bmi270"), consumed == "imu");
        assert!(!contains(&selected, "lsm6dso"));
        let helpers = selected
            .path_packages()
            .filter_map(|(identity, path, features)| {
                let bus = ["i2c", "spi"]
                    .into_iter()
                    .find(|bus| identity.starts_with(&format!("{bus} v")))?;
                assert!(prepared_resource::selected(path, &profile, features).unwrap());
                Some((bus, path))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            helpers.iter().map(|(bus, _)| *bus).collect::<BTreeSet<_>>(),
            expected.iter().copied().collect()
        );
        #[cfg(unix)]
        compile_selected_resource_archives(&fixture.0.join(case), target, &helpers);
    }
}

/// Compile the actual selected native adapters into prepared archives using a
/// deliberately small host ABI fixture. Missing bus headers reject accidental
/// native preparation; physical target ABI remains a firmware-build gate.
#[cfg(unix)]
fn compile_selected_resource_archives(
    directory: &std::path::Path,
    target: &str,
    helpers: &[(&str, &std::path::Path)],
) {
    use nxrs_build::{find_program, hash, write_json};
    use nxrs_build_support::prepared_resource;

    let include = directory.join("include");
    for child in ["nuttx/i2c", "nuttx/spi", "sys"] {
        fs::create_dir_all(include.join(child)).unwrap();
    }
    let config = include.join("nuttx/config.h");
    fs::write(
        &config,
        "#define CONFIG_SPI_EXCHANGE 1\n#define CONFIG_SPI_DRIVER 1\n",
    )
    .unwrap();
    fs::write(include.join("sys/ioctl.h"), "int ioctl(int, int, ...);\n").unwrap();
    let has = |bus| helpers.iter().any(|(selected, _)| *selected == bus);
    fs::write(include.join("nuttx/i2c/i2c_master.h"), if has("i2c") {
        "#include <stdint.h>\n#define FAR\n#define I2C_M_READ 1\n#define I2C_M_NOSTOP 64\n#define I2CIOC_TRANSFER 123\nstruct i2c_msg_s { uint32_t frequency; uint16_t addr, flags; uint8_t *buffer; int length; };\nstruct i2c_transfer_s { struct i2c_msg_s *msgv; int msgc; };\nstruct i2c_master_s;\nint fake_controller_transfer(struct i2c_master_s *, struct i2c_msg_s *, int);\n#define I2C_TRANSFER(master, messages, count) fake_controller_transfer(master, messages, count)\n"
    } else { "#error unconsumed I2C helper must not compile\n" }).unwrap();
    fs::write(include.join("nuttx/spi/spi_transfer.h"), if has("spi") {
        "#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#define SPIDEV_MODE0 10\n#define SPIDEV_MODE1 11\n#define SPIDEV_MODE2 12\n#define SPIDEV_MODE3 13\n#define SPIDEV_USER(n) (0x80000u | (n))\n#define SPIIOC_TRANSFER 456\nstruct spi_trans_s { bool deselect; bool cmd; uint32_t hwfeat, delay; size_t nwords; const void *txbuffer; void *rxbuffer; };\nstruct spi_sequence_s { uint32_t dev; uint8_t mode, nbits, ntrans; uint32_t frequency, a, b, c, i; struct spi_trans_s *trans; };\n"
    } else { "#error unconsumed SPI helper must not compile\n" }).unwrap();
    let context = directory.join("native.json");
    write_json(
        &context,
        &json!({
            "schema":1, "target":target, "directory":directory, "include":include,
            "config_sha256":hash(&config).unwrap(),
            "cc":[find_program("cc").unwrap()], "ar":[find_program("ar").unwrap(), "rcs"],
            "cflags":["-std=c11", "-Wall", "-Wextra", "-Werror", "-I", include]
        }),
    )
    .unwrap();
    let mut archives = std::collections::BTreeSet::new();
    for (bus, package) in helpers {
        let (archive, sources) = prepared_resource::prepare(
            package,
            target,
            &context,
            &directory.join("prepared"),
            &std::env::var_os("PATH").unwrap(),
        )
        .unwrap();
        assert_eq!(
            archive.file_name().unwrap().to_str().unwrap(),
            format!("lib{bus}_native.a")
        );
        assert!(fs::metadata(&archive).unwrap().len() > 0);
        assert_eq!(sources.len(), 1);
        archives.insert(*bus);
    }
    assert_eq!(archives.len(), helpers.len());
}

#[test]
fn diagnostic_probes_select_the_app_only_for_diagnostic_profiles() {
    let fixture = Fixture::new(
        "[package.metadata.nxrs]\ndiagnostic-features=[\"probe\"]\n[features]\nprobe=[]\n",
    );
    nxrs_build::build::App::load(&fixture.manifest(), None).unwrap();
    fixture.lock();
    for diagnostics in [false, true] {
        let mut build = fixture.build();
        let profile = Profile::from_data(json!({"build":{"diagnostics":diagnostics}}), vec![]);
        let selection = cargo_graph::resolve(&mut build, &profile).unwrap();
        assert_eq!(
            selection.diagnostic_features,
            if diagnostics { vec!["probe"] } else { vec![] }
        );
        let (_, _, features) = selection
            .path_packages()
            .find(|(identity, _, _)| identity.starts_with("consumer v"))
            .unwrap();
        assert_eq!(features.contains("probe"), diagnostics);
        succeeded(&mut build);
    }
}

#[test]
fn diagnostic_probes_follow_consumed_renamed_capabilities_without_activating_optional_ones() {
    let fixture = Fixture::new("[dependencies]\nsensor={package=\"detector\",path=\"../../sdk/hal/detector\",optional=true}\n[features]\nwith-sensor=[\"dep:sensor\"]\n");
    fixture.write("sdk/hal/detector/Cargo.toml", "[package]\nname=\"detector\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[package.metadata.nxrs]\ndiagnostic-features=[\"probe\"]\n[features]\nprobe=[]\n");
    fixture.write("sdk/hal/detector/src/lib.rs", "pub fn sensor() {}\n");
    fixture.lock();
    let diagnostic = Profile::from_data(json!({"build":{"diagnostics":true}}), vec![]);
    let mut absent = fixture.build();
    let selection = cargo_graph::resolve(&mut absent, &diagnostic).unwrap();
    assert!(!contains(&selection, "detector"));
    assert!(selection.diagnostic_features.is_empty());
    let mut active = fixture.build();
    active.args(["--features", "with-sensor"]);
    let selection = cargo_graph::resolve(&mut active, &diagnostic).unwrap();
    assert_eq!(selection.diagnostic_features, ["sensor?/probe"]);
    succeeded(&mut active);
    let ordinary = Profile::from_data(json!({}), vec![]);
    let mut active = fixture.build();
    active.args(["--features", "with-sensor"]);
    assert!(cargo_graph::resolve(&mut active, &ordinary)
        .unwrap()
        .diagnostic_features
        .is_empty());
}

#[test]
fn diagnostic_probes_follow_real_composition_in_a_detached_consumer() {
    let composition = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../platform/device")
        .canonicalize()
        .unwrap();
    let fixture = Fixture::new(&format!(
        r#"
[dependencies]
catalogue = {{ package = "device", path = {}, optional = true }}
[features]
catalogue-only = ["dep:catalogue"]
with-gnss = ["dep:catalogue", "catalogue/gnss"]
with-imu = ["dep:catalogue", "catalogue/imu"]
"#,
        serde_json::to_string(&composition).unwrap()
    ));
    fixture.write(
        "consumer/app/src/main.rs",
        r#"fn main() {
    #[cfg(feature = "with-gnss")]
    let _ = catalogue::gnss::primary_gnss();
    #[cfg(feature = "with-imu")]
    let _ = catalogue::imu();
}
"#,
    );
    fixture.lock();
    for (features, diagnostics, imu, gnss) in [
        ("with-gnss", true, false, true),
        ("", true, false, false),
        ("catalogue-only", true, false, false),
        ("with-gnss", false, false, true),
        ("with-imu", true, true, false),
        ("with-gnss,with-imu", true, true, true),
    ] {
        let mut build = fixture.build();
        // This fixture qualifies Cargo forwarding and the real portable modules;
        // a developer's current target profile must not select native providers.
        build
            .env_remove("NXRS_PLATFORM")
            .env_remove("NXRS_RESOLVED_PROFILE")
            .env("CARGO_BUILD_JOBS", "1");
        if !features.is_empty() {
            build.args(["--features", features]);
        }
        let profile = Profile::from_data(json!({"build":{"diagnostics":diagnostics}}), vec![]);
        let selection = cargo_graph::resolve(&mut build, &profile)
            .unwrap_or_else(|error| panic!("{features}, diagnostics={diagnostics}: {error}"));
        assert_eq!(contains(&selection, "imu"), imu, "{features}");
        assert_eq!(contains(&selection, "gnss"), gnss, "{features}");
        assert_eq!(
            contains(&selection, "messaging"),
            imu || gnss,
            "{features}"
        );
        assert_eq!(
            selection.diagnostic_features,
            if diagnostics && !features.is_empty() {
                vec!["catalogue?/probe"]
            } else {
                vec![]
            },
            "{features}"
        );
        for (identity, _, selected) in selection.path_packages() {
            if ["device", "imu", "gnss", "acquisition"]
                .iter()
                .any(|name| identity.starts_with(&format!("{name} v")))
            {
                assert_eq!(selected.contains("probe"), diagnostics, "{identity}");
            }
            if identity.starts_with("messaging v") {
                assert_eq!(
                    selected.iter().map(String::as_str).collect::<Vec<_>>(),
                    ["channels", "latest"],
                    "{identity}: {selected:?}"
                );
            }
        }
        succeeded(&mut build);
    }
}

#[test]
fn diagnostics_recheck_new_requirements_after_cargo_feature_forwarding() {
    let fixture = Fixture::new("[dependencies]\ncatalogue={path=\"../../sdk/catalogue\"}\n");
    fixture.write(
        "sdk/Cargo.toml",
        "[workspace]\nmembers=[\"catalogue\",\"capture-backend\"]\nresolver=\"2\"\n",
    );
    fixture.write(
        "sdk/catalogue/Cargo.toml",
        r#"[package]
name = "catalogue"
version = "0.1.0"
edition = "2021"
[package.metadata.nxrs]
diagnostic-features = ["probe"]
[features]
probe = ["dep:capture-backend"]
[dependencies]
capture-backend = { path = "../capture-backend", optional = true }
"#,
    );
    fixture.write("sdk/catalogue/src/lib.rs", "");
    fixture.write(
        "sdk/capture-backend/Cargo.toml",
        r#"[package]
name = "capture-backend"
version = "0.1.0"
edition = "2021"
[package.metadata.nxrs]
diagnostic-features = ["probe"]
[features]
probe = []
"#,
    );
    fixture.write("sdk/capture-backend/src/lib.rs", "");
    fixture.lock();
    let profile = Profile::from_data(json!({"build":{"diagnostics":true}}), vec![]);
    let mut build = fixture.build();
    let before: Vec<_> = build.get_args().map(ToOwned::to_owned).collect();
    let error = cargo_graph::resolve(&mut build, &profile).unwrap_err();
    assert!(error.contains("capture-backend"), "{error}");
    assert!(error.contains("forward"), "{error}");
    assert_eq!(
        before,
        build.get_args().map(ToOwned::to_owned).collect::<Vec<_>>()
    );
}

#[test]
fn profile_selects_only_bound_connectivity_adapters() {
    let fixture = Fixture::new(
        "[dependencies]\nnetwork={package=\"detection-service\",path=\"../../sdk/service\"}\n",
    );
    fixture.write(
        "sdk/service/Cargo.toml",
        r#"
[package]
name = "detection-service"
version = "0.1.0"
edition = "2024"
[package.metadata.nxrs.profile-features]
wifi = { feature = "station", consumer-feature = "ip" }
cellular = { feature = "modem", consumer-feature = "ip" }
[features]
default = ["ip"]
ip = []
station = ["ip", "dep:wifi"]
modem = ["ip", "dep:modem"]
[dependencies]
wifi = { package = "wifi-adapter", path = "../wifi", optional = true }
modem = { package = "cellular-adapter", path = "../modem", optional = true }
"#,
    );
    for (dir, package) in [("wifi", "wifi-adapter"), ("modem", "cellular-adapter")] {
        fixture.write(
            &format!("sdk/{dir}/Cargo.toml"),
            &format!("[package]\nname=\"{package}\"\nversion=\"0.1.0\"\nedition=\"2024\"\n"),
        );
        fixture.write(&format!("sdk/{dir}/src/lib.rs"), "");
    }
    fixture.write(
        "sdk/Cargo.toml",
        "[workspace]\nmembers=[\"service\",\"wifi\",\"modem\"]\nresolver=\"2\"\n",
    );
    fixture.lock();
    for (wifi, modem) in [(false, false), (true, false), (false, true), (true, true)] {
        let profile = Profile::from_data(
            json!({"name":"fixture","hal":{"wifi":if wifi {"nuttx"} else {"none"},"cellular":if modem {"nuttx"} else {"none"}}}),
            vec![],
        );
        let selection = cargo_graph::resolve(&mut fixture.build(), &profile).unwrap();
        assert_eq!(contains(&selection, "wifi-adapter"), wifi);
        assert_eq!(contains(&selection, "cellular-adapter"), modem);
        assert_eq!(
            selection.capability_features.len(),
            usize::from(wifi) + usize::from(modem)
        );
    }
    fixture.write(
        "consumer/app/Cargo.toml",
        "[package]\nname=\"consumer\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\nnetwork={package=\"detection-service\",path=\"../../sdk/service\",default-features=false}\n",
    );
    let all = Profile::from_data(
        json!({"name":"fixture","hal":{"wifi":"nuttx","cellular":"nuttx"}}),
        vec![],
    );
    let selection = cargo_graph::resolve(&mut fixture.build(), &all).unwrap();
    assert!(selection.capability_features.is_empty());
    assert!(!contains(&selection, "wifi-adapter"));
    assert!(!contains(&selection, "cellular-adapter"));
    let unbound = Profile::from_data(json!({"name":"fixture","hal":{}}), vec![]);
    let mut build = fixture.build();
    build.args(["--features", "network/station"]);
    assert!(cargo_graph::resolve(&mut build, &unbound).is_err());
}
