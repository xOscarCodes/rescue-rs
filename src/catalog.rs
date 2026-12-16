use crate::*;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Rule {
    key: String,
    offset: usize,
    hex: String,
    description: String,
}

fn registry(extended: bool) -> (BTreeMap<String, Format>, Vec<Signature>) {
    let mut sigs = formats::signatures();
    sigs.extend(extra::signatures());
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
                _ => extra::description(&s.key).unwrap_or(&s.key),
            }
            .to_string(),
            structured: true,
        });
    }
    if extended {
        let rules: Vec<Rule> = serde_json::from_str(include_str!("signatures.json"))
            .expect("checked-in signature catalogue");
        for r in rules {
            let key = r.key;
            if list.get(&key).is_some_and(|f| f.structured) {
                continue;
            }
            let magic: Vec<u8> = r
                .hex
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
                .collect();
            if sigs
                .iter()
                .any(|s| s.structured && s.offset == r.offset && magic.starts_with(&s.magic))
            {
                continue;
            }
            list.entry(key.clone()).or_insert(Format {
                extension: key.clone(),
                description: r.description,
                structured: false,
            });
            sigs.push(Signature {
                key,
                offset: r.offset,
                magic,
                structured: false,
            });
        }
    }
    (list, sigs)
}
pub(crate) fn list(extended: bool) -> Vec<Format> {
    registry(extended).0.into_values().collect()
}
pub(crate) fn signatures(opts: &Options) -> io::Result<Vec<Signature>> {
    let (mut list, mut sigs) = registry(opts.extended);
    if let Some(path) = &opts.signature_file {
        for rule in custom::load(path)? {
            if list.get(&rule.key).is_some_and(|f| f.structured) {
                return Err(invalid(format!(
                    "custom signature name {} conflicts with a structured parser",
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
    for key in &opts.formats {
        if !list.contains_key(key) {
            return Err(invalid(format!(
                "unknown or disabled format '{key}', see 'rescue formats'"
            )));
        }
    }
    if !opts.formats.is_empty() {
        sigs.retain(|s| opts.formats.contains(&s.key))
    }
    Ok(sigs)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_in_rules() {
        let (list, sigs) = registry(true);
        assert!(list.len() > 175);
        for s in sigs {
            assert!(s.key.bytes().all(|c| c.is_ascii_alphanumeric()));
            assert!(!s.magic.is_empty() && s.offset + s.magic.len() <= 65535);
            assert!(s.structured || s.magic.len() >= 6);
        }
    }
}
