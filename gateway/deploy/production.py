#!/usr/bin/env python3
"""Add automatic supervision to an existing strict, authenticated device bundle.

Reads existing enrollment metadata; never creates identities, changes services or
writes to the input bundle. The generated files contain no credentials.
"""
import argparse
import ipaddress
import json
import os
from pathlib import Path
from urllib.parse import urlsplit

from watchdog import device_specs, identifier, read_json


SERVICE = """[Unit]
Description=NXRS gateway health and recovery pass
After=network-online.target
[Service]
Type=oneshot
User=root
ExecStart=/usr/bin/python3 /usr/local/lib/nxrs-monitor/deploy/watchdog.py
RuntimeDirectory=nxrs-watchdog
RuntimeDirectoryMode=0700
RuntimeDirectoryPreserve=yes
UMask=0077
TimeoutStartSec=45
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_INET AF_UNIX
CapabilityBoundingSet=
MemoryMax=128M
TasksMax=8
"""

TIMER = """[Unit]
Description=NXRS gateway watchdog
[Timer]
OnBootSec=10
OnUnitInactiveSec=5
AccuracySec=1
Unit=nxrs-watchdog.service
[Install]
WantedBy=timers.target
"""


def render(bundle, destination, telemetry=(), ca_file=None):
    deployment = read_json(bundle / 'deployment.json')
    control = read_json(bundle / 'config.json')
    media = read_json(bundle / 'mediamtx.json')
    if deployment.get('mode') != 'strict' or deployment.get('version') != 1:
        raise ValueError('complete strict bundle required')
    cameras = deployment.get('cameras')
    if (not isinstance(cameras, list) or not cameras or any(not identifier(name, 19) for name in cameras)
            or len(set(cameras)) != len(cameras)):
        raise ValueError('production requires persistent per-camera enrollment')
    origin, = control['media_origins']
    parsed = urlsplit(origin)
    if parsed.scheme != 'https' or parsed.username or parsed.path or parsed.query or parsed.fragment or not parsed.hostname:
        raise ValueError('invalid HTTPS origin')
    address = str(ipaddress.IPv4Address(media['webrtcLocalUDPAddress'].rsplit(':', 1)[0]))
    settings = {'origin': origin, 'gateway_address': address, 'cameras': [], 'telemetry': list(telemetry)}
    if ca_file is not None:
        if not Path(ca_file).is_absolute():
            raise ValueError('absolute trusted CA file required')
        settings['ca_file'] = str(ca_file)
    for name in cameras:
        config = read_json(bundle / f'ingest-{name}.json')
        enrolled = config.get('bootstrap', {})
        if (config.get('allow_insecure_camera_http') is not False
                or enrolled.get('camera_id') != name
                or enrolled.get('directory') != f'/var/lib/nxrs-ingest-{name}/authority'):
            raise ValueError('persistent authenticated camera required')
        settings['cameras'].append({'id': name, 'detections': 'detections' in config})
    device_specs(control, settings)  # fail before writing files
    destination.mkdir(mode=0o700)
    for filename, content in {'monitor.json': json.dumps(settings, indent=2) + '\n',
                              'nxrs-watchdog.service': SERVICE, 'nxrs-watchdog.timer': TIMER}.items():
        with open(destination / filename, 'x', opener=lambda path, flags: os.open(path, flags, 0o600)) as stream:
            stream.write(content)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('bundle', type=Path)
    parser.add_argument('destination', type=Path)
    parser.add_argument('--telemetry', type=Path, help='JSON array of admitted telemetry archive monitors')
    parser.add_argument('--ca-file', type=Path, help='installed private CA trust file when required')
    args = parser.parse_args()
    try:
        telemetry = read_json(args.telemetry) if args.telemetry else []
        if not isinstance(telemetry, list):
            raise ValueError('telemetry must be an array')
        render(args.bundle, args.destination, telemetry, args.ca_file)
    except (OSError, ValueError, KeyError, TypeError):
        parser.exit(1, 'Production render failed; preserve the existing deployment.\n')
    print('Production watchdog files rendered. Existing enrollment and runtime untouched.')


if __name__ == '__main__':
    main()
