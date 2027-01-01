//! NuttX build sequencing. Upstream Make/Kconfig and compilers remain external tools.
use crate::{
    boot,
    build::{self, App, Options},
    deployment, find_program, hash,
    nuttx_config::{self, required, Configuration, Finalized,
        ESP32S3_KERNEL_OFFSET, ESP32S3_KERNEL_SIZE, ESP32S3_USERSPACE},
    output,
    profile::Profile,
    read, reuse, run, sdk, simple_boot, source, write_json, Result,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
mod inspection_cache;
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing nonempty {key}"))
}
fn iram_layout_source(root: &Path, profile: &Profile) -> Result<Option<PathBuf>> {
    let Some(layout) = profile.data.get("iram-layout") else {
        return Ok(None);
    };
    if profile.data["target"] != "xtensa-esp32s3-nuttx" {
        return Err("iram-layout requires an ESP32-S3 target".into());
    }
    let layout = layout
        .as_str()
        .ok_or("iram-layout must name a linker fragment")?;
    let directory = root
        .join("platform/nuttx/esp32s3/linker")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let source = root
        .join(layout)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !source.starts_with(&directory) || source.extension().is_none_or(|x| x != "ld") {
        return Err("iram-layout must stay under platform/nuttx/esp32s3/linker".into());
    }
    Ok(Some(source))
}
fn stage_iram_layout(source: &Path, nuttx: &Path) -> Result<Vec<PathBuf>> {
    let destination = nuttx.join("boards/xtensa/esp32s3/common/scripts/product_iram.ld");
    if !destination.is_file() {
        return Err("NuttX is missing the product IRAM linker hook".into());
    }
    reuse::copy_if_changed(source, &destination)?;
    Ok(vec![source.to_path_buf(), destination])
}
fn protected_images(out: &Path, nuttx: &Path, config: &str) -> Result<Vec<PathBuf>> {
    let flash_mib = [4u64, 8, 16, 32]
        .into_iter()
        .find(|size| {
            let flag = format!("CONFIG_ESP32S3_FLASH_{size}M=y");
            config.lines().any(|line| line == flag)
        })
        .ok_or("unsupported protected ESP32-S3 flash size")?;
    let user_offset = ESP32S3_KERNEL_OFFSET + ESP32S3_KERNEL_SIZE;
    let mut regions = Vec::new();
    for (file, offset, limit) in [
        ("nuttx.bin", ESP32S3_KERNEL_OFFSET, user_offset),
        ("nuttx_user.bin", user_offset, flash_mib * 1024 * 1024),
    ] {
        let path = nuttx.join(file);
        let bytes = path
            .metadata()
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len();
        if bytes == 0 || bytes > limit - offset {
            return Err(format!("{file} does not fit its protected flash region"));
        }
        regions.push(json!({"file":format!("nuttx/{file}"),"offset":offset,"size":bytes,"sha256":hash(&path)?}));
    }
    let receipt = out.join("protected-images.json");
    write_json(
        &receipt,
        &json!({"schema":1,"format":"esp32s3-legacy","flash_size":flash_mib * 1024 * 1024,"regions":regions}),
    )?;
    Ok(vec![
        nuttx.join("nuttx_user.elf"),
        nuttx.join("nuttx_user.bin"),
        receipt,
    ])
}
fn helper_identity(source: &Path) -> Result<Value> {
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    let mut headers = BTreeMap::new();
    for entry in fs::read_dir(source.parent().ok_or("helper directory missing")?)
        .map_err(|e| e.to_string())?
    {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|extension| extension == "h") {
            headers.insert(
                path.file_name()
                    .ok_or("header filename missing")?
                    .to_string_lossy()
                    .into_owned(),
                hash(&path)?,
            );
        }
    }
    Ok(json!({"path":source,"sha256":hash(&source)?,"headers":headers}))
}

// These are the inherited inputs used by Make and its native compiler tools.
// Keep this list explicit: unrelated process variables are not build inputs,
// and override values can contain credentials, so retain only their digests.
const NATIVE_BUILD_ENV: &[&str] = &[
    "NXRS_TARGET_C_FLAGS",
    "EXTRAFLAGS",
    "MAKEFLAGS",
    "MFLAGS",
    "GNUMAKEFLAGS",
    "MAKEOVERRIDES",
    "CC",
    "CXX",
    "CPP",
    "AS",
    "AR",
    "LD",
    "NM",
    "OBJCOPY",
    "STRIP",
    "CFLAGS",
    "CXXFLAGS",
    "CPPFLAGS",
    "AFLAGS",
    "LDFLAGS",
    "HOSTCC",
    "HOSTCXX",
    "HOSTCFLAGS",
    "HOSTCXXFLAGS",
    "HOSTLDFLAGS",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "LIBRARY_PATH",
    "GCC_EXEC_PREFIX",
    "COMPILER_PATH",
    "SOURCE_DATE_EPOCH",
];

fn native_environment_identity(
    radio: &str,
    get: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Value {
    let radio_release = (!radio.is_empty()).then(|| {
        get("NXRS_PICO_RADIO_RELEASE")
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| "pico-sdk-2.3.1".into())
    });
    let overrides: BTreeMap<_, _> = NATIVE_BUILD_ENV
        .iter()
        .filter_map(|name| {
            get(name).map(|value| (*name, crate::hash_bytes(value.as_encoded_bytes())))
        })
        .collect();
    json!({"radio_release":radio_release,"native_environment_sha256":overrides})
}

pub fn stage_helpers(sources: &[PathBuf], app: &Path) -> Result<(Vec<PathBuf>, Vec<String>)> {
    let mut unique = vec![];
    let mut objects = vec![];
    for source in sources {
        let source = source.canonicalize().map_err(|e| e.to_string())?;
        if source.extension().is_none_or(|s| s != "c") {
            return Err("target helper must be an existing .c source".into());
        }
        if unique.contains(&source) {
            continue;
        }
        let name = format!("target_helper_{}.c", unique.len());
        reuse::copy_if_changed(&source, &app.join(&name))?;
        for entry in fs::read_dir(source.parent().unwrap()).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let header = entry.path();
            if header.extension().is_some_and(|s| s == "h") {
                let to = app.join(entry.file_name());
                if to.exists()
                    && fs::read(&to).map_err(|e| e.to_string())?
                        != fs::read(&header).map_err(|e| e.to_string())?
                {
                    return Err(format!(
                        "Conflicting target helper header: {}",
                        header.display()
                    ));
                }
                reuse::copy_if_changed(&header, &to)?;
            }
        }
        unique.push(source);
        objects.push(name);
    }
    Ok((unique, objects))
}
struct Tools {
    sdk: &'static str,
    cargo: PathBuf,
    rustc: PathBuf,
    prefix: String,
    esp: bool,
    sim: bool,
    path: std::ffi::OsString,
}
fn bin_directories(root: &Path, depth: usize, tool: &str, paths: &mut Vec<PathBuf>) -> Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    if root.file_name().is_some_and(|name| name == "bin") {
        if root.join(tool).is_file() {
            paths.push(root.to_path_buf());
        }
        return Ok(());
    }
    if depth == 0 {
        return Ok(());
    }
    let mut directories = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    for directory in directories {
        bin_directories(&directory, depth - 1, tool, paths)?;
    }
    Ok(())
}
impl Tools {
    fn select(root: &Path, target: &str, profile: &Profile, firmware: bool) -> Result<Self> {
        let esp = target == "xtensa-esp32s3-nuttx";
        let sim = target == "aarch64-nuttx-sim-darwin";
        if !esp && !sim && !matches!(
            target,
            "thumbv7em-nuttx-eabihf" | "thumbv8m.main-nuttx-eabi" | "thumbv8m.main-nuttx-eabihf"
        ) {
            return Err("unsupported NuttX std target".into());
        }
        if sim
            && (profile.data["board"] != "sim:nsh"
                || !cfg!(all(target_os = "macos", target_arch = "aarch64")))
        {
            return Err("this native NuttX sim target requires sim:nsh on Apple Silicon".into());
        }
        let qemu = match profile.data.get("requires-qemu") {
            None => true,
            Some(v) => v.as_bool().ok_or("requires-qemu must be boolean")?,
        };
        let native = env::consts::OS == "linux" && env::consts::ARCH == "x86_64";
        let explicit_esp = esp && env::var("NXRS_ESP32S3_NATIVE_TOOLS").as_deref() == Ok("1");
        let explicit_arm = env::consts::OS == "macos"
            && !esp
            && (!qemu || profile.data["machine"] == "ARM")
            && env::var("NXRS_NUTTX_NATIVE_TOOLS").as_deref() == Ok("1");
        if !(native || explicit_esp || explicit_arm || sim) {
            return Err("NuttX requires Linux x86_64 or an explicit supported native-board tool environment".into());
        }
        let sdk = if esp {
            "esp-1.100.0.0"
        } else {
            "nightly-2026-11-26"
        };
        let bundle = env::var_os("NXRS_QEMU_TOOLS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target/qemu-tools"));
        let mut paths = Vec::new();
        if esp {
            bin_directories(&bundle.join("gcc"), 6, "xtensa-esp-elf-gcc", &mut paths)?;
            bin_directories(&bundle.join("qemu"), 6, "qemu-system-xtensa", &mut paths)?;
        }
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        let path = env::join_paths(paths).map_err(|e| e.to_string())?;
        let cargo = PathBuf::from(
            output(Command::new("rustup").args([
                "which",
                "--toolchain",
                if esp { "1.100.0" } else { sdk },
                "cargo",
            ]))?
            .trim(),
        );
        let rustc = if esp {
            env::var_os("RUSTC")
                .map(PathBuf::from)
                .unwrap_or_else(|| bundle.join("rust-installed/bin/rustc"))
        } else {
            PathBuf::from(
                output(Command::new("rustup").args(["which", "--toolchain", sdk, "rustc"]))?.trim(),
            )
        };
        if !rustc.is_file() {
            return Err(
                "missing pinned source Rust compiler; set RUSTC or prepare the tool bundle".into(),
            );
        }
        let prefix = if sim && profile.data["crossdev"] == "" {
            String::new()
        } else {
            string(&profile.data, "crossdev")?.into()
        };
        if sim && !prefix.is_empty() {
            return Err("native NuttX sim requires an empty crossdev prefix".into());
        }
        for tool in ["git", "make", "rustup"] {
            find_program(tool)?;
        }
        let required: &[_] = if sim {
            &["cc", "ar", "ld", "nm", "xcrun"]
        } else if firmware {
            &["gcc", "ld", "objcopy", "objdump", "readelf", "nm", "size"]
        } else {
            &["gcc", "ld", "ar"]
        };
        for suffix in required {
            crate::find_program_on_path(&format!("{prefix}{suffix}"), &path)?;
        }
        if esp && firmware {
            crate::find_program_on_path("esptool.py", &path)?;
            if qemu {
                crate::find_program_on_path("qemu-system-xtensa", &path)?;
            }
        }
        Ok(Self {
            sdk,
            cargo,
            rustc,
            prefix,
            esp,
            sim,
            path,
        })
    }
    fn command(&self, name: &str) -> Command {
        let mut c = Command::new(name);
        c.env("PATH", &self.path)
            .env("LC_ALL", "C")
            .env("RUSTC_BOOTSTRAP", "1")
            .env(
                "RUSTUP_TOOLCHAIN",
                if self.esp { "1.100.0" } else { self.sdk },
            );
        c
    }
    fn program(&self, name: &str) -> Result<PathBuf> {
        crate::find_program_on_path(name, &self.path)
    }

    fn compiler(&self) -> String {
        if self.sim {
            "cc".into()
        } else {
            format!("{}gcc", self.prefix)
        }
    }

    fn symbols(&self, path: &Path) -> Result<String> {
        let symbols = output(self.command(&format!("{}nm", self.prefix)).arg(path))?;
        if !self.sim {
            return Ok(symbols);
        }
        Ok(symbols
            .lines()
            .map(|line| {
                let (prefix, name) = line.rsplit_once(' ').unwrap_or(("", line));
                format!("{prefix} {}\n", name.strip_prefix('_').unwrap_or(name))
            })
            .collect())
    }
}

fn build_flag(settings: &Value, key: &str, default: bool) -> Result<bool> {
    match settings.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("build.{key} must be boolean")),
    }
}

fn size_policy(settings: &Value, target: &str, options: &Options) -> Result<(bool, bool)> {
    let size = build_flag(settings, "size-optimized", true)?;
    let supports_compact = size && target == "xtensa-esp32s3-nuttx";
    let compact = build_flag(
        settings,
        "compact-inlining",
        supports_compact || options.compact_inlining,
    )?;
    if compact && !supports_compact {
        return Err("compact inlining requires a size-optimized ESP32-S3 NuttX build".into());
    }
    Ok((size, compact))
}

fn panic_policy(settings: &Value, options: &Options) -> Result<(bool, bool)> {
    let trace = build_flag(settings, "trace-only-backtrace", true)?;
    // Existing trace-only selections keep reporting panic messages unless
    // they explicitly requested immediate abort.
    let trace_requested = options.trace || settings.get("trace-only-backtrace").is_some();
    let immediate = build_flag(
        settings,
        "panic-immediate-abort",
        options.immediate || (trace && !trace_requested),
    )?;
    if immediate && !trace {
        return Err("immediate abort requires trace-only backtrace".into());
    }
    Ok(if options.panic_diagnostics {
        (false, false)
    } else {
        (trace, immediate)
    })
}

/// The same effective policy is consumed by builds and all inspection paths.
struct BuildPolicy {
    size: bool,
    compact_inlining: bool,
    trace: bool,
    immediate: bool,
    abi: String,
    math: crate::math::Policy,
}

impl BuildPolicy {
    fn resolve(profile: &Profile, options: &Options) -> Result<Self> {
        options.validate_for_backend("nuttx")?;
        let settings = profile.data.get("build").unwrap_or(&Value::Null);
        crate::profile::validate_build_settings(settings)?;
        let target = profile.data["target"].as_str().unwrap_or("");
        let (size, compact_inlining) = size_policy(settings, target, options)?;
        let (trace, immediate) = panic_policy(settings, options)?;
        let abi = settings.get("abi-profile").and_then(Value::as_str)
            .or(options.abi.as_deref()).unwrap_or("active");
        if !["active", "minimal"].contains(&abi)
            || (profile.data.pointer("/build/protected-runtime") == Some(&json!(true)) && abi != "active")
        {
            return Err("invalid ABI profile".into());
        }
        let math = crate::math::Policy::resolve(profile)?;
        Ok(Self { size, compact_inlining, trace, immediate, abi: abi.into(), math })
    }

    fn add_to_report(&self, profile: &Profile, app: Option<&App>, options: &Options, report: &mut Value) -> Result<()> {
        let origin = |key: &str, cli: Option<&str>, default: &str| {
            if profile.data["build"].get(key).is_some() {
                json!({"kind":"profile", "field":format!("build.{key}"),
                    "source":profile.source_of(&format!("build.{key}"))})
            } else if let Some(argument) = cli {
                json!({"kind":"command line", "argument":argument})
            } else {
                json!({"kind":"default", "rule":default})
            }
        };
        let panic_origin = |key, cli, default| if options.panic_diagnostics {
            json!({"kind":"command line", "argument":"--panic-diagnostics"})
        } else { origin(key, cli, default) };
        report["build-policy"] = json!({
            "size-optimized":{"value":self.size, "origin":origin("size-optimized", options.size.then_some("--size-optimized"), "enabled for NuttX")},
            "compact-inlining":{"value":self.compact_inlining, "origin":origin("compact-inlining", options.compact_inlining.then_some("--compact-inlining"), "enabled for size-optimized ESP32-S3")},
            "trace-only-backtrace":{"value":self.trace, "origin":panic_origin("trace-only-backtrace", options.trace.then_some("--trace-only-backtrace"), "trace-only standard library")},
            "panic-immediate-abort":{"value":self.immediate, "origin":panic_origin("panic-immediate-abort", options.immediate.then_some("--panic-immediate-abort"), "enabled unless trace-only reporting is explicitly selected or trace-only is disabled")},
            "panic-reporting":!self.immediate,
            "abi-profile":{"value":self.abi, "origin":origin("abi-profile", options.abi.as_ref().map(|_| "--abi-profile"), "active target ABI")},
        });
        report["resource-budgets"] = resource_budgets(profile, app)?;
        report["math"] = self.math.report();
        Ok(())
    }
}

/// Add the build's selected policy and configured budgets to an existing report.
pub fn add_configuration_report(profile: &Profile, app: Option<&App>, options: &Options, report: &mut Value) -> Result<()> {
    BuildPolicy::resolve(profile, options)?.add_to_report(profile, app, options, report)
}

/// Configured budgets only: this does not inventory source-owned workers or
/// establish runtime use, headroom, or the set of linked capability instances.
fn resource_budgets(profile: &Profile, app: Option<&App>) -> Result<Value> {
    let mut budgets = profile.resource_budgets()?;
    if let Some(app) = app {
        budgets["registered-command"] = json!({"manifest":app.manifest,"command":app.command,
            "stack-bytes":app.stack,"priority":app.priority,
            "selection":"registered command metadata, including command-line overrides"});
        let init = boot::init_config(profile, &app.command, app.priority.into(), app.stack.into())?;
        if !init.is_empty() {
            let number = |symbol: &str| -> Result<u64> {
                init.get(symbol)
                    .ok_or_else(|| format!("missing generated {symbol}"))?
                    .parse::<u64>()
                    .map_err(|error| error.to_string())
            };
            let origin = |field: &str| {
                if profile.data["init"].get(field).is_some() {
                    let field = format!("init.{field}");
                    json!({"kind":"profile", "source":profile.source_of(&field), "field":field})
                } else {
                    json!({"kind":"registered command", "field":field})
                }
            };
            let entrypoint: String = serde_json::from_str(
                init.get("INIT_ENTRYPOINT").ok_or("missing generated INIT_ENTRYPOINT")?,
            ).map_err(|error| error.to_string())?;
            budgets["startup-entry"] = json!({"entrypoint":entrypoint,
                "stack-bytes":number("INIT_STACKSIZE")?,"priority":number("INIT_PRIORITY")?,
                "origins":{"stack-bytes":origin("stack-bytes"),"priority":origin("priority")},
                "selection":"generated NuttX init entry"});
        }
    }
    Ok(budgets)
}

fn stage_sources(root: &Path, out: &Path) -> Result<()> {
    let nuttx = out.join("nuttx");
    let apps = out.join("apps");
    for (component, dest) in [("nuttx", &nuttx), ("nuttx-apps", &apps)] {
        let rev = source::revision(root, component)?;
        source::archive_revision(&root.join("external").join(component), &rev, dest)?;
        source::apply_series(
            root,
            dest,
            component,
            &rev,
            &out.join(format!("{component}-patches.json")),
            false,
        )?;
    }
    source::stamp(root, &nuttx, &source::revision(root, "nuttx")?)?;
    Ok(())
}

// The nRF5340's radio runs a separate NuttX image on the network core.
// Build it from the same pinned sources as the application-core host.
fn nrf5340_network_core(
    root: &Path,
    out: &Path,
    tools: &Tools,
    jobs: usize,
    reused: bool,
) -> Result<Vec<PathBuf>> {
    let controller = out.join("network-core");
    let nuttx = controller.join("nuttx");
    let config = nuttx.join(".config");
    if !reused {
        fs::create_dir(&controller).map_err(|error| error.to_string())?;
        stage_sources(root, &controller)?;
        let config_tools = nuttx_config::ConfigTools::prepare(root, &tools.path)?;
        let command = |name: &str| config_tools.command(tools.command(name));
        nuttx_config::seed(&nuttx, "nrf5340-dk:rpmsghci_sdc_cpunet", command)?;
        // Correct the upstream seed's RAM size and remove its example address.
        nuttx_config::configure(&config, &BTreeMap::from([
            ("RAM_SIZE".into(), "65536".into()),
            ("NRF53_SDC_PUB_ADDR".into(), "0".into()),
            ("NRF53_SDC_FICR_STATIC_ADDR".into(), "n".into()),
        ]))?;
        run(command("make").current_dir(&nuttx).arg("olddefconfig"))?;
    }
    let requirements = [
        "CONFIG_ARCH_CHIP_NRF5340_CPUNET=y", "CONFIG_RAM_START=0x21000000",
        "CONFIG_RAM_SIZE=65536", "CONFIG_NRF53_SOFTDEVICE_CONTROLLER=y",
        "CONFIG_BLUETOOTH_RPMSG_SERVER=y", "CONFIG_RPTUN=y",
        "CONFIG_NRF53_SDC_PUB_ADDR=0", "CONFIG_NRF53_SDC_FICR_STATIC_ADDR=n",
        "CONFIG_RAW_BINARY=y",
    ].map(str::to_owned);
    required(&read(&config)?, &requirements)?;
    run(tools.command("make").current_dir(&nuttx)
        .args([format!("-j{jobs}"), format!("CROSSDEV={}", tools.prefix)]))?;
    required(&read(&config)?, &requirements)?;
    let elf = nuttx.join("nuttx");
    let image = nuttx.join("nuttx.bin");
    let symbols = tools.symbols(&elf)?;
    require_symbols(&symbols, &[("nrf53_rpmsghci_server_initialize", "Tt"),
        ("mpsl_init", "Tt"), ("sdc_enable", "Tt")])?;
    if !symbols.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next().and_then(|address| u64::from_str_radix(address, 16).ok()) == Some(0x01000000)
            && fields.last() == Some("_stext")
    }) {
        return Err("network-core image must start at 0x01000000".into());
    }
    let size = image.metadata().map_err(|error| error.to_string())?.len();
    if size == 0 || size > 256 * 1024 {
        return Err("network-core image does not fit 256 KiB flash".into());
    }
    let receipt = out.join("network-core.json");
    write_json(&receipt, &json!({
        "schema": 1, "file": "network-core/nuttx/nuttx.bin",
        "address": 0x01000000u32, "size": size, "sha256": hash(&image)?,
        "qualification": "native-link-only",
    }))?;
    println!("NuttX network-core image: {}", image.display());
    Ok(vec![elf, image, config, receipt])
}

fn stage_application(root: &Path, out: &Path) -> Result<PathBuf> {
    let entry = out.join("apps/examples/nxrs_std_app");
    fs::create_dir_all(&entry).map_err(|e| e.to_string())?;
    for file in fs::read_dir(root.join("tools/build/nuttx/std-app")).map_err(|e| e.to_string())? {
        let file = file.map_err(|e| e.to_string())?;
        reuse::copy_if_changed(&file.path(), &entry.join(file.file_name()))?;
    }
    Ok(entry)
}

fn board_configuration(profile: &Profile) -> Result<String> {
    match profile.native_board() {
        Some(board) => Ok(format!("../board/configs/{}", board.configuration)),
        None if profile.data.get("board-dir").is_some() => {
            Err("custom board requires resolved source inputs".into())
        }
        None => Ok(string(&profile.data, "board")?.into()),
    }
}

fn stage_board(profile: &Profile, out: &Path, reused: bool) -> Result<Vec<PathBuf>> {
    let Some(board) = profile.native_board() else {
        return Ok(vec![]);
    };
    board.verify()?;
    let destination = out.join("board");
    if reused {
        let metadata = fs::symlink_metadata(&destination).map_err(|error| error.to_string())?;
        if !metadata.is_dir() || metadata.is_symlink() {
            return Err("custom board must be an owned build directory".into());
        }
    } else {
        fs::create_dir(&destination).map_err(|error| error.to_string())?;
    }
    let owned_directory = destination
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut inputs = Vec::new();
    for (relative, expected) in &board.files {
        let source = board.directory.join(relative);
        let target = destination.join(relative);
        if !reused {
            fs::create_dir_all(target.parent().ok_or("board file parent")?)
                .map_err(|error| error.to_string())?;
            fs::copy(&source, &target).map_err(|error| error.to_string())?;
        }
        if fs::symlink_metadata(&target)
            .map_err(|error| error.to_string())?
            .is_symlink()
            || !target
                .canonicalize()
                .map_err(|error| error.to_string())?
                .starts_with(&owned_directory)
            || hash(&target)? != *expected
        {
            return Err(format!("staged board source differs: {}", target.display()));
        }
        inputs.push(target);
    }
    board.verify()?;
    let record = out.join("board-source.json");
    write_json(
        &record,
        &json!({"schema":1,"source":board.directory,
        "board":board.name,"configuration":board.configuration,"files":board.files}),
    )?;
    inputs.push(record);
    Ok(inputs)
}

fn target_spec(out: &Path, tools: &Tools, rustc: &Path, app: &App, p: &Profile, config: &str) -> Result<PathBuf> {
    let target = string(&p.data, "target")?;
    let mut target_arg = PathBuf::from(target);
    if tools.esp {
        let bare = output(
            tools
                .command(rustc.to_str().ok_or("compiler path UTF-8")?)
                .args([
                    "-Z",
                    "unstable-options",
                    "--print",
                    "target-spec-json",
                    "--target",
                    "xtensa-esp32s3-none-elf",
                ]),
        )?;
        reuse::write_if_changed(&out.join("xtensa-bare-target.json"), bare.as_bytes())?;
        let mut spec: Value = serde_json::from_str(&bare).map_err(|e| e.to_string())?;
        if spec["arch"] != "xtensa"
            || spec["cpu"] != "esp32s3"
            || !(spec["target-pointer-width"] == "32" || spec["target-pointer-width"] == 32)
            || spec["max-atomic-width"] != 32
        {
            return Err("unqualified Xtensa target specification".into());
        }
        for (key, value) in [
            ("os", json!("nuttx")),
            ("target-family", json!(["unix"])),
            ("executables", json!(true)),
            ("has-thread-local", json!(false)),
            ("linker-flavor", json!("ld")),
            ("linker", json!("xtensa-esp32s3-elf-ld")),
            ("relocation-model", json!("static")),
            (
                "metadata",
                json!({"description":format!("Nxrs deployment {}-{}",app.bin,p.name()),"std":true}),
            ),
        ] {
            spec[key] = value;
        }
        // ESP32-S3 hardware CAS cannot address external PSRAM. Use the same
        // NuttX libc atomics for Rust and C whenever that configuration is active.
        if config
            .lines()
            .any(|line| line == "CONFIG_LIBC_ATOMIC_IRQ=y")
            && config.lines().any(|line| line == "CONFIG_SMP=y")
            && config.lines().any(|line| line == "CONFIG_ESP32S3_SPIRAM=y")
        {
            let features = spec["features"].as_str().unwrap_or_default();
            spec["features"] = json!([features, "-s32c1i,-forced-atomics"]
                .into_iter()
                .filter(|feature| !feature.is_empty())
                .collect::<Vec<_>>()
                .join(","));
        }
        for key in ["pre-link-args", "late-link-args", "post-link-args"] {
            spec.as_object_mut().unwrap().remove(key);
        }
        target_arg = out.join(format!("{target}.json"));
        reuse::write_if_changed(
            &target_arg,
            serde_json::to_string_pretty(&spec)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )?;
    } else if tools.sim {
        let mut spec: Value =
            serde_json::from_str(include_str!("../nuttx/aarch64-nuttx-sim-darwin.json"))
                .map_err(|e| e.to_string())?;
        // LLVM emits Mach-O while Rust continues to select the NuttX standard library.
        spec["entry-name"] = json!(format!("{}_main", app.command));
        target_arg = out.join(format!("{target}.json"));
        reuse::write_if_changed(
            &target_arg,
            serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())?.as_bytes(),
        )?;
    }
    Ok(target_arg)
}

fn size_release_defaults(
    release: &Value,
    configured: &Value,
    inherited: impl Fn(&str) -> bool,
) -> Vec<(&'static str, &'static str)> {
    [
        ("opt-level", "CARGO_PROFILE_RELEASE_OPT_LEVEL", "z"),
        ("codegen-units", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
    ]
    .into_iter()
    .filter(|(field, variable, _)| {
        release.get(field).is_none() && configured.get(field).is_none() && !inherited(variable)
    })
    .map(|(_, variable, value)| (variable, value))
    .collect()
}

fn cargo_command(
    root: &Path,
    app: &App,
    p: &Profile,
    out: &Path,
    options: &Options,
    tools: &Tools,
    target_arg: &Path,
) -> Result<Command> {
    let BuildPolicy { size, compact_inlining, trace, immediate, .. } = BuildPolicy::resolve(p, options)?;
    let linker = out.join("nxrs-nuttx-link");
    // Encoded flags preserve paths containing spaces without a shell/linker shim.
    let mut flags = vec![
        "-C".to_owned(),
        if immediate { "panic=immediate-abort" } else { "panic=abort" }.into(),
        "-C".into(),
        format!("linker={}", linker.display()),
    ];
    if compact_inlining {
        flags.push("-Cllvm-args=-inline-threshold=0".into());
    }
    if immediate || tools.esp || tools.sim {
        flags.push("-Zunstable-options".into());
    }
    let diagnostic_unwind = env::var("NXRS_NUTTX_DIAGNOSTIC_UNWIND").as_deref() == Ok("1");
    if diagnostic_unwind {
        flags.extend(["-C".into(), "force-unwind-tables=yes".into()]);
    }
    let mut cargo = tools.command(tools.cargo.to_str().ok_or("cargo path UTF-8")?);
    cargo
        .current_dir(root)
        .args(["build", "--locked", "--release", "--manifest-path"])
        .arg(dunce::simplified(&app.manifest))
        .args(["-p", &app.package, "--bin", &app.bin, "--target"])
        .arg(target_arg)
        .args([
            "-Zbuild-std=std,panic_abort",
            "--message-format=json-render-diagnostics",
        ])
        .env("RUSTC", &tools.rustc)
        .env("CARGO_BUILD_RUSTC", &tools.rustc)
        .env(
            "CARGO_PROFILE_RELEASE_LTO",
            if size { "fat" } else { "false" },
        )
        .env(
            "CARGO_PROFILE_RELEASE_DEBUG",
            if size && !options.panic_diagnostics && !diagnostic_unwind && p.diagnostics()?.is_none() { "0" } else { "1" },
        )
        .env("CARGO_PROFILE_RELEASE_STRIP", "none")
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    if size {
        // Cargo owns workspace discovery, including detached applications. Fill
        // only missing base release settings; explicit settings and package
        // overrides continue to control speed-sensitive code.
        let workspace = output(
            tools.command(tools.cargo.to_str().ok_or("cargo path UTF-8")?)
                .current_dir(root)
                .args(["locate-project", "--workspace", "--message-format", "plain", "--manifest-path"])
                .arg(dunce::simplified(&app.manifest)),
        )?;
        let manifest = crate::profile::manifest(Path::new(workspace.trim()))?;
        let release = &manifest["profile"]["release"];
        let inherited = |name: &str| env::var_os(name).is_some();
        if !size_release_defaults(release, &Value::Null, inherited).is_empty() {
            // Query Cargo's merged configuration too. This respects release
            // settings in .cargo/config.toml and explicit --config inputs.
            let mut query = tools.command(tools.cargo.to_str().ok_or("cargo path UTF-8")?);
            query.current_dir(root).args([
                "-Zunstable-options", "config", "get", "--format=json-value", "profile.release",
            ]);
            if let Some(config) = env::var_os("NXRS_CARGO_CONFIG") {
                query.arg("--config").arg(config);
            }
            let result = query.output().map_err(|e| e.to_string())?;
            let configured = if result.status.success() {
                serde_json::from_slice(&result.stdout).map_err(|e| e.to_string())?
            } else if String::from_utf8_lossy(&result.stderr).contains("config value `profile.release` is not set") {
                Value::Null
            } else {
                return Err("could not read Cargo release configuration".into());
            };
            cargo.envs(size_release_defaults(release, &configured, inherited));
        }
    }
    if tools.esp || tools.sim {
        cargo.arg("-Zjson-target-spec");
    }
    options.configure_cargo(&mut cargo, &[]);
    if trace {
        // std's panic hook is gated by `backtrace`. Trace-only selects raw
        // addresses in the formatter, but does not enable the hook itself.
        cargo.arg(if immediate {
            "-Zbuild-std-features=backtrace-trace-only,optimize_for_size"
        } else {
            "-Zbuild-std-features=backtrace-trace-only,optimize_for_size,backtrace"
        });
    }
    if let Some(config) = env::var_os("NXRS_CARGO_CONFIG") {
        cargo.arg("--config").arg(config);
    }
    Ok(cargo)
}

struct InspectionInputs {
    model: Option<nuttx_config::LiveModel>,
    directory: inspection_cache::Directory,
    board_identity: Value,
    seed: String,
    tools: nuttx_config::ConfigTools,
}

#[derive(Default)]
pub struct Inspection {
    inputs: Option<InspectionInputs>,
    live: bool,
    components: bool,
}

impl Inspection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn editor() -> Self {
        Self { live: true, ..Self::default() }
    }

    pub fn include_components(&mut self, include: bool) {
        self.components = include;
    }

    pub fn inspect(&mut self, root: &Path, app: &App, p: &Profile, options: &Options) -> Result<Value> {
        let policy = BuildPolicy::resolve(p, options)?;
        let deployment = deployment::validate(root, &app.manifest, p, "nuttx")?;
        let protected = deployment["nuttx-build-mode"] == "protected";
        let board = string(&p.data, "board")?;
        let board_configuration = board_configuration(p)?;
        let mut configuration = Configuration::assemble(p, app, protected, options)?;
        let iram = iram_layout_source(root, p)?;
        // Make selects its Kconfig includes and source links from these inputs.
        let make_settings = configuration
            .values
            .iter()
            .filter(|(name, _)| {
                ["ARCH", "APPS_", "HOST_", "WINDOWS_", "BUILD_"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            })
            .collect::<BTreeMap<_, _>>();
        let board_identity = json!({"board":board, "make":make_settings,
            "iram":iram.as_deref().map(hash).transpose()?,
            "custom":p.native_board().map(|board| (&board.directory, &board.files))});
        if self
            .inputs
            .as_ref()
            .is_none_or(|inputs| inputs.board_identity != board_identity)
        {
            self.inputs = None;
            let tools =
                nuttx_config::ConfigTools::prepare(root, &env::var_os("PATH").unwrap_or_default())?;
            let identity = self.live
                .then(|| inspection_cache::inputs(root, &board_identity, iram.as_deref()))
                .transpose()?;
            let (mut directory, cached_seed) =
                inspection_cache::Directory::open(root, identity.as_ref())?;
            let seed = if let Some(seed) = cached_seed {
                seed
            } else {
                let out = &directory.path;
                stage_sources(root, out)?;
                stage_board(p, out, false)?;
                stage_application(root, out)?;
                if let Some(layout) = &iram {
                    stage_iram_layout(layout, &out.join("nuttx"))?;
                }
                let seed = nuttx_config::seed(&out.join("nuttx"), &board_configuration, |name| {
                    tools.command(inspection_command(name))
                })?;
                if let Some(expected) = &identity {
                    let now = inspection_cache::inputs(root, &board_identity, iram.as_deref())?;
                    if now != *expected {
                        return Err(
                            "native source inputs changed during preparation; reopen the editor".into()
                        );
                    }
                    directory.complete(expected, &seed)?;
                }
                seed
            };
            self.inputs = Some(InspectionInputs {
                model: None,
                directory,
                board_identity,
                seed,
                tools,
            });
        }
        let inputs = self.inputs.as_mut().ok_or("missing native inspection inputs")?;
        let out = &inputs.directory.path;
        if let Some(radio) = p.data.get("radio-firmware") {
            let radio = radio.as_str().ok_or("radio-firmware must be a string")?;
            if !radio.is_empty() {
                let (wifi, length, bt) = crate::radio::inspect(root, radio)?;
                apply_radio_config(&mut configuration, &wifi, length, bt.as_deref());
            }
        }
        let nuttx = out.join("nuttx");
        let command = |name: &str| inputs.tools.command(inspection_command(name));
        let mut report = if self.live {
            // A failed worker does not remain attached to the next preview.
            let update = if let Some(mut model) = inputs.model.take() {
                model
                    .resolve(&nuttx, &inputs.seed, &configuration)
                    .map(|report| (model, report))
            } else {
                nuttx_config::LiveModel::start(
                    root, &nuttx, &inputs.seed, &configuration, command("make"),
                )
            };
            let (model, report) = match update {
                Ok(result) => result,
                Err(error) => {
                    // Reopening a failed editor prepares a fresh generation.
                    inputs.directory.invalidate();
                    return Err(error);
                }
            };
            inputs.model = Some(model);
            report
        } else {
            nuttx_config::resolve(root, &nuttx, out, &inputs.seed, &configuration, true, command)?
        };
        let config = read(&nuttx.join(".config"))?;
        if let Err(error) = configuration.validate(p, &config) {
            report["problems"].as_array_mut().ok_or("missing configuration diagnostics")?.push(json!(error));
        }
        configuration.add_provenance(p, &mut report)?;
        report["stage"] = json!(if self.live {
            "live Kconfig preview"
        } else {
            "native olddefconfig"
        });
        report["board"] = json!(board);
        report["profile"] = json!(p.name());
        report["application"] = json!(app.bin);
        report["config"] = json!(config);
        report["resolved-profile"] = p.json()?;
        report["cargo"] = options.cargo_report(p)?;
        report["dependency_resolution"] = deployment["dependency_resolution"].clone();
        if self.components {
            match Tools::select(root, string(&p.data, "target")?, p, false) {
                Ok(tools) => {
                    let selection = (|| {
                        let temp = crate::TempDir::new(&env::temp_dir())?;
                        let target = target_spec(&temp.0, &tools, &tools.rustc, app, p, &config)?;
                        let effective = options.for_profile(p)?;
                        let mut command = cargo_command(root, app, p, &temp.0, &effective, &tools, &target)?;
                        let selection = crate::cargo_graph::resolve(&mut command, p)?;
                        policy.math.validate_packages(&selection.packages)?;
                        Ok::<_, String>(selection.json())
                    })();
                    match selection {
                        Ok(selection) => report["dependency_resolution"] = selection,
                        Err(error) => {
                            report["dependency_resolution"] = json!({"status":"failed","reason":error});
                            report["problems"].as_array_mut().ok_or("missing configuration diagnostics")?.push(json!(error));
                        }
                    }
                }
                Err(reason) => report["dependency_resolution"] = json!({"status":"pending","reason":reason}),
            }
        }
        policy.add_to_report(p, Some(app), options, &mut report)?;
        // These are the effective native settings, with the same source and
        // ownership as `config explain`; no Rust source parsing is involved.
        report["resource-budgets"]["native"] = json!(report["symbols"].as_object()
            .into_iter().flatten().filter(|(name, _)|
                name.ends_with("STACKSIZE") || name.ends_with("STACK_DEFAULT") || name.as_str() == "ARCH_INTERRUPTSTACK")
            .collect::<BTreeMap<_, _>>());
        Ok(report)
    }
}

fn inspection_command(name: &str) -> Command {
    let mut command = Command::new(name);
    command.env("LC_ALL", "C");
    command
}

pub fn inspect_config(root: &Path, app: &App, p: &Profile, options: &Options) -> Result<Value> {
    Inspection::new().inspect(root, app, p, options)
}

fn configure_radio(root: &Path, out: &Path, radio: &str, configuration: &mut Configuration) -> Result<Vec<PathBuf>> {
    if radio.is_empty() {
        return Ok(vec![]);
    }
    let (wifi, length, bt) = crate::radio::prepare(root, out, radio)?;
    apply_radio_config(configuration, &wifi, length, bt.as_deref());
    let mut inputs = vec![out.join("radio-firmware.json"), wifi];
    inputs.extend(bt);
    Ok(inputs)
}

fn apply_radio_config(configuration: &mut Configuration, wifi: &Path, length: usize, bt: Option<&Path>) {
    configuration.values.insert("CYW43439_FIRMWARE_BIN_PATH".into(), format!("\"{}\"", wifi.display()));
    configuration.values.insert("CYW43439_FIRMWARE_LEN".into(), length.to_string());
    if let Some(bt) = bt {
        configuration.values.insert("CYW43439_BLUETOOTH_FIRMWARE_BIN_PATH".into(), format!("\"{}\"", bt.display()));
    }
}

pub fn build(root: &Path, app: &App, p: &Profile, out: &Path, options: &Options) -> Result<()> {
    build_or_prepare(root, app, p, out, options, None)
}

/// Refresh the same preparation the build consumes, stopping before firmware compilation.
pub fn prepare_config(
    root: &Path,
    app: &App,
    p: &Profile,
    out: &Path,
    options: &Options,
    preview: &str,
) -> Result<()> {
    build_or_prepare(root, app, p, out, options, Some(preview))
}

fn build_or_prepare(
    root: &Path,
    app: &App,
    p: &Profile,
    out: &Path,
    options: &Options,
    preview: Option<&str>,
) -> Result<()> {
    let firmware = preview.is_none();
    let policy = BuildPolicy::resolve(p, options)?;
    let requested = options.kconfig()?;
    let mut deployment = deployment::validate(root, &app.manifest, p, "nuttx")?;
    deployment["cargo"] = options.cargo_report(p)?;
    let options = &options.for_profile(p)?;
    let protected = deployment["nuttx-build-mode"] == "protected";
    let target = string(&p.data, "target")?;
    let board = string(&p.data, "board")?;
    let machine = string(&p.data, "machine")?;
    let image = string(&p.data, "image")?;
    let BuildPolicy { size, compact_inlining, trace, immediate, ref abi, ref math } = policy;
    let abi = abi.as_str();
    policy.add_to_report(p, Some(app), options, &mut deployment)?;
    let signed = p.data.get("mcuboot").is_some();
    let signing = if signed && firmware {
        Some(boot::Signing::environment()?)
    } else {
        None
    };
    let mut configuration = Configuration::assemble(p, app, protected, options)?;
    deployment["mutex_policy"] = configuration.mutex_policy.evidence();
    let jobs = env::var("NXRS_NUTTX_BUILD_JOBS")
        .unwrap_or("4".into())
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0 && *n <= 128)
        .ok_or("build jobs must be between 1 and 128")?;
    let tools = Tools::select(root, target, p, firmware)?;
    let mut sources: Vec<_> = options
        .helpers
        .iter()
        .map(|path| {
            if path.is_absolute() {
                path.clone()
            } else {
                root.join(path)
            }
        })
        .collect();
    for path in &sources {
        if !path.is_file() {
            return Err(format!("missing native helper: {}", path.display()));
        }
    }
    let iram_layout = iram_layout_source(root, p)?;
    let out = build::prepare_output(root, out)?;
    let output_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(out.join(".nxrs-build.json"))
        .map_err(|error| error.to_string())?;
    output_lock
        .try_lock()
        .map_err(|error| format!("NuttX build output {}: {error}", out.display()))?;
    for input in std::iter::once(&app.manifest)
        .chain(p.source_paths())
        .chain(sources.iter())
        .chain(iram_layout.iter())
        .chain(signing.iter().flat_map(|s| [&s.key, &s.root]))
    {
        if input
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(&out)
        {
            return Err(
                "build inputs and signing keys must be outside the owned output directory".into(),
            );
        }
    }
    if env::var_os("NXRS_SHARED_NUTTX_STD_SYSROOT").is_some_and(|p| {
        PathBuf::from(p)
            .canonicalize()
            .is_ok_and(|p| p.starts_with(&out))
    }) {
        return Err("shared SDK must be outside the owned output directory".into());
    }
    let original_sysroot = PathBuf::from(
        output(
            tools
                .command(tools.rustc.to_str().ok_or("compiler path UTF-8")?)
                .args(["--print", "sysroot"]),
        )?
        .trim(),
    );
    let shared_sysroot = env::var_os("NXRS_SHARED_NUTTX_STD_SYSROOT").map(PathBuf::from);
    let sdk_input = shared_sysroot.as_deref().unwrap_or(&original_sysroot);
    let radio = match p.data.get("radio-firmware") {
        None => "",
        Some(value) => value.as_str().ok_or("radio-firmware must be a string")?,
    };
    let helper_inputs = sources
        .iter()
        .map(|path| helper_identity(path))
        .collect::<Result<Vec<_>>>()?;
    let cache_inputs = json!({
        "profile":p.data,"profile_input_fingerprint":p.input_fingerprint(),
        "configuration":configuration.values,"application":app.manifest,
        "kconfig_overrides":requested,
        "mutex_policy":configuration.mutex_policy.evidence(),
        "iram_layout":iram_layout.as_ref().map(|source| hash(source)).transpose()?,
        "entry":[app.command.clone(),app.priority.to_string(),app.stack.to_string()],
        "features":options.features,"no_default_features":options.no_default_features,
        "size":size,"compact_inlining":compact_inlining,"trace":trace,"immediate":immediate,"abi":abi,
        "nuttx":source::revision(root,"nuttx")?,"apps":source::revision(root,"nuttx-apps")?,
        "build_inputs":reuse::snapshot(root,&["upstream","tools/build/nuttx"])?,
        "sdk":sdk_input,"sdk_inputs":reuse::sdk_snapshot(sdk_input)?,
        "compiler":hash(&tools.rustc)?,"native_compiler":hash(&tools.program(&tools.compiler())?)?,
        "controller":hash(&env::current_exe().map_err(|e|e.to_string())?)?,"helpers":helper_inputs,
        "hal_cache":env::var_os("NXRS_ESP_HAL_3RDPARTY_CACHE"),
        "hal_revision":env::var_os("NXRS_ESP_HAL_3RDPARTY_REVISION"),
        "diagnostic_unwind":env::var_os("NXRS_NUTTX_DIAGNOSTIC_UNWIND"),
        "native_environment":native_environment_identity(radio, |name| env::var_os(name))
    });
    let network_core = firmware && board.starts_with("nrf5340-dk:")
        && p.binding("ble") == "nuttx";
    let mut cache_directories = vec!["nuttx", "apps", ".nxrs-link-cache"];
    if network_core {
        cache_directories.push("network-core");
    }
    if p.native_board().is_some() {
        cache_directories.push("board");
    }
    if shared_sysroot.is_none() {
        cache_directories.push("toolchain");
    }
    let retained = cache_paths(&out, &cache_directories)?;
    let reused = reuse::begin(
        &out,
        &cache_inputs,
        &retained.iter().map(String::as_str).collect::<Vec<_>>(),
        options.clean,
    )?;
    if reused {
        clear_success_evidence(&out)?;
    } else {
        reset_output(&out)?;
    }
    let nuttx = out.join("nuttx");
    let apps = out.join("apps");
    if !reused {
        stage_sources(root, &out)?;
    }
    let board_inputs = stage_board(p, &out, reused)?;
    let iram_inputs = match iram_layout {
        Some(source) => stage_iram_layout(&source, &nuttx)?,
        None => vec![],
    };
    let entry = stage_application(root, &out)?;
    let radio_inputs = configure_radio(root, &out, radio, &mut configuration)?;
    if !reused {
        let config_tools = nuttx_config::ConfigTools::prepare(root, &tools.path)?;
        let command = |name: &str| config_tools.command(tools.command(name));
        let seed = nuttx_config::seed(&nuttx, &board_configuration(p)?, command)?;
        let report = nuttx_config::resolve(root, &nuttx, &out, &seed, &configuration, false, command)?;
        nuttx_config::check_report(&report)?;
    }
    let config = read(&nuttx.join(".config"))?;
    configuration.validate(p, &config)?;
    if firmware && config.lines().any(|line| line == "CONFIG_ETC_ROMFS=y") {
        tools.program("genromfs")?;
    }
    // The pinned hook would rewrite the userspace address already resolved above.
    let prebuild = protected.then_some("PREBUILD=");
    let mut context = tools.command("make");
    context
        .current_dir(&nuttx)
        .args([
            "include/nuttx/config.h",
            &format!("CROSSDEV={}", tools.prefix),
        ])
        .args(prebuild);
    if firmware {
        run(&mut context)?;
    } else {
        output(&mut context)?;
    }
    let sysroot = if let Some(shared) = shared_sysroot {
        let shared = shared.canonicalize().map_err(|e| e.to_string())?;
        if !shared.join("bin/rustc").is_file() {
            return Err("missing shared NuttX std sysroot".into());
        }
        for file in
            fs::read_dir(shared.parent().ok_or("sysroot parent")?).map_err(|e| e.to_string())?
        {
            let file = file.map_err(|e| e.to_string())?;
            let name = file.file_name();
            let name = name.to_string_lossy();
            if name == "std-patch.json"
                || ((name.starts_with("std-") || name.starts_with("libc-"))
                    && name.ends_with(".patch"))
            {
                fs::copy(file.path(), out.join(name.as_ref())).map_err(|e| e.to_string())?;
            }
        }
        shared
    } else if reused {
        out.join("toolchain")
    } else {
        sdk::prepare(root, &original_sysroot, &out, tools.sdk)?
    };
    sdk::validate_application(&sysroot, &out.join("std-patch.json"), &app.manifest, tools.sdk)?;
    sources.extend(sdk::native_sources(&sysroot, &out.join("std-patch.json"))?);
    let (sources, objects) = stage_helpers(&sources, &entry)?;
    let rustc = sysroot.join("bin/rustc");
    let target_dir = env::var_os("NXRS_SHARED_CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| out.join("cargo"));
    let elf = target_dir.join(target).join("release").join(&app.bin);
    if !reused {
        // A shared Cargo directory may still contain a fresh executable after a
        // failed native build. Require a new root link when its evidence was reset.
        crate::remove_file(&elf)?;
    }
    let mut make_args = vec![
        format!("CROSSDEV={}", tools.prefix),
        format!("NXRS_STD_ELF={}", elf.display()),
        format!("NXRS_APP_COMMAND={}", app.command),
        format!("NXRS_APP_PRIORITY={}", app.priority),
        format!("NXRS_APP_STACKSIZE={}", app.stack),
    ];
    if !objects.is_empty() {
        make_args.push(format!("NXRS_TARGET_C_SOURCE={}", objects.join(" ")));
    }
    make_args.extend(prebuild.map(str::to_owned));
    if tools.esp {
        make_args.push("ESPTOOL_BINDIR=.".into());
        if !reused {
            if let Some(cache) = env::var_os("NXRS_ESP_HAL_3RDPARTY_CACHE") {
                let cache = PathBuf::from(cache);
                let revision = output(source::git(&cache).args(["rev-parse", "HEAD"]))?;
                if env::var("NXRS_ESP_HAL_3RDPARTY_REVISION").is_ok_and(|s| s != revision.trim()) {
                    return Err("unexpected Espressif HAL cache revision".into());
                }
                copy_hal_cache(
                    &cache,
                    &nuttx.join("arch/xtensa/src/chip/esp-hal-3rdparty"),
                    revision.trim(),
                )?;
            }
        }
    }
    let mut context = tools.command("make");
    context.arg("-C").arg(&nuttx).arg("context").args(&make_args);
    if firmware {
        run(&mut context)?;
    } else {
        output(&mut context)?;
    }
    if !reused
        && signed
        && read(&nuttx.join(".config"))?
            .lines()
            .any(|s| s == "CONFIG_BOOT_MCUBOOT=y")
    {
        source::apply_series(
            root,
            &apps.join("boot/mcuboot/mcuboot"),
            "mcuboot",
            boot::MCUBOOT_REVISION,
            &out.join("mcuboot-patches.json"),
            false,
        )?;
    }
    if !reused && tools.esp {
        patch_esp_hal(root, &nuttx, &out.join("esp-hal-patches.json"))?;
    }
    let (native_config, finalized) = native_context(&tools, &nuttx, &entry, &out, target, &make_args)?;
    configuration.validate(p, &finalized.config)?;
    configuration.validate_context(&nuttx, &config, &finalized.config)?;
    let enabled = |flag| finalized.config.lines().any(|line| line == flag);
    let merged = enabled("CONFIG_ESP32S3_MERGE_BINS=y");
    let compact_simple_boot = target == "xtensa-esp32s3-nuttx"
        && !signed
        && !protected
        && enabled("CONFIG_ESPRESSIF_SIMPLE_BOOT=y")
        && enabled("CONFIG_BUILD_FLAT=y")
        && !enabled("CONFIG_ESPRESSIF_SECURE_FLASH_ENC_ENABLED=y")
        && !enabled("CONFIG_ESP32S3_SPIRAM_FETCH_INSTRUCTIONS=y")
        && !enabled("CONFIG_ESP32S3_SPIRAM_RODATA=y")
        && (!merged || enabled("CONFIG_ESP32S3_QEMU_IMAGE=y"))
        && (image == "nuttx.bin" || (merged && image == "nuttx.merged.bin"));
    if let Some(preview) = preview {
        nuttx_config::verify_preview(preview, &finalized.config)?;
    }
    if protected {
        required(
            &read(&nuttx.join("include/nuttx/config.h"))?,
            &[format!("#define CONFIG_NUTTX_USERSPACE {ESP32S3_USERSPACE:#x}")],
        )?;
    }
    reuse::write_if_changed(&out.join("resolved.config"), finalized.config.as_bytes())?;
    write_json(&out.join("kconfig-requests.json"), &configuration.evidence(&finalized))?;
    let target_arg = target_spec(&out, &tools, &rustc, app, p, &finalized.config)?;
    if tools.esp && firmware {
        let downloads = env::var_os("NXRS_QEMU_TOOLS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target/qemu-tools"))
            .join("downloads.sha256");
        fs::copy(&downloads, out.join("downloads.sha256")).map_err(|error| {
            format!("cannot copy verified toolchain download manifest {}: {error}", downloads.display())
        })?;
    }
    let linker = out.join("nxrs-nuttx-link");
    reuse::copy_if_changed(&env::current_exe().map_err(|e| e.to_string())?, &linker)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&linker, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    let mut cargo = cargo_command(root, app, p, &out, options, &tools, &target_arg)?;
    cargo.env("RUSTC", &rustc)
        .env("CARGO_BUILD_RUSTC", &rustc)
        .env("NUTTX_STD_SYSROOT", &sysroot)
        .env("CARGO_TARGET_DIR", &target_dir)
        .env("NXRS_NUTTX_INCLUDE", nuttx.join("include"))
        .env("NXRS_NUTTX_NATIVE_CONFIG", &native_config)
        .env("NXRS_APP_COMMAND", &app.command)
        .env("NXRS_APP_PRIORITY", app.priority.to_string())
        .env("NXRS_APP_STACKSIZE", app.stack.to_string())
        .env("NUTTX_STD_LINK_LOG", out.join("rust-link.json"));
    // The NuttX standard library already uses this verified private libc
    // source. A Cargo path override also gives normal application dependencies
    // those exact NuttX ABI fixes while retaining the checked-in lockfile.
    cargo
        .arg("--config")
        .arg(sdk::libc_override_config(&sysroot)?);
    build::configure_profile(&mut cargo, &out, root, p, target, "nuttx")?;
    if tools.esp {
        cargo.env(
            "NUTTX_STD_GNU_LINKER",
            tools.program("xtensa-esp32s3-elf-ld")?,
        );
    } else {
        cargo.env_remove("NUTTX_STD_GNU_LINKER");
    }
    if tools.sim {
        cargo.env("NUTTX_STD_MACHO_LINK", "1");
    } else {
        cargo.env_remove("NUTTX_STD_MACHO_LINK");
    }
    let selection = crate::cargo_graph::resolve(&mut cargo, p)?;
    let native_link_roots = selection.native_link_roots()?;
    if !native_link_roots.is_empty() {
        if tools.sim {
            return Err("native resource link roots require an ELF target".into());
        }
        let mut flags = cargo.get_envs().find_map(|(name, value)| {
            if name == "CARGO_ENCODED_RUSTFLAGS" { value.map(|flags| flags.to_os_string()) } else { None }
        }).ok_or("missing native Rust flags")?;
        for symbol in &native_link_roots {
            flags.push("\x1f-Clink-arg=-u\x1f-Clink-arg=");
            flags.push(symbol);
        }
        cargo.env("CARGO_ENCODED_RUSTFLAGS", flags);
    }
    deployment["native-link-roots"] = json!(native_link_roots);
    math.validate_packages(&selection.packages)?;
    deployment["configuration"] = json!(
        build::configure_preparation(&mut cargo, &out, p, &selection, target, "nuttx")?
    );
    let native_resources = out.join("native-resources");
    use nxrs_build_support::prepared_resource;
    let resources = prepare_native_resources(
        &selection,
        p,
        target,
        &native_config,
        &native_resources,
        &tools.path,
    )?;
    let prepared = prepared_resource::ENVIRONMENT;
    if resources.is_empty() {
        cargo.env_remove(prepared);
    } else {
        cargo.env(prepared, &native_resources);
    }
    deployment["native-resources"] = json!(resources);
    deployment["dependency_resolution"] = selection.json();
    deployment["model_features"] = json!(selection.model_features);
    deployment["driver_features"] = json!(selection.driver_features);
    deployment["capability_features"] = json!(selection.capability_features);
    deployment["diagnostic_features"] = json!(selection.diagnostic_features);
    let editor_sdk: BTreeMap<_, _> = ["NXRS_PICO_SDK", "NXRS_TLS_ARCHIVE"]
        .into_iter()
        .filter_map(|name| env::var_os(name).map(|path| (name, PathBuf::from(path))))
        .collect();
    let editor = json!({
        "cargo": tools.cargo,
        "features": options.features.iter()
            .chain(&selection.driver_features)
            .chain(&selection.capability_features)
            .chain(&selection.model_features)
            .chain(&selection.diagnostic_features)
            .collect::<Vec<_>>(),
        "no_default_features": options.no_default_features,
        "sdk": editor_sdk,
    });
    write_json(&out.join("provider-selection.json"), &deployment)?;
    write_json(&out.join(".editor-cargo.json"), &editor)?;
    if !firmware {
        // The editor consumes the prepared std source and will select it
        // when Cargo metadata or check next runs.
        let expected = sysroot.join("lib/rustlib/src/rust/library/std/src/lib.rs")
            .canonicalize().map_err(|e| e.to_string())?;
        write_json(&out.join("std-source.json"), &json!({
            "expected_source": expected, "rustc": rustc,
        }))?;
        return Ok(());
    }
    build::cargo_messages(&mut cargo, &out.join("cargo-messages.jsonl"))?;
    restore_link_evidence(&out, &elf)?;
    build::std_source(&out.join("cargo-messages.jsonl"), &sysroot, &rustc, &out)?;
    let header = if tools.sim {
        let header = output(tools.command("xcrun")
            .args(["llvm-objdump", "--macho", "--private-header"]).arg(&elf))?;
        if !header.lines().any(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            fields.first() == Some(&"MH_MAGIC_64") && fields.get(1) == Some(&machine)
                && fields.get(4) == Some(&"OBJECT")
        }) {
            return Err("Rust input Mach-O machine/type mismatch".into());
        }
        header
    } else {
        let header = output(tools.command(&format!("{}readelf", tools.prefix)).arg("-h").arg(&elf))?;
        if !header.contains("REL (Relocatable file)") || !header.lines().any(|s| {
            s.trim().strip_prefix("Machine:").is_some_and(|s| s.trim() == machine)
        }) {
            return Err("Rust input ELF machine/type mismatch".into());
        }
        header
    };
    let header_name = if tools.sim {
        "rust-macho-header.txt"
    } else {
        "rust-elf-header.txt"
    };
    fs::write(out.join(header_name), header).map_err(|e| e.to_string())?;
    let symbols = tools.symbols(&elf)?;
    let entry_symbol = format!("{}_main", app.command);
    let rust_entry = if tools.sim { entry_symbol.as_str() } else { "main" };
    require_symbols(&symbols, &[(rust_entry, "T")])?;
    // An active ABI makes these APIs available; it does not require an app to
    // use them. Check only retained strong imports after the native link.
    let runtime_symbols = if abi == "active" {
        runtime_symbol_requirements(&symbols)
    } else {
        Vec::new()
    };
    fs::write(out.join("rust-symbols.txt"), &symbols).map_err(|e| e.to_string())?;
    // Qualification is an independent test program, not build configuration policy.
    run(tools
        .command("python3")
        .current_dir(root)
        .arg("tests/nuttx-std/check-abi.py")
        .arg("--self-test"))?;
    let mut check = tools.command("python3");
    check
        .current_dir(root)
        .arg("tests/nuttx-std/check-abi.py")
        .arg("--out")
        .arg(&out)
        .args(["--target", target])
        .env("RUSTC", &rustc)
        .env("NUTTX_STD_SYSROOT", &sysroot)
        .env("CARGO_TARGET_DIR", &target_dir);
    if tools.esp || tools.sim {
        check.arg("--target-spec").arg(&target_arg);
    }
    let make = || {
        let mut command = tools.command("make");
        command
            .arg("-C")
            .arg(&nuttx)
            .arg(format!("-j{jobs}"))
            .args(&make_args)
            .env_remove("NXRS_SIMPLE_BOOT_IROM_OFFSET");
        command
    };
    run(&mut make())?;
    let flash_irom_offset = if compact_simple_boot {
        simple_boot::compact(&nuttx, merged, |offset| {
            let mut command = make();
            if offset != 0 {
                command.arg(format!("NXRS_SIMPLE_BOOT_IROM_OFFSET={offset}"));
            }
            let log = command
                .output()
                .map_err(|error| format!("{command:?}: {error}"))?;
            let stderr = String::from_utf8_lossy(&log.stderr);
            if !log.status.success() {
                return Err(format!("{command:?}: {stderr}"));
            }
            print!("{}", String::from_utf8_lossy(&log.stdout));
            eprint!("{stderr}");
            Ok(())
        })?
    } else {
        0
    };
    let linked = finalized.verify(&nuttx)?;
    configuration.validate(p, &linked.config)?;
    let controller_inputs = if network_core {
        required(&linked.config, &[
            "CONFIG_ARCH_CHIP_NRF5340_CPUAPP=y".into(), "CONFIG_RAM_SIZE=491520".into(),
            "CONFIG_RPTUN=y".into(), "CONFIG_BLUETOOTH_RPMSG=y".into(),
        ])?;
        nrf5340_network_core(root, &out, &tools, jobs, reused)?
    } else {
        vec![]
    };
    check.arg("--require-finalized-context");
    run(&mut check)?;
    let mut check_math = tools.command("python3");
    check_math.current_dir(root).arg("tools/build/nuttx/check-math.py")
        .arg("--out").arg(&out).arg("--target").arg(target)
        .env("RUSTC", &rustc);
    if tools.esp || tools.sim {
        check_math.arg("--target-spec").arg(&target_arg);
    }
    run(&mut check_math)?;
    if tools.sim {
        let kernel = tools.symbols(&nuttx.join("arch/sim/src/nuttx.rel"))?;
        let math_report = crate::read_json(&out.join("math-report.json"))?;
        verify_sim_imports(&symbols, &kernel, &math_report)?;
    }
    if let Some(signing) = signing {
        signing.sign(
            p,
            &nuttx.join("nuttx.hex"),
            &nuttx.join("nuttx.signed.bin"),
            false,
        )?;
    }
    let symbols = tools.symbols(&nuttx.join("nuttx"))?;
    require_symbols(&symbols, &[("nx_start", "TtWw")])?;
    let user_symbols = if protected {
        if symbols
            .lines()
            .any(|line| line.split_whitespace().last() == Some(entry_symbol.as_str()))
        {
            return Err("protected application entry is present in the kernel ELF".into());
        }
        let user_symbols = output(
            tools
                .command(&format!("{}nm", tools.prefix))
                .arg("--defined-only")
                .arg(nuttx.join("nuttx_user.elf")),
        )?;
        Some(user_symbols)
    } else {
        None
    };
    let mut needed = vec![(entry_symbol.as_str(), "TtWw")];
    needed.extend(runtime_symbols);
    require_symbols(user_symbols.as_deref().unwrap_or(&symbols), &needed)?;
    if let Some(user_symbols) = user_symbols {
        fs::write(out.join("user-symbols.txt"), user_symbols).map_err(|e| e.to_string())?;
    }
    fs::write(out.join("symbols.txt"), symbols).map_err(|e| e.to_string())?;
    for (tool, args, file) in [
        ("size", vec!["-A"], "image-size.txt"),
        ("readelf", vec!["-h", "-l", "-A"], "image-layout.txt"),
    ] {
        let mut command = if tools.sim {
            let mut command = tools.command("xcrun");
            if tool == "size" {
                command.args(["size", "-m"]);
            } else {
                command.args(["llvm-objdump", "--macho", "--private-headers"]);
            }
            command
        } else {
            let mut command = tools.command(&format!("{}{tool}", tools.prefix));
            command.args(args);
            command
        };
        fs::write(
            out.join(file),
            output(command.arg(nuttx.join("nuttx")))?,
        )
        .map_err(|e| e.to_string())?;
    }
    let image = nuttx.join(if signed { "nuttx.signed.bin" } else { image });
    if image.metadata().map_err(|e| e.to_string())?.len() == 0 {
        return Err("empty firmware image".into());
    }
    let mut provenance = vec![
        format!("deployment={}-{}", app.bin, p.name()),
        format!(
            "nxrs={}",
            output(source::git(root).args(["rev-parse", "HEAD"]))?.trim()
        ),
        format!(
            "nxrs_dirty={}",
            if output(source::git(root).args(["status", "--porcelain", "--untracked-files=no"]))?
                .is_empty()
            {
                "no"
            } else {
                "yes"
            }
        ),
        format!("nuttx={}", source::revision(root, "nuttx")?),
        format!("apps={}", source::revision(root, "nuttx-apps")?),
        format!("app_package={}", app.package),
        format!("app_bin={}", app.bin),
        format!("platform={}", p.name()),
        format!(
            "platform_profile={}",
            p.sources
                .last()
                .ok_or("profile source missing")?
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .display()
        ),
        "provider_selection=provider-selection.json".into(),
        format!("app_command={}", app.command),
        format!("abi_profile={abi}"),
        format!(
            "nuttx_build_mode={}",
            deployment["nuttx-build-mode"].as_str().unwrap()
        ),
        format!("size_optimized={}", size as u8),
        format!("compact_inlining={}", compact_inlining as u8),
        format!("trace_only_backtrace={}", trace as u8),
        format!("panic_immediate_abort={}", immediate as u8),
        format!("target={target}"),
        format!("board={board}"),
        format!("mutex_policy={}", configuration.mutex_policy.name()),
    ];
    if compact_simple_boot {
        provenance.push(format!("simple_boot_irom_page_offset={flash_irom_offset:#x}"));
    }
    if let Some(reason) = &options.qualification_mutex_reason {
        provenance.push(format!("qualification_mutex_reason={reason}"));
    }
    provenance.extend(options.enable.iter().map(|s| format!("kconfig_enable={s}")));
    provenance.extend(
        options
            .disable
            .iter()
            .map(|s| format!("kconfig_disable={s}")),
    );
    provenance.extend(options.set.iter().map(|s| format!("kconfig_set={s}")));
    for source in &sources {
        provenance.push(format!(
            "target_c_source={}\n{}  {}",
            source.display(),
            hash(source)?,
            source.display()
        ));
    }
    provenance.push(
        output(
            tools
                .command(rustc.to_str().unwrap())
                .args(["--version", "--verbose"]),
        )?
        .trim()
        .into(),
    );
    provenance.push(
        output(
            tools.command(&tools.compiler()).arg("--version"),
        )?
        .lines()
        .next()
        .ok_or("missing C compiler version")?
        .into(),
    );
    if tools.esp
        && p.data
            .get("requires-qemu")
            .and_then(Value::as_bool)
            .unwrap_or(true)
    {
        provenance.push(
            output(tools.command("qemu-system-xtensa").arg("--version"))?
                .lines()
                .next()
                .ok_or("missing QEMU version")?
                .into(),
        );
    }
    fs::write(out.join("provenance.txt"), provenance.join("\n") + "\n")
        .map_err(|e| e.to_string())?;
    let mut inputs = vec![
        nuttx.join("nuttx"),
        image.clone(),
        elf.clone(),
        app.manifest.clone(),
        out.join("resolved.config"),
        out.join("kconfig-requests.json"),
        native_config,
        nuttx.join("include/nuttx/config.h"),
        out.join("provider-selection.json"),
        out.join("math-report.json"),
    ];
    if compact_simple_boot && merged && image.ends_with("nuttx.merged.bin") {
        inputs.push(nuttx.join("nuttx.bin"));
    }
    if protected {
        inputs.extend(protected_images(&out, &nuttx, &finalized.config)?);
    }
    inputs.extend(p.source_paths().cloned());
    inputs.extend(board_inputs);
    inputs.extend(iram_inputs);
    inputs.extend(radio_inputs);
    inputs.extend(controller_inputs);
    inputs.extend(sources);
    for file in fs::read_dir(&entry).map_err(|e| e.to_string())? {
        let path = file.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|s| s == "h") {
            inputs.push(path);
        }
    }
    if tools.esp || tools.sim {
        inputs.push(target_arg);
    }
    let mut hashes = String::new();
    for path in inputs {
        hashes.push_str(&format!("{}  {}\n", hash(&path)?, path.display()));
    }
    fs::write(out.join("binaries.sha256"), hashes).map_err(|e| e.to_string())?;
    save_link_evidence(&out, &elf)?;
    let retained = cache_paths(&out, &cache_directories)?;
    reuse::complete(
        &out,
        &cache_inputs,
        &retained.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    if protected {
        println!(
            "NuttX protected image pair: {}",
            out.join("protected-images.json").display()
        );
    } else {
        println!("NuttX image: {}", image.display());
    }
    Ok(())
}
/// Apply the registered HAL series after NuttX has prepared its native context.
/// Both product and legacy qualification builds must patch an owned checkout.
pub fn patch_esp_hal(root: &Path, nuttx: &Path, record: &Path) -> Result<()> {
    let hal = isolated_hal(nuttx, &nuttx.join("arch/xtensa/src/chip/esp-hal-3rdparty"))?;
    let revision = output(source::git(&hal).args(["rev-parse", "HEAD"]))?;
    source::apply_series(root, &hal, "esp-hal-3rdparty", revision.trim(), record, true)
}

pub fn isolated_hal(nuttx: &Path, hal: &Path) -> Result<PathBuf> {
    let root = nuttx.canonicalize().map_err(|e| e.to_string())?;
    let hal = hal.canonicalize().map_err(|e| e.to_string())?;
    if hal == root || !hal.starts_with(root) {
        return Err("Espressif source escapes the isolated NuttX build".into());
    }
    Ok(hal)
}
fn cache_paths(out: &Path, directories: &[&str]) -> Result<Vec<String>> {
    let mut paths: Vec<_> = directories.iter().map(|name| (*name).to_owned()).collect();
    for entry in fs::read_dir(out).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "build input name UTF-8")?;
        if name == "std-patch.json" || name.ends_with("-patches.json") || name.ends_with(".patch") {
            paths.push(name);
        }
    }
    paths.sort();
    Ok(paths)
}

fn prepare_native_resources(
    selection: &crate::cargo_graph::Selection,
    profile: &Profile,
    target: &str,
    context: &Path,
    out: &Path,
    compiler_path: &std::ffi::OsStr,
) -> Result<Vec<Value>> {
    use nxrs_build_support::prepared_resource;
    let mut prepared = Vec::new();
    let mut directories = std::collections::BTreeSet::new();
    for (package, directory, features) in selection.path_packages() {
        if !prepared_resource::selected(directory, profile, features)? {
            continue;
        }
        let (archive, sources) = prepared_resource::prepare(directory, target, context, out, compiler_path)?;
        directories.insert(directory.canonicalize().map_err(|error| error.to_string())?);
        prepared.push(json!({"package": package, "sha256": hash(&archive)?, "archive": archive, "sources": sources}));
    }
    if !directories.is_empty() {
        let path = out.join(prepared_resource::PACKAGE_LIST);
        let bytes = serde_json::to_vec(&directories).map_err(|error| error.to_string())?;
        if path.is_symlink() || fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            let temporary = crate::TempDir::new(out)?;
            let candidate = temporary.0.join(prepared_resource::PACKAGE_LIST);
            fs::write(&candidate, bytes).map_err(|error| error.to_string())?;
            fs::rename(candidate, path).map_err(|error| error.to_string())?;
        }
    }
    Ok(prepared)
}

/// Capture Make's selected ABI rather than maintain a second set of C flags.
fn native_context(
    tools: &Tools,
    nuttx: &Path,
    entry: &Path,
    out: &Path,
    target: &str,
    make_args: &[String],
) -> Result<(PathBuf, Finalized)> {
    capture_native_context(&tools.path, nuttx, entry, out, target, make_args)
}

pub(crate) fn qualification_native_context(out: &Path, entry: &Path, target: &str, make_args: &[String]) -> Result<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    capture_native_context(&path, &out.join("nuttx"), entry, out, target, make_args).map(|(file, _)| file)
}

fn capture_native_context(
    path: &std::ffi::OsStr, nuttx: &Path, entry: &Path, out: &Path,
    target: &str, make_args: &[String],
) -> Result<(PathBuf, Finalized)> {
    let temporary = crate::TempDir::new(out)?;
    let exporter = temporary.0.join("native-context.mk");
    fs::write(&exporter, include_str!("../nuttx/native-context.mk")).map_err(|error| error.to_string())?;
    output(Command::new("make")
        .env("PATH", path).env("LC_ALL", "C")
        .arg("--no-print-directory")
        .arg("-C")
        .arg(entry)
        .arg("-f").arg(entry.join("Makefile"))
        .arg("-f").arg(&exporter)
        .arg("nxrs-native-context")
        .args(make_args)
        .arg(format!("TOPDIR={}", nuttx.display()))
        .arg(format!("APPDIR={}", out.join("apps").display()))
        .arg(format!("NXRS_NATIVE_CONTEXT_DIR={}", temporary.0.display())))?;
    let words = |name: &str| crate::split_flags(&read(&temporary.0.join(format!("{name}.txt")))?);
    let mut cc = words("cc")?;
    let mut ar = words("ar")?;
    for command in [&mut cc, &mut ar] {
        let program = command
            .first_mut()
            .ok_or("empty native tool command from Make")?;
        *program = crate::find_program_on_path(program, path)?
            .to_str()
            .ok_or("native tool path UTF-8")?
            .to_owned();
    }
    let finalized = Finalized::capture(nuttx)?;
    let context = json!({"schema":1,"target":target,"directory":entry,
        "include":nuttx.join("include"),"config_sha256":finalized.config_header_sha256,
        "effective_config_sha256":finalized.effective_config_sha256,
        "headers_sha256":finalized.headers_sha256,
        "cc":cc,"ar":ar,"cflags":words("cflags")?});
    let path = out.join("native-context.json");
    reuse::write_if_changed(
        &path,
        serde_json::to_string_pretty(&context)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )?;
    Ok((path, finalized))
}

const LINK_EVIDENCE: &[&str] = &[
    "rust-link.json",
    "rust-partial.map",
    "rust-input-before.elf",
    "rust-input.elf",
    "rust-relocations.txt",
    "rust-symbols-before.txt",
    "discarded-undefined.txt",
    "rust-symbol-pruning.json",
];

fn save_link_evidence(out: &Path, elf: &Path) -> Result<()> {
    let cache = out.join(".nxrs-link-cache");
    crate::remove_dir(&cache)?;
    fs::create_dir(&cache).map_err(|e| e.to_string())?;
    for name in LINK_EVIDENCE {
        if out.join(name).is_file() {
            fs::copy(out.join(name), cache.join(name)).map_err(|e| e.to_string())?;
        }
    }
    write_json(&cache.join("artifact.json"), &json!({"sha256":hash(elf)?}))
}

fn restore_link_evidence(out: &Path, elf: &Path) -> Result<()> {
    // A fresh Cargo link writes its own receipt. A fresh Cargo artifact may
    // reuse the previous link only after the completed cache and ELF agree.
    let reused = !out.join("rust-link.json").is_file();
    if reused {
        let cache = out.join(".nxrs-link-cache");
        if crate::read_json(&cache.join("artifact.json"))?["sha256"] != hash(elf)? {
            return Err(
                "fresh Cargo artifact differs from completed linker evidence; rebuild with --clean"
                    .into(),
            );
        }
        for name in LINK_EVIDENCE {
            if cache.join(name).is_file() {
                fs::copy(cache.join(name), out.join(name)).map_err(|e| e.to_string())?;
            }
        }
        if !out.join("rust-link.json").is_file() {
            return Err("missing linker evidence".into());
        }
    }
    write_json(
        &out.join("link-reuse.json"),
        &json!({"reused":reused,"artifact_sha256":hash(elf)?}),
    )
}

fn clear_success_evidence(out: &Path) -> Result<()> {
    for entry in fs::read_dir(out).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_str().ok_or("build output name UTF-8")?;
        // These describe retained configuration/source preparation, not success
        // of this invocation. Generated target/context bytes are written only if changed.
        let input = [
            ".nxrs-build.json",
            "std-patch.json",
            "nuttx-patches.json",
            "nuttx-apps-patches.json",
            "mcuboot-patches.json",
            "esp-hal-patches.json",
            "board-source.json",
            "native-context.json",
            "resolved-profile.json",
            "xtensa-bare-target.json",
            "xtensa-esp32s3-nuttx.json",
        ]
        .contains(&name)
            || name.ends_with(".patch");
        if !input
            && entry.path().extension().is_some_and(|e| {
                ["json", "jsonl", "txt", "sha256", "config"]
                    .iter()
                    .any(|s| e == *s)
            })
        {
            crate::remove_file(&entry.path())?;
        }
    }
    for name in [
        "provider-selection.json",
        "cargo-messages.jsonl",
        "std-source.json",
        "resolved.config",
        "rust-elf-header.txt",
        "rust-macho-header.txt",
        "rust-symbols.txt",
        "symbols.txt",
        "image-size.txt",
        "image-layout.txt",
        "provenance.txt",
        "binaries.sha256",
        "abi-report.json",
        "abi-native.c",
        "abi-rust.rs",
        "abi-native.o",
        "abi-rust.o",
        "abi-native.bin",
        "abi-rust.bin",
        "link-reuse.json",
    ]
    .into_iter()
    .chain(LINK_EVIDENCE.iter().copied())
    {
        crate::remove_file(&out.join(name))?;
    }
    Ok(())
}

fn reset_output(out: &Path) -> Result<()> {
    for name in ["nuttx", "apps", "cargo", "toolchain", "configuration", "native-resources", ".nxrs-link-cache", "network-core"] {
        crate::remove_dir(&out.join(name))?;
    }
    for entry in fs::read_dir(out).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if (kind.is_file() || kind.is_symlink())
            && entry.file_name() != ".nxrs-build.json"
            && path.extension().is_some_and(|e| {
                ["json", "jsonl", "txt", "patch", "sha256", "config"]
                    .iter()
                    .any(|s| e == *s)
            })
        {
            crate::remove_file(&path)?;
        }
    }
    Ok(())
}
fn has_symbol(symbols: &str, name: &str, kinds: &str) -> bool {
    symbols.lines().any(|line| {
        let words: Vec<_> = line.split_whitespace().collect();
        words.len() >= 2
            && words[words.len() - 1] == name
            && words[words.len() - 2].len() == 1
            && kinds.contains(words[words.len() - 2])
    })
}

fn runtime_symbol_requirements(symbols: &str) -> Vec<(&'static str, &'static str)> {
    ["pthread_create", "pthread_join", "clock_gettime"]
        .into_iter()
        .filter(|name| has_symbol(symbols, name, "U"))
        // A weak undefined symbol (lowercase w) is not a resolved function.
        .map(|name| (name, "TtW"))
        .collect()
}

fn verify_sim_imports(application: &str, kernel: &str, math_report: &Value) -> Result<()> {
    // The completed artifact check establishes these exact libSystem imports.
    // Normalize one Mach-O prefix, as Tools::symbols does for the app and kernel.
    let math = math_report.pointer("/provider/symbols")
        .and_then(Value::as_object).ok_or("SIM math report has no verified provider symbols")?;
    let mut platform_math = Vec::new();
    for (symbol, provider) in math {
        if provider != "libSystem" {
            return Err(format!("SIM math report has an unverified provider for {symbol}"));
        }
        platform_math.push(symbol.strip_prefix('_').ok_or("invalid Mach-O math symbol")?);
    }
    // The SIM host half supplies the architecture's IRQ entry points. The
    // compiler and configured toolchain supply memory, math and unwind helpers.
    // LLVM can lower a repeated non-byte pattern to Darwin's memset_pattern16.
    const HOST_HELPERS: &[&str] = &[
        "up_irq_save", "up_irq_restore", "bzero", "memset_pattern16",
        "_Unwind_Backtrace", "_Unwind_GetIP",
    ];
    for line in application.lines() {
        let mut words = line.split_whitespace();
        if let (Some("U"), Some(name)) = (words.next(), words.next()) {
            if !HOST_HELPERS.contains(&name) && !platform_math.contains(&name)
                && !has_symbol(kernel, name, "TtWwDdBbSsRr") {
                return Err(format!("SIM app import {name} did not resolve inside NuttX"));
            }
        }
    }
    Ok(())
}

fn require_symbols(symbols: &str, required: &[(&str, &str)]) -> Result<()> {
    for (name, kinds) in required {
        if !has_symbol(symbols, name, kinds) {
            return Err(format!("target object missing required symbol {name}"));
        }
    }
    Ok(())
}
pub fn copy_hal_cache(cache: &Path, destination: &Path, revision: &str) -> Result<()> {
    let cache = cache.canonicalize().map_err(|e| e.to_string())?;
    if !cache.join(".git").is_dir()
        || output(source::git(&cache).args(["rev-parse", "--show-toplevel"]))?.trim()
            != cache.to_str().ok_or("cache UTF-8")?
        || output(source::git(&cache).args(["rev-parse", "HEAD"]))?.trim() != revision
    {
        return Err("Espressif cache must be its own checkout at selected revision".into());
    }
    run(source::git(&cache).args(["diff", "--quiet", "--ignore-submodules=all", "HEAD"]))?;
    fs::create_dir_all(destination.parent().ok_or("HAL destination parent")?)
        .map_err(|e| e.to_string())?;
    source::copy_tree(&cache, destination)?;
    let destination = destination.canonicalize().map_err(|e| e.to_string())?;
    if output(source::git(&destination).args(["rev-parse", "--show-toplevel"]))?.trim()
        != destination.to_str().ok_or("HAL path UTF-8")?
        || output(source::git(&destination).args(["rev-parse", "--absolute-git-dir"]))?.trim()
            != destination.join(".git").to_str().ok_or("HAL path UTF-8")?
    {
        return Err("copied HAL Git metadata escapes build checkout".into());
    }
    run(source::git(&destination).args(["clean", "-fdx"]))?;
    let modules = output(source::git(&destination).args(["submodule", "status", "--recursive"]))?;
    for line in modules.lines() {
        let path = line
            .split_whitespace()
            .nth(1)
            .ok_or("invalid submodule status")?;
        let module = destination.join(path);
        // A source cache may initialize only the SDK components this target
        // uses. An absent checkout has no Git metadata or build outputs to clean.
        if line.starts_with('-') {
            match module.symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(metadata)
                    if metadata.is_dir()
                        && fs::read_dir(&module)
                            .map_err(|e| e.to_string())?
                            .next()
                            .is_none() => {}
                _ => {
                    return Err("uninitialized Espressif HAL cache submodule contains files".into())
                }
            };
            continue;
        }
        if !line.starts_with(' ') {
            return Err("Espressif HAL cache submodule differs from its pinned revision".into());
        }
        let metadata = PathBuf::from(
            output(source::git(&module).args(["rev-parse", "--absolute-git-dir"]))?.trim(),
        );
        if !metadata
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(destination.join(".git"))
            || !module
                .canonicalize()
                .map_err(|e| e.to_string())?
                .starts_with(&destination)
            || output(source::git(&module).args(["rev-parse", "--show-toplevel"]))?.trim()
                != module.to_str().ok_or("HAL module path UTF-8")?
        {
            return Err("copied submodule Git metadata escapes build checkout".into());
        }
        run(source::git(&module).args(["clean", "-fdx"]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nuttx_config::{configure, line, validate_overrides};

    #[test]
    fn compact_inlining_defaults_to_size_optimized_esp32s3_builds() {
        let target = "xtensa-esp32s3-nuttx";
        let arm = "thumbv8m.main-nuttx-eabi";
        let defaults = Options::default();
        assert_eq!(
            size_policy(&Value::Null, target, &defaults).unwrap(),
            (true, true)
        );
        assert_eq!(
            size_policy(&Value::Null, arm, &defaults).unwrap(),
            (true, false)
        );
        let disabled = json!({"size-optimized": false});
        assert_eq!(
            size_policy(&disabled, target, &defaults).unwrap(),
            (false, false)
        );
        let compact = json!({"size-optimized": true, "compact-inlining": true});
        assert!(size_policy(&compact, arm, &defaults).is_err());
        assert!(size_policy(&json!({"size-optimized": false, "compact-inlining": true}), target, &defaults).is_err());
        assert!(size_policy(&json!({"compact-inlining": "true"}), target, &defaults).is_err());

        let cli_size = Options {
            size: true,
            ..Options::default()
        };
        assert_eq!(
            size_policy(&Value::Null, target, &cli_size).unwrap(),
            (true, true)
        );
        assert_eq!(size_policy(&disabled, target, &cli_size).unwrap(), (false, false));
        let cli = Options {
            size: true,
            compact_inlining: true,
            ..Options::default()
        };
        assert!(size_policy(&Value::Null, arm, &cli).is_err());
        let standard = json!({"size-optimized": true, "compact-inlining": false});
        assert_eq!(
            size_policy(&standard, target, &defaults).unwrap(),
            (true, false)
        );
        assert_eq!(size_policy(&standard, target, &cli).unwrap(), (true, false));
    }

    #[test]
    fn size_release_defaults_respect_explicit_cargo_settings() {
        assert_eq!(size_release_defaults(&Value::Null, &Value::Null, |_| false), vec![
            ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "z"),
            ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
        ]);
        assert_eq!(size_release_defaults(&json!({"opt-level": 3}), &Value::Null, |_| false), vec![
            ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
        ]);
        assert!(size_release_defaults(&Value::Null, &json!({"codegen-units": 8}), |name|
            name == "CARGO_PROFILE_RELEASE_OPT_LEVEL").is_empty());
    }

    #[test]
    fn panic_policy_defaults_to_lean_and_honors_diagnostic_overrides() {
        let defaults = Options::default();
        assert_eq!(panic_policy(&Value::Null, &defaults).unwrap(), (true, true));
        let trace = Options {
            trace: true,
            ..Options::default()
        };
        assert_eq!(panic_policy(&Value::Null, &trace).unwrap(), (true, false));
        let abort = Options {
            trace: true,
            immediate: true,
            ..Options::default()
        };
        assert_eq!(panic_policy(&Value::Null, &abort).unwrap(), (true, true));
        assert_eq!(
            panic_policy(&json!({"trace-only-backtrace": true}), &defaults).unwrap(),
            (true, false)
        );
        assert_eq!(
            panic_policy(&json!({"panic-immediate-abort": false}), &defaults).unwrap(),
            (true, false)
        );
        let diagnostics = Options {
            panic_diagnostics: true,
            ..Options::default()
        };
        assert_eq!(
            panic_policy(&json!({"panic-immediate-abort": true}), &diagnostics).unwrap(),
            (false, false)
        );
        assert!(panic_policy(
            &json!({"trace-only-backtrace": false, "panic-immediate-abort": true}),
            &defaults,
        )
        .is_err());
    }

    #[test]
    fn minimal_application_does_not_require_runtime_calls() {
        let symbols = "00000000 T main\n         U puts\n";
        assert!(runtime_symbol_requirements(symbols).is_empty());
        assert!(require_symbols(symbols, &[("main", "T")]).is_ok());
        assert!(require_symbols("         U puts\n", &[("main", "T")]).is_err());
    }

    #[test]
    fn sim_requires_application_posix_imports_inside_the_kernel() {
        let app = "         U memset_pattern16\n         U read\n         U pthread_create\n         U up_irq_save\n";
        let kernel = "00000000 t read\n00000001 t pthread_create\n         U up_irq_save\n";
        let math = json!({"provider":{"symbols":{}}});
        assert!(verify_sim_imports(app, kernel, &math).is_ok());
        assert!(verify_sim_imports(app, "         U read\n00000001 t pthread_create\n", &math)
            .unwrap_err().contains("import read"));
    }

    #[test]
    fn sim_admits_only_math_imports_verified_in_the_final_image() {
        let math = json!({"provider":{"symbols":{"_log":"libSystem","_hypotf":"libSystem"}}});
        assert!(verify_sim_imports("         U log\n         U hypotf\n", "", &math).is_ok());
        for name in ["cos", "read", "pthread_create"] {
            let error = verify_sim_imports(&format!("         U {name}\n"), "", &math).unwrap_err();
            assert!(error.contains(&format!("import {name}")));
        }
        assert!(verify_sim_imports("         U log\n", "", &json!({})).is_err());
        assert!(verify_sim_imports("         U log\n", "", &json!({"provider":{"symbols":{"_log":"replacement"}}})).is_err());
    }

    #[test]
    fn runtime_requirements_follow_each_retained_import() {
        for name in ["pthread_create", "pthread_join", "clock_gettime"] {
            let input = format!("00000000 T main\n         U {name}\n");
            let required = runtime_symbol_requirements(&input);
            assert_eq!(required, vec![(name, "TtW")]);
            for kind in ["T", "t", "W"] {
                assert!(require_symbols(&format!("00000000 {kind} {name}\n"), &required).is_ok());
            }
            for kind in ["U", "w", "v", "D", "B"] {
                assert!(require_symbols(&format!("00000000 {kind} {name}\n"), &required).is_err());
            }
            assert!(require_symbols("", &required).is_err());
        }
    }

    #[test]
    fn threaded_application_does_not_require_clock_calls() {
        let input = "00000000 T main\n         U pthread_create\n         U pthread_join\n";
        let required = runtime_symbol_requirements(input);
        assert_eq!(
            required,
            vec![("pthread_create", "TtW"), ("pthread_join", "TtW")]
        );
        let output = "00000000 T pthread_create\n00000010 T pthread_join\n";
        assert!(require_symbols(output, &required).is_ok());
        assert!(require_symbols("00000010 T pthread_join\n", &required).is_err());
        assert!(require_symbols("00000000 T pthread_create\n", &required).is_err());
    }

    #[test]
    fn runtime_import_selection_uses_exact_names_and_types() {
        let symbols = "         U pthread_create_extra\n\
                       00000000 T pthread_create\n\
                                w pthread_join\n\
                                v clock_gettime\n\
                                U clock_gettime64\n\
                               UU pthread_create\n";
        assert!(runtime_symbol_requirements(symbols).is_empty());
        assert_eq!(
            runtime_symbol_requirements("U clock_gettime\nU pthread_join\nU pthread_create\n"),
            vec![
                ("pthread_create", "TtW"),
                ("pthread_join", "TtW"),
                ("clock_gettime", "TtW")
            ]
        );
    }

    #[test]
    fn protected_image_pair_records_both_regions_and_rejects_overlap() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let out = &temp.0;
        let nuttx = out.join("nuttx");
        fs::create_dir(&nuttx).unwrap();
        let kernel = nuttx.join("nuttx.bin");
        let user = nuttx.join("nuttx_user.bin");
        fs::write(&kernel, b"kernel").unwrap();
        let config = "CONFIG_ESP32S3_FLASH_16M=y";
        assert!(protected_images(out, &nuttx, config).is_err());
        fs::write(user, b"userspace").unwrap();
        protected_images(out, &nuttx, config).unwrap();
        let receipt = crate::read_json(&out.join("protected-images.json")).unwrap();
        assert_eq!(receipt["regions"][0]["offset"], 0x10000);
        assert_eq!(receipt["regions"][1]["offset"], 0x90000);
        assert_eq!(receipt["regions"][1]["size"], 9);
        fs::File::create(kernel)
            .unwrap()
            .set_len(ESP32S3_KERNEL_SIZE + 1)
            .unwrap();
        assert!(protected_images(out, &nuttx, config).is_err());
    }
    #[test]
    fn product_iram_layout_is_staged_and_recorded_without_app_wiring() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let layouts = temp.0.join("platform/nuttx/esp32s3/linker");
        let native = temp.0.join("nuttx");
        let staged = native.join("boards/xtensa/esp32s3/common/scripts/product_iram.ld");
        fs::create_dir_all(&layouts).unwrap();
        fs::create_dir_all(staged.parent().unwrap()).unwrap();
        fs::write(&staged, "/* default */").unwrap();
        let source = layouts.join("sync.ld");
        fs::write(&source, "*(.text.sync .literal.sync)\n").unwrap();
        let mut profile = Profile::from_data(json!({"target":"xtensa-esp32s3-nuttx"}), vec![]);
        assert!(iram_layout_source(&temp.0, &profile).unwrap().is_none());
        profile.data["iram-layout"] = json!("platform/nuttx/esp32s3/linker/sync.ld");
        let selected = iram_layout_source(&temp.0, &profile).unwrap().unwrap();
        let inputs = stage_iram_layout(&selected, &native).unwrap();
        assert_eq!(inputs, [source.canonicalize().unwrap(), staged.clone()]);
        assert_eq!(read(&staged).unwrap(), read(&source).unwrap());
        profile.data["target"] = json!("thumbv7em-nuttx-eabihf");
        assert!(iram_layout_source(&temp.0, &profile).is_err());
        profile.data["target"] = json!("xtensa-esp32s3-nuttx");
        fs::write(temp.0.join("outside.ld"), "outside").unwrap();
        profile.data["iram-layout"] = json!("outside.ld");
        assert!(iram_layout_source(&temp.0, &profile).is_err());
        assert_eq!(read(&staged).unwrap(), read(&source).unwrap());
    }

    #[test]
    fn custom_boards_are_private_per_output_and_detect_source_changes() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let root = &temp.0;
        let platform = root.join("platform/example");
        let source = platform.join("board");
        for directory in ["include", "configs/nsh", "scripts"] {
            fs::create_dir_all(source.join(directory)).unwrap();
        }
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(
            platform.join("profile.toml"),
            "name='example'\nboard='example:nsh'\nboard-dir='board'\n",
        )
        .unwrap();
        for (name, contents) in [
            ("Kconfig", "# board\n"),
            ("include/board.h", "#define BOARD 1\n"),
            ("scripts/Make.defs", "# make\n"),
            ("configs/nsh/defconfig", "CONFIG_ARCH_BOARD_CUSTOM=y\n"),
        ] {
            fs::write(source.join(name), contents).unwrap();
        }
        let profile = Profile::resolve(root, "example").unwrap();
        assert_eq!(
            board_configuration(&profile).unwrap(),
            "../board/configs/nsh"
        );
        let outputs = root.join("outputs");
        fs::create_dir(&outputs).unwrap();
        let alias = root.join("path-alias");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outputs, &alias).unwrap();
        #[cfg(not(unix))]
        fs::create_dir(&alias).unwrap();
        for name in ["first", "second"] {
            // Exercise canonical containment even when the caller uses another
            // spelling, as with macOS /var or Windows canonical path prefixes.
            let out = alias.join("..").join("outputs").join(name);
            fs::create_dir(&out).unwrap();
            let files = stage_board(&profile, &out, false).unwrap();
            assert_eq!(files.len(), 5);
            assert!(files.iter().all(|path| path.starts_with(&out)));
            assert!(stage_board(&profile, &out, true).is_ok());
        }
        #[cfg(unix)]
        {
            let linked = outputs.join("linked");
            fs::create_dir(&linked).unwrap();
            std::os::unix::fs::symlink(outputs.join("second/board"), linked.join("board"))
                .unwrap();
            assert!(stage_board(&profile, &linked, true).is_err());

            let header = outputs.join("second/board/include/board.h");
            let same_bytes = outputs.join("second/board/include/same-bytes.h");
            fs::rename(&header, &same_bytes).unwrap();
            std::os::unix::fs::symlink(&same_bytes, &header).unwrap();
            assert!(stage_board(&profile, &outputs.join("second"), true).is_err());
            fs::remove_file(&header).unwrap();
            fs::rename(&same_bytes, &header).unwrap();
        }
        fs::write(
            outputs.join("first/board/include/board.h"),
            "changed private copy\n",
        )
        .unwrap();
        assert!(stage_board(&profile, &outputs.join("first"), true).is_err());
        assert_eq!(
            read(&source.join("include/board.h")).unwrap(),
            "#define BOARD 1\n"
        );
        assert_eq!(
            read(&outputs.join("second/board/include/board.h")).unwrap(),
            "#define BOARD 1\n"
        );
        fs::write(source.join("include/board.h"), "changed source\n").unwrap();
        assert!(stage_board(&profile, &outputs.join("second"), true).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn copied_hal_cache_cannot_clean_the_original_worktree() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let cache = temp.0.join("cache");
        fs::create_dir(&cache).unwrap();
        run(source::git(&cache).args(["init", "--quiet"])).unwrap();
        fs::write(cache.join("tracked"), "source").unwrap();
        run(source::git(&cache).args(["add", "tracked"])).unwrap();
        run(source::git(&cache).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ]))
        .unwrap();
        let revision = output(source::git(&cache).args(["rev-parse", "HEAD"])).unwrap();
        fs::write(cache.join("keep"), "untracked cache content").unwrap();
        let clean = temp.0.join("clean");
        copy_hal_cache(&cache, &clean, revision.trim()).unwrap();
        assert!(!clean.join("keep").exists());
        assert!(cache.join("keep").exists());
        run(source::git(&cache)
            .args(["config", "core.worktree"])
            .arg(&cache))
        .unwrap();
        let error = copy_hal_cache(&cache, &temp.0.join("escaped"), revision.trim()).unwrap_err();
        assert!(error.contains("escapes build checkout"));
        assert!(cache.join("keep").exists());
    }
    #[cfg(unix)]
    #[test]
    fn copied_hal_cache_accepts_uninitialized_optional_submodules() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let cache = temp.0.join("cache");
        fs::create_dir(&cache).unwrap();
        run(source::git(&cache).args(["init", "--quiet"])).unwrap();
        fs::write(
            cache.join(".gitmodules"),
            "[submodule \"optional\"]\n\tpath = optional\n\turl = ../optional\n",
        )
        .unwrap();
        run(source::git(&cache).args(["add", ".gitmodules"])).unwrap();
        run(source::git(&cache).args([
            "update-index",
            "--add",
            "--cacheinfo",
            "160000,1111111111111111111111111111111111111111,optional",
        ]))
        .unwrap();
        run(source::git(&cache).args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ]))
        .unwrap();
        fs::create_dir(cache.join("optional")).unwrap();
        fs::write(cache.join("cache_utils.o"), "single-core object").unwrap();
        let revision = output(source::git(&cache).args(["rev-parse", "HEAD"])).unwrap();
        let clean = temp.0.join("clean");
        copy_hal_cache(&cache, &clean, revision.trim()).unwrap();
        assert!(!clean.join("cache_utils.o").exists());
        assert!(cache.join("cache_utils.o").exists());
        fs::write(cache.join("optional/cache_utils.o"), "stale object").unwrap();
        let error = copy_hal_cache(&cache, &temp.0.join("stale"), revision.trim()).unwrap_err();
        assert!(error.contains("uninitialized Espressif HAL cache submodule"));
        assert!(cache.join("optional/cache_utils.o").exists());
    }
    #[test]
    fn literal_config_and_resolution() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let p = temp.0.join(".config");
        fs::write(
            &p,
            "CONFIG_INIT_ARGS=\"old\"\n# CONFIG_FOO is not set\nCONFIG_KEEP=y\n",
        )
        .unwrap();
        let values = BTreeMap::from([
            ("INIT_ARGS".into(), "\"\\\"-a\\\", \\\"b\\\"\"".into()),
            ("FOO".into(), "y".into()),
        ]);
        configure(&p, &values).unwrap();
        let config = read(&p).unwrap();
        assert!(config.contains(&format!("CONFIG_INIT_ARGS={}\n", values["INIT_ARGS"])));
        assert!(config.contains("CONFIG_KEEP=y"));
        required(&config, &["CONFIG_FOO=y".into(), "# CONFIG_UNSAFE is not set".into()]).unwrap();
        assert!(required(&config, &["# CONFIG_FOO is not set".into()]).is_err());
        assert!(required(&config, &["CONFIG_MISSING=y".into()]).is_err());
    }

    #[test]
    fn scalar_overrides_roundtrip_and_require_the_resolved_values() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let path = temp.0.join(".config");
        fs::write(&path, "CONFIG_PORT=22\nCONFIG_KEEP=y\nCONFIG_NET=y\n").unwrap();
        let options = Options {
            set: vec![
                "PORT=2222".into(),
                "OFFSET=0x20000".into(),
                r#"PATH="/etc/host keys/\"device\"""#.into(),
                "NET=n".into(),
            ],
            ..Options::default()
        };
        let values = options.kconfig().unwrap();
        configure(&path, &values).unwrap();
        let config = read(&path).unwrap();
        let requirements: Vec<_> = values.iter().map(|(key, value)| line(key, value)).collect();
        required(&config, &requirements).unwrap();
        required(&config, &["CONFIG_OFFSET=0x020000".into(), "CONFIG_PORT=02222".into()]).unwrap();
        assert!(config.contains("CONFIG_KEEP=y\n"));
        assert!(config.contains("# CONFIG_NET is not set\n"));
        assert!(!config.contains("CONFIG_PORT=22\n"));
        for changed in [
            config.replace("CONFIG_PORT=2222\n", "CONFIG_PORT=22\n"),
            config.replace("CONFIG_OFFSET=0x20000\n", ""),
        ] {
            assert!(required(&changed, &requirements).is_err());
        }
    }

    #[test]
    fn scalar_overrides_cannot_replace_bsp_or_generated_init_settings() {
        let app = App {
            manifest: PathBuf::new(),
            package: "test".into(),
            bin: "test".into(),
            command: "test".into(),
            priority: 100,
            stack: 8192,
        };
        let profile = Profile::from_data(
            json!({
                "init": {},
                "target": "xtensa-esp32s3-nuttx",
                "math": {"library":"toolchain", "f32":"hardware", "f64":"software", "software-reason":"Explicit test arithmetic selection."},
                "resolved-nuttx-resources": {"kconfig": {"ESP32S3_I2C0_SDAPIN": "8"}}
            }),
            vec![],
        );
        for (assignment, diagnostic) in [
            ("ESP32S3_I2C0_SDAPIN=9", "BSP resource requirement"),
            ("INIT_STACKSIZE=4096", "application init requirement"),
            (
                "INIT_ENTRYPOINT=\"other_main\"",
                "application init requirement",
            ),
        ] {
            let options = Options {
                set: vec![assignment.into()],
                ..Options::default()
            };
            let error = validate_overrides(&profile, &app, &options).unwrap_err();
            assert!(error.contains(diagnostic), "{assignment}: {error}");
        }
        let matching = Options {
            set: vec!["ESP32S3_I2C0_SDAPIN=8".into(), "INIT_STACKSIZE=8192".into()],
            ..Options::default()
        };
        validate_overrides(&profile, &app, &matching).unwrap();
    }

    #[test]
    fn helper_headers_cannot_conflict() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let app = temp.0.join("app");
        fs::create_dir(&app).unwrap();
        let mut sources = vec![];
        for (name, header) in [("a", "one"), ("b", "two")] {
            let dir = temp.0.join(name);
            fs::create_dir(&dir).unwrap();
            let source = dir.join("helper.c");
            fs::write(&source, "").unwrap();
            fs::write(dir.join("abi.h"), header).unwrap();
            sources.push(source);
        }
        assert!(stage_helpers(&sources, &app)
            .unwrap_err()
            .contains("Conflicting target helper header"));
    }
}

#[cfg(test)]
mod rebuild_tests {
    use super::*;

    #[test]
    fn radio_release_and_native_overrides_discard_warm_configuration() {
        let first = native_environment_identity("cyw43439-bluetooth", |_| None);
        let explicit_default = native_environment_identity("cyw43439-bluetooth", |name| {
            (name == "NXRS_PICO_RADIO_RELEASE").then(|| "pico-sdk-2.3.1".into())
        });
        assert_eq!(first, explicit_default);
        for (name, value) in [
            ("NXRS_PICO_RADIO_RELEASE", "pico-sdk-2.1.1"),
            ("NXRS_TARGET_C_FLAGS", "-DHELPER_ABI=2"),
            ("EXTRAFLAGS", "-DNATIVE_ABI=2"),
            ("MAKEFLAGS", "CC=other-cc"),
            ("MFLAGS", "-e"),
            ("GNUMAKEFLAGS", "CFLAGS=-O0"),
            ("MAKEOVERRIDES", "EXTRAFLAGS=-DNATIVE_ABI=2"),
            ("CC", "other-cc"),
            ("CFLAGS", "-DNATIVE_ABI=2"),
            ("C_INCLUDE_PATH", "/other/headers"),
        ] {
            let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
            fs::create_dir(temp.0.join("nuttx")).unwrap();
            fs::create_dir(temp.0.join("apps")).unwrap();
            fs::write(temp.0.join("nuttx/.config"), "previous radio asset path").unwrap();
            fs::write(temp.0.join("apps/helper.o"), "previous compile flags").unwrap();
            reuse::complete(&temp.0, &first, &["nuttx", "apps"]).unwrap();
            assert!(reuse::begin(&temp.0, &explicit_default, &["nuttx", "apps"], false).unwrap());
            reuse::complete(&temp.0, &first, &["nuttx", "apps"]).unwrap();

            let changed = native_environment_identity("cyw43439-bluetooth", |key| {
                (key == name).then(|| value.into())
            });
            assert!(
                !reuse::begin(&temp.0, &changed, &["nuttx", "apps"], false).unwrap(),
                "changed {name} retained native configuration"
            );
            assert!(!temp.0.join("nuttx/.config").exists());
            assert!(!temp.0.join("apps/helper.o").exists());
        }
    }

    #[test]
    fn native_identity_excludes_unrelated_environment_and_plaintext_overrides() {
        let first = native_environment_identity("", |_| None);
        assert_eq!(
            first,
            native_environment_identity("", |name| {
                matches!(name, "NXRS_PICO_RADIO_RELEASE" | "UNRELATED_TOKEN")
                    .then(|| "unused value".into())
            })
        );
        let identity = native_environment_identity("", |name| {
            (name == "MAKEFLAGS").then(|| "CFLAGS=-DPRIVATE_VALUE=example_secret".into())
        });
        assert_ne!(identity, first);
        assert!(!identity.to_string().contains("example_secret"));
    }

    #[test]
    fn helper_header_edits_and_deletions_reset_staged_inputs() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let source = temp.0.join("source");
        let out = temp.0.join("out");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&out).unwrap();
        let helper = source.join("helper.c");
        let header = source.join("abi.h");
        fs::write(&helper, "#include \"abi.h\"\n").unwrap();
        fs::write(&header, "#define ABI 1\n").unwrap();
        let entry = out.join("apps");
        fs::create_dir(&entry).unwrap();
        stage_helpers(std::slice::from_ref(&helper), &entry).unwrap();
        let first = helper_identity(&helper).unwrap();
        reuse::complete(&out, &first, &["apps"]).unwrap();
        assert!(reuse::begin(&out, &first, &["apps"], false).unwrap());
        reuse::complete(&out, &first, &["apps"]).unwrap();

        // A warm build must replace the staged header, not report a conflict.
        fs::write(&header, "#define ABI 2\n").unwrap();
        let edited = helper_identity(&helper).unwrap();
        assert!(!reuse::begin(&out, &edited, &["apps"], false).unwrap());
        fs::create_dir(&entry).unwrap();
        stage_helpers(std::slice::from_ref(&helper), &entry).unwrap();
        assert_eq!(
            fs::read(entry.join("abi.h")).unwrap(),
            fs::read(&header).unwrap()
        );
        reuse::complete(&out, &edited, &["apps"]).unwrap();

        // Removing a header must remove its old staged copy as on a clean build.
        fs::remove_file(&header).unwrap();
        let removed = helper_identity(&helper).unwrap();
        assert!(!reuse::begin(&out, &removed, &["apps"], false).unwrap());
        fs::create_dir(&entry).unwrap();
        stage_helpers(std::slice::from_ref(&helper), &entry).unwrap();
        assert!(!entry.join("abi.h").exists());
    }

    #[test]
    fn failed_rebuild_cannot_reuse_success_evidence() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        for name in [
            ".nxrs-build.json",
            "binaries.sha256",
            "provenance.txt",
            "std-source.json",
            "provider-selection.json",
            "resolved.config",
            "network-core.json",
            "operator-key.pem",
        ] {
            fs::write(temp.0.join(name), "old").unwrap();
        }
        fs::create_dir(temp.0.join("nuttx")).unwrap();
        fs::create_dir(temp.0.join("network-core")).unwrap();
        reset_output(&temp.0).unwrap();
        for name in [
            "binaries.sha256",
            "provenance.txt",
            "std-source.json",
            "provider-selection.json",
            "resolved.config",
            "nuttx",
            "network-core",
            "network-core.json",
        ] {
            assert!(!temp.0.join(name).exists());
        }
        assert!(temp.0.join(".nxrs-build.json").is_file());
        assert!(temp.0.join("operator-key.pem").is_file());
    }

    #[test]
    fn incremental_builds_preserve_objects_but_recheck_link_evidence() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let out = &temp.0;
        fs::create_dir(out.join("nuttx")).unwrap();
        fs::write(out.join("nuttx/retained.o"), "native object").unwrap();
        fs::create_dir_all(out.join("network-core/nuttx")).unwrap();
        fs::write(out.join("network-core/nuttx/retained.o"), "controller object").unwrap();
        fs::write(out.join("network-core.json"), "old controller receipt").unwrap();
        fs::write(out.join("std-patch.json"), "SDK input receipt").unwrap();
        fs::write(out.join("abi-report.json"), "old success").unwrap();
        fs::write(out.join("binaries.sha256"), "old image digest").unwrap();
        let elf = out.join("application");
        fs::write(&elf, "same Rust artifact").unwrap();
        fs::write(out.join("rust-link.json"), "link invocation").unwrap();
        save_link_evidence(out, &elf).unwrap();
        clear_success_evidence(out).unwrap();
        assert!(out.join("nuttx/retained.o").is_file());
        assert!(out.join("network-core/nuttx/retained.o").is_file());
        assert!(!out.join("network-core.json").exists());
        assert!(out.join("std-patch.json").is_file());
        assert!(!out.join("abi-report.json").exists());
        assert!(!out.join("binaries.sha256").exists());
        assert!(!out.join("rust-link.json").exists());
        restore_link_evidence(out, &elf).unwrap();
        assert_eq!(
            crate::read_json(&out.join("link-reuse.json")).unwrap()["reused"],
            true
        );
        clear_success_evidence(out).unwrap();
        fs::write(&elf, "different artifact").unwrap();
        assert!(restore_link_evidence(out, &elf)
            .unwrap_err()
            .contains("differs"));
        assert!(!out.join("rust-link.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn native_context_uses_the_application_make_compiler_and_flags() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let out = &temp.0;
        let nuttx = out.join("nuttx");
        let apps = out.join("apps");
        let entry = apps.join("examples/nxrs_std_app");
        fs::create_dir_all(nuttx.join("include/nuttx")).unwrap();
        fs::create_dir_all(&entry).unwrap();
        fs::write(nuttx.join(".config"), "CONFIG_DEVICE=y\n").unwrap();
        fs::write(nuttx.join("include/nuttx/config.h"), "#define DEVICE 1\n").unwrap();
        fs::write(
            apps.join("Make.defs"),
            "CC = cc\nAR = ar rcs\nCFLAGS = -O2 -DDEVICE_ABI=7 -DQUOTED=\"two words\" -DSINGLE=\"it's literal\" -DDOLLAR='$$literal' -DBACKTICK='`literal`' -DSUBSTITUTION='$$(touch exported-command-ran)'\nINCDIR_PREFIX = -I\n",
        )
        .unwrap();
        fs::write(apps.join("Application.mk"), "").unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("nuttx/std-app/Makefile"),
            entry.join("Makefile"),
        )
        .unwrap();
        let tools = Tools {
            sdk: "fixture",
            cargo: PathBuf::new(),
            rustc: PathBuf::new(),
            prefix: String::new(),
            esp: false,
            sim: false,
            path: env::var_os("PATH").unwrap(),
        };
        let (path, finalized) = native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        let legacy = crate::inspect::query(json!({"action":"native-context", "root":out,
            "data":{}, "out":out, "app":entry, "target":"fixture-nuttx", "make_args":[]})).unwrap();
        assert_eq!(legacy, json!(path));
        assert_eq!(finalized.config, "CONFIG_DEVICE=y\n");
        let data = crate::read_json(&path).unwrap();
        assert_eq!(data["target"], "fixture-nuttx");
        assert_eq!(
            data["config_sha256"],
            hash(&nuttx.join("include/nuttx/config.h")).unwrap()
        );
        let flags = data["cflags"].as_array().unwrap();
        assert!(flags.contains(&json!("-DDEVICE_ABI=7")));
        assert!(flags.contains(&json!("-DQUOTED=two words")));
        assert!(flags.contains(&json!("-DSINGLE=it's literal")));
        assert!(flags.contains(&json!("-DDOLLAR=$literal")));
        assert!(flags.contains(&json!("-DBACKTICK=`literal`")));
        assert!(flags.contains(&json!("-DSUBSTITUTION=$(touch exported-command-ran)")));
        assert!(!entry.join("exported-command-ran").exists());
        assert!(flags.contains(&json!(format!("-I{}", nuttx.display()))));
        assert!(Path::new(data["cc"][0].as_str().unwrap()).is_absolute());
        assert!(Path::new(data["ar"][0].as_str().unwrap()).is_absolute());
        assert_eq!(data["ar"][1], "rcs");
        let before = path.metadata().unwrap().modified().unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        assert_eq!(path.metadata().unwrap().modified().unwrap(), before);

        // Make's temporary config file must not defeat otherwise fresh Cargo artifacts.
        let temporary_header = nuttx.join("include/nuttx/config.h.tmp");
        fs::write(&temporary_header, "temporary").unwrap();
        fs::remove_file(&temporary_header).unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        assert_eq!(path.metadata().unwrap().modified().unwrap(), before);

        // New configured headers have no existing Cargo watch. Their inventory
        // changes the context, and removal restores the original content identity.
        let added = nuttx.join("include/nuttx/added.hpp");
        fs::write(&added, "#define ADDED 1\n").unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        assert_ne!(
            crate::read_json(&path).unwrap()["headers_sha256"],
            data["headers_sha256"]
        );
        fs::remove_file(&added).unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        assert_eq!(
            crate::read_json(&path).unwrap()["headers_sha256"],
            data["headers_sha256"]
        );

        // Architecture include directories are symlinks. Retargeting one must
        // invalidate even when the two selected headers have identical bytes.
        for name in ["arch-one", "arch-two"] {
            fs::create_dir(nuttx.join(name)).unwrap();
            fs::write(nuttx.join(name).join("abi.h"), "#define ABI 1\n").unwrap();
        }
        let link = nuttx.join("include/arch");
        std::os::unix::fs::symlink(nuttx.join("arch-one"), &link).unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        let first_arch = crate::read_json(&path).unwrap()["headers_sha256"].clone();
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(nuttx.join("arch-two"), &link).unwrap();
        native_context(&tools, &nuttx, &entry, out, "fixture-nuttx", &[]).unwrap();
        assert_ne!(
            crate::read_json(&path).unwrap()["headers_sha256"],
            first_arch
        );
    }
}

#[cfg(test)]
mod tool_bundle_tests {
    use super::*;
    #[test]
    fn compiler_discovery_keeps_target_binutils_out_of_host_path() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let bin = temp.0.join("gcc/release/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("xtensa-esp-elf-gcc"), "fixture").unwrap();
        let internal = temp.0.join("gcc/release/xtensa-esp-elf/bin");
        fs::create_dir_all(&internal).unwrap();
        fs::write(internal.join("as"), "target-only assembler").unwrap();
        let mut paths = vec![];
        bin_directories(&temp.0.join("gcc"), 6, "xtensa-esp-elf-gcc", &mut paths).unwrap();
        assert_eq!(paths.as_slice(), std::slice::from_ref(&bin));
        let path = env::join_paths(paths).unwrap();
        assert_eq!(
            crate::find_program_on_path("xtensa-esp-elf-gcc", &path).unwrap(),
            bin.join("xtensa-esp-elf-gcc")
        );
    }
}

#[cfg(all(test, unix))]
mod evidence_symlink_tests {
    use super::*;
    #[test]
    fn rebuild_unlinks_evidence_symlinks_before_writing() {
        let temp = crate::TempDir::new(&env::temp_dir()).unwrap();
        let out = temp.0.join("out");
        fs::create_dir(&out).unwrap();
        let outside = temp.0.join("outside");
        fs::write(&outside, "preserved").unwrap();
        std::os::unix::fs::symlink(&outside, out.join("provenance.txt")).unwrap();
        reset_output(&out).unwrap();
        fs::write(out.join("provenance.txt"), "new evidence").unwrap();
        assert_eq!(read(&outside).unwrap(), "preserved");
    }
}
