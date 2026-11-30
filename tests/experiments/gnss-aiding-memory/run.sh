#!/usr/bin/env bash
# This target qualification runs in remote CI; local work only replays reports/tests.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'Run this target workload in GitHub Actions.' >&2; exit 2; }
[[ $# == 0 ]] || { echo 'usage: run.sh' >&2; exit 2; }
# Pin the integrated product before adding qualification-only changes.
memory_base=3ee96460d8b237876dca68a53f268a1ed707e936
memory_root=$(git rev-parse --show-toplevel)
cd "$memory_root"
memory_evidence=target/gnss-aiding-integrated-memory-evidence
memory_out=target/gnss-aiding-integrated-memory-image
memory_python=$memory_root/target/tracker-peer/bin/python
mkdir -p "$memory_evidence/nuttx" "$memory_evidence/helpers"
git merge-base --is-ancestor "$memory_base" HEAD
git diff --exit-code
git diff --cached --exit-code
git diff --name-only "$memory_base" HEAD > "$memory_evidence/changed-files.txt"
python3 - "$memory_evidence/changed-files.txt" <<'PY'
from pathlib import Path
import sys
allowed = {
    '.github/workflows/gnss-aiding-integrated-memory.yml',
    'tests/nuttx-std/tracker-sim/devices.c',
    'tests/nuttx-std/tracker-sim/time_aiding.py',
    'tests/nuttx-std/tracker-sim/test_time_aiding.py',
}
paths = Path(sys.argv[1]).read_text().splitlines()
assert paths and all(p in allowed or p.startswith('tests/experiments/gnss-aiding-memory/')
                     for p in paths), f'changes outside qualification scope: {paths}'
PY
git show -s --format='commit=%H%ntree=%T%nparents=%P' HEAD > "$memory_evidence/source.txt"
git rev-parse "$memory_base" "$memory_base^{tree}" > "$memory_evidence/product-source.txt"
git diff --binary "$memory_base" HEAD > "$memory_evidence/fixture.diff"
git submodule status > "$memory_evidence/submodules.txt"
git status --porcelain --untracked-files=no > "$memory_evidence/source-before.status"
cp tests/experiments/gnss-aiding-memory/*.py tests/experiments/gnss-aiding-memory/*.sh \
  "$memory_evidence/helpers/"
sha256sum tests/nuttx-std/tracker-sim/{time_aiding.py,test_time_aiding.py,coexist.py,test_coexist.py,sensors.py,run.py,upload.py,dashboard.py,devices.c,dashboard_init.c} \
  tests/profiles/esp32s3-qemu-tracker-coexist.{toml,conf} \
  > "$memory_evidence/fixture-inputs.sha256"
"$memory_python" --version > "$memory_evidence/python-version.txt"
"$memory_python" -m pip freeze > "$memory_evidence/python-packages.txt"
source target/qemu-tools/environment.sh
bash tools/build-tracker-qemu.sh 2>&1 | tee "$memory_evidence/emulator-build.log"
target/tracker-qemu/qemu-system-xtensa --version > "$memory_evidence/emulator-version.txt"
sha256sum target/tracker-qemu/qemu-system-xtensa target/tracker-qemu/esp32s3_rev0_rom.bin \
  > "$memory_evidence/emulator.sha256"
memory_build=(cargo nxrs build --app motion-tracker --profile esp32s3-qemu-tracker-coexist
  --features probe --trace-only-backtrace --panic-immediate-abort
  --target-c-source tests/nuttx-std/tracker-sim/devices.c
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c
  --out "$memory_out" --clean)
printf '%s\n' 'cargo nxrs fetch tls' > "$memory_evidence/commands.txt"
printf '%q ' "${memory_build[@]}" >> "$memory_evidence/commands.txt"
printf '\n' >> "$memory_evidence/commands.txt"
cargo nxrs fetch tls 2>&1 | tee "$memory_evidence/tls-fetch.log"
"${memory_build[@]}" 2>&1 | tee "$memory_evidence/build.log"
cp "$memory_out/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin,.config} "$memory_evidence/nuttx/"
for memory_file in "$memory_out"/*.json "$memory_out"/*.jsonl "$memory_out"/*.txt "$memory_out"/*.config "$memory_out"/*.sha256; do
  [[ -f $memory_file ]] && cp "$memory_file" "$memory_evidence/"
done
python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$memory_out/nuttx/nuttx" \
  | tee "$memory_evidence/windowed-stack.txt"
PYTHONPATH=tests python3 -m rtos_harness.footprint_budget "$memory_out" \
  --linked-flash 737280 --image 786432 --static-ram 151552 \
  | tee "$memory_evidence/fixture-footprint.txt"
python3 tools/check-architecture.py 2>&1 | tee "$memory_evidence/architecture.log"
"$memory_python" -m unittest discover -s tests/experiments/gnss-aiding-memory -p 'test_*.py' -v \
  2>&1 | tee "$memory_evidence/experiment-host-tests.log"
"$memory_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py -v \
  2>&1 | tee "$memory_evidence/aiding-fixture-host-tests.log"
memory_run=("$memory_python" tests/experiments/gnss-aiding-memory/qualify.py
  "$memory_out/nuttx/nuttx.merged.bin"
  --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
  --network-qemu target/tracker-qemu/qemu-system-xtensa
  --log "$memory_evidence/memory.log")
printf '%q ' "${memory_run[@]}" >> "$memory_evidence/commands.txt"
printf '\n' >> "$memory_evidence/commands.txt"
"${memory_run[@]}" 2>&1 | tee "$memory_evidence/runner.log"
git status --porcelain --untracked-files=no > "$memory_evidence/source-after.status"
test ! -s "$memory_evidence/source-after.status"
sha256sum "$memory_evidence/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin} \
  > "$memory_evidence/retained-firmware.sha256"
