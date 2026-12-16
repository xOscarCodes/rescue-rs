//! Two surviving directory clusters on a volume with a lost BPB and FATs.
//! The file is not a member of any signature family selected in SCRIPT.
pub const SCRIPT: &str = "partition_none,blocksize,512,fileopt,everything,disable,bmp,enable,wholespace,search,status=unformat";
pub const SESSION: &str = "#1\nignored disk.img partition_none,255,blocksize,512,fileopt,everything,disable,bmp,enable,options,paranoid,keep_corrupted_file_no,wholespace,search,status=unformat,inter\n10-17\n20-23\n";

pub fn volume(ss: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; 128 * ss];
    let mut slot = |at: usize, name: &[u8; 11], cluster: u16, len: u32| {
        let b = &mut bytes[at..at + 32];
        b[..11].copy_from_slice(name);
        b[11] = if len == 0 { 0x10 } else { 0x20 };
        b[26..28].copy_from_slice(&cluster.to_le_bytes());
        b[28..32].copy_from_slice(&len.to_le_bytes());
    };
    for (lba, cluster, parent) in [(10, 3, 0), (16, 6, 3)] {
        slot(lba * ss, b".          ", cluster, 0);
        slot(lba * ss + 32, b"..         ", parent, 0);
    }
    slot(10 * ss + 64, b"CHILD      ", 6, 0);
    slot(16 * ss + 64, b"FOUNDIT BIN", 8, (2 * ss + 5) as u32);
    bytes[20 * ss..22 * ss + 5].fill(0x5a);
    bytes[22 * ss + 5..24 * ss].fill(0xab);
    bytes
}
