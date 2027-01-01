//! Establish and maintain an exclusive cellular IPv4 connection.
//!
//! Use [`connect`] for one connection attempt or [`connect_managed`] for
//! recovery after link loss. Once the retained [`Status`] is online, use
//! ordinary Rust sockets. The [`LinkState::generation`] changes when the
//! route is lost or replaced; compare it before reusing a connection.
//!
//! Connections progress in a worker. Notification callbacks run in task
//! context and must return promptly. Use [`Session::stop`] to request
//! cancellation and wait for modem retirement. A timeout retains ownership.
#![deny(unsafe_code)]

use std::{fmt, net::Ipv4Addr};

mod platform;

#[cfg(any(platform = "nuttx", all(test, unix)))]
mod session;
pub use platform::{
    connect, connect_managed, connect_managed_wake, connect_managed_with_ingress, LINK_AVAILABLE,
};

#[cfg(test)]
mod test_support;

/// Failures of the owned cellular connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The access point name is not valid for the modem command.
    InvalidApn,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The modem or network rejected connection establishment.
    Rejected,
    /// A modem command, link setup or retirement exceeded its deadline.
    Timeout,
    /// A previously established cellular connection was lost.
    LinkLost,
    /// Native device access or cleanup failed.
    Io,
    /// Native recovery could not safely retire the previous modem state.
    RecoveryRequired,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "cellular is unavailable",
            Self::InvalidApn => "invalid cellular APN",
            Self::Busy => "a cellular session is already active",
            Self::Rejected => "the modem rejected its data connection",
            Self::Timeout => "cellular connection timed out",
            Self::LinkLost => "the cellular link was lost",
            Self::Io => "cellular I/O failed",
            Self::RecoveryRequired => "cellular teardown requires device recovery",
        })
    }
}

impl std::error::Error for Error {}

/// Retained status of the cellular link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Connection establishment or negotiation is in progress.
    Connecting,
    /// IPv4 negotiation completed and the link is available.
    Online {
        /// IPv4 address assigned to the cellular endpoint.
        address: Ipv4Addr,
    },
    /// The managed link is down and the provider will attempt recovery.
    Retrying(Error),
    /// The managed connection has stopped.
    Stopped,
    /// The session has reached a terminal failure.
    Failed(Error),
}

/// The retained cellular status and the generation of its IP route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkState {
    /// Retained connection state.
    pub status: Status,
    /// Native network interface index, when published.
    pub interface_index: Option<core::num::NonZeroU32>,
    /// Changes when an online route is lost or replaced, including a loss
    /// followed by recovery at the same address between observations.
    pub generation: u32,
}

#[cfg(any(platform = "nuttx", test))]
impl LinkState {
    fn update(&mut self, status: Status, interface_index: Option<core::num::NonZeroU32>) -> bool {
        if self.status == status && self.interface_index == interface_index {
            return false;
        }
        if matches!(self.status, Status::Online { .. }) {
            self.generation = self.generation.wrapping_add(1);
        }
        self.status = status;
        self.interface_index = interface_index;
        true
    }
}

/// One exclusive link. Stop waits for retirement with a deadline. Drop requests
/// cancellation; the worker retains the interface and admission until retired.
/// `connect_managed` retries recoverable failures and notifies its caller from
/// the worker after the new state has been published.
pub trait Session {
    /// Return the retained cellular status snapshot.
    fn status(&self) -> Status;

    /// Read the status and route generation together. The default reports the
    /// status with generation zero. Providers that retain route transitions
    /// override this method.
    fn state(&self) -> LinkState {
        LinkState {
            status: self.status(),
            interface_index: None,
            generation: 0,
        }
    }

    /// Consume the coalesced progress hint from a managed ingress subscription.
    /// A set hint follows injection of a complete IP packet into the local
    /// stack. The one consumer still checks its own socket.
    fn take_ingress(&self) -> bool {
        false
    }

    /// Request stop and wait up to the native retirement budget (12 seconds
    /// for the NuttX modem). Timeout retains ownership; retry to join.
    fn stop(&mut self) -> Result<(), Error>;
}
