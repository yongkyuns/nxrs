//! Real applications and profiles exercised by the build frontend integration tests.
use super::{failure, frontend, success};
use nxrs_build::TempDir;
use serde_json::{json, Value};
use std::{env, path::Path};

#[test]
fn real_applications_keep_their_identity_across_supported_profiles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let out = outside.0.join("firmware");
    // These are build plans. Target linking and execution have their own fixtures.
    for (manifest, package, bin, command, required, profiles) in [
        (
            "app/event-demo/Cargo.toml",
            "nxrs-event-demo",
            "event-demo",
            "event_demo",
            &["imu", "gnss"][..],
            &[
                ("mock", env::consts::OS, "mock"),
                ("simulation", env::consts::OS, "simulation"),
                ("m5stack-cores3-gnss", "nuttx", "nuttx"),
                ("esp32s3-qemu-mock", "nuttx", "mock"),
                ("pico2-mock", "nuttx", "mock"),
            ][..],
        ),
        (
            "app/motion-tracker/Cargo.toml",
            "nxrs-motion-tracker",
            "motion-tracker",
            "motion_tracker",
            &["imu", "gnss"][..],
            &[
                ("mock", env::consts::OS, "mock"),
                ("m5stack-cores3-dual-imu", "nuttx", "nuttx"),
                ("m5stack-cores3-stamp-catm", "nuttx", "nuttx"),
                ("esp32s3-qemu-tracker-upload", "nuttx", "nuttx"),
            ][..],
        ),
        (
            "website/examples/pulse-controller/Cargo.toml",
            "nxrs-pulse-controller",
            "controller",
            "controller",
            &["pulse"][..],
            &[
                ("mock", env::consts::OS, "mock"),
                ("wroom-pulse", "nuttx", "nuttx"),
                ("pico2w-pulse", "nuttx", "nuttx"),
            ][..],
        ),
        (
            "app/home-cam/Cargo.toml",
            "nxrs-home-cam",
            "home-cam",
            "home_cam",
            &[
                "camera",
                "wifi",
                "tls",
                "settings",
                "boot",
                "watchdog",
                "console",
                "execution",
            ][..],
            &[("esp32s3-camera-stream-startup", "nuttx", "nuttx")][..],
        ),
        (
            "tests/browser-threads/Cargo.toml",
            "nxrs-browser-threads",
            "nxrs-browser-threads",
            "nxrs_browser_threads",
            &[][..],
            &[("web", "emscripten", "none")][..],
        ),
    ] {
        for (profile, backend, provider) in profiles {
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
            assert_eq!(
                plan["deployment"]["app_manifest"],
                json!(root.join(manifest).canonicalize().unwrap())
            );
            assert_eq!(
                plan["deployment"]["app_package"], package,
                "{manifest}: {profile}"
            );
            assert_eq!(plan["bin"], bin);
            assert_eq!(plan["command"], command);
            assert_eq!(plan["backend"], *backend);
            let providers = plan["deployment"]["providers"].as_array().unwrap();
            for capability in required {
                assert!(
                    providers.contains(&json!({
                        "capability": capability, "implementation": provider,
                        "package": format!("nxrs-{capability}"),
                    })),
                    "{manifest}: {profile} lacks {capability} from {provider}"
                );
            }
            assert!(!out.exists(), "a dry run must not prepare a target build");
        }
    }
}

#[test]
fn event_demo_keeps_its_entry_point_when_profiles_change_the_imu_alias_or_chip() {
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
        assert_eq!(
            plan["deployment"]["app_manifest"],
            json!(root.join("app/event-demo/Cargo.toml"))
        );
        assert_eq!(plan["deployment"]["app_package"], "nxrs-event-demo");
        assert_eq!(plan["bin"], "event-demo");
        assert_eq!(plan["command"], "event_demo");
        let graph = &plan["deployment"]["resolved-composition"]["graph"];
        assert_eq!(graph["aliases"]["imu"], primary);
        assert_eq!(graph["devices"][primary]["compatible"], compatible);
        assert_eq!(graph["devices"][primary]["bus"], bus);
        assert_eq!(graph["aliases"]["gnss"], "navigation");
        assert!(!out.exists());
    }
}

#[test]
fn real_applications_reject_profiles_missing_required_capabilities_before_preparation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let out = outside.0.join("firmware");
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
        assert!(output.stdout.is_empty(), "do not publish an invalid plan");
        let error = failure(output);
        assert!(
            error.contains(&format!("missing required capability {missing}")),
            "{manifest}: {profile}: {error}"
        );
        assert!(!out.exists(), "rejection must precede target preparation");
    }
}
