//! Shared host-only scenario input and a display boundary model.
use display::{Display, Error, Rect, Size};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Step<E> {
    pub id: u32,
    pub at_us: u64,
    pub event: E,
}

pub fn scenario<E: serde::de::DeserializeOwned>(json: &str) -> Vec<Step<E>> {
    let steps: Vec<Step<E>> = serde_json::from_str(json).expect("valid scenario manifest");
    assert!(!steps.is_empty(), "scenario needs at least one event");
    assert!(
        steps
            .windows(2)
            .all(|pair| { pair[0].id < pair[1].id && pair[0].at_us <= pair[1].at_us }),
        "scenario events have unique increasing IDs and monotonic simulated time"
    );
    steps
}

pub struct Panel {
    size: Size,
    pixels: Box<[u16]>,
    pub writes: usize,
    pub bytes: usize,
    pub largest_bytes: usize,
    pub fail_at: Option<usize>,
}

impl Panel {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            pixels: vec![0xf81f; usize::from(size.width) * usize::from(size.height)]
                .into_boxed_slice(),
            writes: 0,
            bytes: 0,
            largest_bytes: 0,
            fail_at: None,
        }
    }

    pub fn pixels(&self) -> &[u16] {
        &self.pixels
    }

    /// Export the simulated RGB565 framebuffer for the host developer preview.
    pub fn write_ppm(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        let mut output = std::io::BufWriter::new(std::fs::File::create(path)?);
        write!(
            output,
            "P6\n{} {}\n255\n",
            self.size.width, self.size.height
        )?;
        for &pixel in self.pixels.iter() {
            let red = ((pixel >> 11) & 31) as u8;
            let green = ((pixel >> 5) & 63) as u8;
            let blue = (pixel & 31) as u8;
            output.write_all(&[
                (red << 3) | (red >> 2),
                (green << 2) | (green >> 4),
                (blue << 3) | (blue >> 2),
            ])?;
        }
        output.flush()
    }
}

impl Display for Panel {
    fn size(&self) -> Size {
        self.size
    }

    fn draw(&mut self, rect: Rect, pixels: &[u16]) -> Result<(), Error> {
        let width = usize::from(rect.size.width);
        let height = usize::from(rect.size.height);
        if width == 0
            || height == 0
            || usize::from(rect.x) + width > usize::from(self.size.width)
            || usize::from(rect.y) + height > usize::from(self.size.height)
        {
            return Err(Error::InvalidRegion);
        }
        if pixels.len() != width * height {
            return Err(Error::InvalidPixelCount);
        }
        self.writes += 1;
        let fail = self.fail_at == Some(self.writes);
        // A partial transfer can write a region before reporting failure.
        for (offset, row) in
            pixels
                .chunks_exact(width)
                .enumerate()
                .take(if fail { height / 2 } else { height })
        {
            let first =
                (usize::from(rect.y) + offset) * usize::from(self.size.width) + usize::from(rect.x);
            self.pixels[first..first + row.len()].copy_from_slice(row);
            self.bytes += row.len() * 2;
        }
        self.largest_bytes = self.largest_bytes.max(pixels.len() * 2);
        if fail {
            Err(Error::Io)
        } else {
            Ok(())
        }
    }

    fn draw_strip(&mut self, rect: Rect, pixels: &mut [u16]) -> Result<(), Error> {
        let result = self.draw(rect, pixels);
        // Native providers may use the strip as scratch. The next draw must
        // refill it instead of treating it as a retained screen buffer.
        pixels.fill(0xffff);
        result
    }
}
