pub(crate) use crate::timerfd::Timer;

pub(crate) fn start(milliseconds: i32) -> std::io::Result<Timer> {
    super::ffi::timer::start(milliseconds)
}
