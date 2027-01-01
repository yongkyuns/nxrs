//! Ordinary acquisition carries no diagnostic state or observer checks.
use super::Timing;
use std::time::Instant;

/// Zero-cost tracing placeholder when instrumentation is disabled.
#[derive(Clone, Default)]
pub struct Trace {}

/// Unwrapped original resource type when instrumentation is disabled.
pub type Observed<T> = T;

impl Trace {
    /// Construct the disabled trace for the supplied source identity.
    pub fn for_source(_: &'static str, _: &'static str) -> Self {
        Self {}
    }

    /// Execute the operation directly without recording a timing span.
    #[inline]
    pub fn scope<T>(&self, _: &str, call: impl FnOnce() -> T) -> T {
        call()
    }

    /// Ignore the named instant observation when tracing is disabled.
    #[inline]
    pub fn instant(&self, _: &str) {}

    /// Return the original resource without adding tracing state.
    pub fn observe<T>(self, inner: T) -> T {
        inner
    }
    /// Returns `None` when instrumentation was not compiled with `probe`.
    pub fn new(_: impl Fn(Timing) + Send + Sync + 'static) -> Option<Self> {
        None
    }

    /// Ignore a readiness observation when tracing is disabled.
    #[inline]
    pub fn wake(&self, _: Option<Instant>) {}

    /// Ignore a drain observation when tracing is disabled.
    #[inline]
    pub fn drain(&self, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_tracing_is_zero_sized_and_leaves_the_resource_unwrapped() {
        assert_eq!(std::mem::size_of::<Trace>(), 0);
        let trace = Trace::default();
        trace.instant("fix_received");
        trace.wake(None);
        trace.drain(true);
        let resource = std::boxed::Box::new(7);
        let address = &*resource as *const i32;
        let direct: std::boxed::Box<i32> = trace.observe(resource);
        assert_eq!(&*direct as *const i32, address);
        assert!(Trace::new(|_| panic!("disabled observer called")).is_none());
    }
}
