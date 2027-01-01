#!/usr/bin/env python3
"""Generate local development enrollment, never shared defaults or actual camera claims."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
from urllib.parse import urlsplit


def initialize(directory: Path, media_origin: str, cameras=None):
    parts = urlsplit(media_origin)
    if (parts.scheme != 'https' or not parts.hostname or parts.username or parts.password
            or parts.query or parts.fragment or parts.path not in ['', '/']
            or not media_origin.isascii() or any(c in media_origin for c in ['%', '\\', '#', '?'])
            or (parts.port is not None and not 1 <= parts.port <= 65535)):
        raise ValueError('an HTTPS media origin without credentials, path or query is required')
    viewer = secrets.token_hex(32)
    def write(name, text):
        with open(directory / name, 'x', encoding='utf-8', opener=lambda p, flags: os.open(p, flags, 0o600)) as stream:
            stream.write(text)
    if cameras is None:
        cameras = [{'camera_id': 'cam_reference', 'gateway_id': 'gw_reference', 'site_id': 'site_reference',
                    'name': 'SYNTHETIC reference - not a physical camera', 'source': 'synthetic',
                    'stream_path': 'reference'}]
        legacy = True
    else:
        legacy = False
    origin = media_origin.rstrip('/')
    catalog = [{**camera, 'whep_endpoint': f"{origin}/{camera['stream_path']}/whep"}
               for camera in cameras]
    publishers, tokens = [], {}
    for camera in catalog:
        path = camera['stream_path']
        publisher = secrets.token_hex(32)
        token_file = 'publisher.token' if legacy else f'publisher-{path}.token'
        tokens[token_file] = publisher
        publishers.append({'username': f'publisher_{path}', 'camera_id': camera['camera_id'],
                           'token_sha256': hashlib.sha256(publisher.encode()).hexdigest()})
    config = {
        'listen': '127.0.0.1:18080', 'auth_listen': '127.0.0.1:18081',
        'grant_ttl_seconds': 60, 'max_grants': 128, 'media_origins': [origin],
        'cameras': catalog,
        'viewers': [{'viewer_id': 'viewer_reference', 'site_id': catalog[0]['site_id'],
                     'camera_ids': [camera['camera_id'] for camera in catalog],
                     'token_sha256': hashlib.sha256(viewer.encode()).hexdigest()}],
        'publishers': publishers,
    }
    encoded = (json.dumps(config, indent=2) if legacy else
               json.dumps(config, ensure_ascii=False, separators=(',', ':'))) + '\n'
    if len(encoded.encode('utf-8')) > 65536:
        raise ValueError('gateway catalog exceeds the configuration size limit')
    directory.mkdir(mode=0o700, parents=False, exist_ok=False)
    for token_file, publisher in tokens.items():
        write(token_file, publisher + '\n')
    write('viewer.token', viewer + '\n')
    write('config.json', encoded)
    return directory / 'config.json'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--media-origin', default='https://localhost:8889')
    args = parser.parse_args()
    try:
        config = initialize(args.directory, args.media_origin)
    except (ValueError, OSError):
        parser.exit(1, 'Initialization failed: use a new directory and valid HTTPS origin.\n')
    print(f'Created {config}; credentials remain in private files, not printed.')
