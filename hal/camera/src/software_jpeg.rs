//! Synchronous, bounded conversion for RGB565-only camera providers.
use crate::{Camera, Capture, DeviceError, Format, JpegQuality, PixelFormat};
use jpeg_encoder::{Encoder, EncodingError, ImageBuffer, JpegColorType};
use std::{io, vec::Vec};

pub(crate) struct SoftwareJpeg<C> {
    camera: C,
    quality: u8,
    active: Option<Format>,
    pending: Option<Capture>,
    raw: Vec<u8>,
}

impl<C: Camera> SoftwareJpeg<C> {
    pub(crate) fn new(camera: C) -> Self {
        Self {
            camera,
            quality: 81,
            active: None,
            pending: None,
            raw: Vec::new(),
        }
    }
}

impl<C: Camera> Camera for SoftwareJpeg<C> {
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
            self.active = Some(actual);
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
        let size = raw.raw_len().ok_or(DeviceError::Full)?;
        if self.raw.len() < size {
            self.raw
                .try_reserve_exact(size - self.raw.len())
                .map_err(|_| DeviceError::Full)?;
        }
        self.raw.resize(size, 0);
        if self.camera.start(raw)? != raw {
            self.camera.stop()?;
            return Err(DeviceError::Unsupported);
        }
        self.active = Some(requested);
        Ok(requested)
    }

    fn poll_frame(
        &mut self,
        now_ms: u64,
        destination: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError> {
        let format = self.active.ok_or(DeviceError::Io)?;
        if format.pixels != PixelFormat::Jpeg {
            return self.camera.poll_frame(now_ms, destination);
        }
        if self.pending.is_none() {
            let Some(capture) = self.camera.poll_frame(now_ms, &mut self.raw)? else {
                return Ok(None);
            };
            if capture.format
                != (Format {
                    pixels: PixelFormat::Rgb565,
                    ..format
                })
                || capture.len != self.raw.len()
            {
                return Err(DeviceError::InvalidData);
            }
            self.pending = Some(capture);
        }
        let capture = self.pending.ok_or(DeviceError::Io)?;
        let image = Rgb565 {
            bytes: &self.raw,
            width: format.width,
            height: format.height,
        };
        let mut output = io::Cursor::new(destination);
        match Encoder::new(&mut output, self.quality).encode_image(image) {
            Ok(()) => {
                self.pending = None;
                Ok(Some(Capture {
                    format,
                    len: output.position() as usize,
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
        self.active = None;
        Ok(())
    }
}

struct Rgb565<'a> {
    bytes: &'a [u8],
    width: u16,
    height: u16,
}

impl ImageBuffer for Rgb565<'_> {
    fn get_jpeg_color_type(&self) -> JpegColorType {
        JpegColorType::Ycbcr
    }
    fn width(&self) -> u16 {
        self.width
    }
    fn height(&self) -> u16 {
        self.height
    }
    fn fill_buffers(&self, y: u16, buffers: &mut [Vec<u8>; 4]) {
        let width = usize::from(self.width) * 2;
        let offset = usize::from(y) * width;
        for pair in self.bytes[offset..offset + width].chunks_exact(2) {
            let pixel = u16::from_le_bytes([pair[0], pair[1]]);
            let r = (pixel >> 11) as u8;
            let g = ((pixel >> 5) & 63) as u8;
            let b = (pixel & 31) as u8;
            let (y, cb, cr) = jpeg_encoder::rgb_to_ycbcr(
                (r << 3) | (r >> 2),
                (g << 2) | (g >> 4),
                (b << 3) | (b >> 2),
            );
            buffers[0].push(y);
            buffers[1].push(cb);
            buffers[2].push(cr);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RawCamera {
        format: Option<Format>,
        reads: usize,
    }
    impl Camera for RawCamera {
        fn start(&mut self, format: Format) -> Result<Format, DeviceError> {
            assert_eq!(format.pixels, PixelFormat::Rgb565);
            self.format = Some(format);
            Ok(format)
        }
        fn poll_frame(
            &mut self,
            now_ms: u64,
            bytes: &mut [u8],
        ) -> Result<Option<Capture>, DeviceError> {
            self.reads += 1;
            for pixel in bytes.chunks_exact_mut(2) {
                pixel.copy_from_slice(&[0, 0xf8]);
            }
            Ok(Some(Capture {
                format: self.format.unwrap(),
                len: bytes.len(),
                timestamp_ms: now_ms,
            }))
        }
        fn stop(&mut self) -> Result<(), DeviceError> {
            self.format = None;
            Ok(())
        }
    }

    #[test]
    fn raw_capture_encodes_baseline_and_retains_the_frame_on_short_output() {
        let mut camera = SoftwareJpeg::new(RawCamera {
            format: None,
            reads: 0,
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
        assert_eq!(&output[..2], &[0xff, 0xd8]);
        assert_eq!(&output[frame.len - 2..frame.len], &[0xff, 0xd9]);
        assert!(
            output[..frame.len]
                .windows(2)
                .any(|marker| marker == [0xff, 0xc0])
        );
        camera.stop().unwrap();
        camera.start(requested).unwrap();
        assert!(camera.poll_frame(8, &mut output).unwrap().is_some());
        camera.stop().unwrap();
    }
}
