//! Import PhotoRec's saved search space. The original device field is opaque.
//! See sessionp.c, pdisksel.c, phcli.c and phrecn.c at the revision in NOTICE.
use crate::{
    Cancel, Event, Fragment, Options, Stats, View, disk, engine, invalid, is_link,
    photorec_cmd::{self, Command},
    source::Snapshot,
};
use std::{io, path::Path};

// SESSION_MAXSIZE is a zero-filled reserve *after* the text, not a file cap.
const RESERVE: usize = 40_960;
const MAX_BYTES: u64 = 16 << 20;
const MAX_RANGES: usize = 262_144;

fn read(path: &Path, cancel: &Cancel) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || is_link(&meta) {
        return Err(invalid("expected a regular PhotoRec session file"));
    }
    let file = Snapshot::raw(path)?;
    if file.size > MAX_BYTES {
        return Err(invalid("PhotoRec session exceeds 16 MiB"));
    }
    let mut data = vec![0; file.size as usize];
    View::new(&file.file, 0, file.size, cancel)?.read_at(0, &mut data)?;
    file.check()?;
    if let Some(n) = data.iter().position(|&b| b == 0) {
        if data.len() - n != RESERVE || data[n..].iter().any(|&b| b != 0) {
            return Err(invalid("invalid PhotoRec session padding"));
        }
        data.truncate(n);
    }
    if !data.ends_with(b"\n") {
        return Err(invalid("empty or truncated PhotoRec session"));
    }
    Ok(data)
}

fn ascii(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| s.is_ascii())
        .ok_or_else(|| invalid("invalid PhotoRec session text"))
}

fn number(s: &str) -> io::Result<u64> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid PhotoRec session number"));
    }
    s.parse()
        .map_err(|_| invalid("invalid PhotoRec session number"))
}

// Accept only the script shape written by session_save. In particular there
// are no geometry overrides, group selections, paths or interactive commands.
// Reuse /cmd's registration inventory, option mappings and buffer limits.
fn command(line: &[u8], policy: &Options) -> io::Result<(Command, Option<u64>)> {
    let bad = || invalid("invalid PhotoRec session command");
    let pos = line.iter().rposition(|&b| b == b' ').ok_or_else(bad)?;
    if pos == 0 || line.len() - pos - 1 > 65_536 {
        return Err(bad());
    }
    let script = ascii(&line[pos + 1..])?;
    let (settings, pass) = script
        .strip_suffix(",inter")
        .and_then(|s| s.rsplit_once(",search,status="))
        .ok_or_else(bad)?;
    let (pass, cursor) = match pass.split_once(',') {
        Some((name, sector)) => (name, Some(number(sector)?)),
        None => (pass, None),
    };
    let words: Vec<_> = settings.split(',').collect();
    let [scheme, slot, rest @ ..] = words.as_slice() else {
        return Err(bad());
    };
    if !scheme.starts_with("partition_") {
        return Err(bad());
    }
    number(slot)?;
    let rest = match rest {
        ["blocksize", _, rest @ ..] => rest,
        rest => rest,
    };
    let mut rest = rest.strip_prefix(&["fileopt"]).ok_or_else(bad)?;
    while let [_, "enable" | "disable", tail @ ..] = rest {
        rest = tail;
    }
    let [
        "options",
        "paranoid" | "paranoid_no" | "paranoid_bf",
        "keep_corrupted_file" | "keep_corrupted_file_no",
        flags @ ..,
    ] = rest
    else {
        return Err(bad());
    };
    let mut flags = flags;
    for flag in ["mode_ext2", "expert", "lowmem"] {
        if flags.first() == Some(&flag) {
            flags = &flags[1..];
        }
    }
    if !matches!(flags, ["freespace" | "wholespace"]) {
        return Err(bad());
    }

    // An empty fileopt list means the default registrations in sessionp.c.
    let settings = settings.replacen(",fileopt,options,", ",options,", 1);
    let mut cmd = photorec_cmd::parse_with_signatures(
        &format!("{settings},search"),
        policy.signature_file.clone(),
    )?
    .with_scan_buffers(policy.threads, policy.chunk_size)?;
    match pass {
        "find_offset" if cursor.is_none() => (),
        "ext2_on"
        | "ext2_off"
        | "ext2_on_bf"
        | "ext2_off_bf"
        | "ext2_on_save_everything"
        | "ext2_off_save_everything" => {
            cmd.options.mode_ext2 = pass.starts_with("ext2_on");
            if pass.ends_with("_bf") {
                cmd.options.fragments = true;
            } else if pass.ends_with("_save_everything") {
                cmd.options.fragments = false;
                cmd.options.partial = true;
            }
        }
        _ => return Err(invalid("unsupported PhotoRec session pass or cursor")),
    }
    Ok((cmd, cursor))
}

fn ranges(
    text: &str,
    partition: &disk::Partition,
    sector: u64,
    block: u64,
    cursor: Option<u64>,
    cancel: &Cancel,
) -> io::Result<Vec<Fragment>> {
    let overflow = || invalid("PhotoRec session sector overflow");
    let bytes = |n: u64| n.checked_mul(sector).ok_or_else(overflow);
    let cursor = cursor.map(bytes).transpose()?;
    let limit = partition
        .offset
        .checked_add(partition.size)
        .ok_or_else(overflow)?;
    let mut previous = partition.offset;
    let mut result: Vec<Fragment> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        cancel.check()?;
        if i >= MAX_RANGES {
            return Err(invalid("too many PhotoRec session ranges"));
        }
        let (first, last) = line
            .split_once('-')
            .ok_or_else(|| invalid("invalid PhotoRec session range"))?;
        let start = bytes(number(first)?)?;
        let last = bytes(number(last)?)?;
        // The stored end is inclusive. Only the last partial sector of a
        // partition may be shorter than the original disk's sector size.
        if start < previous || last < start || last >= limit {
            return Err(invalid(
                "unordered or out-of-partition PhotoRec session range",
            ));
        }
        let end = last.checked_add(sector).ok_or_else(overflow)?.min(limit);
        previous = end;

        // Validate even ranges wholly before the saved search cursor.
        let offset = start.max(cursor.unwrap_or(0));
        if offset >= end {
            continue;
        }
        if result.is_empty() && cursor.is_some_and(|n| n < start) {
            return Err(invalid("PhotoRec session cursor outside saved ranges"));
        }
        // C can split a contiguous region at a remembered file header.
        // Preserve a shifted grid when the following row starts off-grid.
        if let Some(prev) = result.last_mut()
            && prev.offset + prev.size == offset
            && prev.size.is_multiple_of(block)
        {
            prev.size = end - prev.offset;
        } else {
            result.push(Fragment {
                offset,
                size: end - offset,
            });
        }
    }
    if result.is_empty() {
        return Err(invalid("no PhotoRec session ranges at the saved cursor"));
    }
    Ok(result)
}

/// Scan a caller-selected stable image using a separate, read-only PhotoRec
/// session. The caller must supply the original logical sector size. No path
/// in the session is ever opened. Use None for a dry run or a new directory
/// for recovery. Quotas, buffering, embedded hits, compatibility mode, custom
/// signatures and classification come from the caller's policy. All search
/// selections come from the session. See docs/photorec-session.md.
pub fn run(
    image: &Path,
    session: &Path,
    sector_size: u32,
    output: Option<&Path>,
    policy: &Options,
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    cancel.check()?;
    if policy.offset != 0
        || policy.length.is_some()
        || policy.alignment.is_some()
        || policy.ext_selection.is_some()
        || !policy.formats.is_empty()
        || policy.unallocated
        || policy.partial
        || policy.extended
        || policy.fragments
        || policy.mode_ext2
        || policy.scope.is_some()
        || policy.paranoid_no
    {
        return Err(invalid(
            "cannot combine PhotoRec session and manual search selections",
        ));
    }
    let data = read(session, cancel)?;
    let mut lines = data
        .splitn(3, |&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let missing = || invalid("missing PhotoRec session header or ranges");
    let stamp = ascii(lines.next().ok_or_else(missing)?)?;
    number(stamp.strip_prefix('#').ok_or_else(missing)?)?;
    let line = lines.next().ok_or_else(missing)?;
    let (cmd, cursor) = command(line, policy)?;
    let text = ascii(lines.next().ok_or_else(missing)?)?;
    let arch = disk::Architecture::from_name(cmd.scheme.as_deref())?;
    let snapshot = Snapshot::open(image)?;
    let part = disk::choose_in(&snapshot, sector_size, arch, cmd.partition, cancel)?;
    let sector = u64::from(sector_size);
    let block = cmd.block_size.unwrap_or(sector);
    let targets = ranges(text, &part, sector, block, cursor, cancel)?;
    let opts = Options {
        offset: part.offset,
        length: Some(part.size),
        alignment: Some(block as u32),
        fragment_block_size: block,
        max_file_size: policy.max_file_size,
        max_files: policy.max_files,
        max_output_bytes: policy.max_output_bytes,
        embedded: policy.embedded,
        photorec_compat: policy.photorec_compat,
        tar_blocking_factor: policy.tar_blocking_factor,
        ai_model: policy.ai_model.clone(),
        ..cmd.options
    };
    cancel.check()?;
    engine::recover(
        snapshot,
        output,
        None,
        &opts,
        engine::Selection::PhotoRec(targets),
        cancel,
        event,
    )
}
