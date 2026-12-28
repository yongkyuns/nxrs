//! One build-selected recording for the existing IMU and GNSS device catalogue.
use crate::{bindings::Catalogs, composition::Composition, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize)]
pub struct Playback {
    pub dataset: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    /// Independent device instances replay the same recorded IMU workload.
    pub imu_count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    dataset: String,
}

pub(crate) fn load(
    value: &Value,
    declared_in: &Path,
    graph: &Composition,
    catalogs: &Catalogs,
) -> Result<Playback> {
    let selection: Selection = serde_json::from_value(value.clone()).map_err(|error| {
        format!(
            "{}: invalid playback selection: {error}",
            declared_in.display()
        )
    })?;
    let relative = Path::new(&selection.dataset);
    if selection.dataset.is_empty()
        || selection.dataset.contains(['\0', '\r', '\n'])
        || !relative.is_relative()
    {
        return Err(format!(
            "{}: playback.dataset must be a relative file path",
            declared_in.display()
        ));
    }
    let dataset = declared_in
        .parent()
        .ok_or("playback selection has no directory")?
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("{}: playback.dataset: {error}", declared_in.display()))?;
    if dataset
        .to_str()
        .is_none_or(|value| value.contains(['\r', '\n']))
    {
        return Err("playback dataset needs a UTF-8 path without line breaks".into());
    }
    let imu_count = graph.devices_for(catalogs, "imu").count();
    if !(1..=2).contains(&imu_count) || graph.devices_for(catalogs, "gnss").count() != 1 {
        return Err("playback requires one or two configured IMUs and one GNSS device".into());
    }
    let imu = catalogs
        .package("imu")
        .ok_or("playback requires an IMU catalogue")?;
    let gnss = catalogs
        .package("gnss")
        .ok_or("playback requires a GNSS catalogue")?;
    if imu.manifest.path != gnss.manifest.path {
        return Err("playback requires IMU and GNSS in one shared device catalogue".into());
    }
    let mut file =
        File::open(&dataset).map_err(|error| format!("{}: {error}", dataset.display()))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("playback.dataset must be a regular recording file".into());
    }
    let mut header = [0_u8; 64];
    file.read_exact(&mut header)
        .map_err(|error| format!("{}: playback header: {error}", dataset.display()))?;
    validate_header(&header, metadata.len())
        .map_err(|error| format!("{}: {error}", dataset.display()))?;
    Ok(Playback {
        sha256: crate::hash(&dataset)?,
        dataset,
        bytes: metadata.len(),
        imu_count,
    })
}

/// Check framing before embedding. The HAL validates each timestamp and value
/// before emitting its record; build tools need no runtime acquisition dependency.
fn validate_header(header: &[u8; 64], bytes: u64) -> Result<()> {
    let u16_at = |at| u16::from_le_bytes(header[at..at + 2].try_into().unwrap());
    let u32_at = |at| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let u64_at = |at| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let imu_records = u64::from(u32_at(16));
    let gnss_records = u64::from(u32_at(20));
    let gnss_offset = 64 + imu_records * 28;
    if &header[..8] != b"NXRSPL01"
        || u16_at(8) != 1
        || u16_at(10) != 64
        || u32_at(12) != 0
        || imu_records == 0
        || gnss_records == 0
        || !(1..=1_000_000).contains(&u32_at(24))
        || u32_at(28) != 28
        || u32_at(32) != 64
        || u32_at(36) == 0
        || u64_at(48) != 64
        || u64_at(56) != gnss_offset
        || bytes != gnss_offset + gnss_records * 64
        || u64_at(40).checked_add(u64::from(u32_at(36))).is_none()
    {
        return Err("invalid NXRSPL01 recording header or length".into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture_bytes() -> Vec<u8> {
    let mut bytes = vec![0; 64 + 28 + 64];
    bytes[..8].copy_from_slice(b"NXRSPL01");
    bytes[8..10].copy_from_slice(&1_u16.to_le_bytes());
    bytes[10..12].copy_from_slice(&64_u16.to_le_bytes());
    bytes[16..20].copy_from_slice(&1_u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&1_u32.to_le_bytes());
    bytes[24..28].copy_from_slice(&10_000_u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&28_u32.to_le_bytes());
    bytes[32..36].copy_from_slice(&64_u32.to_le_bytes());
    bytes[36..40].copy_from_slice(&10_000_u32.to_le_bytes());
    bytes[48..56].copy_from_slice(&64_u64.to_le_bytes());
    bytes[56..64].copy_from_slice(&92_u64.to_le_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{preparation, profile::Profile, resolved, TempDir};
    use std::{collections::BTreeSet, fs};

    fn fixture() -> (PathBuf, TempDir, PathBuf) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        fs::write(temp.0.join("recording.bin"), fixture_bytes()).unwrap();
        let overlay = temp.0.join("playback.toml");
        fs::write(&overlay, "[playback]\ndataset = 'recording.bin'\n").unwrap();
        (root, temp, overlay)
    }

    #[test]
    fn overlay_keeps_device_identity_and_selects_recorded_inputs_without_sensor_drivers() {
        let (root, temp, overlay) = fixture();
        let physical = Profile::resolve(&root, "m5stack-cores3-dual-imu").unwrap();
        let profile =
            Profile::resolve_with_overlays(&root, physical.name(), &[overlay.clone()]).unwrap();
        let playback = profile.playback().unwrap();
        assert_eq!(playback.imu_count, 2);
        let dataset = temp.0.join("recording.bin").canonicalize().unwrap();
        assert_eq!(playback.dataset, dataset);
        assert_eq!(profile.binding("imu"), "nuttx");
        assert_eq!(profile.binding("gnss"), "nuttx");
        assert_eq!(
            profile.composition().unwrap(),
            physical.composition().unwrap()
        );
        assert_eq!(
            profile.driver_features("imu").unwrap(),
            BTreeSet::from(["playback".into()])
        );
        assert_eq!(
            profile.driver_features("gnss").unwrap(),
            BTreeSet::from(["playback".into()])
        );
        assert_eq!(
            profile.driver_features("battery").unwrap(),
            physical.driver_features("battery").unwrap()
        );
        assert!(profile.watch_paths().any(|path| path == &playback.dataset));
        let overlay = overlay.canonicalize().unwrap();
        assert_eq!(
            profile.source_of("playback.dataset"),
            Some(overlay.as_path())
        );

        let output = temp.0.join("generated");
        for capability in ["imu", "gnss"] {
            preparation::prepare_package(
                &root.join("platform/device"),
                capability,
                &profile,
                "nuttx",
                &output,
            )
            .unwrap();
        }
        let imu = fs::read_to_string(output.join("imu_config.rs")).unwrap();
        let gnss = fs::read_to_string(output.join("gnss_config.rs")).unwrap();
        assert_eq!(imu.matches("static PLAYBACK").count(), 1);
        assert_eq!(imu.matches("include_bytes!").count(), 1);
        assert!(!gnss.contains("include_bytes!"));
        assert!(imu.contains("declare_device!(PRIMARY_DEVICE, \"onboard\", 0)"));
        assert!(imu.contains("declare_device!(DEVICE_1, \"imu\", 1)"));
        assert!(imu.contains("pub fn r#primary_imu()"));
        assert!(imu.contains("pub fn r#secondary()"));
        assert!(gnss.contains("declare_device!(PRIMARY_DEVICE, \"navigation\")"));
        assert!(!imu.contains("Bmi270"));
        assert!(!gnss.contains("NeoM9n"));
        assert_eq!(
            profile.json().unwrap()["resolved-playback"]["sha256"],
            playback.sha256
        );
    }

    #[test]
    fn changing_recorded_values_invalidates_profile_and_prepared_configuration_receipts() {
        let (root, temp, overlay) = fixture();
        let profile =
            Profile::resolve_with_overlays(&root, "m5stack-cores3-dual-imu", &[overlay.clone()])
                .unwrap();
        let receipt = temp.0.join("profile.json");
        let target = "xtensa-esp32s3-nuttx";
        resolved::write(&receipt, &root, &profile, target, "nuttx").unwrap();
        let features = BTreeSet::from(["imu".into(), "gnss".into(), "playback".into()]);
        let directory = root.join("platform/device");
        let handoff = preparation::prepare_consumers(
            [(directory.as_path(), &features)],
            &profile,
            target,
            "nuttx",
            &temp.0.join("prepared"),
        )
        .unwrap()
        .unwrap();
        preparation::consume(
            &handoff,
            &directory,
            "imu",
            &profile,
            target,
            "nuttx",
            &temp.0.join("cargo"),
        )
        .unwrap();

        // Same pathname, length and header; only one recorded measurement changes.
        let mut changed = fixture_bytes();
        *changed.last_mut().unwrap() = 1;
        fs::write(temp.0.join("recording.bin"), changed).unwrap();
        let updated = Profile::resolve_with_overlays(&root, profile.name(), &[overlay]).unwrap();
        assert_ne!(profile.input_fingerprint(), updated.input_fingerprint());
        assert_ne!(
            profile.playback().unwrap().sha256,
            updated.playback().unwrap().sha256
        );
        assert!(
            resolved::load(&receipt, &root, Some(profile.name()), target, "nuttx")
                .unwrap_err()
                .contains("stale")
        );
        assert!(preparation::consume(
            &handoff,
            &directory,
            "imu",
            &updated,
            target,
            "nuttx",
            &temp.0.join("changed")
        )
        .unwrap_err()
        .contains("stale prepared"));
    }

    #[test]
    fn a_single_imu_keeps_the_unavailable_secondary_and_requires_both_consumers() {
        let (root, temp, overlay) = fixture();
        let profile =
            Profile::resolve_with_overlays(&root, "m5stack-cores3-gnss", &[overlay]).unwrap();
        assert_eq!(profile.playback().unwrap().imu_count, 1);
        let directory = root.join("platform/device");
        let output = temp.0.join("generated");
        preparation::prepare_package(&directory, "imu", &profile, "nuttx", &output).unwrap();
        let imu = fs::read_to_string(output.join("imu_config.rs")).unwrap();
        assert!(imu.contains("pub use super::unavailable_secondary as secondary"));
        for features in [
            BTreeSet::from(["imu".into()]),
            BTreeSet::from(["gnss".into()]),
        ] {
            let error = preparation::prepare_consumers(
                [(directory.as_path(), &features)],
                &profile,
                "xtensa-esp32s3-nuttx",
                "nuttx",
                &temp.0.join("prepared"),
            )
            .unwrap_err();
            assert!(error.contains("consume both IMU and GNSS"), "{error}");
        }
    }

    #[test]
    fn recording_selection_rejects_unknown_controls_and_invalid_framing() {
        let (root, temp, overlay) = fixture();
        let resolve =
            || Profile::resolve_with_overlays(&root, "m5stack-cores3-gnss", &[overlay.clone()]);
        fs::write(
            &overlay,
            "[playback]\ndataset = 'recording.bin'\nspeed = 2\n",
        )
        .unwrap();
        assert!(resolve().unwrap_err().contains("playback.speed"));
        fs::write(&overlay, "[playback]\ndataset = 'missing.bin'\n").unwrap();
        assert!(resolve().unwrap_err().contains("playback.dataset"));
        fs::write(&overlay, "[playback]\ndataset = 'recording.bin'\n").unwrap();
        let original = fixture_bytes();
        for changed in [
            original[..63].to_vec(),
            original[..original.len() - 1].to_vec(),
            [original.clone(), vec![0]].concat(),
        ] {
            fs::write(temp.0.join("recording.bin"), changed).unwrap();
            assert!(resolve().is_err());
        }
        let mut slow = original.clone();
        slow[24..28].copy_from_slice(&1_000_001_u32.to_le_bytes());
        fs::write(temp.0.join("recording.bin"), slow).unwrap();
        assert!(resolve().is_err());
        let mut overflow = original;
        overflow[40..48].copy_from_slice(&u64::MAX.to_le_bytes());
        fs::write(temp.0.join("recording.bin"), overflow).unwrap();
        assert!(resolve().is_err());
    }
}
