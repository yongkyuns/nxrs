# Matched wearable codec build

How much does one second of the same audio encoding work cost on the nRF5340
with ordinary NuttX Rust `std` and a minimal Zephyr runtime? Both images run the
same [IMA ADPCM encoder](../../../hal/audio/src/codec/ima_adpcm.rs), on the same
320-sample input repeated for 50 blocks. Both check the same independent FNV-1a
output (`c5523ff48f73901d` over 8,200 encoded bytes). This isolates codec and
runtime footprint. The physical microphone, flash, BLE, TLS and their stacks
are qualified separately in the owning fixtures.

The host release fixture and the three existing codec tests pass. The expected
digest was derived from Python 3.9 `audioop.lin2adpcm` using the existing test
vector's initial predictor and step index, converting nibble order and padding.
Both nRF5340 DK artifacts link with GCC 14.3.Rel1 and the same prepared NXRS
Rust 1.102.0-nightly compiler (6c709eb42), size optimization and fat LTO. Both
use the application core only, 1 MiB flash, 512 KiB SRAM, a 4 KiB main stack,
assertions, stack coloring, and UART output. Neither includes a shell, radio,
or secure boot. Zephyr uses its normal RTC timer and minimal libc, while NuttX
uses its selected SysTick and Rust `std`.

| Link result | NuttX + Rust std | Zephyr + bare Rust |
| --- | ---: | ---: |
| Flash payload | 74,324 B | 28,124 B |
| Link-time SRAM, including any static stacks | 6,980 B | 7,592 B |
| Main stack reservation | 4,096 B (heap) | 4,096 B (static) |
| Idle stack reservation | 1,024 B (after BSS) | 320 B (static) |
| Separate interrupt stack | 0 B | 2,048 B (static) |
| Known SRAM with the above reservations included | ≥12,100 B | 7,592 B |

The NuttX number excludes additional dynamic kernel and `std` startup
allocations. Zephyr has no general heap pool in this configuration. The target
images are compiled artifacts, not measured peak usage or elapsed execution.
The NuttX artifact passes all 134 native ABI witnesses and explicit math checks.

The linked encoder quantizer has 55 and 58 instruction slots respectively on
its normal return path (including conditional instructions). At 15,950 codes
per second of input, the quantizer alone accounts for about 0.88 and 0.93 million
instruction slots per second, before the per-block initialization, FIFO,
packing, flash, transmission and test digest costs. These counts describe
compiled instructions, not measured cycles. Both `digest` implementations
reserve a 1,300-byte local frame plus saved registers; nested quantizer saves
add 16/24 bytes. This bounds the known synchronous fixture scratch separately
from caller/interrupt/RTOS stack use.

## Run again

From NXRS, run the host test and use the ordinary frontend for NuttX.

```sh
cargo test --release --manifest-path tests/rtos-characterization/wearable-codec/Cargo.toml
cargo nxrs build --manifest-path tests/rtos-characterization/wearable-codec/Cargo.toml \
  --profile nrf5340-codec-comparison --out target/wearable-codec/nuttx
```

For Zephyr, use the pinned checkout `41d10b59730406bbab4ca9f1fbbe9e96aafb4966`
(4.5.0) and its manifest revisions for `hal_nordic`, `cmsis` and `cmsis_6`.
Set `ZEPHYR_BASE`, `ZEPHYR_TOOLCHAIN_VARIANT=cross-compile` and `CROSS_COMPILE`
to the existing Zephyr checkout and Arm GNU compiler prefix. Use the `cargo`
and `rustc` from the same prepared NXRS SDK as the NuttX build. Inside the
fixture directory, set `ZEPHYR_MODULES` to the three module paths separated by
semicolons, and `SDK` to the prepared SDK's toolchain directory.

```sh
RUSTC="$SDK/bin/rustc" CARGO_TARGET_DIR="$PWD/target/rust" \
  "$SDK/bin/cargo" build --locked --release --target thumbv8m.main-none-eabihf \
  -Zbuild-std=core --manifest-path zephyr/rust/Cargo.toml
cmake -GNinja -S zephyr -B target/zephyr -DBOARD=nrf5340dk/nrf5340/cpuapp \
  -DDTC_OVERLAY_FILE="$PWD/zephyr/app.overlay" \
  -DZEPHYR_MODULES="$ZEPHYR_MODULES" \
  -DWEARABLE_CODEC_ARCHIVE="$PWD/target/rust/thumbv8m.main-none-eabihf/release/libwearable_codec_zephyr.a"
cmake --build target/zephyr
```

Keep the ELF, map, resolved configuration and binary sizes for both images.
The `wearable_codec_main` and `wearable_codec_check` symbols establish linkage
of the shared checked workload; the host digest test checks its exact output.
A physical run is required for CPU load, elapsed time and peak-stack comparison.
