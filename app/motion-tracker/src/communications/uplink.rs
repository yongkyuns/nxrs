//! Motion Tracker's collector policy and the cellular link status it consumes.
use super::Endpoint;
use connectivity::AdmittedRoute;
use logging::wire::Encoding as LogEncoding;
use navigation::telemetry::{Snapshot, collector::Reports, wire::Frame};
use std::io;
use std::time::{Duration, Instant};
use telemetry::collector::{Upload, UploadError};
use tls::TcpDial;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// A native TCP timer can retire a socket without delivering an IP packet.
// Check such faults on this cadence while TLS has no pending application work.
const IDLE_FAULT_CHECK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub struct Collector {
    pub endpoint: Endpoint,
    pub interval: Duration,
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

pub(super) struct Output<'a> {
    endpoint: Endpoint,
    reports: Reports,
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
    pub fn new(config: Collector, now: Instant, product: &'static str) -> Self {
        Self {
            endpoint: config.endpoint,
            log_format: config.log_format,
            reports: Reports::new(config.interval, now)
                .expect("report interval validated before spawn"),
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
        now: Instant,
        identity: impl FnOnce() -> Result<&'a tls::Identity, tls::Error>,
        snapshot: impl FnOnce() -> Snapshot,
    ) {
        if route != self.route {
            self.route = route;
            self.dial = None;
            self.upload = None;
            self.idle_until = None;
            self.reports.reset_stream();
            self.tcp_retry = Retry::new(now);
            self.tls_retry = Retry::new(now);
        }
        let Some(route) = route else {
            return;
        };
        if let Some(upload) = self.upload.as_mut() {
            if !ingress && self.idle_until.is_some_and(|until| now < until) {
                return;
            }
            self.idle_until = None;
            match upload.service_with_ingress(&mut self.reports, now, snapshot) {
                Ok((sent, input_deadline)) => {
                    if sent {
                        self.tls_retry = Retry::new(now);
                    }
                    if let Some(until) = input_deadline.filter(|_| self.ingress_route) {
                        self.idle_until = Some(
                            until
                                .min(self.reports.next_report())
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
        let admitted = upload.offer_frame(&mut self.reports, now, || match self.log_format {
            LogEncoding::Json => {
                logging::wire::syslog_frame(sequence, read).map(|frame| frame.map(Frame::Text))
            }
            LogEncoding::Protobuf => {
                logging::wire::protobuf_frame(sequence, read).map(|frame| frame.map(Frame::Binary))
            }
        })?;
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
        self.reports.reset_stream();
        self.tls_retry.later(now);
    }

    pub fn next_service(&self, route: Option<AdmittedRoute>, poll: Instant) -> Option<Instant> {
        route?;
        Some(if self.dial.is_some() || self.upload.is_some() {
            self.idle_until.unwrap_or(poll)
        } else {
            self.tcp_retry.next.max(self.tls_retry.next)
        })
    }
}
