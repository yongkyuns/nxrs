# Lean std retention: source and final-ELF audit

## Evidence and measured scope

This audit uses the SHA-verified artifact `15334594536` from [run 46322049049](https://github.com/yongkyuns/nxrs/actions/runs/46322049049), repository commit `ffca835a5a4df82768fcf231beb945fc2ba61eb9`, and its recorded source/profile overlays. Independent report replay passed with report SHA-256 `115ab7f1202b1ab9ef4659398765719a82950adf25ac2a61db8d6986a8b4e8f4`. The SDK remains ESP Rust `1.100.0.0`, rustc `860c29730837cf4d09ed05567438603730388d2a`, LLVM 23.1.2 and GCC 16.2.0.

The lean controls set `panic-immediate-abort=true`, retaining the size profile and trace-only selection. They deliberately change panic behavior. All normal workload comparisons remain subject to the frozen corpus and API scope. This document adds read-only source, ELF, disassembly and map analysis; it does not add a control or establish new runtime or physical timing results.

| Final image/control | Linked flash, bytes |
| --- | ---: |
| C baseline | 211,426 |
| Diagnostic Rust baseline | 256,402 |
| Lean Rust baseline | 220,762 |
| Diagnostic Rust full | 267,878 |
| Lean Rust full | 237,558 |
| Diagnostic Rust nativefs | 264,546 |
| Lean Rust nativefs | 228,722 |

The lean full image is **30,320 bytes smaller** than the diagnostic full image. Its feature increment is larger because lean policy removes **35,640 bytes from the baseline**, more than it removes from the full image. This is dependency sharing, not an increase in the absolute lean image.

## The remaining 9,336-byte lean baseline difference

Using the existing attribution parser's deduplicated, nonoverlapping ELF function ranges and independent map reconciliation:

| Location | Lean Rust baseline minus C baseline |
| --- | ---: |
| Named executable bodies | 7,713 |
| Literal pools | 408 |
| Text padding | 95 |
| Text outside named function ranges | 0 |
| Read-only data | 1,040 |
| Other initialized data | 80 |
| **Total** | **9,336** |

A disjoint name-based grouping places 2,913 named bytes in additional native helpers, 2,278 in Rust Once/TLS/thread support, 1,377 in OS-error interpretation/display helpers, 889 in entry/init/cleanup, 238 in Rust allocation helpers and 18 in abort helpers. These are locations, not independent removable amounts. Inlining, function sharing and native dependencies cross these groups.

The lean baseline contains **no named std panic-hook, std backtrace or `_Unwind_*` functions**. The remaining floor is therefore not merely a panic profile that failed to take effect.

### Ordinary entry and cleanup retain real lifecycle semantics

The lean baseline's `aidingbench_main` at `0x420243b8` still executes the ordinary std runtime path. The final instructions check standard descriptors with `fcntl`, reopen `/dev/null`/duplicate descriptors when necessary, set SIGPIPE behavior, record arguments, invoke Rust main and enter once-only cleanup. The NXRS main-thread identity Once is preserved. These operations can be required even when the application itself has little logic.

The cleanup closure at `0x42025340` (484 bytes) retains the stdout replacement/flush path, its reentrant lock, thread identity and TLS support. The generic Once body at `0x42024e8c` is 600 bytes. Its contended-wait branch uses `current_or_unnamed`; that reaches `Thread::new_current`, `Thread::new`, an owned `Arc` using the System allocator, and the native Parker. No Rust worker has to be spawned for this support to be link-reachable. This retained concurrency path does not show that an uncontended baseline actually executes it.

The baseline's 333-byte `Thread::new` also retains the optional-name conversion branch although `new_current` supplies `None`. Its instructions contain String/C-string validation/growth and calls to RawVec/reallocation helpers. Its handle construction contains an **80-byte native allocation** plus semaphore initialization. That is a source/disassembly description of a potential path, not a new observed heap total or proof of a per-operation allocation. Specialization of the known unnamed case is a possible implementation improvement; simply removing the current-thread handle or Once synchronization changes lifecycle/progress behavior.

### A small OS-error table keeps formatting reachable

The stdout flush error branch loads/registers the OS-functions table at `0x3c0455a8`. Its three final pointer entries are:

| Table slot | Target |
| --- | --- |
| `0x3c0455a8` | `format_error`, `0x420251a8` |
| `0x3c0455ac` | `decode_error_kind`, `0x42025210` |
| `0x3c0455b0` | `is_interrupted`, `0x4202e258` |

The cleanup branch at `0x42025438` obtains errno, checks/updates the registered table pointer and invokes the Interrupted predicate as needed. Although cleanup does not print the error, retaining this table keeps its formatting target reachable.

`format_error` calls `strerror_r`, formats its bytes through `CStr::display`, and thereby retains the 567-byte C-string Display body, lossy UTF-8 iteration and related output code. The raw-error construction is nonallocating. The formatter is retained because its address is in the table; this does **not** mean successful I/O formats errors, or that the formatter runs every time an error is constructed. Registration performs a load/comparison and a store only when the pointer differs.

This is an implementation-level coupling between error construction and formatting. The pinned core source itself has a TODO to replace this table mechanism with externally implementable items when available. A future core/std implementation could preserve the public Error API while improving link reachability. The audit does not establish an existing application switch that removes the table, or a saving from such a redesign.

## Why filesystem removal saves 8,836 bytes under lean policy

The nativefs change saves **3,332 bytes** under diagnostic policy and **8,836 bytes** under lean policy. The **5,504-byte interaction** reconciles as 2,326 additional named-body bytes, 2,992 read-only bytes, 176 literal bytes and 10 padding bytes. The same source change has different marginal cost because diagnostics previously retained shared formatting/Unicode machinery.

For the lean comparison alone:

| Location | Lean full minus lean nativefs |
| --- | ---: |
| Named executable bodies, net | 4,893 |
| Literal pools | 304 |
| Text padding | 39 |
| Read-only data | 3,600 |
| **Total saved by the nativefs control** | **8,836** |

This includes the entire native helper cost and all compiler reshaping, including negative deltas. It is not an estimate obtained by adding a few large std symbols.

### The large formatting root is invalid OpenOptions, not ordinary errno

The retained Unix File-open closure at `0x42027fdc` includes generic access/creation-mode validation. Its invalid-option branches call `Error::new::<&str>` at `0x42027940`. Source and instructions show the same three allocations as in the diagnostic build: message bytes, a 12-byte StringError box and a 20-byte Custom owner box. The valid benchmark options never select these branches.

The constructor stores the trait-object vtable at `0x3c0563e0` into the Custom owner. Final read-only words prove the relevant edges:

| Vtable entry | Target |
| --- | --- |
| `0x3c0563ec` | StringError Debug formatter at `0x420268e8`, **1,311 bytes** |
| `0x3c0563f0` | StringError Display formatter at `0x42026e9c`, **261 bytes** |

The Debug formatter's instructions directly reference `char::is_assigned`, Unicode lookup helpers and tables. The lean full image retains **3,038 bytes of named Unicode read-only tables**, **610 bytes of Unicode lookup bodies**, and a **105-byte `char::is_assigned` body**. Neither lean baseline nor lean nativefs contains these Unicode or StringError symbols.

Thus the call/reference chain is concrete: fixed application open calls retain a generic std open implementation; its invalid-option construction retains a dynamic error vtable; that vtable retains general String Debug formatting and Unicode classification. This is link-time reachability even though the application neither supplies invalid options nor logs these errors. `Error::from_raw_os_error` uses the separate static OS-function table; it does not construct StringError.

Removing panic diagnostics therefore removes one root for rich formatting, while ordinary std filesystem use introduces another. The two retained roots explain why diagnostic costs and API costs cannot be added independently. These selected symbol amounts are not a counterfactual saving for changing one error constructor: the compiler can inline, share or reshape other code after any change.

### Path and I/O adaptation remain part of the control

The lean image also retains general Path-to-C-string adaptation: a 384-byte short-path stack buffer with NUL validation and a cold allocating long-path fallback; callback erasure limits monomorphization. OpenOptions, rename/remove, exact-I/O loops and RAII/error cleanup contribute additional code. The nativefs control starts from the fixture's already-valid C-string paths and uses mechanical native operations under a Rust owner. It therefore changes representation and error plumbing together; it is not a pure one-variable test of the StringError vtable.

Exact-read EOF and zero-write errors remain static/nonallocating. The nativefs savings must not be explained as removing EOF allocations. Both variants preserve the admitted transaction behavior, retries and ownership checks; the lower-level control does not establish a portable replacement for the full std filesystem API.

## Improvements compatible with keeping std

The strongest candidates are improvements inside the std/compiler implementation, with the existing public APIs retained:

| Candidate | Why plausible | What remains to prove |
| --- | --- | --- |
| Separate pure open-flag classification from constructing invalid-option errors | The admitted modes are constants, but classification currently occurs inside the type-erased path callback together with custom-error construction | Constant specialization actually removes the invalid-error callback and its vtables while preserving path-error precedence and custom-error semantics |
| Improve specialization of `Thread::new_current`'s known `None` name | Its caller does not need the retained general name-conversion branch | Actual code removal without changing current-thread ownership, native Parker or cleanup behavior |
| Decouple raw OS-error construction from unused formatter reachability | Final table pointers explain retention even without error display | A core/std implementation that preserves public formatting/decoding semantics and qualification across supported targets |
| Improve Path/CStr adapter code generation | The existing generic callback and repeated representation conversion are concrete retained work | Whether the size reduction survives general-path semantics and does not increase other monomorphized code |

A precise next std-preserving experiment would classify the option bits in a small pure private function returning either native flags or a private invalid-option identifier, without constructing an `io::Error`. The valid callback would receive preclassified flags and only perform the existing native open/retry operation. The invalid callback would still run **after** the existing path-to-C-string validation/adaptation, and only then construct the original `Error::new` with the same kind, message and custom payload. Separate valid and invalid callbacks keep custom error construction out of the valid callback's reference graph. The pure classifier must remain visible to constant propagation at the fixed-option call sites; the target build must establish whether that actually prunes the unused invalid callback and its vtable/Unicode dependencies.

The experiment must preserve NUL/path-error precedence, long-path adaptation behavior, validation order, open flags/mode, retries and observable custom-error `get_ref`/`into_inner`/downcast behavior. The proposed separation is intended to allow that while changing link reachability; it is not a claim that adding `#[inline]` is sufficient. Replacing `Error::new` with `const_error!` would instead change the current custom payload. Skipping ordinary runtime initialization/cleanup, dropping required diagnostics or adopting a narrower native facade also changes policy/API behavior. None of these std candidates was patched or measured in this audit.

The ordinary-std controls that were measured save **708 bytes** in the lean combined variant: the feature increment falls from 16,796 to 16,088 bytes, leaving **11,220 bytes above the C increment**. This is a useful improvement, but does not establish negligible overhead with the existing std implementation.

The remaining lean nativefs feature gap is **3,092 bytes** (7,960-byte Rust increment versus 4,868-byte C increment). It still includes std Source/Uart errors, Rust code generation and safety/ownership behavior. It is not a measured irreducible Rust tax. Likewise, a fixed 9,336-byte ordinary-entry floor is not charged anew to every feature in an already-linked Rust image.

## Reproduction and source identity

`lean-source-attribution.json` accompanies this audit with input ELF/map/nm SHA-256 values, reconciled ledgers, exact changed function identities and the baseline name groups. It was calculated from the retained final artifacts using the existing `attribution.py` range parser; no target build or runtime execution was performed here.

Source files are from the pinned [`esp-rs/rust` revision](https://github.com/esp-rs/rust/tree/860c29730837cf4d09ed05567438603730388d2a):

- [Unix filesystem](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/fs/unix.rs), blob `46d5d33d23ac23d74e44d147b58925c2edbb6bda`.
- [Allocated I/O errors](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/alloc/src/io/error.rs), blob `0e3768c9a7ad841b072af810518b04933aeff327`; [boxed string conversion](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/alloc/src/boxed/convert.rs), blob `526e8b18a8031945a12bc6f1a8c6651784fd0d8f`.
- [Raw OS-error construction](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/io/error.rs), blob `f1208e090f04084688a78694e501afebeb4cd4b0`; [OS-functions registration](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/core/src/io/error/os_functions_atomic.rs), blob `dfaf59ae742de6269b462155a8dee140db227f33`; [Unix formatter](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/io/error/unix.rs), blob `5f60abf9d9528eb7c595387c6efaf81ab692d97c`.
- [Runtime](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/rt.rs), original blob `35d17d56ddd493c06676ca69f22e410a195a05f4`, NXRS-patched `d0ab4dd8912df40a8add055ff5b4b6bef4c8be5d`; [stdio cleanup](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/io/stdio.rs), blob `0848f97e69d327864e62805beb384cc09b37492b`.
- [Once](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/sync/once/queue.rs), blob `311c7b0db2d9072e946f0e0ab2d913084582bc9f`; [current-thread handle](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/thread/current.rs), blob `3512f04868303e188ed3994a69a29c79012953ee`; [Thread construction](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/thread/thread.rs), blob `bfcf0fa4953d2f422bdca16c3e7009d0e16cf978`.
- [Path adapter](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/helpers/small_c_string.rs), blob `f54505a856e05cca952669988b47a88663607507`.

