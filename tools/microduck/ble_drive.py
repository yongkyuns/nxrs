#!/usr/bin/env python3
"""Send motion commands to the Microduck simulator over BLE."""
import argparse
import asyncio
import math

from bleak import BleakClient, BleakScanner

SERVICE = "4e585253-0d55-4000-8000-000000000001"
INGRESS = "4e585253-0d55-4000-8000-000000000002"
COMMANDS = {"stop": 0, "forward": 1, "left": 2, "reverse": 3, "right": 4}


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


async def drive(command, seconds, peer):
    async with BleakClient(await scan(peer), services=[SERVICE], timeout=8) as client:
        loop = asyncio.get_running_loop()
        until = loop.time() + seconds
        try:
            while loop.time() < until:
                await client.write_gatt_char(INGRESS, bytes([command]), response=True)
                await asyncio.sleep(min(.1, max(0, until - loop.time())))
        finally:
            if client.is_connected:
                await client.write_gatt_char(INGRESS, bytes([0]), response=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=COMMANDS)
    parser.add_argument("--seconds", type=float, default=2)
    parser.add_argument("--peer", help="Select a simulator by its Bluetooth address or OS identifier")
    args = parser.parse_args()
    if not math.isfinite(args.seconds) or args.seconds <= 0:
        parser.error("--seconds must be positive and finite")
    asyncio.run(drive(COMMANDS[args.command], args.seconds, args.peer))


if __name__ == "__main__":
    main()
