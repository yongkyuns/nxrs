#!/usr/bin/env python3
"""Execute retained target controls in fresh QEMU instances; intended for CI."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

import oracle

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CASES = ("rust-base", "rust-full", "c-base", "c-full")


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    sys.path.insert(0, str(ROOT / "tests"))
    spec = importlib.util.spec_from_file_location("gnss_common_qemu", ROOT / "tests/nuttx-std/run.py")
    runner = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runner)
    executable = Path(shutil.which("qemu-system-xtensa")).resolve()
    provenance = {
        "runtime": "qemu-functional", "physical_latency": False,
        "qemu_sha256": digest(executable),
        "qemu_version": subprocess.check_output([executable, "--version"], text=True),
        "images": {},
    }
    try:
        for case in CASES:
            directory = evidence / case
            build = json.loads((directory / "build.json").read_text())
            if build.get("domain") != "nuttx-target" or build.get("case") != case:
                raise ValueError("wrong target build identity")
            for name, expected in json.loads((directory / "artifacts.json").read_text()).items():
                if Path(name).name != name or digest(directory / name) != expected:
                    raise ValueError("retained target artifact changed: " + name)
            runtime = directory / "runtime"
            runtime.mkdir(exist_ok=False)
            reports = []

            def verify(text, status, mode):
                statuses = re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status.replace("\r", ""), re.M)
                if statuses != ["0"]:
                    raise ValueError("target application did not exit successfully")
                reports.append(oracle.verify(text, baseline=mode.endswith("base")))

            runner.run_cases(directory / "firmware.elf", runtime,
                             [(case, "aidingbench")], verify,
                             esp32_image=directory / "firmware.merged.bin")
            if len(reports) != 1:
                raise ValueError("missing or repeated target report")
            save(directory / "behavior.json", reports[0])
            provenance["images"][case] = {
                "image_sha256": digest(directory / "firmware.merged.bin"),
                "console_sha256": digest(runtime / ("console-0-" + case + ".log")),
                "behavior_sha256": digest(directory / "behavior.json"),
            }
        save(evidence / "runtime.json", provenance)
    except Exception as error:
        provenance["error"] = str(error)
        save(evidence / "runtime-failure.json", provenance)
        raise


if __name__ == "__main__":
    main()
