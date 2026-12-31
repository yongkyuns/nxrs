//! Motion Tracker's collector policy and the cellular link status it consumes.
use super::Endpoint;
use connectivity::AdmittedRoute;
use logging::log;
use logging::wire::Encoding as LogEncoding;
use navigation::telemetry::export::CaptureLog;
use navigation::telemetry::{Capture, Snapshot, collector::Reports, wire::Frame};
use std::io;
use std::time::{Duration, Instant};
use telemetry::collector::{Upload, UploadError};
use telemetry::logs::Stream;
use tls::TcpDial;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// A native TCP timer can retire a socket without delivering an IP packet.
// Check such faults on this cadence while TLS has no pending application work.
const IDLE_FAULT_CHECK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub struct Collector {
    pub endpoint: Endpoint,
    pub interval: Duration,
    pub logs: bool,
    pub log_format: LogEncoding,
}

struct Retry {
    next: Instant,
    delay: Duration,
}

impl Retry {
    fn new(now: Instant) -> Self {
        Self {
            next: now,
            delay: Duration::from_secs(1),
        }
    }

    fn later(&mut self, now: Instant) {
        self.next = now + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(30));
    }
}

// The new gateway log route owns the same capture pool exclusively. Reserve
// its larger frame only for a configured log destination, before acquisition
// delivery starts. The legacy summary route keeps its original frame size.
pub(crate) struct GatewayLogs {
    stream: Stream<768>,
    source: CaptureLog,
}

impl GatewayLogs {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            stream: Stream::default(),
            source: CaptureLog::new(now),
        }
    }

    pub(super) fn retire(&mut self) {
        self.stream.reset_stream();
        self.source = CaptureLog::new(Instant::now());
    }

    fn reset_stream(&mut self) {
        // Retain a pending complete frame through a bounded route outage.
        // Upload rewinds it when the replacement TLS connection authenticates.
        self.source.reset_stream();
    }
}

enum Delivery<'a> {
    Summary(Reports),
    Logs(&'a mut GatewayLogs),
    Persistent(&'a mut telemetry::logs::persistent::Replay),
}

impl Delivery<'_> {
    fn reset_stream(&mut self) {
        match self {
            Self::Summary(reports) => reports.reset_stream(),
            Self::Logs(logs) => logs.reset_stream(),
            Self::Persistent(replay) => replay.restart(),
        }
    }

    fn next_record(&self) -> Instant {
        match self {
            Self::Summary(reports) => reports.next_report(),
            Self::Logs(logs) => logs.source.next_attempt(),
            Self::Persistent(_) => Instant::now(),
        }
    }
}

pub(super) struct Output<'a> {
    endpoint: Endpoint,
    delivery: Delivery<'a>,
    log_format: LogEncoding,
    route: Option<AdmittedRoute>,
    dial: Option<TcpDial>,
    upload: Option<Upload<'a>>,
    ingress_route: bool,
    idle_until: Option<Instant>,
    tcp_retry: Retry,
    tls_retry: Retry,
    product: &'static str,
}

impl<'a> Output<'a> {
    pub fn new(
        config: Collector,
        now: Instant,
        product: &'static str,
        gateway_logs: Option<&'a mut GatewayLogs>,
        replay: Option<&'a mut telemetry::logs::persistent::Replay>,
    ) -> Self {
        Self {
            endpoint: config.endpoint,
            delivery: if config.logs {
                match replay {
                    Some(replay) => Delivery::Persistent(replay),
                    None => Delivery::Logs(gateway_logs.expect("configured gateway log storage")),
                }
            } else {
                Delivery::Summary(
                    Reports::new(config.interval, now)
                        .expect("report interval validated before spawn"),
                )
            },
            log_format: config.log_format,
            route: None,
            dial: None,
            upload: None,
            ingress_route: false,
            idle_until: None,
            tcp_retry: Retry::new(now),
            tls_retry: Retry::new(now),
            product,
        }
    }

    pub fn service(
        &mut self,
        route: Option<AdmittedRoute>,
        ingress: bool,
        archive_admitted: bool,
        now: Instant,
        identity: impl FnOnce() -> Result<&'a tls::Identity, tls::Error>,
        snapshot: impl FnOnce() -> Snapshot,
    ) {
        if route != self.route {
            self.route = route;
            self.dial = None;
            self.upload = None;
            self.idle_until = None;
            self.delivery.reset_stream();
            self.tcp_retry = Retry::new(now);
            self.tls_retry = Retry::new(now);
        }
        let Some(route) = route else {
            return;
        };
        if self.archive_deferred(archive_admitted) {
            return;
        }
        if let Some(upload) = self.upload.as_mut() {
            if !ingress && self.idle_until.is_some_and(|until| now < until) {
                return;
            }
            self.idle_until = None;
            let result = match &mut self.delivery {
                Delivery::Summary(reports) => upload.service_with_ingress(reports, now, snapshot),
                Delivery::Logs(logs) => upload.service_logs(&mut logs.stream, now),
                Delivery::Persistent(replay) => upload.service_replay(replay, now),
            };
            match result {
                Ok((sent, input_deadline)) => {
                    if sent {
                        self.tls_retry = Retry::new(now);
                    }
                    if let Some(until) = input_deadline.filter(|_| self.ingress_route) {
                        self.idle_until = Some(
                            until
                                .min(self.delivery.next_record())
                                .min(now + IDLE_FAULT_CHECK),
                        );
                    }
                }
                Err(error) => self.tls_failed(now, error),
            }
            return;
        }
        if now < self.tcp_retry.next.max(self.tls_retry.next) {
            return;
        }
        let result = self.connect(now, route);
        match result {
            Ok(Some(socket)) => {
                self.dial = None;
                self.tcp_retry = Retry::new(now);
                self.ingress_route = socket.local_addr().is_ok_and(|local| {
                    route
                        .address()
                        .is_some_and(|address| local.ip() == std::net::IpAddr::V4(address))
                });
                match identity().map_err(UploadError::Tls).and_then(|identity| {
                    Upload::open(identity, socket, self.endpoint.pin, self.product)
                }) {
                    Ok(upload) => self.upload = Some(upload),
                    Err(error) => self.tls_failed(now, error),
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.dial = None;
                log::warn!("{} collector TCP: {}", self.product, error.kind());
                self.tcp_retry.later(Instant::now());
            }
        }
    }

    pub fn authenticated(&self) -> bool {
        self.upload.as_ref().is_some_and(Upload::is_ready)
    }

    pub fn offer_syslog(
        &mut self,
        now: Instant,
        sequence: u64,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        let Some(upload) = self.upload.as_mut() else {
            return Ok(false);
        };
        if !upload.is_ready() {
            return Ok(false);
        }
        let admitted = match &mut self.delivery {
            Delivery::Summary(reports) => {
                upload.offer_frame(reports, now, || match self.log_format {
                    LogEncoding::Json => logging::wire::syslog_frame(sequence, read)
                        .map(|frame| frame.map(Frame::Text)),
                    LogEncoding::Protobuf => logging::wire::protobuf_frame(sequence, read)
                        .map(|frame| frame.map(Frame::Binary)),
                })
            }
            Delivery::Logs(logs) => logs.stream.offer_syslog(now, read),
            Delivery::Persistent(_) => Ok(false),
        }?;
        if admitted {
            self.idle_until = None;
        }
        Ok(admitted)
    }

    /// Called after the shared system-log offer. Only a configured gateway
    /// log stream admits ordered capture records; both sources use one frame.
    pub fn offer_capture(&mut self, capture: &mut Capture, now: Instant) -> io::Result<bool> {
        if !self.authenticated() {
            return Ok(false);
        }
        let Delivery::Logs(logs) = &mut self.delivery else {
            return Ok(false);
        };
        let admitted = logs.source.offer(&mut logs.stream, capture, now)?;
        if admitted {
            self.idle_until = None;
        }
        Ok(admitted)
    }

    fn connect(
        &mut self,
        now: Instant,
        route: AdmittedRoute,
    ) -> io::Result<Option<std::net::TcpStream>> {
        if let Some(dial) = self.dial.as_mut() {
            return dial.poll(now);
        }
        self.dial = Some(TcpDial::start_on(
            self.endpoint.address,
            route.interface_index(),
            now + CONNECT_TIMEOUT,
        )?);
        Ok(None)
    }

    fn tls_failed(&mut self, now: Instant, error: UploadError) {
        log::warn!("{} collector retry: {error}", self.product);
        self.upload = None;
        self.idle_until = None;
        self.delivery.reset_stream();
        self.tls_retry.later(now);
    }

    // Finish the retained batch on an existing connection, then leave durable
    // background replay to the next live-radio service turn.
    fn archive_deferred(&self, archive_admitted: bool) -> bool {
        !archive_admitted
            && matches!(&self.delivery, Delivery::Persistent(replay)
                if self.upload.is_none() || !replay.in_flight())
    }

    pub fn next_service(
        &self,
        route: Option<AdmittedRoute>,
        archive_admitted: bool,
        poll: Instant,
    ) -> Option<Instant> {
        route?;
        if self.archive_deferred(archive_admitted) {
            return None;
        }
        Some(if self.dial.is_some() || self.upload.is_some() {
            match &self.delivery {
                Delivery::Summary(_) => self.idle_until.unwrap_or(poll),
                Delivery::Logs(logs) if self.authenticated() => self
                    .idle_until
                    .unwrap_or(poll)
                    .min(logs.source.next_attempt()),
                Delivery::Logs(_) | Delivery::Persistent(_) => self.idle_until.unwrap_or(poll),
            }
        } else {
            self.tcp_retry.next.max(self.tls_retry.next)
        })
    }
}
