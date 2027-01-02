"""Optional loopback-only monitoring for the strict gateway deployment."""
import json
from pathlib import Path
import re
import secrets

import vpn

MEDIA_PORT = 9998
PROMETHEUS_PORT = 9090
NODE_PORT = 9100
GRAFANA_PORT = 3000
ROOT = '/etc/nxrs-observability'
TEMPLATES = Path(__file__).with_name('observability')


def ports(camera_configs, single, trackers):
    """Reserve local ports outside all admitted camera/bootstrap endpoints."""
    used = set(vpn.PORTS.values()) | {9997, MEDIA_PORT, PROMETHEUS_PORT, NODE_PORT, GRAFANA_PORT}
    configurations = list(camera_configs.values()) + ([single] if single else [])
    for config in configurations:
        endpoint = config['camera']
        if endpoint.startswith('127.'):
            port = int(endpoint.rsplit(':', 1)[1])
            if port in used - set(vpn.PORTS.values()):
                raise ValueError('camera source collides with observability listener')
            used.add(port)
        bootstrap = config.get('bootstrap')
        if bootstrap:
            port = int(bootstrap['listen'].rsplit(':', 1)[1])
            if port in used:
                raise ValueError('bootstrap collides with observability listener')
            used.add(port)
    tracker_ports = {}
    for entry in trackers:
        name, sep, port_text = entry.partition('=')
        if not sep or not re.fullmatch(r'[A-Za-z0-9_-]{1,64}', name) or not port_text.isdecimal():
            raise ValueError('tracker metrics must be ID=PORT')
        port = int(port_text)
        if name in tracker_ports or port in used or not 1024 <= port <= 65535 or len(tracker_ports) >= 64:
            raise ValueError('invalid or duplicate tracker metrics endpoint')
        used.add(port)
        tracker_ports[name] = port
    camera_ports = {}
    candidates = iter(p for p in range(19000, 20000) if p not in used)
    for camera in sorted(camera_configs) if camera_configs else (['reference'] if single else []):
        camera_ports[camera] = next(candidates)
    return camera_ports, tracker_ports


def target(port, **labels):
    return {'targets': [f'127.0.0.1:{port}'], 'labels': labels}


def files(camera_ports, tracker_ports, deployment_files):
    """Return additional files and update only the opt-in media/ingest unit settings."""
    media = json.loads(deployment_files['mediamtx.json'])
    media.update(metrics=True, metricsAddress=f'127.0.0.1:{MEDIA_PORT}')
    # MediaMTX's dedicated metrics listener is loopback-only. All media and
    # control authorization still passes through the original policy.
    media['authHTTPExclude'] = [{'action': 'metrics', 'path': ''}]
    deployment_files['mediamtx.json'] = json.dumps(media, indent=2) + '\n'
    for camera, port in camera_ports.items():
        specific = f'nxrs-ingest-{camera}.service'
        unit = specific if specific in deployment_files else 'nxrs-ingest.service'
        lines = deployment_files[unit].splitlines()
        deployment_files[unit] = '\n'.join(line + f' --metrics-port {port}' if line.startswith('ExecStart=') else line for line in lines) + '\n'
    jobs = [
        {'job_name': 'nxrs-control', 'static_configs': [target(vpn.PORTS['auth'])]},
        {'job_name': 'nxrs-media', 'static_configs': [target(MEDIA_PORT)],
         'metric_relabel_configs': [{'source_labels': ['__name__'], 'regex': 'paths|paths_readers|paths_inbound_bytes|paths_outbound_bytes|paths_inbound_frames_in_error', 'action': 'keep'}]},
        {'job_name': 'nxrs-host', 'static_configs': [target(NODE_PORT)]},
        {'job_name': 'prometheus', 'static_configs': [target(PROMETHEUS_PORT)]},
    ]
    for name, endpoints in [('nxrs-camera', camera_ports), ('nxrs-tracker', tracker_ports)]:
        if endpoints:
            jobs.append({'job_name': name, 'static_configs': [target(port, device=device) for device, port in endpoints.items()]})
    prometheus = {'global': {'scrape_interval': '5s', 'scrape_timeout': '2s', 'evaluation_interval': '15s'},
                  'rule_files': [f'{ROOT}/alerts.yml'], 'scrape_configs': jobs}
    result = {'prometheus.yml': json.dumps(prometheus, indent=2) + '\n',
              'grafana-admin-password': secrets.token_urlsafe(32) + '\n'}
    result.update({p.name: p.read_text() for p in TEMPLATES.iterdir() if p.is_file()})
    return result
