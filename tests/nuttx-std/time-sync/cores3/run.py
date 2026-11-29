#!/usr/bin/env python3
"""Run the public time API contract against the explicit CoreS3 clock profile."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
sys.path.insert(0, str(ROOT / "tests"))
from rtos_harness.nuttx import verify_images

def digest(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def validate(image):
    firmware = image.parents[1]
    config = firmware / "resolved.config"
    lines = set(config.read_text().splitlines())
    required = {"CONFIG_ARCH_CHIP_ESP32S3=y", "CONFIG_BUILD_FLAT=y",
                "CONFIG_ESP32S3_QEMU_IMAGE=y",
                "CONFIG_ESP32S3_DEFAULT_CPU_FREQ_MHZ=240", "CONFIG_USEC_PER_TICK=1000",
                "CONFIG_ESP32S3_SYSTIMER_CLOCK=y", "CONFIG_ARCH_HAVE_HW_SYSTIME=y",
                "CONFIG_CLOCK_TIMEKEEPING=y", "CONFIG_CLOCK_ADJTIME=y"}
    forbidden = {f"CONFIG_{name}=y" for name in (
        "SMP", "RTC", "RTC_HIRES", "PM", "SCHED_TICKLESS", "ESP32S3_TIMER2",
        "ESP32S3_TIMER3", "ESP32S3_MWDT1", "ARCH_HAVE_TIMEKEEPING")}
    if not required <= lines or forbidden & lines:
        raise ValueError("effective CoreS3 high-resolution clock profile mismatch")
    if digest(config) != digest(firmware / "nuttx/.config"):
        raise ValueError("resolved configuration differs from native build")
    abi = json.loads((firmware / "abi-report.json").read_text())
    if (abi.get("probe_abi_compatible") is not True or abi.get("errors") != []
            or abi.get("target") != "xtensa-esp32s3-nuttx"
            or abi.get("config_sha256") != digest(config)
            or abi.get("config_header_sha256") != digest(firmware / "nuttx/include/nuttx/config.h")
            or not abi.get("checks")):
        raise ValueError("missing, incompatible, or stale target ABI evidence")
    ledger = json.loads((firmware / "nuttx-patches.json").read_text())
    for name in ("0131-esp32s3-read-systimer-with-periodic-scheduler.patch",
                 "0150-clock-timekeeping-adjustment.patch",
                 "0151-clock-timekeeping-hardware-counter.patch"):
        patches = [p for p in ledger["patches"] if p["name"] == name]
        if len(patches) != 1 or patches[0]["sha256"] != digest(ROOT / "upstream/nuttx/patches" / name):
            raise ValueError(f"clock patch differs from normal-build receipt: {name}")
    selection = json.loads((firmware / "provider-selection.json").read_text())
    graph = selection["dependency_resolution"]
    if (selection.get("platform") != "esp32s3-time-sync"
            or graph.get("status") != "resolved"
            or not any(p.get("capability") == "time" and p.get("implementation") == "nuttx"
                       for p in selection.get("providers", []))
            or not all(any(p.startswith(name + " v") for p in graph["packages"])
                       for name in ("nxrs-time", "nxrs-time-sync-service"))):
        raise ValueError("explicit production time providers are missing")
    merged = image.with_name("nuttx.merged.bin")
    verify_images((firmware / "binaries.sha256").read_text(),
                  digest(image), digest(merged), digest(config))
    names = ["nuttx/nuttx", "nuttx/nuttx.merged.bin", "nuttx/.config", "resolved.config",
             "nuttx/include/nuttx/config.h",
             "abi-report.json", "nuttx-patches.json", "provider-selection.json",
             "binaries.sha256"]
    return {name: digest(firmware / name) for name in names}


def run(args):
    image = args.image.resolve()
    artifacts = validate(image)
    args.output.mkdir(parents=True, exist_ok=False)
    executable = shutil.which("qemu-system-xtensa")
    if executable is None:
        raise ValueError("pinned qemu-system-xtensa is required on PATH")
    oracle_path = HERE.parent / "oracle.py"
    harness_path = HERE.parents[1] / "run.py"
    oracle = load("cores3_time_oracle", oracle_path)
    harness = load("cores3_time_runner", harness_path)
    icount = ["-accel", "tcg,thread=single", "-icount", f"shift={args.icount_shift},sleep=off"]
    original = harness.qemu_command
    harness.qemu_command = lambda *a, **k: original(*a, **k) + icount
    drivers = {str(path.relative_to(ROOT)): digest(path) for path in
               (Path(__file__), oracle_path, harness_path, ROOT / "tests/rtos_harness/nuttx.py")}
    driver_commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    for name, value in drivers.items():
        committed = subprocess.check_output(["git", "show", f"{driver_commit}:{name}"], cwd=ROOT)
        if hashlib.sha256(committed).hexdigest() != value:
            raise ValueError(f"commit the qualification driver before capture: {name}")
    summary = {"schema": 1, "profile": "esp32s3-systimer", "variant": "controller",
               "artifacts": artifacts, "drivers": drivers, "driver_commit": driver_commit,
               "runs": [], "qualified": False,
               "qemu_version": subprocess.check_output([executable, "--version"], text=True),
               "qemu_sha256": digest(executable), "qemu_clock_options": icount,
               "virtual_ns_per_instruction": 1 << args.icount_shift, "cycle_accurate": False,
               "physical_accuracy_or_retention_qualified": False}

    def verify(text, status, _mode):
        if re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status.replace("\r", ""), re.M) != ["0"]:
            raise ValueError("production time API fixture did not return success")
        summary["runs"].append(oracle.analyze(text, "controller", profile="esp32s3-systimer"))

    try:
        harness.run_cases(image, args.output / "captures",
                          [("controller", "time_sync")] * args.repeat, verify,
                          esp32_image=image.with_name("nuttx.merged.bin"))
        if validate(image) != artifacts or any(digest(ROOT / name) != value for name, value in drivers.items()):
            raise ValueError("firmware or qualification driver changed during capture")
        summary["qualified"] = len(summary["runs"]) == args.repeat and all(r["qualified"] for r in summary["runs"])
    except Exception as error:
        summary["error"] = str(error)
        raise
    finally:
        (args.output / "analysis.json").write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    print(f"CoreS3 public time APIs qualified={summary['qualified']}: {args.output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeat", type=int, choices=range(1, 11), default=3)
    parser.add_argument("--icount-shift", type=int, choices=(2, 3), default=3,
                        help="default 8 ns/instruction; shift 2 retains the 4 ns diagnostic control")
    run(parser.parse_args())
