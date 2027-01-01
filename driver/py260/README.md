# PY260 camera sensor

The M5Stack Unit CamS3-5MP uses the PY260 (MEGA CCM) module. This driver
owns the I²C register protocol using an `embedded-hal` bus and supports both
documented module revisions. It currently exposes 320 × 240 JPEG capture and
JPEG quality control.

The NuttX adapter registers the sensor with the native video subsystem. NuttX
owns the ESP32-S3 parallel capture engine, DMA, interrupts and frame buffers.
The portable camera HAL consumes the resulting video endpoint. No camera
sensor selection is needed in the Home Cam application.

Run `cargo test -p py260` to test the protocol and session admission. On a
physical CamS3, use the existing camera fixture with the
`cams3-5mp-capture` profile to test JPEG capture and repeated start/stop.

Register protocol sources:
[Espressif esp32-camera](https://github.com/espressif/esp32-camera/blob/f5257073e2a41c945eb618570a76063b8e4eed18/sensors/mega_ccm.c)
and [M5Stack UnitCamS3-UserDemo](https://github.com/m5stack/UnitCamS3-UserDemo).
