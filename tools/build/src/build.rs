//! Application descriptors are platform-free; this host controller supplies build wiring.
use crate::{
    deployment,
    profile::{manifest, platform_default, Profile},
    run, write_json, Result,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
#[derive(Debug, Clone)]
pub struct App {
    pub manifest: PathBuf,
    pub package: String,
    pub bin: String,
    pub command: String,
    pub priority: u32,
    pub stack: u32,
}
impl App {
    pub fn load(path: &Path, bin: Option<&str>) -> Result<Self> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let data = manifest(&path)?;
        let package = data["package"]["name"]
            .as_str()
            .ok_or("missing package name")?
            .to_owned();
        deployment::validate_metadata(&data)?;
        let meta = data
            .pointer("/package/metadata/nxrs/firmware")
            .unwrap_or(&Value::Null);
        if !meta.is_null()
            && !meta.as_object().is_some_and(|fields| {
                fields
                    .keys()
                    .all(|key| ["bin", "command", "priority", "stack-size"].contains(&key.as_str()))
            })
        {
            return Err(
                "firmware metadata must contain only bin, command, priority and stack-size".into(),
            );
        }
        let text = |key: &str| -> Result<Option<&str>> {
            meta.get(key)
                .map(|value| {
                    value
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| format!("firmware {key} must be a nonempty string"))
                })
                .transpose()
        };
        let declared_bin = text("bin")?;
        let declared_command = text("command")?;
        let bin = bin
            .or(declared_bin)
            .or_else(|| {
                data["bin"]
                    .as_array()
                    .filter(|b| b.len() == 1)
                    .and_then(|b| b[0]["name"].as_str())
            })
            .unwrap_or(&package)
            .to_owned();
        let command = declared_command
            .map(str::to_owned)
            .unwrap_or_else(|| bin.replace('-', "_"));
        let number = |key: &str, default| match meta.get(key) {
            None => Ok(default),
            Some(v) => v
                .as_u64()
                .filter(|n| *n > 0 && *n <= u32::MAX as u64)
                .map(|n| n as u32)
                .ok_or_else(|| format!("invalid firmware {key}")),
        };
        if !name(&package) || !name(&bin) || !name(&command) {
            return Err("invalid application build identity".into());
        }
        Ok(Self {
            manifest: path,
            package,
            bin,
            command,
            priority: number("priority", 100)?,
            stack: number("stack-size", 32768)?,
        })
    }
}
pub fn name(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;

    #[test]
    fn external_entry_metadata_rejects_mistyped_fields_instead_of_defaulting() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let manifest = temporary.0.join("Cargo.toml");
        let prefix = "[package]\nname=\"external-entry\"\nversion=\"0.0.0\"\n[package.metadata.nxrs.firmware]\n";
        for fields in [
            "bin=17",
            "command=false",
            "priority=\"100\"",
            "stack_size=4096",
            "stack-size=0",
        ] {
            fs::write(&manifest, format!("{prefix}{fields}\n")).unwrap();
            assert!(App::load(&manifest, None).is_err(), "{fields}");
        }
        fs::write(&manifest,format!("{prefix}bin=\"product\"\ncommand=\"start_product\"\npriority=80\nstack-size=16384\n")).unwrap();
        let app = App::load(&manifest, None).unwrap();
        assert_eq!(
            (
                app.bin.as_str(),
                app.command.as_str(),
                app.priority,
                app.stack
            ),
            ("product", "start_product", 80, 16384)
        );
    }

    #[test]
    fn diagnostic_metadata_admits_only_probe_declarations() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let manifest = temporary.0.join("Cargo.toml");
        let prefix = "[package]\nname=\"external-entry\"\nversion=\"0.0.0\"\n[features]\nprobe=[]\n[package.metadata.nxrs]\n";
        for (fields, admitted) in [
            ("diagnostic-features=[\"probe\"]", true),
            ("diagnostic-features=[]", true),
            ("diagnostic-features=\"probe\"", false),
            ("diagnostic-features=[true]", false),
            ("diagnostic-features=[\"trace\"]", false),
            ("diagnostic-features=[\"probe\",\"trace\"]", false),
            ("diagnostic_features=[\"probe\"]", false),
        ] {
            fs::write(&manifest, format!("{prefix}{fields}\n")).unwrap();
            assert_eq!(App::load(&manifest, None).is_ok(), admitted, "{fields}");
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub clean: bool,
    pub features: Vec<String>,
    pub no_default_features: bool,
    pub helpers: Vec<PathBuf>,
    pub enable: Vec<String>,
    pub disable: Vec<String>,
    pub set: Vec<String>,
    pub qualification_mutex_policy: Option<crate::mutex_policy::QualificationMutexPolicy>,
    pub qualification_mutex_reason: Option<String>,
    pub abi: Option<String>,
    pub size: bool,
    pub compact_inlining: bool,
    pub trace: bool,
    pub immediate: bool,
    pub panic_diagnostics: bool,
}
impl Options {
    /// Resolve product requests before forwarding ordinary Cargo options.
    pub fn for_profile(&self, profile: &Profile) -> Result<Self> {
        let mut options = self.clone();
        if let Some(features) = profile.data["cargo"]["features"].as_object() {
            for (feature, enabled) in features {
                if enabled == true && !options.features.contains(feature) {
                    options.features.push(feature.clone());
                }
            }
        }
        options.no_default_features |= profile.data["cargo"]["default-features"] == false;
        options.validate()?;
        Ok(options)
    }

    pub fn cargo_report(&self, profile: &Profile) -> Result<Value> {
        let effective = self.for_profile(profile)?;
        Ok(json!({"features": effective.features, "default-features": !effective.no_default_features,
            "command-line-features": self.features, "command-line-no-default-features": self.no_default_features}))
    }

    /// Literal native Kconfig requests, shared by planning and the target build.
    pub fn kconfig(&self) -> Result<BTreeMap<String, String>> {
        let mut requested = BTreeMap::new();
        let mut insert = |symbol: &str, value: &str| -> Result<()> {
            if !symbol
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                || !symbol
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || symbol.starts_with("CONFIG_")
            {
                return Err(format!("Invalid Kconfig symbol: {symbol}"));
            }
            if requested
                .insert(symbol.to_owned(), value.to_owned())
                .is_some_and(|previous| previous != value)
            {
                return Err(format!("Conflicting Kconfig request: {symbol}"));
            }
            Ok(())
        };
        for symbol in &self.enable {
            insert(symbol, "y")?;
        }
        for symbol in &self.disable {
            insert(symbol, "n")?;
        }
        for assignment in &self.set {
            let (symbol, value) = assignment
                .split_once('=')
                .ok_or("Kconfig assignment must be NAME=VALUE")?;
            if !kconfig_value(value) {
                return Err(format!(
                    "Invalid Kconfig value for {symbol}: use y, m, n, an integer, hex, or a quoted string"
                ));
            }
            insert(symbol, value)?;
        }
        Ok(requested)
    }

    pub fn validate(&self) -> Result<()> {
        self.kconfig()?;
        crate::mutex_policy::validate_control(self)?;
        for feature in &self.features {
            crate::profile::validate_cargo_feature(feature)?;
        }
        if self
            .abi
            .as_deref()
            .is_some_and(|s| !["active", "minimal"].contains(&s))
        {
            return Err("invalid ABI profile".into());
        }
        if self.panic_diagnostics && (self.trace || self.immediate) {
            return Err("--panic-diagnostics conflicts with the lean panic switches".into());
        }
        if self.immediate && !self.trace {
            return Err("immediate abort requires trace-only backtrace".into());
        }
        Ok(())
    }
    pub fn validate_for_backend(&self, os: &str) -> Result<()> {
        self.validate()?;
        if os != "nuttx"
            && (!self.helpers.is_empty()
                || !self.enable.is_empty()
                || !self.disable.is_empty()
                || !self.set.is_empty()
                || self.qualification_mutex_policy.is_some()
                || self.qualification_mutex_reason.is_some()
                || self.abi.is_some()
                || self.size
                || self.compact_inlining
                || self.trace
                || self.immediate
                || self.panic_diagnostics)
        {
            return Err("NuttX qualification switches require a NuttX profile".into());
        }
        Ok(())
    }

    /// Forward dependency selection to Cargo with optional profile-required features.
    pub fn configure_cargo(&self, command: &mut Command, required: &[String]) {
        let mut features = self.features.clone();
        features.extend_from_slice(required);
        if !features.is_empty() {
            command.args(["--features", &features.join(",")]);
        }
        if self.no_default_features {
            command.arg("--no-default-features");
        }
    }
}

pub(crate) fn kconfig_value(value: &str) -> bool {
    if matches!(value, "y" | "m" | "n") {
        return true;
    }
    let digits = value.strip_prefix('-').unwrap_or(value);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let Some(quoted) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        if c.is_control() || c == '"' {
            return false;
        }
        if c == '\\' && !matches!(chars.next(), Some('"' | '\\')) {
            return false;
        }
    }
    true
}

pub fn selection(
    root: &Path,
    platform: &str,
    name: Option<&str>,
    overlays: &[PathBuf],
) -> Result<Profile> {
    selection_for_manifest(root, platform, name, overlays, None)
}

pub fn selection_for_manifest(
    root: &Path,
    platform: &str,
    name: Option<&str>,
    overlays: &[PathBuf],
    manifest: Option<&Path>,
) -> Result<Profile> {
    let default = platform_default(root, platform)?;
    let name = name.unwrap_or(&default);
    let selected = Profile::resolve_for_manifest(root, name, overlays, manifest)?;
    if name != default {
        fn bsp(profile: &Profile) -> Option<&str> {
            profile.data["board"].as_str()?.split(':').next()
        }
        let base = Profile::resolve(root, &default)?;
        let compatible = if let Some(board) = bsp(&base) {
            bsp(&selected) == Some(board) && selected.data["target"] == base.data["target"]
        } else {
            let os = base.data["target-os"]
                .as_array()
                .and_then(|list| match list.as_slice() {
                    [os] => os.as_str(),
                    _ => None,
                })
                .ok_or("platform default must identify one target OS")?;
            bsp(&selected).is_none() && selected.validate_target(os).is_ok()
        };
        if !compatible {
            return Err("profile belongs to another platform family".into());
        }
    }
    Ok(selected)
}
pub fn prepare_output(root: &Path, out: &Path) -> Result<PathBuf> {
    output_directory(root, out, true)
}

pub(crate) fn check_output(root: &Path, out: &Path) -> Result<()> {
    output_directory(root, out, false).map(|_| ())
}

fn output_directory(root: &Path, out: &Path, prepare: bool) -> Result<PathBuf> {
    let absolute = if out.is_absolute() {
        out.to_path_buf()
    } else {
        root.join(out)
    };
    if absolute
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("output must not contain parent traversal".into());
    }
    let mut ancestor = absolute.as_path();
    while !ancestor.exists() {
        ancestor = ancestor.parent().ok_or("output parent missing")?;
    }
    if !ancestor.is_dir() {
        return Err(format!("build output parent {} is not a directory", ancestor.display()));
    }
    let canonical = ancestor.canonicalize().map_err(|e| e.to_string())?;
    let resolved = canonical.join(absolute.strip_prefix(ancestor).map_err(|e| e.to_string())?);
    let repo = root.canonicalize().map_err(|e| e.to_string())?;
    if repo.starts_with(&resolved)
        || resolved.starts_with(repo.join("external"))
        || resolved.starts_with(repo.join("platform"))
        || resolved.starts_with(repo.join("hal"))
        || resolved.starts_with(repo.join("shared/acquisition"))
        || resolved.starts_with(repo.join("app"))
        || resolved.starts_with(repo.join(".git"))
    {
        return Err("output overlaps source or repository metadata".into());
    }
    let marker = resolved.join(".nxrs-build.json");
    if resolved.exists() && !marker.is_file() {
        // Qualification drivers may open their log before starting the builder.
        let logs_only = fs::read_dir(&resolved)
            .map_err(|e| e.to_string())?
            .try_fold(true, |clean, entry| -> Result<bool> {
                let entry = entry.map_err(|e| e.to_string())?;
                Ok(clean
                    && entry.file_type().map_err(|e| e.to_string())?.is_file()
                    && entry.path().extension().is_some_and(|s| s == "log"))
            })?;
        if !logs_only {
            return Err(
                "existing output is not an owned build directory; choose a fresh --out".into(),
            );
        }
    }
    if marker.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
        return Err("build ownership marker must not be a symlink".into());
    }
    if prepare {
        fs::create_dir_all(&resolved).map_err(|e| e.to_string())?;
    }
    if marker.exists() {
        if crate::read_json(&marker)? != json!({"workspace":repo}) {
            return Err("output belongs to another workspace".into());
        }
    } else if prepare {
        write_json(&marker, &json!({"workspace":repo}))?;
    }
    Ok(resolved)
}
pub(crate) fn configure_profile(
    command: &mut Command,
    out: &Path,
    root: &Path,
    profile: &Profile,
    target: &str,
    os: &str,
) -> Result<()> {
    let receipt = out.join("resolved-profile.json");
    nxrs_build_support::resolved::write(&receipt, root, profile, target, os)?;
    command
        .env("NXRS_RESOLVED_PROFILE", receipt)
        .env("NXRS_PLATFORM", profile.name())
        .env("NXRS_SDK_ROOT", root);
    Ok(())
}

pub(crate) fn configure_preparation(
    command: &mut Command,
    out: &Path,
    profile: &Profile,
    selection: &crate::cargo_graph::Selection,
    target: &str,
    os: &str,
) -> Result<Option<PathBuf>> {
    use nxrs_build_support::preparation;
    let prepared = preparation::prepare_consumers(
        selection
            .path_packages()
            .map(|(_, directory, features)| (directory, features)),
        profile,
        target,
        os,
        &out.join("configuration"),
    )?;
    match &prepared {
        Some(path) => command.env(preparation::ENVIRONMENT, path),
        None => command.env_remove(preparation::ENVIRONMENT),
    };
    Ok(prepared)
}

fn host_target(root: &Path) -> Result<String> {
    if let Some(target) = std::env::var_os("CARGO_BUILD_TARGET") {
        let target = target.to_str().ok_or("Cargo target must be UTF-8")?;
        let path = Path::new(target);
        return if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned)
                .ok_or_else(|| "custom Cargo target must have a file stem".into())
        } else {
            Ok(target.into())
        };
    }
    let compiler = std::env::var_os("RUSTC")
        .or_else(|| std::env::var_os("CARGO_BUILD_RUSTC"))
        .unwrap_or_else(|| "rustc".into());
    crate::output(Command::new(compiler).current_dir(root).arg("-vV"))?
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .ok_or_else(|| "rustc did not report its host target".into())
}

pub fn host(
    root: &Path,
    app: &App,
    profile: &Profile,
    out: &Path,
    options: &Options,
) -> Result<()> {
    run(&mut prepare_host(root, app, profile, out, options)?)
}

/// Prepare the host Cargo invocation and generated inputs for a build or editor check.
pub fn prepare_host(
    root: &Path,
    app: &App,
    profile: &Profile,
    out: &Path,
    options: &Options,
) -> Result<Command> {
    let os = std::env::consts::OS;
    let mut evidence = deployment::validate(root, &app.manifest, profile, os)?;
    evidence["cargo"] = options.cargo_report(profile)?;
    let options = &options.for_profile(profile)?;
    options.validate_for_backend(os)?;
    let out = prepare_output(root, out)?;
    if options.clean {
        crate::remove_dir(&out.join("cargo"))?;
    }
    crate::remove_file(&out.join("provider-selection.json"))?;
    let mut command = Command::new("cargo");
    command
        .current_dir(root)
        .args(["build", "--locked", "--release", "--manifest-path"])
        // Cargo 1.90 resolves optional workspace edges differently with Windows
        // verbatim paths. Simplify only when the ordinary spelling is equivalent;
        // retain the canonical path for identity checks and build receipts.
        .arg(dunce::simplified(&app.manifest))
        .args(["--bin", &app.bin])
        .env("CARGO_TARGET_DIR", out.join("cargo"));
    let target = host_target(root)?;
    configure_profile(&mut command, &out, root, profile, &target, os)?;
    options.configure_cargo(&mut command, &[]);
    let selection = crate::cargo_graph::resolve(&mut command, profile)?;
    evidence["configuration"] = json!(configure_preparation(
        &mut command,
        &out,
        profile,
        &selection,
        &target,
        os
    )?);
    evidence["dependency_resolution"] = selection.json();
    evidence["model_features"] = json!(selection.model_features);
    evidence["driver_features"] = json!(selection.driver_features);
    evidence["capability_features"] = json!(selection.capability_features);
    write_json(&out.join("provider-selection.json"), &evidence)?;
    Ok(command)
}
pub fn std_source(messages: &Path, sysroot: &Path, rustc: &Path, out: &Path) -> Result<()> {
    let mut selected = vec![];
    for line in crate::read(messages)?.lines() {
        let message: Value =
            serde_json::from_str(line).map_err(|e| format!("invalid Cargo message: {e}"))?;
        if message["reason"] == "compiler-artifact"
            && message["target"]["name"] == "std"
            && message["target"]["crate_types"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "rlib"))
        {
            selected.push(message);
        }
    }
    if selected.len() != 1 {
        return Err(format!(
            "expected one std artifact, found {}",
            selected.len()
        ));
    }
    let actual = Path::new(
        selected[0]["target"]["src_path"]
            .as_str()
            .ok_or("missing std source")?,
    )
    .canonicalize()
    .map_err(|e| e.to_string())?;
    let expected = sysroot
        .join("lib/rustlib/src/rust/library/std/src/lib.rs")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    write_json(
        &out.join("std-source.json"),
        &json!({"std_source":actual,"expected_source":expected,"rustc":rustc,"selected_source_matches":actual==expected}),
    )?;
    if actual != expected {
        return Err("Cargo selected the wrong standard-library source".into());
    }
    Ok(())
}
/// Stream Cargo JSON into evidence while keeping human diagnostics visible.
pub fn cargo_messages(command: &mut Command, path: &Path) -> Result<()> {
    use std::io::{BufRead, Write};
    use std::process::Stdio;
    let mut child = command
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let result: Result<()> = (|| {
        let mut log = fs::File::create(path).map_err(|e| e.to_string())?;
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.map_err(|e| e.to_string())?;
            writeln!(log, "{line}").map_err(|e| e.to_string())?;
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                if let Some(rendered) = message.pointer("/message/rendered").and_then(Value::as_str)
                {
                    eprint!("{rendered}");
                }
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    result?;
    if !status.success() {
        return Err(format!("Cargo build failed: {status}"));
    }
    Ok(())
}
