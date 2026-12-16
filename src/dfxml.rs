//! PhotoRec-style DFXML 1.0 carve reports from verified recovery directories.
use crate::{Cancel, Finding, Stats, invalid, output::verify_entries};
use quick_xml::escape::escape;
use std::{
    fs,
    io::{self, BufWriter, Read, Seek, Write},
    path::Path,
};

fn byte_run(w: &mut impl Write, logical: u64, physical: u64, len: u64) -> io::Result<()> {
    // PhotoRec uses "offset". Other DFXML readers use "file_offset".
    writeln!(
        w,
        r#"      <byte_run offset="{logical}" file_offset="{logical}" img_offset="{physical}" len="{len}"/>"#
    )
}

fn header(w: &mut impl Write, stats: &Stats) -> io::Result<()> {
    writeln!(
        w,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<dfxml xmloutputversion="1.0">
  <metadata xmlns="http://www.forensicswiki.org/wiki/Category:Digital_Forensics_XML"
            xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:type>Carve Report</dc:type>
  </metadata>
  <creator>
    <package>{}</package>
    <version>{}</version>
  </creator>
  <source>
    <volume>
      <byte_runs>"#,
        escape(env!("CARGO_PKG_NAME")),
        escape(env!("CARGO_PKG_VERSION"))
    )?;
    if stats.total != 0 {
        write!(w, "  ")?;
        byte_run(w, 0, stats.range_offset, stats.total)?;
    }
    writeln!(
        w,
        "      </byte_runs>\n    </volume>\n  </source>\n  <configuration/>"
    )
}

fn fileobject(w: &mut impl Write, file: &Finding) -> io::Result<()> {
    let (Some(name), Some(hash)) = (&file.filename, &file.sha256) else {
        return Err(invalid("missing verified filename or SHA-256"));
    };
    writeln!(
        w,
        "  <fileobject>\n    <filename>{}</filename>\n    <filesize>{}</filesize>\n    <byte_runs>",
        escape(name.as_str()),
        file.size
    )?;
    if file.fragments.is_empty() {
        byte_run(w, 0, file.offset, file.size)?;
    } else {
        // The verifier checked every run and their sum. Manifest order is
        // logical file order even when a fragment lies before its predecessor.
        let mut logical = 0;
        for run in &file.fragments {
            byte_run(w, logical, run.offset, run.size)?;
            logical += run.size;
        }
    }
    writeln!(
        w,
        "    </byte_runs>\n    <hashdigest type=\"sha256\">{}</hashdigest>\n  </fileobject>",
        escape(hash.as_str())
    )
}

/// Export a verified carving run to a new DFXML report outside the run
/// directory. Returns the number of file objects written. No source image is
/// opened. The hashes certify agreement with the local manifest only.
pub fn dfxml(dir: &Path, output: &Path, cancel: &Cancel) -> io::Result<u64> {
    cancel.check()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if fs::canonicalize(parent)?.starts_with(fs::canonicalize(dir)?) {
        return Err(invalid(
            "create the DFXML report outside the recovery directory",
        ));
    }
    if output.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    // Source range metadata becomes trustworthy only after the last manifest
    // row is checked. Stage rows on disk so memory stays bounded and a later
    // manifest replacement cannot substitute unchecked offsets or filenames.
    let mut rows = tempfile::tempfile_in(parent)?;
    let mut writer = BufWriter::new(&mut rows);
    let (report, summary) = verify_entries(dir, cancel, |f| fileobject(&mut writer, f))?;
    let Some(stats) = summary.filter(|_| report.ok()) else {
        return Err(invalid(
            "recovery verification failed, run rescue verify for details",
        ));
    };
    writer.flush()?;
    drop(writer);
    rows.rewind()?;

    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    header(&mut file, &stats)?;
    let mut block = vec![0; 128 * 1024];
    loop {
        cancel.check()?;
        let count = rows.read(&mut block)?;
        if count == 0 {
            break;
        }
        file.write_all(&block[..count])?;
    }
    writeln!(file, "</dfxml>")?;
    file.as_file().sync_all()?;
    cancel.check()?;
    file.persist_noclobber(output).map_err(|e| e.error)?;
    Ok(report.checked)
}
