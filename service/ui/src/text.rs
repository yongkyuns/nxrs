use crate::Font;
use display::graphics::{Area, Raster};

/// Allocation-free native-pixel text with two-bit coverage masks.
pub trait TextCanvas {
    /// Draw an ASCII label (plus © in caption and label fonts). Unsupported
    /// bytes are blank. The origin is the top of the font's line cell.
    fn text(&mut self, x: i32, y: i32, text: &[u8], font: &Font, color: u16);
}

// The intermediate coverage levels are one and three quarters. Red and blue
// can be blended together without crossing their separated bit fields.
fn blend(background: u16, foreground: u16, coverage: u8) -> u16 {
    if coverage == 3 {
        return foreground;
    }
    // Extract separated color groups before weighting the packed channels.
    let weight = if coverage == 1 { 1 } else { 3 };
    let inverse = 4 - weight;
    let foreground = u32::from(foreground);
    let background = u32::from(background);
    let rb =
        (((foreground & 0xf81f) * weight + (background & 0xf81f) * inverse + 0x1002) >> 2) & 0xf81f;
    let g =
        (((foreground & 0x07e0) * weight + (background & 0x07e0) * inverse + 0x0040) >> 2) & 0x07e0;
    (rb | g) as u16
}

impl TextCanvas for Raster<'_> {
    fn text(&mut self, mut x: i32, y: i32, text: &[u8], font: &Font, color: u16) {
        if !self.intersects_rows(y, font.height()) {
            return;
        }
        let right = self.area().x + self.area().w;
        for &byte in text {
            if x >= right {
                break;
            }
            let glyph = font.glyph(byte);
            let top = y.saturating_add(i32::from(glyph.top));
            let area = Area {
                x,
                y: top,
                w: i32::from(glyph.advance),
                h: i32::from(glyph.rows),
            };
            for (left, row, output) in self.rows_mut(area) {
                let row_start = (row - top) as usize * glyph.stride;
                let packed = &glyph.mask[row_start..row_start + glyph.stride];
                let start = (left - x) as usize;
                for (column, pixel) in (start..).zip(output) {
                    let coverage = (packed[column / 4] >> (2 * (column % 4))) & 3;
                    if coverage != 0 {
                        *pixel = blend(*pixel, color, coverage);
                    }
                }
            }
            x = x.saturating_add(i32::from(glyph.advance));
        }
    }
}
