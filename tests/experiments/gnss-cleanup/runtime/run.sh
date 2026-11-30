#!/usr/bin/env bash
# Run only in the authorized remote CI; keep fixtures out of product sources.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'This runner is for remote GitHub Actions only.' >&2; exit 2; }
[[ $# == 2 ]] || { echo 'usage: run.sh BASELINE_SHA CANDIDATE_SHA' >&2; exit 2; }
runtime_baseline=$1
runtime_candidate=$2
runtime_helpers=$(cd "$(dirname "$0")" && pwd -P)
runtime_root=$(git rev-parse --show-toplevel)
cd "$runtime_root"
runtime_evidence=$runtime_root/target/cleanup-runtime-evidence
runtime_out=target/cleanup-runtime-image
runtime_python=$runtime_root/target/tracker-peer/bin/python
test ! -e "$runtime_evidence/baseline"
test ! -e "$runtime_evidence/candidate"
mkdir -p "$runtime_evidence/helpers"
[[ $runtime_baseline == e2f6adc72df5044b6c2219feeff1be28158ff146 ]]
[[ $(git rev-parse "$runtime_baseline^{tree}") == e166b482d2744ab0b666411d3c8e5bea204263f4 ]]
[[ $runtime_candidate == e54f1fc6abc2959056d0f47c40fc16470fc2688a ]]
[[ $(git rev-parse "$runtime_candidate^{tree}") == 041a7a2bae6489423313d3b83889ae3057937bb5 ]]
[[ $(git rev-parse "$runtime_candidate^") == $runtime_baseline ]]
git merge-base --is-ancestor "$runtime_baseline" "$runtime_candidate"
git diff --exit-code
git diff --cached --exit-code
git rev-parse HEAD HEAD^{tree} > "$runtime_evidence/experiment-source.txt"
git diff --binary "$runtime_baseline" "$runtime_candidate" > "$runtime_evidence/source.diff"
git diff --name-only "$runtime_baseline" "$runtime_candidate" > "$runtime_evidence/changed-files.txt"
python3 - "$runtime_evidence/changed-files.txt" <<'PY'
from pathlib import Path
import sys
assert Path(sys.argv[1]).read_text().splitlines() == [
    'app/motion-tracker/src/communications/aiding.rs',
    'service/navigation/src/aiding/artifact.rs',
], 'the runtime comparison must contain exactly the two reviewed production edits'
PY
cp "$runtime_helpers"/{run.sh,compare.py,capture.py} "$runtime_evidence/helpers/"
(
  cd "$runtime_evidence"
  sha256sum helpers/{run.sh,compare.py,capture.py} > helpers.sha256
)
"$runtime_python" --version > "$runtime_evidence/python-version.txt"
"$runtime_python" -m pip freeze > "$runtime_evidence/python-packages.txt"
source target/qemu-tools/environment.sh
bash tools/build-tracker-qemu.sh 2>&1 | tee "$runtime_evidence/emulator-build.log"
target/tracker-qemu/qemu-system-xtensa --version > "$runtime_evidence/emulator-version.txt"
sha256sum target/tracker-qemu/qemu-system-xtensa target/tracker-qemu/esp32s3_rev0_rom.bin \
  > "$runtime_evidence/emulator.sha256"
for runtime_case in baseline candidate; do
  runtime_revision=$runtime_baseline
  if [[ $runtime_case == candidate ]]; then runtime_revision=$runtime_candidate; fi
  git checkout --detach "$runtime_revision"
  git submodule update --init
  runtime_case_out=$runtime_evidence/$runtime_case
  mkdir -p "$runtime_case_out/nuttx"
  git rev-parse HEAD HEAD^{tree} > "$runtime_case_out/source.txt"
  git status --porcelain --untracked-files=no > "$runtime_case_out/source-before.status"
  test ! -s "$runtime_case_out/source-before.status"
  git submodule status > "$runtime_case_out/submodules.txt"
  sha256sum tests/nuttx-std/tracker-sim/{time_aiding.py,test_time_aiding.py,coexist.py,test_coexist.py,sensors.py,run.py,upload.py,dashboard.py,devices.c,dashboard_init.c} \
    tests/profiles/esp32s3-qemu-tracker-coexist.{toml,conf} \
    > "$runtime_case_out/fixture-inputs.sha256"
  runtime_build=(cargo nxrs build --app motion-tracker --profile esp32s3-qemu-tracker-coexist
    --features probe --trace-only-backtrace --panic-immediate-abort
    --target-c-source tests/nuttx-std/tracker-sim/devices.c
    --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c
    --out "$runtime_out" --clean)
  printf '%s\n' 'cargo nxrs fetch tls' > "$runtime_case_out/commands.txt"
  printf '%q ' "${runtime_build[@]}" >> "$runtime_case_out/commands.txt"
  printf '\n' >> "$runtime_case_out/commands.txt"
  cargo nxrs fetch tls 2>&1 | tee "$runtime_case_out/tls-fetch.log"
  "${runtime_build[@]}" 2>&1 | tee "$runtime_case_out/build.log"
  # Preserve matching firmware before reusing the identical build path.
  cp "$runtime_out/nuttx/nuttx" "$runtime_out/nuttx/nuttx.map" \
    "$runtime_out/nuttx/nuttx.merged.bin" "$runtime_case_out/nuttx/"
  for runtime_file in "$runtime_out"/*.json "$runtime_out"/*.jsonl "$runtime_out"/*.txt "$runtime_out"/*.config "$runtime_out"/*.sha256; do
    [[ -f $runtime_file ]] && cp "$runtime_file" "$runtime_case_out/"
  done
  python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$runtime_out/nuttx/nuttx" \
    | tee "$runtime_case_out/windowed-stack.txt"
  PYTHONPATH=tests python3 -m rtos_harness.footprint_budget "$runtime_out" \
    --linked-flash 737280 --image 786432 --static-ram 151552 \
    | tee "$runtime_case_out/fixture-footprint.txt"
  "$runtime_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py -v \
    2>&1 | tee "$runtime_case_out/fixture-host-tests.log"
  "$runtime_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_coexist.py -v \
    2>&1 | tee "$runtime_case_out/coexist-host-tests.log"
  runtime_aiding=("$runtime_python" "$runtime_helpers/capture.py" "$runtime_case_out/aiding-observations.json"
    "$runtime_out/nuttx/nuttx.merged.bin"
    --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
    --network-qemu target/tracker-qemu/qemu-system-xtensa
    --case valid unavailable wrong-pin truncated delayed receiver-utc ppp-loss
      live predicted artifact-malformed artifact-truncated artifact-loss
    --timeout 120 --log "$runtime_case_out/time-aiding.log")
  printf '%q ' "${runtime_aiding[@]}" >> "$runtime_case_out/commands.txt"
  printf '\n' >> "$runtime_case_out/commands.txt"
  "${runtime_aiding[@]}" 2>&1 | tee "$runtime_case_out/aiding-runner.log"
  runtime_export=("$runtime_python" tests/nuttx-std/tracker-sim/coexist.py
    "$runtime_out/nuttx/nuttx.merged.bin"
    --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
    --network-qemu target/tracker-qemu/qemu-system-xtensa
    --wall-clock --export --timeout 190 --log "$runtime_case_out/export.log")
  printf '%q ' "${runtime_export[@]}" >> "$runtime_case_out/commands.txt"
  printf '\n' >> "$runtime_case_out/commands.txt"
  "${runtime_export[@]}" 2>&1 | tee "$runtime_case_out/export-runner.log"
  git status --porcelain --untracked-files=no > "$runtime_case_out/source-after.status"
  test ! -s "$runtime_case_out/source-after.status"
  sha256sum "$runtime_case_out/nuttx/nuttx" "$runtime_case_out/nuttx/nuttx.map" \
    "$runtime_case_out/nuttx/nuttx.merged.bin" > "$runtime_case_out/retained-firmware.sha256"
done
