#!/usr/bin/env python3
"""Drive the ordinary voice command through stock NuttX devices."""

import argparse
from pathlib import Path
import os
import select
import struct
import subprocess
import tempfile
import time
import zlib

ERASE = 4096
PROGRAM = 256
SLOTS = 16
SAMPLES = 320
BLOCK = 164
LED_ON = b"voice-lab LED 1\n"
LED_OFF = b"voice-lab LED 0\n"


class Console:
    def __init__(self, process):
        self.process = process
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
        deadline = time.monotonic() + seconds
        while True:
            assert forbidden not in self.pending, self.pending
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not self.read(remaining):
                break
        result = bytes(self.pending)
        self.pending.clear()
        return result

    def memory(self):
        row, = (line.split() for line in self.command(b"free").splitlines()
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

    def tap(self):
        output = self.level(True) + self.level(False)
        assert LED_ON not in output, output

    def led(self, on, output):
        marker = LED_ON if on else LED_OFF
        if marker not in output:
            self.until(marker)


def verify_records(path, clip_count=3, warmup_blocks=0):
    raw = path.read_bytes()
    assert len(raw) == SLOTS * ERASE, len(raw)
    expected_id = 1
    clips = []
    current_samples = 0
    batch_times = []
    for offset in range(0, len(raw), ERASE):
        sector = raw[offset:offset + ERASE]
        if sector == bytes([255]) * ERASE:
            continue
        header = sector[:68]
        footer = sector[-PROGRAM:][:36]
        assert header[:8] == b"NXRSREC1" and footer[:8] == b"NXRCMIT1"
        history_id, record_id, stream, first, timestamp, count, gap, length, fmt, version = (
            struct.unpack("<QQQQQIIIHH", header[8:64])
        )
        assert (history_id, record_id, gap, version) == (99, expected_id, 0, 1)
        assert timestamp > 0
        assert footer[8:24] == header[8:24]
        assert struct.unpack("<I", header[64:68])[0] == zlib.crc32(header[:64])
        payload = sector[68:68 + length]
        assert footer[24:28] == header[64:68]
        assert struct.unpack("<I", footer[28:32])[0] == zlib.crc32(payload)
        assert struct.unpack("<I", footer[32:36])[0] == zlib.crc32(footer[:32])
        if fmt == 1:
            assert count and count % SAMPLES == 0 and first == current_samples
            assert length == count // SAMPLES * BLOCK
            if current_samples == 0:
                assert stream == record_id * 2
                clip = stream
            else:
                assert stream == clip and timestamp > batch_times[-1][1]
            for index in range(count // SAMPLES):
                source_block = warmup_blocks + current_samples // SAMPLES + index
                block = payload[index * BLOCK:(index + 1) * BLOCK]
                assert block == struct.pack("<hBB", 100 + source_block, 0, 0) + bytes(160), (
                    record_id, source_block, block[:4]
                )
            batch_times.append((first, timestamp))
            current_samples += count
        else:
            assert fmt == 2 and count == 1 and length == 17 and stream == clip + 1 and first == 0
            committed, missing, reason = struct.unpack("<QQB", payload)
            assert reason == 1 and committed == current_samples and committed >= SAMPLES
            assert missing == 2**64 - 1
            clips.append((clip, committed))
            if clip_count == 3 and len(clips) == 3:
                assert len(batch_times) >= 6 and committed >= 140 * SAMPLES, (batch_times, committed)
                intervals = []
                for (first, start), (last, end) in zip(batch_times, batch_times[1:]):
                    assert last > first and end > start, batch_times
                    intervals.append((end - start) * SAMPLES / (last - first))
                first_sample, first_time = batch_times[0]
                last_sample, last_time = batch_times[-1]
                observed_hz = (last_sample - first_sample) / SAMPLES * 1_000_000 / (last_time - first_time)
                print(f"voice-lab extended cadence: {observed_hz:.3f} blocks/s across "
                      f"{len(batch_times)} durable batch starts, mean block intervals "
                      f"{min(intervals):.1f}–{max(intervals):.1f} us")
                assert 47 <= observed_hz <= 53, observed_hz
            current_samples = 0
            batch_times.clear()
        expected_id += 1
    assert len(clips) == clip_count and current_samples == 0, clips
    print(f"voice-lab: verified {len(clips)} committed clips, exact PCM block bytes: {clips}")
    return clips


def main(image):
    # Repeatably reopen the file from sample zero, with enough audio for
    # every capture. Constant, distinct blocks have a simple exact IMA oracle.
    with tempfile.TemporaryDirectory(prefix="nxrs-voice-") as directory:
        root = Path(directory)
        root.joinpath("pcm_in0_16000_1_16.pcm").write_bytes(
            b"".join(struct.pack("<h", 100 + index) * SAMPLES for index in range(250))
        )
        root.joinpath("pressed.bin").write_bytes(struct.pack("<I", 1))
        root.joinpath("released.bin").write_bytes(struct.pack("<I", 0))

        with subprocess.Popen(
            [str(image.resolve())], cwd=root, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        ) as process:
            console = Console(process)
            try:
                output = console.until(b"nsh> ")
                if b"voice assistant unavailable: Unavailable" not in output:
                    console.until(b"voice assistant unavailable: Unavailable")
                # Initial release is observed by the native button owner.
                time.sleep(0.05)
                baseline = console.command(b"ps")
                assert b"voice_wearable" in baseline and b"button" in baseline
                assert b"microphone" not in baseline and b"audio_fake" not in baseline
                idle_used, _ = console.memory()
                warm_used = None

                # Taps alone do not open the microphone. After selection
                # timeout the first held press is ignored until release.
                for _ in range(3):
                    console.tap()
                console.quiet(1.3, LED_ON)
                assert LED_ON not in console.level(True)
                console.quiet(0.4, LED_ON)
                assert LED_ON not in console.level(False)

                # PTT, one-tap memo, two-tap extended. Persistent modes
                # retain capture after the confirm release until a fresh press.
                for taps in (0, 1, 2):
                    for _ in range(taps):
                        console.tap()
                    console.led(True, console.level(True))
                    time.sleep(0.15)
                    output = console.level(False)
                    if taps:
                        assert LED_OFF not in output
                        if taps == 1:
                            active = console.command(b"ps")
                            assert b"microphone" in active and b"audio_fake" in active
                            assert LED_OFF not in active
                            active_used, active_peak = console.memory()
                        console.quiet(3.0 if taps == 2 else 0.12, LED_OFF)
                        console.led(False, console.level(True))
                        console.level(False)
                    else:
                        console.led(False, output)
                    used, _ = console.memory()
                    if warm_used is None:
                        warm_used = used
                    else:
                        assert used == warm_used, (used, warm_used)

                # Sync cannot grant an absent authenticated peer and never
                # activates the microphone.
                for _ in range(3):
                    console.tap()
                assert LED_ON not in console.level(True)
                console.quiet(0.4, LED_ON)
                assert LED_ON not in console.level(False)
                console.quiet(0.05, LED_ON)
                console.command(b"dd if=/dev/voice-records of=/audio-fixture/records.bin bs=4096 count=16")
                assert b"flash-read:0\n" in console.command(b"echo flash-read:$?")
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    main(parser.parse_args().image)
