#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export NXRS_NUTTX_BUILD_JOBS="${NXRS_NUTTX_BUILD_JOBS:-2}"
STREAM_TARGET=
STREAM_BIN=nxrs-std-stream
STREAM_COMMAND=stream_test
STREAM_ARGS=()
while (($#)); do
  case "$1" in
    --target) STREAM_TARGET="${2:?choose a target}"; shift 2 ;;
    --platform) STREAM_TARGET="profile_${2:?choose a product profile}"; shift 2 ;;
    --tls) STREAM_BIN=tls-camera; STREAM_COMMAND=tls_camera; shift ;;
    --detector) echo 'Use --target; the product configuration owns detector selection.' >&2; exit 2 ;;
    --probe) STREAM_ARGS+=(--feature probe); shift ;;
    *) STREAM_ARGS+=("$1"); shift ;;
  esac
done
if [[ -z "$STREAM_TARGET" ]]; then
  echo 'Qualification requires --target; build the product with cargo nxrs build home_cam-freenove_wroom.' >&2
  exit 2
fi
exec bash tools/build-nuttx-std-app.sh \
  --manifest-path tests/nuttx-std/stream/Cargo.toml \
  --app-package nxrs-std-stream --bin "$STREAM_BIN" --command "$STREAM_COMMAND" \
  --priority 100 --stack-size 32768 --target "$STREAM_TARGET" \
  --out target/camera-stream-device --abi-profile minimal \
  --target-c-source tests/nuttx-std/wifi/ffi/credentials.c \
  --target-c-source tests/nuttx-std/stream/ffi/platform.c \
  --size-optimized --trace-only-backtrace --panic-immediate-abort ${STREAM_ARGS[@]+"${STREAM_ARGS[@]}"}
