#!/usr/bin/env bash
# Execute only the exact retained firmware in the remote qualification environment.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo 'Run this replay in GitHub Actions.' >&2; exit 2; }
[[ $# == 0 ]] || { echo 'usage: run.sh' >&2; exit 2; }
replay_base=6604ec8c0d0d26ebccf62b2f2f416b26752f59de
replay_root=$(git rev-parse --show-toplevel)
cd "$replay_root"
replay_evidence=target/gnss-aiding-runtime-replay-evidence
replay_original=target/gnss-aiding-runtime-replay-original
replay_python=$replay_root/target/tracker-peer/bin/python
mkdir -p "$replay_evidence/nuttx"
git merge-base --is-ancestor "$replay_base" HEAD
git diff --exit-code
git diff --cached --exit-code
git diff --name-only "$replay_base" HEAD > "$replay_evidence/changed-files.txt"
git show -s --format='commit=%H%ntree=%T%nparents=%P' HEAD > "$replay_evidence/source.txt"
git rev-parse "$replay_base" "$replay_base^{tree}" > "$replay_evidence/product-source.txt"
git diff --binary "$replay_base" HEAD > "$replay_evidence/replay.diff"
git status --porcelain --untracked-files=no > "$replay_evidence/source-before.status"

python3 - "$replay_evidence" "$replay_original" <<'PY'
from pathlib import Path
import hashlib
import json
import shutil
import stat
import sys
import zipfile

evidence, original = map(Path, sys.argv[1:])
product = '6604ec8c0d0d26ebccf62b2f2f416b26752f59de'
tree = '2c89f9915f60d12889b237c53c7e63f45febb520'
compiled = '79caecfe76b19652be7c8de6740814c461a6b223'
digest = 'f5ea52653ccfa864999f59f960d880cccfebc5892c597ffac0bdf419a8026620'
allowed = {
    '.github/workflows/gnss-aiding-runtime-replay.yml',
    'tests/experiments/gnss-aiding-runtime-replay/README.md',
    'tests/experiments/gnss-aiding-runtime-replay/run.sh',
}
changed = set((evidence / 'changed-files.txt').read_text().splitlines())
assert changed and changed <= allowed, f'changes outside replay scope: {sorted(changed)}'
assert (evidence / 'product-source.txt').read_text().splitlines() == [product, tree]
run = json.loads((evidence / 'original-run.json').read_text())
assert run['id'] == 46357881159 and run['head_sha'] == product
assert run['status'] == 'completed' and run['conclusion'] == 'cancelled'
jobs = json.loads((evidence / 'original-jobs.json').read_text())['jobs']
job = next(row for row in jobs if row['id'] == 141646233220)
assert job['run_id'] == run['id'] and job['conclusion'] == 'cancelled'
steps = {row['number']: row for row in job['steps']}
assert all(steps[number]['conclusion'] == 'success' for number in range(1, 19))
assert steps[19]['conclusion'] == 'cancelled' and steps[20]['conclusion'] == 'success'
source = json.loads((evidence / 'compiled-source.json').read_text())
assert source['sha'] == compiled and source['tree']['sha'] == tree
assert product in {parent['sha'] for parent in source['parents']}
artifact = json.loads((evidence / 'original-artifact.json').read_text())
assert artifact['id'] == 15350642575 and artifact['workflow_run']['id'] == run['id']
assert artifact['workflow_run']['head_sha'] == product
assert artifact['digest'] == 'sha256:' + digest
archive = evidence / 'original-artifact.zip'
assert archive.stat().st_size == artifact['size_in_bytes'] == 19338663
assert hashlib.sha256(archive.read_bytes()).hexdigest() == digest
with zipfile.ZipFile(archive) as bundle:
    for entry in bundle.infolist():
        path = Path(entry.filename)
        assert not path.is_absolute() and '..' not in path.parts
        assert not stat.S_ISLNK(entry.external_attr >> 16)
    bundle.extractall(original)

retained = original / 'tracker-coexist-sim'
hashes = {
    'nuttx/nuttx': 'bb32266d142130619ddb16c33eecc85fbcecdf793e0e4b60cc3a21ffcdeda44d',
    'nuttx/nuttx.map': '2af027857466b22f84176a5774d23c5abfbc887a361324e370d89024ef251faa',
    'nuttx/nuttx.merged.bin': '677c1b76660921d22c590924abea9aa4d553f40746db436d1ed30f0f73ba34e2',
    'nuttx/.config': '4d3109612aadba25706a5324db9aa1158756bcaab197cfaa1060e4eed2e05287',
    'resolved.config': '4d3109612aadba25706a5324db9aa1158756bcaab197cfaa1060e4eed2e05287',
    'resolved-profile.json': 'e5dfb9313a9566695685fb433ab6fd7de5f24383ec8fede369d068f7ca25affa',
    'abi-report.json': 'a7c45be4091d31bb4b94b83424e2a5c4a4b7e5e1de5ab02e285217c2c081d6d1',
    'provenance.txt': '5510eee321f3cf2c58e553f73dc3373fd6b04aa5b0bdf6abb3e3e5300acea12a',
    'binaries.sha256': '48749a9d205c598fdf616fac2484e7818b1af516d7c1fd92e02cba0f6569c3ed',
}
for name, expected in hashes.items():
    path = retained / name
    assert hashlib.sha256(path.read_bytes()).hexdigest() == expected, name
    shutil.copy2(path, evidence / name)
provenance = (retained / 'provenance.txt').read_text().splitlines()
assert f'nxrs={compiled}' in provenance and 'nxrs_dirty=no' in provenance
assert 'platform=esp32s3-qemu-tracker-coexist' in provenance
abi = json.loads((retained / 'abi-report.json').read_text())
assert abi['errors'] == [] and abi['probe_abi_compatible'] and abi['poll_abi_compatible']
assert abi['target'] == 'xtensa-esp32s3-nuttx' and len(abi['checks']) == 135
assert abi['config_sha256'] == hashes['resolved.config']
shutil.copy2(original / 'tracker-coexist-build.log', evidence / 'compiled-build.log')
(evidence / 'verified-original.json').write_text(json.dumps({
    'run': run['id'], 'job': job['id'], 'original_conclusion': run['conclusion'],
    'artifact': artifact['id'], 'archive_sha256': digest,
    'compiled_source': compiled, 'product_source': product, 'product_tree': tree,
    'firmware_and_receipts_sha256': hashes,
    'completed_original_steps': [steps[n]['name'] for n in range(1, 19)],
    'replay_scope': 'complete ordinary aiding matrix; original cancellation remains recorded',
}, indent=2) + '\n')
print('PASS: exact original artifact, product tree, firmware and successful ABI receipt verified')
PY

cp tests/experiments/gnss-aiding-runtime-replay/run.sh "$replay_evidence/runner-source.sh"
sha256sum tests/nuttx-std/tracker-sim/{time_aiding.py,test_time_aiding.py,coexist.py,sensors.py,run.py,upload.py,dashboard.py,devices.c,dashboard_init.c,check_windowed_stack.py} \
  hal/tls/src/sdk/connection.rs hal/tls/src/sdk/ffi/{crypto_config.h,mbedtls_config.h,sdk.c} \
  > "$replay_evidence/replay-inputs.sha256"
"$replay_python" --version > "$replay_evidence/python-version.txt"
"$replay_python" -m pip freeze > "$replay_evidence/python-packages.txt"
source target/qemu-tools/environment.sh
cp target/qemu-tools/downloads.sha256 "$replay_evidence/inspection-tools.sha256"
python3 tests/nuttx-std/tracker-sim/check_windowed_stack.py "$replay_evidence/nuttx/nuttx" \
  | tee "$replay_evidence/windowed-stack.txt"
# Rebuild only the pinned host emulator, never firmware or the native SDK.
bash tools/build-tracker-qemu.sh 2>&1 | tee "$replay_evidence/emulator-build.log"
target/tracker-qemu/qemu-system-xtensa --version > "$replay_evidence/emulator-version.txt"
sha256sum target/tracker-qemu/qemu-system-xtensa target/tracker-qemu/esp32s3_rev0_rom.bin \
  > "$replay_evidence/emulator.sha256"
"$replay_python" -m unittest discover -s tests/nuttx-std/tracker-sim -p test_time_aiding.py \
  2>&1 | tee "$replay_evidence/fixture-host-tests.log"
replay_command=("$replay_python" tests/nuttx-std/tracker-sim/time_aiding.py
  "$replay_evidence/nuttx/nuttx.merged.bin"
  --qemu target/tracker-qemu/qemu-system-xtensa --qemu-data target/tracker-qemu
  --network-qemu target/tracker-qemu/qemu-system-xtensa
  --case valid unavailable wrong-pin truncated delayed receiver-utc ppp-loss
    live predicted artifact-malformed artifact-truncated artifact-loss
  --timeout 120 --log "$replay_evidence/time-aiding.log")
printf '%q ' "${replay_command[@]}" > "$replay_evidence/commands.txt"
printf '\n' >> "$replay_evidence/commands.txt"
replay_status=0
"${replay_command[@]}" 2>&1 | tee "$replay_evidence/runner.log" || replay_status=$?
printf '%s\n' "$replay_status" > "$replay_evidence/runtime-exit-status.txt"
git status --porcelain --untracked-files=no > "$replay_evidence/source-after.status"
test ! -s "$replay_evidence/source-after.status"
sha256sum "$replay_evidence/nuttx/"{nuttx,nuttx.map,nuttx.merged.bin} \
  > "$replay_evidence/retained-firmware.sha256"
exit "$replay_status"
