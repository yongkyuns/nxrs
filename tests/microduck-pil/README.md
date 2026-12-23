# Microduck processor in the loop

Run the complete observation → policy → target path against Microduck's official
MuJoCo robot. `RobotIo` supplies one coherent body/joint observation and receives
fifteen targets. `control_tick` uses that boundary without knowing whether the
body is simulated or physical. Desired motion remains separate application intent.
This qualification executable supplies the mock `RobotIo` implementation and owns
the wire protocol. It links the same controller crate on CoreS3 and in a host
process. A physical provider implements the same device contract. See the
[controller API and benchmark](../../app/microduck/README.md).

### Prepare and run on the host

Use Python 3.12 on Linux or macOS. CPU MuJoCo needs no GPU, CUDA, PyTorch or mjlab.
From the NXRS repository root:

```sh
python3.12 -m venv target/microduck-pil-venv
target/microduck-pil-venv/bin/pip install -r tools/microduck/requirements-pil.txt
git clone https://github.com/pollen-robotics/microduck_rl.git target/microduck-rl
git -C target/microduck-rl checkout 5cb94acc14fdaeca0e0e2b20e076b18761db0aaf
cargo build --locked --release -p nxrs-microduck-pil
target/microduck-pil-venv/bin/python tools/microduck/pil.py \
  --upstream target/microduck-rl --native target/release/microduck-pil \
  --steps 1000 --velocity 0.25 0 0 --output target/pil-walk.json
```

This starts the qualification executable with `--stdio`, stands for two simulated
seconds, then commands 0.25 m/s forward for eighteen seconds. JSON output records
controller, link and physics timings, maximum tilt, minimum trunk height and final
displacement. Zero velocity tests standing; `--velocity 0.25 0 0.5` tests a turn
while walking.
Commanded speed is a policy input, not a guarantee of exact tracking.

Add `--viewer --pace` to watch. On macOS use the venv's `mjpython` instead of
`python` for the viewer. Use `--keyboard` to open the paced viewer and
drive the simulated bot. Up and Down set forward and reverse velocity. Left
and Right set steering independently. Space clears both axes.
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
cargo nxrs fetch tls
cargo nxrs build --manifest-path tests/microduck-pil/Cargo.toml \
  --target m5stack_cores3_microduck \
  --overlay tests/profiles/microduck-pil.overlay.toml \
  --out target/microduck-pil-cores3
```

Flash this build's `nuttx/nuttx.bin` using the [CoreS3 flash procedure](../../app/microduck/README.md#run-it), then reset to NSH.
Close any serial monitor so the bridge can own USB. Replace `PORT` with the actual
board port, such as `/dev/ttyACM0` or `/dev/cu.usbmodem…`:

```sh
target/microduck-pil-venv/bin/python tools/microduck/pil.py \
  --upstream target/microduck-rl --port PORT --pace \
  --steps 1000 --velocity 0.25 0 0 --output target/pil-cores3-walk.json
```

The bridge waits for NSH, launches `microduck_pil`, waits for the raw-console
ready message, and starts the binary session. STOP ends the run and returns the
firmware's CPU/heap/stack report before NSH resumes. Native logs go to RAM so
they cannot corrupt packets. Terminal settings are restored on stop or transport
failure; an idle transport wait is bounded to one second. The bridge does not
flash the device.

### Drive the simulator over BLE

Use the same CoreS3 PIL image from the previous section. Pass `--ble` and a
new local pairing-file path to admit authenticated simulator motion commands
over BLE. Both command modes use the same controller and weight cache.

```sh
target/microduck-pil-venv/bin/python tools/microduck/pil.py \
  --upstream target/microduck-rl --port PORT --ble --viewer \
  --pairing-file /tmp/microduck-pil.key
```

BLE supplies motion commands. USB supplies the simulated observations and
returns joint targets. The viewer advances after each reply, and each update
still represents 20 ms of simulated time. Pass `--pace` to measure strict
wall-clock deadlines. On macOS, use the venv's `mjpython` for the viewer.

Before TLS command admission, in reply-driven mode a CoreS3 with a headless Mac averaged 50.03 Hz over
1,700 steering-and-idle updates and 48.85 Hz over 3,000 sustained-steering
updates.

On the computer running the simulator, use Python 3.13 or later with OpenSSL
PSK support and install Bleak. The PIL USB link delivers a freshly generated
pairing secret in a binary setup message after exclusive console acquisition.
The host keeps it in the supplied owner-only file, which it removes on normal
exit. The key never enters the firmware report. If the host is killed, remove
the leftover file; the pairing grant expires after one hour.

The sender authenticates using the connectivity service's TLS 1.2 PSK
pairing and replies to the current command request. The controller returns
to neutral if the command expires or the peer disconnects.

```sh
python -m pip install bleak==3.0.2
python tools/microduck/ble_drive.py forward --seconds 4 \
  --pairing-file /tmp/microduck-pil.key
```

The paired peer receives a four-byte, big-endian request sequence and replies
with that sequence followed by the existing command code 0–4 (neutral,
forward, left, reverse and right). The TLS stream uses the existing service
and ingress/egress characteristics. The owner allows one outstanding request,
issues at most ten per second and expires each command 250 ms after its request
was issued. A delayed, wrong or malformed reply retires the peer and clears
the current command. The 50 Hz controller samples a single atomic value;
it performs no radio, TLS or blocking work. This neutral behavior is for the
simulator. Physical actuator command policy and safe cancellation still require
their own qualification.

### Firmware configuration and budget

The single `m5stack-cores3-microduck` profile enables the native BLE peripheral
and selects 120 MHz quad PSRAM, 40 MHz flash, separate internal and external
heaps, and prepared weights. The [PIL overlay](../profiles/microduck-pil.overlay.toml)
adds the USB console, TLS provider and hardware random source, serial terminal
and RAM syslog settings, and short-packet USB TX. It leaves Wi-Fi disabled.
The same base profile without the overlay is the 50 Hz deterministic controller
build. Motion Tracker uses its own profile.

The matched CoreS3 PIL builds use the same effective NuttX configuration,
size optimization, pins, clocks, and model. The baseline is the earlier
one-byte BLE command implementation at `84aba4d6`.

| Firmware resource | Baseline | Authenticated | Increase |
| --- | ---: | ---: | ---: |
| Linked flash bytes | 2,808,205 | 2,918,529 | 110,324 |
| Packaged image bytes | 2,812,792 | 2,949,712 | 136,920 |
| Static RAM bytes | 102,728 | 104,920 | 2,192 |
| BLE command worker stack reservation | 6 KiB | 19 KiB | 13 KiB |

The TLS owner reserves 17,824 bytes for one admitted SDK connection and its
shared scratch workspace, plus the 1 KiB retry buffer and smaller native
setup allocations. The profile uses external RAM for the user heap. These
figures are link measurements and requested runtime reservations. Native TLS
loopback tests with an independent OpenSSL PSK peer verify wrong-key rejection,
command expiry, old-request rejection after reconnect, and fresh admission.
The native MuJoCo suite also passes standing, walking and turning against the
independent ONNX reference. Sustained 50 Hz timing, heap/stack peaks, and real BLE
command latency with TLS enabled still need physical CoreS3 measurement.

The PIL command reserves a 20 KiB stack for either mode. When separate heaps are
available, startup copies the 791,584-byte model to PSRAM and caches the first
and third layers and four rows of the second layer in 266,752 bytes of internal
SRAM.
The execution HAL validates placement and releases the allocations at session end.
Startup allocation failure aborts before the binary-ready marker. Reset and
inference reuse the same storage. The target report includes the number of
cached SRAM bytes and the remaining heap.

Before PIL moved to this fixture, a physical CoreS3 and a headless Mac
completed 4,999 of 5,000 scheduled standing, walking and turning updates within
20 ms. The firmware
reported a maximum controller time of 16 ms. The walking repeat completed
all 2,000 updates at 50 Hz. The shorter walking case skipped one slot after
a 22.10 ms host cycle. All controller outputs matched the independent ONNX
reference within tolerance. The report showed 16,688 bytes free in internal
heap after each session. These measurements predate BLE becoming part of the
shared base profile and cover USB with simulated sensors and actuators and both
radios disabled.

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
rejected, corrupted or missing response. See [`src/wire.rs`](src/wire.rs)
for framing and [`src/lib.rs`](src/lib.rs) for payload/session behavior.

Each accepted target advances four 5 ms physics steps. The simulated world
pauses while CoreS3 computes or USB is delayed. By default, the bridge starts
the next update when the current exchange and physics step finish. With
`--pace`, it starts each exchange on an absolute 50 Hz schedule and skips expired
slots. The report includes the achieved rate in both modes and counts skipped
slots and missed deadlines for paced runs. Headless paced USB runs on macOS use
Mach time-constraint scheduling.
`--strict-realtime` fails on any missed slot or cycle longer than 20 ms. The
test includes controller, USB and physics time as well as any work selected
inside the loop. It does not model a moving physical plant during a late update.

To compare with independent ONNX Runtime inference, pass `--reference-onnx FILE`.
For headless paced runs of up to 6,000 updates, add `--reference-after` to check
every recorded sample after timing, with Python cyclic collection deferred
during that bounded window.
Use the exact official `velstand.onnx` at the immutable source URL in
[`model/model.json`](../../app/microduck/model/model.json); the bridge checks its SHA-256. It evaluates
the same sensor, intent and previous **Rust raw-action** inputs and checks both
raw actions and final targets at `1e-4` absolute tolerance. Letting ONNX feed its
own previous actions would compare different observations after rounding errors
and would not establish per-step equivalence. Reference inference runs only on
the host and never supplies the targets applied to physics.

```sh
MICRODUCK_RL=target/microduck-rl \
MICRODUCK_NATIVE=target/release/microduck-pil \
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
