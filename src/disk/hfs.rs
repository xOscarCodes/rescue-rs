//! HFS-family headers can describe a primary 1 KiB after the start or an
//! alternate 1 KiB before the end. Do not assume either based on disk slack.
use super::{Cancel, Layout, Snapshot, View, add_candidate, from_backup, invalid, legacy};
use std::{collections::BTreeSet, io, sync::atomic::AtomicU64};

pub(super) struct Probe<'a> {
    snapshot: &'a Snapshot,
    cancel: &'a Cancel,
    left: usize,
}

impl<'a> Probe<'a> {
    pub(super) fn new(snapshot: &'a Snapshot, cancel: &'a Cancel) -> Self {
        Self {
            snapshot,
            cancel,
            left: 128,
        }
    }

    fn validate(
        &mut self,
        base: u64,
        size: u64,
        h: &[u8; 512],
        alternate: bool,
    ) -> io::Result<Option<bool>> {
        self.left = self
            .left
            .checked_sub(1)
            .ok_or_else(|| invalid("too many HFS header probes in one scan window"))?;
        let remaining = AtomicU64::new(128 << 10);
        let v =
            View::new(&self.snapshot.file, base, size, self.cancel)?.with_probe_budget(&remaining);
        crate::hfs::validate_placement(&v, h, alternate)
    }

    pub(super) fn scan(
        &mut self,
        l: &mut Layout,
        known: &mut BTreeSet<u64>,
        start: u64,
        b: &[u8],
    ) -> io::Result<()> {
        let step = u64::from(l.sector_size);
        // Header locations use 512-byte units even on a 4 KiB disk.
        for (index, h) in b
            .as_chunks::<512>()
            .0
            .iter()
            .take((step / 512) as usize)
            .enumerate()
        {
            let Some((fs, size)) = legacy::hfs(h) else {
                continue;
            };
            let at = start + index as u64 * 512;
            let primary = at
                .checked_sub(1024)
                .filter(|p| p.is_multiple_of(step) && size <= self.snapshot.size - p);
            let reverse = at
                .checked_sub(size - 1024)
                .filter(|p| p.is_multiple_of(step) && size <= self.snapshot.size - p);
            let name = || {
                if fs == "HFS" {
                    legacy::text(&h[37..37 + h[36] as usize])
                } else {
                    String::new()
                }
            };
            if let Some(base) = reverse {
                let Some(alternate) = self.validate(base, size, h, true)? else {
                    continue;
                };
                let forward = if let Some(p) = primary {
                    let Some(verified) = self.validate(p, size, h, false)? else {
                        continue;
                    };
                    verified
                } else {
                    false
                };
                if alternate && !forward {
                    from_backup(
                        l,
                        known,
                        base,
                        size,
                        fs,
                        name(),
                        format!("{fs} alternate header at byte {at}"),
                    )?;
                }
                // Both interpretations may have supporting data. Suppress
                // ambiguous results, including a possible forward duplicate.
                if alternate || !forward {
                    continue;
                }
            }
            if let Some(base) = primary
                && known.insert(base)
            {
                add_candidate(l, base, size, fs, name(), "volume scan".into())?;
            }
        }
        Ok(())
    }
}
