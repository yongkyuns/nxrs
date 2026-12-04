//! Motion Tracker's collector policy and the cellular link status it consumes.
use super::Endpoint;
use cellular::{LinkState, Status};
use std::io;
use std::thread;
use std::time::{Duration, Instant};
use telemetry::{collector, Snapshot};
use tls::TcpDial;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// A native TCP timer can retire a socket without delivering an IP packet.
// Check such faults on this cadence while TLS has no pending application work.
const IDLE_FAULT_CHECK: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct Config {
    pub apn: String,
    pub collector: Option<Collector>,
}

#[derive(Clone, Copy)]
pub struct Collector {
    pub endpoint: Endpoint,
    pub interval: Duration,
}

pub struct Modem {
    link: Box<dyn cellular::Session>,
}

impl Modem {
    pub fn start(config: Config) -> io::Result<Self> {
        if config.collector.is_some() && !tls::Identity::SUPPORTS_PINNED_CLIENT {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "collector TLS is unavailable",
            ));
        }
        let worker = thread::current();
        let link: Box<dyn cellular::Session> = if config.collector.is_some() {
            Box::new(
                cellular::connect_managed_with_ingress(&config.apn, move || worker.unpark())
                    .map_err(io::Error::other)?,
            )
        } else {
            Box::new(
                cellular::connect_managed(&config.apn, move |_| worker.unpark())
                    .map_err(io::Error::other)?,
            )
        };
        Ok(Self { link })
    }

    pub(super) fn state(&self) -> LinkState {
        self.link.state()
    }

    pub(super) fn take_ingress(&self) -> bool {
        self.link.take_ingress()
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.link.stop().map_err(io::Error::other)
    }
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
    reports: collector::Reports,
    generation: u32,
    dial: Option<TcpDial>,
    upload: Option<collector::Upload<'a>>,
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
            reports: collector::Reports::new(config.interval, now)
                .expect("report interval validated before spawn"),
            generation: 0,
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
        link: LinkState,
        ingress: bool,
        now: Instant,
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
        snapshot: impl FnOnce() -> Snapshot,
    ) {
        if link.generation != self.generation {
            self.generation = link.generation;
            self.dial = None;
            self.upload = None;
            self.idle_until = None;
            self.reports.reset_stream();
            self.tcp_retry = Retry::new(now);
            self.tls_retry = Retry::new(now);
        }
        let Status::Online { address } = link.status else {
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
        let result = self.connect(now);
        match result {
            Ok(Some(socket)) => {
                self.dial = None;
                self.tcp_retry = Retry::new(now);
                self.ingress_route = socket
                    .local_addr()
                    .is_ok_and(|local| local.ip() == std::net::IpAddr::V4(address));
                match identity()
                    .map_err(collector::UploadError::Io)
                    .and_then(|identity| {
                        collector::Upload::open(identity, socket, self.endpoint.pin, self.product)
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
        self.upload
            .as_ref()
            .is_some_and(collector::Upload::is_ready)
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
        let admitted = upload.offer_syslog(&mut self.reports, now, sequence, read)?;
        if admitted {
            self.idle_until = None;
        }
        Ok(admitted)
    }

    fn connect(&mut self, now: Instant) -> io::Result<Option<std::net::TcpStream>> {
        if let Some(dial) = self.dial.as_mut() {
            return dial.poll(now);
        }
        self.dial = Some(TcpDial::start(
            self.endpoint.address,
            now + CONNECT_TIMEOUT,
        )?);
        Ok(None)
    }

    fn tls_failed(&mut self, now: Instant, error: collector::UploadError) {
        log::warn!("{} collector retry: {error}", self.product);
        self.upload = None;
        self.idle_until = None;
        self.reports.reset_stream();
        self.tls_retry.later(now);
    }

    pub fn next_service(&self, link: LinkState, poll: Instant) -> Option<Instant> {
        if !matches!(link.status, Status::Online { .. }) {
            return None;
        }
        Some(if self.dial.is_some() || self.upload.is_some() {
            self.idle_until.unwrap_or(poll)
        } else {
            self.tcp_retry.next.max(self.tls_retry.next)
        })
    }
}
