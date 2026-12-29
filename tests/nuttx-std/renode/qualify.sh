#!/usr/bin/env bash
# Build and run the existing Nordic qualification suites, retaining evidence per case.
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$root"
suite=${1:?choose drivers or wearables}
renode=${2:-"$root/target/renode-tools/install"}
models=${3:-"$root/target/renode-tools/models"}
out=${4:-"$root/target/renode-results"}
python=${PYTHON:-python3}
fixture=tests/nuttx-std/renode

run_case() {
  local name=$1
  local runner=$2
  shift 2
  local report="$out/$name"
  mkdir -p "$report"
  "$python" "$fixture/$runner" --build-dir "$out/firmware" --out "$report" \
    --renode "$renode/renode" --platforms "$renode/platforms" \
    --rtc-source "$models/NRF52840_RTC.cs" "$@" 2>&1 | tee "$report/build-and-run.log"
  cp "$out/firmware/"{provider-selection.json,resolved-profile.json,resolved.config,abi-report.json,provenance.txt} "$report/"
  cp "$out/firmware/nuttx/nuttx" "$report/nuttx"
}
case "$suite" in
  drivers)
    run_case rtc rtc.py
    run_case audio audio.py --pdm-source "$models/NRF52840_PDM.cs"
    run_case ble ble.py
    ;;
  wearables)
    run_case voice voice.py --pdm-source "$models/NRF52840_PDM.cs"
    run_case watch watch.py --temperature-source "$models/MAX30208.cs"
    run_case voice-peer wearable-peer/qualify.py --app voice --pdm-source "$models/NRF52840_PDM.cs"
    run_case watch-peer wearable-peer/qualify.py --app watch --temperature-source "$models/MAX30208.cs"
    ;;
  *)
    echo "Unknown Renode suite: $suite (choose drivers or wearables)" >&2
    exit 2
    ;;
esac
