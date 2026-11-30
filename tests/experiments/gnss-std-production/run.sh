#!/usr/bin/env bash
# Run from the repository root after installing the existing pinned build tools.
# This script must live outside the checkout because it switches immutable refs.
set -euo pipefail

experiment_baseline=ddc455aac1baeb3e993d7c8e16b7034806af356c
experiment_candidate=e2f6adc72df5044b6c2219feeff1be28158ff146
experiment_out=target/gnss-std-production-build
experiment_evidence=target/gnss-std-production-evidence
experiment_helpers=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
experiment_command=(cargo nxrs build --app motion-tracker
  --profile m5stack-cores3-stamp-catm --trace-only-backtrace --panic-immediate-abort
  --out "$experiment_out" --clean)

# Refuse to append to an older pair or to measure unexpected build/frontend inputs.
test ! -e "$experiment_evidence/baseline"
test ! -e "$experiment_evidence/candidate"
mkdir -p "$experiment_evidence/helpers"
git show -s --format='experiment_commit=%H%nexperiment_tree=%T' HEAD > "$experiment_evidence/experiment.txt"
cp "$experiment_helpers/run.sh" "$experiment_helpers/compare.py" "$experiment_evidence/helpers/"
(
  cd "$experiment_evidence"
  sha256sum helpers/run.sh helpers/compare.py > helpers.sha256
)
git merge-base --is-ancestor "$experiment_baseline" "$experiment_candidate"
test "$(git rev-parse "$experiment_candidate^")" = "$experiment_baseline"
git diff --binary "$experiment_baseline" "$experiment_candidate" > "$experiment_evidence/source.diff"
git diff --exit-code "$experiment_baseline" "$experiment_candidate" -- \
  Cargo.toml Cargo.lock .cargo tools/build tools/build-support upstream platform \
  tools/install-qemu-tools.sh tests/rtos_harness/images.py \
  tests/nuttx-std/tracker-sim/check_windowed_stack.py \
  > "$experiment_evidence/matched-source-inputs.diff"

for experiment_case in baseline candidate; do
  experiment_revision=$experiment_baseline
  experiment_tree=8a023e0d806e6a486e723a273ddd4e9845b51681
  if [[ $experiment_case == candidate ]]; then
    experiment_revision=$experiment_candidate
    experiment_tree=e166b482d2744ab0b666411d3c8e5bea204263f4
  fi
  git checkout --detach "$experiment_revision"
  git submodule update --init
  test "$(git rev-parse HEAD)" = "$experiment_revision"
  test "$(git rev-parse 'HEAD^{tree}')" = "$experiment_tree"
  if [[ $experiment_case == baseline ]]; then
    mkdir -p "$experiment_evidence/helpers/rtos_harness"
    cp tests/rtos_harness/images.py "$experiment_evidence/helpers/rtos_harness/"
    (
      cd "$experiment_evidence"
      sha256sum helpers/rtos_harness/images.py >> helpers.sha256
    )
  fi
  experiment_case_dir="$experiment_evidence/$experiment_case"
  mkdir -p "$experiment_case_dir/nuttx"
  git status --porcelain --untracked-files=normal > "$experiment_case_dir/source-before.status"
  test ! -s "$experiment_case_dir/source-before.status"
  git show -s --format='commit=%H%ntree=%T%nparents=%P' HEAD > "$experiment_case_dir/source.txt"
  git ls-tree -r HEAD > "$experiment_case_dir/source-tree.txt"
  git submodule status > "$experiment_case_dir/submodules.txt"
  pwd > "$experiment_case_dir/checkout-path.txt"
  printf '%s\n' 'cargo nxrs fetch tls' > "$experiment_case_dir/commands.txt"
  printf '%q ' "${experiment_command[@]}" >> "$experiment_case_dir/commands.txt"
  printf '\n' >> "$experiment_case_dir/commands.txt"
  cargo nxrs fetch tls
  "${experiment_command[@]}" 2>&1 | tee "$experiment_case_dir/build.log"
  git diff --exit-code
  git diff --cached --exit-code
  cp "$experiment_out/nuttx/"{nuttx,nuttx.bin,nuttx.map,.config} "$experiment_case_dir/nuttx/"
  cp "$experiment_out/"*.json "$experiment_out/"*.jsonl "$experiment_out/"*.txt \
    "$experiment_out/"*.config "$experiment_out/"*.sha256 "$experiment_case_dir/"
  (
    source target/qemu-tools/environment.sh
    xtensa-esp32s3-elf-readelf -W -h -S "$experiment_out/nuttx/nuttx" > "$experiment_case_dir/sections.txt"
    xtensa-esp32s3-elf-nm -S --size-sort --demangle "$experiment_out/nuttx/nuttx" > "$experiment_case_dir/symbols-demangled.txt"
    # Reuse the existing checker and its .xt.prop-safe disassembly for retention analysis.
    PYTHONPATH=tests/nuttx-std/tracker-sim python3 - "$experiment_out/nuttx/nuttx" "$experiment_case_dir" <<'PY' \
      | tee "$experiment_case_dir/windowed-stack.txt"
import sys
from pathlib import Path
import check_windowed_stack as checker

disassembly = checker.disassemble(Path(sys.argv[1]), "xtensa-esp32s3-elf-objdump", "xtensa-esp32s3-elf-objcopy")
(Path(sys.argv[2]) / "disassembly.txt").write_text(disassembly)
checker.check_windowed_stack(disassembly)
print("PASS: linked windowed Rust functions use no arithmetic stack-pointer updates")
PY
  )
  # These checks inspect unchanged candidate source. No runtime qualification is claimed.
  if [[ $experiment_case == candidate ]]; then
    python3 tools/check-architecture.py 2>&1 | tee "$experiment_case_dir/architecture.log"
    python3 -m unittest discover -s tests/host -p test_hal_boundaries.py -v \
      2>&1 | tee "$experiment_case_dir/host-hal-boundaries.log"
  fi
  git status --porcelain --untracked-files=normal > "$experiment_case_dir/source-after.status"
  test ! -s "$experiment_case_dir/source-after.status"
  (
    cd "$experiment_case_dir"
    sha256sum nuttx/nuttx nuttx/nuttx.bin nuttx/nuttx.map nuttx/.config \
      sections.txt symbols-demangled.txt disassembly.txt rust-relocations.txt windowed-stack.txt \
      source.txt source-tree.txt source-before.status source-after.status \
      abi-report.json cargo-messages.jsonl provenance.txt binaries.sha256 \
      > artifacts.sha256
  )
done

# Independently fail here on mismatched inputs, even before the report is produced.
for experiment_input in checkout-path.txt commands.txt submodules.txt resolved.config \
  resolved-profile.json provider-selection.json native-context.json kconfig-requests.json \
  downloads.sha256 std-patch.json std-source.json xtensa-esp32s3-nuttx.json \
  xtensa-bare-target.json board-source.json nuttx-patches.json nuttx-apps-patches.json \
  esp-hal-patches.json; do
  cmp "$experiment_evidence/baseline/$experiment_input" "$experiment_evidence/candidate/$experiment_input"
done
