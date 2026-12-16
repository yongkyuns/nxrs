# Microduck controller on CoreS3

This app runs Microduck's trained walking/standing policy on NXRS and measures its
fit within the 20 ms update period. It uses the published weights, observation
layout, action history, joint mapping and output smoothing. The app runs a
standalone compute benchmark and supplies the controller API for robot devices.

The default benchmark measures numerical work with deterministic inputs. The
[MuJoCo qualification fixture](../../tests/microduck-pil/README.md) tests balance
and movement with the same controller. Physical servo and sensor integration are
outside this prototype.
The [Dynamixel TTY fixture](../../tests/microduck-dynamixel/README.md) measures
physical joint feedback on CoreS3 before connecting it to this controller.

## Run it

From the NXRS repository root, using the pinned toolchain:

```sh
cargo run --locked --release -p nxrs-microduck -- --steps 1500
cargo run --locked --release -p nxrs-microduck -- --steps 1500 --unpaced
```

The default is 1,500 updates at 50 Hz, taking about 30 seconds when deadlines are
met. `--unpaced` removes sleeps to measure throughput. Host runs supply host
timings; CoreS3 heap, stack and CPU counters report unavailable on a host.

After the [target tool setup](../../website/guide/firmware.md#prepare-ubuntu):

```sh
cargo nxrs build --app microduck --profile m5stack-cores3-microduck --out target/microduck-cores3
```

This is a separate Simple Boot firmware image. To install it, enter the CoreS3's
USB download mode and replace `PORT` with its serial port. This replaces the
board's current firmware:

```sh
esptool.py -c esp32s3 -p PORT write_flash -fs detect -fm dio -ff 80m 0x0000 target/microduck-cores3/nuttx/nuttx.bin
```

Reset the board. In its USB serial shell, enter `microduck` or
`microduck --steps 1500 --unpaced`. `--steps` takes a positive integer;
`--help` describes both options. See the [CoreS3 hardware reference](../../docs/m5stack-cores3.md)
for the board and the [vendor guide](https://docs.m5stack.com/en/core/CoreS3)
for download mode.

The profile selects 240 MHz, an 80 MHz DIO flash clock, a 1 ms OS tick and one active
CPU. This compute measurement uses internal SRAM, with PSRAM, radios and sensor
acquisition disabled. The command reserves a 16 KiB stack. Measure its high-water
mark before reducing it. The final linked image establishes weight placement.

## Read the report

Console output and native memory snapshots occur outside the measured loop.
There are no extra application threads, queues or per-update logging.

| Row or field | Meaning |
| --- | --- |
| `STORAGE model_bytes` | Read-only trained constants, including normalization |
| `controller_bytes` / `timing_bytes` | Rust object sizes; not total task RAM or measured stack use |
| `TIMING stage=controller` | Observation construction, inference and output processing: minimum, mean and maximum wall time |
| `TIMING stage=iteration` | Controller plus generated inputs, checksum and in-loop measurement work; excludes sleeps |
| `TIMING stage=start_interval` | Interval between successive update starts |
| `TIMING stage=release_lateness` | Delay from requested release to actual start |
| `first_control_us` | First controller update, also included in the totals |
| `achieved_hz` | Start intervals divided by their elapsed time; zero for one sample |
| `work_overruns` | Iterations taking longer than 20 ms |
| `deadline_misses` | Paced iterations finishing after their scheduled release plus 20 ms |
| `skipped_releases` | Expired releases dropped after late work; no catch-up bursts |
| `control_wall_share_pct` | Controller wall time / run wall time; includes preemption, so it is not CPU utilization |
| `CPU one_core_pct` | Native calling-task CPU-time delta / matching native sample-time delta, normalized to one core |
| `HEAP` | Malloc arena total, used, free, largest block and lifetime peak; separate kernel arena when present |
| `STACK` | Calling-task stack reservation and observed lifetime high-water mark |
| `TARGETS` / `checksum` | Final targets and running checksum, keeping outputs observable |

Unsupported counters report unavailable. The separately reported CPU window uses
the same native clock at both ends and includes the trailing snapshot's work.
Heap and stack peaks are lifetime observations, not reset for this run. The
`after_report` snapshot also observes stack use from the preceding report output.
Equal heap endpoints do not prove absence of temporary allocations. See the
[execution probe](../../hal/execution/README.md) for counter scopes and overhead.

A physical control loop passes the end of each 20 ms period as the shared
deadline for acquisition, inference and servo delivery. `control_tick` skips
the actuator write if the deadline has already expired. The device provider
must also bound its own I/O.
The product loop must stop and handle the actuators on a fault before rearming.
A physical qualification must include servo traffic, IMU acquisition, competing
work and fault handling.

## Model and memory

The policy is `velstand.onnx` from the official
[policy repository](https://huggingface.co/pollen-robotics/microduck-policies),
revision `236d1835b03ac7b45d962efbf2fe3a6940206112` (`v10`). Controller semantics
are pinned to [Microduck commit 258add0](https://github.com/pollen-robotics/microduck/tree/258add0bb8478a2bab06c63c3174f25282b2d797).

| Property | Value |
| --- | --- |
| Network | 61 → 512 → 256 → 128 → 14; hidden ELU activation, alpha = 1 |
| Constants | 197,896 float32 values; 791,584 bytes (about 773 KiB) |
| Matrix work | 196,864 multiply-accumulates/update; 9,843,200/second at 50 Hz |
| Activation storage | 512 + 256 float32 values; 3,072 bytes |
| Outputs | 14 policy-controlled joints and a separately commanded mouth |

Constants become typed read-only data at compile time. Inference uses fixed
arrays and reuses the selected weight storage on every update. The standalone
profile reads weights from flash. The processor-in-the-loop profile prepares
its [weight placement](../../tests/microduck-pil/README.md#firmware-configuration-and-budget) at session startup.
Platform math supplies float32 arithmetic and `expf` for ELU. The package uses
release optimization level 3 for matrix loops.

### CoreS3 build measurement

The initial qualified build produced the following whole-firmware sizes. These
include NuttX, NSH, the Rust runtime, the controller and its profiling support;
they are not the app's incremental cost.

| Linked resource | Bytes | KiB |
| --- | ---: | ---: |
| Flashable `nuttx.bin` | 1,015,972 | 992.160 |
| Static internal SRAM: IRAM + DRAM | 54,380 | 53.105 |
| IRAM, included above | 34,304 | 33.500 |
| DRAM data, BSS and noinit, included above | 20,076 | 19.605 |
| Additional RTC memory | 60 | 0.059 |
| Policy constants in memory-mapped flash | 791,584 | 773.031 |

The ELF places the complete `MODEL` symbol in `.flash.rodata`, with no SRAM copy.
Section accounting uses `tests/rtos_harness/images.py`; debug information and
address-alias padding are excluded. Static DRAM already includes the 3,072-byte
idle stack and 4,096-byte interrupt stack. The 16,384-byte Microduck task stack,
the 8,192-byte initial shell stack and other dynamically created task/runtime
allocations consume heap in addition to the linked static memory above.

The image passed 135 framework ABI checks and the strict target math/provider
checks. It used the pinned Espressif Rust 1.100.0-nightly and GCC 16.2.0_20261109
tools. The flashable image SHA-256 was
`0d0a9d025ec1cd87f845d21d6d7406356be02773eb831c3f71d37406bf3361cd`.
Rebuilds after source or tool changes can have different sizes and hashes.

Moving the qualification transport out of the standalone image removed 13,076
bytes of loadable sections and 32 bytes of static RAM in matched CoreS3 builds.
The flashable file shrank from 1,082,924 to 1,015,996 bytes, including alignment
padding.

The stock flash-backed image averaged 54.0 ms per inference. A separate
6,000-update run with experimental PSRAM and SRAM placement averaged 17.0 ms,
with a 19 ms observed maximum and 90% utilization of one core. The reported
44% estimate extrapolates from one SRAM-backed layer. At 50 Hz the model would
request about 39.6 MB/s of weight reads. See the
[physical results on PR #595](https://github.com/yongkyuns/nxrs/pull/595) and
the [qualified PIL configuration](../../tests/microduck-pil/README.md#firmware-configuration-and-budget).

## Check and extend

```sh
cargo test --locked -p nxrs-microduck
cargo test --locked --release -p nxrs-microduck --features probe --test memory_qualification
```

Golden data comes from ONNX Runtime using the pinned model; multiple updates
check action history and smoothing. The isolated allocation test checks the Rust
allocator through construction, first use, repeated updates and invalid inputs.
Native memory and physical timing are separate evidence. The [`model/`](model/)
source record describes regeneration and Apache-2.0 attribution.

To reproduce the weight export and independent references on the host:

```sh
python3 -m venv target/microduck-export
target/microduck-export/bin/pip install -r tools/microduck/requirements.txt
target/microduck-export/bin/python tools/microduck/export_policy.py --check
```

The script downloads the immutable official model and verifies its SHA-256.
Use `--onnx /path/to/velstand.onnx` for the exact same file offline. Omit `--check`
to regenerate the exported constants and reference data. Source versions,
hashes and arithmetic layout are recorded in `model/model.json` and the
[license notice](NOTICE.md).

`Controller::step` accepts actual angular velocity, gravity direction and joint
measurements in the documented robot frame/order. It returns fifteen target
angles in radians. The caller owns calibration, freshness, acquisition, actuator
limits, arming, fault handling and motor transport. Nonfinite policy observations
and actions are rejected without advancing history. Mouth feedback is excluded
from the policy, and a nonfinite mouth command closes the mouth. The numerical
checks are not a motor safety system.

## MuJoCo processor in the loop

See the [qualification fixture](../../tests/microduck-pil/README.md) for host and
CoreS3 simulation instructions.
