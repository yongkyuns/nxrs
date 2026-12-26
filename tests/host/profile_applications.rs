//! Real application/profile checks for the public build frontend.
use super::{failure, frontend, success};
use nxrs_build::TempDir;
use serde_json::Value;
use std::{env, fs, path::Path};

#[test]
fn real_application_profile_plans() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let out = outside.0.join("firmware");
    for (manifest, package, profiles) in [
        (
            "app/event-demo/Cargo.toml",
            "nxrs-event-demo",
            &[
                "mock",
                "simulation",
                "m5stack-cores3-gnss",
                "esp32s3-qemu-mock",
                "pico2-mock",
            ][..],
        ),
        (
            "app/motion-tracker/Cargo.toml",
            "nxrs-motion-tracker",
            &[
                "mock",
                "m5stack-cores3-dual-imu",
                "m5stack-cores3-stamp-catm",
                "esp32s3-qemu-tracker-upload",
            ][..],
        ),
        (
            "website/examples/pulse-controller/Cargo.toml",
            "nxrs-pulse-controller",
            &["mock", "wroom-pulse", "pico2w-pulse"][..],
        ),
        (
            "app/home-cam/Cargo.toml",
            "nxrs-home-cam",
            &["esp32s3-camera-stream-startup"][..],
        ),
        (
            "tests/browser-threads/Cargo.toml",
            "nxrs-browser-threads",
            &["web"][..],
        ),
    ] {
        for profile in profiles {
            let plan: Value = serde_json::from_str(&success(frontend(
                &root,
                &outside.0,
                &[
                    "build",
                    "--manifest-path",
                    manifest,
                    "--profile",
                    profile,
                    "--out",
                    out.to_str().unwrap(),
                    "--dry-run",
                ],
            )))
            .unwrap();
            assert_eq!(plan["deployment"]["app_package"], package);
            let backend = match *profile {
                "mock" | "simulation" => env::consts::OS,
                "web" => "emscripten",
                _ => "nuttx",
            };
            assert_eq!(plan["backend"], backend, "{manifest}: {profile}");
        }
    }
    for (manifest, selector, profile, missing) in [
        ("app/event-demo/Cargo.toml", "--profile", "host-imu", "gnss"),
        (
            "app/motion-tracker/Cargo.toml",
            "--profile",
            "host-imu",
            "gnss",
        ),
        (
            "app/motion-tracker/Cargo.toml",
            "--platform",
            "wroom",
            "imu",
        ),
        (
            "app/motion-tracker/Cargo.toml",
            "--platform",
            "pico2w",
            "imu",
        ),
        (
            "app/motion-tracker/Cargo.toml",
            "--platform",
            env::consts::OS,
            "imu",
        ),
        ("app/motion-tracker/Cargo.toml", "--platform", "web", "imu"),
        (
            "website/examples/pulse-controller/Cargo.toml",
            "--profile",
            "m5stack-cores3-gnss",
            "pulse",
        ),
        (
            "website/examples/pulse-controller/Cargo.toml",
            "--platform",
            "web",
            "pulse",
        ),
        ("app/home-cam/Cargo.toml", "--platform", "cores3", "camera"),
    ] {
        let output = frontend(
            &root,
            &outside.0,
            &[
                "build",
                "--manifest-path",
                manifest,
                selector,
                profile,
                "--out",
                out.to_str().unwrap(),
                "--dry-run",
            ],
        );
        assert!(output.stdout.is_empty());
        let error = failure(output);
        assert!(
            error.contains(&format!("missing required capability {missing}")),
            "{manifest}: {profile}: {error}"
        );
    }
    assert!(!out.exists());
}

#[test]
fn event_demo_device_selection_does_not_change_the_app() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let out = outside.0.join("firmware");
    for (profile, replacement, primary, compatible, bus) in [
        (
            "m5stack-cores3-gnss",
            false,
            "imu",
            "bosch,bmi270",
            "sensor_bus",
        ),
        (
            "m5stack-cores3-gnss",
            true,
            "imu",
            "st,lsm6dso",
            "alternate_i2c",
        ),
        (
            "m5stack-cores3-dual-imu",
            false,
            "onboard",
            "bosch,bmi270",
            "sensor_bus",
        ),
    ] {
        let mut args = vec![
            "build",
            "--app",
            "event-demo",
            "--profile",
            profile,
            "--out",
            out.to_str().unwrap(),
            "--dry-run",
        ];
        if profile == "m5stack-cores3-gnss" {
            args.extend([
                "--overlay",
                "tests/nuttx-std/device-composition/overlays/two-bmi270.toml",
            ]);
        }
        if replacement {
            args.extend(["--overlay", "tests/host/fixtures/lsm6dso-overlay.toml"]);
        }
        let plan: Value =
            serde_json::from_str(&success(frontend(&root, &outside.0, &args))).unwrap();
        assert_eq!(plan["deployment"]["app_package"], "nxrs-event-demo");
        assert_eq!(plan["bin"], "event-demo");
        assert_eq!(plan["command"], "event_demo");
        let graph = &plan["deployment"]["resolved-composition"]["graph"];
        assert_eq!(graph["aliases"]["imu"], primary);
        assert_eq!(graph["devices"][primary]["compatible"], compatible);
        assert_eq!(graph["devices"][primary]["bus"], bus);
        assert_eq!(graph["aliases"]["gnss"], "navigation");
    }
    assert!(!out.exists());
}

#[test]
fn native_display_reservations_follow_ordered_kconfig_fragments() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let overlay = outside.0.join("lcd.conf");
    let resources = outside.0.join("uart.toml");
    let disable = outside.0.join("disable.conf");
    let out = outside.0.join("firmware");
    fs::write(&overlay, "CONFIG_ESP32S3_M5_CORES3_LCD=y\nCONFIG_ESP32S3_SPI2_CSPIN=3\nCONFIG_ESP32S3_SPI2_CLKPIN=36\nCONFIG_ESP32S3_SPI2_MOSIPIN=37\n").unwrap();
    let run = |pin, disabled| {
        fs::write(&resources, format!("[resources.modem_uart]\nbinding='uart2'\nbaud=115200\nkconfig={{ESP32S3_UART2_TXPIN={pin},ESP32S3_UART2_RXPIN=7}}\n")).unwrap();
        let mut args = vec![
            "build",
            "--app",
            "event-demo",
            "--profile",
            "m5stack-cores3-gnss",
            "--overlay",
            resources.to_str().unwrap(),
            "--overlay",
            overlay.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--dry-run",
        ];
        if disabled {
            args.extend(["--overlay", disable.to_str().unwrap()]);
        }
        frontend(&root, &outside.0, &args)
    };
    for pin in [4, 35, 36] {
        assert!(failure(run(pin, false)).contains(&format!("pin {pin}")));
    }
    success(run(13, false));
    fs::write(&disable, "# CONFIG_ESP32S3_M5_CORES3_LCD is not set\n").unwrap();
    success(run(35, true));
    assert!(!out.exists());
}
