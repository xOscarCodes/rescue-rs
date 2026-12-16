//! Client-supplied paths are relative to stable, operator-owned roots.
//! Do not allow a client to configure roots, follow links or name devices.
use super::*;
use std::fs;

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

fn component(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && name.len() <= 255
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !name.contains(char::is_control)
        && !matches!(
            base.as_str(),
            "NUL" | "AUX" | "CON" | "PRN" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            base.strip_prefix(p).is_some_and(|n| {
                n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
            })
        })
}

fn root(dir: &Path) -> io::Result<PathBuf> {
    let p = fs::canonicalize(dir)?;
    if p.parent().is_none() || !p.is_dir() {
        return Err(io::Error::other(
            "choose a dedicated existing directory, not a filesystem root",
        ));
    }
    Ok(p)
}

impl Roots {
    pub(super) fn new(args: Config) -> io::Result<Self> {
        let source = root(&args.source_root)?;
        let output = args.output_root.as_deref().map(root).transpose()?;
        if let Some(output) = &output {
            // Compare canonical component prefixes, also on case-insensitive volumes.
            let a = PathBuf::from(source.to_string_lossy().to_lowercase());
            let b = PathBuf::from(output.to_string_lossy().to_lowercase());
            if a.starts_with(&b) || b.starts_with(&a) {
                return Err(io::Error::other(
                    "source and output directories must be separate and non-nested",
                ));
            }
        }
        let mut devices = Vec::new();
        if !args.allow_device.is_empty() {
            let available = rescue::devices::list(&Cancel::default())?;
            for path in &args.allow_device {
                let disk = available
                    .iter()
                    .find(|d| d.path.as_os_str() == path.as_os_str())
                    .ok_or_else(|| {
                        io::Error::other("device permission requires an exact advertised disk path")
                    })?;
                if !devices.contains(disk) {
                    devices.push(disk.clone());
                }
            }
        }
        Ok(Self {
            devices,
            source,
            output,
            writes: args.allow_writes,
        })
    }
    pub(super) fn resolve(&self, name: &str, mode: Mode, resume: bool) -> Result<PathBuf, String> {
        let (root, relative) = if matches!(mode, Mode::Output) {
            if !self.writes {
                return Err("writes are disabled".into());
            }
            (
                self.output.as_ref(),
                name.strip_prefix("@output/").unwrap_or(name),
            )
        } else if name == "@source" {
            (Some(&self.source), "")
        } else if name == "@output" {
            (self.output.as_ref(), "")
        } else if let Some(rest) = name.strip_prefix("@output/") {
            (self.output.as_ref(), rest)
        } else {
            (Some(&self.source), name)
        };
        let root = root.ok_or("no output root configured")?;
        if relative.len() > 4096 {
            return Err("path too long".into());
        }
        if relative.is_empty() && matches!(mode, Mode::List | Mode::Directory | Mode::Input) {
            return Ok(root.to_owned());
        }
        let mut path = root.clone();
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            if !component(part) {
                return Err("use a relative path with safe names and forward slashes".into());
            }
            path.push(part);
            let last = parts.peek().is_none();
            let existing = path.symlink_metadata();
            if last && matches!(mode, Mode::Output) && !resume {
                return match existing {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path),
                    _ => Err("output must be a new path".into()),
                };
            }
            let m = existing.map_err(|_| "missing or inaccessible path")?;
            if linked(&m)
                || if last && matches!(mode, Mode::Input) {
                    !m.is_file() && !m.is_dir()
                } else if last && matches!(mode, Mode::File) {
                    !m.is_file()
                } else {
                    !m.is_dir()
                }
            {
                return Err("unexpected path type, links and devices are forbidden".into());
            }
            if !path
                .canonicalize()
                .map_err(|_| "unresolvable path")?
                .starts_with(root)
            {
                return Err("path outside configured directory".into());
            }
        }
        Ok(path)
    }

    pub(super) fn list(&self, name: &str, skip: usize, limit: usize) -> Result<Value, String> {
        let parent = self.resolve(name, Mode::List, false)?;
        let entries = fs::read_dir(parent).map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        let mut next = None;
        let mut encoded = 0;
        for (index, entry) in entries.enumerate().skip(skip) {
            if rows.len() == limit {
                next = Some(index);
                break;
            }
            let item = entry.map_err(|e| e.to_string())?;
            let Ok(label) = item.file_name().into_string() else {
                continue;
            };
            if !component(&label)
                || ((name.is_empty() || name == "@source")
                    && matches!(label.as_str(), "@output" | "@source"))
            {
                continue;
            }
            let Ok(m) = item.path().symlink_metadata() else {
                continue;
            };
            if linked(&m) || (!m.is_dir() && !m.is_file()) {
                continue;
            }
            let row =
                json!({"name":label,"directory":m.is_dir(),"size":m.is_file().then_some(m.len())});
            encoded += row.to_string().len() + 1;
            if encoded > 32 << 10 {
                next = Some(index);
                break;
            }
            rows.push(row);
        }
        Ok(
            json!({"entries":rows,"next_offset":next,"writes":self.writes,"output_configured":self.output.is_some()}),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Input,
    File,
    Directory,
    List,
    Output,
}
