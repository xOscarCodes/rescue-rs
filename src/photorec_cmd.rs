//! Parse PhotoRec recovery commands without opening an image or an output path.
use crate::{Options, fragments, invalid, source::Snapshot, testdisk_cmd::Geometry};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const LOWMEM_CHUNK: usize = 256 * 1024;

/// Repeated directives of the same kind select a union of ext block groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtSelection {
    Groups(Vec<u64>),
    Inodes(Vec<u64>),
}

impl ExtSelection {
    pub(crate) fn targets(&self) -> (&[u64], &[u64]) {
        match self {
            Self::Groups(groups) => (groups, &[]),
            Self::Inodes(inodes) => (&[], inodes),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    pub options: Options,
    /// Canonical table name, or None for automatic detection.
    pub scheme: Option<String>,
    /// Original table slot, or None for PhotoRec’s implicit selection.
    pub partition: Option<u32>,
    /// Explicit search alignment in bytes.
    pub block_size: Option<u64>,
    /// Applied to the search after the partition table has been read.
    pub geometry: Geometry,
    /// Request one worker with a smaller scan buffer.
    pub lowmem: bool,
    /// Use a fixed search grid without an interactive prompt.
    pub expert: bool,
    /// Start directly in an ext2_on or ext2_off recovery pass or a variant.
    pub direct_pass: bool,
    /// Explicit status=find_offset requests a header sampling pass.
    pub find_offset: bool,
    /// Run the FAT directory recovery pass in isolation.
    pub unformat: bool,
    /// Absolute sector following search or the pass name.
    pub start_sector: Option<u64>,
}

impl Command {
    /// Apply caller overrides without increasing a smaller buffer requested by
    /// the caller or allowing invalid values to disappear under a lowmem cap.
    pub fn with_scan_buffers(mut self, threads: usize, chunk_size: usize) -> io::Result<Self> {
        if !(1..=32).contains(&threads) || chunk_size == 0 {
            return Err(invalid("use 1..=32 threads and a positive chunk size"));
        }
        self.options.threads = if self.lowmem { 1 } else { threads };
        self.options.chunk_size = if self.lowmem {
            chunk_size.min(LOWMEM_CHUNK)
        } else {
            chunk_size
        };
        Ok(self)
    }

    fn grid(&mut self, size: u64) {
        self.options.alignment = Some(size as u32);
        self.options.fragment_block_size = size;
    }

    fn search_end(&self, image: &Snapshot, sector: u64, end: u64) -> io::Result<u64> {
        let geometry = self.geometry;
        if geometry == Geometry::default() {
            return Ok(end);
        }
        let track = geometry.sectors.unwrap_or(63);
        let heads = geometry.heads.unwrap_or(255);
        // Command fields can also be supplied directly by library callers.
        if !matches!(sector, 512 | 1024 | 2048 | 4096) || !(1..=255).contains(&heads) || track == 0
        {
            return Err(invalid("invalid PhotoRec geometry"));
        }
        let cylinder = u64::from(heads) * u64::from(track);
        let cylinders = match geometry.cylinders {
            Some(n) => u64::from(n),
            // geometry.c rounds the number of complete sectors up to whole
            // cylinders. Only a partial last sector could get clipped here.
            None if end.is_multiple_of(sector) => return Ok(end),
            None => (image.size / sector).div_ceil(cylinder),
        };
        let capacity = cylinders
            .checked_mul(cylinder * sector)
            .ok_or_else(|| invalid("PhotoRec geometry exceeds the byte address range"))?;
        Ok(end.min(capacity))
    }

    /// Resolve the requested table slot on the named, stable image. Restrict
    /// subsequent scanning to that range. A missing explicit slot is an error.
    pub fn resolve(
        mut self,
        image: &Path,
        sector: u32,
        cancel: &crate::Cancel,
    ) -> io::Result<Options> {
        let scheme = crate::disk::Architecture::from_name(self.scheme.as_deref())?;
        let snapshot = Snapshot::open(image)?;
        let p = crate::disk::choose_in(&snapshot, sector, scheme, self.partition, cancel)?;
        self.options.scope = Some(crate::disk::ScanScope::from_snapshot(&snapshot, &p)?);
        // phcli.c changes geometry after init_list_part. Sector numbers from
        // the script use the new units, but the partition retains its original
        // byte coordinates. init_search_space also clips to the real disk.
        let sector = u64::from(self.geometry.sector_size.unwrap_or(sector));
        let end = self.search_end(&snapshot, sector, p.offset + p.size)?;
        let start = match self.start_sector {
            Some(n) => n
                .checked_mul(sector)
                .ok_or_else(|| invalid("PhotoRec start sector overflow"))?,
            None => p.offset,
        };
        if start < p.offset || start >= end {
            return Err(invalid("PhotoRec search starts outside the selected range"));
        }
        self.options.offset = start;
        self.options.length = Some(end - start);
        if self.unformat {
            if start != p.offset || end != p.offset + p.size {
                return Err(invalid("FAT unformat requires the full selected volume"));
            }
            self.options.unformat_sector = Some(sector as u32);
            snapshot.check()?;
            return Ok(self.options);
        }
        // An unrestricted ext scan can still use the primary superblock
        // for its allocation unit. Reading group zero does not select it.
        let infer_ext = self.options.mode_ext2
            && self.block_size.is_none()
            && !self.direct_pass
            && matches!(p.filesystem.as_deref(), Some("ext2" | "ext3" | "ext4"));
        if self.options.ext_selection.is_some() || infer_ext {
            let (groups, inodes) = self
                .options
                .ext_selection
                .as_ref()
                .map_or((&[0u64][..], &[][..]), ExtSelection::targets);
            let ranges = crate::ext::target_ranges_in(
                &snapshot,
                p.offset,
                Some(end - p.offset),
                groups,
                inodes,
                cancel,
            )?;
            if self.block_size.is_none() {
                self.grid(ranges[0].block_size);
            }
        } else if self.block_size.is_none()
            && (self.expert
                || self.direct_pass
                || self.options.paranoid_no
                || self.geometry != Geometry::default())
        {
            self.grid(sector);
        }
        if self.find_offset
            && self.block_size.is_none()
            && !self.options.unallocated
            && self.options.ext_selection.is_none()
            && self.start_sector.is_none()
        {
            let (block, origin) =
                crate::engine::discover_grid(&snapshot, &self.options, sector, cancel)?;
            self.grid(block);
            self.options.offset = origin;
            self.options.length = Some(end - origin);
        }
        snapshot.check()?;
        Ok(self.options)
    }
}

#[derive(Deserialize)]
struct Registration {
    hint: &'static str,
    key: &'static str,
    recover: bool,
    default: bool,
}

fn registrations() -> &'static [Registration] {
    static RULES: OnceLock<Vec<Registration>> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut rows: Vec<Registration> = serde_json::from_str(include_str!("signatures.json"))
            .expect("checked-in PhotoRec registration inventory");
        rows.retain(|r| r.recover);
        // Keep case-sensitive DB and db separate until the final selection.
        for row in &mut rows {
            if row.hint == "DB" {
                row.key = "DB";
            }
        }
        rows.sort_unstable_by_key(|r| r.hint);
        rows.dedup_by_key(|r| r.hint);
        rows
    })
}

fn table(selector: &str) -> io::Result<String> {
    Ok(match selector {
        "partition_i386" => "mbr",
        "partition_mac" => "apm",
        "partition_gpt" => "gpt",
        "partition_none" => "none",
        "partition_sun" => "sun",
        "partition_xbox" => "xbox",
        "partition_humax" => "humax",
        _ => return Err(invalid(format!("unsupported PhotoRec table {selector:?}"))),
    }
    .into())
}

fn fileopt(
    words: &mut &[&str],
    enabled: &mut BTreeSet<&'static str>,
    custom: bool,
) -> io::Result<()> {
    let before = words.len();
    while let [hint, action @ ("enable" | "disable"), rest @ ..] = *words {
        let on = *action == "enable";
        let rules = registrations();
        if *hint == "everything" {
            enabled.clear();
            if on {
                enabled.extend(rules.iter().map(|r| r.key));
                if custom {
                    enabled.insert("custom");
                }
            }
        } else {
            let key = if *hint == "custom" {
                if on && !custom {
                    return Err(invalid("custom,enable requires an explicit signature file"));
                }
                "custom"
            } else {
                let i = rules.binary_search_by_key(hint, |r| r.hint).map_err(|_| {
                    invalid(format!("unsupported PhotoRec fileopt selector {hint:?}"))
                })?;
                rules[i].key
            };
            if on {
                enabled.insert(key);
            } else {
                enabled.remove(key);
            }
        }
        *words = rest;
    }
    if words.len() == before {
        return Err(invalid(
            "fileopt requires selector,enable or selector,disable",
        ));
    }
    Ok(())
}

fn options(words: &mut &[&str], cmd: &mut Command) -> io::Result<()> {
    let before = words.len();
    while let Some((&option, rest)) = words.split_first() {
        match option {
            "keep_corrupted_file" => cmd.options.partial = true,
            "keep_corrupted_file_no" => cmd.options.partial = false,
            "mode_ext2" => cmd.options.mode_ext2 = true,
            "paranoid_bf" | "paranoid" | "paranoid_no" => {
                cmd.options.fragments = option == "paranoid_bf";
                cmd.options.paranoid_no = option == "paranoid_no";
            }
            "lowmem" => cmd.lowmem = true,
            "expert" => cmd.expert = true,
            _ => break,
        }
        *words = rest;
    }
    if words.len() == before {
        return Err(invalid(
            "expected a supported PhotoRec option after options",
        ));
    }
    Ok(())
}

/// Shared by explicit scripts and imported saves. PhotoRec's SAVE_EVERYTHING
/// passes skip the final check even when the preceding options say paranoid.
pub(crate) fn select_pass(cmd: &mut Command, name: &str) -> io::Result<()> {
    if name == "unformat" {
        if cmd.options.ext_selection.is_some() {
            return Err(invalid(
                "FAT unformat cannot select ext block groups or inodes",
            ));
        }
        cmd.unformat = true;
        // The FAT pass precedes signature carving. File types and block
        // sizes apply to later PhotoRec passes, not directory recovery.
        cmd.options.mode_ext2 = false;
        cmd.options.paranoid_no = false;
        cmd.options.fragments = false;
        cmd.options.partial = false;
        cmd.options.alignment = None;
        return Ok(());
    }
    if name == "find_offset" {
        cmd.find_offset = true;
        cmd.direct_pass = true;
        return Ok(());
    }
    let (mode_ext2, suffix) = if let Some(suffix) = name.strip_prefix("ext2_on") {
        (true, suffix)
    } else if let Some(suffix) = name.strip_prefix("ext2_off") {
        (false, suffix)
    } else {
        return Err(invalid("unsupported PhotoRec search pass"));
    };
    cmd.direct_pass = true;
    cmd.options.mode_ext2 = mode_ext2;
    match suffix {
        "" => (),
        "_bf" => {
            cmd.options.fragments = true;
            cmd.options.fragment_pass = true;
            cmd.options.paranoid_no = false;
        }
        "_save_everything" => {
            cmd.options.fragments = false;
            cmd.options.partial = true;
            cmd.options.paranoid_no = true;
        }
        _ => return Err(invalid("unsupported PhotoRec search pass")),
    }
    Ok(())
}

fn search(mut tail: &[&str], cmd: &mut Command) -> io::Result<()> {
    if let [pass, rest @ ..] = tail
        && let Some(name) = pass.strip_prefix("status=")
    {
        select_pass(cmd, name)?;
        if cmd.unformat && !rest.is_empty() {
            return Err(invalid(
                "FAT unformat scripts require the entire selected volume",
            ));
        }
        if cmd.options.fragment_pass && !rest.is_empty() {
            return Err(invalid(
                "a PhotoRec brute-force pass uses range starts, not a search sector",
            ));
        }
        tail = rest;
    }
    if tail.is_empty() {
        return Ok(());
    }
    let [n] = tail else {
        return Err(invalid("unsupported PhotoRec search arguments"));
    };
    let sector = n
        .parse::<u64>()
        .ok()
        .filter(|_| !n.starts_with('+'))
        .ok_or_else(|| invalid("expected an absolute PhotoRec search sector"))?;
    if cmd.options.unallocated || cmd.options.ext_selection.is_some() {
        return Err(invalid(
            "search sector requires a contiguous whole-space scan",
        ));
    }
    if !cmd.direct_pass && cmd.block_size.is_none() {
        return Err(invalid(
            "search sector requires blocksize or a direct recovery pass",
        ));
    }
    cmd.start_sector = Some(sector);
    Ok(())
}

/// Parse the comma-separated argument following the image name in /cmd.
/// Callers must resolve the selected slot before scanning and reject missing slots.
pub fn parse(script: &str) -> io::Result<Command> {
    parse_with_signatures(script, None)
}

/// Enable PhotoRec's custom selector when a caller supplies a separate path.
/// The parser does not open the file. Rescue validates it when building the scanner.
pub fn parse_with_signatures(script: &str, signature_file: Option<PathBuf>) -> io::Result<Command> {
    let custom = signature_file.is_some();
    if script.len() > 65536 || !script.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid(
            "PhotoRec command must be printable ASCII without spaces, up to 65536 bytes",
        ));
    }
    let tokens: Vec<_> = script.split(',').collect();
    let Some(index) = tokens.iter().position(|&t| t == "search") else {
        return Err(invalid("PhotoRec command requires search"));
    };
    let mut words = &tokens[..index];
    let mut cmd = Command {
        options: Options {
            extended: true,
            signature_file,
            ..Options::default()
        },
        scheme: None,
        partition: None,
        block_size: None,
        geometry: Geometry::default(),
        lowmem: false,
        expert: false,
        direct_pass: false,
        find_offset: false,
        unformat: false,
        start_sector: None,
    };
    if let Some((&first, rest)) = words.split_first()
        && first.starts_with("partition_")
    {
        cmd.scheme = Some(table(first)?);
        words = rest;
    }
    let mut enabled: BTreeSet<_> = registrations()
        .iter()
        .filter(|r| r.default)
        .map(|r| r.key)
        .collect();
    if custom {
        enabled.insert("custom");
    }
    let mut space = None;
    let mut groups = BTreeSet::new();
    let mut inodes = BTreeSet::new();
    while let Some((&word, rest)) = words.split_first() {
        words = rest;
        match word {
            "fileopt" => fileopt(&mut words, &mut enabled, custom)?,
            "options" => options(&mut words, &mut cmd)?,
            "geometry" => {
                if cmd.geometry != Geometry::default() {
                    return Err(invalid("duplicate PhotoRec geometry"));
                }
                cmd.geometry = crate::testdisk_cmd::geometry(&mut words)?;
            }
            "ext2_group" | "ext2_inode" => {
                cmd.options.mode_ext2 = true;
                let Some((&value, rest)) = words.split_first() else {
                    return Err(invalid(format!("missing PhotoRec {word} number")));
                };
                let n = value
                    .parse::<u32>()
                    .ok()
                    .filter(|&n| !value.starts_with('+') && (word == "ext2_group" || n > 0))
                    .ok_or_else(|| invalid(format!("invalid PhotoRec {word} number")))?;
                if word == "ext2_group" {
                    groups.insert(u64::from(n));
                } else {
                    inodes.insert(u64::from(n));
                }
                words = rest;
            }
            "wholespace" | "freespace" | "whole" | "free" => {
                if space
                    .replace(matches!(word, "free" | "freespace"))
                    .is_some()
                {
                    return Err(invalid("choose only one PhotoRec search space"));
                }
            }
            "blocksize" => {
                let Some((&size, rest)) = words.split_first() else {
                    return Err(invalid("missing PhotoRec blocksize"));
                };
                let n = size
                    .parse::<u64>()
                    .ok()
                    .filter(|n| !size.starts_with('+') && fragments::valid_block(*n))
                    .ok_or_else(|| {
                        invalid("blocksize must be a power of two from 512 through 65536")
                    })?;
                if cmd.block_size.replace(n).is_some() {
                    return Err(invalid("duplicate PhotoRec blocksize"));
                }
                cmd.grid(n);
                words = rest;
            }
            n if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
                let slot = n
                    .parse()
                    .map_err(|_| invalid("PhotoRec partition number overflow"))?;
                if cmd.partition.replace(slot).is_some() {
                    return Err(invalid("choose only one PhotoRec partition"));
                }
            }
            _ => return Err(invalid(format!("unexpected PhotoRec token {word:?}"))),
        }
    }
    cmd.options.ext_selection = match (groups.is_empty(), inodes.is_empty()) {
        (true, true) => None,
        (false, true) => Some(ExtSelection::Groups(groups.into_iter().collect())),
        (true, false) => Some(ExtSelection::Inodes(inodes.into_iter().collect())),
        (false, false) => return Err(invalid("choose either ext2_group or ext2_inode")),
    };
    match (cmd.scheme.as_deref(), cmd.partition) {
        (Some("none"), None | Some(255)) => (),
        (Some("none"), _) => return Err(invalid("partition_none requires a whole image")),
        (Some("sun") | None, Some(0)) => (),
        (_, Some(0)) => return Err(invalid("specify a valid partition number")),
        _ => (),
    }
    // Preserve the native combined key for defaults and existing replays.
    // A single registration needs a distinct filter even for saved sessions.
    if enabled.remove("DB") {
        if !enabled.contains("db") {
            enabled.insert("+DB");
        }
    } else if enabled.remove("db") {
        enabled.insert("+db");
    }
    // An empty Rescue filter means all formats, so never pass an empty set.
    if enabled.is_empty() {
        return Err(invalid("PhotoRec command disables all recovery formats"));
    }
    cmd.options.formats = enabled.into_iter().map(String::from).collect();
    cmd.options.unallocated = space.unwrap_or(false);
    search(&tokens[index + 1..], &mut cmd)?;
    let (threads, chunk) = (cmd.options.threads, cmd.options.chunk_size);
    cmd.with_scan_buffers(threads, chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_follow_registration_defaults_and_order() {
        let defaults = parse("search").unwrap().options;
        assert!(!defaults.mode_ext2);
        assert_eq!(defaults.formats.len(), 330);
        assert!(!defaults.formats.contains(&"ts".into()));
        assert!(defaults.formats.contains(&"mp4".into()));
        let all = parse("fileopt,everything,enable,search").unwrap().options;
        assert_eq!(all.formats.len(), 342);
        crate::catalog::signatures(&all).unwrap();
        let selected = parse("partition_none,fileopt,everything,disable,mov,enable,tx?,enable,fileopt,mov,disable,mov/mdat,enable,search").unwrap();
        assert_eq!(selected.options.formats, ["fasttxt", "mdat"]);
        assert_eq!(selected.partition, None);
    }

    #[test]
    fn database_disables_preserve_other_defaults() {
        for (disabled, enabled) in [("db", "+DB"), ("DB", "+db")] {
            let cmd = parse(&format!("fileopt,{disabled},disable,search")).unwrap();
            assert_eq!(cmd.options.formats.len(), 330);
            assert!(cmd.options.formats.iter().any(|key| key == enabled));
            assert!(!cmd.options.formats.iter().any(|key| key == "db"));
        }
        let both = parse("fileopt,everything,disable,db,enable,DB,enable,search").unwrap();
        assert_eq!(both.options.formats, ["db"]);
        assert!(parse("fileopt,everything,disable,DB,enable,DB,disable,search").is_err());
    }

    #[test]
    fn custom_needs_an_external_path() {
        let script = "fileopt,everything,disable,custom,enable,search";
        assert!(parse(script).is_err());
        let path = Some(PathBuf::from("example.sig"));
        let cmd = parse_with_signatures(script, path.clone()).unwrap();
        assert_eq!(cmd.options.signature_file, path);
        assert_eq!(cmd.options.formats, ["custom"]);
    }

    #[test]
    fn table_slot_and_scope() {
        assert_eq!(parse("partition_gpt,search").unwrap().partition, None);
        assert_eq!(
            parse("partition_gpt,255,search").unwrap().partition,
            Some(255)
        );
        for (name, scheme, n) in [
            ("i386", "mbr", 5),
            ("mac", "apm", 2),
            ("gpt", "gpt", 17),
            ("sun", "sun", 0),
            ("humax", "humax", 1),
            ("xbox", "xbox", 1),
        ] {
            let script = format!(
                "partition_{name},{n},freespace,options,paranoid_bf,keep_corrupted_file,\
                 blocksize,4096,search"
            );
            let cmd = parse(&script).unwrap();
            assert_eq!(cmd.scheme.as_deref(), Some(scheme));
            assert_eq!(cmd.partition, Some(n));
            assert_eq!(cmd.block_size, Some(4096));
            assert!(cmd.options.unallocated && cmd.options.fragments && cmd.options.partial);
            assert_eq!(cmd.options.fragment_block_size, 4096);
        }
        assert!(
            !parse("partition_none,255,whole,search")
                .unwrap()
                .options
                .unallocated
        );
        assert!(parse("1,free,search").unwrap().options.unallocated);
    }

    #[test]
    fn repeated_ext_selectors_form_a_sorted_set() {
        let cmd = parse("partition_gpt,3,ext2_group,8,wholespace,ext2_group,0,ext2_group,8,search")
            .unwrap();
        assert_eq!(cmd.partition, Some(3));
        assert!(cmd.options.mode_ext2);
        assert_eq!(
            cmd.options.ext_selection,
            Some(ExtSelection::Groups(vec![0, 8]))
        );
        let cmd = parse("ext2_inode,11,ext2_inode,1,freespace,search").unwrap();
        assert!(cmd.options.unallocated && cmd.options.mode_ext2);
        assert_eq!(
            cmd.options.ext_selection,
            Some(ExtSelection::Inodes(vec![1, 11]))
        );
    }

    #[test]
    fn paranoid_modes_are_mutually_exclusive_and_last_wins() {
        for (script, blocks, fragments) in [
            ("search", false, false),
            ("options,paranoid_no,search", true, false),
            ("options,paranoid_bf,paranoid_no,search", true, false),
            (
                "options,paranoid_no,options,paranoid_bf,search",
                false,
                true,
            ),
            ("options,expert,paranoid_no,paranoid,search", false, false),
        ] {
            let opts = parse(script).unwrap().options;
            assert_eq!((opts.paranoid_no, opts.fragments), (blocks, fragments));
            assert!(!opts.photorec_compat && !opts.partial);
        }
    }

    #[test]
    fn lowmem_caps_only_the_scanner_and_preserves_smaller_buffers() {
        let cmd =
            parse("options,paranoid_bf,expert,lowmem,options,keep_corrupted_file,search").unwrap();
        assert!(cmd.expert && cmd.lowmem && cmd.options.fragments && cmd.options.partial);
        assert_eq!(
            (cmd.options.threads, cmd.options.chunk_size),
            (1, LOWMEM_CHUNK)
        );
        let opts = cmd.clone().with_scan_buffers(32, 16 << 20).unwrap().options;
        assert_eq!((opts.threads, opts.chunk_size), (1, LOWMEM_CHUNK));
        let opts = cmd.clone().with_scan_buffers(2, 2047).unwrap().options;
        assert_eq!((opts.threads, opts.chunk_size), (1, 2047));
        for (threads, size) in [(0, 2047), (33, 2047), (2, 0)] {
            assert!(cmd.clone().with_scan_buffers(threads, size).is_err());
        }
        let opts = parse("search")
            .unwrap()
            .with_scan_buffers(2, 3 << 20)
            .unwrap()
            .options;
        assert_eq!((opts.threads, opts.chunk_size), (2, 3 << 20));
    }

    #[test]
    fn sector_units_and_direct_pass_are_independent_of_blocksize() {
        let cmd = parse("partition_i386,geometry,H,8,S,32,C,100,N,4096,2,blocksize,1024,options,mode_ext2,search,status=ext2_off,65").unwrap();
        assert_eq!(cmd.partition, Some(2));
        assert_eq!(
            cmd.geometry,
            Geometry {
                heads: Some(8),
                sectors: Some(32),
                cylinders: Some(100),
                sector_size: Some(4096),
            }
        );
        assert_eq!(cmd.block_size, Some(1024));
        assert_eq!(cmd.start_sector, Some(65));
        assert!(cmd.direct_pass && !cmd.options.mode_ext2);
        let cmd = parse("search,status=ext2_on").unwrap();
        assert!(cmd.direct_pass && cmd.options.mode_ext2);
        assert_eq!(cmd.start_sector, None);
    }

    #[test]
    fn reject_incomplete_ambiguous_or_unsupported_scripts() {
        for script in [
            "",
            "search,",
            "partition_none",
            "inter,search",
            "partition_none,1,search",
            "partition_i386,0,search",
            "1,2,search",
            "1,partition_gpt,search",
            "4294967296,search",
            "fileopt,everything,disable,search",
            "fileopt,unknown,enable,search",
            "fileopt,Db,disable,search",
            "fileopt,png,search",
            "fileopt,search",
            "fileopt,png,enable,foo,search",
            "paranoid_no,search",
            "options,paranoid_none,search",
            "options,lowmem_no,search",
            "options,expert_no,search",
            "geometry,search",
            "geometry,H,search",
            "geometry,N,+512,search",
            "geometry,N,256,search",
            "geometry,H,0,search",
            "geometry,H,256,search",
            "geometry,C,0,search",
            "geometry,S,0,search",
            "geometry,C,4294967296,search",
            "geometry,S,63,S,16,search",
            "geometry,H,4,geometry,S,64,search",
            "geometry,n,512,search",
            "search,0",
            "search,+1",
            "search,status=ext2_on,-1",
            "search,status=ext2_off,1,2",
            "search,status=ext2_off,",
            "search,status=ext2_off,1,inter",
            "search,status=ext2_on_bf,1",
            "search,status=ext2_off_save_everything_extra,1",
            "search,status=unformat,1",
            "ext2_group,0,search,status=unformat",
            "search,status=unformat,search",
            "search,status=find_offset_extra",
            "search,18446744073709551616",
            "blocksize,512,search,+1",
            "blocksize,512,freespace,search,0",
            "blocksize,512,ext2_group,1,search,4",
            "ext2_inode,3,search,status=ext2_on,4",
            "blocksize,search",
            "blocksize,512,blocksize,512,search",
            "blocksize,513,search",
            "blocksize,+512,search",
            "blocksize,131072,search",
            "ext2_group,search",
            "ext2_inode,search",
            "ext2_group,,search",
            "ext2_group,+1,search",
            "ext2_group,-1,search",
            "ext2_inode,0,search",
            "ext2_inode,4294967296,search",
            "ext2_group,4294967296,search",
            "ext2_group,1,ext2_inode,3,search",
            "ext2_inode,3,ext2_group,1,search",
            "whole,free,search",
            "search,search",
            ",search",
            "\nsearch",
            "/tmp/test.sig,search",
            "fileopt,../png,enable,search",
        ] {
            assert_eq!(
                parse(script).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{script}"
            );
        }
        assert!(parse(&"x".repeat(65537)).is_err());
    }
}
