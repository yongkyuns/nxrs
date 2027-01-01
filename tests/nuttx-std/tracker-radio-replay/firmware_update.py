#!/usr/bin/env python3
"""Physical authenticated BLE firmware peer; firmware keys are read on stdin.

Use a signed image and matching loader. Version queries report only a confirmed
running image. Interrupted runs deliberately omit payload or commit bytes.
"""
import argparse
import asyncio
import struct
import sys
import time
from pathlib import Path

from bleak import BleakClient, BleakScanner
from bleak.exc import BleakError, BleakGATTProtocolError
from bumble.att import ATT_Error, ErrorCode

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'tracker-sim'))
from ble_tls_peer import BleTlsStream

SERVICE = '3cb1de6e-a955-49b7-be4f-c4572d3f3420'
RX = '3cb1de6e-a955-49b7-be4f-c4572d3f3421'
TX = '3cb1de6e-a955-49b7-be4f-c4572d3f3422'
SELECT = b'NXRS\x09'


class Ingress:
    def __init__(self, client):
        self.client = client

    async def write_value(self, packet, with_response):
        try:
            await self.client.write_gatt_char(RX, packet, response=with_response)
        except BleakGATTProtocolError as error:
            if with_response and int(error.code) == ErrorCode.UNLIKELY_ERROR:
                # Map the native backpressure result to the shared byte-stream
                # peer's bounded, offset-aware replay policy.
                raise ATT_Error(ErrorCode.UNLIKELY_ERROR) from error
            raise


class Egress:
    def __init__(self, client):
        self.client = client

    async def subscribe(self, callback):
        await self.client.start_notify(TX, lambda _, packet: callback(packet))


async def response(stream, marker, remaining):
    first = await stream.read_exact(1)
    while first == b'{':
        for _ in range(1024):
            if await stream.read_exact(1) == b'\n':
                break
        else:
            raise RuntimeError('oversized dashboard')
        first = await stream.read_exact(1)
    assert first + await stream.read_exact(3) == marker
    return await stream.read_exact(remaining)


async def operation(args, key):
    device = await BleakScanner.find_device_by_filter(
        lambda _, ad: SERVICE in (value.lower() for value in ad.service_uuids),
        service_uuids=[SERVICE], timeout=20)
    if device is None:
        raise RuntimeError('Tracker advertisement unavailable')
    async with BleakClient(device, services=[SERVICE], timeout=20) as client:
        stream = BleTlsStream(Ingress(client), Egress(client), key)
        await stream.subscribe()
        characteristic = client.services.get_characteristic(RX)
        limit = min(244, characteristic.max_write_without_response_size)
        if limit > 20:
            for probe, overhead in ((4, 5), (2, 1)):
                try:
                    await stream.rx.write_value(bytes([probe]) + bytes(limit - 1), True)
                except (BleakError, ATT_Error):
                    continue
                stream.windowed_writes = probe == 4
                stream.ingress_payload = limit - overhead
                break
        await stream.handshake()
        print(f'Authenticated BLE; ingress {stream.ingress_payload} bytes, windowed={stream.windowed_writes}', flush=True)
        if args.image is None:
            await stream.sendall(SELECT + b'NXI1')
            version = await response(stream, b'NXVS', 8)
            major, minor, revision, build = struct.unpack('<BBHI', version)
            print(f'Confirmed image {major}.{minor}.{revision}+{build}', flush=True)
            await stream.idle(0.1)
            if args.expect is not None:
                assert args.expect == f'{major}.{minor}.{revision}+{build}'
            return
        image = args.image.read_bytes()
        assert image[:4] == b'\x3d\xb8\xf3\x96' and 32 <= len(image) <= 2 * 1024 * 1024
        await stream.sendall(SELECT + b'NXU1')
        maximum = int.from_bytes(await response(stream, b'NXRD', 4), 'big')
        assert len(image) <= maximum
        await stream.sendall(len(image).to_bytes(4, 'big'))
        start = time.monotonic()
        limit = min(len(image), args.interrupt_after) if args.interrupt_after else len(image)
        for offset in range(0, limit, 1024):
            await stream.sendall(image[offset:min(offset + 1024, limit)])
            if offset % 65536 == 0:
                print(f'Sent {offset}/{len(image)} bytes', flush=True)
        if args.interrupt_after:
            print(f'Interrupted at {limit} bytes', flush=True)
            return
        await stream.sendall(b'DONE')
        await response(stream, b'NXOK', 0)
        print(f'Receipt for {len(image)} bytes in {time.monotonic() - start:.2f} s', flush=True)
        if args.omit_commit:
            print('Interrupted after receipt, before commit', flush=True)
            return
        await stream.sendall(b'CMIT')
        print('Commit sent; installation pending', flush=True)
        # The product owns radio retirement. Keep the link available until it
        # disconnects or the receipt has had time to reach its existing owner.
        await asyncio.sleep(2)


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', type=Path)
    parser.add_argument('--interrupt-after', type=int)
    parser.add_argument('--omit-commit', action='store_true')
    parser.add_argument('--expect')
    args = parser.parse_args()
    key = bytes.fromhex(sys.stdin.read().strip())
    assert len(key) == 32
    async with asyncio.timeout(940 if args.image else 60):
        await operation(args, key)


if __name__ == '__main__':
    asyncio.run(main())
