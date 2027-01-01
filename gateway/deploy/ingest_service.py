"""Optional strict-profile ingest unit; no installation or mutable identity handling."""
import ipaddress
import re
import unicodedata
import vpn

TLS_FILES = dict(ca_certificate_file='camera-ca.pem', camera_certificate_file='camera-peer.pem',
                 client_certificate_file='camera-client.pem', client_key_file='camera-client.key',
                 crl_file='camera-crl.pem')


def configuration(camera, width=640, height=480, acknowledge_http=False, detections=False, *,
                  camera_tls=None, camera_audio=False, bootstrap=None, camera_id='cam_reference',
                  stream_path='reference', runtime='/run/nxrs-ingest'):
    if type(acknowledge_http) is not bool or sum([acknowledge_http, camera_tls is not None, bootstrap is not None]) != 1:
        raise ValueError('choose TLS enrollment or explicit trusted-LAN HTTP acknowledgement')
    if not isinstance(camera, str):
        raise ValueError('literal IPv4:port camera required')
    host, separator, port = camera.rpartition(':')
    if not separator or not port.isascii() or not port.isdecimal():
        raise ValueError('literal IPv4:port camera required')
    address = ipaddress.IPv4Address(host)
    ranges = ['10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '127.0.0.0/8']
    if not any(address in ipaddress.IPv4Network(network) for network in ranges) or not 1 <= int(port) <= 65535:
        raise ValueError('private or loopback camera endpoint required')
    if (address == ipaddress.IPv4Address('127.0.0.1') and int(port) == 8554) \
            or any(type(v) is not int or v % 2 for v in [width, height]) \
            or not 2 <= width <= 1920 or not 2 <= height <= 1080:
        raise ValueError('invalid source, dimensions or publisher collision')
    if type(detections) is not bool:
        raise ValueError('explicit metadata option required')
    if type(camera_audio) is not bool or (camera_audio and acknowledge_http):
        raise ValueError('camera audio requires TLS enrollment')
    config = dict(camera=f'{address}:{int(port)}', allow_insecure_camera_http=acknowledge_http,
        rtsp='127.0.0.1:8554', stream_path=stream_path, publisher_user=f'publisher_{stream_path}',
        publisher_token_file=f'{runtime}/publisher.token', ffmpeg='/usr/bin/ffmpeg',
        publisher='/usr/local/libexec/nxrs-rtsp-publisher',
        width=width, height=height, frame_timeout_ms=3000)
    if camera_tls is not None:
        fields = {'site_id', 'camera_id', 'gateway_id', 'issuer_sha256', 'enrollment_generation'}
        if not isinstance(camera_tls, dict) or set(camera_tls) != fields \
                or any(not isinstance(camera_tls[k], str) or not re.fullmatch(r'[A-Za-z0-9_-]{1,64}', camera_tls[k])
                       for k in ['site_id', 'camera_id', 'gateway_id']) \
                or camera_tls['camera_id'] != camera_id \
                or not isinstance(camera_tls['issuer_sha256'], str) \
                or not re.fullmatch(r'[0-9a-f]{64}', camera_tls['issuer_sha256']) \
                or type(camera_tls['enrollment_generation']) is not int \
                or not 1 <= camera_tls['enrollment_generation'] <= 1_000_000_000:
            raise ValueError('invalid TLS enrollment for the generated camera catalog')
        config['camera_tls'] = {**camera_tls, **{k: f'{runtime}/{v}' for k, v in TLS_FILES.items()}}
    if bootstrap is not None:
        config['bootstrap'] = bootstrap
    if detections:
        config['detections'] = dict(control='127.0.0.1:18081', camera_id=camera_id)
    if camera_audio:
        config['camera_audio'] = True
        config['microphone_control'] = '127.0.0.1:18081'
    return config


def service(require_tls=False):
    # Reuse the base controller's restrictions, not the media-only Netlink exception.
    text = vpn.services()['nxrs-control.service']
    replacements = [
        ('User=nxrs-control\n', 'User=nxrs-ingest\n'),
        ('LoadCredential=config:/etc/nxrs-monitor/config.json\n',
         'LoadCredential=config:/etc/nxrs-monitor/ingest.json\nLoadCredential=publisher:/etc/nxrs-monitor/publisher.token\n'),
        ('ExecStart=/usr/local/libexec/nxrs-gateway-control %d/config\n',
         'RuntimeDirectory=nxrs-ingest\nRuntimeDirectoryMode=0700\n'
         'ExecStartPre=/usr/bin/install -m 0600 %d/config /run/nxrs-ingest/config.json\n'
         'ExecStartPre=/usr/bin/install -m 0600 %d/publisher /run/nxrs-ingest/publisher.token\n'
         'ExecStart=/usr/local/libexec/nxrs-camera-ingest /run/nxrs-ingest/config.json\n'),
        ('ProtectSystem=strict\n', 'ProtectSystem=strict\nReadOnlyPaths=/run\n'),
        ('Restart=on-failure\n', 'Restart=no\n'),
        ('\n[Install]\nWantedBy=multi-user.target\n', ''),
    ]
    for old, new in replacements:
        if text.count(old) != 1:
            raise ValueError('base service template changed; ingest policy needs review')
        text = text.replace(old, new, 1)
    if require_tls:
        text += '\n[Service]\n'
        for name in TLS_FILES.values():
            text += (f'LoadCredential={name}:/etc/nxrs-monitor/{name}\n'
                     f'ExecStartPre=/usr/bin/install -m 0600 %d/{name} /run/nxrs-ingest/{name}\n')
        command = '/usr/local/libexec/nxrs-camera-ingest /run/nxrs-ingest/config.json'
        text = text.replace('ExecStart='+command+'\n', 'ExecStart='+command+' --require-camera-tls\n')
        text += 'ExecStartPre='+command+' --require-camera-tls --check-config\n'
    return text + ('\n[Unit]\nPartOf=nxrs-monitor.target\n'
        'BindsTo=nxrs-control.service nxrs-media.service\nAfter=nxrs-control.service nxrs-media.service\n'
        '\n[Service]\nKillMode=control-group\nSendSIGKILL=yes\nLimitCORE=0\n')


def bootstrap_services(camera_id):
    """One isolated service and one explicit first-enrollment unit per camera."""
    name = f'nxrs-ingest-{camera_id}'
    runtime = f'/run/{name}'
    config = f'/etc/nxrs-monitor/ingest-{camera_id}.json'
    token = f'/etc/nxrs-monitor/publisher-{camera_id}.token'
    command = f'ExecStart=/usr/local/libexec/nxrs-camera-ingest {runtime}/config.json'
    normal = service().replace('nxrs-ingest', name)
    normal = normal.replace('/etc/nxrs-monitor/ingest.json', config)
    normal = normal.replace('/etc/nxrs-monitor/publisher.token', token)
    normal = normal.replace(command + '\n', command + ' --require-camera-tls\n')
    normal += (f'StateDirectory={name}\nStateDirectoryMode=0700\n'
               f'ExecStartPre={command.removeprefix("ExecStart=")} --require-camera-tls --check-config\n')

    # The init operation uses only the config. It owns a separate transient
    # runtime directory, and the same private persistent authority directory.
    common = vpn.services()['nxrs-control.service'].split('[Service]\n', 1)[1]
    common = common.split('LoadCredential=', 1)[0].replace('Type=simple', 'Type=oneshot')
    common = common.replace('User=nxrs-control', f'User={name}').replace('Restart=on-failure', 'Restart=no')
    init_name = f'nxrs-enroll-{camera_id}'
    init = ('[Service]\n' + common + f'RuntimeDirectory={init_name}\nRuntimeDirectoryMode=0700\n'
            f'StateDirectory={name}\nStateDirectoryMode=0700\nReadOnlyPaths=/run\nLimitCORE=0\n'
            f'LoadCredential=config:{config}\n'
            f'ExecStartPre=/usr/bin/install -m 0600 %d/config /run/{init_name}/config.json\n'
            f'ExecStart=/usr/local/libexec/nxrs-camera-ingest /run/{init_name}/config.json --init-bootstrap\n')
    return {f'{name}.service': normal, f'{init_name}.service': init}


def camera_configurations(manifest):
    """Validate a complete home catalog before generating any credentials."""
    if not isinstance(manifest, dict) or set(manifest) != {'site_id', 'gateway_id', 'cameras'}:
        raise ValueError('expected site_id, gateway_id and cameras')
    def valid_id(value):
        return isinstance(value, str) and re.fullmatch(r'[A-Za-z0-9_-]{1,64}', value)
    site_id, gateway_id = manifest['site_id'], manifest['gateway_id']
    if not valid_id(site_id) or not valid_id(gateway_id):
        raise ValueError('invalid site or gateway identity')
    cameras = manifest['cameras']
    if not isinstance(cameras, list) or not 1 <= len(cameras) <= 64:
        raise ValueError('expected 1–64 cameras')
    catalog, configs = [], {}
    ports, endpoints = set(vpn.PORTS.values()) | {9997}, set()
    required = {'id', 'name', 'source', 'camera', 'bootstrap_port', 'width', 'height'}
    for camera in cameras:
        if not isinstance(camera, dict) or not required <= camera.keys() or camera.keys() - required - {'detections', 'audio'}:
            raise ValueError('invalid camera entry')
        camera_id, name, port = camera['id'], camera['name'], camera['bootstrap_port']
        if (not isinstance(camera_id, str) or not re.fullmatch(r'[a-z0-9][a-z0-9_-]{0,18}', camera_id)
                or camera_id in configs or not isinstance(name, str) or not name.strip()
                or len(name) > 128 or any(unicodedata.category(c) in {'Cc', 'Cs'} for c in name)
                or camera['source'] not in ('physical', 'synthetic')
                or type(port) is not int or not 1024 <= port <= 65535 or port in ports):
            raise ValueError('invalid or duplicate camera identity, name, or bootstrap port')
        runtime = f'/run/nxrs-ingest-{camera_id}'
        bootstrap = dict(listen=f'0.0.0.0:{port}', directory=f'/var/lib/nxrs-ingest-{camera_id}/authority',
                         site_id=site_id, camera_id=camera_id, gateway_id=gateway_id)
        config = configuration(camera['camera'], camera['width'], camera['height'],
                               detections=camera.get('detections', True), camera_audio=camera.get('audio', False),
                               bootstrap=bootstrap, camera_id=camera_id, stream_path=camera_id, runtime=runtime)
        if config['camera'] in endpoints:
            raise ValueError('duplicate camera endpoint')
        ports.add(port)
        endpoints.add(config['camera'])
        configs[camera_id] = config
        catalog.append(dict(camera_id=camera_id, name=name, site_id=site_id, gateway_id=gateway_id,
                            source=camera['source'], stream_path=camera_id))
    for endpoint in endpoints:
        address, port = endpoint.rsplit(':', 1)
        if ipaddress.IPv4Address(address).is_loopback and int(port) in ports:
            raise ValueError('local source collides with a gateway listener')
    return catalog, configs
