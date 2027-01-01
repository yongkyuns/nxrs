//! Stable, allocation-free error classification across profile selections.
use crate::Route;
use std::fmt;

/// Portable categories for managed connectivity failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Requested route or operation is unsupported.
    Unsupported,
    /// Requested route is not currently available.
    Unavailable,
    /// Network configuration is invalid.
    InvalidConfig,
    /// An exclusive connection operation is already active.
    Busy,
    /// The provider denied permission.
    PermissionDenied,
    /// Network authentication failed.
    Authentication,
    /// Operation or readiness deadline elapsed.
    Timeout,
    /// The connection owner has stopped.
    Closed,
    /// The previously usable link was lost.
    LinkLost,
    /// An unexpected protocol response was received.
    Protocol,
    /// Native connectivity I/O failed.
    Io,
    /// Retirement requires resource recovery before the device can reopen.
    RecoveryRequired,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    Unsupported(Route),
    Unavailable,
    Timeout,
    Closed,
    #[cfg(feature = "wifi")]
    Wifi(wifi::ReconnectError),
    #[cfg(feature = "cellular")]
    Cellular(cellular::Error),
}

/// The portable kind is stable. The original typed provider error is retained
/// inline for diagnostics and equality without exposing feature-dependent variants.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Error(Cause);

impl Error {
    /// Create an unsupported-operation error associated with the given route.
    pub const fn unsupported(route: Route) -> Self {
        Self(Cause::Unsupported(route))
    }
    /// Create a route-independent unavailable error.
    pub const fn unavailable() -> Self {
        Self(Cause::Unavailable)
    }
    /// Create a route-independent timeout error.
    pub const fn timeout() -> Self {
        Self(Cause::Timeout)
    }
    /// Create a route-independent closed error.
    pub const fn closed() -> Self {
        Self(Cause::Closed)
    }
    #[cfg(feature = "wifi")]
    pub(crate) fn wifi(error: wifi::ReconnectError) -> Self {
        match error {
            wifi::ReconnectError::Closed => Self::closed(),
            error => Self(Cause::Wifi(error)),
        }
    }
    #[cfg(feature = "cellular")]
    pub(crate) fn cellular(error: cellular::Error) -> Self {
        Self(Cause::Cellular(error))
    }

    /// Return the portable error classification.
    pub fn kind(self) -> ErrorKind {
        match self.0 {
            Cause::Unsupported(_) => ErrorKind::Unsupported,
            Cause::Unavailable => ErrorKind::Unavailable,
            Cause::Timeout => ErrorKind::Timeout,
            Cause::Closed => ErrorKind::Closed,
            #[cfg(feature = "wifi")]
            Cause::Wifi(error) => {
                let device = match error {
                    wifi::ReconnectError::Device(error)
                    | wifi::ReconnectError::Terminal(error)
                    | wifi::ReconnectError::ProviderFault(error)
                    | wifi::ReconnectError::Controller(wifi::ControllerError::Device(error)) => {
                        error
                    }
                    wifi::ReconnectError::Controller(_) => return ErrorKind::Protocol,
                    wifi::ReconnectError::Closed => return ErrorKind::Closed,
                };
                match device {
                    wifi::Error::Unsupported => ErrorKind::Unsupported,
                    wifi::Error::Busy | wifi::Error::ResourceExhausted => ErrorKind::Busy,
                    wifi::Error::Unavailable => ErrorKind::Unavailable,
                    wifi::Error::PermissionDenied => ErrorKind::PermissionDenied,
                    wifi::Error::AuthenticationFailed => ErrorKind::Authentication,
                    wifi::Error::InvalidConfig => ErrorKind::InvalidConfig,
                    wifi::Error::Timeout => ErrorKind::Timeout,
                    wifi::Error::Protocol => ErrorKind::Protocol,
                    wifi::Error::Io => ErrorKind::Io,
                }
            }
            #[cfg(feature = "cellular")]
            Cause::Cellular(error) => match error {
                cellular::Error::Unsupported => ErrorKind::Unsupported,
                cellular::Error::InvalidApn => ErrorKind::InvalidConfig,
                cellular::Error::Busy => ErrorKind::Busy,
                cellular::Error::Rejected => ErrorKind::Unavailable,
                cellular::Error::Timeout => ErrorKind::Timeout,
                cellular::Error::LinkLost => ErrorKind::LinkLost,
                cellular::Error::Io => ErrorKind::Io,
                cellular::Error::RecoveryRequired => ErrorKind::RecoveryRequired,
            },
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Cause::Unsupported(route) => f.debug_tuple("Unsupported").field(&route).finish(),
            Cause::Unavailable => f.write_str("Unavailable"),
            Cause::Timeout => f.write_str("Timeout"),
            Cause::Closed => f.write_str("Closed"),
            #[cfg(feature = "wifi")]
            Cause::Wifi(error) => fmt::Debug::fmt(&error, f),
            #[cfg(feature = "cellular")]
            Cause::Cellular(error) => fmt::Debug::fmt(&error, f),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            #[cfg(feature = "cellular")]
            Cause::Cellular(error) => error.fmt(f),
            _ => write!(f, "connectivity: {self:?}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_kinds_preserve_the_provider_diagnostic() {
        let unsupported = Error::unsupported(Route::Wifi);
        assert_eq!(unsupported.kind(), ErrorKind::Unsupported);
        #[cfg(feature = "wifi")]
        assert_eq!(
            Error::wifi(wifi::ReconnectError::Terminal(
                wifi::Error::AuthenticationFailed
            ))
            .kind(),
            ErrorKind::Authentication
        );
        #[cfg(feature = "cellular")]
        assert_eq!(
            Error::cellular(cellular::Error::RecoveryRequired).kind(),
            ErrorKind::RecoveryRequired
        );
    }
}
