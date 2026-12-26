//! Feed recorded samples into the fixture and report the actual HAL output.
use super::{finish, open, wait_fixture_ready, AppliedConfig, Event, DEADLINE, FRAMES};
use imu::Session;
use std::{
    thread,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn imu_recording_count() -> usize;
    fn imu_recording_rate() -> u32;
    fn imu_recording_push(offset: usize, count: usize) -> i32;
}

pub(super) fn run(applied: AppliedConfig) {
    // SAFETY: The generated immutable recording is linked into this test image.
    let (total, rate) = unsafe { (imu_recording_count(), imu_recording_rate()) };
    assert!(total > 0);
    assert_eq!(rate, applied.rate_millihz);
    let (mut session, inbox) = open(applied);
    println!("IMU_PLAYBACK BEGIN samples={total} rate_millihz={rate}");
    let started = Instant::now();

    let mut offset = 0;
    while offset < total {
        let count = (total - offset).min(FRAMES as usize);
        let elapsed =
            Duration::from_micros(((offset + count) as u64 * 1_000_000_000) / u64::from(rate));
        thread::sleep((started + elapsed).saturating_duration_since(Instant::now()));
        wait_fixture_ready();
        // SAFETY: The generated helper checks the index and bounded FIFO capacity.
        assert_eq!(unsafe { imu_recording_push(offset, count) }, 0);
        for index in offset..offset + count {
            let Event::Sample(sample) = inbox.wait(Some(DEADLINE)).expect("recorded FIFO sample")
            else {
                panic!("unexpected recorded IMU fault");
            };
            assert_eq!(sample.sequence, index as u64 + 1);
            assert_eq!(sample.sample_interval_us, applied.delivery_interval_us);
            let [ax, ay, az] = sample.accel_mps2;
            let [gx, gy, gz] = sample.gyro_rps;
            println!(
                "IMU_SAMPLE {} {ax:.6} {ay:.6} {az:.6} {gx:.6} {gy:.6} {gz:.6}",
                sample.sequence
            );
        }
        offset += count;
    }
    session.request_stop().expect("request IMU stop");
    finish(&mut session, Ok(()));
    assert!(inbox.try_recv().is_err());
    println!("IMU_PLAYBACK PASS samples={total}");
}
