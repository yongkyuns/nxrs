use crate::{clock, communications, error::Error, fusion, screen, tracker, usb, ReportOptions};
use battery::Device as _;
use communications::{
    AidingConfig, CellularConfig, Collector, Communications, Pairing, Relays, Telemetry,
};
use display::Device as _;
use maps::Zoom;
use messaging::{bounded, Sender};
use navigation::observations::{
    publication, Measurement, Observation, ObservationPublishers, ObservationReader,
    ObservationService, Published, SensorFault,
};
use screen::{Action, Screen};
use std::io::{self, Write};
use std::sync::mpsc::{RecvTimeoutError, TrySendError};
use std::time::{Duration, Instant};
use telemetry::{BleView, Capture, CapturePublisher, CaptureView, Endpoint};
use touch::Session as _;
use tracker::{report_fault, Snapshot, FIX_FRESH, IMU_FRESH};

struct Options {
    reports: ReportOptions,
    ble: bool,
    battery: bool,
    cellular: Option<CellularConfig>,
    relays: Relays,
    aiding: Option<AidingConfig>,
    zoom: Option<Zoom>,
    fusion: Option<fusion::Mode>,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut options = Self {
            reports: ReportOptions::default(),
            ble: false,
            battery: false,
            cellular: None,
            relays: Relays::default(),
            aiding: None,
            zoom: None,
            fusion: None,
        };
        let mut apn = None;
        let mut collector = None;
        let mut pin = None;
        let mut report_interval = None;
        let mut tile_relay = None;
        let mut tile_pin = None;
        let mut time_relay = None;
        let mut time_pin = None;
        let mut aiding_product = None;
        let mut aiding_days = None;
        let mut aiding_cache = None;
        while let Some(arg) = args.next() {
            if options.reports.parse(&arg, &mut args)? {
                continue;
            }
            let value = |args: &mut dyn Iterator<Item = String>| {
                args.next().ok_or(io::ErrorKind::InvalidInput)
            };
            match arg.as_str() {
                "--ble" => options.ble = true,
                "--fusion" => {
                    options.fusion = Some(match value(&mut args)?.as_str() {
                        "primary" => fusion::Mode::Primary,
                        "dual" => fusion::Mode::Dual,
                        _ => return Err(io::ErrorKind::InvalidInput.into()),
                    });
                }
                "--aiding-via-phone" => {
                    options.ble = true;
                    options.relays.phone_time = true;
                }
                "--cellular-apn" => apn = Some(value(&mut args)?),
                "--collector" => collector = Some(value(&mut args)?),
                "--collector-pin" => pin = Some(value(&mut args)?),
                "--cellular-report-secs" => {
                    let seconds = value(&mut args)?
                        .parse()
                        .ok()
                        .filter(|seconds| (1..=86_400).contains(seconds))
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--cellular-report-secs expects 1 through 86400",
                            )
                        })?;
                    report_interval = Some(Duration::from_secs(seconds));
                }
                "--map-relay" => tile_relay = Some(value(&mut args)?),
                "--map-pin" => tile_pin = Some(value(&mut args)?),
                "--time-relay" | "--aiding-relay" => time_relay = Some(value(&mut args)?),
                "--time-pin" | "--aiding-pin" => time_pin = Some(value(&mut args)?),
                "--aiding" => {
                    aiding_product = Some(match value(&mut args)?.as_str() {
                        "live" => gnss::aiding::Product::Live,
                        "predicted" => gnss::aiding::Product::Predicted,
                        _ => return Err(io::ErrorKind::InvalidInput.into()),
                    })
                }
                "--aiding-days" => {
                    aiding_days = Some(
                        value(&mut args)?
                            .parse::<u8>()
                            .ok()
                            .filter(|days| (1..=u8::MAX).contains(days))
                            .ok_or(io::ErrorKind::InvalidInput)?,
                    )
                }
                "--aiding-cache" => {
                    aiding_cache = Some(std::path::PathBuf::from(value(&mut args)?))
                }
                "--map-zoom" => {
                    options.zoom = Some(
                        value(&mut args)?
                            .parse()
                            .ok()
                            .and_then(Zoom::new)
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "--map-zoom expects 15 through 18",
                                )
                            })?,
                    );
                }
                "--battery" => options.battery = true,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, arg)),
            }
        }
        let collector = match (collector, pin) {
            (None, None) if report_interval.is_none() => None,
            (Some(address), Some(pin)) if apn.is_some() => Some(Collector {
                endpoint: Endpoint::parse(&address, &pin)?,
                interval: report_interval.unwrap_or(Duration::from_secs(60)),
            }),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--collector and --collector-pin require each other and --cellular-apn. --cellular-report-secs requires a collector",
                ));
            }
        };
        options.relays.map = match (tile_relay, tile_pin) {
            (None, None) => None,
            (Some(address), Some(pin))
                if communications::DIRECT_RELAY_AVAILABLE && apn.is_none() =>
            {
                Some(Endpoint::parse(&address, &pin)?)
            }
            (Some(_), Some(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "direct map relay is unavailable with cellular. Use BLE for maps.",
                ));
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--map-relay and --map-pin require each other",
                ))
            }
        };
        options.relays.time = match (time_relay, time_pin) {
            (None, None) => None,
            (Some(address), Some(pin))
                if communications::DIRECT_RELAY_AVAILABLE
                    || apn.is_some()
                    || options.relays.phone_time =>
            {
                Some(Endpoint::parse(&address, &pin)?)
            }
            (Some(_), Some(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--time-relay requires --cellular-apn or --aiding-via-phone on a cellular profile",
                ));
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--time-relay and --time-pin require each other",
                ));
            }
        };
        if options.relays.phone_time && options.relays.time.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--aiding-via-phone requires a pinned --time-relay",
            ));
        }
        options.cellular = apn.map(|apn| CellularConfig { apn, collector });
        options.aiding = match aiding_product {
            Some(product) if (options.relays.time.is_some() || options.relays.map.is_some()
                || (product == gnss::aiding::Product::Predicted && aiding_cache.is_some()))
                && (product == gnss::aiding::Product::Predicted || (aiding_days.is_none() && aiding_cache.is_none())) => Some(AidingConfig {
                    product,
                    days: if product == gnss::aiding::Product::Predicted { aiding_days.unwrap_or(7) } else { 0 },
                    cache: aiding_cache,
                    // The cellular worker reserves memory even before the link is online.
                    max_bytes: if options.cellular.is_some() { 24 * 1024 } else { 40 * 1024 },
                }),
            None if aiding_days.is_none() && aiding_cache.is_none() => None,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput,
                "--aiding needs a pinned relay or predicted cache; --aiding-days and --aiding-cache require predicted assistance")),
        };
        if options.battery
            && (options.reports.interval.is_some()
                || options.reports.frames.is_some()
                || options.reports.usb_stream
                || options.ble
                || options.cellular.is_some()
                || options.relays.map.is_some()
                || options.relays.time.is_some()
                || options.aiding.is_some()
                || options.fusion.is_some()
                || options.zoom.is_some())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--battery must be used on its own",
            ));
        }
        Ok(options)
    }
}

enum Event {
    SensorChanged,
    FusionUpdated,
    LinksUpdated,
    ClockSample(clock::Sample),
    Touch { event: touch::Event, missed: bool },
}

fn sensor_event(
    mut capture: CapturePublisher,
    fusion: Option<navigation::FusionInputs>,
    mut record: impl FnMut(&Observation) -> Result<Option<Measurement>, SensorFault> + Send + 'static,
) -> impl FnMut(Observation) -> Option<Event> + Send + 'static {
    move |event| {
        match record(&event) {
            Ok(Some(sample)) => {
                capture.record(sample);
                if let Some(fusion) = &fusion {
                    if fusion::submit(fusion, sample) == navigation::Submit::Disconnected {
                        return Some(Event::FusionUpdated);
                    }
                }
            }
            Ok(None) => {}
            Err(fault) => {
                if let Some(fusion) = &fusion {
                    fusion::fail(fusion, fault);
                }
                capture.sensor_failed();
                return Some(Event::SensorChanged);
            }
        }
        None
    }
}

pub(super) const USAGE: &[&str] = &[
    "motion_tracker [--interval-ms 100..2000] [--frames N] [--stream-usb] [--ble]",
    "  [--cellular-apn APN [--collector IPv4:PORT --collector-pin SHA256 [--cellular-report-secs 1..86400]]]",
    "  [--time-relay IPv4:PORT --time-pin SHA256 [--aiding-via-phone]]",
    "  [--aiding live|predicted [--aiding-days 1..255] [--aiding-cache PATH]]",
    "  [--map-relay IPv4:PORT --map-pin SHA256] [--map-zoom 15..18] or motion_tracker --battery",
    "  [--fusion primary|dual]",
];

pub(super) fn run(args: impl Iterator<Item = String>) -> Result<(), Error> {
    let options = Options::parse(args)?;
    if options.battery {
        return report_battery().map_err(Error::Io);
    }
    crate::health::run(|timer, quiescent| track(options, timer, quiescent))
}

struct StartedSensors<C> {
    sensors: ObservationService<2, Published>,
    readings: ObservationReader<2>,
    capture: Capture,
    capture_view: CaptureView,
    secondary_present: bool,
    required: Result<(), Error>,
    clock: Option<clock::Clock<C>>,
    fusion: Option<Box<fusion::Fusion>>,
}

// Release setup temporaries before drawing or servicing the event loop.
#[inline(never)]
fn start_sensors(
    events: &Sender<Event>,
    reserve_export: bool,
    fusion_mode: Option<fusion::Mode>,
    quiescent: &mut bool,
) -> io::Result<StartedSensors<impl time::Control>> {
    use imu::Device as _;
    let primary = device::imu::primary_imu();
    let secondary = device::imu::secondary();
    let primary_scale = primary
        .default_config()
        .and_then(|config| primary.resolve(config));
    let secondary_config = secondary.default_config();
    let secondary_present = !matches!(&secondary_config, Err(imu::DeviceError::Unsupported));
    let secondary_scale = secondary_config.and_then(|config| secondary.resolve(config));
    // A display can start BLE later; headless builds without BLE retain only
    // clock/fault state and do not reserve the full-rate export pool.
    let rates = [&primary_scale, &secondary_scale]
        .map(|applied| applied.as_ref().ok().map(|config| config.rate_millihz));
    let (capture, [primary_capture, secondary_capture, gnss_capture]) =
        Capture::new(communications::capture(
            [primary_scale, secondary_scale]
                .map(|applied| applied.ok().and_then(|config| config.counts_scale)),
            rates,
            reserve_export,
        ))?;
    let capture_view = capture.view();
    let (
        ObservationPublishers {
            imu: [mut primary_publisher, mut secondary_publisher],
            gnss,
        },
        [display_readings, readings],
    ) = publication::<2, 2>(IMU_FRESH, Some(FIX_FRESH));
    let mut gnss_publisher = gnss.expect("GNSS publication configured");
    let mut sensors = ObservationService::with_reader(display_readings);
    let (fusion, fusion_inputs) = match fusion_mode {
        Some(mode) => {
            let notify = events.clone();
            let (fusion, inputs) = fusion::Fusion::start(mode, secondary_present, move || {
                let _ = notify.try_send(Event::FusionUpdated);
            })?;
            (Some(fusion), Some(inputs))
        }
        None => (None, None),
    };
    *quiescent = false;
    let mut required = Ok(());
    let clock = clock::open();
    let mut clock_source = clock.is_some().then(clock::GnssSource::default);
    let mut gnss_event = sensor_event(gnss_capture, fusion_inputs.clone(), move |event| {
        gnss_publisher.record(event)
    });
    for result in [
        sensors.start_imu_with(
            0,
            primary,
            events.clone(),
            sensor_event(primary_capture, fusion_inputs.clone(), move |event| {
                primary_publisher.record(event)
            }),
        ),
        sensors.start_gnss_with(device::gnss::primary_gnss(), events.clone(), move |event| {
            let sample = clock_source
                .as_mut()
                .and_then(|source| source.record(&event));
            gnss_event(event).or_else(|| sample.map(Event::ClockSample))
        }),
    ] {
        if let Err(fault) = result {
            if let Some(inputs) = &fusion_inputs {
                fusion::fail(inputs, fault);
            }
            capture_view.sensor_failed();
            report_fault(fault);
            required = Err(Error::SensorStart(fault));
        }
    }
    if required.is_ok() && secondary_present {
        if let Err(fault) = sensors.start_imu_with(
            1,
            secondary,
            events.clone(),
            sensor_event(secondary_capture, fusion_inputs.clone(), move |event| {
                secondary_publisher.record(event)
            }),
        ) {
            if let Some(inputs) = &fusion_inputs {
                fusion::fail(inputs, fault);
            }
            capture_view.sensor_failed();
            report_fault(fault);
        }
    } else {
        // No acquisition owns these endpoints. Their drop must not leave a
        // phantom source keeping an otherwise disconnected capture alive.
        drop(secondary_capture);
        drop(secondary_publisher);
    }
    Ok(StartedSensors {
        sensors,
        readings,
        capture,
        capture_view,
        secondary_present,
        required,
        clock,
        fusion,
    })
}

fn track(
    options: Options,
    mut timer: Option<&mut dyn watchdog::RuntimeWatchdog>,
    quiescent: &mut bool,
) -> Result<(), Error> {
    // Keep the reader through communications restarts.
    let logs = crate::diagnostics::Logs::open()?;
    let interval = crate::preferences(options.reports.interval)?.duration();
    let mut screen = match device::display::primary_display()
        .open()
        .and_then(|display| Screen::new(display, options.zoom.unwrap_or_default()))
    {
        Ok(screen) => Some(screen),
        Err(display::Error::Unsupported) => None,
        Err(error) => {
            log::warn!("motion-tracker display disabled: {error:?}");
            None
        }
    };
    let mut serial = if options.reports.usb_stream {
        // The dashboard and watchdog always require nonblocking output.
        match usb::open(screen.is_none() && timer.is_none()) {
            Ok(output) => Some(output),
            Err(error) => {
                log::warn!("motion-tracker USB stream unavailable: {error}");
                None
            }
        }
    } else {
        None
    };
    let (events, inbox) = bounded(32);
    let notify_links = {
        let events = events.clone();
        move || {
            // The current view remains available if the inbox is full.
            let _ = events.try_send(Event::LinksUpdated);
        }
    };
    let StartedSensors {
        mut sensors,
        readings,
        capture,
        capture_view,
        secondary_present,
        required,
        mut clock,
        mut fusion,
    } = start_sensors(
        &events,
        options.ble || screen.is_some(),
        options.fusion,
        quiescent,
    )?;
    let mut view = BleView::default();
    let start_links = options.ble
        || options.cellular.is_some()
        || options.relays.map.is_some()
        || options.relays.time.is_some()
        || options.aiding.is_some();
    let mut telemetry = Some(Telemetry::new(
        readings,
        capture,
        interval,
        logs,
        sensors.take_gnss_aiding(),
        options.aiding,
    ));
    let link_config = communications::config(
        options.ble,
        options.ble || screen.is_some(),
        options.cellular,
        options.relays,
    );
    let mut communications = start_links
        .then(|| Communications::start(link_config.clone(), &mut telemetry, notify_links.clone()))
        .and_then(|result| match result {
            Ok(links) => Some(links),
            Err(error) => {
                log::warn!("motion-tracker communications unavailable: {error}");
                None
            }
        });
    let mut missed = false;
    let mut touch = screen
        .is_some()
        .then(|| {
            touch::open(move |event| {
                match events.try_send(Event::Touch { event, missed }) {
                    Ok(()) => missed = false,
                    Err(TrySendError::Full(_)) => missed = true,
                    Err(TrySendError::Disconnected(_)) => return false,
                }
                true
            })
        })
        .and_then(|session| match session {
            Ok(touch) => Some(touch),
            Err(touch::Error::Unsupported) => None,
            Err(error) => {
                log::warn!("motion-tracker touch: {error:?}");
                None
            }
        });

    let mut reported_drops = [0; 3];
    let mut reports = 0_u32;
    let mut next = Instant::now();
    let mut redraw = true;
    let mut links_changed = false;
    let mut console_timed_out = false;
    let result = (|| {
        required?;
        // Keep synchronous SPI transfers on the existing display owner at a
        // fixed priority. Acquisition and transport have their own deadlines.
        match screen
            .as_ref()
            .map(|_| execution::configure_current(execution::Priority::Background))
        {
            None | Some(Ok(()) | Err(execution::Error::Unsupported)) => {}
            Some(Err(error)) => {
                log::warn!("motion-tracker display disabled; priority setup: {error:?}");
                screen = None;
            }
        }
        loop {
            let now = Instant::now();
            let fusion_pending = match &mut fusion {
                Some(fusion) => fusion.poll().map_err(Error::Fusion)?,
                None => false,
            };
            if let Some(clock) = &mut clock {
                if clock.deadline().is_some_and(|deadline| now >= deadline) {
                    if let Some(links) = &communications {
                        links.aiding_time(clock.aiding_time());
                    } else {
                        clock.poll_due(now);
                    }
                }
            }
            let finishing = options.reports.frames == Some(reports);
            let report_due = !finishing && now >= next;
            let plot_due = screen
                .as_ref()
                .is_some_and(|screen| now >= screen.deadline());
            if links_changed || report_due || plot_due {
                links_changed = false;
                if let Some(links) = &communications {
                    let update = links.view(view);
                    if update != view {
                        if let Some(active) = &mut screen {
                            if let Err(error) = active.update_link(update) {
                                log::warn!("motion-tracker display disabled: {error:?}");
                                screen = None;
                            }
                            redraw = true;
                        }
                    }
                    view = update;
                }
            }
            if report_due {
                if serial.is_some() {
                    let ([primary, secondary], gnss) = sensors.dropped();
                    for ((name, count), reported) in ["IMU 1", "IMU 2", "GNSS"]
                        .into_iter()
                        .zip([primary, secondary, gnss])
                        .zip(&mut reported_drops)
                    {
                        if let Some(count) = count.filter(|count| *count > *reported) {
                            log::warn!("motion-tracker {name} queue drops: {count}");
                            *reported = count;
                        }
                    }
                }
                sensors.reap_finished(|fault| {
                    if let Some(fusion) = &fusion {
                        fusion.fail_source(fault);
                    }
                    capture_view.sensor_failed();
                    report_fault(fault);
                });
                if touch.as_ref().is_some_and(touch::Session::is_finished) {
                    let mut finished = touch.take().unwrap();
                    let result = finished.join();
                    log::warn!("motion-tracker touch stopped: {result:?}");
                }
            }
            if report_due {
                if let Some(fusion) = &mut fusion {
                    fusion.report(now);
                }
                if let Some(output) = &mut serial {
                    let mut snapshot = Snapshot::from(sensors.snapshot(now));
                    snapshot.clock = capture_view.clock();
                    output.offer(snapshot, now);
                }
                if options.reports.frames.is_some() {
                    reports += 1;
                }
                next = now + interval;
            }
            if let Some(active) = screen.as_mut().filter(|_| plot_due || redraw) {
                let snapshot = Snapshot::from(sensors.snapshot(now));
                if let Err(error) = active.draw(
                    view.link,
                    &snapshot,
                    now,
                    || sensors.satellites(now),
                    |wanted| communications.as_ref().and_then(|links| links.map(wanted)),
                ) {
                    log::warn!("motion-tracker display disabled: {error:?}");
                    screen = None;
                }
                redraw = false;
            }
            if report_due {
                if let Err(error) = crate::health::progress(&mut timer) {
                    break Err(error);
                }
            }
            if let Some(output) = &mut serial {
                if let Err(error) = output.service(Instant::now()) {
                    // An unbound qualification build can still use stderr for
                    // diagnostics. Preserve its stalled-console exit guard.
                    console_timed_out = error.kind() == io::ErrorKind::TimedOut;
                    serial = None;
                }
            }
            let usb_deadline = serial.as_ref().and_then(usb::Reports::deadline);
            let finishing = options.reports.frames == Some(reports);
            if finishing && usb_deadline.is_none() {
                let snapshot = Snapshot::from(sensors.snapshot(now));
                if !console_timed_out {
                    log::info!(
                        "motion-tracker: {reports} frames, interval={} ms, IMU 1 {}, IMU 2 {}, GNSS {}, UTC {:?}",
                        interval.as_millis(),
                        tracker::reading_status(&snapshot.imu[0]),
                        if secondary_present {
                            tracker::reading_status(&snapshot.imu[1])
                        } else {
                            "unavailable"
                        },
                        tracker::reading_status(&snapshot.gnss),
                        clock.as_ref().map(clock::Clock::state),
                    );
                }
                // Preserve a failing status for bring-up scripts.
                use tracker::Reading::{Fault, Live};
                break if !matches!(snapshot.imu[0], Live(_))
                    || (secondary_present && !matches!(snapshot.imu[1], Live(_)))
                    || matches!(snapshot.gnss, Fault)
                {
                    Err(Error::SensorsUnavailable)
                } else {
                    Ok(())
                };
            }
            let wake = match usb_deadline {
                Some(deadline) if finishing => deadline,
                Some(deadline) => next.min(deadline),
                None => next,
            };
            let wake = screen
                .as_ref()
                .map_or(wake, |screen| wake.min(screen.deadline()));
            let wake = clock
                .as_ref()
                .and_then(clock::Clock::deadline)
                .map_or(wake, |deadline| wake.min(deadline));
            let wake = if fusion_pending { wake.min(now) } else { wake };
            match inbox.wait(Some(wake.saturating_duration_since(Instant::now()))) {
                Ok(Event::LinksUpdated) => {
                    links_changed = true;
                    redraw = true;
                }
                Ok(Event::SensorChanged) => redraw = true,
                Ok(Event::FusionUpdated) => {}
                Ok(Event::ClockSample(sample)) => {
                    if let Some(clock) = &mut clock {
                        clock.observe(sample);
                        if let Some(links) = &communications {
                            links.aiding_time(clock.aiding_time());
                        }
                    }
                }
                Ok(Event::Touch { event, missed }) => {
                    match screen
                        .as_mut()
                        .and_then(|screen| screen.input(view.link, event, missed))
                    {
                        Some(Action::Pair) => {
                            if let Err(error) = Communications::pair_or_start(
                                &mut communications,
                                &mut telemetry,
                                |telemetry| {
                                    let mut config = link_config.clone();
                                    config.pair_on_start = true;
                                    Communications::start(config, telemetry, notify_links.clone())
                                },
                            ) {
                                log::warn!("motion-tracker pairing: {error}");
                            }
                            if let (Some(clock), Some(links)) = (&mut clock, &communications) {
                                links.aiding_time(clock.aiding_time());
                            }
                        }
                        Some(Action::CancelPairing) => {
                            if let Some(links) = &communications {
                                links.pair(Pairing::Cancel);
                            }
                        }
                        Some(Action::Redraw) => redraw = true,
                        None => {}
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(Error::InboxClosed);
                }
            }
        }
    })();

    // Give blocking cleanup the full watchdog budget; a stuck join gets no feeds.
    let refresh_watchdog = crate::health::progress(&mut timer);
    if let Some(links) = &communications {
        links.aiding_time(None);
    }
    let stop_clock = clock.as_mut().map(clock::Clock::stop);
    // Ask sensor and touch workers to stop before waiting for either join.
    let mut sensor_fault = None;
    let mut report = |fault| {
        sensor_fault.get_or_insert(fault);
        report_fault(fault);
    };
    sensors.request_stop(&mut report);
    let stop_touch = touch.as_mut().map(touch::Session::request_stop);
    sensors.join(report);
    // No acquisition callback can enqueue another sample after successful join.
    // Fusion then drains its admitted inputs before joining the one worker.
    let stop_fusion = fusion.take().map(fusion::Fusion::stop);
    let join_touch = touch.as_mut().map(touch::Session::join);
    let stop_links = communications.as_mut().map(|links| {
        let result = links.stop();
        drop(links.take_telemetry());
        result
    });
    let touch_finished = touch.as_ref().is_none_or(touch::Session::is_finished);
    if touch_finished && join_touch.as_ref().is_some_and(Result::is_err) {
        // A failed wake may race completion; join that finished handle as well.
        let _ = touch.as_mut().map(touch::Session::join);
    }
    // Communications::stop always joins. A failed sensor/touch wake can return
    // before its worker finishes, whereas a joined terminal error is quiescent.
    *quiescent = sensors.is_quiescent() && touch_finished;
    for (operation, cleanup) in [
        ("refresh watchdog before cleanup", refresh_watchdog),
        (
            "stop clock correction",
            stop_clock.unwrap_or(Ok(())).map_err(Error::ClockStop),
        ),
        (
            "stop touch",
            stop_touch.unwrap_or(Ok(())).map_err(Error::TouchStop),
        ),
        (
            "join touch",
            join_touch.unwrap_or(Ok(())).map_err(Error::TouchJoin),
        ),
        (
            "stop navigation filter",
            stop_fusion.transpose().map(|_| ()).map_err(Error::Fusion),
        ),
        (
            "stop communications",
            stop_links
                .unwrap_or(Ok(()))
                .map_err(Error::CommunicationsStop),
        ),
    ] {
        if let Err(error) = cleanup {
            log::error!("motion-tracker: {operation} failed");
            if result.is_ok() {
                return Err(error);
            }
        }
    }
    if let Some(fault) = sensor_fault {
        if result.is_ok() {
            return Err(Error::SensorStop(fault));
        }
    }
    result
}

fn report_battery() -> io::Result<()> {
    let status = device::battery::primary_battery()
        .status()
        .map_err(|error| io::Error::other(format!("battery status: {error:?}")))?;
    let input = if status.external_power {
        "external power present"
    } else {
        "external power absent"
    };
    let mut output = io::stdout().lock();
    match status.battery {
        Some(battery) => match battery.percent {
            Some(percent) => writeln!(
                output,
                "Battery {percent}% ({:?}, {input})",
                battery.charge_state
            ),
            None => writeln!(
                output,
                "Battery estimate unavailable ({:?}, {input})",
                battery.charge_state
            ),
        },
        None => writeln!(output, "No battery detected ({input})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicle_fusion_is_explicit_and_has_primary_and_dual_modes() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert_eq!(parse(&[]).unwrap().fusion, None);
        assert_eq!(
            parse(&["--fusion", "primary"]).unwrap().fusion,
            Some(fusion::Mode::Primary),
        );
        assert_eq!(
            parse(&["--fusion", "dual"]).unwrap().fusion,
            Some(fusion::Mode::Dual),
        );
        for args in [
            vec!["--fusion"],
            vec!["--fusion", "average"],
            vec!["--fusion", "dual", "--battery"],
        ] {
            assert!(parse(&args).is_err());
        }
    }

    #[test]
    fn fusion_backpressure_does_not_discard_or_modify_raw_publication() {
        let (service, inputs) = navigation::FusionService::with_config(navigation::FusionConfig {
            inbox_capacity: 1,
            ..navigation::FusionConfig::default()
        });
        let (_capture, [primary_capture, _, _]) =
            Capture::new(communications::capture([None; 2], [None; 2], false)).unwrap();
        let (publishers, [mut readings]) = publication::<2, 1>(IMU_FRESH, None);
        let [mut primary, _] = publishers.imu;
        let mut callback = sensor_event(primary_capture, Some(inputs), move |event| {
            primary.record(event)
        });
        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 10_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [1.0, 2.0, -9.0],
            gyro_rps: [0.1, -0.2, 0.3],
        };
        let second = imu::ImuSample {
            sequence: 2,
            timestamp_us: 20_000,
            ..sample
        };
        let now = Instant::now();
        assert!(callback(Observation::imu(0, imu::Event::Sample(sample), now)).is_none());
        // Fusion has no running consumer and its one input slot is occupied.
        assert!(callback(Observation::imu(0, imu::Event::Sample(second), now)).is_none());
        assert_eq!(
            readings.snapshot(now).imu[0],
            tracker::Reading::Live(second)
        );
        drop(callback);
        let stats = service.start().unwrap().stop().unwrap();
        assert_eq!(stats.inputs, 1);
        assert_eq!(stats.continuity_resets, 1);
    }

    #[test]
    fn map_relay_requires_an_address_and_pin_without_requiring_a_modem() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        let pin = "ab".repeat(32);
        assert!(parse(&["--map-relay", "192.0.2.3:8444"]).is_err());
        assert!(parse(&["--map-pin", &pin]).is_err());
        let args = ["--map-relay", "192.0.2.3:8444", "--map-pin", &pin];
        assert!(parse(&[&args[..], &["--cellular-apn", "example"]].concat()).is_err());
        if cellular::LINK_AVAILABLE {
            assert!(parse(&args).is_err());
            return;
        }
        let options = parse(&args).unwrap();
        assert!(options.cellular.is_none());
        assert_eq!(options.relays.map.unwrap().pin, [0xab; 32]);
    }

    #[test]
    fn time_relay_is_explicit_and_can_use_cellular_without_a_collector() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        let pin = "ab".repeat(32);
        assert!(parse(&["--time-relay", "192.0.2.3:8444"]).is_err());
        assert!(parse(&["--time-pin", &pin]).is_err());
        let args = ["--time-relay", "192.0.2.3:8444", "--time-pin", &pin];
        let options = parse(&[&args[..], &["--cellular-apn", "example"]].concat()).unwrap();
        assert_eq!(options.relays.time.unwrap().pin, [0xab; 32]);
        assert!(options.relays.map.is_none());
        assert!(options.cellular.unwrap().collector.is_none());
        assert_eq!(parse(&args).is_ok(), !cellular::LINK_AVAILABLE);
        assert!(parse(&[&args[..], &["--battery"]].concat()).is_err());
        let modem_only = parse(&["--cellular-apn", "example"]).unwrap();
        assert!(modem_only.relays.time.is_none());
        assert!(modem_only.relays.map.is_none());
    }

    #[test]
    fn aiding_product_and_optional_cache_are_explicit_and_receiver_independent() {
        let pin = "ab".repeat(32);
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        let relay = [
            "--cellular-apn",
            "example",
            "--aiding-relay",
            "192.0.2.3:1234",
            "--aiding-pin",
            &pin,
        ];
        let predicted = parse(
            &[
                &relay[..],
                &[
                    "--aiding",
                    "predicted",
                    "--aiding-days",
                    "7",
                    "--aiding-cache",
                    "prediction.bin",
                ],
            ]
            .concat(),
        )
        .unwrap();
        let config = predicted.aiding.unwrap();
        assert_eq!(config.product, gnss::aiding::Product::Predicted);
        assert_eq!(config.days, 7);
        assert_eq!(config.max_bytes, 24 * 1024);
        assert_eq!(
            config.cache.unwrap(),
            std::path::PathBuf::from("prediction.bin")
        );
        let live = parse(&[&relay[..], &["--aiding", "live"]].concat()).unwrap();
        assert_eq!(live.aiding.unwrap().days, 0);
        for suffix in [
            vec!["--aiding", "live", "--aiding-cache", "prediction.bin"],
            vec!["--aiding", "live", "--aiding-days", "7"],
            vec!["--aiding", "predicted", "--aiding-days", "0"],
            vec!["--aiding", "predicted", "--aiding-days", "256"],
            vec!["--aiding", "unknown"],
        ] {
            assert!(parse(&[&relay[..], &suffix[..]].concat()).is_err());
        }
        assert!(parse(&["--aiding", "live"]).is_err());
        assert!(parse(&["--aiding-cache", "prediction.bin"]).is_err());
        assert!(parse(&["--aiding", "predicted"]).is_err());
        let cached = ["--aiding", "predicted", "--aiding-cache", "prediction.bin"];
        let offline = parse(&cached).unwrap();
        assert!(offline.relays.time.is_none());
        assert!(offline.relays.map.is_none());
        assert!(offline.cellular.is_none());
        assert!(!offline.ble);
        let config = offline.aiding.unwrap();
        assert_eq!(config.product, gnss::aiding::Product::Predicted);
        assert_eq!(config.max_bytes, 40 * 1024);
        assert!(parse(&[&["--battery"][..], &cached].concat()).is_err());
    }

    #[test]
    fn cellular_collector_requires_an_address_pin_and_apn() {
        let pin = "aB".repeat(32);
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert!(parse(&["--collector", "192.0.2.3:1234", "--collector-pin", &pin]).is_err());
        assert!(parse(&["--cellular-apn", "example", "--collector", "192.0.2.3:1234"]).is_err());
        assert!(parse(&["--cellular-apn", "example", "--collector-pin", &pin]).is_err());
        assert!(parse(&["--cellular-apn", "example", "--cellular-report-secs", "5"]).is_err());
        let args = [
            "--cellular-apn",
            "example",
            "--collector",
            "192.0.2.3:1234",
            "--collector-pin",
            &pin,
        ];
        let timed = |secs| parse(&[&args[..], &["--cellular-report-secs", secs]].concat());
        assert!(timed("0").is_err());
        assert!(timed("86401").is_err());
        assert_eq!(
            timed("5")
                .unwrap()
                .cellular
                .unwrap()
                .collector
                .unwrap()
                .interval,
            Duration::from_secs(5)
        );

        let launch = |address: &str, pin: &str| {
            parse(&[
                "--cellular-apn",
                "example",
                "--collector",
                address,
                "--collector-pin",
                pin,
            ])
        };
        assert!(launch("192.0.2.3:0", &pin).is_err());
        assert!(launch("192.0.2.3:1234", &"00".repeat(32)).is_err());
        assert!(launch("192.0.2.3:1234", &"é".repeat(32)).is_err());
        let collector = launch("192.0.2.3:1234", &pin)
            .unwrap()
            .cellular
            .unwrap()
            .collector
            .unwrap();
        assert_eq!(collector.endpoint.pin, [0xab; 32]);
        assert_eq!(collector.interval, Duration::from_secs(60));
        assert!(parse(&["--cellular-apn", "example"])
            .unwrap()
            .cellular
            .unwrap()
            .collector
            .is_none());
    }
}
