#!/usr/bin/env bash
# Copy this and release_compare.py outside the checkout before invoking it.
# Build only the immutable product commit; qualification fixtures are not linked.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'Run production qualification in GitHub Actions.' >&2; exit 2; }
[[ $# == 2 ]] || { echo 'usage: release.sh PRIOR_RELEASE_ARTIFACT PRODUCT_SHA' >&2; exit 2; }
release_previous=$(realpath "$1")
release_candidate=$2
[[ $release_candidate =~ ^[0-9a-f]{40}$ ]]
release_base=e54f1fc6abc2959056d0f47c40fc16470fc2688a
release_helpers=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
release_out=target/gnss-std-production-build
release_evidence=target/gnss-aiding-export-release-evidence
release_case=$release_evidence/candidate
release_paths=(app/motion-tracker/src/communications/aiding.rs
  app/motion-tracker/src/communications/export.rs)
release_command=(cargo nxrs build --app motion-tracker
  --profile m5stack-cores3-stamp-catm --trace-only-backtrace --panic-immediate-abort
  --out "$release_out" --clean)

git diff --exit-code
git diff --cached --exit-code
git merge-base --is-ancestor "$release_base" "$release_candidate"
git diff --exit-code "$release_base" "$release_candidate" -- . \
  ':(exclude)app/motion-tracker/src/communications/aiding.rs' \
  ':(exclude)app/motion-tracker/src/communications/export.rs' \
  ':(exclude)tests/nuttx-std/tracker-sim/time_aiding.py' \
  ':(exclude)tests/nuttx-std/tracker-sim/test_time_aiding.py' \
  ':(exclude)app/motion-tracker/README.md' ':(exclude)docs/architecture.md'
test ! -e "$release_evidence/baseline"
test ! -e "$release_case"
mkdir -p "$release_evidence/helpers" "$release_case/nuttx"
git show -s --format='experiment_commit=%H%nexperiment_tree=%T' HEAD > "$release_evidence/experiment.txt"
git diff --binary "$release_base" "$release_candidate" > "$release_evidence/source.diff"
git diff --name-status "$release_base" "$release_candidate" > "$release_evidence/changed-files.txt"
cp "$release_helpers/"{release.sh,release_compare.py} "$release_evidence/helpers/"
cp "$release_previous/comparison.json" "$release_evidence/previous-comparison.json"
cp -a "$release_previous/candidate" "$release_evidence/baseline"
PYTHONPATH=tests python3 "$release_helpers/release_compare.py" "$release_evidence" --baseline-only

git checkout --detach "$release_candidate"
git submodule update --init
test "$(git rev-parse HEAD)" = "$release_candidate"
git status --porcelain --untracked-files=normal > "$release_case/source-before.status"
test ! -s "$release_case/source-before.status"
git show -s --format='commit=%H%ntree=%T%nparents=%P' HEAD > "$release_case/source.txt"
git ls-tree -r HEAD > "$release_case/source-tree.txt"
git submodule status > "$release_case/submodules.txt"
pwd > "$release_case/checkout-path.txt"
printf '%s\n' 'cargo nxrs fetch tls' > "$release_case/commands.txt"
printf '%q ' "${release_command[@]}" >> "$release_case/commands.txt"
printf '\n' >> "$release_case/commands.txt"
for release_path in "${release_paths[@]}"; do
  mkdir -p "$release_case/source/$(dirname "$release_path")"
  cp "$release_path" "$release_case/source/$release_path"
done
rustfmt --edition 2021 --check "${release_paths[@]}" 2>&1 | tee "$release_case/rustfmt.log"
NXRS_PLATFORM=mock cargo test --locked --manifest-path app/motion-tracker/Cargo.toml --lib \
  2>&1 | tee "$release_case/app-tests.log"
NXRS_PLATFORM=mock cargo test --locked --manifest-path service/navigation/Cargo.toml --lib aiding \
  2>&1 | tee "$release_case/navigation-tests.log"
python3 tools/check-architecture.py 2>&1 | tee "$release_case/architecture.log"
python3 -m unittest discover -s tests/host -p test_architecture.py -v \
  2>&1 | tee "$release_case/host-architecture.log"
python3 -m unittest discover -s tests/host -p test_hal_boundaries.py -v \
  2>&1 | tee "$release_case/host-hal-boundaries.log"
cargo nxrs fetch tls
"${release_command[@]}" 2>&1 | tee "$release_case/build.log"
cp "$release_out/nuttx/"{nuttx,nuttx.bin,nuttx.map,.config} "$release_case/nuttx/"
cp "$release_out/"*.json "$release_out/"*.jsonl "$release_out/"*.txt \
  "$release_out/"*.config "$release_out/"*.sha256 "$release_case/"
source target/qemu-tools/environment.sh
xtensa-esp32s3-elf-readelf -W -h -S "$release_case/nuttx/nuttx" > "$release_case/sections.txt"
xtensa-esp32s3-elf-nm -S --size-sort --demangle "$release_case/nuttx/nuttx" \
  > "$release_case/symbols-demangled.txt"
python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$release_case/nuttx/nuttx" \
  | tee "$release_case/windowed-stack.txt"
git status --porcelain --untracked-files=normal > "$release_case/source-after.status"
test ! -s "$release_case/source-after.status"
PYTHONPATH=tests python3 "$release_helpers/release_compare.py" "$release_evidence"
(
  cd "$release_evidence"
  sha256sum helpers/release.sh helpers/release_compare.py previous-comparison.json \
    comparison.json source.diff changed-files.txt candidate/nuttx/nuttx \
    candidate/nuttx/nuttx.bin candidate/nuttx/nuttx.map > artifacts.sha256
)
