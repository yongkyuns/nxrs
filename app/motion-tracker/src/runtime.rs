use crate::sensors::Sensors;
use crate::{
    clock, communications,
    error::{Error, PairingError},
    fusion, screen, tracker, usb, ReportOptions,
};
use battery::Device as _;
use boot::Control as _;
use communications::{
    AidingConfig, Collector, Communications, IpConfig, Pairing, Relays, Telemetry,
};
use connectivity::ble::{BleStatus, BleView};
use connectivity::Endpoint;
use display::Device as _;
use logging::log;
use maps::Zoom;
use messaging::{bounded, Sender};
use navigation::observations::{
    publication, Observation, ObservationPublishers, ObservationReader,
};
use navigation::telemetry::export::CaptureLog;
use navigation::telemetry::{Capture, CaptureView};
use screen::{Action, Screen};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use telemetry::logs::journal::MAX_SEGMENT_BYTES;
use telemetry::logs::persistent::{Recorder, Replay};
use touch::{Device as _, Session as _};
use tracker::{report_fault, Snapshot, FIX_FRESH, IMU_FRESH};
use watchdog::ArmedWatchdog as _;
use wifi::QuiescenceControl as _;

struct Options {
    reports: ReportOptions,
    ble: bool,
    battery: bool,
    forget_pairing: bool,
    ip: IpConfig,
    collector: Option<Collector>,
    relays: Relays,
    aiding: Option<AidingConfig>,
    zoom: Option<Zoom>,
    log_dir: Option<PathBuf>,
    log_segment_bytes: u64,
}

// A WPA2 passphrase plus optional CRLF fits in 65 bytes. Reserve an
// extra byte to reject an oversized provisioning file before retaining it.
fn read_password(mut input: impl Read) -> io::Result<Arc<str>> {
    let mut bytes = [0; 66];
    let result = (|| {
        let mut length = 0;
        while length < bytes.len() {
            match input.read(&mut bytes[length..]) {
                Ok(0) => break,
                Ok(count) => length += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if length == bytes.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let text =
            std::str::from_utf8(&bytes[..length]).map_err(|_| io::ErrorKind::InvalidInput)?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        if !(8..=63).contains(&text.len())
            || !text.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Arc::from(text))
    })();
    bytes.fill(0);
    result
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut options = Self {
            reports: ReportOptions::default(),
            ble: false,
            battery: false,
            forget_pairing: false,
            ip: IpConfig::System,
            collector: None,
            relays: Relays::default(),
            aiding: None,
            zoom: None,
            log_dir: None,
            log_segment_bytes: MAX_SEGMENT_BYTES,
        };
        let mut apn = None;
        let mut wifi_ssid = None;
        let mut wifi_password_file = None;
        let mut wifi_open = false;
        let mut collector = None;
        let mut pin = None;
        let mut report_interval = None;
        let mut collector_logs = false;
        let mut collector_log_format = None;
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
                "--forget-pairing" => options.forget_pairing = true,
                "--aiding-via-phone" => {
                    options.ble = true;
                    options.relays.phone_time = true;
                }
                "--cellular-apn" => apn = Some(value(&mut args)?),
                "--wifi-ssid" => wifi_ssid = Some(value(&mut args)?),
                "--wifi-password-file" => wifi_password_file = Some(value(&mut args)?),
                "--wifi-open" => wifi_open = true,
                "--collector" => collector = Some(value(&mut args)?),
                "--collector-pin" => pin = Some(value(&mut args)?),
                "--collector-logs" => collector_logs = true,
                "--log-dir" => options.log_dir = Some(PathBuf::from(value(&mut args)?)),
                "--log-segment-kib" => {
                    let kib = value(&mut args)?
                        .parse::<u64>()
                        .ok()
                        .filter(|kib| (4..=MAX_SEGMENT_BYTES / 1024).contains(kib))
                        .ok_or(io::ErrorKind::InvalidInput)?;
                    options.log_segment_bytes = kib * 1024;
                }
                "--collector-log-format" => {
                    collector_log_format = Some(match value(&mut args)?.as_str() {
                        "json" => logging::wire::Encoding::Json,
                        "protobuf" => logging::wire::Encoding::Protobuf,
                        _ => return Err(io::ErrorKind::InvalidInput.into()),
                    });
                }
                "--cellular-report-secs" | "--collector-report-secs" => {
                    let seconds = value(&mut args)?
                        .parse()
                        .ok()
                        .filter(|seconds| (1..=86_400).contains(seconds))
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--collector-report-secs expects 1 through 86400",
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
            (None, None)
                if report_interval.is_none()
                    && !collector_logs
                    && collector_log_format.is_none() =>
            {
                None
            }
            (Some(address), Some(pin)) => Some(Collector {
                endpoint: Endpoint::parse(&address, &pin)?,
                interval: report_interval.unwrap_or(Duration::from_secs(60)),
                logs: collector_logs,
                log_format: collector_log_format.unwrap_or_default(),
            }),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--collector and --collector-pin require each other. Report intervals and log routes require a collector",
                ));
            }
        };
        if collector_logs
            && ((options.ble && options.log_dir.is_none())
                || report_interval.is_some()
                || collector_log_format.is_some())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--collector-logs with BLE requires a persistent log directory; summary report intervals and log formats are separate routes",
            ));
        }
        options.relays.map = match (tile_relay, tile_pin) {
            (None, None) => None,
            (Some(address), Some(pin)) if apn.is_none() || wifi_ssid.is_some() => {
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
                ));
            }
        };
        options.relays.time = match (time_relay, time_pin) {
            (None, None) => None,
            (Some(address), Some(pin)) => Some(Endpoint::parse(&address, &pin)?),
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
        let metered = apn.is_some();
        options.ip = match (apn, wifi_ssid, wifi_password_file) {
            (Some(apn), None, None) if !wifi_open => IpConfig::Cellular { apn },
            (cellular_apn, Some(ssid), file) => {
                if !connectivity::configured(connectivity::Route::Wifi) {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Wi-Fi is unavailable",
                    ));
                }
                if wifi_open == file.is_some() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                if ssid.is_empty() || ssid.len() > 32 {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                let password = file
                    .map(|path| read_password(std::fs::File::open(path)?))
                    .transpose()?;
                if cellular_apn.is_some()
                    && !connectivity::configured(connectivity::Route::Cellular)
                {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                IpConfig::Wifi {
                    ssid,
                    password,
                    cellular_apn,
                }
            }
            (None, None, None) if !wifi_open => IpConfig::System,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a Wi-Fi password file requires --wifi-ssid",
                ));
            }
        };
        options.collector = collector;
        options.aiding = match aiding_product {
            Some(product) if (options.relays.time.is_some() || options.relays.map.is_some()
                || (product == gnss::aiding::Product::Predicted && aiding_cache.is_some()))
                && (product == gnss::aiding::Product::Predicted || (aiding_days.is_none() && aiding_cache.is_none())) => Some(AidingConfig {
                    product,
                    days: if product == gnss::aiding::Product::Predicted { aiding_days.unwrap_or(7) } else { 0 },
                    cache: aiding_cache,
                    // The cellular worker reserves memory even before the link is online.
                    max_bytes: if metered { 24 * 1024 } else { 40 * 1024 },
                }),
            None if aiding_days.is_none() && aiding_cache.is_none() => None,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput,
                "--aiding needs a pinned relay or predicted cache; --aiding-days and --aiding-cache require predicted assistance")),
        };
        if (options.battery || options.forget_pairing)
            && ((options.battery && options.forget_pairing)
                || options.reports.interval.is_some()
                || options.reports.frames.is_some()
                || options.reports.usb_stream
                || options.ble
                || !matches!(options.ip, IpConfig::System)
                || options.collector.is_some()
                || options.relays.map.is_some()
                || options.relays.time.is_some()
                || options.aiding.is_some()
                || options.zoom.is_some())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--battery and --forget-pairing must each be used on their own",
            ));
        }
        Ok(options)
    }
}

enum Event {
    SensorChanged,
    LinksUpdated,
    ClockSample(clock::Sample),
    Touch { event: touch::Event, missed: bool },
}

fn sensor_event(
    mut capture: impl telemetry::logs::Sink<navigation::observations::Measurement> + Send + 'static,
) -> impl FnMut(Observation) -> Option<Event> + Send + 'static {
    move |event| {
        if let Some(sample) = event.measurement() {
            capture.record(sample);
        }
        if event.fault().is_some() {
            capture.source_failed();
            Some(Event::SensorChanged)
        } else {
            None
        }
    }
}

pub(super) const USAGE: &[&str] = &[
    "motion_tracker [--interval-ms 100..2000] [--frames N] [--stream-usb] [--ble]",
    "  [--cellular-apn APN] [--wifi-ssid SSID (--wifi-open | --wifi-password-file PATH)]",
    "  [--collector IPv4:PORT --collector-pin SHA256]",
    "  [--collector-report-secs 1..86400] [--collector-log-format json|protobuf] | --collector-logs",
    "  [--log-dir PATH [--log-segment-kib 4..2048]]",
    "  [--time-relay IPv4:PORT --time-pin SHA256 [--aiding-via-phone]]",
    "  [--aiding live|predicted [--aiding-days 1..255] [--aiding-cache PATH]]",
    "  [--map-relay IPv4:PORT --map-pin SHA256] [--map-zoom 15..18]",
    "  or motion_tracker --battery | motion_tracker --forget-pairing",
];

pub(super) fn run(
    args: impl Iterator<Item = String>,
    mut observe_pairing: impl FnMut(&[u8; 32]),
) -> Result<(), Error> {
    let options = Options::parse(args)?;
    if options.battery {
        return report_battery();
    }
    // Local credential operations must not race a live tracker instance.
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering;
    if RUNNING.swap(true, Ordering::AcqRel) {
        return Err(Error::AlreadyRunning);
    }
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::Release);
        }
    }
    let _running = Running;
    if options.forget_pairing {
        crate::pairing::forget()
            .map_err(|error| Error::PairingSettings(PairingError::Store(error)))?;
        log::info!("motion-tracker pairing forgotten");
        return Ok(());
    }
    // A signed profile inherits MCUboot's deadline. Trial boots must retire
    // their resources and confirm before releasing that deadline.
    let update = match boot::open() {
        Ok(mut boot) => {
            match boot.state().map_err(Error::Boot)? {
                boot::State::Stable => {
                    watchdog::release_inherited().map_err(Error::WatchdogDisarm)?;
                    let mut configure = || -> Result<_, Error> {
                        Ok((
                            firmware_update::Upload::new(
                                boot.update_capacity().map_err(Error::Boot)?,
                                Duration::from_secs(900),
                            )?,
                            boot.current_version().map_err(Error::Boot)?.bytes(),
                        ))
                    };
                    match configure() {
                        Ok(update) => Some(update),
                        Err(error) => {
                            log::error!("motion-tracker firmware update unavailable: {error}");
                            None
                        }
                    }
                }
                boot::State::Trial => {
                    let mut startup = watchdog::adopt().map_err(Error::WatchdogArm)?;
                    let mut quiescent = true;
                    track(
                        options,
                        None,
                        &mut quiescent,
                        &mut observe_pairing,
                        None,
                        true,
                    )?;
                    if !quiescent {
                        return Err(Error::ShutdownIncomplete);
                    }
                    let mut quiet = wifi::open_for_quiescence().map_err(Error::UpdateWifi)?;
                    quiet.quiesce().map_err(Error::UpdateWifi)?;
                    let confirmed = boot.confirm().map_err(Error::Boot);
                    let resumed = quiet.resume().map_err(Error::UpdateWifi);
                    confirmed?;
                    resumed?;
                    log::info!("motion-tracker firmware trial confirmed");
                    startup.disarm().map_err(Error::WatchdogDisarm)?;
                    match boot.reboot_confirmed().map_err(Error::Boot)? {}
                }
                boot::State::Pending => return Err(Error::Boot(boot::DeviceError::InvalidState)),
            }
        }
        Err(boot::DeviceError::Unsupported) => None,
        Err(error) => return Err(Error::Boot(error)),
    };
    crate::health::run(|timer, quiescent| {
        track(
            options,
            timer,
            quiescent,
            &mut observe_pairing,
            update,
            false,
        )
    })
}

struct StartedSensors<C> {
    sensors: Sensors,
    readings: ObservationReader<2>,
    capture: Capture,
    capture_view: CaptureView,
    secondary_present: bool,
    required: Result<(), Error>,
    clock: Option<clock::Clock<C>>,
    fusion: fusion::Fusion,
    position: Option<navigation::PositionReader>,
    recorder: Option<Recorder>,
    replay: Option<Replay>,
}

struct ArchiveConfig {
    directory: PathBuf,
    segment_bytes: u64,
    upload: Option<[u8; 32]>,
}

// Release setup temporaries before drawing or servicing the event loop.
#[inline(never)]
fn start_sensors(
    events: &Sender<Event>,
    reserve_export: bool,
    archive: Option<ArchiveConfig>,
    logs: &mut Option<crate::diagnostics::Logs>,
    quiescent: &mut bool,
) -> Result<StartedSensors<impl time::Control>, Error> {
    use imu::Device as _;
    let primary = device::imu();
    let secondary = device::imu::secondary();
    let primary_scale = primary
        .default_config()
        .and_then(|config| primary.resolve(config));
    let secondary_config = secondary.default_config();
    let secondary_present = !matches!(&secondary_config, Err(imu::DeviceError::Unsupported));
    let secondary_scale = secondary_config.and_then(|config| secondary.resolve(config));
    // Reserve the capture pool only when a full-rate destination is selected.
    let rates = [&primary_scale, &secondary_scale]
        .map(|applied| applied.as_ref().ok().map(|config| config.rate_millihz));
    let temperature_sources = [
        primary.supports_temperature(),
        secondary.supports_temperature(),
    ];
    let scales = [primary_scale, secondary_scale]
        .map(|applied| applied.ok().and_then(|config| config.counts_scale));
    let (capture, [primary_capture, secondary_capture, gnss_capture]) = Capture::new(
        communications::capture(scales, rates, temperature_sources, reserve_export),
    )
    .map_err(Error::Capture)?;
    let capture_view = capture.view();
    // Independent destinations have independent progress requirements. The
    // storage pool isolates card stalls from the live BLE capture pool.
    let (mut recorder, replay, [archive_primary, archive_secondary, archive_gnss]) = match archive {
        Some(archive) => match Capture::new(communications::capture(
            scales,
            rates,
            temperature_sources,
            true,
        )) {
            Ok((mut capture, publishers)) => {
                let mut source = CaptureLog::new(Instant::now());
                let mut system_logs = logs.take();
                let mut registered = false;
                match Recorder::start::<768>(
                    archive.directory,
                    archive.segment_bytes,
                    archive.upload,
                    || match execution::configure_current(execution::Priority::Background) {
                        Ok(()) | Err(execution::Error::Unsupported) => Ok(()),
                        Err(_) => Err(io::ErrorKind::Other.into()),
                    },
                    move |stream, now, rotated| {
                        if rotated {
                            source.reset_stream();
                        }
                        if !registered {
                            capture.register_owner();
                            registered = true;
                        }
                        let mut admitted = false;
                        if let Some(logs) = system_logs.as_mut() {
                            logs.service(|now, _, reader| {
                                admitted = stream.offer_syslog(now, |bytes| reader.read(bytes))?;
                                Ok(admitted)
                            })?;
                        }
                        if admitted {
                            Ok(true)
                        } else {
                            source.offer(stream, &mut capture, now)
                        }
                    },
                ) {
                    Ok((recorder, replay)) => (Some(recorder), replay, publishers.map(Some)),
                    Err(error) => {
                        log::warn!("motion-tracker persistent log worker: {error}");
                        (None, None, [None, None, None])
                    }
                }
            }
            Err(error) => {
                log::warn!("motion-tracker persistent capture: {error}");
                (None, None, [None, None, None])
            }
        },
        None => (None, None, [None, None, None]),
    };
    let (
        ObservationPublishers {
            imu: [primary_publisher, secondary_publisher],
            gnss,
        },
        [display_readings, readings],
    ) = publication::<2, 2>(IMU_FRESH, Some(FIX_FRESH));
    let gnss_publisher = gnss.expect("GNSS publication configured");
    let (fusion, fusion_inputs, position) =
        match fusion::Fusion::start(secondary_present, reserve_export) {
            Ok(fusion) => fusion,
            Err(error) => {
                if let Some(recorder) = recorder.as_mut() {
                    if recorder.stop().is_err() && !recorder.is_finished() {
                        *quiescent = false;
                    }
                }
                return Err(Error::Fusion(error));
            }
        };
    let mut sensors = Sensors::new(display_readings, fusion_inputs);
    *quiescent = false;
    let mut required = Ok(());
    let clock = clock::open();
    let mut clock_source = clock.is_some().then(clock::GnssSource::default);
    let mut gnss_event = sensor_event((gnss_capture, archive_gnss));
    for result in [
        sensors.start_imu(
            0,
            reserve_export && temperature_sources[0],
            primary,
            primary_publisher,
            events.clone(),
            sensor_event((primary_capture, archive_primary)),
        ),
        sensors.start_gnss(
            device::gnss::primary_gnss(),
            gnss_publisher,
            events.clone(),
            move |event| {
                let sample = clock_source
                    .as_mut()
                    .and_then(|source| source.record(&event));
                gnss_event(event).or_else(|| sample.map(Event::ClockSample))
            },
        ),
    ] {
        if let Err(fault) = result {
            capture_view.sensor_failed();
            report_fault(fault);
            required = Err(Error::SensorStart(fault));
        }
    }
    if required.is_ok() && secondary_present {
        if let Err(fault) = sensors.start_imu(
            1,
            reserve_export && temperature_sources[1],
            secondary,
            secondary_publisher,
            events.clone(),
            sensor_event((secondary_capture, archive_secondary)),
        ) {
            capture_view.sensor_failed();
            report_fault(fault);
        }
    } else {
        // No acquisition owns these endpoints. Their drop must not leave a
        // phantom source keeping an otherwise disconnected capture alive.
        drop(secondary_capture);
        drop(archive_secondary);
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
        position,
        recorder,
        replay,
    })
}

fn track(
    mut options: Options,
    mut timer: Option<&mut dyn watchdog::RuntimeWatchdog>,
    quiescent: &mut bool,
    observe_pairing: &mut impl FnMut(&[u8; 32]),
    firmware: Option<(firmware_update::Upload<boot::Staged>, [u8; 8])>,
    trial: bool,
) -> Result<(), Error> {
    if trial {
        options.reports.frames = None;
    }
    let (update, firmware_version) = firmware.map_or((None, None), |(upload, version)| {
        (Some(upload), Some(version))
    });
    // Keep the reader through communications restarts.
    let mut logs = Some(crate::diagnostics::open_logs()?);
    let interval = crate::preferences(options.reports.interval)?.duration();
    let interval = if trial {
        interval.min(Duration::from_millis(500))
    } else {
        interval
    };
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
    let archive_requested = options.log_dir.is_some();
    let archive_upload =
        archive_requested && options.collector.is_some_and(|collector| collector.logs);
    let archive = options.log_dir.take().and_then(|directory| {
        // A mount must already exist. Never create an unmounted storage path.
        let parent = directory
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        if !parent.is_dir() {
            log::warn!("motion-tracker persistent log directory unavailable");
            return None;
        }
        Some(ArchiveConfig {
            directory,
            segment_bytes: options.log_segment_bytes,
            upload: options
                .collector
                .filter(|collector| collector.logs)
                .map(|collector| collector.endpoint.pin),
        })
    });
    let gateway_logs =
        !archive_requested && options.collector.is_some_and(|collector| collector.logs);
    // Select and reserve the gateway frame before starting sensor acquisition.
    let gateway_storage =
        gateway_logs.then(|| Box::new(communications::GatewayLogs::new(Instant::now())));
    let mut allow_ble =
        !gateway_logs && connectivity::ble::AVAILABLE && (options.ble || screen.is_some());
    let remembered = if allow_ble {
        match crate::pairing::prepare() {
            Ok(value) => value,
            Err(error) => {
                log::warn!("{}", Error::PairingSettings(error));
                allow_ble = false;
                None
            }
        }
    } else {
        None
    };
    let resume_pairing = remembered.as_ref().is_some_and(|pairing| pairing.existing);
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
        position,
        mut recorder,
        replay,
    } = start_sensors(
        &events,
        allow_ble || gateway_logs,
        archive,
        &mut logs,
        quiescent,
    )?;
    if archive_upload && replay.is_none() {
        log::warn!("motion-tracker persistent collector unavailable");
        options.collector = None;
    }
    if options.ble && !allow_ble {
        log::warn!("motion-tracker BLE peripheral unavailable");
    }
    let mut view = if allow_ble {
        BleView::default()
    } else {
        BleView {
            link: BleStatus::Unavailable,
            key: None,
        }
    };
    let start_links = ((options.ble || resume_pairing || trial) && allow_ble)
        || !matches!(options.ip, IpConfig::System)
        || options.collector.is_some()
        || options.relays.map.is_some()
        || options.relays.time.is_some()
        || options.aiding.is_some();
    let mut telemetry = Some(Telemetry::new(
        readings,
        capture,
        position,
        interval,
        logs,
        gateway_storage,
        replay,
        sensors.take_gnss_aiding(),
        options.aiding,
    ));
    let mut link_config = communications::config(
        options.ble && allow_ble && !resume_pairing,
        allow_ble,
        options.ip,
        options.collector,
        options.relays,
    );
    link_config.resume_on_start = resume_pairing || (trial && allow_ble);
    link_config.update = update.clone();
    link_config.firmware_version = firmware_version;
    link_config.retire_radio = trial;
    link_config.remembered = remembered.map(|pairing| pairing.key);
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
            device::touch::primary_touch().open(move |event| {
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
    let mut healthy_since = None;
    let mut listening = false;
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
            if update.as_ref().is_some_and(firmware_update::Upload::ready) {
                break Ok(());
            }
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
                    let state = links.radio_state(communications::RadioState { view, listening });
                    listening = state.listening;
                    let update = state.view;
                    if update != view {
                        if let Some(key) = update.key.filter(|key| Some(*key) != view.key) {
                            observe_pairing(&key);
                        }
                        if let Some(active) = &mut screen {
                            if let Err(error) = active.update_link(update) {
                                log::warn!("motion-tracker display disabled: {error:?}");
                                screen = None;
                            }
                            redraw = true;
                        }
                    }
                    view = update;
                } else {
                    listening = false;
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
                    capture_view.sensor_failed();
                    report_fault(fault);
                });
                if trial {
                    use tracker::Reading::{Live, Stale};
                    let snapshot = Snapshot::from(sensors.snapshot(now));
                    let (imu_drops, gnss_drops) = sensors.dropped();
                    let healthy = matches!(snapshot.imu[0], Live(_))
                        && (!secondary_present || matches!(snapshot.imu[1], Live(_)))
                        // No-fix reports prove receiver progress. The GNSS HAL
                        // independently terminates a silent UART session.
                        && (matches!(snapshot.gnss, Live(_))
                            || (matches!(snapshot.gnss, Stale) && matches!(sensors.satellites(now), Live(_))))
                        && imu_drops.into_iter().flatten().all(|count| count == 0)
                        && gnss_drops == Some(0)
                        && listening;
                    if healthy {
                        if now.duration_since(*healthy_since.get_or_insert(now))
                            >= Duration::from_secs(5)
                        {
                            break Ok(());
                        }
                    } else {
                        healthy_since = None;
                    }
                }
                if touch.as_ref().is_some_and(touch::Session::is_finished) {
                    let mut finished = touch.take().unwrap();
                    let result = finished.join();
                    log::warn!("motion-tracker touch stopped: {result:?}");
                }
            }
            if report_due {
                fusion.report(now).map_err(Error::Fusion)?;
                if recorder.as_ref().is_some_and(Recorder::is_finished) {
                    if let Some(mut stopped) = recorder.take() {
                        if let Err(error) = stopped.stop() {
                            log::error!("motion-tracker persistent log stopped: {error}");
                        }
                    }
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
            if let Some(active) = screen
                .as_mut()
                .filter(|screen| screen.redraw_due(now, redraw))
            {
                let snapshot = Snapshot::from(sensors.snapshot(now));
                if let Err(error) = active.draw(
                    view.link,
                    &snapshot,
                    now,
                    fusion.solution().map_err(Error::Fusion)?,
                    || sensors.satellites(now),
                    |wanted| communications.as_ref().and_then(|links| links.map(wanted)),
                ) {
                    if error != display::Error::Io {
                        log::warn!("motion-tracker display disabled: {error:?}");
                        screen = None;
                    }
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
            match inbox.wait(Some(wake.saturating_duration_since(Instant::now()))) {
                Ok(Event::LinksUpdated) => {
                    links_changed = true;
                    redraw = true;
                }
                Ok(Event::SensorChanged) => redraw = true,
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
                        Some(Action::Pair) if allow_ble => {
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
                        Some(Action::Pair) => {}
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
        // Signal the capture consumer before its acquisition publishers close.
        links.request_stop();
    }
    if let Some(recorder) = &recorder {
        recorder.request_stop();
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
    let stop_fusion = fusion.stop();
    let join_touch = touch.as_mut().map(touch::Session::join);
    let stop_links = communications.as_mut().map(|links| {
        let result = links.stop();
        drop(links.take_telemetry());
        result
    });
    if let Some(recorder) = recorder.as_mut() {
        match recorder.stop() {
            Ok(rotated) => log::info!("motion-tracker persistent log rotated records={rotated}"),
            Err(error) => log::error!("motion-tracker persistent log stop: {error}"),
        }
    }
    let storage_finished = recorder.as_ref().is_none_or(Recorder::is_finished);
    let touch_finished = touch.as_ref().is_none_or(touch::Session::is_finished);
    if touch_finished && join_touch.as_ref().is_some_and(Result::is_err) {
        // A failed wake may race completion; join that finished handle as well.
        let _ = touch.as_mut().map(touch::Session::join);
    }
    // Communications::stop always joins. During maintenance, its result also
    // proves native radio retirement. Retain the watchdog on uncertain cleanup.
    let maintenance = trial || update.as_ref().is_some_and(firmware_update::Upload::ready);
    *quiescent = sensors.is_quiescent()
        && touch_finished
        && storage_finished
        && (!maintenance || stop_links.as_ref().is_none_or(Result::is_ok));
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
            stop_fusion.map(|_| ()).map_err(Error::Fusion),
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
                if maintenance {
                    *quiescent = false;
                }
                return Err(error);
            }
        }
    }
    if let Some(fault) = sensor_fault {
        if result.is_ok() {
            if maintenance {
                *quiescent = false;
            }
            return Err(Error::SensorStop(fault));
        }
    }
    if maintenance && result.is_err() {
        *quiescent = false;
    }
    result?;
    if update.as_ref().is_some_and(firmware_update::Upload::ready) {
        if !*quiescent {
            return Err(Error::ShutdownIncomplete);
        }
        // The receiver retains the staged boot owner. Join and drop all
        // admission handles before writing trial metadata.
        drop(link_config);
        drop(communications);
        let mut boot = update
            .unwrap()
            .into_staged()
            .map_err(|_| Error::Boot(boot::DeviceError::Busy))?;
        let mut quiet = wifi::open_for_quiescence().map_err(Error::UpdateWifi)?;
        quiet.quiesce().map_err(Error::UpdateWifi)?;
        let staged = boot.request_trial().map_err(Error::Boot);
        let resumed = quiet.resume().map_err(Error::UpdateWifi);
        staged?;
        resumed?;
        log::info!("motion-tracker firmware trial pending");
        match boot.reboot().map_err(Error::Boot)? {}
    }
    Ok(())
}

fn report_battery() -> Result<(), Error> {
    let status = device::battery::primary_battery()
        .status()
        .map_err(Error::Battery)?;
    let input = if status.external_power {
        "external power present"
    } else {
        "external power absent"
    };
    let mut output = io::stdout().lock();
    match status.battery {
        battery::BatteryPresence::Present(battery) => match battery.percent {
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
        battery::BatteryPresence::Absent => writeln!(output, "No battery detected ({input})"),
        battery::BatteryPresence::Unknown => {
            writeln!(output, "Battery presence unavailable ({input})")
        }
    }
    .map_err(Error::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_passphrase_file_is_bounded_and_restart_shares_storage() {
        let mut maximum = [b'x'; 65];
        maximum[63..].copy_from_slice(b"\r\n");
        let password = read_password(&maximum[..]).unwrap();
        assert_eq!(password.len(), 63);
        let ip = IpConfig::Wifi {
            ssid: "fixture".into(),
            password: Some(Arc::clone(&password)),
            cellular_apn: None,
        };
        let IpConfig::Wifi {
            password: Some(cloned),
            ..
        } = ip.clone()
        else {
            panic!("missing password");
        };
        assert!(Arc::ptr_eq(&password, &cloned));
        for invalid in [
            &b""[..],
            &b"short"[..],
            &[b'x'; 66][..],
            &b"bad\0password"[..],
        ] {
            assert!(read_password(invalid).is_err());
        }
    }

    #[test]
    fn wifi_mode_and_permission_to_use_both_bearers_are_explicit() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert!(parse(&["--wifi-open"]).is_err());
        assert!(parse(&["--wifi-ssid", "fixture"]).is_err());
        assert!(parse(&[
            "--wifi-ssid",
            "fixture",
            "--wifi-open",
            "--wifi-password-file",
            "missing"
        ])
        .is_err());
        if connectivity::configured(connectivity::Route::Wifi)
            && connectivity::configured(connectivity::Route::Cellular)
        {
            let options = parse(&[
                "--wifi-ssid",
                "fixture",
                "--wifi-open",
                "--cellular-apn",
                "fixture",
            ])
            .unwrap();
            assert!(matches!(
                options.ip,
                IpConfig::Wifi {
                    password: None,
                    cellular_apn: Some(_),
                    ..
                }
            ));
        }
    }

    #[test]
    fn tracking_and_battery_commands_need_no_fusion_option() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert!(!parse(&[]).unwrap().battery);
        assert!(parse(&["--battery"]).unwrap().battery);
        for args in [
            vec!["--fusion"],
            vec!["--fusion", "primary"],
            vec!["--fusion", "dual"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(!USAGE.iter().any(|usage| usage.contains("--fusion")));
    }

    #[test]
    fn map_relay_requires_an_address_and_pin_without_requiring_a_modem() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        let pin = "ab".repeat(32);
        assert!(parse(&["--map-relay", "192.0.2.3:8444"]).is_err());
        assert!(parse(&["--map-pin", &pin]).is_err());
        let args = ["--map-relay", "192.0.2.3:8444", "--map-pin", &pin];
        assert!(parse(&[&args[..], &["--cellular-apn", "example"]].concat()).is_err());
        let options = parse(&args).unwrap();
        assert!(matches!(options.ip, IpConfig::System));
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
        assert!(matches!(options.ip, IpConfig::Cellular { .. }));
        assert!(options.collector.is_none());
        assert!(parse(&args).is_ok());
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
        assert!(matches!(offline.ip, IpConfig::System));
        assert!(!offline.ble);
        let config = offline.aiding.unwrap();
        assert_eq!(config.product, gnss::aiding::Product::Predicted);
        assert_eq!(config.max_bytes, 40 * 1024);
        assert!(parse(&[&["--battery"][..], &cached].concat()).is_err());
    }

    #[test]
    fn collector_requires_an_address_and_pin() {
        let pin = "aB".repeat(32);
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert!(parse(&["--collector", "192.0.2.3:1234", "--collector-pin", &pin]).is_ok());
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
        assert!(parse(&["--collector-log-format", "protobuf"]).is_err());
        assert!(parse(&[&args[..], &["--collector-log-format", "bad"]].concat()).is_err());
        let binary = parse(&[&args[..], &["--collector-log-format", "protobuf"]].concat()).unwrap();
        assert!(
            parse(
                &[
                    &args[..],
                    &["--collector-logs", "--collector-log-format", "protobuf"]
                ]
                .concat()
            )
            .is_err()
        );
        assert!(
            parse(
                &[
                    &args[..],
                    &["--collector-logs", "--ble", "--log-dir", "/mnt/NXRSLOG"]
                ]
                .concat()
            )
            .unwrap()
            .collector
            .unwrap()
            .logs
        );
        assert_eq!(
            binary.collector.unwrap().log_format,
            logging::wire::Encoding::Protobuf
        );
        assert_eq!(
            parse(&args).unwrap().collector.unwrap().log_format,
            logging::wire::Encoding::Json
        );
        assert_eq!(
            timed("5").unwrap().collector.unwrap().interval,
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
        let collector = launch("192.0.2.3:1234", &pin).unwrap().collector.unwrap();
        assert_eq!(collector.endpoint.pin, [0xab; 32]);
        assert_eq!(collector.interval, Duration::from_secs(60));
        assert!(parse(&["--cellular-apn", "example"])
            .unwrap()
            .collector
            .is_none());
    }
}
