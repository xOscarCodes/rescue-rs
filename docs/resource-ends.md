# Win32 compiled resources (`res`)

The extended probe checks all 32 bytes of the null resource that opens a
Win32 file. Each subsequent record must have an aligned header, a type and
a name encoded as ordinals or terminated UTF-16LE strings, and exactly 16
bytes of fixed fields after alignment. The probe checks standard memory
flags, bounds the declared data size and requires zero padding to the next
four-byte boundary. At least one resource must contain data. The probe
allows up to 65,535 code units per identifier and 16 MiB of record headers.
It skips payloads and does not validate the contents of individual resources.

There is no footer or record count. The reported length includes the final
record's padding. The probe stops at the end of the candidate, a second
null resource or trailing bytes whose size pair cannot describe a supported
header. An apparent ordinal after an invalid size pair suggests corruption,
except on erased 0xff media. Such damage, a tail shorter than eight bytes,
or a plausible but malformed or incomplete record keeps the original
estimate. A cut exactly between records can look complete. Unrelated bytes
that encode a valid resource can be included.

See Microsoft's [RESOURCEHEADER layout](https://learn.microsoft.com/en-us/windows/win32/menurc/resourceheader).
Run `cargo test --lib boundaries::resources` for truncation, malformed
identifiers, alignment, adjacent files and cancellation. The generated
four-record fixture matches GNU windres 2.44 output byte for byte.
