# Microduck controller on CoreS3

This app runs Microduck's trained walking/standing policies on NXRS and measures
their fit within the 20 ms update period. It uses the published weights,
observation layout, action history, joint mapping and output smoothing. The app
runs a standalone compute benchmark and supplies the controller API for robot
devices.

The default benchmark measures numerical work for the `velstand` package with
deterministic inputs. The
[MuJoCo qualification fixture](../../tests/microduck-pil/README.md) tests balance
and movement with that package. Physical servo and sensor integration are
outside this prototype.
The [Dynamixel TTY fixture](../../tests/microduck-dynamixel/README.md) measures
physical joint feedback on CoreS3 before connecting it to this controller.

## Packages, bodies and motor bases

The crate contains three closed `PolicyPackage` definitions. A package holds its
compiled weights, reference joint positions, action-joint order, action scale,
output low-pass and control rate. They all use the 61-value observation and
15-joint angle order described below, and all run at 50 Hz.

| Body | Motor base | Movement | Package |
| --- | --- | --- | --- |
| Microduck | Dynamixel XL330 | Walk, Stand | `velstand` |
| OpenMD | Feetech HD-1910 | Walk | `openmd_walk` |
| OpenMD | Feetech HD-1910 | Stand | `openmd_stand` |

`body_profile(body, motor_base)` returns one of the two static `BodyProfile`
values, or `None`. A profile can only resolve the movements listed above;
another body/base pair or an absent movement is rejected instead of falling back
to a default policy. The motor base is not inferred from the observation or
angle shape. The profile declares compatibility; it does not choose servo mode,
convert counts or set torque. `JointTargets.gain` remains the controller's fixed
value (`200`) for every package. The hardware adapter still owns encoder
conversion, direction, travel and torque settings. The HD-1910 fixture sets its
own torque and simulator gain. That existing fixture still runs the original
`velstand` controller; it does not check the OpenMD packages in the MuJoCo or
HD-1910 loop.

The settings differ between packages:

| Package | Reference position | Action scale | Output low-pass |
| --- | --- | --- | --- |
| `velstand` | Microduck `HOME_POSITION` | 0.9 for every joint | 0.7 for legs, 0.5 for the four head angles, none for mouth |
| `openmd_walk` | OpenMD training home | 1.0 for every joint | none |
| `openmd_stand` | OpenMD training home | 1.0 for every joint | none |

The OpenMD values are its **training** settings. The separately published
OpenMD deployment JSON uses action scale 0.7 and 0.5/0.7 low-pass values; those
are not used here. Setting sources, checksums and the exact reference angles are
in `model/openmd_walk.json` and `model/openmd_stand.json`.

`MovementController` owns the active package and makes changes only between
control ticks. Construct it with a profile, movement and measured sensors, or
call `select(movement, sensors)` before the next tick. A new package starts with
zero action feedback, empty filter history and a fresh target anchor, then
blends from the measured pose. The current four-step blend holds the measured
pose for the first output, then moves 25%, 50% and 75% of the way to the new
target; the fifth output uses the target directly. The blend covers all fifteen
target angles, including the mouth. The constant is an initial bench value, not
a qualified stopping distance.

The caller must stop and hold the robot before selecting another package. The
controller checks the body/motor-base/movement binding and that the measured
joint positions are finite before changing state. It cannot measure whether the
robot is held, check velocity, stop a moving robot or guarantee that the call is
outside a tick. Selection for the same package (Microduck `Walk` versus `Stand`)
keeps controller state; a different package discards it.

After a failed control tick, stop and hold the robot, then call
`reset(sensors)` before rearming. It clears the active package's action and
filter history and starts the same blend from the current measured pose, while
keeping the package and any prepared weight cache.

A prepared weight cache belongs to one package. Replacing the package discards
that cache. If the old package had a cache, `step` returns
`ControlError::WeightCacheRequired` until `prepare_weights` or
`prepare_weight_cache` prepares the replacement; it does not silently fall back
to slower flash-backed weights. Preparing may allocate, so call it during setup
or another bounded allocation point between ticks, not inside the regular
control update. See the [weight placement notes](../../tests/microduck-pil/README.md#firmware-configuration-and-budget).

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
esptool.py -c esp32s3 -p PORT write_flash -fs detect -fm dio -ff 40m 0x0000 target/microduck-cores3/nuttx/nuttx.bin
```

Reset the board. In its USB serial shell, enter `microduck` or
`microduck --steps 1500 --unpaced`. `--steps` takes a positive integer;
`--help` describes both options. See the [CoreS3 hardware reference](../../docs/m5stack-cores3.md)
for the board and the [vendor guide](https://docs.m5stack.com/en/core/CoreS3)
for download mode.

The profile selects 240 MHz, a 40 MHz flash clock, 120 MHz quad PSRAM, a 1 ms OS
tick and one active CPU. It uses a split heap: the kernel uses internal SRAM and
user allocations use external PSRAM. The native BLE peripheral is enabled;
Wi-Fi and sensor acquisition remain disabled. The command reserves a 16 KiB
stack. Measure its high-water mark before reducing it. Startup copies the active
model to PSRAM and reserves an internal SRAM cache before the measured loop;
see [Model and memory](#model-and-memory).

## Read the report

Console output and native memory snapshots occur outside the measured loop.
There are no extra application threads, queues or per-update logging.

| Row or field | Meaning |
| --- | --- |
| `STORAGE model_bytes` | Read-only trained constants, including normalization |
| `STORAGE weight_cache_bytes` | Internal SRAM cache reserved by weight preparation; zero when preparation is unavailable |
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

The default benchmark and `Controller::new()` use `velstand.onnx` from the official
[policy repository](https://huggingface.co/pollen-robotics/microduck-policies),
revision `236d1835b03ac7b45d962efbf2fe3a6940206112` (`v10`). Controller semantics
are pinned to [Microduck commit 258add0](https://github.com/pollen-robotics/microduck/tree/258add0bb8478a2bab06c63c3174f25282b2d797).

OpenMD's walking and standing weights come from
[JoyandAI/OpenMicroDuck](https://github.com/JoyandAI/OpenMicroDuck) at
`b88bdd57cca4826153606ff5c8fd36d08d3ab9fc`. They are Apache-2.0 software exports.
The training settings were checked against
[JoyandAI/microduck_rl](https://github.com/JoyandAI/microduck_rl) at
`c85b80c2044a3d843ebbfcb6ad1c1be0c5772b77`; that is a reference commit for the
configuration, not a claim that it records the checkpoints' full training
history. The runtime policy set name and the source hashes are preserved in each
model's JSON file; the upstream settings file also records checkpoint names.

| Property | Value |
| --- | --- |
| Network | 61 → 512 → 256 → 128 → 14; hidden ELU activation, alpha = 1 |
| Constants | 197,896 float32 values; 791,584 bytes (about 773 KiB) per model |
| Matrix work | 196,864 multiply-accumulates/update; 9,843,200/second at 50 Hz |
| Inference workspace | 512 + 256 float32 values (3,072 bytes) |
| Outputs | 14 policy-controlled joints and a separately commanded mouth |

Constants become typed read-only data at compile time. Inference uses fixed
arrays and reuses the selected weight storage on every update. The default
CoreS3 profile and builds using the [PIL overlay](../../tests/microduck-pil/README.md#firmware-configuration-and-budget)
prepare weight placement during startup. With separate heaps available,
preparation copies the active 791,584-byte model to PSRAM and reserves 266,752
bytes of internal SRAM for the first and third layers and four rows of the
second layer. Both CoreS3 builds use this cache to leave room for BLE. Host runs
and profiles without separate heaps use the linked constants and report zero
prepared bytes.
Platform math supplies float32 arithmetic and `expf` for ELU. The package uses
release optimization level 3 for matrix loops.

`size_of::<Policy>()` is 3,076 bytes on the host build: the two workspaces plus
the 1-byte model selector and alignment. On the NuttX build, the optional
weight-cache owner also occupies part of this object; use a target link or
layout report for its total.

The OpenMD packages have numerical checks against their exported ONNX
references. An earlier host-only evaluation ran the pinned walk policy in its
`Mjlab-Velocity-Flat-Backlash-OpenMD` training task on CPU MuJoCo-Warp, using
action scale 1.0 and no output low-pass. In 18 seeded four-second runs with
forward commands from 0.1 to 0.5 m/s it stayed upright with zero resets. At
0.2-0.5 m/s it measured 65-73% of the commanded speed; at 0.1 m/s it stood
still. The 0.5 m/s command is outside the configured training range.

That sweep did not test the stand package, turning, push recovery, this Rust
controller, the NXRS MuJoCo fixture, or physical HD-1910 hardware. The NXRS
MuJoCo fixture still exercises only `velstand`; neither OpenMD package has
physical HD-1910 qualification.

### CoreS3 build measurement

The BLE-enabled `m5stack-cores3-microduck` default built on Linux in
[PR #605 CI](https://github.com/yongkyuns/nxrs/actions/runs/49901983257/job/153791257930)
from revision `79fb1b4d`. The whole-firmware `nuttx.bin` is 2,808,472 bytes
and uses 100,524 bytes of static internal SRAM. The linked sections account
for 2,779,085 bytes of flash, excluding image padding. The image SHA-256 is
`c7710aabb9c3ae380b506481c3184074b357e7a2d762625c968f14f5a26db800`.
Those figures describe the linked image from that revision. With the smaller
cache, the CoreS3 benchmark completed 3,000 updates at 49.999 Hz with zero
deadline misses and 22.3 KiB free in the internal heap. BLE was enabled and
idle during this benchmark.

#### Historical measurements before BLE was enabled

The following sizes and timed runs are from the earlier PSRAM default build
with BLE disabled. The whole-firmware sizes include NuttX, NSH, the Rust
runtime, the controller and its profiling support.

| Linked resource | Bytes | KiB |
| --- | ---: | ---: |
| Flashable `nuttx.bin` | 2,665,092 | 2,602.629 |
| Static internal SRAM: IRAM + DRAM | 56,588 | 55.262 |
| IRAM, included above | 36,864 | 36.000 |
| DRAM data, BSS and noinit, included above | 19,724 | 19.262 |
| Additional RTC memory | 60 | 0.059 |
| Policy constants in memory-mapped flash | 2,374,752 | 2,319.094 |

The ELF places all three 791,584-byte model arrays in `.flash.rodata`, or
2,374,752 bytes in total. At startup, `prepare_weights` copies the active full
model to PSRAM and reserves 356,864 bytes in internal SRAM for hot layer rows.
Those allocations are runtime heap use and are not included in the linked SRAM
numbers above. Section accounting uses `tests/rtos_harness/images.py`; debug
information and address-alias padding are excluded. It reports
`loadbearing_flash_bytes` as 2,600,486; the 2,665,092-byte file also includes
image headers and alignment padding. Compared with the preceding flash-backed
default, the file grew by 65,688 bytes, section-accounted load-bearing flash by
6,524 bytes and static internal SRAM by 2,208 bytes. Static DRAM includes the
3,072-byte idle stack and 4,096-byte interrupt stack. The 16,384-byte Microduck
task stack, the 8,192-byte initial shell stack and other dynamically created
task/runtime allocations consume heap in addition to the linked static memory
above.

The image passed 135 framework ABI checks and the strict target math/provider
checks. It used the pinned Espressif Rust 1.100.0-nightly and GCC 16.2.0_20261109
tools. The flashable image SHA-256 was
`56d5ce561479591aa08b07321d8abcdf04dca5b42a625bb479b7c3d512b6b443`.
Rebuilds after source or tool changes can have different sizes and hashes.

An earlier paired comparison of qualification transport removal shrank the
flashable file from 1,082,924 to 1,015,996 bytes, including alignment padding.

On this image, the stock app completed a 10-update smoke run and two
1,500-update runs. The paced run averaged 15.000 ms per controller update
(maximum 15.000 ms) and completed at 49.998 Hz: all 1,500 updates met the 20 ms
work budget, with zero work overruns, deadline misses or skipped releases. The
paced task used 76.193% of one core. The unpaced run averaged 15.077 ms (maximum
16.000 ms) at 66.260 Hz, also with zero work overruns. The prepared-weight report
was `weight_cache_bytes=356864`. These are deterministic-input runs without
sensor acquisition or actuator output; they do not qualify the physical control
loop.

For comparison, the preceding flash-backed default averaged 53.001 ms in its
paced run (16.666 Hz) and 53.515 ms in its unpaced run (18.683 Hz); both runs
recorded 1,500 work overruns. That layout is no longer the default.

Earlier qualification also measured a 6,000-update run with PSRAM and SRAM
placement at 17.0 ms per update, with a 19 ms observed maximum and 90%
utilization of one core. The PSRAM profile with prepared weights measured means
of 15.15, 15.08 and 15.15 ms for `velstand`, `openmd_walk` and `openmd_stand`,
over 100 updates each. Each `prepare_weights` call reported 356,864 bytes of
internal cache. See the
[physical results on PR #595](https://github.com/yongkyuns/nxrs/pull/595) and
the [qualified PIL configuration](../../tests/microduck-pil/README.md#firmware-configuration-and-budget).

### CoreS3 target checks

A temporary target-only test fixture, run before PSRAM was enabled in the
default profile, was built for the two CoreS3 profiles then available.
It compared all three packages' 32-case policy goldens and eight-step controller
goldens, called all three policy models, and exercised walk to stand to walk
selection with the four-step blend, reset, same-package state retention, a
nonfinite-state rejection, rejection of mismatched bodies and absent movements,
and the prepared-cache gate. Both profiles passed 147 checks with a 1e-4
tolerance; the largest absolute error against a golden value was 9.20e-7. The
PSRAM profile also required preparing each replacement package. The base profile
at that time had no split heap, so preparation reported the documented
unavailable path.

These checks cover the controller library's arithmetic, state rules and cache
handling on CoreS3. They do not qualify a physical movement loop: no motor or
servo, stand dynamics, stopping distance, direction, torque or travel limit was
exercised.

The fixture used a 64 KiB test-only task stack because it keeps several
controller and reference instances live at once. A 16 KiB fixture build
overflowed its stack after printing the golden results; its test-function
frames alone exceeded the budget. That failure does not establish the stack
need of a production `MovementController` loop. The stock app's controller-only
task, which still uses `Controller` directly, reserved 16,088 to 16,104 bytes
and reported 7,744 to 7,760 bytes high-water, including report output. A caller
adding movement control must measure the stack of its own task.

## Check and extend

```sh
cargo test --locked -p nxrs-microduck
cargo test --locked --release -p nxrs-microduck --features probe --test memory_qualification
```

Golden data comes from ONNX Runtime for all three pinned models. The controller
references also check action history and smoothing. The switching tests check
the compatibility table, state reset, blend fractions and the prepared-cache
gate. The isolated allocation test checks the Rust allocator through
construction, first use, repeated updates and invalid inputs. Native memory and
physical timing are separate evidence. The [`model/`](model/) metadata files
record sources, export checks and Apache-2.0 attribution.

To reproduce the weight export and independent references on the host:

```sh
python3 -m venv target/microduck-export
target/microduck-export/bin/pip install -r tools/microduck/requirements.txt
mkdir -p target
target/microduck-export/bin/python - <<'PY'
import sys, urllib.request
sys.path.insert(0, "tools/microduck")
from export_policy import OPENMD_COMMIT, OPENMD_POLICIES, OPENMD_REPOSITORY
for item in OPENMD_POLICIES.values():
    url = f"https://raw.githubusercontent.com/{OPENMD_REPOSITORY}/{OPENMD_COMMIT}/policies/{item['onnx']}"
    urllib.request.urlretrieve(url, f"target/{item['onnx']}")
PY
target/microduck-export/bin/python tools/microduck/export_policy.py --openmd-dir target --check
```

With no `--onnx`, the script downloads the immutable `velstand` model and
verifies its SHA-256. The commands above download the two immutable OpenMD
models at the pinned commit; `--openmd-dir` includes them in the check. Use
`--onnx /path/to/velstand.onnx` for the same file offline. Omit `--check` to
regenerate the exported constants and reference data. Source versions, hashes
and arithmetic layout are recorded in `model/model.json` and the two
`model/openmd_*.json` files; see the [license notice](NOTICE.md).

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
