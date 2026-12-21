#!/usr/bin/env python3
"""Boot the ARM proxy in QEMU and independently decode its loopback JPEGs."""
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


def run(qemu, firmware, recording, output):
    output.mkdir(parents=True, exist_ok=True)
    report_path = output / "report.json"
    report_path.unlink(missing_ok=True)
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
    transcript = captured.decode(errors="replace").replace("\r", "")
    assert "nsh>" in transcript, "NuttShell boot failed"
    result = re.search(r"PIL_QEMU_PASS delivered=(\d+) captured=(\d+) elapsed_ms=(\d+)", transcript)
    assert result and "PIL_QEMU_STOPPED" in transcript, "pipeline did not complete"
    delivered, produced, elapsed = map(int, result.groups())
    assert delivered == 40 and produced >= delivered
    heaps = re.findall(r"^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+\d+\s+\d+\s+Umem\s*$", transcript, re.MULTILINE)
    assert len(heaps) == 2, "missing heap size evidence"
    fields = ("total_bytes", "used_bytes", "free_bytes", "peak_used_bytes", "largest_free_bytes")
    before, after = [dict(zip(fields, map(int, values))) for values in heaps]
    assert 0 < before["total_bytes"] == after["total_bytes"] <= 532480, "heap exceeds Pico SRAM budget"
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
    report = {"boot": "pass", "delivered": delivered, "encoded": produced, "elapsed_ms": elapsed,
              "decoded_samples": samples, "joined_shutdown": True,
              "heap_before": before, "heap_after": after}
    report_path.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-arm")
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--recording", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    run(args.qemu, args.image, args.recording, args.output)
