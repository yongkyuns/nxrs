//! Expand at the observation owner so the text target remains
//! `navigation::observations`, while the selected logging backend owns encoding.
#[cfg(feature = "probe")]
macro_rules! configured {
    ($imus:expr, $gnss:expr) => {
        logging::info!(
            "configured {} IMU channels, GNSS {}",
            $imus,
            if $gnss { "enabled" } else { "disabled" }
        );
    };
}

#[cfg(not(feature = "probe"))]
macro_rules! configured {
    ($imus:expr, $gnss:expr) => {
        let _ = ($imus, $gnss);
    };
}

pub(crate) use configured;
