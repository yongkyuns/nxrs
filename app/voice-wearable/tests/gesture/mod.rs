use super::*;

fn edge(gesture: &mut Gesture, pressed: bool, at: u64) -> Option<Input> {
    edge_with_busy(gesture, pressed, at, false)
}

fn edge_with_busy(gesture: &mut Gesture, pressed: bool, at: u64, busy: bool) -> Option<Input> {
    gesture
        .observe(
            button::State {
                pressed,
                observed_us: at,
            },
            at,
            busy,
        )
        .unwrap()
}

#[test]
fn deliberate_hold_confirms_each_mode_and_release_or_next_press_stops() {
    for (taps, start, end) in [
        (0, Input::Button(true), Input::Button(false)),
        (1, Input::BeginMemo, Input::Stop),
        (2, Input::BeginExtended, Input::Stop),
        (3, Input::BeginSync, Input::EndSync),
    ] {
        let mut gesture = Gesture::default();
        assert_eq!(edge(&mut gesture, true, 0), None);
        assert_eq!(gesture.confirm(HOLD_US, false), None);
        assert_eq!(
            edge(&mut gesture, false, HOLD_US),
            Some(Input::Button(false))
        );
        let mut now = HOLD_US;
        for _ in 0..taps {
            now += 10_000;
            assert_eq!(edge(&mut gesture, true, now), None);
            assert_eq!(edge(&mut gesture, true, now + 1), None); // duplicate level
            now += 40_000;
            assert_eq!(edge(&mut gesture, false, now), None);
        }
        now += 10_000;
        assert_eq!(edge(&mut gesture, true, now), None);
        assert_eq!(gesture.confirm(now + HOLD_US - 1, false), None);
        assert_eq!(gesture.confirm(now + HOLD_US, false), Some(start));
        assert_eq!(gesture.confirm(now + HOLD_US + 1, false), None);
        now += HOLD_US + 10_000;
        if taps == 0 {
            assert_eq!(edge(&mut gesture, false, now), Some(end));
        } else {
            assert_eq!(edge(&mut gesture, false, now), None);
            assert_eq!(
                edge_with_busy(&mut gesture, true, now + 10_000, true),
                Some(end)
            );
            assert_eq!(edge(&mut gesture, false, now + 20_000), None);
        }
        assert!(gesture.deadline().is_none());
    }
}

#[test]
fn expired_overrun_and_delayed_release_do_not_confirm_any_mode() {
    for taps in [1, 4] {
        let mut gesture = Gesture::default();
        edge(&mut gesture, false, 0);
        let mut now = 0;
        for _ in 0..taps {
            now += 10_000;
            edge(&mut gesture, true, now);
            now += 20_000;
            edge(&mut gesture, false, now);
        }
        // Expired one-tap selection, or a fourth tap overrun.
        now += if taps == 1 { SELECTION_US + 1 } else { 1 };
        assert_eq!(edge(&mut gesture, true, now), None);
        assert_eq!(gesture.confirm(now + HOLD_US, false), None);
        assert_eq!(edge(&mut gesture, false, now + HOLD_US + 1), None);
        now += HOLD_US + 2;
        edge(&mut gesture, true, now);
        // Release was queued before the owner confirmed the hold.
        assert_eq!(edge(&mut gesture, false, now + HOLD_US + 1), None);
        assert_eq!(gesture.confirm(now + HOLD_US + 2, false), None);
    }
    let mut gesture = Gesture::default();
    edge(&mut gesture, false, 10);
    assert_eq!(
        gesture.observe(
            button::State {
                pressed: true,
                observed_us: 9
            },
            12,
            false
        ),
        Err(())
    );
    assert_eq!(gesture.confirm(HOLD_US + 12, false), None);
}

#[test]
fn rejected_confirmation_requires_release_before_reselecting() {
    let mut gesture = Gesture::default();
    edge(&mut gesture, false, 0);
    edge(&mut gesture, true, 10);
    edge(&mut gesture, false, 20);
    edge(&mut gesture, true, 30);
    assert_eq!(gesture.confirm(HOLD_US + 30, false), Some(Input::BeginMemo));
    gesture.reject_confirmation();
    assert_eq!(gesture.confirm(HOLD_US + 31, false), None);
    assert_eq!(edge(&mut gesture, false, HOLD_US + 40), None);
    edge(&mut gesture, true, HOLD_US + 50);
    assert_eq!(
        gesture.confirm(2 * HOLD_US + 50, false),
        Some(Input::Button(true))
    );
}

#[test]
fn rejected_push_to_talk_still_reports_release() {
    let mut gesture = Gesture::default();
    edge(&mut gesture, false, 0);
    edge(&mut gesture, true, 10);
    assert_eq!(
        gesture.confirm(HOLD_US + 10, false),
        Some(Input::Button(true))
    );
    gesture.reject_confirmation();
    assert_eq!(gesture.confirm(HOLD_US + 11, false), None);
    assert_eq!(
        edge(&mut gesture, false, HOLD_US + 20),
        Some(Input::Button(false))
    );
    edge(&mut gesture, true, HOLD_US + 30);
    assert_eq!(
        gesture.confirm(2 * HOLD_US + 30, false),
        Some(Input::Button(true))
    );
}

#[test]
fn revoked_sync_rearms_without_consuming_the_first_tap() {
    let mut gesture = Gesture::default();
    let mut now = 0;
    edge(&mut gesture, false, now);
    for _ in 0..2 {
        for _ in 0..3 {
            now += 10_000;
            assert_eq!(edge(&mut gesture, true, now), None);
            now += 40_000;
            assert_eq!(edge(&mut gesture, false, now), None);
        }
        now += 10_000;
        assert_eq!(edge(&mut gesture, true, now), None);
        now += HOLD_US;
        assert_eq!(gesture.confirm(now, false), Some(Input::BeginSync));
        now += 10_000;
        assert_eq!(edge_with_busy(&mut gesture, false, now, true), None);
        // A disconnected peer revoked the grant. The next selection begins
        // idle, and all three taps must belong to that new selection.
    }
}
