"""Shared selection and runtime checks for native QEMU and ESP-EMU."""

import json
import re


REPORT = "IMU_QEMU PASS samples=12 overflow=1 reopens=3"
BUSES = {
    "i2c": "/dev/i2c0",
    "spi": "/dev/spi2",
}
SENSORS = {
    "bmi270": ("bosch,bmi270", "Bmi270", 100_000, "interrupt"),
    "lsm6dso": ("st,lsm6dso", "Lsm6dso", 104_000, "periodic"),
}


def verify_selection(output, sensor_name, bus):
    selection = json.loads((output / "provider-selection.json").read_text())
    graph = selection["resolved-composition"]["graph"]
    sensor = graph["devices"][graph["aliases"]["imu"]]
    resource = graph["resources"][sensor["bus"]]
    path = BUSES[bus]
    compatible, implementation, _, wake = SENSORS[sensor_name]
    if bus == "spi":
        implementation += "Spi"
    assert (resource["kind"], resource["device"], graph["imu_implementation"]) == (
        bus, path, implementation)
    assert sensor["compatible"] == compatible
    assert sensor["wake"]["kind"] == wake
    assert set(selection["driver_features"]) == {f"nxrs-device/{sensor_name}", f"nxrs-device/{bus}"}


def verify(text, status, sensor_name, bus):
    assert not re.search(r"panic|assertion failed", text, re.IGNORECASE), text
    path = BUSES[bus]
    routes = [line for line in text.splitlines() if line.startswith("IMU_FIXTURE ")]
    assert routes == [f"IMU_FIXTURE sensor={sensor_name} bus={bus} path={path}"], text
    rates = [line for line in text.splitlines() if line.startswith("IMU_RATE ")]
    assert rates == [f"IMU_RATE rate_millihz={SENSORS[sensor_name][2]}"], text
    progress_fault = "InterruptTimeout" if SENSORS[sensor_name][3] == "interrupt" else "SampleTimeout"
    assert [line for line in text.splitlines() if line.startswith("IMU_PROGRESS_FAULT ")] == [
        f"IMU_PROGRESS_FAULT {progress_fault}"]
    assert [line for line in text.splitlines() if line.startswith("IMU_STEADY_PROGRESS_FAULT ")] == [
        f"IMU_STEADY_PROGRESS_FAULT {progress_fault}"]
    assert [line for line in text.splitlines() if line.startswith("IMU_JITTER ")] == [
        "IMU_JITTER PASS samples=24 fault=SampleTimeout"], text
    reports = [line for line in text.splitlines() if line.startswith("IMU_QEMU ")]
    assert reports == [REPORT], text
    assert re.findall(r"^NXRS_STATUS_([0-9]+)\s*$", status, re.M) == ["0"], status
