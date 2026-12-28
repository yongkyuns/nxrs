use crate::storage::Space;
use std::{io, path::Path};

pub fn space(_: &Path) -> io::Result<Space> {
    Err(io::ErrorKind::Unsupported.into())
}
