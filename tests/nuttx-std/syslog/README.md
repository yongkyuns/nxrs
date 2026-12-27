# Native syslog qualification

Does standard `syslog()` preserve the bounded tracker log path at a reasonable
cost? This test runs the production Rust publisher, logger and reader through
the real NuttX formatter and RAMLOG. The raw native write is used only as a
comparison. No physical sensors, network, or log daemon are emulated.

## Run

Use the normal NXRS cross-toolchain setup and pinned submodules. Build the
fixture for Cortex-M33 or dual-core ESP32-S3. Both test profiles share the same
RAMLOG settings as the product.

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
ROM directory. Each run starts a fresh guest so the raw and standard loggers
can each install their own global backend. Results include the total guest
elapsed time for 10,000 calls, the calling task's coloured stack high-water
mark, and the native heap used. Heap use must be identical before and after
warm steady-state measurement. The test checks reader exclusivity and reopen,
startup and literal percent/UTF-8 text, then verifies 160 distinct maximum-size
messages from two concurrent tasks with no missing or interleaved messages.
The sequence intentionally overfills the ring during timing; the integrity
check drains between bounded bursts so it measures message framing separately
from expected overwrite.

## Results

December 27, 2026, pinned NuttX and Rust SDK, QEMU 11.1.2 (Cortex-M33) and
Espressif QEMU 9.2.2 (two logical Xtensa cores). Both use instruction-counted
guest time with shift 3. These are emulated timing comparisons and not physical
MCU latency or CPU occupancy measurements. The input size includes a newline;
the facade also adds its normal prefix and truncates at the 256-byte line bound.

Mean guest microseconds per full Rust log record:

| Target | Input bytes | Previous raw callback | Standard syslog | Extra |
| --- | ---: | ---: | ---: | ---: |
| Cortex-M33 | 32 | 22.64 | 32.61 | 9.97 |
| Cortex-M33 | 128 | 47.43 | 71.01 | 23.58 |
| Cortex-M33 | 256 | 77.18 | 116.94 | 39.76 |
| ESP32-S3 SMP | 32 | 29 | 40 | 11 |
| ESP32-S3 SMP | 128 | 63 | 79 | 16 |
| ESP32-S3 SMP | 256 | 105 | 128 | 23 |

Maximum measured virtual-task stack usage for the full logger was 1,872 bytes
on Cortex-M33 (previous 1,448) and 2,496 bytes on ESP32-S3 (previous 2,320), out
of 16,160 available in each fixture. A separate task with a 3,584-byte stack
reservation, matching the small IMU playback acquisition worker, used 1,748
of 3,360 available bytes on Cortex-M33 and 1,920 on ESP32-S3 while logging a
maximum-length record. Both retained more than the required 15% headroom.
The warmed native heap had zero retained-byte growth in all measurement
windows. Host allocation controls also found zero Rust allocator calls in
logger setup, repeated installation and publication. A heap snapshot does not
count transient native allocations. These tests passed both raw and standard
runs, including the concurrent integrity check, on both targets. Physical
product stack headroom and latency under radio/sensor load remain to be measured.

## CoreS3 product build

The same `motion_tracker-m5stack_cores3_dual_imu` configuration was built at
baseline `074c26d1` and with the standard logger, using the same toolchain and
pinned native sources. Both passed the target build and ABI admission checks.
The effective NuttX configuration differed only in the 64-to-384-byte syslog
formatter buffer change. Linked sections (bytes) from the product ELF show
that the buffer costs calling-task stack rather than another retained buffer.

| Measurement | Baseline | Standard syslog | Change |
| --- | ---: | ---: | ---: |
| Flash code and read-only data | 1,308,729 | 1,308,269 | −460 |
| IRAM code and vectors | 83,200 | 83,200 | 0 |
| Static DRAM, including `.noinit` | 97,768 | 97,776 | +8 |
| Unpadded firmware binary | 1,431,768 | 1,431,720 | −48 |

The comparison uses `.flash.text` and `.flash.rodata` for flash code/data,
`.iram0.vectors`, `.iram0.text` and `.iram0.text_end` for IRAM, and
`.dram0.data`, `.dram0.bss` and `.noinit` for static DRAM. Runtime task stack
use is reported separately above.
