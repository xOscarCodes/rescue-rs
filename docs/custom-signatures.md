# Custom PhotoRec signatures

A signature identifies a possible start. Rescue marks every custom match as
`estimated`. The signature alone cannot determine the file's length or show
that the recovered data is intact.

Save these two rules as `local.sig`. The first matches `DATAREC` followed by
bytes `01 02` four bytes into a file. The second matches `TRCE`, a tab and
a zero byte at the start.

```text
# example rules
datrec 4 "DATAREC",0x0102
trce 0x0 "TRCE",'\t',0x00
```

```sh
rescue identify sample.bin --signature-file local.sig --formats custom
rescue scan disk.img --signature-file local.sig --formats datrec
rescue recover disk.img -o recovered --signature-file local.sig --formats custom
```

Supply the path explicitly. Rescue reads just that regular file once per run.
It never searches the current directory or a user profile for rules. Omit
`--formats` to combine custom and enabled built-in formats. Use `--formats custom`
to select all rules from the file, or name individual extensions. If a rule
itself uses the extension `custom`, that selector retains its previous meaning
and selects only rules named `custom`.

## Rule syntax

- Start each rule with an extension, a space or tab, and a decimal or
  hexadecimal (`0x` or `0X`) byte offset from the proposed file start. Write
  an explicit `0` for clarity. A quoted pattern immediately after the
  extension separator also defaults to offset zero.
- Concatenate double-quoted byte strings, single-quoted individual bytes
  and hexadecimal byte pairs such as `0x00ff`. Commas, spaces, tabs and
  carriage returns between parts are optional. A line feed ends the rule
  outside quotes. Inside quotes it is a literal byte. Raw bytes need no
  UTF-8 encoding.
- Both quote styles recognize `\b`, `\n`, `\r`, `\t` and `\0`. Other escapes
  quote the next byte literally, including `\\` and `\"`. Use `0xff` outside
  quotes for a hex byte. Inside quotes `"\xff"` means the three bytes `xff`.
- Use `#` on its own line for comments shared with PhotoRec. Rescue also
  accepts indentation, blank lines and trailing comments outside quotes.

For competing custom matches at the same candidate start, the smallest
offset wins, followed by the longest matching pattern at that offset.
Identical patterns at the same offset use the first definition. These
rules follow [PhotoRec's custom handler](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sig.c).
Built-in validation and [estimated endings](guide.md#interpret-and-verify-results)
still follow Rescue's normal rules. Rescue searches custom patterns at
every byte, so short or common patterns can produce many spurious hits.
PhotoRec's block search and file lengths can differ.

## Limits and error handling

Use 1–16 ASCII letters or digits for extensions. Rescue converts them to
lowercase for selection and output and rejects conflicts with enabled
built-ins. Each pattern must contain 1–4,095 bytes and its offset plus
length must be at most 65,535. Rescue limits the file to 512 KiB, 256
rules and 64 KiB of decoded patterns. Upstream allows files up to 100 MiB.

Rescue rejects the whole file on malformed rules, empty or incomplete hex
tokens, literal NUL bytes, exceeded limits or an empty rule set. Use `\0`
in quotes or `0x00` to encode a NUL. This avoids silently using a partial
set of rules.

## Reproduce the comparison

Run `cargo test --test custom_signatures` for the standalone fixtures.
To compare with the trusted [pinned build](../NOTICE), use a directory
containing both `fidentify` and `photorec` on Linux.

```sh
REFERENCE_BIN=/path/to/testdisk/src cargo test --test custom_signatures -- --ignored
```

The [comparison](../tests/custom_signatures.rs) uses a temporary home and
working directory for both reference programs. It checks nine matches and
nine near misses with `fidentify +custom` and compares all nine aligned
records by start sector, suffix and recovered bytes with PhotoRec.
