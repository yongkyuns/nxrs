#!/usr/bin/env python3
"""Run both real GDB cases on fresh QEMU instances using the exact built ELF."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(args, mode):
    out = (args.output / mode).resolve()
    out.mkdir(parents=True, exist_ok=False)
    build = args.build.resolve()
    elf = build / "nuttx/nuttx"
    helper = build / "nuttx/tools/pynuttx"
    config = build / "nuttx/.config"
    assert "CONFIG_BUILD_FLAT=y" in config.read_text().splitlines()
    assert "CONFIG_SMP=y" not in config.read_text().splitlines()
    image = elf if args.arch == "arm" else build / "nuttx/nuttx.merged.bin"
    source = HERE / "src/main.rs"
    inputs = [elf, image, config, source, HERE / "probe.py", HERE / "qualify.py",
              helper / "nxgdb/thread.py", helper / "nxgdb/utils.py"]
    ledger = build / "nuttx-patches.json"
    assert ledger.is_file()
    inputs.append(ledger)
    before = {str(path): sha(path) for path in inputs}
    with tempfile.TemporaryDirectory(prefix="nxrs-gdb-") as temp:
        uart = str(Path(temp) / "uart")
        for suffix in (".in", ".out"):
            os.mkfifo(uart + suffix)
        tx = os.open(uart + ".in", os.O_RDWR | os.O_NONBLOCK)
        rx = os.open(uart + ".out", os.O_RDWR | os.O_NONBLOCK)
        qemu = [str(args.qemu)]
        if args.arch == "arm":
            qemu += ["-M", "mps2-an521", "-kernel", str(elf)]
        else:
            qemu += ["-machine", "esp32s3", "-smp", "2", "-snapshot",
                     "-drive", f"file={image},if=mtd,format=raw"]
        qemu += ["-display", "none", "-serial", "pipe:" + uart, "-monitor", "none",
                 "-nic", "none", "-no-reboot", "-S", "-gdb", "stdio"]
        settings = dict(mode=mode, output=str(out), qemu=qemu, helper=str(helper), source=str(source))
        settings_file = out / "settings.json"
        settings_file.write_text(json.dumps(settings, indent=2))
        env = dict(os.environ, NXRS_GDB_SETTINGS=str(settings_file))
        command = [str(args.gdb), "-nx", "-nh", "-batch", "-q", str(elf),
                   "-x", str(HERE / "probe.py")]
        serial = bytearray()
        with (out / "gdb.log").open("wb") as log:
            process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT,
                                       env=env, start_new_session=True)

            def pump(timeout):
                if select.select([rx], [], [], timeout)[0]:
                    serial.extend(os.read(rx, 65536))
                    assert len(serial) < 1024 * 1024, "unexpected UART flood"

            def wait(predicate, description):
                deadline = time.monotonic() + 90
                while not predicate():
                    pump(0.05)
                    if time.monotonic() >= deadline or (process.poll() is not None and not predicate()):
                        raise RuntimeError("failed to observe " + description)

            def send(cmd):
                time.sleep(0.15)
                assert os.write(tx, cmd + b"\n") == len(cmd) + 1

            try:
                wait(lambda: (out / "ready").exists() and b"nsh> " in serial, "boot")
                send(b"dl_probe " + mode.encode())
                if mode == "control":
                    wait(lambda: b"DL_CONTROL_JOIN value=20749" in serial and
                         bytes(serial).endswith((b"nsh> ", b"nsh> \x1b[K")), "join and prompt")
                    send(b"echo DL_STATUS_$?")
                    wait(lambda: b"DL_STATUS_0\n" in bytes(serial).replace(b"\r", b""), "shell status")
                wait(lambda: process.poll() is not None, "GDB completion")
                for _ in range(4):
                    pump(0.05)
                assert process.returncode == 0, process.returncode
                result = json.loads((out / "probe.json").read_text())
                assert result["passed"] and len(result["frames"]) == (2 if mode == "deadlock" else 1)
                assert all(p["before"] == p["after"] for p in result["phases"])
                if mode == "deadlock":
                    assert b"DL_COLLECTOR_ALIVE" in serial
                assert not any(marker in serial for marker in (b"panicked at", b"Assertion failed"))
                assert before == {str(path): sha(path) for path in inputs}
                (out / "receipt.json").write_text(json.dumps(dict(inputs=before, gdb=command,
                    qemu=qemu, gdb_sha256=sha(args.gdb), qemu_sha256=sha(args.qemu)), indent=2))
                print(f"PASS {args.arch} {mode}", flush=True)
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait()
                (out / "console.log").write_bytes(serial)
                os.close(tx)
                os.close(rx)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=["arm", "esp"], required=True)
    for name in ("build", "output", "qemu", "gdb"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    for mode in ("deadlock", "control"):
        run(args, mode)
