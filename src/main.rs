#![forbid(unsafe_code)]
mod mcp;
use clap::{Args, Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use rescue::{Cancel, Event, Options, ai, disk, fat, filesystem};
use serde::Serialize;
use serde_json::json;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Analyze raw, E01, Ex01 or S01 disk images read-only. Always choose new destinations on separate storage.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Emit JSON (JSON Lines for acquire, scan, recover, deleted and fs-list).
    #[arg(long, global = true)]
    json: bool,
    /// Suppress progress, including JSON progress events.
    #[arg(long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Destination {
    /// New destination. Existing files and directories are never overwritten.
    #[arg(short, long)]
    output: PathBuf,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the recovery tools to a local MCP client over stdio.
    Mcp(mcp::Config),
    /// List whole disks with OS-reported sizes, without reading file contents.
    Devices {
        #[arg(skip)]
        granted: Option<Vec<rescue::devices::Device>>,
    },
    /// Make a read-only acquisition of an offline disk listed by devices.
    AcquireDisk {
        /// Exact device path reported by devices. No partition name or symlink.
        disk: PathBuf,
        #[arg(skip)]
        granted: Option<rescue::devices::Device>,
        /// Destination directory on a separate drive.
        #[arg(short, long)]
        output: PathBuf,
        /// Verify and continue a compatible interrupted whole-disk acquisition.
        #[arg(long)]
        resume: bool,
        /// Substitute zeroes and log sectors that fail repeated reads.
        #[arg(long)]
        salvage: bool,
    },
    /// Copy a regular file or readable Unix block device to a raw image directory.
    Acquire {
        source: PathBuf,
        /// New directory on separate storage, or the interrupted job with --resume.
        #[arg(short, long)]
        output: PathBuf,
        /// Validate a partial acquisition and continue appending to it.
        #[arg(long)]
        resume: bool,
        /// Retry media errors and record unreadable sectors as zeroes with a damage map.
        #[arg(long)]
        salvage: bool,
        /// Isolation unit for unreadable sectors (512 through 65536, power of two).
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
    },
    /// Assemble arbitrary physical runs listed as a JSON array of {offset,size}.
    Assemble {
        image: PathBuf,
        /// JSON file of absolute byte ranges in copy order.
        #[arg(long)]
        map: PathBuf,
        /// Require an exact structural or checksum boundary for this format key.
        #[arg(long)]
        format: Option<String>,
        /// Require this independently known SHA-256 of the complete file.
        #[arg(long)]
        sha256: Option<String>,
        /// Try all orders of at most eight runs, rejecting ambiguous results.
        #[arg(long)]
        reorder: bool,
        /// Allow an ordered export without format or digest evidence.
        #[arg(long, conflicts_with_all=["format","sha256","reorder"])]
        raw: bool,
        #[command(flatten)]
        dst: Destination,
    },
    /// Find files without writing them.
    Scan(Search),
    /// Save files and their manifest to a new directory.
    Recover {
        /// Replay and verify an interrupted run into a fresh output directory.
        #[arg(long, conflicts_with = "photorec_session")]
        continue_from: Option<PathBuf>,
        #[command(flatten)]
        search: Search,
        #[command(flatten)]
        dst: Destination,
    },
    /// Inspect supported embedded dates and naming hints in one file.
    Metadata {
        #[arg(value_name = "FILE")]
        image: PathBuf,
    },
    /// Make a named copy of a verified carving run using embedded metadata.
    Organize {
        dir: PathBuf,
        /// Set modification times on new files with an explicit time zone.
        #[arg(long)]
        restore_times: bool,
        #[command(flatten)]
        dst: Destination,
    },
    /// Join remaining bytes from a verified carve in physical order.
    Remaining {
        image: PathBuf,
        /// A completed carving run on this same source.
        #[arg(long)]
        dir: PathBuf,
        #[command(flatten)]
        dst: Destination,
    },
    /// Verify a carving manifest and export DFXML with ordered byte runs.
    Dfxml {
        /// Completed recovery directory.
        dir: PathBuf,
        #[command(flatten)]
        dst: Destination,
    },
    /// Check recovered files against the manifest and flag unexpected files.
    Verify { dir: PathBuf },
    /// List supported format families.
    Formats {
        /// Include extra signatures.
        #[arg(long)]
        extended: bool,
    },
    /// Train a local classifier from at least two labeled sample folders.
    Train {
        samples: PathBuf,
        #[command(flatten)]
        dst: Destination,
    },
    /// Run a TestDisk analysis, boot, superblock, list or undelete query.
    Testdisk(TestdiskArgs),
    /// Export a TestDisk backup, partition, repaired whole image or filesystem tree to a new destination.
    TestdiskCopy {
        #[command(flatten)]
        args: TestdiskArgs,
        #[command(flatten)]
        dst: Destination,
        /// Maximum exported files.
        #[arg(long, default_value_t = 100_000)]
        max_files: u64,
        /// Maximum total exported logical bytes.
        #[arg(long,default_value_t=u64::MAX)]
        max_output_bytes: u64,
    },
    /// Read partition tables and filesystem hints.
    Inspect {
        image: PathBuf,
        /// Logical sector size in bytes.
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
        /// Select a partition table reader, or none to inspect a whole volume.
        #[arg(long, value_enum, default_value = "auto")]
        architecture: disk::Architecture,
        /// Display inclusive first and last sectors alongside exact byte bounds.
        #[arg(long)]
        lba: bool,
        /// Display CHS with this many heads (1 to 255).
        #[arg(long)]
        heads: Option<u32>,
        /// Display CHS with this many sectors per track.
        #[arg(long)]
        sectors_per_track: Option<u32>,
        /// Search for filesystem traces beyond partition table entries.
        #[arg(long)]
        deep: bool,
    },
    /// Copy an exact byte range to a new file and report SHA-256.
    Export {
        image: PathBuf,
        #[command(flatten)]
        dst: Destination,
        /// Absolute starting byte.
        #[arg(long)]
        offset: u64,
        /// Number of bytes.
        #[arg(long)]
        length: u64,
    },
    /// Replay a supported ext3/4 or HFS+/HFSX journal into a new whole-image copy.
    ReplayJournal {
        #[command(flatten)]
        volume: Volume,
        /// Partition length in bytes. Limits replay targets and filesystem reads.
        #[arg(long)]
        length: Option<u64>,
        /// Single-user external ext3/4 journal device image. Read only.
        #[arg(long)]
        external_journal: Option<PathBuf>,
        #[command(flatten)]
        dst: Destination,
    },
    /// Restore a damaged GPT from its validated counterpart in a new image copy.
    RepairGpt {
        image: PathBuf,
        #[command(flatten)]
        dst: Destination,
        /// Logical sector size in bytes.
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
    },
    /// Restore a damaged FAT32, exFAT or NTFS boot record in a new image copy.
    RepairBoot {
        image: PathBuf,
        /// Exact start of this volume in bytes.
        #[arg(long, default_value_t = 0)]
        offset: u64,
        /// Exact length of this volume in bytes.
        #[arg(long)]
        length: u64,
        /// Logical sector size in bytes.
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
        #[command(flatten)]
        dst: Destination,
    },
    /// Clear only the partition slots of a legacy MBR in a new raw copy.
    ClearMbr(SaveDisk),
    /// Restore the TestDisk BIOS bootstrap in a new raw copy of a legacy MBR image.
    RestoreMbrCode(SaveDisk),
    /// Save the current partition table to a new TestDisk backup.log.
    SaveBackup(SaveDisk),
    /// Save TestDisk header.log records, including 128 KiB of each volume.
    SaveHeaders(SaveDisk),
    /// List partition sets from a TestDisk backup log.
    BackupIndex {
        #[arg(long)]
        backup: PathBuf,
    },
    /// Compare a saved partition set with the current image without changing it.
    LoadBackup {
        image: PathBuf,
        #[arg(long)]
        backup: PathBuf,
        /// One-based set number from backup-index.
        #[arg(long, default_value_t = 1)]
        entry: usize,
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
    },
    /// Install a complete explicit MBR or GPT layout on a new raw copy.
    WriteLayout {
        image: PathBuf,
        /// JSON plan with scheme, byte offsets, sizes and partition types.
        #[arg(long)]
        map: PathBuf,
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
        #[command(flatten)]
        dst: Destination,
    },
    /// Build a partition table on a new image copy from selected volume starts.
    ///
    /// Check offsets with inspect --deep. Bootloader code is not restored.
    Rebuild {
        image: PathBuf,
        #[arg(long, value_enum)]
        scheme: Scheme,
        /// Comma-separated absolute byte offsets of all selected volumes.
        #[arg(long, value_delimiter = ',', required = true)]
        volumes: Vec<u64>,
        /// Absolute byte offsets of validated backup boot records or ext superblocks for lost primaries.
        #[arg(long, value_delimiter = ',')]
        backup_record: Vec<u64>,
        /// MBR volumes to place in a logical partition chain, by byte offset.
        #[arg(long, value_delimiter = ',')]
        logical: Vec<u64>,
        /// Byte offset of one active MBR primary partition.
        #[arg(long)]
        active: Option<u64>,
        /// Override an MBR partition type. Use OFFSET:HEX, comma-separated.
        #[arg(long, value_delimiter = ',')]
        mbr_type: Vec<String>,
        /// Logical sector size in bytes.
        #[arg(long, default_value_t = 512)]
        sector_size: u32,
        #[command(flatten)]
        dst: Destination,
    },
    /// Identify regular files and directory trees using PhotoRec's +HINT selectors.
    Fidentify {
        /// Case-sensitive fidentify selectors. Omit to enable all families.
        #[arg(long, value_delimiter = ',')]
        hints: Vec<String>,
        /// Report a measured file size when the validator can establish one.
        #[arg(long)]
        check: bool,
        /// Include supported embedded dates with their original time zones.
        #[arg(long)]
        time: bool,
        /// Maximum total number of files to inspect.
        #[arg(long, default_value_t = 100_000)]
        max_files: u64,
        /// Maximum bytes to examine per file.
        #[arg(long,default_value_t=Options::default().max_file_size)]
        max_file_size: u64,
        /// One or more regular files or directories.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
    },
    /// Identify one raw file from byte zero by its contents.
    Identify {
        #[arg(value_name = "FILE")]
        image: PathBuf,
        #[command(flatten)]
        flags: Detection,
    },
    /// Identify regular files in a folder tree without following links.
    IdentifyTree {
        dir: PathBuf,
        /// Maximum regular files to inspect before reporting an error.
        #[arg(long, default_value_t = 100_000)]
        max_files: u64,
        #[command(flatten)]
        flags: Detection,
    },
    /// Find primary and backup ext superblocks within the selected range.
    ExtSuperblocks {
        #[command(flatten)]
        volume: Volume,
        /// Byte length of the search window. Defaults through end of image.
        #[arg(long)]
        length: Option<u64>,
    },
    /// Show the ext block groups selected for carving, in absolute bytes.
    ExtRanges {
        #[command(flatten)]
        volume: Volume,
        #[command(flatten)]
        selection: ExtSelection,
    },
    /// Check whether lost NTFS boot records can be reconstructed.
    InspectNtfs(Bounds),
    /// Restore lost NTFS boot records using the MFTs and root index on a copy.
    RebuildNtfs(CopyVolume),
    /// Check the mirrored prefix of the NTFS master file table.
    CheckMft {
        #[command(flatten)]
        volume: Volume,
        /// Limit metadata checks to this many bytes from the volume start.
        #[arg(long)]
        length: Option<u64>,
    },
    /// Restore one damaged NTFS MFT mirror from a validated donor on a copy.
    RepairMft {
        /// Limit metadata checks and changes to this many bytes from the volume start.
        #[arg(long)]
        length: Option<u64>,
        #[command(flatten)]
        volume: Volume,
        #[command(flatten)]
        dst: Destination,
    },
    /// Compare FAT12, FAT16 or FAT32 allocation tables and test their directory chains.
    CompareFat(Bounds),
    /// Repair an unambiguous FAT mirror mismatch on a copy.
    RepairFat(CopyVolume),
    /// Infer FAT geometry from surviving tables and directories on a copy.
    RebuildFat(CopyVolume),
    /// Initialize a demonstrably erased FAT12/16 root on a copy. May leave orphan chains.
    InitFatRoot(CopyVolume),
    /// Restore one damaged HFS, HFS+ or HFSX volume header on a copy.
    RepairHfs {
        #[command(flatten)]
        volume: Volume,
        /// Exact volume length, excluding partition padding, in bytes.
        #[arg(long)]
        length: u64,
        #[command(flatten)]
        dst: Destination,
    },
    /// Find estimated files in surviving subdirectories after a FAT quick format.
    UnformatList(Bounds),
    /// Export an estimated file from a quick-formatted FAT volume.
    UnformatRecover {
        #[command(flatten)]
        copy: CopyVolume,
        /// Absolute directory entry address from unformat-list.
        #[arg(long)]
        id: u64,
    },
    /// List FAT, exFAT, NTFS, HFS+, ReiserFS or ext records and their recovery IDs.
    FsList {
        #[command(flatten)]
        volume: Volume,
        #[command(flatten)]
        fallback: BackupOptions,
        /// Show only deleted entries.
        #[arg(long)]
        deleted: bool,
        /// Show only files with a recovery plan. Contents may have been overwritten.
        #[arg(long)]
        recoverable: bool,
    },
    /// Export selected filesystem records to a new tree with a SHA-256 manifest.
    FsCopy {
        #[command(flatten)]
        volume: Volume,
        #[command(flatten)]
        fallback: BackupOptions,
        /// Case-sensitive path inside the volume. Defaults to all named files.
        #[arg(long, default_value = "/")]
        path: String,
        /// Only consider recoverable deleted entries.
        #[arg(long)]
        deleted: bool,
        /// Maximum copied file count.
        #[arg(long, default_value_t = 100_000)]
        max_files: u64,
        /// Maximum total payload bytes.
        #[arg(long,default_value_t=u64::MAX)]
        max_output_bytes: u64,
        #[command(flatten)]
        dst: Destination,
    },
    /// Copy one filesystem record to a new file and report SHA-256.
    ///
    /// Check recovered contents independently, especially for deleted files.
    FsRecover {
        #[command(flatten)]
        volume: Volume,
        #[command(flatten)]
        fallback: BackupOptions,
        /// Record ID from fs-list for the same image and volume offset.
        #[arg(long)]
        id: u64,
        /// Recover an assessed deleted NTFS stream, zeroing bytes in reused clusters.
        #[arg(long)]
        partial_ntfs: bool,
        #[command(flatten)]
        dst: Destination,
    },
    /// List deleted FAT12/16/32 root entries. Contiguous free space is advisory.
    Deleted(Volume),
    /// Copy a deleted FAT12/16/32 root file. Assumes contiguous free clusters.
    ///
    /// Clusters may have been reused. Validate the recovered contents independently.
    Undelete {
        #[command(flatten)]
        volume: Volume,
        /// Absolute directory entry byte address from deleted.
        #[arg(long)]
        entry: u64,
        #[command(flatten)]
        dst: Destination,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Scheme {
    Gpt,
    Mbr,
}

#[derive(Args)]
struct TestdiskArgs {
    image: PathBuf,
    /// Comma-separated TestDisk operation. No paths or drive writes in scripts.
    script: String,
}

#[derive(Args)]
struct Volume {
    image: PathBuf,
    /// Volume start in bytes.
    #[arg(long, default_value_t = 0)]
    offset: u64,
}

#[derive(Args)]
struct Detection {
    /// Include less distinctive signatures.
    #[arg(long)]
    extended: bool,
    /// Comma-separated format families to test.
    #[arg(long, value_delimiter = ',')]
    formats: Vec<String>,
    /// Use additional PhotoRec-style signatures.
    #[arg(long)]
    signature_file: Option<PathBuf>,
    /// Include partial matches.
    #[arg(long)]
    partial: bool,
    /// Maximum number of bytes to identify.
    #[arg(long, default_value_t=Options::default().max_file_size)]
    max_file_size: u64,
}
impl Detection {
    fn options(self) -> Options {
        Options {
            formats: self.formats,
            extended: self.extended,
            partial: self.partial,
            max_file_size: self.max_file_size,
            signature_file: self.signature_file,
            ..Options::default()
        }
    }
}

#[derive(Args)]
struct SaveDisk {
    image: PathBuf,
    #[arg(long, default_value_t = 512)]
    sector_size: u32,
    #[command(flatten)]
    dst: Destination,
}

#[derive(Args)]
struct BackupOptions {
    /// Use a validated FAT32, exFAT or NTFS backup when the primary is unusable.
    #[arg(long, requires = "length")]
    use_backup: bool,
    /// Exact volume length in bytes, including the final backup sector.
    #[arg(long, requires = "use_backup")]
    length: Option<u64>,
    /// Logical sector size for the backup boot region. Defaults to 512.
    #[arg(long, requires = "use_backup")]
    sector_size: Option<u32>,
}
impl BackupOptions {
    fn selected(&self) -> Option<filesystem::Backup> {
        self.length.map(|length| filesystem::Backup {
            length,
            sector: self.sector_size.unwrap_or(512),
        })
    }
}

#[derive(Args)]
struct Bounds {
    #[command(flatten)]
    volume: Volume,
    /// Exact length of the selected volume in bytes.
    #[arg(long)]
    length: u64,
    /// Logical sector size in bytes.
    #[arg(long, default_value_t = 512)]
    sector_size: u32,
}

#[derive(Args)]
struct CopyVolume {
    #[command(flatten)]
    bounds: Bounds,
    #[command(flatten)]
    dst: Destination,
}

#[derive(Args)]
struct ExtSelection {
    /// Select zero-based ext block groups, comma-separated.
    #[arg(long, value_delimiter = ',')]
    ext_group: Vec<u64>,
    /// Select whole ext groups by one-based inode number, comma-separated.
    #[arg(long, value_delimiter = ',')]
    ext_inode: Vec<u64>,
}

#[derive(Args)]
struct Search {
    #[command(flatten)]
    selection: ExtSelection,
    image: PathBuf,
    /// Absolute start in bytes.
    #[arg(long, default_value_t = 0)]
    offset: u64,
    /// Bytes to scan (default through end of image).
    #[arg(long)]
    length: Option<u64>,
    /// Interpret a supported PhotoRec /cmd search script.
    #[arg(long,group="photorec_selection",conflicts_with_all=["formats","offset","length","unallocated","fragments","alignment","extended","partial","ext_group","ext_inode"])]
    photorec_cmd: Option<String>,
    /// Load remaining PhotoRec ranges from a session. Always use the explicitly chosen image.
    #[arg(long,group="photorec_selection",conflicts_with_all=["formats","offset","length","unallocated","fragments","alignment","extended","partial","ext_group","ext_inode"])]
    photorec_session: Option<PathBuf>,
    /// Logical sector size for PhotoRec command or session selection (default 512).
    #[arg(long, requires = "photorec_selection")]
    sector_size: Option<u32>,
    /// Only examine file starts on this byte grid relative to --offset (512 to 65536).
    #[arg(long)]
    alignment: Option<u32>,
    /// Scan only free runs of the filesystem starting at --offset.
    #[arg(long)]
    unallocated: bool,
    /// Try bounded multi-run and reordered recovery for PNG, JPEG, gzip, ZIP and Ogg (slow).
    #[arg(long)]
    fragments: bool,
    /// Physical block size in bytes for --fragments (power of two, 512–65536).
    #[arg(long, requires="fragments", default_value_t=Options::default().fragment_block_size)]
    fragment_block_size: u64,
    /// Parallel scanner workers (1 to 32).
    #[arg(long, default_value_t=Options::default().threads)]
    threads: usize,
    /// Scan chunk size in bytes.
    #[arg(long, default_value_t=Options::default().chunk_size)]
    chunk_size: usize,
    /// Maximum bytes per recovered file.
    #[arg(long, default_value_t=Options::default().max_file_size)]
    max_file_size: u64,
    /// Maximum file count.
    #[arg(long, default_value_t=Options::default().max_files)]
    max_files: u64,
    /// Maximum total recovered bytes.
    #[arg(long, default_value_t=Options::default().max_output_bytes)]
    max_output_bytes: u64,
    /// Comma-separated format families, e.g. jpg,png (default all enabled).
    #[arg(long, value_delimiter = ',')]
    formats: Vec<String>,
    /// Include hits inside other files.
    #[arg(long)]
    embedded: bool,
    /// Include incomplete files when supported.
    #[arg(long)]
    partial: bool,
    /// Enable extra signatures with estimated boundaries.
    #[arg(long)]
    extended: bool,
    /// Include extended formats, permissive PhotoRec estimates and original suffixes.
    #[arg(long)]
    photorec_compat: bool,
    /// Preserve complete zero-filled TAR records of this many 512-byte blocks (1–65536).
    #[arg(long)]
    tar_blocking_factor: Option<u32>,
    /// Classify findings with a local model from train.
    #[arg(long)]
    ai_model: Option<PathBuf>,
    /// Add PhotoRec .sig subset signatures (estimates only).
    #[arg(long)]
    signature_file: Option<PathBuf>,
}

fn line(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    writeln!(out)
}

fn search(
    out: &mut impl Write,
    args: Search,
    dst: Option<&Path>,
    previous: Option<&Path>,
    json: bool,
    quiet: bool,
    cancel: &Cancel,
) -> io::Result<()> {
    let mut opts = Options {
        offset: args.offset,
        length: args.length,
        alignment: args.alignment,
        ext_selection: None,
        scope: None,
        fragment_pass: false,
        unformat_sector: None,
        mode_ext2: false,
        paranoid_no: false,
        unallocated: args.unallocated,
        fragments: args.fragments,
        fragment_block_size: args.fragment_block_size,
        threads: args.threads,
        chunk_size: args.chunk_size,
        max_file_size: args.max_file_size,
        max_files: args.max_files,
        max_output_bytes: args.max_output_bytes,
        formats: args.formats,
        embedded: args.embedded,
        partial: args.partial,
        extended: args.extended,
        photorec_compat: args.photorec_compat,
        tar_blocking_factor: args.tar_blocking_factor,
        ai_model: args.ai_model,
        signature_file: args.signature_file,
    };
    if let Some(script) = &args.photorec_cmd {
        let command =
            rescue::photorec_cmd::parse_with_signatures(script, opts.signature_file.take())?
                .with_scan_buffers(opts.threads, opts.chunk_size)?;
        let selected = command.resolve(&args.image, args.sector_size.unwrap_or(512), cancel)?;
        // Resource limits, user-selected output policy and the optional
        // classifier are independent of PhotoRec's search script.
        opts = Options {
            max_file_size: opts.max_file_size,
            max_files: opts.max_files,
            max_output_bytes: opts.max_output_bytes,
            embedded: opts.embedded,
            photorec_compat: opts.photorec_compat,
            tar_blocking_factor: opts.tar_blocking_factor,
            ai_model: opts.ai_model,
            ..selected
        };
    }
    let bar = if quiet || json {
        ProgressBar::hidden()
    } else {
        ProgressBar::new(0).with_style(
            ProgressStyle::with_template("{bytes}/{total_bytes} {bytes_per_sec} {msg}").unwrap(),
        )
    };
    let mut written = Ok(());
    let event = |event: Event| {
        if written.is_err() {
            return;
        }
        written = match &event {
            Event::Progress(_) if quiet => Ok(()),
            _ if json => line(out, &event),
            Event::Progress(s) => {
                bar.set_length(s.total);
                bar.set_position(s.scanned);
                bar.set_message(format!(
                    "{} files, {} bytes found, {} bytes in flight",
                    s.files, s.bytes, s.in_flight_bytes
                ));
                Ok(())
            }
            Event::Found(f) => bar.suspend(|| {
                write!(
                    out,
                    "{}\t{} bytes\t{}\t{:?}\t{}\t{}\t{}",
                    f.offset,
                    f.size,
                    f.extension,
                    f.integrity,
                    f.filename.as_deref().unwrap_or("-"),
                    f.sha256.as_deref().unwrap_or("-"),
                    f.prediction
                        .as_ref()
                        .map(|p| format!("{:?} ({:.3})", p.label, p.similarity))
                        .unwrap_or_default()
                )?;
                for run in &f.fragments {
                    write!(out, "\tfragment offset={} bytes={}", run.offset, run.size)?;
                }
                writeln!(out)
            }),
        };
        if written.is_err() {
            cancel.cancel();
        }
    };
    let groups = &args.selection.ext_group;
    let inodes = &args.selection.ext_inode;
    let result = match (args.photorec_session.as_ref(), previous, dst) {
        (Some(session), None, _) => rescue::photorec_session::run(
            &args.image,
            session,
            args.sector_size.unwrap_or(512),
            dst,
            &opts,
            cancel,
            event,
        ),
        (Some(_), Some(_), _) => return Err(io::Error::other("choose one continuation source")),
        (None, Some(prior), Some(output)) => rescue::resume_targeted(
            &args.image,
            prior,
            output,
            &opts,
            groups,
            inodes,
            cancel,
            event,
        ),
        _ => rescue::run_targeted(&args.image, dst, &opts, groups, inodes, cancel, event),
    };
    bar.finish_and_clear();
    written?;
    let s = result?;
    if json {
        line(out, &json!({"event":"summary","data":s}))
    } else {
        if s.skipped_unselected > 0 {
            writeln!(
                out,
                "{} bytes outside selected ext groups",
                s.skipped_unselected
            )?;
        }
        if opts.unallocated {
            writeln!(
                out,
                "Free space only, {} bytes skipped outside free runs",
                s.skipped_allocated
            )?;
        }
        if s.fragment_block_size != 0 {
            writeln!(
                out,
                "Fragment search ({} bytes/block): {} recovered, {} ambiguous, {} reached search limit",
                s.fragment_block_size, s.fragmented, s.fragment_ambiguous, s.fragment_limited
            )?;
        }
        writeln!(
            out,
            "Scanned {}/{} bytes in {} ms, {} candidates, {} rejected, {} files ({} bytes){}",
            s.scanned,
            s.total,
            s.elapsed_ms,
            s.candidates,
            s.rejected,
            s.files,
            s.bytes,
            if s.cancelled { " [cancelled]" } else { "" }
        )
    }
}

fn show_layout(out: &mut impl Write, json: bool, l: disk::Layout) -> io::Result<()> {
    show_table(out, json, l, false)
}

fn show_table(out: &mut impl Write, json: bool, l: disk::Layout, lba: bool) -> io::Result<()> {
    if json {
        line(out, &l)?;
    } else {
        writeln!(
            out,
            "{}  {} bytes  {} bytes/sector",
            l.scheme, l.size, l.sector_size
        )?;
        if let Some(g) = &l.geometry {
            writeln!(
                out,
                "CHS geometry  {}/{}/{}",
                g.cylinders, g.heads, g.sectors_per_track
            )?;
        }
        let coordinates = if lba {
            "Start LBA\tEnd LBA\tSectors\t"
        } else if l.geometry.is_some() {
            "Start CHS\tEnd CHS\t"
        } else {
            ""
        };
        writeln!(
            out,
            "Slot\t{coordinates}Offset\tBytes\tKind\tFilesystem\tSource\tName"
        )?;
        for (i, p) in l.partitions.into_iter().enumerate() {
            write!(
                out,
                "{}\t",
                p.order.map_or_else(|| "-".into(), |s| s.to_string())
            )?;
            if let Some(range) = l.geometry.as_ref().and_then(|g| g.ranges.get(i)) {
                if lba {
                    write!(
                        out,
                        "{}\t{}\t{}\t",
                        range.start_lba,
                        range.end_lba,
                        range.end_lba - range.start_lba + 1
                    )?;
                } else {
                    write!(out, "{}\t{}\t", range.start, range.end)?;
                }
            }
            writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{:?}",
                p.offset,
                p.size,
                p.kind,
                p.filesystem.as_deref().unwrap_or("-"),
                p.source,
                p.name
            )?;
        }
        for w in l.warnings {
            writeln!(out, "Warning: {w}")?;
        }
    }

    Ok(())
}

fn run_testdisk(
    out: &mut impl Write,
    json: bool,
    quiet: bool,
    args: TestdiskArgs,
    copy: Option<(&Path, u64, u64)>,
    cancel: &Cancel,
) -> io::Result<()> {
    use rescue::testdisk_cmd::{self, Event, Operation, Report};
    let parsed = testdisk_cmd::parse(&args.script)?;
    let fullpath = !matches!(
        parsed.operation,
        Operation::List {
            fullpathname: false,
            ..
        } | Operation::BootList {
            fullpathname: false,
            ..
        }
    );
    let (dest, files, bytes) = copy.map_or((None, 0, 0), |(p, n, b)| (Some(p), n, b));
    let mut written = 0u64;
    let mut count = 0u64;
    let mut last = None;
    let bar = if !quiet && !json && matches!(parsed.operation, Operation::Copy) {
        ProgressBar::new(0).with_style(
            ProgressStyle::with_template("{bytes}/{total_bytes} {bytes_per_sec}").unwrap(),
        )
    } else {
        ProgressBar::hidden()
    };
    let result = parsed.execute(&args.image, dest, files, bytes, cancel, |row| match row {
        Event::Progress { bytes, total } => {
            bar.set_length(total);
            bar.set_position(bytes);
            if json
                && !quiet
                && (bytes == total
                    || last.is_none_or(|t: std::time::Instant| t.elapsed().as_millis() >= 200))
            {
                line(
                    out,
                    &json!({"event":"progress","data":{"bytes":bytes,"total":total}}),
                )?;
                last = Some(std::time::Instant::now());
            }
            Ok(())
        }
        Event::Superblock(hit) => {
            if json {
                line(out, &hit)
            } else {
                writeln!(
                    out,
                    "{} superblock found at sector {} (block={}, blocksize={}), image byte {}",
                    hit.record.filesystem,
                    hit.sector,
                    hit.record.block,
                    hit.record.block_size,
                    hit.record.offset
                )
            }
        }
        Event::Dump { offset, hex } => {
            if json {
                line(out, &json!({"offset":offset,"hex":hex}))
            } else {
                for (i, bytes) in hex.as_bytes().chunks(32).enumerate() {
                    writeln!(
                        out,
                        "{:016x}  {}",
                        offset + (16 * i) as u64,
                        String::from_utf8_lossy(bytes)
                    )?;
                }
                Ok(())
            }
        }
        Event::Listed(entry) => {
            if json {
                line(out, &entry)
            } else {
                let name = if fullpath {
                    &entry.path
                } else {
                    entry.path.rsplit('/').next().unwrap_or(&entry.path)
                };
                writeln!(
                    out,
                    "{}\t{}\t{}\t{:?}",
                    entry.id,
                    entry.size,
                    if entry.deleted {
                        "deleted"
                    } else if entry.directory {
                        "directory"
                    } else {
                        "file"
                    },
                    name
                )
            }
        }
        Event::Copied(record) => {
            written = written.saturating_add(record.entry.size);
            count += 1;
            if json {
                if !quiet && last.is_none_or(|t: std::time::Instant| t.elapsed().as_millis() >= 200)
                {
                    line(
                        out,
                        &json!({"event":"progress","data":{"bytes":written,"files":count}}),
                    )?;
                    last = Some(std::time::Instant::now());
                }
                line(out, &json!({"event":"found","data":record}))
            } else {
                writeln!(
                    out,
                    "{}\t{}\t{}",
                    record.entry.size, record.sha256, record.output
                )
            }
        }
    });
    bar.finish_and_clear();
    match result? {
        Report::Table(report) => {
            if json {
                line(out, &json!({"event":"summary","data":report}))
            } else {
                writeln!(
                    out,
                    "{}\nSaved {}-byte image copy",
                    report.detail, report.bytes
                )
            }
        }
        Report::Repaired(repair) => {
            if json {
                line(out, &json!({"event":"summary","data":repair}))
            } else {
                writeln!(
                    out,
                    "{}\nSaved {}-byte image copy",
                    repair.detail, repair.bytes
                )?;
                if let Some(hash) = repair.sha256 {
                    writeln!(out, "SHA-256 {hash}")?;
                }
                Ok(())
            }
        }
        Report::Imaged(image) => {
            if json {
                line(out, &json!({"event":"summary","data":image}))
            } else {
                writeln!(
                    out,
                    "Saved {} bytes from image byte {}, SHA-256 {}",
                    image.bytes, image.offset, image.sha256
                )
            }
        }
        Report::Superblocks { found } => {
            if json {
                line(out, &json!({"event":"summary","data":{"found":found}}))
            } else {
                writeln!(out, "{found} superblocks")
            }
        }
        Report::Headers(status) => {
            if json {
                line(out, &json!({"event":"summary","data":status}))
            } else {
                let state = |valid| if valid { "OK" } else { "Bad" };
                writeln!(
                    out,
                    "{} primary at byte {}  {}",
                    status.filesystem,
                    status.primary.offset,
                    state(status.primary.valid)
                )?;
                if let (Some(backup), Some(same)) = (status.backup, status.identical) {
                    writeln!(
                        out,
                        "Backup at byte {}  {}",
                        backup.offset,
                        state(backup.valid)
                    )?;
                    writeln!(out, "Copies {}", if same { "match" } else { "differ" })?;
                }
                Ok(())
            }
        }
        Report::Layout {
            layout,
            backup_sha256: Some(hash),
        } if json => {
            let mut data = serde_json::to_value(layout)?;
            data["backup_sha256"] = hash.into();
            line(out, &data)
        }
        Report::Layout {
            layout,
            backup_sha256,
        } => {
            show_layout(out, json, layout)?;
            if let Some(hash) = backup_sha256 {
                writeln!(out, "Partition log SHA-256 {hash}")?;
            }
            Ok(())
        }
        Report::Listed { entries } => {
            if json {
                line(out, &json!({"event":"summary","data":{"entries":entries}}))
            } else {
                writeln!(out, "{entries} entries")
            }
        }
        Report::Copied(summary) => {
            if json {
                line(out, &json!({"event":"summary","data":summary}))
            } else {
                report(out, false, &summary)
            }
        }
    }
}

fn mbr_selection(
    volumes: &[u64],
    logical: &[u64],
    active: Option<u64>,
    types: &[String],
) -> io::Result<Vec<disk::MbrPartition>> {
    use std::collections::{BTreeMap, BTreeSet};
    let starts = volumes.iter().copied().collect::<BTreeSet<_>>();
    let chain = logical.iter().copied().collect::<BTreeSet<_>>();
    if starts.len() != volumes.len()
        || chain.len() != logical.len()
        || !chain.is_subset(&starts)
        || active.is_some_and(|p| !starts.contains(&p) || chain.contains(&p))
    {
        return Err(io::Error::other(
            "use distinct volume offsets, logical offsets from that selection and an active primary only",
        ));
    }
    let mut kinds = BTreeMap::new();
    for pair in types {
        let bad =
            || io::Error::other("expected an MBR type as decimal byte offset:hexadecimal type");
        let (start, hex) = pair.split_once(':').ok_or_else(bad)?;
        let start = start.parse::<u64>().map_err(|_| bad())?;
        let hex = hex.strip_prefix("0x").unwrap_or(hex);
        if hex.len() > 2 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let kind = u8::from_str_radix(hex, 16).map_err(|_| bad())?;
        if !starts.contains(&start) || kinds.insert(start, kind).is_some() {
            return Err(io::Error::other(
                "each type override must name a unique selected volume",
            ));
        }
    }
    Ok(volumes
        .iter()
        .map(|&offset| disk::MbrPartition {
            offset,
            logical: chain.contains(&offset),
            active: Some(offset) == active,
            kind: kinds.get(&offset).copied(),
        })
        .collect())
}

fn acquisition(
    out: &mut impl Write,
    json: bool,
    quiet: bool,
    cancel: &Cancel,
    run: impl FnOnce(&mut dyn FnMut(u64, u64)) -> io::Result<rescue::acquire::Report>,
) -> io::Result<()> {
    let bar = if quiet || json {
        ProgressBar::hidden()
    } else {
        ProgressBar::new(0).with_style(
            ProgressStyle::with_template("{bytes}/{total_bytes} {bytes_per_sec}").unwrap(),
        )
    };
    let mut written = Ok(());
    let mut latest = None;
    let report = run(&mut |done, total| {
        bar.set_length(total);
        bar.set_position(done);
        if json
            && !quiet
            && written.is_ok()
            && (done == total
                || latest.is_none_or(|t: std::time::Instant| t.elapsed().as_millis() >= 200))
        {
            written = line(
                out,
                &json!({"event":"progress","data":{"bytes":done,"total":total}}),
            );
            latest = Some(std::time::Instant::now());
            if written.is_err() {
                cancel.cancel();
            }
        }
    });
    bar.finish_and_clear();
    written?;
    let report = report?;
    if json {
        line(out, &json!({"event":"summary","data":report}))?;
    } else {
        writeln!(
            out,
            "Saved {} bytes, {} unreadable sectors, SHA-256 {}",
            report.bytes, report.failed_sectors, report.sha256
        )?;
        if report.failed_sectors > 0 {
            writeln!(
                out,
                "Warning: some sectors were replaced with zeroes. Review bad-sectors.jsonl."
            )?;
        }
    }
    Ok(())
}

fn execute(cli: Cli, cancel: &Cancel, out: &mut impl Write) -> io::Result<()> {
    use Command::*;
    let Cli {
        command,
        json,
        quiet,
    } = cli;
    match command {
        Mcp(_) => return Err(io::Error::other("nested MCP servers are not allowed")),
        Acquire {
            source,
            output,
            resume,
            salvage,
            sector_size,
        } => {
            let options = rescue::acquire::Options {
                resume,
                salvage,
                sector_size,
            };
            acquisition(out, json, quiet, cancel, |progress| {
                rescue::acquire::acquire(&source, &output, &options, cancel, progress)
            })?;
        }
        Devices { granted } => {
            let disks = match granted {
                Some(list) => list,
                None => rescue::devices::list(cancel)?,
            };
            if !json {
                writeln!(out, "Device\tBytes\tLogical sector\tModel")?;
            }
            for disk in disks {
                if json {
                    line(out, &disk)?;
                } else {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{:?}",
                        disk.path.display(),
                        disk.size,
                        disk.sector_size,
                        disk.model
                    )?;
                }
            }
        }
        AcquireDisk {
            disk,
            granted,
            output,
            resume,
            salvage,
        } => {
            let device = match granted {
                Some(d) => d,
                None => rescue::devices::Device::select(&disk, cancel)?,
            };
            acquisition(out, json, quiet, cancel, |progress| {
                rescue::acquire::acquire_disk(&device, &output, resume, salvage, cancel, progress)
            })?;
        }
        Assemble {
            image,
            map,
            format,
            sha256,
            reorder,
            raw,
            dst,
        } => {
            use std::io::Read;
            if !raw && format.is_none() && sha256.is_none() {
                return Err(io::Error::other(
                    "supply --format, --sha256 or --raw for an unverified export",
                ));
            }
            const LIMIT: u64 = 8 << 20;
            if !map.metadata()?.is_file() {
                return Err(io::Error::other("expected a regular map file"));
            }
            let mut buf = Vec::new();
            std::fs::File::open(map)?
                .take(LIMIT + 1)
                .read_to_end(&mut buf)?;
            if buf.len() as u64 > LIMIT {
                return Err(io::Error::other("fragment map exceeds 8 MiB"));
            }
            let fragments: Vec<rescue::Fragment> = serde_json::from_slice(&buf)?;
            let checks = rescue::assembly::Checks {
                format: format.as_deref(),
                sha256: sha256.as_deref(),
                reorder,
            };
            let report =
                rescue::assembly::assemble(&image, &dst.output, &fragments, checks, cancel)?;
            if json {
                line(out, &report)?;
            } else {
                writeln!(
                    out,
                    "{} bytes from {} fragments, {} orders checked, SHA-256 {}",
                    report.bytes,
                    report.fragments.len(),
                    report.orders_checked,
                    report.sha256
                )?;
                if raw {
                    writeln!(
                        out,
                        "Unverified export. No expected digest or format was supplied."
                    )?;
                }
            }
        }
        Scan(args) => search(out, args, None, None, json, quiet, cancel)?,
        Recover {
            search: args,
            dst,
            continue_from,
        } => search(
            out,
            args,
            Some(&dst.output),
            continue_from.as_deref(),
            json,
            quiet,
            cancel,
        )?,
        Verify { dir } => {
            let v = rescue::verify_with_cancel(&dir, cancel)?;
            if json {
                line(out, &v)?;
            } else {
                writeln!(
                    out,
                    "{} checked, {} failed, {} extra, completed = {}",
                    v.checked, v.failed, v.extra, v.completed
                )?;
                for e in &v.examples {
                    writeln!(out, "{e:?}")?;
                }
            }
            if !v.ok() {
                return Err(io::Error::other("verification failed"));
            }
        }
        Formats { extended } => {
            let list = rescue::supported_formats(extended);
            if json {
                line(out, &list)?;
            } else {
                for f in list {
                    writeln!(
                        out,
                        "{}\t{}\t{}",
                        f.extension,
                        if f.structured {
                            "structured"
                        } else {
                            "estimated"
                        },
                        f.description
                    )?;
                }
            }
        }
        Train { samples, dst } => {
            let classes = ai::train_with_cancel(&samples, &dst.output, cancel)?;
            if json {
                line(out, &json!({"classes":classes}))?;
            } else {
                writeln!(out, "Trained {classes} classes")?;
            }
        }
        Testdisk(args) => run_testdisk(out, json, quiet, args, None, cancel)?,
        TestdiskCopy {
            args,
            dst,
            max_files,
            max_output_bytes,
        } => run_testdisk(
            out,
            json,
            quiet,
            args,
            Some((&dst.output, max_files, max_output_bytes)),
            cancel,
        )?,
        Inspect {
            image,
            sector_size,
            architecture,
            lba,
            heads,
            sectors_per_track,
            deep,
        } => {
            let mut layout = disk::inspect_as(&image, sector_size, deep, architecture, cancel)?;
            if lba || heads.is_some() || sectors_per_track.is_some() {
                layout.set_geometry(heads.unwrap_or(255), sectors_per_track.unwrap_or(63))?;
            }
            show_table(out, json, layout, lba)?;
        }
        ClearMbr(d) => action(
            out,
            json,
            disk::clear_mbr(&d.image, &d.dst.output, d.sector_size, cancel)?,
        )?,
        RestoreMbrCode(d) => action(
            out,
            json,
            disk::restore_mbr_code(&d.image, &d.dst.output, d.sector_size, cancel)?,
        )?,
        SaveBackup(d) => digest(
            out,
            json,
            disk::save_backup(&d.image, &d.dst.output, d.sector_size, cancel)?,
        )?,
        SaveHeaders(d) => digest(
            out,
            json,
            disk::save_headers(&d.image, &d.dst.output, d.sector_size, cancel)?,
        )?,
        BackupIndex { backup } => {
            for item in disk::backup_index(&backup, cancel)? {
                report(out, json, &item)?;
            }
        }
        LoadBackup {
            image,
            backup,
            sector_size,
            entry,
        } => show_layout(
            out,
            json,
            disk::load_backup(&image, &backup, sector_size, entry, cancel)?,
        )?,
        ReplayJournal {
            volume: v,
            dst,
            length,
            external_journal,
        } => {
            let report = filesystem::replay_range(
                &v.image,
                external_journal.as_deref(),
                &dst.output,
                v.offset,
                length,
                cancel,
            )?;
            if json {
                line(out, &report)?;
            } else {
                match report {
                    filesystem::JournalReport::Ext(r) => {
                        writeln!(
                            out,
                            "ext journal replayed on copy, {} committed transactions, {} blocks, {} revokes",
                            r.transactions, r.blocks, r.revokes
                        )?;
                        if r.external_journal {
                            writeln!(
                                out,
                                "The copy retains the external journal reference. Inspect it unmounted and keep the original journal separate."
                            )?;
                        }
                        if r.incomplete_tail {
                            writeln!(out, "Skipped incomplete transaction at the end of the log.")?;
                        }
                    }
                    filesystem::JournalReport::Hfs(r) => {
                        writeln!(
                            out,
                            "HFS journal replayed on copy, {} transactions, {} blocks, {} without payload checksums",
                            r.transactions, r.blocks, r.unchecked_blocks
                        )?;
                    }
                }
            }
        }
        RepairBoot {
            image,
            offset,
            length,
            sector_size,
            dst,
        } => {
            let action =
                rescue::boot::repair(&image, &dst.output, offset, length, sector_size, cancel)?;
            if json {
                line(out, &json!({"repaired":true,"action":action}))?;
            } else {
                writeln!(out, "{action}")?;
            }
        }
        RepairGpt {
            image,
            dst,
            sector_size,
        } => {
            disk::repair_gpt(&image, &dst.output, sector_size, cancel)?;
            if json {
                line(out, &json!({"repaired":true}))?;
            } else {
                writeln!(out, "Wrote repaired copy")?;
            }
        }
        WriteLayout {
            image,
            map,
            sector_size,
            dst,
        } => show_layout(
            out,
            json,
            disk::layout_from_file(&image, &map, &dst.output, sector_size, cancel)?,
        )?,
        Rebuild {
            image,
            scheme,
            volumes,
            backup_record,
            logical,
            active,
            mbr_type,
            sector_size,
            dst,
        } => {
            let (name, table) = match scheme {
                Scheme::Gpt => {
                    if !logical.is_empty() || active.is_some() || !mbr_type.is_empty() {
                        return Err(io::Error::other(
                            "logical, active and mbr-type require --scheme mbr",
                        ));
                    }
                    ("GPT", disk::Table::Gpt)
                }
                Scheme::Mbr => ("MBR", disk::Table::Mbr),
            };
            let selection = mbr_selection(&volumes, &logical, active, &mbr_type)?;
            disk::rebuild_with_backups(
                &image,
                &dst.output,
                sector_size,
                table,
                &selection,
                &backup_record,
                cancel,
            )?;
            if json {
                line(
                    out,
                    &json!({"rebuilt":true,"scheme":name,"volumes":volumes,"backup_record":backup_record,"logical":logical,"active":active,"mbr_type":mbr_type}),
                )?;
            } else {
                writeln!(
                    out,
                    "Wrote image copy with rebuilt {name} and {} partitions",
                    volumes.len()
                )?;
            }
        }
        Fidentify {
            hints,
            check,
            time,
            max_files,
            max_file_size,
            inputs,
        } => {
            let request = rescue::IdentifyRequest {
                hints,
                check,
                time,
                max_files,
                max_file_size,
            };
            request.run(&inputs, cancel, |index, relative, label| {
                if json {
                    let path = relative
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    return line(
                        out,
                        &json!({"input":index,"path":path,"identification":label}),
                    );
                }
                let mut path = inputs[index].clone();
                if path.is_dir() {
                    path.push(relative);
                }
                let name = path.to_string_lossy();
                let name = if name.chars().any(char::is_control) {
                    std::borrow::Cow::Owned(format!("{path:?}"))
                } else {
                    name
                };
                let Some(label) = label else {
                    return writeln!(out, "{name}: unknown");
                };
                write!(out, "{name}: {}", label.extension)?;
                if let Some(n) = label.size {
                    write!(out, " file_size={n}")?;
                    if n != label.file_size {
                        write!(out, " original={}", label.file_size)?;
                    }
                }
                if let Some(stamp) = label.time {
                    write!(out, " time={stamp}")?;
                }
                writeln!(out)
            })?;
        }
        IdentifyTree {
            dir,
            max_files,
            flags,
        } => {
            let opts = Options {
                max_files,
                ..flags.options()
            };
            rescue::identify_tree(&dir, &opts, cancel, |relative, info| {
                if json {
                    let name = relative
                        .components()
                        .map(|p| p.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    line(out, &json!({"path":name,"identification":info}))
                } else if let Some(info) = info {
                    writeln!(
                        out,
                        "{relative:?}\t{} ({})\t{} of {} bytes\t{:?}",
                        info.extension, info.family, info.size, info.file_size, info.integrity
                    )
                } else {
                    writeln!(out, "{relative:?}\tUnknown file type")
                }
            })?;
        }
        Identify { image, flags } => {
            let info = rescue::identify(&image, &flags.options(), cancel)?;
            if json {
                line(out, &info)?
            } else if let Some(info) = info {
                writeln!(
                    out,
                    "{} ({})\t{} of {} bytes\t{:?}",
                    info.extension, info.family, info.size, info.file_size, info.integrity
                )?
            } else {
                writeln!(out, "Unknown file type")?
            }
        }
        ExtSuperblocks { volume: v, length } => {
            for s in rescue::ext::superblocks(&v.image, v.offset, length, cancel)? {
                report(out, json, &s)?;
            }
        }
        ExtRanges {
            volume: v,
            selection: s,
        } => {
            for r in
                rescue::ext::target_ranges(&v.image, v.offset, &s.ext_group, &s.ext_inode, cancel)?
            {
                report(out, json, &r)?;
            }
        }
        InspectNtfs(Bounds {
            volume: v,
            length,
            sector_size,
        }) => report(
            out,
            json,
            &rescue::ntfs::inspect_boot_rebuild(&v.image, v.offset, length, sector_size, cancel)?,
        )?,
        RebuildNtfs(CopyVolume {
            bounds:
                Bounds {
                    volume: v,
                    length,
                    sector_size,
                },
            dst,
        }) => report(
            out,
            json,
            &rescue::ntfs::rebuild_boot(
                &v.image,
                &dst.output,
                v.offset,
                length,
                sector_size,
                cancel,
            )?,
        )?,
        CheckMft { volume: v, length } => report(
            out,
            json,
            &match length {
                None => rescue::ntfs::check_mft(&v.image, v.offset, cancel),
                Some(n) => rescue::ntfs::check_mft_in(&v.image, v.offset, n, cancel),
            }?,
        )?,
        RepairMft {
            volume: v,
            length,
            dst,
        } => report(
            out,
            json,
            &match length {
                None => rescue::ntfs::repair_mft(&v.image, &dst.output, v.offset, cancel),
                Some(n) => rescue::ntfs::repair_mft_in(&v.image, &dst.output, v.offset, n, cancel),
            }?,
        )?,
        CompareFat(Bounds {
            volume: v,
            length,
            sector_size,
        }) => {
            let (message, can_repair) =
                rescue::boot::compare_fat_report(&v.image, v.offset, length, sector_size, cancel)?;
            if json {
                line(out, &json!({"action":message,"can_repair":can_repair}))?
            } else {
                writeln!(out, "{message}")?
            }
        }
        RepairFat(CopyVolume {
            bounds:
                Bounds {
                    volume: v,
                    length,
                    sector_size,
                },
            dst,
        }) => action(
            out,
            json,
            rescue::boot::repair_fat(&v.image, &dst.output, v.offset, length, sector_size, cancel)?,
        )?,
        InitFatRoot(CopyVolume {
            bounds:
                Bounds {
                    volume: v,
                    length,
                    sector_size,
                },
            dst,
        }) => action(
            out,
            json,
            rescue::boot::init_fat_root(
                &v.image,
                &dst.output,
                v.offset,
                length,
                sector_size,
                cancel,
            )?,
        )?,
        RebuildFat(CopyVolume {
            bounds:
                Bounds {
                    volume: v,
                    length,
                    sector_size,
                },
            dst,
        }) => action(
            out,
            json,
            rescue::boot::rebuild_fat(
                &v.image,
                &dst.output,
                v.offset,
                length,
                sector_size,
                cancel,
            )?,
        )?,
        RepairHfs {
            volume: v,
            length,
            dst,
        } => digest(
            out,
            json,
            rescue::hfs::repair_header(&v.image, &dst.output, v.offset, length, cancel)?,
        )?,
        UnformatList(Bounds {
            volume: v,
            length,
            sector_size,
        }) => {
            if !json {
                writeln!(out, "ID\tOffset\tEstimated bytes\tCluster size\tPath")?;
            }
            let mut written = Ok(());
            let result = rescue::fatvol::unformat::list(
                &v.image,
                v.offset,
                length,
                sector_size,
                cancel,
                |entry| {
                    if written.is_ok() {
                        written = if json {
                            line(out, &entry)
                        } else {
                            writeln!(
                                out,
                                "{}\t{}\t{}\t{}\t{:?}",
                                entry.id, entry.offset, entry.size, entry.cluster_size, entry.path
                            )
                        };
                        if written.is_err() {
                            cancel.cancel()
                        }
                    }
                },
            );
            written?;
            result?;
        }
        UnformatRecover {
            copy:
                CopyVolume {
                    bounds:
                        Bounds {
                            volume: v,
                            length,
                            sector_size,
                        },
                    dst,
                },
            id,
        } => {
            let hash = rescue::fatvol::unformat::recover(
                &v.image,
                v.offset,
                length,
                sector_size,
                id,
                &dst.output,
                cancel,
            )?;
            if json {
                line(out, &json!({"estimated":true,"sha256":hash}))?
            } else {
                writeln!(
                    out,
                    "Estimated recovery, verify the contents independently. SHA-256 {hash}"
                )?
            }
        }
        FsList {
            fallback,
            volume: v,
            deleted,
            recoverable,
        } => {
            if !json {
                writeln!(
                    out,
                    "ID\tFilesystem\tBytes\tDirectory\tDeleted\tRecoverable (advisory)\tNTFS available %\tLost bytes\tPath"
                )?;
            }
            let mut written = Ok(());
            let visit = |e: filesystem::Entry| {
                if written.is_err() || (deleted && !e.deleted) || (recoverable && !e.recoverable) {
                    return;
                }
                written = if json {
                    line(out, &e)
                } else {
                    writeln!(
                        out,
                        "{}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}",
                        e.id,
                        e.filesystem,
                        e.size,
                        e.directory,
                        e.deleted,
                        e.recoverable,
                        e.recoverable_percent
                            .map_or_else(|| "-".into(), |v| v.to_string()),
                        e.lost_bytes.map_or_else(|| "-".into(), |v| v.to_string()),
                        e.path
                    )
                };
                if written.is_err() {
                    cancel.cancel();
                }
            };
            let result = match fallback.selected() {
                Some(backup) => {
                    filesystem::list_with_backup(&v.image, v.offset, backup, cancel, visit)
                }
                None => filesystem::list(&v.image, v.offset, cancel, visit),
            };
            written?;
            result?;
        }
        Metadata { image } => report(out, json, &rescue::metadata::read(&image, cancel)?)?,
        Organize {
            dir,
            restore_times,
            dst,
        } => {
            let result = rescue::organize(
                &dir,
                &dst.output,
                restore_times,
                cancel,
                |f, meta, time| {
                    if json {
                        line(
                            out,
                            &json!({"event":"found","data":{"file":f,"metadata":meta,"time_set":time}}),
                        )
                    } else {
                        writeln!(
                            out,
                            "{}\t{}",
                            f.filename.as_deref().unwrap_or("-"),
                            meta.date.as_deref().unwrap_or("-")
                        )
                    }
                },
            )?;
            if json {
                line(out, &json!({"event":"summary","data":result}))?
            } else {
                writeln!(
                    out,
                    "{} files, {} renamed, {} times set, {} unavailable",
                    result.files, result.renamed, result.times_set, result.times_unavailable
                )?
            }
        }
        Remaining { image, dir, dst } => report(
            out,
            json,
            &rescue::remaining(&image, &dir, &dst.output, cancel)?,
        )?,
        Dfxml { dir, dst } => {
            let files = rescue::dfxml(&dir, &dst.output, cancel)?;
            if json {
                line(out, &json!({"files":files}))?
            } else {
                writeln!(out, "Verified and exported {files} file records")?
            }
        }
        FsCopy {
            fallback,
            volume: v,
            path,
            deleted,
            max_files,
            max_output_bytes,
            dst,
        } => {
            let options = filesystem::CopyOptions {
                path,
                deleted_only: deleted,
                max_files,
                max_bytes: max_output_bytes,
            };
            let mut written = Ok(());
            let visit = |record: filesystem::CopyRecord| {
                if written.is_ok() {
                    written = if json {
                        line(out, &json!({"event":"found","data":record}))
                    } else {
                        writeln!(
                            out,
                            "{}\t{}\t{}",
                            record.entry.size, record.sha256, record.output
                        )
                    };
                    if written.is_err() {
                        cancel.cancel()
                    }
                }
            };
            let result = match fallback.selected() {
                Some(backup) => filesystem::copy_with_backup(
                    &v.image,
                    v.offset,
                    backup,
                    &dst.output,
                    &options,
                    cancel,
                    visit,
                ),
                None => filesystem::copy(&v.image, v.offset, &dst.output, &options, cancel, visit),
            };
            written?;
            let s = result?;
            if json {
                line(out, &json!({"event":"summary","data":s}))?
            } else {
                writeln!(
                    out,
                    "{} files, {} bytes, {} skipped{}",
                    s.files,
                    s.bytes,
                    s.skipped,
                    if s.limited { " (quota reached)" } else { "" }
                )?;
            }
        }
        FsRecover {
            volume: v,
            id,
            dst,
            fallback,
            partial_ntfs: true,
        } => {
            let r = match fallback.selected() {
                Some(backup) => filesystem::recover_partial_with_backup(
                    &v.image,
                    v.offset,
                    backup,
                    id,
                    &dst.output,
                    cancel,
                )?,
                None => rescue::ntfs::recover_partial(&v.image, v.offset, id, &dst.output, cancel)?,
            };
            if json {
                line(out, &r)?;
            } else {
                writeln!(
                    out,
                    "Deleted NTFS stream, {}% available by allocation, {} of {} bytes replaced with zeros. SHA-256 {}",
                    r.recoverable_percent, r.lost_bytes, r.size, r.sha256
                )?;
            }
        }
        FsRecover {
            volume: v,
            id,
            dst,
            fallback,
            partial_ntfs: false,
        } => digest(
            out,
            json,
            match fallback.selected() {
                Some(backup) => filesystem::recover_with_backup(
                    &v.image,
                    v.offset,
                    backup,
                    id,
                    &dst.output,
                    cancel,
                ),
                None => filesystem::recover(&v.image, v.offset, id, &dst.output, cancel),
            }?,
        )?,
        Deleted(v) => {
            if !json {
                writeln!(
                    out,
                    "Entry\tOffset\tBytes\tContiguous free (advisory)\tName"
                )?;
            }
            let mut written = Ok(());
            let result = fat::deleted(&v.image, v.offset, cancel, |d| {
                if written.is_err() {
                    return;
                }
                written = if json {
                    line(out, &d)
                } else {
                    writeln!(
                        out,
                        "{}\t{}\t{}\t{}\t{:?}",
                        d.entry, d.offset, d.size, d.contiguous_free, d.name
                    )
                };
                if written.is_err() {
                    cancel.cancel();
                }
            });
            written?;
            result?;
        }
        Export {
            image,
            dst,
            offset,
            length,
        } => digest(
            out,
            json,
            disk::export(&image, &dst.output, offset, length, cancel)?,
        )?,
        Undelete {
            volume: v,
            entry,
            dst,
        } => digest(
            out,
            json,
            fat::undelete(&v.image, v.offset, entry, &dst.output, cancel)?,
        )?,
    }
    Ok(())
}

fn report(
    out: &mut impl Write,
    json: bool,
    value: &(impl Serialize + std::fmt::Debug),
) -> io::Result<()> {
    if json {
        line(out, value)
    } else {
        writeln!(out, "{value:#?}")
    }
}

fn action(out: &mut impl Write, json: bool, message: String) -> io::Result<()> {
    if json {
        line(out, &json!({"action":message}))
    } else {
        writeln!(out, "{message}")
    }
}

fn digest(out: &mut impl Write, json: bool, hash: String) -> io::Result<()> {
    if json {
        line(out, &json!({"sha256":hash}))
    } else {
        writeln!(out, "SHA-256 {hash}")
    }
}

fn main() -> ExitCode {
    // The generated clap command builder can require over 1 MiB in debug
    // builds. MCP also rebuilds that parser while handling a request. Keep
    // both uses off the smaller Windows executable stack.
    match std::thread::Builder::new()
        .name("rescue-cli".into())
        .stack_size(8 << 20)
        .spawn(cli_main)
    {
        Ok(handle) => handle
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e)),
        Err(e) => {
            eprintln!("Cannot start Rescue: {e}");
            ExitCode::FAILURE
        }
    }
}

// Preserve PhotoRec's positional /d and /cmd form without ever feeding
// filesystem arguments back into the option parser as flags.
fn command_line(mut argv: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let first = 1 + argv
        .iter()
        .skip(1)
        .take_while(|s| *s == "--quiet" || *s == "--json")
        .count();
    let Some(tail) = argv.get(first..) else {
        return argv;
    };
    if let [single] = tail {
        if matches!(single.to_str(), Some("/v" | "/version" | "-version")) {
            argv[first] = "--version".into();
            return argv;
        }
        if matches!(single.to_str(), Some("/h" | "/help" | "/?" | "-help")) {
            argv[first] = "--help".into();
            return argv;
        }
    }
    if let [list, image] = tail
        && matches!(list.to_str(), Some("-l" | "-lu" | "/list" | "-list"))
    {
        let sectors = list == "-lu";
        let image = image.clone();
        argv.truncate(first);
        argv.push("inspect".into());
        argv.push(if sectors {
            "--lba".into()
        } else {
            "--heads=255".into()
        });
        argv.push("--".into());
        argv.push(image);
        return argv;
    }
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
        return argv;
    }
    if let [cmd, image, script] = tail
        && cmd == "/cmd"
    {
        let args = [
            "testdisk".into(),
            "--".into(),
            image.clone(),
            script.clone(),
        ];
        argv.truncate(first);
        argv.extend(args);
    } else if let [d, dest, cmd, image, script] = tail
        && (d == "/d" || d == "-d")
        && cmd == "/cmd"
    {
        let mut output = std::ffi::OsString::from("--output=");
        output.push(dest);
        if script.to_str().is_some_and(|s| {
            s.split(',').any(|token| {
                matches!(
                    token,
                    "advanced" | "analyse" | "analyze" | "delete" | "mbr_code"
                )
            })
        }) {
            let args = [
                "testdisk-copy".into(),
                output,
                "--".into(),
                image.clone(),
                script.clone(),
            ];
            argv.truncate(first);
            argv.extend(args);
            return argv;
        }
        let mut option = std::ffi::OsString::from("--photorec-cmd=");
        option.push(script);
        let args = ["recover".into(), output, option, "--".into(), image.clone()];
        argv.truncate(first);
        argv.extend(args);
    }
    argv
}

fn cli_main() -> ExitCode {
    let cli = Cli::parse_from(command_line(std::env::args_os().collect()));
    if let Command::Mcp(config) = cli.command {
        return match mcp::serve(config) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("rescue mcp: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let cancel = Cancel::default();
    // A failed stdout write also stops workers. Only SIGINT warrants exit 130.
    let interrupted = Cancel::default();
    let signal = interrupted.clone();
    let workers = cancel.clone();
    if !matches!(cli.command, Command::Formats { .. })
        && let Err(e) = ctrlc::set_handler(move || {
            signal.cancel();
            workers.cancel();
        })
    {
        eprintln!("Cannot install interrupt handler: {e}");
        return ExitCode::FAILURE;
    }
    let mut out = io::stdout().lock();
    match execute(cli, &cancel, &mut out).and_then(|_| out.flush()) {
        Err(e) if !interrupted.cancelled() => {
            eprintln!("rescue: {e}");
            ExitCode::FAILURE
        }
        _ if interrupted.cancelled() => {
            eprintln!("Cancelled");
            ExitCode::from(130)
        }
        _ => ExitCode::SUCCESS,
    }
}
