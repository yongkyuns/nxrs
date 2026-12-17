//! Edits to existing values in the session's authored TOML layers.
use super::{Session, SourceEdits};
use crate::Result;
use nxrs_build_support::source_transaction;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, TableLike, Value};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct FieldKey {
    pub source: PathBuf,
    pub path: Vec<String>,
    pub index: Option<usize>,
}

impl FieldKey {
    pub fn label(&self) -> String {
        let mut label = self.path.join(".");
        if let Some(index) = self.index {
            label.push_str(&format!("[{index}]"));
        }
        label
    }

    /// A symbol explicitly named by this field. Derived effects are obtained
    /// by comparing the resolved Kconfig values, not by maintaining a mapping.
    pub fn native_symbol(&self, value: &str) -> Option<String> {
        let path: Vec<_> = self.path.iter().map(String::as_str).collect();
        let symbol = match path.as_slice() {
            ["kconfig" | "kconfig-add", operation] => {
                let value = value.parse::<Value>().ok()?;
                let text = value.as_str()?;
                return match *operation {
                    "enable" | "disable" => Some(format!("CONFIG_{text}")),
                    "set" => text
                        .split_once('=')
                        .map(|(name, _)| format!("CONFIG_{name}")),
                    "require" => super::assignment(text).map(|(name, _)| format!("CONFIG_{name}")),
                    _ => None,
                };
            }
            ["resources", _, "kconfig", name] => name,
            _ => return None,
        };
        Some(format!("CONFIG_{symbol}"))
    }
}

pub struct Field {
    pub key: FieldKey,
    pub value: String,
    pub editable: bool,
}

pub struct Layer {
    pub path: PathBuf,
    pub kind: &'static str,
    pub fields: Vec<Field>,
}

impl Session {
    pub fn profile_layers(&self) -> Result<Vec<Layer>> {
        self.profile
            .toml_layers()
            .map(|(source, kind)| {
                let doc = document(&self.observed_source(source)?, source)?;
                let editable = source_transaction::validate_edit_path(&self.root, source).is_ok();
                let mut fields = Vec::new();
                collect(
                    doc.as_table(),
                    source,
                    &mut Vec::new(),
                    editable,
                    &mut fields,
                );
                Ok(Layer {
                    path: source.into(),
                    kind,
                    fields,
                })
            })
            .collect()
    }

    pub(super) fn apply_profile_fields(
        &self,
        fields: &BTreeMap<FieldKey, String>,
        changes: &mut SourceEdits,
        authored: &mut Vec<String>,
    ) -> Result<()> {
        let mut documents = BTreeMap::<&Path, DocumentMut>::new();
        for (key, requested) in fields {
            if !self
                .profile
                .toml_layers()
                .any(|(path, _)| path == key.source)
            {
                return Err(format!(
                    "{} is outside the selected TOML layers",
                    key.source.display()
                ));
            }
            if !editable_path(&key.path) {
                return Err(format!("{} selects inputs for this session", key.label()));
            }
            source_transaction::validate_edit_path(&self.root, &key.source)?;
            let source = key.source.as_path();
            let doc = match documents.entry(source) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let opening = self.observed_source(source)?;
                    entry.insert(document(changes.get(source).unwrap_or(&opening), source)?)
                }
            };
            let old = field_mut(doc.as_table_mut(), &key.path, key.index).ok_or_else(|| {
                format!("{} no longer contains {}", source.display(), key.label())
            })?;
            let mut value = requested
                .parse::<Value>()
                .map_err(|error| format!("{}: {error}", key.label()))?;
            if std::mem::discriminant(old) != std::mem::discriminant(&value) {
                return Err(format!(
                    "{} must stay a TOML {}",
                    key.label(),
                    old.type_name()
                ));
            }
            let before = display(old);
            let after = display(&value);
            if before != after {
                *value.decor_mut() = old.decor().clone();
                *old = value;
                authored.push(format!(
                    "{}\n  {}: {before} → {after}",
                    source.display(),
                    key.label()
                ));
            }
        }
        for (source, doc) in documents {
            let text = doc.to_string();
            if changes.get(source).is_none_or(|current| *current != text)
                && self.observed_source(source)? != text
            {
                changes.insert(source.to_path_buf(), text);
            }
        }
        Ok(())
    }
}

fn document(text: &str, source: &Path) -> Result<DocumentMut> {
    text.parse()
        .map_err(|error| format!("{}: {error}", source.display()))
}

fn editable_path(path: &[String]) -> bool {
    !path.is_empty()
        && !matches!(
            path[0].as_str(),
            "name" | "extends" | "overlays" | "nuttx-config"
        )
}

fn collect(
    table: &dyn TableLike,
    source: &Path,
    path: &mut Vec<String>,
    editable: bool,
    output: &mut Vec<Field>,
) {
    for (name, item) in table.iter() {
        path.push(name.into());
        let row = |index, value, can_edit| Field {
            key: FieldKey {
                source: source.into(),
                path: path.clone(),
                index,
            },
            value,
            editable: editable && editable_path(path) && can_edit,
        };
        if let Some(table) = item.as_table_like() {
            collect(table, source, path, editable, output);
        } else if let Some(array) = item.as_array() {
            if array.is_empty() {
                output.push(row(None, "[]".into(), false));
            }
            output.extend(array.iter().enumerate().map(|(index, value)| {
                row(
                    Some(index),
                    display(value),
                    value.is_str() || value.is_integer() || value.is_float() || value.is_bool(),
                )
            }));
        } else if let Some(value) = item.as_value() {
            output.push(row(None, display(value), true));
        } else if let Some(tables) = item.as_array_of_tables() {
            output.push(row(None, format!("{} tables", tables.len()), false));
        }
        path.pop();
    }
}

fn field_mut<'a>(
    table: &'a mut dyn TableLike,
    path: &[String],
    index: Option<usize>,
) -> Option<&'a mut Value> {
    let (name, tail) = path.split_first()?;
    let item = table.get_mut(name)?;
    if !tail.is_empty() {
        return field_mut(item.as_table_like_mut()?, tail, index);
    }
    match index {
        Some(index) => item.as_array_mut()?.get_mut(index),
        None => item
            .as_value_mut()
            .filter(|value| !value.is_array() && !value.is_inline_table()),
    }
}

fn display(value: &Value) -> String {
    if let Some(string) = value.as_str() {
        return Value::from(string).to_string();
    }
    let mut value = value.clone();
    value.decor_mut().clear();
    value.to_string()
}
