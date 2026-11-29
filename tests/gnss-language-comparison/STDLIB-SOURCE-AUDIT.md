# Pinned std source audit for the GNSS size comparison

This is a source and retained-ELF audit, not a new firmware measurement. The qualified comparison is commit `cccb97f5549b42a88ec1d3e8057d54e96e2f1c00`, with results recorded by `9c23434e8a9fcc30a38b008aae3b8f4b789c696e`. Its Rust incremental gap is **6,608 bytes**, separate from its **44,976-byte baseline difference**. Neither number is a universal or unavoidable Rust language cost.

## Exact toolchain and profile

The qualified target used Rust `1.100.0-nightly` (`860c29730`, 2026-11-16), ESP SDK `1.100.0.0`, LLVM `23.1.2`, and GCC `16.2.0` (`esp-16.2.0_20261109`). The corresponding source revision is [`esp-rs/rust@860c29730837cf4d09ed05567438603730388d2a`](https://github.com/esp-rs/rust/tree/860c29730837cf4d09ed05567438603730388d2a). The SDK rust-src archive SHA-256 is `bec4a2e7d914c237391f9dda1f530975d92fda6fb15b3c7ccc3053cb116f9d4e`. The retained patch provenance's original `rt.rs` and Unix PAL blobs match that revision exactly.

The experiment explicitly selects `size-optimized = true`, `trace-only-backtrace = true`, and `panic-immediate-abort = false`. The ordinary frontend builds std with size optimization and fat LTO, uses `panic=abort`, and enables both `backtrace-trace-only` and `backtrace`. Thus aborting panics still retain the default panic hook and raw-address backtrace support.

**Current default policy must be distinguished.** At current main `29b7abadd79ba0195c123c513cf6151856bb96ec`, the [CoreS3 profile](https://github.com/yongkyuns/nxrs/blob/29b7abadd79ba0195c123c513cf6151856bb96ec/platform/cores3/profile.toml) specifies only size optimization in its build table. The [frontend's `panic_policy`](https://github.com/yongkyuns/nxrs/blob/29b7abadd79ba0195c123c513cf6151856bb96ec/tools/build/src/nuttx.rs) defaults to `(trace=true, immediate=true)` when neither trace nor immediate abort was explicitly selected. Its unit test asserts that behavior; an explicit trace selection preserves diagnostics unless immediate abort is also requested. With default CLI options, current CoreS3 therefore selects **immediate abort**, unlike this frozen comparison. The 44,976-byte diagnostic baseline cannot be presented as the current default NXRS startup floor. The current default's size has not been measured in this audit. The causal variants retain the frozen policy so that their differences remain comparable.

## Filesystem paths and error construction

### Short valid paths: no path heap allocation, but adaptation work remains

`File::open` and `OpenOptions::open` accept `AsRef<Path>`. The Unix implementation calls `run_path_with_cstr`, which obtains encoded path bytes and passes a type-erased `&dyn Fn(&CStr)` callback to the syscall operation. For NuttX, lengths below **384 bytes** take a stack buffer, copy the path, append NUL, validate it, and invoke the callback. Longer paths take a cold `CString::new` allocation path. The callback erasure is deliberate upstream code to limit monomorphization.

The benchmark already receives valid NUL-terminated paths through its C ABI, converts them to `OsStr`/`Path`, and std converts back. `Path::new` and `OsStr::from_bytes` do not themselves allocate. A test-only Rust RAII owner over native primitives can reuse that existing C-string representation and remove the adaptation. This measures an API/representation choice. It does not establish that a general portable `Path` API is free, or that arbitrary path inputs have identical costs.

There is an internal Unix `File::open_c`, but no public `std::fs::File::open_c` API. `OpenOptionsExt` still passes through std's access/creation validation. The qualified final code retains generic validation and long-path fallback even though its actual options are fixed and its fixture paths are short. Better inlining/specialization is a possible compiler/library improvement, not a saving established by this audit. The existing fat-LTO size profile did not eliminate those paths.

### Invalid OpenOptions: three allocations are retained, but not executed by admitted options

Unix `get_access_mode` and `get_creation_mode` construct `io::Error::new(InvalidInput, "...")` for invalid combinations such as no read/write/append mode, creation without write access, and append plus truncate. This expands through:

1. `From<&str> for Box<dyn Error + Send + Sync>` creates a `String`.
2. `From<String>` boxes a `StringError(String)`.
3. `custom_owner_from_box` boxes a `Custom` owner with drop callbacks.

The target's `Error::new::<&str>` body at `0x4202ba50` confirms all three allocations: message storage through `__rust_alloc`, a **12-byte** StringError box through `malloc`, and a **20-byte** Custom box through `malloc`. These sizes exclude allocator metadata and are specific to the measured 32-bit target. Its call sites occur in the retained generic OpenOptions validation.

The benchmark's read-only and write/create-new options are always valid. Those allocations are therefore **retained flash paths, not heap activity on any admitted benchmark transaction**. Ordinary OS failures such as ENOENT do not take this string-allocation path.

Upstream already has `io::const_error!` for static kind/message errors. Substituting it in OpenOptions could remove these allocations and ownership helpers, but would change observable `get_ref`, `into_inner`, and downcast behavior for invalid options. It is not automatically a semantics-preserving global std patch. No such patch is proposed or applied here.

### Exact I/O and raw OS errors

The default `Read::read_exact` retries Interrupted and returns the static `Error::READ_EXACT_EOF` on short EOF. `Write::write_all` retries Interrupted and returns the static `Error::WRITE_ALL_EOF` on zero write. Both constants use nonallocating `const_error!`. Consequently, an explicit-loop control measures convenience-helper/code-generation/error-representation effects; it does **not** remove dynamic allocation from those EOF errors.

`io::Error::from_raw_os_error` is also nonallocating. This pinned std/core implementation registers a static OS-functions table containing formatting, error-kind decoding and Interrupted decoding. Construction performs a relaxed pointer load/comparison, with a cold store only if the table differs. `kind()`/Interrupted decoding load the table and call through it. Successful read/write operations skip this error-construction path. WouldBlock/Interrupted can still be common outcomes in a nonblocking loop, so their handling is part of the relevant workload. Flash retained by the formatting function pointer is not evidence that formatting executes on successful I/O.

### Native-control equivalence details

The pinned std Unix open implementation always adds `O_CLOEXEC`; default creation mode is `0666`. `open` and `sync_all` retry EINTR through `cvt_r`. Rename and unlink use `cvt` once. `OwnedFd::drop` calls close once and ignores its result; it deliberately does not retry EINTR because closing a reused descriptor can be unsafe on implementations with older close semantics. A lower-level qualification control should preserve these behaviors even when the present corpus does not provoke every one.

## What accounts for the baseline difference

The existing attribution parser was applied read-only to final `c-base` and `rust-base` ELF/map/nm artifacts. It uses deduplicated nonoverlapping `STT_FUNC` ranges, and independently reconciles text inputs with the map. The exact ledger is:

| Location | Rust baseline minus C baseline, bytes |
| --- | ---: |
| Named executable bodies | 29,516 |
| Literal pools | 1,856 |
| Text padding | 347 |
| Text outside named function ranges | 57 |
| Read-only data | 13,104 |
| Other allocated initialized data | 96 |
| **Total** | **44,976** |

A disjoint **name-based location grouping** of the 29,516 named-body bytes gives the following. A body may contain inlined code from other categories, and a caller can retain several categories. These are not independent causal savings or an estimate of removable bytes.

| Named-body group | Bytes |
| --- | ---: |
| Formatting, string/byte display, Unicode, including error display | 8,741 |
| Panic, backtrace and failure entry points | 6,064 |
| Rust threads, TLS and synchronization | 3,940 |
| Native unwind/support archive functions | 3,753 |
| Other added/native reshaped functions | 3,326 |
| Rust I/O/path helpers outside preceding groups | 1,591 |
| Runtime/app entry, init and cleanup | 1,071 |
| Rust allocation/ownership outside preceding groups | 1,006 |
| Remaining Rust type identification | 24 |
| **Total** | **29,516** |

The grouping applies first-match rules in that semantic order except runtime is selected first, and panic before formatting. Error display belongs to formatting; panic payload formatters belong to panic; stdio cleanup specializations without a runtime name fall into synchronization. Exact alias deduplication prevents double counting. The larger literal/data totals are deliberately not assigned to these names. As a separately checkable subset, **3,038 bytes** of added read-only data have explicit `core::unicode::unicode_data` object names.

Examples show why calling the entire floor just startup or just panic is inaccurate: `backtrace::output_filename` is 1,255 bytes; `panic_with_hook` 888; `get_backtrace_style` 550; the runtime cleanup closure 555; the default hook's current-thread-name closure 569; generic Once, RwLock, TLS, errno, native alignment allocation and signal/fcntl support also remain. The std baseline's ordinary entry initializes thread identity and native process state; exit cleanup retains stdout ownership/flush code even though the fixture prints through C.

### Pinned library/SDK improvement opportunities, not measured savings

Two concrete retained-code observations merit later investigation without changing panic output requirements:

- Trace-only backtrace still constructs `cwd`, a filename-printing closure and `BacktraceFmt` before selecting its raw-address branch. Final code retains the 1,255-byte `output_filename` helper and related paths. Specializing trace-only setup may remove unused machinery while keeping output, but requires an exact std-source control and panic-output qualification. No amount is promised.
- The linker map shows the SDK's `libgcc.a(unwind-dw2-xtensa.o)` and `unwind-dw2-fde.o` contribute whole `.text` sections, respectively `0x85c` and `0x61e`. Rust references `_Unwind_Backtrace`/`_Unwind_GetIP`; the same objects also retain `_Unwind_RaiseException`, `_Unwind_Resume`, registration and other entry points. Along with `lib2funcs.o`, these three objects contribute **3,974 allocated bytes** (3,810 text, 48 literals, 112 read-only data, 4 initialized data), plus 8 BSS bytes. Much of this supports actual stack walking; it cannot all be removed. Finer function-section packaging may let the linker discard unused routines, but requires a supported SDK rebuild and validation. Symbol presence is not proof that aborting Rust panics unwind.

These are upstream/toolchain packaging opportunities, not evidence of a GNSS HAL wrapper defect. The retained NXRS std patch inventory changes main-thread initialization, NuttX parking/channels, standard-fd sanitation, SIG_IGN, poll and libc ABI details. It does **not** patch filesystem adaptation, error ownership, default exact-I/O loops or panic formatting. The main-thread Once patch prevents repeated builtin entry from republishing a shared identity; the fcntl/SIG_IGN patches preserve the NuttX ABI and startup contract. Deleting those is not a size optimization with established equivalent behavior.

## Predictability and claim boundary

`panic=abort` does not imply a bounded/nonallocating diagnostic path. The default hook obtains a payload; a formatted payload's `get()` calls `FormatStringPayload::fill`, which formats into a `String` before the hook's 512-byte output buffer. The hook also obtains the backtrace lock, thread identity/name, and optional backtrace. Static-string payloads avoid that particular String construction. A fixed output buffer does not bound user formatting, stdout/stderr waits, native work or all allocations. None of the normal transaction observations qualifies every panic/OOM path.

The immediate-abort strategy routes core panic entry points directly to an abort intrinsic, bypassing message/hook/backtrace work. It is a legitimate existing lean profile, but changes observable diagnostics and termination routing. Its savings must be measured separately, and must not be combined with same-policy causal controls as though the failure contract were unchanged.

The justified claim is that Rust permits low-overhead ownership/abstraction and selected operations can be thin native calls. **Generic std APIs are not uniformly negligible in flash, stack or failure-path machinery.** Avoidability must be demonstrated per selected API, representation, compiler/profile and retained baseline. Current tests do not infer physical CPU/latency overhead from flash, and sampled heap watermarks do not bound transient/native allocations. New variant results should identify savings that preserve std and the frozen behavior separately from lower-level API controls and diagnostic-policy controls.

## Pinned source references and git blob identities

All Rust paths below are under the exact ESP Rust source revision above. These are git blob hashes, not SHA-256 artifact digests.

| Source | Blob |
| --- | --- |
| [std Unix filesystem](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/fs/unix.rs) | `46d5d33d23ac23d74e44d147b58925c2edbb6bda` |
| [std public filesystem API](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/fs.rs) | `65b8ed634bc05a337b102510131b96c11c966ef3` |
| [small C-string adapter](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/helpers/small_c_string.rs) | `f54505a856e05cca952669988b47a88663607507` |
| [allocated I/O errors](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/alloc/src/io/error.rs) | `0e3768c9a7ad841b072af810518b04933aeff327` |
| [boxed error/string conversions](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/alloc/src/boxed/convert.rs) | `526e8b18a8031945a12bc6f1a8c6651784fd0d8f` |
| [Read and default_read_exact](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/alloc/src/io/read.rs) | `a05dade2bdcf6e6c84869655711e55f736bcde2e` |
| [Write and write_all](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/core/src/io/write.rs) | `cdddd380885f4f9581647eb642a9867f283f7ba4` |
| [core I/O error representation](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/core/src/io/error.rs) | `c0de8822b456b170be175215109b18fc939f5cbe` |
| [raw OS-error construction](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/io/error.rs) | `f1208e090f04084688a78694e501afebeb4cd4b0` |
| [OS-function table](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/core/src/io/error/os_functions_atomic.rs) | `dfaf59ae742de6269b462155a8dee140db227f33` |
| [OwnedFd drop](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/os/fd/owned.rs) | `87a8e20bad0d36d57811bf218a9efcb2dbb1aa70` |
| [runtime](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/rt.rs) | original `35d17d56ddd493c06676ca69f22e410a195a05f4`; NXRS patched `d0ab4dd8912df40a8add055ff5b4b6bef4c8be5d` |
| [panic hook/payload](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/panicking.rs) | `f69e0a749f5797bf4a0a0808adf942f993dc352d` |
| [core panic strategies](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/core/src/panicking.rs) | `04722e4e2fc10eec88dac445c790e856c3fab8a5` |
| [abort panic runtime](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/panic_abort/src/lib.rs) | `6e9736bc4bd97f0b1b2448cc2b60a60bf2a95dbd` |
| [backtrace output](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/sys/backtrace.rs) | `858a95882b39f5ded076135e54f7731a34b428e8` |
| [stdio cleanup](https://github.com/esp-rs/rust/blob/860c29730837cf4d09ed05567438603730388d2a/library/std/src/io/stdio.rs) | `0848f97e69d327864e62805beb384cc09b37492b` |
| [frozen NXRS frontend](https://github.com/yongkyuns/nxrs/blob/9c23434e8a9fcc30a38b008aae3b8f4b789c696e/tools/build/src/nuttx.rs) | `73dcfb3380971c857f1472f82a23ae49c4b07251` |
| [current NXRS frontend](https://github.com/yongkyuns/nxrs/blob/29b7abadd79ba0195c123c513cf6151856bb96ec/tools/build/src/nuttx.rs) | `a827fbc791433acec49f994e43102b8f69211b3a` |

NXRS startup patches at the frozen repository revision are [main-thread Once](https://github.com/yongkyuns/nxrs/blob/9c23434e8a9fcc30a38b008aae3b8f4b789c696e/upstream/rust-std/patches/0013-current-nuttx-main-thread-once.patch) (`721d5f25625a6d7c5bdfd559b31e4991e9513361`), [standard-fd sanitation](https://github.com/yongkyuns/nxrs/blob/9c23434e8a9fcc30a38b008aae3b8f4b789c696e/upstream/rust-std/patches/0015-current-nuttx-fd-sanitization.patch) (`f2ed783a82cb74ad0c1afdf0d436d881ff539c99`), and [SIG_IGN ABI](https://github.com/yongkyuns/nxrs/blob/9c23434e8a9fcc30a38b008aae3b8f4b789c696e/upstream/rust-std/patches/0016-current-nuttx-sigign.patch) (`a358fc0ba1b97b17d6e18f4ef6858b6a02140d22`).

