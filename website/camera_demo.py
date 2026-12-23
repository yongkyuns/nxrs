"""Install the verified Home Cam firmware and its browser preview."""
import hashlib
import json
from pathlib import Path
import shutil
import tarfile

if __package__:
    from . import imu_demo
    from .demo_assets import install_runtime as install_demo_runtime
else:
    import imu_demo
    from demo_assets import install_runtime as install_demo_runtime

GUIDE = 'website/guide/home-cam.md'
ROUTE = 'demos/home-cam/'
SOURCE = 'tests/browser/home-cam-demo'
ARCHIVE = 'website/examples/home-cam/assets.tar.gz'
FILES = {'manifest.json', 'firmware.bin', 'licenses/OpenCV.txt', 'licenses/NOTICE.txt',
         'licenses/jpeg-encoder-MIT.txt', 'licenses/jpeg-encoder-APACHE.txt',
         'licenses/NXRS.txt', 'licenses/NuttX-LICENSE.txt', 'licenses/NuttX-NOTICE.txt',
         'licenses/NuttX-Apps-LICENSE.txt', 'licenses/NuttX-Apps-NOTICE.txt'}
RUNTIME = ('index.html', 'style.css', 'app.mjs', 'worker.mjs')


def install(root: Path, output: Path) -> dict:
    archive = root / ARCHIVE
    destination = output / ROUTE
    destination.mkdir(parents=True)
    with tarfile.open(archive, 'r:gz') as bundle:
        members = bundle.getmembers()
        if (len(members) != len(FILES) or {member.name for member in members} != FILES
                or any(not member.isfile() or not 0 < member.size <= 8 * 1024 * 1024 for member in members)):
            raise ValueError('unexpected Home Cam demo asset bundle')
        for member in members:
            target = destination / member.name
            target.parent.mkdir(exist_ok=True)
            with bundle.extractfile(member) as data, target.open('wb') as out:
                shutil.copyfileobj(data, out)
    manifest = json.loads((destination / 'manifest.json').read_text())
    if (manifest['width'], manifest['height'], manifest['jpeg_bytes'], manifest['frames']) != (160, 120, 16384, 40):
        raise ValueError('unexpected Home Cam preview configuration')
    if manifest['recording'].get('image_marker') is not False:
        raise ValueError('Home Cam preview requires unmarked recorded frames')
    if hashlib.sha256((destination / 'firmware.bin').read_bytes()).hexdigest() != manifest['firmware_sha256']:
        raise ValueError('Home Cam firmware hash mismatch')
    if hashlib.sha256((output / imu_demo.ROUTE / 'esp_emu_bg.wasm').read_bytes()).hexdigest() != manifest['emulator_sha256']:
        raise ValueError('Home Cam emulator hash mismatch')
    install_demo_runtime(root, destination, SOURCE, RUNTIME)
    return {'asset_archive_sha256': hashlib.sha256(archive.read_bytes()).hexdigest(),
            'firmware_revision': manifest['firmware_revision'], 'firmware_sha256': manifest['firmware_sha256']}
