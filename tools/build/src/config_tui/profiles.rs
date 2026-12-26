//! Browse the authored profile and each overlay using the same draft as Kconfig.
use super::{mouse, syntax, table};
use nxrs_build::config_edit::{Draft, Field, FieldKey, Layer};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    widgets::{Cell, Paragraph, Table},
    Frame,
};
use std::path::Path;

#[derive(Clone)]
struct Query {
    layer: Option<usize>,
    text: String,
    matches: Vec<(usize, usize)>,
    return_to: usize,
}

pub(super) struct PreviousQuery(Option<Query>, usize);

struct Section {
    name: Option<String>,
    fields: Vec<usize>,
}

impl Section {
    fn label(&self) -> String {
        self.name
            .as_ref()
            .map_or_else(|| "General".into(), |name| format!("[{name}]"))
    }
}

pub(super) struct Browser {
    layers: Vec<Layer>,
    file: Option<usize>,
    section: Option<usize>,
    sections: Vec<Vec<Section>>,
    pub(super) selected: usize,
    pub(super) show_effect: bool,
    pub(super) effect: Option<(FieldKey, Option<String>)>,
    query: Option<Query>,
    search_text: Vec<Vec<String>>,
    discovery: Option<(serde_json::Value, serde_json::Value)>,
}

impl Browser {
    pub(super) fn new(layers: Vec<Layer>) -> Self {
        let sections = layers
            .iter()
            .map(|layer| {
                let mut sections: Vec<Section> = Vec::new();
                for (index, field) in layer.fields.iter().enumerate() {
                    let name = (field.key.path.len() > 1).then(|| &field.key.path[0]);
                    if let Some(section) = sections
                        .iter_mut()
                        .find(|section| section.name.as_ref() == name)
                    {
                        section.fields.push(index);
                    } else {
                        sections.push(Section {
                            name: name.cloned(),
                            fields: vec![index],
                        });
                    }
                }
                sections
            })
            .collect();
        let search_text = layers
            .iter()
            .map(|layer| {
                layer
                    .fields
                    .iter()
                    .map(|field| {
                        format!(
                            "{} {} {} {}",
                            field.key.label(),
                            field.value,
                            field.key.native_symbol().unwrap_or_default(),
                            layer.path.display(),
                        )
                        .to_lowercase()
                    })
                    .collect()
            })
            .collect();
        Self {
            layers,
            file: None,
            section: None,
            sections,
            selected: 0,
            show_effect: false,
            effect: None,
            query: None,
            search_text,
            discovery: None,
        }
    }

    pub(super) fn field(&self) -> Option<&Field> {
        let (layer, field) = self.field_position(self.selected)?;
        self.layers.get(layer)?.fields.get(field)
    }

    pub(super) fn length(&self) -> usize {
        if let Some(query) = &self.query {
            return query.matches.len();
        }
        match (self.file, self.section) {
            (Some(file), Some(section)) => self.sections[file][section].fields.len(),
            (Some(file), None) => self.sections[file].len(),
            _ => self.layers.len(),
        }
    }

    pub(super) fn open_selection(&mut self) {
        if !self.can_open() || self.selected >= self.length() {
            return;
        }
        if self.file.is_none() {
            self.file = Some(self.selected);
        } else {
            self.section = Some(self.selected);
        }
        self.selected = 0;
    }

    /// Returns false at the top level so the caller can return to NuttX.
    pub(super) fn back(&mut self) -> bool {
        if self.show_effect {
            self.show_effect = false;
            true
        } else if let Some(query) = self.query.take() {
            self.selected = query.return_to;
            true
        } else if let Some(section) = self.section.take() {
            self.selected = section;
            true
        } else if let Some(file) = self.file.take() {
            self.selected = file;
            true
        } else {
            false
        }
    }

    pub(super) fn waiting(&self) -> bool {
        matches!(self.effect, Some((_, None)))
    }

    fn field_position(&self, row: usize) -> Option<(usize, usize)> {
        if let Some(query) = &self.query {
            query.matches.get(row).copied()
        } else {
            let layer = self.file?;
            let index = *self.sections[layer][self.section?].fields.get(row)?;
            Some((layer, index))
        }
    }

    pub(super) fn current_layer(&self) -> Option<usize> {
        self.field_position(self.selected)
            .map(|(layer, _)| layer)
            .or_else(|| self.query.as_ref().and_then(|query| query.layer))
            .or(self.file)
            .or_else(|| self.query.is_none().then_some(self.selected))
            .filter(|index| *index < self.layers.len())
    }

    pub(super) fn can_open(&self) -> bool {
        self.section.is_none() && self.query.is_none() && !self.show_effect
    }

    pub(super) fn begin_query(&mut self, layer: Option<usize>, draft: &Draft) -> PreviousQuery {
        let previous = PreviousQuery(self.query.take(), self.selected);
        if let Some(query) = previous.0.as_ref().filter(|query| query.layer == layer) {
            self.query = Some(query.clone());
            return previous;
        }
        self.query = Some(Query {
            layer,
            text: String::new(),
            matches: Vec::new(),
            return_to: previous
                .0
                .as_ref()
                .map_or(previous.1, |query| query.return_to),
        });
        self.selected = 0;
        self.refresh_query(draft);
        previous
    }

    pub(super) fn cancel_query(&mut self, previous: PreviousQuery) {
        self.query = previous.0;
        self.selected = previous.1;
    }

    pub(super) fn query_text(&mut self) -> Option<&mut String> {
        self.query.as_mut().map(|query| &mut query.text)
    }

    pub(super) fn refresh_query(&mut self, draft: &Draft) {
        let selected = self.field_position(self.selected);
        let Some(query) = &mut self.query else { return };
        let normalized = query.text.to_lowercase();
        let words: Vec<_> = normalized.split_whitespace().collect();
        query.matches.clear();
        for (layer_index, layer) in self.layers.iter().enumerate() {
            if query.layer.is_some_and(|selected| selected != layer_index) {
                continue;
            }
            if words.is_empty() {
                if query.layer.is_some() {
                    query
                        .matches
                        .extend((0..layer.fields.len()).map(|field| (layer_index, field)));
                }
                continue;
            }
            for (field_index, field) in layer.fields.iter().enumerate() {
                let saved = &self.search_text[layer_index][field_index];
                let pending = draft.profile.get(&field.key).map(|value| {
                    format!(
                        "{value} {}",
                        field.key.native_symbol().unwrap_or_default()
                    )
                    .to_lowercase()
                });
                if words.iter().all(|word| {
                    saved.contains(word) || pending.as_ref().is_some_and(|text| text.contains(word))
                }) {
                    query.matches.push((layer_index, field_index));
                }
            }
        }
        self.selected = query
            .matches
            .iter()
            .position(|pair| Some(*pair) == selected)
            .unwrap_or_else(|| self.selected.min(query.matches.len().saturating_sub(1)));
    }

    pub(super) fn with_discovery(mut self, options: serde_json::Value) -> Self {
        let schema = nxrs_build_support::schema::editor_schema(&options, false);
        self.discovery = Some((schema, options));
        self
    }

    pub(super) fn inspection(&self, root: &Path, draft: &Draft) -> String {
        if let Some(field) = self.field() {
            let value = draft.profile.get(&field.key);
            let mut lines = vec![
                field.key.label(),
                format!("Value: {}", value.unwrap_or(&field.value)),
            ];
            if value.is_some() {
                lines.push(format!("Saved value: {}", field.value));
            }
            lines.push(format!(
                "\nSource: {}",
                source_path(root, &field.key.source)
            ));
            if let Some(symbol) = field.key.native_symbol() {
                let kind = match field.key.path.as_slice() {
                    [section, table, _] if section == "kconfig" && table == "require" => "requirement",
                    _ => "request",
                };
                lines.push(format!("Native {kind} · {symbol}"));
            }
            let path = field.key.path.join(".");
            let contextual = self.discovery.as_ref().and_then(|(schema, options)|
                nxrs_build_support::schema::discover_field(schema, options, &path));
            if let Some(mut definition) = contextual.as_ref().or_else(|| nxrs_build_support::schema::declared_field(&path)) {
                if field.key.index.is_some() && definition["items"].is_object() {
                    definition = &definition["items"];
                }
                if let Some(description) = definition["description"].as_str() {
                    lines.push(format!("\n{description}"));
                }
                let limits = nxrs_build_support::schema::field_help(definition);
                if !limits.is_empty() { lines.push(limits); }
            }
            lines.push(if field.editable {
                "Space Edit · i Compare its NuttX effect".into()
            } else {
                "Read-only in this session".into()
            });
            lines.join("\n")
        } else if let Some(file) = self.current_layer() {
            let layer = &self.layers[file];
            let section = self
                .file
                .filter(|_| self.can_open())
                .and_then(|file| self.sections[file].get(self.selected));
            if let Some(section) = section {
                format!(
                    "{}\n{} settings\n\nSource: {}",
                    section.label(),
                    section.fields.len(),
                    source_path(root, &layer.path),
                )
            } else {
                format!(
                    "{}\n{} · {} sections · {} settings\n\nSource: {}",
                    layer_name(layer),
                    layer.kind,
                    self.sections[file].len(),
                    layer.fields.len(),
                    source_path(root, &layer.path),
                )
            }
        } else {
            "Select a layer or search for a setting.".into()
        }
    }

    pub(super) fn render(
        &self,
        frame: &mut Frame,
        area: Rect,
        draft: &Draft,
        active: bool,
        editing_query: bool,
    ) -> (mouse::Rows, Rect) {
        let mut area = area;
        if let Some(query) = &self.query {
            let [prompt, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
            let label = if query.layer.is_none() {
                "Search all layers"
            } else {
                "Filter layer"
            };
            let caret = if editing_query { "▏" } else { "" };
            frame.render_widget(
                Paragraph::new(format!("{label}  {}{caret}", query.text)),
                prompt,
            );
            area = rest;
        }
        let wide = area.width >= 100;
        let [main, inspector] = if wide {
            Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)]).areas(area)
        } else {
            let reserve = (area.height / 2).min(8);
            let table_height = self
                .length()
                .saturating_add(3)
                .max(4)
                .min(usize::from(area.height - reserve)) as u16;
            Layout::vertical([Constraint::Length(table_height), Constraint::Min(0)]).areas(area)
        };
        let rows = mouse::Rows::new(main, 1, 0, self.length(), self.selected);
        let visual = |row| row == self.selected;
        let widths;
        let header;
        let items: Vec<_>;
        let title;
        if self.can_open() && self.file.is_none() {
            title = if self.layers.iter().all(|layer| layer.kind == "Resolved") {
                "Resolved configuration".into()
            } else {
                "Profile layers · inheritance and overlay order".into()
            };
            widths = [
                table::MARK,
                Constraint::Length(20),
                Constraint::Min(10),
                Constraint::Length(0),
            ];
            header = table::header(["Layer", "Source file", ""]);
            items = rows
                .visible()
                .map(|row| {
                    let layer = &self.layers[row];
                    table::row(
                        visual(row),
                        false,
                        [Cell::from(layer.kind), Cell::from(layer_name(layer))],
                    )
                })
                .collect();
        } else if self.can_open() {
            let file = self.file.expect("section view has a file");
            title = format!("Sections · {}", layer_name(&self.layers[file]));
            widths = [
                table::MARK,
                Constraint::Min(10),
                Constraint::Length(8),
                Constraint::Length(0),
            ];
            header = table::header(["Section", "Settings", ""]);
            items = rows
                .visible()
                .map(|row| {
                    let section = &self.sections[file][row];
                    table::row(
                        visual(row),
                        false,
                        [
                            Cell::from(format!("▸ {}", section.label())),
                            Cell::from(section.fields.len().to_string()),
                        ],
                    )
                })
                .collect();
        } else {
            let in_section = self.query.is_none();
            let show_source = self
                .query
                .as_ref()
                .is_some_and(|query| query.layer.is_none());
            let source_width = if show_source && main.width >= 54 {
                20
            } else {
                0
            };
            widths = [
                table::MARK,
                Constraint::Fill(4),
                Constraint::Fill(5),
                Constraint::Length(source_width),
            ];
            header = table::header([
                "Setting",
                "Value",
                if source_width > 0 { "Source file" } else { "" },
            ]);
            title = if in_section {
                let file = self.file.expect("field view has a file");
                let section = self.section.expect("field view has a section");
                format!(
                    "{} · {}",
                    layer_name(&self.layers[file]),
                    self.sections[file][section].label()
                )
            } else if let Some(file) = self.query.as_ref().and_then(|query| query.layer) {
                format!(
                    "{} · {} matches",
                    layer_name(&self.layers[file]),
                    self.length()
                )
            } else {
                format!("Profile search results ({})", self.length())
            };
            items = rows
                .visible()
                .filter_map(|row| {
                    let (layer, field) = self.field_position(row)?;
                    let field = &self.layers[layer].fields[field];
                    let pending = draft.profile.get(&field.key);
                    let key = setting_name(field, in_section);
                    Some(table::row(
                        visual(row),
                        pending.is_some(),
                        [
                            Cell::from(key)
                                .style(syntax::accent(Style::default(), Color::LightCyan)),
                            Cell::from(syntax::value(pending.unwrap_or(&field.value))),
                            Cell::from(if source_width > 0 {
                                layer_name(&self.layers[layer])
                            } else {
                                String::new()
                            }),
                        ],
                    ))
                })
                .collect();
        }
        let block = super::pane_block(&title, active);
        if let Some(query) = self.query.as_ref().filter(|query| query.matches.is_empty()) {
            let message = if query.text.trim().is_empty() {
                "Type a field name, value, source file, or CONFIG_ symbol."
            } else {
                "No profile fields match."
            };
            frame.render_widget(Paragraph::new(message).block(block), main);
        } else {
            frame.render_widget(Table::new(items, widths).header(header).block(block), main);
        }
        (rows, inspector)
    }
}

fn setting_name(field: &Field, in_section: bool) -> String {
    if !in_section || field.key.path.len() < 2 {
        return field.key.label();
    }
    let name = field.key.path[1..].join(".");
    match field.key.index {
        Some(index) => format!("{name}[{index}]"),
        None => name,
    }
}

fn layer_name(layer: &Layer) -> String {
    layer
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn source_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}
