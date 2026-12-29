# Read Microduck feedback over the CoreS3 servo UART

Use this qualification image to measure one complete Dynamixel feedback
transaction before connecting it to the controller. The profile assigns
Port C's TX17 and RX18 to `/dev/ttyS1` at 1 Mbps, 8N1. Connect a 3.3 V logic
compatible UART to single-wire TTL adapter that handles bus direction and
suppresses local echo. Use servos with Fast Sync Read firmware. Power them
separately using their specified supply and keep torque disabled during this
test. [CoreS3 pinout](https://docs.m5stack.com/en/core/CoreS3#hy20-4p) ·
[Dynamixel Protocol 2.0](https://emanual.robotis.com/docs/en/dxl/protocol2/#half-duplex)

```sh
cargo nxrs build --manifest-path tests/microduck-dynamixel/Cargo.toml \
  --target m5stack_cores3_microduck_dynamixel --out target/microduck-dxl
```

Install the fixture using the [CoreS3 flash procedure](../../app/microduck/README.md#run-it).
In the board shell, run `microduck_dxl 500 11` on a configured XL330 at ID 11.
For the reference Microduck with the bus IMU present, put ID 200 first when
requesting multiple devices. Use the IDs fitted to your particular robot.
The command sends only Fast Sync Read requests and checks torque is disabled
on the addressed servos before sampling. It reports the last raw feedback and
the longest read time, and stops on any invalid reply or expired 20 ms period.
Run it as the sole user of the TTY. After a failed exchange, reset the board
before retrying so a reply left in the UART buffers cannot satisfy a new read.
[Reference bus configuration](https://github.com/pollen-robotics/microduck/blob/258add0bb8478a2bab06c63c3174f25282b2d797/duck-control/src/model.rs)

The 16-device request and reply occupy 294 wire bytes. With 8N1 at 1 Mbps the
minimum is 2.94 ms before turnaround, device response delay, and OS handling.
The BLE simulator's slowest observed inference was 19 ms, so that placement
alone does not leave enough time for this serial exchange and actuator output.
The two fixed packet buffers occupy under 300 bytes. The driver uses the
[pinned Rust packet codec](https://github.com/DoraCN/dynamixel-rs/tree/663acad6b11bbc1035d1ffe2fe3cf4abd612dd89)
with caller-owned I/O. The linked CRC loop uses 12 instructions per byte,
about 3,150 instructions for a full response before memory stalls. This
instruction count covers the CRC alone. Production actuation and BLE control
are tracked in [#600](https://github.com/yongkyuns/nxrs/issues/600).

## Run with emulated devices

With the repository's [ESP32-S3 QEMU tools](../../docs/emulation.md#nuttx-qemu) on your
path, build the same command for the emulated DevKit. The peer verifies the
requests coming from the guest's UART1 and returns synthetic XL330 and IMU
feedback. The guest uses a 1 ms scheduler tick, matching the physical profile.
The test checks a full 16-device run, reopen, torque refusal, bad CRC, timeout,
and same-boot quarantine. On reopen, the fixture discards old input and checks
for remaining bytes with a nonblocking read. An empty receive interrupt must
not be mistaken for additional bus traffic. Remaining bytes still require a
reset before another exchange.

```sh
cargo nxrs build --manifest-path tests/microduck-dynamixel/Cargo.toml \
  --target esp32s3_qemu_microduck_dynamixel --out target/microduck-dxl-qemu
python3 tests/microduck-dynamixel/emulate.py \
  target/microduck-dxl-qemu/nuttx/nuttx.merged.bin \
  --log-dir target/microduck-dxl-qemu/logs
```

Guest timestamps measure the emulated software path. The TTL adapter,
physical UART timing, real sensor freshness, and actuator behavior still
require a hardware run.

## Close the loop with MuJoCo

The optional `mujoco` fixture sends MuJoCo feedback through the guest UART as
XL330 encoder counts and a reference Microduck IMU packet. Its `RobotIo`
implementation converts the packet to the controller's SI units and sends
the resulting goal positions as a Dynamixel Sync Write. The peer advances
physics by 20 ms after each valid write. A private register identifies the
QEMU peer at startup. Each write is confirmed by reading the next observation
within the same tick deadline. The fixture leaves torque control out of the test.
[Reference IMU mounting](https://github.com/pollen-robotics/microduck/blob/258add0bb8478a2bab06c63c3174f25282b2d797/duck-control/src/imu.rs)

Use the [pinned MuJoCo and ONNX setup](../microduck-pil/README.md#prepare-and-run-on-the-host).
Build the host reference and the emulator image, then pass the official model
to the runner.

```sh
cargo build --locked --release -p nxrs-microduck-pil
curl --fail --location --output target/microduck-velstand.onnx \
  https://huggingface.co/pollen-robotics/microduck-policies/resolve/236d1835b03ac7b45d962efbf2fe3a6940206112/velstand.onnx
cargo nxrs build --manifest-path tests/microduck-dynamixel/Cargo.toml \
  --target esp32s3_qemu_microduck_dynamixel --features mujoco --stack-size 16384 \
  --out target/microduck-dxl-qemu
target/microduck-pil-venv/bin/python tests/microduck-dynamixel/mujoco_peer.py \
  target/microduck-dxl-qemu/nuttx/nuttx.merged.bin --upstream target/microduck-rl \
  --native target/release/microduck-pil --onnx target/microduck-velstand.onnx \
  --log-dir target/microduck-dxl-qemu/logs
```

The physical transactions carry 294 bytes of feedback traffic and an 89-byte
goal-position write. At 1 Mbps and 8N1 that is at least 3.83 ms on wire before
turnaround or computation. The emulator checks targets against the host
controller and ONNX at encoder precision. A corrupted
feedback packet must produce zero new targets. A missing confirmation must stop
the loop without retrying the goal frame.
Physical timing and actuator qualification stay on [#600](https://github.com/yongkyuns/nxrs/issues/600).

### Exercise the Feetech HD-1910-C001 bus

Use the same QEMU UART image to run the controller through the HD-1910
variant. The peer emits signed-magnitude velocity feedback at 0.732 RPM per
count. The guest writes the seven-byte position, torque, and speed block.
The private peer check must pass before any goal is sent. The existing
MuJoCo geometry uses the published HD-1910 BAM fit on all 15 joints.
[HD-1910 bus integration](https://github.com/MHDuck/microduck/blob/master/docs/design/robotd-design.md#openmicroduck--feetechio-ft-hls) ·
[Actuator fit](https://github.com/LuwuDynamics/xgoduck_rl/blob/326d77a1122870bdefa2c36403937502c958e69c/src/mjlab_microduck/robot/xgoduck/params/1910_m6.json)

```sh
curl --fail --location --output target/1910_m6.json \
  https://raw.githubusercontent.com/LuwuDynamics/xgoduck_rl/326d77a1122870bdefa2c36403937502c958e69c/src/mjlab_microduck/robot/xgoduck/params/1910_m6.json
target/microduck-pil-venv/bin/python tests/microduck-dynamixel/mujoco_peer.py \
  target/microduck-dxl-qemu/nuttx/nuttx.merged.bin --upstream target/microduck-rl \
  --native target/release/microduck-pil --onnx target/microduck-velstand.onnx \
  --bus feetech --hd1910-bam target/1910_m6.json --steps 500 \
  --log-dir target/microduck-dxl-qemu/hd1910-logs
```

A tick carries 440 bytes, including the synthetic bus IMU. At 1 Mbps and 8N1
that takes at least 4.40 ms on the wire before turnaround or computation.
The Rust driver uses a 24-byte read request, an 18-byte reply buffer and a
136-byte write buffer. The existing 500 ms fixture deadline and descriptor
owner cover the whole exchange. The IMU packet is synthetic. A wrong peer
identity blocks startup. Invalid feedback stops the loop before the next goal.
After a lost confirmation the loop stops and keeps the port quarantined
until reboot.

The reference policy was trained for XL330. In the 500-step HD-1910 run,
the firmware stayed within one encoder count of the host reference. The
simulated robot stayed upright and advanced about 1 cm in 10 simulated
seconds. An extended replay moved outside the target comparison tolerance.
Treat the result as bus qualification. Feetech locomotion and physical
timing still require validation.

This fixture still runs `Controller::new()` and compares with `velstand.onnx`.
It does not exercise the OpenMD walking or standing packages declared for the
HD-1910 body profile in the [Microduck controller app](../../app/microduck/README.md#packages-bodies-and-motor-bases).
