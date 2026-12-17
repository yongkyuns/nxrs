//! Browse the authored profile and each overlay using the same draft as Kconfig.
use super::syntax;
use nxrs_build::config_edit::{Draft, Field, FieldKey, Layer};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, Paragraph, Wrap},
    Frame,
};
use std::path::Path;

pub(super) struct Browser {
    pub(super) layers: Vec<Layer>,
    pub(super) file: Option<usize>,
    pub(super) selected: usize,
    pub(super) show_effect: bool,
    pub(super) effect: Option<(FieldKey, Option<String>)>,
}

impl Browser {
    pub(super) fn new(layers: Vec<Layer>) -> Self {
        Self {
            layers,
            file: None,
            selected: 0,
            show_effect: false,
            effect: None,
        }
    }

    pub(super) fn field(&self) -> Option<&Field> {
        self.layers.get(self.file?)?.fields.get(self.selected)
    }

    pub(super) fn length(&self) -> usize {
        self.file
            .map_or(self.layers.len(), |index| self.layers[index].fields.len())
    }

    pub(super) fn open_file(&mut self) {
        if self.file.is_none() && self.selected < self.layers.len() {
            self.file = Some(self.selected);
            self.selected = 0;
        }
    }

    /// Returns false at the top level so the caller can return to NuttX.
    pub(super) fn back(&mut self) -> bool {
        if self.show_effect {
            self.show_effect = false;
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

    pub(super) fn render(
        &self,
        frame: &mut Frame,
        area: Rect,
        root: &Path,
        draft: &Draft,
        active: bool,
    ) {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let main = if self.file.is_some() {
            Layout::vertical([Constraint::Min(4), Constraint::Length(6)]).split(area)[0]
        } else {
            area
        };
        let offset = self
            .selected
            .saturating_sub(main.height.saturating_sub(3) as usize);
        let visible = usize::from(main.height.saturating_sub(2));
        let title;
        let items: Vec<_>;
        if let Some(index) = self.file {
            let layer = &self.layers[index];
            title = format!(
                "{} · {}",
                layer.kind,
                layer.path.file_name().unwrap_or_default().to_string_lossy()
            );
            items = layer
                .fields
                .iter()
                .enumerate()
                .skip(offset)
                .take(visible)
                .map(|(i, field)| {
                    let pending = draft.profile.get(&field.key);
                    let value = pending.unwrap_or(&field.value);
                    let mut spans = vec![Span::styled(
                        format!(
                            "{} {} = ",
                            if pending.is_some() { '*' } else { ' ' },
                            field.key.label()
                        ),
                        bold,
                    )];
                    spans.extend(syntax::line(value, Style::default()).spans);
                    highlight(Line::from(spans), i == self.selected && active)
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
                    Line::styled(field.key.label(), bold),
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
            items = self
                .layers
                .iter()
                .enumerate()
                .skip(offset)
                .take(visible)
                .map(|(i, layer)| {
                    let name = layer
                        .path
                        .strip_prefix(root)
                        .unwrap_or(&layer.path)
                        .display();
                    let line =
                        Line::from(vec![Span::styled(format!("{}  {name}", layer.kind), bold)]);
                    highlight(line, i == self.selected && active)
                })
                .collect();
        }
        frame.render_widget(
            List::new(items).block(super::pane_block(&title, active)),
            main,
        );
    }
}

fn highlight(line: Line<'static>, selected: bool) -> Line<'static> {
    if selected {
        line.style(Style::default().add_modifier(Modifier::REVERSED))
    } else {
        line
    }
}
