//! Exercise the public frontend, including selection before any target SDK is needed.
use nxrs_build::TempDir;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn host_profile(root: &Path) -> std::path::PathBuf {
    root.join("platform").join(env::consts::OS).join("profile.toml")
}

fn fixture() -> TempDir {
    let root = TempDir::new(&env::temp_dir()).unwrap();
    fs::create_dir_all(root.0.join("tests/profiles")).unwrap();
    fs::create_dir_all(host_profile(&root.0).parent().unwrap()).unwrap();
    fs::create_dir_all(root.0.join("hal")).unwrap();
    fs::create_dir_all(root.0.join("app/probe/src")).unwrap();
    fs::create_dir_all(root.0.join("tools/build")).unwrap();
    fs::write(
        root.0.join("tools/build/Cargo.toml"),
        "[package]\nname = \"nxrs-build\"\n",
    ).unwrap();
    fs::write(root.0.join("Cargo.toml"), "[workspace]\nresolver = \"2\"\n").unwrap();
    fs::write(
        host_profile(&root.0),
        format!(
            "name = \"host\"\ntarget-os = [\"{os}\"]\nexecution = \"std\"\n[hal]\n",
            os = env::consts::OS
        ),
    )
    .unwrap();
    fs::write(
        root.0.join("tests/profiles/browser.toml"),
        "target-os = [\"emscripten\"]\nexecution = \"web\"\ntarget = \"wasm32-unknown-emscripten\"\n[hal]\n",
    )
    .unwrap();
    fs::write(
        root.0.join("app/probe/Cargo.toml"),
        r#"[package]
name = "cli-probe"
version = "0.1.0"
edition = "2021"

[workspace]

[features]
default = ["default-marker"]
default-marker = []
first = []
second = []
third = []
fourth = []

[[bin]]
name = "cli-probe"
path = "src/main.rs"
"#,
    )
    .unwrap();
    fs::write(
        root.0.join("app/probe/Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"cli-probe\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(root.0.join("app/probe/src/main.rs"), "fn main() {}\n").unwrap();
    root
}

#[test]
fn inherited_dependencies_obey_hal_boundaries_before_building() {
    let root = fixture();
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap().replace("[workspace]\n", "");
    for (directory, package) in [("hal/led", "led"), ("hal/led/native", "led-provider")] {
        let path = root.0.join(directory);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(path.join("Cargo.toml"), format!(
            "[package]\nname={package:?}\nversion='0.1.0'\nedition='2021'\n[features]\nmock=[]\n"
        )).unwrap();
        fs::write(path.join("src/lib.rs"), "").unwrap();
    }
    let workspace = root.0.join("Cargo.toml");
    let base = "[workspace]\nresolver='2'\nmembers=['app/probe','hal/led','hal/led/native']\n[workspace.dependencies]\n";
    let invoke = || frontend(&root.0, &root.0, &[
        "build", "--app", "probe", "--profile", "host", "--dry-run",
    ]);
    for (dependency, inherited, rejection) in [
        ("light={package='led',path='hal/led'}", "light.workspace=true", None),
        ("light={package='led',path='hal/led',features=['mock']}", "light.workspace=true", Some("selects a provider feature")),
        ("light={package='led',path='hal/led'}", "light={workspace=true,features=['mock']}", Some("selects a provider feature")),
        ("light={package='led-provider',path='hal/led/native'}", "light.workspace=true", Some("selects a concrete HAL implementation")),
    ] {
        fs::write(&workspace, format!("{base}{dependency}\n")).unwrap();
        fs::write(&manifest, format!("{original}\n[dependencies]\n{inherited}\n")).unwrap();
        let output = invoke();
        if let Some(rejection) = rejection {
            let error = failure(output);
            assert!(error.contains(&format!("application dependency light {rejection}")), "{error}");
        } else {
            success(output);
        }
    }
}

#[test]
fn editor_switch_preserves_project_settings_on_invalid_build() {
    let root = fixture();
    let editor = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
            .current_dir(&root.0)
            .arg("editor")
            .args(args)
            .output()
            .unwrap()
    };
    assert_eq!(
        success(editor(&["status"])).trim(),
        "No Nxrs editor profile selected"
    );
    assert_eq!(success(editor(&["host"])).trim(), "Zed Rust profile: host");
    let path = root.0.join(".zed/settings.json");
    let before = fs::read(&path).unwrap();
    let settings: Value = serde_json::from_slice(&before).unwrap();
    assert!(settings["lsp"]["clangd"].is_object());
    assert_eq!(
        settings["lsp"]["rust-analyzer"]["binary"]["ignore_system_version"],
        true
    );
    assert_eq!(
        settings["lsp"]["rust-analyzer"]["initialization_options"]["cargo"]["extraEnv"]
            ["NXRS_PLATFORM"],
        "host"
    );
    assert!(!editor(&["--build-dir", "missing"]).status.success());
    assert_eq!(
        success(editor(&["status"])).trim(),
        "Zed Rust profile: host"
    );
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn editor_check_rejects_stale_metadata_features_and_can_select_host() {
    use std::{io::Write, process::Stdio};

    let root = fixture();
    fs::write(
        root.0.join("Cargo.toml"),
        "[package]\nname = \"editor-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n[features]\ncurrent = []\n",
    ).unwrap();
    fs::create_dir(root.0.join("src")).unwrap();
    fs::write(root.0.join("src/lib.rs"), "").unwrap();
    fs::write(
        root.0.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = \"editor-probe\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let example = root.0.join("website/examples/blinky");
    fs::create_dir_all(example.join("src")).unwrap();
    fs::write(
        example.join("Cargo.toml"),
        "[package]\nname = \"blinky\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
    )
    .unwrap();
    fs::write(example.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        example.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = \"blinky\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();

    let editor = |action: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"));
        command.current_dir(&root.0).args(["editor", action]);
        command
    };
    let board = root.0.join("platform/unprepared");
    fs::create_dir_all(&board).unwrap();
    fs::write(
        board.join("profile.toml"),
        "name = \"unprepared\"\nboard = \"fixture:nsh\"\ntarget = \"xtensa-esp32s3-nuttx\"\n[hal]\n",
    ).unwrap();
    let mut choose = editor("select-profile")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    choose.stdin.take().unwrap().write_all(b"1\n").unwrap();
    let selection = success(choose.wait_with_output().unwrap());
    assert!(selection.contains("unprepared (fixture:nsh, prepare on selection)"));
    assert!(selection.contains("Zed Rust profile: host"));

    let settings_path = root.0.join(".zed/settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    let options = "/lsp/rust-analyzer/initialization_options";
    let linked: Vec<PathBuf> =
        serde_json::from_value(settings.pointer(options).unwrap()["linkedProjects"].clone()).unwrap();
    assert_eq!(
        linked,
        [PathBuf::from("Cargo.toml"), PathBuf::from("website/examples/blinky/Cargo.toml")]
    );
    assert!(success(editor("check").output().unwrap()).contains("PASS: editor Cargo build scripts"));
    fs::write(example.join("src/main.rs"), "fn main() { missing_function(); }\n").unwrap();
    let error = failure(editor("check").output().unwrap());
    assert!(error.contains("could not compile `blinky`"), "{error}");
    fs::write(example.join("src/main.rs"), "fn main() {}\n").unwrap();

    settings.pointer_mut(options).unwrap()["linkedProjects"] = json!(["Cargo.toml"]);
    let features = "/lsp/rust-analyzer/initialization_options/cargo";
    settings.pointer_mut(features).unwrap()["features"] = json!(["editor-probe/current"]);
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();
    assert!(success(editor("check").output().unwrap()).contains("PASS: editor Cargo metadata"));

    settings.pointer_mut(features).unwrap()["features"] = json!(["obsolete-package/current"]);
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();
    let failure = editor("check").output().unwrap();
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("obsolete-package/current"));
}

#[test]
fn app_target_resolves_the_application_default_and_preserves_explicit_profiles() {
    let root = fixture();
    let os = env::consts::OS;
    let directory = host_profile(&root.0).parent().unwrap().join("profiles");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("host-alternate.toml"), "extends = 'host'\n").unwrap();
    fs::write(
        root.0.join("app/probe/targets.toml"),
        format!("{os} = 'host-alternate'\n"),
    )
    .unwrap();
    let identity = format!("probe-{os}");
    let run = |args: &[&str]| frontend(&root.0, &root.0, args);
    let report: Value =
        serde_json::from_str(&success(run(&["build", &identity, "--dry-run"]))).unwrap();
    assert_eq!(report["app_target"], identity);
    assert_eq!(report["deployment"]["platform"], "host-alternate");
    assert_eq!(
        report["output"],
        json!(root
            .0
            .canonicalize()
            .unwrap()
            .join("target/build")
            .join(&identity))
    );
    let flags: Value = serde_json::from_str(&success(run(&[
        "build",
        "--app",
        "probe",
        "--target",
        os,
        "--dry-run",
    ])))
    .unwrap();
    assert_eq!(flags, report);
    let explicit: Value = serde_json::from_str(&success(run(&[
        "build",
        "--app",
        "probe",
        "--platform",
        os,
        "--dry-run",
    ])))
    .unwrap();
    assert_eq!(explicit["deployment"]["platform"], "host");
    let exact: Value = serde_json::from_str(&success(run(&[
        "build",
        "probe-host_alternate",
        "--dry-run",
    ])))
    .unwrap();
    assert_eq!(exact["deployment"]["platform"], "host-alternate");
    let pinned: Value =
        serde_json::from_str(&success(run(&["build", "probe-profile_host", "--dry-run"]))).unwrap();
    assert_eq!(pinned["deployment"]["platform"], "host");
    assert!(success(run(&["targets", "--all"]))
        .lines()
        .any(|name| name == "host_alternate"));
    assert!(!run(&["build", "probe-unknown", "--dry-run"])
        .status
        .success());
    assert!(
        !run(&["build", &identity, "--profile", "host", "--dry-run"])
            .status
            .success()
    );
    assert!(!root.0.join("target").exists());
    fs::write(
        root.0.join("Cargo.toml"),
        "[workspace]\nresolver = '2'\nmembers = ['app/probe']\n",
    )
    .unwrap();
    let app_manifest = root.0.join("app/probe/Cargo.toml");
    fs::write(
        &app_manifest,
        fs::read_to_string(&app_manifest)
            .unwrap()
            .replace("[workspace]\n", ""),
    )
    .unwrap();
    fs::copy(
        root.0.join("app/probe/Cargo.lock"),
        root.0.join("Cargo.lock"),
    )
    .unwrap();
    assert!(success(run(&["editor", "select", &identity]))
        .contains(&format!("Zed Rust selection: {identity}")));
    assert!(success(run(&["editor", "check"])).contains("PASS: editor Cargo build scripts"));
    fs::write(
        root.0.join("app/probe/targets.toml"),
        format!("{os} = 'host'\n"),
    )
    .unwrap();
    let stale = run(&["editor", "check"]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("has changed; select it again"));
}

#[test]
fn editor_prompts_for_compatible_workspace_entries_even_with_cached_builds() {
    use std::{io::Write, process::Stdio};

    let root = fixture();
    fs::write(root.0.join("Cargo.toml"), "[workspace]\nresolver = '2'\nmembers = ['app/aaa-basic', 'app/aaa-incompatible', 'app/compatible', 'tests/qualification']\n").unwrap();
    fs::create_dir_all(root.0.join("hal/wifi")).unwrap();
    fs::write(root.0.join("hal/wifi/Cargo.toml"), "[package]\nname = 'wifi'\nversion = '0.1.0'\n[package.metadata.nxrs]\nplatforms = ['nuttx']\n").unwrap();
    for (path, package, requirements) in [
        ("app/aaa-basic", "basic", "[]"),
        ("app/aaa-incompatible", "incompatible", "['wifi', 'gnss']"),
        ("app/compatible", "compatible", "['wifi']"),
        ("tests/qualification", "qualification", "['wifi']"),
    ] {
        let directory = root.0.join(path);
        fs::create_dir_all(directory.join("src")).unwrap();
        fs::write(directory.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(directory.join("Cargo.toml"), format!("[package]\nname = '{package}'\nversion = '0.1.0'\nedition = '2021'\n[package.metadata.nxrs]\nrequired-capabilities = {requirements}\n")).unwrap();
    }
    let profile = root.0.join("platform/unprepared");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("profile.toml"), "name = 'unprepared'\nboard = 'fixture:nsh'\ntarget = 'xtensa-esp32s3-nuttx'\n[hal]\nwifi = 'nuttx'\n[wifi]\ninterface = 'wlan0'\n").unwrap();
    fs::write(
        root.0.join("tests/profiles/unprepared-test.toml"),
        "extends = 'unprepared'\n",
    )
    .unwrap();
    let cached = root.0.join("target/editor/basic");
    fs::create_dir_all(&cached).unwrap();
    fs::write(
        cached.join("resolved-profile.json"),
        r#"{"profile":"unprepared","cli_overlays":[]}"#,
    )
    .unwrap();
    fs::write(
        cached.join("provider-selection.json"),
        serde_json::to_vec(&json!({
            "app_manifest": root.0.join("app/aaa-basic/Cargo.toml").canonicalize().unwrap()
        }))
        .unwrap(),
    )
    .unwrap();
    for (profile, choice, package) in [
        ("unprepared", "app/compatible/Cargo.toml", "compatible"),
        ("unprepared-test", "3", "qualification"),
        ("unprepared", "", ""),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
            .current_dir(&root.0)
            .args(["editor", "select-profile"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(command.stdin.take().unwrap(), "{profile}\n{choice}").unwrap();
        let result = command.wait_with_output().unwrap();
        let output = String::from_utf8_lossy(&result.stdout);
        let errors = String::from_utf8_lossy(&result.stderr);
        assert!(output.contains("Application number"), "{output}\n{errors}");
        assert!(!output.contains("aaa-incompatible"));
        if choice.is_empty() {
            assert!(result.status.success());
            assert!(!output.contains("Preparing unprepared for"));
        } else {
            // The fixture intentionally lacks the native SDK and math configuration.
            assert!(!result.status.success());
            assert!(
                output.contains(&format!("Preparing {profile} for {package}")),
                "{output}\n{errors}"
            );
        }
        assert!(!errors.contains("Cached profile"), "{errors}");
        assert!(!root.0.join(".zed/settings.json").exists());
    }
    let mut normal = Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
        .current_dir(&root.0)
        .args(["editor", "select"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    normal
        .stdin
        .take()
        .unwrap()
        .write_all(b"compatible\nunprepared\n")
        .unwrap();
    let result = normal.wait_with_output().unwrap();
    let output = String::from_utf8_lossy(&result.stdout);
    assert!(!result.status.success());
    assert!(output.contains("Choose an application:"));
    assert!(output.contains("Choose a target for compatible:"));
    assert!(
        output.contains("Preparing compatible-unprepared"),
        "{output}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!output.contains("Select a number, profile name"));
    assert!(!root.0.join(".zed/settings.json").exists());
}

fn write_imu_fixture(root: &Path) {
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(root.join("Cargo.toml"))
            .unwrap(),
        "\n[workspace.metadata.nxrs]\ndevice-catalogue = 'platform/device'"
    )
    .unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    fs::create_dir_all(root.join("platform/nuttx/fixture/resources")).unwrap();
    fs::write(
        root.join("platform/nuttx/fixture/resources/fixture.toml"),
        "[resources.i2c0]\nkind = \"i2c\"\ndevice = \"/dev/i2c0\"\n",
    )
    .unwrap();
    for package in ["hal/imu", "platform/device"] {
        let directory = root.join(package);
        fs::create_dir_all(&directory).unwrap();
        fs::copy(
            sdk.join(package).join("Cargo.toml"),
            directory.join("Cargo.toml"),
        )
        .unwrap();
    }

    // The catalogue discovers registered drivers, including capabilities this
    // fixture does not consume. Copy their declared inputs from its manifest.
    let catalogue = fs::read_to_string(sdk.join("platform/device/Cargo.toml"))
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    let dependencies = catalogue["target"]["cfg(target_os = \"nuttx\")"]["dependencies"]
        .as_table_like()
        .unwrap();
    for (_, dependency) in dependencies.iter() {
        if dependency.get("optional").and_then(toml_edit::Item::as_bool) != Some(true) {
            continue;
        }
        let Some(path) = dependency.get("path").and_then(toml_edit::Item::as_str) else {
            continue;
        };
        let package = nxrs_build_support::bindings::Package::load(&sdk.join("platform/device").join(path))
            .unwrap();
        for input in std::iter::once(package.manifest)
            .chain(package.catalogs)
            .chain(package.dependencies)
        {
            let destination = root.join(input.path.strip_prefix(&sdk).unwrap());
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(input.path, destination).unwrap();
        }
    }
}

fn write_imu_profile(root: &Path, name: &str, body: &str) {
    fs::write(
        root.join(format!("tests/profiles/{name}.toml")),
        format!(
            "target-os = [\"nuttx\"]\nexecution = \"nuttx\"\nboard = \"fixture:board\"\ntarget = \"thumbv8m.main-nuttx-eabi\"\ncrossdev = \"arm-none-eabi-\"\n[math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\nimu = \"nuttx\"\n{body}"
        ),
    )
    .unwrap();
}

fn legacy_imu_profile() -> &'static str {
    "[imu]\ndriver = \"bmi270\"\ndevice = \"/dev/i2c0\"\naddress = 104\nfrequency = 400000\nstack-bytes = 16384\n"
}

fn typed_imu_profile(mode: &str) -> String {
    format!(
        "[composition]\nversion = 1\nmode = \"{mode}\"\n\
         [resources.sensor_bus]\nbinding = \"i2c0\"\nfrequency = 400000\n\
         [devices.imu]\ncompatible = \"bosch,bmi270\"\nbus = \"sensor_bus\"\naddress = 104\n\
         [devices.imu.wake]\nkind = \"periodic\"\n\
         [aliases]\nimu = \"imu\"\n\
"
    )
}

fn frontend(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
        .current_dir(cwd)
        .arg("--workspace-root")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "frontend failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output) -> String {
    assert!(
        !output.status.success(),
        "frontend unexpectedly succeeded: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn platform_defaults_are_declared_by_profiles() {
    let root = fixture();
    let platform = env::consts::OS;
    let run = |args: &[&str]| frontend(&root.0, &root.0, args);
    let fixtures = root.0.join("tests/profiles");
    fs::create_dir_all(&fixtures).unwrap();
    let variant = fixtures.join("variant.toml");
    fs::write(&variant, "extends = \"host\"\n").unwrap();
    assert_eq!(success(run(&["platforms"])).trim(), platform);
    let profile: Value =
        serde_json::from_str(&success(run(&["profile", "--platform", platform]))).unwrap();
    assert_eq!(profile["name"], "host");
    assert!(profile.get("default-for").is_none());
    for (explicit, expected) in [(None, "host"), (Some("variant"), "variant")] {
        let mut args = vec![
            "build",
            "--app",
            "probe",
            "--platform",
            platform,
            "--dry-run",
        ];
        if let Some(explicit) = explicit {
            args.extend(["--profile", explicit]);
        }
        let build: Value = serde_json::from_str(&success(run(&args))).unwrap();
        assert_eq!(build["deployment"]["platform"], expected);
    }
    assert!(failure(run(&[
        "build",
        "--app",
        "probe",
        "--platform",
        platform,
        "--profile",
        "browser",
        "--dry-run",
    ]))
    .contains("another platform family"));
    let duplicate = root.0.join("platform/other/profile.toml");
    fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
    fs::write(&duplicate, "name = \"host\"\n").unwrap();
    assert!(failure(run(&["platforms"])).contains("ambiguous platform: host"));
    success(run(&["profile", "--platform", "browser"]));
    fs::write(duplicate, "invalid = [").unwrap();
    assert!(failure(run(&["platforms"])).contains("profile.toml"));
    assert!(failure(run(&["profile", "--platform", "other"])).contains("profile.toml"));
    success(run(&["profile", "--platform", "host"]));
    success(run(&["build", "--app", "probe", "--platform", platform, "--dry-run"]));
}

#[test]
fn installed_subcommand_discovers_the_application_and_keeps_builds_local() {
    let sdk = fixture();
    let product = TempDir::new(&env::temp_dir()).unwrap();
    fs::create_dir_all(product.0.join("tools/build")).unwrap();
    fs::create_dir(product.0.join("platform")).unwrap();
    fs::write(
        product.0.join("tools/build/Cargo.toml"),
        "[package]\nname='product-tools'\nversion='0.1.0'\n",
    ).unwrap();
    fs::write(
        product.0.join("Cargo.toml"),
        "[workspace]\nresolver='2'\nmembers=['hello','other']\n",
    ).unwrap();
    for name in ["hello", "other"] {
        let member = product.0.join(name);
        fs::create_dir_all(member.join("src")).unwrap();
        fs::write(
            member.join("Cargo.toml"),
            format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n\
                 [[bin]]\nname='probe'\npath='src/main.rs'\n"
            ),
        ).unwrap();
        fs::write(member.join("src/main.rs"), "fn main() {}\n").unwrap();
    }
    let invoke = |cwd: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
            .current_dir(cwd)
            .env("NXRS_SDK_ROOT", &sdk.0)
            .arg("nxrs")
            .args(args)
            .output()
            .unwrap()
    };
    let product = product.0.canonicalize().unwrap();
    let platform = env::consts::OS;
    let args = ["build", "--target", platform, "--dry-run"];
    for name in ["hello", "other"] {
        let directory = product.join(name);
        let plan: Value =
            serde_json::from_str(&success(invoke(&directory.join("src"), &args))).unwrap();
        assert_eq!(
            plan["deployment"]["app_manifest"],
            json!(directory.join("Cargo.toml"))
        );
        assert_eq!(
            plan["output"],
            json!(directory.join(format!("target/build/probe-{platform}")))
        );
    }
    let sdk_dir = sdk.0.canonicalize().unwrap();
    let plan: Value = serde_json::from_str(&success(invoke(&sdk_dir.join("app/probe"), &args)))
        .unwrap();
    assert_eq!(plan["output"], json!(sdk_dir.join(format!("target/build/probe-{platform}"))));
    let error = failure(invoke(&product, &args));
    assert!(error.contains("application directory"), "{error}");
    let error = failure(invoke(&product, &["config", "check", "--target", platform]));
    assert!(error.contains("application directory"), "{error}");
    let plan: Value = serde_json::from_str(&success(invoke(
        &product,
        &[
            "build", "--manifest-path", "other/Cargo.toml", "--target", platform,
            "--out", "artifacts", "--dry-run",
        ],
    ))).unwrap();
    assert_eq!(
        plan["deployment"]["app_manifest"],
        json!(product.join("other/Cargo.toml"))
    );
    assert_eq!(plan["output"], json!(product.join("artifacts")));
    let output = Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
        .current_dir(&product)
        .env_remove("NXRS_SDK_ROOT")
        .args(["nxrs", "targets"])
        .output()
        .unwrap();
    assert!(success(output).lines().any(|target| target == platform));
}

#[test]
fn help_does_not_require_a_workspace() {
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    for args in [
        vec![],
        vec!["--help"],
        vec!["-h"],
        vec!["build", "--help"],
        vec!["build", "-h"],
        vec!["profile", "--help"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_cargo-nxrs"))
            .current_dir(&outside.0)
            .args(&args)
            .output()
            .unwrap();
        let help = success(output);
        assert!(help.contains("usage:"), "{args:?}: {help}");
    }
    let help = success(frontend(
        &outside.0.join("missing-checkout"),
        &outside.0,
        &["build", "--help"],
    ));
    assert!(help.contains("--features <features>"));
    assert!(help.contains("--no-default-features"));
}

#[test]
fn profile_honors_the_explicit_root_from_another_directory() {
    let root = fixture();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let output = success(frontend(
        &root.0,
        &outside.0,
        &["profile", "--platform", "host"],
    ));
    let profile: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(profile["name"], "host");
    assert_eq!(profile["target-os"][0], env::consts::OS);
    assert_eq!(
        profile["sources"][0],
        host_profile(&root.0)
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
}

#[test]
fn profile_discovery_reports_the_selected_board_and_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let output = success(frontend(&root, &root, &[
        "profile", "discover", "--platform", "cores3", "--field", "resources.sensor_bus.frequency",
    ]));
    let field: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(field["enum"], json!([100000, 400000]));
    let output = success(frontend(&root, &root, &[
        "profile", "schema", "--platform", "cores3", "--overlay-schema",
    ]));
    let schema: Value = serde_json::from_str(&output).unwrap();
    assert!(schema["properties"].get("remove-devices").is_some());
    assert!(schema["properties"].get("extends").is_none());
    let choices = schema["properties"]["resources"]["additionalProperties"]["properties"]["binding"]["enum"].as_array().unwrap();
    assert!(choices.contains(&json!("i2c0")) && !choices.contains(&json!("qemu_spi")));
}

#[test]
fn configuration_entry_points_reject_profile_typos_without_preparing_an_sdk() {
    let root = fixture();
    let path = root.0.join("tests/profiles/typo.toml");
    for invalid in ["[buid]\nsize-optimized=true", "[build]\nsize_optimized=true", "[kconfig]\nenabel=['NET']"] {
        fs::write(&path, format!("board='fixture:nsh'\n{invalid}\n")).unwrap();
        for args in [
            vec!["profile", "--platform", "typo"],
            vec!["build", "--app", "probe", "--profile", "typo", "--dry-run"],
            vec!["config", "show", "--app", "probe", "--profile", "typo"],
        ] {
            let error = failure(frontend(&root.0, &root.0, &args));
            assert!(error.contains("unknown profile field") && error.contains("typo.toml"), "{error}");
        }
    }
    assert!(!root.0.join("target").exists());
}

#[test]
fn nuttx_preflight_requires_explicit_math_and_rejects_conflicting_overrides() {
    let root = fixture();
    let path = root.0.join("tests/profiles/math-test.toml");
    let target = "thumbv8m.main-nuttx-eabihf";
    let base = format!("execution='nuttx'\nboard='fixture:board'\ntarget='{target}'\n");
    let args = ["build", "--app", "probe", "--profile", "math-test", "--dry-run"];
    fs::write(&path, &base).unwrap();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("must explicitly declare [math]"), "{error}");

    fs::write(&path, format!("{base}[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Cortex-M33 has no hardware double precision.'\n")).unwrap();
    let report: Value = serde_json::from_str(&success(frontend(&root.0, &root.0, &args))).unwrap();
    assert_eq!(report["deployment"]["math"]["requirements"]["f32"], "hardware");
    assert_eq!(report["deployment"]["math"]["requirements"]["library"], "toolchain");
    for override_args in [
        ["--kconfig-disable", "ARCH_FPU"],
        ["--kconfig-enable", "ARM_FPU_ABI_SOFT"],
        ["--kconfig-enable", "LIBM"],
        ["--kconfig-disable", "LIBM_TOOLCHAIN"],
    ] {
        let request: Vec<_> = args.into_iter().chain(override_args).collect();
        let error = failure(frontend(&root.0, &root.0, &request));
        assert!(error.contains("math"), "{error}");
    }
    assert!(!root.0.join("target").exists(), "preflight must not prepare an SDK");
}

#[test]
fn configuration_inspection_rejects_invalid_policy_before_native_preparation() {
    let root = fixture();
    fs::write(root.0.join("tests/profiles/invalid-policy.toml"),
        "board='fixture:nsh'\ntarget='thumbv8m.main-nuttx-eabi'\n[math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[build]\nsize-optimized=true\ncompact-inlining=true\n").unwrap();
    let error = failure(frontend(&root.0, &root.0,
        &["config", "show", "--app", "probe", "--profile", "invalid-policy"]));
    assert!(error.contains("compact inlining requires a size-optimized ESP32-S3 NuttX build"), "{error}");
    assert!(!root.0.join("target").exists());
}

#[test]
fn profile_and_dry_run_explain_effective_panic_policy_and_command_budget() {
    let root = fixture();
    // Keep the written path different from the resolved path on every host.
    let path = root.0.join("tests/profiles/../profiles/lean.toml");
    fs::write(&path, "board='fixture:nsh'\ntarget='xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[build]\nsize-optimized=true\n").unwrap();
    let profile: Value = serde_json::from_str(&success(frontend(&root.0, &root.0,
        &["profile", "--platform", "lean"]))).unwrap();
    assert_eq!(profile["build-policy"]["panic-immediate-abort"]["value"], true);
    assert_eq!(profile["build-policy"]["panic-immediate-abort"]["origin"]["kind"], "default");
    assert_eq!(profile["build-policy"]["size-optimized"]["origin"]["source"], json!(path.canonicalize().unwrap()));
    assert_eq!(profile["build-policy"]["compact-inlining"]["value"], true);

    let inspect = |extra: &[&str]| -> Value {
        let args: Vec<_> = ["build", "--app", "probe", "--profile", "lean", "--dry-run"]
            .into_iter().chain(extra.iter().copied()).collect();
        serde_json::from_str(&success(frontend(&root.0, &root.0, &args))).unwrap()
    };
    let default = inspect(&[]);
    assert_eq!(default["deployment"]["build-policy"], profile["build-policy"]);
    assert_eq!(default["deployment"]["resource-budgets"]["registered-command"]["stack-bytes"], 32768);
    assert!(default["deployment"]["resource-budgets"].get("startup-entry").is_none());
    let diagnostic = inspect(&["--panic-diagnostics", "--stack-size", "8192"]);
    assert_eq!(diagnostic["deployment"]["build-policy"]["panic-immediate-abort"]["value"], false);
    assert_eq!(diagnostic["deployment"]["build-policy"]["panic-immediate-abort"]["origin"]["argument"], "--panic-diagnostics");
    assert_eq!(diagnostic["deployment"]["resource-budgets"]["registered-command"]["stack-bytes"], 8192);

    fs::write(&path, "board='fixture:nsh'\ntarget='xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[build]\ntrace-only-backtrace=true\n").unwrap();
    let reporting = inspect(&[]);
    assert_eq!(reporting["deployment"]["build-policy"]["panic-immediate-abort"]["value"], false);
    assert_eq!(reporting["deployment"]["build-policy"]["panic-reporting"], true);
    assert_eq!(reporting["deployment"]["build-policy"]["size-optimized"]["value"], true);
    assert_eq!(reporting["deployment"]["build-policy"]["size-optimized"]["origin"]["kind"], "default");
    assert_eq!(reporting["deployment"]["build-policy"]["compact-inlining"]["value"], true);
    fs::write(&path, "board='fixture:nsh'\ntarget='xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[build]\nsize-optimized=false\n").unwrap();
    let explicit = inspect(&["--size-optimized"]);
    assert_eq!(explicit["deployment"]["build-policy"]["size-optimized"]["value"], false);
    assert_eq!(explicit["deployment"]["build-policy"]["size-optimized"]["origin"]["kind"], "profile");
    assert_eq!(explicit["deployment"]["build-policy"]["compact-inlining"]["value"], false);
    assert!(!root.0.join("target").exists());
}

#[test]
fn dry_run_distinguishes_registered_command_and_startup_entry_budgets() {
    let root = fixture();
    let base = root.0.join("tests/profiles/../profiles/startup-base.toml");
    fs::write(&base, "board='fixture:nsh'\ntarget='xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[init]\n").unwrap();
    fs::write(root.0.join("tests/profiles/startup.toml"), "extends='startup-base'\n").unwrap();
    let inspect = || -> Value {
        let report: Value = serde_json::from_str(&success(frontend(&root.0, &root.0,
            &["build", "--app", "probe", "--profile", "startup", "--dry-run",
                "--command", "boot_probe", "--stack-size", "16384", "--priority", "90"]))).unwrap();
        report["deployment"]["resource-budgets"].clone()
    };
    let inherited = inspect();
    assert_eq!(inherited["registered-command"]["command"], "boot_probe");
    assert_eq!(inherited["registered-command"]["stack-bytes"], 16384);
    assert_eq!(inherited["registered-command"]["priority"], 90);
    assert_eq!(inherited["startup-entry"]["entrypoint"], "boot_probe_main");
    assert_eq!(inherited["startup-entry"]["stack-bytes"], 16384);
    assert_eq!(inherited["startup-entry"]["priority"], 90);
    assert_eq!(inherited["startup-entry"]["origins"]["stack-bytes"]["kind"], "registered command");
    assert_eq!(inherited["startup-entry"]["origins"]["priority"]["kind"], "registered command");

    fs::write(&base, "board='fixture:nsh'\ntarget='xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[init]\nstack-bytes=8192\npriority=120\n").unwrap();
    let explicit = inspect();
    assert_eq!(explicit["registered-command"], inherited["registered-command"]);
    assert_eq!(explicit["startup-entry"]["entrypoint"], "boot_probe_main");
    assert_eq!(explicit["startup-entry"]["stack-bytes"], 8192);
    assert_eq!(explicit["startup-entry"]["priority"], 120);
    assert_eq!(explicit["startup-entry"]["origins"]["stack-bytes"],
        json!({"kind":"profile", "source":base.canonicalize().unwrap(), "field":"init.stack-bytes"}));
    assert_eq!(explicit["startup-entry"]["origins"]["priority"],
        json!({"kind":"profile", "source":base.canonicalize().unwrap(), "field":"init.priority"}));
    assert!(!root.0.join("target").exists());
}

#[test]
fn profile_cli_reports_the_resolved_imu_and_its_provenance() {
    let root = fixture();
    write_imu_fixture(&root.0);
    write_imu_profile(&root.0, "typed-imu", &typed_imu_profile("hardware"));

    let cargo_output = success(frontend(
        &root.0,
        &root.0,
        &[
            "profile",
            "--platform",
            "typed-imu",
            "--target-os",
            "nuttx",
            "--capability",
            "imu",
        ],
    ));
    assert!(cargo_output
        .lines()
        .any(|line| line == "cargo:rustc-cfg=platform=\"nuttx\""));
    assert!(!cargo_output
        .lines()
        .any(|line| line.starts_with("cargo:rustc-env=IMU_")));

    let profile: Value = serde_json::from_str(&success(frontend(
        &root.0,
        &root.0,
        &["profile", "--platform", "typed-imu"],
    )))
    .unwrap();
    let composition = &profile["resolved-composition"];
    assert!(composition.is_object(), "{profile}");
    assert!(composition["graph"].is_object(), "{composition}");
    assert!(composition["sources"].is_array(), "{composition}");
    assert!(!composition["sources"].as_array().unwrap().is_empty());
    assert_eq!(
        composition["sources"][0],
        root.0
            .join("tests/profiles/typed-imu.toml")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert_eq!(
        composition["binding-sources"],
        serde_json::json!([
            "driver/bmi270/bindings.toml",
            "driver/lsm6dso/bindings.toml"
        ])
    );
}

#[test]
fn profile_applies_declared_and_cli_overlays_in_order_with_raw_and_semantic_identity() {
    let root = fixture();
    write_imu_fixture(&root.0);
    fs::create_dir_all(root.0.join("tests/profiles/patches")).unwrap();
    fs::create_dir_all(root.0.join("overlays")).unwrap();

    // Named overlay paths are relative to the profile that declares them.
    fs::write(
        root.0.join("tests/profiles/base.toml"),
        format!(
            "target-os = [\"nuttx\"]\nexecution = \"nuttx\"\nboard = \"fixture:board\"\n\
             target = \"thumbv8m.main-nuttx-eabi\"\ncrossdev = \"arm-none-eabi-\"\n\
             nuttx-config = \"base.conf\"\noverlays = [\"patches/ancestor.toml\", \"patches/declared.conf\"]\n[math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\nimu = \"nuttx\"\n{}",
            typed_imu_profile("hardware")
        ),
    )
    .unwrap();
    fs::write(
        root.0.join("tests/profiles/derived.toml"),
        "extends = \"base\"\noverlays = [\"patches/child.toml\"]\n",
    )
    .unwrap();

    fs::write(root.0.join("tests/profiles/base.conf"), "CONFIG_PORT=2200\n").unwrap();
    fs::write(
        root.0.join("tests/profiles/patches/declared.conf"),
        "CONFIG_PORT=2201\n",
    )
    .unwrap();
    fs::write(root.0.join("overlays/extra.conf"), "CONFIG_PORT=2202\n").unwrap();
    let address_overlay = |address| format!("[devices.imu]\naddress = {address}\n");
    fs::write(
        root.0.join("tests/profiles/patches/ancestor.toml"),
        address_overlay(105),
    )
    .unwrap();
    fs::write(
        root.0.join("tests/profiles/patches/child.toml"),
        address_overlay(104),
    )
    .unwrap();
    fs::write(root.0.join("overlays/first.toml"), address_overlay(104)).unwrap();
    fs::write(root.0.join("overlays/last.toml"), address_overlay(105)).unwrap();

    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let inspect = || {
        let output = success(frontend(
            &root.0,
            &outside.0,
            &[
                "profile",
                "--platform",
                "derived",
                "--overlay",
                "overlays/first.toml",
                "--overlay",
                "overlays/extra.conf",
                "--overlay",
                "overlays/last.toml",
            ],
        ));
        serde_json::from_str::<Value>(&output).unwrap()
    };
    let profile = inspect();
    let composition = &profile["resolved-composition"];
    assert_eq!(composition["graph"]["devices"]["imu"]["address"], 105);
    assert_eq!(
        composition["provenance"]["devices.imu.address"],
        root.0
            .join("overlays/last.toml")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    let hashes = composition["source-hashes"].as_array().unwrap();
    let expected = [
        ("tests/profiles/base.toml", "profile"),
        ("tests/profiles/derived.toml", "profile"),
        ("tests/profiles/base.conf", "native-config"),
        ("patches/ancestor.toml", "declared-overlay"),
        ("patches/declared.conf", "declared-overlay"),
        ("patches/child.toml", "declared-overlay"),
        ("overlays/first.toml", "command-line-overlay"),
        ("overlays/extra.conf", "command-line-overlay"),
        ("overlays/last.toml", "command-line-overlay"),
        ("platform/nuttx/fixture/resources/fixture.toml", "bsp-resources"),
    ];
    assert_eq!(hashes.len(), expected.len());
    for (source, (suffix, kind)) in hashes.iter().zip(expected) {
        assert!(Path::new(source["path"].as_str().unwrap()).ends_with(suffix));
        assert_eq!(source["kind"], kind);
        assert!(source["sha256"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64));
    }

    let semantic = composition["semantic-digest"].as_str().unwrap().to_owned();
    let fingerprint = composition["input-fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(root.0.join("overlays/extra.conf"), "CONFIG_PORT=2203\n").unwrap();
    let native_edit = inspect();
    assert_eq!(native_edit["resolved-composition"]["semantic-digest"], semantic);
    assert_ne!(native_edit["resolved-composition"]["input-fingerprint"], fingerprint);
    fs::write(
        root.0.join("overlays/last.toml"),
        format!(
            "# formatting and comments do not change the graph\n{}\n",
            address_overlay(105)
        ),
    )
    .unwrap();
    let edited = inspect();
    assert_eq!(edited["resolved-composition"]["semantic-digest"], semantic);
    assert_ne!(
        edited["resolved-composition"]["input-fingerprint"],
        native_edit["resolved-composition"]["input-fingerprint"]
    );

    let reversed = success(frontend(
        &root.0,
        &outside.0,
        &[
            "profile",
            "--platform",
            "derived",
            "--overlay",
            "overlays/last.toml",
            "--overlay",
            "overlays/first.toml",
        ],
    ));
    let reversed: Value = serde_json::from_str(&reversed).unwrap();
    assert_eq!(
        reversed["resolved-composition"]["graph"]["devices"]["imu"]["address"],
        104
    );
    assert_ne!(
        reversed["resolved-composition"]["semantic-digest"],
        semantic
    );
}

#[test]
fn cli_overlay_repairs_a_removed_alias_and_dry_run_matches_inspection() {
    let root = fixture();
    write_imu_fixture(&root.0);
    fs::create_dir_all(root.0.join("overlays")).unwrap();
    write_imu_profile(&root.0, "typed-imu", &typed_imu_profile("hardware"));
    fs::write(
        root.0.join("overlays/remove-imu.toml"),
        "remove-devices = [\"imu\"]\n",
    )
    .unwrap();
    fs::write(
        root.0.join("overlays/add-replacement.toml"),
        "[devices.replacement]\ncompatible = \"bosch,bmi270\"\nbus = \"sensor_bus\"\naddress = 105\n\
         [devices.replacement.wake]\nkind = \"periodic\"\n\
         [aliases]\nimu = \"replacement\"\n",
    )
    .unwrap();

    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let dangling = failure(frontend(
        &root.0,
        &outside.0,
        &[
            "profile",
            "--platform",
            "typed-imu",
            "--overlay",
            "overlays/remove-imu.toml",
        ],
    ));
    assert!(
        dangling.contains("aliases.imu") && dangling.contains("remove-imu.toml"),
        "{dangling}"
    );
    let profile_output = success(frontend(
        &root.0,
        &outside.0,
        &[
            "profile",
            "--platform",
            "typed-imu",
            "--overlay",
            "overlays/remove-imu.toml",
            "--overlay",
            "overlays/add-replacement.toml",
        ],
    ));
    let inspected: Value = serde_json::from_str(&profile_output).unwrap();
    assert_eq!(
        inspected["resolved-composition"]["graph"]["aliases"]["imu"],
        "replacement"
    );
    assert!(inspected["resolved-composition"]["graph"]["devices"]["imu"].is_null());
    let plan_output = success(frontend(
        &root.0,
        &root.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "typed-imu",
            "--overlay",
            "overlays/remove-imu.toml",
            "--overlay",
            "overlays/add-replacement.toml",
            "--dry-run",
        ],
    ));
    let plan: Value = serde_json::from_str(&plan_output).unwrap();
    assert_eq!(
        plan["deployment"]["resolved-composition"]["semantic-digest"],
        inspected["resolved-composition"]["semantic-digest"]
    );
    assert_eq!(plan["deployment"]["hardware"], inspected["hardware"]);
    assert_eq!(inspected["hardware"]["scope"], "declared");
    let devices = &inspected["hardware"]["controllers"]["/dev/i2c0"]["devices"];
    assert_eq!(devices["replacement"]["aliases"], serde_json::json!(["imu"]));
    assert!(devices.get("imu").is_none());

    // A named overlay is resolved before a normal build reaches Cargo too.
    fs::create_dir_all(root.0.join("tests/profiles/overlays")).unwrap();
    fs::write(
        root.0.join("tests/profiles/overlays/invalid.toml"),
        "remove-devices = [\"missing\"]\n",
    )
    .unwrap();
    fs::write(
        root.0.join("tests/profiles/typed-imu.toml"),
        format!(
            "target-os = [\"nuttx\"]\nexecution = \"nuttx\"\nboard = \"fixture:board\"\n\
             target = \"thumbv8m.main-nuttx-eabi\"\ncrossdev = \"arm-none-eabi-\"\n\
             overlays = [\"overlays/invalid.toml\"]\n[math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\nimu = \"nuttx\"\n{}",
            typed_imu_profile("hardware")
        ),
    )
    .unwrap();
    let output = frontend(
        &root.0,
        &outside.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "typed-imu",
        ],
    );
    assert!(
        output.stdout.is_empty(),
        "do not plan an invalid named overlay"
    );
    let error = failure(output);
    assert!(error.contains("unknown devices ID 'missing'"), "{error}");

    fs::remove_file(root.0.join("tests/profiles/overlays/invalid.toml")).unwrap();
    let error = failure(frontend(
        &root.0,
        &outside.0,
        &["profile", "--platform", "typed-imu"],
    ));
    assert!(error.contains("invalid.toml"), "{error}");

    for (name, parent) in [("cycle-a", "cycle-b"), ("cycle-b", "cycle-a")] {
        fs::write(
            root.0.join(format!("tests/profiles/{name}.toml")),
            format!("extends = \"{parent}\"\n"),
        )
        .unwrap();
    }
    let error = failure(frontend(
        &root.0,
        &outside.0,
        &["profile", "--platform", "cycle-a"],
    ));
    assert!(error.contains("inheritance cycle"), "{error}");
}

#[test]
fn legacy_sensor_profile_fails_before_build_or_overlay() {
    let root = fixture();
    write_imu_fixture(&root.0);
    write_imu_profile(&root.0, "legacy-imu", legacy_imu_profile());
    let base = [
        "build",
        "--manifest-path",
        "app/probe/Cargo.toml",
        "--profile",
        "legacy-imu",
        "--dry-run",
    ];
    for extra in [&[][..], &["--overlay", "unused.toml"][..]] {
        let args: Vec<_> = base.into_iter().chain(extra.iter().copied()).collect();
        let error = failure(frontend(&root.0, &root.0, &args));
        assert!(error.contains("composition"), "{error}");
    }
}

#[test]
fn build_dry_run_admits_v1_required_imu_without_sdk_and_rejects_bad_default_aliases() {
    let root = fixture();
    write_imu_fixture(&root.0);
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{original}\n[package.metadata.nxrs]\nrequired-capabilities = [\"imu\"]\n"),
    )
    .unwrap();

    let mut no_alias = typed_imu_profile("hardware");
    no_alias = no_alias.replace("imu = \"imu\"\n", "");
    write_imu_profile(&root.0, "single-device", &no_alias);
    no_alias.push_str("\n[devices.backup]\ncompatible = \"bosch,bmi270\"\nbus = \"sensor_bus\"\naddress = 105\n[devices.backup.wake]\nkind = \"periodic\"\n");
    write_imu_profile(&root.0, "ambiguous-default", &no_alias);
    let mut dangling_alias = typed_imu_profile("hardware");
    dangling_alias = dangling_alias.replace("imu = \"imu\"", "imu = \"missing\"");
    write_imu_profile(&root.0, "dangling-alias", &dangling_alias);
    write_imu_profile(&root.0, "typed-imu", &typed_imu_profile("hardware"));

    for profile in ["ambiguous-default", "dangling-alias"] {
        let output = frontend(
            &root.0,
            &root.0,
            &[
                "build",
                "--manifest-path",
                "app/probe/Cargo.toml",
                "--profile",
                profile,
                "--dry-run",
            ],
        );
        assert!(output.stdout.is_empty(), "do not publish an invalid plan");
        let error = failure(output);
        assert!(error.contains("imu"), "{profile}: {error}");
    }

    let plan: Value = serde_json::from_str(&success(frontend(
        &root.0,
        &root.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "single-device",
            "--dry-run",
        ],
    )))
    .unwrap();
    assert_eq!(plan["backend"], "nuttx");
    assert_eq!(plan["deployment"]["providers"][0]["capability"], "imu");
    assert!(!root.0.join("target").exists());
}

#[test]
fn qualification_composition_requires_an_explicit_qualification_application() {
    let root = fixture();
    write_imu_fixture(&root.0);
    write_imu_profile(
        &root.0,
        "imu-qualification",
        &typed_imu_profile("qualification"),
    );
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    let args = [
        "build",
        "--manifest-path",
        "app/probe/Cargo.toml",
        "--profile",
        "imu-qualification",
        "--dry-run",
    ];

    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("qualification-only"), "{error}");

    fs::write(
        &manifest,
        format!(
            "{original}\n[package.metadata.nxrs]\nqualification-only = true\nrequired-capabilities = [\"imu\"]\n"
        ),
    )
    .unwrap();
    let plan: Value = serde_json::from_str(&success(frontend(&root.0, &root.0, &args))).unwrap();
    assert_eq!(plan["backend"], "nuttx");
}

#[test]
fn app_discovery_reports_a_malformed_manifest() {
    let root = fixture();
    fs::write(root.0.join("app/README.md"), "application examples\n").unwrap();
    fs::create_dir(root.0.join("app/assets")).unwrap();
    let library = root.0.join("app/library");
    fs::create_dir_all(library.join("src")).unwrap();
    fs::write(library.join("Cargo.toml"), "[package]\nname = \"library\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(library.join("src/lib.rs"), "").unwrap();
    let implicit = root.0.join("app/implicit");
    fs::create_dir_all(implicit.join("src/bin")).unwrap();
    fs::write(implicit.join("Cargo.toml"), "[package]\nname = \"implicit\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(implicit.join("src/bin/one.rs"), "fn main() {}\n").unwrap();
    assert_eq!(success(frontend(&root.0, &root.0, &["apps"])), "implicit\nprobe\n");

    fs::create_dir(root.0.join("app/broken")).unwrap();
    let manifest = root.0.join("app/broken/Cargo.toml");
    fs::write(&manifest, "[package]\nname =\n").unwrap();
    // The frontend canonicalizes the workspace before discovering manifests.
    // Compare that same native spelling, including Windows verbatim paths.
    let manifest = manifest.canonicalize().unwrap();
    let output = frontend(&root.0, &root.0, &["apps"]);
    assert!(
        output.stdout.is_empty(),
        "do not publish a partial app list"
    );
    let error = failure(output);
    assert!(error.contains(manifest.to_str().unwrap()), "{error}");
    assert!(error.contains("invalid application"), "{error}");
}

#[test]
fn build_paths_are_relative_to_the_selected_root() {
    let root = fixture();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    let output = success(frontend(
        &root.0,
        &outside.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "host",
            "--out",
            "artifacts",
            "--dry-run",
        ],
    ));
    let plan: Value = serde_json::from_str(&output).unwrap();
    let canonical = root.0.canonicalize().unwrap();
    assert_eq!(
        plan["deployment"]["app_manifest"],
        canonical.join("app/probe/Cargo.toml").to_str().unwrap()
    );
    assert_eq!(
        plan["output"],
        canonical.join("artifacts").to_str().unwrap()
    );
    assert!(!root.0.join("artifacts").exists());
    assert!(!outside.0.join("artifacts").exists());

    let error = failure(frontend(
        &root.0,
        &outside.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "host",
            "--out",
            "platform/device/artifacts",
        ],
    ));
    assert!(error.contains("output overlaps source or repository metadata"));
    assert!(!root.0.join("platform/device").exists());
}

#[test]
fn malformed_application_metadata_fails_before_build_planning() {
    let root = fixture();
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    for (metadata, expected) in [
        (
            "[package.metadata]\nnxrs = \"bad\"\n",
            "package.metadata.nxrs must be a table",
        ),
        (
            "[package.metadata]\nnxrs = [\"bad\"]\n",
            "package.metadata.nxrs must be a table",
        ),
        (
            "[package.metadata.nxrs.firmare]\nstack-size = 16384\n",
            "package.metadata.nxrs.firmare",
        ),
        (
            "[package.metadata.nxrs]\npriority = 80\n",
            "package.metadata.nxrs.priority",
        ),
        (
            "[package.metadata.nxrs]\nrequired-capabilites = [\"camera\"]\n",
            "package.metadata.nxrs.required-capabilites",
        ),
        (
            "[package.metadata.nxrs]\nqualification-only = \"true\"\n",
            "package.metadata.nxrs.qualification-only must be a boolean",
        ),
    ] {
        fs::write(&manifest, format!("{original}\n{metadata}")).unwrap();
        let output = frontend(
            &root.0,
            &root.0,
            &[
                "build",
                "--manifest-path",
                "app/probe/Cargo.toml",
                "--profile",
                "host",
                "--out",
                "artifacts",
                "--dry-run",
            ],
        );
        assert!(output.stdout.is_empty(), "do not publish a defaulted plan");
        let error = failure(output);
        assert!(error.contains(expected), "{metadata}: {error}");
        assert!(!root.0.join("artifacts").exists());
    }
}

#[test]
fn deployment_preflight_rejects_misspelled_requirements_without_evidence() {
    let root = fixture();
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{original}\n[package.metadata.nxrs]\nrequired-capabilites = [\"camera\"]\n"),
    )
    .unwrap();
    let output = frontend(
        &root.0,
        &root.0,
        &[
            "check",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "host",
            "--target-os",
            env::consts::OS,
            "--out",
            "preflight.json",
        ],
    );
    assert!(
        output.stdout.is_empty(),
        "do not publish admission evidence"
    );
    let error = failure(output);
    assert!(
        error.contains("package.metadata.nxrs.required-capabilites"),
        "{error}"
    );
    assert!(!root.0.join("preflight.json").exists());
}

#[test]
fn valid_application_metadata_and_qualification_fixture_keep_working() {
    let root = fixture();
    let manifest = root.0.join("app/probe/Cargo.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    for (metadata, command) in [
        ("", "cli_probe"),
        (
            "[package.metadata.other_tool]\nfirmare = \"independent\"\n",
            "cli_probe",
        ),
        ("[package.metadata.nxrs]\n", "cli_probe"),
        (
            "[package.metadata.nxrs]\nqualification-only = false\n",
            "cli_probe",
        ),
        (
            "[package.metadata.nxrs]\nrequired-capabilities = []\nqualification-only = true\n\
             [package.metadata.nxrs.firmware]\ncommand = \"start_probe\"\npriority = 80\nstack-size = 16384\n",
            "start_probe",
        ),
    ] {
        fs::write(&manifest, format!("{original}\n{metadata}")).unwrap();
        let output = success(frontend(
            &root.0,
            &root.0,
            &[
                "build",
                "--manifest-path",
                "app/probe/Cargo.toml",
                "--profile",
                "host",
                "--out",
                "artifacts",
                "--dry-run",
            ],
        ));
        let plan: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(plan["bin"], "cli-probe");
        assert_eq!(plan["command"], command);
        assert!(!root.0.join("artifacts").exists());
    }

    // Preserve the real qualification entry, not only a synthetic metadata table.
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = success(frontend(
        &repository,
        &root.0,
        &[
            "build",
            "--manifest-path",
            "tests/service-footprint/Cargo.toml",
            "--profile",
            env::consts::OS,
            "--dry-run",
        ],
    ));
    let plan: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(plan["bin"], "cq-scale");
    assert_eq!(plan["command"], "cq_scale");
}

#[test]
fn dry_run_rejects_options_for_another_backend() {
    let root = fixture();
    for profile in ["host", "browser"] {
        for (option, value) in [
            ("--kconfig-enable", "NSH_NETINIT"),
            ("--kconfig-set", "DEFAULT_TASK_STACKSIZE=8192"),
        ] {
            let error = failure(frontend(
                &root.0,
                &root.0,
                &[
                    "build",
                    "--app",
                    "probe",
                    "--profile",
                    profile,
                    option,
                    value,
                    "--dry-run",
                ],
            ));
            assert!(error.contains("NuttX"), "{profile}: {error}");
        }
    }
    let error = failure(frontend(
        &root.0,
        &root.0,
        &[
            "build",
            "--app",
            "probe",
            "--profile",
            "host",
            "--panic-diagnostics",
            "--dry-run",
        ],
    ));
    assert!(error.contains("NuttX"), "{error}");
    let error = failure(frontend(
        &root.0,
        &root.0,
        &["build", "--panic-diagnostics", "--panic-immediate-abort"],
    ));
    assert!(error.contains("--panic-diagnostics conflicts"), "{error}");
    for args in [
        vec!["--html", "template.html"],
        vec!["--unmodified-browser-std"],
    ] {
        let mut command = vec!["build", "--app", "probe", "--profile", "host", "--dry-run"];
        command.extend(args);
        let error = failure(frontend(&root.0, &root.0, &command));
        assert!(
            error.contains("browser switches require a web profile"),
            "{error}"
        );
    }
    assert!(!root.0.join("target").exists());
}

#[test]
fn malformed_and_conflicting_kconfig_requests_fail_before_reading_build_inputs() {
    let root = fixture();
    for assignment in [
        "",
        "PORT",
        "=2222",
        "lowercase=1",
        "BAD-NAME=1",
        "CONFIG_PORT=2222",
        "PORT=",
        "PORT= 2222",
        "PORT=1\nCONFIG_NET=y",
        "PORT=1\r",
        "PORT=0x",
        "PORT=0xzz",
        "PORT=1.5",
        "PORT=true",
        "PATH=/etc/keys",
        "PATH=\"unterminated",
        "PATH=\"extra\"quotes\"",
        "PATH=\"line\nbreak\"",
        r#"PATH="unsupported\n""#,
        r#"PATH="trailing\""#,
    ] {
        let error = failure(frontend(
            &root.0,
            &root.0,
            &["build", "--kconfig-set", assignment],
        ));
        assert!(error.contains("Kconfig"), "{assignment:?}: {error}");
        assert!(!error.contains("choose one --app"), "{error}");
    }
    // An OS argument vector cannot contain NUL; check programmatic callers too.
    assert!(nxrs_build::build::Options {
        set: vec!["PATH=\"null\0byte\"".into()],
        ..nxrs_build::build::Options::default()
    }
    .validate()
    .is_err());
    let error = failure(frontend(&root.0, &root.0, &["build", "--kconfig-set"]));
    assert!(error.contains("missing Kconfig assignment"), "{error}");
    for options in [
        ["--kconfig-set", "PORT=2222", "--kconfig-set", "PORT=2200"],
        ["--kconfig-enable", "NET", "--kconfig-set", "NET=n"],
        ["--kconfig-disable", "NET", "--kconfig-set", "NET=y"],
        ["--kconfig-enable", "NET", "--kconfig-set", "NET=7"],
    ] {
        let args: Vec<_> = ["build"].into_iter().chain(options).collect();
        let error = failure(frontend(&root.0, &root.0, &args));
        assert!(error.contains("Conflicting Kconfig request:"), "{error}");
    }
    assert!(!root.0.join("target").exists());
}

#[test]
fn diagnostic_profile_validates_target_and_owns_native_settings() {
    let root = fixture();
    let path = root.0.join("tests/profiles/diagnostic-test.toml");
    let profile = "execution = 'nuttx'\nboard = 'fixture:board'\ntarget = 'thumbv8m.main-nuttx-eabi'\n[math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\n[build]\n";
    let args = [
        "build", "--app", "probe", "--profile", "diagnostic-test", "--dry-run",
    ];
    fs::write(&path, format!("{profile}diagnostics = true\n")).unwrap();
    success(frontend(&root.0, &root.0, &args));
    let missing_macros: Vec<_> = args
        .into_iter()
        .chain(["--kconfig-set", "DEBUG_SYMBOLS_LEVEL=\"-g\""])
        .collect();
    let error = failure(frontend(&root.0, &root.0, &missing_macros));
    assert!(error.contains("build.diagnostics requirement"), "{error}");
    fs::write(&path, format!("{profile}diagnostics = true\ndiagnostics-trace-bytes = 65536\ndiagnostics-heap-backtrace-depth = 4\n")).unwrap();
    success(frontend(&root.0, &root.0, &args));
    let buffer_conflict: Vec<_> = args.into_iter()
        .chain(["--kconfig-set", "DRIVERS_NOTERAM_BUFSIZE=8192"])
        .collect();
    let error = failure(frontend(&root.0, &root.0, &buffer_conflict));
    assert!(error.contains("build.diagnostics requirement"), "{error}");
    let capture_conflict: Vec<_> = args.into_iter()
        .chain(["--kconfig-set", "SYSTEM_TRACE_CAPTURE=n"])
        .collect();
    let error = failure(frontend(&root.0, &root.0, &capture_conflict));
    assert!(error.contains("build.diagnostics requirement"), "{error}");
    for (setting, reason) in [
        ("diagnostics-trace-bytes = 3", "diagnostics-trace-bytes"),
        ("diagnostics-trace-bytes = 4097", "diagnostics-trace-bytes"),
        ("diagnostics-trace-bytes = 4194308", "diagnostics-trace-bytes"),
        ("diagnostics-trace-bytes = '65536'", "diagnostics-trace-bytes"),
        ("diagnostics-heap-backtrace-depth = 17", "diagnostics-heap-backtrace-depth"),
        ("diagnostics-heap-backtrace-depth = -1", "diagnostics-heap-backtrace-depth"),
    ] {
        fs::write(&path, format!("{profile}diagnostics = true\n{setting}\n")).unwrap();
        let error = failure(frontend(&root.0, &root.0, &args));
        assert!(error.contains(reason), "{error}");
    }
    fs::write(&path, format!("{profile}diagnostics = false\ndiagnostics-trace-bytes = 65536\n")).unwrap();
    assert!(failure(frontend(&root.0, &root.0, &args)).contains("require build.diagnostics"));
    fs::write(&path, format!("{profile}diagnostics = true\n")).unwrap();
    let conflict: Vec<_> = args.into_iter()
        .chain(["--kconfig-disable", "MM_ALLOC_REQUEST_TRACE"])
        .collect();
    let error = failure(frontend(&root.0, &root.0, &conflict));
    assert!(error.contains("build.diagnostics requirement"), "{error}");

    fs::write(&path, format!("{profile}diagnostics = false\n")).unwrap();
    success(frontend(&root.0, &root.0, &conflict));
    success(frontend(&root.0, &root.0, &missing_macros));
    fs::write(&path, format!("{profile}diagnostics = 'true'\n")).unwrap();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("build.diagnostics must be a boolean"), "{error}");

    fs::write(&path, format!("{profile}diagnostics = true\nprotected-runtime = true\n")).unwrap();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("build.diagnostics requires flat NuttX"), "{error}");
}

#[test]
fn esp32s3_diagnostics_admit_smp_with_shared_clock_before_native_preparation() {
    let root = fixture();
    let path = root.0.join("tests/profiles/diagnostic-test.toml");
    let profile = "execution = 'nuttx'\nboard = 'fixture:board'\ntarget = 'xtensa-esp32s3-nuttx'\n[math]\nlibrary='toolchain'\nf32='hardware'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\n[build]\ndiagnostics = true\n";
    fs::write(&path, profile).unwrap();
    let args = ["build", "--app", "probe", "--profile", "diagnostic-test", "--dry-run"];
    for request in [["--kconfig-enable", "SMP"], ["--kconfig-set", "SMP=y"], ["--kconfig-disable", "SMP"]] {
        let command: Vec<_> = args.into_iter().chain(request).collect();
        success(frontend(&root.0, &root.0, &command));
    }
    fs::write(&path, format!("cpus = 2\n{profile}")).unwrap();
    success(frontend(&root.0, &root.0, &args));
    for request in [["--kconfig-enable", "PERF_OVERFLOW_CORRECTION"],
                    ["--kconfig-disable", "ESP32S3_SYSTIMER_PERF"]] {
        let command: Vec<_> = args.into_iter().chain(request).collect();
        let error = failure(frontend(&root.0, &root.0, &command));
        assert!(error.contains("build.diagnostics requirement"), "{error}");
    }
    assert!(!root.0.join("target").exists(), "preflight must not prepare native output");
}

#[test]
fn native_dry_run_reports_literal_requests_and_preserves_required_configuration() {
    let root = fixture();
    fs::write(
        root.0.join("tests/profiles/native-test.toml"),
        "execution = \"nuttx\"\nboard = \"fixture:board\"\ntarget = \"thumbv8m.main-nuttx-eabi\"\n\
         [math]\nlibrary='toolchain'\nf32='software'\nf64='software'\nsoftware-reason='Explicit CLI test arithmetic selection.'\n[hal]\n[kconfig.values]\nBUFFER_SIZE = 4096\n",
    )
    .unwrap();
    let base = [
        "build",
        "--app",
        "probe",
        "--profile",
        "native-test",
        "--out",
        "artifacts",
        "--dry-run",
    ];
    fs::write(root.0.join("trace.conf"), "CONFIG_TLS_NELEM=1\n").unwrap();
    let args: Vec<_> = base.into_iter().chain(["--overlay", "trace.conf"]).collect();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("builder requirement") && error.contains("trace.conf:1"), "{error}");
    fs::write(root.0.join("trace.overlay.toml"), "[kconfig.values]\nTLS_NELEM=1\n").unwrap();
    let args: Vec<_> = base.into_iter().chain(["--overlay", "trace.overlay.toml"]).collect();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("builder requirement") && error.contains("kconfig.values.TLS_NELEM"), "{error}");
    fs::write(root.0.join("trace.overlay.toml"), "[kconfig.require]\nBUFFER_SIZE=8192\n").unwrap();
    let error = failure(frontend(&root.0, &root.0, &args));
    assert!(error.contains("kconfig.require"), "{error}");
    fs::write(root.0.join("trace.overlay.toml"), "[kconfig.values]\nBUFFER_SIZE=8192\n").unwrap();
    success(frontend(&root.0, &root.0, &args));
    let error = failure(frontend(
        &root.0,
        &root.0,
        &["profile", "--platform", "host", "--overlay", "trace.conf"],
    ));
    assert!(error.contains("Kconfig overlays require a NuttX board"), "{error}");
    let request = [
        "--kconfig-enable",
        "NET_IPv4",
        "--kconfig-set",
        "NET_IPv4=y",
        "--kconfig-set",
        "PORT=2222",
        "--kconfig-set",
        "PORT=2222",
        "--kconfig-set",
        "OFFSET=0x20000",
        "--kconfig-set",
        "LIMIT=-1",
        "--kconfig-set",
        "MODULE=m",
        "--kconfig-set",
        "EMPTY=\"\"",
        "--kconfig-set",
        r#"BANNER="literal $value `text` = \"quoted\" \\ path""#,
    ];
    let args: Vec<_> = base.into_iter().chain(request).collect();
    let plan: Value = serde_json::from_str(&success(frontend(&root.0, &root.0, &args))).unwrap();
    assert_eq!(plan["backend"], "nuttx");
    assert_eq!(plan["kconfig_overrides"]["PORT"], "2222");
    assert_eq!(plan["kconfig_overrides"]["NET_IPv4"], "y");
    assert_eq!(plan["kconfig_overrides"]["OFFSET"], "0x20000");
    assert_eq!(plan["kconfig_overrides"]["LIMIT"], "-1");
    assert_eq!(plan["kconfig_overrides"]["MODULE"], "m");
    assert_eq!(plan["kconfig_overrides"]["EMPTY"], "\"\"");
    assert_eq!(
        plan["kconfig_overrides"]["BANNER"],
        r#""literal $value `text` = \"quoted\" \\ path""#
    );
    for (option, assignment, diagnostic) in [
        ("--kconfig-set", "TLS_NELEM=1", "builder requirement"),
        ("--kconfig-set", "NSH_DISABLEBG=n", "builder requirement"),
        ("--kconfig-disable", "DEV_URANDOM", "builder requirement"),
        ("--kconfig-disable", "FS_LARGEFILE", "builder requirement"),
        ("--kconfig-set", "SIG_DEFAULT=y", "builder requirement"),
    ] {
        let args: Vec<_> = base.into_iter().chain([option, assignment]).collect();
        let output = frontend(&root.0, &root.0, &args);
        assert!(
            output.stdout.is_empty(),
            "do not publish a conflicting plan"
        );
        let error = failure(output);
        assert!(error.contains(diagnostic), "{assignment}: {error}");
    }
    assert!(!root.0.join("artifacts").exists());
    assert!(!root.0.join("target").exists());
}

#[test]
fn feature_lists_preserve_the_profile_owned_model_policy() {
    let root = fixture();
    for flag in ["--feature", "--features"] {
        let error = failure(frontend(
            &root.0,
            &root.0,
            &["build", flag, "first, detector/pico-model"],
        ));
        assert!(
            error.contains("model dependencies follow the profile"),
            "{error}"
        );
    }
    let error = failure(frontend(&root.0, &root.0, &["build", "--features", ",  "]));
    assert!(error.contains("missing Cargo feature list"), "{error}");
}

#[test]
fn host_build_preserves_optional_workspace_edges_in_the_consumer_lockfile() {
    let root = fixture();
    let app = root.0.join("app/probe");
    let manifest = app.join("Cargo.toml");
    fs::write(
        &manifest,
        format!(
            "{}\n[dependencies]\nsensor={{path=\"sensor\"}}\n",
            fs::read_to_string(&manifest).unwrap()
        ),
    )
    .unwrap();
    for (name, dependencies) in [
        (
            "sensor",
            "[dependencies]\nmarker={path=\"../marker\",optional=true}\n",
        ),
        ("marker", ""),
    ] {
        fs::create_dir_all(app.join(name).join("src")).unwrap();
        fs::write(
            app.join(name).join("Cargo.toml"),
            format!(
                "[package]\nname=\"{name}\"\nversion=\"0.0.0\"\nedition=\"2021\"\n{dependencies}"
            ),
        )
        .unwrap();
        fs::write(app.join(name).join("src/lib.rs"), "").unwrap();
    }
    success(
        Command::new(env!("CARGO"))
            .current_dir(&app)
            .args(["generate-lockfile", "--offline"])
            .output()
            .unwrap(),
    );
    let lock = fs::read(app.join("Cargo.lock")).unwrap();
    // App loading canonicalizes this path. On Windows, Cargo 1.90 can drop
    // optional workspace edges when given that verbatim spelling.
    success(frontend(
        &root.0,
        &root.0,
        &[
            "build",
            "--app",
            "probe",
            "--profile",
            "host",
            "--out",
            "artifacts",
        ],
    ));
    assert_eq!(fs::read(app.join("Cargo.lock")).unwrap(), lock);
}

#[test]
fn cargo_receives_repeated_feature_lists_and_no_default_features() {
    let root = fixture();
    let outside = TempDir::new(&env::temp_dir()).unwrap();
    fs::write(
        root.0.join("app/probe/src/main.rs"),
        r#"#[cfg(feature = "default-marker")]
compile_error!("default features must be disabled");
#[cfg(not(all(feature = "first", feature = "second", feature = "third", feature = "fourth")))]
compile_error!("all requested features must reach Cargo");
fn main() {}
"#,
    )
    .unwrap();
    success(frontend(
        &root.0,
        &outside.0,
        &[
            "build",
            "--manifest-path",
            "app/probe/Cargo.toml",
            "--profile",
            "host",
            "--features",
            "first, second",
            "--features",
            "third",
            "--feature",
            "fourth",
            "--no-default-features",
            "--out",
            "artifacts",
        ],
    ));
    assert!(root
        .0
        .join("artifacts/cargo/release")
        .join(format!("cli-probe{}", env::consts::EXE_SUFFIX))
        .is_file());
    let receipt: Value =
        serde_json::from_slice(&fs::read(root.0.join("artifacts/resolved-profile.json")).unwrap())
            .unwrap();
    assert_eq!(receipt["profile"], "host");
    assert_eq!(receipt["os"], env::consts::OS);
    assert!(!outside.0.join("artifacts").exists());

    let profile = host_profile(&root.0);
    let original = fs::read_to_string(&profile).unwrap();
    fs::write(&profile, format!("{original}\n[cargo]\ndefault-features=false\n[cargo.features]\nfirst=true\ndefault-marker=true\nthird=true\n")).unwrap();
    let overlay = root.0.join("tests/profiles/features.overlay.toml");
    fs::write(&overlay, "[cargo.features]\ndefault-marker=false\nsecond=true\n").unwrap();
    success(frontend(&root.0, &outside.0, &[
        "build", "--app", "probe", "--profile", "host", "--overlay", "tests/profiles/features.overlay.toml",
        "--features", "fourth", "--out", "artifacts",
    ]));
    let receipt: Value = serde_json::from_slice(&fs::read(root.0.join("artifacts/provider-selection.json")).unwrap()).unwrap();
    assert_eq!(receipt["cargo"]["default-features"], false);
    assert_eq!(receipt["dependency_resolution"]["package_features"].as_object().unwrap().values().next().unwrap(), &json!(["first", "fourth", "second", "third"]));
}
