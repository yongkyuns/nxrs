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

## Compatibility decision

Keep this candidate inactive. At the recorded Rust revision, the change makes
`get_ref()`, `get_mut()` and `into_inner()` return `None` for these four errors
and changes their `Debug` output. Error kind and displayed text stay the same.
See the pinned [error accessors](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/core/src/io/error.rs)
and [owned-error methods](https://github.com/rust-lang/rust/blob/6c709eb428d472a3c3d93681c1ba37d44a1c27cf/library/alloc/src/io/error.rs).

[Issue #524](https://github.com/yongkyuns/nxrs/issues/524) tracks the required API
compatibility decision and fresh baseline/candidate target measurements. The
current SDK build path does not enable this experiment. Its original patch,
negative test and recorded measurements remain unchanged.
