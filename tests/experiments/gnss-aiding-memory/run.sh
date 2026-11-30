#!/usr/bin/env bash
# This target qualification runs in remote CI; local work only replays reports/tests.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'Run this target workload in GitHub Actions.' >&2; exit 2; }
memory_base=e54f1fc6abc2959056d0f47c40fc16470fc2688a
memory_root=$(git rev-parse --show-toplevel)
cd "$memory_root"
memory_evidence=target/gnss-aiding-memory-evidence
memory_out=target/gnss-aiding-memory-image
memory_python=$memory_root/target/tracker-peer/bin/python
[[ $# -le 1 ]] || { echo 'usage: run.sh [verified-prior-artifact-directory]' >&2; exit 2; }
mkdir -p "$memory_evidence/nuttx" "$memory_evidence/helpers"
git merge-base --is-ancestor "$memory_base" HEAD
git diff --exit-code
git diff --cached --exit-code
git diff --name-only "$memory_base" HEAD > "$memory_evidence/changed-files.txt"
python3 - "$memory_evidence/changed-files.txt" <<'PY'
from pathlib import Path
import sys
allowed = {
    '.github/workflows/gnss-aiding-memory.yml',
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
if [[ $# == 1 ]]; then
  memory_out=$1
  memory_compiled=d452d521a30fe231a0e1cb575bc7ac0e4aec89d7
  # The only allowed changes from the compiled tree are host-side observers,
  # their tests/documentation and this workflow. Native fixture code must match.
  git diff --exit-code "$memory_compiled" HEAD -- . \
    ':(exclude)tests/experiments/gnss-aiding-memory/**' \
    ':(exclude)tests/nuttx-std/tracker-sim/time_aiding.py' \
    ':(exclude)tests/nuttx-std/tracker-sim/test_time_aiding.py' \
    ':(exclude).github/workflows/gnss-aiding-memory.yml'
  [[ $(head -n 1 "$memory_out/source.txt") == "commit=$memory_compiled" ]]
  (
    cd "$memory_out"
    sha256sum --check <<'SHA256'
be56103729c004cd228b0c350b92d89ca485e9b9c77af6172f018acf99eae5eb  nuttx/nuttx
900a117373c1afdb4f13e1faa77c1e6026915260b0af2dd57a4b3390533d3720  nuttx/nuttx.map
df6f07bdbe15a3df3de95c3486a91b788dd0afc7b004d02a6b8349ffb9afccce  nuttx/nuttx.merged.bin
SHA256
  ) | tee "$memory_evidence/reused-image-verification.txt"
  cp "$memory_out/source.txt" "$memory_evidence/compiled-source.txt"
  cp "$memory_out/commands.txt" "$memory_evidence/compiled-commands.txt"
  cp "$memory_out/build.log" "$memory_evidence/build.log"
  printf '%s\n' 'Reused exact image from workflow 46347669019 artifact 15345436400.' \
    > "$memory_evidence/commands.txt"
else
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
fi
cp "$memory_out/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin,.config} "$memory_evidence/nuttx/"
for memory_file in "$memory_out"/*.json "$memory_out"/*.jsonl "$memory_out"/*.config "$memory_out"/*.sha256 \
  "$memory_out"/*symbols*.txt "$memory_out"/rust-elf-header.txt "$memory_out"/image*.txt "$memory_out"/provenance.txt; do
  case $memory_file in */memory*.json|*/emulator.sha256|*/fixture-inputs.sha256) continue ;; esac
  [[ -f $memory_file ]] && cp "$memory_file" "$memory_evidence/"
done
python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$memory_out/nuttx/nuttx" \
  | tee "$memory_evidence/windowed-stack.txt"
if [[ $# == 1 ]]; then
  # The first artifact retained the verified ELF and executed merged image,
  # not the separate unpadded file. Reuse its successful footprint receipt
  # only after the complete image hashes above have matched.
  cp "$memory_out/fixture-footprint.txt" "$memory_evidence/fixture-footprint.txt"
else
  PYTHONPATH=tests python3 -m rtos_harness.footprint_budget "$memory_out" \
    --linked-flash 737280 --image 786432 --static-ram 151552 \
    | tee "$memory_evidence/fixture-footprint.txt"
fi
python3 tools/check-architecture.py 2>&1 | tee "$memory_evidence/architecture.log"
"$memory_python" -m unittest discover -s tests/experiments/gnss-aiding-memory -p 'test_*.py' -v \
  2>&1 | tee "$memory_evidence/experiment-host-tests.log"
"$memory_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py -v \
  2>&1 | tee "$memory_evidence/aiding-fixture-host-tests.log"
memory_run=("$memory_python" tests/experiments/gnss-aiding-memory/qualify.py
  "$memory_out/nuttx/nuttx.merged.bin"
  --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
  --network-qemu target/tracker-qemu/qemu-system-xtensa
  --timeout 320 --log "$memory_evidence/memory.log")
printf '%q ' "${memory_run[@]}" >> "$memory_evidence/commands.txt"
printf '\n' >> "$memory_evidence/commands.txt"
"${memory_run[@]}" 2>&1 | tee "$memory_evidence/runner.log"
git status --porcelain --untracked-files=no > "$memory_evidence/source-after.status"
test ! -s "$memory_evidence/source-after.status"
sha256sum "$memory_evidence/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin} \
  > "$memory_evidence/retained-firmware.sha256"
