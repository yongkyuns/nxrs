unsafe extern "C" {
    fn execution_current_priority(priority: i32) -> i32;
}
pub(crate) fn configure(priority: i32) -> Result<(), crate::execution::Error> {
    // SAFETY: target-header translation affects only the calling thread.
    if unsafe { execution_current_priority(priority) } == 0 {
        Ok(())
    } else {
        Err(crate::execution::Error::Io)
    }
}
