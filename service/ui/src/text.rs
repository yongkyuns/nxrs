use crate::Font;
use display::graphics::{Area, Raster};

/// Allocation-free native-pixel text with four-bit coverage masks.
pub trait TextCanvas {
    /// Draw an ASCII label (plus © in caption and label fonts). Unsupported
    /// bytes are blank. The origin is the top of the font's line cell.
    fn text(&mut self, x: i32, y: i32, text: &[u8], font: &Font, color: u16);
}

// Quantized weights span 0..=16, so RGB565 channels can be blended with
// shifts and integer rounding. Red and blue occupy separate bit fields.
fn blend(background: u16, foreground: u16, coverage: u8) -> u16 {
    if coverage == 15 {
        return foreground;
    }
    // Extract separated color groups before weighting the packed channels.
    let weight = u32::from(coverage + (coverage >> 3));
    let inverse = 16 - weight;
    let foreground = u32::from(foreground);
    let background = u32::from(background);
    let rb =
        (((foreground & 0xf81f) * weight + (background & 0xf81f) * inverse + 0x4008) >> 4) & 0xf81f;
    let g =
        (((foreground & 0x07e0) * weight + (background & 0x07e0) * inverse + 0x0100) >> 4) & 0x07e0;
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
                    let coverage = (packed[column / 2] >> (4 * (column % 2))) & 15;
                    if coverage != 0 {
                        *pixel = blend(*pixel, color, coverage);
                    }
                }
            }
            x = x.saturating_add(i32::from(glyph.advance));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::blend;

    #[test]
    fn packed_blend_matches_each_rgb565_channel() {
        for background in [0, 0xffff, 0xf800, 0x07e0, 0x001f, 0x1126] {
            for foreground in [0, 0xffff, 0xf800, 0x07e0, 0x001f, 0xfda6] {
                for coverage in 0..16 {
                    let weight = u16::from(coverage + (coverage >> 3));
                    let mut expected = 0;
                    for (shift, mask) in [(11, 31), (5, 63), (0, 31)] {
                        let bg = (background >> shift) & mask;
                        let fg = (foreground >> shift) & mask;
                        expected |= ((bg * (16 - weight) + fg * weight + 8) / 16) << shift;
                    }
                    assert_eq!(blend(background, foreground, coverage), expected);
                }
            }
        }
    }
}
