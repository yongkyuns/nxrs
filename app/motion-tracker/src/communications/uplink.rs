//! Motion Tracker's collector policy and the cellular link status it consumes.
use super::Endpoint;
use cellular::Status;
use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use telemetry::{collector, Snapshot};
use tls::TcpDial;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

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

#[derive(Clone, Copy)]
pub(super) struct Link {
    pub status: Status,
    pub generation: u32,
}

impl Link {
    fn changed(&mut self, status: Status) {
        if matches!(self.status, Status::Online { .. }) && self.status != status {
            self.generation = self.generation.wrapping_add(1);
        }
        self.status = status;
    }
}

pub struct Modem {
    state: Arc<Mutex<Link>>,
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
        let state = Arc::new(Mutex::new(Link {
            status: Status::Connecting,
            generation: 0,
        }));
        let observer = state.clone();
        let worker = thread::current();
        let link = cellular::connect_managed(&config.apn, move |status| {
            observer.lock().unwrap().changed(status);
            worker.unpark();
        })
        .map_err(io::Error::other)?;
        Ok(Self {
            state,
            link: Box::new(link),
        })
    }

    pub(super) fn state(&self) -> Link {
        *self.state.lock().unwrap()
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.link.stop().map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_generation_retains_loss_even_when_online_recovers_before_observation() {
        let mut link = Link {
            status: Status::Connecting,
            generation: 0,
        };
        let online = Status::Online {
            address: std::net::Ipv4Addr::new(192, 0, 2, 2),
        };
        link.changed(online);
        let before = link;
        link.changed(Status::Retrying(cellular::Error::LinkLost));
        link.changed(online);
        assert_eq!(before.status, link.status);
        assert_eq!(link.generation, before.generation + 1);
        link.changed(online);
        assert_eq!(link.generation, before.generation + 1);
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
            tcp_retry: Retry::new(now),
            tls_retry: Retry::new(now),
            product,
        }
    }

    pub fn service(
        &mut self,
        link: Link,
        now: Instant,
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
        snapshot: impl FnOnce() -> Snapshot,
    ) {
        if link.generation != self.generation {
            self.generation = link.generation;
            self.dial = None;
            self.upload = None;
            self.reports.reset_stream();
            self.tcp_retry = Retry::new(now);
            self.tls_retry = Retry::new(now);
        }
        if !matches!(link.status, Status::Online { .. }) {
            return;
        }
        if let Some(upload) = self.upload.as_mut() {
            match upload.service(&mut self.reports, now, snapshot) {
                Ok(true) => self.tls_retry = Retry::new(now),
                Ok(false) => {}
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
                match identity().map_err(collector::UploadError::Io).and_then(|identity| {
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

    pub fn offer_syslog(
        &mut self,
        now: Instant,
        sequence: u64,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        match self.upload.as_mut() {
            Some(upload) => upload.offer_syslog(&mut self.reports, now, sequence, read),
            None => Ok(false),
        }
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
        self.reports.reset_stream();
        self.tls_retry.later(now);
    }

    pub fn next_service(&self, link: Link, poll: Instant) -> Option<Instant> {
        if !matches!(link.status, Status::Online { .. }) {
            return None;
        }
        Some(if self.dial.is_some() || self.upload.is_some() {
            poll
        } else {
            self.tcp_retry.next.max(self.tls_retry.next)
        })
    }
}
