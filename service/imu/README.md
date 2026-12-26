# IMU service

Use `imu_service::ImuService` for an independent IMU stream. Pass a selected
`imu::Device` and a bounded typed event sink to `start_on`. Raw HAL values and
metadata are preserved by default; explicit `with_processor` enables bias
correction. For latest measurements, construct `publication::<READERS>` with
an expiry duration and pass its publisher to `start_published_on`. The readers
may skip intermediate samples, while the supplied sink receives ordered events.
Use `with_config` to supply explicit sampling and delivery requirements when
the application needs different rates from the selected device's defaults.

All forms open one HAL session and use its acquisition task. No forwarding
worker is created. Optional stream control uses `start_controlled_on` and one
setup-allocated gate. The owning handle requests cancellation and joins the HAL
session. Failed opens and terminal faults remain visible to publication readers;
capability errors return as `imu::DeviceError`. A new session needs new readers.
The package can be used without GNSS, navigation or telemetry.

The [headless NuttX/QEMU fixture](../../tests/nuttx-std/tracker-sim/README.md#headless-one-imu-tracker)
qualifies one IMU with two consecutive joined acquisition sessions, no GNSS or
display, and rotating native system logs.
