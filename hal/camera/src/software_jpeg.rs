//! Synchronous, bounded conversion for raw camera providers.
use crate::{Camera, Capture, DeviceError, Format, FrameSelection, JpegQuality, PixelFormat};
use jpeg_encoder::{
    DefaultOperations, Encoder, EncodingError, ImageBuffer, JpegColorType, Operations,
};
use std::{io, marker::PhantomData, vec::Vec};

/// A codec can use a scoped numerical context for the synchronous encode.
pub(crate) trait CameraOperations: Operations {
    fn run<T>(operation: impl FnOnce() -> T) -> T {
        operation()
    }
}

impl CameraOperations for DefaultOperations {}

/// Adapt a borrowed raw-camera source to JPEG using the target's selected codec.
/// The original pixels remain available through `Camera::source_frame`.
pub fn encode_jpeg(source: impl Camera) -> impl Camera {
    SoftwareJpeg::<_, crate::platform::JpegOperations>::with_operations(source)
}

pub(crate) struct SoftwareJpeg<C, O = DefaultOperations> {
    camera: C,
    quality: u8,
    active: Option<(Format, Format)>,
    pending: Option<Capture>,
    source: Option<Capture>,
    operations: PhantomData<O>,
}

impl<C: Camera, O: CameraOperations> SoftwareJpeg<C, O> {
    pub(crate) fn with_operations(camera: C) -> Self {
        Self {
            camera,
            quality: 81,
            active: None,
            pending: None,
            source: None,
            operations: PhantomData,
        }
    }
}

impl<C: Camera, O: CameraOperations> Camera for SoftwareJpeg<C, O> {
    fn set_frame_selection(&mut self, selection: FrameSelection) -> Result<(), DeviceError> {
        self.camera.set_frame_selection(selection)
    }

    fn superseded_frames(&self) -> Option<u64> {
        self.camera.superseded_frames()
    }

    fn set_jpeg_quality(&mut self, quality: JpegQuality) -> Result<(), DeviceError> {
        if self.active.is_some() {
            return Err(DeviceError::Busy);
        }
        self.quality = quality.get();
        Ok(())
    }

    fn start(&mut self, requested: Format) -> Result<Format, DeviceError> {
        if self.active.is_some() {
            return Err(DeviceError::Busy);
        }
        if requested.pixels != PixelFormat::Jpeg {
            let actual = self.camera.start(requested)?;
            self.active = Some((actual, actual));
            return Ok(actual);
        }
        if requested.width == 0
            || requested.height == 0
            || requested.width > 640
            || requested.height > 480
        {
            return Err(DeviceError::Unsupported);
        }
        let raw = Format {
            pixels: PixelFormat::Rgb565,
            ..requested
        };
        // Prefer the sensor's native YCbCr data for JPEG. RGB565-only cameras
        // use the same conversion API and fall back on capability refusal.
        let yuyv = Format {
            pixels: PixelFormat::Yuyv,
            ..requested
        };
        let source = if yuyv.raw_len().is_some() {
            match self.camera.start(yuyv) {
                Ok(actual) if actual == yuyv => actual,
                Ok(_) => {
                    self.camera.stop()?;
                    self.camera.start(raw)?
                }
                Err(DeviceError::Unsupported) => {
                    self.camera.stop()?;
                    self.camera.start(raw)?
                }
                Err(error) => return Err(error),
            }
        } else {
            self.camera.start(raw)?
        };
        if source != raw && source != yuyv {
            self.camera.stop()?;
            return Err(DeviceError::Unsupported);
        }
        self.active = Some((requested, source));
        Ok(requested)
    }

    // Keep the codec separately linkable for instruction RAM placement.
    #[inline(never)]
    fn poll_frame(
        &mut self,
        now_ms: u64,
        destination: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError> {
        self.source = None;
        let (format, source) = self.active.ok_or(DeviceError::Io)?;
        if format.pixels != PixelFormat::Jpeg {
            return self.camera.poll_frame(now_ms, destination);
        }
        if self.pending.is_none() {
            let Some((capture, raw)) = self.camera.poll_frame_ref(now_ms)? else {
                return Ok(None);
            };
            if capture.format != source
                || source.raw_len() != Some(raw.len())
                || capture.len != raw.len()
            {
                return Err(DeviceError::InvalidData);
            }
            self.pending = Some(capture);
        }
        let capture = self.pending.ok_or(DeviceError::Io)?;
        let (retained, raw) = self.camera.source_frame().ok_or(DeviceError::Io)?;
        if retained != capture || raw.len() != capture.len {
            return Err(DeviceError::InvalidData);
        }
        let image = RawImage {
            bytes: raw,
            format: source,
        };
        let capacity = destination.len();
        let mut output = destination;
        let encoded = O::run(|| {
            Encoder::new(&mut output, self.quality).encode_image_with_operations::<_, O>(image)
        });
        match encoded {
            Ok(()) => {
                self.pending = None;
                self.source = Some(capture);
                Ok(Some(Capture {
                    format,
                    len: capacity - output.len(),
                    timestamp_ms: capture.timestamp_ms,
                }))
            }
            Err(EncodingError::IoError(error)) if error.kind() == io::ErrorKind::WriteZero => {
                Err(DeviceError::Full)
            }
            Err(_) => {
                self.pending = None;
                Err(DeviceError::InvalidData)
            }
        }
    }

    fn poll_frame_ref(&mut self, now_ms: u64) -> Result<Option<(Capture, &[u8])>, DeviceError> {
        let (format, _) = self.active.ok_or(DeviceError::Io)?;
        if format.pixels == PixelFormat::Jpeg {
            return Err(DeviceError::Unsupported);
        }
        self.camera.poll_frame_ref(now_ms)
    }

    fn source_frame(&self) -> Option<(Capture, &[u8])> {
        if self
            .active
            .is_some_and(|(format, _)| format.pixels != PixelFormat::Jpeg)
        {
            return self.camera.source_frame();
        }
        let capture = self.source?;
        self.camera
            .source_frame()
            .filter(|(retained, bytes)| *retained == capture && bytes.len() == capture.len)
    }

    fn next_poll_at_ms(&self) -> Option<u64> {
        if self.pending.is_some() {
            Some(0)
        } else {
            self.camera.next_poll_at_ms()
        }
    }

    fn discarded_frames(&self) -> Option<u64> {
        self.camera.discarded_frames()
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.camera.stop()?;
        self.pending = None;
        self.source = None;
        self.active = None;
        Ok(())
    }
}

struct RawImage<'a> {
    bytes: &'a [u8],
    format: Format,
}

impl ImageBuffer for RawImage<'_> {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        JpegColorType::Ycbcr
    }
    fn width(&self) -> u16 {
        self.format.width
    }
    fn height(&self) -> u16 {
        self.format.height
    }
    fn direct_blocks(&self) -> bool {
        self.format.pixels == PixelFormat::Yuyv
    }

    fn fill_block(
        &self,
        component: usize,
        (x, y): (usize, usize),
        (col_stride, row_stride): (usize, usize),
        block: &mut [i16; 64],
    ) {
        let width = usize::from(self.format.width);
        let height = usize::from(self.format.height);
        for (index, output) in block.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let start = (y + index * row_stride).min(height - 1) * width * 2;
            let row = &self.bytes[start..start + width * 2];
            match (component, col_stride) {
                (0, 1) if x + 8 <= width => {
                    for (sample, &pair) in
                        output.iter_mut().zip(row[x * 2..][..16].as_chunks::<2>().0)
                    {
                        *sample = i16::from(pair[0]) - 128;
                    }
                }
                (1 | 2, 2) if x.is_multiple_of(2) && x + 16 <= width => {
                    let offset = component * 2 - 1;
                    for (sample, pair) in
                        output.iter_mut().zip(row[x * 2..][..32].as_chunks::<4>().0)
                    {
                        *sample = i16::from(pair[offset]) - 128;
                    }
                }
                _ => {
                    for (index, sample) in output.iter_mut().enumerate() {
                        let pixel = (x + index * col_stride).min(width - 1);
                        let offset = if component == 0 {
                            pixel * 2
                        } else {
                            pixel / 2 * 4 + component * 2 - 1
                        };
                        *sample = i16::from(row[offset]) - 128;
                    }
                }
            }
        }
    }

    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let width = usize::from(self.format.width);
        let offset = usize::from(y) * width * 2;
        let row = &self.bytes[offset..offset + width * 2];
        let [luma, cb, cr, _] = buffers;
        let luma = append_row(luma, width);
        let cb = append_row(cb, width);
        let cr = append_row(cr, width);
        if self.format.pixels == PixelFormat::Yuyv {
            for ((&[y0, u, y1, v], y), (cb, cr)) in row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(luma.as_chunks_mut::<2>().0)
                .zip(
                    cb.as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(cr.as_chunks_mut::<2>().0),
                )
            {
                *y = [y0, y1];
                *cb = [u, u];
                *cr = [v, v];
            }
            return;
        }
        for ((&pair, y), (cb, cr)) in row
            .as_chunks::<2>()
            .0
            .iter()
            .zip(luma)
            .zip(cb.iter_mut().zip(cr))
        {
            let pixel = u16::from_le_bytes(pair);
            let r = (pixel >> 11) as u8;
            let g = ((pixel >> 5) & 63) as u8;
            let b = (pixel & 31) as u8;
            let (luma_value, cb_value, cr_value) = jpeg_encoder::rgb_to_ycbcr(
                (r << 3) | (r >> 2),
                (g << 2) | (g >> 4),
                (b << 3) | (b >> 2),
            );
            *y = luma_value;
            *cb = cb_value;
            *cr = cr_value;
        }
    }
}

// The encoder owns the MCU-row vectors. Extend each once, then fill the
// admitted slices directly rather than growing three vectors per pixel.
fn append_row(buffer: &mut Vec<u8>, width: usize) -> &mut [u8] {
    let start = buffer.len();
    buffer.resize(start + width, 0);
    &mut buffer[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RawCamera {
        format: Option<Format>,
        reads: usize,
        yuyv: bool,
        retained: Option<Capture>,
        bytes: [u8; 16 * 16 * 2],
    }
    impl Camera for RawCamera {
        fn start(&mut self, format: Format) -> Result<Format, DeviceError> {
            if format.pixels != PixelFormat::Rgb565
                && !(self.yuyv && format.pixels == PixelFormat::Yuyv)
            {
                return Err(DeviceError::Unsupported);
            }
            self.format = Some(format);
            Ok(format)
        }
        fn poll_frame(
            &mut self,
            now_ms: u64,
            bytes: &mut [u8],
        ) -> Result<Option<Capture>, DeviceError> {
            let Some((capture, source)) = self.poll_frame_ref(now_ms)? else {
                return Ok(None);
            };
            if bytes.len() < capture.len {
                return Err(DeviceError::Full);
            }
            bytes[..capture.len].copy_from_slice(source);
            Ok(Some(capture))
        }
        fn poll_frame_ref(&mut self, now_ms: u64) -> Result<Option<(Capture, &[u8])>, DeviceError> {
            self.reads += 1;
            for pixel in self.bytes.as_chunks_mut::<2>().0 {
                pixel.copy_from_slice(&[0, 0xf8]);
            }
            let capture = Capture {
                format: self.format.ok_or(DeviceError::Io)?,
                len: self.bytes.len(),
                timestamp_ms: now_ms,
            };
            self.retained = Some(capture);
            Ok(Some((capture, &self.bytes)))
        }
        fn source_frame(&self) -> Option<(Capture, &[u8])> {
            self.retained
                .map(|capture| (capture, self.bytes.as_slice()))
        }
        fn stop(&mut self) -> Result<(), DeviceError> {
            self.format = None;
            self.retained = None;
            Ok(())
        }
    }

    #[test]
    fn direct_yuyv_blocks_match_row_encoding_including_padded_edges() {
        struct RowInput<'a>(RawImage<'a>);
        impl ImageBuffer for RowInput<'_> {
            fn get_jpeg_color_type(&self) -> JpegColorType {
                self.0.get_jpeg_color_type()
            }
            fn width(&self) -> u16 {
                self.0.width()
            }
            fn height(&self) -> u16 {
                self.0.height()
            }
            fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
                self.0.fill_buffers(y, buffers);
            }
        }
        for (width, height, reference) in [
            (320, 240, [0x58be61c8d2396139, 0xf1d4d589361a6c99]),
            (34, 18, [0xd8625abfd3ac1fca, 0xfd3ea008c7a5243c]),
            (2, 1, [0xa3af2f15b354896e, 0x523d9beceb5f79fb]),
        ] {
            let format = Format {
                width,
                height,
                pixels: PixelFormat::Yuyv,
            };
            let pixels: Vec<_> = (0..format.raw_len().unwrap())
                .map(|i| ((i.wrapping_mul(73) ^ (i >> 3)) & 255) as u8)
                .collect();
            for (quality, reference_hash) in [81, 95].into_iter().zip(reference) {
                let mut expected = Vec::new();
                Encoder::new(&mut expected, quality)
                    .encode_image_with_operations::<_, DefaultOperations>(RowInput(RawImage {
                        bytes: &pixels,
                        format,
                    }))
                    .unwrap();
                let mut actual = Vec::new();
                Encoder::new(&mut actual, quality)
                    .encode_image_with_operations::<_, DefaultOperations>(RawImage {
                        bytes: &pixels,
                        format,
                    })
                    .unwrap();
                let hash = expected.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
                    (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
                });
                assert_eq!(hash, reference_hash, "reference JPEG changed");
                assert_eq!(actual, expected, "{width}x{height}, quality {quality}");
            }
        }
    }

    #[test]
    fn yuyv_native_source_is_selected_and_encoded() {
        let mut camera = SoftwareJpeg::<_>::with_operations(RawCamera {
            format: None,
            reads: 0,
            yuyv: true,
            retained: None,
            bytes: [0; 16 * 16 * 2],
        });
        let requested = Format {
            width: 16,
            height: 16,
            pixels: PixelFormat::Jpeg,
        };
        assert_eq!(camera.start(requested).unwrap(), requested);
        let mut jpeg = [0; 2048];
        let capture = camera.poll_frame(10, &mut jpeg).unwrap().unwrap();
        assert_eq!(
            camera.source_frame().unwrap().0.format.pixels,
            PixelFormat::Yuyv
        );
        assert!(jpeg[..capture.len].starts_with(&[0xff, 0xd8]));
        assert!(jpeg[..capture.len].ends_with(&[0xff, 0xd9]));
        camera.stop().unwrap();
    }

    #[test]
    fn raw_capture_encodes_baseline_and_retains_the_frame_on_short_output() {
        let mut camera = SoftwareJpeg::<_>::with_operations(RawCamera {
            format: None,
            reads: 0,
            yuyv: false,
            retained: None,
            bytes: [0; 16 * 16 * 2],
        });
        let requested = Format {
            width: 16,
            height: 16,
            pixels: PixelFormat::Jpeg,
        };
        camera
            .set_jpeg_quality(JpegQuality::new(81).unwrap())
            .unwrap();
        assert_eq!(camera.start(requested).unwrap(), requested);
        assert_eq!(
            camera.set_jpeg_quality(JpegQuality::new(90).unwrap()),
            Err(DeviceError::Busy)
        );
        assert_eq!(camera.poll_frame(5, &mut [0; 8]), Err(DeviceError::Full));
        let mut output = [0; 2048];
        let frame = camera.poll_frame(7, &mut output).unwrap().unwrap();
        assert_eq!(
            (frame.format, frame.timestamp_ms, camera.camera.reads),
            (requested, 5, 1)
        );
        let (source, raw) = camera.source_frame().unwrap();
        assert_eq!(source.timestamp_ms, frame.timestamp_ms);
        assert_eq!(source.format.pixels, PixelFormat::Rgb565);
        assert_eq!(raw.len(), 16 * 16 * 2);
        assert_eq!(&raw[..2], &[0, 0xf8]);
        assert_eq!(&output[..2], &[0xff, 0xd8]);
        assert_eq!(&output[frame.len - 2..frame.len], &[0xff, 0xd9]);
        assert!(
            output[..frame.len]
                .windows(2)
                .any(|marker| marker == [0xff, 0xc0])
        );
        camera.stop().unwrap();
        assert!(camera.source_frame().is_none());
        camera.start(requested).unwrap();
        assert!(camera.poll_frame(8, &mut output).unwrap().is_some());
        camera.stop().unwrap();
    }
}
