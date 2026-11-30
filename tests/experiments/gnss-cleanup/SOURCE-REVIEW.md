# GNSS aiding structure cleanup

This change applies the previously measured combined variant to PR #523's pinned
head, `e2f6adc72df5044b6c2219feeff1be28158ff146`. It changes two source files and
keeps the existing owners, public interfaces and resource model.

## What changes

`service/navigation/src/aiding/artifact.rs` adds `#[inline(never)]` to
`ArtifactDownload::poll` and `ArtifactCache::{save, load}`. These establish three
call boundaries; their signatures and function bodies remain unchanged.

`app/motion-tracker/src/communications/aiding.rs` inspects its private state by
mutable reference. A ready time seed copies its existing `TimeAid`, which is a
`Copy` value. Pending and inactive states remain in place. Only the artifact
submission branch moves the owned payload out, using the same temporary `Done`
state as before. The candidate source and patch are byte-identical to the
previously measured combined control.

## Supported behavior

The source review found no change to normal results, submission failures,
completion handling or supported cancellation:

- A busy time submission retains its original receipt stamp and uncertainty.
  A successful submission becomes pending; other errors use the existing
  completion/retry mapping.
- An artifact submission still transfers ownership once. `Busy` restores the
  returned original allocation and the same time estimate. Other errors preserve
  the existing result mapping and returned-payload drop sequence.
- A pending request with no completion stays pending. A completion uses the same
  terminal/retry policy, including retirement of time-only initialization when
  receiver UTC is available.
- Source restart, metered attempt limits, late replies, optional cache failure,
  and terminal cached-payload cleanup retain their existing behavior.
- Download bounds, per-poll I/O, terminal handling and cancellation by dropping
  the operation and stream are unchanged. Cache validation, temporary-file
  writes, sync, descriptor close before rename, and failed-save cleanup are
  unchanged.

The app's execution owner, HAL request ownership, shutdown/join sequence and
locks are untouched. The change adds no workers, queues, dependencies, retained
buffers, configuration or public API.

## Panic qualification

The two implementations are not equivalent for a hypothetical caller that
catches a panic from the private `Client::submit` or `Client::completion` call
and then reuses the same `Aiding` object. The original dispatcher set its state
to `Done` before those calls. The new dispatcher leaves `Ready` or `Pending`
in place until a result is returned. A panic in artifact submission retains the
original take-and-`Done` behavior.

The actual communications caller does not catch a panic around these calls or
resume that object after one. It holds the telemetry-input mutex throughout its
run; host unwinding poisons that mutex, and the caller acquires it with
`lock().unwrap()`. The recorded firmware target specifies
`panic-strategy = "abort"`. No supported recovery path relies on the old
intermediate state. This review therefore covers returned errors and supported
cancellation, without claiming equivalence after caught panic and reuse.

## Existing behavioral checks

The app's `both_products_survive_receiver_utc_and_busy_without_copying_or_restamping`
fixture forces `Busy` for both live and predicted artifacts, then checks the
same payload pointer and time estimate on the next submission.
`busy_preserves_receipt_and_completion_reconciles_without_a_live_transport`
forces the corresponding time-seed path and checks pending/completion behavior.
Other existing tests cover receiver UTC, late replies, retryable and terminal
errors, expired cached data, metered budgets and transport restart.

Navigation's existing artifact fixtures cover fragmented transport, at most one
transport operation per poll, bounded body reads, terminal errors, cache
roundtrip, corrupt/incompatible records and failed replacement preservation.
The fresh release job 141588909727 in workflow 46339923330 passed all 59 app
library tests and 13 navigation aiding tests for both immutable revisions. It
also passed 40 architecture regression and 32 HAL boundary tests per revision,
Rust formatting, the 89-package architecture audit and the target ABI/windowed
stack gates. These counts come from the new commit's run, not only from the
earlier combined-control evidence.

Target runtime scenarios exercise ordinary operation and their existing failure
controls. They do not deterministically force submission `Busy`; Busy preservation
is supported by the explicit host fixtures and source review, not by a target
Busy claim. See the main report for the exact matched release and runtime results.

Review inputs: the pinned [app state machine and host tests](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/app/motion-tracker/src/communications/aiding.rs),
[communications owner](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/app/motion-tracker/src/communications/mod.rs),
[artifact operations](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/service/navigation/src/aiding/artifact.rs),
and [artifact tests](https://github.com/yongkyuns/nxrs/blob/e2f6adc72df5044b6c2219feeff1be28158ff146/service/navigation/src/aiding/artifact_tests.rs);
the [historical combined-control artifact](https://github.com/yongkyuns/nxrs/actions/runs/46307910902/artifacts/15329360741)
retains the original logs and target panic setting. The fresh release results
above come from [job 141588909727](https://github.com/yongkyuns/nxrs/actions/runs/46339923330/job/141588909727).
