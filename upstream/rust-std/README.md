# Rust std patches

Normal NuttX builds use `esp-1.100.0.0` for Xtensa and
`nightly-2026-11-26` for ARM and the native simulator. Both use the private,
hash-pinned `libc 0.2.191` binding. Preparation changes only a copied SDK;
the target ABI gate checks the actual compiled binding before a firmware build
is reported as successful.
See [patchset provenance](../../docs/upstream-patchsets.md).

The Xtensa SDK still needs
[native pollfd initialization](patches/0001-native-pollfd-initialization.patch).
The current nightly already contains that initialization: its exact source
preimage is checked and recorded without reapplying the fix. Both SDKs need
the [current libc poll layout](../libc/patches/0005-current-nuttx-pollfd-abi.patch),
directory/inode layout and socket alignment patches. `libc 0.2.191` already
has the NuttX 13.1 open flags, so the older open-flags patch is not applied.
The [Xtensa wchar fix](../libc/patches/0007-nuttx-xtensa-wchar.patch) selects the
unsigned 16-bit type used by the pinned Espressif GCC 16.2 toolchain and NuttX
headers. The compiled gate checks its size, alignment and signedness; a native
toolchain with a different wide-character model is rejected.

The [NuttX POSIX/libc patch](../libc/patches/0008-nuttx-posix-clock-scheduler-syslog.patch) declares clock setting and scalar thread priority, and corrects the native `timeval.tv_usec` field on LP64. Rust std already uses that structure for socket timeout operations, so the corrected libc layout supplies its NuttX fix without extending the public std API. The ABI gate checks the compiled libc used by std and the direct OS caller.

Current SDK context patches are 0013–0020. The native channel and parker
implementation bodies are unchanged. Explicit preparation of the older SDKs
remains available for the frozen compiler/std proposals; it does not relabel
those proposals or their measured results as current-toolchain qualification.

These are compatibility fixes for the selected NuttX ABI. The channel and
parking implementations below make separate choices about RTOS scheduling and
handoff costs. Upstream [bounded channels](https://doc.rust-lang.org/std/sync/mpsc/)
already provide a preallocated buffer of fixed size.

## Fixed-precision float formatting

[Patch 0020](patches/0020-nuttx-bounded-fixed-precision.patch) adds a
NuttX-only fast path in `core::fmt` for `Display` and precision-bearing
`Debug`. For zero through seven fractional places, it rounds the exact binary
significand to a scaled `u64`, generates digits with Rust's existing integer
formatter and applies the existing sign and padding rules. The full formatter
handles precision and magnitudes outside that range. The fallback has its
own non-inlined stack frame so the normal path does not reserve its 1 KiB
scratch buffer. Standard shortest and exponential formatting retain their
original implementation.

Both current pinned SDKs share the same checked input and output source blobs.
Preparation records the patch and validates them when using a shared SDK.
Desktop toolchains and the frozen legacy NuttX comparison SDKs do not receive
this patch. The [syslog fixture](../../tests/nuttx-std/syslog/README.md) checks
standard formatting against a digest produced by unmodified desktop Rust,
including special values, rounding boundaries, padding, and fallback. It also
checks physical timing, stack and native allocation requests.

## Immediate allocation failure

The [NuttX allocation failure patch](patches/0019-nuttx-immediate-allocation-failure.patch)
passes the requested byte count to the native fatal handler in current
NuttX `panic=immediate-abort` builds. The handler avoids Rust formatting,
allocation error hooks and the ordinary logging path. A fallible allocation
still returns its normal error. Legacy comparison SDKs keep their pinned
sources. The patched source and receipt are checked when reusing a private SDK.
See [retained crash reporting](../../docs/nuttx-memory-qualification.md#retained-crash-reporting).

## Raw-address backtraces

The [trace-only backtrace patch](patches/0018-trace-only-backtrace-no-cwd.patch)
removes `env::current_dir()` from std's raw-address backtrace printing path.
That path has no source filenames to shorten. The query previously reached
Unix `getcwd` through a heap-backed buffer, even with
`backtrace-trace-only` enabled. Symbolized backtraces retain their directory
lookup; Miri still skips it.

This patch is applied to the pinned current `esp-1.100.0.0` and
`nightly-2026-11-26` SDKs, whose source preimages match. Preparation records the
original and patched source blobs and patch digest. Normal builds also check
that evidence and the actual backtrace source when reusing a shared SDK; an
older shared SDK must be prepared again in a new private directory. Explicit
legacy SDK preparation retains its frozen patch set and does not include this
fix.

The [backtrace qualification](../../tests/nuttx-std/backtrace/README.md) includes
the original-source failure control, raw/symbolized/Miri selections, stale SDK
rejection and matched target-code checks. This removes one avoidable filesystem
and allocation dependency. It does not make the entire panic path allocation
free, lock free or bounded in latency, and does not change the product panic
policy. See [issue #524](https://github.com/yongkyuns/nxrs/issues/524).

## NuttX runtime entry

The [current main-thread identity patch](patches/0013-current-nuttx-main-thread-once.patch)
publishes that image-wide identity once for `target_os = "nuttx"`. Flat NuttX
builtins enter the same linked std runtime more than once; rewriting the ID
can race readers on 32-bit targets. Per-builtin `sys::init` still runs, including
descriptor sanitization, signal setup and argument initialization. Both current
SDKs share the checked runtime preimage, which initializes the main-thread ID
before `sys::init`. The legacy SDKs retain [patch 0012](patches/0012-nuttx-main-thread-once.patch)
for their earlier initialization order. Each SDK ledger records its exact patch
and resulting source digest. Other targets keep the original initialization.

This fixes the main-thread identity race only. It does not make std's image-wide
argument pointers or buffered standard streams task-group-specific, and it does
not qualify arbitrary concurrent or restarted Rust builtins. The
[SSH fixture](../../tests/nuttx-std/ssh/README.md) uses serialized remote probes
and separate owned files for its local console.

## Native NuttX channel and parking

NuttX bounded channels use one Rust-owned transaction for the ring and FIFO
waiters. Completion, timeout, disconnect and ownership stay in Rust; allocation,
message destruction and native wakeups occur after unlocking. Native parking
uses a coalesced semaphore permit with monotonic deadlines and EINTR handling.
This implements std's existing
[single-permit notification contract](https://doc.rust-lang.org/std/thread/fn.park.html).
Zero-capacity and unbounded channels retain the upstream algorithms. Their
operation boundaries use `#[cfg_attr(target_os = "nuttx", inline(never))]` so
NuttX flavor dispatch does not copy those algorithms into bounded-channel
callers. This also lets product linker policy keep alternate flavors in flash.

Preparation selects the new queue and parker only for `target_os = "nuttx"`,
once at the OS boundary. Both pinned Rust SDKs consume the same implementation
bodies; only their module selectors differ.
The SDK ledger records source preimages, patches and the tiny native lock binding.
The NuttX build verifies and stages that binding automatically, including when
reusing a prepared SDK. Apps need no feature or native source argument. Installed
SDKs remain unchanged, and normal host builds use their prebuilt std. Completion
publication does not borrow the whole waiter across its final release store;
the owner may retire that stack immediately.
A retained `Thread` owns notification after publication.

The normal target ABI gate also checks semaphore storage/alignment and
`SEM_PRIO_NONE`. See the [ownership controls](../../tests/nuttx-std/channels/README.md)
and [event-driven performance analysis](../../docs/std-channel-performance.md) for
validation and remaining limits.

The [physical campaign summary](https://github.com/yongkyuns/nxrs/blob/3410313500a29d31c5c45d2183cd3bc599969ae7/docs/std-channel-performance.md)
is retained at revision `3410313500a29d31c5c45d2183cd3bc599969ae7`.
The subsequent target guard on outlining preserves the NuttX `inline(never)`
setting and all runtime bodies. No hardware rerun accompanies that scope change.
The host runner requires a prepared SDK and deliberately rebuilds std with the
queue selector overridden. Its controls check queue semantics with host locking
and parking. They do not qualify NuttX IRQ behavior or performance on other
targets and channel flavors. The recorded device results cover the
combined queue, parker, context-switch and placement configuration.

## Optional NuttX std math RFC

This is an **inactive evaluation patch**, not a replacement for the qualified
std preparation or an installed SDK. The
[proposal manifest](proposals/series.json) pins the Rust revision, three source
preimages and patch bytes. The change belongs in std, not an application
wrapper or Cargo feature.

For `target_os = "nuttx"`, `f32`/`f64` `asinh`, `acosh` and `atanh` call the
corresponding C libm routines. Other targets retain their original formulas.
NuttX's selected libm must provide all six symbols. This makes C and Rust use
the same math implementation; it does not promise correctly rounded results
for every input, stable NaN payloads, or identical `errno` behavior.

The [matched device report](../../tests/arithmetic-parity/results/esp32s3-std-math-2026-10-06.json)
contains three full ESP32-S3 runs, with unchanged compiler, kernel, inputs and
C flags. All six changed math cases agree bit-for-bit and stay within 1 ULP
of their oracle in that corpus. There are no arithmetic errors. The remaining
six raw differences across all three runs are signed-zero choices in
`f32::min/max`, which the suite's contract permits.

The new wrappers are 49 B (`f32`) and 51 B (`f64`), versus 99–184 B for the
old formulas. These are symbol sizes, not full dependency or firmware deltas.
`f64::asinh` becomes faster, but some old formulas were faster than the chosen
libm implementation. Consistent implementation and fewer wrapper instructions
do not mean every math function is faster.

Use the [same local/CI preparation](../rust-llvm/BUILDING.md#optional-std-math-rfc)
to archive an independent qualified std snapshot, prepare a fresh patched
copy and pass its provenance to the compiler builder. The applicator rejects
wrong pins, unsafe archives and reapplication; the builder reverses the
public patch to verify its original preimages, then checks the complete
packaged source inventory. The std ledger is recorded separately from LLVM
in compiler, arithmetic build and public measurement provenance.

No normal build, SDK or CI job is activated by adding this RFC.
