#!/usr/bin/env python3
"""Probe the confirmed version or interrupt one enrolled Home Cam upload.

The ordinary gateway ingest process must be joined before using this peer.
Use a disposable qualification authority and a signed image; no credential
or private key is printed. Full installs use nxrs-camera-ingest --update.
"""
import argparse
import ipaddress
import socket
import ssl
import struct
from pathlib import Path


def exact(connection, count):
    data = bytearray()
    while len(data) < count:
        chunk = connection.recv(count - len(data))
        if not chunk:
            raise EOFError('Camera closed update connection')
        data.extend(chunk)
    return bytes(data)


def run(args):
    authority = args.authority
    generation = int((authority / 'generation').read_text())
    assert generation > 0
    grant = authority / f'grant-{generation}'
    address = str(ipaddress.IPv4Address((grant / 'camera.ip').read_bytes()))
    context = ssl.create_default_context(cafile=authority / 'ca.pem')
    context.check_hostname = False
    context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
    context.load_cert_chain(grant / 'client.pem', grant / 'client.key')
    expected = ssl.PEM_cert_to_DER_cert((grant / 'camera.pem').read_text())
    with socket.create_connection((address, 8443), timeout=10) as tcp:
        with context.wrap_socket(tcp, server_hostname=None) as connection:
            assert connection.getpeercert(binary_form=True) == expected
            if args.image is None:
                connection.sendall(b'NXI1')
                assert exact(connection, 4) == b'NXVS'
                version = '%d.%d.%d+%d' % struct.unpack('<BBHI', exact(connection, 8))
                print(f'Confirmed camera image {version}')
                if args.expect:
                    assert version == args.expect
                return
            image = args.image.read_bytes()
            assert image[:4] == b'\x3d\xb8\xf3\x96'
            connection.sendall(b'NXU1')
            assert exact(connection, 4) == b'NXRD'
            maximum = int.from_bytes(exact(connection, 4), 'big')
            assert 32 <= len(image) <= maximum
            connection.sendall(len(image).to_bytes(4, 'big'))
            count = min(args.interrupt_after, len(image))
            connection.sendall(image[:count])
            print(f'Interrupted authenticated camera upload at {count} bytes')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--authority', type=Path, required=True)
    parser.add_argument('--image', type=Path)
    parser.add_argument('--interrupt-after', type=int, default=16384)
    parser.add_argument('--expect')
    arguments = parser.parse_args()
    assert arguments.interrupt_after > 0
    run(arguments)
