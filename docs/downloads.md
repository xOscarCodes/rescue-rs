# Choose and verify a release

Download from the [official GitHub releases](https://github.com/xOscarCodes/rescue-rs/releases). For an initial trial, the full kit provides a 16 MiB disk image with 13 known files. Keep the original evidence on a separate drive.

| Platform | Runtime and launch |
| --- | --- |
| Windows x86-64 | Run the CLI from PowerShell. The desktop app requires Microsoft Edge WebView2. The Windows binaries have no Authenticode publisher signature. |
| macOS Intel or Apple silicon | Requires macOS 12 or later. Extract the desktop ZIP and open the complete `Rescue.app` bundle. Check the release notes and filename for notarization. An ad hoc signature alone provides no Developer ID identity. Gatekeeper can prevent launch. |
| Linux x86-64 | Built on Ubuntu 24.04. The desktop app requires compatible GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator runtimes. A standalone binary saved by a browser can need `chmod +x FILENAME`. |

If system policy blocks a binary, use a trusted local build from the tagged source. Keep system security controls enabled. The Rust CLI and MCP server have no desktop runtime dependency.

## Check the bytes

Use the `SHA256SUMS` from the same release. Version 0.3.0 lists the later standalone downloads separately in `EXECUTABLES-SHA256SUMS`. If you downloaded only one file, compare its digest against the exact filename in that list.

```sh
# Linux
sha256sum FILENAME
# macOS
shasum -a 256 FILENAME
```

```powershell
Get-FileHash -Algorithm SHA256 .\FILENAME
```

## Check who published the build

Starting with 0.4.0, the release workflow requests GitHub-signed build provenance for the kits, individual downloads and checksum file. A SHA-256 match on its own checks only consistency with the list. Use a recent [GitHub CLI](https://cli.github.com/) to check the artifact against the repository and expected release workflow.

```sh
gh attestation verify FILENAME --repo xOscarCodes/rescue-rs --signer-workflow xOscarCodes/rescue-rs/.github/workflows/release.yml
```

Verify the tag and source revision in the output. This identifies the GitHub Actions publication workflow. It does not grant a Windows publisher certificate, an Apple Developer ID or an Apple notarization ticket. None of these checks apply to disk images or files you recover yourself. Keep the run manifest and hashes in trusted storage.
