"""Independent TLS-PSK watch peer for the explicit native host qualification."""
import socket
import ssl
import struct
import sys


def exact(connection, count):
    result = bytearray()
    while len(result) < count:
        chunk = connection.recv(count - len(result))
        assert chunk, "unexpected close"
        result.extend(chunk)
    return bytes(result)


def send(connection, kind, request, body):
    packet = struct.pack("<2sBBHI", b"NW", 1, kind, len(body), request) + body
    # The receiving owner must admit only complete frames.
    connection.sendall(packet[:7])
    connection.sendall(packet[7:])


def receive(connection, kind):
    magic, version, actual, length, request = struct.unpack("<2sBBHI", exact(connection, 10))
    assert (magic, version, actual) == (b"NW", 1, kind)
    assert 0 < length <= 256
    return request, exact(connection, length)


def control(connection, request, body, status=0):
    send(connection, 1, request, body)
    _, response = receive(connection, 1)
    assert response == struct.pack("<BBIB", 1, 0x80, request, status), response


def denied(connection):
    send(connection, 2, 1, struct.pack("<QQI", 99, 1, 0))
    assert receive(connection, 6) == (1, struct.pack("<QQIB", 99, 1, 0, 6))


context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
context.check_hostname = False
context.verify_mode = ssl.CERT_NONE  # TLS PSK authenticates the fixture peer.
context.minimum_version = ssl.TLSVersion.TLSv1_2
context.maximum_version = ssl.TLSVersion.TLSv1_2
context.set_ciphers("PSK-AES128-GCM-SHA256")
context.set_psk_client_callback(lambda _: ("nxrs-tracker-v1", bytes([7]) * 32))
address = ("127.0.0.1", int(sys.argv[1]))
with socket.create_connection(address, timeout=8) as sock:
    with context.wrap_socket(sock) as connection:
        assert connection.cipher()[0] == "PSK-AES128-GCM-SHA256"
        denied(connection)
        control(connection, 2, struct.pack("<BBHI", 1, 1, 2, 7) + b"CALL HOME")
        _, dismiss = receive(connection, 1)
        assert dismiss == struct.pack("<BBI", 1, 0x81, 7)
        control(connection, 3, struct.pack("<BBHI", 1, 1, 0, 0))
        _, window = receive(connection, 1)
        assert window == struct.pack("<BBQQQB", 1, 0x82, 99, 1, 2, 0)
        control(connection, 4, struct.pack("<BBQ", 1, 2, 120))
        control(connection, 5, struct.pack("<BBQ", 1, 3, 180))
        control(connection, 6, struct.pack("<BBQ", 1, 3, 110), 1)
        send(connection, 2, 7, struct.pack("<QQI", 99, 1, 5))
        sequence, record = receive(connection, 5)
        assert sequence == 7
        assert struct.unpack("<QQII", record[:24]) == (99, 1, 5, 17)
        assert struct.unpack("<QQQIIHH", record[24:60]) == (1, 0, 60_000_000, 1, 0, 3, 1)
        expected = struct.pack("<BQIHh", 15, 42, 7, 80, 3625)
        assert record[60:] == expected[5:]
        send(connection, 3, 7, struct.pack("<QQI", 99, 1, 17))

with socket.create_connection(address, timeout=8) as sock:
    with context.wrap_socket(sock) as connection:
        denied(connection)  # A replaced peer needs a fresh local sync grant.
        control(connection, 2, struct.pack("<BBHI", 1, 1, 1, 7) + b"NEW PEER")
        control(connection, 3, struct.pack("<BBHI", 1, 1, 1, 8) + b"\x00", 1)
        # Hold this peer until the firmware verifies the new view, current alarm,
        # and refusal of the previous local notification action.
        assert sys.stdin.buffer.readline() == b"done\n"
