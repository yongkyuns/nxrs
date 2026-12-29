#!/usr/bin/env python3
"""Drive the ordinary voice command through stock NuttX devices."""

import argparse
from pathlib import Path
import os
import re
import select
import struct
import subprocess
import sys
import tempfile
import time

from recording_checks import sample_pcm, verify_records

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware

LED_ON = b"voice-lab LED 1\n"
LED_OFF = b"voice-lab LED 0\n"


class Console:
    def __init__(self, process, root):
        self.process = process
        self.root = root
        self.pending = bytearray()

    def read(self, timeout):
        if not select.select([self.process.stdout], [], [], timeout)[0]:
            return False
        chunk = os.read(self.process.stdout.fileno(), 4096)
        if not chunk:
            raise RuntimeError("SIM stopped: " + self.pending.decode(errors="replace"))
        chunk = chunk.replace(b"\r", b"")
        print(chunk.decode(errors="replace"), end="", flush=True)
        self.pending.extend(chunk)
        if len(self.pending) > 64 * 1024:
            raise RuntimeError("Unexpected console output")
        return True

    def until(self, marker, timeout=10):
        deadline = time.monotonic() + timeout
        while marker not in self.pending:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not self.read(remaining):
                raise TimeoutError(f"Waiting for {marker!r}: {self.pending!r}")
        end = self.pending.index(marker) + len(marker)
        result = bytes(self.pending[:end])
        del self.pending[:end]
        return result

    def command(self, line):
        self.process.stdin.write(line + b"\n")
        self.process.stdin.flush()
        return self.until(b"nsh> ")

    def quiet(self, seconds, forbidden):
        # The product uses the guest clock. Let the guest execute the wait
        # so that a delayed host read cannot shorten the observation window.
        result = self.command(f"usleep {int(seconds * 1_000_000)}; echo voice-wait:$?".encode())
        assert b"voice-wait:0" in result.splitlines(), result
        assert forbidden not in result, result
        return result

    def wait_idle(self):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            result = self.command(b"ps")
            waiting = [line.split() for line in result.splitlines() if b"Waiting" in line.split()]
            if all(any(name in row for row in waiting)
                   for name in (b"voice_wearable", b"button")):
                assert b"microphone" not in result and b"audio_fake" not in result
                return result
            self.quiet(0.01, LED_ON)
        raise TimeoutError("Voice and button tasks did not become idle")

    def memory(self, output=None):
        if output is None:
            output = self.command(b"free")
        row, = (line.split() for line in output.splitlines()
                if line.rstrip().endswith(b"Umem"))
        total, used, free, peak = map(int, row[:4])
        assert used + free == total and used <= peak <= total, row
        return used, peak

    def level(self, pressed):
        file = b"/audio-fixture/pressed.bin" if pressed else b"/audio-fixture/released.bin"
        output = self.command(b"dd if=" + file + b" of=/dev/ubutton bs=4 count=1")
        output += self.command(b"echo button-write:$?")
        assert b"button-write:0\n" in output, output
        return output

    @staticmethod
    def button_lines(level):
        return [f"dd if=/audio-fixture/{level}.bin of=/dev/ubutton bs=4 count=1",
                "echo button-write:$?"]

    @staticmethod
    def wait_lines(microseconds):
        return [f"usleep {microseconds}", "echo gesture-wait:$?"]

    def gesture_lines(self, taps, confirm):
        lines = []
        for _ in range(taps):
            for level in ("pressed", "released"):
                lines.extend(self.button_lines(level))
                lines.extend(self.wait_lines(50_000))
        if confirm:
            lines.extend(self.button_lines("pressed"))
        return lines

    def script(self, lines):
        # The entire action runs in the guest, avoiding host delays between
        # a button edge, gesture confirmation, capture and the stop edge.
        (self.root / "gesture.sh").write_text("\n".join(lines) + "\n")
        result = self.command(b"sh /audio-fixture/gesture.sh")
        output_lines = result.splitlines()
        assert output_lines.count(b"button-write:0") == lines.count("echo button-write:$?"), result
        assert output_lines.count(b"gesture-wait:0") == lines.count("echo gesture-wait:$?"), result
        return result

    def gesture(self, taps, confirm=False):
        result = self.script(self.gesture_lines(taps, confirm))
        if not confirm:
            assert LED_ON not in result, result
        return result

    def record_clip(self, taps):
        lines = self.gesture_lines(taps, confirm=True)
        # The 300 ms confirmation deadline belongs to the product. Hold
        # past it with room for task scheduling, then retain the measured
        # recording workload entirely within guest time.
        lines.extend(self.wait_lines(650_000))
        if taps == 0:
            lines.append("echo VOICE_STOP_REQUEST")
            lines.extend(self.button_lines("released"))
        else:
            lines.extend(self.button_lines("released"))
            lines.extend(self.wait_lines(50_000))
            if taps == 1:
                lines.extend(("ps", "free"))
            lines.extend(self.wait_lines(3_000_000 if taps == 2 else 120_000))
            lines.append("echo VOICE_STOP_REQUEST")
            lines.extend(self.button_lines("pressed"))
            lines.extend(self.wait_lines(50_000))
            lines.extend(self.button_lines("released"))
        lines.extend(self.wait_lines(50_000))
        result = self.led(False, self.script(lines))
        assert result.count(LED_ON) == result.count(LED_OFF) == 1, result
        assert result.index(LED_ON) < result.index(b"VOICE_STOP_REQUEST\n") < result.index(LED_OFF), result
        return result

    def observe(self, marker, output=b"", timeout=10):
        if marker not in output:
            output += self.until(marker, timeout)
        return output

    def led(self, on, output):
        return self.observe(LED_ON if on else LED_OFF, output)

    def power_read(self, mode, output=b""):
        marker = f"voice-lab power {mode}\n".encode()
        return self.observe(marker, output)


def main(image, records_output=None):
    # Repeatably reopen the file from sample zero, with enough audio for
    # every capture. Constant, distinct blocks have a simple exact IMA oracle.
    with tempfile.TemporaryDirectory(prefix="nxrs-voice-") as directory:
        root = Path(directory)
        root.joinpath("pcm_in0_16000_1_16.pcm").write_bytes(
            sample_pcm()
        )
        root.joinpath("pressed.bin").write_bytes(struct.pack("<I", 1))
        root.joinpath("released.bin").write_bytes(struct.pack("<I", 0))
        def power(mode):
            pending = root / "power.next"
            pending.write_bytes(bytes([mode]))
            pending.replace(root / "power.bin")

        power(0)

        with subprocess.Popen(
            [str(image.resolve())], cwd=root, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        ) as process:
            console = Console(process, root)
            try:
                output = console.until(b"nsh> ")
                if b"voice assistant unavailable: Unavailable" not in output:
                    console.until(b"voice assistant unavailable: Unavailable")
                # Both owners have processed startup and are waiting.
                baseline = console.wait_idle()
                assert b"voice_wearable" in baseline and b"button" in baseline
                assert b"microphone" not in baseline and b"audio_fake" not in baseline
                idle_used, _ = console.memory()
                warm_used = None

                # Taps alone do not open the microphone. After selection
                # timeout the first held press is ignored until release.
                console.gesture(3)
                console.quiet(1.3, LED_ON)
                assert LED_ON not in console.level(True)
                console.quiet(0.4, LED_ON)
                assert LED_ON not in console.level(False)
                console.quiet(0.05, LED_ON)

                # PTT, one-tap memo, two-tap extended. Persistent modes
                # retain capture after the confirm release until a fresh press.
                for taps in (0, 1, 2):
                    result = console.record_clip(taps)
                    if taps == 1:
                        assert b"microphone" in result and b"audio_fake" in result
                        active_used, active_peak = console.memory(result)
                    used, _ = console.memory()
                    if warm_used is None:
                        warm_used = used
                    else:
                        assert used == warm_used, (used, warm_used)

                # Sync cannot grant an absent authenticated peer and never
                # activates the microphone.
                assert LED_ON not in console.gesture(3, confirm=True)
                console.quiet(0.4, LED_ON)
                assert LED_ON not in console.level(False)
                console.quiet(0.05, LED_ON)
                console.command(b"dd if=/dev/voice-records of=/audio-fixture/records.bin bs=4096 count=16")
                assert b"flash-read:0\n" in console.command(b"echo flash-read:$?")
                if records_output is not None:
                    records_output.write_bytes((root / "records.bin").read_bytes())
                verify_records(root / "records.bin")
                retired = console.command(b"ps")
                assert b"voice_wearable" in retired and b"button" in retired
                assert b"microphone" not in retired and b"audio_fake" not in retired
                final_used, peak = console.memory()
                assert final_used == warm_used and active_used > warm_used
                print(f"voice-lab heap: idle={idle_used} warm={warm_used} "
                      f"active={active_used} active_peak={active_peak} "
                      f"final={final_used} peak={peak} bytes (whole SIM)")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()

        # A fresh kernel keeps the recording-capacity oracle independent of
        # power-loss testing. The same firmware and device models are used.
        power(0)
        with subprocess.Popen(
            [str(image.resolve())], cwd=root, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        ) as process:
            console = Console(process, root)
            try:
                output = console.until(b"nsh> ")
                if b"voice assistant unavailable: Unavailable" not in output:
                    console.until(b"voice assistant unavailable: Unavailable")
                console.wait_idle()
                # Use the actual PMIC register path. Active capture must stop
                # within the power refresh bound, and a held button must not
                # restart it when charging resumes.
                power(1)
                active_power = console.led(True, console.power_read(1, console.level(True)))
                stopped = console.led(False, console.power_read(2, active_power))
                # Check the power refresh plus retirement bound in the
                # guest's monotonic time, excluding host console delays.
                good_reads = re.findall(rb"voice-lab power-time 1 (\d+)", stopped)
                depleted = re.search(rb"voice-lab power-time 2 (\d+)", stopped)
                retired = re.search(rb"voice-lab LED-time 0 (\d+)", stopped)
                assert good_reads and depleted and retired, (active_power, stopped)
                start, read, end = int(good_reads[-1]), int(depleted[1]), int(retired[1])
                assert start <= read <= end <= start + 3_000_000, (start, read, end)
                power(3)
                console.quiet(1.3, LED_ON)
                console.level(False)
                console.quiet(0.15, LED_ON)
                console.led(True, console.power_read(3, console.level(True)))
                console.led(False, console.level(False))
                # A failed bus snapshot is treated as unavailable power.
                power(4)
                assert LED_ON not in console.power_read(4, console.level(True))
                console.quiet(1.3, LED_ON)
                assert LED_ON not in console.level(False)
                console.quiet(0.15, LED_ON)
                power(0)
                console.led(True, console.power_read(0, console.level(True)))
                console.led(False, console.level(False))
                assert b"microphone" not in console.command(b"ps")
                print("VOICE_POWER_PASS depletion charging gauge-failure restored")
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, nargs="?")
    parser.add_argument("--build-dir", type=Path, help="Build the ordinary voice firmware before running")
    parser.add_argument("--records-output", type=Path, help="Retain raw records before checking them")
    args = parser.parse_args()
    if (args.image is None) == (args.build_dir is None):
        parser.error("choose an existing image or --build-dir")
    if args.build_dir is not None:
        build_firmware(args.build_dir, "--app", "voice-wearable", "--profile", "nuttx-sim-voice",
                       helpers=(HERE / "sim_init.c", HERE.parent / "recording/recording_fixture.c"))
        args.image = args.build_dir / "nuttx/nuttx"
    main(args.image, args.records_output)
