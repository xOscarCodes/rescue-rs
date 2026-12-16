//! Read-only recovery from raw disk images and numbered EWF evidence sets.
#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
// Apply the same no-follow checks to implicit and user-supplied entries.
// Some Windows junctions and cloud placeholders are not ordinary symlinks.
pub(crate) fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}
mod source;
pub use source::{ImageSource, View};
pub mod acquire;
pub mod ai;
mod archive;
pub mod assembly;
pub mod boot;
mod boundaries;
mod catalog;
mod compat;
mod custom;
pub mod devices;
mod dfxml;
pub mod disk;
mod engine;
pub mod ext;
mod extra;
pub mod fat;
pub mod fatvol;
mod file_lock;
pub mod filesystem;
mod formats;
mod fragments;
mod headers;
pub mod hfs;
mod identify;
mod media;
pub mod metadata;
pub mod ntfs;
mod output;
pub mod photorec_cmd;
pub mod photorec_session;
pub mod reiser;
mod remain;
mod remaining;
mod resume;
mod technical;
pub mod testdisk_cmd;
mod textvol;
mod tga;
mod translated;
mod variants;
pub use dfxml::dfxml;
pub use engine::{resume_targeted, run, run_targeted};
pub use identify::{FileLabel, Identification, IdentifyRequest, identify, identify_tree};
pub use output::{Organization, Verification, organize, verify, verify_with_cancel};
pub use remaining::{RemainingReport, remaining};

#[derive(Debug, Clone)]
pub struct Options {
    pub offset: u64,
    pub length: Option<u64>,
    /// Optional partition selected by [disk::inspect_scoped] or PhotoRec script.
    pub scope: Option<disk::ScanScope>,
    /// Restrict file starts to this allocation grid relative to `offset`.
    /// Use a power of two from 512 through 65,536, or None for normal search.
    pub alignment: Option<u32>,
    /// PhotoRec group or inode selection, bounded by the resolved partition.
    /// Do not combine this with separate targets passed to `run_targeted`.
    pub ext_selection: Option<photorec_cmd::ExtSelection>,
    pub threads: usize,
    pub chunk_size: usize,
    pub max_file_size: u64,
    pub max_files: u64,
    pub max_output_bytes: u64,
    pub formats: Vec<String>,
    pub embedded: bool,
    pub partial: bool,
    pub extended: bool,
    /// Include extended signatures and PhotoRec's more permissive estimated
    /// recoveries. Does not change identification or override fragment rejection.
    pub photorec_compat: bool,
    /// When known, the TAR physical record size in 512-byte blocks.
    /// Preserve only complete, all-zero padding after both end markers.
    pub tar_blocking_factor: Option<u32>,
    /// Only scan free runs of the volume starting at offset.
    pub unallocated: bool,
    /// Run only PhotoRec's FAT unformat pass on this exact volume.
    /// The value is the logical sector size in bytes. Directory entries,
    /// not file signatures, determine which files are eligible.
    pub unformat_sector: Option<u32>,
    /// Try bounded, format-validated recovery across multiple physical runs.
    pub fragments: bool,
    /// Enter PhotoRec's explicit brute-force pass at surviving run starts.
    /// Requires fragment search and a block grid. Ordinary fragment search
    /// visits all matching headers.
    pub fragment_pass: bool,
    /// Try skipping ext2/3 indirect blocks in format-validated candidates.
    /// Uses `fragment_block_size` independently of general fragment search.
    pub mode_ext2: bool,
    /// Use PhotoRec block estimates for selected families, skipping their
    /// final file checks. Does not apply to identification or fragment search.
    pub paranoid_no: bool,
    /// Allocation unit for fragment boundaries and jumps.
    pub fragment_block_size: u64,
    pub ai_model: Option<PathBuf>,
    /// Optional PhotoRec-style text file. All custom hits are estimates.
    pub signature_file: Option<PathBuf>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            offset: 0,
            length: None,
            alignment: None,
            ext_selection: None,
            scope: None,
            threads: std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(8),
            chunk_size: 2 * 1024 * 1024,
            max_file_size: 1024 * 1024 * 1024,
            max_files: 100_000,
            max_output_bytes: u64::MAX,
            formats: vec![],
            embedded: false,
            partial: false,
            extended: false,
            photorec_compat: false,
            tar_blocking_factor: None,
            unallocated: false,
            unformat_sector: None,
            fragments: false,
            fragment_pass: false,
            mode_ext2: false,
            paranoid_no: false,
            fragment_block_size: 512,
            ai_model: None,
            signature_file: None,
        }
    }
}
#[derive(Clone, Default, Debug)]
pub struct Cancel(Arc<AtomicBool>);
impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed)
    }
    pub(crate) fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    Checksum,
    Structural,
    Partial,
    Estimated,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Fragment {
    /// Absolute offset in the source image.
    pub offset: u64,
    pub size: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    pub offset: u64,
    pub size: u64,
    pub extension: String,
    pub integrity: Integrity,
    pub filename: Option<String>,
    pub sha256: Option<String>,
    pub prediction: Option<ai::Prediction>,
    /// Physical source runs in copy order. Empty for a contiguous finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fragments: Vec<Fragment>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    /// A verified copy with optional safe prefixes derived from file metadata.
    #[serde(default)]
    pub organized: bool,
    /// Absolute start of the selected byte range.
    #[serde(default)]
    pub range_offset: u64,
    /// Bytes copied to the current temporary file, excluded from committed totals.
    #[serde(default)]
    pub in_flight_bytes: u64,
    pub total: u64,
    /// Progress through the selected byte range, including excluded regions.
    pub scanned: u64,
    /// Bytes excluded by filesystem allocation metadata.
    #[serde(default)]
    pub skipped_allocated: u64,
    /// Bytes outside selected groups or saved PhotoRec ranges, before allocation filtering.
    #[serde(default)]
    pub skipped_unselected: u64,
    pub candidates: u64,
    pub rejected: u64,
    pub files: u64,
    /// Published findings assembled from multiple source runs.
    #[serde(default)]
    pub fragmented: u64,
    /// Candidates with multiple validated reconstructions, none published.
    #[serde(default)]
    pub fragment_ambiguous: u64,
    /// Candidates for which the bounded search exhausted its work budget.
    #[serde(default)]
    pub fragment_limited: u64,
    /// Search allocation unit in bytes, or zero if disabled.
    #[serde(default)]
    pub fragment_block_size: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    Progress(Stats),
    Found(Finding),
}
#[derive(Clone, Debug, Serialize)]
pub struct Format {
    pub extension: String,
    pub description: String,
    pub structured: bool,
}
pub fn supported_formats(extended: bool) -> Vec<Format> {
    catalog::list(extended)
}
pub(crate) fn invalid(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.into())
}

#[derive(Clone, Debug)]
pub(crate) struct Signature {
    pub key: String,
    pub offset: usize,
    pub magic: Vec<u8>,
    pub structured: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Extent {
    pub size: u64,
    pub extension: String,
    pub integrity: Integrity,
}
