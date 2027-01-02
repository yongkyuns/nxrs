//! One resolver for CLI builds and HAL build scripts.
use crate::{
    bindings::Catalogs,
    composition::{self, Composition},
    hash_bytes, overlay, read, Result,
};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
pub const CAPABILITIES: &[&str] = &[
    "console",
    "syslog",
    "execution",
    "ssh",
    "detector",
    "camera",
    "audio",
    "settings",
    "led",
    "timer",
    "pulse",
    "ppg",
    "temperature",
    "imu",
    "gnss",
    "wifi",
    "cellular",
    "ble",
    "tls",
    "boot",
    "watchdog",
    "battery",
    "rtc",
    "time",
    "flash",
    "display",
    "touch",
    "button",
];
/// Resolve a named provider without exposing its directory layout to profiles.
pub(crate) fn capability_directory(root: &Path, capability: &str) -> Result<PathBuf> {
    let hal = root.join("hal").join(capability);
    let shared = root.join("shared").join(capability);
    if shared.join("Cargo.toml").is_file() {
        if hal.join("Cargo.toml").is_file() {
            return Err(format!("duplicate provider package: {capability}"));
        }
        Ok(shared)
    } else {
        Ok(hal)
    }
}

/// Report the owning Cargo package from the declared capability manifest.
pub fn capability_package(root: &Path, capability: &str) -> Result<String> {
    let data = manifest(&capability_directory(root, capability)?.join("Cargo.toml"))?;
    data["package"]["name"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("missing package name for capability {capability}"))
}

pub const HOST_OS: &[&str] = &["linux", "macos", "windows"];

/// Bounded recording storage, selected only for an instrumented product build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diagnostics {
    pub trace_bytes: u64,
    /// Saved allocation frames change the native chunk header and need a target unwinder.
    pub heap_backtrace_depth: Option<u64>,
}
const NUTTX_ENDPOINTS: &[&str] = &[
    "camera", "audio", "watchdog", "wifi", "rtc", "flash", "display", "touch", "button",
];
#[derive(Debug, Clone)]
pub struct Profile {
    pub data: Value,
    pub sources: Vec<PathBuf>,
    inputs: Vec<Input>,
    catalogs: Catalogs,
    sdk_root: Option<PathBuf>,
    origins: overlay::Origins,
    native_config: Option<usize>,
    native_board: Option<NativeBoard>,
    native_layers: Vec<NativeConfig>,
    playback: Option<crate::playback::Playback>,
    pub(crate) cli_overlays: Vec<PathBuf>,
    pub(crate) product_manifest: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct NativeConfig {
    pub declared_in: PathBuf,
    pub path: PathBuf,
    pub assignments: NativeAssignments,
}

#[derive(Debug, Clone)]
pub enum NativeAssignments {
    Fragment(String),
    Values(BTreeMap<String, String>),
}

#[derive(Debug, Clone)]
pub struct NativeBoard {
    pub directory: PathBuf,
    pub name: String,
    pub configuration: String,
    pub files: BTreeMap<String, String>,
}

impl NativeBoard {
    fn inventory(directory: &Path) -> Result<BTreeMap<String, String>> {
        fn visit(base: &Path, path: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
            let metadata = fs::symlink_metadata(path)
                .map_err(|error| format!("board source {}: {error}", path.display()))?;
            if metadata.is_symlink() {
                return Err(format!(
                    "board source must not be a symlink: {}",
                    path.display()
                ));
            }
            if metadata.is_dir() {
                for entry in entries(path)? {
                    visit(base, &entry, files)?;
                }
            } else if metadata.is_file() {
                let relative = path.strip_prefix(base).map_err(|error| error.to_string())?;
                let components = relative
                    .iter()
                    .map(|component| {
                        component
                            .to_str()
                            .filter(|name| !name.contains(['\r', '\n', '\\']))
                            .ok_or_else(|| format!("invalid board source path {}", path.display()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                // Receipt paths use one spelling on every host; platform path
                // separators are not part of an individual filename component.
                files.insert(components.join("/"), crate::hash(path)?);
            } else {
                return Err(format!("unsupported board source: {}", path.display()));
            }
            Ok(())
        }
        let mut files = BTreeMap::new();
        visit(directory, directory, &mut files)?;
        Ok(files)
    }

    pub fn verify(&self) -> Result<()> {
        if Self::inventory(&self.directory)? != self.files {
            return Err(format!(
                "board sources changed after profile resolution: {}",
                self.directory.display()
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
struct Input {
    path: PathBuf,
    kind: InputKind,
    sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum InputKind {
    Profile,
    DeclaredOverlay,
    CommandLineOverlay,
    BspResources,
    NativeConfig,
    NativeBoard,
    PlaybackDataset,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detector {
    pub model: String,
    pub sample_ms: u64,
    pub compute_core: Option<u64>,
}

pub fn manifest(path: &Path) -> Result<Value> {
    parse_manifest(path, &read(path)?)
}
fn parse_manifest(path: &Path, input: &str) -> Result<Value> {
    let value: toml::Value =
        toml::from_str(input).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}
pub type SourceEdits = BTreeMap<PathBuf, String>;

fn read_source(path: PathBuf, kind: InputKind, edits: &SourceEdits) -> Result<(String, Input)> {
    if path.to_str().is_none_or(|s| s.contains(['\r', '\n'])) {
        return Err(format!("invalid profile input path {}", path.display()));
    }
    let contents = match edits.get(&path) {
        Some(contents) => contents.clone(),
        None => read(&path)?,
    };
    let sha256 = hash_bytes(contents.as_bytes());
    Ok((contents, Input { path, kind, sha256 }))
}

fn read_input(path: PathBuf, kind: InputKind, edits: &SourceEdits) -> Result<(Value, Input)> {
    let (contents, input) = read_source(path, kind, edits)?;
    let data = parse_manifest(&input.path, &contents)?;
    if matches!(kind, InputKind::Profile | InputKind::DeclaredOverlay | InputKind::CommandLineOverlay) {
        crate::schema::validate_authored(&data, kind != InputKind::Profile)
            .map_err(|error| format!("{}: {error}", input.path.display()))?;
        if let Some(config) = data.get("kconfig") {
            validate_kconfig_settings(config)
                .map_err(|error| format!("{}: {error}", input.path.display()))?;
        }
    }
    Ok((data, input))
}

pub fn kconfig_value(value: &str) -> bool {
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

pub(crate) fn kconfig_literal(value: &Value) -> Option<String> {
    if let Some(enabled) = value.as_bool() {
        return Some(if enabled { "y" } else { "n" }.into());
    }
    if let Some(integer) = value.as_i64() {
        return Some(integer.to_string());
    }
    value.as_str().filter(|value| kconfig_value(value)).map(str::to_owned)
}

fn validate_kconfig_settings(config: &Value) -> Result<()> {
    for (field, table) in config.as_object().ok_or("kconfig must be a table")? {
        if field != "values" {
            return Err(format!("unknown profile field kconfig.{field}"));
        }
        for (name, value) in table.as_object().ok_or_else(|| format!("kconfig.{field} must be a table"))? {
            if !name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                || name.starts_with("CONFIG_")
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || (value.as_str() != Some(KCONFIG_DEFAULT) && kconfig_literal(value).is_none())
            {
                return Err(format!(
                    "invalid kconfig.{field}.{name}: expected a native symbol and literal"
                ));
            }
        }
    }
    Ok(())
}

/// A later layer may release an inherited request and let Kconfig resolve it.
pub const KCONFIG_DEFAULT: &str = "default";

fn kconfig_entries(table: &Value) -> BTreeMap<String, String> {
    table.as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let literal = kconfig_literal(value).unwrap_or_else(|| KCONFIG_DEFAULT.into());
            (name.clone(), literal)
        })
        .collect()
}

/// Cargo validates feature names against the selected dependency graph. The
/// frontend validates the argument shape and reserves model selection for the
/// detector profile.
pub fn validate_cargo_feature(feature: &str) -> Result<()> {
    if matches!(feature.rsplit('/').next(), Some("person-model" | "pico-model")) {
        return Err("model dependencies follow the profile; remove manual model features".into());
    }
    if feature.is_empty() || feature.starts_with('-')
        || feature.chars().any(|c| c.is_whitespace() || c == ',' || c == '\0')
    {
        return Err("invalid Cargo feature".into());
    }
    Ok(())
}

/// Cargo feature requests merge by name, so an overlay can turn off an
/// inherited request without replacing unrelated features.
fn merge_cargo(
    data: &mut Value,
    settings: &Value,
    source: &Path,
    origins: &mut overlay::Origins,
) -> Result<()> {
    for (key, value) in settings.as_object().ok_or("cargo must be a table")? {
        match key.as_str() {
            "default-features" if value.is_boolean() => {
                data["cargo"][key] = value.clone();
                overlay::replace_origin(origins, "cargo.default-features", value, source);
            }
            "features" => {
                for (feature, enabled) in value.as_object().ok_or("cargo.features must be a table")? {
                    validate_cargo_feature(feature)?;
                    if !enabled.is_boolean() {
                        return Err(format!("cargo.features.{feature} must be boolean"));
                    }
                    data["cargo"]["features"][feature] = enabled.clone();
                    origins.insert(format!("cargo.features.{feature}"), source.to_path_buf());
                }
            }
            _ => return Err(format!("invalid or unknown cargo.{key} setting")),
        }
    }
    Ok(())
}

/// Shared by source resolution and programmatic build-policy inspection.
pub fn validate_build_settings(settings: &Value) -> Result<()> {
    crate::schema::validate_build(settings)
}

fn matches(value: &str, pattern: &str) -> bool {
    Regex::new(pattern).expect("static pattern").is_match(value)
}
fn integer(v: &Value, min: u64, max: u64) -> bool {
    v.as_u64().is_some_and(|n| n >= min && n <= max)
}
fn device(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        matches(s, r"^/dev/[A-Za-z0-9_/.-]{1,120}$") && !s.split('/').any(|p| p == "..")
    })
}

#[derive(Default)]
struct ProfileFiles {
    paths: BTreeMap<String, Vec<PathBuf>>,
    defaults: BTreeMap<String, Result<String>>,
}

fn profile_id(name: &str) -> Result<()> {
    if matches!(name, "std" | "native" | "")
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(format!("unknown or ambiguous platform: {name}"));
    }
    Ok(())
}

fn entries(directory: &Path) -> Result<Vec<PathBuf>> {
    match fs::read_dir(directory) {
        Ok(entries) => entries
            .map(|entry| entry.map(|item| item.path()).map_err(|e| e.to_string()))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", directory.display())),
    }
}

/// Discover the platform leaves. OS and MCU family directories may be nested;
/// the catalogue and each leaf's board sources are separate from discovery.
fn platform_directories(root: &Path) -> Result<Vec<PathBuf>> {
    let platform = root.join("platform");
    let mut pending = entries(&platform)?;
    let mut directories = Vec::new();
    while let Some(directory) = pending.pop() {
        if directory == platform.join("device") || !directory.is_dir() {
            continue;
        }
        if directory.join("profile.toml").is_file() {
            directories.push(directory);
            continue;
        }
        if directory.join("resources").is_dir() {
            directories.push(directory.clone());
        }
        if !directory.is_symlink() {
            pending.extend(entries(&directory)?.into_iter().filter(|path| {
                path.file_name().is_some_and(|name| name != "resources" && name != "linker")
            }));
        }
    }
    directories.sort();
    Ok(directories)
}

pub(crate) fn has_profiles(root: &Path) -> bool {
    root.join("tests/profiles").is_dir()
        || platform_directories(root).is_ok_and(|directories| {
            directories
                .iter()
                .any(|dir| dir.join("profile.toml").is_file())
        })
}

/// Board resource mappings retain the native NuttX board ID as their filename.
/// This lets independent product and qualification profiles share a mapping.
pub(crate) fn board_resources(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut boards = BTreeMap::new();
    let nuttx = root.join("platform/nuttx");
    for directory in platform_directories(root)? {
        if !directory.starts_with(&nuttx) {
            continue;
        }
        for path in entries(&directory.join("resources"))? {
            if !path.is_file() || path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let board = path
                .file_stem()
                .and_then(|name| name.to_str())
                .ok_or("invalid board mapping filename")?;
            if !matches(board, r"^[a-z0-9][a-z0-9-]*$") {
                return Err(format!("invalid NuttX board resource name: {board}"));
            }
            if boards.insert(board.to_owned(), path.clone()).is_some() {
                return Err(format!("ambiguous BSP resource mapping for {board}"));
            }
        }
    }
    Ok(boards)
}

impl ProfileFiles {
    fn read(root: &Path) -> Result<Self> {
        let mut profiles = Self::default();
        for directory in platform_directories(root)? {
            let default = directory.join("profile.toml");
            if !default.is_file() {
                continue;
            }
            let platform = directory
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("invalid platform directory name")?;
            let name = (|| {
                profile_id(platform)?;
                let data = manifest(&default)?;
                let name = data["name"].as_str().ok_or_else(|| {
                    format!("{}: default profile requires a name", default.display())
                })?;
                profile_id(name)?;
                Ok(name.to_owned())
            })();
            if let Ok(name) = &name {
                profiles
                    .paths
                    .entry(name.clone())
                    .or_default()
                    .push(default);
            }
            if profiles.defaults.insert(platform.to_owned(), name).is_some() {
                return Err(format!("ambiguous platform directory name: {platform}"));
            }
            profiles.read_variants(&directory.join("profiles"))?;
        }
        profiles.read_variants(&root.join("tests/profiles"))?;
        Ok(profiles)
    }

    fn read_variants(&mut self, directory: &Path) -> Result<()> {
        for path in entries(directory)? {
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "toml")
            {
                let name = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .ok_or("invalid profile filename")?
                    .to_owned();
                if profile_id(&name).is_ok() {
                    self.paths.entry(name).or_default().push(path);
                }
            }
        }
        Ok(())
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        let Some([path]) = self.paths.get(name).map(Vec::as_slice) else {
            return Err(format!("unknown or ambiguous platform: {name}"));
        };
        path.canonicalize().map_err(|error| error.to_string())
    }

    fn default_name(&self, platform: &str) -> Result<String> {
        let name = self
            .defaults
            .get(platform)
            .ok_or_else(|| format!("unknown platform {platform}; run cargo nxrs platforms"))?
            .as_ref()
            .map_err(Clone::clone)?;
        self.path(name)?;
        Ok(name.clone())
    }
}

pub fn profile_path(root: &Path, name: &str) -> Result<PathBuf> {
    ProfileFiles::read(root)?.path(name)
}

/// List selectable NuttX products without resolving overlays or native settings.
pub fn nuttx_product_profiles(root: &Path) -> Result<Vec<(String, String)>> {
    nuttx_profiles(root, false)
}

/// List NuttX profiles, optionally including qualification profiles.
pub fn nuttx_profiles(root: &Path, include_qualification: bool) -> Result<Vec<(String, String)>> {
    let files = ProfileFiles::read(root)?;
    let platform = root.join("platform");
    let edits = SourceEdits::new();
    Ok(files
        .paths
        .iter()
        .filter_map(|(name, paths)| {
            let [path] = paths.as_slice() else {
                return None;
            };
            if !include_qualification && !path.starts_with(&platform) {
                return None;
            }
            let profile = Profile::inherit(root, &files, name, &[], &mut Vec::new(), &edits).ok()?;
            Some((name.clone(), profile.data["board"].as_str()?.to_owned()))
        })
        .collect())
}

/// List unambiguous named configurations for explicit build targets.
pub fn profile_names(root: &Path) -> Result<Vec<String>> {
    Ok(ProfileFiles::read(root)?
        .paths
        .into_iter()
        .filter_map(|(name, paths)| (paths.len() == 1).then_some(name))
        .collect())
}

/// Discover defaults from each platform directory's profile.toml.
pub fn platform_defaults(root: &Path) -> Result<BTreeMap<String, String>> {
    let profiles = ProfileFiles::read(root)?;
    profiles
        .defaults
        .keys()
        .map(|platform| Ok((platform.clone(), profiles.default_name(platform)?)))
        .collect()
}

/// Select one platform's default independently of other platform files.
pub fn platform_default(root: &Path, platform: &str) -> Result<String> {
    ProfileFiles::read(root)?.default_name(platform)
}

/// Profile inspection accepts existing profile names and platform aliases.
pub fn profile_or_default(root: &Path, name: &str) -> Result<String> {
    profile_id(name)?;
    let profiles = ProfileFiles::read(root)?;
    if !profiles.paths.contains_key(name) && profiles.defaults.contains_key(name) {
        return profiles.default_name(name);
    }
    Ok(name.to_owned())
}
impl Profile {
    /// Construct a profile from existing data for inspection and host fixtures.
    pub fn from_data(data: Value, sources: Vec<PathBuf>) -> Self {
        let origins = sources
            .last()
            .map(|path| (String::new(), path.clone()))
            .into_iter()
            .collect();
        Self {
            data,
            sources,
            inputs: Vec::new(),
            catalogs: Catalogs::default(),
            sdk_root: None,
            origins,
            native_config: None,
            native_board: None,
            native_layers: Vec::new(),
            playback: None,
            cli_overlays: Vec::new(),
            product_manifest: None,
        }
    }

    /// Construct a fixture with explicitly supplied package declarations.
    pub fn from_data_with_catalogs(data: Value, sources: Vec<PathBuf>, catalogs: Catalogs) -> Self {
        let mut profile = Self::from_data(data, sources);
        profile.catalogs = catalogs;
        profile
    }

    /// Load the declarations of explicitly listed HAL capabilities from an SDK.
    ///
    /// A capability with provider "none" still declares the package whose
    /// unselected physical devices must be validated. No sibling HAL is scanned.
    pub fn load_catalogs(&mut self, sdk_root: &Path) -> Result<()> {
        let root = sdk_root
            .canonicalize()
            .map_err(|error| format!("SDK {}: {error}", sdk_root.display()))?;
        let capabilities = self.data["hal"]
            .as_object()
            .ok_or("[hal] must be a table")?;
        for capability in capabilities.keys() {
            if !CAPABILITIES.contains(&capability.as_str()) {
                return Err(format!("unknown capability: {capability}"));
            }
        }
        self.catalogs = Catalogs::load(
            &root,
            capabilities.keys().map(String::as_str),
            self.product_manifest.as_deref(),
        )?;
        self.sdk_root = Some(root);
        Ok(())
    }

    /// A Rust sensor attached to the native V4L2 endpoint. Its binding
    /// declares the control protocol; the BSP owns the capture controller.
    pub(crate) fn camera_sensor(&self) -> Result<Option<(&str, &str, u32)>> {
        let Some(selected) = self.data["camera"].get("sensor") else {
            return Ok(None);
        };
        let compatible = selected.as_str().ok_or("camera.sensor must be a compatible ID")?;
        if self.binding("camera") != "nuttx" {
            return Err("camera.sensor requires a native NuttX video endpoint".into());
        }
        let package = self.catalogs.package("camera").ok_or("missing camera catalogue")?;
        let driver = package.drivers.get(compatible)
            .ok_or_else(|| format!("unknown Rust camera sensor {compatible}"))?;
        let binding = self.catalogs.binding("camera", compatible, "i2c")?;
        let implementation = binding["implementation"].as_str().ok_or("missing camera implementation")?;
        crate::bindings::validate_implementation(implementation)?;
        let frequencies = binding["frequencies"].as_array().ok_or("camera sensor requires an I2C frequency")?;
        let [frequency] = frequencies.as_slice() else {
            return Err("native camera sensor must declare one I2C control frequency".into());
        };
        let frequency = frequency.as_u64().and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value != 0).ok_or("invalid camera sensor I2C frequency")?;
        Ok(Some((&driver.dependency, implementation, frequency)))
    }

    /// Additive driver and resource features for this capability's physical instances.
    pub fn driver_features(&self, capability: &str) -> Result<BTreeSet<String>> {
        let mut features = BTreeSet::new();
        if self.binding(capability) != "nuttx" {
            return Ok(features);
        }
        if capability == "camera" {
            if let Some((driver, _, _)) = self.camera_sensor()? {
                features.insert(driver.to_owned());
                features.insert("camera-sensor".to_owned());
            }
        }
        if self.playback.is_some() && ["imu", "gnss"].contains(&capability) {
            features.insert("playback".into());
            return Ok(features);
        }
        if let (Some(graph), Some(package)) =
            (self.composition()?, self.catalogs.package(capability))
        {
            let resources = package.resource_features()?;
            for (_, device) in graph.devices_for(&self.catalogs, capability) {
                if let Some(feature) = package.drivers.get(&device.compatible) {
                    features.insert(feature.dependency.clone());
                }
                let mut used = vec![device.bus.as_str()];
                if let Some(composition::Wake::Interrupt { resource }) = &device.wake {
                    used.push(resource);
                }
                used.extend(device.pps.as_deref());
                for id in used {
                    let resource = graph
                        .resources
                        .get(id)
                        .ok_or_else(|| format!("device references unknown resource {id}"))?;
                    if let Some(feature) = resources
                        .get(&format!("{capability}/{}", resource.kind()))
                        .or_else(|| resources.get(resource.kind()))
                    {
                        features.insert(feature.clone());
                    }
                }
            }
        }
        Ok(features)
    }

    pub fn catalogs(&self) -> &Catalogs {
        &self.catalogs
    }

    /// Identify a consumed catalogue even when this profile leaves its
    /// capability unbound. Reuse the normal product/SDK selection rules.
    pub(crate) fn consumer_catalogue(
        &self,
        capability: &str,
    ) -> Result<Option<crate::bindings::Package>> {
        if let Some(package) = self.catalogs.package(capability) {
            return Ok(Some(package.clone()));
        }
        let Some(root) = self
            .sdk_root
            .as_deref()
            .filter(|_| CAPABILITIES.contains(&capability))
        else {
            return Ok(None);
        };
        let catalogs = Catalogs::load(
            root,
            std::iter::once(capability),
            self.product_manifest.as_deref(),
        )?;
        Ok(catalogs.package(capability).cloned())
    }

    pub fn resolve(root: &Path, name: &str) -> Result<Self> {
        Self::resolve_with_overlays(root, name, &[])
    }

    pub fn resolve_with_overlays(root: &Path, name: &str, cli: &[PathBuf]) -> Result<Self> {
        Self::resolve_for_manifest(root, name, cli, None)
    }

    /// Resolve an SDK profile using the selected product's declared catalogue.
    /// Cargo locates that product's workspace; its catalogue replaces only the
    /// capabilities it declares. Other SDK capability declarations remain intact.
    pub fn resolve_for_manifest(
        root: &Path,
        name: &str,
        cli: &[PathBuf],
        product_manifest: Option<&Path>,
    ) -> Result<Self> {
        Self::resolve_with_source_edits(root, name, cli, product_manifest, &SourceEdits::new())
    }

    /// Resolve candidate source bytes through the same inheritance and BSP validation
    /// as a saved profile. Keys are canonical paths or new names under a canonical parent.
    pub fn resolve_with_source_edits(
        root: &Path,
        name: &str,
        cli: &[PathBuf],
        product_manifest: Option<&Path>,
        edits: &SourceEdits,
    ) -> Result<Self> {
        crate::source_transaction::check(root)?;
        let mut declared = Vec::new();
        let profiles = ProfileFiles::read(root)?;
        let mut profile = Self::inherit(root, &profiles, name, &[], &mut declared, edits)?;
        profile.cli_overlays = cli.to_vec();
        profile.product_manifest = product_manifest
            .map(|path| {
                path.canonicalize()
                    .map_err(|error| format!("product manifest {}: {error}", path.display()))
            })
            .transpose()?;
        if declared.len() + cli.len() > 64 {
            return Err("at most 64 overlays can be selected for a profile".into());
        }
        composition::require_header(
            &profile.data,
            profile.binding("imu"),
            profile.binding("gnss"),
            &profile.origins,
            &profile.catalogs,
        )?;
        profile.load_native_config(edits)?;
        profile.load_native_board(root)?;
        for (path, kind) in declared
            .into_iter()
            .map(|path| (path, InputKind::DeclaredOverlay))
            .chain(
                cli.iter()
                    .map(|path| (root.join(path), InputKind::CommandLineOverlay)),
            )
        {
            let native = path.extension().is_some_and(|ext| ext == "conf");
            if native && profile.data.get("board").is_none() {
                return Err(format!(
                    "{}: Kconfig overlays require a NuttX board",
                    path.display()
                ));
            }
            let canonical = path
                .canonicalize()
                .map_err(|error| format!("overlay {}: {error}", path.display()))?;
            let input = if native {
                let (contents, input) = read_source(canonical, kind, edits)?;
                profile.native_layers.push(NativeConfig {
                    declared_in: input.path.clone(),
                    path: input.path.clone(),
                    assignments: NativeAssignments::Fragment(contents),
                });
                input
            } else {
                let (mut patch, input) = read_input(canonical, kind, edits)?;
                profile.apply_overlay_settings(&mut patch, &input.path)?;
                if patch.as_object().is_some_and(|fields| !fields.is_empty())
                    && profile.data.get("composition").is_none()
                {
                    return Err("device overlays require a v1 peripheral composition".into());
                }
                overlay::merge(
                    &mut profile.data,
                    &patch,
                    &input.path,
                    &mut profile.origins,
                    true,
                )?;
                input
            };
            profile.inputs.push(input);
        }
        // Report the merged TOML requests with their last authored source.
        // The ordered layers retain earlier requests for native validation.
        for layer in &profile.native_layers {
            let NativeAssignments::Values(values) = &layer.assignments else { continue };
            if profile.data.get("board").is_none() {
                return Err(format!("{}: kconfig.values requires a NuttX board", layer.path.display()));
            }
            if profile.data["kconfig"].get("values").is_none() {
                profile.data["kconfig"]["values"] = json!({});
            }
            for (name, value) in values {
                if value == KCONFIG_DEFAULT {
                    profile.data["kconfig"]["values"].as_object_mut().unwrap().remove(name);
                    profile.origins.remove(&format!("kconfig.values.{name}"));
                } else {
                    profile.data["kconfig"]["values"][name] = json!(value);
                    profile.origins.insert(format!("kconfig.values.{name}"), layer.path.clone());
                }
            }
        }
        if profile.data.get("kconfig").is_some() && profile.data.get("board").is_none() {
            return Err("kconfig requires a NuttX board".into());
        }
        profile.cpu_count()?;
        profile.validate_hal_bindings(root)?;
        profile.load_catalogs(root)?;
        profile.resolve_nuttx_resources(root)?;
        profile.load_playback()?;
        profile.validate_resources()?;
        crate::source_transaction::check(root)?;
        for input in &profile.inputs {
            if !edits.contains_key(&input.path) && crate::hash(&input.path)? != input.sha256 {
                return Err(format!("{} changed while resolving the profile; reload", input.path.display()));
            }
        }
        Ok(profile)
    }

    fn load_playback(&mut self) -> Result<()> {
        let Some(value) = self.data.get("playback") else {
            return Ok(());
        };
        if self.binding("imu") != "nuttx" || self.binding("gnss") != "nuttx" {
            return Err("playback requires the existing NuttX IMU and GNSS bindings".into());
        }
        let declared_in = self
            .origins
            .get("playback")
            .ok_or("playback selection is missing its profile or overlay source")?;
        let graph = self
            .composition()?
            .ok_or("playback requires a device composition")?;
        let playback = crate::playback::load(value, declared_in, &graph, &self.catalogs)?;
        self.inputs.push(Input {
            path: playback.dataset.clone(),
            kind: InputKind::PlaybackDataset,
            sha256: playback.sha256.clone(),
        });
        self.playback = Some(playback);
        Ok(())
    }

    pub fn playback(&self) -> Option<&crate::playback::Playback> {
        self.playback.as_ref()
    }

    fn apply_kconfig(&mut self, input: &mut Value, path: &Path) -> Result<()> {
        let Some(config) = input.as_object_mut().ok_or("expected a profile table")?.remove("kconfig") else {
            return Ok(());
        };
        validate_kconfig_settings(&config)?;
        if let Some(values) = config.get("values") {
            self.native_layers.push(NativeConfig {
                declared_in: path.to_path_buf(),
                path: path.to_path_buf(),
                assignments: NativeAssignments::Values(kconfig_entries(values)),
            });
        }
        Ok(())
    }

    fn apply_overlay_settings(&mut self, patch: &mut Value, path: &Path) -> Result<()> {
        self.apply_kconfig(patch, path)?;
        let fields = patch
            .as_object_mut()
            .ok_or_else(|| format!("{}: expected a table", path.display()))?;
        let hal = fields.remove("hal");
        let console = fields.remove("console");
        let camera = fields.remove("camera");
        if let Some(cargo) = fields.remove("cargo") {
            merge_cargo(&mut self.data, &cargo, path, &mut self.origins)?;
        }
        if let Some(bindings) = hal {
            let bindings = bindings
                .as_object()
                .ok_or_else(|| format!("{}: hal must be a table", path.display()))?;
            for (capability, provider) in bindings {
                if capability == "execution" {
                    return Err(format!(
                        "{}: hal.execution: overlays cannot change the execution OS",
                        path.display()
                    ));
                }
                if self.binding(capability) != "none" {
                    return Err(format!(
                        "{}: hal.{capability}: an overlay can only add an unbound capability; use a named profile to replace it",
                        path.display()
                    ));
                }
                self.data["hal"][capability] = provider.clone();
                overlay::replace_origin(
                    &mut self.origins,
                    &format!("hal.{capability}"),
                    provider,
                    path,
                );
            }
        }
        if let Some(camera) = camera {
            if !self.data["camera"].is_object() {
                self.data["camera"] = json!({});
            }
            for (field, value) in camera.as_object().ok_or("camera must be a table")? {
                self.data["camera"][field] = value.clone();
                overlay::replace_origin(&mut self.origins, &format!("camera.{field}"), value, path);
            }
        }
        if let Some(console) = console {
            self.data
                .as_object_mut()
                .unwrap()
                .insert("console".into(), console.clone());
            overlay::replace_origin(&mut self.origins, "console", &console, path);
        }
        Ok(())
    }

    fn load_native_config(&mut self, edits: &SourceEdits) -> Result<()> {
        let Some(reference) = self.data.get("nuttx-config") else {
            return Ok(());
        };
        let declared_in = self.origins.get("nuttx-config").ok_or("missing nuttx-config source")?;
        if self.data.get("board").is_none() {
            return Err(format!("{}: nuttx-config requires a NuttX board", declared_in.display()));
        }
        let relative = reference
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains(['\0', '\r', '\n']))
            .map(Path::new)
            .filter(|path| path.is_relative())
            .ok_or_else(|| {
                format!(
                    "{}: nuttx-config must be a relative file path",
                    declared_in.display()
                )
            })?;
        let path = declared_in.parent().unwrap().join(relative);
        let path = if edits.contains_key(&path) {
            path
        } else {
            path.canonicalize().map_err(|error| format!("{}: {error}", path.display()))?
        };
        let (contents, input) = read_source(path, InputKind::NativeConfig, edits)?;
        // A replacement legacy fragment belongs to the profile declaring it,
        // so a child's import follows the ancestor's TOML requests.
        let order = self.sources.iter().position(|source| source == declared_in)
            .ok_or("missing native configuration declaring profile")?;
        let index = self.native_layers.iter().position(|layer| {
            self.sources.iter().skip(order).any(|source| source == &layer.declared_in)
        }).unwrap_or(self.native_layers.len());
        self.native_layers.insert(index, NativeConfig {
            declared_in: declared_in.clone(),
            path: input.path.clone(),
            assignments: NativeAssignments::Fragment(contents),
        });
        self.native_config = Some(index);
        self.inputs.push(input);
        Ok(())
    }

    pub fn native_config(&self) -> Option<&NativeConfig> {
        self.native_config.map(|index| &self.native_layers[index])
    }

    fn load_native_board(&mut self, root: &Path) -> Result<()> {
        let Some(reference) = self.data.get("board-dir") else {
            return Ok(());
        };
        let declared_in = self
            .origins
            .get("board-dir")
            .ok_or("missing board-dir source")?;
        let relative = reference
            .as_str()
            .filter(|name| !name.is_empty() && !name.contains(['\0', '\r', '\n']))
            .map(Path::new)
            .filter(|path| path.is_relative())
            .ok_or_else(|| {
                format!(
                    "{}: board-dir must be a relative directory",
                    declared_in.display()
                )
            })?;
        let (name, configuration) = self.data["board"]
            .as_str()
            .and_then(|board| board.split_once(':'))
            .filter(|(name, config)| {
                matches(name, r"^[a-z0-9][a-z0-9-]*$")
                    && matches(config, r"^[A-Za-z0-9][A-Za-z0-9_-]*$")
            })
            .ok_or("board-dir requires a NuttX board:configuration selection")?;
        let path = declared_in.parent().unwrap().join(relative);
        if fs::symlink_metadata(&path)
            .map_err(|error| error.to_string())?
            .is_symlink()
        {
            return Err("board-dir must not be a symlink".into());
        }
        let directory = path
            .canonicalize()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if !directory.starts_with(root.canonicalize().map_err(|error| error.to_string())?) {
            return Err("board-dir must remain inside the profile workspace".into());
        }
        let files = NativeBoard::inventory(&directory)?;
        for required in [
            "Kconfig".to_owned(),
            "include/board.h".into(),
            "scripts/Make.defs".into(),
            format!("configs/{configuration}/defconfig"),
        ] {
            if !files.contains_key(&required) {
                return Err(format!(
                    "custom board is missing {required}: {}",
                    directory.display()
                ));
            }
        }
        for (relative, sha256) in &files {
            self.inputs.push(Input {
                path: directory.join(relative),
                kind: InputKind::NativeBoard,
                sha256: sha256.clone(),
            });
        }
        self.native_board = Some(NativeBoard {
            directory,
            name: name.into(),
            configuration: configuration.into(),
            files,
        });
        Ok(())
    }

    pub fn native_board(&self) -> Option<&NativeBoard> {
        self.native_board.as_ref()
    }

    /// Explicit native inputs in profile, declared overlay and CLI overlay order.
    pub fn native_layers(&self) -> impl Iterator<Item = &NativeConfig> {
        self.native_layers.iter()
    }

    /// Authored TOML layers in resolution order. Generated BSP inputs and
    /// native Kconfig fragments have their own ownership.
    pub fn toml_layers(&self) -> impl Iterator<Item = (&Path, &'static str)> {
        self.inputs.iter().filter_map(|input| match input.kind {
            InputKind::Profile => Some((input.path.as_path(), "Profile")),
            InputKind::DeclaredOverlay | InputKind::CommandLineOverlay
                if input.path.extension().is_none_or(|extension| extension != "conf") =>
            {
                Some((input.path.as_path(), "Overlay"))
            }
            _ => None,
        })
    }

    pub fn source_of(&self, field: &str) -> Option<&Path> {
        self.origins.get(field).map(PathBuf::as_path)
    }

    /// Configured capability budgets. Admission is not evidence that Cargo
    /// consumes a capability, and per-device stacks must not be summed here.
    pub fn resource_budgets(&self) -> Result<Value> {
        let mut fields = serde_json::Map::new();
        let mut insert = |field: &str, value: Value| {
            let origin = json!({"kind":"profile", "source":self.source_of(field), "field":field});
            fields.insert(field.into(), json!({"value":value, "origin":origin}));
        };
        if let Some(value) = self.data["init"].get("stack-bytes") {
            insert("init.stack-bytes", value.clone());
        }
        for (owner, key) in [("init", "priority"), ("scheduling", "background"), ("scheduling", "normal")] {
            if let Some(value) = self.data[owner].get(key) {
                insert(&format!("{owner}.{key}"), value.clone());
            }
        }
        Ok(json!({"scope":"Configured entry and profile budgets; excludes source-owned workers, linked instance counts and runtime measurements.",
            "profile":fields}))
    }

    pub fn with_source_edits(&self, root: &Path, edits: &SourceEdits) -> Result<Self> {
        Self::resolve_with_source_edits(
            root, self.name(), &self.cli_overlays, self.product_manifest.as_deref(), edits,
        )
    }

    pub fn select_for_product(&self, root: &Path, name: &str) -> Result<Self> {
        Self::resolve_for_manifest(
            root,
            name,
            &self.cli_overlays,
            self.product_manifest.as_deref(),
        )
    }

    fn resolve_nuttx_resources(&mut self, root: &Path) -> Result<()> {
        if self
            .data
            .get("resources")
            .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty()))
        {
            return Ok(());
        }
        let board = self.data["board"]
            .as_str()
            .and_then(|s| s.split_once(':'))
            .map(|(board, _)| board)
            .ok_or("physical resources require a NuttX board")?;
        if !matches(board, r"^[a-z0-9][a-z0-9-]*$") {
            return Err("invalid NuttX board resource name".into());
        }
        let path = board_resources(root)?
            .remove(board)
            .ok_or_else(|| format!("BSP resource mapping for {board}: board is not registered"))?
            .canonicalize()
            .map_err(|e| format!("BSP resource mapping for {board}: {e}"))?;
        let (_, input) = read_input(path, InputKind::BspResources, &SourceEdits::new())?;
        crate::nuttx_resources::resolve(&mut self.data, &input.path)?;
        self.inputs.push(input);
        Ok(())
    }

    fn inherit(
        root: &Path,
        profiles: &ProfileFiles,
        name: &str,
        chain: &[String],
        declared: &mut Vec<PathBuf>,
        edits: &SourceEdits,
    ) -> Result<Self> {
        if chain.len() >= 16 || chain.iter().any(|s| s == name) {
            return Err(format!("platform inheritance cycle/depth: {name}"));
        }
        let path = profiles.path(name)?;
        let (mut child, input) = read_input(path.clone(), InputKind::Profile, edits)?;
        child.as_object_mut().unwrap().remove("name");
        if child.get("hal-features").is_some() {
            return Err("retired hal-features; platform must own [hal] bindings".into());
        }
        let parent = child.as_object_mut().unwrap().remove("extends");
        let mut resolved = if let Some(parent) = parent {
            let parent = parent.as_str().ok_or("extends must name one platform")?;
            let mut chain = chain.to_vec();
            chain.push(name.into());
            Self::inherit(root, profiles, parent, &chain, declared, edits)?
        } else {
            Self::from_data(json!({"hal":{}}), Vec::new())
        };
        resolved.apply_kconfig(&mut child, &path)?;
        if let Some(overlays) = child.as_object_mut().unwrap().remove("overlays") {
            let names = overlays
                .as_array()
                .ok_or_else(|| format!("{}: overlays must be a list of paths", path.display()))?;
            for entry in names {
                let name = entry
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| {
                        format!("{}: overlay path must be a nonempty string", path.display())
                    })?;
                declared.push(path.parent().unwrap().join(name));
            }
        }
        let bindings = child
            .as_object_mut()
            .unwrap()
            .remove("hal")
            .unwrap_or(json!({}));
        let bindings = bindings.as_object().ok_or("[hal] must be a table")?;
        for (k, v) in bindings {
            if (NUTTX_ENDPOINTS.contains(&k.as_str()) || matches!(k.as_str(), "pulse" | "led"))
                && resolved.data["hal"][k] == "nuttx"
                && v != "nuttx"
            {
                resolved.data.as_object_mut().unwrap().remove(k);
                overlay::replace_origin(&mut resolved.origins, k, &Value::Null, &path);
            }
            resolved.data["hal"][k] = v.clone();
            overlay::replace_origin(&mut resolved.origins, &format!("hal.{k}"), v, &path);
        }
        if let Some(cargo) = child.as_object_mut().unwrap().remove("cargo") {
            merge_cargo(&mut resolved.data, &cargo, &path, &mut resolved.origins)?;
        }
        overlay::merge(
            &mut resolved.data,
            &child,
            &path,
            &mut resolved.origins,
            false,
        )?;
        for (k, v) in child.as_object().unwrap() {
            match k.as_str() {
                "resources" | "devices" | "aliases" => {}
                "remove-resources" | "remove-devices" | "remove-aliases" => {
                    return Err(format!("{}: {k} belongs in an overlay", path.display()));
                }
                _ => {
                    resolved.data[k] = v.clone();
                    overlay::replace_origin(&mut resolved.origins, k, v, &path);
                }
            }
        }
        resolved.data["name"] = json!(name);
        resolved.origins.insert(String::new(), path.clone());
        resolved.sources.push(path.clone());
        resolved.inputs.push(input);
        resolved.validate_hal_bindings(root)?;
        Ok(resolved)
    }

    fn validate_hal_bindings(&self, root: &Path) -> Result<()> {
        let name = self.name();
        for (capability, provider) in self.data["hal"]
            .as_object()
            .ok_or("hal must be a table")?
        {
            if !CAPABILITIES.contains(&capability.as_str()) {
                return Err(format!("unknown capability: {capability}"));
            }
            let provider = provider.as_str().ok_or("invalid HAL binding")?;
            let m = manifest(&capability_directory(root, capability)?.join("Cargo.toml"))?;
            let declared = m.pointer("/package/metadata/nxrs/platforms");
            if matches!(provider, "std" | "native")
                || (provider == "simulation" && !["imu", "gnss"].contains(&capability.as_str()))
                || (provider != "none"
                    && provider != "simulation"
                    && !declared
                        .and_then(Value::as_array)
                        .is_some_and(|p| p.iter().any(|x| x == provider)))
            {
                return Err(format!(
                    "{name}: unsupported {capability} implementation: {provider}"
                ));
            }
        }
        Ok(())
    }

    fn profile_source_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.sources.iter().chain(
            self.inputs
                .iter()
                .filter(|input| input.kind != InputKind::Profile)
                .map(|input| &input.path),
        )
    }

    /// All regular-file inputs for receipts and build identity.
    pub fn source_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.profile_source_paths()
            .chain(self.catalogs.source_paths())
    }

    /// Cargo must also notice newly added files inside the selected board.
    pub fn watch_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.source_paths()
            .chain(self.native_board.iter().map(|board| &board.directory))
    }

    /// Profile and overlay source files, in loading order, for build reports.
    pub fn source_hashes(&self) -> Result<Vec<Value>> {
        if self.inputs.is_empty() {
            return self
                .sources
                .iter()
                .map(|path| Ok(json!({"path": path, "sha256": crate::hash(path)?})))
                .collect();
        }
        Ok(self
            .inputs
            .iter()
            .map(|input| json!({"path": input.path, "sha256": input.sha256}))
            .collect())
    }

    pub fn input_fingerprint(&self) -> Option<String> {
        if self.inputs.is_empty() && self.catalogs.source_paths().next().is_none() {
            return None;
        }
        Some(hash_bytes(
            json!({
                "resolver": "peripheral-profile-v1-declarative-inputs",
                "inputs": self.inputs,
                "binding-inputs": self.catalogs.report(),
                "catalogue-discovery": self.catalogs.discovery_inputs,
            })
            .to_string()
            .as_bytes(),
        ))
    }

    pub fn name(&self) -> &str {
        self.data["name"].as_str().unwrap()
    }
    pub fn binding(&self, capability: &str) -> &str {
        self.data["hal"][capability].as_str().unwrap_or("none")
    }
    pub fn composition(&self) -> Result<Option<Composition>> {
        composition::resolve_with_providers_and_origins(
            &self.data,
            self.binding("imu"),
            self.binding("gnss"),
            &self.origins,
            &self.catalogs,
        )
    }
    pub fn json(&self) -> Result<Value> {
        let mut value = self.data.clone();
        let fields = value.as_object_mut().ok_or("profile must be a table")?;
        fields.insert(
            "sources".into(),
            json!(self.profile_source_paths().collect::<Vec<_>>()),
        );
        fields.insert("setting-sources".into(), json!(self.origins.iter()
            .filter(|(field, _)| !field.is_empty()).collect::<BTreeMap<_, _>>()));
        fields.remove("resolved-composition");
        if let Some(playback) = &self.playback {
            fields.insert("resolved-playback".into(), json!(playback));
        }
        let graph = self.composition()?;
        fields.insert("hardware".into(), self.hardware_report(graph.as_ref())?);
        if let Some(graph) = graph {
            fields.insert(
                "resolved-composition".into(),
                self.composition_report(&graph),
            );
        }
        Ok(value)
    }
    /// Inspect declared connections using the same validated graph as the build.
    /// This does not resolve the application's consumed Cargo packages.
    pub fn hardware_report(&self, graph: Option<&Composition>) -> Result<Value> {
        let native;
        let endpoints = match graph {
            Some(graph) => &graph.native_endpoints,
            None => {
                native = composition::native_endpoints(&self.data, &self.origins)?;
                &native
            }
        };
        crate::hardware::report(
            &self.data,
            graph,
            endpoints,
            &self.catalogs,
        )
    }
    pub fn composition_report(&self, graph: &Composition) -> Value {
        let binding_sources = self
            .catalogs
            .packages()
            .flat_map(|(_, package)| &package.catalogs)
            .map(|input| {
                self.sdk_root
                    .as_ref()
                    .and_then(|root| input.path.strip_prefix(root).ok())
                    .unwrap_or(&input.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        let semantic = json!({"graph": graph, "target": self.data["target"], "nuttx-resources": self.data.get("resolved-nuttx-resources"), "playback": self.playback});
        let provenance = self
            .origins
            .iter()
            .filter(|(field, _)| !field.is_empty())
            .collect::<std::collections::BTreeMap<_, _>>();
        json!({
            "graph": graph,
            "sources": self.profile_source_paths().collect::<Vec<_>>(),
            "binding-sources": binding_sources,
            "binding-inputs": self.catalogs.report(),
            "source-hashes": self.inputs,
            "provenance": provenance,
            "semantic-digest": hash_bytes(semantic.to_string().as_bytes()),
            "input-fingerprint": self.input_fingerprint(),
        })
    }
    pub fn diagnostics(&self) -> Result<Option<Diagnostics>> {
        let enabled = self.data.pointer("/build/diagnostics")
            .map(|value| value.as_bool().ok_or("build.diagnostics must be a boolean"))
            .transpose()?.unwrap_or(false);
        let trace = self.data.pointer("/build/diagnostics-trace-bytes");
        let depth = self.data.pointer("/build/diagnostics-heap-backtrace-depth");
        if !enabled {
            if trace.is_some() || depth.is_some() {
                return Err("diagnostic recording options require build.diagnostics = true".into());
            }
            return Ok(None);
        }
        let trace = trace.unwrap_or_else(|| crate::schema::default_value("build.diagnostics-trace-bytes"));
        crate::schema::validate_field("build.diagnostics-trace-bytes", trace)?;
        let trace_bytes = trace.as_u64().unwrap();
        let heap_backtrace_depth = depth.map(|value| {
            crate::schema::validate_field("build.diagnostics-heap-backtrace-depth", value)?;
            Ok::<_, String>(value.as_u64().unwrap())
        }).transpose()?;
        Ok(Some(Diagnostics { trace_bytes, heap_backtrace_depth }))
    }

    pub fn validate_target(&self, os: &str) -> Result<()> {
        if self.diagnostics()?.is_some()
            && (os != "nuttx"
                || self.data.pointer("/build/protected-runtime") == Some(&json!(true)))
        {
            return Err("build.diagnostics requires flat NuttX".into());
        }
        if let Some(list) = self.data.get("target-os") {
            let list = list
                .as_array()
                .ok_or("target-os must be a nonempty array")?;
            if list.is_empty()
                || list.iter().any(|x| {
                    !x.as_str().is_some_and(|s| {
                        HOST_OS.contains(&s) || ["nuttx", "none", "emscripten"].contains(&s)
                    })
                })
            {
                return Err("target-os must be a nonempty array of supported OS names".into());
            }
            if !list.iter().any(|x| x == os) {
                return Err(format!("{} does not support target OS {os}", self.name()));
            }
        }
        let execution = match self.data.get("execution") {
            Some(value) => value.as_str().ok_or("execution must be a string")?,
            None => {
                if self.data.get("board").is_some() {
                    "nuttx"
                } else {
                    "any"
                }
            }
        };
        if !["any", "std", "nuttx", "core", "web"].contains(&execution)
            || (execution == "std" && !HOST_OS.contains(&os))
            || (execution == "nuttx" && os != "nuttx")
            || (execution == "core" && os != "none")
            || (execution == "web" && os != "emscripten")
        {
            return Err(format!(
                "execution {execution} does not support target OS {os}"
            ));
        }
        if self
            .data
            .pointer("/composition/mode")
            .and_then(Value::as_str)
            == Some("simulation")
            && (execution != "std" || !HOST_OS.contains(&os))
        {
            return Err(
                "simulation profiles require std execution on Linux, macOS, or Windows".into(),
            );
        }
        for (name, provider) in self.data["hal"].as_object().unwrap() {
            let p = provider.as_str().unwrap();
            let supported = match p {
                "none" | "mock" => true,
                "simulation" => ["imu", "gnss"].contains(&name.as_str()) && HOST_OS.contains(&os),
                _ => p == os && (HOST_OS.contains(&p) || p == "nuttx"),
            };
            if !supported {
                return Err(format!("{name}/{p} does not support target OS {os}"));
            }
        }
        Ok(())
    }
    pub(crate) fn validate_cargo_target(&self, target: &str, os: &str) -> Result<()> {
        self.validate_target(os)?;
        if let Some(configured) = self.data.get("target") {
            if configured.as_str() != Some(target) {
                return Err(format!(
                    "profile {} declares target {configured}, but Cargo selected {target}",
                    self.name()
                ));
            }
        }
        Ok(())
    }
    pub fn detector(&self) -> Result<Option<Detector>> {
        let Some(v) = self.data.get("detector") else {
            return Ok(None);
        };
        if v.as_object().is_some_and(|o| o.is_empty()) {
            return Ok(None);
        };
        if self.binding("detector") == "none" {
            return Err("detector configuration requires a detector HAL".into());
        }
        crate::schema::validate_field("detector", v)?;
        let model = v["model"].as_str().ok_or("detector.model is required")?;
        let sample_ms = v["sample-ms"].as_u64().ok_or("detector.sample-ms is required")?;
        let core = v["compute-core"].as_u64();
        if core.is_some() && (v["model"] != "pico" || self.binding("detector") != "nuttx") {
            return Err("invalid detector compute core".into());
        }
        Ok(Some(Detector {
            model: model.into(),
            sample_ms,
            compute_core: core,
        }))
    }
    /// TLS record storage is selected by the product's throughput budget.
    pub fn tls_record_bytes(&self) -> Result<usize> {
        let Some(value) = self.data.get("tls") else {
            return Ok(crate::schema::default_value("tls.record-bytes").as_u64().unwrap() as usize);
        };
        if self.binding("tls") == "none" {
            return Err("TLS record configuration requires a TLS HAL".into());
        }
        crate::schema::validate_field("tls", value)?;
        Ok(value["record-bytes"].as_u64().unwrap() as usize)
    }
    /// Select the higher-throughput GCM table for a product with sufficient memory.
    pub fn tls_large_gcm_table(&self) -> bool {
        self.data["tls"]["large-gcm-table"].as_bool().unwrap_or(false)
    }
    /// Resolution and bounded encoded-frame capacity selected by the camera profile.
    pub fn camera_stream_budget(&self) -> Result<(usize, usize, usize)> {
        let camera = &self.data["camera"];
        let read = |field: &str, default: usize| -> Result<usize> {
            match camera.get(field) {
                None => Ok(default),
                Some(value) => {
                    crate::schema::validate_field(&format!("camera.{field}"), value)?;
                    Ok(value.as_u64().unwrap() as usize)
                }
            }
        };
        let width = read("width", crate::schema::default_value("camera.width").as_u64().unwrap() as usize)?;
        let height = read("height", crate::schema::default_value("camera.height").as_u64().unwrap() as usize)?;
        let jpeg = read("jpeg-buffer-bytes", width * height * 2)?;
        Ok((width, height, jpeg))
    }
    fn pulse_paths(&self) -> Result<(&str, &str)> {
        let pulse = &self.data["pulse"];
        crate::schema::validate_field("pulse", pulse)?;
        let pwm_id = pulse["pwm"].as_str().ok_or("pulse.pwm requires a PWM resource")?;
        let input_id = pulse["input"].as_str().ok_or("pulse.input requires a GPIO resource")?;
        let pwm = &self.data["resources"][pwm_id];
        let input = &self.data["resources"][input_id];
        if pwm["kind"] != "pwm" || input["kind"] != "gpio-interrupt"
            || input["trigger"] != "rising" || !device(&pwm["device"]) || !device(&input["device"])
            || pwm["device"] == input["device"]
        {
            return Err("pulse requires distinct PWM output and rising-edge GPIO interrupt resources".into());
        }
        if input.get("readback-of").is_some_and(|output| output != pwm_id) {
            return Err("pulse.input reads back a different PWM resource".into());
        }
        Ok((pwm["device"].as_str().unwrap(), input["device"].as_str().unwrap()))
    }

    pub fn validate_resources(&self) -> Result<()> {
        self.detector()?;
        self.tls_record_bytes()?;
        self.camera_stream_budget()?;
        self.camera_sensor()?;
        if let Some(value) = self.data.get("settings") {
            let binding = self.binding("settings");
            if binding == "none" || crate::schema::validate_field("settings", value).is_err() {
                return Err("invalid persistent settings policy".into());
            }
            if value.get("write-quiescence").is_some() && binding != "nuttx" {
                return Err("flash write quiescence requires NuttX settings".into());
            }
            if value["credential-custody"] == "development-unprotected"
                && (binding != "nuttx" || self.data["hardware-protection"] == true)
            {
                return Err("unprotected credential storage requires an unprotected NuttX development profile".into());
            }
        }
        self.cellular_uart()?;
        if let Some(memory) = self.data.get("memory") {
            if self.binding("execution") != "nuttx"
                || crate::schema::validate_field("memory", memory).is_err()
                || self.data.pointer("/build/protected-runtime") == Some(&json!(true))
            {
                return Err("memory placement requires flat NuttX execution, a separate kernel heap, and the internal-kernel/external-user layout".into());
            }
        }
        if let Some(v) = self.data.get("scheduling") {
            if self.binding("execution") == "none"
                || crate::schema::validate_field("scheduling", v).is_err()
                || v["background"].as_u64() >= v["normal"].as_u64()
            {
                return Err(
                    "scheduling requires ordered bounded background and normal priorities".into(),
                );
            }
        } else if self.binding("execution") != "none" {
            return Err(
                "scheduling requires ordered bounded background and normal priorities".into(),
            );
        }
        if let Some(v) = self.data.get("console") {
            if self.binding("console") == "none"
                || crate::schema::validate_field("console", v).is_err()
                || !device(&v["device"])
            {
                return Err("invalid console device path".into());
            }
        } else if self.binding("console") != "none" {
            return Err("console requires one device".into());
        }
        if let Some(v) = self.data.get("led") {
            if self.binding("led") != "nuttx" || crate::schema::validate_field("led", v).is_err() {
                return Err("LED device configuration requires a valid NuttX device path".into());
            }
        }
        if self.binding("led") == "nuttx" {
            composition::native_path(&self.data, "led")?;
        }
        let pulse = &self.data["pulse"];
        if self.binding("pulse") == "nuttx" {
            self.pulse_paths()?;
        } else if !pulse.is_null() {
            return Err("pulse resource configuration requires its NuttX binding".into());
        }
        self.network_initialization()?;
        let boot_flash = self.binding("boot") == "nuttx" && self.data.get("mcuboot").is_some();
        if boot_flash && self.binding("flash") != "nuttx" {
            return Err("MCUboot update control requires the NuttX flash capability".into());
        }
        for &capability in NUTTX_ENDPOINTS {
            let field = if capability == "wifi" {
                "interface"
            } else {
                "device"
            };
            let value = &self.data[capability];
            if self.binding(capability) == "nuttx" {
                // MCUboot supplies its slot paths at runtime from the native
                // flash map. A separate data partition remains optional.
                if capability == "flash" && boot_flash && value.is_null() {
                    continue;
                }
                if value.is_null() {
                    return Err(format!("{capability} requires a valid profile {field}"));
                }
                crate::schema::validate_field(capability, value)?;
                let valid = if capability == "wifi" {
                    value[field].is_string()
                } else if composition::NATIVE_CAPABILITIES.contains(&capability) {
                    composition::native_path(&self.data, capability).is_ok()
                } else {
                    device(&value[field])
                };
                if !valid {
                    return Err(format!("{capability} requires a valid profile {field}"));
                }
                if capability == "audio" {
                    if composition::native_path(&self.data, capability)? != "/dev/audio/pcm_in0" {
                        return Err("audio requires the registered capture endpoint /dev/audio/pcm_in0".into());
                    }
                    self.audio_format()?;
                }
                if capability == "camera" && value["jpeg-encoding"] == "software-vector"
                    && (self.data["target"] != "xtensa-esp32s3-nuttx"
                        || self.binding("execution") != "nuttx")
                {
                    return Err("vector JPEG requires the ESP32-S3 execution HAL".into());
                }
            } else if capability == "camera" && self.binding(capability) == "mock" && !value.is_null() {
                crate::schema::validate_field("camera", value)?;
                if value["jpeg-encoding"] != "software" || ["device", "dma-buffer-memory", "dma-buffer-count"].iter().any(|key| value.get(*key).is_some()) {
                    return Err("mock camera configuration requires software JPEG and valid image budgets".into());
                }
            } else if !value.is_null() {
                return Err(format!("{capability} resource requires its NuttX binding"));
            }
        }
        let graph = self.composition()?;
        if self.binding("pulse") == "nuttx" {
            graph.as_ref().ok_or("pulse requires composition resources")?
                .validate_interrupt_available(
                    self.data["pulse"]["input"].as_str().expect("validated pulse input"),
                    "pulse.input",
                    &self.origins,
                )?;
        }
        if self.binding("gnss") == "nuttx" && graph.as_ref().and_then(Composition::gnss).is_none() {
            return Err("gnss requires device configuration".into());
        }
        Ok(())
    }
    fn cellular_uart(&self) -> Result<Option<&str>> {
        let value = &self.data["cellular"];
        if self.binding("cellular") != "nuttx" {
            if !value.is_null() {
                return Err("cellular UART requires its NuttX binding".into());
            }
            return Ok(None);
        }
        crate::schema::validate_field("cellular", value)?;
        let uart = value["uart"].as_str().expect("validated UART resource");
        let resource = &self.data["resources"][uart];
        let assigned = self.data["devices"].as_object().is_some_and(|devices| {
            devices.values().any(|device| {
                self.data["resources"][device["bus"].as_str().unwrap_or_default()]["device"]
                    == resource["device"]
            })
        });
        if assigned
            || resource["kind"] != "uart"
            || resource["baud"] != 115200
            || !device(&resource["device"])
        {
            return Err("cellular requires a dedicated 115200-baud BSP UART".into());
        }
        Ok(resource["device"].as_str())
    }

    pub fn watchdog_mode(&self) -> &str {
        self.data["watchdog"]["mode"]
            .as_str()
            .unwrap_or_else(|| crate::schema::default_value("watchdog.mode").as_str().unwrap())
    }

    pub fn display_interface(&self) -> &str {
        self.data["display"]["interface"].as_str().unwrap_or_else(|| {
            crate::schema::default_value("display.interface").as_str().unwrap()
        })
    }

    pub fn network_initialization(&self) -> Result<&str> {
        let Some(init) = self.data.get("init") else {
            return Ok(crate::schema::default_value("init.network").as_str().unwrap());
        };
        let n = init
            .get("network")
            .and_then(Value::as_str)
            .unwrap_or_else(|| crate::schema::default_value("init.network").as_str().unwrap());
        if !init.is_object()
            || init.get("network").is_some_and(|v| !v.is_string())
            || !["external", "on-acquire"].contains(&n)
        {
            return Err("invalid network initialization policy".into());
        }
        Ok(n)
    }
    pub fn wifi_exclusive_station(&self) -> bool {
        self.data["wifi"]["exclusive-station"].as_bool().unwrap_or_else(|| crate::schema::default_value("wifi.exclusive-station").as_bool().unwrap())
    }
    pub fn cpu_count(&self) -> Result<Option<u64>> {
        let Some(cpus) = self.data.get("cpus") else {
            return Ok(None);
        };
        if !integer(cpus, 1, 2) || self.data.get("board").is_none() {
            return Err("cpus requires a NuttX profile and one or two CPUs".into());
        }
        Ok(cpus.as_u64())
    }
    fn audio_format(&self) -> Result<(&str, Option<&str>)> {
        let audio = &self.data["audio"];
        let format = audio
            .get("format")
            .map(|value| value.as_str().ok_or("invalid audio.format"))
            .transpose()?
            .unwrap_or_else(|| crate::schema::default_value("audio.format").as_str().unwrap());
        let slot = audio
            .get("slot")
            .map(|value| value.as_str().ok_or("invalid audio.slot"))
            .transpose()?;
        match (format, slot) {
            ("stereo-pcm32", Some("left" | "right")) | ("mono-pcm16", None) => Ok((format, slot)),
            _ => Err("audio requires a left/right slot for stereo-pcm32 and no slot for mono-pcm16".into()),
        }
    }
    pub fn cargo_output(&self, root: &Path, capability: &str, os: &str) -> Result<Vec<String>> {
        if !CAPABILITIES.contains(&capability) {
            return Err(format!("unknown capability {capability}"));
        }
        self.validate_target(os)?;
        let mut output = vec![];
        let mut env =
            |name: &str, value: String| output.push(format!("cargo:rustc-env={name}={value}"));
        if capability == "camera" {
            let (width, height, jpeg) = self.camera_stream_budget()?;
            env("CAMERA_STREAM_WIDTH", width.to_string());
            env("CAMERA_STREAM_HEIGHT", height.to_string());
            env("CAMERA_JPEG_BUFFER_BYTES", jpeg.to_string());
        }
        match capability {
            "cellular" => {
                if let Some(uart) = self.cellular_uart()? {
                    env("CELLULAR_DEVICE", uart.into());
                }
            }
            "boot" if self.binding(capability) == "nuttx" && self.data.get("mcuboot").is_some() => {
                output.push("cargo:rustc-cfg=boot_update_control".into());
            }
            "settings" => {
                env("SETTINGS_WRITE_QUIESCENCE", self.data["settings"]["write-quiescence"].as_str().unwrap_or("radio").into());
                env("SETTINGS_CREDENTIAL_CUSTODY", self.data["settings"]["credential-custody"].as_str().unwrap_or("protected").into());
            }
            "tls" => {
                env("TLS_RECORD_BYTES", self.tls_record_bytes()?.to_string());

            }
            "detector" => {
                if let Some(c) = self.detector()? {
                    if let Some(core) = c.compute_core {
                        env("DETECTOR_COMPUTE_CORE", core.to_string())
                    }
                }
            }
            "wifi" if self.binding(capability) == "nuttx" => {
                env("WIFI_INITIALIZATION", self.network_initialization()?.into());
                env(
                    "WIFI_EXCLUSIVE_STATION",
                    self.wifi_exclusive_station().to_string(),
                );
                env(
                    "WIFI_INTERFACE",
                    self.data["wifi"]["interface"]
                        .as_str()
                        .ok_or("missing wifi interface")?
                        .into(),
                );
            }
            "flash" if self.binding("flash") == "nuttx"
                && self.binding("boot") == "nuttx"
                && self.data.get("mcuboot").is_some()
                && self.data["flash"].is_null() => {}
            "watchdog" | "rtc" | "flash"
                if self.binding(capability) == "nuttx" =>
            {
                env(
                    &format!("{}_DEVICE", capability.to_uppercase()),
                    self.data[capability]["device"]
                        .as_str()
                        .ok_or("missing device path")?
                        .into(),
                );
                if capability == "watchdog" {
                    env("WATCHDOG_MODE", self.watchdog_mode().into());
                }
            }
            "console" if self.binding(capability) != "none" => env(
                "CONSOLE_DEVICE",
                self.data["console"]["device"].as_str().unwrap().into(),
            ),
            capability
                if composition::NATIVE_CAPABILITIES.contains(&capability)
                    && self.binding(capability) == "nuttx" =>
            {
                let variable = if capability == "led" {
                    "NXRS_USERLED_PATH".into()
                } else {
                    format!("{}_DEVICE", capability.to_uppercase())
                };
                env(&variable, composition::native_path(&self.data, capability)?);
                if capability == "camera" {
                    env(
                        "CAMERA_DMA_MEMORY",
                        self.data["camera"]["dma-buffer-memory"]
                            .as_str()
                            .unwrap_or("user")
                            .into(),
                    );
                    env(
                        "CAMERA_DMA_BUFFER_COUNT",
                        self.data["camera"]["dma-buffer-count"]
                            .as_u64()
                            .unwrap_or(2)
                            .to_string(),
                    );
                }
                if capability == "button" {
                    env(
                        "BUTTON_INDEX",
                        self.data["button"]["index"]
                            .as_u64()
                            .ok_or("missing button index")?
                            .to_string(),
                    );
                }
                if capability == "audio" {
                    let (format, slot) = self.audio_format()?;
                    env("AUDIO_FORMAT", format.into());
                    if let Some(slot) = slot {
                        env("AUDIO_SLOT", slot.into());
                    }
                }
            }
            "pulse" if self.binding(capability) == "nuttx" => {
                let (pwm, input) = self.pulse_paths()?;
                env("NXRS_PULSE_PWM_DEVICE", pwm.into());
                env("NXRS_PULSE_INPUT_DEVICE", input.into());
            }
            "execution" if self.binding(capability) != "none" => {
                if self.data.get("memory").is_some() {
                    env("EXECUTION_SPLIT_HEAP", "internal-kernel".into());
                }
                for key in ["background", "normal"] {
                    env(
                        &format!("EXECUTION_{}_PRIORITY", key.to_uppercase()),
                        self.data["scheduling"][key].to_string(),
                    )
                }
            }
            _ => {}
        }
        output.extend(
            self.watch_paths()
                .map(|p| format!("cargo:rerun-if-changed={}", p.display())),
        );
        let mut manifests: BTreeSet<PathBuf> = self.data["hal"]
            .as_object()
            .unwrap()
            .keys()
            .map(|name| capability_directory(root, name).map(|path| path.join("Cargo.toml")))
            .collect::<Result<_>>()?;
        manifests.insert(capability_directory(root, capability)?.join("Cargo.toml"));
        output.extend(
            manifests
                .iter()
                .map(|p| format!("cargo:rerun-if-changed={}", p.display())),
        );
        let provider = self.binding(capability);
        if provider != "none" {
            output.push(format!("cargo:rustc-cfg=platform=\"{provider}\""));
        }
        if capability == "display" && provider == "nuttx" {
            output.push("cargo:rustc-check-cfg=cfg(display_interface, values(\"lcddev\", \"ili9342c-spi\"))".into());
            output.push(format!("cargo:rustc-cfg=display_interface=\"{}\"", self.display_interface()));
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn memory_placement_requires_the_declared_nuttx_split() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-microduck").unwrap();
        assert!(profile.validate_resources().is_ok());

        let mut wrong_region = profile.clone();
        wrong_region.data["memory"]["user"] = json!("internal");
        assert!(wrong_region.validate_resources().unwrap_err().contains("memory placement"));

        let mut protected = profile;
        protected.data["build"]["protected-runtime"] = json!(true);
        assert!(protected.validate_resources().unwrap_err().contains("memory placement"));
    }

    #[test]
    fn authored_profile_typos_fail_before_inheritance_and_allow_explicit_metadata() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temporary.0;
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::create_dir_all(root.join("tests/profiles")).unwrap();
        let base = root.join("tests/profiles/base.toml");
        fs::write(root.join("tests/profiles/child.toml"), "extends='base'\n[build]\nsize-optimized=true\n").unwrap();
        for (source, field) in [
            ("nuttx-confg='native.conf'\n", "nuttx-confg"),
            ("[buid]\nsize-optimized=true\n", "buid"),
            ("[build]\nsize_optimized=true\n", "build.size_optimized"),
            ("[build]\nsize-optimized='true'\n", "build.size-optimized"),
            ("[kconfig]\nenabel=['NET']\n", "kconfig.enabel"),
            ("[kconfig-add]\nenabel=['NET']\n", "kconfig-add"),
            ("[kconfig.require]\nNET=true\n", "kconfig.require"),
            ("[kconfig.values]\nCONFIG_NET=true\n", "kconfig.values.CONFIG_NET"),
            ("[kconfig.values]\nNET=['y']\n", "kconfig.values.NET"),
        ] {
            fs::write(&base, source).unwrap();
            let error = Profile::resolve(root, "child").unwrap_err();
            assert!(error.contains(field) && error.contains("base.toml"), "{error}");
        }
        fs::write(&base, "[metadata.product]\nrevision='A'\n[build]\nsize-optimized=false\n").unwrap();
        let profile = Profile::resolve(root, "child").unwrap();
        assert_eq!(profile.data["metadata"]["product"]["revision"], "A");
        assert_eq!(profile.data["build"]["size-optimized"], true);
    }

    #[test]
    fn cpu_selection_does_not_need_native_assignments() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::create_dir_all(root.join("tests/profiles")).unwrap();
        fs::write(root.join("tests/profiles/board.toml"), "board='test:nsh'\ncpus=2\n[kconfig.values]\nPORT=1234\n").unwrap();
        let profile = Profile::resolve(root, "board").unwrap();
        assert_eq!(profile.cpu_count().unwrap(), Some(2));
        assert_eq!(profile.data["kconfig"]["values"]["PORT"], "1234");
    }

    #[test]
    fn cargo_requests_merge_by_feature_across_profiles_and_overlays() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temporary.0;
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let dir = root.join("tests/profiles");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base.toml"), "[cargo]\ndefault-features=false\n[cargo.features]\nprobe=true\nextra=true\n").unwrap();
        fs::write(dir.join("child.toml"), "extends='base'\n[cargo.features]\nextra=false\n").unwrap();
        let overlay = dir.join("product.overlay.toml");
        fs::write(&overlay, "[cargo.features]\nextra=true\nprobe=false\n").unwrap();
        let profile = Profile::resolve_with_overlays(root, "child", std::slice::from_ref(&overlay)).unwrap();
        assert_eq!(profile.data["cargo"], json!({"default-features":false,"features":{"probe":false,"extra":true}}));
        assert_eq!(profile.source_of("cargo.features.probe"), Some(overlay.canonicalize().unwrap().as_path()));
        for invalid in ["[cargo.features]\nprobe='true'\n", "[cargo]\ndefault-features=1\n", "[cargo]\nunknown=true\n", "[cargo.features]\n'person-model'=true\n"] {
            fs::write(&overlay, invalid).unwrap();
            assert!(Profile::resolve_with_overlays(root, "child", std::slice::from_ref(&overlay)).is_err());
        }
    }

    #[test]
    fn profile_setting_sources_follow_whole_table_replacement() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temporary.0;
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::create_dir_all(root.join("tests/profiles")).unwrap();
        let base = root.join("tests/profiles/base.toml");
        let child = root.join("tests/profiles/child.toml");
        fs::write(&base, "[build]\nsize-optimized=true\ntrace-only-backtrace=true\n[init]\nstack-bytes=8192\n").unwrap();
        fs::write(&child, "extends='base'\n[build]\nsize-optimized=false\n").unwrap();
        let base = base.canonicalize().unwrap();
        let child = child.canonicalize().unwrap();
        let profile = Profile::resolve(root, "child").unwrap();
        assert_eq!(profile.source_of("build.size-optimized"), Some(child.as_path()));
        assert_eq!(profile.source_of("build.trace-only-backtrace"), None);
        assert_eq!(profile.source_of("init.stack-bytes"), Some(base.as_path()));
        let report = profile.json().unwrap();
        assert_eq!(report["setting-sources"]["init.stack-bytes"], json!(base));
    }

    #[test]
    fn kconfig_maps_merge_by_symbol_and_can_release_inherited_entries() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temporary.0.canonicalize().unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let profiles = root.join("tests/profiles");
        fs::create_dir_all(&profiles).unwrap();
        let base = profiles.join("base.toml");
        let child = profiles.join("child.toml");
        let overlay = profiles.join("radio.overlay.toml");
        fs::write(&base, "board='test:nsh'\n[kconfig.values]\nRAW_BINARY=true\nPORT=12\nOLD=true\nSMP=false\n").unwrap();
        fs::write(&child, "extends='base'\n[kconfig.values]\nPORT=13\nOLD='default'\nSMP='default'\n").unwrap();
        fs::write(&overlay, "[kconfig.values]\nPORT=14\nSYSLOG=true\nRAMLOG=true\n").unwrap();
        let profile = Profile::resolve_with_overlays(&root, "child", std::slice::from_ref(&overlay)).unwrap();
        assert_eq!(profile.data["kconfig"], json!({"values":{"RAW_BINARY":"y", "PORT":"14", "SYSLOG":"y", "RAMLOG":"y"}}));
        assert_eq!(profile.source_of("kconfig.values.RAW_BINARY"), Some(base.as_path()));
        assert_eq!(profile.source_of("kconfig.values.PORT"), Some(overlay.as_path()));
        assert_eq!(profile.source_of("kconfig.values.RAMLOG"), Some(overlay.as_path()));
        assert_eq!(profile.source_of("kconfig.values.OLD"), None);
        assert_eq!(profile.source_of("kconfig.values.SMP"), None);
    }

    #[test]
    fn explicit_overlay_can_add_console_settings_without_a_composition() {
        let repository = root();
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temporary.0.canonicalize().unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::create_dir_all(root.join("tests/profiles")).unwrap();
        fs::create_dir_all(root.join("hal/console")).unwrap();
        fs::write(
            root.join("hal/console/Cargo.toml"),
            fs::read(repository.join("hal/console/Cargo.toml")).unwrap(),
        )
        .unwrap();
        fs::write(
            root.join("tests/profiles/base.toml"),
            "board='test:nsh'\n[kconfig.values]\nRAW_BINARY=true\n",
        )
        .unwrap();
        let overlay = root.join("tests/profiles/pil.overlay.toml");
        fs::write(
            &overlay,
            "hal={console='nuttx'}\n[console]\ndevice='/dev/console'\n[kconfig.values]\nSYSLOG=true\n",
        )
        .unwrap();
        let overlay = overlay.canonicalize().unwrap();
        let profile = Profile::resolve_with_overlays(
            &root,
            "base",
            &[PathBuf::from("tests/profiles/pil.overlay.toml")],
        )
        .unwrap();
        assert_eq!(profile.binding("console"), "nuttx");
        assert_eq!(profile.data["console"]["device"], json!("/dev/console"));
        assert_eq!(
            profile.data["kconfig"]["values"],
            json!({"RAW_BINARY":"y", "SYSLOG":"y"})
        );
        assert_eq!(profile.source_of("hal.console"), Some(overlay.as_path()));
        assert_eq!(profile.source_of("console.device"), Some(overlay.as_path()));
        assert_eq!(profile.source_of("kconfig.values.SYSLOG"), Some(overlay.as_path()));
        let report = profile.json().unwrap();
        assert_eq!(report["setting-sources"]["kconfig.values.SYSLOG"], json!(overlay));

        fs::write(&overlay, "hal={execution='linux'}\n").unwrap();
        let error = Profile::resolve_with_overlays(
            &root,
            "base",
            &[PathBuf::from("tests/profiles/pil.overlay.toml")],
        )
        .unwrap_err();
        assert!(error.contains("hal.execution"), "{error}");

        fs::write(
            root.join("tests/profiles/bound.toml"),
            "hal={console='nuttx'}\n[console]\ndevice='/dev/console'\n",
        )
        .unwrap();
        fs::write(&overlay, "hal={console='nuttx'}\n").unwrap();
        let error = Profile::resolve_with_overlays(
            &root,
            "bound",
            &[PathBuf::from("tests/profiles/pil.overlay.toml")],
        )
        .unwrap_err();
        assert!(error.contains("hal.console"), "{error}");
    }

    #[test]
    fn nested_platform_leaves_preserve_unique_board_and_profile_names() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temporary.0;
        let board = root.join("platform/nuttx/esp32s3/board");
        fs::create_dir_all(board.join("profiles")).unwrap();
        fs::create_dir_all(board.join("resources")).unwrap();
        fs::write(
            board.join("profile.toml"),
            "name='product'\nboard='native-board:nsh'\n",
        )
        .unwrap();
        fs::write(board.join("profiles/variant.toml"), "extends='product'\n").unwrap();
        let mapping = board.join("resources/native-board.toml");
        fs::write(&mapping, "[resources]\n").unwrap();
        let shared = board.parent().unwrap().join("resources");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("family-board.toml"), "[resources]\n").unwrap();

        assert_eq!(platform_default(root, "board").unwrap(), "product");
        assert_eq!(profile_names(root).unwrap(), ["product", "variant"]);
        assert_eq!(board_resources(root).unwrap()["native-board"], mapping);
        assert_eq!(board_resources(root).unwrap()["family-board"], shared.join("family-board.toml"));

        let other = root.join("platform/nuttx/rp2350/board");
        fs::create_dir_all(other.join("resources")).unwrap();
        fs::write(other.join("profile.toml"), "name='other'\n").unwrap();
        fs::write(other.join("resources/native-board.toml"), "[resources]\n").unwrap();
        assert!(platform_defaults(root)
            .unwrap_err()
            .contains("ambiguous platform directory name"));
        assert!(board_resources(root)
            .unwrap_err()
            .contains("ambiguous BSP resource mapping"));
    }

    #[test]
    fn native_config_reference_is_relative_to_its_declaring_profile() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temporary.0.canonicalize().unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let platform = root.join("platform/nuttx/esp32s3/board");
        let variants = platform.join("profiles");
        fs::create_dir_all(&variants).unwrap();
        let parent = platform.join("profile.toml");
        let parent_fragment = platform.join("native.conf");
        let child = variants.join("variant.toml");
        let child_fragment = variants.join("native.conf");
        fs::write(&parent, "name='board'\nboard='test:nsh'\nnuttx-config='native.conf'\n[kconfig.values]\nDEBUG_FEATURES=true\n").unwrap();
        fs::write(&parent_fragment, "CONFIG_DEBUG_ASSERTIONS=y\n").unwrap();
        fs::write(&child, "extends='board'\n").unwrap();
        let inherited = Profile::resolve(&root, "variant").unwrap();
        assert_eq!(inherited.native_config().unwrap().declared_in, parent);
        assert_eq!(inherited.native_config().unwrap().path, parent_fragment);
        assert!(inherited.source_paths().any(|path| path == &parent_fragment));
        fs::write(&parent_fragment, "# CONFIG_DEBUG_ASSERTIONS is not set\n").unwrap();
        let changed = Profile::resolve(&root, "variant").unwrap();
        assert_ne!(changed.input_fingerprint(), inherited.input_fingerprint());

        fs::write(&child, "extends='board'\nnuttx-config='native.conf'\n").unwrap();
        fs::write(&child_fragment, "# child override\n").unwrap();
        let replaced = Profile::resolve(&root, "variant").unwrap();
        assert_eq!(replaced.native_config().unwrap().declared_in, child);
        assert_eq!(replaced.native_config().unwrap().path, child_fragment);
        assert!(!replaced.source_paths().any(|path| path == &parent_fragment));
        assert_eq!(replaced.data["kconfig"], inherited.data["kconfig"]);
    }

    #[test]
    fn custom_board_inheritance_tracks_source_edits_additions_and_removals() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temporary.0.canonicalize().unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let platform = root.join("platform/example");
        let board = platform.join("board");
        for directory in ["configs/nsh", "include", "scripts", "src"] {
            fs::create_dir_all(board.join(directory)).unwrap();
        }
        fs::create_dir(platform.join("profiles")).unwrap();
        fs::write(
            platform.join("profile.toml"),
            "name='example'\nboard='example:nsh'\nboard-dir='board'\n",
        )
        .unwrap();
        fs::write(
            platform.join("profiles/variant.toml"),
            "extends='example'\n",
        )
        .unwrap();
        for (file, contents) in [
            ("Kconfig", "# board\n"),
            ("include/board.h", "#define BOARD 1\n"),
            ("scripts/Make.defs", "# make\n"),
            ("configs/nsh/defconfig", "CONFIG_ARCH_BOARD_CUSTOM=y\n"),
            ("src/board.c", "void board(void) {}\n"),
        ] {
            fs::write(board.join(file), contents).unwrap();
        }
        let initial = Profile::resolve(&root, "variant").unwrap();
        assert_eq!(initial.native_board().unwrap().directory, board);
        assert!(initial
            .source_paths()
            .any(|path| path == &board.join("src/board.c")));
        fs::write(
            board.join("src/board.c"),
            "void board(void) { initialize(); }\n",
        )
        .unwrap();
        assert!(initial.native_board().unwrap().verify().is_err());
        let edited = Profile::resolve(&root, "variant").unwrap();
        assert_ne!(initial.input_fingerprint(), edited.input_fingerprint());
        fs::write(board.join("src/extra.h"), "#define DEVICE 1\n").unwrap();
        assert!(edited.native_board().unwrap().verify().is_err());
        let added = Profile::resolve(&root, "variant").unwrap();
        assert_ne!(edited.input_fingerprint(), added.input_fingerprint());
        fs::remove_file(board.join("src/extra.h")).unwrap();
        assert!(added.native_board().unwrap().verify().is_err());
        assert_eq!(
            edited.input_fingerprint(),
            Profile::resolve(&root, "variant")
                .unwrap()
                .input_fingerprint()
        );
        fs::remove_file(board.join("configs/nsh/defconfig")).unwrap();
        assert!(Profile::resolve(&root, "variant")
            .unwrap_err()
            .contains("configs/nsh/defconfig"));
    }

    #[cfg(unix)]
    #[test]
    fn custom_board_rejects_linked_sources() {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let board = temporary.0.join("board");
        fs::create_dir(&board).unwrap();
        fs::write(temporary.0.join("outside.h"), "outside\n").unwrap();
        std::os::unix::fs::symlink(temporary.0.join("outside.h"), board.join("header.h")).unwrap();
        assert!(NativeBoard::inventory(&board)
            .unwrap_err()
            .contains("symlink"));
    }
    #[test]
    fn stamp_uses_its_own_bsp_uart_at_the_fixed_modem_baud() {
        let root = root();
        for name in ["m5stack-cores3-stamp-catm", "esp32s3-qemu-tracker"] {
            let mut profile = Profile::resolve(&root, name).unwrap();
            assert_eq!(profile.cellular_uart().unwrap(), Some("/dev/ttyS2"));
            assert_eq!(
                profile.data["resources"]["receiver_uart"]["device"],
                "/dev/ttyS1"
            );
            profile.data["resources"]["modem_uart"]["device"] = json!("/dev/ttyS1");
            assert!(profile.cellular_uart().is_err());
            profile.data["resources"]["modem_uart"]["device"] = json!("/dev/ttyS2");
            profile.data["resources"]["modem_uart"]["baud"] = json!(9600);
            assert!(profile.cellular_uart().is_err());
        }
    }

    #[test]
    fn microphone_profile_validates_native_format_slot_and_endpoint() {
        let root = root();
        let mut profile = Profile::resolve(&root, "esp32s3-camera-microphone").unwrap();
        let output = profile.cargo_output(&root, "audio", "nuttx").unwrap();
        assert!(output.iter().any(|line| line == "cargo:rustc-env=AUDIO_DEVICE=/dev/audio/pcm_in0"));
        assert!(output.iter().any(|line| line == "cargo:rustc-env=AUDIO_FORMAT=stereo-pcm32"));
        assert!(output.iter().any(|line| line == "cargo:rustc-env=AUDIO_SLOT=left"));
        assert!(profile.data["audio"].get("format").is_none());

        for invalid in [json!("center"), json!(false)] {
            profile.data["audio"]["slot"] = invalid;
            assert!(profile.validate_resources().is_err());
            assert!(profile.cargo_output(&root, "audio", "nuttx").is_err());
        }
        profile.data["audio"].as_object_mut().unwrap().remove("slot");
        assert!(profile.validate_resources().is_err());
        assert!(profile.cargo_output(&root, "audio", "nuttx").is_err());
        profile.data["audio"]["slot"] = json!("right");
        profile.data["audio"]["format"] = json!("stereo-pcm32");
        assert!(profile.validate_resources().is_ok());
        assert!(profile.cargo_output(&root, "audio", "nuttx").unwrap().contains(&"cargo:rustc-env=AUDIO_SLOT=right".into()));

        for invalid in [json!("floating-point"), json!(true), json!("mono-pcm16")] {
            profile.data["audio"]["format"] = invalid;
            assert!(profile.validate_resources().is_err());
            assert!(profile.cargo_output(&root, "audio", "nuttx").is_err());
        }
        profile.data["audio"].as_object_mut().unwrap().remove("slot");
        assert!(profile.validate_resources().is_ok());
        let mono = profile.cargo_output(&root, "audio", "nuttx").unwrap();
        assert!(mono.contains(&"cargo:rustc-env=AUDIO_FORMAT=mono-pcm16".into()));
        assert!(!mono.iter().any(|line| line.starts_with("cargo:rustc-env=AUDIO_SLOT=")));
        profile.data["audio"]["slot"] = json!(false);
        assert!(profile.validate_resources().is_err());
        assert!(profile.cargo_output(&root, "audio", "nuttx").is_err());
        profile.data["audio"].as_object_mut().unwrap().remove("slot");
        profile.data["audio"]["device"] = json!("/dev/audio/pcm_in1");
        assert!(profile.validate_resources().is_err());
    }

    #[test]
    fn camera_pil_profiles_select_bounded_image_and_transport_storage() {
        let root = root();
        let product = Profile::resolve(&root, "m5stack-cores3-camera").unwrap();
        assert_eq!(product.camera_stream_budget().unwrap(), (320, 240, 153600));
        let mut pico = Profile::resolve(&root, "pico2w-camera-pil").unwrap();
        assert_eq!(pico.camera_stream_budget().unwrap(), (160, 120, 16384));
        assert_eq!(pico.binding("camera"), "mock");
        assert_eq!(pico.binding("detector"), "none");
        assert!(pico.cargo_output(&root, "camera", "nuttx").unwrap().contains(&"cargo:rustc-env=CAMERA_JPEG_BUFFER_BYTES=16384".into()));
        assert!(!pico.cargo_output(&root, "tls", "nuttx").unwrap().iter().any(|line| line.contains("TLS_WORKER_STACK_BYTES")));
        pico.data["camera"]["width"] = json!(159);
        assert!(pico.validate_resources().is_err());
        pico.data["camera"]["width"] = json!(160);
        pico.data["tls"]["worker-stack-bytes"] = json!(4096);
        assert!(pico.validate_resources().is_err());
    }

    #[test]
    fn native_camera_sensor_selection_is_independent_of_capture_pins() {
        let root = root();
        let mut profile = Profile::resolve(&root, "m5stack-cams3-5mp").unwrap();
        assert_eq!(profile.camera_sensor().unwrap(), Some(("py260", "Py260", 100000)));
        assert_eq!(profile.driver_features("camera").unwrap(),
            BTreeSet::from(["camera-sensor".into(), "py260".into()]));
        let mut native = Profile::resolve(&root, "esp32s3-camera").unwrap();
        assert!(native.camera_sensor().unwrap().is_none());
        assert!(native.driver_features("camera").unwrap().is_empty());
        // A sensor binding is validated independently of the native DVP route.
        profile.data["camera"]["sensor"] = json!("unknown,sensor");
        assert!(profile.validate_resources().is_err());
        native.data["camera"]["sensor"] = json!("mega,py260");
        assert_eq!(native.camera_sensor().unwrap(), Some(("py260", "Py260", 100000)));
    }

    #[test]
    fn camera_encoding_is_explicit_and_validated() {
        let root = root();
        let mut profile = Profile::resolve(&root, "m5stack-cores3-camera-hardware").unwrap();
        assert_eq!(profile.data["camera"]["jpeg-encoding"], "software-vector");
        assert_eq!(profile.data["camera"]["dma-buffer-memory"], "user");
        assert_eq!(profile.data["camera"]["dma-buffer-count"], 3);
        let output = profile.cargo_output(&root, "camera", "nuttx").unwrap();
        assert!(output.contains(&"cargo:rustc-env=CAMERA_DMA_MEMORY=user".to_owned()));
        assert!(output.contains(&"cargo:rustc-env=CAMERA_DMA_BUFFER_COUNT=3".to_owned()));
        profile.data["camera"]["dma-buffer-count"] = json!(0);
        assert!(profile.validate_resources().is_err());
        profile.data["camera"]["dma-buffer-count"] = json!(4);
        assert!(profile.validate_resources().is_err());
        profile.data["camera"]["dma-buffer-count"] = json!(1);
        profile.data["camera"]["dma-buffer-memory"] = json!("invalid");
        assert!(profile.validate_resources().is_err());
        profile.data["camera"]["dma-buffer-memory"] = json!("internal");
        profile.data["camera"]["jpeg-encoding"] = json!("native");
        assert!(profile.validate_resources().is_ok());
        profile.data["camera"]["jpeg-encoding"] = json!("invalid");
        assert!(profile.validate_resources().is_err());
    }

    #[test]
    fn tls_record_budget_is_profile_owned() {
        let root = root();
        let mut camera = Profile::resolve(&root, "m5stack-cores3-camera").unwrap();
        let fixture = Profile::resolve(&root, "cores3-camera-qualification").unwrap();
        let tracker = Profile::resolve(&root, "m5stack-cores3-dual-imu").unwrap();
        assert_eq!(camera.tls_record_bytes().unwrap(), 8192);
        assert_eq!(fixture.tls_record_bytes().unwrap(), 8192);
        assert_eq!(tracker.tls_record_bytes().unwrap(), 4096);
        let mut cams3 = Profile::resolve(&root, "m5stack-cams3-5mp").unwrap();
        assert_eq!(cams3.tls_record_bytes().unwrap(), 8192);
        assert!(cams3.tls_large_gcm_table());
        assert!(!camera.tls_large_gcm_table());
        assert!(!tracker.tls_large_gcm_table());
        cams3.data["tls"]["large-gcm-table"] = json!("true");
        assert!(cams3.validate_resources().is_err());
        assert!(camera.cargo_output(&root, "tls", "nuttx").unwrap()
            .contains(&"cargo:rustc-env=TLS_RECORD_BYTES=8192".to_owned()));
        camera.data["tls"]["record-bytes"] = json!(16384);
        assert!(camera.validate_resources().is_err());
    }

    #[test]
    fn credential_custody_defaults_to_protected_and_development_is_explicit() {
        let root = root();
        for (name, os, expected) in [
            ("esp32s3-camera-stream-startup", "nuttx", "development-unprotected"),
            ("m5stack-cores3-camera", "nuttx", "development-unprotected"),
            ("pico2w-camera-pil", "nuttx", "development-unprotected"),
            ("macos-credentials", "macos", "protected"),
            ("esp32s3-camera-stream-protected-build", "nuttx", "protected"),
        ] {
            let mut profile = Profile::resolve(&root, name).unwrap();
            assert!(profile.cargo_output(&root, "settings", os).unwrap().contains(
                &format!("cargo:rustc-env=SETTINGS_CREDENTIAL_CUSTODY={expected}")
            ));
            if expected == "development-unprotected" {
                profile.data["hardware-protection"] = json!(true);
                assert!(profile.validate_resources().unwrap_err().contains("unprotected credential storage"));
            }
            if os == "macos" {
                profile.data["settings"] = json!({"credential-custody": "protected"});
                assert!(profile.validate_resources().is_ok());
                profile.data["settings"]["credential-custody"] = json!("development-unprotected");
                assert!(profile.validate_resources().unwrap_err().contains("unprotected credential storage"));
            }
        }
    }

    #[test]
    fn wifi_station_exclusivity_is_explicit_and_boolean() {
        let root = root();
        for (name, exclusive) in [
            ("esp32s3-camera-stream-startup", true),
            ("esp32s3-camera-stream-ssh", false),
            ("esp32s3-wifi", false),
        ] {
            let mut profile = Profile::resolve(&root, name).unwrap();
            assert_eq!(profile.wifi_exclusive_station(), exclusive);
            assert!(
                profile
                    .cargo_output(&root, "wifi", "nuttx")
                    .unwrap()
                    .contains(&format!(
                        "cargo:rustc-env=WIFI_EXCLUSIVE_STATION={exclusive}"
                    ))
            );
            profile.data["wifi"]["exclusive-station"] = json!("true");
            assert!(profile.validate_resources().is_err());
        }
    }

    #[test]
    fn signed_boot_uses_the_flash_capability_without_a_data_partition() {
        let root = root();
        let mut profile = Profile::resolve(&root, "m5stack-cores3-tracker-fota").unwrap();
        assert_eq!(profile.binding("flash"), "nuttx");
        let direct = Profile::resolve(&root, "m5stack-cores3-dual-imu").unwrap();
        assert_eq!(direct.binding("boot"), "nuttx");
        assert!(!direct.cargo_output(&root, "boot", "nuttx").unwrap()
            .contains(&"cargo:rustc-cfg=boot_update_control".into()));
        assert!(profile.cargo_output(&root, "boot", "nuttx").unwrap()
            .contains(&"cargo:rustc-cfg=boot_update_control".into()));
        assert!(profile.data["flash"].is_null());
        assert!(profile.cargo_output(&root, "flash", "nuttx").unwrap().iter()
            .all(|line| !line.contains("FLASH_DEVICE=")));
        profile.data["hal"]["flash"] = json!("none");
        assert!(profile.validate_resources().is_err());
    }

    #[test]
    fn registered_endpoints_are_explicit_validated_profile_inputs() {
        let root = root();
        let base = Profile::resolve(&root, "esp32s3-camera-stream-startup").unwrap();
        for (capability, field, environment, value) in [
            ("camera", "device", "CAMERA_DEVICE", "/dev/video1"),
            ("watchdog", "device", "WATCHDOG_DEVICE", "/dev/watchdog0"),
            ("wifi", "interface", "WIFI_INTERFACE", "wlan1"),
            ("rtc", "device", "RTC_DEVICE", "/dev/rtc0"),
            ("flash", "device", "FLASH_DEVICE", "/dev/mtdblock0"),
            ("display", "device", "DISPLAY_DEVICE", "/dev/spi2"),
            ("touch", "device", "TOUCH_DEVICE", "/dev/input0"),
        ] {
            let mut profile = base.clone();
            profile.data["hal"][capability] = json!("nuttx");
            profile.data[capability][field] = json!(value);
            profile.validate_resources().unwrap();
            assert!(profile
                .cargo_output(&root, capability, "nuttx")
                .unwrap()
                .contains(&format!("cargo:rustc-env={environment}={value}")));
            for invalid in [json!(null), json!(""), json!("../bad\nvalue")] {
                profile.data[capability][field] = invalid;
                assert!(profile.validate_resources().is_err());
            }
        }
        let mut profile = base;
        assert_eq!(profile.watchdog_mode(), "inherited");
        profile.data["watchdog"]["mode"] = json!("runtime");
        profile.validate_resources().unwrap();
        assert!(profile
            .cargo_output(&root, "watchdog", "nuttx")
            .unwrap()
            .contains(&"cargo:rustc-env=WATCHDOG_MODE=runtime".into()));
        profile.data["watchdog"]["mode"] = json!("auto");
        assert!(profile.validate_resources().is_err());
    }

    #[test]
    fn button_profile_admits_one_registered_index() {
        let root = root();
        let mut profile = Profile::resolve(&root, "nrf5340-dk-buttons").unwrap();
        let output = profile.cargo_output(&root, "button", "nuttx").unwrap();
        assert!(output.contains(&"cargo:rustc-env=BUTTON_DEVICE=/dev/buttons".into()));
        assert!(output.contains(&"cargo:rustc-env=BUTTON_INDEX=0".into()));
        for invalid in [json!(-1), json!(32), json!("0"), Value::Null] {
            profile.data["button"]["index"] = invalid;
            assert!(profile.validate_resources().is_err());
        }
    }

    #[test]
    fn disabling_a_nuttx_provider_drops_its_inherited_endpoint() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let profiles = root.join("tests/profiles");
        let wifi = root.join("hal/wifi");
        fs::create_dir_all(&profiles).unwrap();
        fs::create_dir_all(&wifi).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(
            wifi.join("Cargo.toml"),
            "[package]\nname='wifi'\n[package.metadata.nxrs]\nplatforms=['nuttx']\n",
        )
        .unwrap();
        fs::write(
            profiles.join("base.toml"),
            "[hal]\nwifi='nuttx'\n[wifi]\ninterface='wlan0'\n",
        )
        .unwrap();
        let child = profiles.join("offline.toml");
        let base = "extends='base'\n[hal]\nwifi='none'\n";
        fs::write(&child, base).unwrap();
        let offline = Profile::resolve(root, "offline").unwrap();
        assert_eq!(offline.binding("wifi"), "none");
        assert!(offline.data.get("wifi").is_none());
        fs::write(child, format!("{base}[wifi]\ninterface='wlan1'\n")).unwrap();
        assert!(Profile::resolve(root, "offline").is_err());
    }

    #[test]
    fn profiles_use_actual_os_and_reject_malformed_execution() {
        for (name, os) in [
            ("linux", "linux"),
            ("macos", "macos"),
            ("windows", "windows"),
            ("web", "emscripten"),
            ("esp32s3-radio", "nuttx"),
        ] {
            let mut p = Profile::resolve(&root(), name).unwrap();
            p.validate_target(os).unwrap();
            for bad in [json!(false), json!(42), json!({}), json!("unknown")] {
                p.data["execution"] = bad;
                assert!(p.validate_target(os).is_err());
            }
        }
        for name in ["std", "native", "../linux", "/tmp/linux", ""] {
            assert!(Profile::resolve(&root(), name).is_err());
        }
    }
    #[test]
    fn sensor_and_detector_resources_fail_closed() {
        let base = Profile::resolve(&root(), "m5stack-cores3-gnss").unwrap();
        for (cap, key, bad) in [
            ("gnss", "baud", json!(true)),
            ("gnss", "device", json!("/dev/../ttyS1")),
            ("imu", "address", json!(0x70)),
            ("imu", "frequency", json!(0)),
            ("imu", "irq-device", json!(false)),
            ("gnss", "stack-bytes", json!(3071)),
        ] {
            let mut p = base.clone();
            p.data[cap][key] = bad;
            assert!(p.validate_resources().is_err());
        }
        let base = Profile::resolve(&root(), "esp32s3-camera-stream").unwrap();
        for bad in [json!(-1), json!(32), json!(true)] {
            let mut p = base.clone();
            p.data["detector"]["compute-core"] = bad;
            assert!(p.detector().is_err());
        }
    }
    #[test]
    fn physical_sensor_cargo_output_only_selects_the_provider() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-gnss").unwrap();
        for capability in ["imu", "gnss"] {
            let output = profile.cargo_output(&root(), capability, "nuttx").unwrap();
            assert!(output.contains(&"cargo:rustc-cfg=platform=\"nuttx\"".into()));
            assert!(!output
                .iter()
                .any(|line| line.starts_with("cargo:rustc-env=")));
        }
    }
    #[test]
    fn native_profiles_emit_their_normalized_device_paths() {
        for (capability, name, variable, path) in [
            (
                "led",
                "esp32s3-userled",
                "NXRS_USERLED_PATH",
                "/dev/nxrs-userled",
            ),
            (
                "display",
                "m5stack-cores3-display",
                "DISPLAY_DEVICE",
                "/dev/spi2",
            ),
            (
                "touch",
                "m5stack-cores3-dual-imu",
                "TOUCH_DEVICE",
                "/dev/input0",
            ),
            (
                "audio",
                "esp32s3-camera-microphone",
                "AUDIO_DEVICE",
                "/dev/audio/pcm_in0",
            ),
            (
                "camera",
                "esp32s3-camera",
                "CAMERA_DEVICE",
                "/dev/video0",
            ),
        ] {
            let mut base = Profile::resolve(&root(), name).unwrap();
            let output = base.cargo_output(&root(), capability, "nuttx").unwrap();
            assert!(output.contains(&format!("cargo:rustc-env={variable}={path}")));
            base.data[capability]["device"] = json!(path.replacen("/dev/", "/dev//./", 1));
            assert_eq!(
                base.cargo_output(&root(), capability, "nuttx").unwrap(),
                output
            );
            for bad in [
                json!(false),
                json!("/dev/../endpoint"),
                json!("/tmp/endpoint"),
                json!("/dev//."),
            ] {
                let mut profile = base.clone();
                profile.data[capability]["device"] = bad;
                assert!(profile.validate_resources().is_err());
            }
            let mut missing = base.clone();
            missing.data.as_object_mut().unwrap().remove(capability);
            assert_eq!(missing.validate_resources().is_ok(), capability == "led");
            let mut wrong_provider = base;
            wrong_provider.data["hal"][capability] =
                json!(if capability == "led" { "mock" } else { "none" });
            assert!(wrong_provider.validate_resources().is_err());
        }
    }

    #[test]
    fn display_profile_selects_the_complete_device_interface() {
        let root = root();
        let mut profile = Profile::resolve(&root, "m5stack-cores3-display").unwrap();
        assert!(profile.cargo_output(&root, "display", "nuttx").unwrap()
            .contains(&"cargo:rustc-cfg=display_interface=\"ili9342c-spi\"".into()));
        profile.data["display"]["interface"] = json!("lcddev");
        profile.data["display"]["device"] = json!("/dev/lcd0");
        profile.validate_resources().unwrap();
        let output = profile.cargo_output(&root, "display", "nuttx").unwrap();
        assert!(output.contains(&"cargo:rustc-cfg=display_interface=\"lcddev\"".into()));
        assert!(output.contains(&"cargo:rustc-env=DISPLAY_DEVICE=/dev/lcd0".into()));
        profile.data["display"]["interface"] = json!("unknown");
        assert!(profile.validate_resources().is_err());
    }

    #[test]
    fn native_provider_switches_drop_inherited_paths_and_preserve_required_settings() {
        for (capability, provider, path, variable) in [
            ("led", "mock", "/dev/board-led", "NXRS_USERLED_PATH"),
            ("display", "none", "/dev/spi2", "DISPLAY_DEVICE"),
            ("touch", "none", "/dev/input0", "TOUCH_DEVICE"),
            ("camera", "none", "/dev/video0", "CAMERA_DEVICE"),
        ] {
            let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
            let root = &temp.0;
            let profiles = root.join("tests/profiles");
            let hal = root.join("hal").join(capability);
            fs::create_dir_all(&profiles).unwrap();
            fs::create_dir_all(&hal).unwrap();
            fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
            let platforms = if capability == "led" {
                "['nuttx','mock']"
            } else {
                "['nuttx']"
            };
            fs::write(hal.join("Cargo.toml"), format!(
                "[package]\nname='{capability}'\n[package.metadata.nxrs]\nplatforms={platforms}\n"
            )).unwrap();
            fs::write(
                profiles.join("base.toml"),
                format!("[hal]\n{capability}='nuttx'\n[{capability}]\ndevice='{path}'\n"),
            )
            .unwrap();
            let disabled = format!("extends='base'\n[hal]\n{capability}='{provider}'\n");
            fs::write(profiles.join("disabled.toml"), &disabled).unwrap();
            assert!(Profile::resolve(root, "disabled")
                .unwrap()
                .data
                .get(capability)
                .is_none());
            let native = format!("extends='disabled'\n[hal]\n{capability}='nuttx'\n");
            fs::write(profiles.join("restored.toml"), &native).unwrap();
            if capability != "led" {
                assert!(Profile::resolve(root, "restored")
                    .unwrap_err()
                    .contains(&format!("{capability} requires")));
                fs::write(
                    profiles.join("restored.toml"),
                    format!("{native}[{capability}]\ndevice='{path}'\n"),
                )
                .unwrap();
            }
            let native = Profile::resolve(root, "restored").unwrap();
            assert!(native.composition().unwrap().is_none());
            let expected = if capability == "led" {
                "/dev/userleds"
            } else {
                path
            };
            assert!(native
                .cargo_output(root, capability, "nuttx")
                .unwrap()
                .contains(&format!("cargo:rustc-env={variable}={expected}")));
            fs::write(
                profiles.join("disabled.toml"),
                format!("{disabled}[{capability}]\ndevice='{path}'\n"),
            )
            .unwrap();
            assert!(Profile::resolve(root, "disabled").is_err());
        }
    }

    #[test]
    fn pulse_profiles_supply_distinct_endpoints_without_a_worker_stack() {
        let root = root();
        for (name, pwm, input) in [
            ("esp32s3-peripherals", "/dev/pwm0", "/dev/gpio2"),
            ("pico2w-peripherals", "/dev/pwm7", "/dev/gpio14"),
            ("wroom-pulse", "/dev/pwm0", "/dev/gpio2"),
            ("pico2w-pulse", "/dev/pwm7", "/dev/gpio14"),
        ] {
            let profile = Profile::resolve(&root, name).unwrap();
            assert_eq!(profile.binding("pulse"), "nuttx");
            assert_eq!(
                profile.data["pulse"],
                json!({"pwm": "pwm", "input": "gpio"}),
            );
            assert_eq!(profile.pulse_paths().unwrap(), (pwm, input));
            assert_eq!(profile.data["resources"]["gpio"]["readback-of"], "pwm");
            let output = profile.cargo_output(&root, "pulse", "nuttx").unwrap();
            for expected in [
                format!("cargo:rustc-env=NXRS_PULSE_PWM_DEVICE={pwm}"),
                format!("cargo:rustc-env=NXRS_PULSE_INPUT_DEVICE={input}"),
                "cargo:rustc-cfg=platform=\"nuttx\"".into(),
            ] {
                assert!(output.contains(&expected), "{name}: missing {expected}");
            }
        }
        for (name, os) in [("mock", "linux"), ("esp32s3-qemu-pulse-mock", "nuttx")] {
            let profile = Profile::resolve(&root, name).unwrap();
            let output = profile.cargo_output(&root, "pulse", os).unwrap();
            assert!(output.contains(&"cargo:rustc-cfg=platform=\"mock\"".into()));
            assert!(!output
                .iter()
                .any(|line| line.starts_with("cargo:rustc-env=")));
        }
    }

    #[test]
    fn pulse_input_cannot_also_be_claimed_as_sensor_readiness() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let overlay = temp.0.join("sensor.toml");
        fs::write(&overlay, r#"
[hal]
imu = "nuttx"

[resources.sensor_bus]
binding = "i2c0"
frequency = 400000
kconfig = { ESP32S3_I2C0_SDAPIN = 8, ESP32S3_I2C0_SCLPIN = 9 }

[devices.imu]
compatible = "bosch,bmi270"
bus = "sensor_bus"
address = 0x68

[devices.imu.wake]
kind = "interrupt"
resource = "gpio"
"#).unwrap();
        let result = Profile::resolve_with_overlays(&root(), "wroom-pulse", &[overlay]);
        let error = result.err().expect("the shared interrupt claim must fail");
        assert!(error.contains("pulse.input") && error.contains("exclusive IRQ"), "{error}");
    }

    #[test]
    fn pulse_resources_reject_missing_invalid_and_mismatched_bindings() {
        let base = Profile::resolve(&root(), "pico2w-peripherals").unwrap();
        for field in ["pwm", "input"] {
            let mut profile = base.clone();
            profile.data["pulse"].as_object_mut().unwrap().remove(field);
            assert!(profile.validate_resources().is_err(), "missing {field}");
        }
        let mut missing = base.clone();
        missing.data.as_object_mut().unwrap().remove("pulse");
        assert!(missing.validate_resources().is_err());
        for field in ["pwm", "input"] {
            for invalid in [
                json!(null),
                json!(false),
                json!(""),
                json!("/tmp/pwm0"),
                json!("/dev/../pwm0"),
                json!("/dev/pwm0\ninvalid"),
            ] {
                let mut profile = base.clone();
                profile.data["pulse"][field] = invalid;
                assert!(profile.validate_resources().is_err(), "invalid {field}");
            }
        }
        let mut obsolete = base.clone();
        obsolete.data["pulse"]["stack-bytes"] = json!(8192);
        assert!(obsolete.validate_resources().is_err());
        let mut same_endpoint = base.clone();
        same_endpoint.data["pulse"]["input"] = base.data["pulse"]["pwm"].clone();
        assert!(same_endpoint.validate_resources().is_err());
        let mut unexpected = base.clone();
        unexpected.data["pulse"]["frequency"] = json!(25);
        assert!(unexpected.validate_resources().is_err());
        for provider in ["none", "mock", "linux"] {
            let mut profile = base.clone();
            profile.data["hal"]["pulse"] = json!(provider);
            assert!(profile.validate_resources().is_err());
        }
    }

    #[test]
    fn pulse_inheritance_removes_native_inputs_when_the_provider_changes() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = &temp.0;
        let profiles = root.join("tests/profiles");
        let pulse = root.join("hal/pulse");
        fs::create_dir_all(&profiles).unwrap();
        fs::create_dir_all(&pulse).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        fs::write(
            pulse.join("Cargo.toml"),
            "[package]\nname='pulse'\n[package.metadata.nxrs]\nplatforms=['nuttx','mock']\n",
        )
        .unwrap();
        let resources =
            "[pulse]\npwm='pwm'\ninput='gpio'\n";
        fs::write(
            profiles.join("base.toml"),
            format!("[hal]\npulse='nuttx'\n{resources}"),
        )
        .unwrap();
        for provider in ["none", "mock"] {
            let contents = format!("extends='base'\n[hal]\npulse='{provider}'\n");
            let child = profiles.join("child.toml");
            fs::write(&child, &contents).unwrap();
            let profile = Profile::resolve(root, "child").unwrap();
            assert_eq!(profile.binding("pulse"), provider);
            assert!(profile.data.get("pulse").is_none());
            fs::write(&child, format!("{contents}{resources}")).unwrap();
            assert!(Profile::resolve(root, "child").is_err());
        }
        fs::write(profiles.join("child.toml"), "[hal]\npulse='linux'\n").unwrap();
        assert!(Profile::resolve(root, "child")
            .unwrap_err()
            .contains("unsupported pulse implementation"));
    }

    #[test]
    fn every_tracked_profile_resolves() {
        let root = root();
        for name in ProfileFiles::read(&root).unwrap().paths.keys() {
            Profile::resolve(&root, name).unwrap();
        }
        for name in platform_defaults(&root).unwrap().values() {
            let default = Profile::resolve(&root, name).unwrap();
            assert!(default
                .sources
                .iter()
                .all(|path| path.starts_with(root.join("platform"))));
        }
    }

    #[test]
    fn simulation_profile_is_host_only_and_emits_only_provider_cfgs() {
        let root = root();
        let profile = Profile::resolve(&root, "simulation").unwrap();
        profile.validate_target("linux").unwrap();
        for os in ["nuttx", "none", "emscripten"] {
            assert!(profile.validate_target(os).is_err(), "{os}");
        }
        let imu = profile.cargo_output(&root, "imu", "linux").unwrap();
        assert!(imu.contains(&"cargo:rustc-cfg=platform=\"simulation\"".into()));
        assert!(!imu.contains(&"cargo:rustc-cfg=hal_enabled".into()));
        assert!(!imu.contains(&"cargo:rustc-cfg=hal_mock".into()));
        let gnss = profile.cargo_output(&root, "gnss", "linux").unwrap();
        assert!(gnss.contains(&"cargo:rustc-cfg=platform=\"simulation\"".into()));
        let absent = profile.cargo_output(&root, "camera", "linux").unwrap();
        assert!(!absent
            .iter()
            .any(|line| line.starts_with("cargo:rustc-cfg=")));
    }

    #[test]
    fn simulation_config_is_fixed_and_uses_typed_sources() {
        let root = root();
        let profile = Profile::resolve(&root, "simulation").unwrap();
        let temp =
            std::env::temp_dir().join(format!("nxrs-simulation-config-{}", std::process::id()));
        fs::create_dir_all(&temp).unwrap();
        crate::write_simulation_config(&profile, &temp).unwrap();
        assert_eq!(
            fs::read_to_string(temp.join("simulation_config.rs")).unwrap(),
            "const SIM_SEED: u64 = 274;\nconst SIM_SOURCES: &[simulation::Source] = &[simulation::Source::Imu, simulation::Source::Gnss];\n"
        );
        fs::remove_dir_all(temp).unwrap();
    }
    #[test]
    fn explicit_sdk_catalogs_track_catalog_bytes_without_scanning_other_hals() {
        let temp = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let workspace = temp.0.canonicalize().unwrap().join("Cargo.toml");
        let declarations = "[workspace.metadata.nxrs]\ndevice-catalogue='wiring/sensor'\n";
        fs::write(&workspace, declarations).unwrap();
        let directory = temp.0.join("wiring/sensor");
        fs::create_dir_all(&directory).unwrap();
        let driver = temp.0.join("driver");
        let unrelated = temp.0.join("other");
        fs::create_dir(&driver).unwrap();
        fs::create_dir(&unrelated).unwrap();
        fs::write(
            unrelated.join("Cargo.toml"),
            "[package]\nname='other-driver'\n[package.metadata.nxrs.device]\ncapability='gnss'\nstores-delay='invalid'\n",
        ).unwrap();
        fs::write(
            directory.join("Cargo.toml"),
            "[package]\nname='device'\nversion='0.1.0'\n\
             [features]\nimu=[]\ngnss=[]\n[package.metadata.nxrs]\ndevice-capabilities=['imu','gnss']\n\
             [target.'cfg(target_os = \"nuttx\")'.dependencies]\nfixture={package='fixture-driver',path='../../driver',optional=true}\nother={package='other-driver',path='../../other',optional=true}\n",
        )
        .unwrap();
        fs::write(
            driver.join("Cargo.toml"),
            "[package]\nname='fixture-driver'\n[package.metadata.nxrs]\nbindings=['bindings.toml']\n\
             [package.metadata.nxrs.device]\ncapability='imu'\n",
        )
        .unwrap();
        let catalog = "version=2\n[[binding]]\ncompatible='vendor,sensor'\nbus='i2c'\nimplementation='Sensor'\n";
        fs::write(driver.join("bindings.toml"), catalog).unwrap();
        let profile_path = temp.0.join("profile.toml");
        let profile_contents = "[hal]\nimu='none'\n";
        fs::write(&profile_path, profile_contents).unwrap();
        let mut profile =
            Profile::from_data(json!({"hal":{"imu":"none"}}), vec![profile_path.clone()]);
        assert!(profile.catalogs().package("imu").is_none());
        profile.load_catalogs(&temp.0).unwrap();
        assert_eq!(
            profile
                .catalogs()
                .source_paths()
                .collect::<BTreeSet<_>>()
                .len(),
            5
        );
        assert!(profile.catalogs().package("gnss").is_none());
        assert_eq!(profile.source_paths().collect::<BTreeSet<_>>().len(), 6);
        assert!(profile.source_paths().any(|path| path == &workspace));
        assert!(profile
            .source_paths()
            .any(|path| path.ends_with("bindings.toml")));
        assert_eq!(profile.json().unwrap()["sources"], json!([profile_path]));
        assert_eq!(
            profile.source_hashes().unwrap(),
            vec![json!({
                "path": profile_path,
                "sha256": hash_bytes(profile_contents.as_bytes()),
            })]
        );
        let initial = profile.input_fingerprint().unwrap();

        fs::write(
            driver.join("bindings.toml"),
            format!("{catalog}# first edit\n"),
        )
        .unwrap();
        let mut changed = profile.clone();
        changed.load_catalogs(&temp.0).unwrap();
        assert_ne!(changed.input_fingerprint().unwrap(), initial);
        assert_eq!(
            profile.catalogs().package("imu").unwrap().catalogs[0].contents,
            catalog
        );
        let first_fingerprint = changed.input_fingerprint().unwrap();
        fs::write(
            driver.join("bindings.toml"),
            format!("{catalog}# catalog edit\n"),
        )
        .unwrap();
        changed.load_catalogs(&temp.0).unwrap();
        assert_ne!(changed.input_fingerprint().unwrap(), first_fingerprint);
        assert_eq!(
            changed.catalogs().report()["imu"]["bindings"][0]["sha256"],
            hash_bytes(format!("{catalog}# catalog edit\n").as_bytes())
        );
        assert_eq!(
            changed.source_hashes().unwrap(),
            profile.source_hashes().unwrap()
        );
        assert_eq!(changed.json().unwrap()["sources"], json!([profile_path]));

        changed.data["hal"]["gnss"] = json!("none");
        assert!(changed
            .load_catalogs(&temp.0)
            .unwrap_err()
            .contains("driver other"));
        fs::write(
            &workspace,
            declarations.replace("wiring/sensor", "../sensor"),
        )
        .unwrap();
        let error = profile.load_catalogs(&temp.0).unwrap_err();
        assert!(error.contains("contained relative path"));
    }

    #[test]
    fn only_the_pps_profile_enables_the_gnss_gpio_feature() {
        let uart = Profile::resolve(&root(), "m5stack-cores3-gnss").unwrap();
        assert_eq!(uart.driver_features("gnss").unwrap(), BTreeSet::from(["ubx".into()]));

        let pps = Profile::resolve(&root(), "m5stack-cores3-dual-imu").unwrap();
        assert_eq!(
            pps.driver_features("gnss").unwrap(),
            BTreeSet::from(["gnss-pps".into(), "ubx".into()])
        );
        assert!(!pps.driver_features("imu").unwrap().contains("gnss-pps"));
        let generated = crate::configuration::render_instances(
            &pps.composition().unwrap().unwrap(),
            pps.catalogs(),
            "gnss",
        )
        .unwrap();
        assert!(generated.contains("pps = \"/dev/gpio10\""));
    }

    #[test]
    fn resource_feature_mappings_use_declared_package_features() {
        let profile = Profile::resolve(&root(), "m5stack-cores3-gnss").unwrap();
        let with_manifest = |replacements: &[(&str, &str)]| {
            let mut catalogs = Catalogs::default();
            for (capability, package) in profile.catalogs().packages() {
                let mut package = package.clone();
                for (from, to) in replacements {
                    package.manifest.contents = package.manifest.contents.replace(from, to);
                }
                catalogs.insert(capability, package).unwrap();
            }
            Profile::from_data_with_catalogs(profile.data.clone(), vec![], catalogs)
        };
        let renamed = with_manifest(&[
            ("i2c = \"i2c\"", "i2c = \"sensor-i2c\""),
            ("[features]", "[features]\nsensor-i2c = [\"i2c\"]"),
        ]);
        assert_eq!(
            renamed.driver_features("imu").unwrap(),
            BTreeSet::from(["bmi270".into(), "sensor-i2c".into()])
        );
        assert_eq!(
            renamed.driver_features("gnss").unwrap(),
            BTreeSet::from(["ubx".into()])
        );
        for (from, to, expected) in [
            (
                "i2c = \"i2c\"",
                "i22c = \"i2c\"",
                "unsupported resource kind",
            ),
            (
                "i2c = \"i2c\"",
                "i2c = \"missing\"",
                "declared Cargo feature",
            ),
            ("i2c = \"i2c\"", "i2c = 1", "resource-features"),
        ] {
            let error = with_manifest(&[(from, to)])
                .driver_features("imu")
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }
}
