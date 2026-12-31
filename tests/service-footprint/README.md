# Matched C and Rust service-footprint demo

This local fixture demonstrates runtime entry, worker creation, queue ownership
and packet construction in a Rust/NuttX application. The
[footprint analysis](../../docs/rust-std-footprint.md) interprets the costs;
[recorded results](results/esp32s3-2026-10-03.json) are historical because the
cleaned checkout no longer has the measured source hashes.

The packet/reply workload sends 5,760 event/reply pairs through 60 queues and
20 threads. Host tests use Crossbeam; NuttX uses its message queues, common
start/completion gate and finite native pthread adapter. This is a qualification
fixture, separate from the production Rust execution model.

## Workload cases and probes

[`experiment.rs`](src/experiment.rs) defines closed, typed workload cases:
owned or borrowed wire I/O, packet-sized wire controls, packet processing with
copied samples, and packet processing with samples filled in place. The matrix
runner selects one `--case`; the paired runner selects its matching paired case.
[`relink_rust.py`](relink_rust.py) records that choice and tracks it through
Cargo's build script. Unknown cases fail the build. No Cargo features select
queues, worker types, packet layouts or scheduling.

`probe` is the only Cargo feature. It enables phase clocks and counters; disabled
counters and stamps occupy no storage. Primary footprint measurements exclude
probes. The native worker is separately tested by
[`check_native.py`](check_native.py).

Historical BSS padding, flash attribution ladders, legacy payload copying,
checksum substitution and alternate topology toggles have been retired. Their
recorded evidence and original source revisions remain in Git; these new sources
require fresh device measurements before making size or timing claims.

## Host checks

Requires Rust 1.100.0, Python 3.11 or later, and a C compiler:

```sh
NXRS_FOOTPRINT_CASE=rust-packet-inplace-2 cargo +1.100.0 test --locked -p nxrs-footprint-demo --bin cq-scale
python3 -m unittest discover -s tests/service-footprint -p 'test_*.py' -v
python3 tests/service-footprint/check_native.py
```

## Prepare and build for ESP32-S3

Use the pinned ESP Rust/GCC environment in [`NuttX std setup`](../../docs/nuttx-std.md).
Prepare one disposable SDK tree and source its environment once. The installer
is for the reproducible Linux tool setup; native macOS tools require
`NXRS_ESP32S3_NATIVE_TOOLS=1` and an explicit matching `NXRS_QEMU_TOOLS_DIR`.
The application build is local and does not flash:

```sh
bash tools/install-qemu-tools.sh
source target/qemu-tools/environment.sh
NXRS_FOOTPRINT_CASE=rust-borrowed-2 bash tools/build-nuttx-std-app.sh \
  --manifest-path tests/service-footprint/Cargo.toml --app-package nxrs-footprint-demo \
  --bin cq-scale --command cq_scale --priority 100 --stack-size 8192 \
  --target esp32s3_service_footprint --out target/service-footprint/prepared \
  --size-optimized --trace-only-backtrace --panic-immediate-abort \
  --target-c-source tests/service-footprint/esp32s3_cycles.c \
  --target-c-source tests/service-footprint/native_thread.c \
  --target-c-source tests/service-footprint/transport_gate.c
```

Use the named primary and paired experiments with fresh output directories:

```sh
python3 tests/service-footprint/run_transport_matrix.py --build \
  --tree target/service-footprint/prepared \
  --sysroot target/service-footprint/prepared/toolchain \
  --baseline-config target/service-footprint/prepared/resolved.config \
  --out-root target/service-footprint/run1 \
  --case c-packet-wire-2 --case rust-packet-wire-2 \
  --case c-packet-2 --case rust-packet-2
python3 tests/service-footprint/run_transport_paired.py \
  --tree target/service-footprint/prepared \
  --sysroot target/service-footprint/prepared/toolchain \
  --out-root target/service-footprint/paired-run1 \
  --case wire --case packet --case packet-inplace
```

Use fresh, serial output directories and matched C/Rust kernel inputs.
The relinker captures the exact native Make compiler and flags before compiling
Rust, then passes that context to the shared platform-math linker. Each output
keeps `native-context.json` and `rust-link.json`, including the selected `libm`
and floating runtime hashes. Changed native settings or libraries fail the
relink. The application is freshly linked for each output so a Cargo cache hit
cannot reuse a different math provider; standard-library and dependency caches
remain reusable.
The prepared kernel must already select `CONFIG_LIBM_TOOLCHAIN=y`. Older trees
with NuttX software math are rejected, so a paired C/Rust comparison cannot
silently use different libraries. Rebuild those kernels before starting a run.
The historical GCC/compiler identity is in the result record, and a different
compiler needs new evidence. The explicit panic flags document the experiment's
panic policy. The PSRAM-enabled board configuration does
not stand in for a 250 kB product. Before explicitly adding `--measure`, make a
private full-device backup, verify its hash and arrange to restore it; pass the
backup credentials only through local arguments. Never publish the backup or
raw transcripts. See each script's `--help` for case options and measurement
controls. Nominal allocation ledgers are not measured peaks or fragmentation
guarantees.

## Blinky size comparison

The recorded revisions below use `website/examples/blinky/`. For new measurements from the current checkout, use `examples/blinky/` and record the new source revision.

The published Blinky footprint uses `blinky.c` as the native NuttX control. To reproduce the counts, use the [recorded source revision](../../docs/assets/std-overhead/wroom.json) in a disposable checkout with the recorded size-optimized settings. From the repository root with the documented ESP32-S3 tools active, build the Rust example into a disposable tree. Save its unpadded image and ELF size, then build the C control using the verified same configuration:

```sh
CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  cargo nxrs build --manifest-path website/examples/blinky/Cargo.toml \
  --target wroom_blinky --size-optimized --out target/blinky-size
xtensa-esp32s3-elf-size target/blinky-size/nuttx/nuttx
wc -c target/blinky-size/nuttx/nuttx.bin
python3 tests/service-footprint/build_c.py \
  --nuttx target/blinky-size/nuttx --apps target/blinky-size/apps \
  --baseline-config target/blinky-size/resolved.config \
  --source tests/service-footprint/blinky.c --platform wroom-blinky \
  --command blinky --stack-size 32768 --out target/blinky-size-c --reuse-kernel
```

For the preformatted-output control, use a disposable checkout of the same Rust example. Remove the logger installation, replace fixed log messages with `io::stdout().lock().write_all(...)`, and use `writeln!` for the two formatted error messages. Preserve the `[INFO blinky]` and `[ERROR blinky]` prefixes and newlines. Build with the same size-optimized settings. Confirm the six ordered transitions, at least two timer events and successful exit on QEMU for each image.


### WROOM linked-size scaling

The [WROOM results](../../docs/assets/std-overhead/wroom.json) retain the raw section sizes, effective configuration hashes, QEMU invocation counts and source revisions for the Blinky and scaling experiments. The scaling experiment ran at NXRS revision `d3dd6428`. Each Rust variant used the Blinky manifest and native profile, command `scale_probe`, 32 KiB entry stack and a 4 KiB worker stack. The C builder verified the same native configuration apart from the application registration. The two equal-layout Rust variants use the same C control. See [the analysis](../../docs/rust-std-overhead.md#wroom-blinky-footprint).

In a disposable checkout of the recorded revision, copy `scaling_sources.py` and `scaling.c` from the current checkout’s `tests/service-footprint/` directory into the corresponding directory. With the WROOM tools active, generate one of the original Rust fixtures (`empty`, `log`, `one`, `same8`, `distinct-tags8`, `distinct-layouts8`) and build it:

```sh
python3 tests/service-footprint/scaling_sources.py one > website/examples/blinky/src/main.rs
cargo nxrs build --manifest-path website/examples/blinky/Cargo.toml \
  --target wroom_blinky --command scale_probe --out target/scaling-rust
```

For a new comparison on the current checkout, generate the fixture in `examples/blinky/src/main.rs` and add `use logging::log;` to the nonempty variants.

Save the effective config and size results. Build the native control with `CASE=0` for empty, `1` for logging, `2` for one worker, `3` for eight equal layouts and `4` for eight different layouts:

```sh
python3 tests/service-footprint/build_c.py \
  --nuttx target/scaling-rust/nuttx --apps target/scaling-rust/apps \
  --baseline-config target/scaling-rust/resolved.config \
  --source tests/service-footprint/scaling.c --platform wroom-blinky \
  --command scale_probe --stack-size 32768 --c-define CASE=2 \
  --out target/scaling-c --reuse-kernel
```

Measure ELF text plus initialized data with the target size tool. Boot each merged image in QEMU and invoke `scale_probe` twice, checking status zero and the `[INFO blinky] PASS` line for each nonempty case. Each worker checks its sequence and payload before joining. The empty case emits no application line. Keep the same build settings for each pair; the eight instances run sequentially to isolate linked code growth.
