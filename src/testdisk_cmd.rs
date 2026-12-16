//! Parse one TestDisk /cmd operation without accessing an image or destination.
mod execute;
mod headers;
mod image;
mod repair;
mod selection;
mod superblock;
mod table;
use crate::invalid;
pub use execute::{Event, Report};
pub use headers::{Header, HeaderReport};
pub use image::ImageReport;
pub use repair::{Repair, RepairReport};
pub use selection::Selection;
use serde::Serialize;
use std::io;
pub use superblock::SuperblockHit;
pub use table::{TableChange, TableReport};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Command {
    /// Canonical table name, or automatic detection if absent.
    pub scheme: Option<String>,
    /// Original table slot, or 255 to explicitly select a temporary addition.
    pub partition: Option<u32>,
    /// An optional, single-use partition or type hint for Advanced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    pub geometry: Geometry,
    pub operation: Operation,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Geometry {
    pub cylinders: Option<u32>,
    pub heads: Option<u32>,
    pub sectors: Option<u32>,
    pub sector_size: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Operation {
    /// Display a temporary Advanced selection without exporting any data.
    Preview,
    Analyse {
        deep: bool,
        backup: bool,
    },
    /// Explicit whole-image copy with a table or bootstrap change.
    Table {
        change: TableChange,
    },
    List {
        recursive: bool,
        fullpathname: bool,
        filecopy: bool,
    },
    /// Enter the boot menu before listing. Use a validated backup in
    /// memory if the primary FAT32 or NTFS boot record is unusable.
    BootList {
        recursive: bool,
        fullpathname: bool,
        filecopy: bool,
    },
    Undelete {
        allundelete: bool,
    },
    Copy,
    /// Restore metadata in a fresh, full-size raw copy.
    Repair {
        repair: Repair,
    },
    Boot {
        dump: bool,
    },
    Superblock {
        dump: bool,
    },
}

fn decimal(token: &str) -> io::Result<u32> {
    if !token.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("expected an unsigned decimal command argument"));
    }
    token
        .parse()
        .map_err(|_| invalid("invalid or oversized command number"))
}

pub(crate) fn geometry(words: &mut &[&str]) -> io::Result<Geometry> {
    let mut result = Geometry::default();
    while let [key @ ("C" | "H" | "S" | "N"), value, rest @ ..] = *words {
        let n = decimal(value)?;
        let field = match *key {
            "C" if n > 0 => &mut result.cylinders,
            "H" if (1..=255).contains(&n) => &mut result.heads,
            "S" if n > 0 => &mut result.sectors,
            "N" if matches!(n, 512 | 1024 | 2048 | 4096) => &mut result.sector_size,
            _ => return Err(invalid("unsupported geometry value")),
        };
        if field.replace(n).is_some() {
            return Err(invalid("duplicate geometry field"));
        }
        *words = rest;
    }
    if result == Geometry::default() {
        return Err(invalid("geometry requires C, H, S or N and a value"));
    }
    Ok(result)
}

fn advanced(words: &[&str]) -> io::Result<Operation> {
    let mut recursive = false;
    let mut fullpathname = false;
    let mut filecopy = false;
    let flags = match words {
        ["copy"] => return Ok(Operation::Copy),
        ["boot"] | ["boot", "dump"] => {
            return Ok(Operation::Boot {
                dump: words.len() == 2,
            });
        }
        ["superblock"] | ["superblock", "dump"] => {
            return Ok(Operation::Superblock {
                dump: words.len() == 2,
            });
        }
        ["boot", "list", flags @ ..] => flags,
        ["boot" | "superblock", ..] => {
            return Ok(Operation::Repair {
                repair: Repair::parse(words)?,
            });
        }
        ["undelete"] | ["undelete", "allundelete"] => {
            return Ok(Operation::Undelete {
                allundelete: words.len() == 2,
            });
        }
        ["list", flags @ ..] => flags,
        _ => {
            return Err(invalid(
                "expected boot, superblock, copy, list or undelete with supported options",
            ));
        }
    };
    for flag in flags {
        match *flag {
            "recursive" => recursive = true,
            "fullpathname" => fullpathname = true,
            "filecopy" => filecopy = true,
            _ => return Err(invalid("unsupported TestDisk list option")),
        }
    }
    Ok(if words[0] == "boot" {
        Operation::BootList {
            recursive,
            fullpathname,
            filecopy,
        }
    } else {
        Operation::List {
            recursive,
            fullpathname,
            filecopy,
        }
    })
}

/// Parse the comma-separated script after the image argument. The executor must
/// validate geometry against the actual image and supply any output separately.
pub fn parse(script: &str) -> io::Result<Command> {
    if script.len() > 65536 || !script.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid(
            "TestDisk command must be printable ASCII without spaces, up to 65536 bytes",
        ));
    }
    let tokens: Vec<_> = script.split(',').collect();
    let mut words = tokens.as_slice();
    let scheme = if let [selector, rest @ ..] = words
        && selector.starts_with("partition_")
    {
        words = rest;
        Some(
            match *selector {
                "partition_i386" => "mbr",
                "partition_gpt" => "gpt",
                "partition_none" => "none",
                "partition_mac" => "apm",
                "partition_sun" => "sun",
                "partition_humax" => "humax",
                "partition_xbox" => "xbox",
                _ => return Err(invalid("unsupported TestDisk partition table")),
            }
            .to_owned(),
        )
    } else {
        None
    };
    let geometry = if let Some(mut rest) = words.strip_prefix(&["geometry"]) {
        let overrides = geometry(&mut rest)?;
        words = rest;
        overrides
    } else {
        Geometry::default()
    };
    let expert = words.starts_with(&["options", "expert"]);
    if expert {
        words = &words[2..];
    }
    let mut partition = None;
    let mut selection = None;
    let operation = match words {
        ["delete"] => Operation::Table {
            change: TableChange::Delete,
        },
        ["mbr_code"] => Operation::Table {
            change: TableChange::MbrCode,
        },
        ["analyse" | "analyze", "search", "write"]
        | ["analyse" | "analyze", "search", "noconfirm", "write"] => Operation::Table {
            change: TableChange::Write,
        },
        ["analyse" | "analyze", tail @ ..] => {
            let backup = tail.starts_with(&["backup"]);
            let deep = match &tail[usize::from(backup)..] {
                [] => false,
                ["search"] => true,
                _ => {
                    return Err(invalid(
                        "expected optional backup then optional search, or search,[noconfirm,]write",
                    ));
                }
            };
            Operation::Analyse { deep, backup }
        }
        ["advanced", tail @ ..] => {
            let mut tail = tail;
            if let Some(rest) = tail.strip_prefix(&["addpart"]) {
                let mut fields = rest;
                selection = Some(Selection::add(&mut fields, scheme.as_deref(), geometry)?);
                tail = fields;
            }
            if let [slot, rest @ ..] = tail
                && slot.starts_with(|c: char| c.is_ascii_digit())
            {
                partition = Some(decimal(slot)?);
                tail = rest;
            }
            if selection.is_none()
                && let ["type", code, rest @ ..] = tail
            {
                selection = Some(Selection::change_type(code)?);
                tail = rest;
            }
            if selection.is_some() && tail.is_empty() {
                Operation::Preview
            } else {
                advanced(tail)?
            }
        }
        _ => {
            return Err(invalid(
                "expected TestDisk analyse, advanced, delete or mbr_code operation",
            ));
        }
    };
    if let Operation::Table { change } = operation {
        change.check(scheme.as_deref(), geometry)?;
    }
    if expert
        != matches!(
            operation,
            Operation::Repair {
                repair: Repair::InitRoot
            }
        )
    {
        return Err(invalid(
            "options,expert is required and supported only for boot,initroot",
        ));
    }
    let command = Command {
        scheme,
        partition,
        selection,
        geometry,
        operation,
    };
    command.check_selection()?;
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyse_options() {
        for (script, deep, backup) in [
            ("analyse", false, false),
            ("analyze,search", true, false),
            ("analyse,backup", false, true),
            ("analyse,backup,search", true, true),
        ] {
            assert_eq!(
                parse(script).unwrap(),
                Command {
                    scheme: None,
                    partition: None,
                    selection: None,
                    geometry: Geometry::default(),
                    operation: Operation::Analyse { deep, backup },
                }
            );
        }
    }

    #[test]
    fn selected_volume() {
        let plan = parse("partition_i386,geometry,H,16,S,63,C,17,N,512,advanced,5,list,filecopy,recursive,fullpathname").unwrap();
        assert_eq!(plan.scheme.as_deref(), Some("mbr"));
        assert_eq!(
            plan.geometry,
            Geometry {
                heads: Some(16),
                sectors: Some(63),
                cylinders: Some(17),
                sector_size: Some(512)
            }
        );
        assert_eq!(plan.partition, Some(5));
        assert_eq!(
            plan.operation,
            Operation::List {
                recursive: true,
                fullpathname: true,
                filecopy: true
            }
        );
        assert_eq!(
            parse("advanced,list").unwrap().operation,
            Operation::List {
                recursive: false,
                fullpathname: false,
                filecopy: false
            }
        );
    }

    #[test]
    fn selectors_and_undelete() {
        for (selector, scheme, slot) in [
            ("gpt", "gpt", 3),
            ("sun", "sun", 0),
            ("none", "none", 255),
            ("mac", "apm", 2),
            ("humax", "humax", 1),
            ("xbox", "xbox", 1),
        ] {
            let plan = parse(&format!(
                "partition_{selector},advanced,{slot},undelete,allundelete"
            ))
            .unwrap();
            assert_eq!(plan.scheme.as_deref(), Some(scheme));
            assert_eq!(plan.partition, Some(slot));
            assert_eq!(plan.operation, Operation::Undelete { allundelete: true });
        }
        assert_eq!(
            parse("advanced,undelete").unwrap().operation,
            Operation::Undelete { allundelete: false }
        );
    }

    #[test]
    fn rejects_partial_or_unsafe_scripts() {
        for script in [
            "",
            "analyse,",
            "analyse,,search",
            "analyse,search,backup",
            "analyse,search,write",
            "delete",
            "mbr_code",
            "partition_gpt,delete",
            "partition_none,mbr_code",
            "partition_i386,delete,mbr_code",
            "partition_i386,delete,write",
            "partition_i386,mbr_code,noconfirm",
            "partition_gpt,analyse,write",
            "partition_none,analyse,search,write",
            "partition_i386,analyse,backup,search,write",
            "partition_i386,analyse,search,noconfirm",
            "partition_i386,analyse,search,write,noconfirm",
            "partition_i386,analyse,search,noconfirm,noconfirm,write",
            "partition_i386,analyse,search,write,delete",
            "partition_i386,geometry,H,16,analyse,search,write",
            "advanced,1,boot,write",
            "advanced,1,boot,rebuildbs",
            "advanced,1,boot,rebuildbs,noconfirm",
            "advanced,1,boot,rebuildbs,write,list",
            "advanced,1,boot,rebuildbs,write,noconfirm",
            "advanced,1,boot,initroot",
            "options,expert,advanced,1,boot,repairfat",
            "advanced,1,boot,backupntfs,write",
            "advanced,1,boot,noconfirm,backupfat",
            "advanced,1,boot,backupntfs,noconfirm",
            "advanced,1,boot,originalexfat",
            "advanced,1,boot,backupfat,originalfat",
            "advanced,1,boot,backuphfsp",
            "advanced,1,boot,dump,originalfat",
            "advanced,1,boot,list,filecopy,backupfat",
            "advanced,1,boot,list,write",
            "advanced,1,superblock,backuphfs",
            "advanced,1,superblock,originalhfs",
            "advanced,1,superblock,backuphfsp,write",
            "advanced,1,superblock,backupntfs",
            "advanced,1,superblock,dump,write",
            "advanced,1,copy,image.dd",
            "advanced,1,copy,copy",
            "advanced,list,filecopy,/tmp/out",
            "advanced,list,recursive;id",
            "advanced,undelete,allundelete,write",
            "advanced,1,2,list",
            "advanced,4294967296,list",
            "advanced,+1,list",
            "advanced,1x,list",
            "partition_bad,analyse",
            "partition_gpt,partition_none,analyse",
            "geometry,analyse",
            "geometry,C,0,analyse",
            "geometry,S,-1,analyse",
            "geometry,H,256,analyse",
            "geometry,N,8192,analyse",
            "geometry,H,1,H,2,analyse",
            "geometry,N,512",
            "analyse\n",
            "analyse\0",
            "analysé",
            &"a".repeat(65537),
        ] {
            assert!(parse(script).is_err(), "accepted {script:?}");
        }
    }
}
