//! Apache-2.0 MLPerf Tiny Visual Wake Words MobileNet v1, 96x96 RGB,
//! compiled to quantized Rust by MicroFlow. Model identity is pinned in models/.
use super::image;
use crate::{DeviceError as Error, Score};
use microflow::buffer::Buffer2D;
include!(concat!(env!("OUT_DIR"), "/network.rs"));
pub const MODEL_SHA256: &str = "597a384c8c2c8a1276f04702f25013b7838f2f814f1ca7c174d295b73e3d6b7b";
pub const INPUT_SIDE: usize = 96;
pub const INPUT_BYTES: usize = INPUT_SIDE * INPUT_SIDE * 3;
#[derive(Default)]
pub struct MobileNet {
    workspace: image::Workspace,
}
impl MobileNet {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            workspace: image::Workspace::new()?,
        })
    }
    /// Reuse bounded decoded storage; no hidden decoder threads.
    pub fn preprocess(
        &mut self,
        jpeg: &[u8],
        width: u16,
        height: u16,
    ) -> Result<[u8; INPUT_BYTES], Error> {
        self.preprocess_image(crate::Image::jpeg(jpeg, width, height))
    }

    fn preprocess_image(&mut self, image: crate::Image<'_>) -> Result<[u8; INPUT_BYTES], Error> {
        let mut output = [0; INPUT_BYTES];
        self.workspace
            .resize_image::<INPUT_SIDE>(image, |i, value| output[i] = value, |_| {})?;
        Ok(output)
    }
    /// Interleaved 96x96 RGB, no crop/rotation. Scale 1/255 and zero point -128
    /// make byte subtraction exact input quantization.
    pub fn rgb(&mut self, pixels: &[u8]) -> Result<Score, Error> {
        if pixels.len() != INPUT_BYTES {
            return Err(Error::Frame);
        }
        let input = [Buffer2D::from_fn(|y, x| {
            core::array::from_fn(|c| pixels[(y * INPUT_SIDE + x) * 3 + c].wrapping_sub(128) as i8)
        })];
        let output = Network::predict_quantized(input);
        let person = output[(0, 1)];
        if !person.is_finite() || !(0.0..=1.0).contains(&person) {
            return Err(Error::Model);
        }
        Score::new((person * 1000.0).round() as u16)
    }
}
impl crate::Detector for MobileNet {
    fn capabilities(&self) -> crate::Capabilities {
        crate::Capabilities::presence(96, 96)
    }
    fn detect(&mut self, image: crate::Image<'_>) -> Result<crate::DetectionResult, Error> {
        let pixels = self.preprocess_image(image)?;
        Ok(crate::DetectionResult {
            person_score: self.rgb(&pixels)?,
            objects: crate::Detections::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_envelopes_before_decoding() {
        assert_eq!(
            MobileNet::default().preprocess(&[255, 216, 255, 217], 1000, 1000),
            Err(Error::Frame)
        );
        assert_eq!(
            MobileNet::default().preprocess(&[], 96, 96),
            Err(Error::Frame)
        );
    }
}
