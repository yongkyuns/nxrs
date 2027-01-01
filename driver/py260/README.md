# PY260 camera sensor

The M5Stack Unit CamS3-5MP uses the PY260 (MEGA CCM) module. This driver
implements the I²C register protocol and the shared synchronous camera-sensor
contract. Both documented module revisions support the qualified 320 × 240
JPEG mode and JPEG quality control.

The CamS3's reference XCLK is 20 MHz. The native capture driver applies the
clock configuration before releasing sensor reset. The mode's declared 15 FPS
is nominal. With the qualified 20 MHz QVGA configuration, the current
PY260 revision can latch half-rate pixel timing even when the clock registers
read back correctly. It requests a 20 FPS minimum startup cadence. The camera
HAL checks native capture timestamps during start. It allows up to two
seconds of frame readiness per attempt and up to three complete sensor
initializations. Legacy modules retain their original startup behavior.

For active-high VSYNC JPEG, NuttX keeps GDMA running across frame boundaries.
DMA owns a bounded ring of aligned chunks in PSRAM. The EOF interrupt records
the completed descriptor and device timestamp, and the existing low-priority
work queue copies and validates JPEG data before publishing a V4L2 buffer.
At QVGA the ring holds two maximum-sized frames (300 KiB of PSRAM); it reuses
the native descriptor allocation when it fits. A DMA ownership violation
halts capture before storage can be reused. The worker attempts recovery
after the DMA abort acknowledges idle. Persistent abort failure requires
explicit stop/reopen; Home Cam already retries after five seconds without a
new frame.

With the previous driver, the capture-only fixture delivered 6.26 FPS at
12.5 sensor edges/s. Continuous capture delivered 12.53 FPS with no
superseded frames in the same fixture. The signed Home Cam product with the
PICO detector enabled reached 25.04 captured FPS in a 60-second run; the Mac
decoded 12.98 FPS. An instrumented product counted 961 physical VSYNC edges
and 961 DMA EOFs, with 960 valid JPEGs after discarding the initial fragment,
zero invalid frames and zero DMA faults. The measured worst EOF interrupt
work was 114,661 cycles (0.48 ms at 240 MHz), and no per-frame rearm is needed.
Capture cadence and client delivery cadence are distinct.

In a matched 25 FPS scene, a later TLS probe traced skipped sequences to
the device writer. Capture generated frames faster than the occupied handoff
could accept them; the gateway reader, publisher and encoder kept pace.
CamS3 now selects 8 KiB TLS records and the larger GCM table. On the same
scene, the clean signed firmware with PICO enabled sustained 24.95 decoded
FPS from 25.04 captured FPS over 60 seconds (seven missing sequences, all
1,493 rendered frames annotated, 55 fresh detection observations). The
instrumented build measured 26,032 of 32,544 bytes used in the TLS worker
stack and about 28 KiB more allocated heap than the compact settings.
See [TLS resource sizing](../../shared/tls/README.md) for the allocation
trade-offs. Earlier startup sequences occasionally produced 12.5 Hz physical
VSYNC despite matching clock-divider readback.

The common NuttX sensor adapter in the camera HAL registers the selected
driver with the native video subsystem. The BSP selects and initializes the
capture controller independently. NuttX owns DMA and interrupts, and the
portable camera HAL consumes the resulting video endpoint.

Run `cargo test -p py260` for register protocol tests and
`cargo test -p camera --test native_sensor_admission` for adapter admission.
On a physical CamS3, use the camera fixture with `cams3-5mp-capture` to
check JPEG capture and repeated start/stop.

Register protocol sources:
[Espressif esp32-camera](https://github.com/espressif/esp32-camera/blob/f5257073e2a41c945eb618570a76063b8e4eed18/sensors/mega_ccm.c)
and [M5Stack UnitCamS3-UserDemo](https://github.com/m5stack/UnitCamS3-UserDemo).
