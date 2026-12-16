"""Populate fresh mkfs.exfat fixtures without mounting or copying the full image."""
import mmap
import struct


def checksum(data):
    """exFAT uses the same 16-bit rotation for name hashes and entry checksums."""
    value = 0
    for byte in data:
        value = (((value << 15) | (value >> 1)) + byte) & 0xffff
    return value


def entry_set(name, size, first, fragmented, directory, deleted):
    # The fixture uses only ASCII, so uppercasing agrees with the volume's upcase table.
    if not name.isascii() or not 1 <= len(name) <= 255:
        raise ValueError(f"unsupported fixture name {name!r}")
    raw = name.encode("utf-16le")
    names = (len(raw) + 29) // 30  # 15 UTF-16 code units per file name entry
    entries = bytearray(32 * (2 + names))
    struct.pack_into("<BBHH", entries, 0, 0x85, 1 + names, 0, 0x10 if directory else 0x20)
    for offset in (10, 14, 18):  # create, modify and access dates
        struct.pack_into("<H", entries, offset, ((2025 - 1980) << 9) | (9 << 5) | 7)

    # Stream extension. A nonempty contiguous stream sets NoFatChain.
    flags = 0x03 if size and not fragmented else 0x01
    name_hash = checksum(name.upper().encode("utf-16le"))
    struct.pack_into("<BBxBH2xQ", entries, 32, 0xc0, flags, len(name), name_hash, size)
    struct.pack_into("<IQ", entries, 52, first, size)
    for i in range(names):
        struct.pack_into("<Bx30s", entries, 64 + i * 32, 0xc1, raw[30 * i:30 * (i + 1)])
    struct.pack_into("<H", entries, 2, checksum(entries[:2] + entries[4:]))
    if deleted:
        # Preserve the original checksum and clear InUse on every entry.
        for offset in range(0, len(entries), 32):
            entries[offset] &= 0x7f
    return entries


def populate_exfat(stream, cluster, files, deleted):
    with mmap.mmap(stream.fileno(), 0) as image:
        populate(image, cluster, files, deleted)


def populate(image, cluster, files, deleted):
    fat, fat_length, heap, count, root = struct.unpack_from("<5I", image, 80)
    sector = 1 << image[108]
    if (image[3:11] != b"EXFAT   " or image[110] != 1 or sector << image[109] != cluster
            or fat_length * sector < (count + 2) * 4 or fat + fat_length > heap
            or heap * sector + count * cluster > len(image)):
        raise ValueError("unexpected exFAT geometry")

    def position(number):
        if not 2 <= number < count + 2:
            raise ValueError(f"invalid exFAT cluster {number}")
        return heap * sector + (number - 2) * cluster

    start = position(root)
    bitmap = None
    for slot in range(start, start + cluster, 32):
        if image[slot] == 0:
            break
        if image[slot] == 0x81:
            number, length = struct.unpack_from("<IQ", image, slot + 20)
            if not (count + 7) // 8 <= length <= cluster:
                raise ValueError("fixture needs a single-cluster allocation bitmap")
            bitmap = position(number)
    else:
        raise ValueError("no free exFAT root slot")
    if bitmap is None:
        raise ValueError("missing exFAT allocation bitmap")

    next_cluster = root + 1

    def add(name, payload, *, directory=False, fragmented=False):
        nonlocal next_cluster
        removed = name in deleted
        total = (len(payload) + cluster - 1) // cluster
        if fragmented and total < 2:
            raise ValueError("payload too short to fragment")
        # Leave a free cluster between successive pieces of MULTI.BIN.
        step = 2 if fragmented else 1
        pieces = range(next_cluster, next_cluster + total * step, step)
        next_cluster = pieces.stop
        for i, number in enumerate(pieces):
            offset = position(number)
            byte = bitmap + (number - 2) // 8
            bit = 1 << ((number - 2) % 8)
            if image[byte] & bit:
                raise ValueError(f"exFAT cluster {number} already in use")
            if not removed:
                image[byte] |= bit
            if fragmented:
                link = pieces[i + 1] if i + 1 < total else 0xffffffff
                struct.pack_into("<I", image, fat * sector + number * 4, link)
            chunk = payload[i * cluster:(i + 1) * cluster]
            image[offset:offset + len(chunk)] = chunk
        return entry_set(name, len(payload), pieces.start if total else 0,
                         fragmented, directory, removed)

    entries = bytearray()
    for name, payload in files.items():
        if name == "DIR/MULTI.BIN":
            nested = add("MULTI.BIN", payload, fragmented=True)
            entries += add("DIR", nested.ljust(cluster, b"\0"), directory=True)
        else:
            entries += add(name, payload)
    if slot + len(entries) + 32 > start + cluster:
        raise ValueError("exFAT fixture exceeds the first root cluster")
    image[slot:slot + len(entries)] = entries
