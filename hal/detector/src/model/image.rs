use crate::DeviceError as Error;
use std::vec::Vec;
pub(crate) const MAX_WIDTH: u16 = 640;
pub(crate) const MAX_HEIGHT: u16 = 480;
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};
/// Reserve two RGB scanlines during model construction. The row decoder
/// retains its original MCU/upsampling working storage instead of a full RGB frame.
pub(crate) struct Workspace {
    rows: Vec<u8>,
}

impl Workspace {
    const BYTES: usize = MAX_WIDTH as usize * 3 * 2;

    pub(crate) fn new() -> Result<Self, Error> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(Self::BYTES)
            .map_err(|_| Error::Model)?;
        rows.resize(Self::BYTES, 0);
        Ok(Self { rows })
    }

    pub(crate) fn resize_image<const SIDE: usize>(
        &mut self,
        image: crate::Image<'_>,
        mut emit: impl FnMut(usize, u8),
        mut resizing: impl FnMut(bool),
    ) -> Result<(), Error> {
        match image.format {
            crate::ImageFormat::Jpeg => {
                self.resize::<SIDE>(image.bytes, image.width, image.height, emit, resizing)
            }
            crate::ImageFormat::Rgb565 | crate::ImageFormat::Yuyv => {
                if SIDE == 0 {
                    return Err(Error::Configuration);
                }
                if image.width == 0
                    || image.height == 0
                    || image.width > MAX_WIDTH
                    || image.height > MAX_HEIGHT
                    || (image.format == crate::ImageFormat::Yuyv && !image.width.is_multiple_of(2))
                    || image.bytes.len() != usize::from(image.width) * usize::from(image.height) * 2
                {
                    return Err(Error::Frame);
                }
                resizing(true);
                let width = usize::from(image.width);
                let height = usize::from(image.height);
                let horizontal = horizontal::<SIDE, 3>(width);
                let (mut upper, rest) = self.rows.split_at_mut(width * 3);
                let mut lower = &mut rest[..width * 3];
                let mut upper_index = usize::MAX;
                let mut lower_index = usize::MAX;
                for y in 0..SIDE {
                    let (y0, y1, dy) = axis::<SIDE>(y, height);
                    if y0 == lower_index && y0 != upper_index {
                        core::mem::swap(&mut upper, &mut lower);
                        core::mem::swap(&mut upper_index, &mut lower_index);
                    }
                    if upper_index != y0 {
                        raw_row(image, width, y0, upper);
                        upper_index = y0;
                    }
                    if lower_index != y1 {
                        raw_row(image, width, y1, lower);
                        lower_index = y1;
                    }
                    resize_row::<SIDE, 3>(upper, lower, &horizontal, y, dy, &mut emit);
                }
                resizing(false);
                Ok(())
            }
        }
    }

    fn resize<const SIDE: usize>(
        &mut self,
        jpeg: &[u8],
        width: u16,
        height: u16,
        mut emit: impl FnMut(usize, u8),
        mut resizing: impl FnMut(bool),
    ) -> Result<(), Error> {
        if SIDE == 0 {
            return Err(Error::Configuration);
        }
        if width == 0
            || height == 0
            || width > MAX_WIDTH
            || height > MAX_HEIGHT
            || jpeg.len() > 153600
            || jpeg.len() < 4
            || !jpeg.starts_with(&[255, 216])
            || !jpeg.ends_with(&[255, 217])
            || !baseline(jpeg)
        {
            return Err(Error::Frame);
        }
        let options = DecoderOptions::default()
            .set_max_width(usize::from(MAX_WIDTH))
            .set_max_height(usize::from(MAX_HEIGHT))
            .set_strict_mode(true)
            .jpeg_set_max_scans(1)
            .jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
        decoder.decode_pixel_headers().map_err(|_| Error::Frame)?;
        let (width, height) = (usize::from(width), usize::from(height));
        if decoder.dimensions() != Some((width, height))
            || !matches!(
                decoder.input_colorspace(),
                Some(ColorSpace::RGB | ColorSpace::YCbCr | ColorSpace::Luma)
            )
            || decoder.output_buffer_size() != Some(width * height * 3)
        {
            return Err(Error::Frame);
        }
        let horizontal = horizontal::<SIDE, 3>(width);
        let (previous, scratch) = self.rows.split_at_mut(width * 3);
        let mut y = 0;
        decoder
            .decode_baseline_rows(scratch, |source, row| {
                // The lower row determines when the output is ready, including
                // repeated rows during enlargement and edge clamping.
                while y < SIDE {
                    let (y0, y1, dy) = axis::<SIDE>(y, height);
                    if y1 > source {
                        break;
                    }
                    resizing(true);
                    let upper = if y0 == y1 { row } else { &*previous };
                    resize_row::<SIDE, 3>(upper, row, &horizontal, y, dy, &mut emit);
                    resizing(false);
                    y += 1;
                }
                previous.copy_from_slice(row);
            })
            .map_err(|_| Error::Frame)?;
        if y != SIDE {
            return Err(Error::Frame);
        }
        Ok(())
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            rows: std::vec![0; Self::BYTES],
        }
    }
}

fn raw_row(image: crate::Image<'_>, width: usize, y: usize, output: &mut [u8]) {
    let start = y * width * 2;
    let row = &image.bytes[start..start + width * 2];
    if image.format == crate::ImageFormat::Yuyv {
        // Full-range BT.601, matching the JPEG decoder's Q14 transform.
        for (&[y0, cb, y1, cr], pixels) in row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(output.as_chunks_mut::<6>().0)
        {
            let cb = i32::from(cb) - 128;
            let cr = i32::from(cr) - 128;
            let r = cr * 22970;
            let g = -11700 * cr - 5638 * cb;
            let b = cb * 29032;
            for (y, pixel) in [y0, y1].into_iter().zip(pixels.as_chunks_mut::<3>().0) {
                let y = i32::from(y) * 16384 + 8191;
                *pixel = [r, g, b].map(|v| ((y + v) >> 14).clamp(0, 255) as u8);
            }
        }
        return;
    }

    for (pixel, rgb) in row
        .as_chunks::<2>()
        .0
        .iter()
        .zip(output.as_chunks_mut::<3>().0)
    {
        let value = u16::from_le_bytes(*pixel);
        let r = (value >> 11) as u8;
        let g = ((value >> 5) & 63) as u8;
        let b = (value & 31) as u8;
        *rgb = [
            (r << 3) | (r >> 2),
            (g << 2) | (g >> 4),
            (b << 3) | (b >> 2),
        ];
    }
}

// Reject progressive/non-8-bit inputs before the decoder allocates pixels.
fn baseline(bytes: &[u8]) -> bool {
    let mut offset = 2;
    while offset + 4 <= bytes.len() {
        if bytes[offset] != 255 {
            return false;
        }
        while offset < bytes.len() && bytes[offset] == 255 {
            offset += 1;
        }
        let Some(&marker) = bytes.get(offset) else {
            return false;
        };
        offset += 1;
        let Some(length_bytes) = bytes.get(offset..offset + 2) else {
            return false;
        };
        let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        if length < 2 || length > bytes.len() - offset {
            return false;
        }
        if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            return marker == 0xc0 && bytes.get(offset + 2) == Some(&8);
        }
        if marker == 0xda || marker == 0xd9 {
            return false;
        }
        offset += length;
    }
    false
}

fn axis<const SIDE: usize>(index: usize, length: usize) -> (usize, usize, u32) {
    let scaled = (((2 * index + 1) * length * 128) / SIDE)
        .saturating_sub(128)
        .min((length - 1) * 256);
    let start = scaled / 256;
    (start, (start + 1).min(length - 1), (scaled % 256) as u32)
}

fn horizontal<const SIDE: usize, const CHANNELS: usize>(
    width: usize,
) -> [(usize, usize, u32); SIDE] {
    core::array::from_fn(|x| {
        let (left, right, fraction) = axis::<SIDE>(x, width);
        (left * CHANNELS, right * CHANNELS, fraction)
    })
}

fn resize_row<const SIDE: usize, const CHANNELS: usize>(
    upper: &[u8],
    lower: &[u8],
    horizontal: &[(usize, usize, u32); SIDE],
    y: usize,
    dy: u32,
    emit: &mut impl FnMut(usize, u8),
) {
    for (x, &(left, right, dx)) in horizontal.iter().enumerate() {
        let a: &[u8; CHANNELS] = upper[left..left + CHANNELS].try_into().unwrap();
        let b: &[u8; CHANNELS] = upper[right..right + CHANNELS].try_into().unwrap();
        let lower_left: &[u8; CHANNELS] = lower[left..left + CHANNELS].try_into().unwrap();
        let d: &[u8; CHANNELS] = lower[right..right + CHANNELS].try_into().unwrap();
        let dx = dx as i32;
        let dy = dy as i32;
        for c in 0..3 {
            let channel = if CHANNELS == 1 { 0 } else { c };
            let a = i32::from(a[channel]);
            let lower_left = i32::from(lower_left[channel]);
            // Separable Q8 interpolation, with rounding only on the final
            // Q16 result. Difference form avoids a fourth multiply.
            let top = (a << 8) + (i32::from(b[channel]) - a) * dx;
            let bottom = (lower_left << 8) + (i32::from(d[channel]) - lower_left) * dx;
            let value = (top << 8) + (bottom - top) * dy;
            emit((y * SIDE + x) * 3 + c, ((value + 32768) >> 16) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resize_channels<const SIDE: usize, const CHANNELS: usize>(
        pixels: &[u8],
        width: usize,
        height: usize,
        mut emit: impl FnMut(usize, u8),
    ) {
        let horizontal = horizontal::<SIDE, CHANNELS>(width);
        let row_bytes = width * CHANNELS;
        for y in 0..SIDE {
            let (y0, y1, dy) = axis::<SIDE>(y, height);
            let upper = &pixels[y0 * row_bytes..(y0 + 1) * row_bytes];
            let lower = &pixels[y1 * row_bytes..(y1 + 1) * row_bytes];
            resize_row::<SIDE, CHANNELS>(upper, lower, &horizontal, y, dy, &mut emit);
        }
    }

    // Frozen scalar pixel-center/Q8 definition, independent of the row/axis
    // optimization. This protects quantized model inputs, not just final labels.
    fn reference<const SIDE: usize>(
        pixels: &[u8],
        width: usize,
        height: usize,
        channels: usize,
    ) -> Vec<u8> {
        let mut result = Vec::new();
        for y in 0..SIDE {
            let sy = (((2 * y + 1) * height * 128) / SIDE)
                .saturating_sub(128)
                .min((height - 1) * 256);
            for x in 0..SIDE {
                let sx = (((2 * x + 1) * width * 128) / SIDE)
                    .saturating_sub(128)
                    .min((width - 1) * 256);
                let (dx, dy) = ((sx % 256) as u32, (sy % 256) as u32);
                for c in 0..3 {
                    let at = |x: usize, y: usize| {
                        u32::from(
                            pixels[(y * width + x) * channels + if channels == 1 { 0 } else { c }],
                        )
                    };
                    let (x0, y0) = (sx / 256, sy / 256);
                    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
                    let top = at(x0, y0) * (256 - dx) + at(x1, y0) * dx;
                    let bottom = at(x0, y1) * (256 - dx) + at(x1, y1) * dx;
                    result.push(((top * (256 - dy) + bottom * dy + 32768) >> 16) as u8);
                }
            }
        }
        result
    }

    fn compare<const SIDE: usize>(pixels: &[u8], width: usize, height: usize, channels: usize) {
        let mut actual = std::vec![0; SIDE * SIDE * 3];
        if channels == 1 {
            resize_channels::<SIDE, 1>(pixels, width, height, |i, v| actual[i] = v);
        } else {
            resize_channels::<SIDE, 3>(pixels, width, height, |i, v| actual[i] = v);
        }
        assert_eq!(
            actual,
            reference::<SIDE>(pixels, width, height, channels),
            "{width}x{height} channels={channels} output={SIDE}"
        );
    }

    #[test]
    fn yuyv_requires_even_width_and_preserves_chroma() {
        let mut workspace = Workspace::new().unwrap();
        let mut actual = [0; 12];
        let pixels = [0, 128, 255, 128, 255, 128, 0, 128];
        workspace
            .resize_image::<2>(
                crate::Image::yuyv(&pixels, 2, 2),
                |i, v| actual[i] = v,
                |_| {},
            )
            .unwrap();
        assert_eq!(actual, [0, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0]);
        let colors = [76, 85, 76, 255, 29, 255, 29, 107];
        workspace
            .resize_image::<2>(
                crate::Image::yuyv(&colors, 2, 2),
                |i, v| actual[i] = v,
                |_| {},
            )
            .unwrap();
        assert_eq!(actual, [254, 0, 0, 254, 0, 0, 0, 0, 254, 0, 0, 254]);
        assert_eq!(
            workspace.resize_image::<2>(crate::Image::yuyv(&pixels[..6], 3, 1), |_, _| {}, |_| {}),
            Err(Error::Frame),
        );
    }

    #[test]
    fn raw565_uses_the_same_pixel_center_resize() {
        let width = 17;
        let height = 13;
        let mut raw = Vec::new();
        let mut rgb = Vec::new();
        for i in 0..width * height {
            let word = ((i * 923 + 72) & 0xffff) as u16;
            raw.extend_from_slice(&word.to_le_bytes());
            for (value, maximum) in [(word >> 11, 31), ((word >> 5) & 63, 63), (word & 31, 31)] {
                rgb.push(if maximum == 31 {
                    ((value << 3) | (value >> 2)) as u8
                } else {
                    ((value << 2) | (value >> 4)) as u8
                });
            }
        }
        let mut workspace = Workspace::new().unwrap();
        let mut actual = std::vec![0; 19 * 19 * 3];
        workspace
            .resize_image::<19>(
                crate::Image::rgb565(&raw, width as u16, height as u16),
                |i, v| actual[i] = v,
                |_| {},
            )
            .unwrap();
        assert_eq!(actual, reference::<19>(&rgb, width, height, 3));
        assert_eq!(
            workspace.resize_image::<19>(
                crate::Image::rgb565(&raw[..2], width as u16, height as u16),
                |_, _| panic!("invalid raw frame admitted"),
                |_| {},
            ),
            Err(Error::Frame),
        );
    }

    #[test]
    fn resized_model_inputs_preserve_q8_rounding_edges_and_channel_order() {
        let mut state = 1729u32;
        for (width, height) in [
            (1, 1),
            (2, 3),
            (3, 2),
            (37, 59),
            (320, 240),
            (640, 480),
            (639, 479),
        ] {
            for channels in [1, 3] {
                let pixels: Vec<_> = (0..width * height * channels)
                    .map(|_| {
                        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                        (state >> 24) as u8
                    })
                    .collect();
                compare::<1>(&pixels, width, height, channels);
                compare::<3>(&pixels, width, height, channels);
                compare::<96>(&pixels, width, height, channels);
                compare::<224>(&pixels, width, height, channels);
            }
        }
    }

    #[test]
    fn invalid_geometry_and_output_size_are_rejected_before_indexing() {
        let jpeg = include_bytes!("../../../../tests/nuttx-std/detection/person.jpg");
        let mut workspace = Workspace::new().unwrap();
        assert_eq!(
            workspace.resize::<0>(jpeg, 96, 96, |_, _| {}, |_| {}),
            Err(Error::Configuration)
        );
        for (width, height) in [(0, 96), (96, 0), (95, 96), (641, 96), (96, 481)] {
            assert_eq!(
                workspace.resize::<224>(jpeg, width, height, |_, _| {}, |_| {}),
                Err(Error::Frame)
            );
        }
    }
    #[test]
    fn jpeg_rows_match_full_decode_and_scalar_resize_with_metadata() {
        let mut workspace = Workspace::new().unwrap();
        for jpeg in [
            &include_bytes!("../../../../tests/nuttx-std/detection/person.jpg")[..],
            &include_bytes!("../../../../tests/nuttx-std/detection/background.jpg")[..],
        ] {
            // An EXIF APP1 segment is intentionally not consumed by the detector.
            let mut tagged = Vec::from(&jpeg[..2]);
            tagged.extend_from_slice(&[0xff, 0xe1, 0, 10, b'E', b'x', b'i', b'f', 0, 0, 0, 0]);
            tagged.extend_from_slice(&jpeg[2..]);
            let options = DecoderOptions::default()
                .set_strict_mode(true)
                .jpeg_set_out_colorspace(ColorSpace::RGB);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
            let pixels = decoder.decode().unwrap();
            let (width, height) = decoder.dimensions().unwrap();
            let mut actual = std::vec![0; 224 * 224 * 3];
            workspace
                .resize::<224>(
                    &tagged,
                    width as u16,
                    height as u16,
                    |i, v| actual[i] = v,
                    |_| {},
                )
                .unwrap();
            assert_eq!(actual, reference::<224>(&pixels, width, height, 3));
            assert_eq!(workspace.rows.capacity(), Workspace::BYTES);
        }
    }
    #[test]
    fn detector_rejects_multi_scan_baseline_without_changing_the_general_decoder() {
        let jpeg = include_bytes!("../../../../tests/nuttx-std/detection/multiscan.jpg");
        let mut decoder = JpegDecoder::new(ZCursor::new(jpeg));
        assert_eq!(decoder.decode().unwrap().len(), 16 * 16 * 3);
        let mut workspace = Workspace::new().unwrap();
        assert_eq!(
            workspace.resize::<96>(jpeg, 16, 16, |_, _| panic!("invalid scan admitted"), |_| {}),
            Err(Error::Frame)
        );
    }
}
