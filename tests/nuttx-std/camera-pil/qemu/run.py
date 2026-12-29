#!/usr/bin/env python3
"""Exercise the compact camera path in an ARM guest or on a Pico USB console."""
import argparse
import io
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import time
import sys

import av

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from measure import luma_psnr
from prepare import HEADER, FPS


def run_qemu(qemu, firmware, output):
    command = [qemu, "-machine", "mps2-an521", "-display", "none", "-serial", "stdio",
               "-monitor", "none", "-nic", "none", "-no-reboot", "-kernel", str(firmware)]
    captured = bytearray()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        try:
            selector = selectors.DefaultSelector()
            selector.register(process.stdout, selectors.EVENT_READ)
            commands = (b"free\n", b"cam_pil_qemu\n", b"free\n")
            sent = 0
            deadline = time.monotonic() + 120
            while time.monotonic() < deadline:
                if not selector.select(timeout=.5):
                    if process.poll() is not None:
                        break
                    continue
                data = os.read(process.stdout.fileno(), 32768)
                if not data:
                    break
                captured.extend(data)
                prompts = captured.count(b"nsh>")
                if prompts > sent:
                    if sent == len(commands):
                        break
                    if sent == 0:
                        print("NuttShell booted; checking heap and starting compact Home Cam test", flush=True)
                    # Allow the guest's serial FIFO to drain, as in the common
                    # NuttX QEMU console runner.
                    time.sleep(.02)
                    for byte in commands[sent]:
                        process.stdin.write(bytes((byte,)))
                        process.stdin.flush()
                        time.sleep(.01)
                    sent += 1
                if (re.search(rb"PIL_QEMU_FAIL[^\n]*\n", captured)
                        or b"dump_tasks:" in captured):
                    break
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            (output / "console.log").write_bytes(captured)
    return captured


def run_pico(port, output):
    import serial

    captured = bytearray()
    with serial.Serial(port, 115200, timeout=.1, write_timeout=2, exclusive=True) as console:
        def receive(marker, deadline):
            response = bytearray()
            while time.monotonic() < deadline:
                data = console.read(4096)
                response.extend(data)
                captured.extend(data)
                if b"PIL_QEMU_FAIL" in response or b"dump_tasks:" in response:
                    raise RuntimeError("guest reported a failure")
                position = response.find(marker)
                if position >= 0 and b"nsh>" in response[position:]:
                    return True
            return False

        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                # USB NSH starts only after three consecutive newlines.
                console.write(b"\n\n\n")
                console.flush()
                if receive(b"nsh>", time.monotonic() + .5):
                    break
            else:
                raise RuntimeError("Pico NuttShell did not become ready")
            print("Pico NuttShell ready; checking heap and starting compact Home Cam test", flush=True)
            for command, marker, timeout in ((b"free\n", b"Umem", 5),
                                             (b"cam_pil_qemu\n", b"PIL_QEMU_STOPPED", 60),
                                             (b"free\n", b"Umem", 5)):
                for byte in command:
                    console.write(bytes((byte,)))
                    console.flush()
                    time.sleep(.01)
                if not receive(marker, time.monotonic() + timeout):
                    raise RuntimeError(f"Pico did not complete {command!r}")
        finally:
            (output / "console.log").write_bytes(captured)
    return captured


def validate(captured, recording, report_path):
    transcript = captured.decode(errors="replace").replace("\r", "")
    assert "nsh>" in transcript, "NuttShell boot failed"
    result = re.search(r"PIL_QEMU_PASS delivered=(\d+) captured=(\d+) elapsed_ms=(\d+)", transcript)
    assert result and "PIL_QEMU_STOPPED" in transcript, "pipeline did not complete"
    delivered, produced, elapsed = map(int, result.groups())
    sessions = [tuple(map(int, values)) for values in re.findall(
        r"PIL_QEMU_SESSION delivered=(\d+) first=(\d+) last=(\d+) detection=person",
        transcript)]
    assert len(sessions) == 2
    assert all(count >= 20 and last >= first for count, first, last in sessions)
    assert sessions[1][1] > sessions[0][2], "reconnect replayed an old frame"
    assert delivered == sum(count for count, _, _ in sessions) and produced >= delivered + 2
    assert transcript.count("PIL_QEMU_OLD_CLIENT_CLOSED") == 1
    offline = re.findall(r"PIL_QEMU_OFFLINE_CAPTURE before=(\d+) after=(\d+) detection=unavailable", transcript)
    assert len(offline) == 1
    before_offline, after_offline = map(int, offline[0])
    assert after_offline >= before_offline + 3
    heaps = re.findall(r"^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+\d+\s+\d+\s+Umem\s*$", transcript, re.MULTILINE)
    assert len(heaps) == 2, "missing heap size evidence"
    fields = ("total_bytes", "used_bytes", "free_bytes", "peak_used_bytes", "largest_free_bytes")
    before, after = [dict(zip(fields, map(int, values))) for values in heaps]
    assert 0 < before["total_bytes"] == after["total_bytes"] <= 532480, "heap exceeds Pico SRAM budget"
    # The measured warm-up retained 56 bytes. Allow 512 bytes for small
    # native one-time bookkeeping while guarding joined worker/buffer leaks.
    assert after["used_bytes"] <= before["used_bytes"] + 512, "camera resources leaked"
    assert after["largest_free_bytes"] >= before["largest_free_bytes"] - 512, "camera heap fragmented"

    epoch = int(re.search(r"PIL_QEMU_EPOCH epoch_ms=(\d+)", transcript)[1])
    raw = recording.read_bytes()
    _, width, height, _, count, _, _ = HEADER.unpack_from(raw)
    samples = []
    for seq, stamp, encoded in re.findall(r"PIL_JPEG sequence=(\d+) capture_ms=(\d+) data=([0-9a-f]+)", transcript):
        seq, stamp = int(seq), int(stamp)
        sample = round((stamp - epoch) * FPS / 1000)
        assert sample >= 0 and stamp == epoch + sample * 1000 // FPS
        expected = raw[HEADER.size + sample % count]
        with av.open(io.BytesIO(bytes.fromhex(encoded)), format="mjpeg") as source:
            image = next(source.decode(video=0)).to_ndarray(format="gray")
        assert image.shape == (height, width)
        cell = min(8, width // 27)
        margin = cell // 4
        bits = [int(image[2:6, i * cell + margin:(i + 1) * cell - margin].mean() >= 128) for i in range(27)]
        assert bits[:2] == [1, 0] and sum(bits[2:26]) % 2 == bits[26]
        marker = sum(bit << i for i, bit in enumerate(bits[2:26]))
        assert marker == expected, (marker, expected)
        psnr = luma_psnr(image, raw, marker)
        assert psnr >= 20
        samples.append({"sequence": seq, "capture_ms": stamp, "source_index": marker, "psnr_db": psnr})
    assert len(samples) == 6, "missing independently decoded JPEGs"
    for _, first, last in sessions:
        assert sum(first <= sample["sequence"] <= last for sample in samples) == 3
    assert all(a["sequence"] < b["sequence"] and a["capture_ms"] < b["capture_ms"]
               for a, b in zip(samples, samples[1:])), "stale or repeated frames after reconnect"
    report = {"boot": "pass", "delivered": delivered, "encoded": produced, "elapsed_ms": elapsed,
              "sessions": sessions,
              "decoded_samples": samples, "joined_shutdown": True, "network_recovery": True, "detection_failure_recovery": True,
              "heap_before": before, "heap_after": after}
    report_path.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-arm")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--image", type=Path)
    source.add_argument("--port", help="Pico USB serial console for the loopback firmware")
    parser.add_argument("--recording", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    report_path = args.output / "report.json"
    report_path.unlink(missing_ok=True)
    if args.port:
        captured = run_pico(args.port, args.output)
    else:
        captured = run_qemu(args.qemu, args.image, args.output)
    validate(captured, args.recording, report_path)
