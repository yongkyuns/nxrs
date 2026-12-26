#[path = "support/wearable.rs"]
mod wearable;

use display::{Error, Size};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use nxrs_smartwatch::{Failure, OwnerEvent, Page, Snapshot, Watch, SCREEN, STRIP_HEIGHT};
use serde::Deserialize;
use std::alloc::System;
use std::time::{Duration, Instant};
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
                };
            }
            ScriptEvent::Tap { x, y, missed } => {
                watch.input(Event::Pressed(Point { x, y }), false);
                watch.input(Event::Released, missed);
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
        full.input(Event::Pressed(Point { x, y: 222 }), false);
        full.input(Event::Released, false);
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
        watch.run(&inbox, || {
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
    // The first row of the absent "--" step value is the card background.
    assert_eq!(watch.display().pixels()[165 * 240 + 21], 0x1924);
    assert_eq!(watch.display().pixels()[165 * 240 + 23], 0x1924);
    let mut full = Watch::new(Panel::new(SCREEN)).unwrap();
    full.input(Event::Pressed(Point { x: 120, y: 222 }), false);
    full.input(Event::Released, false);
    full.present(reading).unwrap();
    assert_eq!(watch.display().pixels(), full.display().pixels());
}

fn main() {
    begin_measurement();
    recorded_timeline_drives_watch_with_bounded_strips_and_accurate_damage();
    partial_display_failure_repaints_from_latest_state();
    entry_event_loop_drains_touch_and_retires_on_closed_input();
    println!("PASS: smartwatch timeline, pixel and allocation contracts, partial display recovery");
}
