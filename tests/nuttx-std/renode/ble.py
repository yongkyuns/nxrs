"""Exercise the native Nordic UART H4 path with an independent GATT peer."""
import argparse
import asyncio
from contextlib import asynccontextmanager, suppress
from pathlib import Path
import socket
import sys

from bumble.core import AdvertisingData, UUID
from bumble.device import Device
from bumble.gatt import Characteristic, CharacteristicValue, Service
from bumble.hci import Address, LeFeatureMask
from bumble.transport.common import ParserSource

from prepare import prepare

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent))
from rtos_harness.nuttx import build_firmware
from run import invocation

# The tracker tests use the same modeled controller and byte transport.
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tracker-sim"))
from h4_peer import BluetoothLink, H4Controller, PhoneController, Stream, pump

SERVICE_UUID = UUID("4e585253-0002-4000-8000-000000000001")
VALUE_UUID = UUID("4e585253-0001-4000-8000-000000000002")


def port():
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        return reservation.getsockname()[1]


async def connect(port_number):
    for _ in range(100):
        try:
            return await asyncio.open_connection("127.0.0.1", port_number)
        except OSError:
            await asyncio.sleep(0.1)
    raise TimeoutError("Renode UART connection")


@asynccontextmanager
async def session(args, platform, models, commands, out, h4_observer=None, h4_sender=None):
    console_port, hci_port = port(), port()
    if console_port == hci_port:
        raise RuntimeError("UART ports must be distinct")
    commands = [
        *commands,
        f'emulation CreateServerSocketTerminal {console_port} "console_uart" false',
        'connector Connect sysbus.uart0 console_uart',
        f'emulation CreateServerSocketTerminal {hci_port} "ble_hci_uart" false',
        'connector Connect sysbus.uart1 ble_hci_uart',
    ]
    if h4_sender is not None:
        commands.append('h4_rx_install ble_hci_uart')
    command = invocation(args.renode, args.image, platform, out, commands, models, advance=False)
    with (out / "renode.log").open("wb") as log:
        process = await asyncio.create_subprocess_exec(
            *command, stdin=asyncio.subprocess.PIPE, stdout=log, stderr=asyncio.subprocess.STDOUT)
        sockets = []
        task = None
        try:
            console, console_writer = await connect(console_port)
            sockets.append(console_writer)
            hci, hci_writer = await connect(hci_port)
            sockets.append(hci_writer)
            source = ParserSource()
            link = BluetoothLink()
            controller = H4Controller("Nordic H4", source, Stream(hci_writer, observe=h4_sender), link=link,
                                      public_address="F0:F1:F2:F3:F4:01")
            def receive(data):
                source.parser.feed_data(data)
                if h4_observer is not None:
                    h4_observer(len(data))

            task = asyncio.create_task(pump(hci, receive))
            central = PhoneController("BLE peer", link=link, public_address="F0:F1:F2:F3:F4:02")
            # The NuttX host uses legacy advertising reports. Select that
            # supported controller mode on both modeled radios.
            legacy = ~(LeFeatureMask.LE_EXTENDED_ADVERTISING | LeFeatureMask.LE_PERIODIC_ADVERTISING)
            controller.le_features &= legacy
            central.le_features &= legacy
            peer = Device.with_hci("BLE peer", Address("F0:F1:F2:F3:F4:A2"), central, central)
            await peer.power_on()
            yield process, console, console_writer, peer, task
        except Exception:
            if "controller" in locals():
                print(f"Recent HCI commands: {list(controller.boot_hci)}")
            raise
        finally:
            if task:
                task.cancel()
                await asyncio.gather(task, return_exceptions=True)
            try:
                for writer in sockets:
                    writer.close()
                with suppress(TimeoutError):
                    await asyncio.wait_for(asyncio.gather(
                        *(writer.wait_closed() for writer in sockets), return_exceptions=True), 2)
            finally:
                if process.returncode is None:
                    try:
                        process.stdin.write(b"quit\n")
                        await asyncio.wait_for(process.stdin.drain(), 1)
                        await asyncio.wait_for(process.wait(), 5)
                    except (TimeoutError, BrokenPipeError, ConnectionResetError):
                        with suppress(ProcessLookupError):
                            process.kill()
                        await process.wait()


async def exercise(args):
    platform, models = prepare({"rtc": args.rtc_source}, args.platforms, args.out / "model")
    async with session(args, platform, models, [], args.out / "run") as (process, console, console_writer, peer, task):
        values = []
        reads = 0

        def write(_connection, value):
            sequence = len(values) % 100
            expected = sequence.to_bytes(4, "big") + bytes((sequence + i) % 256 for i in range(16))
            assert value == expected, (sequence, value.hex())
            values.append(value)

        def read(_connection):
            nonlocal reads
            reads += 1
            return values[-1]

        characteristic = Characteristic(VALUE_UUID, Characteristic.Properties.READ | Characteristic.Properties.WRITE,
                                        Characteristic.READABLE | Characteristic.WRITEABLE,
                                        CharacteristicValue(read=read, write=write))
        peer.add_service(Service(SERVICE_UUID, [characteristic]))
        advertising = bytes(AdvertisingData([(AdvertisingData.COMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS,
                                               SERVICE_UUID.to_pdu_bytes())]))
        await peer.start_advertising(advertising_data=advertising, auto_restart=True)
        process.stdin.write(b"start\n")
        await process.stdin.drain()
        await asyncio.wait_for(console.readuntil(b"nsh> "), 20)
        for cycle in range(2):
            console_writer.write(b"gatt_client\n")
            await console_writer.drain()
            result = (await asyncio.wait_for(console.readuntil(b"nsh> "), 95)).decode(errors="replace")
            print(result)
            assert ("result=pass pairs=100 bytes_per_pair=20 cleanup_gatt=confirmed "
                    "cleanup_scan=confirmed native_close=confirmed") in result, result[-1500:]
            if task.done():
                task.result()
                raise RuntimeError("H4 UART closed during the test")
            console_writer.write(b"echo gatt-test:$?\n")
            await console_writer.drain()
            status = await asyncio.wait_for(console.readuntil(b"nsh> "), 5)
            assert b"gatt-test:0" in status, status
            assert len(values) == (cycle + 1) * 100, len(values)
        assert reads >= 200, reads
        print(f"PASS: two native Nordic GATT sessions, {len(values)} writes, {reads} reads")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--renode", default="renode")
    image = parser.add_mutually_exclusive_group(required=True)
    image.add_argument("--image", type=Path)
    image.add_argument("--build-dir", type=Path, help="Build the firmware before running")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--platforms", required=True, type=Path)
    parser.add_argument("--rtc-source", required=True, type=Path)
    args = parser.parse_args()
    if args.build_dir is not None:
        build_firmware(args.build_dir, "--manifest-path", str(HERE.parent / "ble/Cargo.toml"),
                       "--bin", "gatt-client", "--profile", "nrf52840-dk-ble-renode",
                       helpers=(HERE.parent / "tracker-sim/h4_init.c",))
        args.image = args.build_dir / "nuttx/nuttx"
    asyncio.run(exercise(args))
