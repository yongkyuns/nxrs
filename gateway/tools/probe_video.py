#!/usr/bin/env python3
"""Optional remote black-box monitor: authenticated HTTPS, WHEP and decoded video.

Run from the viewer network with an ordinary scoped viewer credential. Output is
a small status record containing no image, credentials, SDP or session URL.
"""
import argparse
import asyncio
import json
import os
import re
import ssl
import stat
import time
from pathlib import Path
from urllib.parse import urljoin, urlsplit

import aiohttp
from aiortc import RTCConfiguration, RTCPeerConnection, RTCRtpSender, RTCSessionDescription
from aiortc.mediastreams import MediaStreamError

LIMIT = 65536
DEADLINE = 20


def private_settings(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077 or info.st_size > LIMIT:
            raise ValueError('private monitor settings required')
        return json.loads(stream.read(LIMIT + 1))


def origin(url):
    parts = urlsplit(url)
    if parts.scheme != 'https' or not parts.hostname or parts.username is not None or parts.query or parts.fragment:
        raise ValueError('trusted HTTPS endpoint required')
    return (parts.hostname, parts.port or 443)


async def clipped(response):
    data = await response.content.readexactly(int(response.content_length)) if (
        response.content_length is not None and 0 <= response.content_length <= LIMIT) else None
    if data is not None:
        return data
    result = bytearray()
    async for chunk in response.content.iter_chunked(4096):
        if len(result) + len(chunk) > LIMIT:
            raise ValueError('response exceeds bound')
        result.extend(chunk)
    return bytes(result)


async def fetch(http, method, url, token, *, body=None, content_type=None, status=200):
    headers = {'Authorization': 'Bearer ' + token}
    if content_type is not None:
        headers['Content-Type'] = content_type
    async with http.request(method, url, data=body, headers=headers, allow_redirects=False) as response:
        if response.status not in ((status,) if isinstance(status, int) else status):
            raise ValueError('unexpected response status')
        return response.headers, await clipped(response)


async def probe(http, base, token, camera, permitted_media):
    peer = RTCPeerConnection(RTCConfiguration(iceServers=[]))
    track = asyncio.Queue(maxsize=1)
    grant_token, session = None, None
    try:
        @peer.on('track')
        def received(media):
            if media.kind == 'video' and track.empty():
                track.put_nowait(media)
        transceiver = peer.addTransceiver('video', direction='recvonly')
        transceiver.setCodecPreferences([c for c in RTCRtpSender.getCapabilities('video').codecs if c.mimeType.lower() == 'video/h264'])
        start = time.monotonic()
        async with asyncio.timeout(DEADLINE):
            await peer.setLocalDescription(await peer.createOffer())
            _, data = await fetch(http, 'POST', f'{base}/v1/cameras/{camera}/playback-grants', token,
                                  body=b'{}', content_type='application/json', status=201)
            grant = json.loads(data)
            endpoint = grant['endpoint']
            grant_token = grant['access_token']
            if (grant['camera_id'] != camera or grant['protocol'] != 'whep'
                    or origin(endpoint) not in permitted_media or not re.fullmatch('[0-9a-f]{64}', grant_token)):
                raise ValueError('invalid grant')
            headers, answer = await fetch(http, 'POST', endpoint, grant_token,
                body=peer.localDescription.sdp.encode(), content_type='application/sdp', status=201)
            session = urljoin(endpoint, headers['Location'])
            if origin(session) != origin(endpoint) or not urlsplit(session).path.startswith(urlsplit(endpoint).path + '/'):
                session = None
                raise ValueError('unexpected WHEP session')
            await peer.setRemoteDescription(RTCSessionDescription(sdp=answer.decode(), type='answer'))
            video = await track.get()
            first = None
            previous = None
            frames = 0
            while frames < 5:
                frame = await video.recv()
                if frame.pts is None or (previous is not None and frame.pts <= previous):
                    continue
                first = first or time.monotonic()
                previous = frame.pts
                frames += 1
            finish = time.monotonic()
            return {'state': 'healthy', 'decoded_frames': frames,
                    'time_to_first_frame_seconds': round(first - start, 3),
                    'probe_seconds': round(finish - start, 3),
                    'decoded_fps': round((frames - 1) / max(finish - first, 0.001), 2)}
    except (OSError, ValueError, KeyError, TypeError, asyncio.TimeoutError, aiohttp.ClientError, MediaStreamError):
        return {'state': 'unavailable'}
    finally:
        if session is not None and grant_token is not None:
            try:
                async with asyncio.timeout(3):
                    await fetch(http, 'DELETE', session, grant_token, status=(200, 204, 404, 410))
            except (OSError, ValueError, asyncio.TimeoutError, aiohttp.ClientError):
                pass
        await peer.close()


async def check(settings):
    base = settings['gateway'].rstrip('/')
    if urlsplit(base).path:
        raise ValueError('gateway origin required')
    token = settings['viewer_token']
    if not isinstance(token, str) or not re.fullmatch('[0-9a-f]{64}', token):
        raise ValueError('invalid viewer credential')
    permitted = {origin(base)}
    for endpoint in settings.get('media_origins', []):
        permitted.add(origin(endpoint))
    tls = ssl.create_default_context(cafile=settings.get('ca_file'))
    async with aiohttp.ClientSession(connector=aiohttp.TCPConnector(ssl=tls),
                                    timeout=aiohttp.ClientTimeout(total=8)) as http:
        _, data = await fetch(http, 'GET', base+'/v1/cameras', token)
        catalog = json.loads(data)['cameras']
        if not 1 <= len(catalog) <= 64:
            raise ValueError('invalid catalog')
        ids = [c['camera_id'] for c in catalog]
        if len(set(ids)) != len(ids) or any(not re.fullmatch('[A-Za-z0-9_-]{1,64}', name) for name in ids):
            raise ValueError('invalid camera identity')
        # One reader at a time. Avoid an accidental load spike on a small gateway.
        return [{'id': name, 'kind': 'camera', **await probe(http, base, token, name, permitted)} for name in ids]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('settings', type=Path)
    args = parser.parse_args()
    try:
        devices = asyncio.run(check(private_settings(args.settings)))
    except (OSError, ValueError, TypeError, KeyError, asyncio.TimeoutError, aiohttp.ClientError):
        devices = []
    healthy = bool(devices) and all(device['state'] == 'healthy' for device in devices)
    print(json.dumps({'version': 1, 'observed_unix_seconds': int(time.time()),
                      'healthy': healthy, 'devices': devices}))
    return 0 if healthy else 1


if __name__ == '__main__':
    raise SystemExit(main())
