# Native syslog qualification

Does standard `syslog()` preserve the bounded tracker log path at a reasonable
cost? This test runs the production Rust publisher, logger and reader through
the real NuttX formatter and RAMLOG. The raw native write and direct C
formatting provide comparison paths. It also checks stack use and Rust
allocator calls. The fixture runs without physical sensors, a network or a log
daemon.

## Run

Use the normal NXRS cross-toolchain setup and pinned submodules. Build the
fixture for Cortex-M33 or dual-core ESP32-S3. Both test profiles share the
product RAMLOG settings and enable native floating-point formatting.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/syslog/Cargo.toml \
  --target mps2_an521_ram_syslog --out target/syslog-arm
python3 tests/nuttx-std/syslog/run.py target/syslog-arm/nuttx/nuttx \
  --log target/syslog-arm/console.log
python3 tests/nuttx-std/syslog/run.py target/syslog-arm/nuttx/nuttx \
  --raw --log target/syslog-arm/raw-console.log

cargo nxrs build --manifest-path tests/nuttx-std/syslog/Cargo.toml \
  --target esp32s3_qemu_ram_syslog_smp --out target/syslog-esp
python3 tests/nuttx-std/syslog/run.py target/syslog-esp/nuttx/nuttx.merged.bin \
  --machine esp32s3 --qemu qemu-system-xtensa --log target/syslog-esp/console.log
python3 tests/nuttx-std/syslog/run.py target/syslog-esp/nuttx/nuttx.merged.bin \
  --machine esp32s3 --qemu qemu-system-xtensa --raw --log target/syslog-esp/raw-console.log
```

The ESP32-S3 runner accepts `--qemu-data` when the emulator requires a separate
ROM directory. Add `--wall-clock` for a separate scheduling check without
instruction-counted time. Each run starts a fresh guest so the loggers
can each install its own global backend. Results include guest elapsed time
for 10,000 calls, task stack high-water marks and the native heap used. The `SYSLOG_FORMAT` rows measure direct native
formatting, Rust `log` formatting and the existing bounded `FixedDecimal`
formatter. Each case verifies its rendered bytes through RAMLOG before timing.
The fixture checks first use and 10,000 repeated calls for Rust allocator
activity, with an allocating positive control. Native heap use must be
identical before and after each warm measurement. The test checks reader
exclusivity and reopen, startup and literal percent/UTF-8 text, then verifies
160 distinct maximum-size messages from two concurrent tasks with no missing
or interleaved messages. The timing sequence intentionally overfills the ring.
The integrity check drains between bounded bursts to measure message framing
separately from expected overwrite.

## Physical CoreS3

The ordinary test profile inherits the dual-IMU CoreS3 product CPU, cache,
heap, stack-coloration and RAMLOG settings. It runs the isolated syslog
fixture, without the tracker sensor and communications workload. Build the
ordinary timing image and the separate allocation-counting image. The latter
uses the existing NuttX diagnostic configuration, including
`MM_ALLOC_REQUEST_TRACE` and both native system heap counters.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/syslog/Cargo.toml \
  --profile cores3-syslog-qualification --out target/syslog-cores3
cargo nxrs build --manifest-path tests/nuttx-std/syslog/Cargo.toml \
  --profile cores3-syslog-allocations --out target/syslog-cores3-allocations
```

On the identified CoreS3, save and verify the flash sectors to be replaced.
Load the ordinary image and run `syslog_probe` at the NuttShell prompt. Load
the diagnostic image and run `syslog_probe allocations`. Retain the console
logs and effective configurations. Restore and verify the original flash
sectors when finished. A native configuration without request counters must
reject the `allocations` command.

The diagnostic mode requires zero observed user/kernel heap allocation
requests during initialization, representative first-use operations and
steady-state format windows, as well as zero Rust allocator calls. Both
native heap counters are process-global. Other runnable allocating tasks
would invalidate an isolated zero-count window. The fixture deliberately
allocates and releases C and kernel memory before measuring, so an inactive
counter cannot pass the positive control. Native heap request counters cover
allocation and reallocation attempts. They do not count every native free.

For an emulated regression check of the same native counter path, build the
MPS2 allocation profile and require the instrumented output in the runner.

```sh
cargo nxrs build --manifest-path tests/nuttx-std/syslog/Cargo.toml \
  --profile mps2-an521-syslog-allocations --out target/syslog-arm-allocations
python3 tests/nuttx-std/syslog/run.py target/syslog-arm-allocations/nuttx/nuttx \
  --allocations --log target/syslog-arm-allocations/console.log
```

## Results

December 27, 2026, pinned NuttX and Rust SDK, QEMU 11.1.2 (Cortex-M33) and
Espressif QEMU 9.2.2 (two logical Xtensa cores). Both use instruction-counted
guest time with shift 3. These are emulated timing comparisons. Physical MCU
latency, CPU occupancy and full worker stack headroom remain to be measured.

### NuttX core fast path on CoreS3

December 28, 2026, 240 MHz dual-core CoreS3, with the
[fixed-precision core patch](../../../upstream/rust-std/README.md#fixed-precision-float-formatting).
The standard Rust formatting call is identical on the desktop and NuttX.
For small explicit precision and scaled magnitudes within `u64`, the NuttX
call uses bounded conversion storage. The same fixture compares the prior
standard formatter, the new standard formatter, and `FixedDecimal`.

| Example | Previous standard µs | New standard µs | Previous stack B | New stack B |
| --- | ---: | ---: | ---: | ---: |
| Text, 32 bytes | 20.56 | 20.56 | 2,224 | 2,224 |
| Text, 256 bytes | 46.22 | 45.30 | 2,272 | 2,224 |
| Signed i32 | 22.19 | 22.20 | 2,272 | 2,272 |
| f32, 3 decimals | 43.53 | 26.11 | 4,304 | 2,416 |
| f64, 7 decimals | 26.28 | 28.19 | 4,144 | 2,512 |
| IMU, six f32 + time | 127.78 | 62.16 | 4,496 | 2,672 |
| GNSS, three f64 | 92.36 | 46.90 | 4,416 | 2,592 |

Ordinary `log::info!` is now sufficient for these bounded values. The separate
instrumented physical image observed zero Rust and native allocation requests
in all 30 timing windows and the format parity test; positive controls counted
one request on each system heap. Both the ordinary and instrumented images
passed 160 concurrent record checks and the small-worker text check. The
original firmware sectors were restored and verified.

The [parity fixture](src/format_parity.rs) covers 32,500 output representations
from 500 deterministic f32/f64 values, including exact decimal rounding ties,
adjacent range-limit values, positive and negative zero, NaN, infinity,
subnormal values, width, alignment, Unicode fill, sign-aware zero padding,
precision-bearing Debug, shortest and exponential formatting, and the
full-range fallback. Unmodified desktop Rust 1.100.0 and the pinned current
nightly produced the same digest, `a3f71216f194e519`; actual NuttX Cortex-M33
QEMU and both physical CoreS3 builds matched it. The fixture also verifies a
writer error propagates without retrying the output.

The final Cortex-M33 instrumented test measured 72.5 µs guest time and
1,928 bytes of stack for six-axis standard formatting, with zero native and
Rust allocator calls. Physical means are for the isolated logging workload.
Full-range formatting still has its general stack requirement; qualify
arbitrary magnitudes and the complete product calling task separately.

The matched normal `motion_tracker-cores3` image builds with identical native
configuration and compiler had these linked costs.

| Resource | Baseline | With core patch and standard fusion logs | Change |
| --- | ---: | ---: | ---: |
| Flash code + read-only data | 1,317,473 B | 1,330,697 B | +13,224 B |
| IRAM | 83,200 B | 83,200 B | 0 B |
| Static DRAM | 97,768 B | 97,768 B | 0 B |
| Packaged firmware | 1,440,780 B | 1,442,452 B | +1,672 B |

The baseline used the explicit bounded formatter for its float logs, so the
linker could remove the general float formatter. Using standard `Display`
retains shortest and full-precision conversion for its runtime options.
Sharing the numeric fast path between f32 and f64 removed 1,172 bytes of
flash code and data compared with separate implementations. The linked
windowed-stack instruction check also passed. The packaged image difference
includes ESP image alignment.

### Physical CoreS3 baseline

December 28, 2026, CoreS3 (ESP32-S3, two cores, 240 MHz), pinned NuttX and
Espressif Rust SDK. The ordinary image and the separately instrumented image
both passed the 30 format cases, 10,000 calls each, and the concurrent
160-record integrity check. The ordinary clock and stack-coloration results
below use the product cache, RAMLOG and split-heap configuration. Mean time
includes complete formatting and native publication; stack use includes the
fixture task and resource probe.

| Example | Native (µs) | Rust (µs) | FixedDecimal (µs) | Native stack (B) | Rust stack (B) | FixedDecimal stack (B) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Text, 32 bytes | 14.53 | 20.56 | — | 1,760 | 2,224 | — |
| Text, 64 bytes | 16.04 | 24.10 | — | 1,760 | 2,224 | — |
| Text, 128 bytes | 18.49 | 31.86 | — | 1,712 | 2,272 | — |
| Text, 256 bytes | 24.07 | 46.22 | — | 1,760 | 2,272 | — |
| Signed i32 | 23.34 | 22.19 | — | 1,744 | 2,272 | — |
| Unsigned u32 | 24.30 | 22.26 | — | 1,744 | 2,272 | — |
| Signed i64 | 37.48 | 32.96 | — | 1,776 | 2,240 | — |
| Unsigned u64 | 38.93 | 33.77 | — | 1,776 | 2,288 | — |
| Hex u32, padded | 22.14 | 22.81 | — | 1,776 | 2,272 | — |
| f32, 3 decimals | 30.63 | 43.53 | 27.52 | 1,776 | 4,304 | 2,480 |
| f64, 7 decimals | 36.84 | 26.28 | 30.11 | 1,776 | 4,144 | 2,512 |
| IMU, six f32 + time | 103.15 | 127.78 | 74.76 | 1,952 | 4,496 | 2,688 |
| GNSS, three f64 | 77.72 | 92.36 | 50.94 | 1,840 | 4,416 | 2,592 |

The 3,584-byte reservation for the smallest tested worker had 3,360 bytes
available and used 1,856 for bounded text. The instrumented image's positive
controls detected one user-heap request and one kernel-heap request. All
30 measured format windows reported zero native heap requests and zero Rust
allocator calls, including initialization and representative first use.
The physical board's original firmware sectors were restored and verified.
These are isolated physical measurements. End-to-end worker stack headroom and
latency tails under simultaneous sensor, display, cellular and BLE workloads
remain separate qualification work.

The instrumented Cortex-M33 QEMU 11.1.2 fixture also passed all 30 windows,
with zero Rust allocator calls and zero native requests. That profile has a
single system heap. The existing ARM CI job runs this native counter check.

### Native and Rust formatting

The [format examples](src/formats.rs) use identical output records and
nonconstant inputs. The native path calls `libc::syslog()` with its own
format string and numeric arguments. The Rust path uses `log::info!` and
then the same native syslog/RAMLOG path. The earlier Rust formatter decoded
and re-encoded every Unicode character. The optimized formatter copies bytes,
replaces the three disallowed controls and truncates only at UTF-8 boundaries.
The `FixedDecimal` column uses Nxrs's existing bounded numeric display type,
with the optimized line formatter. All variants produce the expected text.

Mean guest microseconds per record (native versus Rust before/after the byte
copy change). A dash means the fixed-point formatter does not apply.

**ESP32-S3 SMP**

| Example | Native | Rust before | Rust optimized | Rust `FixedDecimal` |
| --- | ---: | ---: | ---: | ---: |
| Text, 32 bytes | 17 | 34 | 28 | — |
| Text, 64 bytes | 18 | 47 | 31 | — |
| Text, 128 bytes | 21 | 73 | 39 | — |
| Text, 256 bytes | 27 | 126 | 54 | — |
| Signed i32 | 29 | 35 | 30 | — |
| Unsigned u32 | 30 | 35 | 29 | — |
| Signed i64 | 45 | 50 | 42 | — |
| Unsigned u64 | 46 | 51 | 42 | — |
| Hex u32, padded | 28 | 36 | 30 | — |
| f32, 3 decimals | 38 | 72 | 69 | 38 |
| f64, 7 decimals | 45 | 42 | 36 | 40 |
| IMU, six f32 + time | 126 | 219 | 209 | 111 |
| GNSS, three f64 | 97 | 149 | 139 | 70 |

**Cortex-M33**

| Example | Native | Rust before | Rust optimized | Rust `FixedDecimal` |
| --- | ---: | ---: | ---: | ---: |
| Text, 32 bytes | 17.55 | 26.77 | 23.85 | — |
| Text, 64 bytes | 23.83 | 39.36 | 31.76 | — |
| Text, 128 bytes | 36.39 | 64.52 | 47.58 | — |
| Text, 256 bytes | 61.52 | 114.85 | 79.23 | — |
| Signed i32 | 27.42 | 27.22 | 25.05 | — |
| Unsigned u32 | 28.12 | 27.05 | 24.68 | — |
| Signed i64 | 41.76 | 38.11 | 34.47 | — |
| Unsigned u64 | 42.72 | 38.35 | 34.52 | — |
| Hex u32, padded | 26.44 | 27.66 | 25.48 | — |
| f32, 3 decimals | 34.98 | 52.80 | 51.67 | 29.87 |
| f64, 7 decimals | 40.77 | 30.82 | 28.99 | 31.94 |
| IMU, six f32 + time | 121.71 | 167.46 | 165.10 | 83.08 |
| GNSS, three f64 | 89.70 | 107.04 | 103.96 | 55.04 |

The optimized ESP32-S3 text path cuts the 256-byte record from 126 to 54 µs.
Integer formatting is close to native cost, and the representative six-axis
and GNSS records with `FixedDecimal` are faster than direct native formatting.
The measurements compare complete rendered records. They do not establish
numeric conversion speed for every possible float value or precision.

### Stack and allocation

The colored high-water measurements include the test task and resource probe.
These selected results (bytes) show why the product uses bounded fixed-point
formatting for navigation diagnostics. The pinned Rust exact-precision float
formatter alone reserves a 1,024-byte temporary buffer. Its general conversion
algorithm can require further stack. `FixedDecimal` supports a known scaled
range and zero through seven decimal places.

| Target | Example | Native | Rust optimized | Rust `FixedDecimal` |
| --- | --- | ---: | ---: | ---: |
| ESP32-S3 | Text, 256 bytes | 1,776 | 2,320 | — |
| ESP32-S3 | Signed i64 | 1,792 | 2,288 | — |
| ESP32-S3 | f32, 3 decimals | 1,776 | 4,432 | 2,576 |
| ESP32-S3 | f64, 7 decimals | 1,776 | 3,488 | 2,592 |
| ESP32-S3 | IMU, six f32 + time | 1,936 | 4,608 | 2,784 |
| ESP32-S3 | GNSS, three f64 | 1,824 | 4,544 | 2,656 |
| Cortex-M33 | Text, 256 bytes | 1,248 | 1,712 | — |
| Cortex-M33 | Signed i64 | 1,232 | 1,728 | — |
| Cortex-M33 | f32, 3 decimals | 1,264 | 3,508 | 1,720 |
| Cortex-M33 | f64, 7 decimals | 1,272 | 2,696 | 1,728 |
| Cortex-M33 | IMU, six f32 + time | 1,464 | 3,728 | 1,952 |
| Cortex-M33 | GNSS, three f64 | 1,368 | 3,672 | 1,840 |

The 3,584-byte small-worker stack test (bounded text) used 1,920 of 3,360
available bytes on ESP32-S3 and 1,804 on Cortex-M33. Generic precision float
formatting cannot be assumed to fit a worker that small. Even with
`FixedDecimal`, qualify the complete calling task and leave headroom.
All 30 format windows on each target had zero Rust allocator calls, with
zero retained native heap growth. The pinned native `%f` formatter uses local
conversion storage and the admitted RAMLOG write uses a static ring. The
native heap snapshot does not count transient C allocations. Other logging
backends or custom Rust formatting code have their own allocation behavior.

Both standard and raw runs passed their reader and concurrent integrity tests,
including 160 intact maximum-length messages per run. This checks bounded
bursts. An overloaded native ring still overwrites older bytes.

Before the final test rendezvous was selected, three of 70 ESP32-S3 raw-mode
boots stalled in the reused `std::sync::Barrier`. Guest task inspection showed
both writers blocked on the same native semaphore in `pthread_cond_wait` and
the parent blocked in `pthread_join`. The wait registers a waiter and releases
its mutex before taking the semaphore. A later barrier generation can consume
the earlier notification in that interval. Neither writer was blocked inside
syslog in the captured failure.

The fixture now uses a capacity-one `std::sync::mpsc` channel in each direction.
Each writer sends its readiness and waits for its peer before every record,
preserving the paired-write test without sharing notification tokens across
waiters. After the change, 50 repeated raw runs, five standard runs and four
additional wall-clock raw runs on ESP32-S3 all passed (9,440 intact messages).
The native condition-variable behavior remains a separate kernel issue.

### Comparison with the previous raw write

The original raw callback and initial standard logger used the same original
Rust formatter. Mean microseconds per log record on ESP32-S3:

| Input bytes | Previous raw callback | Initial standard syslog | Optimized raw callback | Optimized standard syslog |
| --- | ---: | ---: | ---: | ---: |
| 32 | 29 | 40 | 18 | 30 |
| 128 | 63 | 79 | 25 | 41 |
| 256 | 105 | 128 | 33 | 56 |

This separate `SYSLOG_BENCH` comparison uses a text payload and includes
the Rust log prefix and native formatter, with truncation at 256 bytes. The
initial Cortex-M33 measurements (22.64/47.43/77.18 µs raw and
32.61/71.01/116.94 µs standard at 32/128/256 input bytes) were recorded before
native floating-point support was enabled in that test profile. The numeric
comparison above uses the same native configuration and format workloads
before and after the byte-copy change. The final measurements were
repeated after updating the test-only write rendezvous.

## CoreS3 product build

The first commonization comparison used `motion_tracker-m5stack_cores3_dual_imu`
at baseline `074c26d1` and initial standard logger `e98bd3ef`, with identical
native sources and toolchain. The effective NuttX configuration differed only
in the 64-to-384-byte native formatter buffer. Flash code and read-only data
fell by 460 bytes, static DRAM increased by 8 bytes and IRAM was unchanged.
The unpadded firmware binary shrank from 1,431,768 to 1,431,720 bytes.

A second matched product comparison used the updated base `6d61ee21`, with
identical effective native configuration before and after the byte-copy
optimization. Both builds passed target build and ABI admission checks.

| Measurement (bytes) | Initial standard logger | Optimized logger | Change |
| --- | ---: | ---: | ---: |
| Flash code and read-only data | 1,313,473 | 1,313,337 | −136 |
| IRAM code and vectors | 83,200 | 83,200 | 0 |
| Static DRAM, including `.noinit` | 97,776 | 97,776 | 0 |
| Unpadded firmware binary | 1,437,016 | 1,437,016 | 0 |

Flash includes `.flash.text` and `.flash.rodata`, IRAM includes
`.iram0.vectors`, `.iram0.text` and `.iram0.text_end`, and static DRAM includes
`.dram0.data`, `.dram0.bss` and `.noinit`. Runtime task stack use is measured
separately above. No additional worker, queue or retained log buffer was added.

## Protobuf log stream

The same measurement images compare legacy hexadecimal JSON and the
bounded Protobuf `LogChunk`, using the existing telemetry publisher and a
counting output. `LOG_WIRE` measures encoding and complete publication of a
known fragment. `LOG_RING` adds a real native RAMLOG write and the production
nonblocking read. Each row covers 10,000 iterations and uses `u64::MAX` for
the sequence, so the envelope size is the worst case. The test checks exact
byte counts, first-use and steady-state allocator calls, stack high-water
marks and the instrumented native heap request controls.

Physical 240 MHz CoreS3, ordinary image, December 28, 2026:

| Native bytes per chunk | JSON frame | Protobuf frame | JSON encode + publish | Protobuf encode + publish |
| ---: | ---: | ---: | ---: | ---: |
| 8 | 88 B | 25 B | 24.77 µs | 6.08 µs |
| 32 | 136 B | 49 B | 42.80 µs | 6.21 µs |
| 64 | 200 B | 81 B | 65.71 µs | 6.63 µs |
| 96 | 264 B | 113 B | 89.43 µs | 6.82 µs |

For the full chunk, RAMLOG write, read, encode and publish averaged 101.92 µs
with JSON and 12.97 µs with Protobuf. At the existing limit of ten full chunks
per second, the worst-case application stream uses 2,640 B/s for JSON and
1,130 B/s for Protobuf, a 57.2% reduction. The maximum measured publisher task
stack high-water mark was 2,624 B for JSON and 2,480 B for Protobuf.
These are device processing measurements and application-framed byte counts;
BLE/TLS record overhead, physical radio latency and concurrent sensor traffic
are outside this isolated timing fixture.

The instrumented image observed zero Rust allocator calls and zero native user
and kernel allocation requests in all eight codec/publication windows (first
use and 10,000 repetitions) and both native-ring windows. The positive control
recorded one user and one kernel heap request. Both images passed the original
formatting parity, reader and concurrent-message checks. Original device flash
sectors were verified after restoration.

The matched `motion_tracker-cores3` image linked 1,334,769 bytes of flash code
and data versus 1,330,697 bytes before the wire change (+4,072 B, 0.31%).
IRAM (83,200 B) and static DRAM (97,768 B) are unchanged. The packaged image
increased from 1,442,452 to 1,442,596 B, with identical effective Kconfig.
The existing Xtensa stack-pointer audit passed. No new worker or reserved log
queue is needed; the full product's runtime radio and sensor workload remains
separate from the isolated stack measurements.

The ESP32-S3 QEMU RAMLOG tracker test passed with the Protobuf collector option,
including native and Rust markers, fresh sensor summaries after PPP loss and
zero application records with the wrong TLS pin. The iOS Swift tests verified
negotiation and split, mixed JSON/Protobuf decoding. These checks exercise
protocol delivery separately from the CoreS3 timing fixture.
