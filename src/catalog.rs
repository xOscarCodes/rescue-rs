use crate::*;
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(Deserialize)]
struct Rule {
    key: String,
    offset: usize,
    hex: String,
    description: String,
    recover: bool,
}

type Registry = (BTreeMap<String, Format>, Vec<Signature>);

fn registry(extended: bool) -> Registry {
    use std::sync::OnceLock;
    static CATALOGS: [OnceLock<Registry>; 2] = [OnceLock::new(), OnceLock::new()];
    CATALOGS[extended as usize]
        .get_or_init(|| build(extended))
        .clone()
}

fn build(extended: bool) -> Registry {
    let mut sigs = formats::signatures();
    sigs.extend(extra::signatures());
    sigs.extend(media::signatures());
    sigs.extend(
        translated::signatures()
            .into_iter()
            .filter(|s| extended || !matches!(s.key.as_str(), "msa" | "fds" | "nes")),
    );
    if extended {
        sigs.extend(variants::signatures());
    }
    let mut list = BTreeMap::new();
    for s in &sigs {
        list.entry(s.key.clone()).or_insert_with(|| Format {
            extension: s.key.clone(),
            description: match s.key.as_str() {
                "jpg" => "JPEG image",
                "png" => "Portable Network Graphics",
                "gif" => "Graphics Interchange Format",
                "zip" => "ZIP archive and ZIP-based documents",
                "pdf" => "Portable Document Format",
                "riff" => "RIFF media (WAV, AVI, WebP)",
                "mp4" => "ISO base media (MP4, MOV)",
                "bmp" => "Windows bitmap",
                "sqlite" => "SQLite database",
                "7z" => "7-Zip archive",
                "tar" => "Tape archive",
                "gz" => "gzip stream",
                _ => extra::description(&s.key)
                    .or_else(|| media::description(&s.key))
                    .or_else(|| translated::description(&s.key))
                    .unwrap_or(&s.key),
            }
            .to_string(),
            structured: true,
        });
    }
    let rules: Vec<Rule> = serde_json::from_str(include_str!("signatures.json"))
        .expect("checked-in PhotoRec registration inventory");
    let native: std::collections::BTreeSet<_> = list.keys().cloned().collect();
    for r in rules {
        let key = r.key;
        if !r.recover || native.contains(&key) || matches!(key.as_str(), "msa" | "fds" | "nes") {
            continue;
        }
        let exact = matches!(
            key.as_str(),
            "ace"
                | "axx"
                | "bac"
                | "bz2"
                | "class"
                | "jks"
                | "lzh"
                | "lzo"
                | "torrent"
                | "jsonlz4"
                | "xm"
                | "x4a"
                | "wdp"
                | "bvr"
                | "che"
                | "crw"
                | "dad"
                | "dv"
                | "fits"
                | "hdf"
                | "idx"
                | "indd"
                | "mig"
                | "mlv"
                | "mxf"
                | "nk2"
                | "pdb"
                | "snag"
                | "spf"
                | "vault"
        );
        if !extended && !exact {
            continue;
        }
        let magic = r
            .hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect();
        list.entry(key.clone()).or_insert_with(|| Format {
            extension: key.clone(),
            description: if r.description.is_empty() {
                key.clone()
            } else {
                r.description
            },
            structured: exact || matches!(key.as_str(), "dbf" | "ext2" | "fat" | "gsm" | "mdat"),
        });
        // All built-ins have a callback, including those whose end must
        // be estimated. User .sig rules alone bypass callbacks.
        sigs.push(Signature {
            key,
            offset: r.offset,
            magic,
            structured: true,
        });
    }
    let mut catalog = (list, sigs);
    if extended {
        catalog.1.extend(boundaries::extra());
        add_tga(&mut catalog);
    }
    catalog
}

fn add_tga((list, sigs): &mut Registry) {
    list.insert(
        "tga".into(),
        Format {
            extension: "tga".into(),
            description: "TGA 2.0 image with a validated footer".into(),
            structured: true,
        },
    );
    sigs.extend(tga::signatures());
}

pub(crate) fn list(extended: bool) -> Vec<Format> {
    registry(extended).0.into_values().collect()
}
pub(crate) fn signatures(opts: &Options) -> io::Result<Vec<Signature>> {
    let mut signatures = select(opts, registry(opts.extended || opts.photorec_compat))?;
    if (opts.photorec_compat || opts.paranoid_no)
        && signatures.iter().any(|s| s.structured && s.key == "ogg")
    {
        // The compatibility reader can also recover streams missing the BOS page.
        signatures.push(Signature {
            key: "ogg".into(),
            offset: 0,
            magic: b"OggS\0".to_vec(),
            structured: true,
        });
    }
    Ok(signatures)
}

pub(crate) fn identify_signatures(opts: &Options) -> io::Result<Vec<Signature>> {
    // Identification already knows the file starts at byte zero.
    let mut catalog = registry(opts.extended);
    if !opts.extended {
        add_tga(&mut catalog);
    }
    select(opts, catalog)
}

// Keep the built-in order. For custom rules, file_sig.c chooses the earliest
// offset, then the longest matching prefix there. Stable sorting keeps the
// first definition when two patterns are identical.
pub(crate) fn priority(s: &Signature) -> (Option<usize>, Reverse<usize>) {
    ((!s.structured).then_some(s.offset), Reverse(s.magic.len()))
}

fn select(opts: &Options, (mut list, mut sigs): Registry) -> io::Result<Vec<Signature>> {
    // A custom rule can be named db in a non-extended registry, but it
    // must never enable the case-sensitive built-in registration aliases.
    let builtin_db = list.contains_key("db");
    if let Some(path) = &opts.signature_file {
        let builtin: std::collections::BTreeSet<_> = list.keys().cloned().collect();
        for rule in custom::load(path)? {
            if builtin.contains(&rule.key) {
                return Err(invalid(format!(
                    "custom signature name {} conflicts with a built-in parser",
                    rule.key
                )));
            }
            list.entry(rule.key.clone()).or_insert_with(|| Format {
                extension: rule.key.clone(),
                description: "Custom signature".into(),
                structured: false,
            });
            sigs.push(rule);
        }
    }
    // PhotoRec's "custom" family selects the entire explicit signature file.
    // Preserve the narrower meaning for existing rules literally named custom.
    let all_custom = opts.signature_file.is_some()
        && !list.contains_key("custom")
        && opts.formats.iter().any(|key| key == "custom");
    let mut upper_db = false;
    let mut berkeley = false;
    for key in &opts.formats {
        match key.as_str() {
            "custom" if all_custom => (),
            "+DB" if builtin_db => upper_db = true,
            "+db" if builtin_db => berkeley = true,
            _ if list.contains_key(key) => (),
            _ => {
                return Err(invalid(format!(
                    "unknown or disabled format '{key}', see 'rescue formats'"
                )));
            }
        }
    }
    if !opts.formats.is_empty() {
        sigs.retain_mut(|s| {
            if (all_custom && !s.structured) || opts.formats.contains(&s.key) {
                return true;
            }
            // Split before building the scanner and fingerprinting its rules.
            // The byte-zero header has its own suffix and no Berkeley page check.
            match (s.key.as_str(), s.offset) {
                ("db", 0) if upper_db => {
                    s.key = "DB".into();
                    true
                }
                ("db", 12) => berkeley,
                _ => false,
            }
        });
    }
    Ok(sigs)
}
// Preserve the upstream spelling without changing selector names. Several
// different families share a case-folded selector, including DB and db.
pub(crate) fn upstream_suffix(sig: &Signature, extension: &mut String) {
    match (sig.key.as_str(), extension.as_str()) {
        ("db", "db") if sig.offset == 0 => *extension = "DB".into(),
        ("cp", "cp") => *extension = "cp_".into(),
        ("dsstore", "dsstore") => *extension = "DS_Store".into(),
        ("fasttxt", "seenezsst") => *extension = "SeeNezSST".into(),
        ("myi", "myi") => *extension = "MYI".into(),
        _ => (),
    }
}

pub(crate) fn probe(s: &Signature, v: &View<'_>) -> io::Result<Option<Extent>> {
    if boundaries::supplemental(s) {
        return boundaries::measure(s, v, None);
    }
    let result = initial(s, v)?;
    // GP6 compressors differ in the bytes following the BCFZ header.
    // Only accept other encodings after parsing the complete BCFS stream.
    if (s.key == "gpx" && result.is_none())
        || result
            .as_ref()
            .is_some_and(|e| e.integrity == Integrity::Estimated)
    {
        boundaries::measure(s, v, result)
    } else {
        Ok(result)
    }
}
fn initial(s: &Signature, v: &View<'_>) -> io::Result<Option<Extent>> {
    if s.key == "tga" {
        return Ok(tga::size(v)?.map(|size| Extent {
            size,
            extension: s.key.clone(),
            integrity: Integrity::Structural,
        }));
    }
    if variants::handles(s) {
        return variants::probe(s, v);
    }
    let key = s.key.as_str();
    if matches!(
        key,
        "jpg"
            | "png"
            | "gif"
            | "zip"
            | "pdf"
            | "riff"
            | "mp4"
            | "bmp"
            | "sqlite"
            | "7z"
            | "tar"
            | "gz"
    ) || extra::description(key).is_some()
        || media::description(key).is_some()
        || translated::description(key).is_some()
    {
        return extra::probe(key, v);
    }
    if matches!(
        key,
        "3dm"
            | "ado"
            | "afdesign"
            | "ahn"
            | "amd"
            | "ari"
            | "cdt"
            | "cow"
            | "dar"
            | "dbn"
            | "ddf"
            | "dmp"
            | "ds2"
            | "dsstore"
            | "dss"
            | "dump"
            | "dvr"
            | "edb"
            | "exs"
            | "fdb"
            | "fob"
            | "gho"
            | "gpx"
            | "hds"
            | "ibd"
            | "it"
            | "ldf"
            | "luks"
            | "mat"
            | "maxis"
            | "mcd"
            | "mdf"
            | "mk5"
            | "myi"
            | "nd2"
            | "nds"
            | "nsf"
            | "prd"
            | "ptb"
            | "pzh"
            | "qdf"
            | "reg"
            | "rvl"
            | "steuer2014"
            | "v2i"
            | "vmdk"
            | "wdp"
            | "wld"
            | "x3f"
            | "x4a"
            | "xcf"
            | "xfs"
            | "xm"
            | "xv"
            | "z2d"
            | "zpr"
    ) {
        return technical::probe(key, v);
    }
    if matches!(
        key,
        "ace"
            | "axx"
            | "bac"
            | "bfa"
            | "bz2"
            | "class"
            | "exe"
            | "gpg"
            | "jks"
            | "lzh"
            | "lz"
            | "lzo"
            | "rpm"
            | "torrent"
            | "xar"
            | "jsonlz4"
            | "plist"
            | "prc"
            | "pyc"
    ) {
        return archive::probe(key, v);
    }
    if matches!(
        key,
        "bvr"
            | "che"
            | "crw"
            | "dad"
            | "dovecot"
            | "dv"
            | "fh5"
            | "fits"
            | "fp7"
            | "hdf"
            | "idx"
            | "indd"
            | "mig"
            | "mlv"
            | "mdat"
            | "mxf"
            | "nk2"
            | "orf"
            | "pct"
            | "pdb"
            | "r3d"
            | "rw2"
            | "snag"
            | "spf"
            | "tib"
            | "vault"
            | "win"
    ) {
        return remain::probe(key, v);
    }
    if matches!(
        key,
        "dbf" | "ecryptfs" | "ext2" | "fat" | "gsm" | "snz" | "fasttxt" | "txt" | "xml"
    ) {
        return textvol::probe(key, v);
    }
    headers::probe(s, v)
}
pub(crate) fn prefilter(key: &str, prefix: &[u8]) -> bool {
    if key == "tga" {
        return tga::prefilter(prefix);
    }
    remain::prefilter(key, prefix) && textvol::prefilter(key, prefix)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_db_cannot_enable_builtin_database_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("custom.sig");
        std::fs::write(&path, "DB 0 0x1234").unwrap();
        let mut opts = Options {
            signature_file: Some(path),
            formats: vec!["db".into()],
            ..Options::default()
        };
        assert!(!signatures(&opts).unwrap()[0].structured);
        for alias in ["+db", "+DB"] {
            opts.formats = vec![alias.into()];
            assert!(signatures(&opts).is_err());
        }
        opts.extended = true;
        assert!(signatures(&opts).is_err());
    }

    #[test]
    fn tga_is_extended_for_scanning_and_always_available_for_identification() {
        let mut opts = Options {
            formats: vec!["tga".into()],
            ..Options::default()
        };
        assert!(signatures(&opts).is_err());
        assert!(!registry(false).0.contains_key("tga"));
        assert!(registry(true).0["tga"].structured);
        for extended in [false, true] {
            opts.extended = extended;
            let ids = identify_signatures(&opts).unwrap();
            assert_eq!(ids.len(), 4);
            if extended {
                assert_eq!(signatures(&opts).unwrap().len(), 4);
            }
            for (s, kind) in ids.iter().zip([2, 3, 10, 11]) {
                assert_eq!(s.key, "tga");
                assert!(s.structured);
                assert_eq!(s.offset, 1);
                assert_eq!(s.magic, [0, kind, 0, 0, 0, 0, 0]);
            }
        }
    }

    #[test]
    fn checked_in_rules() {
        let (list, sigs) = registry(true);
        assert!(list.len() >= 342);
        let inventory: Vec<Rule> = serde_json::from_str(include_str!("signatures.json")).unwrap();
        assert_eq!(inventory.len(), 790);
        for rule in inventory.into_iter().filter(|r| r.recover) {
            assert!(list.contains_key(&rule.key), "missing family {}", rule.key);
        }
        for s in sigs {
            assert!(s.key.bytes().all(|c| c.is_ascii_alphanumeric()));
            assert!(!s.magic.is_empty() && s.offset + s.magic.len() <= 65535);
            assert!(s.structured || s.magic.len() >= 6);
        }
    }
}
