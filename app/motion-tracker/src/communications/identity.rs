//! Share the identity after reserving buffers for each connection.
use std::cell::OnceCell;

pub(super) fn get(
    slot: &OnceCell<tls::Identity>,
    connections: usize,
    pinned: bool,
    open: impl FnOnce() -> Result<tls::Identity, tls::Error>,
) -> Result<&tls::Identity, tls::Error> {
    if slot.get().is_none() {
        let mut identity = open()?;
        identity.reserve_reconnect_memory(connections, pinned)?;
        let _ = slot.set(identity);
    }
    Ok(slot.get().unwrap())
}
