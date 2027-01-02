#!/usr/bin/env python3
"""Render strict VPN services or explicitly seed NEW state. Never install/start services."""
import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import secrets
import stat
import subprocess

import vpn

STATE = '/var/lib/nxrs-control/revocations.json'
MANAGEMENT_PORT = 9997


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError('base deployment template changed; strict profile needs review')
    return text.replace(old, new, 1)


def services(include_ingest=False, camera_tls=False):
    """Reuse base hardening. Ingest failure leaves control available for diagnosis."""
    units = vpn.services()
    for name in ['nxrs-control', 'nxrs-media', 'nxrs-proxy']:
        unit = units[name + '.service']
        unit = replace_once(unit, '\n[Install]\nWantedBy=multi-user.target\n', '')
        unit = replace_once(unit, 'Restart=on-failure\n', 'Restart=no\n')
        # Explicit /run isolation; RuntimeDirectory is the narrow writable exception.
        unit = replace_once(unit, 'ProtectSystem=strict\n',
                            'ProtectSystem=strict\nReadOnlyPaths=/run\n')
        unit += '\n[Unit]\nPartOf=nxrs-monitor.target\n'
        if name != 'nxrs-control':
            unit += 'BindsTo=nxrs-control.service\nAfter=nxrs-control.service\n'
        else:
            unit = replace_once(unit, 'DynamicUser=yes\n', 'DynamicUser=no\n')
            unit = replace_once(unit,
                'ExecStart=/usr/local/libexec/nxrs-gateway-control %d/config\n',
                'ExecStart=/usr/local/libexec/nxrs-gateway-control %d/config --security /run/nxrs-control/security.json\n')
            # Loaded credentials may have named-user ACL mode bits. Stage ONLY the
            # immutable credential; never relax ordinary-file checks or reset denials.
            unit += ('\n[Service]\nLoadCredential=security:/etc/nxrs-monitor/security.json\n'
                     'RuntimeDirectory=nxrs-control\nRuntimeDirectoryMode=0700\n'
                     'ExecStartPre=/usr/bin/install -m 0600 %d/security /run/nxrs-control/security.json\n'
                     'StateDirectory=nxrs-control\nStateDirectoryMode=0700\n')
        units[name + '.service'] = unit
    units['nxrs-monitor.target'] = (
        '[Unit]\nDescription=nxrs strict monitoring service group\n'
        'BindsTo=nxrs-control.service nxrs-media.service nxrs-proxy.service\n'
        'After=nxrs-control.service nxrs-media.service nxrs-proxy.service\n'
        '[Install]\nWantedBy=multi-user.target\n')
    if include_ingest:
        import ingest_service
        units['nxrs-ingest.service'] = ingest_service.service(require_tls=camera_tls)
        units['nxrs-monitor.target'] += '\n[Unit]\nWants=nxrs-ingest.service\n'
    return units


def media_config(address, ports=vpn.PORTS, management_port=MANAGEMENT_PORT, stream_paths=('reference',)):
    config = vpn.media_config(address, ports, stream_paths)
    config.update(api=True, apiAddress=f'127.0.0.1:{management_port}')
    return config


def generate(directory, host, gateway, peer, endpoint, peer_key, *, camera=None,
             width=640, height=480, allow_insecure_camera_http=False, source_kind='synthetic',
             camera_detections=False, camera_tls=None, camera_audio=False, recording_volume=None,
             recording_privacy=False, cameras=None, observability=False, tracker_metrics=(), trackers=()):
    if recording_privacy and recording_volume is None:
        raise ValueError('guarded recording requires an encrypted recording volume')
    if recording_volume is not None:
        import recording_service
        recording_service.volume_id(recording_volume)
    ingest = None
    catalog, camera_configs = None, {}
    if cameras is not None:
        import ingest_service
        if (camera is not None or allow_insecure_camera_http or camera_tls is not None
                or camera_detections or camera_audio or source_kind != 'synthetic'
                or (width, height) != (640, 480)):
            raise ValueError('choose a camera manifest or single-camera options')
        catalog, camera_configs = ingest_service.camera_configurations(cameras)
    if camera is not None:
        import ingest_service
        ingest = ingest_service.configuration(camera, width, height, allow_insecure_camera_http, camera_detections,
                                              camera_tls=camera_tls, camera_audio=camera_audio)
    elif allow_insecure_camera_http or camera_detections or camera_audio or camera_tls is not None:
        raise ValueError('camera endpoint required with transport or media options')
    if source_kind not in ['synthetic', 'physical'] or (source_kind == 'physical' and camera is None):
        raise ValueError('source classification requires an explicit camera')
    if len(trackers) > 64 or len(set(trackers)) != len(trackers) or any(not re.fullmatch(r'[A-Za-z0-9_-]{1,64}', tracker) for tracker in trackers):
        raise ValueError('invalid tracker enrollment ID')
    if tracker_metrics and not observability:
        raise ValueError('tracker metrics require observability')
    if observability:
        import observability as monitoring
        camera_ports, tracker_ports = monitoring.ports(camera_configs, ingest, tracker_metrics)
    # Validate before creating keys/files. Base refuses an existing destination.
    if catalog is None:
        vpn.generate(directory, host, gateway, peer, endpoint, peer_key)
    else:
        vpn.generate(directory, host, gateway, peer, endpoint, peer_key, cameras=catalog)
    stream_paths = tuple(camera_configs) if camera_configs else ('reference',)
    files = {
        **services(include_ingest=ingest is not None, camera_tls=camera_tls is not None),
        'mediamtx.json': json.dumps(media_config(gateway, stream_paths=stream_paths), indent=2) + '\n',
        'security.json': json.dumps({'revocations_file': STATE,
            'media_api': f'127.0.0.1:{MANAGEMENT_PORT}',
            'media_api_token': secrets.token_hex(32)}, indent=2) + '\n',
        'nxrs-control.sysusers': 'u nxrs-control - "nxrs monitoring control" /var/lib/nxrs-control /usr/sbin/nologin\n',
    }
    if ingest is not None:
        files['ingest.json'] = json.dumps(ingest, indent=2) + '\n'
        catalog = json.loads((directory/'config.json').read_text())
        catalog['cameras'][0]['source'] = source_kind
        catalog['cameras'][0]['name'] = ('Configured nxrs camera' if source_kind == 'physical'
                                        else 'SYNTHETIC Rust camera-stream reference')
        files['config.json'] = json.dumps(catalog, indent=2) + '\n'
    for camera_id, config in camera_configs.items():
        files[f'ingest-{camera_id}.json'] = json.dumps(config, indent=2) + '\n'
        files.update(ingest_service.bootstrap_services(camera_id))
        files['nxrs-monitor.target'] += f'\n[Unit]\nWants=nxrs-ingest-{camera_id}.service\n'
    if trackers:
        config = json.loads(files.get('config.json') or (directory/'config.json').read_text())
        config['trackers'] = []
        for tracker in trackers:
            token = secrets.token_hex(32)
            config['trackers'].append({'tracker_id': tracker, 'token_sha256': hashlib.sha256(token.encode()).hexdigest(),
                                       'archive_directory': f'/var/lib/nxrs-control/trackers/{tracker}', 'max_archive_bytes': 1_073_741_824})
            files[f'tracker-{tracker}.token'] = token + '\n'
        encoded = json.dumps(config, separators=(',', ':')) + '\n'
        if len(encoded.encode()) > 65536:
            raise ValueError('gateway catalog exceeds the configuration size limit')
        files['config.json'] = encoded
    if recording_volume is not None:
        files.update(recording_service.files(recording_volume, files['nxrs-media.service'],
                                             files['mediamtx.json'], recording_privacy=recording_privacy))
    if observability:
        files.update(monitoring.files(camera_ports, tracker_ports, files))
    for name, content in files.items():
        with open(directory / name, 'w', opener=lambda p, flags: os.open(p, flags, 0o600)) as f:
            f.write(content)
    # Written last: partial output is never a completed strict deployment.
    with open(directory / 'deployment.json', 'x', opener=lambda p, flags: os.open(p, flags, 0o600)) as f:
        manifest = {'version': 1, 'mode': 'strict', 'target': 'nxrs-monitor.target',
                    'state_must_be_provisioned_once': STATE, 'includes_ingest': ingest is not None or bool(camera_configs)}
        if camera_configs:
            manifest['cameras'] = list(camera_configs)
        if recording_volume is not None:
            manifest['recording_volume'] = recording_volume
        if observability:
            manifest['observability'] = {'camera_metrics_ports': camera_ports, 'tracker_metrics_ports': tracker_ports}
        json.dump(manifest, f)
        f.write('\n')
    return directory


def initialize_state(directory):
    """Operator-only NEW enrollment. Never run at boot, ExecStartPre or recovery."""
    directory = Path(directory)
    if os.name != 'posix' or not directory.is_absolute():
        raise ValueError('absolute Unix state directory required')
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        metadata = os.fstat(fd)
        if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o077:
            raise ValueError('state directory must be private and owned by the executing service user')
        if os.listdir(fd):
            raise FileExistsError('state initialization requires an EMPTY directory')
        marker = os.open('.nxrs-initializing', os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=fd)
        os.close(marker)
        os.fsync(fd)
        snapshot = os.open('revocations.json', os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=fd)
        with os.fdopen(snapshot, 'w') as f:
            f.write('{"version":1,"revoked":[]}\n')
            f.flush()
            os.fsync(f.fileno())
        os.fsync(fd)
        os.unlink('.nxrs-initializing', dir_fd=fd)
        os.fsync(fd)
    finally:
        os.close(fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    render = commands.add_parser('render', help='generate a NEW private strict deployment bundle')
    render.add_argument('directory', type=Path)
    render.add_argument('--host', required=True)
    render.add_argument('--gateway', default='10.77.0.1')
    render.add_argument('--peer', default='10.77.0.2')
    render.add_argument('--endpoint', required=True)
    render.add_argument('--peer-public-key', required=True)
    render.add_argument('--cameras', type=Path, help='JSON home camera manifest with separate bootstrap ports')
    render.add_argument('--camera', help='optional literal private IPv4:port; one existing /stream reader')
    render.add_argument('--width', type=int, default=640)
    render.add_argument('--height', type=int, default=480)
    transport = render.add_mutually_exclusive_group()
    transport.add_argument('--allow-insecure-camera-http', action='store_true')
    transport.add_argument('--camera-tls-enrollment', type=Path,
                           help='approved site/camera/gateway/CA fingerprint/generation JSON; no keys')
    render.add_argument('--camera-detections', action='store_true', help='opt in to the versioned camera metadata stream')
    render.add_argument('--camera-audio', action='store_true', help='request microphone audio from a compatible TLS camera')
    render.add_argument('--source-kind', choices=['synthetic', 'physical'], default='synthetic')
    render.add_argument('--recording-volume', help='opt in to a separately provisioned LUKS2/ext4 recording volume UUID')
    render.add_argument('--recording-privacy', action='store_true', help='require permission from a Matter bridge to record')
    render.add_argument('--observability', action='store_true', help='generate optional loopback Prometheus and Grafana deployment')
    render.add_argument('--tracker', action='append', default=[], metavar='ID', help='enroll a tracker production upload')
    render.add_argument('--tracker-metrics', action='append', default=[], metavar='ID=PORT', help='scrape an admitted telemetry receiver')
    seed = commands.add_parser('init-state', help='FIRST enrollment only; never reset deployed state')
    seed.add_argument('directory', type=Path)
    args = parser.parse_args()
    try:
        if args.command == 'render':
            camera_tls = None
            if args.camera_tls_enrollment is not None:
                with args.camera_tls_enrollment.open() as enrollment:
                    encoded = enrollment.read(8193)
                if len(encoded) > 8192:
                    raise ValueError('TLS enrollment exceeds bound')
                camera_tls = json.loads(encoded)
                if camera_tls is None:
                    raise ValueError('TLS enrollment object required')
            cameras = None
            if args.cameras is not None:
                with args.cameras.open() as manifest:
                    encoded = manifest.read(65537)
                if len(encoded) > 65536:
                    raise ValueError('camera manifest exceeds bound')
                cameras = json.loads(encoded)
                if cameras is None:
                    raise ValueError('camera manifest object required')
            generate(args.directory, args.host, args.gateway, args.peer, args.endpoint, args.peer_public_key,
                     camera=args.camera, width=args.width, height=args.height,
                     allow_insecure_camera_http=args.allow_insecure_camera_http, source_kind=args.source_kind,
                     camera_detections=args.camera_detections, camera_tls=camera_tls, camera_audio=args.camera_audio,
                     recording_volume=args.recording_volume, recording_privacy=args.recording_privacy, cameras=cameras,
                     observability=args.observability, tracker_metrics=args.tracker_metrics, trackers=args.tracker)
        else:
            initialize_state(args.directory)
    except (ValueError, OSError, subprocess.SubprocessError):
        parser.exit(1, 'Operation failed. Preserve existing state; never deploy partial output or reset denials.\n')
    print('Completed local file operation. No services, routes, firewall or trust settings changed.')


if __name__ == '__main__':
    main()
