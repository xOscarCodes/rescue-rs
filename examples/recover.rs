//! cargo run --example recover -- disk.img new-output-directory
use rescue::{Cancel, Event, Options, run, verify};
use std::{env, io, path::PathBuf};
fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let image = args.next().expect("provide a raw disk image");
    let destination = args.next().expect("provide a new output directory");
    let stats = run(
        &image,
        Some(&destination),
        &Options::default(),
        &Cancel::default(),
        |event| {
            if let Event::Found(f) = event {
                println!(
                    "{:>12}  {:>12}  {:<8}  {:?}",
                    f.offset, f.size, f.extension, f.integrity
                )
            }
        },
    )?;
    println!(
        "Scanned {} bytes, recovered {} files",
        stats.scanned, stats.files
    );
    if !verify(&destination)?.ok() {
        return Err(io::Error::other("verification failed"));
    }
    Ok(())
}
