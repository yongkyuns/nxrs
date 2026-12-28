//! Compile generated catalogues against the real portable HAL constructors.
//! The host fixture includes the production catalogue modules explicitly; it
//! does not select a NuttX provider or qualify native execution.
use nxrs_build::{TempDir, profile::Profile};
use nxrs_build_support::preparation;
use std::{fs, path::Path, process::Command};

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8(output.stdout).unwrap()
}

fn recording() -> Vec<u8> {
    let mut bytes = vec![0_u8; 64 + 28 + 64];
    bytes[..8].copy_from_slice(b"NXRSPL01");
    bytes[8..10].copy_from_slice(&1_u16.to_le_bytes());
    bytes[10..12].copy_from_slice(&64_u16.to_le_bytes());
    for (offset, value) in [
        (16, 1_u32),
        (20, 1),
        (24, 10_000),
        (28, 28),
        (32, 64),
        (36, 10_000),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[40..48].copy_from_slice(&1_000_000_u64.to_le_bytes());
    bytes[48..56].copy_from_slice(&64_u64.to_le_bytes());
    bytes[56..64].copy_from_slice(&92_u64.to_le_bytes());
    bytes[76..80].copy_from_slice(&(-9.80665_f32).to_le_bytes());
    for (offset, value) in [(96, 44.0_f64), (104, -76.0), (112, 30.0)] {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for offset in [132, 136, 140, 144, 148, 152] {
        bytes[offset..offset + 4].copy_from_slice(&1.0_f32.to_le_bytes());
    }
    bytes
}

#[test]
fn generated_catalogue_preserves_aliases_and_shares_one_clock_for_one_or_two_imus() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temporary = TempDir::new(&std::env::temp_dir()).unwrap();
    let fixture = &temporary.0;
    fs::create_dir(fixture.join("src")).unwrap();
    fs::write(fixture.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(fixture.join("recording.bin"), recording()).unwrap();
    let overlay = fixture.join("playback.toml");
    fs::write(&overlay, "[playback]\ndataset = 'recording.bin'\n").unwrap();
    fs::write(
        fixture.join("Cargo.toml"),
        format!(
            r#"
[package]
name = "playback-catalogue-test"
version = "0.0.0"
edition = "2021"
[dependencies]
nxrs-imu = {{ path = {:?}, features = ["playback"] }}
nxrs-gnss = {{ path = {:?}, features = ["playback"] }}
nxrs-acquisition = {{ path = {:?}, features = ["playback"] }}
[workspace]
[profile.dev]
panic = "abort"
incremental = false
debug = 0
[profile.dev.package.nxrs-build-support]
opt-level = 2
[profile.dev.package.sha2]
opt-level = 3
"#,
            sdk.join("hal/imu"),
            sdk.join("hal/gnss"),
            sdk.join("shared/acquisition"),
        ),
    )
    .unwrap();
    fs::write(
        fixture.join("build.rs"),
        r#"
fn main() {
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for name in ["imu_config.rs", "gnss_config.rs"] {
        let input = std::path::Path::new("generated").join(name);
        println!("cargo:rerun-if-changed={}", input.display());
        std::fs::copy(input, output.join(name)).unwrap();
    }
}
"#,
    )
    .unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO"));
        command
            .current_dir(fixture)
            .env("CARGO_TARGET_DIR", sdk.join("target"))
            .env("NXRS_SDK_ROOT", &sdk)
            .env("NXRS_PLATFORM", "mock")
            .env_remove("NXRS_RESOLVED_PROFILE")
            .env_remove("NXRS_PREPARED_CONFIGURATION");
        command
    };
    run(command().args(["generate-lockfile", "--offline"]));
    for (profile_name, count, primary_id) in [
        ("m5stack-cores3-gnss", 1, "imu"),
        ("m5stack-cores3-dual-imu", 2, "onboard"),
    ] {
        let profile =
            Profile::resolve_with_overlays(&sdk, profile_name, &[overlay.clone()]).unwrap();
        for capability in ["imu", "gnss"] {
            preparation::prepare_package(
                &sdk.join("platform/device"),
                capability,
                &profile,
                "nuttx",
                &fixture.join("generated"),
            )
            .unwrap();
        }
        let source = format!(
            r#"
#[path = {:?}]
mod imu_factory;
#[path = {:?}]
mod gnss_factory;
use imu::{{Device as _, Session as _}};
use gnss::{{Device as _, Session as _}};
fn main() {{
    let primary = imu_factory::devices::primary_imu();
    let secondary = imu_factory::devices::secondary();
    let navigation = gnss_factory::devices::primary_gnss();
    assert_eq!(primary.id(), {primary_id:?});
    assert_eq!(primary as *const _ as *const (), imu_factory::devices::r#{primary_id}() as *const _ as *const ());
    assert_eq!(navigation as *const _ as *const (), gnss_factory::devices::navigation() as *const _ as *const ());
    let (send, receive) = std::sync::mpsc::channel();
    let primary_send = send.clone();
    let (mut primary_session, _) = primary.open(primary.default_config().unwrap(), move |event| {{
        match event {{
            imu::Event::Sample(sample) => primary_send.send((0, sample.sequence, sample.timestamp_us, sample.is_capture_time)).unwrap(),
            imu::Event::Temperature(_) => panic!("unexpected temperature"),
            imu::Event::Failed(error) => panic!("primary failed: {{error:?}}"),
        }}
        Ok(())
    }}).unwrap();
    let mut secondary_session = if {count} == 2 {{
        assert_ne!(primary as *const _ as *const (), secondary as *const _ as *const ());
        assert_eq!(secondary.id(), "imu");
        let secondary_send = send.clone();
        Some(secondary.open(secondary.default_config().unwrap(), move |event| {{
            match event {{
                imu::Event::Sample(sample) => secondary_send.send((1, sample.sequence, sample.timestamp_us, sample.is_capture_time)).unwrap(),
                imu::Event::Temperature(_) => panic!("unexpected temperature"),
                imu::Event::Failed(error) => panic!("secondary failed: {{error:?}}"),
            }}
            Ok(())
        }}).unwrap().0)
    }} else {{
        assert_eq!(secondary.default_config(), Err(imu::DeviceError::Unsupported));
        None
    }};
    let mut gnss_session = navigation.open(move |event| {{
        match event {{
            gnss::Event::Fix(fix) => send.send((2, fix.sequence, fix.timestamp_us, fix.is_capture_time)).unwrap(),
            gnss::Event::Failed(error) => panic!("GNSS failed: {{error:?}}"),
            other => panic!("unexpected playback GNSS event: {{other:?}}"),
        }}
        Ok(())
    }}).unwrap();
    let mut capture = std::collections::BTreeMap::new();
    for _ in 0..{count} + 1 {{
        let (lane, sequence, timestamp, is_capture) = receive.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        assert_eq!(sequence, 1);
        assert!(is_capture);
        assert!(capture.insert(lane, timestamp).is_none());
    }}
    assert_eq!(capture[&0], capture[&2]);
    if {count} == 2 {{ assert_eq!(capture[&0], capture[&1]); }}
    // join() requests stop, so first observe natural EOF from every owner.
    assert!(matches!(receive.recv_timeout(std::time::Duration::from_secs(3)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
    primary_session.join().unwrap();
    if let Some(session) = secondary_session.as_mut() {{ session.join().unwrap(); }}
    gnss_session.join().unwrap();
    println!("playback catalogue: imu_count={count}");
}}
"#,
            sdk.join("platform/device/src/playback/imu.rs"),
            sdk.join("platform/device/src/playback/gnss.rs"),
        );
        fs::write(fixture.join("src/main.rs"), source).unwrap();
        let output = run(command().args(["run", "--quiet", "--offline", "--locked", "-j2"]));
        assert!(output.contains(&format!("playback catalogue: imu_count={count}")));
    }
}
