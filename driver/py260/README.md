# PY260 camera sensor

The M5Stack Unit CamS3-5MP uses the PY260 (MEGA CCM) module. This driver
implements the I²C register protocol and the shared synchronous camera-sensor
contract. Both documented module revisions support the qualified 320 × 240
JPEG mode and JPEG quality control.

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
