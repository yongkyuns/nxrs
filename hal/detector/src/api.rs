#![forbid(unsafe_code)]
/// Failures of detector admission, image validation or inference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested detector settings are invalid.
    Configuration,
    /// The source image or its format is invalid or unsupported.
    Frame,
    /// Numerical inference or model result processing failed.
    Model,
    /// The requested model or detector capability is unavailable.
    Unsupported,
}
/// Quantized confidence, not a calibrated probability of an intrusion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Score(u16);
impl Score {
    /// Validate confidence within 0 through 1000 permille.
    pub fn new(permille: u16) -> core::result::Result<Self, DeviceError> {
        if permille > 1000 {
            Err(DeviceError::Model)
        } else {
            Ok(Self(permille))
        }
    }
    /// Return quantized confidence in permille.
    pub fn permille(self) -> u16 {
        self.0
    }
}
/// Supported source image encodings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// JPEG-encoded compressed image.
    Jpeg,
    /// Packed little-endian RGB565 without row padding.
    Rgb565,
    /// Packed full-range BT.601 Y0 Cb Y1 Cr.
    Yuyv,
}

/// Borrowed source image. The detector completes synchronously and retains no
/// image references. A service supplies owned copies when dispatching a worker.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    /// Borrowed source bytes, with lifetime limited to the synchronous call.
    pub bytes: &'a [u8],
    /// Image width in pixels.
    pub width: u16,
    /// Image height in pixels.
    pub height: u16,
    /// Native encoding of the byte buffer.
    pub format: ImageFormat,
}
impl<'a> Image<'a> {
    /// Describe a borrowed JPEG frame with its decoded dimensions.
    pub fn jpeg(bytes: &'a [u8], width: u16, height: u16) -> Self {
        Self {
            bytes,
            width,
            height,
            format: ImageFormat::Jpeg,
        }
    }
    /// Describe a borrowed packed RGB565 frame with little-endian pixels.
    pub fn rgb565(bytes: &'a [u8], width: u16, height: u16) -> Self {
        Self {
            bytes,
            width,
            height,
            format: ImageFormat::Rgb565,
        }
    }
    /// Describe a borrowed packed YUYV frame.
    pub fn yuyv(bytes: &'a [u8], width: u16, height: u16) -> Self {
        Self {
            bytes,
            width,
            height,
            format: ImageFormat::Yuyv,
        }
    }
}
/// Normalized coordinates 0..=1000, relative to the entire source image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// Left edge in normalized horizontal permille coordinates.
    pub left: u16,
    /// Top edge in normalized vertical permille coordinates.
    pub top: u16,
    /// Right edge in normalized horizontal permille coordinates.
    pub right: u16,
    /// Bottom edge in normalized vertical permille coordinates.
    pub bottom: u16,
}
/// One localized object detection within the source image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detection {
    /// Quantized detector confidence for this object.
    pub score: Score,
    /// Location of the detected object in normalized source coordinates.
    pub bounds: Bounds,
}
/// Bounded collection of localized detections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Detections {
    /// Up to ten retained object detections; empty slots contain `None`.
    pub boxes: [Option<Detection>; 10],
    /// Additional detections were omitted because the result storage was full.
    pub truncated: bool,
}
/// Result of one successful detector invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetectionResult {
    /// Image-level person confidence in permille.
    pub person_score: Score,
    /// Localized detections, when supported.
    pub objects: Detections,
}
/// Model input constraints and supported result types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Whether the model provides object locations.
    pub localization: bool,
    /// Maximum number of output object boxes.
    pub max_detections: usize,
    /// Maximum admitted source width in pixels.
    pub max_width: u16,
    /// Maximum admitted source height in pixels.
    pub max_height: u16,
    /// Maximum admitted compressed JPEG size in bytes.
    pub max_jpeg_bytes: usize,
    /// Model input width after preprocessing, in pixels.
    pub model_width: u16,
    /// Model input height after preprocessing, in pixels.
    pub model_height: u16,
}
impl Capabilities {
    /// Describe a presence-only model using the standard source limits and given model
    /// dimensions.
    pub fn presence(model_width: u16, model_height: u16) -> Self {
        Self {
            localization: false,
            max_detections: 0,
            max_width: 640,
            max_height: 480,
            max_jpeg_bytes: 153600,
            model_width,
            model_height,
        }
    }
    /// Describe a localized model with the standard source limits and up to ten boxes.
    pub fn localized(w: u16, h: u16) -> Self {
        Self {
            localization: true,
            max_detections: 10,
            ..Self::presence(w, h)
        }
    }
}
/// Required detector capability and localization selection.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Require localization when opening the model.
    pub require_localization: bool,
    /// Minimum confidence for admitted localized boxes.
    pub box_threshold: Score,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            require_localization: false,
            box_threshold: Score(500),
        }
    }
}
/// Capability-owned, portable synchronous inference. The caller owns scheduling,
/// deadlines and alert policy; errors never imply an empty/clear observation.
pub trait Detector: Send {
    /// Return the selected model's supported input and output limits.
    fn capabilities(&self) -> Capabilities;
    /// Run synchronous inference on the borrowed source image and return the result or a typed
    /// failure.
    fn detect(&mut self, image: Image<'_>) -> core::result::Result<DetectionResult, DeviceError>;
}

impl Detections {
    /// Iterate over occupied detection slots.
    pub fn iter(&self) -> impl Iterator<Item = &Detection> {
        self.boxes.iter().flatten()
    }
    /// Return the number of retained detections.
    pub fn len(&self) -> usize {
        self.iter().count()
    }
    /// Whether the collection contains no detections.
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

impl core::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Configuration => "invalid detector configuration",
            Self::Frame => "invalid or unsupported image",
            Self::Model => "detector inference failed",
            Self::Unsupported => "requested detector capability is unavailable",
        })
    }
}
impl core::error::Error for DeviceError {}

impl DetectionResult {
    /// Construct a presence-only result with no localized boxes.
    pub fn presence(person_score: Score) -> Self {
        Self {
            person_score,
            objects: Detections::default(),
        }
    }
}
