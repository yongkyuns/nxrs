#!/usr/bin/env bash
# Reproduce the existing nRF5340 signed boot build and independent swap tests.
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd)
out=$(python3 -c 'import os,sys; print(os.path.abspath(sys.argv[1]))' "${1:?output directory}")
mkdir -p "$out"
work=$(mktemp -d "${TMPDIR:-/tmp}/nxrs-nordic-boot.XXXXXX")
trap 'rm -rf "$work"' EXIT
umask 077
revision=6d3b3d2c38ab20c242e5b9abb04d050086383eb2
archive="$work/$revision.tar.gz"
curl --proto '=https' -fsSL --retry 3 "https://github.com/mcu-tools/mcuboot/archive/$revision.tar.gz" -o "$archive"
python3 - "$archive" <<'PY'
import hashlib
from pathlib import Path
import sys
assert hashlib.sha256(Path(sys.argv[1]).read_bytes()).hexdigest() == "37e0d9c9d90abf2b65c49b93401e1b4d44805295d9f5788bca83526864aeaa5b"
PY

imgtool keygen -k "$work/key.pem" -t ecdsa-p256
imgtool getpub -k "$work/key.pem" -e pem > "$out/root.pem"

prepare() {
  local component path sha
  for component in nuttx nuttx-apps; do
    path="$component"
    [[ "$component" != nuttx-apps ]] || path=apps
    sha=$(git -C "$root" rev-parse "HEAD:external/$component")
    mkdir -p "$work/$path"
    git -C "$root/external/$component" archive "$sha" | tar -x -C "$work/$path"
    python3 "$root/tools/apply-nuttx-patches.py" --source "$work/$path" --revision "$sha" \
      --component "$component" --record "$out/$component.json"
  done
  local boot="$work/apps/boot/mcuboot"
  cp "$archive" "$boot/"
  mkdir "$boot/mcuboot"
  tar -xzf "$archive" -C "$boot/mcuboot" --strip-components=1
  python3 "$root/tools/apply-nuttx-patches.py" --source "$boot/mcuboot" \
    --revision "$revision" --component mcuboot --record "$out/mcuboot.json"
  touch "$boot/mcuboot"
  imgtool getpub -k "$work/key.pem" -e lang-c > "$boot/mcuboot_public_key.c"
  cat >> "$boot/mcuboot_public_key.c" <<'KEY'
#include <bootutil/bootutil.h>
#include <bootutil/sign_key.h>
const struct bootutil_key bootutil_keys[] = {{ecdsa_pub_key, &ecdsa_pub_key_len}};
const int bootutil_key_cnt = 1;
KEY
}

build_image() {
  local role=$1
  (
    cd "$work/nuttx"
    bash tools/configure.sh -l "nrf5340-dk:mcuboot_${role}_cpuapp"
    python3 - "$role" "$revision" <<'PY'
from pathlib import Path
import sys
role, rev = sys.argv[1:]
values = {
    "BOOT_MCUBOOT": "y",
    "MCUBOOT_VERSION": f'"{rev}"',
    "MCUBOOT_MAX_IMG_SECTORS": "114",
    "NRF53_OTA_PRIMARY_SLOT_OFFSET": "0x18000",
    "NRF53_OTA_SECONDARY_SLOT_OFFSET": "0x8a000",
    "NRF53_OTA_SLOT_SIZE": "0x72000",
    "NRF53_OTA_SCRATCH_OFFSET": "0xfc000",
    "NRF53_OTA_SCRATCH_SIZE": "0x4000",
}
if role == "loader":
    values.update(MCUBOOT_SIGN_EC256="y", INIT_STACKSIZE="8192")
config = Path(".config")
lines = config.read_text().splitlines()
lines = [line for line in lines if not any(
    line.startswith(f"CONFIG_{key}=") or line == f"# CONFIG_{key} is not set"
    for key in values)]
lines.extend(f"CONFIG_{key}={value}" for key, value in values.items())
config.write_text("\n".join(lines) + "\n")
PY
    make olddefconfig KCONFIG_OLDDEFCONFIG=olddefconfig
    make -j4
    mkdir -p "$out/$role"
    cp .config "$out/$role/effective.config"
    cp nuttx nuttx.bin nuttx.map "$out/$role/"
    arm-none-eabi-size nuttx
  )
}

prepare
build_image loader
arm-none-eabi-nm --defined-only "$out/loader/nuttx" > "$out/loader/symbols.txt"
for symbol in bootutil_verify_sig bootutil_keys uECC_verify boot_go; do
  grep -Eq "[[:space:]]$symbol$" "$out/loader/symbols.txt"
done
grep -qx 'CONFIG_MCUBOOT_SIGN_EC256=y' "$out/loader/effective.config"

rm -rf "$work/nuttx" "$work/apps"
prepare
build_image app
arm-none-eabi-objdump -h "$out/app/nuttx" > "$out/app/sections.txt"
awk '$2 == ".text" { if ($4 != "00018200") exit 1; found=1 } END { if (!found) exit 1 }' "$out/app/sections.txt"
imgtool sign -k "$work/key.pem" -v 2.0.0 -s 2 -H 512 --pad-header \
  -S 466944 --align 4 --max-align 8 --max-sectors 114 "$out/app/nuttx.bin" "$out/update.bin"
imgtool verify -k "$out/root.pem" "$out/update.bin"

git init -q "$work/simulator"
git -C "$work/simulator" fetch --depth 1 https://github.com/mcu-tools/mcuboot.git "$revision"
git -C "$work/simulator" checkout -q --detach FETCH_HEAD
git -C "$work/simulator" submodule update --init --depth 1 ext/mbedtls
# Keep the independent simulator's five-interruption scenario reproducible.
# Only the test scheduler uses this seed; the boot implementation is untouched.
python3 - "$work/simulator/sim/src/image.rs" <<'PYSEED'
from pathlib import Path
import sys
path = Path(sys.argv[1])
source = path.read_text()
old = "let mut rng = rand::thread_rng();"
assert source.count(old) == 1, "pinned simulator random-interruption source changed"
path.write_text(source.replace(old, "let mut rng = SmallRng::seed_from_u64(0x4e585253);"))
PYSEED
echo "Nordic swap interruption seed: 0x4e585253"
mkdir -p "$work/simulator/sim/examples"
cp "$root/tests/host/mcuboot_nordic_swap.rs" "$work/simulator/sim/examples/nordic_swap.rs"
(
  cd "$work/simulator"
  cargo run --release --features sig-ecdsa,validate-primary-slot --example nordic_swap
  cargo test --release --features sig-ecdsa,validate-primary-slot,hw-rollback-protection --test core hw_prot_
)
echo "PASS Nordic signed loader/application and independent swap/revert models"
