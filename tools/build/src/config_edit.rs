//! Authored native and resource edits for a single configuration session.
use crate::{
    build::{App, Options},
    hash_bytes, nuttx,
    nuttx_config::{assignment, check_report, line, verify_preview},
    profile::{NativeAssignments, Profile, SourceEdits},
    read, Result,
};
use nxrs_build_support::source_transaction;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Table, TableLike};

mod profile_fields;
pub use profile_fields::{resolved_layers, Field, FieldKey, Layer};

#[derive(Clone, Default)]
pub struct Draft {
    pub symbols: BTreeMap<String, Option<String>>,
    pub choices: BTreeMap<String, Vec<String>>,
    pub pins: BTreeMap<String, u64>,
    pub profile: BTreeMap<FieldKey, String>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.pins.is_empty() && self.profile.is_empty()
    }
}

pub struct Session {
    pub root: PathBuf,
    pub app: App,
    pub profile: Profile,
    pub out: PathBuf,
    pub options: Options,
    opening_output: (String, PathBuf),
    observations: BTreeMap<PathBuf, Option<String>>,
    native_target: PathBuf,
}

pub struct Preview {
    pub report: Value,
    pub edits: SourceEdits,
    pub authored: Vec<String>,
    profile_fingerprint: Option<String>,
}

impl Session {
    pub fn new(
        root: PathBuf,
        app: App,
        profile: Profile,
        out: PathBuf,
        options: Options,
    ) -> Result<Self> {
        let mut observations: BTreeMap<_, _> = profile
            .source_hashes()?
            .into_iter()
            .map(|source| {
                let path = source["path"]
                    .as_str()
                    .ok_or("missing profile source path")?;
                let digest = source["sha256"]
                    .as_str()
                    .ok_or("missing profile source digest")?;
                Ok((PathBuf::from(path), Some(digest.to_owned())))
            })
            .collect::<Result<_>>()?;
        // App includes the opening metadata and CLI overrides. Do not pair it
        // with a newer manifest when another draft reloads the profile.
        observations.insert(
            app.manifest.clone(),
            Some(hash_bytes(read(&app.manifest)?.as_bytes())),
        );
        // Existing imported fragments remain editable. New requests are stored
        // directly in the selected profile's TOML.
        let native_target = profile.native_config()
            .map(|fragment| &fragment.path)
            .or_else(|| profile.sources.last())
            .ok_or("missing selected profile file")?
            .clone();
        let opening_output = (profile.name().to_owned(), out.clone());
        Ok(Self {
            root,
            app,
            profile,
            out,
            options,
            opening_output,
            observations,
            native_target,
        })
    }

    /// Resolve the new profile with the application's original build arguments.
    pub fn switch_profile(
        &self,
        name: &str,
        inspection: &mut nuttx::Inspection,
    ) -> Result<(Self, Preview)> {
        self.observed_source(&self.app.manifest)?;
        let profile = self.profile.select_for_product(&self.root, name)?;
        let out = if name == self.opening_output.0 {
            self.opening_output.1.clone()
        } else {
            self.root.join("target/build").join(&self.app.bin).join(name)
        };
        crate::build::check_output(&self.root, &out)?;
        let session = self.with_profile(profile, out)?;
        let preview = session.preview(&Draft::default(), inspection)?;
        check_report(&preview.report)?;
        Ok((session, preview))
    }

    pub fn preview(&self, draft: &Draft, inspection: &mut nuttx::Inspection) -> Result<Preview> {
        self.observed_source(&self.app.manifest)?;
        let (edits, authored) = self.source_edits(draft)?;
        let resolved = self
            .profile
            .with_source_edits(&self.root, &edits)
            .and_then(|profile| {
                let mut report = inspection.inspect(&self.root, &self.app, &profile, &self.options)?;
                for name in draft.choices.keys() {
                    if draft.symbols.get(name).and_then(Option::as_deref) == Some("y")
                        && report["symbols"][name]["effective"] != "y"
                    {
                        report["problems"].as_array_mut().ok_or("missing configuration diagnostics")?
                            .push(json!(format!("CONFIG_{name} was not selected; check higher-priority choice requests")));
                    }
                }
                Ok((report, profile.input_fingerprint()))
            });
        self.observed_source(&self.app.manifest)?;
        let (report, profile_fingerprint) =
            resolved.unwrap_or_else(|error| (json!({"problems":[error]}), None));
        Ok(Preview {
            edits,
            authored,
            report,
            profile_fingerprint,
        })
    }

    fn native_destination(&self, names: &[String]) -> PathBuf {
        // An active overlay has precedence over the selected profile. Edit its
        // own request when present, and otherwise add an override to the profile.
        let winner = self.profile.native_layers().filter(|layer| match &layer.assignments {
            NativeAssignments::Values(values) => names.iter().any(|name| values.contains_key(name)),
            NativeAssignments::Fragment(text) => text.lines().filter_map(|line| assignment(line.trim()))
                .any(|(key, _)| names.iter().any(|name| name == key)),
        }).last();
        if let Some(layer) = winner {
            if matches!(&layer.assignments, NativeAssignments::Fragment(_))
                || self.profile.toml_layers().any(|(source, kind)| source == layer.path && kind == "Overlay")
            {
                return layer.path.clone();
            }
            // Profile requests take precedence over a legacy base fragment.
            return self.profile.sources.last().unwrap().clone();
        }
        self.native_target.clone()
    }

    fn source_edits(&self, draft: &Draft) -> Result<(SourceEdits, Vec<String>)> {
        let mut changes = SourceEdits::new();
        let mut authored = Vec::new();
        let mut native_edits = BTreeMap::<PathBuf, BTreeMap<String, Option<String>>>::new();
        for (name, value) in &draft.symbols {
            // Replace competing requests only in the layer receiving the new
            // choice. Lower layers must retain their independent defaults.
            let names = draft.choices.iter()
                .find(|(selected, alternatives)| {
                    draft.symbols.get(*selected).and_then(Option::as_deref) == Some("y")
                        && alternatives.contains(name)
                })
                .map(|(_, alternatives)| alternatives.as_slice())
                .unwrap_or_else(|| std::slice::from_ref(name));
            let source = self.native_destination(names);
            if draft.profile.contains_key(&FieldKey {
                source: source.clone(),
                path: vec!["kconfig".into(), "values".into(), name.clone()],
                index: None,
            }) {
                return Err(format!("CONFIG_{name} has edits in both configuration views"));
            }
            native_edits.entry(source).or_default().insert(name.clone(), value.clone());
        }
        for (source, edits) in native_edits {
            source_transaction::validate_edit_path(&self.root, &source)?;
            let original = self.observed_source(&source)?;
            let imported = self.profile.native_layers().any(|layer| {
                layer.path == source && matches!(&layer.assignments, NativeAssignments::Fragment(_))
            });
            let edited = if imported {
                let edited = edit_fragment(&original, &edits);
                for (name, value) in &edits {
                    let previous = original.lines().filter_map(|line| assignment(line.trim()))
                        .find_map(|(key, value)| (key == name).then_some(value));
                    record_native_edit(&mut authored, &source, name, previous, value.as_deref());
                }
                edited
            } else {
                edit_toml_values(&original, &source, &edits, &mut authored)?
            };
            if edited != original {
                changes.insert(source, edited);
            }
        }
        self.apply_profile_fields(&draft.profile, &mut changes, &mut authored)?;
        let resources = &self.profile.data["resources"];
        for (symbol, value) in &draft.pins {
            let (id, owner, previous) = self.pin_owner(symbol)?;
            if draft.profile.contains_key(&FieldKey {
                source: owner.to_path_buf(),
                path: vec![
                    "resources".into(),
                    id.into(),
                    "kconfig".into(),
                    symbol.clone(),
                ],
                index: None,
            }) {
                return Err(format!(
                    "CONFIG_{symbol} has edits in both the profile and native views"
                ));
            }
            if previous == *value {
                continue;
            }
            let source = match changes.get(owner) {
                Some(text) => text.clone(),
                None => self.observed_source(owner)?,
            };
            let mut doc = source.parse::<DocumentMut>().map_err(|e| e.to_string())?;
            let table = doc
                .get_mut("resources")
                .and_then(Item::as_table_like_mut)
                .and_then(|table| table.get_mut(id))
                .and_then(Item::as_table_like_mut)
                .and_then(|table| table.get_mut("kconfig"))
                .and_then(Item::as_table_like_mut)
                .ok_or_else(|| {
                    format!("{} no longer owns resources.{id}.kconfig", owner.display())
                })?;
            let item = table
                .get_mut(symbol)
                .and_then(Item::as_value_mut)
                .ok_or_else(|| format!("{} no longer owns {symbol}", owner.display()))?;
            let decor = item.decor().clone();
            *item = toml_edit::Value::from(i64::try_from(*value).map_err(|e| e.to_string())?);
            *item.decor_mut() = decor;
            authored.push(format!(
                "{}\n  {} /resources/{id}/kconfig/{symbol}: {previous} → {value}",
                owner.display(),
                resources[id]["device"].as_str().unwrap_or("")
            ));
            changes.insert(owner.to_path_buf(), doc.to_string());
        }
        Ok((changes, authored))
    }

    fn observed_source(&self, path: &Path) -> Result<String> {
        let contents = read(path)?;
        if self.observations.get(path).and_then(Option::as_deref)
            != Some(&hash_bytes(contents.as_bytes()))
        {
            return Err(format!(
                "{} changed while the draft was open; reopen before saving",
                path.display()
            ));
        }
        Ok(contents)
    }

    pub fn pin_owner(&self, key: &str) -> Result<(&str, &Path, u64)> {
        let resources = self.profile.data["resources"]
            .as_object()
            .ok_or("no admitted NuttX resources")?;
        let selections = self
            .profile
            .data
            .pointer("/resolved-nuttx-resources/selections")
            .and_then(Value::as_object)
            .ok_or("no admitted NuttX resource selections")?;
        for (id, selection) in selections {
            if matches!(resources[id]["kind"].as_str(), Some("i2c" | "uart")) {
                if let Some(value) = selection["kconfig"][key].as_u64() {
                    let field = format!("resources.{id}.kconfig.{key}");
                    let path = self
                        .profile
                        .source_of(&field)
                        .ok_or("missing resource source")?;
                    source_transaction::validate_edit_path(&self.root, path)?;
                    return Ok((id, path, value));
                }
            }
        }
        Err(format!("CONFIG_{key} has no editable I2C or UART pin"))
    }

    pub fn publish(&self, preview: &Preview) -> Result<bool> {
        check_report(&preview.report)?;
        self.observed_source(&self.app.manifest)?;
        source_transaction::publish(&self.root, &self.observations, &preview.edits)
    }

    /// Resolve the exact candidate with standalone olddefconfig before publishing.
    pub fn verify(&self, preview: &Preview, inspection: &mut nuttx::Inspection) -> Result<()> {
        check_report(&preview.report)?;
        if preview.edits.is_empty() {
            return Ok(());
        }
        let profile = self.profile.with_source_edits(&self.root, &preview.edits)?;
        if profile.input_fingerprint() != preview.profile_fingerprint {
            return Err("configuration inputs changed since the draft was reviewed".into());
        }
        let components = preview.report["dependency_resolution"]["status"] == "resolved";
        if profile.data["cargo"] != self.profile.data["cargo"] && !components {
            return Err("Resolve Cargo components with the target toolchain before saving feature changes".into());
        }
        inspection.include_components(components);
        let native = inspection.inspect(&self.root, &self.app, &profile, &self.options)?;
        check_report(&native)?;
        if components && native["dependency_resolution"] != preview.report["dependency_resolution"] {
            return Err("Cargo components changed since the draft was reviewed; resolve again".into());
        }
        verify_preview(
            effective_config(&preview.report)?,
            effective_config(&native)?,
        )
    }

    fn saved_profile(&self, preview: &Preview) -> Result<Profile> {
        check_report(&preview.report)?;
        self.observed_source(&self.app.manifest)?;
        let resolved = self
            .profile
            .with_source_edits(&self.root, &SourceEdits::new())?;
        if resolved.input_fingerprint() != preview.profile_fingerprint {
            return Err("configuration sources differ from the reviewed draft; reopen to sync current sources".into());
        }
        self.observed_source(&self.app.manifest)?;
        Ok(resolved)
    }

    /// Rebase the next draft on the reviewed sources after Save & sync succeeds.
    /// Keep the CLI-resolved application and options for the entire session.
    pub fn refresh(&self, preview: &Preview) -> Result<Self> {
        self.with_profile(self.saved_profile(preview)?, self.out.clone())
    }

    fn with_profile(&self, profile: Profile, out: PathBuf) -> Result<Self> {
        let mut refreshed = Self::new(
            self.root.clone(),
            self.app.clone(),
            profile,
            out,
            self.options.clone(),
        )?;
        if refreshed.observations.get(&self.app.manifest)
            != self.observations.get(&self.app.manifest)
        {
            return Err(format!(
                "{} changed while the draft was open; reopen before saving",
                self.app.manifest.display()
            ));
        }
        refreshed.opening_output = self.opening_output.clone();
        Ok(refreshed)
    }

    pub fn sync(&self, preview: &Preview, inspection: &mut nuttx::Inspection) -> Result<()> {
        let resolved = self.saved_profile(preview)?;
        let components = preview.report["dependency_resolution"]["status"] == "resolved";
        inspection.include_components(components);
        let saved = inspection.inspect(&self.root, &self.app, &resolved, &self.options)?;
        check_report(&saved)?;
        if components && saved["dependency_resolution"] != preview.report["dependency_resolution"] {
            return Err("Cargo components changed since the draft was reviewed; reopen to sync current sources".into());
        }
        let config = effective_config(&saved)?;
        verify_preview(effective_config(&preview.report)?, config)?;
        nuttx::prepare_config(
            &self.root,
            &self.app,
            &resolved,
            &self.out,
            &self.options,
            config,
        )?;
        self.observed_source(&self.app.manifest)?;
        Ok(())
    }
}

fn effective_config(report: &Value) -> Result<&str> {
    report["config"]
        .as_str()
        .ok_or_else(|| "missing effective configuration".into())
}

/// Compare the exact native configuration serialized by Kconfig.
pub fn native_differences(before: &str, after: &str) -> Vec<String> {
    fn assignments(config: &str) -> BTreeMap<&str, &str> {
        config.lines().filter_map(assignment).collect()
    }
    let before = assignments(before);
    let after = assignments(after);
    before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|name| {
            let old = before.get(name).copied().unwrap_or("(absent)");
            let new = after.get(name).copied().unwrap_or("(absent)");
            (old != new).then(|| format!("CONFIG_{name}: {old} → {new}"))
        })
        .collect()
}

fn record_native_edit(authored: &mut Vec<String>, source: &Path, name: &str,
    previous: Option<&str>, requested: Option<&str>) {
    if previous != requested {
        authored.push(format!("{}\n  CONFIG_{name}: {} → {}", source.display(),
            previous.unwrap_or("(inherited)"), requested.unwrap_or("(inherited)")));
    }
}

fn native_literal(item: &Item) -> Option<String> {
    if let Some(enabled) = item.as_bool() {
        return Some(if enabled { "y" } else { "n" }.into());
    }
    if let Some(integer) = item.as_integer() {
        return Some(integer.to_string());
    }
    item.as_str().map(str::to_owned)
}

fn child_table<'a>(table: &'a mut dyn TableLike, name: &str, implicit: bool) -> Result<&'a mut dyn TableLike> {
    if !table.contains_key(name) {
        let mut child = Table::new();
        child.set_implicit(implicit);
        table.insert(name, Item::Table(child));
    }
    table.get_mut(name).and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("{name} must be a table"))
}

fn edit_toml_values(original: &str, source: &Path, edits: &BTreeMap<String, Option<String>>,
    authored: &mut Vec<String>) -> Result<String> {
    let mut doc = original.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    for (name, requested) in edits {
        let previous = doc.get("kconfig").and_then(|table| table.get("values"))
            .and_then(|table| table.get(name)).and_then(native_literal);
        if previous.as_deref() == requested.as_deref() {
            continue;
        }
        let config = child_table(doc.as_table_mut(), "kconfig", true)?;
        let values = child_table(config, "values", false)?;
        if let Some(value) = requested {
            let mut item = match value.as_str() {
                "y" => toml_edit::value(true),
                "n" => toml_edit::value(false),
                text => match text.parse::<i64>() {
                    Ok(integer) if integer.to_string() == text => toml_edit::value(integer),
                    _ => toml_edit::value(text),
                },
            };
            if let Some(old) = values.get(name).and_then(Item::as_value) {
                *item.as_value_mut().unwrap().decor_mut() = old.decor().clone();
            }
            values.insert(name, item);
        } else {
            values.remove(name);
        }
        record_native_edit(authored, source, name, previous.as_deref(), requested.as_deref());
    }
    Ok(doc.to_string())
}

fn edit_fragment(original: &str, edits: &BTreeMap<String, Option<String>>) -> String {
    let mut pending = edits.clone();
    let mut result = String::new();
    for text in original.split_inclusive('\n') {
        if let Some((key, old)) = assignment(text.trim()) {
            if let Some(value) = edits.get(key) {
                if pending.remove(key).is_some() {
                    if let Some(value) = value {
                        if value == old {
                            result.push_str(text);
                        } else {
                            result.push_str(&line(key, value));
                            result.push_str(if text.ends_with("\r\n") {
                                "\r\n"
                            } else if text.ends_with('\n') {
                                "\n"
                            } else {
                                ""
                            });
                        }
                    }
                }
                continue;
            }
        }
        result.push_str(text);
    }
    for (key, value) in pending {
        if let Some(value) = value {
            if !result.is_empty() && !result.ends_with('\n') {
                result.push('\n');
            }
            result.push_str(&line(&key, &value));
            result.push('\n');
        }
    }
    result
}

pub fn problem(message: String) -> Preview {
    Preview {
        report: json!({"problems":[message]}),
        edits: SourceEdits::new(),
        authored: vec![],
        profile_fingerprint: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn session(fragment: Option<&str>) -> (crate::TempDir, Session) {
        let temporary = crate::TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temporary.0.canonicalize().unwrap();
        let platform = root.join("platform/board");
        fs::create_dir_all(&platform).unwrap();
        fs::create_dir_all(root.join("app/probe")).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let mut source = "# profile notes\nname='board'\nboard='test:nsh'\n".to_owned();
        if let Some(contents) = fragment {
            source.push_str("nuttx-config='native.conf'\n");
            fs::write(platform.join("native.conf"), contents).unwrap();
        }
        source.push_str("[hal]\n");
        fs::write(platform.join("profile.toml"), source).unwrap();
        let manifest = root.join("app/probe/Cargo.toml");
        fs::write(
            &manifest,
            "[package]\nname='probe'\nversion='0.1.0'\n\
             [package.metadata.nxrs.firmware]\ncommand='probe'\npriority=100\nstack-size=4096\n",
        )
        .unwrap();
        let app = App::load(&manifest, None).unwrap();
        let profile = Profile::resolve(&root, "board").unwrap();
        let out = root.join("target/config");
        let session = Session::new(root, app, profile, out, Options::default()).unwrap();
        (temporary, session)
    }

    // Exercise source publication and refresh without staging a native SDK.
    // Native inspection and effective configuration validation have their own tests.
    fn source_preview(session: &Session, draft: &Draft) -> Preview {
        let (edits, authored) = session.source_edits(draft).unwrap();
        let profile = session
            .profile
            .with_source_edits(&session.root, &edits)
            .unwrap();
        Preview {
            report: json!({"problems": []}),
            edits,
            authored,
            profile_fingerprint: profile.input_fingerprint(),
        }
    }

    fn symbol(name: &str, value: Option<&str>) -> Draft {
        Draft {
            symbols: BTreeMap::from([(name.into(), value.map(str::to_owned))]),
            ..Draft::default()
        }
    }

    #[test]
    fn edits_profile_and_overlay_values_through_the_same_source_transaction() {
        let (_temp, opening) = session(None);
        let profile = opening.profile.sources[0].clone();
        fs::write(
            &profile,
            format!(
                "{}\n[kconfig]\nset = [\n  \"DEBUG_ASSERTIONS=n\", # keep the explanation\n]\n",
                fs::read_to_string(&profile).unwrap(),
            ),
        )
        .unwrap();
        let overlay = opening.root.join("local.overlay.toml");
        fs::write(
            &overlay,
            "[kconfig-add]\nset = [\"DEBUG_SYMBOLS=n\"] # keep overlay notes\n",
        )
        .unwrap();
        let selected =
            Profile::resolve_with_overlays(&opening.root, "board", &[overlay.clone()]).unwrap();
        let editing = Session::new(
            opening.root,
            opening.app,
            selected,
            opening.out,
            opening.options,
        )
        .unwrap();
        let layers = editing.profile_layers().unwrap();
        assert_eq!(
            layers.iter().map(|layer| layer.kind).collect::<Vec<_>>(),
            ["Profile", "Overlay"]
        );
        let setting = layers[0]
            .fields
            .iter()
            .find(|field| field.key.label() == "kconfig.set[0]")
            .unwrap();
        assert_eq!(
            setting.key.native_symbol(&setting.value).as_deref(),
            Some("CONFIG_DEBUG_ASSERTIONS")
        );
        let overlay_setting = &layers[1].fields[0];
        let draft = Draft {
            profile: BTreeMap::from([
                (setting.key.clone(), "\"DEBUG_ASSERTIONS=y\"".into()),
                (overlay_setting.key.clone(), "\"DEBUG_SYMBOLS=y\"".into()),
            ]),
            ..Draft::default()
        };
        let preview = source_preview(&editing, &draft);
        assert!(preview.edits[&profile].contains("\"DEBUG_ASSERTIONS=y\", # keep the explanation"));
        assert!(preview.edits[&overlay].contains("\"DEBUG_SYMBOLS=y\"] # keep overlay notes"));
        assert!(fs::read_to_string(&overlay)
            .unwrap()
            .contains("DEBUG_SYMBOLS=n"));
        assert!(editing.publish(&preview).unwrap());
        assert!(
            editing.refresh(&preview).unwrap().profile.data["kconfig"]["set"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item == "DEBUG_SYMBOLS=y")
        );
    }

    #[test]
    fn native_comparison_distinguishes_an_absent_assignment_from_a_disabled_symbol() {
        assert_eq!(
            native_differences(
                "# CONFIG_SWITCH is not set\nCONFIG_OLD=1\n",
                "CONFIG_SWITCH=y\n# CONFIG_NEW is not set\n",
            ),
            [
                "CONFIG_NEW: (absent) → n",
                "CONFIG_OLD: 1 → (absent)",
                "CONFIG_SWITCH: n → y",
            ]
        );
    }

    #[test]
    fn refreshed_session_publishes_again_and_preserves_cli_selection() {
        let (_temporary, mut original) = session(None);
        original.app.bin = "selected-bin".into();
        original.app.command = "cli_command".into();
        original.app.priority = 120;
        original.app.stack = 8192;
        original.options.features = vec!["extra".into()];
        original.options.no_default_features = true;
        original.options.set = vec!["PRIORITY=123".into()];
        let profile_path = original.profile.sources.last().unwrap().clone();
        let profile_source = read(&profile_path).unwrap();
        let first = source_preview(&original, &symbol("FIRST", Some("y")));
        assert_eq!(first.edits.len(), 1);
        assert!(original.publish(&first).unwrap());

        let refreshed = original.refresh(&first).unwrap();
        assert!(refreshed.profile.native_config().is_none());
        assert_eq!(refreshed.profile.data["kconfig"]["values"]["FIRST"], "y");
        assert!(read(&profile_path).unwrap().starts_with(&profile_source));
        assert!(!profile_path.with_file_name("board.conf").exists());
        assert_eq!(refreshed.app.manifest, original.app.manifest);
        assert_eq!(refreshed.app.bin, "selected-bin");
        assert_eq!(refreshed.app.command, "cli_command");
        assert_eq!(refreshed.app.priority, 120);
        assert_eq!(refreshed.app.stack, 8192);
        assert_eq!(refreshed.options.features, ["extra"]);
        assert!(refreshed.options.no_default_features);
        assert_eq!(refreshed.options.set, ["PRIORITY=123"]);
        assert_eq!(refreshed.out, original.out);
        assert_eq!(
            refreshed.observations[&refreshed.app.manifest],
            original.observations[&original.app.manifest]
        );

        let second = source_preview(&refreshed, &symbol("FIRST", Some("n")));
        assert_eq!(second.edits.len(), 1);
        assert!(second.edits.contains_key(&refreshed.native_target));
        assert!(refreshed.publish(&second).unwrap());
        let refreshed = refreshed.refresh(&second).unwrap();
        assert_eq!(refreshed.profile.data["kconfig"]["values"]["FIRST"], "n");
        assert_eq!(
            refreshed.observations[&refreshed.native_target],
            Some(hash_bytes(read(&refreshed.native_target).unwrap().as_bytes()))
        );
    }

    #[test]
    fn no_op_refresh_preserves_comments_without_publication() {
        let contents = "# owner notes\r\nCONFIG_FIRST=y\r\n# CONFIG_SECOND is not set\r\n";
        let (_temporary, original) = session(Some(contents));
        let profile_path = original.profile.sources.last().unwrap();
        let profile_source = read(profile_path).unwrap();
        let preview = source_preview(&original, &symbol("FIRST", Some("y")));
        assert!(preview.edits.is_empty());
        assert!(preview.authored.is_empty());
        assert!(!original.publish(&preview).unwrap());
        let refreshed = original.refresh(&preview).unwrap();
        assert_eq!(
            refreshed.profile.input_fingerprint(),
            original.profile.input_fingerprint()
        );
        assert_eq!(read(profile_path).unwrap(), profile_source);
        assert_eq!(read(&refreshed.native_target).unwrap(), contents);
        assert!(!refreshed.root.join(".nxrs-config").exists());
        assert!(!refreshed.out.exists());

        let reset = source_preview(&refreshed, &symbol("FIRST", None));
        assert!(refreshed.publish(&reset).unwrap());
        let refreshed = refreshed.refresh(&reset).unwrap();
        assert_eq!(
            read(&refreshed.native_target).unwrap(),
            "# owner notes\r\n# CONFIG_SECOND is not set\r\n"
        );
    }

    #[test]
    fn native_editor_updates_the_active_toml_overlay_and_resets_its_request() {
        let (_temp, opening) = session(None);
        let overlay = opening.root.join("local.overlay.toml");
        fs::write(&overlay, "[kconfig.values]\nFIRST = true # keep notes\n").unwrap();
        let profile = Profile::resolve_with_overlays(&opening.root, "board", std::slice::from_ref(&overlay)).unwrap();
        let session = opening.with_profile(profile, opening.out.clone()).unwrap();
        let preview = source_preview(&session, &symbol("FIRST", Some("n")));
        assert_eq!(preview.edits.len(), 1);
        assert!(preview.edits[&overlay].contains("FIRST = false # keep notes"));
        assert!(session.publish(&preview).unwrap());
        let refreshed = session.refresh(&preview).unwrap();
        let reset = source_preview(&refreshed, &symbol("FIRST", None));
        assert!(!reset.edits[&overlay].contains("FIRST"));
    }

    #[test]
    fn native_choice_edit_uses_the_highest_overlay_containing_an_alternative() {
        let (_temp, opening) = session(None);
        let lower = opening.root.join("lower.overlay.toml");
        let upper = opening.root.join("upper.overlay.toml");
        fs::write(&lower, "[kconfig.values]\nFIRST = true\n").unwrap();
        fs::write(&upper, "[kconfig.values]\nSECOND = true\n").unwrap();
        let profile = Profile::resolve_with_overlays(&opening.root, "board", &[lower.clone(), upper.clone()]).unwrap();
        let session = opening.with_profile(profile, opening.out.clone()).unwrap();
        let draft = Draft {
            symbols: BTreeMap::from([("FIRST".into(), None), ("SECOND".into(), None), ("THIRD".into(), Some("y".into()))]),
            choices: BTreeMap::from([("THIRD".into(), vec!["FIRST".into(), "SECOND".into(), "THIRD".into()])]),
            ..Draft::default()
        };
        let preview = source_preview(&session, &draft);
        assert_eq!(preview.edits.len(), 1);
        assert!(preview.edits[&upper].contains("THIRD = true"));
        assert!(!preview.edits[&upper].contains("SECOND"));
        assert!(!preview.edits[&upper].contains("FIRST"));
        assert_eq!(fs::read_to_string(lower).unwrap(), "[kconfig.values]\nFIRST = true\n");
    }

    #[test]
    fn refresh_requires_the_exact_reviewed_source_bytes() {
        let (_temporary, original) = session(Some("CONFIG_FIRST=y\n"));
        let preview = source_preview(&original, &symbol("FIRST", Some("n")));
        assert!(original
            .refresh(&preview)
            .err()
            .unwrap()
            .contains("differ from the reviewed draft"));
        assert!(original.publish(&preview).unwrap());
        fs::write(
            &original.native_target,
            "# externally added comment\n# CONFIG_FIRST is not set\n",
        )
        .unwrap();
        assert!(original
            .refresh(&preview)
            .err()
            .unwrap()
            .contains("differ from the reviewed draft"));
    }

    #[test]
    fn app_manifest_change_is_rejected_before_another_preview_or_save() {
        let (_temporary, original) = session(Some("CONFIG_FIRST=y\n"));
        let draft = symbol("FIRST", Some("n"));
        let preview = source_preview(&original, &draft);
        let no_op = source_preview(&original, &Draft::default());
        let source = read(&original.app.manifest).unwrap();
        fs::write(
            &original.app.manifest,
            source.replace("stack-size=4096", "stack-size=8192"),
        )
        .unwrap();
        let mut inspection = nuttx::Inspection::new();
        for error in [
            original.preview(&draft, &mut inspection).err().unwrap(),
            original.publish(&preview).err().unwrap(),
            original.publish(&no_op).err().unwrap(),
            original.sync(&preview, &mut inspection).err().unwrap(),
            original.refresh(&preview).err().unwrap(),
        ] {
            assert!(
                error.contains(&original.app.manifest.display().to_string()),
                "{error}"
            );
            assert!(
                error.contains("changed while the draft was open"),
                "{error}"
            );
        }
        assert_eq!(read(&original.native_target).unwrap(), "CONFIG_FIRST=y\n");
        assert!(!original.root.join(".nxrs-config").exists());
        assert!(!original.out.exists());
    }

    #[test]
    fn reset_preserves_unrelated_assignments_and_comments() {
        let original = "# owner notes\r\nCONFIG_FIRST=y\r\n# CONFIG_SECOND is not set\r\n";
        let reset = edit_fragment(original, &BTreeMap::from([("FIRST".into(), None)]));
        assert_eq!(reset, "# owner notes\r\n# CONFIG_SECOND is not set\r\n");
        assert_eq!(
            edit_fragment(
                &reset,
                &BTreeMap::from([("SECOND".into(), Some("n".into()))])
            ),
            reset
        );
    }
}
