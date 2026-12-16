//! Partition image creation (adv.c and dimage.c) on a stable input.
use super::Event;
use crate::{Cancel, View, filesystem, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::Path,
};

#[derive(Debug, Serialize)]
pub struct ImageReport {
    pub offset: u64,
    pub bytes: u64,
    pub sha256: String,
}

pub(super) fn copy(
    source: &Snapshot,
    view: &View<'_>,
    offset: u64,
    destination: &Path,
    cancel: &Cancel,
    mut visit: impl FnMut(Event) -> io::Result<()>,
) -> io::Result<ImageReport> {
    let mut staged = filesystem::stage(destination)?;
    let mut buffer = vec![0; 256 * 512];
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let total = view.len();
    while bytes < total {
        let n = (total - bytes).min(buffer.len() as u64) as usize;
        view.read_at(bytes, &mut buffer[..n])?;
        staged.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        bytes += n as u64;
        visit(Event::Progress { bytes, total })?;
    }
    cancel.check()?;
    if staged.as_file().metadata()?.len() != total {
        return Err(io::Error::other("incomplete staged partition image"));
    }
    filesystem::publish(staged, destination, source, cancel)?;
    Ok(ImageReport {
        offset,
        bytes,
        sha256: format!("{:x}", hash.finalize()),
    })
}
