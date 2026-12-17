use ratatui::{
    layout::Constraint,
    style::{Modifier, Style},
    widgets::{Cell, Row},
};

pub(super) const MARK: Constraint = Constraint::Length(2);

pub(super) fn header<const N: usize>(labels: [&'static str; N]) -> Row<'static> {
    row(false, false, labels.map(Cell::from))
        .style(Style::default().add_modifier(Modifier::BOLD | Modifier::DIM))
}

pub(super) fn row(
    selected: bool,
    edited: bool,
    cells: impl IntoIterator<Item = Cell<'static>>,
) -> Row<'static> {
    let marker = match (selected, edited) {
        (true, true) => ">*",
        (true, false) => ">",
        (false, true) => " *",
        (false, false) => "",
    };
    Row::new(std::iter::once(Cell::from(marker)).chain(cells)).style(Style::default().add_modifier(
        if selected {
            Modifier::BOLD
        } else {
            Modifier::empty()
        },
    ))
}
