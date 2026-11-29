# NTP source qualification

This target fixture composes the production NTP sampler, single-source time
controller and NuttX time HAL. A manually encoded loopback peer uses a fixed 2190
UTC epoch plus `Instant` elapsed time, independently of the device wall clock and the
production NTP conversion code. One caller drives both sockets; it creates no
worker, channel, or external network dependency.

The fixture starts the wall clock near the Unix epoch, obtains a sample without
changing that clock, and lets the controller seed and verify it. Its 2190 era
pivot is more than half an NTP era from startup, so using unknown realtime as the
pivot cannot accidentally pass. It checks a
wrong originate cookie, an otherwise valid reply from a different peer both
before and after socket connection, an oversized reply, bounded silent and noisy
peer deadlines, a delayed pre-suspend
response rejected after resume, and fresh synchronization. It runs
twice on fresh kernels. Protocol arithmetic and malformed-packet cases are
covered by the service's host tests. This does not qualify Internet source
accuracy, physical network latency, hardware RTC retention, or product scheduling.

## Reproduce

Use the prepared toolchain described by the existing
[clock fixture](../../clock-control/README.md#reproduce). From the repository root:

```sh
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export MAKEFLAGS="EXTRALINKCMDS=--wrap=systick_initialize"
cargo nxrs build \
  --manifest-path tests/nuttx-std/time-sync/ntp/Cargo.toml \
  --profile mps2-an521-ntp --size-optimized \
  --target-c-source tests/nuttx-std/clock-control/qemu_systick_clock.c \
  --out target/ntp-contract
python3 tests/nuttx-std/udp/check-abi.py --out target/ntp-contract
python3 tests/nuttx-std/time-sync/ntp/run.py \
  --image target/ntp-contract/nuttx/nuttx --output target/ntp-contract/captures
```

The socket gate must run while the build's referenced Cargo metadata still
exists. The runner rejects an image or configuration that differs from that
gate. It reuses the existing MPS2 runner with the same QEMU SysTick correction
and deterministic `-icount shift=3,sleep=off` settings as the time qualification.

The native profile enables IPv4 UDP loopback, socket options, read-ahead and
UDP write buffers, and the high-priority work queue required by the loopback
driver. UDP write buffering is required for the pinned NuttX send path to honor
nonblocking mode; its unbuffered send path waits for driver completion. It disables
TCP, IPv6, external NICs, native debug instrumentation and RTCs. NTP adds no
worker: the native work queue is an existing network-driver requirement shared
with ordinary UDP.

The buffered native path can still wait for ARP or IPv6 neighbor resolution
before checking nonblocking mode. Those paths are explicitly disabled here;
physical network integration must qualify its actual address-resolution and
driver paths separately. UDP notifier-based transmit draining is also disabled:
the pinned notifier-enabled close path can wait indefinitely for queued sends,
even on a nonblocking socket. Broadcast reception remains enabled. The fixture
confirms a foreign matching-cookie packet is queued before connection, then
requires the query's explicit source-address check to reject that retained
read-ahead before accepting the configured peer. This avoids relying solely on
the kernel's connected UDP filtering; it does not claim to exercise broadcast
routing itself.

## Incremental footprint

The [small consumer](footprint/src/main.rs) has two feature variants. Both create
the same single-source controller solely to obtain an epoch, bind a socket,
send one 48-byte request, make two nonblocking receive attempts, and close it.
The `ntp` feature uses the production query; the default variant uses direct
`std::net::UdpSocket` operations. Results cross `black_box` boundaries. Neither
variant contains the test peer, formatted transcript, or lifecycle assertions.

Build `footprint/Cargo.toml` with the same command, profile and native helper,
first without features and then with `--features ntp`. Run the socket gate for
each image and pass `--footprint` to this runner for its exit-status smoke check.
Use `--size-optimized`: the frontend otherwise disables LTO. Rust uses
`opt-level=z`, fat LTO, one codegen unit and immediate panic abort; native C uses
`-Os`.

This measures NTP's increment **over an already available UDP transport** in a
specific small client. It excludes enabling the native network stack, an actual
product's controller/source lifecycle, DNS, periodic scheduling, and the test
instrumentation. Both variants use identical network and clock configuration.
Report `.text + .rodata + .ARM.extab + .ARM.exidx + .data` as linked flash,
`.data + .bss` as static RAM, and `nuttx.bin` size separately. These do not measure
peak heap or task stack use. Source hashes, build receipts, configuration and
toolchain identity must match before comparing images.

The behavioral image prints the target's `size_of::<Query>()` separately from
the static RAM comparison. Each live exchange retains that value and an owned
native socket; `poll` also uses a temporary 49-byte receive array. Native socket
and network buffers are additional resource costs shared with ordinary UDP.

## Results

The [retained comparison](footprint/results.json) is bound to published source
commit `db754e59a5aa68b446eeb4fa90d7cedd5eee4f84`, the actual compiler and SDK,
and each image's normal build receipt. The two footprint variants differ only
in the `ntp` feature; effective native configuration, native compilation context,
SDK, patches, source bytes and release settings match.

| Measurement | Direct UDP | NTP sampler | Change |
| --- | ---: | ---: | ---: |
| Linked flash | 140,012 B | 142,976 B | +2,964 B |
| Unpadded image | 140,012 B | 142,976 B | +2,964 B |
| Static data + BSS | 21,880 B | 21,876 B | −4 B |

The four-byte BSS difference is entirely linker padding: BSS input objects are
unchanged and fill falls from 33 to 29 bytes. It is not a runtime storage saving.
The actual target reports **144 bytes per live `Query`**, plus its temporary
49-byte receive array and the native socket/buffers. Peak heap and stack use were
not measured.

Independent symbol/map comparison accounts for the complete flash increment:

| Linked change | Bytes |
| --- | ---: |
| Inlined NTP setup/polling in the consumer | +2,108 |
| Named NTP helpers | +560 |
| Shared checked time scaling | +268 |
| Standard-library time support | +350 |
| Compiler-outlined code | +52 |
| Integer helper replacement | −376 |
| Linker fill | +2 |
| **Total** | **+2,964** |

The sampler reuses the existing bounded scaling arithmetic and adds no 128-bit
arithmetic helpers. These numbers include inlined caller code and newly reachable
support, so the named NTP symbols alone would understate the cost.

All three images passed the normal 134-observation ABI gate and all 43 socket
ABI checks, including the `MSG_PEEK` constant used by the queued-packet witness.
The normal gate separately records the preexisting unsupported raw `SIG_IGN`
mapping.
The behavioral image passed two fresh kernels; both small consumers passed one
fresh-kernel exit-status check. The retained console logs show bootstrap into
2190, packet admission, fixed silence/noise deadlines, and epoch rejection plus
fresh synchronization after resume. Image/config hashes bind every capture to
its compiled evidence.
