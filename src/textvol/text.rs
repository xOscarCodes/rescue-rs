//! Classifiers and end checks derived from PhotoRec file_txt.c.
use super::{ESTIMATE_LIMIT, Integrity, Probe, View, result, xml};
use memchr::{memchr, memmem};
use std::io;

// Prefix-to-extension mappings from upstream's fasttxt_headers. The engine
// keys these all as fasttxt. Normalize suffixes to its alphanumeric policy.
const HEADERS: &[(&[u8], &str)] = &[
    (b"#!/bin/bash", "sh"),
    (b"#!/bin/ksh", "sh"),
    (b"#!/bin/sh", "sh"),
    (b"#! /bin/bash", "sh"),
    (b"#! /bin/ksh", "sh"),
    (b"#! /bin/sh", "sh"),
    (b"#!/usr/bin/env groovy", "groovy"),
    (b"#!/usr/bin/env perl", "pl"),
    (b"#!/usr/bin/env php", "php"),
    (b"#!/usr/bin/env python", "py"),
    (b"#!/usr/bin/env ruby", "rb"),
    (b"Opera Hotlist version 2.0", "adr"),
    (b"VERSION 1.0 CLASS\r\nBEGIN", "cls"),
    (b"REM GENRE ", "cue"),
    (b"FILE \"", "cue"),
    (b"TABLE\r\n0,1\r\n", "dif"),
    (b"vSg4q7j8GLrtf", "dp"),
    (b"-----BEGIN DSA PRIVATE KEY-----", "dsa"),
    (b"1\t\t\t\t\tthis file\t", "emka"),
    (b"package main", "go"),
    (b"ENVI\r\ndescription", "hdr"),
    (b"MIDlet-1:", "jad"),
    (b"{\"title\":\"\",\"id\":1,\"dateAdded\":", "json"),
    (b"-----BEGIN RSA PRIVATE KEY-----", "key"),
    (b"#LyX 1.", "lyx"),
    (b"#LyX 2.", "lyx"),
    (b"\n\\version \"", "ly"),
    (b"#EXTM3U", "m3u"),
    (b"--- Mnemosyne Data Base --- Format Version 2 ---", "mem"),
    (b"// <!-- <mdb:mork:z", "msf"),
    (b"-- MySQL dump ", "sql"),
    (b"-- phpMyAdmin SQL Dump", "sql"),
    (b"--\n-- PostgreSQL database cluster dump", "sql"),
    (b"--\r\n-- PostgreSQL database cluster dump", "sql"),
    (
        b"# ************************************************************\n# Sequel Pro SQL dump",
        "sql",
    ),
    (b"---- BEGIN SSH2 PUBLIC KEY ----", "ppk"),
    (b"PuTTY-User-Key-File-2:", "ppk"),
    (b"-----BEGIN PGP PRIVATE KEY BLOCK-----", "priv"),
    (b"-----BEGIN PGP PUBLIC KEY BLOCK-----", "pub"),
    (b"# ptGui project file", "pts"),
    (b"ssh-dss AAAAB3", "pub"),
    (b"ssh-rsa AAAAB3", "pub"),
    (b"<!DOCTYPE qgis ", "qgs"),
    (b"rtsp://", "ram"),
    (b"REGEDIT4", "reg"),
    (b"<REAPER_PROJECT ", "rpp"),
    (b"#SeeNez ", "seenezsst"),
    (b"ID;PSCALC3", "slk"),
    (b"ISO-10303-21;", "stp"),
    (b"[InternetShortcut]", "url"),
    (b"<BackupMeta Id=\"", "vbm"),
    (b"<?wpl version=\"1.0\"?>", "wpl"),
    (b"BEGIN:VBKM", "url"),
    (b"({\"windows\":[{\"tabs\":[{\"entries\":[{\"url\":\"", "js"),
    (b"Model {", "mdl"),
    (b"[.ShellClassInfo]", "ini"),
    (b"<fotobook ", "mcf"),
    (b"{\r\n    \"accounts\": {", "wallet"),
    (b"{\r\n    \"keystore\": {", "wallet"),
    (b"{\r\n    \"addresses\": {", "wallet"),
    (b"{\r\n    \"addr_history\": {", "wallet"),
    (b"{\r\n    \"accounts_expanded\": {", "wallet"),
    (b"{\n    \"accounts\": {", "wallet"),
    (b"{\n    \"keystore\": {", "wallet"),
    (b"{\n    \"addresses\": {", "wallet"),
    (b"{\n    \"addr_history\": {", "wallet"),
    (b"{\n    \"accounts_expanded\": {", "wallet"),
    (b"{\n  \"encrypted_seed\": ", "wallet"),
    (b"DatasetHeader Begin", "ers"),
    (b"\n<!DOCTYPE html", "html"),
    (b"<!DOCTYPE html", "html"),
    (b"<!DOCTYPE HTML", "html"),
    (b"BEGIN:VCALENDAR", "ics"),
    (b"From - ", "mbox"),
    (b"From ", "mbox"),
    (b"Message-ID: ", "mbox"),
    (b"MIME-Version:", "mbox"),
    (b"Received: from ", "mbox"),
    (b"Reply-To: ", "mbox"),
    (b"Return-path: ", "mbox"),
    (b"Return-Path: ", "mbox"),
    (b"package ", "pm"),
    (b"package\t", "pm"),
    (b"{\\rtf", "rtf"),
    (b"solid ", "stl"),
    (
        b"FF 09 FF FF FF FF FF FF FF FF FF FF FF FF FF FF FFFF 00",
        "ttd",
    ),
    (b"@<TRIPOS>MOLECULE", "mol2"),
];

pub(super) fn upstream_text_extension(magic: &[u8]) -> Option<&'static str> {
    let ext = HEADERS.iter().find(|(m, _)| *m == magic)?.1;
    Some(match ext {
        "seenezsst" => "SeeNezSST",
        "ini" => "Desktop.ini",
        "js" => "sessionstore.js",
        ext => ext,
    })
}

fn text_byte(c: u8) -> bool {
    matches!(c, 8..=10 | 13 | 32..=126 | 128..=252)
}

fn prefix(b: &[u8]) -> &[u8] {
    &b[..b.iter().position(|&c| !text_byte(c)).unwrap_or(b.len())]
}

const SPECIAL: &[(&[u8], &str)] = &[
    (b"@echo off", "bat"),
    (b"<%@ language=\"vbscript", "asp"),
    (b"version 4.00\r\nbegin", "vb"),
    (b"begin:vcard", "vcf"),
];

fn special(b: &[u8]) -> Option<&'static str> {
    for &(s, ext) in SPECIAL {
        if b.len() > s.len() && b[..s.len()].eq_ignore_ascii_case(s) {
            return Some(ext);
        }
    }
    // Shell detection uses the longer fasttxt header and requires text
    // beyond that header. The generic shebang callback covers these five
    // interpreters. Looking for "sh" anywhere also mislabels e.g. wish.
    if b.starts_with(b"#!") {
        let first = b[..b.len().min(512)].split(|&c| c == b'\n').next()?;
        for (language, ext) in [
            ("groovy", "groovy"),
            ("perl", "pl"),
            ("php", "php"),
            ("python", "py"),
            ("ruby", "rb"),
        ] {
            if memmem::find(first, language.as_bytes()).is_some() {
                return Some(ext);
            }
        }
    }
    None
}

// The scanner may present a partial block from the end of a chunk.
pub(super) fn prefilter(b: &[u8]) -> bool {
    let p = prefix(b);
    if p.len() == b.len() && b.len() < 512 {
        return true;
    }
    if special(p).is_some() {
        return true;
    }
    p.len() >= 10
        && memchr(b'\n', p).is_some()
        && p.iter().any(|c| c.is_ascii_graphic() || *c >= 128)
}

fn emlx_size(b: &[u8]) -> Option<u64> {
    let n = memchr(b'\n', &b[..b.len().min(11)])?;
    let digits = &b[..n];
    let rest = &b[n + 1..];
    if n == 0
        || !digits.iter().all(u8::is_ascii_digit)
        || !(rest.starts_with(b"Return-Path: ") || rest.starts_with(b"Received: from"))
    {
        return None;
    }
    let size = std::str::from_utf8(digits).ok()?.parse::<u64>().ok()?;
    (size >= 13).then_some(size + n as u64 + 1)
}

fn emlx(v: &View<'_>, size: u64) -> Probe {
    if size >= v.len() {
        return Ok(None);
    }
    let mut buf = [0; 2048];
    let tail = &mut buf[..(v.len() - size).min(2048) as usize];
    v.read_at(size, tail)?;
    let Some(end) = memmem::find(tail, b"</plist>\n") else {
        return Ok(None);
    };
    result(v, "emlx", size + end as u64 + 9, Integrity::Structural)
}

fn csv(s: &str) -> bool {
    for delimiter in *b";,\t" {
        let mut rows = s
            .split_terminator('\n')
            .map(|line| line.bytes().filter(|&x| x == delimiter).count());
        let Some(cols) = rows.next() else {
            continue;
        };
        if cols == 0 {
            continue;
        }
        let mut count = 1;
        for n in rows {
            if n != cols {
                break;
            }
            count += 1;
            if count >= 10 {
                return true;
            }
        }
    }
    false
}

// PhotoRec's index of coincidence, over a case-folded sample of <= 2048
// bytes. Reject both near-uniform noise and nearly constant fill.
fn prose(b: &[u8]) -> bool {
    if b.len() < 100 {
        return false;
    }
    let mut freq = [0usize; 256];
    let mut equal = 0;
    for &x in b {
        equal += 2 * freq[x as usize];
        freq[x as usize] += 1;
    }
    let pairs = b.len() * (b.len() - 1);
    (3 * pairs..=90 * pairs).contains(&(100 * equal))
}

fn classify(b: &[u8]) -> Option<&'static str> {
    if let Some(ext) = special(b) {
        return Some(ext);
    }
    if b.len() < 10 || memchr(b'\n', &b[..b.len().min(512)]).is_none() {
        return None;
    }
    let lower = b.to_ascii_lowercase();
    let s = String::from_utf8_lossy(&lower);
    if s.starts_with("rem ") {
        return Some("bat");
    }
    if s.starts_with("dn: ") {
        return Some("ldif");
    }
    if s.contains("[autorun]") {
        return Some("inf");
    }
    if s.len() > 50
        && let Some((name, _)) = s.strip_prefix('[').and_then(|t| t.split_once(']'))
        && name.len() >= 3
        && name.bytes().all(|x| x.is_ascii_alphanumeric() || x == b' ')
    {
        return Some("ini");
    }
    if s.contains("<?php") {
        return Some("php");
    }
    if csv(&s) {
        return Some("csv");
    }
    for (needle, ext) in [
        ("\\begin{", "tex"),
        ("#include", "c"),
        ("<%@", "jsp"),
        ("<%=", "jsp"),
        ("<% ", "asp"),
        ("<html", "html"),
        ("private static", "java"),
        ("public interface", "java"),
    ] {
        if s.contains(needle) {
            return Some(ext);
        }
    }
    if let Some(rest) = s.lines().find_map(|line| line.strip_prefix("import ")) {
        return Some(if rest.starts_with('(') {
            "go"
        } else if rest.contains(';') {
            "java"
        } else {
            "py"
        });
    }
    if s.contains("class ") {
        return Some("java");
    }
    if s.contains("integer") && s.matches("\n      ").count() >= 10 {
        return Some("f");
    }
    if s.contains("\\score {") {
        return Some("ly");
    }
    if s.len() > 50 && s.contains("/*") {
        return Some("h");
    }
    if !prose(&lower) {
        return None;
    }
    Some(if s.starts_with("{\"") {
        "json"
    } else if s.contains("<br>") || s.contains("<p>") {
        "html"
    } else {
        "txt"
    })
}

fn fast(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"00") && b.get(4..10) == Some(b"SC V10") {
        return Some("dc");
    }
    let &(magic, ext) = HEADERS.iter().find(|(m, _)| b.starts_with(m))?;
    if b.len() <= magic.len() {
        return None;
    }
    match ext {
        "pm" => {
            let line = b[..b.len().min(128)].split(|&c| c == b'\n').next()?;
            if !line.contains(&b';') {
                return None;
            }
            if ["class", "private static", "public interface"]
                .iter()
                .any(|s| memmem::find(b, s.as_bytes()).is_some())
            {
                return Some("java");
            }
        }
        "rtf" if b.len() < 16 || !b[5].is_ascii_digit() => return None,
        "ics" if b.len() < 22 => return None,
        "stl" if memmem::find(&b[..b.len().min(512)], b"facet normal").is_none() => return None,
        "ttd" if !b.get(56).is_some_and(u8::is_ascii_digit) => return None,
        "mbox" => {
            if b.len() < 64 {
                return None;
            }
            if let Some(from) = b.strip_prefix(b"From ")
                && !from.starts_with(b"- ")
                && !from.starts_with(b"MAILER-DAEMON ")
                && !from[..from.len().min(195)]
                    .split(|c| c.is_ascii_whitespace())
                    .next()?
                    .contains(&b'@')
            {
                return None;
            }
        }
        _ => {}
    }
    Some(ext)
}

// RTF group delimiters don't count inside backslash escapes or a
// length-delimited \bin payload. Track only lexical state across reads.
fn rtf(v: &View<'_>) -> Probe {
    enum State {
        Text,
        Escape,
        B,
        Bi,
        Bin(Option<u64>),
        Bytes(u64),
    }
    use State::*;
    let mut state = Text;
    let mut depth = 0u32;
    let limit = v.len().min(ESTIMATE_LIMIT);
    let mut buf = [0; 2048];
    let mut pos = 0;
    while pos < limit {
        let n = (limit - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for &c in &buf[..n] {
            pos += 1;
            state = match state {
                Escape if c == b'b' => B,
                Escape => Text,
                B if c == b'i' => Bi,
                Bi if c == b'n' => Bin(None),
                Bin(size) if c.is_ascii_digit() => {
                    let length = size.unwrap_or(0) * 10 + u64::from(c - b'0');
                    if length > limit {
                        return Ok(None);
                    }
                    Bin(Some(length))
                }
                Bin(Some(n)) if n > 0 => {
                    let left = n - u64::from(c != b' ');
                    if left == 0 { Text } else { Bytes(left) }
                }
                Bytes(1) => Text,
                Bytes(left) => Bytes(left - 1),
                _ => match c {
                    b'\\' => Escape,
                    b'{' => {
                        depth += 1;
                        Text
                    }
                    b'}' => {
                        if depth <= 1 {
                            return result(v, "rtf", newline(v, pos)?, Integrity::Structural);
                        }
                        depth -= 1;
                        Text
                    }
                    _ if !text_byte(c) => return Ok(None),
                    _ => Text,
                },
            };
        }
    }
    Ok(None)
}

fn newline(v: &View<'_>, at: u64) -> io::Result<u64> {
    let mut b = [0; 2];
    let n = (v.len() - at).min(2) as usize;
    v.read_at(at, &mut b[..n])?;
    Ok(at
        + match b {
            [b'\r', b'\n'] => 2,
            [b'\r' | b'\n', _] => 1,
            _ => 0,
        })
}

// A terminal marker can straddle two reads. Retain its maximum possible
// prefix. Generic streams have no unambiguous end, even at a control byte.
fn scan(v: &View<'_>, ext: &str, first: &[u8]) -> Probe {
    let footer: &[u8] = match ext {
        "html" => b"</html>",
        "ers" => b"DatasetHeader End",
        "ics" => b"END:VCALENDAR",
        "vcf" => b"END:VCARD",
        "stp" => b"END-ISO-10303-21;",
        _ => b"",
    };
    let limit = v.len().min(ESTIMATE_LIMIT);
    let mut buf = [0; 32768];
    let mut pos = 0;
    loop {
        let block = if pos == 0 {
            first
        } else {
            let n = (limit - pos)
                .min((pos + 1).next_power_of_two())
                .min(buf.len() as u64) as usize;
            v.read_at(pos, &mut buf[..n])?;
            &buf[..n]
        };
        let n = block.len();
        let chunk = if ext == "ttd" {
            let len = block
                .iter()
                .position(|c| !matches!(c, b'0'..=b'9' | b'A'..=b'F' | b' ' | b'\n' | b'\r'))
                .unwrap_or(n);
            &block[..len]
        } else {
            prefix(block)
        };
        if !footer.is_empty() {
            let found = if ext == "html" {
                memchr::memchr_iter(b'<', chunk).find(|&i| {
                    chunk
                        .get(i..i + footer.len())
                        .is_some_and(|c| c.eq_ignore_ascii_case(footer))
                })
            } else {
                memmem::find(chunk, footer)
            };
            if let Some(i) = found {
                let end = pos + (i + footer.len()) as u64;
                return result(v, ext, newline(v, end)?, Integrity::Structural);
            }
        }
        let end = pos + chunk.len() as u64;
        if end >= limit || chunk.len() < n {
            if ext == "ers" {
                return Ok(None);
            }
            return result(v, ext, end, Integrity::Estimated);
        }
        pos = end - footer.len().saturating_sub(1) as u64;
    }
}

pub(super) fn probe(key: &str, v: &View<'_>) -> Probe {
    let mut buf = [0; 2048];
    let b = &mut buf[..v.len().min(2048) as usize];
    v.read_at(0, b)?;
    if key == "fasttxt"
        && [
            b"<?xml version=".as_slice(),
            b"\xef\xbb\xbf<?xml version=",
            b"\xff\xfe<\0?\0x\0m\0l\0 \0v\0e\0r\0s\0i\0o\0n\0=\0",
            b"<smil>",
            b"<BackupMeta Version=",
            b"<BackupMeta Id=\"",
            b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"",
        ]
        .iter()
        .any(|s| b.starts_with(s))
    {
        return xml::probe(v, b);
    }
    let p = prefix(b);
    let ext = match key {
        "txt" => {
            if !prefilter(&b[..b.len().min(512)]) {
                return Ok(None);
            }
            if let Some(size) = emlx_size(p) {
                return emlx(v, size);
            }
            classify(p)
        }
        "fasttxt" => fast(p),
        "snz"
            if (p.starts_with(b"DEFAULT\n") || p.starts_with(b"DEFAULT\r\n"))
                && memmem::find(&p[..p.len().min(512)], b".snz").is_some() =>
        {
            Some("snz")
        }
        _ => None,
    };
    match ext {
        Some("rtf") => rtf(v),
        Some("stl") => match stl(v)? {
            Some(end) => result(v, "stl", end, Integrity::Structural),
            None => scan(v, "stl", b),
        },
        Some(ext) => scan(v, ext, b),
        None => Ok(None),
    }
}

// ASCII STL's opening line and a "facet normal" substring are just a
// recognition hint. Check complete triangular facets before accepting an end.
// Unsupported dialects fall back to the usual bounded text estimate.
fn stl(v: &View<'_>) -> io::Result<Option<u64>> {
    use std::io::{BufRead, BufReader, Read};
    let mut input = BufReader::new(v.clone().take(ESTIMATE_LIMIT));
    let mut line = Vec::new();
    let mut name = String::new();
    let mut size = 0u64;
    let mut stage = 0;
    let mut facets = 0;
    loop {
        line.clear();
        let n = input.by_ref().take(1025).read_until(b'\n', &mut line)?;
        if n == 0 || n > 1024 || line.iter().any(|b| !matches!(b, 9 | 10 | 13 | 32..=126)) {
            return Ok(None);
        }
        size += n as u64;
        let text = std::str::from_utf8(&line).expect("ASCII line").trim_ascii();
        if text.is_empty() {
            continue;
        }
        let mut words = text.split_ascii_whitespace();
        let word = words.next().unwrap();
        if stage == 0 {
            if word != "solid" {
                return Ok(None);
            }
            name.push_str(text[word.len()..].trim_ascii());
            stage = 1;
            continue;
        }
        if stage == 1 && word == "endsolid" && facets != 0 {
            let end_name = text[word.len()..].trim_ascii();
            let complete = size == v.len() || line.ends_with(b"\n");
            return Ok((complete && end_name == name).then_some(size));
        }
        let valid = match stage {
            1 => word == "facet" && words.next() == Some("normal"),
            2 => word == "outer" && words.next() == Some("loop"),
            3..=5 => word == "vertex",
            6 => word == "endloop",
            _ => word == "endfacet",
        };
        if !valid {
            return Ok(None);
        }
        if matches!(stage, 1 | 3..=5) {
            for _ in 0..3 {
                if !words
                    .next()
                    .is_some_and(|s| s.parse::<f64>().is_ok_and(f64::is_finite))
                {
                    return Ok(None);
                }
            }
        }
        if words.next().is_some() {
            return Ok(None);
        }
        if stage == 7 {
            facets += 1;
            stage = 1;
        } else {
            stage += 1;
        }
    }
}
