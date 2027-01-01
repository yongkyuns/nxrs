use crate::{Error, Session, Status};

/// Whether this build can establish a cellular link.
pub const LINK_AVAILABLE: bool = false;

/// Start an exclusive connection attempt using the APN. Returns `Unsupported` without a configured cellular provider.
pub fn connect(_: &str) -> Result<impl Session, Error> {
    struct Unavailable;
    impl Session for Unavailable {
        fn status(&self) -> Status {
            Status::Failed(Error::Unsupported)
        }
        fn stop(&mut self) -> Result<(), Error> {
            Ok(())
        }
    }
    Err::<Unavailable, _>(Error::Unsupported)
}

/// Maintain a managed connection and notify status changes in task context. The callback must return promptly.
pub fn connect_managed(
    apn: &str,
    _: impl Fn(Status) + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    connect(apn)
}

/// Maintain a managed connection and notify after status or IP ingress publication.
pub fn connect_managed_with_ingress(
    apn: &str,
    _: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    connect(apn)
}

/// Maintain a managed connection and wake the owner on status changes, optionally also on ingress.
pub fn connect_managed_wake(
    apn: &str,
    _: bool,
    _: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    connect(apn)
}
