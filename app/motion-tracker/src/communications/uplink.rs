//! Motion Tracker cellular link, reconnect policy and collector TCP dial worker.
use super::{Endpoint, Names};
use cellular::Status;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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

struct Signals {
    link_worker: thread::Thread,
    dial_worker: OnceLock<thread::Thread>,
    stopping: AtomicBool,
    exchange: Mutex<Exchange>,
}

struct Exchange {
    status: Status,
    generation: u32,
    requested: bool,
    socket: Option<TcpStream>,
}

impl Signals {
    fn receive(&self) -> (Status, u32, Option<TcpStream>) {
        let mut exchange = self.exchange.lock().unwrap();
        (exchange.status, exchange.generation, exchange.socket.take())
    }

    fn link_changed(&self, status: Status) {
        let retired = {
            let mut exchange = self.exchange.lock().unwrap();
            let lost =
                matches!(exchange.status, Status::Online { .. }) && exchange.status != status;
            exchange.status = status;
            if lost {
                exchange.generation = exchange.generation.wrapping_add(1);
                exchange.requested = true;
                exchange.socket.take()
            } else {
                None
            }
        };
        self.link_worker.unpark();
        if let Some(worker) = self.dial_worker.get() {
            worker.unpark();
        }
        // Socket retirement happens outside the shared slot's lock.
        drop(retired);
    }
}

pub struct Modem {
    signals: Arc<Signals>,
    task: Option<JoinHandle<()>>,
    link: Box<dyn cellular::Session>,
}

impl Modem {
    pub fn start(config: Config, names: Names) -> io::Result<Self> {
        if config.collector.is_some() && !tls::Identity::SUPPORTS_PINNED_CLIENT {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "collector TLS is unavailable",
            ));
        }
        let signals = Arc::new(Signals {
            link_worker: thread::current(),
            dial_worker: OnceLock::new(),
            stopping: AtomicBool::new(false),
            exchange: Mutex::new(Exchange {
                status: Status::Connecting,
                generation: 0,
                requested: config.collector.is_some(),
                socket: None,
            }),
        });
        let observer = signals.clone();
        let link =
            cellular::connect_managed(&config.apn, move |status| observer.link_changed(status))
                .map_err(io::Error::other)?;
        let task = if tls::Identity::SUPPORTS_PINNED_CLIENT {
            config
                .collector
                .map(|collector| {
                    let control = signals.clone();
                    thread::Builder::new()
                        .name(names.collector_worker.into())
                        .stack_size(4 * 1024)
                        .spawn(move || dial(collector.endpoint, &control, names.product))
                })
                .transpose()?
        } else {
            None
        };
        Ok(Self {
            signals,
            task,
            link: Box::new(link),
        })
    }

    pub fn receive(&self) -> (Status, u32, Option<TcpStream>) {
        self.signals.receive()
    }

    pub fn request_socket(&self, generation: u32) {
        {
            let mut exchange = self.signals.exchange.lock().unwrap();
            if exchange.generation != generation || exchange.socket.is_some() {
                return;
            }
            exchange.requested = true;
        }
        if let Some(task) = &self.task {
            task.thread().unpark();
        }
    }

    pub fn stop(&mut self) -> io::Result<()> {
        self.signals.stopping.store(true, Ordering::Release);
        if let Some(task) = &self.task {
            task.thread().unpark();
        }
        // Modem teardown and the bounded TCP connect can now finish together.
        let link_result = self.link.stop().map_err(io::Error::other);
        let dial_result = self.task.take().map_or(Ok(()), |task| {
            task.join()
                .map_err(|_| io::Error::other("telemetry collector dial task panicked"))
        });
        dial_result.and(link_result)
    }
}

impl Drop for Modem {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub struct Retry {
    pub next: Instant,
    delay: Duration,
}

impl Retry {
    pub fn new() -> Self {
        Self {
            next: Instant::now(),
            delay: Duration::from_secs(1),
        }
    }

    pub fn later(&mut self) {
        self.next = Instant::now() + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(30));
    }
}

fn dial(collector: Endpoint, signals: &Signals, product: &str) {
    let _ = signals.dial_worker.set(thread::current());
    let mut generation = 0;
    let mut retry = Retry::new();
    while !signals.stopping.load(Ordering::Acquire) {
        let (current, requested) = {
            let exchange = signals.exchange.lock().unwrap();
            (
                exchange.generation,
                exchange.requested && matches!(exchange.status, Status::Online { .. }),
            )
        };
        if generation != current {
            generation = current;
            retry = Retry::new();
        }
        if !requested {
            thread::park();
            continue;
        }
        let now = Instant::now();
        if now < retry.next {
            thread::park_timeout(retry.next - now);
            continue;
        }
        match TcpStream::connect_timeout(&SocketAddr::V4(collector.address), CONNECT_TIMEOUT) {
            Ok(socket) => {
                let mut exchange = signals.exchange.lock().unwrap();
                if exchange.generation == generation
                    && matches!(exchange.status, Status::Online { .. })
                {
                    exchange.requested = false;
                    exchange.socket = Some(socket);
                    signals.link_worker.unpark();
                }
                retry = Retry::new();
            }
            Err(error) => {
                log::warn!("{product} collector TCP: {}", error.kind());
                retry.later();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_generation_retains_loss_even_when_online_recovers_before_observation() {
        let signals = Signals {
            link_worker: thread::current(),
            dial_worker: OnceLock::new(),
            stopping: AtomicBool::new(false),
            exchange: Mutex::new(Exchange {
                status: Status::Connecting,
                generation: 0,
                requested: false,
                socket: None,
            }),
        };
        let online = Status::Online {
            address: std::net::Ipv4Addr::new(192, 0, 2, 2),
        };
        signals.link_changed(online);
        let before = signals.receive();
        signals.link_changed(Status::Retrying(cellular::Error::LinkLost));
        signals.link_changed(online);
        let after = signals.receive();
        assert_eq!(before.0, after.0);
        assert_eq!(after.1, before.1 + 1);
        signals.link_changed(online);
        let repeated = signals.receive();
        assert_eq!((repeated.0, repeated.1), (after.0, after.1));
    }
}
