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
  --profile esp32s3-qemu-tracker --size-optimized \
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

## Completed qualification

The [fresh result record](results/qualification.json) completes the interrupted
product-footprint and recoverable-evidence gates for #503. The
[raw evidence bundle](results/qualification-parts/) retains all four final ELFs,
firmware images, maps, complete normal build receipts, raw native/Rust ABI
objects and values, source manifests, build logs and target captures. Its
relative `SHA256SUMS` covers every retained file. The archive is stored in four
checksummed parts; concatenating them in order restores the exact verified
archive.

Measured source is `867100e151679d1caaf22b0f66703ea202a49b5f`, tree
`a09cd79ff1ea752b98c6711660e28bcee9ec166a`. The baseline restores only
`platform/cores3/profiles/stamp-catm.conf` and
`tests/profiles/esp32s3-qemu-tracker.toml` from `f546e271`, producing tree
`6acc1aff6029dc3fe17af77f6cf4233a6367492f`. Both pairs use the same checkout,
per-consumer output path, command, environment, compiled frontend and capture
driver. Their 273 build inputs, SDK inputs, Rust package/target/feature graph,
standard-library patches and release settings match. Only the intended profile
and native UDP configuration differ. Each build's 3,234-entry source manifest
matches its recorded Git tree before and after compilation.

The fixture command above explicitly passes `--size-optimized`. The frontend
otherwise disables LTO even though this fixture's Cargo manifest requests it.
The earlier README omitted that flag. Motion Tracker already selects size
optimization and trace-only backtrace through its product profile; both remain
enabled in this comparison.

### Full Motion Tracker release footprint

Build the unchanged real product with:

```sh
cargo nxrs fetch tls
cargo nxrs build --app motion-tracker --profile m5stack-cores3-stamp-catm \
  --out target/udp-product
```

Use that same command and output path for the baseline and candidate. Retain
one completed build before rebuilding the other; ordinary rebuilds replace the
output's success evidence.

| Measurement | Unbuffered product | Buffered product | Change |
| --- | ---: | ---: | ---: |
| Allocated flash | 822,540 B | 823,440 B | **+900 B** |
| Resident static RAM | 160,172 B | 160,524 B | **+352 B** |
| Firmware image (`nuttx.bin`) | 938,552 B | 938,552 B | **0 B** |

Allocated flash counts load-bearing ELF sections, excluding ESP dummy aliases.
Resident RAM includes physical IRAM code, data, BSS, noinit and RTC allocations
once. Heap and stack high-water usage are not measured. The unchanged image-file
length reflects existing alignment space: text still begins at physical offset
`0x20000` and rodata at `0xd0000`. The added content consumes part of that space.

Every allocated physical section reconciles exactly to final input objects and
linker fill. The complete RAM increment is:

| Native storage change | Bytes |
| --- | ---: |
| Eight existing UDP connection records, 16 B each | +128 |
| One fixed UDP write-head record | +144 |
| Fixed-pool metadata | +92 |
| Less initialized-data alignment padding | −12 |
| **Total** | **+352** |

The write-head record includes NuttX's 128-byte generic destination address
storage. Its payload uses an existing I/O buffer. TCP's write pool, shared I/O
buffers, chain pool and device-callback pool are unchanged; dynamic UDP write
pool growth remains disabled.

Flash grows by 820 B in code/literals, including alignment, and 80 B in
initialized data. More precisely: native instructions +828 B, native literals
+16 B, existing application literals −44 B, text fill +20 B, UDP pool metadata
+92 B, and data fill −12 B. Read-only constant data does not grow. Both Rust
input ELFs are byte-identical across the pair; the application literal reduction
occurs in the final link. The bundle includes the complete object-qualified map
comparison, which keeps TCP and UDP's duplicate local symbol names separate.

### Fresh target witness and fixture footprint

The original configuration reaches exactly the TUN-held/send-entry markers and
then exceeds the runner's 60-second external watchdog. The buffered image passes
on two fresh ESP32-S3 QEMU boots, including fixed-pool exhaustion, empty receive,
queued-output close, same-port reuse, distinct recovery payload and drained TUN
release/reacquisition.

| Fresh boot | Maximum send | Empty receive | Maximum close |
| --- | ---: | ---: | ---: |
| 1 | 1,000 µs | 0 µs | 1,000 µs |
| 2 | 0 µs | 0 µs | 1,000 µs |

The clock resolution is 1 ms; zero does not establish zero duration. These are
observations under the isolated workload against a 100 ms call limit.
`NET_ARP_SEND` remains enabled, exercising raw TUN's route-specific bypass.

| Measurement | Unbuffered fixture | Buffered fixture | Change |
| --- | ---: | ---: | ---: |
| Allocated flash | 248,052 B | 249,048 B | +996 B |
| Resident static RAM | 72,548 B | 72,916 B | +368 B |
| Firmware image (`nuttx.bin`) | 289,428 B | 289,444 B | +16 B |

The fixture and product have different linked callers, debug settings and
alignment. Use the full product pair for Motion Tracker's cost. The historical
[progress record](results/progress.json) is preserved unchanged: its original raw
artifacts were unavailable, so this continuation creates new evidence and image
hashes rather than reconstructing them.

All four normal builds pass 134 compatible standard ABI observations plus the
known unsupported raw `SIG_IGN` observation, and all 43 socket observations.
Independent verification replays the raw object sections and binary values
against those reports, rehashes the retained artifacts, checks source trees and
normal receipts, derives footprint directly from the actual ELFs, and replays
the captured transcripts. Host checks pass: 91-package architecture audit,
40 architecture tests, 31 HAL-boundary tests, 25 profile tests, eight transcript
and six image-identity rejection controls, plus the socket ABI rejection controls.

### Verify or rerun the retained images

From the repository root, with the pinned tools on `PATH`:

```sh
(cd tests/nuttx-std/udp-progress/results/qualification-parts && sha256sum -c SHA256SUMS)
mkdir -p target/udp-retained
cat tests/nuttx-std/udp-progress/results/qualification-parts/part-* \
  > target/qualification.tar.xz
(cd target && sha256sum -c ../tests/nuttx-std/udp-progress/results/qualification.sha256)
tar -xJf target/qualification.tar.xz -C target/udp-retained
(cd target/udp-retained && sha256sum -c SHA256SUMS)
python3 tests/nuttx-std/udp-progress/run.py \
  --image target/udp-retained/fixture-candidate/firmware/nuttx/nuttx \
  --output target/udp-replay/candidate
python3 tests/nuttx-std/udp-progress/run.py \
  --image target/udp-retained/fixture-baseline/firmware/nuttx/nuttx \
  --output target/udp-replay/baseline --expect-blocked-send
```

The bundle checksum and full inventory are in `results/qualification.json`.
The [delivery replay](results/archive-replay/verification.json) rehashes all
357 extracted files and records two additional successful fresh boots of the
retained candidate image.
Replays write to a separate directory, preserving the original captures. Raw
build receipts retain their original absolute paths for provenance; the runner
verifies the retained sibling image/configuration by content after relocation.
Compiler/emulator installation remains a prerequisite, not part of the bundle.

## Remaining scope

This completes the isolated raw-TUN progress witness and full product size
comparison. Physical modem/UART scheduling, shared BLE/TLS contention, Wi-Fi,
IPv6, unread-TUN teardown and product time synchronization remain separate work.
TUN is drained before release. The fresh negative control records the missing
optional GDB diagnostic and makes no blocked-thread stack claim. ROM image-hash
warnings remain; secure boot is not qualified by these runs.

Continue #490 with CoreS3 clock-control qualification, a reusable admitted nonce
source, and source lifecycle/refresh policy in the existing `tracker-links`
owner. GNSS time admission and actual RTC/deep-sleep integration remain open.
