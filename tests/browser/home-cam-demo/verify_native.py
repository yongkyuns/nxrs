#!/usr/bin/env python3
"""Check the browser preview command on the same ESP32-S3 image in QEMU."""
import argparse
from pathlib import Path
import re
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'nuttx-std'))
from run import run_cases

QUALITY = (60, 81, 95)
FRAMES = 40


def verify(text, status, quality):
    assert re.findall(r'^NXRS_STATUS_(\d+)\s*$', status, re.M) == ['0'], status
    assert 'PIL_QEMU_BEGIN width=160 height=120 jpeg_bytes=16384' in text
    assert 'PIL_QEMU_CONNECTED' in text and 'PIL_QEMU_STOPPED' in text
    assert not re.search(r'panic|assertion failed|PIL_QEMU_FAIL', text, re.I)
    match = re.search(r'PIL_QEMU_PASS delivered=(\d+) captured=(\d+) elapsed_ms=(\d+)', text)
    assert match and int(match[1]) == FRAMES and int(match[2]) >= FRAMES
    records = re.findall(r'PIL_JPEG sequence=(\d+) capture_ms=(\d+) data=([0-9a-f]+)', text)
    assert len(records) == FRAMES, len(records)
    previous, timestamp = 0, -1
    jpegs = bytearray()
    for sequence, stamp, encoded in records:
        sequence, stamp = int(sequence), int(stamp)
        assert sequence > previous and stamp > timestamp
        jpeg = bytes.fromhex(encoded)
        assert len(jpeg) <= 16384 and jpeg.startswith(b'\xff\xd8') and jpeg.endswith(b'\xff\xd9')
        jpegs.extend(jpeg)
        previous, timestamp = sequence, stamp
    pixels = subprocess.check_output(['ffmpeg', '-nostdin', '-v', 'error', '-xerror',
                                      '-f', 'mjpeg', '-i', 'pipe:0', '-pix_fmt', 'rgb24',
                                      '-f', 'rawvideo', 'pipe:1'], input=jpegs)
    assert len(pixels) == FRAMES * 160 * 120 * 3, 'unexpected decoded frame extent'
    print(f'Quality {quality}: {FRAMES} decoded JPEGs, mean {len(jpegs) / FRAMES:.0f} B', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('build', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    kernel = args.build / 'nuttx/nuttx'
    run_cases(kernel, args.output, [(str(q), f'cam_pil_qemu preview {q}') for q in QUALITY], verify,
              esp32_image=kernel.with_name('nuttx.merged.bin'), debug=False)
