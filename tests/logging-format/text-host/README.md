# Existing NXRS formatter control

This isolated host package uses the unchanged production
`nxrs-log-router` implementation and `log = 0.4.35`. It captures the resulting
lines in a fixed buffer and counts allocator calls during installation and
record production. It does not estimate embedded flash size from a host binary.

```sh
export CARGO_TARGET_DIR=/tmp/nxrs-log-text-host
python3 tests/logging-format/text-host/run.py --out /tmp/nxrs-text-evidence
```

`run.py` uses the checked-in lockfile for a locked release build and compares
the captured text with the expected messages. The scalar corpus produces two
lines totaling 96 bytes; the rich corpus produces five totaling 242 bytes.
Each line includes the production `[INFO logging-study] ` prefix and newline.
The message bodies plus newlines alone occupy 54 and 137 bytes respectively.

Both cases make zero allocator calls during record production. Installing the
boxed logger makes one allocation. These observations distinguish formatting
code and string costs from per-message heap allocation. They do not measure
target stack use, timing, contention, or the SYSLOG sink; the target experiment
covers actual native SYSLOG output and linked firmware size separately.

The binary selects scalar versus rich at runtime, so both formatting paths
remain in the same executable. Its file size is deliberately not used for the
scalar/rich footprint comparison. The target package selects them at compile
time instead.
