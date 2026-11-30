#!/usr/bin/env bash
# Native execution belongs to the remote qualification environment.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'Run this target workload in GitHub Actions.' >&2; exit 2; }
[[ $# == 1 ]] || { echo 'usage: run.sh baseline-artifact-directory' >&2; exit 2; }
export_baseline=$1
export_product=${GNSS_EXPORT_PRODUCT_COMMIT:?exact product commit is required}
export_root=$(git rev-parse --show-toplevel)
cd "$export_root"
export_evidence=target/gnss-aiding-export-evidence
export_out=target/gnss-aiding-memory-image
export_python=$export_root/target/tracker-peer/bin/python
export_compiled=d452d521a30fe231a0e1cb575bc7ac0e4aec89d7
mkdir -p "$export_evidence/"{candidate/nuttx,baseline/nuttx,helpers}
git merge-base --is-ancestor "$export_product" HEAD
git diff --exit-code
git diff --cached --exit-code
git diff --name-only "$export_product" HEAD > "$export_evidence/qualification-files.txt"
python3 - "$export_evidence/qualification-files.txt" <<'PY'
from pathlib import Path
import sys
allowed = {
    '.github/workflows/gnss-aiding-memory.yml',
    '.github/workflows/gnss-aiding-export.yml',
    'tests/nuttx-std/tracker-sim/devices.c',
    'tests/nuttx-std/tracker-sim/time_aiding.py',
    'tests/nuttx-std/tracker-sim/test_time_aiding.py',
    'tests/nuttx-std/tracker-sim/coexist.py',
    'tests/nuttx-std/tracker-sim/test_coexist.py',
}
paths = Path(sys.argv[1]).read_text().splitlines()
assert all(p in allowed or p.startswith('tests/experiments/gnss-aiding-memory/')
           or p.startswith('tests/experiments/gnss-aiding-export/') for p in paths), paths
PY
git show -s --format='commit=%H%ntree=%T%nparents=%P' HEAD > "$export_evidence/source.txt"
git show -s --format='commit=%H%ntree=%T%nparents=%P' "$export_product" > "$export_evidence/product-source.txt"
git diff --binary "$export_product" HEAD > "$export_evidence/qualification.diff"
git diff --binary e54f1fc6abc2959056d0f47c40fc16470fc2688a "$export_product" > "$export_evidence/product.diff"
git submodule status > "$export_evidence/submodules.txt"
git status --porcelain --untracked-files=no > "$export_evidence/source-before.status"
cp tests/experiments/gnss-aiding-export/*.py tests/experiments/gnss-aiding-export/*.sh "$export_evidence/helpers/"
cp tests/experiments/gnss-aiding-memory/qualify.py "$export_evidence/helpers/memory-qualify.py"
sha256sum tests/nuttx-std/tracker-sim/{time_aiding.py,test_time_aiding.py,coexist.py,test_coexist.py,sensors.py,run.py,upload.py,dashboard.py,devices.c,dashboard_init.c} \
  tests/profiles/esp32s3-qemu-tracker-coexist.{toml,conf} \
  tests/experiments/gnss-aiding-memory/qualify.py > "$export_evidence/fixture-inputs.sha256"
"$export_python" --version > "$export_evidence/python-version.txt"
"$export_python" -m pip freeze > "$export_evidence/python-packages.txt"

[[ $(head -n 1 "$export_baseline/source.txt") == "commit=$export_compiled" ]]
git diff --exit-code "$export_compiled" HEAD -- \
  tests/nuttx-std/tracker-sim/devices.c tests/nuttx-std/tracker-sim/dashboard_init.c \
  tests/profiles/esp32s3-qemu-tracker-coexist.toml tests/profiles/esp32s3-qemu-tracker-coexist.conf
(
  cd "$export_baseline"
  sha256sum --check <<'SHA256'
be56103729c004cd228b0c350b92d89ca485e9b9c77af6172f018acf99eae5eb  nuttx/nuttx
900a117373c1afdb4f13e1faa77c1e6026915260b0af2dd57a4b3390533d3720  nuttx/nuttx.map
df6f07bdbe15a3df3de95c3486a91b788dd0afc7b004d02a6b8349ffb9afccce  nuttx/nuttx.merged.bin
SHA256
) | tee "$export_evidence/baseline-image-verification.txt"
cp "$export_baseline/source.txt" "$export_evidence/baseline/source.txt"
cp "$export_baseline/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin,.config} "$export_evidence/baseline/nuttx/"

source target/qemu-tools/environment.sh
bash tools/build-tracker-qemu.sh 2>&1 | tee "$export_evidence/emulator-build.log"
target/tracker-qemu/qemu-system-xtensa --version > "$export_evidence/emulator-version.txt"
sha256sum target/tracker-qemu/qemu-system-xtensa target/tracker-qemu/esp32s3_rev0_rom.bin > "$export_evidence/emulator.sha256"
python3 tools/check-architecture.py 2>&1 | tee "$export_evidence/architecture.log"
"$export_python" -m unittest discover -s tests/experiments/gnss-aiding-export -p 'test_*.py' -v \
  2>&1 | tee "$export_evidence/experiment-host-tests.log"
"$export_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py -v \
  2>&1 | tee "$export_evidence/aiding-fixture-host-tests.log"
"$export_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_coexist.py -v \
  2>&1 | tee "$export_evidence/export-fixture-host-tests.log"

export_build=(cargo nxrs build --app motion-tracker --profile esp32s3-qemu-tracker-coexist
  --features probe --trace-only-backtrace --panic-immediate-abort
  --target-c-source tests/nuttx-std/tracker-sim/devices.c
  --target-c-source tests/nuttx-std/tracker-sim/dashboard_init.c
  --out "$export_out" --clean)
printf '%s\n' 'cargo nxrs fetch tls' > "$export_evidence/commands.txt"
printf '%q ' "${export_build[@]}" >> "$export_evidence/commands.txt"
printf '\n' >> "$export_evidence/commands.txt"
cargo nxrs fetch tls 2>&1 | tee "$export_evidence/tls-fetch.log"
"${export_build[@]}" 2>&1 | tee "$export_evidence/build.log"
cp "$export_out/nuttx/"{nuttx,nuttx.map,nuttx.bin,nuttx.merged.bin,.config} "$export_evidence/candidate/nuttx/"
for export_file in "$export_out"/*.json "$export_out"/*.jsonl "$export_out"/*.config "$export_out"/*.sha256 \
  "$export_out"/*symbols*.txt "$export_out"/rust-elf-header.txt "$export_out"/image*.txt "$export_out"/provenance.txt; do
  [[ -f $export_file ]] && cp "$export_file" "$export_evidence/candidate/"
done
python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$export_out/nuttx/nuttx" \
  | tee "$export_evidence/windowed-stack.txt"
PYTHONPATH=tests python3 -m rtos_harness.footprint_budget "$export_out" \
  --linked-flash 737280 --image 786432 --static-ram 151552 | tee "$export_evidence/fixture-footprint.txt"

export_arguments=(--qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
  --network-qemu target/tracker-qemu/qemu-system-xtensa)
"$export_python" tests/experiments/gnss-aiding-export/qualify.py "$export_baseline/nuttx/nuttx.merged.bin" \
  "${export_arguments[@]}" --artifact-limit 65536 --case aiding-first --expect-export-rejection \
  --timeout 140 --log "$export_evidence/baseline/export.log" 2>&1 | tee "$export_evidence/baseline/runner.log"
"$export_python" tests/experiments/gnss-aiding-export/qualify.py "$export_out/nuttx/nuttx.merged.bin" \
  "${export_arguments[@]}" --artifact-limit 45056 --case aiding-first export-first oversize \
  --timeout 140 --log "$export_evidence/candidate/export.log" 2>&1 | tee "$export_evidence/candidate/runner.log"
"$export_python" tests/nuttx-std/tracker-sim/time_aiding.py "$export_out/nuttx/nuttx.merged.bin" \
  "${export_arguments[@]}" --artifact-limit 45056 \
  --case valid unavailable wrong-pin truncated delayed receiver-utc ppp-loss \
    live predicted artifact-malformed artifact-truncated artifact-loss \
  --timeout 120 --log "$export_evidence/candidate/time-aiding.log" \
  2>&1 | tee "$export_evidence/candidate/aiding-corpus.log"
git status --porcelain --untracked-files=no > "$export_evidence/source-after.status"
test ! -s "$export_evidence/source-after.status"
sha256sum "$export_evidence/"{baseline,candidate}/nuttx/{nuttx,nuttx.map,nuttx.merged.bin} \
  > "$export_evidence/retained-firmware.sha256"
