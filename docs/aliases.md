# Classic TestDisk and PhotoRec arguments

Use one offline image per invocation. Place Rescue's `--json` and `--quiet` before the classic arguments. Use a new destination on separate storage for every export.

```sh
rescue /nolog /nosetlocale /list disk.img
rescue -lu disk.img
rescue -lu /backup disk.img -o /recovery/table.log
rescue /list /saveheader disk.img --output /recovery/header.log
rescue /nolog /cmd disk.img partition_i386,analyse,search
rescue /nolog /d /recovery/photos /cmd disk.img partition_none,fileopt,everything,disable,jpg,enable,search
```

| Arguments | Rescue behavior |
| --- | --- |
| `-l`, `/list`, `-list` | Inspect one partition table with CHS coordinates using 255 heads and 63 sectors per track. |
| `-lu` | Display inclusive start and end LBAs and sector counts. |
| `/backup`, `-backup` | Run [save-backup](backup.md) with an explicit `-o NEW_FILE` or `--output NEW_FILE`. |
| `/saveheader`, `-saveheader` | Run [save-headers](backup.md) with an explicit output file. Each data partition contributes 128 KiB of potentially sensitive bytes. |
| `/safe`, `-safe` | Accepted for listings and log exports. Rescue does no hardware geometry updates. |
| `/nolog`, `-nolog`, `/nosetlocale`, `-nosetlocale` | Match Rescue defaults for classic invocations. No diagnostic log or locale setup. |
| `/v`, `-v`, `/version`, `-version` | Display the Rescue version. |
| `/h`, `-h`, `/?`, `-?`, `/help`, `-help` | Display Rescue help. |

A listing may include **one** export. The CLI validates arguments first, then displays the layout, then runs the export with a separate read of the image. Keep the image unchanged. Check the exit status even if a layout appeared. JSON mode prints a layout and a separate SHA-256 record on success. An export without a listing prints the digest alone. Rescue never chooses a log path, appends or overwrites. Use separate invocations for both log types. Listings accept `--` before a final image name that collides with a switch. Use `--output=NAME` for a destination resembling an option.

These aliases assume 512-byte sectors. Use `inspect`, `save-backup` or `save-headers` for other sector sizes. Output follows Rescue's formatting and validation. CHS geometry may differ from C's automatic choice. Device discovery without an image, interactive menus, logging options, direct I/O and multi-image lists are outside this syntax. The translation applies only to process arguments. MCP continues to expose typed commands separately.

See [TestDisk scripts](testdisk-cmd.md) and [PhotoRec scripts](photorec-cmd.md) for supported tokens. `/cmd` consumes the next two values literally. `/d` or `-d` consumes a destination before or after that pair. The script selects TestDisk copy or PhotoRec recovery. Omitting the destination allows only read-only TestDisk operations.

## Verification

Run `cargo test --test aliases` for generated image tests. With absolute paths to the noninteractive C binaries from cgsecurity/testdisk revision `1656893508ab347212b9694e3fef40e6c26c3be4` in `TESTDISK_BIN` and `PHOTOREC_BIN`, run `cargo test --test aliases -- --include-ignored`. The native test compares help and version dispatch, MBR partition coordinates, text partition rows and binary volume payloads. Banners, timestamps and descriptive headers vary.
