# IMU

This HAL manages acquisition over `peripheral::imu::Imu`. It has no production
sensor-driver or I²C/SPI adapter dependency. Concrete selection and resource
construction live in the [device catalogue](../../platform/device/README.md).

Applications select a named device and open it through the HAL API:

```rust,ignore
use imu::{Device, Session};
let device = device::imu();
let mut session = device.open_default(sink)?;
session.request_stop()?;
session.join()?;
```

`Device` describes permanent identity; `Session` describes exclusive active use.
For ordered events with their callback receipt time, use `imu::stream::start`
or `start_with_config` for explicit sampling and delivery requirements.
For independent latest-value readers, create `imu::stream::publication::<READERS>(fresh_for)`
and call `imu::stream::start_published(device, publisher, sink)`. Latest readers
coalesce samples, expire stale values and retain terminal faults. The ordered
sink still receives every admitted event. Optional `start_controlled` pauses
delivery through a bounded gate. Both use the acquisition task; the returned
handle retains one session, with one existing setup allocation for type erasure.
Services receive selected device references from callers. Unbound acquisition returns
`Unsupported`; mocks and coordinated simulation require explicit profiles.

Drivers resolve `Config` into supported settings and SI measurements. The HAL
supplies a shared monotonic clock and adds sequence numbers and nominal intervals.
`device.resolve(config)` previews accepted settings without I/O or reservation.
`open(config, sink)` resolves before opening resources and returns the session
with `AppliedConfig`. Invalid requirements fail before I/O; unsupported settings
return `Unsupported`. The current acquisition loop admits FIFO devices only.

Hardware initializes on acquisition. A canonical static `construction::Instance`
contains the device state and a mutex-protected acquisition slot, including the
concrete driver while active. Platform wiring supplies resource-opening and
sensor-initialization functions; the HAL controls their order. A missing bus can
release the device normally, while uncertain sensor initialization leaves it
faulted. One private `Device::open` operation validates, reserves and initializes
the acquisition owner before worker startup, without a separate factory module.
The construction API is reserved for device catalogues and qualification;
architecture checks reject its use in apps and services.

A device stays Busy through final delivery, sink destruction and resource cleanup.
Failed cleanup leaves that device faulted until restart, without affecting other
devices. Drop requests cancellation; explicit `join()` establishes retirement.
The shared acquisition worker implements `Session` directly. Static device storage
is separate from thread stacks, cancellation state and OS allocations. The HAL
reserves 3,584 bytes for each 32-bit native or recorded acquisition worker,
including its delivery callback. Opening
uses typed function pointers; sample processing and ordinary sinks remain
statically dispatched, without boxing or a runtime device registry.

The HAL owns readiness and cancellation through NuttX GPIO and shared acquisition
helpers. A configured IRQ failure never falls back to a timer. An explicitly
unwired device uses a sampling-rate-derived periodic wake, which is only a hint:
the driver still checks its FIFO. Late wakes coalesce and empty FIFOs emit nothing.
The native worker allows four applied delivery intervals with a minimum window
of 250 ms for forward progress after acquisition begins delivering samples. The
first-use window is at least two seconds to accommodate device and shared-bus
startup while other capabilities are being configured. A missing IRQ at the deadline produces
`InterruptTimeout`. An asserted IRQ with an empty FIFO can be transient, so the
worker retries at the delivery cadence up to the existing progress deadline.
An interrupt or periodic FIFO that remains empty produces `SampleTimeout`.
Before declaring a timeout, the IRQ path checks pending readiness and the
periodic path may perform a final drain. Only actual samples refresh the
deadline, independently of sink admission and snapshot retries. The wait
remains cancellable. The HAL terminates and cleans up the failed
session. The caller can reopen after successful cleanup. Failed cleanup
quarantines the device. The original acquisition fault remains in `join()`.
This adds one deadline to the existing worker and requires no new allocation,
worker or queue. Host register-model tests cover both kinds of silence and reopen.
The QEMU IMU fixture checks the real native poll path for each sensor/bus variant.
Both I²C wake modes passed first-use and steady-state timeout, transient
empty FIFO, delayed bursts, persistent empty FIFO and reopen tests. The
jitter case delivered 24 samples including the recovery burst. Matched
product size measurements are in the [GNSS HAL guide](../gnss/README.md).
Physical timeout margins and peak stack usage require target qualification.
NuttX handles interrupt entry; Rust message delivery runs in task context.
Resource packages own native ABI glue; this HAL contains no C/FFI implementation.

`probe` enables optional tracing. Ordinary builds use zero-sized tracing and
unwrapped resources, with no observer checks or diagnostic timing reads. The catalogue's
`device::probe::open_configured` selects a physical device and activates an
observer. Shared timing events and bus wrappers live in `acquisition::probe`;
the catalogue reexports `Timing` for diagnostic callers. Sensor-reference setup remains
in catalogue diagnostics, with HAL cleanup retained on setup failure. Mock,
simulation, unbound and non-probe acquisition reject physical diagnostics.

Call `device.open_with_temperature(config, sink)` to request optional die temperature
at approximately 1 Hz alongside unchanged motion events. Supporting sensors enable
temperature during normal setup and read it after a successful FIFO drain on the
same acquisition worker. The `Event::Temperature` observation has its own sequence,
the register read's midpoint on the shared monotonic clock, and a typed result.
Sensors without temperature support continue delivering motion. Ordinary
`open` does not read temperature. There is no additional worker or queue.
On a 400 kHz I²C bus, the two-byte register read needs about 113 µs of wire time
per second per sensor before adapter and scheduling costs. The Allan fixture
qualifies this path with actual dual-IMU measurements.

Samples use SI units and one `timestamp_us` on the device's monotonic clock.
BMI270 uses its internal counter to estimate each sample's capture time.
Accuracy depends on host clock resolution, bus timing, sensor clock error and
in-sensor filtering delay. Other providers can
report reception time by leaving `is_capture_time` false. The navigation estimator
requires captured timestamps and every physical IMU interval; reception-timed
data remains available for raw display and recording but cannot initialize fusion.
Each estimator keeps its sensor's actual independent capture epochs.
Queue-full losses accumulate in `dropped()`; terminal errors remain observable
through `join()`, independently of delivery. Bus wait, scheduling and sink
backpressure affect observed latency separately from requested sampling rate.

Validation includes normalized-provider lifetime tests, actual driver/resource
witnesses and catalogue profile-switch tests. Host tests and target compilation
do not establish physical bus or interrupt timing. See the
[composition design](../../docs/peripheral-composition.md) and
[static-device contract](../../docs/peripheral-composition.md#static-device-composition).
