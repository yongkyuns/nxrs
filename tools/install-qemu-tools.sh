#!/usr/bin/env bash
# Reproducible compiler + emulator bundle, isolated from espup.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOOLS="$ROOT/target/qemu-tools"
case "$(uname -s):$(uname -m)" in
  Linux:x86_64)
    native_host=x86_64-unknown-linux-gnu
    asset_host=x86_64-linux-gnu
    qemu_digest=fbc3bffa9fa71192847969a627a584aabe2e86d85bed4902a096ff06c2b8a815
    gcc_digest=085098d02d56c7b2c8942ccb3c934b610adb57aa5b687e3fc1fc4e26b8f2fe40
    rust_digest=5a9fad3e2f842dd72719e47e38d58d76dfb8e26074c641083e02d7f66a340a0c
    checksum=(sha256sum)
    ;;
  Darwin:arm64)
    native_host=aarch64-apple-darwin
    asset_host=$native_host
    qemu_digest=35d0b68908c90697f997543e0c604d4462b46abff7c4bcb07ba513dcc300c792
    gcc_digest=0da96eb709a16cb5fd09bbf4ef573b27c4896a8a626208bfccdb267b6833756a
    rust_digest=8f4f6b50d9988141e70eb709f1fe55566b885f1dd0ab90f4aff313410322c5b3
    checksum=(shasum -a 256)
    make_bin="$(brew --prefix make)/libexec/gnubin"
    sed_bin="$(brew --prefix gnu-sed)/libexec/gnubin"
    [[ -x "$make_bin/make" && -x "$sed_bin/sed" ]] || {
      echo 'Install GNU make and sed with brew install make gnu-sed' >&2
      exit 1
    }
    ;;
  *)
    echo 'Linux x86_64 (including WSL2) or Apple Silicon macOS required' >&2
    exit 1
    ;;
esac
mkdir -p "$TOOLS"
fetch_verified() {
  local file=$1 url=$2 digest=$3
  if [[ ! -f "$file" ]] || ! echo "$digest  $file" | "${checksum[@]}" --check --status; then
    curl --fail --location --retry 3 "$url" -o "$file.tmp"
    echo "$digest  $file.tmp" | "${checksum[@]}" --check
    mv "$file.tmp" "$file"
  fi
  # Check cached input too; never trust a cache hit as download verification.
  echo "$digest  $file" | "${checksum[@]}" --check
}
fetch_unpack() {
  local name=$1
  local archive="$TOOLS/$name.tar.xz"
  fetch_verified "$archive" "$2" "$3"
  rm -rf "$TOOLS/$name"
  mkdir -p "$TOOLS/$name"
  tar -xJf "$archive" -C "$TOOLS/$name"
}
fetch_unpack qemu \
  "https://github.com/espressif/qemu/releases/download/esp-develop-9.2.2-20261109/qemu-xtensa-softmmu-esp_develop_9.2.2_20261109-$asset_host.tar.xz" \
  "$qemu_digest"
fetch_unpack gcc \
  "https://github.com/espressif/crosstool-NG/releases/download/esp-16.2.0_20261109/xtensa-esp-elf-16.2.0_20261109-$asset_host.tar.xz" \
  "$gcc_digest"
fetch_unpack rust \
  "https://github.com/esp-rs/rust-build/releases/download/v1.100.0.0/rust-1.100.0.0-$native_host.tar.xz" \
  "$rust_digest"
fetch_unpack rust-src \
  https://github.com/esp-rs/rust-build/releases/download/v1.100.0.0/rust-src-1.100.0.0.tar.xz \
  bec4a2e7d914c237391f9dda1f530975d92fda6fb15b3c7ccc3053cb116f9d4e
# Use the distribution installer: rustc and host rust-std are SEPARATE
# components in this archive. Pointing RUSTC into just rustc/ cannot build
# Cargo build scripts, even though the target application is no_std.
INSTALLER=$(find "$TOOLS/rust" -maxdepth 2 -name install.sh -print -quit)
[[ -f "$INSTALLER" ]]
RUST_ROOT="$TOOLS/rust-installed"
rm -rf "$RUST_ROOT"
bash "$INSTALLER" --prefix="$RUST_ROOT" --disable-ldconfig \
  --components="rustc,rust-std-$native_host"
RUSTC_PATH="$RUST_ROOT/bin/rustc"
GCC_PATH=$(find "$TOOLS/gcc" -path '*/bin/xtensa-esp-elf-gcc' -print -quit)
QEMU_PATH=$(find "$TOOLS/qemu" -path '*/bin/qemu-system-xtensa' -type f -print -quit)
CORE_MANIFEST=$(find "$TOOLS/rust-src" -path '*/library/core/Cargo.toml' -print -quit)
[[ -x "$RUSTC_PATH" && -x "$GCC_PATH" && -x "$QEMU_PATH" && -f "$CORE_MANIFEST" ]]
LIBRARY=$(dirname "$(dirname "$CORE_MANIFEST")")
mkdir -p "$RUST_ROOT/lib/rustlib/src/rust"
ln -sfn "$LIBRARY" "$RUST_ROOT/lib/rustlib/src/rust/library"
if [[ $native_host == aarch64-apple-darwin ]]; then
  # NuttX generates a ROMFS image during its ordinary build.
  fetch_verified "$TOOLS/genromfs.c" \
    https://raw.githubusercontent.com/chexum/genromfs/e4225b49a7be0ae9d39e98f2175dd674c0d6b1ea/genromfs.c \
    762237a92ed452b3dd0838a4e98efcb141efdc22388ca40be493173b651e4702
  mkdir -p "$TOOLS/bin"
  cc -O2 '-DVERSION="0.5.7"' "$TOOLS/genromfs.c" -o "$TOOLS/bin/genromfs"
fi
# Cargo is the separately pinned upstream 1.100.0; only rustc/rust-src use the
# Xtensa fork. No floating espup installer or global toolchain replacement.
{
  printf 'export RUSTUP_TOOLCHAIN=1.100.0\n'
  printf 'export RUSTC=%q\n' "$RUSTC_PATH"
  printf 'export RUSTDOC=%q\n' "$RUST_ROOT/bin/rustdoc"
  printf 'export PATH=%q:%q:"$PATH"\n' "$(dirname "$GCC_PATH")" "$(dirname "$QEMU_PATH")"
  if [[ $native_host == aarch64-apple-darwin ]]; then
    printf 'export NXRS_ESP32S3_NATIVE_TOOLS=1\n'
    printf 'export PATH=%q:%q:%q:"$PATH"\n' "$make_bin" "$sed_bin" "$TOOLS/bin"
  fi
} > "$TOOLS/environment.sh"
source "$TOOLS/environment.sh"
"$RUSTC" --version --verbose
printf 'fn main() {}\n' | "$RUSTC" --crate-name nxrs_host_probe - -o "$TOOLS/host-probe"
"$TOOLS/host-probe"
xtensa-esp32s3-elf-gcc --version
qemu-system-xtensa --version
qemu-system-xtensa -machine help | grep esp32s3
"${checksum[@]}" "$TOOLS/"*.tar.xz > "$TOOLS/downloads.sha256"
if [[ $native_host == aarch64-apple-darwin ]]; then
  "${checksum[@]}" "$TOOLS/genromfs.c" >> "$TOOLS/downloads.sha256"
fi
