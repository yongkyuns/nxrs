"""Bounded mixed JSON / Protobuf system-log stream reader for collector peers.

Generate log_pb2.py from service/logging/proto/log.proto and put its
output directory on PYTHONPATH. JSON-only peers need no Protobuf runtime.
"""
import asyncio

TAG = 0xa8
VERSION = 1
HEADER = 4
MAX_DATA = 96
MAX_PAYLOAD = 109


def payload_length(header):
    if len(header) != HEADER or header[0] != TAG or header[1] != VERSION:
        raise ValueError('invalid log frame header')
    length = int.from_bytes(header[2:4], 'little')
    if not 5 <= length <= MAX_PAYLOAD:
        raise ValueError('invalid log frame length')
    return length


def decode_protobuf(raw):
    from google.protobuf.message import DecodeError
    from log_pb2 import LogChunk

    length = payload_length(raw[:HEADER])
    if len(raw) != HEADER + length:
        raise ValueError('incomplete log frame')
    try:
        message = LogChunk.FromString(raw[HEADER:])
    except DecodeError as error:
        raise ValueError('invalid log protobuf') from error
    if not message.IsInitialized() or message.HasField('lost_bytes') or not 1 <= len(message.data) <= MAX_DATA:
        raise ValueError('invalid log chunk')
    # Preserve the existing collector and recording data model on the host.
    return {'v': 1, 'kind': 'syslog', 'seq': message.sequence, 'lost': None, 'hex': message.data.hex()}


def read_frame(stream, limit=288):
    """Return (bytes, complete) or None at clean EOF. Never join streams."""
    first = stream.read(1)
    if not first:
        return None
    if first == b'\n':
        return first, True
    if first[0] == TAG:
        header = first + stream.read(HEADER - 1)
        if len(header) < HEADER:
            return header, False
        count = payload_length(header)
        if HEADER + count > limit:
            raise ValueError('oversized log record')
        payload = stream.read(count)
        return header + payload, len(payload) == count
    raw = first + stream.readline(limit - 1)
    if len(raw) >= limit and not raw.endswith(b'\n'):
        raise ValueError('oversized JSON record')
    return raw, raw.endswith(b'\n')


async def read_frame_async(stream, limit=288):
    first = await stream.read(1)
    if not first:
        return None
    if first == b'\n':
        return first, True
    if first[0] == TAG:
        try:
            header = first + await stream.readexactly(HEADER - 1)
        except asyncio.IncompleteReadError as error:
            return first + error.partial, False
        count = payload_length(header)
        if HEADER + count > limit:
            raise ValueError('oversized log record')
        try:
            return header + await stream.readexactly(count), True
        except asyncio.IncompleteReadError as error:
            return header + error.partial, False
    raw = first + await stream.readline()
    if len(raw) > limit:
        raise ValueError('oversized JSON record')
    return raw, raw.endswith(b'\n')
