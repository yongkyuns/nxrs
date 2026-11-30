#!/usr/bin/env python3
"""Retain observations after the existing aiding scenario; leave its oracle unchanged."""
import hashlib
import json
from pathlib import Path
import sys
import time


def jsonable(value):
    if isinstance(value, bytes):
        return value.hex()
    if isinstance(value, dict):
        return {str(key): jsonable(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [jsonable(item) for item in value]
    return value


def main():
    report = Path(sys.argv[1])
    runner = Path.cwd() / 'tests/nuttx-std/tracker-sim/time_aiding.py'
    sys.path.insert(0, str(runner.parent))
    import time_aiding

    observations = []
    exercise = time_aiding.Scenario.exercise

    async def observed(scenario, guest, panel, phone, args):
        started = time.monotonic_ns()
        passed = False
        try:
            result = await exercise(scenario, guest, panel, phone, args)
            passed = True
            return result
        finally:
            # Inspect only after the existing scenario returns or fails. No guest
            # commands, packet injection, new timing probes or altered assertions.
            source = scenario.source
            records = getattr(source, 'records', {})
            observations.append({
                'case': source.case,
                'passed_existing_oracle': passed,
                'scenario_host_seconds': (time.monotonic_ns() - started) / 1e9,
                'source_corpus_sha256': hashlib.sha256(source.body).hexdigest()
                if hasattr(source, 'body') else None,
                'source_orbital_records': jsonable(records),
                'queries': jsonable(source.queries),
                'configuration_writes': jsonable(guest.gnss.writes),
                'time_seeds': jsonable(guest.gnss.time_aids),
                'orbital_frames': [record['frame'].hex() for record in guest.gnss.orbit_aids],
                'all_aiding_frames': [frame.hex() for frame in guest.gnss.aiding_frames],
                'usb_reports': len(guest.samples),
                'final_session_ble_reports': len(scenario.ble),
                'final_session_collector_reports': len(scenario.frames),
            })
            report.parent.mkdir(parents=True, exist_ok=True)
            report.write_text(json.dumps(observations, indent=2) + '\n')

    time_aiding.Scenario.exercise = observed
    sys.argv = [str(runner), *sys.argv[2:]]
    time_aiding.main()


if __name__ == '__main__':
    main()
