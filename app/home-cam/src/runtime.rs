//! Fixed product lifecycle; qualification controls stay in the stream fixture.
#![forbid(unsafe_code)]
use crate::{commissioning, failure::Failure};
use camera::{Camera, JpegQuality};
use connectivity::Session as _;
use home_cam::{update::Update, LiveCamera, StreamOutput, TlsOptions};

use std::{
    net::TcpListener,
    time::{Duration, Instant},
};

const IMAGE: camera::StreamBudget = camera::STREAM_BUDGET;
const BYTES: usize = IMAGE.jpeg_bytes;
const HEALTH_AGE_MS: u64 = 5000;
const CAPTURE_TIMEOUT_MS: u64 = 5_000;
const RECOVERY_RESET_FRAMES: u64 = 32;
const MAX_RETRY_DELAY: u64 = 30;
// Calibrated on the person-presence comparison at a 2.5% false-positive budget.
const PERSON_BOX_THRESHOLD_PERMILLE: u16 = 766;

fn now(origin: Instant) -> u64 {
    origin.elapsed().as_millis() as u64
}

/// The TLS worker already retires its connections on an offline epoch. Report
/// one offline turn when the station recovered between two observations, so
/// a new interface lifetime cannot inherit pending media or control access.
fn media_online(previous: &mut connectivity::LinkState, current: connectivity::LinkState) -> bool {
    let replaced = previous.ready() && *previous != current;
    *previous = current;
    current.ready() && !replaced
}

enum Outcome {
    SaveWifi,
    Retry,
    Update,
    Reboot,
    Healthy(home_cam::startup::Health),
}

fn camera_failure(stage: &'static str, error: camera::DeviceError) -> Result<Outcome, Failure> {
    // A read can fail while recycling a native capture buffer. Restart only
    // through run_live's joined retirement. Acquisition-time Busy can mean
    // an existing or quarantined owner and remains a terminal error.
    if matches!(
        (stage, error),
        (_, camera::DeviceError::Io | camera::DeviceError::Timeout)
            | ("read", camera::DeviceError::Busy)
    ) {
        logging::log::warn!("CAMERA_RETRY stage={stage} error={error:?}");
        Ok(Outcome::Retry)
    } else {
        Err(Failure::Camera(stage, error))
    }
}

fn run_live<D: Camera, O: StreamOutput>(
    mut live: LiveCamera<D, BYTES, Vec<u8>, O>,
    mut poll_network: impl FnMut(u64) -> Result<(bool, Option<u64>), Failure>,
    now_ms: impl Fn() -> u64,
    update: Option<&Update>,
    trial: bool,
    budget: Option<detector::ExecutionBudget>,
    retry_delay: &mut u64,
) -> Result<Outcome, Failure> {
    let operation: Result<bool, Failure> = (|| {
        if let Some(budget) = budget {
            let detection = person_detection::Session::start(
                person_detection::WorkerOptions {
                    frame_capacity: IMAGE.raw_bytes().max(BYTES),
                    sample_interval_ms: budget.sample_interval_ms,
                    stack_bytes: budget.stack_bytes,
                },
                person_detection::Policy {
                    minimum_box_permille: PERSON_BOX_THRESHOLD_PERMILLE,
                    ..person_detection::Policy::default()
                },
                || {
                    // Schedule the model alongside media delivery at normal priority.
                    execution::configure_current(execution::Priority::Normal)
                        .map_err(|_| person_detection::Error::Worker)?;
                    detector::open(detector::Config::default()).map_err(Into::into)
                },
            )
            .map_err(|e| Failure::Detection("detector startup", e))?;
            live.attach_detection(detection)
                .map_err(|e| Failure::Product("detection attachment", e))?;
        }
        match live.start(IMAGE.width, IMAGE.height) {
            Ok(_) => {}
            Err(home_cam::Error::Camera(camera::capture::Error::Device(error))) => {
                camera_failure("start", error)?;
                return Ok(false);
            }
            Err(error) => return Err(Failure::Product("capture start", error)),
        }
        let mut captured = 0;
        let mut last_capture = now_ms();
        loop {
            if update.is_some_and(|update| update.ready() || update.reboot_requested()) {
                return Ok(false);
            }
            let elapsed = now_ms();
            let (online, network_deadline) = poll_network(elapsed)?;
            match live.poll(elapsed, online) {
                Ok(_) => {}
                Err(home_cam::Error::Camera(camera::capture::Error::Device(error))) => {
                    camera_failure("read", error)?;
                    return Ok(false);
                }
                Err(error) => return Err(Failure::Product("stream", error)),
            }
            if trial && online && home_cam::startup::healthy(&live, elapsed, HEALTH_AGE_MS) {
                // Consuming retirement below joins before handing health to confirmation.
                return Ok(true);
            }
            let stats = live.stats();
            let advanced = stats.captured > captured;
            if advanced {
                captured = stats.captured;
                last_capture = now_ms();
                if captured == RECOVERY_RESET_FRAMES {
                    *retry_delay = 0;
                }
            }
            if now_ms().saturating_sub(last_capture) > CAPTURE_TIMEOUT_MS {
                camera_failure("capture", camera::DeviceError::Timeout)?;
                return Ok(false);
            }
            let wake = network_deadline
                .into_iter()
                .chain(live.next_poll_at_ms())
                .min()
                .unwrap_or(elapsed + 5)
                .min(elapsed + 5);
            let remaining = wake.saturating_sub(now_ms());
            // A completed frame can leave another DMA buffer ready. Poll it
            // immediately; a pending capture advertises its next retry.
            if !advanced || remaining != 0 {
                std::thread::park_timeout(Duration::from_millis(remaining.max(1)));
            }
        }
    })();
    if matches!(operation, Ok(true)) {
        return home_cam::startup::retire_healthy(live, now_ms(), HEALTH_AGE_MS)
            .map(Outcome::Healthy)
            .map_err(|e| Failure::Startup("startup retirement", e));
    }
    let stopped = live
        .stop()
        .map_err(|e| Failure::Product("camera retirement", e));
    stopped?;
    operation?;
    Ok(if update.is_some_and(home_cam::update::Update::ready) {
        Outcome::Update
    } else if update.is_some_and(Update::reboot_requested) {
        Outcome::Reboot
    } else {
        Outcome::Retry
    })
}

fn run_camera_sessions(
    update: &mut Option<Update>,
    mut run_session: impl FnMut(Option<&Update>, &mut u64, Duration) -> Result<Outcome, Failure>,
) -> Result<Outcome, Failure> {
    let mut retry_delay = 0;
    let mut pause = Duration::ZERO;
    loop {
        match run_session(update.as_ref(), &mut retry_delay, pause)? {
            Outcome::Retry => {
                pause = Duration::from_secs(retry_delay);
                retry_delay = (retry_delay * 2).clamp(1, MAX_RETRY_DELAY);
            }
            outcome => return Ok(outcome),
        }
        *update = update
            .take()
            .map(Update::renew)
            .transpose()
            .map_err(|e| Failure::Product("update renewal", e))?;
    }
}

/// Run the application with the selected camera acquisition factory.
pub fn run<C: Camera>(
    mut open_camera: impl FnMut() -> Result<C, camera::DeviceError>,
) -> Result<(), Failure> {
    logging::init(logging::log::LevelFilter::Info).map_err(|e| Failure::Io("logging setup", e))?;
    logging::log::info!("CAMERA_START");
    // An unconfirmed image must inherit the boot deadline. A stable image
    // releases it once, including when the app is started again on this boot.
    use boot::Control;
    let (mut trial, updates_available) = match boot::open() {
        Ok(mut boot) => match boot.state().map_err(|e| Failure::Boot("boot state", e))? {
            boot::State::Stable => {
                watchdog::release_inherited()
                    .map_err(|e| Failure::Watchdog("startup release", e))?;
                (None, true)
            }
            boot::State::Trial => {
                let watchdog = watchdog::adopt().map_err(|e| Failure::Watchdog("watchdog adopt", e))?;
                let trial = home_cam::startup::Trial::begin(boot, watchdog)
                    .map_err(|e| Failure::Startup("startup", e))?;
                (trial, true)
            }
            boot::State::Pending => return Err(Failure::Boot("boot state", boot::DeviceError::InvalidState)),
        },
        Err(boot::DeviceError::Unsupported) => match watchdog::adopt() {
            Err(watchdog::DeviceError::Unsupported) => (None, false),
            Err(e) => return Err(Failure::Watchdog("watchdog adopt", e)),
            Ok(_) => return Err(Failure::Boot("boot open", boot::DeviceError::Unsupported)),
        },
        Err(e) => return Err(Failure::Boot("boot open", e)),
    };
    let budget = detector::execution_budget();
    let mut store = Some(
        settings::open_credentials().map_err(|e| Failure::Settings("credential store open", e))?,
    );
    let mut settings = commissioning::load(
        store.as_mut().ok_or(Failure::State("missing store"))?,
        console::open,
    )?;
    if !settings.save_wifi {
        drop(store.take());
    }
    let origin = Instant::now();
    let mut listener = None;
    loop {
        let mut update = if updates_available && trial.is_none() {
            let (capacity, version) = update_info()?;
            Some(
                home_cam::update::Update::new(capacity, Duration::from_secs(120))
                    .map_err(|e| Failure::Product("update setup", e))?
                    .with_version(version),
            )
        } else {
            None
        };
        let owner = std::thread::current();
        let mut network = settings
            .wifi
            .open_station(move || owner.unpark())
            .map_err(|error| Failure::Connectivity("Wi-Fi open", error))?;
        let mut maintenance = None;
        let operation: Result<Outcome, Failure> = (|| {
            network
                .wait_ready(Duration::from_secs(90), std::thread::park_timeout)
                .map_err(|e| Failure::Connectivity("Wi-Fi readiness", e))?;
            if settings.save_wifi {
                return Ok(Outcome::SaveWifi);
            }
            if trial.is_none() {
                match ssh::start() {
                    Ok(session) => maintenance = session,
                    Err(error) => logging::log::warn!("SSH unavailable: {error}"),
                }
            }
            if listener.is_none() {
                listener = Some(
                    TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 8443))
                        .map_err(|e| Failure::Io("listener", e))?,
                );
            }
            run_camera_sessions(&mut update, |update, retry_delay, pause| {
                let until = Instant::now() + pause;
                loop {
                    network
                        .poll(Instant::now())
                        .map_err(|e| Failure::Connectivity("Wi-Fi", e))?;
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() && network.state().ready() {
                        break;
                    }
                    std::thread::park_timeout(if remaining.is_zero() {
                        Duration::from_millis(50)
                    } else {
                        remaining.min(Duration::from_millis(50))
                    });
                }
                let mut camera = match open_camera() {
                    Ok(camera) => camera,
                    Err(error) => return camera_failure("open", error),
                };
                let quality = JpegQuality::new(81).map_err(|e| Failure::Camera("quality", e))?;
                if let Err(error) = camera.set_jpeg_quality(quality) {
                    return camera_failure("quality", error);
                }
                match camera.set_frame_selection(camera::FrameSelection::LatestReady) {
                    Ok(()) | Err(camera::DeviceError::Unsupported) => {}
                    Err(error) => return camera_failure("frame selection", error),
                }
                let commission = settings.commission.clone();
                let composed = LiveCamera::<_, BYTES, _>::new_tls(
                    camera,
                    listener
                        .as_ref()
                        .ok_or(Failure::State("missing listener"))?
                        .try_clone()
                        .map_err(|e| Failure::Io("listener clone", e))?,
                    std::array::from_fn(|_| vec![0; BYTES]),
                    media_stream::Options::default(),
                    TlsOptions::default(),
                    move || {
                        execution::configure_current(execution::Priority::Normal)
                            .map_err(|_| home_cam::Error::Worker)?;
                        home_cam::bootstrap::initialize(commission)
                    },
                );
                let mut live = match composed {
                    Ok(live) => live,
                    Err(home_cam::Error::Tls(
                        error @ (tls::Error::Io | tls::Error::Time | tls::Error::Authentication),
                    )) => {
                        logging::log::warn!("CAMERA_RETRY stage=tls error={error:?}");
                        return Ok(Outcome::Retry);
                    }
                    Err(error) => return Err(Failure::Product("TLS composition", error)),
                };
                if let Some(update) = update {
                    live.enable_updates(update.clone())
                        .map_err(|e| Failure::Product("update receiver", e))?;
                }
                if audio::AVAILABLE {
                    live.enable_microphone(origin)
                        .map_err(|e| Failure::Product("microphone authorization", e))?;
                }
                let mut previous_link = network.state();
                run_live(
                    live,
                    |_| {
                        network
                            .poll(Instant::now())
                            .map_err(|e| Failure::Connectivity("Wi-Fi", e))?;
                        Ok((
                            media_online(&mut previous_link, network.state()),
                            network
                                .next_service()
                                .map(|at| at.saturating_duration_since(origin).as_millis() as u64),
                        ))
                    },
                    || now(origin),
                    update,
                    trial.is_some(),
                    budget,
                    retry_delay,
                )
            })
        })();
        // Reap the maintenance task before releasing Wi-Fi or modifying flash.
        if let Some(mut session) = maintenance {
            if let Err(error) = session.stop() {
                if !session.is_retired() {
                    // Native SSH may still own sockets or a maintenance shell.
                    // Quarantine the radio owner as well, until device reset.
                    std::mem::forget(network);
                    return Err(Failure::Io("SSH stop", error));
                }
                logging::log::warn!("SSH exited: {error}");
            }
        }
        let retired = network
            .stop()
            .map_err(|e| Failure::Connectivity("Wi-Fi stop", e));
        let outcome = operation?;
        retired?;
        match outcome {
            Outcome::SaveWifi => {
                use settings::Store;
                use wifi::QuiescenceControl;
                let profile_store = store
                    .as_mut()
                    .ok_or(Failure::State("missing profile store"))?;
                if profile_store.requires_radio_quiescence() {
                    let mut quiet = wifi::open_for_quiescence()
                        .map_err(|e| Failure::Wifi("config maintenance", e))?;
                    quiet
                        .quiesce()
                        .map_err(|e| Failure::Wifi("config quiet", e))?;
                    let saved = settings
                        .wifi
                        .save(profile_store)
                        .map_err(|e| Failure::NetworkProfile("config save", e));
                    let resumed = quiet
                        .resume()
                        .map_err(|e| Failure::Wifi("config resume", e));
                    saved?;
                    resumed?;
                } else {
                    settings
                        .wifi
                        .save(profile_store)
                        .map_err(|e| Failure::NetworkProfile("config save", e))?;
                }
                drop(store.take());
                settings.save_wifi = false;
            }
            Outcome::Healthy(health) => {
                use boot::Control;
                let startup = trial.take().ok_or(Failure::State("missing trial owner"))?;
                let mut quiet = wifi::open_for_quiescence()
                    .map_err(|e| Failure::Wifi("confirmation maintenance", e))?;
                startup
                    .complete(health, &mut quiet, || now(origin))
                    .map_err(|e| Failure::Startup("trial confirmation", e))?;
                drop(quiet);
                let mut boot = boot::open().map_err(|e| Failure::Boot("confirmed boot", e))?;
                match boot
                    .reboot_confirmed()
                    .map_err(|e| Failure::Boot("confirmed reboot", e))? {}
            }
            Outcome::Update => {
                let mut quiet = wifi::open_for_quiescence()
                    .map_err(|e| Failure::Wifi("update maintenance", e))?;
                let mut boot = update
                    .take()
                    .ok_or(Failure::State("missing update"))?
                    .activate(&mut quiet)
                    .map_err(|e| Failure::Startup("update stage", e))?;
                drop(quiet);
                match boot
                    .reboot()
                    .map_err(|e| Failure::Boot("update reboot", e))? {}
            }
            Outcome::Reboot => {
                let mut boot = boot::open().map_err(|e| Failure::Boot("maintenance boot", e))?;
                match boot
                    .reboot_confirmed()
                    .map_err(|e| Failure::Boot("maintenance reboot", e))? {}
            }
            Outcome::Retry => return Err(Failure::State("unhandled camera retry")),
        }
    }
}

fn update_info() -> Result<(u32, [u8; 8]), Failure> {
    use boot::Control;
    let mut boot = boot::open().map_err(|e| Failure::Boot("update capacity open", e))?;
    let capacity = boot
        .update_capacity()
        .map_err(|e| Failure::Boot("update capacity", e))?;
    let version = boot
        .current_version()
        .map_err(|e| Failure::Boot("update version", e))?
        .bytes();
    Ok((capacity, version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use camera::{Capture, DeviceError, Format};
    use std::cell::Cell;

    #[test]
    fn a_replaced_ready_route_inserts_one_offline_media_epoch() {
        let first = connectivity::open(connectivity::Config::System, || {}).unwrap();
        let mut second = connectivity::open(connectivity::Config::System, || {}).unwrap();
        let mut previous = first.state();
        assert!(media_online(&mut previous, first.state()));
        assert!(!media_online(&mut previous, second.state()));
        assert!(media_online(&mut previous, second.state()));
        second.stop().unwrap();
        assert!(!media_online(&mut previous, second.state()));
        let third = connectivity::open(connectivity::Config::System, || {}).unwrap();
        assert!(media_online(&mut previous, third.state()));
    }

    struct FailingRead<'a> {
        retired: &'a Cell<u32>,
        stop: Result<(), DeviceError>,
        error: DeviceError,
        frames: u64,
        format: Option<Format>,
    }

    impl Camera for FailingRead<'_> {
        fn start(&mut self, format: Format) -> Result<Format, DeviceError> {
            self.format = Some(format);
            Ok(format)
        }

        fn poll_frame(
            &mut self,
            now: u64,
            bytes: &mut [u8],
        ) -> Result<Option<Capture>, DeviceError> {
            self.frames = self.frames.checked_sub(1).ok_or(self.error)?;
            bytes[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xd9]);
            Ok(Some(Capture {
                format: self.format.unwrap(),
                len: 4,
                timestamp_ms: now,
            }))
        }

        fn stop(&mut self) -> Result<(), DeviceError> {
            self.stop?;
            self.retired.set(self.retired.get() + 1);
            Ok(())
        }
    }

    #[test]
    fn viewer_can_attach_to_the_same_camera_after_thirty_seconds_idle() {
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let retired = Cell::new(0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let live = LiveCamera::new(
            FailingRead {
                retired: &retired,
                stop: Ok(()),
                error: DeviceError::Io,
                frames: 100,
                format: None,
            },
            listener,
            vec![0; BYTES],
            vec![0; BYTES],
            vec![0; BYTES],
            media_stream::Options::default(),
        )
        .unwrap();
        let clock = Cell::new(0);
        let mut viewer = None;
        let mut response = Vec::new();
        let update = Update::new(1024, Duration::from_secs(120)).unwrap();
        let result = run_live(
            live,
            |elapsed| {
                assert_eq!(retired.get(), 0);
                if elapsed == 31_000 {
                    let mut stream = TcpStream::connect(address).unwrap();
                    stream
                        .write_all(b"GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
                        .unwrap();
                    stream.set_nonblocking(true).unwrap();
                    viewer = Some(stream);
                }
                if let Some(stream) = &mut viewer {
                    let mut bytes = [0; 1024];
                    match stream.read(&mut bytes) {
                        Ok(n) => response.extend_from_slice(&bytes[..n]),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(error) => panic!("viewer read: {error}"),
                    }
                    if response
                        .windows(4)
                        .any(|bytes| bytes == [0xff, 0xd8, 0xff, 0xd9])
                    {
                        return Err(Failure::State("frame received"));
                    }
                }
                clock.set(elapsed + if elapsed < 31_000 { 1_000 } else { 5 });
                Ok((true, None))
            },
            || clock.get(),
            Some(&update),
            false,
            None,
            &mut 0,
        );
        assert!(matches!(result, Err(Failure::State("frame received"))));
        assert!(response.starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert_eq!(retired.get(), 1);
    }

    #[test]
    fn repeated_read_errors_back_off_until_capture_recovers() {
        for (error, stop) in [
            (DeviceError::Io, Ok(())),
            (DeviceError::Io, Err(DeviceError::Io)),
            (DeviceError::Busy, Ok(())),
            (DeviceError::Busy, Err(DeviceError::Io)),
        ] {
            let retired = Cell::new(0);
            let mut pauses = Vec::new();
            let mut update = Some(Update::new(1024, Duration::from_secs(1)).unwrap());
            let result = run_camera_sessions(&mut update, |update, retry_delay, pause| {
                assert_eq!(retired.get() as usize, pauses.len());
                pauses.push(pause.as_secs());
                if pauses.len() == 10 {
                    return Ok(Outcome::Update);
                }
                let live = LiveCamera::new(
                    FailingRead {
                        retired: &retired,
                        stop,
                        error,
                        frames: if pauses.len() == 8 {
                            RECOVERY_RESET_FRAMES
                        } else {
                            0
                        },
                        format: None,
                    },
                    TcpListener::bind("127.0.0.1:0").unwrap(),
                    vec![0; BYTES],
                    vec![0; BYTES],
                    vec![0; BYTES],
                    media_stream::Options::default(),
                )
                .unwrap();
                let origin = Instant::now();
                run_live(
                    live,
                    |_| Ok((false, None)),
                    || now(origin),
                    update,
                    false,
                    None,
                    retry_delay,
                )
            });
            if stop.is_ok() {
                assert!(matches!(result, Ok(Outcome::Update)));
                assert_eq!(pauses, [0, 0, 1, 2, 4, 8, 16, 30, 0, 1]);
            } else {
                assert!(matches!(
                    result,
                    Err(Failure::Product(
                        "camera retirement",
                        home_cam::Error::Camera(camera::capture::Error::Device(DeviceError::Io))
                    ))
                ));
                assert_eq!(pauses, [0]);
            }
        }
    }
}
