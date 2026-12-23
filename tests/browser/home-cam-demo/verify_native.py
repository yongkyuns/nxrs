#!/usr/bin/env python3
"""Check the browser preview command on the same ESP32-S3 image in QEMU."""
import argparse
from functools import partial
import math
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'nuttx-std'))
from run import run_cases

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'nuttx-std/camera-pil'))
from prepare import HEADER

QUALITY = (60, 81, 95)
FRAMES = 40


def verify(text, status, quality, recording):
    assert re.findall(r'^NXRS_STATUS_(\d+)\s*$', status, re.M) == ['0'], status
    assert 'PIL_QEMU_BEGIN width=160 height=120 jpeg_bytes=16384' in text
    assert 'PIL_QEMU_CONNECTED' in text and 'PIL_QEMU_STOPPED' in text
    assert not re.search(r'panic|assertion failed|PIL_QEMU_FAIL', text, re.I)
    match = re.search(r'PIL_QEMU_PASS delivered=(\d+) captured=(\d+) elapsed_ms=(\d+)', text)
    assert match and int(match[1]) == FRAMES and int(match[2]) >= FRAMES
    records = re.findall(r'PIL_JPEG sequence=(\d+) capture_ms=(\d+) data=([0-9a-f]+)', text)
    assert len(records) == FRAMES, len(records)
    epoch = int(re.search(r'PIL_QEMU_EPOCH epoch_ms=(\d+)', text)[1])
    _, width, height, fps, clip_frames, unique_frames, data_offset = HEADER.unpack_from(recording)
    assert (width, height) == (160, 120) and fps > 0 and clip_frames > 0
    assert HEADER.size + clip_frames <= data_offset
    assert len(recording) == data_offset + unique_frames * width * height * 2
    previous, timestamp = 0, -1
    jpegs = bytearray()
    sources = []
    for sequence, stamp, encoded in records:
        sequence, stamp = int(sequence), int(stamp)
        assert sequence > previous and stamp > timestamp
        jpeg = bytes.fromhex(encoded)
        assert len(jpeg) <= 16384 and jpeg.startswith(b'\xff\xd8') and jpeg.endswith(b'\xff\xd9')
        jpegs.extend(jpeg)
        sample = round((stamp - epoch) * fps / 1000)
        assert sample >= 0 and stamp == epoch + sample * 1000 // fps
        sources.append(recording[HEADER.size + sample % clip_frames])
        previous, timestamp = sequence, stamp
    pixels = subprocess.check_output(['ffmpeg', '-nostdin', '-v', 'error', '-xerror',
                                      '-f', 'mjpeg', '-i', 'pipe:0', '-pix_fmt', 'gray',
                                      '-f', 'rawvideo', 'pipe:1'], input=jpegs)
    frame_bytes = width * height
    assert len(pixels) == FRAMES * frame_bytes, 'unexpected decoded frame extent'
    # The marker used by the PIL tests occupied the first eight source rows.
    # Compare those rows against the unmodified recording independently of the encoder.
    row_bytes = width * 8
    scores = []
    for index, source in enumerate(sources):
        start = data_offset + source * frame_bytes * 2
        expected = recording[start:start + row_bytes * 2:2]
        assert len(expected) == row_bytes, 'truncated reference image'
        actual = pixels[index * frame_bytes:index * frame_bytes + row_bytes]
        mse = sum((a - b) ** 2 for a, b in zip(actual, expected)) / row_bytes
        scores.append(99 if mse == 0 else 10 * math.log10(255 ** 2 / mse))
    assert min(scores) >= 20, f'first eight image rows do not match replay input: {min(scores):.1f} dB'
    print(f'Quality {quality}: {FRAMES} decoded JPEGs, mean {len(jpegs) / FRAMES:.0f} B, '
          f'top rows minimum PSNR {min(scores):.1f} dB', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('build', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--recording', type=Path, required=True)
    args = parser.parse_args()
    kernel = args.build / 'nuttx/nuttx'
    run_cases(kernel, args.output, [(str(q), f'cam_pil_qemu preview {q}') for q in QUALITY],
              partial(verify, recording=args.recording.read_bytes()),
              esp32_image=kernel.with_name('nuttx.merged.bin'), debug=False)
