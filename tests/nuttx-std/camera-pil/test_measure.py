"""Regression: decode the picture marker and an actual H.264 SEI together."""

import io
import os
import re
import subprocess
import tempfile
from threading import Event
from types import SimpleNamespace
import unittest
from pathlib import Path
from unittest.mock import patch

import av

from measure import identify, summarize, UUID
from prepare import prepare, marked, FRAME_BYTES, HEADER, MAGIC


class DecodeTest(unittest.TestCase):
    def test_stack_monitor_interleave_keeps_only_complete_metrics(self):
        from run import METRIC_FIELDS, monitor

        complete = "PIL_METRICS " + " ".join(f"{key}=1" for key in sorted(METRIC_FIELDS))
        payload = (complete + "\nPIL_METRICS epoch_us=1 wall_us=2 cpu_   14 130840 36112 person-detection\n"
                   "PID SIZE USED THREAD NAME\n13 65304 21904 camera-tls\n").encode()
        stopped = Event()

        def read(_):
            stopped.set()
            return payload

        samples, events, stacks = [], [], []
        with patch("builtins.print"):
            monitor(SimpleNamespace(in_waiting=len(payload), read=read),
                    stopped, samples, events, stacks)
        self.assertEqual(len(samples), 1)
        self.assertEqual(events, ["Incomplete PIL_METRICS sample"])
        self.assertEqual(stacks, ["PID SIZE USED THREAD NAME", "13 65304 21904 camera-tls"])

    def test_source_cache_preserves_repeated_frame_order(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "video.avi"
            source.write_bytes(b"source")
            output = source.with_suffix(".bin")
            first, second = bytes(FRAME_BYTES), bytes([17]) * FRAME_BYTES
            with patch("prepare.subprocess.check_output", return_value=first + second + first):
                result = prepare(source, output, 0, 3)
            raw = output.read_bytes()
            magic, _, _, _, frames, unique, data_offset = HEADER.unpack_from(raw)
            self.assertEqual((magic, frames, unique), (MAGIC, 3, 2))
            self.assertEqual(raw[HEADER.size:HEADER.size + frames], bytes([0, 1, 0]))
            self.assertEqual(raw[data_offset:], marked(first, 0) + marked(second, 1))
            self.assertEqual(result["cache_bytes"], 2 * FRAME_BYTES)
            self.assertTrue(result["image_marker"])
            with patch("prepare.subprocess.check_output", return_value=first + second + first):
                result = prepare(source, output, 0, 3, image_marker=False)
            self.assertFalse(result["image_marker"])
            clean = output.read_bytes()
            self.assertEqual(clean[:data_offset], raw[:data_offset])
            self.assertEqual(clean[data_offset:], first + second)

    def test_timestamp_and_image_index_are_independently_checked(self):
        raw = bytes(HEADER.size) + bytes([0, 1])
        common = dict(epoch_us=1000000, epoch_ms=100, idle0_us=0, idle1_us=0,
                      skipped=0, max_copy_us=0, total_copy_us=0, cache_heap_bytes=0,
                      user_free=100, user_largest=100, kernel_free=100, kernel_largest=100,
                      user_used=100, kernel_used=100)
        metrics = [dict(common, host_us=2000000, wall_us=1000000, delivered=1, borrowed=1),
                   dict(common, host_us=3000000, wall_us=2000000, delivered=18, borrowed=18)]
        rows = [dict(host_us=2000000, capture_ms=100, epoch="test", frame_sequence=1, marker=0, psnr=30),
                dict(host_us=3000000, capture_ms=1100, epoch="test", frame_sequence=18, marker=1, psnr=30)]
        result = summarize(rows, metrics, [], raw, 2)
        self.assertEqual((result["marker_errors"], result["capture_timeline_errors"]), (0, 0))
        rows[1].update(capture_ms=1101, marker=0)
        result = summarize(rows, metrics, [], raw, 2)
        self.assertEqual((result["marker_errors"], result["capture_timeline_errors"]), (1, 1))

    def check_marker_and_in_band_identity(self, width, height):
        sequence = 12345
        raw = bytearray([128, 128] * (width * height))
        bits = [1, 0] + [(sequence >> i) & 1 for i in range(24)]
        bits.append(sum(bits[2:]) % 2)
        cell_width = min(8, width // 27)
        for i, bit in enumerate(bits):
            for y in range(8):
                offset = (y * width + i * cell_width) * 2
                raw[offset:offset + cell_width * 2] = bytes([235 if bit else 16, 128]) * cell_width
        data = subprocess.check_output([
            os.environ.get("FFMPEG", "ffmpeg"), "-v", "error", "-f", "rawvideo",
            "-pix_fmt", "yuyv422", "-s", f"{width}x{height}", "-i", "pipe:0", "-c:v", "libx264",
            "-pix_fmt", "yuv420p", "-frames:v", "1", "-f", "h264", "pipe:1"], input=raw)
        payload = UUID + b'{"epoch":"test","frame_sequence":1,"frame_capture_ms":0}'
        rbsp = bytes([5, len(payload)]) + payload + b"\x80"
        escaped = bytearray()
        zeros = 0
        for byte in rbsp:
            if zeros >= 2 and byte <= 3:
                escaped.append(3)
                zeros = 0
            escaped.append(byte)
            zeros = zeros + 1 if byte == 0 else 0
        start = next(m.start() for m in re.finditer(b"\x00\x00\x01", data)
                     if data[m.end()] & 31 in (1, 5))
        annotated = data[:start] + b"\x00\x00\x01\x06" + escaped + data[start:]
        with av.open(io.BytesIO(annotated), format="h264") as clip:
            frame = next(clip.decode(video=0))
            marker, metadata, _ = identify(frame, width, height)
            self.assertEqual(marker, sequence)
            self.assertEqual(metadata["frame_sequence"], 1)
        with av.open(io.BytesIO(data), format="h264") as clip:
            with self.assertRaises(ValueError):
                identify(next(clip.decode(video=0)), width, height)

    def test_marker_and_in_band_identity(self):
        for width, height in ((320, 240), (160, 120)):
            with self.subTest(width=width, height=height):
                self.check_marker_and_in_band_identity(width, height)


if __name__ == "__main__":
    unittest.main()
