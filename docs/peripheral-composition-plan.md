# Peripheral composition qualification

The composition migrations are recorded in the [original implementation plan](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/peripheral-composition-plan.md). For current mechanisms, read [peripheral composition](peripheral-composition.md) and [static-device composition](static-device-composition.md). Use the gates below when changing device construction or claiming physical support.

## S8 — Qualify protected execution and physical deadlines

Qualify each supported sensor and wake mode on a spare or explicitly authorized board. CoreS3 M135's unwired interrupt only qualifies the
periodic/FIFO path. Select an IRQ-wired fixture for interrupt evidence.

1. Inspect the pinned target's protected-build support and raw bus/GPIO interfaces.
   Build ABI witnesses for syscall pointers, ioctl layouts, buffer lifetime,
   interruption, cancellation and shutdown. Unsupported target mechanisms are
   blocking findings for the protected-mode claim.
   Run the [ESP32-S3 protected ABI test](../tests/nuttx-std/imu-protected/README.md)
   first. Collect its separate kernel and userspace link evidence, then boot it
   on an authorized DevKit and require the serial pass marker within the declared
   deadline. This test uses deterministic kernel test devices. Cross-build
   and boot the [Rust runtime test](../tests/nuttx-std/imu-protected/README.md#rust-runtime-witness)
   in both modes to check group-local TLS, cancellation and joined cleanup.
   The matrix below requires the Rust acquisition path and physical sensors.
2. Prepare bounded recovery and an independently verified baseline before changing
   firmware. Keep signing/enrollment/runtime secrets outside tracked artifacts.
3. Define workload, ODR, watermark, FIFO headroom and latency/loss budgets before
   measurement. Measure IRQ-to-worker and IRQ-to-transfer, bus wait, drain time,
   sample age, loss, CPU and memory in equivalent flat and protected images.
   Start with the [physical acquisition test](../tests/nuttx-std/imu-qualification/README.md)
   and enable its timing probe for the userspace stages. Keep the same firmware
   configuration across each flat/protected pair and retain a baseline without
   instrumentation to quantify the probe's overhead.
4. Repeat under declared camera/network load where authorized. Separate measured
   distributions/maxima from a proven worst-case bound. Report corrected device-clock sample acquisition timestamps separately from reception timing.
5. Restore the original firmware/session and verify recovery. Record exact heads,
   toolchain, NuttX revision, build mode, wiring and sanitized result artifacts.

Run the hardware matrix on the same declared wiring in both NuttX build modes.
Use the [physical acquisition fixture](../tests/nuttx-std/imu-qualification/README.md)
to prove sample flow and joined shutdown before collecting timing measurements.

| Sensor and wake | Physical setup | Required builds |
| --- | --- | --- |
| BMI270 periodic | CoreS3 and stock M135, or equivalent declared raw I²C bus | Flat and protected |
| BMI270 interrupt | BMI270 with INT1 connected to a registered rising-edge GPIO | Flat and protected |
| LSM6DSO periodic | LSM6DSO at the address declared in the replacement profile | Flat and protected |

For the protected test, verify `CONFIG_BUILD_PROTECTED=y` in the effective
configuration and record where the app runs. The pinned NuttX tree provides an
ESP32-S3 DevKit protected NSH configuration as a starting reference. Prepare
the equivalent raw resources for the selected fixture and prove the I²C/GPIO
path from the userspace app. [Pinned DevKit protected configuration](https://github.com/apache/nuttx/blob/2b5c0de5e933281c209f954a63b99cf10c132346/boards/xtensa/esp32s3/esp32s3-devkit/configs/knsh/defconfig)

Before each run, declare the exact bus speed, ODR, FIFO headroom, test duration,
load, and pass/fail bounds. Run at idle first, then apply the declared load.
Keep target cross-builds, QEMU mock execution and physical results separate.
A result counts toward this matrix only after the post-restore baseline passes.

Exit only for the combinations actually measured. If deadlines fail, locate the
delay before changing acquisition placement. A required kernel-side operation
must be reviewed as a specific resource mechanism with lifecycle evidence.

## Static-device follow-up

Preserve these acceptance requirements from the original D0–D5 sequence:

- Shared preparation generates typed bindings from driver declarations and the resolved profile. Track all inputs and reject stale, incompatible or cross-build results.
- The normal build activates only the driver and native helper dependencies used by the selected product. Additive optional driver features, external Cargo workspaces and detached consumers must continue to work.
- One canonical physical object per configured endpoint owns instance state. Aliases borrow the same object. Acquisition is exclusive until joined teardown; separate devices can progress independently through shared resources.
- Exercise real construction for more than one driver/bus configuration and more than one instance. Check unbound and mock contracts, failed startup, overload, teardown and re-opening.
- Verify concurrent builds, native ABI, actual linked driver closure, stack and heap cost. Preserve the physical qualification gate above. Host execution and target builds establish different evidence.

[Original static-device sequence and test commands](https://github.com/yongkyuns/nxrs/blob/27043c54e2ef9cc38ffc76109df01768967257d8/docs/peripheral-composition-plan.md#static-device-follow-up).
