//! Configure Zed from the native host profile or a prepared NuttX build.
use crate::targets;
use nxrs_build::{build, output, profile::Profile, read_json, run, write_json, Result, TempDir};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const DEFAULT_SETTINGS: &str = include_str!("../../../.zed/settings.default.json");

/// Refresh an editor already bound to this output. Other open projects keep
/// their selected context. The new prepared receipts are available either way.
pub fn refresh(root: &Path, out: &Path) -> Result<()> {
    let settings = root.join(".zed/settings.json");
    if !settings.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let data = read_json(&settings)?;
    let previous = data
        .pointer("/lsp/rust-analyzer/initialization_options/cargo/extraEnv/NXRS_RESOLVED_PROFILE")
        .and_then(Value::as_str)
        .and_then(|path| Path::new(path).parent());
    let out = out.canonicalize().map_err(|e| e.to_string())?;
    if previous.is_some_and(|path| path == out) {
        let mut cargo = nuttx_settings(root, &out)?;
        check_metadata(root, &cargo)?;
        if let Some(identity) = data.pointer(
            "/lsp/rust-analyzer/initialization_options/cargo/extraEnv/NXRS_EDITOR_SELECTION",
        ) {
            cargo["extraEnv"]["NXRS_EDITOR_SELECTION"] = identity.clone();
        }
        install_settings(root, cargo, false, false)?;
    }
    Ok(())
}

pub fn select(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [action] if action == "select" => choose_app_target(root),
        [action, identity] if action == "select" => select_app_target(root, identity),
        [action] if action == "select-profile" => choose_profile(root),
        [action] if action == "check" => check_active(root),
        [action, profile, manifest, directory] if action == "prepare" => prepare_profile(
            root,
            profile,
            &root.join(manifest),
            &root.join(directory),
            None,
        ),
        [action, profile, manifest, directory, identity] if action == "prepare" => prepare_profile(
            root,
            profile,
            &root.join(manifest),
            &root.join(directory),
            Some(identity),
        ),
        _ => apply(root, args, true),
    }
}

fn prompt(message: &str) -> Result<String> {
    print!("{message}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .map_err(|e| e.to_string())?;
    Ok(input.trim().to_owned())
}

fn choose_name(message: &str, choices: &[String]) -> Result<Option<String>> {
    for (index, choice) in choices.iter().enumerate() {
        println!("{}. {choice}", index + 1);
    }
    let input = prompt(message)?;
    if input.is_empty() {
        return Ok(None);
    }
    let choice = match input.parse::<usize>() {
        Ok(index) => index.checked_sub(1).and_then(|index| choices.get(index)),
        Err(_) => choices.iter().find(|choice| *choice == &input),
    };
    Ok(Some(choice.ok_or("invalid selection")?.clone()))
}

fn choose_app_target(root: &Path) -> Result<()> {
    apply(root, &["status".into()], false)?;
    println!("Choose an application:");
    let apps: Vec<_> = crate::application_names(root)?
        .into_iter()
        .map(|name| name.replace('-', "_"))
        .collect();
    let Some(app_name) = choose_name("Application number or name (Enter to cancel): ", &apps)?
    else {
        return Ok(());
    };
    let app = build::App::load(&targets::app_path(root, &app_name)?, None)?;
    let compatible: Vec<_> = targets::names(root)?
        .into_iter()
        .filter(|target| editor_target(root, &app, target).is_ok())
        .collect();
    if compatible.is_empty() {
        return Err(format!("No compatible editor target for {app_name}"));
    }
    println!("Choose a target for {app_name}:");
    let Some(target) = choose_name("Target number or name (Enter to cancel): ", &compatible)?
    else {
        return Ok(());
    };
    select_app_target(root, &format!("{app_name}-{target}"))
}

fn editor_target(root: &Path, app: &build::App, target: &str) -> Result<Profile> {
    let profile = targets::resolve(root, app, target, &[])?;
    let os = if profile.data.get("board").is_some() {
        "nuttx"
    } else {
        if profile.data["execution"] == "web" {
            return Err("browser editor preparation is not supported".into());
        }
        env::consts::OS
    };
    nxrs_build::deployment::validate(root, &app.manifest, &profile, os)?;
    Ok(profile)
}

fn select_app_target(root: &Path, identity: &str) -> Result<()> {
    let (app_name, target) = targets::split(identity)?;
    let app = build::App::load(&targets::app_path(root, app_name)?, None)?;
    let profile = editor_target(root, &app, target)?;
    let canonical = targets::identity(root, &app, target)?;
    let identity = canonical.as_str();
    let directory = root.join("target/editor").join(identity);
    if profile.data.get("board").is_some() {
        if directory.join("resolved-profile.json").is_file() {
            if let Ok(cargo) = cached_nuttx(root, &directory, &app, profile.name()) {
                return activate_selection(root, cargo, false, identity);
            }
        }
        return prepare_nuttx(root, &app, &profile, &directory, Some(identity));
    }
    let before = fs::read(root.join(".zed/settings.json")).ok();
    let cargo = host_settings(root, &app, &profile, &directory)?;
    check_metadata(root, &cargo)?;
    check_build_scripts(root, &cargo)?;
    if fs::read(root.join(".zed/settings.json")).ok() != before {
        println!("Prepared {identity}; another editor selection is now active.");
        return Ok(());
    }
    activate_selection(root, cargo, true, identity)
}

fn activate_selection(
    root: &Path,
    mut cargo: Value,
    check_on_save: bool,
    identity: &str,
) -> Result<()> {
    cargo["extraEnv"]["NXRS_EDITOR_SELECTION"] = json!(identity);
    install_settings(root, cargo, check_on_save, true)
}

fn host_settings(
    root: &Path,
    app: &build::App,
    profile: &Profile,
    directory: &Path,
) -> Result<Value> {
    let command = build::prepare_host(root, app, profile, directory, &build::Options::default())?;
    let mut extra_env = serde_json::Map::new();
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            extra_env.insert(
                name.to_str()
                    .ok_or("invalid Cargo environment name")?
                    .into(),
                json!(value.to_str().ok_or("invalid Cargo environment value")?),
            );
        }
    }
    extra_env.insert("CARGO_TARGET_DIR".into(), json!("target/rust-analyzer"));
    let mut check = vec![
        "cargo",
        "check",
        "--locked",
        "-p",
        &app.package,
        "--message-format=json",
    ];
    let mut features = Vec::new();
    let mut arguments = command.get_args();
    while let Some(argument) = arguments.next() {
        if argument == "--features" {
            let feature = arguments
                .next()
                .and_then(|value| value.to_str())
                .ok_or("missing Cargo feature")?;
            check.extend(["--features", feature]);
            features.push(if feature.contains('/') {
                feature.to_owned()
            } else {
                format!("{}/{feature}", app.package)
            });
        }
    }
    Ok(
        json!({"extraEnv": extra_env, "features": features, "buildScripts": {"enable": true, "overrideCommand": check}}),
    )
}

fn choose_profile(root: &Path) -> Result<()> {
    let directory = root.join("target/editor");
    let mut builds = Vec::new();
    if directory.try_exists().map_err(|e| e.to_string())? {
        for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if let Ok(receipt) = read_json(&path.join("resolved-profile.json")) {
                if let Some(profile) = receipt["profile"].as_str() {
                    let custom = receipt["cli_overlays"]
                        .as_array()
                        .is_some_and(|overlays| !overlays.is_empty());
                    builds.push((path, profile.to_owned(), custom));
                }
            }
        }
        builds.sort();
    }
    let mut profiles = nxrs_build::profile::nuttx_product_profiles(root)?;
    let product_count = profiles.len();
    for (name, board) in nxrs_build::profile::nuttx_profiles(root, true)? {
        if !profiles.iter().any(|(profile, _)| profile == &name) {
            profiles.push((name, board));
        }
    }
    let extra_builds: Vec<_> = builds
        .iter()
        .filter(|(_, name, custom)| *custom || !profiles.iter().any(|(profile, _)| profile == name))
        .collect();

    apply(root, &["status".into()], false)?;
    println!("1. Host ({})", env::consts::OS);
    for (index, (name, board)) in profiles.iter().enumerate() {
        if index == product_count {
            println!("Qualification profiles:");
        }
        let prepared = builds
            .iter()
            .any(|(_, profile, custom)| profile == name && !custom);
        let state = if prepared {
            "cached build available"
        } else {
            "prepare on selection"
        };
        println!("{}. {name} ({board}, {state})", index + 2);
    }
    for (index, (path, profile, _)) in extra_builds.iter().enumerate() {
        println!(
            "{}. {profile} ({})",
            profiles.len() + index + 2,
            path.display()
        );
    }
    let choice =
        prompt("Select a number, profile name or prepared build directory (Enter to cancel): ")?;
    if choice.is_empty() {
        return Ok(());
    }
    match choice.parse::<usize>() {
        Ok(1) => apply(root, &["host".into()], true),
        Ok(index) => {
            let index = index.checked_sub(2).ok_or("invalid editor selection")?;
            if let Some((profile, _)) = profiles.get(index) {
                return select_nuttx(root, profile, &builds);
            }
            let (path, _, _) = extra_builds
                .get(index.saturating_sub(profiles.len()))
                .ok_or("invalid editor selection")?;
            apply(
                root,
                &[
                    "--build-dir".into(),
                    path.to_str().ok_or("invalid build directory")?.into(),
                ],
                true,
            )
        }
        Err(_) if nxrs_build::profile::profile_path(root, &choice).is_ok() => {
            select_nuttx(root, &choice, &builds)
        }
        Err(_) => apply(root, &["--build-dir".into(), choice], true),
    }
}

fn select_nuttx(root: &Path, name: &str, builds: &[(PathBuf, String, bool)]) -> Result<()> {
    let Some((app, profile)) = choose_product(root, name)? else {
        return Ok(());
    };
    for (path, _, _) in builds
        .iter()
        .filter(|(_, profile, custom)| profile == name && !custom)
    {
        if let Ok(cargo) = cached_nuttx(root, path, &app, name) {
            return install_settings(root, cargo, false, true);
        }
    }
    let directory = root
        .join("target/editor")
        .join(format!("{}--{}", name, app.package));
    prepare_nuttx(root, &app, &profile, &directory, None)
}

fn cached_nuttx(root: &Path, directory: &Path, app: &build::App, name: &str) -> Result<Value> {
    let receipt = read_json(&directory.join("resolved-profile.json"))?;
    let selection = read_json(&directory.join("provider-selection.json"))?;
    let manifest = selection["app_manifest"]
        .as_str()
        .and_then(|path| Path::new(path).canonicalize().ok());
    if receipt["profile"] != name
        || receipt["cli_overlays"]
            .as_array()
            .is_some_and(|overlays| !overlays.is_empty())
        || manifest.as_ref() != Some(&app.manifest)
    {
        return Err("cached build uses another application or configuration".into());
    }
    let cargo = nuttx_settings(root, directory)?;
    check_metadata(root, &cargo)?;
    check_build_scripts(root, &cargo)?;
    Ok(cargo)
}

fn prepare_nuttx(
    root: &Path,
    app: &build::App,
    profile: &Profile,
    directory: &Path,
    identity: Option<&str>,
) -> Result<()> {
    let name = profile.name();
    let target = profile.data["target"]
        .as_str()
        .ok_or("missing profile target")?;
    let mut worker = Command::new(env::current_exe().map_err(|e| e.to_string())?);
    worker
        .current_dir(root)
        .args(["editor", "prepare", name])
        .arg(&app.manifest)
        .arg(directory);
    if let Some(identity) = identity {
        worker.arg(identity);
    }
    let environment = tool_environment(root, target)?;
    for (key, value) in environment
        .as_object()
        .ok_or("invalid editor tool environment")?
    {
        worker.env(
            key,
            value
                .as_str()
                .ok_or("invalid editor tool environment value")?,
        );
    }
    if let Some(identity) = identity {
        println!("Preparing {identity} in the background task…");
    } else {
        println!(
            "Preparing {name} for {} in the background task…",
            app.package
        );
    }
    run(&mut worker)
}

fn tool_environment(root: &Path, target: &str) -> Result<Value> {
    let path = root
        .join("target/editor")
        .join(format!("{target}.env.json"));
    if path.try_exists().map_err(|e| e.to_string())? {
        read_json(&path)
    } else {
        Ok(json!({}))
    }
}

fn choose_product(
    root: &Path,
    name: &str,
) -> Result<Option<(build::App, nxrs_build::profile::Profile)>> {
    nxrs_build::profile::Profile::resolve(root, name)?;
    let metadata: Value =
        serde_json::from_str(&output(Command::new("cargo").current_dir(root).args([
            "metadata",
            "--no-deps",
            "--locked",
            "--format-version",
            "1",
        ]))?)
        .map_err(|error| error.to_string())?;
    let mut candidates = Vec::new();
    for package in metadata["packages"]
        .as_array()
        .ok_or("missing workspace packages")?
    {
        let manifest = Path::new(
            package["manifest_path"]
                .as_str()
                .ok_or("missing package manifest")?,
        )
        .canonicalize()
        .map_err(|error| error.to_string())?;
        let product = manifest.starts_with(root.join("app"));
        let fixture = manifest.starts_with(root.join("tests"))
            && (manifest.starts_with(root.join("tests/nuttx-std"))
                || package["metadata"]["nxrs"].is_object());
        let executable = package["targets"].as_array().is_some_and(|targets| {
            targets.iter().any(|target| {
                target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
            })
        });
        if (product || fixture) && executable && editor_product(root, name, &manifest).is_ok() {
            candidates.push(manifest);
        }
    }
    if candidates.is_empty() {
        return Err(format!(
            "No compatible workspace application or test fixture for {name}"
        ));
    }
    candidates.sort();
    println!("Choose an application or test fixture for {name}:");
    for (index, manifest) in candidates.iter().enumerate() {
        println!(
            "{}. {}",
            index + 1,
            manifest.strip_prefix(root).unwrap_or(manifest).display()
        );
    }
    let choice = prompt("Application number or Cargo.toml path (Enter to cancel): ")?;
    if choice.is_empty() {
        return Ok(None);
    }
    let manifest = if let Ok(index) = choice.parse::<usize>() {
        candidates
            .get(
                index
                    .checked_sub(1)
                    .ok_or("invalid application selection")?,
            )
            .ok_or("invalid application selection")?
            .clone()
    } else {
        let manifest = root
            .join(choice)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if !candidates.contains(&manifest) {
            return Err("choose a compatible application or test fixture from the list".into());
        }
        manifest
    };
    editor_product(root, name, &manifest).map(Some)
}

fn editor_product(
    root: &Path,
    name: &str,
    manifest: &Path,
) -> Result<(build::App, nxrs_build::profile::Profile)> {
    let app = build::App::load(manifest, None)?;
    let profile =
        nxrs_build::profile::Profile::resolve_for_manifest(root, name, &[], Some(&app.manifest))?;
    nxrs_build::deployment::validate(root, &app.manifest, &profile, "nuttx")?;
    Ok((app, profile))
}

fn prepare_profile(
    root: &Path,
    name: &str,
    manifest: &Path,
    directory: &Path,
    identity: Option<&str>,
) -> Result<()> {
    let settings = root.join(".zed/settings.json");
    let before = fs::read(&settings).ok();
    let (app, profile) = editor_product(root, name, manifest)?;
    let options = build::Options::default();
    // Resolve and prepare the same inputs as a product build, without linking a firmware image.
    let report = nxrs_build::nuttx::inspect_config(root, &app, &profile, &options)?;
    nxrs_build::nuttx_config::check_report(&report)?;
    let config = report["config"]
        .as_str()
        .ok_or("missing effective configuration")?;
    nxrs_build::nuttx::prepare_config(root, &app, &profile, directory, &options, config)?;
    let cargo = nuttx_settings(root, directory)?;
    check_metadata(root, &cargo)?;
    check_build_scripts(root, &cargo)?;
    if fs::read(&settings).ok() != before {
        println!("Prepared {name}; another editor selection is now active. Select the prepared profile to use it.");
        return Ok(());
    }
    match identity {
        Some(identity) => activate_selection(root, cargo, false, identity),
        None => install_settings(root, cargo, false, true),
    }
}

fn editor_command(root: &Path, cargo: &Value) -> Result<Command> {
    let executable = cargo["buildScripts"]["overrideCommand"][0]
        .as_str()
        .ok_or("missing editor Cargo command; select a profile")?;
    let mut command = Command::new(executable);
    command.current_dir(root);
    for (name, value) in cargo["extraEnv"]
        .as_object()
        .ok_or("missing editor environment")?
    {
        command.env(
            name,
            value.as_str().ok_or("invalid editor environment value")?,
        );
    }
    Ok(command)
}

fn check_metadata(root: &Path, cargo: &Value) -> Result<()> {
    let mut command = editor_command(root, cargo)?;
    command
        .args([
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"));
    if let Some(target) = cargo["target"].as_str() {
        command.args(["--filter-platform", target]);
    }
    if let Some(features) = cargo["features"].as_array() {
        for feature in features {
            command.args([
                "--features",
                feature.as_str().ok_or("invalid editor feature")?,
            ]);
        }
    }
    if cargo["noDefaultFeatures"].as_bool() == Some(true) {
        command.arg("--no-default-features");
    }
    if let Some(arguments) = cargo["extraArgs"].as_array() {
        for argument in arguments {
            command.arg(argument.as_str().ok_or("invalid editor Cargo argument")?);
        }
    }
    command.stdout(Stdio::null());
    run(&mut command).map_err(|error| format!("Editor Cargo metadata failed: {error}"))
}

fn check_active(root: &Path) -> Result<()> {
    let settings = read_json(&root.join(".zed/settings.json"))?;
    let server = &settings["lsp"]["rust-analyzer"];
    let mut cargo = server["initialization_options"]["cargo"].clone();
    if let Some(env) = server["binary"]["env"].as_object() {
        let extra = cargo["extraEnv"]
            .as_object_mut()
            .ok_or("missing editor environment")?;
        for (name, value) in env {
            extra.entry(name.clone()).or_insert_with(|| value.clone());
        }
    }
    if let Some(identity) = cargo["extraEnv"]["NXRS_EDITOR_SELECTION"].as_str() {
        let (app_name, target) = targets::split(identity)?;
        let app = build::App::load(&targets::app_path(root, app_name)?, None)?;
        let profile = editor_target(root, &app, target)?;
        if cargo["extraEnv"]["NXRS_PLATFORM"] != profile.name() {
            return Err(format!(
                "Configuration for {identity} has changed; select it again"
            ));
        }
    }
    let mut projects = vec![root.to_owned()];
    if let Some(linked) = server["initialization_options"]["linkedProjects"].as_array() {
        for manifest in linked.iter().filter_map(Value::as_str) {
            let manifest = root.join(manifest);
            if manifest.file_name().is_some_and(|name| name == "Cargo.toml") {
                let directory = manifest.parent().ok_or("missing Cargo project directory")?;
                if !projects.iter().any(|project| project == directory) {
                    projects.push(directory.to_owned());
                }
            }
        }
    }
    for project in &projects {
        check_metadata(project, &cargo)?;
    }
    println!("PASS: editor Cargo metadata");
    for project in &projects {
        check_build_scripts(project, &cargo)?;
    }
    println!("PASS: editor Cargo build scripts");
    Ok(())
}

fn check_build_scripts(root: &Path, cargo: &Value) -> Result<()> {
    let args = cargo["buildScripts"]["overrideCommand"]
        .as_array()
        .ok_or("missing editor Cargo command")?;
    let mut command = editor_command(root, cargo)?;
    for arg in &args[1..] {
        command.arg(arg.as_str().ok_or("invalid editor Cargo argument")?);
    }
    command.stdout(Stdio::null());
    run(&mut command)
}

fn apply(root: &Path, args: &[String], announce: bool) -> Result<()> {
    let directory = root.join(".zed");
    let path = directory.join("settings.json");
    let (cargo, check_on_save) = match args {
        [command] if command == "status" => {
            let settings = if path.try_exists().map_err(|e| e.to_string())? {
                read_json(&path)?
            } else {
                Value::Null
            };
            show_profile(&settings);
            return Ok(());
        }
        [host] if host == "host" => {
            let os = env::consts::OS;
            let profile = build::selection(root, os, None, &[])?;
            profile.validate_target(os)?;
            (
                json!({
                    "extraEnv": {"NXRS_PLATFORM": profile.name(), "CARGO_TARGET_DIR": root.join("target/rust-analyzer")},
                    "buildScripts": {
                        "enable": true,
                        "overrideCommand": ["cargo", "check", "--locked", "--message-format=json"]
                    }
                }),
                true,
            )
        }
        [flag, path] if flag == "--build-dir" => {
            let directory = root.join(path);
            let cargo = nuttx_settings(root, &directory).map_err(|error| {
                format!(
                    "{}: {error}. Use a configured Nxrs NuttX build directory",
                    directory.display()
                )
            })?;
            check_metadata(root, &cargo)?;
            (cargo, false)
        }
        _ => {
            return Err(
                "usage: cargo nxrs editor <select [app-target] | select-profile | host | --build-dir path | status | check>"
                    .into(),
            )
        }
    };
    install_settings(root, cargo, check_on_save, announce)
}

fn install_settings(root: &Path, cargo: Value, check_on_save: bool, announce: bool) -> Result<()> {
    let directory = root.join(".zed");
    let path = directory.join("settings.json");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let mut settings = if path.try_exists().map_err(|e| e.to_string())? {
        read_json(&path).map_err(|error| {
            format!("{error}. Convert the project settings to JSON before switching")
        })?
    } else {
        serde_json::from_str(DEFAULT_SETTINGS).map_err(|e| e.to_string())?
    };
    let mut server = &mut settings;
    for key in ["lsp", "rust-analyzer"] {
        server = server
            .as_object_mut()
            .ok_or("invalid Zed language server settings")?
            .entry(key)
            .or_insert_with(|| json!({}));
    }
    let server = server
        .as_object_mut()
        .ok_or("invalid rust-analyzer settings")?;
    server
        .entry("binary")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("invalid rust-analyzer binary settings")?
        .entry("ignore_system_version")
        .or_insert(json!(true));
    let options = server
        .entry("initialization_options")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("invalid rust-analyzer initialization_options")?;
    // The standalone tutorials have their own Cargo workspaces. Only the
    // general host setup can check all of them with the same Cargo command.
    let mut projects = vec![PathBuf::from("Cargo.toml")];
    let examples = root.join("website/examples");
    if check_on_save
        && cargo["extraEnv"]["NXRS_EDITOR_SELECTION"].is_null()
        && examples.try_exists().map_err(|e| e.to_string())?
    {
        for entry in fs::read_dir(examples).map_err(|e| e.to_string())? {
            let manifest = entry.map_err(|e| e.to_string())?.path().join("Cargo.toml");
            if manifest.is_file() {
                projects.push(
                    manifest.strip_prefix(root).map_err(|e| e.to_string())?.to_owned(),
                );
            }
        }
        projects.sort();
    }
    options.insert("linkedProjects".into(), json!(projects));
    options.insert("cargo".into(), cargo);
    options.insert("checkOnSave".into(), json!(check_on_save));
    let check = options.entry("check").or_insert_with(|| json!({}));
    let check = check
        .as_object_mut()
        .ok_or("invalid rust-analyzer check settings")?;
    check.insert("workspace".into(), json!(false));
    check.insert("allTargets".into(), json!(false));
    let temporary = TempDir::new(&directory)?;
    let candidate = temporary.0.join("settings.json");
    write_json(&candidate, &settings)?;
    if fs::read(&path).ok() != fs::read(&candidate).ok() {
        fs::rename(&candidate, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if announce {
        show_profile(&settings);
    }
    Ok(())
}

fn show_profile(settings: &Value) {
    let cargo = &settings["lsp"]["rust-analyzer"]["initialization_options"]["cargo"];
    if let Some(identity) = cargo["extraEnv"]["NXRS_EDITOR_SELECTION"].as_str() {
        println!("Zed Rust selection: {identity}");
        return;
    }
    match cargo["extraEnv"]["NXRS_PLATFORM"].as_str() {
        Some(name) => {
            let target = cargo["target"].as_str().map(|target| {
                if target.ends_with(".json") {
                    Path::new(target)
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or(target)
                } else {
                    target
                }
            });
            if let Some(target) = target {
                println!("Zed Rust profile: {name} ({target})");
            } else {
                println!("Zed Rust profile: {name}");
            }
        }
        None => println!("No Nxrs editor profile selected"),
    }
}

fn nuttx_settings(root: &Path, directory: &Path) -> Result<Value> {
    let directory = directory.canonicalize().map_err(|e| e.to_string())?;
    let receipt = directory.join("resolved-profile.json");
    let identity = read_json(&receipt)?;
    let target = identity["target"].as_str().ok_or("missing build target")?;
    let profile = nxrs_build_support::resolved::load(&receipt, root, None, target, "nuttx")?;
    let native = directory.join("native-context.json");
    let context = read_json(&native)?;
    if context["target"] != target {
        return Err("native context target differs from the build target".into());
    }
    let include = context["include"]
        .as_str()
        .ok_or("missing NuttX include path")?;
    let compiler = Path::new(context["cc"][0].as_str().ok_or("missing native compiler")?);
    let compiler_directory = compiler
        .parent()
        .ok_or("missing native compiler directory")?;
    let environment = tool_environment(root, target)?;
    let search_path = environment["PATH"]
        .as_str()
        .map(std::ffi::OsString::from)
        .unwrap_or_else(|| env::var_os("PATH").unwrap_or_default());
    let search_path = env::join_paths(
        std::iter::once(compiler_directory.to_path_buf()).chain(env::split_paths(&search_path)),
    )
    .map_err(|e| e.to_string())?;
    let std = read_json(&directory.join("std-source.json"))?;
    let rustc = std["rustc"].as_str().ok_or("missing NuttX Rust compiler")?;
    let sysroot = Path::new(rustc)
        .parent()
        .and_then(Path::parent)
        .ok_or("missing Rust sysroot")?;
    if !Path::new(rustc).is_file()
        || !compiler.is_file()
        || !Path::new(include).join("nuttx/config.h").is_file()
    {
        return Err("NuttX compiler or configured headers are missing".into());
    }
    let custom = directory.join(format!("{target}.json"));
    let target = if custom.is_file() {
        custom.to_str().ok_or("non-UTF-8 Rust target path")?
    } else {
        target
    };
    let selection = read_json(&directory.join("provider-selection.json"))?;
    let resources = selection["native-resources"]
        .as_array()
        .ok_or("missing native resource preparation; rerun cargo nxrs build")?;
    let prepared = directory.join("native-resources");
    if !resources.is_empty() && !prepared.is_dir() {
        return Err("prepared native resources are missing; rerun cargo nxrs build".into());
    }
    let manifest = Path::new(
        selection["app_manifest"]
            .as_str()
            .ok_or("missing build manifest")?,
    );
    if !manifest.starts_with(root) {
        return Err("the selected application's manifest is outside the Nxrs workspace".into());
    }
    let package = selection["app_package"]
        .as_str()
        .ok_or("missing build package")?;
    let editor_path = directory.join(".editor-cargo.json");
    let editor = if editor_path.try_exists().map_err(|e| e.to_string())? {
        read_json(&editor_path)?
    } else {
        Value::Null
    };
    let features: Vec<String> = serde_json::from_value(
        editor
            .get("features")
            .unwrap_or(&selection["model_features"])
            .clone(),
    )
    .map_err(|_| "missing build feature selection")?;
    let no_defaults = editor["no_default_features"].as_bool().unwrap_or(false);
    let sdk_cargo = sysroot.join("bin/cargo");
    let cargo = editor["cargo"]
        .as_str()
        .or_else(|| sdk_cargo.to_str())
        .ok_or("missing Cargo tool")?;
    let workspace = output(
        Command::new(cargo)
            .current_dir(root)
            .args([
                "locate-project",
                "--workspace",
                "--message-format",
                "plain",
                "--manifest-path",
            ])
            .arg(manifest),
    )?;
    if Path::new(workspace.trim()).canonicalize().ok() != Some(root.join("Cargo.toml")) {
        return Err("the selected application is not a member of the Nxrs workspace".into());
    }
    let libc_override = nxrs_build::sdk::libc_override_config(sysroot)?;
    let mut command = vec![
        cargo,
        "check",
        "--locked",
        "-p",
        package,
        "--target",
        target,
        "-Zbuild-std=std,panic_abort",
        "--message-format=json",
        "--config",
        &libc_override,
    ];
    for feature in &features {
        command.extend(["--features", feature]);
    }
    if no_defaults {
        command.push("--no-default-features");
    }
    // Cargo metadata loads the whole workspace. Scope bare features to the
    // selected package, just as the check command's -p does.
    let metadata_features: Vec<_> = features
        .iter()
        .map(|feature| {
            if feature.contains('/') {
                feature.clone()
            } else {
                format!("{package}/{feature}")
            }
        })
        .collect();
    let mut extra_env = json!({
        "NXRS_PLATFORM": profile.name(),
        "NXRS_RESOLVED_PROFILE": receipt,
        "CARGO_TARGET_DIR": "target/rust-analyzer",
        "PATH": search_path.to_str().ok_or("non-UTF-8 tool search path")?,
        "RUSTC": rustc,
        "RUSTC_BOOTSTRAP": "1",
        "NUTTX_STD_SYSROOT": sysroot,
        "NXRS_NUTTX_INCLUDE": include,
        "NXRS_NUTTX_NATIVE_CONFIG": native,
    });
    if target.ends_with(".json") {
        extra_env["CARGO_UNSTABLE_JSON_TARGET_SPEC"] = json!("true");
    }
    if !resources.is_empty() {
        extra_env[nxrs_build_support::prepared_resource::ENVIRONMENT] = json!(prepared);
    }
    if let Some(path) = selection["configuration"].as_str() {
        extra_env[nxrs_build_support::preparation::ENVIRONMENT] = json!(path);
    }
    for name in ["NXRS_PICO_SDK", "NXRS_TLS_ARCHIVE"] {
        if let Some(path) = editor["sdk"].get(name) {
            extra_env[name] = path.clone();
        }
    }
    Ok(json!({
        "target": target,
        "sysroot": sysroot,
        "extraArgs": ["--config", libc_override],
        "features": metadata_features,
        "noDefaultFeatures": no_defaults,
        "extraEnv": extra_env,
        "buildScripts": {"enable": true, "overrideCommand": command}
    }))
}
