# Ordinary aiding runtime replay

This branch-scoped fixture completes the ordinary aiding matrix with the exact
firmware retained by [run 46357881159](https://github.com/yongkyuns/nxrs/actions/runs/46357881159).
That job was cancelled just after its 35-minute workflow limit. Shared NuttX,
IMU, logging, clock adjustment, footprint, PPP recovery, BLE export, map recovery
and memory safeguards had passed. The aiding matrix passed through malformed
and truncated artifact handling; its last interrupted-artifact case was cut
short. The original job remains cancelled, not a complete qualification pass.

The original product is `6604ec8c0d0d26ebccf62b2f2f416b26752f59de`. Its tested
merge commit is `79caecfe76b19652be7c8de6740814c461a6b223`; both have tree
`2c89f9915f60d12889b237c53c7e63f45febb520`. Artifact `15350642575` has ZIP SHA-256
`f5ea52653ccfa864999f59f960d880cccfebc5892c597ffac0bdf419a8026620`.

[The workflow](../../../.github/workflows/gnss-aiding-runtime-replay.yml) retrieves
that archive and the original run/job/source receipts. [run.sh](run.sh) verifies
their identities, the complete archive digest, the ELF/map/merged-image hashes,
configuration and successful ABI receipt. Its source guard permits only this
replay's three host files to differ from the pinned product. It performs fresh
windowed-stack inspection on the retained ELF, rebuilds only the pinned host
emulator, and runs the original 21 host controls and complete 12-case runtime
command. No firmware or native SDK is rebuilt.

The existing 120-second per-case watchdog, time uncertainty, UART identity and
ordering, retry, concurrent telemetry, stack and receiver-restoration assertions
are unchanged. The replay's 35-minute job cap covers all twelve 120-second case
watchdogs (24 minutes), plus eleven minutes for artifact retrieval, tools and
the emulator. A successful replay establishes the missing complete matrix for
this exact image; prior completed stages remain supported by their original
receipts and logs.

The output retains the original ZIP and job log, source and ABI receipts,
verified firmware, emulator identity, host controls, raw per-case console logs
and the replay exit status. It preserves the original cancellation separately.
Ordinary export and predicted-aiding execution had GNSS stack warnings above the
unchanged 15% failure floor; a replay does not erase observations from the original run.
This is separate from maximum-payload, physical-board, production-footprint and
offline-clock qualification.

For the main PR workflow, the observed setup/build/prior-runtime stages took
26 minutes 56 seconds before this matrix started. Adding the full existing
per-case allowance gives about 51 minutes, before upload and runner variation.
A 60-minute overall job cap accommodates that workload without changing any
individual runtime gate. That workflow change belongs to the integration PR,
not this replay branch.
