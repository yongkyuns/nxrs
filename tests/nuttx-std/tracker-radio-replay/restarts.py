"""Check same-boot CoreS3 tracker restarts from the physical fixture outputs."""
import argparse
from dataclasses import asdict
import json
from pathlib import Path
import re
import sys

from iphone import verify_recording

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "host"))
from test_nuttx_memory import parse_meminfo, validate_heap_cycles


def check(directory):
    console = (directory / "serial.log").read_text()
    assert re.findall(r"NXRS_RESTART complete=(\d+) result=ExitCode\(unix_exit_status\(0\)\)", console) == ["1", "2", "3", "4"]
    assert console.count("NXRS_REPLAY_WIFI cycle=20 passed") == 4

    snapshots = [
        parse_meminfo(body)
        for body in re.findall(r"NXRS_RESTART_HEAP stage=cycle-joined\n([^\n]*\n[^\n]*\n[^\n]*)", console)
    ]
    assert len(snapshots) == 4
    cold = parse_meminfo(console.split("NXRS_RESTART_HEAP stage=cold\n", 1)[1].split("NXRS_RESTART begin=", 1)[0])
    # Rust and PSRAM-backed resources must return to the warmed allocation
    # count and usable free block exactly. Native Wi-Fi management records can
    # change by small amounts across associations; bound both heap drift and
    # fragmentation within one 256-byte allocation after warmup.
    validate_heap_cycles(
        "motion-tracker", {"Umem": cold["Umem"]}, {"Umem": snapshots[0]["Umem"]},
        [{"Umem": row["Umem"]} for row in snapshots[1:]],
    )
    sram = [row["Kmem"] for row in snapshots]
    assert all(row.total == sram[0].total for row in sram)
    assert max(row.used for row in sram) - min(row.used for row in sram) <= 256, sram
    assert min(row.maxfree for row in sram) >= sram[0].maxfree - 256, sram

    phones = []
    for cycle in range(1, 5):
        recording = directory / f"phone-{cycle}"
        status = json.loads((recording / "phone-qualification.json").read_text())
        assert verify_recording(recording / "phone.ndjson", status, seconds=40, minimum_imu_hz=95)
        phones.append(status["streams"])

    stacks = {}
    for name, reserved, used in re.findall(
        r"NXRS_REPLAY_STACK elapsed=\d+ name=([^\n]+)\n"
        r"StackAlloc:[^\n]+\nStackBase:[^\n]+\nStackSize:\s+(\d+)\nStackUsed:\s+(\d+)",
        console,
    ):
        capacity, peak = int(reserved), int(used)
        if name not in stacks or (capacity - peak) / capacity < stacks[name]["headroom"]:
            stacks[name] = {"capacity": capacity, "peak": peak, "headroom": (capacity - peak) / capacity}
    for name in ("tracker-restart", "telemetry-store", "tracker-comms", "fusion-service",
                 "imu-acquire", "gnss-acquire", "touch", "BT_HCI_Tx",
                 "BT_Conn_Tx", "btController", "esp_timer", "hpwork", "lpwork"):
        assert stacks[name]["headroom"] >= 0.15, (name, stacks[name])

    return {
        "cold": {name: asdict(row) for name, row in cold.items()},
        "joined": [{name: asdict(row) for name, row in snapshot.items()} for snapshot in snapshots],
        "phones": phones,
        "stacks": stacks,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    results = check(args.directory)
    print(json.dumps(results, indent=2))
    (args.directory / "restart-results.json").write_text(json.dumps(results, indent=2) + "\n")
