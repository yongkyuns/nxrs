pub fn configure_current(_: crate::Priority) -> Result<(), crate::Error> {
    Err(crate::Error::Unsupported)
}

#[cfg(feature = "probe")]
pub fn snapshot() -> Result<crate::probe::Snapshot, crate::Error> {
    Err(crate::Error::Unsupported)
}
