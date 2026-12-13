# Static OpenOptions diagnostics control

This Rust-to-Rust SDK experiment isolates four invalid-flag error constructors.
The [SDK diff](open-options-static-errors.patch) changes string-backed `io::Error::new` to
the existing internal const-error representation. It keeps the condition,
error kind and literal message. Normal NXRS SDK preparation still uses the
baseline implementation.

Both variants used the same minimal NuttX profile and the same staged file
replacement app. The only source change inside the private Rust library was
the recorded diff. Two more images used the [negative fixture](open-invalid.rs)
with the same option checks and verified all four kinds and exact display
messages and the absence of the requested file. Each pair had identical
resolved Kconfig. Compare sizes only within the same executable. The
failure-only app retains error rendering because it observes the text.

The experiment used a private SDK copy prepared from the recorded
`nightly-2026-11-26` baseline. The temporary build frontend admitted this
candidate with the existing marked qualification SDK mechanism and an exact
qualification-only manifest. The baseline library, installed SDK, native
kernel configuration and ordinary SDK selection were untouched. The
[result record](results.json) preserves the before/after source hashes, patch
hash, ELF identities, linked sections and fresh-boot outcomes. The formatted
negative example preserves the measured behavior.

This evidence does not qualify production adoption. APIs that inspect the
owned error payload, including `io::Error::get_ref`, may observe the change
in representation. Review that compatibility and run the affected backend
targets before changing the shared SDK.

## Compatibility review

**Keep this candidate inactive.** The literal diagnostics survive, but the
change is observable through public `io::Error` methods. That is not evidence
that `OpenOptions` promises its current payload representation forever; it
does prevent describing this particular change as behaviorally identical.

The review uses the recorded Rust revision
`6c709eb428d472a3c3d93681c1ba37d44a1c27cf`:
[the four Unix constructors](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/std/src/sys/fs/unix.rs),
[core error representations and accessors](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/core/src/io/error.rs),
[owned extraction and downcast](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/alloc/src/io/error.rs),
and [the private string error](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/alloc/src/boxed/convert.rs).
The retrieved Unix file's SHA-256 matches `sdk_source.before_sha256` in the
historical result. This review does not establish the Espressif SDK's preimage.

| Observation for the four invalid-flag errors | Baseline | Candidate |
| --- | --- | --- |
| `kind()` | `InvalidInput` | Same |
| `Display` | Recorded literal | Same |
| `raw_os_error()` | `None` | Same |
| `Error::source()` | `None` | Same: the original string payload has no source |
| `get_ref()` and `get_mut()` | `Some`, exposing the owned string error | `None` |
| `into_inner()` | `Some(Box<dyn Error + Send + Sync>)` | `None` |
| `Debug` at this revision | `Custom { kind, error }` | `Error { kind, message }` |
| Failed `io::Error::downcast::<E>()` | Returns the error with its payload | Returns the error without an owned payload |
| Boxing the outer error and downcasting to `io::Error` | Succeeds | Still succeeds; does not restore an inner payload |

The string payload's concrete `StringError` type is private, so callers cannot
name it for a successful typed downcast. They can still obtain it as a trait
object, render it, or extract and wrap it in another error. Caller-created
typed errors remain governed by ordinary `Error::new`/`other`; these four
constructor replacements do not change their mutation or successful downcast.
The const representation avoids allocation when constructing these four
errors. Rendering into a `String`, OS failures, other error constructors and
filesystem operations retain their own costs.

### Current callers

The checked-in firmware callers use valid fixed access modes: for example,
[log append/rotation](../../../../../service/logging/src/lib.rs),
[aiding artifact replacement](../../../../../service/navigation/src/aiding/artifact.rs)
and [record commits](../../../../../hal/storage/src/recording/writer.rs).
Native HAL opens also select read or write access. No reviewed production
caller depends on the payload of one of these invalid combinations. Some of
those APIs propagate `io::Error`, and external products and dependencies can
call `OpenOptions` directly, so this source audit is not a shared-SDK
compatibility guarantee. A valid-open workload can still retain the invalid
branch's code, which is why the historical footprint control is useful.

### Host control

Run [compatibility.rs](compatibility.rs) independently on a Unix host:

```sh
rustc --edition 2024 --test \
  tests/rtos-bench/std-overhead/controls/static-open-errors/compatibility.rs \
  -o /tmp/nxrs-static-open-compatibility
/tmp/nxrs-static-open-compatibility
```

Both tests passed with the unmodified prebuilt Linux std in Rust 1.100.1
(`20ddd01716a87c0fcf06ae4752d85a4abc15bcdf`). The first observes all four
invalid cases, exact diagnostics, payload access and extraction, failed
downcast, outer boxing and file absence. It deliberately requires the baseline
owned representation and would reject the candidate's payload loss. The second
is a positive control for caller-owned typed payload mutation and successful
downcast. It is not a measurement of allocation counts, target ABI or runtime
latency. The candidate std was not rebuilt or executed for this review.

The original `open-invalid.rs`, patch and `results.json` stay unchanged so the
archived target experiment remains reproducible. These new host tests do not
extend the qualification scope of those recorded images.

## Before promotion

1. Decide explicitly whether losing these std-created payloads is acceptable
   for the supported SDK contract, or revise the candidate to preserve the
   required behavior. Include the `Debug` change; preserving only kind and
   `Display` does not settle the decision.
2. Use a reviewed, exact fixture admission in the existing private SDK
   comparison mechanism, with source preimages, patch hashes, marker and
   qualification-only manifest. The current
   [SDK validator](../../../../../tools/build/src/sdk.rs) accepts only its
   named channel/parker/outlining comparisons; it does not admit this candidate.
   The historical temporary frontend is not a supported current build path.
3. Produce fresh matched baseline/candidate images for the current
   `nightly-2026-11-26` and `esp-1.100.0.0` backends, retaining normal source
   and target ABI gates. Run invalid flags, valid opens, replacement/rollback,
   OS errors and cleanup with the agreed payload behavior. Keep compiler,
   profile, resolved Kconfig and panic policy fixed within each pair. Archive
   the actual image, map and source receipts; old size deltas do not qualify
   the current product images. Measure allocation and timing separately when
   making those claims.
4. Only after that evidence, register the reviewed production patch and its
   exact source evidence in ordinary SDK preparation/reuse checks. Keep this
   historical control and its `production_qualified: false` record intact.
