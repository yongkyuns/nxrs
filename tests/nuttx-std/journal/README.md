# Mounted journal recovery qualification

Use this fixture on a CoreS3 with a mounted FAT microSD card to measure startup
recovery with the same active segment size and different retained history.
It uses the production journal, creates a new test directory, writes up to
8 MiB of checked frames, injects a partial header across a FAT cluster
boundary, and verifies the recovered sequence and file length before continuing
to append. It never opens an existing directory for writing.

Create a local profile extending `cores3-main-radio-replay` with these startup
arguments. Use an unused test directory on the card.

```toml
[init]
network = "on-acquire"
args = ["/mnt/sdcard/NXRSJTEST"]
```

Build with `cargo nxrs build --manifest-path tests/nuttx-std/journal/Cargo.toml
--target <local-profile>`. Flash the resulting image and capture its console
until `NXRS_JOURNAL_RECOVERY result=Ok(())`. Compare the two reported
`recovery_ms` values. The separate radio replay fixture qualifies simultaneous
BLE, Wi-Fi and card activity through the production tracker application.
