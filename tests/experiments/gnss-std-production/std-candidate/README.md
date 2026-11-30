# Review-only OpenOptions specialization candidate

**Status: prepared, not compiled, not measured, not adopted.** The draft lives
only in this experiment; the active SDK, production source and std patch set
are unchanged. The completed [production gate](../RESULTS.md) declined this
candidate: independent `Error::new` callers retain the same StringError and
Unicode dependencies in both release images. No patch build was justified by
that mechanism. This remains an unmeasured research draft; its residual local
code-generation effect is unknown.

## Source and scope

The diff applies to ESP Rust SDK `1.100.0.0`, `esp-rs/rust` revision
[`860c29730837cf4d09ed05567438603730388d2a`](https://github.com/esp-rs/rust/tree/860c29730837cf4d09ed05567438603730388d2a):

| Source | Original Git blob | Change |
| --- | --- | --- |
| `library/std/src/fs.rs` | `65b8ed634bc05a337b102510131b96c11c966ef3` | Add `#[inline]` to the existing private `_open` forwarding method. |
| `library/std/src/sys/fs/unix.rs` | `46d5d33d23ac23d74e44d147b58925c2edbb6bda` | Separate pure flag classification, invalid-option error creation, and the unchanged native open operation. |

`openoptions-specialization.patch` uses paths relative to that Rust source tree.
`manifest.json` records original and candidate hashes and packaging checks.
Retrieve the original files from the pinned upstream revision to replay the
patch; both source copies were used for the recorded packaging comparison.

The owning observation is the existing NXRS
`tests/gnss-language-comparison/LEAN-SOURCE-AUDIT.md`: fixed valid opens in its
lean fixture retain a generic callback containing invalid-option construction.
That constructor retains the custom string error vtable, its formatters, and
Unicode data. The fixture's 8,836-byte native-filesystem saving is **not** a
predicted saving from this candidate: that control also changes path and I/O
adaptation. No numeric benefit is assigned to this patch.

## Proposed behavior

`OpenOptions` keeps its fields, builders, public API, and Debug representation.
The existing access and creation checks return a private three-variant error
identifier rather than allocating an `io::Error`. `get_flags` combines their
results in the original access-before-creation order and preserves the original
flag expression.

`File::open` then chooses one of two callbacks before calling the existing
type-erased path adapter:

- The valid callback receives the already-classified flags and calls the native
  operation with the existing mode.
- The invalid callback constructs the original `io::Error::new::<&str>` only
  after the adapter has validated and converted the path.

The existing `File::open_c` signature remains available. It classifies flags,
creates an error if necessary, and uses the same private native-operation helper.
It already receives a validated `CStr`, so it requires no additional adapter.

For example, `OpenOptions::new().read(true).open(path)` can specialize to the
valid callback. An all-false options value with a valid path still creates the
same custom InvalidInput error. With a NUL-containing path it still returns the
path adapter's original static NUL error first. A long path still enters the
original allocating adapter before any invalid-option error is constructed.

The important change is callback separation before type erasure. The small
forwarders and pure classifier carry `#[inline]` so their bodies are available
for optimization. These attributes do **not** establish that specialization or
dead-code elimination succeeds. The final target ELF must show that a fixed
valid caller no longer reaches the invalid callback; a generic surviving
`File::open`, dynamic options, or another custom-error caller can retain it.
There is no forced inlining, new feature, target-specific fork, public error
type, dependency, worker, runtime buffer, or alternate filesystem API.

## Semantics checklist

| Contract | How the draft preserves it | Remaining evidence |
| --- | --- | --- |
| Access validation and error precedence | Keep the existing match and condition order; evaluate access before creation. | Differential public-API cases for every six-boolean combination. |
| Error kind and text | Keep InvalidInput and the same three message literals. | Compare kind, display, debug, and raw OS error fields. |
| Custom error payload | Keep `Error::new` with an `&str` message; do not substitute `const_error!` or a new payload type. | Compare `get_ref`, `get_mut`, `into_inner`, source chains, and public downcast failure/payload preservation. |
| Embedded NUL | Both branches still call the unchanged `run_path_with_cstr`; its NUL error wins over an invalid option. | Valid and invalid options with short and long NUL paths. |
| Long-path allocation and OOM order | Pure classification has no allocation or external action; the allocating path adapter still precedes error construction or native open. | Compare allocation events around the call; isolated failure injection if this candidate reaches qualification. |
| Native flags | Preserve `O_CLOEXEC`, access/append/creation flag calculation, `create_new` precedence, and masking only `O_ACCMODE` from custom flags. | Observe FD flags and file effects, including adversarial custom flags. |
| Creation mode | Pass the same stored `mode_t`, with the same cast to `c_int` for the variadic call. | Controlled umask plus metadata/permission checks. |
| Native API and target selection | Leave all `open64` imports/aliases and platform cfgs unchanged, including Android's `open` alias. | Compile affected supported target cfgs; host success alone is insufficient. |
| EINTR and errno | Keep the same `cvt_r` closure, `open64` call, and error conversion. | Existing retry qualification plus a real signal-interrupted open where supported. |
| Descriptor ownership | Keep the same successful `FileDesc::from_raw_fd` transfer and ordinary File drop behavior. | Check close-on-exec and descriptor release on success/failure paths. |
| Startup and signals | Touch no runtime, signal initialization, cleanup, synchronization, or thread source. | No new lifecycle claim. |
| Adapter/code-size policy | Keep the type-erased path adapter and its stack/allocating threshold unchanged. | Report target stack/code effects rather than inferring them from source. |

The unchanged path adapter is `library/std/src/sys/helpers/small_c_string.rs`,
blob `f54505a856e05cca952669988b47a88663607507`. The unchanged retry helper is
`cvt_r` in `library/std/src/sys/pal/unix/mod.rs`, blob
`e4a18794f78235762fa13e9145316ee783f457c7`.

## Qualification plan, only if production evidence justifies proceeding

1. **Establish a useful production opportunity.** Compare the already-authorized
   matched production images first. If unrelated live production custom errors
   retain these same formatters/tables, their bytes cannot be credited to this
   patch. Reject or explicitly narrow the hypothesis before spending another
   target build. Existing fixture savings do not clear this gate.

2. **Use the actual two std implementations as the behavioral oracle.** Build
   original and patched host std from this exact revision with the same compiler,
   flags, and dependencies in remote CI. Compile one public-API harness against
   each std; do not copy the classifier into a host shim or calculate expected
   values by duplicating its branches. Feed runtime-sourced option bits so the
   conformance harness exercises all valid and invalid modes. Compare normalized
   observations between the original and patched binaries on the same OS.

3. **Cover the boundary through real files.** Run all 64 combinations of read,
   write, append, truncate, create, and create_new against separately initialized
   temporary cases: existing/missing files, missing parent, directory, symlink,
   read-only or denied location, empty path, non-UTF-8 Unix path, long nested path,
   and NUL-bearing paths. Include lengths 383/384/385 for this target's adapter;
   include the 32-byte boundary if qualifying ESP-IDF. Put NUL before and after
   the threshold. Test representative custom flags, especially access-mode bits,
   append/truncate/create/exclusive, no-follow, directory, and nonblocking flags
   supported by the host. Reset the filesystem for each case so truncation and
   creation cannot contaminate later comparisons. Permission cases must run
   without privileges that bypass the intended failure.

4. **Observe the public result and side effects.** Record success/failure, ErrorKind,
   raw errno, error Display/Debug/alternate Debug, custom-payload presence and
   formatting, source chain, and unsuccessful downcasts that retain the original
   error. Compare file existence, contents, creation permissions under a fixed
   umask, native descriptor flags, and released descriptors. A helper process
   across exec can witness CLOEXEC. For allocation ordering, construct inputs
   before an allocation-observation window and format results afterward; the
   recorder must not allocate. If injecting allocation failure, use isolated
   children because OOM may abort. Check that long-path adaptation still precedes
   custom-error construction. A bounded real FIFO/signal scenario can exercise
   EINTR without replacing the implementation with a test reimplementation.

5. **Measure reachability separately from conformance.** The full error matrix
   intentionally retains error formatting, so it is unsuitable for measuring
   removal of that code. Use matched fixed-valid-open witnesses and the unchanged
   production workload/profile with original and patched std. Preserve SDK
   version, immediate-abort policy, target configuration, LTO, linker inputs,
   application source, and all existing NXRS std patches. Record complete final
   ELF/map/binary hashes, linked flash, static RAM, file size, and observed stack
   where existing qualification provides it. Inspect the fixed caller's final
   disassembly and callback/vtable references. Attribute StringError/Unicode
   removal only if all live roots disappear. No local QEMU execution is needed
   or authorized for this draft.

6. **Stop if the benefit is absent or costs regress.** A host pass establishes
   host behavior only. A smaller fixture ELF establishes that fixture's linked
   saving only. Adoption requires a worthwhile measured production result plus
   the relevant existing NXRS target/ABI and error-path qualification; no such
   result exists for this candidate.

## Checks completed here

Only source review and patch packaging were performed: verify both original Git
blob identities, apply the generated patch to a temporary copy of the two-file
original tree, and compare the result byte-for-byte with `patched/`.
No Rust compilation, behavioral execution, candidate size measurement, or
production integration was performed. The source-level preservation arguments
above remain subject to the proposed differential and target checks.
