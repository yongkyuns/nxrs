use super::{Error, Monitor, Observation, Policy, Score};
use crate::{EventKind as Event, Presence};
fn observation(sequence: u64, captured_ms: u64, score: u16) -> Observation {
    Observation {
        sequence,
        captured_ms,
        score: Score::new(score).unwrap(),
        objects: Default::default(),
        inference_us: 17,
    }
}
#[test]
fn evidence_hysteresis_and_expiry_have_distinct_security_meanings() {
    let mut m = Monitor::new(Policy::default()).unwrap();
    assert_eq!(m.presence(), Presence::Unavailable);
    assert_eq!(m.observe(observation(1, 10, 900), 11), Ok(None));
    assert_eq!(m.observe(observation(2, 20, 400), 21), Ok(None));
    assert_eq!(m.observe(observation(3, 30, 900), 31), Ok(None));
    assert_eq!(
        m.observe(observation(4, 40, 900), 41),
        Ok(Some(Event::PersonEntered))
    );
    assert_eq!(m.observe(observation(5, 50, 400), 51), Ok(None));
    assert_eq!(m.presence(), Presence::Person);
    assert_eq!(m.observe(observation(6, 60, 100), 61), Ok(None));
    assert_eq!(
        m.observe(observation(7, 70, 100), 71),
        Ok(Some(Event::PersonLeft))
    );
    assert_eq!(m.presence(), Presence::Clear);
    assert_eq!(m.tick(5071), Ok(Some(Event::Unavailable)));
    assert_eq!(m.tick(6000), Ok(None));
    // Losing availability does not reset source order/replay protection.
    assert_eq!(m.observe(observation(7, 70, 900), 6001), Err(Error::Frame));
}
#[test]
fn stale_results_and_large_sampling_gaps_cannot_confirm_person_presence() {
    let mut m = Monitor::new(Policy::default()).unwrap();
    m.observe(observation(1, 0, 900), 1).unwrap();
    assert_eq!(m.observe(observation(2, 4500, 900), 4501), Ok(None));
    assert_eq!(m.presence(), Presence::Unavailable);
    assert_eq!(m.observe(observation(3, 4600, 900), 10000), Ok(None));
    assert_eq!(m.presence(), Presence::Unavailable);
    assert_eq!(m.observe(observation(4, 10001, 900), 10001), Ok(None));
    assert_eq!(
        m.observe(observation(5, 10002, 900), 10002),
        Ok(Some(Event::PersonEntered))
    );
    assert_eq!(m.unavailable(), Some(Event::Unavailable));
    assert_eq!(m.presence(), Presence::Unavailable);
}
#[test]
fn rejects_bad_scores_configuration_and_clock_metadata() {
    assert!(Score::new(1001).is_err());
    assert!(Monitor::new(Policy {
        minimum_box_permille: 1001,
        ..Policy::default()
    })
    .is_err());
    assert!(Monitor::new(Policy {
        confirmation_samples: 0,
        ..Policy::default()
    })
    .is_err());
    let mut m = Monitor::new(Policy::default()).unwrap();
    m.tick(100).unwrap();
    assert_eq!(m.tick(99), Err(Error::Clock));
    assert_eq!(m.observe(observation(1, 102, 900), 101), Err(Error::Frame));
}

#[test]
fn localized_empty_output_clears_even_when_rejected_scores_remain_in_hysteresis_band() {
    let mut m = Monitor::with_capabilities(
        Policy::default(),
        detector::Capabilities::localized(224, 224),
    )
    .unwrap();
    for sequence in 1..=2 {
        let mut o = observation(sequence, sequence * 750, 900);
        o.objects.boxes[0] = Some(detector::Detection {
            score: o.score,
            bounds: detector::Bounds {
                left: 100,
                top: 100,
                right: 900,
                bottom: 900,
            },
        });
        m.observe(o, sequence * 750 + 600).unwrap();
    }
    assert_eq!(m.presence(), Presence::Person);
    assert_eq!(m.observe(observation(3, 2250, 415), 2850), Ok(None));
    assert_eq!(
        m.observe(observation(4, 3000, 364), 3600),
        Ok(Some(Event::PersonLeft))
    );
    assert_eq!(m.presence(), Presence::Clear);
    assert_eq!(
        m.latest().unwrap().score.permille(),
        364,
        "Raw model scores remain available unchanged"
    );
    assert_eq!(m.unavailable(), Some(Event::Unavailable));
}

#[test]
fn localized_policy_filters_boxes_before_presence_and_publication() {
    let mut m = Monitor::with_capabilities(
        Policy {
            minimum_box_permille: 766,
            ..Policy::default()
        },
        detector::Capabilities::localized(224, 224),
    )
    .unwrap();
    let bounds = detector::Bounds {
        left: 100,
        top: 100,
        right: 900,
        bottom: 900,
    };
    for (sequence, score) in [(1, 766), (2, 766), (3, 765), (4, 765)] {
        let mut o = observation(sequence, sequence * 750, 900);
        o.objects.boxes[0] = Some(detector::Detection {
            score: Score::new(700).unwrap(),
            bounds,
        });
        o.objects.boxes[1] = Some(detector::Detection {
            score: Score::new(score).unwrap(),
            bounds,
        });
        o.objects.truncated = true;
        m.observe(o, sequence * 750 + 600).unwrap();
        let accepted = m.latest().unwrap();
        assert_eq!(accepted.objects.len(), usize::from(score >= 766));
        assert!(accepted.objects.truncated);
        assert_eq!(accepted.score.permille(), 900);
        if sequence == 2 {
            assert_eq!(m.presence(), Presence::Person);
        }
    }
    assert_eq!(m.presence(), Presence::Clear);
}
