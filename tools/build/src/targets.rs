//! Resolve a normal application-target build to its existing hardware configuration.
use nxrs_build::{
    build::{self, App},
    profile::{self, Profile},
    Result,
};
use std::path::{Path, PathBuf};

fn target_name(platform: &str) -> String {
    match platform {
        "wroom" => "freenove_wroom".into(),
        _ => platform.replace('-', "_"),
    }
}

pub fn names(root: &Path) -> Result<Vec<String>> {
    let mut names: Vec<_> = profile::platform_defaults(root)?
        .keys()
        .map(|platform| target_name(platform))
        .collect();
    names.sort();
    Ok(names)
}

pub fn all_names(root: &Path) -> Result<Vec<String>> {
    let normal = names(root)?;
    let mut targets = normal.clone();
    for profile in profile::profile_names(root)? {
        let name = profile.replace('-', "_");
        if normal.contains(&name) {
            targets.push(format!("profile_{name}"));
        } else {
            targets.push(name);
        }
    }
    targets.sort();
    targets.dedup();
    Ok(targets)
}

pub fn split(identity: &str) -> Result<(&str, &str)> {
    let (app, target) = identity.split_once('-').ok_or("expected app-target")?;
    if [app, target].iter().any(|part| {
        part.is_empty()
            || !part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }) {
        return Err("expected app-target with underscores inside each name".into());
    }
    Ok((app, target))
}

pub fn app_path(root: &Path, app: &str) -> Result<PathBuf> {
    if !build::name(app) {
        return Err("invalid application name".into());
    }
    let path = root.join("app").join(app).join("Cargo.toml");
    if path.is_file() {
        return Ok(path);
    }
    Ok(root
        .join("app")
        .join(app.replace('_', "-"))
        .join("Cargo.toml"))
}

pub fn identity(root: &Path, app: &App, target: &str) -> Result<String> {
    let name = app
        .manifest
        .strip_prefix(root.join("app"))
        .ok()
        .and_then(|path| path.components().next())
        .and_then(|component| component.as_os_str().to_str())
        .unwrap_or(&app.bin);
    let identity = format!("{}-{target}", name.replace('-', "_"));
    split(&identity)?;
    Ok(identity)
}

pub fn resolve(root: &Path, app: &App, target: &str, overlays: &[PathBuf]) -> Result<Profile> {
    let platforms = profile::platform_defaults(root)?;
    let explicit = target.strip_prefix("profile_");
    let Some(platform) = platforms
        .keys()
        .find(|platform| explicit.is_none() && target_name(platform) == target)
    else {
        let name = explicit.unwrap_or(target).replace('_', "-");
        if profile::profile_path(root, &name).is_err() {
            return Err(format!("unknown target {target}; run cargo nxrs targets"));
        }
        return Profile::resolve_for_manifest(root, &name, overlays, Some(&app.manifest));
    };
    let defaults = app.manifest.with_file_name("targets.toml");
    let selected = if defaults.try_exists().map_err(|error| error.to_string())? {
        let data = profile::manifest(&defaults)?;
        let entries = data
            .as_object()
            .ok_or("application targets must be a table")?;
        for (name, value) in entries {
            if !platforms
                .keys()
                .any(|platform| target_name(platform) == *name)
            {
                return Err(format!("{}: unknown target {name}", defaults.display()));
            }
            if !value.is_string() {
                return Err(format!(
                    "{}: {name} must name a profile",
                    defaults.display()
                ));
            }
        }
        entries
            .get(target)
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    } else {
        None
    };
    build::selection_for_manifest(
        root,
        platform,
        selected.as_deref(),
        overlays,
        Some(&app.manifest),
    )
}
