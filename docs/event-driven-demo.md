# Event-driven navigation demonstration

Navigation software must accept new observations even when sensors report at different rates. This example follows how IMU, GNSS, fusion, and health processing pass those observations through portable service APIs. Product profiles select the HAL implementations.

The application and services use those interfaces without needing board names,
device paths, or native driver calls.

```sh
NXRS_PLATFORM=mock cargo run --locked -p nxrs-event-demo
NXRS_PLATFORM=host-imu cargo run --locked -p nxrs-dual-imu-demo
```

## Ownership and delivery

<figure class="architecture-art">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/nxrs-navigation-dataflow-dark.svg">
    <img src="assets/nxrs-navigation-dataflow.svg" alt="Separate IMU and GNSS acquisition tasks deliver typed events through independent sensor services to one fusion inbox. Optional control adjusts the sensor stream gates." loading="lazy">
  </picture>
  <figcaption>Each sensor service uses its HAL acquisition task. Fusion has an independent worker for ordered estimation. Interrupts only notify acquisition. <a href="assets/nxrs-navigation-dataflow.svg">Open SVG</a>.</figcaption>
</figure>

The [IMU service](../service/imu/README.md) and [GNSS service](../service/gnss/README.md)
can be used separately. They own bounded local processing and acquisition
sessions. The HAL owns readiness, normalization, cancellation and device cleanup.
Sensor callbacks submit directly to a consumer's typed input. The full demo has
two acquisition workers and one fusion worker, excluding OS tasks. The dual-IMU
app opens independent devices bound to the primary and secondary aliases.

## Control without suspending observation

The demo uses `start_controlled_on` to request an optional pause/status gate.
Pause suppresses processing while acquisition continues; suppressed samples
count as drops. The app uses one `park_timeout` wait for fusion output, retained
control completions and deadlines. `try_request` uses a nonblocking lock attempt
and retains one completion for `try_completion`. Busy, full, closed and exhausted
request states are explicit. Completion is stored before waking the caller.
The gate has fixed startup storage and creates no thread or per-command channel.
A sample contending with control is rejected and counted. Uncontrolled streams
use `start_on` or `start_published_on` without a gate.

## Lifetime and overload

Create typed inputs and sinks before opening devices. Queue-full rejection is
counted; sequence gaps invalidate fusion continuity. Terminal errors are retained
by the HAL session and returned as the capability's typed `DeviceError`. Explicit
shutdown requests cancellation, joins acquisition and only then joins fusion.
For latest readings, allocate a publication and its fixed readers before opening
the device; readers retain faults and may skip intermediate values. Ordered
fusion and capture inputs have separate bounded admission policies.

## Qualification

`service/navigation/tests/active.rs` exercises independent acquisition, control,
retained replies and joined teardown. Sensor service tests cover per-source
publication and lifecycle. `tests/host/test-event-demo-nuttx.py` checks the demo
transcript during NuttX qualification. The current sensor composition is also
used in the Motion Tracker SIL replay; see its [vehicle navigation guide](../app/motion-tracker/README.md#vehicle-navigation).

The matched full-fusion CoreS3 `event-demo` build (`m5stack-cores3-gnss`,
identical effective NuttX configuration and toolchain) reduced linked flash from
524,906 to 482,142 bytes and the unpadded image from 574,968 to 509,104 bytes.
Static RAM remained 61,448 bytes. The firmware build check allows 491,520 bytes
linked flash, 524,288 bytes image and 64,512 bytes static RAM. These are
build-size measurements; the Motion Tracker replay separately qualifies its
runtime resources.

### Retained-control comparison

This historical comparison predates direct sensor service callbacks. The 2026-11-26 comparison used clean baseline `5511a6c97be0ccc026261222df9e3317a50873bb`
and candidate `768c03c3fbc1241ed2205ed06058c46fa1420a49` sources with the unchanged
[`mps2-an521-mock` profile](../tests/profiles/mps2-an521-mock.toml). Both builds
passed 122 native ABI witnesses and the existing QEMU transcript validator,
including both control phases, final accounting and invalid-duration rejection.
GNSS samples intentionally ignored during pause remain counted as drops.

| Whole firmware measurement | Baseline | Retained control | Change |
| --- | ---: | ---: | ---: |
| Linked flash | 388,118 B | 382,342 B | -5,776 B |
| Unpadded binary image | 388,120 B | 382,344 B | -5,776 B |
| Static RAM | 10,548 B | 10,548 B | 0 B |

Linked flash sums allocated non-`NOBITS` ELF sections; static RAM sums allocated
sections in the profile's SRAM range. Binary image size is the `nuttx.bin` file
length. These are whole-demo results, including the changed orchestration and
linked code paths. The new reply channels consume runtime startup storage even
though static RAM is unchanged. Runtime heap use, stack high-water marks and
response-time bounds were not measured. No workers or stack reservations were
added.

Both builds used `thumbv8m.main-nuttx-eabi`, Rust `nightly-2025-09-15`
(`rustc 1.92.0-nightly 52618eb33`, LLVM 21.1.1), ARM GCC 14.2.1 (20241119),
NuttX `2b5c0de5e933281c209f954a63b99cf10c132346`, apps
`3c772ea35b9245972e18999828f7b533e6fc57cc`, and QEMU 10.0.13. Effective NuttX
configuration and std patch receipts were identical. The configuration SHA-256
was `76ef48537b71fb1b3b9b66c25ed5a41bb04aec54850f72258c8b4765e1c7396c`.
This profile uses flat, single-core NuttX, mock sensors, 65,536-byte default
pthread stacks and no priority inheritance.

Normal reproduction uses the repository frontend and transcript checker:

```sh
cargo +1.90.0 nxrs build --app event-demo --profile mps2-an521-mock --out /tmp/event-demo
python3 tests/host/test-event-demo-nuttx.py /path/to/qemu-system-arm \
  --machine mps2-an521 --image /tmp/event-demo/nuttx/nuttx \
  --log /tmp/event-demo/console.log
```

The comparison ran the exact-source frontend binary directly with
`--workspace-root`, reusing one pinned std build for both revisions. Its host
environment disallowed local sockets, so a temporary transport wrapper used QMP
process pipes, kept the UART PTY and omitted the optional GDB listener. Firmware,
profile, optimization settings and the checked-in transcript oracle were unchanged.

Host/mocked results do not establish physical interrupt latency, sample-clock
accuracy, power use or FIFO throughput. See [CoreS3 constraints](m5stack-cores3.md)
for the unwired M135 interrupt and its HAL timer wake source. See [communication requirements](concurrency-event-communication.md)
for the wider event-driven architecture and qualification requirements.
