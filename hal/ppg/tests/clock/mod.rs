use super::*;

#[test]
fn observation_windows_keep_monotonic_time_and_refuse_sequence_rollover() {
    let mut clock = Clock::new(20_000);
    let first = clock
        .plan(
            2,
            Anchor {
                index: 1,
                earliest_us: 80_000,
                latest_us: 100_000,
            },
            100_000,
        )
        .unwrap();
    assert_eq!(first.first_us, 70_000);
    clock.accepted(first.first_us);
    clock.accepted(first.first_us + first.step_us);
    let adjusted = clock
        .plan(
            2,
            Anchor {
                index: 1,
                earliest_us: 134_000,
                latest_us: 140_000,
            },
            140_000,
        )
        .unwrap();
    assert_eq!((adjusted.first_us, adjusted.step_us), (112_000, 22_000));
    assert!(clock
        .plan(
            1,
            Anchor {
                index: 0,
                earliest_us: 80_000,
                latest_us: 90_000
            },
            90_000
        )
        .is_err());
    clock.next = u64::MAX;
    assert!(matches!(
        clock.plan(
            1,
            Anchor {
                index: 0,
                earliest_us: 100_000,
                latest_us: 120_000
            },
            120_000
        ),
        Err(DeviceError::Gap)
    ));
}
