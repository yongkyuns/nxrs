//! Physical qualification composition, not a hardware-specific streaming app.
#[cfg(target_os = "nuttx")]
#[path = "tls_console.rs"]
mod console;
#[cfg(any(target_os = "nuttx", test))]
mod session;
#[cfg(any(target_os = "nuttx", test))]
#[cfg_attr(test, allow(dead_code))]
mod model {
    include!(concat!(env!("OUT_DIR"), "/stream_detector.rs"));
}
#[cfg(target_os = "nuttx")]
pub(crate) mod device {
    use camera::{Camera, JpegQuality};
    use home_cam::{LiveCamera, StreamOutput, TlsOptions};
    use std::io::Read;
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    };
    use std::time::{Duration, Instant};
    use wifi::{Command, DeliveryError, Event, LinkState, ProviderStatus, Reconnector, Rejected};

    const BYTES: usize = 320 * 240 * 2;
    const STARTUP_HEALTH_AGE_MS: u64 = 5000;
    unsafe extern "C" {
        fn nxrs_wifi_test_credentials(
            ssid: *mut u8,
            password: *mut u8,
            ssid_length: *mut u32,
            password_length: *mut u32,
        ) -> i32;
        fn nxrs_stream_metrics(values: *mut u32, times: *mut u64) -> i32;
        fn nxrs_stream_metrics_cores(values: *mut u32, times: *mut u64, cores: *mut u64) -> i32;
        fn nxrs_stream_address(address: *mut u8) -> i32;
        fn console_ready(descriptor: i32) -> i32;

        fn nxrs_stream_worker_stack(values: *mut u32) -> i32;
    }

    fn read_profile() -> Result<home_cam::network::Profile, String> {
        let mut ssid = [0; 32];
        let mut password = [0; 63];
        let (mut ssid_length, mut password_length) = (0, 0);
        // SAFETY: fixed-size writable arrays/scalars match the no-echo C ABI.
        let result = unsafe {
            nxrs_wifi_test_credentials(
                ssid.as_mut_ptr(),
                password.as_mut_ptr(),
                &mut ssid_length,
                &mut password_length,
            )
        };
        if result != 0 || ssid_length > 32 || password_length > 63 {
            return Err("credential input failed".into());
        }
        home_cam::network::Profile::new(
            &ssid[..ssid_length as usize],
            if password_length == 0 {
                connectivity::WifiAuth::Open
            } else {
                connectivity::WifiAuth::Wpa2Personal(&password[..password_length as usize])
            },
        )
        .map_err(|_| "invalid credentials".into())
    }

    struct Sink {
        events: SyncSender<Event>,
        owner: std::thread::Thread,
    }
    impl Sink {
        fn try_emit(&mut self, event: Event) -> Result<(), Rejected<Event, DeliveryError>> {
            let result = self.events.try_send(event).map_err(|error| match error {
                TrySendError::Full(value) => Rejected {
                    value,
                    error: DeliveryError::Full,
                },
                TrySendError::Disconnected(value) => Rejected {
                    value,
                    error: DeliveryError::Closed,
                },
            });
            self.owner.unpark();
            result
        }
    }

    fn now(origin: Instant) -> u64 {
        origin.elapsed().as_millis() as u64
    }

    fn stage(phase: &str) {
        println!("NXRS_STREAM_STAGE phase={phase}");
    }

    fn report_model_stack() {
        let mut values = [0u32; 2];
        // SAFETY: target SDK observes this calling worker; two scalar outputs.
        if unsafe { nxrs_stream_worker_stack(values.as_mut_ptr()) } == 0 {
            println!(
                "NXRS_DETECTION_STACK budget={} used={}",
                values[0], values[1]
            );
        }
    }

    struct QualifiedDetector<T: detector::Detector>(T);

    impl<T: detector::Detector> detector::Detector for QualifiedDetector<T> {
        fn capabilities(&self) -> detector::Capabilities {
            self.0.capabilities()
        }
        fn detect(
            &mut self,
            image: detector::Image<'_>,
        ) -> Result<detector::DetectionResult, detector::DeviceError> {
            // SAFETY: qualification observes the native SDK context on this CPU.
            let previous = super::model::compute_state();
            let result = self.0.detect(image);
            if super::model::compute_state() != previous {
                return Err(detector::DeviceError::Model);
            }
            result
        }
    }

    impl<T: detector::Detector> Drop for QualifiedDetector<T> {
        fn drop(&mut self) {
            report_model_stack();
        }
    }

    fn address() -> Result<Ipv4Addr, String> {
        let mut bytes = [0; 4];
        // SAFETY: writable four-byte IPv4 output, queried with native headers.
        if unsafe { nxrs_stream_address(bytes.as_mut_ptr()) } != 0 {
            return Err("no station IPv4 address".into());
        }
        Ok(Ipv4Addr::from(bytes))
    }

    fn report<D: camera::Camera, O: StreamOutput>(
        live: &LiveCamera<D, BYTES, Vec<u8>, O>,
        elapsed: u64,
        online: bool,
        attempts: u64,
        rejoined: u64,
        previous: &mut Option<[u64; 6]>,
    ) -> Result<(), String> {
        let mut memory = [0; 6];
        let mut times = [0; 6];

        {
            let mut stack = [0; 2];
            // SAFETY: the same target-header witness observes this owner task.
            if unsafe { nxrs_stream_worker_stack(stack.as_mut_ptr()) } == 0 {
                println!("NXRS_STREAM_STACK budget={} used={}", stack[0], stack[1]);
            }
        }
        let (base, cores) = times.split_at_mut(3);
        // SAFETY: writable arrays match the three output arrays in C.
        if unsafe {
            nxrs_stream_metrics_cores(memory.as_mut_ptr(), base.as_mut_ptr(), cores.as_mut_ptr())
        } != 0
        {
            return Err("resource measurement failed".into());
        }
        let Some(last) = previous.replace(times) else {
            return Ok(());
        };
        let elapsed_us = times[0]
            .checked_sub(last[0])
            .ok_or("measurement clock regressed")?;
        let idle_us = times[1]
            .checked_sub(last[1])
            .ok_or("idle counter regressed")?;
        if elapsed_us == 0 || idle_us > elapsed_us {
            return Err(format!(
                "invalid CPU accounting interval wall_us={elapsed_us} idle_us={idle_us}"
            ));
        }
        let busy = 1000 - idle_us * 1000 / elapsed_us;
        if times[3] == 2 && last[3] == 2 {
            let cpu0 = times[4]
                .checked_sub(last[4])
                .ok_or("CPU 0 idle counter regressed")?;
            let cpu1 = times[5]
                .checked_sub(last[5])
                .ok_or("CPU 1 idle counter regressed")?;
            println!(
                "NXRS_STREAM_CORES cpu0_busy_pm={} cpu1_busy_pm={}",
                1000 - cpu0.min(elapsed_us) * 1000 / elapsed_us,
                1000 - cpu1.min(elapsed_us) * 1000 / elapsed_us
            );
        }
        println!(
            "NXRS_STREAM_HEAP user_free={} user_largest={} kernel_free={} kernel_largest={}",
            memory[2], memory[3], memory[4], memory[5]
        );
        let stats = live.stats();
        let discarded = stats
            .camera_discarded
            .ok_or("camera discard accounting unavailable")?;
        println!(
            "NXRS_STREAM_REPORT ms={elapsed} captured={} delivered={} bytes={} max_bytes={} heap_user={} heap_kernel={} cpu_busy_pm={} owner_cpu_ms={} online={} attempts={attempts} rejoined={rejoined} errors={} camera_discarded={discarded}",
            stats.captured,
            stats.stream.frames_completed,
            stats.captured_bytes,
            stats.max_frame_bytes,
            memory[0],
            memory[1],
            busy,
            times[2] / 1000,
            u8::from(online),
            stats.stream.errors
        );
        println!(
            "NXRS_CAMERA_FRESHNESS captured={} age_total_ms={} age_max_ms={} superseded={}",
            stats.captured,
            stats.capture_age_total_ms,
            stats.capture_age_max_ms,
            stats.camera_superseded.unwrap_or(0)
        );
        if let Some(tls) = stats.tls {
            println!(
                "NXRS_TLS_REPORT ms={elapsed} captured={} delivered={} handshakes={} failures={} last={:?} heap_user={} heap_kernel={}",
                stats.captured,
                stats.stream.frames_completed,
                tls.handshakes,
                tls.failures,
                tls.last_failure,
                memory[0],
                memory[1]
            );
        }
        if let Some(detection) = live.detection() {
            let s = detection.snapshot();
            let (sequence, age_ms, score) = s.latest.map_or((0, 0, 0), |v| {
                (
                    v.sequence,
                    elapsed.saturating_sub(v.captured_ms),
                    v.score.permille(),
                )
            });
            println!(
                "NXRS_DETECTION_REPORT ms={elapsed} state={:?} submitted={} completed={} failures={} inference_us={} max_inference_us={} events={} sequence={sequence} age_ms={age_ms} score={score}",
                s.presence,
                s.worker.submitted,
                s.worker.completed,
                s.failures,
                s.worker.inference_us,
                s.worker.max_inference_us,
                s.event_count
            );
        }
        Ok(())
    }

    fn dispatch_events<W, F>(
        network: &mut Reconnector<W, F>,
        receiver: &Receiver<Event>,
        elapsed: u64,
    ) -> Result<(), String>
    where
        W: wifi::Wifi,
        F: FnMut() -> Result<Command, wifi::Error>,
    {
        for _ in 0..16 {
            match receiver.try_recv() {
                Ok(event) => network
                    .on_event(event, elapsed)
                    .map_err(|error| format!("wifi event {error:?}"))?,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => return Err("wifi event channel closed".into()),
            }
        }
        Ok(())
    }

    fn wait_addressed<W, F>(
        network: &mut Reconnector<W, F>,
        receiver: &Receiver<Event>,
        origin: Instant,
    ) -> Result<(), String>
    where
        W: wifi::Wifi,
        F: FnMut() -> Result<Command, wifi::Error>,
    {
        let deadline = Instant::now() + Duration::from_secs(90);
        while Instant::now() < deadline {
            let elapsed = now(origin);
            dispatch_events(network, receiver, elapsed)?;
            network
                .poll(elapsed)
                .map_err(|error| format!("wifi policy {error:?}"))?;
            if network.link() == LinkState::Addressed {
                return Ok(());
            }
            std::thread::park_timeout(Duration::from_millis(5));
        }
        Err("Wi-Fi did not reach addressed state before TLS startup".into())
    }

    struct Options {
        update: Option<home_cam::update::Update>,
        duration: super::session::Duration,
        reconnect: u64,
        detection_enabled: bool,
        ordered_frames: bool,
        sample_interval_ms: u64,
        width: u16,
        height: u16,
        port: u16,
    }

    enum RunOutcome {
        Stopped,
        Renew,
        Healthy(home_cam::startup::Health),
    }

    fn run_live<D, O, W, F>(
        mut live: LiveCamera<D, BYTES, Vec<u8>, O>,
        network: &mut Reconnector<W, F>,
        receiver: &Receiver<Event>,
        options: &Options,
        stop_control: Option<&AtomicU8>,
        origin: Instant,
        trial: bool,
    ) -> Result<RunOutcome, String>
    where
        D: camera::Camera,
        O: StreamOutput,
        W: wifi::Wifi,
        F: FnMut() -> Result<Command, wifi::Error>,
    {
        let duration = &options.duration;
        let (reconnect, detection_enabled, sample_interval_ms) = (
            options.reconnect,
            options.detection_enabled,
            options.sample_interval_ms,
        );
        let (width, height, port) = (options.width, options.height, options.port);
        let result: Result<(), String> = (|| {
            if detection_enabled {
                use person_detection::{Error, Policy, Session, WorkerOptions};
                stage("detection_spawn");
                let detection = Session::start(
                    WorkerOptions {
                        frame_capacity: BYTES,
                        sample_interval_ms,
                        stack_bytes: detector::execution_budget().ok_or("detector execution budget unavailable")?.stack_bytes,
                    },
                    Policy::default(),
                    || {
                        // Match the product: inference and media delivery use normal priority.
                        os::execution::configure_current(os::execution::Priority::Normal)
                            .map_err(|_| Error::Worker)?;
                        stage("detection_worker");
                        report_model_stack();
                        stage("detection_person");
                        let model = super::model::open()?;
                        let mut detector = QualifiedDetector(model);
                        let person = detector::Detector::detect(
                            &mut detector,
                            detector::Image::jpeg(
                                include_bytes!("../../detection/person.jpg"),
                                96,
                                96,
                            ),
                        )?
                        .person_score;
                        stage("detection_background");
                        let background = detector::Detector::detect(
                            &mut detector,
                            detector::Image::jpeg(
                                include_bytes!("../../detection/background.jpg"),
                                96,
                                96,
                            ),
                        )?
                        .person_score;
                        if person.permille() < 500 || background.permille() >= 500 {
                            return Err(Error::Model);
                        }
                        println!(
                            "NXRS_DETECTION_WITNESS person={} background={}",
                            person.permille(),
                            background.permille()
                        );
                        report_model_stack();
                        Ok(detector)
                    },
                )
                .map_err(|error| format!("detection worker {error:?}"))?;
                live.attach_detection(detection)
                    .map_err(|error| format!("detection attach {error:?}"))?;
                println!("NXRS_DETECTION_ENABLED sample_ms={sample_interval_ms}");
            }
            stage("capture_start");
            live.start(width, height)
                .map_err(|error| format!("camera start {error:?}"))?;
            stage("running");
            let mut was_online = false;
            let mut did_reconnect = reconnect == 0;
            let started = now(origin);
            let (mut last_report, mut last_capture, mut captured) = (started, started, 0);
            let mut reported_errors = 0;
            let mut measurement = None;
            let mut control = super::session::Control::default();
            report(&live, 0, false, 0, 0, &mut measurement)?;
            loop {
                let elapsed = now(origin);
                if options
                    .update
                    .as_ref()
                    .is_some_and(home_cam::update::Update::ready)
                {
                    break;
                }
                if duration.expired(elapsed.saturating_sub(started)) {
                    break;
                }
                if stop_control.is_some_and(|flag| flag.load(Ordering::Acquire) != 0) {
                    break;
                }
                if stop_control.is_none() && *duration == super::session::Duration::Continuous {
                    // TLS mode gives the sole UART reader to the TLS worker.
                    // Plain HTTP retains its existing bounded stop parser.
                    let ready = unsafe { console_ready(0) };
                    if ready > 0 {
                        let mut input = [0; 16];
                        if let Ok(count) = std::io::stdin().read(&mut input) {
                            if control.input(&input[..count]) {
                                break;
                            }
                        }
                    }
                }
                dispatch_events(network, receiver, elapsed)?;
                network
                    .poll(elapsed)
                    .map_err(|error| format!("wifi policy {error:?}"))?;
                let online = network.link() == LinkState::Addressed;
                if online && !was_online {
                    if stop_control.is_some() {
                        println!("NXRS_TLS_LISTEN ip={} port={port}", address()?);
                    } else {
                        println!(
                            "NXRS_STREAM_ONLINE ip={} port={port} ms={elapsed}",
                            address()?
                        );
                    }
                }
                if !online && was_online {
                    println!("NXRS_STREAM_OFFLINE ms={elapsed}");
                }
                was_online = online;
                live.poll(elapsed, online)
                    .map_err(|error| format!("stream {error:?}"))?;
                if trial
                    && online
                    && home_cam::startup::healthy(&live, elapsed, STARTUP_HEALTH_AGE_MS)
                {
                    break;
                }
                let stats = live.stats();
                if stats.stream.errors != reported_errors {
                    println!(
                        "NXRS_STREAM_ERROR ms={elapsed} reason={:?}",
                        stats.stream.last_failure
                    );
                    reported_errors = stats.stream.errors;
                }
                let advanced = stats.captured != captured;
                if advanced {
                    captured = stats.captured;
                    last_capture = elapsed;
                }
                if elapsed.saturating_sub(last_capture) > 5000 {
                    return Err("camera stalled".into());
                }
                if !did_reconnect && elapsed.saturating_sub(started) >= reconnect * 1000 {
                    network
                        .request_reconnect(elapsed)
                        .map_err(|error| format!("reconnect {error:?}"))?;
                    did_reconnect = true;
                    println!("NXRS_STREAM_RECONNECT_REQUEST ms={elapsed}");
                }
                if elapsed.saturating_sub(last_report) >= 10_000 {
                    report(
                        &live,
                        elapsed,
                        online,
                        network.stats().attempts,
                        network.stats().reconnections,
                        &mut measurement,
                    )?;
                    last_report = elapsed;
                }
                let wake = network
                    .next_deadline_ms()
                    .into_iter()
                    .chain(live.next_poll_at_ms())
                    .min()
                    .unwrap_or(elapsed + 5)
                    .min(elapsed + 5);
                let remaining = wake.saturating_sub(now(origin));
                if !advanced || remaining != 0 {
                    std::thread::park_timeout(Duration::from_millis(remaining.max(1)));
                }
            }
            report(
                &live,
                now(origin),
                was_online,
                network.stats().attempts,
                network.stats().reconnections,
                &mut measurement,
            )?;
            let stats = live.stats();
            if options
                .update
                .as_ref()
                .is_some_and(home_cam::update::Update::ready)
            {
                return Ok(());
            }
            if stop_control.is_some_and(|flag| flag.load(Ordering::Acquire) == 2) {
                return Ok(());
            }
            if stats.captured == 0 || stats.stream.frames_completed == 0 {
                return Err("no delivered frames".into());
            }
            if reconnect != 0 && network.stats().reconnections == 0 {
                return Err("link recovery not observed".into());
            }
            if let Some(tls) = stats.tls {
                if tls.handshakes == 0 {
                    return Err("no authenticated TLS session".into());
                }
            }
            Ok(())
        })();
        let stats = live.stats();
        let renewal =
            result.is_ok() && stop_control.is_some_and(|flag| flag.load(Ordering::Acquire) == 2);
        let stopped = if trial && !renewal && result.is_ok() {
            home_cam::startup::retire_healthy(live, now(origin), STARTUP_HEALTH_AGE_MS)
                .map(RunOutcome::Healthy)
                .map_err(|error| format!("startup retirement {error:?}"))
        } else {
            live.stop()
                .map(|()| {
                    if renewal {
                        RunOutcome::Renew
                    } else {
                        RunOutcome::Stopped
                    }
                })
                .map_err(|error| format!("camera stop {error:?}"))
        };
        result?;
        let health = stopped?;
        if let Some(tls) = stats.tls {
            println!(
                "NXRS_TLS_DELIVERED captured={} delivered={} handshakes={} failures={}",
                stats.captured, stats.stream.frames_completed, tls.handshakes, tls.failures
            );
        }
        Ok(health)
    }

    // Same hardware and clock settings, with no Wi-Fi, detector or stream
    // client. Measure useful frames and active owner work separately.
    fn measure_camera(mode: &str) -> Result<(), String> {
        if mode == "jpeg" {
            unsafe extern "C" {
                fn nxrs_stream_cp_context_check() -> i32;
                fn nxrs_stream_vector_check() -> i32;
            }
            // SAFETY: synchronous fixture checks own and join their test task.
            let context = unsafe { nxrs_stream_cp_context_check() };
            if context != i32::MIN {
                println!("NXRS_CP_CONTEXT_SELFTEST result={context}");
                if context != 0 {
                    return Err(format!("CP context self-test {context}"));
                }
            }
            let vector = unsafe { nxrs_stream_vector_check() };
            if vector != i32::MIN {
                println!("NXRS_JPEG_SIMD_SELFTEST result={vector}");
                if vector != 0 {
                    return Err(format!("JPEG vector self-test {vector}"));
                }
            }
        }
        use camera::{Camera, Format, PixelFormat};
        let pixels = match mode {
            "raw" => PixelFormat::Rgb565,
            "yuyv" | "borrow-yuyv" => PixelFormat::Yuyv,
            "jpeg" => PixelFormat::Jpeg,
            _ => return Err("use measure-camera raw|yuyv|borrow-yuyv|jpeg".into()),
        };
        let format = Format {
            width: 320,
            height: 240,
            pixels,
        };
        let mut camera = camera::open().map_err(|e| format!("camera open {e:?}"))?;
        camera
            .set_jpeg_quality(camera::JpegQuality::new(81).unwrap())
            .map_err(|e| format!("quality {e:?}"))?;
        if camera
            .start(format)
            .map_err(|e| format!("camera start {e:?}"))?
            != format
        {
            return Err("unexpected format".into());
        }
        let mut storage = vec![0; 320 * 240 * 2];
        let data = storage.as_mut_slice();
        let origin = Instant::now();
        let mut times = [0; 3];
        let mut memory = [0; 2];
        let result: Result<(), String> = (|| {
            if unsafe { nxrs_stream_metrics(memory.as_mut_ptr(), times.as_mut_ptr()) } != 0 {
                return Err("camera measurement clock unavailable".into());
            }
            let start_cpu = times[2];
            let mut frames = 0u32;
            let mut total_poll = 0u128;
            let mut max_poll = 0u128;
            while origin.elapsed() < Duration::from_secs(5) {
                let before = Instant::now();
                let frame = if mode == "borrow-yuyv" {
                    camera
                        .poll_frame_ref(now(origin))
                        .map_err(|e| format!("borrowed camera read {e:?}"))?
                        .map(|(capture, bytes)| {
                            assert_eq!(capture.len, bytes.len());
                            capture
                        })
                } else {
                    camera
                        .poll_frame(now(origin), data)
                        .map_err(|e| format!("camera read {e:?}"))?
                };
                let elapsed = before.elapsed().as_micros();
                if let Some(frame) = frame {
                    if frame.format != format
                        || frame.len > data.len()
                        || !format.accepts_len(frame.len)
                        || (pixels == PixelFormat::Jpeg
                            && (!data[..frame.len].starts_with(&[0xff, 0xd8])
                                || !data[..frame.len].ends_with(&[0xff, 0xd9])))
                    {
                        return Err("invalid camera frame".into());
                    }
                    frames += 1;
                    total_poll += elapsed;
                    max_poll = max_poll.max(elapsed);
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            if frames == 0
                || unsafe { nxrs_stream_metrics(memory.as_mut_ptr(), times.as_mut_ptr()) } != 0
            {
                return Err("no camera measurement".into());
            }
            println!(
                "NXRS_CAMERA_RATE mode={mode} frames={frames} elapsed_us={} poll_us={} max_poll_us={max_poll} cpu_us={} discarded={}",
                origin.elapsed().as_micros(),
                total_poll / u128::from(frames),
                times[2].saturating_sub(start_cpu),
                camera.discarded_frames().unwrap_or(0)
            );
            Ok(())
        })();
        let stopped = camera.stop().map_err(|e| format!("camera stop {e:?}"));
        result?;
        stopped
    }

    pub fn run() -> Result<(), String> {
        let mut arguments: Vec<String> = std::env::args().skip(1).collect();
        if arguments.first().is_some_and(|s| s == "measure-camera") && arguments.len() == 2 {
            return measure_camera(&arguments[1]);
        }
        let startup_mode = arguments.first().is_some_and(|value| value == "boot-tls");
        let mut startup = if startup_mode {
            let watchdog =
                watchdog::adopt().map_err(|error| format!("watchdog adopt {error:?}"))?;
            let boot = boot::open().map_err(|error| format!("boot open {error:?}"))?;
            let trial = home_cam::startup::Trial::begin(boot, watchdog)
                .map_err(|error| format!("boot startup {error:?}"))?;
            trial
        } else {
            None
        };
        if let Some(result) = super::model::batch_command(&arguments) {
            return result;
        }
        if !connectivity::configured(connectivity::Route::Wifi) {
            return Err("stream qualification requires a Wi-Fi profile binding".into());
        }
        let tls_mode = startup_mode || arguments.first().is_some_and(|value| value == "tls");
        if tls_mode {
            arguments.remove(0);
        }
        let ordered_frames = arguments.last().is_some_and(|v| v == "ordered");
        if ordered_frames {
            arguments.pop();
        }
        let (arguments, detection_enabled, sample_interval_ms) = {
            let mut arguments = arguments;
            let interval = arguments
                .last()
                .map(|value| super::session::detection_interval(value))
                .transpose()?
                .flatten();
            if interval.is_some() {
                arguments.pop();
            }
            let requested = arguments.last().is_none_or(|v| v != "no-detection");
            let enabled = requested && super::model::ENABLED;
            if !requested {
                arguments.pop();
            }
            (
                arguments,
                enabled,
                interval.unwrap_or(super::model::SAMPLE_MS),
            )
        };
        if !matches!(arguments.len(), 2 | 4 | 5) {
            return Err("usage: stream_test [tls] SECONDS|continuous RECONNECT_AT_SECONDS [WIDTH HEIGHT [QUALITY]] [no-detection] [sample-ms=N] [ordered]".into());
        }
        let reconnect: u64 = arguments[1].parse().map_err(|_| "reconnect time")?;
        if startup_mode && super::model::ENABLED && !detection_enabled {
            return Err("startup qualification requires the product detector".into());
        }
        let duration = super::session::Duration::parse(&arguments[0], reconnect)?;
        if tls_mode && duration != super::session::Duration::Continuous {
            return Err("TLS mode requires continuous operation".into());
        }
        let (width, height) = if arguments.len() >= 4 {
            (
                arguments[2].parse().map_err(|_| "width")?,
                arguments[3].parse().map_err(|_| "height")?,
            )
        } else {
            (320u16, 240u16)
        };
        if !matches!((width, height), (320, 240) | (640, 480)) {
            return Err("supported JPEG sizes are 320x240 and 640x480".into());
        }
        let quality = JpegQuality::new(if arguments.len() == 5 {
            arguments[4].parse().map_err(|_| "JPEG quality")?
        } else {
            81
        })
        .map_err(|_| "JPEG quality must be 1..100")?;

        let port = if tls_mode { 8443 } else { 8080 };
        let mut options = Options {
            update: None,
            duration,
            reconnect,
            detection_enabled,
            ordered_frames,
            sample_interval_ms,
            width,
            height,
            port,
        };
        stage("credential_reader");
        let mut profile_store = if startup_mode {
            Some(settings::open_credentials().map_err(|error| format!("settings open {error:?}"))?)
        } else {
            None
        };
        let saved = profile_store
            .as_mut()
            .map(home_cam::network::Profile::load)
            .transpose()
            .map_err(|error| format!("config load {error:?}"))?
            .flatten();
        let mut provision = startup_mode && saved.is_none();
        let profile = match saved {
            Some(profile) => {
                println!("NXRS_WIFI_CREDENTIALS_SAVED");
                profile
            }
            None => read_profile()?,
        };
        if !provision {
            drop(profile_store.take());
        }
        let origin = Instant::now();
        // Reuse the bound listener after confirmation; its TLS worker still
        // joins before Wi-Fi quiescence, leaving no active accept loop.
        let mut listener = None;
        loop {
            options.update = if startup_mode && startup.is_none() {
                // Product resource budget: 2 MiB slots, 8 KiB trailer reserve.
                Some(
                    home_cam::update::Update::new(0x200000 - 8192, Duration::from_secs(120))
                        .map_err(|error| format!("update setup {error:?}"))?,
                )
            } else {
                None
            };
            let (sender, receiver) = sync_channel(8);
            stage("wifi_open");
            let controller = wifi::open({
                let mut sink = Sink {
                    events: sender,
                    owner: std::thread::current(),
                };
                move |event| sink.try_emit(event)
            })
            .map_err(|error| format!("wifi open {error:?}"))?;
            let mut network = Reconnector::new(controller, || profile.command());
            let tls_stop = Arc::new(AtomicU8::new(0));
            let mut startup_health = None;
            let operation: Result<(), String> = (|| {
                if tls_mode {
                    stage("wifi_preflight");
                    wait_addressed(&mut network, &receiver, origin)?;
                    println!("NXRS_TLS_ADDRESS ip={}", address()?);
                    if provision {
                        // Prove these credentials work, then use the common
                        // joined retirement below before writing data flash.
                        return Ok(());
                    }
                }
                if listener.is_none() {
                    stage("tcp_bind");
                    listener = Some(
                        TcpListener::bind(("0.0.0.0", port))
                            .map_err(|error| format!("listener {error:?}"))?,
                    );
                }
                if tls_mode {
                    let listener = listener.as_ref().ok_or("missing bound listener")?;
                    loop {
                        stage("camera_open");
                        let mut device =
                            camera::open().map_err(|error| format!("camera open {error:?}"))?;
                        device
                            .set_jpeg_quality(quality)
                            .map_err(|error| format!("JPEG quality {error:?}"))?;
                        if !options.ordered_frames {
                            match device.set_frame_selection(camera::FrameSelection::LatestReady) {
                                Ok(()) | Err(camera::DeviceError::Unsupported) => {}
                                Err(error) => return Err(format!("frame selection {error:?}")),
                            }
                        }
                        stage("pipeline_setup");
                        let stop = tls_stop.clone();
                        let live = LiveCamera::<_, BYTES, _>::new_tls(
                            device,
                            listener
                                .try_clone()
                                .map_err(|error| format!("listener clone {error:?}"))?,
                            std::array::from_fn(|_| vec![0; BYTES]),
                            media_stream::Options::default(),
                            TlsOptions {
                                stack_bytes: 64 * 1024,
                                poll_interval: Duration::from_millis(2),
                            },
                            move || {
                                // Match the product: TLS media delivery runs at normal priority.
                                os::execution::configure_current(os::execution::Priority::Normal)
                                    .map_err(|_| home_cam::Error::Worker)?;
                                super::console::initialize(stop)
                            },
                        );
                        let mut live =
                            live.map_err(|error| format!("TLS composition {error:?}"))?;
                        if let Some(update) = &options.update {
                            live.enable_updates(update.clone())
                                .map_err(|error| format!("update receiver {error:?}"))?;
                        }
                        let outcome = run_live(
                            live,
                            &mut network,
                            &receiver,
                            &options,
                            Some(&tls_stop),
                            origin,
                            startup.is_some(),
                        )?;
                        startup_health = match outcome {
                            RunOutcome::Healthy(health) => Some(health),
                            RunOutcome::Stopped | RunOutcome::Renew => None,
                        };
                        if startup_health.is_some()
                            || options
                                .update
                                .as_ref()
                                .is_some_and(home_cam::update::Update::ready)
                        {
                            break;
                        }
                        match tls_stop.load(Ordering::Acquire) {
                            1 => break,
                            2 => {
                                options.update = options
                                    .update
                                    .take()
                                    .map(home_cam::update::Update::renew)
                                    .transpose()
                                    .map_err(|error| format!("update renewal {error:?}"))?;
                                tls_stop.store(0, Ordering::Release);
                                println!("NXRS_TLS_SESSION_PASS stopped=1 joined=1");
                            }
                            value => {
                                return Err(format!("invalid TLS session control {value}"));
                            }
                        }
                    }
                } else {
                    let listener = listener.take().ok_or("missing bound listener")?;
                    stage("camera_open");
                    let mut device =
                        camera::open().map_err(|error| format!("camera open {error:?}"))?;
                    device
                        .set_jpeg_quality(quality)
                        .map_err(|error| format!("JPEG quality {error:?}"))?;
                    if !options.ordered_frames {
                        match device.set_frame_selection(camera::FrameSelection::LatestReady) {
                            Ok(()) | Err(camera::DeviceError::Unsupported) => {}
                            Err(error) => return Err(format!("frame selection {error:?}")),
                        }
                    }
                    stage("pipeline_setup");
                    let live = LiveCamera::<_, BYTES, _>::new(
                        device,
                        listener,
                        vec![0; BYTES],
                        vec![0; BYTES],
                        vec![0; BYTES],
                        media_stream::Options::default(),
                    )
                    .map_err(|error| format!("composition {error:?}"))?;
                    run_live(live, &mut network, &receiver, &options, None, origin, false)?;
                }
                Ok(())
            })();
            let stop_result = network
                .request_disconnect_and_stop(now(origin))
                .map_err(|error| format!("wifi stop {error:?}"));
            let deadline = Instant::now() + Duration::from_secs(35);
            while network.status() != ProviderStatus::Stopped && Instant::now() < deadline {
                let elapsed = now(origin);
                let _ = dispatch_events(&mut network, &receiver, elapsed);
                let _ = network.poll(elapsed);
                std::thread::park_timeout(Duration::from_millis(5));
            }
            let joined = network
                .finish()
                .map_err(|error| format!("wifi join {error:?}"));
            operation?;
            stop_result?;
            joined?;
            if provision {
                use wifi::QuiescenceControl;
                let mut quiet = wifi::open_for_quiescence()
                    .map_err(|error| format!("config maintenance {error:?}"))?;
                quiet
                    .quiesce()
                    .map_err(|error| format!("config quiet {error:?}"))?;
                let saved = profile
                    .save(profile_store.as_mut().ok_or("missing profile store")?)
                    .map_err(|error| format!("config save {error:?}"));
                let resumed = quiet
                    .resume()
                    .map_err(|error| format!("config resume {error:?}"));
                saved?;
                resumed?;
                drop(quiet);
                drop(profile_store.take());
                provision = false;
                println!("NXRS_WIFI_PROFILE_COMMITTED");
                continue;
            }
            if let Some(update) = options
                .update
                .take()
                .filter(home_cam::update::Update::ready)
            {
                use boot::Control;
                let mut boot = boot::open().map_err(|error| format!("update boot {error:?}"))?;
                let mut quiet = wifi::open_for_quiescence()
                    .map_err(|error| format!("update maintenance {error:?}"))?;
                update
                    .stage(&mut boot, &mut quiet)
                    .map_err(|error| format!("update stage {error:?}"))?;
                drop(quiet);
                // All data-plane owners have joined, and Pending was read back.
                super::console::prepare_reboot()
                    .map_err(|error| format!("update reboot handoff {error:?}"))?;
                let never = boot
                    .reboot()
                    .map_err(|error| format!("update reset {error:?}"))?;
                match never {}
            }
            if let Some(health) = startup_health {
                let trial = startup.take().ok_or("missing trial owner")?;
                let mut quiet = wifi::open_for_quiescence()
                    .map_err(|error| format!("wifi maintenance {error:?}"))?;
                trial
                    .complete(health, &mut quiet, || now(origin))
                    .map_err(|error| format!("trial confirmation {error:?}"))?;
                drop(quiet);
                println!("NXRS_STARTUP_CONFIRMED joined=1 resumed=1 watchdog_stopped=1");
                continue;
            }
            if tls_mode {
                println!("NXRS_TLS_CAMERA_PASS stopped=1 joined=1");
            } else {
                println!("NXRS_STREAM_PASS stopped=1 joined=1");
            }
            return Ok(());
        }
    }
}

#[cfg(target_os = "nuttx")]
fn main() {
    if let Err(error) = device::run() {
        if matches!(std::env::args().nth(1).as_deref(), Some("tls" | "boot-tls")) {
            eprintln!("NXRS_TLS_CAMERA_FAIL error={error}");
        } else {
            eprintln!("NXRS_STREAM_FAIL error={error}");
        }
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("physical stream fixture requires a NuttX camera + Wi-Fi platform");
    std::process::exit(2);
}
