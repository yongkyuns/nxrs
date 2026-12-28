# nRF5340 native Bluetooth controller link test

On the nRF5340, the application core can use the NuttX Bluetooth host while
the network core runs the Nordic radio controller. NuttX transfers HCI
commands and events over RPMsg using hardware inter-core IPC and 32 KiB of
shared application-core SRAM. This test builds both native NuttX images with
the pinned source and patch series. The application-core image runs NSH, so
the test does not require a second Rust standard library or a BLE HAL binding.

## Reproduce

From the NXRS root, initialize the pinned sources and use the ARM GNU
14.3 toolchain, GNU Make and Kconfig tools used by the normal
[NuttX build](../../../docs/build-system.md). Work in an isolated build copy.

```sh
git submodule update --init external/nuttx external/nuttx-apps
out=$(mktemp -d)
mkdir "$out/nuttx" "$out/apps"
nuttx_rev=$(git rev-parse HEAD:external/nuttx)
apps_rev=$(git rev-parse HEAD:external/nuttx-apps)
git -C external/nuttx archive "$nuttx_rev" | tar -xf - -C "$out/nuttx"
git -C external/nuttx-apps archive "$apps_rev" | tar -xf - -C "$out/apps"
python3 tools/apply-nuttx-patches.py --component nuttx --source "$out/nuttx" \
  --revision "$nuttx_rev" --record "$out/nuttx-patches.json"
python3 tools/apply-nuttx-patches.py --component nuttx-apps --source "$out/apps" \
  --revision "$apps_rev" --record "$out/apps-patches.json"

cd "$out/nuttx"
bash tools/configure.sh -l -a ../apps nrf5340-dk:rpmsghci_sdc_cpunet KCONFIG_OLDDEFCONFIG=olddefconfig
kconfig-tweak --file .config --set-val RAM_SIZE 65536 \
  --set-val NRF53_SDC_PUB_ADDR 0 --disable NRF53_SDC_FICR_STATIC_ADDR
make olddefconfig
make -j3 CROSSDEV=arm-none-eabi-
cp nuttx ../cpunet.elf
cp nuttx.bin ../cpunet.bin
cp .config ../cpunet.config

bash tools/configure.sh -E -l -a ../apps nrf5340-dk:rpmsghci_bt_cpuapp KCONFIG_OLDDEFCONFIG=olddefconfig
kconfig-tweak --file .config --set-val RAM_SIZE 491520
make olddefconfig
make -j3 CROSSDEV=arm-none-eabi-
cp nuttx ../cpuapp.elf
cp nuttx.bin ../cpuapp.bin
cp .config ../cpuapp.config
```

The network configuration replaces the upstream seed's one-byte-short RAM
size with 64 KiB and disables its example BLE address. The application
configuration sets `RAM_SIZE=491520` so the heap ends at `0x20078000`. This
must match the RPTUN linker reservation: the stock seed advertises 512 KiB
to `nrf53_allocateheap.c`, overlapping shared memory. Both configurations
use the native RPTUN transport and the paired `bthci` endpoint. NuttX
downloads OpenAMP 2025.10.0, libmetal 2025.10.0 and Nordic nrfxlib 2.3.0
as declared by the pinned Makefiles. The Nordic controller binary is
licensed for Nordic chips. Its license terms apply to the resulting
controller firmware.

## Link results

NuttX `4268617f28ad0ed7e900a081ea1b33c9347458b3`, apps
`3c772ea35b9245972e18999828f7b533e6fc57cc`, ARM GCC 14.3.1 (Mac),
December 2026. Both builds linked.

| Image | Binary | Private RAM through `.bss` | ABI |
| --- | ---: | ---: | --- |
| Network core | 223,392 / 262,144 B | 18,152 / 65,536 B | soft float |
| Application core | 216,476 / 1,048,576 B | 11,872 / 491,520 B | hard float |

Inspect the ELF with `arm-none-eabi-readelf -h -l`,
`arm-none-eabi-size -A` and `arm-none-eabi-nm`. The network image has
`nrf53_rptun_init`, `nrf53_rpmsghci_server_initialize`, `mpsl_init` and
`sdc_enable`, and starts at `0x01000000` in network flash. The application
image has `nrf53_rptun_init`, `rpmsghci_register` and
`bt_driver_register_with_id`; its `g_shmem` starts at `0x20078000`.
The `.shmem` section is 272 B. The full 32 KiB window is reserved for
runtime resource tables and message buffers. The RAM figures exclude stacks
and dynamic heap usage. The pinned native application host also reports a
message queue preallocation warning (8 configured messages versus 32 BLE
queue entries); this needs a measured resource budget before use.

## NXRS BLE host link test

The explicit `nrf5340-dk-ble` [test profile](../../profiles/nrf5340-dk-ble.toml)
uses the [shared BLE qualification overlay](../../../platform/nuttx/nrf53/nrf5340/profiles/ble.overlay.toml)
for the same native app-core host and RPTUN layout through the regular NXRS
firmware builder. It reserves 32 message queue nodes for the pinned host's
command and connection queues, uses one LPWORK thread and leaves network-core
GPIO permissions under app-core ownership. The ordinary nRF5340 profile is
unchanged. Build the existing portable GATT client fixture:

```sh
cargo nxrs nuttx-build --manifest-path tests/nuttx-std/ble/Cargo.toml \
  --app-package nxrs-std-ble --bin gatt-client --command gatt_client \
  --priority 100 --stack-size 8192 --target nrf5340_dk_ble \
  --out target/nrf5340-ble --size-optimized --trace-only-backtrace \
  --panic-immediate-abort
```

The image linked with 274,952 B of flash and 18,604 B of private static SRAM.
All 134 native ABI checks and the hard-float math check passed. The ELF
includes `gatt_client_main`, the existing scan and GATT adapters,
`rpmsghci_register`, and `nrf53_rptun_init`. No new BLE transport was needed.

Build either wearable with the same native BLE host and TLS provider:

```sh
cargo nxrs build --app smartwatch --profile nrf5340-dk-smartwatch-connected
cargo nxrs build --app voice-wearable --profile nrf5340-dk-voice-connected
```

The firmware builder also links the network-core controller from the same pinned
NuttX sources. Find it at `network-core/nuttx/nuttx.bin` inside the application
build output. `network-core.json` records its address (`0x01000000`), size,
SHA-256 and native-link-only qualification. The application and controller
images are covered by `binaries.sha256`.

The offline profiles remain the wearable defaults while hardware IPC startup,
radio identity, entropy and protected credential custody are unqualified.

The existing TLS endpoint also linked with pinned Mbed TLS 4.3.0 in a
temporary SDK-only test configuration using IPv4, TCP, loopback and socket
options. It used 482,420 B of flash and 22,220 B of private static SRAM.
The [connected wearable link measurements](../../rtos-characterization/WEARABLE-RESULTS.md#connected-product-link-cost)
include the actual watch and voice product code. The effective chip selection
has no qualified nRF53 entropy source, and the
linked TLS admission function returns false. The pinned app-core BSP exposes
no CryptoCell entropy driver or hardware `/dev/random`. The app-core default
software `/dev/urandom` source is unsuitable for TLS. CryptoCell 312 is the
application-core hardware entropy candidate described in the
[Nordic specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/cryptocell.html).
Keep TLS unbound until a bounded, verified hardware entropy source is
available. The temporary SDK test configuration is intentionally excluded
from the supported profile inventory.

## RPMsg HCI reply ownership

The stock HCI proxies read a transmit buffer after transferring its ownership
to OpenAMP. The native patch keeps the result in a caller-owned record and
matches the echoed command and token. Four pending slots per endpoint bound
admission (`-EBUSY` when full); unbind closes admission and wakes pending
waiters. The shared helper validates the buffer capacity before copying and the
receive callbacks consume malformed envelopes without violating OpenAMP's RX
buffer contract.

The host test runs the stock and patched request paths with immediate transmit
buffer reuse, nested requests, delayed or duplicate acknowledgments, send
failure, cancellation and small buffers:

```sh
python3 tests/nuttx-std/test-patches.py PatchSeriesTests.test_rpmsghci_reply_ownership
```

The stock path returns the overwritten status; the patched path returns the
peer's result. The HCI proxy now waits for the actual name-service binding
(up to 3 s at startup). An absolute 2 s request deadline covers TX credit and
reply delivery. Under TX pressure it uses the native credit notification,
including local buffer return. Recursive HCI requests wait on RX events, so a
TX credit returned before the ACK cannot strand the RX worker.

## Native RPTUN startup and reconnect test

Two NuttX SIM processes run the production RPMsg HCI client and server through
the native VirtIO transport. A test-only controller implements `bt_driver_s`.
The client checks missing and delayed bind, nested receive and timeout, stale
ACK rejection, TX-buffer exhaustion and return, and 100 close/open
cycles. The normal BLE host and physical radio are outside this fixture.

On arm64 macOS, use the existing NuttX SIM dependencies (`kconfiglib==14.1.0`,
`lief==0.17.6`) and build the two roles with one qualification profile:

```sh
cargo nxrs nuttx-build --manifest-path app/std-demo/Cargo.toml \
  --app-package nxrs-std-demo --bin std-demo --command std_demo \
  --priority 100 --stack-size 65536 --target nuttx_sim_rpmsghci \
  --target-c-source tests/nuttx-std/nordic-rptun/sim_hci.c \
  --kconfig-enable SIM_RPMSG_MASTER --kconfig-enable DRIVERS_VIRTIO_RNG \
  --kconfig-enable DRIVERS_VIRTIO_RPMSG --out target/rpmsghci/client
cargo nxrs nuttx-build --manifest-path app/std-demo/Cargo.toml \
  --app-package nxrs-std-demo --bin std-demo --command std_demo \
  --priority 100 --stack-size 65536 --target nuttx_sim_rpmsghci \
  --target-c-source tests/nuttx-std/nordic-rptun/sim_hci.c \
  --kconfig-disable SIM_RPMSG_MASTER --kconfig-enable DRIVERS_VHOST_RNG \
  --kconfig-enable DRIVERS_VHOST_RPMSG --out target/rpmsghci/controller
python3 tests/nuttx-std/nordic-rptun/sim_hci.py \
  target/rpmsghci/client/nuttx/nuttx target/rpmsghci/controller/nuttx/nuttx
```

On Apple Silicon, both native SIM images passed 142 ABI checks and the target
math check. The run passed delayed binding, recursive timeout, late ACK
rejection, TX-credit exhaustion and recovery, and 100 close/open cycles.
The credit test identifies the returned local buffer by address, so a late
remote credit cannot be mistaken for a local release. The VirtIO-lite provider also compiled with the native SIM headers.

The SIM board has its own shared-memory startup. Its POSIX allocator now
sizes a region once and reuses a matching extent (page-rounded on macOS).
`PatchSeriesTests.test_sim_shared_memory_reopen` checks separate and
concurrent openers. The SIM board does not model the nRF5340 IPC registers
or reset timing.

## Nordic startup ordering

For the nRF5340 RPTUN profile the native BSP keeps the network core off while
preparing the shared resource table. It publishes the shared base after the
complete table and barriers, then releases the core through RPTUN start. The
network core rejects an unavailable table instead of polling. Callback
registration wakes the RX worker to handle early notifications. Retirement
closes callback admission and waits for the active dispatch using the existing
RPTUN command deadline; a failed retirement retains the owner for retry.

The native-source model exercises app and network core branches, worker
creation failure, resource publication and release ordering, early RX wake,
concurrent callback retirement, timeout and retry:

```sh
python3 tests/nuttx-std/test-patches.py PatchSeriesTests.test_nrf53_rptun_start_order
```

The connected voice build linked both cores with 391,068 B of application
flash, 29,040 B of private static SRAM and a 225,336 B controller image. The
Rust application core passed 142 ABI checks and its math check; the C
controller passed its native link. Three successive two-process
SIM runs passed the HCI tests, including 300 total close/open cycles.

## Controller restart

The same SIM runner now terminates and restarts the emulated controller once
while the application core waits for an exhausted TX credit, and again while
an HCI command awaits its acknowledgment. Before the retirement fix, the
first case asserted in OpenAMP while trying to send a name-service destroy
message with no available credit. Both interrupted operations now return
`-ENOTCONN`, and the client opens the new endpoint and exchanges a command.

RPTUN serializes lifecycle operations and closes admission before waiting for
HCI users and the existing RX worker. A failed retirement retains the link
for retry. Endpoint cleanup during full link reset is local; the normal
bus-managed removal behavior is preserved. The source model also tests
retirement timeout and retry after a held operation releases the link.
No additional runtime workers are required.

The test exercises the actual native RPTUN, VirtIO and HCI proxies with an
emulated controller. Recovery of the full Bluetooth host and GATT sessions
across a network-core reset, actual IPC timing and non-RPTUN removal remain
outside this qualification.

## Hardware qualification still needed

- Boot both images with unique device identity and proper GPIO ownership.
- Verify IPC readiness, bounded network-core startup, restart and shutdown.
  The native resource-table publication and callback lifecycle are modeled.
  Forceoff completion and warm reset timing need physical measurements.
- Verify BLE discovery, connections, GATT data, pairing, resource pressure
  and power on the actual hardware. Integrate the existing portable BLE HAL
  only after its native Bluetooth contract has passed this qualification.

These are native link tests. No Nordic hardware has run these images. Keep
the ordinary app-core NXRS profile independent of this controller test.
