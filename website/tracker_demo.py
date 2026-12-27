"""Install the generated dependencies and maintained source of the tracker demo."""
from __future__ import annotations

import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import tarfile

if __package__:
    from .demo_assets import install_runtime as install_demo_runtime
else:
    from demo_assets import install_runtime as install_demo_runtime


GUIDE = 'website/guide/motion-tracker.md'
ROUTE = 'demos/motion-tracker/'
SOURCE = 'tests/browser/tracker-demo'
ARCHIVE = 'website/examples/motion-tracker/assets.tar.gz'
DRIVE_ARCHIVE = 'website/examples/motion-tracker/recorded-drive.tar.gz'
SIM_ARCHIVE = 'website/examples/motion-tracker/sim-drive.tar.gz'
SIM_FILES = {'nuttx.mjs', 'nuttx.wasm', 'manifest.json', 'Inter-LICENSE.txt'}
DRIVE_FILES = {'firmware.bin', 'symbols.mjs', 'tiles.bin', 'manifest.json',
               'osm-data.json.gz', 'map-query.txt', 'imu_gnss_fusion-LICENSE.txt'}
FILES = {
    'esp_emu.js', 'esp_emu_bg.wasm', 'esp_cosim_pb.js', 'jsQR.js',
    'nuttx.merged.bin', 'symbols.mjs', 'tls-client.mjs', 'tls-client.wasm',
    'licenses/ESP-EMU.txt', 'licenses/Mbed-TLS.txt', 'licenses/TF-PSA-Crypto.txt',
    'licenses/jsQR.txt', 'licenses/NXRS.txt', 'licenses/Inter.txt', 'licenses/NuttX-LICENSE.txt',
    'licenses/NuttX-NOTICE.txt', 'licenses/NuttX-Apps-LICENSE.txt', 'licenses/NuttX-Apps-NOTICE.txt',
}
RUNTIME = (
    'index.html', 'style.css', 'app.mjs', 'worker.mjs', 'h4.mjs',
    'gnss.mjs', 'panel.mjs', 'secure-stream.mjs', 'map-tile.mjs', 'touchscreen.mjs',
    'sim-worker.mjs', 'tracker-peer.mjs', 'companion-map.mjs', 'mapbox-view.mjs', 'wire-bytes.mjs',
    'sensor-export.mjs', 'sensor.pb.mjs', 'sensor-protobuf-LICENSE.txt',
)


def extract(archive: Path, destination: Path, files: set[str]) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, 'r:gz') as bundle:
        members = bundle.getmembers()
        if (len(members) != len(files) or {member.name for member in members} != files
                or any(not member.isfile() or not 0 < member.size <= 8 * 1024 * 1024 for member in members)):
            raise ValueError('unexpected files in the Motion Tracker demo asset bundle')
        for member in members:
            file = destination / member.name
            file.parent.mkdir(exist_ok=True)
            with bundle.extractfile(member) as data, file.open('wb') as out:
                shutil.copyfileobj(data, out)


def install_recorded_drive(root: Path, destination: Path, *, sim_archive: Path | None = None) -> dict:
    drive_archive = root / DRIVE_ARCHIVE
    sim_archive = sim_archive or root / SIM_ARCHIVE
    drive = destination / 'drive'
    extract(drive_archive, drive, DRIVE_FILES)
    manifest = json.loads((drive / 'manifest.json').read_text())
    if manifest['schema'] != 1 or set(manifest['files']) != DRIVE_FILES - {'manifest.json'}:
        raise ValueError('unexpected recorded drive manifest')
    for name, expected in manifest['files'].items():
        data = (drive / name).read_bytes()
        if len(data) != expected['bytes'] or hashlib.sha256(data).hexdigest() != expected['sha256']:
            raise ValueError(f'recorded drive asset mismatch: {name}')
    # The package covers the entire public recording, including the GNSS outages.
    if (manifest['streams']['imu']['rows'], manifest['streams']['gnss']['rows'],
            manifest['time']['duration_us']) != (213790, 3710, 2148502716):
        raise ValueError('recorded drive is incomplete')
    sim = destination / 'sim'
    extract(sim_archive, sim, SIM_FILES)
    sim_manifest = json.loads((sim / 'manifest.json').read_text())
    if (sim_manifest['schema'] != 1 or set(sim_manifest['files']) != SIM_FILES - {'manifest.json'}
            or sim_manifest['recording_sha256'] != manifest['recording']['sha256']):
        raise ValueError('SIM firmware and recorded drive assets differ')
    for name, expected in sim_manifest['files'].items():
        data = (sim / name).read_bytes()
        if len(data) != expected['bytes'] or hashlib.sha256(data).hexdigest() != expected['sha256']:
            raise ValueError(f'SIM firmware asset mismatch: {name}')
    # The earlier instruction-emulation build stays in its source archive as
    # benchmark evidence. Only its map and recording metadata are needed here.
    for name in ('firmware.bin', 'symbols.mjs'):
        (drive / name).unlink()
    return {'recorded_drive_archive_sha256': hashlib.sha256(drive_archive.read_bytes()).hexdigest(),
            'recorded_drive_firmware_sha256': sim_manifest['files']['nuttx.wasm']['sha256'],
            'sim_drive_archive_sha256': hashlib.sha256(sim_archive.read_bytes()).hexdigest()}


def write_mapbox_config(destination: Path, token: str = '') -> None:
    # The published map is a browser client. Only a public Mapbox token may
    # enter its generated configuration; empty keeps the bundled map offline.
    if token and not re.fullmatch(r'pk\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+', token):
        raise ValueError('Mapbox browser configuration requires a public token (pk.)')
    (destination / 'mapbox-config.json').write_text(json.dumps({'token': token}) + '\n')


def install_runtime(root: Path, destination: Path) -> None:
    install_demo_runtime(root, destination, SOURCE, RUNTIME)
    shutil.copyfile(root / 'tests/browser/nuttx-sim/ram-uart.mjs', destination / 'ram-uart.mjs')
    write_mapbox_config(destination, os.environ.get('MAPBOX_PUBLIC_TOKEN', ''))


def install(root: Path, output: Path, *, sim_archive: Path | None = None) -> dict:
    archive = root / ARCHIVE
    destination = output / ROUTE
    extract(archive, destination, FILES)
    install_runtime(root, destination)
    shutil.copyfile(root / 'tests/browser/esp32s3-preemption/browser_devices.js',
                    destination / 'browser_devices.js')
    drive = install_recorded_drive(root, destination, sim_archive=sim_archive)
    return {'asset_archive_sha256': hashlib.sha256(archive.read_bytes()).hexdigest(),
            'firmware_sha256': hashlib.sha256((destination / 'nuttx.merged.bin').read_bytes()).hexdigest(),
            **drive}
