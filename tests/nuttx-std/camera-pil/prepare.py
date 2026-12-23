#!/usr/bin/env python3
"""Convert a recorded clip to a bounded CoreS3 raw camera fixture."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

WIDTH = 320
HEIGHT = 240
FPS = 17
FRAME_BYTES = WIDTH * HEIGHT * 2
FLASH_OFFSET = 0x500000
FLASH_LIMIT = 0xF00000
HEADER = struct.Struct("<8sIIIIII")
MAGIC = b"NXRSCAM3"
MAX_FRAMES = 68
CACHE_LIMIT = 5 * 1024 * 1024


def marked(frame, index, width=WIDTH):
    """Embed the immutable unique-image ID before installing the clip."""
    data = bytearray(frame)
    bits = [1, 0] + [(index >> bit) & 1 for bit in range(24)]
    bits.append(sum(bits[2:]) % 2)
    cell_width = min(8, width // len(bits))
    for cell, bit in enumerate(bits):
        for y in range(8):
            offset = (y * width + cell * cell_width) * 2
            data[offset:offset + cell_width * 2] = bytes([235 if bit else 16, 128]) * cell_width
    return data


def prepare(video, output, start, frames, crop=None, ffmpeg="ffmpeg", width=WIDTH, height=HEIGHT, flash_offset=FLASH_OFFSET, image_marker=True):
    if not 108 <= width <= 640 or width % 2 or not 16 <= height <= 480:
        raise ValueError("Recording dimensions must admit the image marker and YUYV pairs")
    frame_bytes = width * height * 2
    if not 1 <= frames <= MAX_FRAMES or start < 0:
        raise ValueError(f"Demand 1–{MAX_FRAMES} frames and a nonnegative start")
    filters = ([f"crop={crop}"] if crop else []) + [f"scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2:out_range=full",
            f"pad={width}:{height}:(ow-iw)/2:(oh-ih)/2", f"fps={FPS}"]
    command = [ffmpeg, "-nostdin", "-v", "error", "-ss", str(start), "-i", str(video),
               "-an", "-vf", ",".join(filters), "-frames:v", str(frames),
               "-pix_fmt", "yuyv422", "-f", "rawvideo", "pipe:1"]
    raw = subprocess.check_output(command)
    if len(raw) != frames * frame_bytes:
        raise ValueError("Recording ended before the requested complete frames")
    unique = {}
    indices = []
    for index in range(frames):
        data = raw[index * frame_bytes:(index + 1) * frame_bytes]
        indices.append(unique.setdefault(data, len(unique)))
    cache_bytes = len(unique) * frame_bytes
    if cache_bytes > CACHE_LIMIT:
        raise ValueError("Unique raw frames exceed the 5 MiB test cache; choose a shorter clip")
    data_offset = (HEADER.size + len(indices) + 63) & ~63
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as file:
        file.write(HEADER.pack(MAGIC, width, height, FPS, frames, len(unique), data_offset))
        file.write(bytes(indices))
        file.write(b"\0" * (data_offset - HEADER.size - len(indices)))
        for frame, index in unique.items():
            file.write(marked(frame, index, width) if image_marker else frame)
    manifest = {
        "version": 3, "source": video.name, "source_sha256": hashlib.sha256(video.read_bytes()).hexdigest(),
        "sha256": hashlib.sha256(output.read_bytes()).hexdigest(), "start_seconds": start,
        "crop": crop, "width": width, "height": height, "fps": FPS,
        "frames": frames, "unique_frames": len(unique), "cache_bytes": cache_bytes,
        "image_marker": image_marker,
        "data_offset": data_offset, "format": "yuyv422", "range": "full", "frame_bytes": frame_bytes,
        "flash_offset": flash_offset, "bytes": output.stat().st_size,
    }
    output.with_suffix(".json").write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--start", type=float, default=0)
    parser.add_argument("--frames", type=int, default=50)
    parser.add_argument("--crop", help="ffmpeg width:height:x:y")
    parser.add_argument("--ffmpeg", default="ffmpeg")
    parser.add_argument("--width", type=int, default=WIDTH)
    parser.add_argument("--height", type=int, default=HEIGHT)
    parser.add_argument("--flash-offset", type=lambda value: int(value, 0), default=FLASH_OFFSET)
    parser.add_argument("--no-image-marker", action="store_true", help="Keep the recorded pixels intact for visual playback")
    args = parser.parse_args()
    print(json.dumps(prepare(args.video, args.output, args.start, args.frames, args.crop, args.ffmpeg,
                             args.width, args.height, args.flash_offset, image_marker=not args.no_image_marker)))
