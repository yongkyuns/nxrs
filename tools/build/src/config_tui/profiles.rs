//! Browse the authored profile and each overlay using the same draft as Kconfig.
use super::{mouse, syntax};
use nxrs_build::config_edit::{Draft, Field, FieldKey, Layer};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, Paragraph, Wrap},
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

pub(super) struct Browser {
    pub(super) layers: Vec<Layer>,
    pub(super) file: Option<usize>,
    pub(super) selected: usize,
    pub(super) show_effect: bool,
    pub(super) effect: Option<(FieldKey, Option<String>)>,
    query: Option<Query>,
    search_text: Vec<Vec<String>>,
}

impl Browser {
    pub(super) fn new(layers: Vec<Layer>) -> Self {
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
                            field.key.native_symbol(&field.value).unwrap_or_default(),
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
            selected: 0,
            show_effect: false,
            effect: None,
            query: None,
            search_text,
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
        self.file
            .map_or(self.layers.len(), |index| self.layers[index].fields.len())
    }

    pub(super) fn open_file(&mut self) {
        if self.query.is_none() && self.file.is_none() && self.selected < self.layers.len() {
            self.file = Some(self.selected);
            self.selected = 0;
        }
    }

    /// Returns false at the top level so the caller can return to NuttX.
    pub(super) fn back(&mut self) -> bool {
        if self.show_effect {
            self.show_effect = false;
            true
        } else if let Some(query) = self.query.take() {
            self.selected = query.return_to;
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
            self.file.map(|layer| (layer, row))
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

    pub(super) fn is_browsing_layers(&self) -> bool {
        self.file.is_none() && self.query.is_none()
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
                        field.key.native_symbol(value).unwrap_or_default()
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

    pub(super) fn render(
        &self,
        frame: &mut Frame,
        area: Rect,
        root: &Path,
        draft: &Draft,
        active: bool,
        editing_query: bool,
    ) -> mouse::Rows {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let mut area = area;
        if let Some(query) = &self.query {
            let sections =
                Layout::vertical([Constraint::Length(1), Constraint::Min(4)]).split(area);
            let label = if query.layer.is_none() {
                "Search all layers"
            } else {
                "Filter layer"
            };
            let caret = if editing_query { "▏" } else { "" };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!("{label}  "), bold),
                    Span::raw(format!("{}{caret}", query.text)),
                ])),
                sections[0],
            );
            area = sections[1];
        }
        let main = if self.is_browsing_layers() {
            area
        } else {
            Layout::vertical([Constraint::Min(4), Constraint::Length(6)]).split(area)[0]
        };
        let rows = mouse::Rows::new(main, 0, 0, self.length(), self.selected);
        let title;
        let items: Vec<_>;
        if !self.is_browsing_layers() {
            let layer = self.query.as_ref().map_or(self.file, |query| query.layer);
            let name = layer
                .map(|index| {
                    let layer = &self.layers[index];
                    format!("{} · {}", layer.kind, layer_name(layer))
                })
                .unwrap_or_else(|| "Profile search results".into());
            title = format!("{name} ({})", self.length());
            items = rows.visible()
                .filter_map(|i| {
                    let (layer_index, field_index) = self.field_position(i)?;
                    let layer = &self.layers[layer_index];
                    let field = &layer.fields[field_index];
                    let pending = draft.profile.get(&field.key);
                    let value = pending.unwrap_or(&field.value);
                    let mut spans = vec![Span::styled(
                        format!(
                            "{}{} {}",
                            if i == self.selected { '>' } else { ' ' },
                            if pending.is_some() { '*' } else { ' ' },
                            field.key.label()
                        ),
                        syntax::accent(Style::default(), Color::LightCyan),
                    )];
                    spans.push(Span::raw(" = "));
                    spans.extend(syntax::line(value, Style::default()).spans);
                    if self
                        .query
                        .as_ref()
                        .is_some_and(|query| query.layer.is_none())
                    {
                        spans.push(Span::styled(
                            format!("  · {}", layer_name(layer)),
                            Style::default().add_modifier(Modifier::DIM),
                        ));
                    }
                    Some(highlight(Line::from(spans), i == self.selected && active))
                })
                .collect();
            let info = Rect::new(
                area.x,
                main.bottom(),
                area.width,
                area.bottom().saturating_sub(main.bottom()),
            );
            if let Some(field) = self.field() {
                let value = draft.profile.get(&field.key).unwrap_or(&field.value);
                let action = if field.editable {
                    "Space Edit value · i Compare the draft field"
                } else {
                    "Read-only in this session"
                };
                let mut lines = vec![
                    Line::styled(
                        field
                            .key
                            .source
                            .strip_prefix(root)
                            .unwrap_or(&field.key.source)
                            .display()
                            .to_string(),
                        bold,
                    ),
                    syntax::line(value, Style::default()),
                    Line::from(action),
                ];
                if let Some(symbol) = field.key.native_symbol(value) {
                    lines.push(syntax::line(
                        &format!("Native request · {symbol}"),
                        Style::default(),
                    ));
                }
                frame.render_widget(
                    Paragraph::new(lines)
                        .wrap(Wrap { trim: false })
                        .block(super::pane_block("Value", false)),
                    info,
                );
            }
        } else {
            title = "Profile layers · inheritance and overlay order".into();
            items = rows.visible()
                .map(|i| {
                    let layer = &self.layers[i];
                    let name = layer
                        .path
                        .strip_prefix(root)
                        .unwrap_or(&layer.path)
                        .display();
                    let marker = if i == self.selected { '>' } else { ' ' };
                    let line = Line::from(vec![
                        Span::styled(format!("{marker} {}  ", layer.kind), syntax::accent(bold, Color::LightCyan)),
                        Span::raw(name.to_string()),
                    ]);
                    highlight(line, i == self.selected && active)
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
            frame.render_widget(List::new(items).block(block), main);
        }
        rows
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

fn highlight(line: Line<'static>, selected: bool) -> Line<'static> {
    if selected {
        line.style(Style::default().add_modifier(Modifier::BOLD))
    } else {
        line
    }
}
