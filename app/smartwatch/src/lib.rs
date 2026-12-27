//! Portable watch presentation. The caller owns the source observations and time.
#![forbid(unsafe_code)]

mod alerts;
mod history;
mod peer;
mod runtime;
pub use alerts::{Action, Alarm, Alerts, Change, ControlError, Notice, NoticeKey};
pub use history::{
    HistoryPoint, HistoryState, HistoryView, PAYLOAD_FORMAT, PAYLOAD_VERSION, ReadSummary, Recent, Summary, read_summary,
};
pub use runtime::{Updates, events, run, run_with_pairing, run_with_providers};

use display::graphics::{Area, Raster};
use display::{Display, Error, Size};
use std::fmt::Write as _;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use text::Text;
use touch::Event;
use ui::{
    Font, Surface, TextCanvas,
    gesture::{Gesture, Recognizer},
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
const TEMPERATURE: Area = Area {
    x: 55,
    y: 68,
    w: 130,
    h: Font::CAPTION.height(),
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
    pub temperature_centi_c: Option<i16>,
    pub unread_notifications: Option<u16>,
    pub notice: Option<Notice>,
    pub alarm: Alarm,
    pub history: HistoryView,
    pub recent_history: Recent,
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
    Activity(HistoryView),
    ActivityHistory(Recent),
    Alerts {
        count: Option<u16>,
        connected: bool,
        notice: Option<Notice>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Metrics {
    steps: Option<u32>,
    heart_rate: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Details {
    Metrics(Metrics),
    Alarm(Alarm),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Scene {
    header: Header,
    body: Body,
    details: Details,
    // Rounded tenths keep tiny sensor variation from redrawing the screen.
    temperature: Option<i16>,
    page: Page,
}

impl Scene {
    fn new(page: Page, reading: Snapshot, history_open: bool) -> Self {
        Self {
            header: Header {
                utc_day: reading.utc_minute.map(|minute| minute / 1440),
                battery_percent: reading.battery_percent.filter(|value| *value <= 100),
                connected: reading.connected,
            },
            body: match page {
                Page::Home => Body::Home(reading.utc_minute.map(|minute| minute % 1440)),
                Page::Activity if history_open => Body::ActivityHistory(reading.recent_history),
                Page::Activity => Body::Activity(reading.history),
                Page::Alerts => Body::Alerts {
                    count: reading.unread_notifications.filter(|_| reading.connected),
                    connected: reading.connected,
                    notice: reading.notice.filter(|_| reading.connected),
                },
            },
            details: if page == Page::Alerts {
                Details::Alarm(reading.alarm)
            } else {
                Details::Metrics(Metrics {
                    steps: reading.steps,
                    heart_rate: reading.heart_rate_bpm,
                })
            },
            temperature: (page == Page::Activity && !history_open)
                .then_some(reading.temperature_centi_c)
                .flatten()
                .map(|centi| ((i32::from(centi) + 5 * i32::from(centi.signum())) / 10) as i16),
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
    history_open: bool,
    presented: Option<Scene>,
    pressed_action: Option<Action>,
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
            history_open: false,
            presented: None,
            pressed_action: None,
        })
    }

    /// Run the same bounded event loop used by the firmware entry. All time
    /// and capability observations come from its caller; a closed input or
    /// persistent display failure returns to the owner for joined shutdown.
    pub fn run(
        &mut self,
        inbox: &messaging::Inbox<OwnerEvent>,
        mut report: impl FnMut(Option<Action>) -> Result<(Snapshot, Instant), Failure>,
    ) -> Result<(), Failure> {
        let mut retry_at = Instant::now();
        let mut failures = 0;
        let mut action = None;
        loop {
            // Observe latest values on every turn. A full inbox already wakes
            // this owner, so a rejected refresh hint cannot hide a publication.
            let (reading, next) = report(action.take())?;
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
                Ok(OwnerEvent::Touch(event, missed)) => action = self.input(event, missed),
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

    fn action_at(&self, point: touch::Point) -> Option<Action> {
        let scene = self.presented?;
        if scene.page != self.page {
            return None;
        }
        let (x, y) = (i32::from(point.x), i32::from(point.y));
        if let Body::Activity(history) = scene.body {
            if (104..132).contains(&y) && BODY.contains(x, y) {
                return history.peer.map(|peer| Action::History {
                    peer,
                    granted: history.granted,
                });
            }
            return None;
        }
        if scene.page != Page::Alerts {
            return None;
        }
        if BODY.contains(x, y) {
            if let Body::Alerts {
                notice: Some(notice),
                ..
            } = scene.body
            {
                return (!notice.dismiss_pending).then_some(Action::Dismiss(notice.key));
            }
        } else if DETAILS.contains(x, y) {
            if let Details::Alarm(alarm) = scene.details {
                return Some(Action::Alarm(alarm));
            }
        }
        None
    }

    /// Recognize local interaction against the confirmed scene. A peer or
    /// alarm replacement during a touch cannot act on the new content.
    pub fn input(&mut self, event: Event, missed: bool) -> Option<Action> {
        if missed {
            self.pressed_action = None;
        }
        if let Event::Pressed(point) = event {
            self.pressed_action = self.action_at(point);
        }
        let Some(gesture) = self.gestures.observe(event, missed) else {
            if event == Event::Released {
                self.pressed_action = None;
            }
            return None;
        };
        let pressed = self.pressed_action.take();
        self.page = match gesture {
            Gesture::Tap(point) if TABS.contains(i32::from(point.x), i32::from(point.y)) => {
                let index = TAB_CENTERS
                    .windows(2)
                    .filter(|pair| i32::from(point.x) >= (pair[0] + pair[1]) / 2)
                    .count();
                Page::ALL[index]
            }
            Gesture::Tap(point) => {
                if self.page == Page::Activity
                    && self.presented.is_some_and(|scene| {
                        BODY.contains(i32::from(point.x), i32::from(point.y))
                            && match scene.body {
                                Body::Activity(_) => (88..104).contains(&point.y),
                                Body::ActivityHistory(_) => point.y < 62 || point.y >= 116,
                                _ => false,
                            }
                    })
                {
                    self.history_open = !self.history_open;
                    return None;
                }
                return pressed.filter(|action| self.action_at(point) == Some(*action));
            }
            Gesture::Up => Page::ALL[(self.page.index() + 1).min(Page::ALL.len() - 1)],
            Gesture::Down => Page::ALL[self.page.index().saturating_sub(1)],
        };
        self.history_open = false;
        None
    }

    pub fn present(&mut self, reading: Snapshot) -> Result<(), Error> {
        let scene = Scene::new(self.page, reading, self.history_open);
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
            self.surface.draw(BODY, BACKGROUND, Some, |canvas| {
                body(canvas, scene.body);
                if matches!(scene.body, Body::Activity(_)) {
                    temperature(canvas, scene.temperature);
                }
            })?;
        } else if previous.is_some_and(|old| old.temperature != scene.temperature) {
            self.surface.draw(TEMPERATURE, BACKGROUND, Some, |canvas| {
                temperature(canvas, scene.temperature);
            })?;
        }
        if previous.is_none_or(|old| old.details != scene.details) {
            self.surface
                .draw(DETAILS, BACKGROUND, Some, |canvas| match scene.details {
                    Details::Metrics(metrics) => {
                        metric(canvas, 10, 138, b"STEPS", metrics.steps);
                        metric(
                            canvas,
                            126,
                            138,
                            b"PULSE BPM",
                            metrics.heart_rate.map(u32::from),
                        );
                    }
                    Details::Alarm(alarm) => alarm_card(canvas, alarm),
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

fn centered(canvas: &mut Raster<'_>, y: i32, label: &[u8], font: &Font, color: u16) {
    let max_width = i32::from(SCREEN.width) - 24;
    let width = font.width(label);
    if width <= max_width {
        canvas.text((i32::from(SCREEN.width) - width) / 2, y, label, font, color);
    } else {
        let suffix = b"...";
        let prefix = font.fit(label, max_width - font.width(suffix));
        let prefix_width = font.width(prefix);
        let x = (i32::from(SCREEN.width) - prefix_width - font.width(suffix)) / 2;
        canvas.text(x, y, prefix, font, color);
        canvas.text(x + prefix_width, y, suffix, font, color);
    }
}

fn header(canvas: &mut Raster<'_>, header: Header) {
    let mut date_text = Text::<16>::new();
    if let Some((year, month, day)) = header.utc_day.and_then(date) {
        write!(date_text, "{year:04}-{month:02}-{day:02} UTC").expect("date fits");
    } else {
        date_text.write_str("---- -- -- UTC").expect("date fits");
    }
    centered(canvas, 8, date_text.bytes(), Font::CAPTION, MUTED);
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
    centered(canvas, 21, status.bytes(), Font::CAPTION, ACCENT);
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
    canvas.text(x + 9, y + 5, caption, Font::CAPTION, MUTED);
    let mut text = Text::<12>::new();
    if let Some(value) = value {
        write!(text, "{value}").expect("metric fits");
    } else {
        text.write_str("--").expect("metric fits");
    }
    // A ten-digit step count still fits without clipping or allocating.
    let font = if Font::VALUE.width(text.bytes()) <= 86 {
        Font::VALUE
    } else if Font::LABEL.width(text.bytes()) <= 86 {
        Font::LABEL
    } else {
        Font::CAPTION
    };
    canvas.text(x + 9, y + 20, text.bytes(), font, WHITE);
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
            centered(canvas, 53, time.bytes(), Font::DIGITS, WHITE);
        }
        Body::Activity(history) => {
            centered(canvas, 39, b"Activity", Font::LABEL, WHITE);
            let status = match history.state {
                HistoryState::Unavailable => b"LATEST WELLNESS READINGS".as_slice(),
                HistoryState::Starting => b"HISTORY STARTING".as_slice(),
                HistoryState::Ready => b"HISTORY READY".as_slice(),
                HistoryState::Full => b"HISTORY FULL".as_slice(),
                HistoryState::Failed => b"HISTORY ERROR".as_slice(),
            };
            centered(canvas, 80, status, Font::CAPTION, MUTED);
            centered(canvas, 91, b"VIEW HISTORY", Font::CAPTION, ACCENT);
            let (hint, color) = if history.peer.is_some() {
                (
                    if history.granted {
                        b"TAP TO STOP SYNC".as_slice()
                    } else {
                        b"TAP TO SYNC HISTORY".as_slice()
                    },
                    ACCENT,
                )
            } else {
                (b"-- MEANS UNAVAILABLE".as_slice(), MUTED)
            };
            centered(canvas, 105, hint, Font::CAPTION, color);
        }
        Body::ActivityHistory(recent) => history_rows(canvas, recent),
        Body::Alerts {
            count,
            connected,
            notice,
        } => {
            centered(canvas, 39, b"Alerts", Font::LABEL, WHITE);
            if connected {
                let mut unread = Text::<20>::new();
                if let Some(count) = count {
                    write!(unread, "{count} UNREAD").expect("count fits");
                } else {
                    unread.write_str("-- UNREAD").expect("count fits");
                }
                if let Some(notice) = notice {
                    centered(canvas, 77, unread.bytes(), Font::CAPTION, MUTED);
                    let font = if Font::LABEL.width(notice.title()) <= 216 {
                        Font::LABEL
                    } else {
                        Font::CAPTION
                    };
                    centered(canvas, 91, notice.title(), font, WHITE);
                    centered(
                        canvas,
                        116,
                        if notice.dismiss_pending {
                            b"DISMISS SENT"
                        } else {
                            b"TAP TO DISMISS"
                        },
                        Font::CAPTION,
                        ACCENT,
                    );
                } else {
                    centered(canvas, 92, unread.bytes(), Font::LABEL, WHITE);
                }
            } else {
                centered(canvas, 92, b"NO PEER CONNECTED", Font::LABEL, MUTED);
            }
        }
    }
}

fn history_rows(canvas: &mut Raster<'_>, recent: Recent) {
    centered(canvas, 35, b"Recent history", Font::LABEL, WHITE);
    centered(canvas, 118, b"TAP TO RETURN", Font::CAPTION, ACCENT);
    if recent.points.iter().all(Option::is_none) {
        centered(canvas, 84, b"NO AVAILABLE HISTORY", Font::CAPTION, MUTED);
        return;
    }
    canvas.text(28, 59, b"STEPS", Font::CAPTION, MUTED);
    canvas.text(132, 59, b"PULSE BPM", Font::CAPTION, MUTED);
    for (index, point) in recent.points.into_iter().enumerate() {
        let y = 72 + index as i32 * 11;
        let mut steps = Text::<12>::new();
        let mut pulse = Text::<6>::new();
        if let Some(value) = point.and_then(|point| point.steps) {
            write!(steps, "{value}").expect("steps fit");
        } else {
            steps.write_str("--").expect("steps fit");
        }
        if let Some(value) = point.and_then(|point| point.pulse) {
            write!(pulse, "{value}").expect("pulse fits");
        } else {
            pulse.write_str("--").expect("pulse fits");
        }
        canvas.text(28, y, steps.bytes(), Font::CAPTION, WHITE);
        canvas.text(132, y, pulse.bytes(), Font::CAPTION, WHITE);
    }
}

fn temperature(canvas: &mut Raster<'_>, tenths: Option<i16>) {
    let mut label = Text::<20>::new();
    if let Some(tenths) = tenths {
        let magnitude = tenths.unsigned_abs();
        let sign = if tenths < 0 { "-" } else { "" };
        write!(label, "TEMP {sign}{}.{} C", magnitude / 10, magnitude % 10)
            .expect("temperature fits");
    } else {
        label.write_str("TEMP -- C").expect("temperature fits");
    }
    centered(canvas, 68, label.bytes(), Font::CAPTION, WHITE);
}

fn alarm_card(canvas: &mut Raster<'_>, alarm: Alarm) {
    canvas.fill(
        Area {
            x: 10,
            y: 138,
            w: 220,
            h: 57,
        },
        CARD,
    );
    canvas.text(19, 143, b"ALARM", Font::CAPTION, MUTED);
    let mut label = Text::<16>::new();
    let hint = match alarm {
        Alarm::Off => {
            label.write_str("OFF").expect("alarm fits");
            b"TAP TO SET +1 MIN".as_slice()
        }
        Alarm::Armed(seconds) => {
            write!(
                label,
                "{:02}:{:02}:{:02} UTC",
                (seconds / 3600) % 24,
                (seconds / 60) % 60,
                seconds % 60
            )
            .expect("alarm fits");
            b"TAP TO CANCEL".as_slice()
        }
        Alarm::Fired => {
            label.write_str("DUE").expect("alarm fits");
            b"TAP TO CLEAR".as_slice()
        }
    };
    canvas.text(
        19,
        154,
        label.bytes(),
        Font::LABEL,
        if alarm == Alarm::Fired { ACCENT } else { WHITE },
    );
    canvas.text(19, 178, hint, Font::CAPTION, MUTED);
}

fn tabs(canvas: &mut Raster<'_>, page: Page) {
    // Keep labels within the center of a round 240-pixel panel while
    // retaining three generous touch targets on the reference viewport.
    for (index, (center, label)) in TAB_CENTERS
        .into_iter()
        .zip([b"Home".as_slice(), b"Act", b"Alerts"])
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
            center - Font::CAPTION.width(label) / 2,
            204,
            label,
            Font::CAPTION,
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
