#!/usr/bin/env python3
"""One bounded production health pass, run by the Linux systemd timer."""
import argparse
import fcntl
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import socket
import ssl
import stat
import subprocess
import tempfile
import time
from urllib.parse import urlsplit

GROUP = 'nxrs-monitor.target'
CORE = ('nxrs-control.service', 'nxrs-media.service', 'nxrs-proxy.service')
MAX_BYTES = 1_048_576
MAX_DEVICES = 64
FAILURES = 3
RETRY_PERIOD = 300
RETRY_LIMIT = 3
MAX_DEVICE_RESTARTS = 2
OFFLINE_GRACE = 60
TRANSITION_GRACE = 30
PROBE_TIMEOUT = 2


def read_json(path, limit=MAX_BYTES):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError('invalid monitoring input')
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise ValueError('monitoring input exceeds bound')
    return json.loads(data)


def write_text(path, value):
    with tempfile.NamedTemporaryFile(mode='w', dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        try:
            stream.write(value)
            stream.flush()
            os.replace(temporary, path)
        finally:
            temporary.unlink(missing_ok=True)


def write_json(path, value):
    write_text(path, json.dumps(value, separators=(',', ':'), allow_nan=False) + '\n')


def metrics(report):
    """Prometheus textfile format, with only bounded operational labels."""
    gateway = report['gateway']
    lines = [f'nxrs_gateway_observation_timestamp_seconds {report["observed_unix_seconds"]}']
    for key in ('control_ready', 'https', 'media_api', 'persistence_healthy', 'tls_invalid'):
        value = gateway[key]
        if value is not None:
            lines.append(f'nxrs_gateway_{key} {int(value)}')
    if gateway.get('certificate_expires_unix_seconds') is not None:
        lines.append(f'nxrs_gateway_certificate_expires_unix_seconds {gateway["certificate_expires_unix_seconds"]}')
    lines.append(f'nxrs_gateway_storage_free_bytes {gateway["storage_free_bytes"]}')
    for key, value in gateway['memory_bytes'].items():
        lines.append(f'nxrs_gateway_memory_bytes{{kind="{key}"}} {value}')
    lines.append(f'nxrs_gateway_recovery_attempts {gateway["recovery_budget_used"]}')
    for device in report['devices']:
        label = f'device="{device["id"]}",kind="{device["kind"]}"'
        for state in ('healthy', 'starting', 'stalled', 'offline', 'unknown'):
            lines.append(f'nxrs_device_state{{{label},state="{state}"}} {int(device["state"] == state)}')
        if 'bytes_received' in device:
            lines.append(f'nxrs_device_received_bytes{{{label}}} {device["bytes_received"]}')
        if device.get('detection') in ('fresh', 'unavailable'):
            lines.append(f'nxrs_camera_detection_fresh{{{label}}} {int(device["detection"] == "fresh")}')
        lines.append(f'nxrs_device_recovery_attempts{{{label}}} {device["recovery_budget_used"]}')
    return '\n'.join(lines) + '\n'


def loopback(value):
    host, sep, port = value.rpartition(':')
    if not sep or ipaddress.IPv4Address(host) != ipaddress.IPv4Address('127.0.0.1') or not 1 <= int(port) <= 65535:
        raise ValueError('expected IPv4 loopback endpoint')
    return host, int(port)


def identifier(value, maximum=64):
    return isinstance(value, str) and len(value) <= maximum and re.fullmatch(r'[a-z0-9][a-z0-9_-]*', value) is not None


class TlsConnection(http.client.HTTPSConnection):
    """Use the enrolled DNS name for SNI while connecting to the local VPN IP."""
    def __init__(self, host, port, address, context):
        super().__init__(host, port, timeout=PROBE_TIMEOUT, context=context)
        self.address = address
        self.certificate_expires = None

    def connect(self):
        raw = socket.create_connection((self.address, self.port), self.timeout)
        try:
            self.sock = self._context.wrap_socket(raw, server_hostname=self.host)
            self.certificate_expires = int(ssl.cert_time_to_seconds(self.sock.getpeercert()['notAfter']))
        except BaseException:
            raw.close()
            raise


def request_json(connection, path, token=None):
    try:
        headers = {'Accept': 'application/json'}
        if token is not None:
            headers['Authorization'] = 'Bearer ' + token
        connection.request('GET', path, headers=headers)
        response = connection.getresponse()
        if response.status != 200 or response.getheader('Content-Type', '').split(';')[0] != 'application/json':
            raise ValueError('monitor endpoint unavailable')
        body = response.read(MAX_BYTES + 1)
        if len(body) > MAX_BYTES:
            raise ValueError('monitor response exceeds bound')
        return json.loads(body)
    finally:
        connection.close()


def internal_health(control):
    return request_json(http.client.HTTPConnection(*loopback(control['auth_listen']), timeout=PROBE_TIMEOUT),
                        '/internal/health')


def media_paths(security):
    token = security['media_api_token']
    if not isinstance(token, str) or not re.fullmatch('[0-9a-f]{64}', token):
        raise ValueError('invalid media credential')
    body = request_json(http.client.HTTPConnection(*loopback(security['media_api']), timeout=PROBE_TIMEOUT),
                        '/v3/paths/list?itemsPerPage=256', token)
    items = body['items']
    if (body['pageCount'] > 1 or body['itemCount'] != len(items)
            or len(items) > MAX_DEVICES or len({x['name'] for x in items}) != len(items)):
        raise ValueError('invalid media listing')
    return {x['name']: x for x in items}


def https_health(settings):
    endpoint = urlsplit(settings['origin'])
    if endpoint.scheme != 'https' or not endpoint.hostname or endpoint.path or endpoint.query or endpoint.fragment or endpoint.username:
        raise ValueError('invalid HTTPS origin')
    address = str(ipaddress.IPv4Address(settings['gateway_address']))
    context = ssl.create_default_context(cafile=settings.get('ca_file'))
    connection = TlsConnection(endpoint.hostname, endpoint.port or 443, address, context)
    if request_json(connection, '/healthz') != {'status': 'ok'}:
        raise ValueError('unexpected gateway health response')
    return {'status': 'ok', 'certificate_expires_unix_seconds': connection.certificate_expires}


def systemctl(*args):
    return subprocess.run(['/usr/bin/systemctl', *args], stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, timeout=PROBE_TIMEOUT, check=False)


def unit_states(units):
    result = systemctl('show', '--property=Id,ActiveState,SubState', '--', *units)
    if result.returncode:
        raise ValueError('systemd state unavailable')
    states = {}
    for block in result.stdout.decode().strip().split('\n\n'):
        values = dict(line.split('=', 1) for line in block.splitlines() if '=' in line)
        if values.get('Id') in units:
            states[values['Id']] = values.get('ActiveState', 'unknown')
    if set(states) != set(units):
        raise ValueError('missing systemd state')
    return states


def restart(unit, allowed):
    if unit not in allowed:
        raise ValueError('unexpected unit')
    return systemctl('--no-block', 'restart', '--', unit).returncode == 0


def sample_progress(previous, counter, generation, now, deadline):
    """A counter must advance within its own deadline, even when marked ready."""
    baseline = previous.get('generation') != generation or counter < previous.get('counter', 0)
    advanced = not baseline and counter > previous.get('counter', 0)
    last = now if advanced else (None if baseline else previous.get('last'))
    started = now if baseline or not previous else previous['started']
    age = now - (last if last is not None else started)
    return {'generation': generation, 'counter': counter, 'last': last, 'started': started}, (
        'healthy' if last is not None and age <= deadline else 'starting' if last is None and age <= deadline else 'stalled')


def device_specs(control, settings):
    cameras = {c['camera_id']: c['stream_path'] for c in control['cameras']}
    admitted = settings['cameras']
    telemetry = settings.get('telemetry', [])
    if (not isinstance(admitted, list) or not isinstance(telemetry, list)
            or len(admitted) + len(telemetry) > MAX_DEVICES
            or set(cameras) != {c['id'] for c in admitted}
            or len(cameras) != len(admitted)):
        raise ValueError('monitoring device catalog mismatch')
    specs = []
    for camera in admitted:
        name = camera['id']
        if not identifier(name, 19) or not isinstance(camera['detections'], bool):
            raise ValueError('invalid camera monitoring entry')
        specs.append({'id': name, 'kind': 'camera', 'path': cameras[name],
                      'unit': f'nxrs-ingest-{name}.service', 'detections': camera['detections'], 'deadline': 20})
    archives = set()
    for device in telemetry:
        name, archive, deadline = device['id'], Path(device['archive']), device['deadline_seconds']
        if (not identifier(name) or name in {s['id'] for s in specs}
                or not archive.is_absolute() or '..' in archive.parts
                or Path('/var/lib/nxrs-telemetry') not in archive.parents or archive in archives
                or type(deadline) is not int or not 10 <= deadline <= 86400):
            raise ValueError('invalid telemetry monitoring entry')
        archives.add(archive)
        specs.append({'id': name, 'kind': 'telemetry', 'archive': archive, 'deadline': deadline})
    return specs


def camera_progress(spec, paths, detection, previous, now):
    path = paths.get(spec['path'])
    if not path or path.get('ready') is not True:
        since = previous.get('offline_since', now)
        return {'offline_since': since}, {'state': 'offline', 'offline_seconds': int(max(0, now - since)),
                                         'detection': 'unavailable' if spec['detections'] else 'disabled'}
    source = path.get('source') or {}
    counter, generation = path.get('bytesReceived'), source.get('id')
    if type(counter) is not int or counter < 0 or not isinstance(generation, str) or not 1 <= len(generation) <= 128:
        raise ValueError('invalid camera progress')
    progress, state = sample_progress(previous, counter, generation, now, spec['deadline'])
    return progress, {'state': state, 'bytes_received': counter,
                      'detection': ('disabled' if not spec['detections'] else
                                    'fresh' if detection is True else 'unavailable')}


def telemetry_progress(spec, previous, now):
    # The admitted collector owns the archive. Stat only: no sensor schemas,
    # archive contents or credentials enter the watchdog.
    try:
        info = spec['archive'].lstat()
    except FileNotFoundError:
        return {}, {'state': 'offline'}
    if not stat.S_ISREG(info.st_mode):
        raise ValueError('invalid telemetry archive')
    progress, state = sample_progress(previous, info.st_size, f'{info.st_dev}:{info.st_ino}', now, spec['deadline'])
    return progress, {'state': state, 'bytes_received': info.st_size}


def recover(previous, fault, now, *, admitted=True):
    attempts = [t for t in previous.get('attempts', []) if 0 <= now - t < RETRY_PERIOD]
    # Allow a complete restart and fresh publication before another attempt.
    failures = min(FAILURES, previous.get('failures', 0) + 1) if fault else 0
    action = admitted and fault and failures >= FAILURES and len(attempts) < RETRY_LIMIT and (
        not attempts or now - attempts[-1] >= 30)
    if action:
        attempts.append(now)
        failures = 0
    return {'attempts': attempts, 'failures': failures}, action


def attempt(operation):
    try:
        return operation()
    except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException, subprocess.SubprocessError):
        return None


def evaluate(settings, control, security, state, now, *, get_units=unit_states,
             get_internal=internal_health, get_media=media_paths, get_https=https_health):
    specs = device_specs(control, settings)
    units = [GROUP, *CORE, *(s['unit'] for s in specs if 'unit' in s)]
    statuses = attempt(lambda: get_units(units))
    health = attempt(lambda: get_internal(control))
    paths = attempt(lambda: get_media(security))
    certificate_expires = None
    try:
        frontend = get_https(settings)
        https = frontend.get('status') == 'ok'
        certificate_expires = frontend.get('certificate_expires_unix_seconds')
        tls_invalid = False
    except (ssl.SSLError, FileNotFoundError):
        https, tls_invalid = False, True
    except (OSError, ValueError, http.client.HTTPException):
        https, tls_invalid = False, False
    persistence = health.get('persistence_healthy') if isinstance(health, dict) and health.get('version') == 1 else None
    valid_health = isinstance(health, dict) and health.get('version') == 1 and type(persistence) is bool
    ready = valid_health and persistence is True and health.get('media_control_ready') is True and health.get('rtsp_control_ready') is True
    # A confirmed storage fault must stay denied until its owner repairs and
    # retries persistence. Startup reconciles durable intent or refuses invalid state.
    group_previous = state.get('group', {})
    transitioning = statuses is not None and any(
        statuses.get(unit) in ('activating', 'deactivating', 'reloading') for unit in [GROUP, *CORE])
    transition_since = group_previous.get('transition_since', now) if transitioning else None
    within_transition = transition_since is not None and now - transition_since < TRANSITION_GRACE
    group_fault = statuses is not None and (
        any(statuses.get(unit) != 'active' for unit in [GROUP, *CORE])
        or not ready or paths is None or (not https and not tls_invalid))
    group_recovery, action = recover(group_previous,
        bool(group_fault and not within_transition and persistence is not False), now)
    if transitioning:
        group_recovery['transition_since'] = transition_since
    report = {'version': 1, 'gateway': {'control_ready': bool(ready), 'persistence_healthy': persistence,
              'https': https, 'tls_invalid': tls_invalid, 'certificate_expires_unix_seconds': certificate_expires,
              'media_api': paths is not None,
              'units': statuses, 'recovery_budget_used': len(group_recovery['attempts'])},
              'devices': [], 'actions': []}
    if action:
        report['actions'].append({'unit': GROUP})
    detections = {d['id']: d['detection_fresh'] for d in health.get('cameras', [])} if valid_health else {}
    updated = {'group': group_recovery, 'devices': {}}
    device_actions = 0
    for spec in specs:
        name = spec['id']
        old = state.get('devices', {}).get(name, {})
        progress = old.get('progress', {})
        if spec['kind'] == 'camera':
            result = attempt(lambda: camera_progress(spec, paths, detections.get(name), progress, now)) if paths is not None else None
        else:
            result = attempt(lambda: telemetry_progress(spec, progress, now))
        progress, device = result if result is not None else ({}, {'state': 'unknown'})
        fault = (spec['kind'] == 'camera' and not group_fault and ready and https
                 and statuses is not None and (statuses.get(spec['unit']) != 'active'
                     or device['state'] == 'stalled' or device.get('offline_seconds', 0) >= OFFLINE_GRACE))
        recovery, action = recover(old.get('recovery', {}), fault, now, admitted=device_actions < MAX_DEVICE_RESTARTS)
        if action:
            device_actions += 1
            unit = spec['unit']
            report['actions'].append({'unit': unit})
        updated['devices'][name] = {'progress': progress, 'recovery': recovery}
        report['devices'].append({'id': name, 'kind': spec['kind'], **device,
                                  'recovery_budget_used': len(recovery['attempts'])})
    return updated, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--directory', type=Path, default=Path('/etc/nxrs-monitor'))
    parser.add_argument('--runtime', type=Path, default=Path('/run/nxrs-watchdog'))
    args = parser.parse_args()
    # systemd starts one instance; also reject concurrent manual invocations.
    lock_fd = os.open(args.runtime / 'monitor.lock', os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    with os.fdopen(lock_fd, 'wb') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        run_pass(args)


def run_pass(args):
    settings = read_json(args.directory / 'monitor.json')
    control = read_json(args.directory / 'config.json')
    security = read_json(args.directory / 'security.json')
    state_path = args.runtime / 'state.json'
    try:
        state = read_json(state_path)
    except FileNotFoundError:
        state = {}
    state, report = evaluate(settings, control, security, state, time.monotonic())
    report['observed_unix_seconds'] = int(time.time())
    disk = os.statvfs('/var/lib')
    report['gateway']['storage_free_bytes'] = disk.f_bavail * disk.f_frsize
    report['gateway']['load_average'] = list(os.getloadavg())
    with open('/proc/meminfo', encoding='ascii') as stream:
        memory = {}
        for line in stream:
            key, _, value = line.partition(':')
            if key in ('MemTotal', 'MemAvailable'):
                memory[key] = int(value.split()[0]) * 1024
    report['gateway']['memory_bytes'] = memory
    # Status contains neither authentication material nor media contents.
    write_json(state_path, state)
    allowed = [GROUP, *(s['unit'] for s in device_specs(control, settings) if 'unit' in s)]
    for action in report['actions']:
        action['queued'] = attempt(lambda: restart(action['unit'], allowed)) is True
    write_json(args.runtime / 'status.json', report)
    write_text(args.runtime / 'status.prom', metrics(report))
    for action in report['actions']:
        print('NXRS watchdog recovery:', action['unit'], 'queued' if action['queued'] else 'failed', flush=True)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        raise SystemExit('NXRS watchdog pass failed; inspect local configuration and service status')
