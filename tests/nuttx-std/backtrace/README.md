# Raw-address backtrace qualification

This fixture guards std's working-directory lookup when
`backtrace-trace-only` is enabled. The raw-address branch does not render source
paths, so querying the directory adds an avoidable filesystem operation and
heap-backed buffer to failure reporting. The implementation belongs to the
[reviewed std patch](../../../upstream/rust-std/patches/0018-trace-only-backtrace-no-cwd.patch),
applied by the normal private SDK preparation.

## Source identity

`upstream-backtrace.rs` is an unmodified copy of
`library/std/src/sys/backtrace.rs` shared by the two current supported SDKs:

| SDK | Source revision / distribution | File identity |
| --- | --- | --- |
| `esp-1.100.0.0` | Rust fork `860c29730837cf4d09ed05567438603730388d2a`, installed SDK source | Git blob `858a95882b39f5ded076135e54f7731a34b428e8` |
| `nightly-2026-11-26` | Rust `6c709eb42`, official `rust-src-nightly.tar.xz` for that date | Same file bytes and Git blob |

The file's SHA-256 is
`f05f2a973d7399f374bb93b0b8bc91c92c18ff146e13a83588f47925cc2a60ce`.
The official nightly source archive's SHA-256 is
`d73a9c8439409e7c30f61ae37ad62083c2338d6f4862cf24379dda066893a231`.
Its URL and checksum are published in
[`channel-rust-nightly.toml`](https://static.rust-lang.org/dist/2026-11-26/channel-rust-nightly.toml).
The copied Rust source is copyright The Rust Project Developers and licensed
under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at the user's
option. The licenses are copied from that source distribution. Keep the source
fixture bytes unchanged so its checked preimage remains useful.

SDK preparation pins that original Git blob and records the actual patched
blob, `444af64ad4e1d390093ca653cda58b0fc012c33b`, with the patch digest in
`std-patch.json`. Shared SDK validation checks both that ledger and the actual
source and patch bytes. The older `esp-1.90.0.0` and `nightly-2025-09-15`
comparison SDKs retain their original patch sets; they are not covered by this
hardening claim.

## Regression controls

From the repository root, using its pinned host Rust toolchain:

```sh
cargo test --locked -p nxrs-build --lib sdk::tests:: -- --test-threads=1
```

The behavior test applies the real patch to the complete pinned source and
compiles its actual directory initializer against an observable `current_dir`
dependency. It checks first and repeated calls in four selections: raw
addresses, symbolized output, Miri, and raw addresses with Miri. The original
raw-address source must fail the same zero-query oracle. The Miri cases exercise
compile-time selection on the host; they do not run the Miri interpreter.
No target unwinder is substituted or qualified by this host seam.

The SDK tests reject a missing, duplicate, stale or mismatched source record;
missing or altered patch evidence; source drift; and source symlink escape.
They verify both current
SDK identities and preserve the legacy patch sets. The existing comparison SDK
checks continue to enforce their fixture-only application boundary.

## Matched target evidence

The [recorded full-product pair](hardening-results.json) combines this std fix
with typed failure handling and watchdog diagnostic ordering. It adds 536 loaded
bytes and no static resident RAM. The backtrace formatter's own symbol shrinks
from 400 to 181 bytes and its entry frame from 160 to 128 bytes; the Motion
Tracker owner frames are unchanged. The whole-product delta is not a std-only
or logging-only ablation. The record also identifies the separate host fault
allocation controls and their narrower scope.

Build the actual Motion Tracker with `cargo nxrs build --app motion-tracker
--profile m5stack-cores3-stamp-catm --out OUT`, once from the unchanged baseline
and once from the candidate, using the same compiler, native inputs, profile and
Cargo feature set. Prepare the candidate SDK through `cargo nxrs prepare-std`
into its own directory. Keep the installed compiler and baseline SDK unchanged.

Preserve the final ELF, image, map, std patch/source receipts, resolved config,
build provenance and normal ABI report before reusing the output directory.
Compare loaded sections and static resident RAM, and inspect the linked
`BacktraceLock::print::DisplayBacktrace` formatter after removing `.xt.prop` in
a disposable disassembly copy using the existing
[`check_windowed_stack.py`](../tracker-sim/check_windowed_stack.py) helper.
The old function must show the `Vec::with_capacity_in`/`getcwd` path and the
candidate must remove it. That is target-code evidence, not a runtime
allocation or latency measurement.

The checked comparison reuses that disassembler and the existing ESP section
accounting. Give the two SDKs equal-length actual sysroot paths: absolute std
source paths are retained in the image, and a path-length change would otherwise
confound the byte comparison. The checker confirms the actual retained prefixes
in both images and rejects unequal byte lengths.

```sh
python3 tests/nuttx-std/backtrace/compare_target.py \
  --baseline BASELINE/nuttx --baseline-image BASELINE/nuttx.bin \
  --candidate CANDIDATE/nuttx --candidate-image CANDIDATE/nuttx.bin \
  --baseline-sysroot "$BASELINE_SYSROOT" --candidate-sysroot "$CANDIDATE_SYSROOT" \
  --output comparison.json
```

It also records the retained Motion Tracker owner and numeric formatter entry
frames. A function that was inlined or removed is reported as absent, not as a
zero-byte stack measurement. Static entry frames exclude callees, dynamic stack
use, interrupt nesting and runtime high water.

CoreS3 inherits an explicit `trace-only-backtrace = true` selection. Its realized
policy retains ordinary panic diagnostics (`panic_immediate_abort=0`), unlike
the frontend's implicit immediate-abort default when the profile does not
request diagnostics. This fix keeps that policy unchanged. Formatted panic
payloads, first-use synchronization/TLS, panic-hook and backtrace locks, and
diagnostic output still require separate qualification. No full panic-path
heap freedom, deadlock freedom, bounded latency, hardware reset behavior or
physical-device execution is claimed here. Track remaining work in
[issue #524](https://github.com/yongkyuns/nxrs/issues/524).
