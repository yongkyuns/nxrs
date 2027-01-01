//! Ask Cargo which production dependencies and features this build actually selects.
//!
//! `cargo tree` uses the selected package, features, target, compiler, and Cargo
//! configuration. Metadata supplies the app's dependency aliases and consumed
//! packages' diagnostic declarations; this module does not traverse manifests or
//! evaluate Cargo's cfg/feature language.
use crate::{profile::Profile, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// Cargo's package descriptions include version and source, not just a name.
    pub packages: Vec<String>,
    features: BTreeMap<String, BTreeSet<String>>,
    /// Profile features that were verified by Cargo and appended to the build.
    pub model_features: Vec<String>,
    pub driver_features: Vec<String>,
    pub capability_features: Vec<String>,
    pub diagnostic_features: Vec<String>,
}
impl Selection {
    pub fn json(&self) -> Value {
        json!({"status":"resolved","packages":self.packages,"package_features":self.features,"model_features":self.model_features,"driver_features":self.driver_features,"capability_features":self.capability_features,"diagnostic_features":self.diagnostic_features})
    }

    /// Symbols consumed by the final native link, after Rust's relocatable
    /// link has discarded unused sections. Only selected native resources
    /// may declare roots; the profile never contains linker syntax.
    pub fn native_link_roots(&self) -> Result<BTreeSet<String>> {
        let mut roots = BTreeSet::new();
        for (package, directory, features) in self.path_packages() {
            let manifest = nxrs_build_support::profile::manifest(&directory.join("Cargo.toml"))?;
            let metadata = &manifest["package"]["metadata"]["nxrs"];
            let Some(declared) = metadata.get("native-link-roots") else {
                continue;
            };
            let declarations = if let Some(table) = declared.as_object() {
                if !metadata["device-capabilities"].is_array() {
                    return Err(format!("{package}: feature-selected roots require a device catalogue"));
                }
                if table.keys().any(|feature| manifest["features"].get(feature).is_none()) {
                    return Err(format!("{package}: native link roots name an undeclared feature"));
                }
                table.iter().filter(|(feature, _)| features.contains(*feature))
                    .map(|(_, roots)| roots).collect::<Vec<_>>()
            } else {
                if metadata["kind"] != "native-resource" {
                    return Err(format!("{package}: native-link-roots requires a native resource"));
                }
                vec![declared]
            };
            for symbol in declarations.into_iter().map(|roots| {
                roots.as_array().ok_or_else(|| "native-link-roots must be an array".to_owned())
            }).collect::<Result<Vec<_>>>()?.into_iter().flatten() {
                let symbol = symbol.as_str().ok_or("native link root must be a symbol")?;
                let mut characters = symbol.bytes();
                if !characters.next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                    || !characters.all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return Err(format!("{package}: invalid native link root {symbol:?}"));
                }
                roots.insert(symbol.to_owned());
            }
        }
        Ok(roots)
    }

    pub fn path_packages(&self) -> impl Iterator<Item = (&str, &Path, &BTreeSet<String>)> {
        self.features.iter().filter_map(|(identity, features)| {
            Some((identity.as_str(), local_source(identity)?, features))
        })
    }
}

fn local_source(identity: &str) -> Option<&Path> {
    let (_, source) = identity.split_once(" (")?;
    let directory = Path::new(source.strip_suffix(')')?);
    directory.is_absolute().then_some(directory)
}

#[derive(Debug)]
struct Package {
    name: String,
    source: Option<PathBuf>,
    features: BTreeSet<String>,
    depth: usize,
}
impl Package {
    fn consumes(&self, catalogue: &nxrs_build_support::bindings::Package) -> bool {
        if self.name != catalogue.name
            || catalogue.consumer_feature.as_ref()
                .is_some_and(|feature| !self.features.contains(feature))
        {
            return false;
        }
        let Some(source) = &self.source else { return false; };
        let path = source.join("Cargo.toml");
        if path.canonicalize().is_ok_and(|path| path == catalogue.manifest.path) {
            return true;
        }
        // Detached SDK copies can omit dev dependencies. Require the catalogue
        // declaration to match; preparation subsequently validates the complete
        // driver and binding declarations against the resolved profile.
        let Ok(actual) = crate::profile::manifest(&path) else { return false; };
        let Ok(expected) = crate::profile::manifest(&catalogue.manifest.path) else { return false; };
        let metadata = &actual["package"]["metadata"]["nxrs"];
        metadata.is_object()
            && metadata == &expected["package"]["metadata"]["nxrs"]
            && catalogue.consumer_feature.as_ref().is_none_or(|feature| {
                metadata["device-capabilities"].as_array()
                    .is_some_and(|capabilities| capabilities.iter().any(|cap| cap == feature.as_str()))
            })
    }
}

type Graph = BTreeMap<String, Package>;

/// Resolve a fully configured production `cargo build` invocation, then append
/// the additive driver and model features Cargo verified for that invocation.
///
/// Call this after setting the actual compiler, target (including custom JSON),
/// configuration, user features, and default-feature selection. The build command
/// is unchanged on failure. SDK-free planning must leave this resolution pending.
pub fn resolve(build: &mut Command, profile: &Profile) -> Result<Selection> {
    // Prepare a complete proposal before changing the caller's command.
    let mut trial = Command::new(build.get_program());
    trial.args(build.get_args());
    if let Some(cwd) = build.get_current_dir() {
        trial.current_dir(cwd);
    }
    for (key, value) in build.get_envs() {
        if let Some(value) = value {
            trial.env(key, value);
        } else {
            trial.env_remove(key);
        }
    }
    let composed = profile.composition()?.is_some();
    // A successful feature trial is the graph for the updated command.
    let mut graph = Query::from_build(&trial)?.graph(&trial, None)?;
    if profile.playback().is_some() {
        for capability in ["imu", "gnss"] {
            let catalogue = profile
                .catalogs()
                .package(capability)
                .ok_or("playback requires a shared IMU/GNSS catalogue")?;
            if !graph.values().any(|package| package.consumes(catalogue)) {
                return Err("playback requires the product to consume both IMU and GNSS from its shared catalogue".into());
            }
        }
    }
    let mut capability_features = resolve_capability_features(&mut trial, profile, &mut graph)?;
    capability_features.extend(resolve_camera_encoding(&mut trial, profile, &mut graph)?);
    let mut driver_features = Vec::new();
    if composed || !profile.driver_features("camera")?.is_empty() {
        for (capability, catalogue) in profile.catalogs().packages() {
            if profile.binding(capability) != "nuttx" {
                continue;
            }
            let required = profile.driver_features(capability)?;
            for wanted in required {
                let packages: Vec<_> = graph
                    .iter()
                    .filter(|(_, p)| p.consumes(catalogue))
                    .collect();
                if packages.is_empty() {
                    if capability == "camera" {
                        return Err("native Rust sensor registration requires the camera device catalogue".into());
                    }
                    continue;
                }
                if packages.len() != 1 {
                    return Err(format!(
                        "multiple {} packages in the product graph",
                        catalogue.name
                    ));
                }
                let (identity, package) = packages[0];
                if package.features.contains(&wanted) {
                    continue;
                }
                let query = Query::from_build(&trial)?;
                let candidates = query.feature_candidates(&trial, package, &wanted)?;
                let mut selected = None;
                for candidate in candidates {
                    let resolved = query.graph(&trial, Some(&candidate))?;
                    if resolved
                        .get(identity)
                        .is_some_and(|p| p.features.contains(&wanted))
                    {
                        selected = Some((candidate, resolved));
                        break;
                    }
                }
                let (feature, resolved) = selected.ok_or_else(|| {
                    format!(
                        "{} requires {wanted}; declare {} as a direct catalogue dependency",
                        profile.name(),
                        catalogue.name
                    )
                })?;
                trial.args(["--features", &feature]);
                graph = resolved;
                driver_features.push(feature);
            }
        }
    }
    let model_features = resolve_model(&mut trial, profile, &mut graph)?;
    let diagnostic_features = resolve_diagnostics(&mut trial, profile, &mut graph)?;
    for (capability, catalogue) in profile.catalogs().packages() {
        let required = profile.driver_features(capability)?;
        if required.is_empty() {
            continue;
        }
        let consumed: Vec<_> = graph.values().filter(|p| p.consumes(catalogue)).collect();
        if consumed.len() > 1
            || consumed
                .first()
                .is_some_and(|p| !required.is_subset(&p.features))
        {
            return Err(format!(
                "combined feature selection does not satisfy {}",
                catalogue.name
            ));
        }
    }
    build.args(trial.get_args().skip(build.get_args().count()));
    Ok(Selection {
        packages: graph.keys().cloned().collect(),
        features: graph
            .into_iter()
            .map(|(identity, package)| (identity, package.features))
            .collect(),
        model_features,
        driver_features,
        capability_features,
        diagnostic_features,
    })
}

/// Select optional capability adapters only for packages already consumed by
/// the product and only when the profile binds that capability.
fn resolve_capability_features(
    build: &mut Command,
    profile: &Profile,
    graph: &mut Graph,
) -> Result<Vec<String>> {
    let mut selected = Vec::new();
    loop {
        let mut wanted = None;
        for (identity, package) in graph.iter() {
            let Some((_, source)) = identity.split_once(" (") else {
                continue;
            };
            let Some(source) = source.strip_suffix(')') else {
                continue;
            };
            let directory = Path::new(source);
            if !directory.is_absolute() {
                continue;
            }
            let manifest = nxrs_build_support::profile::manifest(&directory.join("Cargo.toml"))?;
            let Some(adapters) = manifest.pointer("/package/metadata/nxrs/profile-features") else {
                continue;
            };
            for (capability, feature) in adapters
                .as_object()
                .ok_or("profile-features must be a table")?
            {
                if !nxrs_build_support::profile::CAPABILITIES.contains(&capability.as_str()) {
                    return Err(format!("unknown capability {capability} in {identity}"));
                }
                let adapter = feature
                    .as_object()
                    .ok_or("profile adapter must be a table")?;
                let feature = adapter
                    .get("feature")
                    .and_then(Value::as_str)
                    .ok_or("profile adapter must name a feature")?;
                let consumer = adapter
                    .get("consumer-feature")
                    .and_then(Value::as_str)
                    .ok_or("profile adapter must name its consumer feature")?;
                for declared in [feature, consumer] {
                    if manifest
                        .pointer("/features")
                        .and_then(|features| features.get(declared))
                        .is_none()
                    {
                        return Err(format!("{identity} does not declare {declared}"));
                    }
                }
                let active = package.features.contains(feature);
                if !package.features.contains(consumer) {
                    if active {
                        return Err(format!(
                            "{identity}/{feature} requires its {consumer} consumer feature"
                        ));
                    }
                    continue;
                }
                if profile.binding(capability) == "none" {
                    if active {
                        return Err(format!(
                            "{identity}/{feature} requires a bound {capability} profile capability"
                        ));
                    }
                } else if !active && wanted.is_none() {
                    wanted = Some((identity.clone(), feature.to_owned()));
                }
            }
        }
        let Some((identity, feature)) = wanted else {
            return Ok(selected);
        };
        let query = Query::from_build(build)?;
        let mut resolved_feature = None;
        for candidate in query.feature_candidates(build, &graph[&identity], &feature)? {
            let resolved = query.graph(build, Some(&candidate))?;
            if resolved
                .get(&identity)
                .is_some_and(|p| p.features.contains(&feature))
            {
                resolved_feature = Some((candidate, resolved));
                break;
            }
        }
        let (candidate, resolved) = resolved_feature.ok_or_else(|| {
            format!("{} requires {feature} for {identity}; declare the adapter package as a direct dependency", profile.name())
        })?;
        build.args(["--features", &candidate]);
        *graph = resolved;
        selected.push(candidate);
    }
}

/// Owning packages declare their existing optional probes. Only consumed
/// packages participate; Cargo still resolves aliases and feature propagation.
/// A directly consumed catalogue can forward its probe through weak dependency
/// edges to selected HALs without making those HALs direct app dependencies.
fn resolve_diagnostics(
    build: &mut Command,
    profile: &Profile,
    graph: &mut Graph,
) -> Result<Vec<String>> {
    if profile.diagnostics()?.is_none() {
        return Ok(vec![]);
    }
    let mut selected = Vec::new();
    loop {
        let mut required = Vec::new();
        for (identity, package) in graph.iter() {
            let Some((_, source)) = identity.split_once(" (") else {
                continue;
            };
            let Some(source) = source.strip_suffix(')') else {
                continue;
            };
            let directory = Path::new(source);
            if !directory.is_absolute() {
                continue;
            }
            let manifest = nxrs_build_support::profile::manifest(&directory.join("Cargo.toml"))?;
            let Some(features) = manifest.pointer("/package/metadata/nxrs/diagnostic-features")
            else {
                continue;
            };
            for feature in features
                .as_array()
                .ok_or("package diagnostic-features must be an array")?
            {
                let feature = feature
                    .as_str()
                    .filter(|feature| *feature == "probe")
                    .ok_or("package diagnostic-features must select the existing probe feature")?;
                required.push((identity.clone(), package.depth, feature.to_owned()));
            }
        }
        required.sort_by_key(|(_, depth, _)| *depth);
        let mut missing = Vec::new();
        let mut changed = false;
        for (identity, _, wanted) in &required {
            let package = graph
                .get(identity)
                .ok_or("diagnostic package disappeared from Cargo graph")?;
            if package.features.contains(wanted) {
                continue;
            }
            let query = Query::from_build(build)?;
            for feature in query.feature_candidates(build, package, wanted)? {
                let resolved = query.graph(build, Some(&feature))?;
                if resolved
                    .get(identity)
                    .is_some_and(|p| p.features.contains(wanted))
                {
                    build.args(["--features", &feature]);
                    *graph = resolved;
                    selected.push(feature);
                    changed = true;
                    break;
                }
            }
            if changed {
                // Re-read requirements from Cargo's new graph. Forwarding may
                // satisfy deeper HALs or introduce another diagnostic package.
                break;
            }
            missing.push(format!("{wanted} for {identity}"));
        }
        if changed {
            continue;
        }
        if missing.is_empty() {
            return Ok(selected);
        }
        return Err(format!(
            "diagnostic build needs {}; forward the existing probe through a consumed dependency's ordinary Cargo features and declare diagnostic-features = [\"probe\"] on that catalogue",
            missing.join(", ")
        ));
    }
}

// Generic package names are also possible in unrelated Cargo registries or
// local libraries. Only a local capability manifest participates in profile
// feature selection, including detached copies of the SDK capability.
fn capability_packages<'a>(graph: &'a Graph, capability: &str) -> Result<Vec<(&'a String, &'a Package)>> {
    let mut packages = Vec::new();
    for (identity, package) in graph.iter().filter(|(_, package)| package.name == capability) {
        if let Some(source) = &package.source {
            let manifest = crate::profile::manifest(&source.join("Cargo.toml"))?;
            if manifest.pointer("/package/metadata/nxrs/kind").and_then(Value::as_str) == Some("capability") {
                packages.push((identity, package));
            }
        }
    }
    Ok(packages)
}

// Raw-only cameras select their independent JPEG conversion at the HAL boundary.
fn resolve_camera_encoding(
    build: &mut Command,
    profile: &Profile,
    graph: &mut Graph,
) -> Result<Vec<String>> {
    let encoding = profile.data["camera"]["jpeg-encoding"].as_str();
    let vector = encoding == Some("software-vector");
    let software = vector || encoding == Some("software");
    let mut cameras = capability_packages(graph, "camera")?.into_iter();
    let Some((identity, package)) = cameras.next() else {
        return Ok(vec![]);
    };
    if cameras.next().is_some() {
        return Err("the selected app graph contains multiple camera HAL packages".into());
    }
    if package.features.contains("software-jpeg") && !software
        || package.features.contains("vector-jpeg") && !vector
    {
        return Err("JPEG encoding requires the camera profile selection".into());
    }
    let wanted = if vector { "vector-jpeg" } else { "software-jpeg" };
    if !software || package.features.contains(wanted) {
        return Ok(vec![]);
    }
    let query = Query::from_build(build)?;
    for feature in query.feature_candidates(build, package, wanted)? {
        let resolved = query.graph(build, Some(&feature))?;
        if resolved
            .get(identity)
            .is_some_and(|package| package.features.contains(wanted))
        {
            build.args(["--features", &feature]);
            *graph = resolved;
            return Ok(vec![feature]);
        }
    }
    Err("camera profile requires software JPEG encoding; declare the camera HAL dependency".into())
}

fn resolve_model(build: &mut Command, profile: &Profile, graph: &mut Graph) -> Result<Vec<String>> {
    let Some(detector) = profile.detector()? else {
        return Ok(vec![]);
    };
    let selected = capability_packages(graph, "detector")?;
    if selected.is_empty() {
        return Ok(vec![]);
    }
    if selected.len() != 1 {
        return Err("the selected app graph contains multiple detector packages".into());
    }
    let (identity, package) = selected[0];
    let wanted = if detector.model == "pico" {
        "pico-model"
    } else {
        "person-model"
    };
    let conflicting = if wanted == "pico-model" {
        "person-model"
    } else {
        "pico-model"
    };
    if package.features.contains(conflicting) {
        return Err(format!(
            "profile {} requires {wanted}, but Cargo selected {conflicting} for {identity}",
            profile.name()
        ));
    }
    if package.features.contains(wanted) {
        return Ok(vec![]);
    }

    // Cargo can select features of direct dependencies, including renamed and
    // workspace-inherited dependencies. It cannot address an arbitrary transitive
    // dependency's feature from an external consumer. Keep that composition edge
    // explicit instead of synthesizing manifests or service feature forwarding.
    let query = Query::from_build(build)?;
    let candidates = query.feature_candidates(build, package, wanted)?;
    for feature in candidates {
        let resolved = query.graph(build, Some(&feature))?;
        if resolved.get(identity).is_some_and(|package| {
            package.features.contains(wanted) && !package.features.contains(conflicting)
        }) {
            build.args(["--features", &feature]);
            *graph = resolved;
            return Ok(vec![feature]);
        }
    }
    Err(format!(
        "profile {} selects {wanted} for {identity}, but Cargo cannot enable that model through this app's dependencies; declare detector as an enabled direct application dependency (renaming and workspace inheritance are supported), without selecting a model in the manifest",
        profile.name()
    ))
}

/// Projection of our build invocation onto Cargo's graph queries. Unknown build
/// flags fail closed so a new graph-affecting frontend option cannot be dropped.
struct Query {
    prefix: Vec<OsString>,
    tree: Vec<OsString>,
    metadata: Vec<OsString>,
    manifest: PathBuf,
}
impl Query {
    fn from_build(build: &Command) -> Result<Self> {
        let mut args = build.get_args().peekable();
        let mut prefix = vec![];
        while args
            .peek()
            .is_some_and(|arg| arg.to_string_lossy().starts_with('+'))
        {
            prefix.push(args.next().unwrap().to_owned());
        }
        if args.next() != Some(OsStr::new("build")) {
            return Err("dependency resolution requires a configured cargo build command".into());
        }
        let mut tree = vec![];
        let mut metadata = vec![];
        let mut manifest = None;
        while let Some(arg) = args.next() {
            let option = arg.to_str().ok_or("non-UTF-8 Cargo option")?;
            let (flag, inline) = option
                .split_once('=')
                .map_or((option, None), |(flag, value)| (flag, Some(value)));
            let destination = match flag {
                "--manifest-path" | "--lockfile-path" | "--config" | "-Z" => 2,
                "--features" | "-F" | "--target" | "--package" | "-p" | "--exclude" => 1,
                "--bin" | "--profile" | "--target-dir" | "--message-format" | "--jobs" | "-j"
                | "--color" | "--artifact-dir" | "--out-dir" => 0,
                "--locked" | "--offline" | "--frozen" => {
                    tree.push(arg.to_owned());
                    metadata.push(arg.to_owned());
                    continue;
                }
                "--no-default-features" | "--all-features" | "--workspace" => {
                    tree.push(arg.to_owned());
                    continue;
                }
                "--release"
                | "--lib"
                | "--bins"
                | "--keep-going"
                | "--future-incompat-report"
                | "--verbose"
                | "-v"
                | "-vv"
                | "--quiet"
                | "-q"
                | "--timings" => continue,
                _ if option.starts_with("-Z") => {
                    tree.push(arg.to_owned());
                    metadata.push(arg.to_owned());
                    continue;
                }
                _ => {
                    return Err(format!(
                        "unsupported Cargo build option for dependency resolution: {option}"
                    ));
                }
            };
            let value = inline
                .map(OsStr::new)
                .or_else(|| args.next())
                .ok_or_else(|| format!("Cargo {flag} is missing a value"))?;
            if flag == "--manifest-path" {
                let path = PathBuf::from(value);
                manifest = Some(if path.is_absolute() {
                    path
                } else {
                    build
                        .get_current_dir()
                        .unwrap_or(OsStr::new(".").as_ref())
                        .join(path)
                });
            }
            if destination > 0 {
                tree.extend([OsString::from(flag), value.to_owned()]);
            }
            if destination > 1 {
                metadata.extend([OsString::from(flag), value.to_owned()]);
            }
        }
        Ok(Self {
            prefix,
            tree,
            metadata,
            manifest: manifest
                .ok_or("Cargo dependency resolution requires --manifest-path")?
                .canonicalize()
                .map_err(|error| error.to_string())?,
        })
    }

    fn command(&self, build: &Command, action: &str) -> Command {
        let mut query = Command::new(build.get_program());
        query.args(&self.prefix).arg(action);
        if let Some(directory) = build.get_current_dir() {
            query.current_dir(directory);
        }
        for (name, value) in build.get_envs() {
            if let Some(value) = value {
                query.env(name, value);
            } else {
                query.env_remove(name);
            }
        }
        query
    }

    fn graph(&self, build: &Command, feature: Option<&str>) -> Result<Graph> {
        let mut query = self.command(build, "tree");
        query.args(&self.tree).args([
            "--edges",
            "normal,no-proc-macro",
            "--prefix",
            "depth",
            "--format",
            "\t{p}\t{f}",
            "--charset",
            "ascii",
            "--color",
            "never",
        ]);
        if let Some(feature) = feature {
            query.args(["--features", feature]);
        }
        parse_tree(&capture(&mut query)?)
    }

    fn feature_candidates(
        &self,
        build: &Command,
        package: &Package,
        wanted: &str,
    ) -> Result<BTreeSet<String>> {
        if package.depth == 0 {
            return Ok(BTreeSet::from([wanted.to_owned()]));
        }
        if package.depth != 1 {
            return Ok(BTreeSet::new());
        }
        let metadata = self.metadata(build)?;
        let app = metadata["packages"]
            .as_array()
            .ok_or("missing Cargo packages")?
            .iter()
            .find(|p| {
                p["manifest_path"]
                    .as_str()
                    .and_then(|p| PathBuf::from(p).canonicalize().ok())
                    .is_some_and(|p| p == self.manifest)
            })
            .ok_or("missing application manifest")?;
        app["dependencies"]
            .as_array()
            .ok_or("missing Cargo dependencies")?
            .iter()
            .filter(|d| {
                d["name"] == package.name && d["kind"].is_null()
                    && d["path"].as_str().map(Path::new) == package.source.as_deref()
            })
            .map(|d| {
                let alias = d["rename"]
                    .as_str()
                    .or(d["name"].as_str())
                    .ok_or("missing dependency name")?;
                // A weak edge cannot activate an unconsumed optional catalogue.
                Ok(format!(
                    "{alias}{}/{wanted}",
                    if d["optional"] == true { "?" } else { "" }
                ))
            })
            .collect()
    }

    fn metadata(&self, build: &Command) -> Result<Value> {
        let mut query = self.command(build, "metadata");
        query
            .args(&self.metadata)
            .args(["--no-deps", "--format-version", "1", "--color", "never"]);
        serde_json::from_str(&capture(&mut query)?)
            .map_err(|error| format!("invalid Cargo metadata: {error}"))
    }
}

fn capture(command: &mut Command) -> Result<String> {
    let output = command
        .output()
        .map_err(|error| format!("Cargo dependency resolution failed: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Cargo dependency resolution failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("invalid Cargo graph output: {error}"))
}

fn parse_tree(text: &str) -> Result<Graph> {
    let mut graph = Graph::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let line = line.strip_suffix(" (*)").unwrap_or(line);
        let mut fields = line.splitn(3, '\t');
        let depth: usize = fields
            .next()
            .unwrap_or("")
            .parse()
            .map_err(|_| "invalid Cargo tree depth")?;
        let identity = fields.next().ok_or("missing Cargo package description")?;
        let features = fields.next().ok_or("missing Cargo package features")?;
        let (name, _) = identity
            .split_once(" v")
            .ok_or("invalid Cargo package description")?;
        let package = graph.entry(identity.to_owned()).or_insert_with(|| Package {
            name: name.into(),
            source: local_source(identity).map(Path::to_path_buf),
            features: BTreeSet::new(),
            depth,
        });
        package.depth = package.depth.min(depth);
        package.features.extend(
            features
                .split(',')
                .filter(|feature| !feature.is_empty())
                .map(str::to_owned),
        );
    }
    if graph.is_empty() {
        return Err("Cargo did not select an application dependency graph".into());
    }
    Ok(graph)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::TempDir;

    #[test]
    fn native_link_roots_are_selected_and_validated() {
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        let manifest = temp.0.join("Cargo.toml");
        let mut selection = Selection {
            packages: vec![],
            features: BTreeMap::new(),
            model_features: vec![],
            driver_features: vec![],
            capability_features: vec![],
            diagnostic_features: vec![],
        };
        assert!(selection.native_link_roots().unwrap().is_empty());
        let identity = format!("resource v0.1.0 ({})", temp.0.display());
        selection.features.insert(identity, BTreeSet::new());
        let write = |kind: &str, symbols: &str| {
            std::fs::write(
                &manifest,
                format!("[package]\nname = \"resource\"\n[package.metadata.nxrs]\nkind = \"{kind}\"\nnative-link-roots = [{symbols}]\n"),
            ).unwrap();
        };
        write("native-resource", "\"sensor_init\", \"sensor_init\", \"sensor_stop\"");
        assert_eq!(
            selection.native_link_roots().unwrap(),
            BTreeSet::from(["sensor_init".to_owned(), "sensor_stop".to_owned()]),
        );
        write("native-resource", "\"-invalid\"");
        assert!(selection.native_link_roots().is_err());
        write("hal", "\"sensor_init\"");
        assert!(selection.native_link_roots().is_err());
        std::fs::write(&manifest, r#"
[package]
name = "resource"
[features]
camera-sensor = []
[package.metadata.nxrs]
device-capabilities = ["camera"]
native-link-roots = { camera-sensor = ["camera_init"] }
"#).unwrap();
        assert!(selection.native_link_roots().unwrap().is_empty());
        selection.features.values_mut().next().unwrap().insert("camera-sensor".into());
        assert_eq!(selection.native_link_roots().unwrap(), BTreeSet::from(["camera_init".to_owned()]));

    }
}
