#!/usr/bin/env python3
"""Verify a retained e54 release baseline and a new identically configured build.

Read-only ELF accounting; this helper does not execute firmware or an emulator.
The baseline is the candidate of the pinned preceding cleanup measurement.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess

from rtos_harness.images import esp_idf_section_accounting, parse_sections


BASE = 'e54f1fc6abc2959056d0f47c40fc16470fc2688a'
PREVIOUS_REPORT_SHA256 = 'b248c2e8d4d5f8e746898e6cd7786749d0520eda8772811db7266372e26b573f'
WINDOWED_PASS = 'PASS: linked windowed Rust functions use no arithmetic stack-pointer updates'
SOURCE_FILES = ('app/motion-tracker/src/communications/aiding.rs',
                'app/motion-tracker/src/communications/export.rs')


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def read_json(path):
    return json.loads(path.read_text())


def source(path):
    return dict(line.split('=', 1) for line in (path / 'source.txt').read_text().splitlines())


def baseline(root):
    receipt = root / 'previous-comparison.json'
    assert digest(receipt) == PREVIOUS_REPORT_SHA256, 'changed prior release report'
    previous = read_json(receipt)
    expected = previous['measurements']['candidate']
    path = root / 'baseline'
    assert source(path) == expected['source'] and source(path)['commit'] == BASE
    assert (path / 'source-tree.txt').read_text() == subprocess.check_output(
        ['git', 'ls-tree', '-r', BASE], text=True), 'retained baseline source tree differs'
    for name, sha in expected['artifact_sha256'].items():
        assert digest(path / name) == sha, f'baseline artifact changed: {name}'
    for name, sha in previous['matched_input_sha256'].items():
        assert digest(path / name) == sha, f'baseline build input changed: {name}'
    print('PASS: retained e54 release source, artifacts and 17 build-input receipts verified')
    return previous, expected


def provenance(path):
    return [line for line in (path / 'provenance.txt').read_text().splitlines()
            if not line.startswith('nxrs=')]


def inspect(path, readelf):
    identity = source(path)
    for name in ('source-before.status', 'source-after.status'):
        assert (path / name).read_bytes() == b'', f'unclean source: {path.name}/{name}'
    assert f"nxrs={identity['commit']}\n" in (path / 'provenance.txt').read_text()
    assert (path / 'nuttx/.config').read_bytes() == (path / 'resolved.config').read_bytes()
    abi = read_json(path / 'abi-report.json')
    assert abi['errors'] == [] and abi['target'] == 'xtensa-esp32s3-nuttx'
    assert abi['config_sha256'] == digest(path / 'resolved.config')
    assert abi['target_spec_sha256'] == digest(path / 'xtensa-esp32s3-nuttx.json')
    assert read_json(path / 'std-source.json')['selected_source_matches'] is True
    assert read_json(path / 'link-reuse.json')['reused'] is False
    assert read_json(path / 'provider-selection.json')['diagnostic_features'] == []
    profile = read_json(path / 'resolved-profile.json')
    assert profile['cli_overlays'] == []
    assert profile['data']['build'] == {'size-optimized': True, 'trace-only-backtrace': True}
    assert (path / 'windowed-stack.txt').read_text().strip() == WINDOWED_PASS
    rows = [json.loads(line) for line in (path / 'cargo-messages.jsonl').read_text().splitlines()]
    artifacts = [row for row in rows if row.get('reason') == 'compiler-artifact']
    assert all('probe' not in row.get('features', []) for row in artifacts)
    app = [row for row in artifacts if row.get('target', {}).get('name') == 'motion-tracker'
           and row['target']['kind'] == ['bin']]
    assert len(app) == 1 and app[0]['features'] == [] and app[0]['fresh'] is False
    assert app[0]['profile'] == {'opt_level': 's', 'debuginfo': 0, 'debug_assertions': False,
                                 'overflow_checks': False, 'test': False}
    header = (path / 'nuttx/nuttx').read_bytes()[:20]
    assert header[:6] == b'\x7fELF\x01\x01' and struct.unpack_from('<HH', header, 16) == (2, 94)
    actual = subprocess.check_output([readelf, '-W', '-h', '-S', str(path / 'nuttx/nuttx')], text=True)
    assert actual == (path / 'sections.txt').read_text(), f'{path.name}: stale section report'
    accounting = esp_idf_section_accounting(parse_sections(actual))
    metrics = {name: accounting[name] for name in ('loadbearing_flash_bytes', 'resident_ram_bytes')}
    metrics['unpadded_image_bytes'] = (path / 'nuttx/nuttx.bin').stat().st_size
    assert all(value > 0 for value in metrics.values())
    # Tie the frontend's binary receipts to the actual retained ELF and image.
    recorded = dict(reversed(line.split(None, 1)) for line in (path / 'binaries.sha256').read_text().splitlines())
    for suffix in ('nuttx/nuttx', 'nuttx/nuttx.bin'):
        entries = [sha for name, sha in recorded.items() if name.endswith('/' + suffix)]
        assert entries == [digest(path / suffix)], f'{path.name}: missing/stale binary receipt {suffix}'
    return {'source': identity, 'metrics': metrics, 'allocated_sections': [
        row for row in parse_sections(actual) if 'A' in row['flags']],
        'artifact_sha256': {name: digest(path / name) for name in (
            'nuttx/nuttx', 'nuttx/nuttx.bin', 'nuttx/nuttx.map', 'sections.txt',
            'abi-report.json', 'provenance.txt', 'cargo-messages.jsonl')}}


def compare(root, previous, expected, readelf):
    old, new = root / 'baseline', root / 'candidate'
    identity = source(new)
    assert identity['commit'] == subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    assert identity['tree'] == subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip()
    assert (new / 'source-tree.txt').read_text() == subprocess.check_output(['git', 'ls-tree', '-r', 'HEAD'], text=True)
    for name in SOURCE_FILES:
        assert (new / 'source' / name).read_bytes() == Path(name).read_bytes(), name
    for name in previous['matched_input_sha256']:
        assert (old / name).read_bytes() == (new / name).read_bytes(), f'unmatched release input: {name}'
    assert provenance(old) == provenance(new), 'non-source compiler/build provenance changed'
    assert 'PASS:' in (new / 'architecture.log').read_text()
    host_counts = {}
    for name in ('app-tests.log', 'navigation-tests.log'):
        counts = re.findall(r'test result: ok\. (\d+) passed; 0 failed;', (new / name).read_text())
        assert len(counts) == 1 and int(counts[0]) > 0, name
        host_counts[name] = int(counts[0])
    for name in ('host-architecture.log', 'host-hal-boundaries.log'):
        counts = re.findall(r'Ran (\d+) tests? in [^\n]+\n\nOK\b', (new / name).read_text())
        assert len(counts) == 1 and int(counts[0]) > 0, name
        host_counts[name] = int(counts[0])
    before, after = inspect(old, readelf), inspect(new, readelf)
    assert before['metrics'] == expected['metrics'], 'prior sizes did not reproduce from retained binaries'
    report = {
        'status': 'matched',
        'scope': 'Retained e54 production release versus a fresh build of the exact app-budget commit; '
                 '17 identical build-input receipts and all non-source provenance. '
                 'No probe features. QEMU runtime and physical qualification are separate.',
        'prior_run': 46339923330, 'prior_artifact': 15341442638,
        'prior_report_sha256': PREVIOUS_REPORT_SHA256,
        'matched_input_sha256': previous['matched_input_sha256'],
        'baseline': before, 'candidate': after, 'candidate_host_test_counts': host_counts,
        'metric_deltas': {key: after['metrics'][key] - value for key, value in before['metrics'].items()},
    }
    (root / 'comparison.json').write_text(json.dumps(report, indent=2) + '\n')
    print('PASS: 17 release inputs and non-source provenance match; fresh build, ABI and stack guards passed')
    for name, old_size in before['metrics'].items():
        new_size = after['metrics'][name]
        print(f'{name}: {old_size:,} -> {new_size:,} B ({new_size - old_size:+,} B)')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('evidence', type=Path)
    parser.add_argument('--baseline-only', action='store_true')
    parser.add_argument('--readelf', default='xtensa-esp32s3-elf-readelf')
    args = parser.parse_args()
    previous, expected = baseline(args.evidence)
    if not args.baseline_only:
        compare(args.evidence, previous, expected, args.readelf)


if __name__ == '__main__':
    main()
