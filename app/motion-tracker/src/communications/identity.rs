//! Share the identity after reserving buffers for each connection.
use std::cell::OnceCell;

pub(super) fn get(
    slot: &OnceCell<tls::Identity>,
    connections: usize,
    open: impl FnOnce() -> Result<tls::Identity, tls::Error>,
) -> Result<&tls::Identity, tls::Error> {
    if slot.get().is_none() {
        let mut identity = open()?;
        identity.reserve_connection_buffers(connections)?;
        let _ = slot.set(identity);
    }
    Ok(slot.get().unwrap())
}
