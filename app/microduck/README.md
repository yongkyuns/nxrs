# Microduck controller on CoreS3

This app runs Microduck's trained walking/standing policy on NXRS and measures its
fit within the 20 ms update period. It uses the published weights, observation
layout, action history, joint mapping and output smoothing. It can run a
standalone compute benchmark or close the loop with the official MuJoCo robot
through a mock device. The CoreS3 processor-in-the-loop path exchanges simulated
sensor readings and joint targets over USB. There is no physical motor-bus driver.

The default benchmark measures numerical work with deterministic inputs. For
robot balance and movement tests, use [the MuJoCo path below](#mujoco-processor-in-the-loop).
Microduck's Linux daemons, camera, physical servo transport, fall recovery and
pickup behavior are outside this prototype.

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

The observed maximum is not a worst-case execution-time bound. A full robot test
must include servo traffic, IMU acquisition, competing work and fault handling.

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
arrays without a model parser, tensor allocator, ONNX runtime or runtime weight
copy. Platform math supplies float32 arithmetic and `expf` for ELU. The package
uses release optimization level 3 for matrix loops.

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

The [physical results on PR #595](https://github.com/yongkyuns/nxrs/pull/595)
measured 54.0 ms mean inference on this stock image. Local PSRAM clock/placement
changes achieved 17.0 ms mean, a 19 ms observed maximum and 90% of one core in a
6,000-update standalone run. Those optimization changes are not included in this
branch. The 44% estimate in that report extrapolates an SRAM-backed layer; it is
not a measured complete controller. The PIL profile retains stock clocks and
flash-backed weights, so lockstep is the initial mode for target testing.
At 50 Hz the graph logically reads about 39.6 MB/s of weights; that calculation
does not establish achievable flash bandwidth.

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

Run the complete observation → policy → target path against Microduck's official
MuJoCo robot. `RobotIo` supplies one coherent body/joint observation and receives
fifteen targets. `control_tick` uses that boundary without knowing whether the
body is simulated or physical. Desired motion remains separate application intent.
The USB mock device runs the same Rust controller on CoreS3 or in a host process.
A later Dynamixel/IMU provider can implement `RobotIo` without changing the policy.
Physical transport, radio control, arming and the production fault supervisor
remain separate work.

### Prepare and run on the host

Use Python 3.12 on Linux or macOS. CPU MuJoCo needs no GPU, CUDA, PyTorch or mjlab.
From the NXRS repository root:

```sh
python3.12 -m venv target/microduck-pil-venv
target/microduck-pil-venv/bin/pip install -r tools/microduck/requirements-pil.txt
git clone https://github.com/pollen-robotics/microduck_rl.git target/microduck-rl
git -C target/microduck-rl checkout 5cb94acc14fdaeca0e0e2b20e076b18761db0aaf
cargo build --locked --release -p nxrs-microduck
target/microduck-pil-venv/bin/python tools/microduck/pil.py \
  --upstream target/microduck-rl --native target/release/microduck \
  --steps 1000 --velocity 0.25 0 0 --output target/pil-walk.json
```

This starts the actual NXRS binary with `--pil-stdio`, stands for two simulated
seconds, then commands 0.25 m/s forward for eighteen seconds. JSON output records
controller, link and physics timings, maximum tilt, minimum trunk height and final
displacement. Zero velocity tests standing; `--velocity 0.25 0 0.5` tests a turn
while walking.
Commanded speed is a policy input, not a guarantee of exact tracking.

Add `--viewer --pace` to watch. On macOS use the venv's `mjpython` instead of
`python` for the viewer. Use `--keyboard` to open the paced viewer and
drive the simulated bot. W and S set forward and reverse velocity. A and D
set left and right steering independently. Space or X clears both axes.
Q closes the session. The window shows the active command.
`--trace target/pil-walk.jsonl` saves every sensor snapshot, command, target and
raw action. `sensor_time_s` and `applied_until_s` distinguish the observation
instant from the end of the commanded 20 ms physics interval.

The bridge checks the upstream commit and refuses edited simulator inputs. It
reuses `scene.xml` and the CPU BAM setup from upstream `scripts/infer_policy.py`.
BAM is pinned to `7aa9bb8c2d6d926fb60972e3de121893a3d7d6ec`: metal-gear XL330 on
both hip-pitch joints, both knees and neck pitch, and plastic-gear XL330 elsewhere.
The run uses 7.4 V supply, voltage-sag gain 0.1, firmware position gain 200,
5 ms physics steps and the upstream 3–6-step actuator command delay. `--seed`
fixes the delay sequence. Assets stay in the upstream checkout under its
[mesh license](https://github.com/pollen-robotics/microduck_rl/blob/5cb94acc14fdaeca0e0e2b20e076b18761db0aaf/LICENSE-MODELS.md)
and Apache-2.0 code license.

### Run on CoreS3

```sh
cargo nxrs build --app microduck --profile m5stack-cores3-microduck-pil \
  --out target/microduck-pil-cores3
```

Flash this build's `nuttx/nuttx.bin` using the procedure above, then reset to NSH.
Close any serial monitor so the bridge can own USB. Replace `PORT` with the actual
board port, such as `/dev/ttyACM0` or `/dev/cu.usbmodem…`:

```sh
target/microduck-pil-venv/bin/python tools/microduck/pil.py \
  --upstream target/microduck-rl --port PORT --pace \
  --steps 1000 --velocity 0.25 0 0 --output target/pil-cores3-walk.json
```

The bridge waits for NSH, launches `microduck --pil`, waits for the raw-console
ready message, and starts the binary session. STOP ends the run and returns the
firmware's CPU/heap/stack report before NSH resumes. Native logs go to RAM so
they cannot corrupt packets. Terminal settings are restored on stop or transport
failure; an idle transport wait is bounded to one second. The bridge does not
flash the device.

### Firmware configuration and budget

The PIL profile selects 120 MHz quad PSRAM, 40 MHz flash, separate internal
and external heaps, and short-packet USB TX. Wi-Fi and BLE stay off. The USB
batching option defaults to off in NuttX. The deterministic controller profile
continues to use flash-backed weights, and Motion Tracker uses its own profile.

When `microduck --pil` has separate heaps available, startup copies the 791,584-byte
immutable model to PSRAM. The first and third layers and the first 48 rows of the
second layer occupy 356,864 additional bytes in internal SRAM. The execution
HAL validates placement and releases each allocation when the session ends.
Startup allocation failure aborts before the binary-ready marker. Reset and
inference reuse the same storage. The target report includes the number of
cached SRAM bytes and the remaining heap.

On a physical CoreS3 and a headless Mac, the standing, walking and turning
cases completed 4,999 of 5,000 scheduled updates within 20 ms. The firmware
reported a maximum controller time of 16 ms. The walking repeat completed
all 2,000 updates at 50 Hz. The shorter walking case skipped one slot after
a 22.10 ms host cycle. All controller outputs matched the independent ONNX
reference within tolerance. The report showed 16,688 bytes free in internal
heap after each session. These measurements cover USB with simulated sensors
and actuators and both radios disabled.

The Motion Tracker CoreS3 image built with PSRAM and USB TX batching disabled.
Its linked image excluded the batched transmit routine.

### Sensors, time and reference checking

| Host → controller | Controller → host |
| --- | --- |
| Trunk gyro `[x forward, y left, z up]`, rad/s | Fifteen absolute joint targets, radians |
| Unit gravity in trunk frame; upright `[0, 0, -1]` | Dynamixel proportional-gain register value |
| Fifteen absolute encoder angles and velocities, rad and rad/s | Clamp mask and controller wall time |
| Desired velocity, head/body offsets and mouth opening | Fourteen raw actions for reference checking |

Joints are resolved by name, including mouth at index 9. The host sends absolute
angles; the controller subtracts home. Gravity comes from trunk attitude, not
normalized raw acceleration. Returned final targets go directly to BAM servos,
without a second action scale or low-pass filter. This tests ideal observations
and simulated actuator dynamics; real IMU errors, encoder quantization and bus
faults require separate qualification.

`MDP1` packets carry little-endian fields, a session identifier, step number and
CRC-32. There is one request in flight. STEP is 208 bytes and its reply is 148
bytes: 17.8 kB/s combined at 50 Hz before USB overhead. Identical duplicate steps
replay the cached result without advancing policy history. Conflicting duplicates,
stale sessions and out-of-order steps fail. The host never advances physics on a
rejected, corrupted or missing response. See [`src/pil/wire.rs`](src/pil/wire.rs)
for framing and [`src/pil/mod.rs`](src/pil/mod.rs) for payload/session behavior.

Each accepted target advances four 5 ms physics steps. The simulated world
pauses while CoreS3 computes or USB is delayed. With `--pace`, the bridge starts
each exchange on an absolute 50 Hz schedule and skips expired slots. The report
includes achieved rate, skipped slots and missed deadlines. A headless macOS
USB run uses Mach time-constraint scheduling during the timing window.
`--strict-realtime` fails on any missed slot or cycle longer than 20 ms. The
test includes controller, USB and physics time as well as any work selected
inside the loop. It does not model a moving physical plant during a late update.

To compare with independent ONNX Runtime inference, pass `--reference-onnx FILE`.
For headless paced runs of up to 6,000 updates, add `--reference-after` to check
every recorded sample after timing, with Python cyclic collection deferred
during that bounded window.
Use the exact official `velstand.onnx` at the immutable source URL in
[`model/model.json`](model/model.json); the bridge checks its SHA-256. It evaluates
the same sensor, intent and previous **Rust raw-action** inputs and checks both
raw actions and final targets at `1e-4` absolute tolerance. Letting ONNX feed its
own previous actions would compare different observations after rounding errors
and would not establish per-step equivalence. Reference inference runs only on
the host and never supplies the targets applied to physics.

```sh
MICRODUCK_RL=target/microduck-rl \
MICRODUCK_NATIVE=target/release/microduck \
MICRODUCK_ONNX=/path/to/velstand.onnx \
  target/microduck-pil-venv/bin/python tools/microduck/test_pil.py -v
```

The suite checks corrupt/truncated packets, fragmented reads, stale replies,
duplicate handling, simulator coordinates, deterministic actuator delay, and
native-controller standing/walking/turning. A POSIX pseudo-terminal covers serial
launch, binary control characters and return to the shell. This checks the host
serial flow and Rust protocol, not physical USB or NuttX terminal behavior.
Missing integration inputs are reported as skipped tests. Recorded native
results are in [`pil-results.json`](../../tools/microduck/pil-results.json).

The recorded runs remain upright while standing, walking and turning during
forward motion. A yaw-only command of 0.5 rad/s produced little rotation in this
policy/model setup despite matching ONNX inference; the results retain that
limitation. These tests establish integration and selected behaviors, not full
velocity-tracking or sim-to-real qualification.
