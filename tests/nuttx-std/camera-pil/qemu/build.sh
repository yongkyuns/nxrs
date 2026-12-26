#!/usr/bin/env bash
set -euo pipefail
export NXRS_PIL_RECORDING="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
shift
cd "$(dirname "$0")/../../../.."
export EXTRALINKCMDS="${EXTRALINKCMDS:-} --wrap=up_allocate_heap"
exec cargo nxrs build --manifest-path tests/nuttx-std/camera-pil/qemu/Cargo.toml \
  --profile mps2-an521-camera-pil --stack-size 32768 --priority 100 \
  --target-c-source tests/nuttx-std/camera-pil/qemu/heap.c "$@"
