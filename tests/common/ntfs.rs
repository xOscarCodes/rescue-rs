//! Small NTFS image shared by the MFT and boot reconstruction tests.
pub const BASE: usize = 1024;
pub const SECTOR: usize = 512;
pub const RECORD: usize = 1024;
pub const CLUSTERS: usize = 128;
pub const PRIMARY: usize = 16;
pub const MIRROR: usize = 72;
pub const MAP: usize = 80;

pub fn set<const N: usize>(b: &mut [u8], pos: usize, bytes: [u8; N]) {
    b[pos..pos + N].copy_from_slice(&bytes);
}

pub fn resident(ty: u32, value: &[u8]) -> Vec<u8> {
    let mut a = vec![0; (24 + value.len()).next_multiple_of(8)];
    set(&mut a, 0, ty.to_le_bytes());
    set(&mut a, 16, (value.len() as u32).to_le_bytes());
    a[20] = 24;
    a[24..24 + value.len()].copy_from_slice(value);
    a
}

pub fn data(cluster: usize, start: usize, size: usize) -> Vec<u8> {
    let mut a = vec![0; 72];
    let length = size.div_ceil(cluster);
    a[0] = 0x80;
    a[8] = 1;
    set(&mut a, 24, (length as u64 - 1).to_le_bytes());
    a[32] = 64;
    set(&mut a, 40, ((length * cluster) as u64).to_le_bytes());
    set(&mut a, 48, (size as u64).to_le_bytes());
    set(&mut a, 56, (size as u64).to_le_bytes());
    set(&mut a, 64, [0x11, length as u8, start as u8, 0]);
    a
}

pub fn file(id: usize, name: &str, attrs: Vec<Vec<u8>>) -> [u8; RECORD] {
    let mut b = [0; RECORD];
    set(&mut b, 0, *b"FILE");
    b[4] = 48;
    b[6] = 3;
    b[16] = 1;
    b[18] = 1;
    b[20] = 56;
    b[22] = if id == 5 { 3 } else { 1 };
    set(&mut b, 28, (RECORD as u32).to_le_bytes());
    b[44] = id as u8;
    let mut filename = vec![0; 66];
    set(&mut filename, 0, ((1u64 << 48) | 5).to_le_bytes());
    filename[64] = name.len() as u8;
    filename[65] = 3;
    filename.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
    let common = [resident(0x10, &[0; 72]), resident(0x30, &filename)];
    let mut at = 56;
    for (i, mut a) in common.into_iter().chain(attrs).enumerate() {
        let n = a.len();
        set(&mut a, 4, (n as u32).to_le_bytes());
        a[14] = i as u8;
        b[at..at + n].copy_from_slice(&a);
        at += n;
    }
    set(&mut b, at, u32::MAX.to_le_bytes());
    set(&mut b, 24, (at as u32 + 8).to_le_bytes());
    for (i, at) in [510, 1022].into_iter().enumerate() {
        b.copy_within(at..at + 2, 50 + i * 2);
        set(&mut b, at, [0x34, 0x12]);
    }
    set(&mut b, 48, [0x34, 0x12]);
    b
}

fn named(mut a: Vec<u8>, name: &str) -> Vec<u8> {
    let start = if a[8] == 1 { 64 } else { 24 };
    let offset = if a[8] == 1 { 32 } else { 20 };
    let encoded = name.encode_utf16().flat_map(u16::to_le_bytes);
    a.splice(start..start, encoded);
    a[9] = name.len() as u8;
    a[10] = start as u8;
    a[offset] = (start + 2 * name.len()) as u8;
    a
}

// A resident directory index with one key for $MFT and a terminator.
pub fn directory_index(cluster: usize) -> Vec<u8> {
    let mut index = vec![0; 144];
    index[0] = 0x30;
    index[4] = 1;
    set(&mut index, 8, 4096u32.to_le_bytes());
    index[12] = if cluster <= 4096 {
        (4096 / cluster) as u8
    } else {
        8
    };
    index[16] = 16;
    index[20] = 128;
    index[24] = 128;
    let entry = &mut index[32..];
    set(entry, 0, (1u64 << 48).to_le_bytes());
    entry[8] = 96;
    entry[10] = 74;
    set(entry, 16, ((1u64 << 48) | 5).to_le_bytes());
    entry[80] = 4;
    entry[81] = 3;
    set(entry, 82, *b"$\0M\0F\0T\0");
    entry[104] = 16;
    entry[108] = 2;
    named(resident(0x90, &index), "$I30")
}

fn bad_clusters(cluster: usize) -> Vec<u8> {
    let mut stream = named(data(cluster, 0, cluster * CLUSTERS), "$Bad");
    set(&mut stream, 56, 0u64.to_le_bytes());
    set(&mut stream, 72, [0x01, CLUSTERS as u8, 0, 0]);
    stream
}

pub fn fixture(cluster: usize) -> Vec<u8> {
    let at = |lcn| BASE + lcn * cluster;
    let mut b = vec![0; at(CLUSTERS) + SECTOR + 57];
    b[..BASE].fill(0x42);
    b[at(CLUSTERS) + SECTOR..].fill(0xba);
    let boot = &mut b[BASE..];
    set(boot, 0, *b"\xebR\x90NTFS    ");
    set(boot, 11, (SECTOR as u16).to_le_bytes());
    boot[13] = (cluster / SECTOR) as u8;
    boot[21] = 0xf8;
    boot[28] = (BASE / SECTOR) as u8;
    set(
        boot,
        40,
        ((CLUSTERS * cluster / SECTOR) as u64).to_le_bytes(),
    );
    boot[48] = PRIMARY as u8;
    boot[56] = MIRROR as u8;
    boot[64] = 246; // 2^10
    boot[68] = 244;
    set(boot, 510, [0x55, 0xaa]);
    b.copy_within(BASE..BASE + SECTOR, at(CLUSTERS));
    let span = cluster.max(4 * RECORD);
    let mut info = [0; 12];
    info[8] = 3;
    info[9] = 1;
    let records = [
        file(
            0,
            "$MFT",
            vec![
                data(cluster, PRIMARY, 16 * RECORD),
                resident(0xb0, &[0xff; 8]),
            ],
        ),
        file(1, "$MFTMirr", vec![data(cluster, MIRROR, span)]),
        file(2, "$LogFile", vec![data(cluster, 90, 8192)]),
        file(
            3,
            "$Volume",
            vec![resident(0x70, &info), resident(0x80, &[])],
        ),
        file(4, "$AttrDef", vec![]),
        file(5, ".", vec![directory_index(cluster)]),
        file(6, "$Bitmap", vec![data(cluster, MAP, CLUSTERS / 8)]),
        file(7, "$Boot", vec![data(cluster, 0, 8192)]),
        file(8, "$BadClus", vec![bad_clusters(cluster)]),
    ];
    for (id, record) in records.into_iter().enumerate() {
        set(&mut b, at(PRIMARY) + id * RECORD, record);
    }
    b.copy_within(at(PRIMARY)..at(PRIMARY) + span, at(MIRROR));
    b[at(MAP)..at(MAP) + CLUSTERS / 8].fill(0xff);
    b
}
