#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
profile=cores3-camera-pil
if [[ "${1:-}" == --profile ]]; then
  profile="${2:?select a qualification profile}"
  shift 2
fi
if [[ "$profile" == pico2w-camera-pil ]]; then
  set -- --stack-size 32768 --priority 100 "$@"
else
  export EXTRALINKCMDS="${EXTRALINKCMDS:-} --wrap=board_late_initialize"
fi
exec cargo nxrs build --manifest-path tests/nuttx-std/camera-pil/Cargo.toml --profile "$profile" \
  --target-c-source tests/nuttx-std/camera-pil/device.c \
  --target-c-source tests/nuttx-std/stream/ffi/platform.c "$@"
