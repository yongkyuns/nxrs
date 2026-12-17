//! One read-only menu for reopening the last configuration selection.

use nxrs_build::{build, hash, hash_bytes, read_json, Result, TempDir};
use serde_json::{json, Map, Value};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use super::Session;

pub(super) struct Cache {
    directory: PathBuf,
    key: String,
}

impl Cache {
    pub(super) fn for_session(session: &Session) -> Option<Self> {
        let profile = session.profile.input_fingerprint()?;
        let manifest = hash(&session.app.manifest).ok()?;
        let key = hash_bytes(
            format!(
                "2 {profile} {manifest} {:?} {:?}",
                session.app, session.options
            )
            .as_bytes(),
        );
        Some(Self {
            directory: session.root.join("target/nxrs-config/menu"),
            key,
        })
    }

    pub(super) fn load(&self) -> Option<Value> {
        let mut menu = read_json(&self.directory.join("latest.json")).ok()?;
        (menu["key"] == self.key && menu["symbols"].is_object()).then(|| menu["symbols"].take())
    }

    pub(super) fn store(self, root: &Path, symbols: Value) {
        // Concurrent editors may replace the last selection. Readers always
        // see a complete file and check the selection before displaying it.
        let _ = (|| -> Result<()> {
            let directory = build::prepare_output(root, &self.directory)?;
            let temporary = TempDir::new(&directory)?;
            let path = temporary.0.join("latest.json");
            let mut out = BufWriter::new(File::create(&path).map_err(|e| e.to_string())?);
            serde_json::to_writer(&mut out, &json!({"key": self.key, "symbols": symbols}))
                .map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            drop(out);
            fs::rename(path, directory.join("latest.json")).map_err(|e| e.to_string())
        })();
    }
}

pub(super) fn snapshot(symbols: &Value) -> Option<Value> {
    // Navigation needs names, prompts and groups. Current values (including
    // strings), help and edit rules only come from the live resolution.
    Some(Value::Object(
        symbols
            .as_object()?
            .iter()
            .map(|(name, symbol)| {
                let locations: Vec<_> = symbol["locations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|node| {
                        json!({
                            "prompt": node["prompt"],
                            "menu": node["menu"],
                            "prompt_condition": {"value": node["prompt_condition"]["value"]},
                        })
                    })
                    .collect();
                (
                    name.clone(),
                    json!({"locations": locations, "visibility": symbol["visibility"]}),
                )
            })
            .collect::<Map<_, _>>(),
    ))
}
