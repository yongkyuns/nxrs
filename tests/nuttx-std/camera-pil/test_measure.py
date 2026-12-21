"""Regression: decode the picture marker and an actual H.264 SEI together."""

import io
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import av

from measure import identify, UUID
from prepare import prepare, FRAME_BYTES, HEADER, MAGIC


class DecodeTest(unittest.TestCase):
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
            self.assertEqual(raw[data_offset:], first + second)
            self.assertEqual(result["cache_bytes"], 2 * FRAME_BYTES)

    def test_marker_and_in_band_identity(self):
        sequence = 12345
        raw = bytearray([128, 128] * (320 * 240))
        bits = [1, 0] + [(sequence >> i) & 1 for i in range(24)]
        bits.append(sum(bits[2:]) % 2)
        for i, bit in enumerate(bits):
            for y in range(8):
                offset = (y * 320 + i * 8) * 2
                raw[offset:offset+16] = bytes([235 if bit else 16, 128]) * 8
        data = subprocess.check_output([
            os.environ.get("FFMPEG", "ffmpeg"), "-v", "error", "-f", "rawvideo",
            "-pix_fmt", "yuyv422", "-s", "320x240", "-i", "pipe:0", "-c:v", "libx264",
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
            marker, metadata, _ = identify(frame)
            self.assertEqual(marker, sequence)
            self.assertEqual(metadata["frame_sequence"], 1)
        with av.open(io.BytesIO(data), format="h264") as clip:
            with self.assertRaises(ValueError):
                identify(next(clip.decode(video=0)))


if __name__ == "__main__":
    unittest.main()
