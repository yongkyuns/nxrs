# Bounded UDP on the cellular network path

This fixture uses real ESP32-S3 NuttX `std::net::UdpSocket` calls and the raw
TUN driver used by the cellular HAL. It holds an up TUN unread, so local output
cannot progress. Dropping replies at a modem peer would not establish this
condition: the cellular worker could still drain local output.

One test caller seeds a packet into TUN, observes `POLLIN` without reading,
then fills the fixed UDP write pool. It requires `WouldBlock` on exhaustion
and empty receive, closes the socket with output pending, drains the packet
already handed to the device, and proves the cancelled queue is empty. It
rebinds the released port, exchanges an exact 48-byte payload with a raw IPv4/UDP
echo peer, closes the drained TUN and reacquires it. Each measured
send, receive and pending-output close must return within 100 ms in this isolated
workload. This is an observed progress bound, not a worst-case scheduler guarantee.

There is no worker or runtime dependency. C exposes only target-header TUN
configuration and a zero-timeout readiness observation; Rust owns descriptor
lifetime, packet checks and waits. The runner compares queue capacity with the
resolved fixed pool, requires the exact socket ABI report, and reuses the
existing fresh-QEMU/NSH runner and external watchdog. Before boot, it also checks
the ELF and its sibling merged flash image against the normal build's
`binaries.sha256` receipt, including when the build has been moved for retention.

## Run

With the pinned ESP32-S3 tools on `PATH`:

```sh
cargo nxrs build --manifest-path tests/nuttx-std/udp-progress/Cargo.toml \
  --profile esp32s3-qemu-tracker \
  --target-c-source tests/nuttx-std/udp-progress/tun.c \
  --out target/udp-progress
python3 tests/nuttx-std/udp/check-abi.py --out target/udp-progress
python3 tests/nuttx-std/udp-progress/run.py \
  --image target/udp-progress/nuttx/nuttx \
  --output target/udp-progress/captures
python3 tests/nuttx-std/udp-progress/run.py --self-test
```

No modem model or hardware connection is needed. The existing tracker profile
supplies its ordinary native network configuration; this fixture does not invoke
the production app or its modeled devices.

For the negative control, build the identical fixture from a recorded baseline
tree with the original `esp32s3-qemu-tracker` profile from `f546e271` (UDP write
buffering disabled). Do not bypass the candidate profile's required settings.
Run its socket ABI gate, then invoke the runner with `--expect-blocked-send`.
Success requires an external timeout after exactly the TUN-held/send-entry
markers. A panic, earlier timeout, failed setup or returned send fails the
control. The original runner's timeout/GDB evidence is retained separately from
`expected-block.json`.

This qualifies the shared native raw-TUN socket path on the selected architecture.
It does not qualify physical modem/UART scheduling, Wi-Fi address resolution,
IPv6, a UDP notifier/linger configuration, or product time synchronization.
The production clock and nonce prerequisites remain separate.

## Recorded progress and remaining gate

The source at `867100e151679d1caaf22b0f66703ea202a49b5f` passed this fixture on two fresh
ESP32-S3 QEMU boots. An otherwise identical baseline restored only the two
network profile files from `f546e271`. The original unbuffered configuration
reached the measured send with TUN already full, then exceeded the runner's
60-second external watchdog. The buffered configuration passed queue exhaustion,
empty receive, queued-output cancellation, port reuse, the distinct recovery
exchange and drained TUN release/reacquisition.

| Fresh boot | Maximum send | Empty receive | Maximum close |
| --- | ---: | ---: | ---: |
| 1 | 1,000 µs | 0 µs | 0 µs |
| 2 | 0 µs | 1,000 µs | 1,000 µs |

The clock resolution is 1 ms. A recorded zero does not establish zero duration.
These observations meet the fixture's 100 ms call limit under this workload.
The negative GDB capture shows the current CPU idle, not the blocked sender's
stack. `NET_ARP_SEND` stayed enabled in both builds, so the successful test
exercised raw TUN's actual bypass of ARP waiting.

Both builds passed the normal std ABI gate (134 compatible observations and the
existing unsupported raw `SIG_IGN` observation) and all 43 socket observations.
Host checks passed: the 91-package architecture audit, 40 architecture tests,
31 HAL-boundary tests, 25 profile tests, eight transcript rejection controls and
six image-identity rejection controls. Independent verification rehashed all
140 frozen artifacts and checked each source manifest against its Git tree.

### Fixture footprint

| Measurement | Unbuffered | Buffered | Change |
| --- | ---: | ---: | ---: |
| Allocated flash | 248,068 B | 249,064 B | +996 B |
| Resident RAM | 72,548 B | 72,916 B | +368 B |
| Firmware image (`nuttx.bin`) | 289,444 B | 289,460 B | +16 B |

Resident RAM includes allocated IRAM code and static data/BSS. Image padding
absorbs much of the linked flash difference. This measures the isolated fixture;
it does not establish the complete Motion Tracker increment, runtime heap, or
stack high-water usage.

**The full product footprint and durable raw-evidence publication are pending.**
The workspace became unavailable while the matched Motion Tracker baseline was
compiling its existing trace-only std configuration. No completed product pair
was obtained. The raw images, full receipts and captures had been verified but
had not been uploaded to this repository. The
[progress record](results/progress.json) preserves exact identities and results
already observed; it is not a substitute for the raw artifacts.

Keep this slice in draft until the normal `m5stack-cores3-stamp-catm` release
comparison is complete, its whole-image cost is attributed, and the target
evidence is recoverable. Use the same checkout path, output path, toolchain and
release settings for both variants. Recover and verify the recorded raw hashes
or rerun the fixture if the interrupted workspace cannot be restored. Both ROM
captures retained their existing image-hash warning; secure-boot qualification
is outside this test.
