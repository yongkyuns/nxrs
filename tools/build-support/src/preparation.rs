//! Package-owned declarative configuration, independent of Cargo's environment.
use crate::{
    bindings::{device_capabilities, Package},
    configuration, hash_bytes,
    profile::Profile,
    Result, TempDir,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod construction;

pub const ENVIRONMENT: &str = "NXRS_PREPARED_CONFIGURATION";

/// Generate the selected provider's configuration and return every source input.
///
/// The caller supplies an owned build-output directory and validates the complete
/// compiler target before invoking this OS-specific preparation. This function
/// does not read process environment variables, emit Cargo directives, compile
/// native helpers, or select dependencies.
pub fn prepare_package(
    directory: &Path,
    capability: &str,
    profile: &Profile,
    os: &str,
    out: &Path,
) -> Result<Vec<PathBuf>> {
    let package = Package::load_capability(directory, capability)?;
    let generated = render(&package, capability, profile, os)?;
    publish(
        out,
        &format!("{}-{capability}", package.name),
        generated
            .as_ref()
            .map(|(file, source)| (file.as_str(), source.as_str())),
    )?;
    Ok(inputs(&package, profile))
}

fn inputs(package: &Package, profile: &Profile) -> Vec<PathBuf> {
    let mut inputs: Vec<_> = package.inputs().map(|input| input.path.clone()).collect();
    inputs.extend(profile.watch_paths().cloned());
    inputs.sort();
    inputs.dedup();
    inputs
}

fn render(
    package: &Package,
    capability: &str,
    profile: &Profile,
    os: &str,
) -> Result<Option<(String, String)>> {
    profile.validate_target(os)?;
    let name = &package.name;
    let provider = profile.binding(capability);
    if os != "nuttx" || provider != os {
        return Ok(None);
    }
    let expected = profile
        .catalogs()
        .package(capability)
        .ok_or_else(|| format!("profile has no declared package bindings for {capability}"))?;
    if !same_declarations(package, expected)? {
        return Err(format!(
            "configuration inputs for {name} differ from the resolved profile; use matching package binding catalogs"
        ));
    }

    let sensor = if capability == "camera" {
        profile.camera_sensor()?.map(|(driver, implementation, frequency)| {
            format!("::camera::native_sensor_factory!(::{}::{}<::i2c::Controller>, ::i2c::Controller, {frequency});\n", driver.replace('-', "_"), implementation)
        }).unwrap_or_default()
    } else {
        String::new()
    };
    let composition = match profile.composition()? {
        Some(composition) => composition,
        // Existing native profiles can acquire their default endpoint without a
        // composition header. Authored aliases still require version 1.
        None if crate::composition::NATIVE_CAPABILITIES.contains(&capability) => {
            return Ok(Some((
                format!("{capability}_config.rs"),
                format!(
                    "{sensor}/// Default named devices selected by the native profile.\npub mod devices {{ pub use ::{capability}::construction::devices::{{{capability}, primary_{capability}}}; }}\n"
                ),
            )));
        }
        None => {
            return Err(format!(
                "{name}/{provider} configuration requires a composition"
            ))
        }
    };
    let source = if let Some(playback) = profile
        .playback()
        .filter(|_| ["imu", "gnss"].contains(&capability))
    {
        configuration::render_playback_instances(
            &composition,
            profile.catalogs(),
            capability,
            playback,
        )?
    } else {
        configuration::render_instances(&composition, profile.catalogs(), capability)?
    };
    Ok(Some((format!("{capability}_config.rs"), sensor + &source)))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Prepared {
    identity: String,
    output: Option<Generated>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generated {
    file: String,
    sha256: String,
}

fn identity(
    directory: &Path,
    package: &Package,
    capability: &str,
    profile: &Profile,
    target: &str,
    os: &str,
) -> Result<String> {
    profile.validate_cargo_target(target, os)?;
    let generator = hash_bytes(
        concat!(
            env!("CARGO_PKG_VERSION"),
            include_str!("preparation.rs"),
            include_str!("configuration.rs"),
            include_str!("bindings.rs"),
            include_str!("composition.rs"),
            include_str!("profile.rs"),
            include_str!("playback.rs"),
            include_str!("nuttx_resources.rs"),
        )
        .as_bytes(),
    );
    let sources: Vec<_> = package
        .inputs()
        .map(|input| (&input.path, &input.sha256))
        .collect();
    Ok(hash_bytes(
        &serde_json::to_vec(&(
            directory,
            capability,
            sources,
            profile.json()?,
            target,
            os,
            generator,
        ))
        .map_err(|error| error.to_string())?,
    ))
}

/// Check selected production consumers, render their catalogues and publish an
/// immutable handoff. Pass Cargo's normal dependency graph, without build or dev
/// dependencies; host generators and explicit qualification are separate callers.
pub fn prepare_consumers<'a>(
    consumers: impl IntoIterator<Item = (&'a Path, &'a BTreeSet<String>)>,
    profile: &Profile,
    target: &str,
    os: &str,
    out: &Path,
) -> Result<Option<PathBuf>> {
    let out = std::path::absolute(out).map_err(|error| error.to_string())?;
    reject_symlink(&out)?;
    let mut selected = BTreeMap::new();
    for (directory, features) in consumers {
        let directory = directory
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let manifest = crate::profile::manifest(&directory.join("Cargo.toml"))?;
        if !construction_owner(&directory, &manifest, profile)? {
            construction::check(&directory, &manifest, &out)?;
        }
        let Some(declarations) = device_capabilities(&manifest)? else {
            continue;
        };
        if profile.playback().is_some()
            && declarations
                .iter()
                .any(|capability| ["imu", "gnss"].contains(capability))
            && (!features.contains("imu") || !features.contains("gnss"))
        {
            return Err("playback requires the product to consume both IMU and GNSS from its shared catalogue".into());
        }
        let mut capabilities = BTreeMap::new();
        for capability in declarations
            .into_iter()
            .filter(|name| features.contains(*name))
        {
            let package = Package::load_capability(&directory, capability)?;
            let identity = identity(&directory, &package, capability, profile, target, os)?;
            let generated = render(&package, capability, profile, os)?;
            let output = if let Some((name, source)) = generated {
                let bucket = out.join(&identity);
                reject_symlink(&bucket)?;
                let path = bucket.join(&name);
                reject_symlink(&path)?;
                fs::create_dir_all(&bucket).map_err(|error| error.to_string())?;
                write_if_changed(&path, &source)?;
                Some(Generated {
                    file: name,
                    sha256: hash_bytes(source.as_bytes()),
                })
            } else {
                None
            };
            capabilities.insert(capability.to_owned(), Prepared { identity, output });
        }
        if !capabilities.is_empty() {
            selected.insert(directory, capabilities);
        }
    }
    if selected.is_empty() {
        return Ok(None);
    }
    let text = serde_json::to_string(&selected).map_err(|error| error.to_string())?;
    fs::create_dir_all(&out).map_err(|error| error.to_string())?;
    let path = out.join(format!("{}.json", hash_bytes(text.as_bytes())));
    reject_symlink(&path)?;
    write_if_changed(&path, &text)?;
    Ok(Some(path))
}

fn construction_owner(
    directory: &Path,
    manifest: &serde_json::Value,
    profile: &Profile,
) -> Result<bool> {
    // Explicit qualification can construct recorded devices without a physical catalogue.
    if manifest.pointer("/package/metadata/nxrs/qualification-only")
        == Some(&serde_json::Value::Bool(true))
        && profile
            .composition()?
            .is_some_and(|graph| graph.mode() == crate::composition::Mode::Qualification)
    {
        return Ok(true);
    }
    let name = manifest["package"]["name"].as_str().unwrap_or("");
    if manifest
        .pointer("/package/metadata/nxrs/kind")
        .and_then(serde_json::Value::as_str)
        == Some("capability")
        && crate::profile::CAPABILITIES.contains(&name)
    {
        // Preserve standalone and detached copies of the actual capability
        // packages. Merely adding HAL metadata to a consumer is not sufficient.
        return Ok(true);
    }
    for capability in device_capabilities(manifest)?.unwrap_or_default() {
        let Some(expected) = profile.consumer_catalogue(capability)? else {
            continue;
        };
        if name == expected.name
            && same_declarations(&Package::load_capability(directory, capability)?, &expected)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Validate the selected catalogue's inputs and copy its output into Cargo's OUT_DIR.
pub fn consume(
    path: &Path,
    directory: &Path,
    capability: &str,
    profile: &Profile,
    target: &str,
    os: &str,
    out: &Path,
) -> Result<Option<Vec<PathBuf>>> {
    if !path.is_absolute() {
        return Err("prepared configuration must use an absolute handoff path".into());
    }
    reject_symlink(path.parent().ok_or("configuration handoff has no parent")?)?;
    reject_symlink(path)?;
    let directory = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let text = crate::read(path)?;
    if path.file_stem().and_then(|name| name.to_str()) != Some(hash_bytes(text.as_bytes()).as_str())
    {
        return Err("prepared configuration handoff changed; rerun cargo nxrs build".into());
    }
    let mut selected: BTreeMap<PathBuf, BTreeMap<String, Prepared>> =
        serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let Some(prepared) = selected
        .get_mut(&directory)
        .and_then(|caps| caps.remove(capability))
    else {
        return Ok(None);
    };
    let package = Package::load_capability(&directory, capability)?;
    if prepared.identity != identity(&directory, &package, capability, profile, target, os)? {
        return Err("stale prepared configuration; rerun cargo nxrs build".into());
    }
    let mut inputs = inputs(&package, profile);
    inputs.push(path.to_path_buf());
    let generated = if let Some(generated) = &prepared.output {
        if !output_name(&generated.file) {
            return Err("invalid prepared configuration filename".into());
        }
        let source = path
            .parent()
            .ok_or("configuration handoff has no parent")?
            .join(&prepared.identity)
            .join(&generated.file);
        reject_symlink(source.parent().unwrap())?;
        reject_symlink(&source)?;
        let contents = crate::read(&source)?;
        if hash_bytes(contents.as_bytes()) != generated.sha256 {
            return Err("prepared configuration output changed; rerun cargo nxrs build".into());
        }
        inputs.push(source);
        Some((generated.file.as_str(), contents))
    } else {
        None
    };
    publish(
        out,
        &format!("{}-{capability}", package.name),
        generated
            .as_ref()
            .map(|(name, source)| (*name, source.as_str())),
    )?;
    Ok(Some(inputs))
}

fn reject_symlink(path: &Path) -> Result<()> {
    if path.is_symlink() {
        return Err(format!(
            "prepared configuration path must not be a symlink: {}",
            path.display()
        ));
    }
    Ok(())
}

/// Detached packages may adjust packaging/dependency metadata. Their declared
/// build data must still match the inputs against which the profile was resolved.
fn same_declarations(actual: &Package, expected: &Package) -> Result<bool> {
    Ok(actual.name == expected.name
        && actual.consumer_feature == expected.consumer_feature
        && actual.drivers == expected.drivers
        && actual.resource_features()? == expected.resource_features()?
        && actual
            .catalogs
            .iter()
            .map(|input| &input.sha256)
            .eq(expected.catalogs.iter().map(|input| &input.sha256)))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenOutput {
    version: u32,
    file: String,
}

fn output_name(name: &str) -> bool {
    name.len() > 3
        && name.ends_with(".rs")
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Keep cleanup limited to the one Rust file recorded for this package. Cargo's
/// OUT_DIR persists, so removing a binding must not leave an old include
/// available to an unchanged runtime source file.
fn publish(out: &Path, package: &str, generated: Option<(&str, &str)>) -> Result<()> {
    let receipt = out.join(format!("{package}.configuration.json"));
    let previous = match fs::read(&receipt) {
        Ok(bytes) => {
            let value: WrittenOutput = serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: {error}", receipt.display()))?;
            if value.version != 1 || !output_name(&value.file) {
                return Err(format!(
                    "invalid generated-output record {}",
                    receipt.display()
                ));
            }
            Some(value.file)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{}: {error}", receipt.display())),
    };
    if let Some((name, source)) = generated {
        if !output_name(name) {
            return Err("generated configuration output must be a Rust file basename".into());
        }
        fs::create_dir_all(out).map_err(|error| error.to_string())?;
        write_if_changed(&out.join(name), source)?;
    }
    let current = generated.map(|(name, _)| name);
    if let Some(previous) = previous.as_deref().filter(|name| Some(*name) != current) {
        crate::remove_file(&out.join(previous))?;
    }
    if let Some(file) = current {
        let value = WrittenOutput {
            version: 1,
            file: file.to_owned(),
        };
        let text = serde_json::to_string(&value).map_err(|error| error.to_string())? + "\n";
        write_if_changed(&receipt, &text)?;
    } else {
        crate::remove_file(&receipt)?;
    }
    Ok(())
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if fs::read(path).ok().as_deref() == Some(contents.as_bytes()) {
        return Ok(());
    }
    let parent = path.parent().ok_or("generated output has no parent")?;
    let temporary = TempDir::new(parent)?;
    let fresh = temporary.0.join("output");
    fs::write(&fresh, contents).map_err(|error| format!("{}: {error}", path.display()))?;
    fs::rename(fresh, path).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_qualification_can_construct_fixture_devices() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let profile = Profile::resolve(&root, "mps2-an521-tracker-replay").unwrap();
        let ordinary = Profile::resolve(&root, "mps2-an521-mock").unwrap();
        let manifest = serde_json::json!({
            "package": {
                "name": "test-fixture",
                "metadata": {"nxrs": {"qualification-only": true}}
            }
        });
        assert!(construction_owner(&root, &manifest, &profile).unwrap());
        assert!(!construction_owner(&root, &manifest, &ordinary).unwrap());
        let unmarked = serde_json::json!({"package": {"name": "test-fixture"}});
        assert!(!construction_owner(&root, &unmarked, &profile).unwrap());
    }

    #[test]
    fn construction_requires_the_selected_catalogue_not_just_its_metadata() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let profile = Profile::resolve(&root, "mock").unwrap();
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        let directory = temp.0.join("wiring");
        fs::create_dir_all(directory.join("src")).unwrap();
        fs::write(
            directory.join("Cargo.toml"),
            r#"
[package]
name = "external-wiring"
version = "0.1.0"
[package.metadata.nxrs]
device-capabilities = ["imu"]
[features]
imu = []
"#,
        )
        .unwrap();
        fs::write(
            directory.join("src/lib.rs"),
            "use motion::{construction::Instance};\n",
        )
        .unwrap();
        let features = BTreeSet::from(["imu".to_owned()]);
        let prepare = |profile: &Profile| {
            prepare_consumers(
                [(directory.as_path(), &features)],
                profile,
                "x86_64-unknown-linux-gnu",
                "linux",
                &temp.0.join("configuration"),
            )
        };
        let error = prepare(&profile).unwrap_err();
        assert!(
            error.contains("external-wiring uses the construction API"),
            "{error}"
        );

        let mut catalogues = crate::bindings::Catalogs::default();
        catalogues
            .insert("imu", Package::load_capability(&directory, "imu").unwrap())
            .unwrap();
        let selected = Profile::from_data_with_catalogs(profile.data, vec![], catalogues);
        assert!(prepare(&selected).unwrap().is_some());
    }

    #[test]
    fn detached_catalogues_must_preserve_resource_feature_declarations() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let profile = Profile::resolve(&root, "m5stack-cores3-gnss").unwrap();
        let expected = profile.catalogs().package("imu").unwrap();
        let original = render(expected, "imu", &profile, "nuttx").unwrap();
        let mut detached = expected.clone();

        // Packaging changes and table order do not alter the construction
        // contract; detached distributions can still adjust their manifests.
        detached.manifest.contents = detached
            .manifest
            .contents
            .replace(
                "[package]",
                "[package]\ndescription = 'Detached distribution'",
            )
            .replace(
                "i2c = \"i2c\", spi = \"spi\"",
                "spi = \"spi\", i2c = \"i2c\"",
            );
        assert_eq!(
            render(&detached, "imu", &profile, "nuttx").unwrap(),
            original
        );

        // Both feature names exist, so Cargo can accept the wrong selection.
        // Reject the mismatch before generating a factory for a missing bus.
        detached.manifest.contents = detached
            .manifest
            .contents
            .replace("i2c = \"i2c\"", "i2c = \"spi\"");
        assert!(render(&detached, "imu", &profile, "nuttx")
            .unwrap_err()
            .contains("differ from the resolved profile"));
    }

    #[test]
    fn prepared_handoff_checks_outputs_and_isolates_profile_switches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let directory = root.join("platform/device");
        let features = BTreeSet::from(["imu".into()]);
        let profile = Profile::resolve(&root, "m5stack-cores3-gnss").unwrap();
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        let cache = temp.0.join("configuration");
        let out = temp.0.join("cargo");
        let target = "xtensa-esp32s3-nuttx";
        let try_prepare = |profile: &Profile| {
            prepare_consumers(
                [(directory.as_path(), &features)],
                profile,
                target,
                "nuttx",
                &cache,
            )
        };
        let prepare = |profile: &Profile| try_prepare(profile).unwrap().unwrap();
        let apply = |path: &Path, profile: &Profile| {
            consume(path, &directory, "imu", profile, target, "nuttx", &out)
        };
        let handoff = prepare(&profile);
        let stamp = fs::metadata(&handoff).unwrap().modified().unwrap();
        assert_eq!(prepare(&profile), handoff);
        assert_eq!(fs::metadata(&handoff).unwrap().modified().unwrap(), stamp);
        assert!(
            consume(&handoff, &directory, "gnss", &profile, target, "nuttx", &out)
                .unwrap()
                .is_none()
        );
        let inputs = apply(&handoff, &profile).unwrap().unwrap();
        let generated = inputs
            .iter()
            .find(|path| {
                path.starts_with(&cache)
                    && path.extension().is_some_and(|extension| extension == "rs")
            })
            .unwrap();
        let expected = fs::read(out.join("imu_config.rs")).unwrap();
        assert_eq!(expected, fs::read(generated).unwrap());
        assert!(consume(
            &handoff,
            &directory,
            "imu",
            &profile,
            "wrong-nuttx",
            "nuttx",
            &out
        )
        .is_err());
        fs::write(generated, "corrupt generated output").unwrap();
        assert!(apply(&handoff, &profile)
            .unwrap_err()
            .contains("output changed"));
        assert_eq!(fs::read(out.join("imu_config.rs")).unwrap(), expected);
        assert_eq!(prepare(&profile), handoff);
        assert_eq!(fs::read(generated).unwrap(), expected);
        let unbound = Profile::resolve(&root, "esp32s3-camera-stream-mcuboot").unwrap();
        let disabled = prepare(&unbound);
        assert_ne!(disabled, handoff);
        assert!(apply(&handoff, &unbound)
            .unwrap_err()
            .contains("stale prepared"));
        apply(&disabled, &unbound).unwrap();
        assert!(!out.join("imu_config.rs").exists());
        apply(&handoff, &profile).unwrap();
        assert_eq!(fs::read(out.join("imu_config.rs")).unwrap(), expected);
        #[cfg(unix)]
        for location in [&cache, generated.parent().unwrap(), &handoff, generated] {
            let moved = temp.0.join("redirected");
            fs::rename(location, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, location).unwrap();
            assert!(try_prepare(&profile).unwrap_err().contains("symlink"));
            assert!(apply(&handoff, &profile).unwrap_err().contains("symlink"));
            fs::remove_file(location).unwrap();
            fs::rename(moved, location).unwrap();
        }
        fs::write(&handoff, "{}").unwrap();
        assert!(apply(&handoff, &profile)
            .unwrap_err()
            .contains("handoff changed"));
    }

    #[test]
    fn native_preparation_tracks_aliases_paths_and_consumed_features() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let directory = root.join("platform/device");
        for (capability, name, other) in [
            ("led", "esp32s3-userled", "display"),
            ("display", "m5stack-cores3-display", "led"),
            ("touch", "m5stack-cores3-dual-imu", "display"),
            ("audio", "esp32s3-camera-microphone", "display"),
            ("camera", "esp32s3-camera", "display"),
        ] {
            let mut profile = Profile::resolve(&root, name).unwrap();
            if profile.data.get("composition").is_none() {
                profile.data["composition"] = serde_json::json!({"version": 1, "mode": "hardware"});
            }
            profile.data["hal"][other] = serde_json::json!("nuttx");
            profile.data[other] = serde_json::json!({"device": format!("/dev/{other}")});
            profile.data["aliases"][format!("{capability}_status")] =
                serde_json::json!(capability);
            profile.load_catalogs(&root).unwrap();
            let temp = TempDir::new(&std::env::temp_dir()).unwrap();
            let cache = temp.0.join("configuration");
            let out = temp.0.join("cargo");
            let target = "xtensa-esp32s3-nuttx";
            let features = BTreeSet::from([capability.into()]);
            let prepare = |profile: &Profile| {
                prepare_consumers(
                    [(directory.as_path(), &features)],
                    profile,
                    target,
                    "nuttx",
                    &cache,
                )
                .unwrap()
                .unwrap()
            };
            let apply = |path: &Path, profile: &Profile| {
                consume(path, &directory, capability, profile, target, "nuttx", &out)
            };
            assert!(profile.driver_features(capability).unwrap().is_empty());
            assert!(prepare_consumers(
                [(directory.as_path(), &BTreeSet::new())],
                &profile,
                target,
                "nuttx",
                &cache,
            )
            .unwrap()
            .is_none());
            let first = prepare(&profile);
            apply(&first, &profile).unwrap().unwrap();
            let output = out.join(format!("{capability}_config.rs"));
            let original = fs::read_to_string(&output).unwrap();
            assert!(original.contains("as r#status;"));
            assert!(
                consume(&first, &directory, other, &profile, target, "nuttx", &out)
                    .unwrap()
                    .is_none()
            );
            assert!(!out.join(format!("{other}_config.rs")).exists());

            profile.data["aliases"]
                .as_object_mut()
                .unwrap()
                .remove(&format!("{capability}_status"));
            profile.data["aliases"][format!("{capability}_indicator")] =
                serde_json::json!(capability);
            let aliases = prepare(&profile);
            assert_ne!(aliases, first);
            assert!(apply(&first, &profile)
                .unwrap_err()
                .contains("stale prepared"));
            apply(&aliases, &profile).unwrap().unwrap();
            let changed = fs::read_to_string(&output).unwrap();
            assert!(changed.contains("as r#indicator;") && !changed.contains("as r#status;"));

            if capability == "audio" {
                profile.data[capability]["slot"] = serde_json::json!("right");
            } else {
                profile.data[capability]["device"] =
                    serde_json::json!(format!("/dev/another-{capability}"));
            }
            let path_changed = prepare(&profile);
            assert_ne!(path_changed, aliases);
            assert!(apply(&aliases, &profile)
                .unwrap_err()
                .contains("stale prepared"));
            apply(&path_changed, &profile).unwrap().unwrap();
            assert_eq!(fs::read_to_string(&output).unwrap(), changed);

            for key in ["composition", "resources", "devices", "aliases"] {
                profile.data.as_object_mut().unwrap().remove(key);
            }
            // Sensor composition still requires version 1. Check the native
            // defaults after removing those independent sensor bindings.
            for sensor in ["imu", "gnss", "battery"] {
                profile.data["hal"].as_object_mut().unwrap().remove(sensor);
                profile.data.as_object_mut().unwrap().remove(sensor);
            }
            let default = prepare(&profile);
            apply(&default, &profile).unwrap().unwrap();
            assert_eq!(fs::read_to_string(&output).unwrap(), format!(
                "/// Default named devices selected by the native profile.\npub mod devices {{ pub use ::{capability}::construction::devices::{{{capability}, primary_{capability}}}; }}\n"
            ));
            profile.data["aliases"] =
                serde_json::json!({(format!("{capability}_status")): capability});
            assert!(prepare_consumers(
                [(directory.as_path(), &features)],
                &profile,
                target,
                "nuttx",
                &cache,
            )
            .unwrap_err()
            .contains("version header"));

            profile.data.as_object_mut().unwrap().remove("aliases");
            profile.data["hal"][capability] = serde_json::json!("none");
            profile.data.as_object_mut().unwrap().remove(capability);
            let disabled = prepare(&profile);
            apply(&disabled, &profile).unwrap().unwrap();
            assert!(!output.exists());
            profile.data["hal"]
                .as_object_mut()
                .unwrap()
                .remove(capability);
            profile.load_catalogs(&root).unwrap();
            let unbound = prepare(&profile);
            apply(&unbound, &profile).unwrap().unwrap();
            assert!(!output.exists());
        }
    }

    #[test]
    fn output_rename_and_removal_cannot_reuse_stale_configuration() {
        let temporary = TempDir::new(&std::env::temp_dir()).unwrap();
        let out = temporary.0.join("generated");
        publish(
            &out,
            "nxrs-fixture",
            Some(("first.rs", "const VALUE: u32 = 1;\n")),
        )
        .unwrap();
        fs::write(out.join("helper.a"), "native archive").unwrap();
        fs::write(out.join("unrelated.rs"), "other generator").unwrap();
        let modified = fs::metadata(out.join("first.rs"))
            .unwrap()
            .modified()
            .unwrap();
        publish(
            &out,
            "nxrs-fixture",
            Some(("first.rs", "const VALUE: u32 = 1;\n")),
        )
        .unwrap();
        assert_eq!(
            modified,
            fs::metadata(out.join("first.rs"))
                .unwrap()
                .modified()
                .unwrap()
        );

        publish(
            &out,
            "nxrs-fixture",
            Some(("second.rs", "const VALUE: u32 = 2;\n")),
        )
        .unwrap();
        assert!(!out.join("first.rs").exists());
        assert_eq!(
            fs::read_to_string(out.join("second.rs")).unwrap(),
            "const VALUE: u32 = 2;\n"
        );
        publish(&out, "nxrs-fixture", None).unwrap();
        assert!(!out.join("second.rs").exists());
        assert!(!out.join("nxrs-fixture.configuration.json").exists());
        assert_eq!(
            fs::read_to_string(out.join("helper.a")).unwrap(),
            "native archive"
        );
        assert_eq!(
            fs::read_to_string(out.join("unrelated.rs")).unwrap(),
            "other generator"
        );
    }

    #[test]
    fn an_invalid_output_record_cannot_remove_another_file() {
        let temporary = TempDir::new(&std::env::temp_dir()).unwrap();
        let out = temporary.0.join("generated");
        fs::create_dir(&out).unwrap();
        let other = temporary.0.join("other.rs");
        fs::write(&other, "keep").unwrap();
        fs::write(
            out.join("nxrs-fixture.configuration.json"),
            r#"{"version":1,"file":"../other.rs"}"#,
        )
        .unwrap();
        assert!(publish(&out, "nxrs-fixture", Some(("new.rs", "unused"))).is_err());
        assert!(!out.join("new.rs").exists());
        assert_eq!(fs::read_to_string(&other).unwrap(), "keep");
    }
}
