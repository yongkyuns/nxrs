//! One host-only entry for Nxrs build orchestration.
#![forbid(unsafe_code)]
mod config_tui;
mod editor;
mod targets;

use nxrs_build::{
    build::{self, App, Options},
    profile::{platform_defaults, profile_or_default, Profile},
    Result,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};
fn sdk_root(path: &Path) -> Result<PathBuf> {
    let root = path
        .canonicalize()
        .map_err(|error| format!("NXRS SDK {}: {error}", path.display()))?;
    if !root.join("Cargo.toml").is_file() || !root.join("platform").is_dir() {
        return Err(format!("{} is not an NXRS SDK checkout", root.display()));
    }
    Ok(root)
}

fn workspace_root(cwd: &Path) -> Result<PathBuf> {
    // The Cargo workspace containing the application may be unrelated to NXRS.
    for dir in cwd.ancestors() {
        let marker = dir.join("tools/build/Cargo.toml");
        if marker.is_file()
            && nxrs_build::profile::manifest(&marker)
                .is_ok_and(|data| data["package"]["name"] == "nxrs-build")
        {
            return sdk_root(dir);
        }
    }
    if let Some(path) = env::var_os("NXRS_SDK_ROOT") {
        return sdk_root(Path::new(&path));
    }
    // A local cargo install --path keeps the checkout as its SDK.
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    sdk_root(&source.join("../..")).map_err(|error| {
        format!("{error}; set NXRS_SDK_ROOT to your checkout or reinstall cargo-nxrs")
    })
}

fn current_application(cwd: &Path) -> Result<Option<PathBuf>> {
    let cwd = cwd.canonicalize().map_err(|e| e.to_string())?;
    for dir in cwd.ancestors() {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            let data = nxrs_build::profile::manifest(&manifest)?;
            return Ok(data.get("package").is_some().then_some(manifest));
        }
    }
    Ok(None)
}

fn usage() -> &'static str {
    "usage:
  cargo nxrs build <app-target> [--out <path>] [--dry-run]
  cargo nxrs build --app <app> --target <target> [options]
  cargo nxrs build --target <target> [--bin <bin>]  (from an application directory)
  cargo nxrs build --manifest-path <path> --target <target> [--bin <bin>]
  cargo nxrs config [check | show | explain CONFIG_SYMBOL | recover] [selection flags]
  cargo nxrs targets [--all]
  cargo nxrs apps
  cargo nxrs profile --platform <profile> [--target-os <os>]
  cargo nxrs editor <select [app-target] | select-profile | host | --build-dir path | status | check>
  cargo nxrs editor prepare <profile> <manifest-path> <build-dir>
  cargo nxrs fetch <tls|detector>

Run cargo nxrs targets to list ordinary targets or cargo nxrs targets --all for explicit configurations.
Install from the SDK with cargo install --path tools/build --locked.
Use --workspace-root <path> before a command or NXRS_SDK_ROOT to select an SDK.
Run cargo nxrs build --help for build options.
Run cargo nxrs config --help to edit and check NuttX settings.
NuttX signed profiles require the existing signing-key, verification-root, version and counter inputs."
}
fn config_usage() -> &'static str {
    "usage:
  cargo nxrs config [selection flags]
  cargo nxrs config check [selection flags]
  cargo nxrs config show [selection flags]
  cargo nxrs config explain CONFIG_SYMBOL [selection flags]
  cargo nxrs config recover

Commands:
  config                     Open the terminal editor; choose missing selections
  check                      Check the effective native NuttX configuration
  show                       Print resolved profile, Cargo components and native settings as JSON
  explain CONFIG_SYMBOL      Explain one setting, its dependencies, and its owner
  recover                    Finish an interrupted configuration-source publication

Selection:
  --app <app>                Select an application under app/
  --manifest-path <path>     Select an external or qualification Cargo manifest
  --bin <bin>                Select a binary target in that manifest
  --target <target>         Resolve the application configuration for this target
  --platform <platform>     Select an existing platform default
  --profile <profile>       Select a specific product or qualification profile
  --overlay <path>          Apply a TOML overlay; native .conf imports are supported
  --out <path>              Choose the build directory to prepare on Save & sync
  --features <features>     Add Cargo features to the profile requests; repeat as needed
  --no-default-features     Disable the application's default Cargo features

Examples:
  cargo nxrs apps
  cargo nxrs targets
  cargo nxrs config event_demo-cores3
  cargo nxrs config check event_demo-cores3
  cargo nxrs config explain CONFIG_DEBUG_ASSERTIONS event_demo-cores3

Run from an application directory or select an application explicitly.
Scripts must provide any ambiguous application/target selections.
Paths follow the same rules as cargo nxrs build.

Inspection needs the NuttX host tools and pinned kconfiglib==14.1.0. On macOS,
NXRS uses python3 and caches missing Kconfig tools under target/nxrs-config.
The first download needs network access. Save & sync needs the target compiler/SDK.
It writes the owning profile or overlay and refreshes
prepared build inputs. Firmware compilation is separate.
Use the same selection with cargo nxrs build to build the saved configuration.
See website/guide/profiles.md#configure-nuttx for editing and source ownership.
Use cargo nxrs build --help for additional build and qualification options."
}
fn build_usage() -> &'static str {
    "usage:
  cargo nxrs build <app-target> [options]
  cargo nxrs build --app <app> --target <target> [options]
  cargo nxrs build --target <target> [options]  (from an application directory)
  cargo nxrs build --manifest-path <path> --target <target> [options]

Selection:
  --app <app>                 Select an application under app/
  --manifest-path <path>      Select a Cargo manifest; --app-manifest is an alias
  --bin <bin>                 Select a binary target
  --target <target>           Resolve the application configuration for this target
  --platform <platform>       Select an existing platform default
  --profile <profile>         Select an explicit configuration (compatibility)
  --overlay <path>            Apply a TOML overlay; native .conf imports are supported
  --features <features>       Enable Cargo features, separated by commas or spaces;
                              repeat as needed; --feature is an alias
  --no-default-features       Disable the application's default Cargo features
  --out <path>                Override the build output directory
  --clean                     Discard owned compilation caches before building
  --dry-run                   Validate selection and print it without building

Browser builds:
  --html <path>               Supply an HTML template with one __NXRS_SCRIPT__ marker
  --unmodified-browser-std    Use the unpatched browser standard library

NuttX qualification:
  --target-c-source <path>    Add a target C source; repeat as needed
  --kconfig-enable <symbol>   Enable a Kconfig symbol; repeat as needed
  --kconfig-disable <symbol>  Disable a Kconfig symbol; repeat as needed
  --kconfig-set NAME=VALUE    Set a literal Kconfig value; repeat as needed
  --qualification-mutex-policy <control>
                              no-inherit or kernel-pi-disabled; qualification-only entry
  --qualification-mutex-reason <reason>
                              Required explanation retained with the control
  --abi-profile <profile>     Select active or minimal ABI checks
  --size-optimized            Select size optimization (the NuttX default)
  --compact-inlining          Request compact LLVM inlining (already on for size-optimized ESP32-S3)
  --panic-diagnostics        Enable formatted panic reports and full backtraces
  --trace-only-backtrace      Retain panic reporting with trace-only backtraces
  --panic-immediate-abort     Abort immediately; requires --trace-only-backtrace
  --app-package <package>     Check the selected package name
  --command <command>         Override the firmware command name
  --priority <priority>       Override the firmware task priority
  --stack-size <bytes>        Override the firmware task stack size

Paths are relative to the current directory outside the SDK. Inside the SDK or
with --workspace-root they are relative to the SDK root.
--profile selects an Nxrs configuration; builds use Cargo's release profile."
}
fn profile_usage() -> &'static str {
    "usage:
  cargo nxrs profile --platform <profile> [--manifest-path <product>] [--overlay <path>] [--target-os <os>]
  cargo nxrs profile --platform <profile> --capability <capability> --target-os <os>
  cargo nxrs profile schema [--platform <profile>] [--overlay-schema] [--manifest-path <product>] [--overlay <path>]
  cargo nxrs profile discover [--platform <profile>] [--overlay-schema] [--field <dotted-path>] [--manifest-path <product>] [--overlay <path>]
  cargo nxrs profile generate [--check]

Schema and discovery use the same declared fields, HAL manifests, driver catalogues and BSP resources as the build.

Paths follow the same rules as cargo nxrs build."
}
fn application_names(root: &Path) -> Result<Vec<String>> {
    let mut names = vec![];
    for entry in fs::read_dir(root.join("app")).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let directory = entry.path();
        if !fs::metadata(&directory)
            .map_err(|e| format!("{}: {e}", directory.display()))?
            .is_dir()
        {
            continue;
        }
        let manifest = directory.join("Cargo.toml");
        if manifest
            .try_exists()
            .map_err(|e| format!("{}: {e}", manifest.display()))?
        {
            App::load(&manifest, None)
                .map_err(|e| format!("invalid application {}: {e}", manifest.display()))?;
            let data = nxrs_build::profile::manifest(&manifest)?;
            let explicit = data["bin"].as_array().is_some_and(|bins| !bins.is_empty());
            let automatic = data["package"]["autobins"].as_bool() != Some(false)
                && (directory.join("src/main.rs").is_file() || has_auto_bins(&directory)?);
            if explicit || automatic {
                names.push(entry.file_name().into_string().map_err(|_| "invalid application name")?);
            }
        }
    }
    names.sort();
    Ok(names)
}
fn has_auto_bins(directory: &Path) -> Result<bool> {
    let bins = directory.join("src/bin");
    if !bins.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(&bins).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if (path.is_file() && path.extension().is_some_and(|extension| extension == "rs"))
            || path.join("main.rs").is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn applications(root: &Path) -> Result<()> {
    for name in application_names(root)? {
        println!("{name}");
    }
    Ok(())
}
enum Operation<'a> {
    Build,
    Config,
    Check,
    Show,
    Explain(&'a str),
}

fn build_command(root: &Path, base: &Path, args: &[String]) -> Result<ExitCode> {
    project_command(root, base, args, Operation::Build)
}

fn config_command(root: &Path, base: &Path, args: &[String]) -> Result<ExitCode> {
    let (operation, flags) = match args {
        [action, flags @ ..] if action == "check" => (Operation::Check, flags),
        [action, flags @ ..] if action == "show" => (Operation::Show, flags),
        [action, symbol, flags @ ..] if action == "explain" => (Operation::Explain(symbol), flags),
        [action] if action == "explain" => {
            return Err(format!(
                "config explain requires a CONFIG_SYMBOL\n{}",
                config_usage()
            ));
        }
        [action] if action == "recover" => {
            nxrs_build_support::source_transaction::recover(root)?;
            return Ok(ExitCode::SUCCESS);
        }
        _ => (Operation::Config, args),
    };
    project_command(root, base, flags, operation)
}

fn project_command(root: &Path, base: &Path, args: &[String], operation: Operation<'_>) -> Result<ExitCode> {
    let (mut app, mut manifest, mut platform, mut profile, mut out, mut bin) =
        (None, None, None, None, None, None);
    let mut target = None;
    let args = if let Some(identity) = args.first().filter(|arg| !arg.starts_with('-')) {
        let (name, selected_target) = targets::split(identity)?;
        app = Some(name.to_owned());
        target = Some(selected_target.to_owned());
        &args[1..]
    } else {
        args
    };
    let mut options = Options::default();
    let mut overlays = Vec::new();
    let mut html = None;
    let mut web_fix = true;
    let mut dry = false;
    let mut args = args.iter();
    let mut expected_package = None;
    let mut command = None;
    let mut priority = None;
    let mut stack = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--html" => html = Some(base.join(args.next().ok_or("missing HTML template")?)),
            "--unmodified-browser-std" => web_fix = false,
            "--dry-run" => dry = true,
            "--size-optimized" => options.size = true,
            "--compact-inlining" => options.compact_inlining = true,
            "--trace-only-backtrace" => options.trace = true,
            "--panic-immediate-abort" => options.immediate = true,
            "--panic-diagnostics" => options.panic_diagnostics = true,
            "--app" => {
                if app.is_some() {
                    return Err("application already selected".into());
                }
                app = Some(args.next().ok_or("missing --app")?.clone());
            }
            "--manifest-path" | "--app-manifest" => {
                manifest = Some(PathBuf::from(args.next().ok_or("missing manifest path")?))
            }
            "--target" => {
                if target.is_some() {
                    return Err("target already selected".into());
                }
                target = Some(args.next().ok_or("missing --target")?.replace('-', "_"));
            }
            "--platform" => platform = Some(args.next().ok_or("missing --platform")?.clone()),
            "--profile" => profile = Some(args.next().ok_or("missing --profile")?.clone()),
            "--overlay" => overlays.push(base.join(args.next().ok_or("missing overlay path")?)),
            "--out" => out = Some(base.join(args.next().ok_or("missing output path")?)),
            "--bin" => bin = Some(args.next().ok_or("missing binary")?.clone()),
            "--feature" | "--features" => {
                let list = args.next().ok_or("missing Cargo feature list")?;
                let features: Vec<_> = list
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|feature| !feature.is_empty())
                    .map(str::to_owned)
                    .collect();
                if features.is_empty() {
                    return Err("missing Cargo feature list".into());
                }
                options.features.extend(features);
            }
            "--no-default-features" => options.no_default_features = true,
            "--clean" => options.clean = true,
            "--target-c-source" => options
                .helpers
                .push(base.join(args.next().ok_or("missing helper source")?)),
            "--kconfig-enable" => options
                .enable
                .push(args.next().ok_or("missing symbol")?.clone()),
            "--kconfig-disable" => options
                .disable
                .push(args.next().ok_or("missing symbol")?.clone()),
            "--kconfig-set" => options
                .set
                .push(args.next().ok_or("missing Kconfig assignment")?.clone()),
            "--qualification-mutex-policy" => {
                if options.qualification_mutex_policy.is_some() {
                    return Err("duplicate --qualification-mutex-policy".into());
                }
                options.qualification_mutex_policy = Some(
                    args.next()
                        .ok_or("missing mutex qualification control")?
                        .parse()?,
                );
            }
            "--qualification-mutex-reason" => {
                if options.qualification_mutex_reason.is_some() {
                    return Err("duplicate --qualification-mutex-reason".into());
                }
                options.qualification_mutex_reason = Some(
                    args.next()
                        .ok_or("missing mutex qualification reason")?
                        .clone(),
                );
            }
            "--abi-profile" => {
                options.abi = Some(args.next().ok_or("missing ABI profile")?.clone())
            }
            "--app-package" => {
                expected_package = Some(args.next().ok_or("missing package")?.clone())
            }
            "--command" => command = Some(args.next().ok_or("missing command")?.clone()),
            "--priority" => {
                priority = Some(
                    args.next()
                        .ok_or("missing priority")?
                        .parse::<u32>()
                        .map_err(|_| "invalid priority")?,
                )
            }
            "--stack-size" => {
                stack = Some(
                    args.next()
                        .ok_or("missing stack size")?
                        .parse::<u32>()
                        .map_err(|_| "invalid stack size")?,
                )
            }
            _ => return Err(format!("unknown build argument {arg}")),
        }
    }
    options.validate()?;
    if target.is_some() && (platform.is_some() || profile.is_some()) {
        return Err("choose an app-target or an explicit platform/profile".into());
    }
    if app.is_none() && manifest.is_none() {
        let cwd = env::current_dir()
            .and_then(|path| path.canonicalize())
            .map_err(|e| e.to_string())?;
        manifest = current_application(&cwd)?;
        if manifest.is_none()
            && cwd.starts_with(root)
            && !matches!(operation, Operation::Build)
        {
            let choices = application_names(root)?;
            app = Some(config_tui::select(
                "application",
                "--app",
                &choices,
                matches!(operation, Operation::Config),
            )?);
        }
    }
    let path = match (app, manifest) {
        (Some(name), None) => targets::app_path(root, &name)?,
        (None, Some(path)) => base.join(path),
        _ => {
            return Err(
                "run from an application directory or choose one --app or --manifest-path".into(),
            )
        }
    };
    let mut app = App::load(&path, bin.as_deref())?;
    if expected_package.is_some_and(|s| s != app.package) {
        return Err("requested package differs from selected manifest".into());
    }
    if let Some(s) = command {
        if !build::name(&s) {
            return Err("invalid command".into());
        }
        app.command = s;
    }
    if let Some(n) = priority {
        if n == 0 {
            return Err("priority must be positive".into());
        }
        app.priority = n;
    }
    if let Some(n) = stack {
        if n == 0 {
            return Err("stack size must be positive".into());
        }
        app.stack = n;
    }
    if !matches!(operation, Operation::Build)
        && target.is_none() && platform.is_none() && profile.is_none()
    {
        let mut choices = Vec::new();
        for name in targets::names(root)? {
            let profile = targets::resolve(root, &app, &name, &overlays)
                .map_err(|error| format!("cannot inspect target {name}: {error}"))?;
            if profile.data.get("board").is_some()
                && nxrs_build::deployment::validate(root, &app.manifest, &profile, "nuttx").is_ok()
            {
                choices.push(name);
            }
        }
        target = Some(config_tui::select(
            "target",
            "--target",
            &choices,
            matches!(operation, Operation::Config),
        )?);
    }
    let profile = if let Some(target) = target.as_deref() {
        targets::resolve(root, &app, target, &overlays)?
    } else if let Some(platform) = platform {
        build::selection_for_manifest(
            root,
            &platform,
            profile.as_deref(),
            &overlays,
            Some(&app.manifest),
        )?
    } else {
        Profile::resolve_for_manifest(
            root,
            profile
                .as_deref()
                .ok_or("choose an app-target, --target or explicit --profile")?,
            &overlays,
            Some(&app.manifest),
        )?
    };
    let os = if profile.data.get("board").is_some() {
        "nuttx"
    } else if profile.data["execution"] == "web" {
        "emscripten"
    } else {
        env::consts::OS
    };
    options.validate_for_backend(os)?;
    if os == "nuttx" {
        nxrs_build::nuttx_config::validate_overrides(&profile, &app, &options)?;
    }
    if os != "emscripten" && (html.is_some() || !web_fix) {
        return Err("browser switches require a web profile".into());
    }
    let mut evidence = nxrs_build::deployment::validate(root, &app.manifest, &profile, os)?;
    evidence["cargo"] = options.cargo_report(&profile)?;
    if os == "nuttx" {
        evidence["mutex_policy"] = nxrs_build::mutex_policy::evidence(&app, &options)?;
        if dry {
            nxrs_build::nuttx::add_configuration_report(&profile, Some(&app), &options, &mut evidence)?;
        }
    }
    let identity = target.as_deref()
        .map(|target| targets::identity(root, &app, target))
        .transpose()?;
    let out = out.unwrap_or_else(|| {
        let builds = app.builds_dir(root);
        match identity.as_deref() {
            Some(identity) => builds.join(identity),
            None => builds.join(&app.bin).join(profile.name()),
        }
    });
    if !matches!(operation, Operation::Build) {
        if os != "nuttx" || dry {
            return Err("config requires a NuttX profile and native resolution".into());
        }
        if matches!(operation, Operation::Config) {
            let session = nxrs_build::config_edit::Session::new(
                root.to_path_buf(),
                app,
                profile,
                out,
                options,
            )?;
            config_tui::run(session, |session| {
                editor::refresh(&session.root, &session.out)
            })?;
            return Ok(ExitCode::SUCCESS);
        }
        let mut inspection = nxrs_build::nuttx::Inspection::new();
        inspection.include_components(matches!(operation, Operation::Show)
            || (matches!(operation, Operation::Check)
                && (profile.data.get("cargo").is_some() || !options.features.is_empty() || options.no_default_features)));
        let report = inspection.inspect(root, &app, &profile, &options)?;
        match operation {
            Operation::Check => {
                nxrs_build::nuttx_config::check_report(&report)?;
                println!(
                    "{}: {} passes native olddefconfig ({})",
                    app.bin,
                    profile.name(),
                    report["backend"].as_str().unwrap_or("Kconfig")
                );
            }
            Operation::Show => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
                nxrs_build::nuttx_config::check_report(&report)?;
            }
            Operation::Explain(name) => {
                let key = name.strip_prefix("CONFIG_").unwrap_or(name);
                let symbol = report["symbols"]
                    .get(key)
                    .ok_or_else(|| format!("unknown Kconfig symbol {name}"))?;
                println!("{}", config_tui::describe(key, symbol));
                nxrs_build::nuttx_config::check_report(&report)?;
            }
            Operation::Build | Operation::Config => unreachable!(),
        }
        return Ok(ExitCode::SUCCESS);
    }
    if dry {
        let mut report = serde_json::json!({"mutex_policy":evidence.get("mutex_policy"),"deployment":evidence,"output":out,"backend":os,"bin":app.bin,"command":app.command,"kconfig_overrides":options.kconfig()?});
        if let Some(identity) = identity {
            report["app_target"] = serde_json::json!(identity);
        }
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        return Ok(ExitCode::SUCCESS);
    }
    match os {
        "nuttx" => nxrs_build::nuttx::build(root, &app, &profile, &out, &options)?,
        "emscripten" => nxrs_build::web::build(
            root,
            &app,
            &profile,
            &out,
            &options,
            html.as_deref(),
            web_fix,
        )?,
        _ => build::host(root, &app, &profile, &out, &options)?,
    };
    Ok(ExitCode::SUCCESS)
}
fn profile_command(root: &Path, base: &Path, args: &[String]) -> Result<ExitCode> {
    if args.first().is_some_and(|arg| matches!(arg.as_str(), "schema" | "discover" | "generate")) {
        return profile_discovery(root, base, args);
    }
    let mut name = None;
    let mut os = None;
    let mut capability = None;
    let mut overlays = Vec::new();
    let mut manifest = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--platform" => name = Some(args.next().ok_or("missing --platform value")?),
            "--target-os" => os = Some(args.next().ok_or("missing --target-os value")?),
            "--capability" => capability = Some(args.next().ok_or("missing --capability value")?),
            "--overlay" => overlays.push(base.join(args.next().ok_or("missing overlay path")?)),
            "--manifest-path" => {
                manifest = Some(base.join(args.next().ok_or("missing --manifest-path value")?));
            }
            _ => return Err(format!("unknown profile argument {arg}")),
        }
    }
    if manifest.is_none() {
        manifest = current_application(&env::current_dir().map_err(|e| e.to_string())?)?;
    }
    let name = profile_or_default(root, name.ok_or("profile requires --platform")?)?;
    let profile = Profile::resolve_for_manifest(root, &name, &overlays, manifest.as_deref())?;
    if let Some(os) = os {
        profile.validate_target(os)?;
    }
    if let Some(capability) = capability {
        for line in profile.cargo_output(
            root,
            capability,
            os.ok_or("--capability requires --target-os")?,
        )? {
            println!("{line}");
        }
    } else {
        let mut report = profile.json()?;
        if profile.data.get("board").is_some() {
            nxrs_build::nuttx::add_configuration_report(&profile, None, &Options::default(), &mut report)?;
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn profile_discovery(root: &Path, base: &Path, args: &[String]) -> Result<ExitCode> {
    use nxrs_build_support::schema;
    if args[0] == "generate" {
        let check = match &args[1..] {
            [] => false,
            [flag] if flag == "--check" => true,
            _ => return Err("usage: cargo nxrs profile generate [--check]".into()),
        };
        let options = schema::discover(root, None, None)?;
        let json = |overlay| -> Result<String> {
            Ok(
                serde_json::to_string_pretty(&schema::editor_schema(&options, overlay))
                    .map_err(|e| e.to_string())?
                    + "\n",
            )
        };
        for (path, contents) in [
            (
                "tools/build-support/schema/profile.schema.json",
                json(false)?,
            ),
            (
                "tools/build-support/schema/overlay.schema.json",
                json(true)?,
            ),
            ("docs/profile-settings.md", schema::reference(&options)),
        ] {
            let path = root.join(path);
            if check {
                if fs::read_to_string(&path).ok().as_deref() != Some(&contents) {
                    return Err(format!(
                        "{} is stale; run cargo nxrs profile generate",
                        path.display()
                    ));
                }
            } else {
                fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let mut name = None;
    let mut manifest = None;
    let mut overlays = Vec::new();
    let mut overlay_schema = false;
    let mut field = None;
    let mut args_iter = args[1..].iter();
    while let Some(arg) = args_iter.next() {
        match arg.as_str() {
            "--platform" => name = Some(args_iter.next().ok_or("missing --platform value")?),
            "--manifest-path" => {
                manifest = Some(base.join(args_iter.next().ok_or("missing --manifest-path value")?))
            }
            "--overlay" => overlays.push(base.join(args_iter.next().ok_or("missing --overlay value")?)),
            "--overlay-schema" => overlay_schema = true,
            "--field" if args[0] == "discover" => {
                field = Some(args_iter.next().ok_or("missing --field value")?)
            }
            _ => return Err(format!("unknown profile {} option {arg}", args[0])),
        }
    }
    if manifest.is_none() {
        manifest = current_application(&env::current_dir().map_err(|e| e.to_string())?)?;
    }
    if name.is_none() && !overlays.is_empty() {
        return Err("--overlay requires --platform".into());
    }
    let profile = name
        .map(|name| -> Result<Profile> {
            let name = profile_or_default(root, name)?;
            Profile::resolve_for_manifest(root, &name, &overlays, manifest.as_deref())
        })
        .transpose()?;
    let mut options = schema::discover(root, profile.as_ref(), manifest.as_deref())?;
    let authored = schema::editor_schema(&options, overlay_schema);
    let value = if args[0] == "schema" {
        authored
    } else if let Some(field) = field {
        schema::discover_field(&authored, &options, field)
            .ok_or_else(|| format!("unknown profile field {field}"))?
    } else {
        options["schema"] = authored;
        options
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(ExitCode::SUCCESS)
}

fn run() -> Result<ExitCode> {
    let mut raw = env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "arguments must be valid UTF-8".to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    if env::current_exe()
        .map_err(|e| e.to_string())?
        .file_stem()
        .is_some_and(|s| s == "nxrs-nuttx-link")
    {
        nxrs_build::linker::link(&raw)?;
        return Ok(ExitCode::SUCCESS);
    }
    if raw.first().is_some_and(|s| s == "nuttx-link") {
        nxrs_build::linker::link(&raw[1..])?;
        return Ok(ExitCode::SUCCESS);
    }
    // Cargo dispatches cargo-nxrs with "nxrs" as its first argument.
    if raw.first().is_some_and(|s| s == "nxrs") {
        raw.remove(0);
    }
    let requested_root = if raw.first().is_some_and(|s| s == "--workspace-root") {
        let path = raw.get(1).ok_or("missing workspace root")?;
        let root = PathBuf::from(path);
        raw.drain(..2);
        Some(root)
    } else {
        None
    };
    let command = raw.first().map(String::as_str).unwrap_or("--help");
    let help = match command {
        "-h" | "--help" => Some(usage()),
        "build" | "nuttx-build" if raw[1..].iter().any(|s| s == "-h" || s == "--help") => {
            Some(build_usage())
        }
        "profile" if raw[1..].iter().any(|s| s == "-h" || s == "--help") => Some(profile_usage()),
        "config"
            if raw[1..].iter().any(|s| s == "-h" || s == "--help")
                || raw.get(1).is_some_and(|s| s == "help") =>
        {
            Some(config_usage())
        }
        _ => None,
    };
    if let Some(help) = help {
        println!("{help}");
        return Ok(ExitCode::SUCCESS);
    }
    let cwd = env::current_dir()
        .and_then(|path| path.canonicalize())
        .map_err(|e| e.to_string())?;
    let root = match &requested_root {
        // Explicit callers may supply a minimal SDK layout for qualification.
        Some(path) => path.canonicalize().map_err(|e| e.to_string())?,
        None => workspace_root(&cwd)?,
    };
    // Preserve SDK-root-relative paths for existing scripts and explicit SDK selection.
    let base = if requested_root.is_some() || cwd.starts_with(&root) {
        &root
    } else {
        &cwd
    };
    match command {
        "platforms" | "--list-platforms" => {
            for name in platform_defaults(&root)?.keys() {
                println!("{name}");
            }
        }
        "targets" => {
            let names = match &raw[1..] {
                [] => targets::names(&root)?,
                [all] if all == "--all" => targets::all_names(&root)?,
                _ => return Err("usage: cargo nxrs targets [--all]".into()),
            };
            for name in names {
                println!("{name}");
            }
        }
        "apps" | "--list-apps" => applications(&root)?,
        "inspect-profile" => {
            let request =
                nxrs_build::json::from_reader(std::io::stdin()).map_err(|e| e.to_string())?;
            println!("{}", nxrs_build::inspect::query(request)?);
        }
        "profile" => return profile_command(&root, base, &raw[1..]),
        "editor" => editor::select(&root, &raw[1..])?,
        "build" => return build_command(&root, base, &raw[1..]),
        "config" => return config_command(&root, base, &raw[1..]),
        "nuttx-build" => {
            let args: Vec<_> = raw[1..]
                .iter()
                .map(|s| {
                    if s == "--platform" {
                        "--profile".into()
                    } else {
                        s.clone()
                    }
                })
                .collect();
            return build_command(&root, base, &args);
        }
        "check"
        | "prepare-std"
        | "patch-esp-hal"
        | "patch-source"
        | "stamp-version"
        | "sign"
        | "prepare-radio"
        | "hal-native"
        | "copy-hal-cache"
        | "build-loader"
        | "detector-sdk"
        | "patch-file"
        | "factory"
        | "prepare-browser-std" => nxrs_build::commands::run(&root, command, &raw[1..])?,
        "fetch" if raw.get(1).map(String::as_str) == Some("detector") => {
            let mut destination = root.join("target/pico-sdk");
            let mut checkout = None;
            let mut args = raw[2..].iter();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--out" => {
                        destination = PathBuf::from(args.next().ok_or("missing SDK destination")?)
                    }
                    "--checkout" => {
                        checkout = Some(PathBuf::from(args.next().ok_or("missing SDK checkout")?))
                    }
                    _ => return Err(format!("unknown fetch argument {arg}")),
                }
            }
            nxrs_build::source::prepare_inventory(
                &root.join("upstream/esp-dl/source.json"),
                &root.join("upstream/esp-dl/port.patch"),
                &destination,
                checkout.as_deref(),
            )?;
        }
        "fetch" if raw.get(1).map(String::as_str) == Some("tls") => {
            let pin = nxrs_build::read_json(&root.join("upstream/mbedtls/source.json"))?;
            let default = root.join("target").join(format!(
                "mbedtls-{}.tar.bz2",
                pin["version"].as_str().ok_or("invalid TLS version")?
            ));
            let path = match &raw[2..] {
                [] => default,
                [flag, path] if flag == "--out" => PathBuf::from(path),
                _ => return Err("usage: cargo nxrs fetch tls [--out path]".into()),
            };
            nxrs_build::fetch_verified(
                pin["url"].as_str().ok_or("invalid source URL")?,
                pin["sha256"].as_str().ok_or("invalid source hash")?,
                pin["size"].as_u64().ok_or("invalid source size")?,
                &path,
            )?;
            println!("{}", path.display());
        }
        _ if command.starts_with("--") => return build_command(&root, base, &raw),
        _ => return Err(format!("unknown command {command}\n{}", usage())),
    }
    Ok(ExitCode::SUCCESS)
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cargo nxrs: {e}");
            ExitCode::FAILURE
        }
    }
}
