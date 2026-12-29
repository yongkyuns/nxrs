# Nordic signed boot qualification

Can the nRF5340 application core link a signed loader and application, and how
much space would an update require? This build-only test exercises the pinned
NuttX MCUboot port and checks signed artifacts. MCUboot's host simulator tests
interrupted swaps and rollback independently. No device is programmed.

## Results

The native nRF5340 DK loader uses TinyCrypt ECDSA P-256, primary signature
validation, scratch-based swap and a fresh test-only public key. GNU Arm
14.3.Rel1 linked both configurations on macOS. The application uses NuttX's
existing `mcuboot_app_cpuapp` examples, including trailer confirmation, so the
figures isolate boot support from wearable workloads.

| Artifact | Flash payload | Static SRAM |
| --- | ---: | ---: |
| MCUboot loader | 62,112 B | 10,244 B |
| NuttX example application | 102,716 B | 6,224 B |
| Signed example update, including header and TLVs | 103,391 B | — |

The ELF `.text` of the application starts at `0x18200`, after the 512-byte
header. The factory image is padded and confirmed. The unpadded update and
factory image both verify against the same independent public root. A wrong
root and a modified payload fail verification. The linker figures exclude
runtime stacks and heap high-water.

The example uses this explicit **qualification layout** within 1 MiB internal
flash. Each slot has 114 sectors of 4 KiB and a minimum write size of four bytes.

| Region | Start | Size |
| --- | ---: | ---: |
| Loader | `0x00000` | 96 KiB |
| Primary | `0x18000` | 456 KiB |
| Secondary | `0x8a000` | 456 KiB |
| Scratch | `0xfc000` | 16 KiB |

Both nRF52840 flash models in the pinned MCUboot simulator passed the nine
cases in [the test](../../host/mcuboot_nordic_swap.rs), including interruption
at every modeled swap/revert operation, status write failures, confirmation
and rejection of a bad signature. The separate hardware-counter model tests
also pass. These models have their own flash layouts and do not execute the
nRF5340 NVMC or the NuttX boot handoff.

## Reproduce

The Nordic CI driver job runs `bash tests/nuttx-std/nordic-boot/qualify.sh <output>`
with the pinned source revisions and a disposable signing key. The script
retains the native build and independent simulator test results. Its five-interruption
case uses a fixed seed (`0x4e585253`) in the disposable simulator checkout
so the same reset schedule can be reproduced. It never
programs a device.


Use disposable archives of NuttX `4268617f28ad0ed7e900a081ea1b33c9347458b3`
and NuttX Apps `3c772ea35b9245972e18999828f7b533e6fc57cc` named `nuttx` and
`apps` in the same directory. Apply the declared upstream series with
`tools/apply-nuttx-patches.py --source <archive> --revision <revision>
--component <nuttx or nuttx-apps> --record <json>` from NXRS. Use the same
Arm compiler and Kconfig tools as `cargo nxrs build`.

Download the pinned MCUboot archive
`6d3b3d2c38ab20c242e5b9abb04d050086383eb2.tar.gz` (SHA-256
`37e0d9c9d90abf2b65c49b93401e1b4d44805295d9f5788bca83526864aeaa5b`)
from MCUboot's repository. Place the archive in `apps/boot/mcuboot`, extract
it as `apps/boot/mcuboot/mcuboot`, apply the `mcuboot` component's declared
patch series to that extracted archive, and touch the directory after the
archive. Reprepare that source after a native `make distclean`, which removes
SDK build inputs. Keep the private test key and all output outside the source
repository.

With `imgtool` 2.4.0 from `tools/mcuboot-requirements.txt`, create a disposable
key pair and the loader's explicit public-key source from the public key only.
Run the following from the directory containing `nuttx` and `apps`.

```sh
umask 077
imgtool keygen -t ecdsa-p256 -k test-key.pem
imgtool getpub -k test-key.pem -e pem > test-root.pem
imgtool getpub -k test-root.pem -e lang-c > apps/boot/mcuboot/mcuboot_public_key.c
cat >> apps/boot/mcuboot/mcuboot_public_key.c <<'C'
#include <bootutil/sign_key.h>
const struct bootutil_key bootutil_keys[] = {{ecdsa_pub_key, &ecdsa_pub_key_len}};
const int bootutil_key_cnt = 1;
C
```

Configure the native loader, then build it. Save `.config`, `nuttx`,
`nuttx.bin` and `nuttx.map`. The loader config enables late board initialization
and ECDSA verification; its Makefile fails if the public-key source is absent.

```sh
cd nuttx
bash tools/configure.sh -l nrf5340-dk:mcuboot_loader_cpuapp
kconfig-tweak --file .config --enable MCUBOOT_SIGN_EC256 --set-val INIT_STACKSIZE 8192
```

Use the same geometry in both the loader and application configurations.

```sh
kconfig-tweak --file .config \
    --set-str MCUBOOT_VERSION 6d3b3d2c38ab20c242e5b9abb04d050086383eb2 \
    --set-val MCUBOOT_MAX_IMG_SECTORS 114 \
    --set-val NRF53_OTA_PRIMARY_SLOT_OFFSET 0x18000 \
    --set-val NRF53_OTA_SECONDARY_SLOT_OFFSET 0x8a000 \
    --set-val NRF53_OTA_SLOT_SIZE 0x72000 \
    --set-val NRF53_OTA_SCRATCH_OFFSET 0xfc000 \
    --set-val NRF53_OTA_SCRATCH_SIZE 0x4000
make olddefconfig KCONFIG_OLDDEFCONFIG=olddefconfig
make -j3
arm-none-eabi-size nuttx
arm-none-eabi-nm --defined-only nuttx | grep -E 'bootutil_verify_sig|bootutil_keys|uECC_verify|boot_go'
```

For the application, clean and reprepare the source, configure
`nrf5340-dk:mcuboot_app_cpuapp`, enable `BOOT_MCUBOOT`, repeat the geometry and
build commands, then verify the effective config and ELF section addresses.
Sign the resulting application `nuttx.bin` using the same test key and verify
against its public root.

```sh
imgtool sign -k ../test-key.pem -v 2.0.0 -s 2 -H 512 --pad-header \
    -S 466944 --align 4 --max-align 8 --max-sectors 114 nuttx.bin update.bin
imgtool verify -k ../test-root.pem update.bin
```

For the independent recovery tests, use a clean checkout of the exact MCUboot
revision with its pinned `ext/mbedtls` submodule. Copy
`tests/host/mcuboot_nordic_swap.rs` into `sim/examples/nordic_swap.rs`, then run
from that SDK's root.

```sh
cargo run --release --features sig-ecdsa,validate-primary-slot --example nordic_swap
cargo test --release --features sig-ecdsa,validate-primary-slot,hw-rollback-protection --test core hw_prot_
```

## Product admission

The 456 KiB slots leave room for the linked offline voice reference image
(204,896 B), but the separate authenticated BLE/TLS fixture already needs
482,420 B before header or trailer. The full connected products need an
assessed slot and app/network-core compatibility strategy. The current native
internal-flash driver also uses unbounded READY polling, and enabling its MTD
byte-write option conflicts with the current block-only external NVS profile.
The [Nordic NVMC specification](https://docs.nordicsemi.com/r/bundle/ps_nrf5340/page/nvmc.html?section=topic)
reports up to 87.5 ms page erase with HFXO and instruction-fetch stalls during internal
flash operations. An update must respect active acquisition and storage
lifetimes. The build-only layout is therefore intentionally separate from the
product profiles and the existing ESP32-S3 signing frontend.

Hardware entropy, product image class, protected root/counter custody,
write/erase and reset behavior, application/network image pairing, and actual
boot handoff remain qualification items. This fixture changes neither UICR
nor debug access. See [the security requirements](../../../docs/security.md)
for the product release gates.
