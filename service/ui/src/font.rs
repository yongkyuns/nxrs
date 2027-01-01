//! Fixed native-pixel glyphs generated offline into flash-resident masks.
const CAPTION: &[u8] = include_bytes!("../fonts/caption.bin");
const LABEL: &[u8] = include_bytes!("../fonts/label.bin");
const VALUE: &[u8] = include_bytes!("../fonts/value.bin");
const DIGITS: &[u8] = include_bytes!("../fonts/digits.bin");
const ASCII_COUNT: usize = 96;
const DIGIT_COUNT: usize = 13;
const ENTRY: usize = 5;

/// Native sizes shared by product layouts. Digits use fixed-width numerals.
pub struct Font {
    data: &'static [u8],
    digits: bool,
}

impl Font {
    // Each size refers to its own asset, so products that never select a
    // size do not need to link its glyph data.
    /// Small bitmap type for captions.
    pub const CAPTION: &'static Self = &Self {
        data: CAPTION,
        digits: false,
    };
    /// Bitmap type for ordinary labels.
    pub const LABEL: &'static Self = &Self {
        data: LABEL,
        digits: false,
    };
    /// Larger value text with fixed-width numerals.
    pub const VALUE: &'static Self = &Self {
        data: VALUE,
        digits: true,
    };
    /// Bitmap type with fixed-width numerals for prominent numeric displays.
    pub const DIGITS: &'static Self = &Self {
        data: DIGITS,
        digits: true,
    };

    /// Line height, in native display pixels.
    pub const fn height(&self) -> i32 {
        self.data[0] as i32
    }

    /// Upper bound for one glyph's advance, for bounded layout workspaces.
    pub const fn max_advance(&self) -> i32 {
        self.data[1] as i32
    }

    /// The proportional layout width, including each glyph's advance.
    pub fn width(&self, text: &[u8]) -> i32 {
        text.iter().fold(0_i32, |width, &byte| {
            width.saturating_add(i32::from(self.glyph(byte).advance))
        })
    }

    /// Nonempty vertical ink extent within the line cell.
    pub fn ink_rows(&self, text: &[u8]) -> std::ops::Range<i32> {
        let mut top = self.height();
        let mut bottom = 0;
        for &byte in text {
            let glyph = self.glyph(byte);
            if glyph.rows != 0 {
                top = top.min(i32::from(glyph.top));
                bottom = bottom.max(i32::from(glyph.top) + i32::from(glyph.rows));
            }
        }
        top.min(bottom)..bottom
    }

    /// Longest prefix fitting the requested width.
    pub fn fit<'a>(&self, text: &'a [u8], max_width: i32) -> &'a [u8] {
        let mut width = 0_i32;
        for (index, &byte) in text.iter().enumerate() {
            width = width.saturating_add(i32::from(self.glyph(byte).advance));
            if width > max_width {
                return &text[..index];
            }
        }
        text
    }

    pub(super) fn glyph(&self, byte: u8) -> Glyph {
        let (index, count) = if self.digits {
            (
                match byte {
                    b'0'..=b'9' => usize::from(byte - b'0'),
                    b':' => 10,
                    b'-' => 11,
                    _ => 12,
                },
                DIGIT_COUNT,
            )
        } else {
            (
                match byte {
                    32..=126 => usize::from(byte - 32),
                    0xa9 => ASCII_COUNT - 1,
                    _ => 0,
                },
                ASCII_COUNT,
            )
        };
        let data = self.data;
        let entry = 2 + index * ENTRY;
        let offset = usize::from(u16::from_le_bytes([data[entry], data[entry + 1]]));
        let advance = data[entry + 2];
        let top = data[entry + 3];
        let rows = data[entry + 4];
        let stride = usize::from(advance).div_ceil(2);
        let start = 2 + count * ENTRY + offset;
        Glyph {
            advance,
            top,
            rows,
            stride,
            mask: &data[start..start + stride * usize::from(rows)],
        }
    }
}

pub(super) struct Glyph {
    pub advance: u8,
    pub top: u8,
    pub rows: u8,
    pub stride: usize,
    pub mask: &'static [u8],
}
