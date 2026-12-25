"""Independent TLS-PSK peer for the explicit native host qualification."""
import socket
import ssl
import struct
import sys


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
