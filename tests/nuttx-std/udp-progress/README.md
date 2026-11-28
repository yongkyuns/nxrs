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
