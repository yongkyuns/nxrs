#!/usr/bin/env python3
"""Package one verified Home Cam image; reuse the installed IMU emulator."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import tarfile

ROOT = Path(__file__).resolve().parents[3]


def package(build, recording, results, opencv_license, archive):
    firmware = (build / 'nuttx/nuttx.merged.bin').read_bytes()
    digest = hashlib.sha256(firmware).hexdigest()
    native = json.loads((results / 'results.json').read_text())
    if len(native) != 3 or {result['mode'] for result in native} != {'60', '81', '95'} or any(
            not result['success'] or result['image_sha256'] != digest for result in native):
        raise ValueError('expected three successful previews of the same native image')
    metadata = json.loads(recording.with_suffix('.json').read_text())
    source = json.loads((ROOT / 'tests/nuttx-std/camera-pil/public-case.json').read_text())
    if (metadata['source_sha256'], metadata['start_seconds'], metadata['crop'],
            metadata['width'], metadata['height'], metadata['frames'], metadata['fps']) != (
            source['source_sha256'], source['start_seconds'], source['crop'], 160, 120, 20, 17):
        raise ValueError('unexpected source recording for the camera demo')
    if metadata.get('image_marker') is not False:
        raise ValueError('browser preview requires unmarked recorded frames')
    recorded = recording.read_bytes()
    if hashlib.sha256(recorded).hexdigest() != metadata['sha256'] or recorded not in firmware:
        raise ValueError('firmware does not contain the recorded raw frames')
    provenance = (build / 'provenance.txt').read_text().splitlines()
    revisions = dict(line.split('=', 1) for line in provenance if line.startswith(('nxrs=', 'nuttx=', 'apps=')))
    with tarfile.open(ROOT / 'website/examples/imu-demo/assets.tar.gz', 'r:gz') as imu:
        emulator = json.load(imu.extractfile('manifest.json'))['emulator_sha256']
    manifest = {'firmware_revision': revisions['nxrs'], 'nuttx_revision': revisions['nuttx'],
                'nuttx_apps_revision': revisions['apps'], 'firmware_sha256': digest, 'emulator_sha256': emulator,
                'width': metadata['width'], 'height': metadata['height'], 'jpeg_bytes': 16384,
                'frames': 40, 'recording': metadata}
    files = {'manifest.json': (json.dumps(manifest, indent=2) + '\n').encode(),
             'firmware.bin': firmware,
             'licenses/OpenCV.txt': opencv_license.read_bytes(),
             'licenses/NOTICE.txt': (
                 'This software is based in part on the work of the Independent JPEG Group.\n'
                 f'Preview input is derived from {source["url"]}\n'
             ).encode(),
             'licenses/jpeg-encoder-MIT.txt': (ROOT / 'vendor/jpeg-encoder/LICENSE-MIT').read_bytes(),
             'licenses/jpeg-encoder-APACHE.txt': (ROOT / 'vendor/jpeg-encoder/LICENSE-APACHE').read_bytes()}
    for dependency, name in (('nuttx', 'NuttX'), ('nuttx-apps', 'NuttX-Apps')):
        for notice in ('LICENSE', 'NOTICE'):
            files[f'licenses/{name}-{notice}.txt'] = (ROOT / 'external' / dependency / notice).read_bytes()
    files['licenses/NXRS.txt'] = (ROOT / 'LICENSE').read_bytes()
    # The shared emulator and its license are installed beside the IMU demo.
    archive.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, 'w:gz') as bundle:
        for name, data in sorted(files.items()):
            member = tarfile.TarInfo(name)
            member.size = len(data)
            bundle.addfile(member, io.BytesIO(data))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ('build', 'recording', 'results', 'opencv-license', 'archive'):
        parser.add_argument(f'--{flag}', type=Path, required=True)
    args = parser.parse_args()
    package(args.build, args.recording, args.results, args.opencv_license, args.archive)
