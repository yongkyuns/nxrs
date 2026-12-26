#!/usr/bin/env bash
set -euo pipefail
study_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)
study_case=${1:-none}
study_out=${2:-/tmp/nxrs-logging-build}
: "${NXRS_QEMU_TOOLS_DIR:?Set the pinned ESP32-S3 tool bundle directory}"
: "${NXRS_SHARED_NUTTX_STD_SYSROOT:?Set a validated patched std SDK}"
study_features=()
study_native=()
case "$study_case" in
  none) ;;
  text-scalar) study_features=(--features text) ;;
  text-rich) study_features=(--features text,rich) ;;
  defmt-scalar) study_features=(--features compact) ;;
  defmt-rich) study_features=(--features compact,rich) ;;
  native-note-rich)
    study_features=(--features native-note,rich)
    study_native=(--overlay tests/logging-format/nuttx-notes/profile.conf
                  --target-c-source tests/logging-format/nuttx-notes/target.c)
    ;;
  *) printf 'Unsupported experiment case: %s\n' "$study_case" >&2; exit 2 ;;
esac
cd "$study_root"
export DEFMT_LOG=trace
# A staged native-output reset requires a fresh Rust root link to regenerate
# its native partial-link receipt. Keep shared std/dependencies, clear only
# this fixture's private package artifacts.
if [[ -f "$study_out/xtensa-esp32s3-nuttx.json" ]]; then
  RUSTC="$NXRS_SHARED_NUTTX_STD_SYSROOT/bin/rustc" RUSTC_BOOTSTRAP=1 \
    cargo clean --manifest-path tests/logging-format/target/Cargo.toml \
      --target-dir "${NXRS_SHARED_CARGO_TARGET_DIR:-$study_out/cargo}" \
      --target "$study_out/xtensa-esp32s3-nuttx.json" --release -Zjson-target-spec \
      --package nxrs-logging-target-experiment
fi
if [[ "$study_case" == defmt-* ]]; then
  # NuttX performs the final link; applying the script only to the Rust partial
  # object would not establish the final dictionary IDs or INFO section flags.
  export MAKEFLAGS="${MAKEFLAGS:-} EXTRALINKCMDS=-T$study_root/tests/logging-format/target/defmt.x"
fi
cargo nxrs build \
  --manifest-path tests/logging-format/target/Cargo.toml \
  --profile esp32s3-qemu-mock \
  --overlay tests/logging-format/target/profile.conf \
  --size-optimized \
  --target-c-source tests/logging-format/target/transport.c \
  "${study_native[@]}" \
  "${study_features[@]}" \
  --out "$study_out"
