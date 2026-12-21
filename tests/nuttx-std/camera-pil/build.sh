#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
export EXTRALINKCMDS="${EXTRALINKCMDS:-} --wrap=board_late_initialize"
exec cargo nxrs build --manifest-path tests/nuttx-std/camera-pil/Cargo.toml --profile cores3-camera-pil \
  --target-c-source tests/nuttx-std/camera-pil/device.c \
  --target-c-source tests/nuttx-std/stream/ffi/platform.c "$@"
