A 16 MiB synthetic image with 13 known files, one at each MiB from 1 through 13.
Use this image for a dry scan and recovery to a new directory. Compare the
result to expected.json. Each entry gives the original offset, extension, byte
count and SHA-256. The reference TAR has optional zero padding. Rescue stops
after both terminating blocks. The ZIP and TAR contain harmless text samples.
See docs/validation.md in the source distribution for the full comparison.
