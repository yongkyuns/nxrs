//! Color native symbols and TOML values in terminal views.
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(super) fn accent(base: Style, color: Color) -> Style {
    if std::env::var_os("NO_COLOR").is_some() {
        base
    } else {
        base.fg(color)
    }
}

pub(super) fn value(text: &str) -> Line<'static> {
    let base = Style::default();
    match text {
        "On (y)" | "On" => Line::styled(text.to_owned(), accent(base, Color::LightGreen)),
        "Module (m)" | "Module" => Line::styled(text.to_owned(), accent(base, Color::LightYellow)),
        "Off (n)" | "Off" => Line::styled(text.to_owned(), base.add_modifier(Modifier::DIM)),
        _ => line(text, base),
    }
}

pub(super) fn line(text: &str, base: Style) -> Line<'static> {
    if std::env::var_os("NO_COLOR").is_some() {
        return Line::styled(text.to_owned(), base);
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        let color = if matches!(first, '"' | '\'') {
            while let Some((_, ch)) = chars.next() {
                if ch == '\\' && first == '"' {
                    chars.next();
                } else if ch == first {
                    break;
                }
            }
            Some(Color::LightGreen)
        } else if first.is_alphanumeric() || matches!(first, '_' | '-') {
            while chars
                .peek()
                .is_some_and(|(_, ch)| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
            {
                chars.next();
            }
            let word = &text[start..chars.peek().map_or(text.len(), |(end, _)| *end)];
            if word.starts_with("CONFIG_") {
                Some(Color::LightCyan)
            } else if matches!(word, "true" | "y") {
                Some(Color::LightGreen)
            } else if matches!(word, "false" | "n") {
                Some(Color::Gray)
            } else if word == "m" {
                Some(Color::LightYellow)
            } else if word.parse::<f64>().is_ok()
                || word
                    .strip_prefix("0x")
                    .is_some_and(|digits| u64::from_str_radix(digits, 16).is_ok())
            {
                Some(Color::LightMagenta)
            } else {
                None
            }
        } else if matches!(first, '=' | '!' | '&' | '|' | '<' | '>' | '[' | ']' | '→') {
            Some(Color::LightYellow)
        } else {
            None
        };
        let end = chars.peek().map_or(text.len(), |(end, _)| *end);
        let span = &text[start..end];
        let style = color.map_or(base, |color| base.fg(color));
        if let Some(previous) = spans.last_mut().filter(|previous| previous.style == style) {
            previous.content.to_mut().push_str(span);
        } else {
            spans.push(Span::styled(span.to_owned(), style));
        }
    }
    Line::from(spans)
}
