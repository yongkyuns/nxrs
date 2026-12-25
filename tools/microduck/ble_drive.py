#!/usr/bin/env python3
"""Send authorized, time-bounded motion commands to the Microduck simulator."""
import argparse
import asyncio
import math
import os
import ssl
import stat
from pathlib import Path

from bleak import BleakClient, BleakScanner

SERVICE = "4e585253-0d55-4000-8000-000000000001"
INGRESS = "4e585253-0d55-4000-8000-000000000002"
EGRESS = "4e585253-0d55-4000-8000-000000000003"
COMMANDS = {"stop": 0, "forward": 1, "left": 2, "reverse": 3, "right": 4}


def read_key(path: Path) -> bytes:
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077
                or (hasattr(os, "getuid") and info.st_uid != os.getuid())):
            raise ValueError("pairing file must be a private regular file")
        key = source.read(33)
    if len(key) != 32 or not any(key):
        raise ValueError("pairing file is not ready or invalid")
    return key


async def scan(peer):
    devices = await BleakScanner.discover(timeout=4, return_adv=True, service_uuids=[SERVICE])
    matches = [
        device for device, advert in devices.values()
        if SERVICE in advert.service_uuids and (peer is None or device.address.lower() == peer.lower())
    ]
    if len(matches) != 1:
        found = ", ".join(device.address for device in matches) or "none"
        raise RuntimeError(f"Expected one Microduck simulator, found {found}. Select its address with --peer.")
    return matches[0]


class SecureCommands:
    def __init__(self, client, key):
        self.client = client
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        if not hasattr(context, "set_psk_client_callback") or not ssl.HAS_PSK:
            raise RuntimeError("Python 3.13 or later with OpenSSL PSK support is required")
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_2
        context.set_ciphers("PSK-AES128-GCM-SHA256")
        context.set_psk_client_callback(lambda _: ("nxrs-tracker-v1", key))
        self.incoming, self.outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
        self.tls = context.wrap_bio(self.incoming, self.outgoing, server_hostname=None)

    async def flush(self):
        while self.outgoing.pending:
            await self.client.write_gatt_char(INGRESS, self.outgoing.read(20), response=True)

    async def poll(self):
        await self.flush()
        data = await self.client.read_gatt_char(EGRESS)
        if data:
            self.incoming.write(data)
        else:
            await asyncio.sleep(.005)

    async def handshake(self):
        async with asyncio.timeout(8):
            while True:
                try:
                    self.tls.do_handshake()
                    await self.flush()
                    if self.tls.cipher()[0] != "PSK-AES128-GCM-SHA256":
                        raise RuntimeError("unexpected pairing cipher")
                    return
                except ssl.SSLWantReadError:
                    await self.poll()

    async def reply(self, command):
        async with asyncio.timeout(1):
            request = bytearray()
            while len(request) < 4:
                try:
                    data = self.tls.read(4 - len(request))
                    if not data:
                        raise EOFError("command session ended")
                    request.extend(data)
                except ssl.SSLWantReadError:
                    await self.poll()
            response = bytes(request) + bytes([command])
            while response:
                try:
                    response = response[self.tls.write(response):]
                except ssl.SSLWantWriteError:
                    await self.flush()
            await self.flush()


async def drive(command, seconds, peer, key):
    async with BleakClient(await scan(peer), services=[SERVICE], timeout=8) as client:
        secure = SecureCommands(client, key)
        await secure.handshake()
        loop = asyncio.get_running_loop()
        until = loop.time() + seconds
        try:
            while loop.time() < until:
                await secure.reply(command)
        finally:
            # Neutral is an authorized reply too. On transport loss,
            # the device expires the previous command independently.
            if client.is_connected:
                try:
                    await secure.reply(0)
                except (TimeoutError, EOFError, OSError, ssl.SSLError):
                    pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=COMMANDS)
    parser.add_argument("--seconds", type=float, default=2)
    parser.add_argument("--peer", help="Select a simulator by its Bluetooth address or OS identifier")
    parser.add_argument("--pairing-file", type=Path, required=True, help="private key file created by the running PIL host")
    args = parser.parse_args()
    if not math.isfinite(args.seconds) or args.seconds <= 0:
        parser.error("--seconds must be positive and finite")
    asyncio.run(drive(COMMANDS[args.command], args.seconds, args.peer, read_key(args.pairing_file)))


if __name__ == "__main__":
    main()
