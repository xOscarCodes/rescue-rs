//! Parse PhotoRec recovery commands without opening an image or an output path.
use crate::{Options, fragments, invalid};
use serde::Deserialize;
use std::{collections::BTreeSet, io, path::PathBuf, sync::OnceLock};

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
}

impl Command {
    /// Resolve the requested table slot on the named, stable image. Restrict
    /// subsequent scanning to that range. A missing explicit slot is an error.
    pub fn resolve(
        mut self,
        image: &std::path::Path,
        sector: u32,
        cancel: &crate::Cancel,
    ) -> io::Result<Options> {
        let scheme = crate::disk::Architecture::from_name(self.scheme.as_deref())?;
        let p = match self.partition {
            Some(n) => crate::disk::select_partition(image, sector, scheme, n, cancel)?,
            None => crate::disk::default_partition(image, sector, scheme, cancel)?,
        };
        self.options.offset = p.offset;
        self.options.length = Some(p.size);
        // An unrestricted ext scan can still use the primary superblock
        // for its allocation unit. Reading group zero does not select it.
        let infer_ext = self.options.mode_ext2
            && self.block_size.is_none()
            && matches!(p.filesystem.as_deref(), Some("ext2" | "ext3" | "ext4"));
        if self.options.ext_selection.is_some() || infer_ext {
            let (groups, inodes) = self
                .options
                .ext_selection
                .as_ref()
                .map_or((&[0u64][..], &[][..]), ExtSelection::targets);
            let ranges = crate::ext::target_ranges_in(
                &crate::source::Snapshot::open(image)?,
                p.offset,
                Some(p.size),
                groups,
                inodes,
                cancel,
            )?;
            if self.block_size.is_none() {
                let size = ranges[0].block_size;
                self.options.alignment = Some(size as u32);
                self.options.fragment_block_size = size;
            }
        }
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

fn options(words: &mut &[&str], opts: &mut Options) -> io::Result<()> {
    let before = words.len();
    while let Some((&option, rest)) = words.split_first() {
        match option {
            "keep_corrupted_file" => opts.partial = true,
            "keep_corrupted_file_no" => opts.partial = false,
            "mode_ext2" => opts.mode_ext2 = true,
            "paranoid_bf" => opts.fragments = true,
            "paranoid" => opts.fragments = false,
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
    let Some((&"search", mut words)) = tokens.split_last() else {
        return Err(invalid("PhotoRec command must end in search"));
    };
    let mut cmd = Command {
        options: Options {
            extended: true,
            signature_file,
            ..Options::default()
        },
        scheme: None,
        partition: None,
        block_size: None,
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
            "options" => options(&mut words, &mut cmd.options)?,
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
                cmd.options.alignment = Some(n as u32);
                cmd.options.fragment_block_size = n;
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
    if enabled.remove("DB") != enabled.contains("db") {
        return Err(invalid(
            "Rescue combines DB and db. Set both to the same state",
        ));
    }
    // An empty Rescue filter means all formats, so never pass an empty set.
    if enabled.is_empty() {
        return Err(invalid("PhotoRec command disables all recovery formats"));
    }
    cmd.options.formats = enabled.into_iter().map(String::from).collect();
    cmd.options.unallocated = space.unwrap_or(false);
    Ok(cmd)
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
            "fileopt,db,disable,search",
            "fileopt,png,search",
            "fileopt,search",
            "fileopt,png,enable,foo,search",
            "options,paranoid_no,search",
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
