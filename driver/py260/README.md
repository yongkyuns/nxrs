# PY260 camera sensor

The M5Stack Unit CamS3-5MP uses the PY260 (MEGA CCM) module. This driver
implements the I²C register protocol and the shared synchronous camera-sensor
contract. Both documented module revisions support the qualified 320 × 240
JPEG mode and JPEG quality control.

The CamS3's reference XCLK is 20 MHz. The mode's declared 15 FPS is nominal.
Capture-only qualification measured 12.5 falling VSYNC edges/s at 20 MHz
and 6.25 at 10 MHz. In both cases every second edge missed DMA rearming.
The instrumented Home Cam product measured about 25 edges/s, with
120 valid JPEGs and 120 late rearms for every 240 edges, giving 12.52 FPS.
JPEG marker parsing took up to 0.59 ms at 240 MHz in the interrupt path;
frame completion and rearming took up to 1.20 ms. The next driver
improvement is continuous capture with task-context JPEG validation.
The source edge cadence also varied between configurations, so the
reference clock alone does not establish a fixed physical frame rate.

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
