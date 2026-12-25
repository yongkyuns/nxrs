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

## Hardware qualification still needed

- Boot both images with unique device identity and proper GPIO ownership.
- Verify IPC readiness, bounded network-core startup, restart and shutdown.
  The pinned BSP uses a fixed app-core startup delay and repeated timed waits
  for shared memory on the network core.
- Verify BLE discovery, connections, GATT data, pairing, resource pressure
  and power on the actual hardware. Integrate the existing portable BLE HAL
  only after its native Bluetooth contract has passed this qualification.

These are native link tests. No Nordic hardware has run these images. Keep
the ordinary app-core NXRS profile independent of this controller test.
