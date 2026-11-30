# GNSS assistance beside full-rate BLE export

This experiment qualifies Motion Tracker's shared artifact/capture storage
budget against the allocation conflict found by the
[maximum-body study](https://github.com/yongkyuns/nxrs/blob/400493b16b8e8f39336ff755851c96182d078a9c/tests/experiments/gnss-aiding-memory/README.md).
The production candidate is `9254167f7832d62363117797f137c268d6855f3b`, based on
`e54f1fc6abc2959056d0f47c40fc16470fc2688a`. Its compile-time budget subtracts the
existing 512-record capture queue's storage from 64 KiB. On the qualified target,
the expected request bound is 45,056 bytes. Receiver and navigation limits remain
64 KiB. Allocator metadata, TLS/network state and cache filesystem memory are
outside this data-storage budget.

## Runtime contract

The baseline uses the exact retained firmware from workflow 46347669019, with
SHA-256 checks for its ELF, map and merged image. It must reproduce an explicit
capture allocation error and BLE retirement while the 65,536-byte artifact body
is held. Complete aiding delivery and collector progress remain required after
that failure.

The candidate must admit both operations in each order: body before capture,
and capture before body. Its exact-size synthetic body contains 1,389 validated
32-byte initial-time records and eight distinct 76-byte ephemerides. The driver
must replace the stored time records with one fresh UTC seed, then emit all eight
exact ephemerides in order. This is admission and framing stress, not provider
data or evidence of orbital truth.

Both candidate orders run the existing full-minute timed export oracle:
6,000 samples per IMU, GNSS cadence, exact sequence continuity, one UTC mapping,
notification losses, controller-credit holds, dashboard freshness, capture
high-water and service-gap checks. Native heap snapshots establish the held
state, and timestamped credit holds show their actual relationship to transfer
and UART completion. A separate 45,057-byte header case must reject both bounded
attempts while the same export workload continues.

The runner also executes the existing twelve-case aiding corpus, including its
predicted-cache reuse session, with the exact new request bound. Each new order
uses one lifecycle per boot; its teardown sample does not establish repeated
warmed recovery. Heap inspection runs in the existing instrumented touch task,
and native `maxused` is cumulative since boot.

## Production comparison

A separate job builds the exact product commit with the same release profile,
toolchain, output path and options as the preceding cleanup study. The retained
`e54f1fc6` baseline is admitted only after its report, artifacts and seventeen
build-input receipts pass hash checks. The fresh candidate must match those
inputs and non-source provenance before ELF sections and unpadded image length
are compared. Test-only probes are excluded from this production build.

The branch-scoped [workflow](../../../.github/workflows/gnss-aiding-export.yml)
uses [run.sh](run.sh) for runtime and [release.sh](release.sh) for production cost.
Firmware and emulator execution stay in GitHub Actions. Runtime and production
artifacts retain source identities, commands, build receipts, binaries, host-test
logs and raw/structured observations.

## Scope

The smaller product bound can reject previously accepted large artifacts or
older caches. It preserves the requested product and prediction horizon; it does
not truncate data or silently request fewer days. No provider-wide claim that
every fourteen-day package fits follows from this test.

Maximum-size predicted caches, filesystem-specific peak memory, physical receiver
acceptance, clock precision, TTFF, energy and physical UART latency remain outside
this experiment. QEMU file-hash identity and successful runtime checks do not
validate the simulator ROM's separate inherited boot-integrity warning.

Measured results will be recorded after the remote jobs complete.
