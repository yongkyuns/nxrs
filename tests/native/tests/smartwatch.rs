#[path = "support/wearable.rs"]
mod wearable;

use display::{graphics::Raster, Error, Rect, Size};
use ui::{Font, TextCanvas};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use nxrs_smartwatch::{
    Action, Alarm, Failure, Notice, NoticeKey, OwnerEvent, Page, Snapshot, Watch, SCREEN,
    STRIP_HEIGHT,
};
use serde::Deserialize;
use std::time::{Duration, Instant};
use std::{alloc::System, num::NonZeroU32};
use touch::{Event, Point};
use wearable::{scenario, Panel};

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

fn present(watch: &mut Watch<Panel>, reading: Snapshot) -> Result<(), Error> {
    let before = ALLOCATOR.snapshot();
    let result = watch.present(reading);
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .expect("watch repaint allocates");
    result
}

// Compare the expected label, including antialiased coverage, within its
// native rectangle. Other tests qualify the renderer's clipping and coverage.
fn assert_text(
    panel: &Panel,
    x: i32,
    y: i32,
    text: &[u8],
    font: &Font,
    color: u16,
    background: u16,
) {
    let ink = font.ink_rows(text);
    let width = font.width(text) as usize;
    let height = (ink.end - ink.start) as usize;
    let top = y + ink.start;
    let rect = Rect {
        x: x as u16,
        y: top as u16,
        size: Size {
            width: width as u16,
            height: height as u16,
        },
    };
    let mut expected = vec![background; width * height];
    Raster::new(rect, &mut expected)
        .unwrap()
        .text(x, y, text, font, color);
    assert!(expected.iter().any(|pixel| *pixel != background));
    for (row, pixels) in expected.chunks_exact(width).enumerate() {
        let start = (top as usize + row) * usize::from(SCREEN.width) + x as usize;
        assert_eq!(
            &panel.pixels()[start..start + width],
            pixels,
            "{} row {}",
            String::from_utf8_lossy(text),
            row
        );
    }
}

fn assert_centered(panel: &Panel, y: i32, text: &[u8], font: &Font, color: u16, background: u16) {
    assert_text(
        panel,
        (i32::from(SCREEN.width) - font.width(text)) / 2,
        y,
        text,
        font,
        color,
        background,
    );
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ScriptEvent {
    Readings {
        utc_minute: Option<u64>,
        battery_percent: Option<u8>,
        connected: bool,
        steps: Option<u32>,
        heart_rate_bpm: Option<u16>,
        unread_notifications: Option<u16>,
    },
    Tap {
        x: u16,
        y: u16,
        missed: bool,
    },
}

fn recorded_timeline_drives_watch_with_bounded_strips_and_accurate_damage() {
    let start = Instant::now();
    let steps = scenario::<ScriptEvent>(include_str!("../fixtures/smartwatch.json"));
    let panel = Panel::new(SCREEN);
    let before = ALLOCATOR.snapshot();
    let mut watch = Watch::new(panel).unwrap();
    let setup = ALLOCATOR.snapshot();
    assert_eq!(
        setup.live - before.live,
        usize::from(SCREEN.width) * usize::from(STRIP_HEIGHT) * 2
    );
    setup.report(before, "smartwatch", "surface", "setup");
    let mut reading = Snapshot::default();
    let expected = [
        Page::Home,
        Page::Home,
        Page::Activity,
        Page::Activity,
        Page::Alerts,
        Page::Alerts,
        Page::Home,
        Page::Home,
    ];
    assert_eq!(steps.len(), expected.len());
    let preview = std::env::var_os("NXRS_WATCH_PREVIEW").map(std::path::PathBuf::from);
    let mut last_at = 0;
    for (step, page) in steps.into_iter().zip(expected) {
        let before = watch.display().bytes;
        match step.event {
            ScriptEvent::Readings {
                utc_minute,
                battery_percent,
                connected,
                steps,
                heart_rate_bpm,
                unread_notifications,
            } => {
                reading = Snapshot {
                    utc_minute,
                    battery_percent,
                    connected,
                    steps,
                    heart_rate_bpm,
                    unread_notifications,
                    ..Snapshot::default()
                };
            }
            ScriptEvent::Tap { x, y, missed } => {
                let _ = watch.input(Event::Pressed(Point { x, y }), false);
                let _ = watch.input(Event::Released, missed);
            }
        }
        present(&mut watch, reading).unwrap();
        assert_eq!(watch.page(), page, "event {}", step.id);
        // Independently repaint the selected page into a fresh panel. The
        // incremental path must produce exactly the same full frame.
        let mut full = Watch::new(Panel::new(SCREEN)).unwrap();
        let x = match page {
            Page::Home => 40,
            Page::Activity => 120,
            Page::Alerts => 200,
        };
        let _ = full.input(Event::Pressed(Point { x, y: 222 }), false);
        let _ = full.input(Event::Released, false);
        full.present(reading).unwrap();
        assert_eq!(
            watch.display().pixels(),
            full.display().pixels(),
            "event {}",
            step.id
        );
        let transferred = watch.display().bytes - before;
        if step.id == 1 {
            assert_eq!(transferred, 240 * 240 * 2);
        } else {
            assert!(transferred < 240 * 240 * 2);
        }
        if step.id == 4 {
            assert_eq!(
                transferred, 0,
                "dropped touch must not switch page or repaint"
            );
        }
        if step.id == 8 {
            assert_eq!(
                transferred,
                240 * 96 * 2,
                "minute update paints only clock region"
            );
        }
        if let Some(folder) = &preview {
            watch
                .display()
                .write_ppm(&folder.join(format!("watch-{:02}.ppm", step.id)))
                .unwrap();
        }
        last_at = step.at_us;
    }
    assert_eq!(
        watch.display().largest_bytes,
        240 * usize::from(STRIP_HEIGHT) * 2
    );
    println!(
        "watch lab: simulated_us={last_at} host_elapsed_us={} transferred_bytes={}",
        start.elapsed().as_micros(),
        watch.display().bytes
    );
}

fn partial_display_failure_repaints_from_latest_state() {
    let mut panel = Panel::new(SCREEN);
    panel.fail_at = Some(6);
    let mut watch = Watch::new(panel).unwrap();
    assert_eq!(present(&mut watch, Snapshot::default()), Err(Error::Io));
    assert!(watch.display().pixels().contains(&0xf81f));
    let reading = Snapshot {
        utc_minute: Some(100),
        battery_percent: Some(66),
        ..Snapshot::default()
    };
    present(&mut watch, reading).unwrap();
    let mut full = Watch::new(Panel::new(SCREEN)).unwrap();
    full.present(reading).unwrap();
    assert_eq!(watch.display().pixels(), full.display().pixels());
    let writes = watch.display().writes;
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().writes, writes);
    assert!(matches!(
        Watch::new(Panel::new(Size {
            width: 32,
            height: 32
        })),
        Err(Error::InvalidRegion)
    ));
}

fn entry_event_loop_drains_touch_and_retires_on_closed_input() {
    let mut watch = Watch::new(Panel::new(SCREEN)).unwrap();
    let reading = Snapshot {
        utc_minute: Some(100),
        ..Snapshot::default()
    };
    let (sender, inbox) = messaging::bounded(4);
    // A latest-value update invalidates activity while the touch owner is
    // still issuing events. Its failure must not retire the display owner.
    sender.try_send(OwnerEvent::Refresh).unwrap();
    sender
        .try_send(OwnerEvent::Touch(
            Event::Pressed(Point { x: 120, y: 222 }),
            false,
        ))
        .unwrap();
    sender
        .try_send(OwnerEvent::Touch(Event::Released, false))
        .unwrap();
    drop(sender);
    let before = ALLOCATOR.snapshot();
    let mut first = true;
    assert!(matches!(
        watch.run(&inbox, |_| {
            let mut current = reading;
            if first {
                current.steps = Some(42);
                first = false;
            }
            Ok((current, Instant::now() + Duration::from_secs(60)))
        }),
        Err(Failure::TouchClosed)
    ));
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .unwrap();
    assert_eq!(watch.page(), Page::Activity);
    assert_text(watch.display(), 19, 158, b"--", Font::VALUE, 0xffff, 0x1924);
    let mut full = Watch::new(Panel::new(SCREEN)).unwrap();
    let _ = full.input(Event::Pressed(Point { x: 120, y: 222 }), false);
    let _ = full.input(Event::Released, false);
    full.present(reading).unwrap();
    assert_eq!(watch.display().pixels(), full.display().pixels());
}

fn alert_controls_require_the_confirmed_scene_and_repaint_only_changed_region() {
    const CARD: u16 = 0x1924;
    const WHITE: u16 = 0xffff;
    const ACCENT: u16 = 0x4f5a;
    const BACKGROUND: u16 = 0x0841;
    let mut watch = Watch::new(Panel::new(SCREEN)).unwrap();
    let key = NoticeKey {
        peer: NonZeroU32::new(1).unwrap(),
        id: 7,
    };
    let replacement = NoticeKey {
        peer: NonZeroU32::new(2).unwrap(),
        id: 7,
    };
    let mut reading = Snapshot {
        connected: true,
        unread_notifications: Some(2),
        notice: Notice::new(key, b"CALL HOME"),
        ..Snapshot::default()
    };
    let tap = |watch: &mut Watch<Panel>, x, y| {
        assert_eq!(watch.input(Event::Pressed(Point { x, y }), false), None);
        watch.input(Event::Released, false)
    };
    assert_eq!(tap(&mut watch, 170, 222), None);
    present(&mut watch, reading).unwrap();
    assert_centered(
        watch.display(),
        91,
        b"CALL HOME",
        Font::LABEL,
        WHITE,
        BACKGROUND,
    );
    assert_text(watch.display(), 19, 154, b"OFF", Font::LABEL, WHITE, CARD);
    assert_eq!(
        watch.input(Event::Pressed(Point { x: 120, y: 102 }), false),
        None
    );
    reading.notice = Notice::new(replacement, b"CALL HOME");
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.input(Event::Released, false), None);
    assert_eq!(
        tap(&mut watch, 120, 102),
        Some(Action::Dismiss(replacement))
    );
    reading.notice.as_mut().unwrap().dismiss_pending = true;
    present(&mut watch, reading).unwrap();
    assert_eq!(tap(&mut watch, 120, 102), None);
    assert_eq!(tap(&mut watch, 120, 170), Some(Action::Alarm(Alarm::Off)));
    let before = watch.display().bytes;
    reading.alarm = Alarm::Armed(160);
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().bytes - before, 240 * 66 * 2);
    assert_eq!(
        tap(&mut watch, 120, 170),
        Some(Action::Alarm(Alarm::Armed(160)))
    );
    reading.connected = false;
    reading.notice = None;
    reading.unread_notifications = None;
    reading.alarm = Alarm::Fired;
    present(&mut watch, reading).unwrap();
    assert_centered(
        watch.display(),
        92,
        b"NO PEER CONNECTED",
        Font::LABEL,
        0x9cf3,
        BACKGROUND,
    );
    assert_text(watch.display(), 19, 154, b"DUE", Font::LABEL, ACCENT, CARD);
    assert_eq!(tap(&mut watch, 120, 170), Some(Action::Alarm(Alarm::Fired)));
    assert_eq!(tap(&mut watch, 120, 102), None);
}

fn temperature_rounding_refreshes_only_its_text_region() {
    let mut watch = Watch::new(Panel::new(SCREEN)).unwrap();
    let mut reading = Snapshot::default();
    present(&mut watch, reading).unwrap();
    watch.input(Event::Pressed(Point { x: 120, y: 222 }), false);
    watch.input(Event::Released, false);
    present(&mut watch, reading).unwrap();
    let before = watch.display().bytes;
    reading.temperature_centi_c = Some(3625);
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().bytes - before, 130 * 13 * 2);
    let before = watch.display().bytes;
    reading.temperature_centi_c = Some(3626);
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().bytes, before);
    reading.temperature_centi_c = None;
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().bytes - before, 130 * 13 * 2);
}

fn recent_history_is_ordered_and_uses_independent_fields() {
    use nxrs_smartwatch::{HistoryPoint, Recent};
    const WHITE: u16 = 0xffff;
    const BACKGROUND: u16 = 0x0841;
    let mut watch = Watch::new(Panel::new(SCREEN)).unwrap();
    let mut reading = Snapshot::default();
    present(&mut watch, reading).unwrap();
    let tap = |watch: &mut Watch<Panel>, y| {
        watch.input(Event::Pressed(Point { x: 120, y }), false);
        assert_eq!(watch.input(Event::Released, false), None);
    };
    tap(&mut watch, 222);
    present(&mut watch, reading).unwrap();
    tap(&mut watch, 91);
    present(&mut watch, reading).unwrap();
    assert_centered(
        watch.display(),
        84,
        b"NO AVAILABLE HISTORY",
        Font::CAPTION,
        0x9cf3,
        BACKGROUND,
    );
    tap(&mut watch, 121);
    present(&mut watch, reading).unwrap();
    // New history while on the latest-reading view does not redraw it.
    let before = watch.display().bytes;
    reading.recent_history = Recent {
        points: [
            None,
            None,
            Some(HistoryPoint {
                steps: Some(0),
                pulse: Some(60),
            }),
            Some(HistoryPoint {
                steps: Some(1),
                pulse: None,
            }),
        ],
    };
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.display().bytes, before);
    tap(&mut watch, 91);
    present(&mut watch, reading).unwrap();
    assert_text(
        watch.display(),
        28,
        94,
        b"0",
        Font::CAPTION,
        WHITE,
        BACKGROUND,
    );
    assert_text(
        watch.display(),
        132,
        94,
        b"60",
        Font::CAPTION,
        WHITE,
        BACKGROUND,
    );
    assert_text(
        watch.display(),
        28,
        105,
        b"1",
        Font::CAPTION,
        WHITE,
        BACKGROUND,
    );
    assert_text(
        watch.display(),
        132,
        105,
        b"--",
        Font::CAPTION,
        WHITE,
        BACKGROUND,
    );
    tap(&mut watch, 121);
    present(&mut watch, reading).unwrap();
    assert_eq!(watch.page(), Page::Activity);
    assert_centered(
        watch.display(),
        39,
        b"Activity",
        Font::LABEL,
        WHITE,
        BACKGROUND,
    );
}

fn main() {
    begin_measurement();
    recorded_timeline_drives_watch_with_bounded_strips_and_accurate_damage();
    partial_display_failure_repaints_from_latest_state();
    entry_event_loop_drains_touch_and_retires_on_closed_input();
    alert_controls_require_the_confirmed_scene_and_repaint_only_changed_region();
    temperature_rounding_refreshes_only_its_text_region();
    recent_history_is_ordered_and_uses_independent_fields();
    println!("PASS: smartwatch timeline, pixel and allocation contracts, partial display recovery");
}
