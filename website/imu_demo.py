"""Install the recorded IMU firmware and maintained browser demo."""
import hashlib
import json
from pathlib import Path
import shutil
import tarfile

if __package__:
    from .demo_assets import install_runtime as install_demo_runtime
else:
    from demo_assets import install_runtime as install_demo_runtime

GUIDE = 'website/guide/sensor-bus.md'
ROUTE = 'demos/imu/'
SOURCE = 'tests/browser/imu-demo'
ARCHIVE = 'website/examples/imu-demo/assets.tar.gz'
VARIANTS = {'bmi270-i2c', 'bmi270-spi', 'lsm6dso-i2c', 'lsm6dso-spi'}
FILES = {'manifest.json', 'esp_emu.js', 'esp_emu_bg.wasm'} | {f'{key}.bin' for key in VARIANTS} | {
    'licenses/ESP-EMU.txt', 'licenses/NXRS.txt', 'licenses/NuttX-LICENSE.txt',
    'licenses/NuttX-NOTICE.txt', 'licenses/NuttX-Apps-LICENSE.txt', 'licenses/NuttX-Apps-NOTICE.txt',
    'licenses/imu_gnss_fusion.txt',
}
RUNTIME = ('index.html', 'style.css', 'app.mjs', 'worker.mjs')


def install(root: Path, output: Path) -> dict:
    archive = root / ARCHIVE
    destination = output / ROUTE
    destination.mkdir(parents=True)
    with tarfile.open(archive, 'r:gz') as bundle:
        members = bundle.getmembers()
        if (len(members) != len(FILES) or {member.name for member in members} != FILES
                or any(not member.isfile() or not 0 < member.size <= 8 * 1024 * 1024 for member in members)):
            raise ValueError('unexpected IMU demo asset bundle')
        for member in members:
            target = destination / member.name
            target.parent.mkdir(exist_ok=True)
            with bundle.extractfile(member) as data, target.open('wb') as out:
                shutil.copyfileobj(data, out)
    manifest = json.loads((destination / 'manifest.json').read_text())
    if set(manifest['variants']) != VARIANTS:
        raise ValueError('expected four IMU demo variants')
    for key, variant in manifest['variants'].items():
        if (variant['image'] != f'{key}.bin' or
                hashlib.sha256((destination / variant['image']).read_bytes()).hexdigest() != variant['sha256']):
            raise ValueError(f'IMU demo firmware hash mismatch: {key}')
    if hashlib.sha256((destination / 'esp_emu_bg.wasm').read_bytes()).hexdigest() != manifest['emulator_sha256']:
        raise ValueError('IMU demo emulator hash mismatch')
    install_demo_runtime(root, destination, SOURCE, RUNTIME)
    return {'asset_archive_sha256': hashlib.sha256(archive.read_bytes()).hexdigest(),
            'firmware_revision': manifest['firmware_revision'],
            'firmware_sha256': {key: variant['sha256'] for key, variant in manifest['variants'].items()}}
