# Measuring game saves

The extended scanner can report two kinds of saves with structural lengths.
Both probes use offsets relative to the candidate and the shared read budget.
An unsupported layout or inconsistent length leaves the original estimate
in place if the original signature matched. Supplemental signatures require
a successful structure check.

## Terraria worlds (`wld`)

Only type 2 worlds qualify. Versions 194–224 must have nine increasing
section pointers and one reserved zero. Versions 225–511 must have eleven
increasing pointers. A version inside this range still needs the known
file layout. The tile mask must end at the first pointer. The world name,
seed, generator version, GUID, world ID and dimensions must fit before the
tiles. The final pointer must lead to a true flag and a second copy of the
world name and ID. The ID ends the recovered file.

Name and seed are UTF-8 strings with 7-bit encoded byte lengths, each
limited to 4 KiB. The probe skips the tile records and other intervening
sections. It cannot determine whether the world will load.

## Skyrim Special Edition (`ess`)

Version 12 saves must have a matching variable-length header and an RGBA
screenshot with each dimension between 1 and 16,384. Both body lengths
must fit the probe limits of 128 MiB each. A zlib stream must reach its
trailer with matching input and output counts. For a raw LZ4 block the
probe counts literal and match bytes, checks distances and requires the
final literal sequence to reach both declared lengths. The probe does
not interpret game state. Classic and uncompressed saves stay estimated.

The format layouts were checked against
[terraria-world-file 1.1.0](https://www.npmjs.com/package/terraria-world-file/v/1.1.0)
and [@gsrjs/skyrim 0.1.3](https://www.npmjs.com/package/@gsrjs/skyrim/v/0.1.3).
Run `cargo test --lib boundaries::saves` for generated fixtures covering
truncation, trailing bytes, invalid pointers, damaged streams and cancellation.
