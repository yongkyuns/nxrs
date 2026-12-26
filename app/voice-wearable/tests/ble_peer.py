"""Independent TLS-PSK peer for the explicit native host qualification."""
import socket
import ssl
import struct
import sys
import time


def read_exact(connection, length):
    output = bytearray()
    while len(output) < length:
        chunk = connection.recv(length - len(output))
        assert chunk, "unexpected connection close"
        output.extend(chunk)
    return bytes(output)


def packet(kind, sequence, body):
    return struct.pack("<2sBBHI", b"NW", 1, kind, len(body), sequence) + body


def receive(connection, kind):
    magic, version, actual, length, sequence = struct.unpack(
        "<2sBBHI", read_exact(connection, 10)
    )
    assert (magic, version, actual) == (b"NW", 1, kind), (actual, kind)
    assert 0 < length <= 256
    return sequence, read_exact(connection, length)


def reply(generation, session, clip, code, value):
    return struct.pack("<BBIQQBQ", 1, 4, generation, session, clip, code, value)


context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
context.check_hostname = False
context.verify_mode = ssl.CERT_NONE  # The PSK authenticates this fixture.
context.minimum_version = ssl.TLSVersion.TLSv1_2
context.maximum_version = ssl.TLSVersion.TLSv1_2
context.set_ciphers("PSK-AES128-GCM-SHA256")
context.set_psk_client_callback(lambda _hint: ("nxrs-tracker-v1", bytes([7]) * 32))
with socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=8) as sock:
    with context.wrap_socket(sock) as connection:
        assert connection.cipher()[0] == "PSK-AES128-GCM-SHA256"
        if len(sys.argv) == 3 and sys.argv[2] == "live-rate":
            _, begin = receive(connection, 1)
            version, kind, generation, session, clip = struct.unpack("<BBIQQ", begin)
            assert (version, kind) == (1, 1)
            started = time.monotonic()
            previous_timestamp = 0
            for index in range(200):
                sequence, live = receive(connection, 4)
                stream, first, timestamp, count, missing, fmt, version = struct.unpack(
                    "<QQQIIHH", live[:36]
                )
                assert sequence == 0
                assert (stream, first, count, missing, fmt, version) == (
                    clip, index * 320, 320, 0, 1, 1
                )
                assert timestamp > previous_timestamp
                assert live[36:] == struct.pack("<hBB", 123, 0, 0) + bytes(160)
                previous_timestamp = timestamp
            _, finish = receive(connection, 1)
            assert finish == struct.pack("<BBIQQQ", 1, 2, generation, session, clip, 64000)
            print(f"PEER_RATE blocks=200 seconds={time.monotonic() - started:.3f}", file=sys.stderr)
            connection.sendall(packet(1, 1, reply(generation, session, clip, 3, 200)))
            assert sys.stdin.buffer.readline() == b"done\n"
            sys.exit(0)
        connection.sendall(packet(2, 1, struct.pack("<QQI", 99, 1, 0)))
        sequence, status = receive(connection, 6)
        assert sequence == 1 and status == struct.pack("<QQIB", 99, 1, 0, 6)
        _, begin = receive(connection, 1)
        version, kind, generation, session, clip = struct.unpack("<BBIQQ", begin)
        assert version == 1 and kind == 1 and generation and session and clip
        # Matching reply begins before Finish and completes after its flush.
        premature = packet(1, 2, reply(generation, session, clip, 1, 11))
        connection.sendall(premature[:13])
        print("premature", flush=True)
        sequence, live = receive(connection, 4)
        assert sequence == 0 and len(live) == 200
        stream, first, timestamp, count, missing, fmt, version = struct.unpack(
            "<QQQIIHH", live[:36]
        )
        assert (stream, first, count, missing, fmt, version) == (clip, 0, 320, 0, 1, 1)
        assert timestamp > 0
        assert live[36:] == struct.pack("<hBB", 123, 0, 0) + bytes(160)
        _, finish = receive(connection, 1)
        assert finish == struct.pack("<BBIQQQ", 1, 2, generation, session, clip, 320)
        connection.sendall(
            premature[13:]
            + packet(1, 3, reply(generation + 1, session, clip, 1, 12))
            + packet(1, 4, reply(generation, session, clip + 1, 2, 13))
            + packet(1, 5, reply(generation, session + 1, clip, 2, 14))
            + packet(1, 6, reply(generation, session, clip, 3, 77))
        )
        # Leave the authenticated connection available until the owner has
        # consumed the final reply. The fixture parent closes stdin on finish.
        assert sys.stdin.readline() == "done\n"
        # The next local capture is cancelled before its queued Begin/Live
        # can reach this stream. Retirement discards both pending lanes.
        try:
            trailing = connection.recv(1)
        except (ssl.SSLEOFError, ConnectionResetError):
            trailing = b""
        assert trailing == b"", "cancelled capture emitted bytes"


def history_request(connection, sequence, offset):
    connection.sendall(packet(2, sequence, struct.pack("<QQI", 99, 3, offset)))


def denied(connection, sequence, offset):
    history_request(connection, sequence, offset)
    actual, status = receive(connection, 6)
    assert actual == sequence and status == struct.pack("<QQIB", 99, 3, offset, 6)


def memo_chunk(connection, sequence, offset):
    history_request(connection, sequence, offset)
    actual, body = receive(connection, 5)
    assert actual == sequence
    assert body[:24] == struct.pack("<QQII", 99, 3, offset, 328)
    stream, first, timestamp, count, missing, fmt, version = struct.unpack(
        "<QQQIIHH", body[24:60]
    )
    assert (stream, first, count, missing, fmt, version) == (6, 0, 640, 0, 1, 1)
    assert timestamp > 0
    expected = struct.pack("<hBB", 11, 0, 0) + bytes(160)
    expected += struct.pack("<hBB", 17, 0, 0) + bytes(160)
    assert body[60:] == expected[offset:offset + 196]


def connect():
    return context.wrap_socket(socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=8))


with connect() as connection:
    denied(connection, 1, 0)
    assert sys.stdin.readline() == "grant\n"
    memo_chunk(connection, 2, 0)
    # Disconnect before acknowledging the verified 196-byte prefix.

with connect() as connection:
    denied(connection, 1, 196)
    assert sys.stdin.readline() == "grant2\n"
    memo_chunk(connection, 2, 196)
    connection.sendall(packet(3, 2, struct.pack("<QQI", 99, 3, 328)))
    history_request(connection, 3, 0)
    # The local recording action revokes this newly queued history frame.
    try:
        trailing = connection.recv(1)
    except (ssl.SSLEOFError, ConnectionResetError):
        trailing = b""
    assert trailing == b"", "revoked history emitted bytes"
