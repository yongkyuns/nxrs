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

## Qualification status

The dedicated [workflow 46411327099](https://github.com/yongkyuns/nxrs/actions/runs/46411327099)
uses qualification commit `373721aeae262cb7d6726bcf1ab8cf50d6e8700f`, tree
`20de52cb996dec9f66acb4e86f5a2c289f765866`, with the exact product commit above as
a merge parent. Both target jobs were admitted on 2026-11-30 but remained queued
with no runner assigned at this status update. No target result or release-cost
claim follows from their submission.

The exact product's regular [remote host job](https://github.com/yongkyuns/nxrs/actions/runs/46410368392/job/141819398678)
passed all 60 Motion Tracker app tests, including the older-cache regression,
and the 89-package architecture audit. The qualification branch's corresponding
[host job](https://github.com/yongkyuns/nxrs/actions/runs/46411326919/job/141822706445)
also passed. Local integration checks passed the nine new experiment host tests,
20 existing aiding host tests and shell/Python syntax checks; the aiding EOF
witness skipped because local OpenBSD `nc` is absent. The separate existing
export host suite could not import local `bumble`. The remote runtime job
installs both dependencies and requires those complete suites.

The product candidate is published on `codex/gnss-aiding-export-coexistence`.
PR #523 remains draft at its previously qualified `e54f1fc6` head pending the
target results. Measured before/after behavior, achieved rates, memory observations
and production cost will be recorded only after the remote jobs complete.
