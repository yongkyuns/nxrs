#!/usr/bin/env bash
set -euo pipefail
export NXRS_PIL_RECORDING="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
shift
cd "$(dirname "$0")/../../../.."
export EXTRALINKCMDS="${EXTRALINKCMDS:-} --wrap=up_allocate_heap --wrap=nxsched_switch_critmon --wrap=sched_note_heap_request"
exec cargo nxrs build --manifest-path tests/nuttx-std/tracker-sim/cortex-m33/Cargo.toml \
  --profile mps2-an521-tracker-replay \
  --target-c-source tests/nuttx-std/camera-pil/qemu/heap.c \
  --target-c-source tests/nuttx-std/tracker-sim/cortex-m33/cpu.c \
  --target-c-source tests/nuttx-std/tracker-sim/heap_requests.c "$@"
