//! Translate only process arguments. MCP calls its own typed CLI parser.
use super::Cli;
use clap::Parser;
use std::ffi::{OsStr, OsString};

fn default_switch(s: &OsStr) -> bool {
    // Rescue neither creates a diagnostic log nor calls setlocale.
    matches!(
        s.to_str(),
        Some("/nolog" | "-nolog" | "/nosetlocale" | "-nosetlocale")
    )
}

type Parsed = Result<(Cli, Option<Cli>), &'static str>;

pub(super) fn command_line(mut argv: Vec<OsString>) -> Parsed {
    let first = 1 + argv
        .iter()
        .skip(1)
        .take_while(|s| *s == "--quiet" || *s == "--json")
        .count();
    let tail = &argv[first..];
    if tail.first().is_some_and(|t| t == "fidentify") {
        for arg in argv.iter_mut().skip(first + 1) {
            match arg.to_str() {
                Some("--") => break,
                Some("/check" | "-check") => *arg = "--check".into(),
                Some("/time" | "-time") => *arg = "--time".into(),
                Some(s) if s.starts_with('+') => *arg = format!("--hints={}", &s[1..]).into(),
                _ => (),
            }
        }
        return Ok((Cli::parse_from(argv), None));
    }

    let mut args = tail.iter().peekable();
    while args.next_if(|s| default_switch(s)).is_some() {}
    match args.peek().and_then(|s| s.to_str()) {
        Some(
            "/v" | "-v" | "/version" | "-version" | "--version" | "/h" | "-h" | "/help" | "-help"
            | "--help" | "/?" | "-?",
        ) => {
            let version = matches!(
                args.next().unwrap().to_str(),
                Some("/v" | "-v" | "/version" | "-version" | "--version")
            );
            if args.all(|s| default_switch(s)) {
                argv.truncate(first);
                argv.push(if version { "--version" } else { "--help" }.into());
            }
        }
        Some(
            "/list" | "-list" | "-l" | "-lu" | "/backup" | "-backup" | "/saveheader"
            | "-saveheader" | "/safe" | "-safe",
        ) => {
            return listing(&argv[..first], tail);
        }
        Some("/cmd" | "/d" | "-d") => {
            let mut dest = None;
            let mut cmd = None;
            while let Some(s) = args.next() {
                match s.to_str() {
                    Some("/cmd") if cmd.is_none() => {
                        cmd = Some((
                            args.next().ok_or("missing /cmd image")?,
                            args.next().ok_or("missing /cmd script")?,
                        ));
                    }
                    Some("/d" | "-d") if dest.is_none() => {
                        dest = Some(args.next().ok_or("missing /d destination")?);
                    }
                    _ if default_switch(s) => (),
                    _ => return Err("unsupported or duplicate /cmd option"),
                }
            }
            let (image, script) = cmd.ok_or("expected /cmd IMAGE SCRIPT")?;
            let mut translated = argv[..first].to_vec();
            match dest {
                None => translated.extend([
                    "testdisk".into(),
                    "--".into(),
                    image.clone(),
                    script.clone(),
                ]),
                Some(dest) => {
                    let mut output = OsString::from("--output=");
                    output.push(dest);
                    if script.to_str().is_some_and(|s| {
                        s.split(',').any(|token| {
                            matches!(
                                token,
                                "advanced" | "analyse" | "analyze" | "delete" | "mbr_code"
                            )
                        })
                    }) {
                        translated.extend([
                            "testdisk-copy".into(),
                            output,
                            "--".into(),
                            image.clone(),
                            script.clone(),
                        ]);
                    } else {
                        let mut option = OsString::from("--photorec-cmd=");
                        option.push(script);
                        translated.extend([
                            "recover".into(),
                            output,
                            option,
                            "--".into(),
                            image.clone(),
                        ]);
                    }
                }
            }
            argv = translated;
        }
        _ => (),
    }
    Ok((Cli::parse_from(argv), None))
}

// Parse the whole invocation before allowing either operation. Native log
// names are never implied. An output flag is required even for /saveheader.
fn listing(prefix: &[OsString], tail: &[OsString]) -> Parsed {
    let mut list = false;
    let mut lba = false;
    let mut image = None;
    let mut export = None;
    let mut output = Vec::new();
    let mut args = tail.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-l" | "/list" | "-list" | "-lu") => {
                list = true;
                lba |= arg == "-lu";
            }
            Some("/safe" | "-safe") => (), // no device geometry updates
            _ if default_switch(arg) => (),
            Some("/backup" | "-backup" | "/saveheader" | "-saveheader") => {
                let name = if arg == "/backup" || arg == "-backup" {
                    "save-backup"
                } else {
                    "save-headers"
                };
                if export.replace(name).is_some() {
                    return Err("choose one of /backup or /saveheader per invocation");
                }
            }
            Some("-o" | "--output") => {
                let dest = args.next().ok_or("missing output path")?;
                if default_switch(dest)
                    || matches!(
                        dest.to_str(),
                        Some(
                            "/backup"
                                | "/saveheader"
                                | "/list"
                                | "/safe"
                                | "/cmd"
                                | "/d"
                                | "/log"
                                | "/logname"
                                | "/debug"
                                | "/all"
                                | "/direct"
                                | "/dump"
                                | "/logjson"
                        )
                    )
                {
                    return Err("expected a new output path after -o or --output");
                }
                output.push(arg.clone());
                output.push(dest.clone());
            }
            Some("--") if image.is_none() && args.len() == 1 => image = args.next(),
            _ if arg.as_encoded_bytes().starts_with(b"--output=") => output.push(arg.clone()),
            Some(
                "/log" | "-log" | "/logjson" | "-logjson" | "/logname" | "-logname" | "/debug"
                | "-debug" | "/direct" | "-direct" | "/all" | "-all" | "/dump" | "-dump" | "/cmd"
                | "/d" | "-d" | "--",
            ) => return Err("unsupported or duplicate list option"),
            _ if image.is_none() => image = Some(arg),
            _ => return Err("expected one image and supported listing options"),
        }
    }
    let image = image
        .filter(|s| !s.is_empty())
        .ok_or("provide one image to list")?;
    let save = if let Some(name) = export {
        if output.is_empty() {
            return Err("/backup and /saveheader require -o NEW_FILE");
        }
        let mut argv = prefix.to_vec();
        argv.push(name.into());
        argv.extend(output);
        argv.extend(["--".into(), image.clone()]);
        Some(Cli::parse_from(argv))
    } else if !output.is_empty() {
        return Err("output requires /backup or /saveheader");
    } else {
        None
    };
    if !list {
        return Ok((save.ok_or("expected a listing or export option")?, None));
    }
    let mut argv = prefix.to_vec();
    argv.extend([
        "inspect".into(),
        if lba { "--lba" } else { "--heads=255" }.into(),
        "--".into(),
        image.clone(),
    ]);
    Ok((Cli::parse_from(argv), save))
}

#[cfg(all(test, unix))]
#[test]
fn listing_and_backup_preserve_non_utf8_operands() {
    use super::Command;
    use std::os::unix::ffi::OsStringExt;
    let image = OsString::from_vec(b"disk-\xff".to_vec());
    let table = OsString::from_vec(b"table-\xfe".to_vec());
    let (list, save) = command_line(vec![
        "rescue".into(),
        "-l".into(),
        "/backup".into(),
        "-o".into(),
        table.clone(),
        image.clone(),
    ])
    .unwrap();
    let Command::Inspect { image: listed, .. } = list.command else {
        panic!("expected inspect")
    };
    let Command::SaveBackup(plan) = save.unwrap().command else {
        panic!("expected save-backup")
    };
    assert_eq!(listed, image);
    assert_eq!(plan.image, image);
    assert_eq!(plan.dst.output, table);
}
