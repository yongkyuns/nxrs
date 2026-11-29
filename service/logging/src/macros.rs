//! Defmt expands relative `defmt::` paths. Bind its crate inside each wrapper so
//! callers depend only on this owner, and share positional format syntax with log.
#![forbid(unsafe_code)]

/// Record a compact trace event. Arguments must implement `defmt::Format`.
#[cfg(feature = "compact")]
#[macro_export]
macro_rules! trace {
    ($($argument:tt)*) => {{
        use $crate::__defmt as defmt;
        defmt::trace!($($argument)*);
    }};
}

/// Record a compact debug event. Arguments must implement `defmt::Format`.
#[cfg(feature = "compact")]
#[macro_export]
macro_rules! debug {
    ($($argument:tt)*) => {{
        use $crate::__defmt as defmt;
        defmt::debug!($($argument)*);
    }};
}

/// Record a compact information event. Use positional arguments, not captures.
#[cfg(feature = "compact")]
#[macro_export]
macro_rules! info {
    ($($argument:tt)*) => {{
        use $crate::__defmt as defmt;
        defmt::info!($($argument)*);
    }};
}

/// Record a compact warning. Use positional arguments, not captures.
#[cfg(feature = "compact")]
#[macro_export]
macro_rules! warn {
    ($($argument:tt)*) => {{
        use $crate::__defmt as defmt;
        defmt::warn!($($argument)*);
    }};
}

/// Record a compact error. Use positional arguments, not captures.
#[cfg(feature = "compact")]
#[macro_export]
macro_rules! error {
    ($($argument:tt)*) => {{
        use $crate::__defmt as defmt;
        defmt::error!($($argument)*);
    }};
}
