# ESP32-S3 periodic clock qualification

NuttX patch 0153 supplies scheduler ticks from the existing 16 MHz SYSTIMER.
The isolated profile uses a 1 ms scheduler tick and enables software
timekeeping and adjustment through the `slew.overlay.toml` overlay. The Rust witness
uses the public `shared/time` controls, ordinary `SystemTime` and `Instant`, and
an independent TIMG1 timer as the reference. It checks signed adjustment,
readback, cancellation, monotonic continuity, and waits across wall-clock
changes. The new hooks cover one continuous pre-wrap SYSTIMER lifetime.

## Reproduce

From the repository root with the pinned NuttX submodules and the prerequisites
from the existing ESP32-S3 QEMU workflow:

```sh
source target/qemu-tools/environment.sh
tools/build-tracker-qemu.sh target/tracker-qemu
python3 -m unittest discover -s tests/host -p test_qemu_systimer.py -v
python3 -m unittest discover -s tests/host -p test_esp32s3_timekeeping.py -v
fixture=tests/nuttx-std/esp32s3-time
python3 "$fixture/run.py" --self-test
out="$PWD/target/esp32s3-time-contract"
sdk="$out/nuttx/arch/xtensa/src/chip/esp-hal-3rdparty/components"
NXRS_TARGET_C_FLAGS="-I$sdk/esp_hw_support/include -I$sdk/esp_common/include -I$sdk/soc/esp32s3/include -I$sdk/soc/esp32s3/register" \
  cargo nxrs build --manifest-path "$fixture/Cargo.toml" --target esp32s3_time_sync \
    --overlay "$fixture/slew.overlay.toml" --target-c-source "$fixture/reference.c" \
    --size-optimized --out "$out"
python3 "$fixture/run.py" --image "$out/nuttx/nuttx" --qemu-dir target/tracker-qemu \
  --output "$out/captures"
```

The tracker emulator includes QEMU patch 0003. Its original SYSTIMER model
discarded fractional ticks at every read, so polling the counter distorted
elapsed time. The host test uses the source archive already downloaded by
the emulator builder and demonstrates that failure before applying the patch.
The firmware runner checks effective configuration, ABI and image digests,
then verifies each boot's transcript. CI runs one boot in the existing ESP32-S3
workflow. The command above runs three.

## Original measurements

Three controlled boots at the [original tested revision](https://github.com/yongkyuns/nxrs/tree/b21a66b46141068b08423ef80d1b1fd08429f431/tests/nuttx-std/esp32s3-time)
checked 4,055,141 paired reads and 12 concurrent waits. In its matched
minimal-consumer build, enabling software adjustment added 1,176 B of linked
flash and 32 B of static RAM. The original revision contains the firmware,
footprint reproduction and raw replay bundle. One transcript is included here
as input to the verifier's regression test.

The emulator checks virtual timing. Product load, physical oscillator
behavior, RTC retention and sleep restoration require physical qualification.
