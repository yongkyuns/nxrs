//! Portable watch presentation. The caller owns the source observations and time.
#![forbid(unsafe_code)]

mod activity;
mod optical;
mod runtime;
pub use runtime::run;

use display::graphics::{Area, Raster};
use display::{Display, Error, Size};
use std::fmt::Write as _;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use text::Text;
use touch::Event;
use ui::{
    gesture::{Gesture, Recognizer},
    Surface, TextCanvas,
};

pub const SCREEN: Size = Size {
    width: 240,
    height: 240,
};
pub const STRIP_HEIGHT: u16 = 8;
const TAB_HEIGHT: i32 = 42;
const TAB_CENTERS: [i32; 3] = [70, 120, 170];
const HEADER: Area = Area {
    x: 0,
    y: 0,
    w: 240,
    h: 36,
};
const BODY: Area = Area {
    x: 0,
    y: 36,
    w: 240,
    h: 96,
};
const DETAILS: Area = Area {
    x: 0,
    y: 132,
    w: 240,
    h: 66,
};
const TABS: Area = Area {
    x: 0,
    y: 198,
    w: 240,
    h: TAB_HEIGHT,
};

const BACKGROUND: u16 = 0x0841;
const CARD: u16 = 0x1924;
const WHITE: u16 = 0xffff;
const MUTED: u16 = 0x9cf3;
const ACCENT: u16 = 0x4f5a;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    Home,
    Activity,
    Alerts,
}

impl Page {
    const ALL: [Self; 3] = [Self::Home, Self::Activity, Self::Alerts];

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug)]
pub enum Failure {
    Display(display::Error),
    Touch(touch::Error),
    TouchClosed,
}

/// One display-owner wait point for ordered touch input and latest-value updates.
#[derive(Clone, Copy, Debug)]
pub enum OwnerEvent {
    Touch(Event, bool),
    Refresh,
}

/// Values supplied by actual owners. Missing or stale health estimates must
/// be represented by `None` before publication to the display.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    pub utc_minute: Option<u64>,
    pub battery_percent: Option<u8>,
    pub connected: bool,
    pub steps: Option<u32>,
    pub heart_rate_bpm: Option<u16>,
    pub unread_notifications: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Header {
    utc_day: Option<u64>,
    battery_percent: Option<u8>,
    connected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Body {
    Home(Option<u64>),
    Activity,
    Alerts { count: Option<u16>, connected: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Metrics {
    steps: Option<u32>,
    heart_rate: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Scene {
    header: Header,
    body: Body,
    metrics: Option<Metrics>,
    page: Page,
}

impl Scene {
    fn new(page: Page, reading: Snapshot) -> Self {
        Self {
            header: Header {
                utc_day: reading.utc_minute.map(|minute| minute / 1440),
                battery_percent: reading.battery_percent.filter(|value| *value <= 100),
                connected: reading.connected,
            },
            body: match page {
                Page::Home => Body::Home(reading.utc_minute.map(|minute| minute % 1440)),
                Page::Activity => Body::Activity,
                Page::Alerts => Body::Alerts {
                    count: reading.unread_notifications.filter(|_| reading.connected),
                    connected: reading.connected,
                },
            },
            metrics: (page != Page::Alerts).then_some(Metrics {
                steps: reading.steps,
                heart_rate: reading.heart_rate_bpm,
            }),
            page,
        }
    }
}

/// One owner of the strip-rendered screen. The latest observations and
/// confirmed screen are separate so a partial failed write can be repaired.
pub struct Watch<D> {
    surface: Surface<D>,
    gestures: Recognizer,
    page: Page,
    presented: Option<Scene>,
}

impl<D: Display> Watch<D> {
    pub fn new(display: D) -> Result<Self, Error> {
        if display.size() != SCREEN {
            return Err(Error::InvalidRegion);
        }
        Ok(Self {
            surface: Surface::new(display, STRIP_HEIGHT)?,
            gestures: Recognizer::new(8, 32),
            page: Page::Home,
            presented: None,
        })
    }

    /// Run the same bounded event loop used by the firmware entry. All time
    /// and capability observations come from its caller; a closed input or
    /// persistent display failure returns to the owner for joined shutdown.
    pub fn run(
        &mut self,
        inbox: &messaging::Inbox<OwnerEvent>,
        mut report: impl FnMut() -> Result<(Snapshot, Instant), Failure>,
    ) -> Result<(), Failure> {
        let mut retry_at = Instant::now();
        let mut failures = 0;
        loop {
            // Observe latest values on every turn. A full inbox already wakes
            // this owner, so a rejected refresh hint cannot hide a publication.
            let (reading, next) = report()?;
            let now = Instant::now();
            if now >= retry_at {
                match self.present(reading) {
                    Ok(()) => failures = 0,
                    Err(error) => {
                        failures += 1;
                        if failures == 3 {
                            return Err(Failure::Display(error));
                        }
                        retry_at = Instant::now() + Duration::from_secs(1);
                    }
                }
            }
            let deadline = if failures == 0 {
                next
            } else {
                next.min(retry_at)
            };
            match inbox.wait(Some(deadline.saturating_duration_since(Instant::now()))) {
                Ok(OwnerEvent::Touch(event, missed)) => self.input(event, missed),
                Ok(OwnerEvent::Refresh) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::TouchClosed),
            }
        }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn display(&self) -> &D {
        self.surface.display()
    }

    pub fn input(&mut self, event: Event, missed: bool) {
        let Some(gesture) = self.gestures.observe(event, missed) else {
            return;
        };
        self.page = match gesture {
            Gesture::Tap(point) if TABS.contains(i32::from(point.x), i32::from(point.y)) => {
                let index = TAB_CENTERS
                    .windows(2)
                    .filter(|pair| i32::from(point.x) >= (pair[0] + pair[1]) / 2)
                    .count();
                Page::ALL[index]
            }
            Gesture::Up => Page::ALL[(self.page.index() + 1).min(Page::ALL.len() - 1)],
            Gesture::Down => Page::ALL[self.page.index().saturating_sub(1)],
            _ => self.page,
        };
    }

    pub fn present(&mut self, reading: Snapshot) -> Result<(), Error> {
        let scene = Scene::new(self.page, reading);
        if self.presented == Some(scene) {
            return Ok(());
        }

        let previous = self.presented.take();
        // A failure leaves the previous scene invalid. The next successful
        // draw repaints every region, including any strip partially transferred.
        if previous.is_none_or(|old| old.header != scene.header) {
            self.surface.draw(HEADER, BACKGROUND, Some, |canvas| {
                header(canvas, scene.header)
            })?;
        }
        if previous.is_none_or(|old| old.body != scene.body) {
            self.surface
                .draw(BODY, BACKGROUND, Some, |canvas| body(canvas, scene.body))?;
        }
        if previous.is_none_or(|old| old.metrics != scene.metrics) {
            self.surface.draw(DETAILS, BACKGROUND, Some, |canvas| {
                if let Some(metrics) = scene.metrics {
                    metric(canvas, 10, 138, b"STEPS", metrics.steps);
                    metric(
                        canvas,
                        126,
                        138,
                        b"PULSE BPM",
                        metrics.heart_rate.map(u32::from),
                    );
                }
            })?;
        }
        if previous.is_none_or(|old| old.page != scene.page) {
            self.surface
                .draw(TABS, CARD, Some, |canvas| tabs(canvas, scene.page))?;
        }
        self.presented = Some(scene);
        Ok(())
    }
}

// Gregorian date from whole days since the Unix epoch. A four-digit year
// is the supported formatting range; unavailable dates remain unavailable.
fn date(day: u64) -> Option<(u64, u64, u64)> {
    let z = day.checked_add(719_468)?;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + u64::from(m <= 2);
    (year <= 9999).then_some((year, m, d))
}

fn centered(canvas: &mut Raster<'_>, y: i32, label: &[u8], scale: i32, color: u16) {
    let x = (i32::from(SCREEN.width) - label.len() as i32 * 6 * scale) / 2;
    canvas.text(x, y, label, scale, color);
}

fn header(canvas: &mut Raster<'_>, header: Header) {
    let mut date_text = Text::<16>::new();
    if let Some((year, month, day)) = header.utc_day.and_then(date) {
        write!(date_text, "{year:04}-{month:02}-{day:02} UTC").expect("date fits");
    } else {
        date_text.write_str("---- -- -- UTC").expect("date fits");
    }
    centered(canvas, 12, date_text.bytes(), 1, MUTED);
    let mut status = Text::<24>::new();
    if let Some(percent) = header.battery_percent {
        write!(status, "{percent}%").expect("battery fits");
    } else {
        status.write_str("--%").expect("battery fits");
    }
    status
        .write_str(if header.connected {
            "  CONNECTED"
        } else {
            "  OFFLINE"
        })
        .expect("status fits");
    centered(canvas, 24, status.bytes(), 1, ACCENT);
}

fn metric(canvas: &mut Raster<'_>, x: i32, y: i32, caption: &[u8], value: Option<u32>) {
    canvas.fill(
        Area {
            x,
            y,
            w: 104,
            h: 57,
        },
        CARD,
    );
    canvas.text(x + 9, y + 8, caption, 1, MUTED);
    let mut text = Text::<12>::new();
    if let Some(value) = value {
        write!(text, "{value}").expect("metric fits");
    } else {
        text.write_str("--").expect("metric fits");
    }
    // A ten-digit step count still fits without clipping or allocating.
    let scale = if text.bytes().len() <= 7 { 2 } else { 1 };
    canvas.text(x + 9, y + 27, text.bytes(), scale, WHITE);
}

fn body(canvas: &mut Raster<'_>, body: Body) {
    match body {
        Body::Home(minute) => {
            let mut time = Text::<8>::new();
            if let Some(minute) = minute {
                write!(time, "{:02}:{:02}", minute / 60, minute % 60).expect("time fits");
            } else {
                time.write_str("--:--").expect("time fits");
            }
            canvas.text(30, 55, time.bytes(), 6, WHITE);
        }
        Body::Activity => {
            centered(canvas, 48, b"ACTIVITY", 3, WHITE);
            centered(canvas, 80, b"LATEST WELLNESS READINGS", 1, MUTED);
            centered(canvas, 105, b"-- MEANS UNAVAILABLE", 1, MUTED);
        }
        Body::Alerts { count, connected } => {
            centered(canvas, 48, b"ALERTS", 3, WHITE);
            if connected {
                let mut unread = Text::<20>::new();
                if let Some(count) = count {
                    write!(unread, "{count} UNREAD").expect("count fits");
                } else {
                    unread.write_str("-- UNREAD").expect("count fits");
                }
                centered(canvas, 92, unread.bytes(), 2, WHITE);
            } else {
                centered(canvas, 92, b"NO PEER CONNECTED", 2, MUTED);
            }
        }
    }
}

fn tabs(canvas: &mut Raster<'_>, page: Page) {
    // Keep labels within the center of a round 240-pixel panel while
    // retaining three generous touch targets on the reference viewport.
    for (index, (center, label)) in TAB_CENTERS
        .into_iter()
        .zip([b"HOME".as_slice(), b"ACT", b"MSG"])
        .enumerate()
    {
        let selected = page.index() == index;
        if selected {
            canvas.fill(
                Area {
                    x: center - 20,
                    y: 200,
                    w: 40,
                    h: 3,
                },
                ACCENT,
            );
        }
        canvas.text(
            center - label.len() as i32 * 6,
            205,
            label,
            2,
            if selected { WHITE } else { MUTED },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::date;

    #[test]
    fn utc_calendar_handles_epoch_month_and_leap_year() {
        assert_eq!(date(0), Some((1970, 1, 1)));
        assert_eq!(date(31), Some((1970, 2, 1)));
        assert_eq!(date(11_016), Some((2000, 2, 29)));
        assert_eq!(date(11_017), Some((2000, 3, 1)));
        assert_eq!(date(u64::MAX), None);
    }
}
