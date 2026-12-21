use crossterm::event::KeyCode;
use ratatui::layout::{Margin, Position, Rect};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Areas {
    pub toolbar: [Option<(Rect, KeyCode)>; 6],
    pub list: Rows,
    pub detail: Rect,
    pub popup: Rows,
}

/// The hit area is derived from the same visible rows passed to Ratatui.
#[derive(Clone, Copy, Default)]
pub(super) struct Rows {
    pub area: Rect,
    first: usize,
    count: usize,
}

impl Rows {
    pub fn new(block: Rect, top: u16, bottom: u16, length: usize, selected: usize) -> Self {
        let mut area = block.inner(Margin::new(1, 1));
        area.y = area.y.saturating_add(top);
        area.height = area.height.saturating_sub(top.saturating_add(bottom));
        let first = selected.saturating_sub(usize::from(area.height.saturating_sub(1)));
        let count = length.saturating_sub(first).min(usize::from(area.height));
        Self { area, first, count }
    }

    pub fn visible(self) -> Range<usize> {
        self.first..self.first + self.count
    }

    pub fn at(self, point: Position) -> Option<usize> {
        if !self.area.contains(point) {
            return None;
        }
        self.visible().nth(usize::from(point.y - self.area.y))
    }

    pub fn selection(
        self,
        point: Position,
        step: i16,
        selected: usize,
        length: usize,
    ) -> Option<usize> {
        if step == 0 {
            self.at(point)
        } else {
            (self.count != 0 && self.area.contains(point)).then(|| {
                selected
                    .saturating_add_signed(isize::from(step))
                    .min(length.saturating_sub(1))
            })
        }
    }
}
