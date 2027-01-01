use crate::error::Error;
use logging::log;
use std::time::Duration;
use watchdog::{DeviceError, RuntimeWatchdog};

// Leave margin for the 3 s collector dial and 10.2 s modem cleanup budgets.
// The tradeoff is a longer reset delay for a genuinely stalled owner.
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn run(
    work: impl FnOnce(Option<&mut dyn RuntimeWatchdog>, &mut bool) -> Result<(), Error>,
) -> Result<(), Error> {
    supervise(watchdog::arm(TIMEOUT), |timer, quiescent| {
        if let Ok(cause) = boot::reset_cause() {
            log::info!("motion-tracker reset cause: {cause:?}");
        }
        work(timer, quiescent)
    })
}

fn supervise(
    timer: Result<impl RuntimeWatchdog, DeviceError>,
    work: impl FnOnce(Option<&mut dyn RuntimeWatchdog>, &mut bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut timer = match timer {
        Ok(timer) => Some(timer),
        Err(DeviceError::Unsupported) => None,
        Err(error) => return Err(Error::WatchdogArm(error)),
    };
    let mut quiescent = true;
    let result = work(
        timer
            .as_mut()
            .map(|timer| timer as &mut dyn RuntimeWatchdog),
        &mut quiescent,
    );
    if !quiescent {
        log::error!("motion-tracker workers did not stop; watchdog remains armed");
        return result.and(Err(Error::ShutdownIncomplete));
    }
    // A failed committed maintenance operation must restart the confirmed
    // image. The normal watchdog remains armed through the failure.
    if matches!(&result, Err(Error::Boot(_) | Error::UpdateWifi(_))) {
        return result;
    }
    if let Some(timer) = &mut timer {
        if let Err(error) = timer.disarm() {
            log::error!("motion-tracker disarm watchdog: {error:?}");
            return result.and(Err(Error::WatchdogDisarm(error)));
        }
    }
    result
}

pub(super) fn progress(timer: &mut Option<&mut dyn RuntimeWatchdog>) -> Result<(), Error> {
    if let Some(timer) = timer {
        timer.feed().map_err(Error::WatchdogFeed)?;
    }
    Ok(())
}
