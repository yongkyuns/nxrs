"""Authenticate to the ordinary wearable owners through native Nordic H4/GATT."""
import argparse
import asyncio
from contextlib import suppress
import os
import re
from pathlib import Path
import ssl
import struct
import sys
import time

from bumble.att import ATT_Error, ErrorCode
from bumble.core import AdvertisingData, UUID
from bumble.device import Peer
from bumble.gatt import Characteristic

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE.parents[2]))
from rtos_harness.nuttx import build_firmware
from ble import session
from prepare import prepare
from run import monitor_path

from ble_tls_peer import BleTlsStream

KEY = bytes([7]) * 32
POSITION = struct.Struct("<QQI")
META = struct.Struct("<QQQIIHH")
HEADER = struct.Struct("<2sBBHI")


async def monitor(process, command):
    process.stdin.write((command + "\n").encode())
    await process.stdin.drain()


async def shell(console, writer, command):
    writer.write((command + "\n").encode())
    await writer.drain()
    output = (await asyncio.wait_for(console.readuntil(b"nsh> "), 15)).decode(errors="replace")
    print(output, flush=True)
    return output


async def native_link_retained(console, writer):
    lines = (await shell(console, writer, "cat /dev/fixture-link")).splitlines()
    states = [line.strip() for line in lines if line.strip() in ("0", "1")]
    assert len(states) == 1, f"missing native link state: {lines}"
    return states[0] == "1"


def tx_workers(tasks):
    # The reserved per-slot worker uses the same task and stack for every link.
    return {int(line.split()[0]): bool(re.search(r"\bWaiting\s+Semaphore\b", line))
            for line in tasks.splitlines() if re.search(r"\bBT_Conn_Tx\b", line)}


async def open_stream(phone, app, *, key=KEY, notifications=True, ack_interval=0.015):
    suffix = "81" if app == "voice" else "82"
    base = "0433CDAD-E2B8-4223-A779-8DFBA852" + suffix
    index = 4 if notifications else 1
    service_uuid, rx_uuid, tx_uuid = (UUID(base + f"{i:02X}") for i in range(index, index + 3))
    seen = asyncio.get_running_loop().create_future()

    def advertisement(event):
        lists = (event.data.get_all(AdvertisingData.INCOMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS)
                 + event.data.get_all(AdvertisingData.COMPLETE_LIST_OF_128_BIT_SERVICE_CLASS_UUIDS))
        if any(service_uuid in values for values in lists) and not seen.done():
            seen.set_result(event.address)

    phone.on("advertisement", advertisement)
    try:
        await phone.start_scanning(legacy=True, active=True, filter_duplicates=False)
        try:
            address = await asyncio.wait_for(seen, 15)
        finally:
            await phone.stop_scanning()
    finally:
        phone.remove_listener("advertisement", advertisement)

    async with asyncio.timeout(15):
        connection = await phone.connect(address)
        gatt = Peer(connection)
        services = await gatt.discover_service(service_uuid)
        assert len(services) == 1, services
        characteristics = await services[0].discover_characteristics()
        rx, tx = (next(c for c in characteristics if c.uuid == uuid) for uuid in (rx_uuid, tx_uuid))
        assert tx.properties == (Characteristic.Properties.NOTIFY if notifications
                                 else Characteristic.Properties.READ)
        stream = BleTlsStream(rx, tx, key, ack_interval=ack_interval)
        if notifications:
            mtu = await gatt.request_mtu(247)
            print(f"{app}: negotiated ATT MTU {mtu}", flush=True)
            await stream.subscribe()
            limit = min(244, mtu - 3)
            if limit > 20:
                for probe, overhead in ((4, 5), (2, 1)):
                    try:
                        await rx.write_value(bytes([probe]) + bytes(limit - 1), with_response=True)
                    except ATT_Error as error:
                        assert error.error_code == ErrorCode.UNLIKELY_ERROR, error
                    else:
                        stream.windowed_writes = probe == 4
                        stream.ingress_payload = limit - overhead
                        break
        return connection, stream


async def authenticate(phone, app, *, wrong=False, notifications=True, ack_interval=0.015):
    connection, stream = await open_stream(phone, app, key=bytes([8]) * 32 if wrong else KEY,
                                           notifications=notifications, ack_interval=ack_interval)
    disconnected = asyncio.Event()
    connection.on("disconnection", lambda *_: disconnected.set())
    handshake = asyncio.create_task(stream.handshake())
    closed = asyncio.create_task(disconnected.wait())
    try:
        done, _ = await asyncio.wait((handshake, closed), timeout=35,
                                     return_when=asyncio.FIRST_COMPLETED)
        assert done, "neither TLS handshake nor link retirement completed"
        if wrong:
            if handshake.done():
                try:
                    handshake.result()
                except (ssl.SSLError, ATT_Error, EOFError, ConnectionError) as error:
                    print(f"Incorrect key rejected: {type(error).__name__}", flush=True)
                else:
                    raise AssertionError("incorrect key authenticated")
            else:
                assert disconnected.is_set()
                print("Incorrect key retired native BLE link", flush=True)
            assert stream.offset > 0 and stream.acknowledged_writes > 0, "no TLS exchange before refusal"
            if not disconnected.is_set():
                with suppress(Exception):
                    await connection.disconnect()
            return
        assert handshake.done(), "link disconnected before authentication"
        handshake.result()
        print(f"{app}: TLS 1.2 PSK-AES128-GCM-SHA256 authenticated", flush=True)
        return connection, stream
    finally:
        for task in (handshake, closed):
            if not task.done():
                task.cancel()
        await asyncio.gather(handshake, closed, return_exceptions=True)


async def send(stream, kind, sequence, body):
    await stream.sendall(HEADER.pack(b"NW", 1, kind, len(body), sequence) + body)


async def receive(stream, expected=None, timeout=15):
    async with asyncio.timeout(timeout):
        magic, version, kind, length, seq = HEADER.unpack(await stream.read_exact(HEADER.size))
        assert (magic, version) == (b"NW", 1) and 0 < length <= 256
        if expected is not None:
            assert kind == expected, (kind, expected)
        return kind, seq, await stream.read_exact(length)


async def denied(stream, seq, record, offset=0):
    demand = POSITION.pack(99, record, offset)
    await send(stream, 2, seq, demand)
    assert await receive(stream, 6) == (6, seq, demand + bytes([6]))


async def history(stream, seq, record, offset=0, *, first_only=False):
    print(f"History request record {record} offset {offset}", flush=True)
    await send(stream, 2, seq, POSITION.pack(99, record, offset))
    output = bytearray()
    metadata = None
    total = None
    while True:
        _, actual, body = await receive(stream, 5)
        assert actual == seq
        history_id, record_id, first, size = struct.unpack("<QQII", body[:24])
        assert (history_id, record_id, first) == (99, record, offset + len(output))
        meta = META.unpack(body[24:60])
        if metadata is None:
            metadata, total = meta, size
        assert (meta, size) == (metadata, total)
        assert body[60:] and len(body[60:]) <= 196
        output.extend(body[60:])
        next_offset = offset + len(output)
        assert next_offset <= total
        print(f"History record {record}: {next_offset}/{total} bytes", flush=True)
        if first_only:
            return metadata, total, bytes(output)
        await stream.idle(0.03)
        await send(stream, 3, seq, POSITION.pack(99, record, next_offset))
        if next_offset == total:
            return metadata, total, bytes(output)


async def monitor_sequence(process, log, commands):
    # Renode's asynchronous log lines can split a printed monitor marker.
    # A file created by the monitor after the preceding commands is an
    # independent completion signal, even while the UART logger is active.
    marker = log.with_name(f".nxrs-step-{time.monotonic_ns()}").resolve()
    encoded = str(marker).encode().hex()
    signal = (f"python \"import binascii; "
              f"open(binascii.unhexlify('{encoded}').decode('utf-8'), 'w').close()\"")
    try:
        await monitor(process, "\n".join([*commands, signal]))
        async with asyncio.timeout(15):
            while not marker.exists():
                await asyncio.sleep(0.01)
    finally:
        marker.unlink(missing_ok=True)


async def grant_voice(process, log):
    commands = ["pause"]
    for _ in range(3):
        commands += ["sysbus.gpio0.sw0 Press", 'emulation RunFor "0.10"',
                     "sysbus.gpio0.sw0 Release", 'emulation RunFor "0.10"']
    commands += ["sysbus.gpio0.sw0 Press", 'emulation RunFor "0.45"',
                 "sysbus.gpio0.sw0 Release", 'emulation RunFor "0.15"', "start"]
    await monitor_sequence(process, log, commands)


async def record_voice(process, stream, controller, log):
    release = asyncio.Event()
    finished = asyncio.Event()
    output = bytearray()

    async def advance():
        await monitor_sequence(process, log, ['emulation RunFor "0.01"'])
        # The controller and TLS peer run outside virtual time. Allow host
        # dispatch while the guest is paused.
        await asyncio.sleep(0.02)

    async def gesture():
        try:
            await monitor_sequence(process, log, ["pause", "sysbus.gpio0.sw0 Press"])
            hold_step = None
            for step in range(300):
                await advance()
                if step == 149 and len(output) < 16 * 164:
                    raise AssertionError("voice did not deliver 16 blocks in 1.5 seconds of guest time")
                # Return a full controller credit window in one RX burst.
                # Forty milliseconds of guest time stays inside the live
                # audio deadline while exercising the reserved IOB capacity.
                if hold_step is None and len(output) >= 16 * 164:
                    controller.hold_acl_credits()
                    hold_step = step
                elif hold_step is not None and step == hold_step + 4:
                    returned = controller.release_acl_credits(individual=True)
                    assert returned == controller.total_num_le_acl_data_packets, returned
                    print(f"Voice: returned {returned} withheld ACL credits individually", flush=True)
                if release.is_set() and controller.withheld_completions is None:
                    break
            else:
                raise AssertionError("voice did not deliver 64 blocks in 3 seconds of guest time")
            await monitor_sequence(process, log, ["sysbus.gpio0.sw0 Release"])
            for _ in range(100):
                await advance()
                if finished.is_set():
                    break
            else:
                raise AssertionError("voice did not finish in one second of guest time")
        finally:
            if controller.withheld_completions is not None:
                controller.release_acl_credits(individual=True)
            await monitor_sequence(process, log, ["sysbus.gpio0.sw0 Release", "start"])

    try:
        # Guest-time deadlines are independent of the host watchdog.
        async with asyncio.timeout(120), asyncio.TaskGroup() as tasks:
            tasks.create_task(gesture())
            _, _, begin = await receive(stream, 1, timeout=None)
            version, kind, generation, capture, clip = struct.unpack("<BBIQQ", begin)
            assert (version, kind) == (1, 1) and generation and capture and clip
            first_stamp = previous_stamp = 0
            while True:
                kind, sequence, body = await receive(stream, timeout=None)
                if kind == 1:
                    ver, command, peer, session_id, clip_id, samples = struct.unpack("<BBIQQQ", body)
                    assert (ver, command, peer, session_id, clip_id) == (1, 2, generation, capture, clip)
                    assert samples == len(output) // 164 * 320
                    finished.set()
                    break
                assert kind == 4 and sequence == 0
                stream_id, first, stamp, count, gap, fmt, version = META.unpack(body[:36])
                assert (stream_id, first, count, gap, fmt, version) == (clip, len(output) // 164 * 320, 320, 0, 1, 1)
                assert stamp > previous_stamp
                pcm, step, reserved = struct.unpack("<hBB", body[36:40])
                assert step == reserved == 0 and body[40:] == bytes(160)
                if output:
                    assert pcm == struct.unpack("<h", output[-164:-162])[0] + 1
                else:
                    assert pcm == 103
                    first_stamp = stamp
                previous_stamp = stamp
                output.extend(body[36:])
                if len(output) >= 64 * 164:
                    release.set()
            assert samples >= 320 * 64, samples
        await send(stream, 1, 2, struct.pack("<BBIQQBQ", 1, 4, generation, capture, clip, 3, 77))
        rate = (samples / 320 - 1) * 1e6 / (previous_stamp - first_stamp)
        assert 49.5 <= rate <= 50.5, rate
        print(f"Voice: {samples} contiguous live PCM samples at {rate:.3f} blocks/s, finish; authenticated peer sent reply", flush=True)
        return bytes(output)
    except Exception:
        print(f"Live prefix before failure: {len(output) // 164} blocks", flush=True)
        raise


async def voice_test(process, console, writer, phone, controller, log, *, ack_interval, history_notifications):
    connection, stream = await authenticate(phone, "voice", ack_interval=ack_interval)
    assert await native_link_retained(console, writer)
    await denied(stream, 1, 1)
    await stream.idle(0.15)
    live = await record_voice(process, stream, controller, log)
    await stream.idle(0.3)
    await connection.disconnect()
    await asyncio.sleep(0.25)
    connection, stream = await authenticate(phone, "voice", notifications=history_notifications,
                                            ack_interval=ack_interval)
    await denied(stream, 1, 1)
    await grant_voice(process, log)
    meta, total, prefix = await history(stream, 3, 1, first_only=True)
    assert total % 164 == 0
    assert meta[:2] == (2, 0) and meta[3:] == (total // 164 * 320, 0, 1, 1)
    assert prefix == live[:len(prefix)]
    await connection.disconnect()
    await asyncio.sleep(0.25)
    connection, stream = await authenticate(phone, "voice", notifications=history_notifications,
                                            ack_interval=ack_interval)
    await denied(stream, 1, 1, len(prefix))
    await stream.idle(0.1)
    await grant_voice(process, log)
    resumed, size, suffix = await history(stream, 2, 1, len(prefix))
    assert (resumed, size) == (meta, total)
    assert prefix + suffix == live[:size]
    offset = size
    record = 2
    while offset < len(live):
        meta, count, data = await history(stream, record + 1, record)
        assert meta[:2] == (2, offset // 164 * 320)
        assert meta[3:] == (count // 164 * 320, 0, 1, 1)
        assert data == live[offset:offset + count]
        offset += count
        record += 1
    assert offset == len(live)
    meta, count, terminal = await history(stream, record + 1, record)
    assert meta[:2] == (3, 0) and meta[3:] == (1, 0, 2, 1) and count == 17
    assert struct.unpack("<QQB", terminal) == (len(live) // 164 * 320, 2**64 - 1, 1)
    await stream.idle(0.1)
    await connection.disconnect()
    print(f"Voice: reconnected, fresh grant required, all {offset} committed audio bytes and terminal verified", flush=True)
    return len(live) // 164 * 320


async def touch(console, writer, name):
    for phase in ("down", "up"):
        await shell(console, writer, f"dd if=/watch-input/{name}{phase} of=/dev/utouch bs=512 count=1")
        await asyncio.sleep(0.06)


async def watch_test(process, console, writer, phone):
    connection, stream = await authenticate(phone, "watch")
    assert await native_link_retained(console, writer)
    await denied(stream, 1, 1)
    await send(stream, 1, 2, struct.pack("<BBHI", 1, 1, 2, 7) + b"CALL HOME")
    assert (await receive(stream, 1))[2] == struct.pack("<BBIB", 1, 0x80, 2, 0)
    await stream.idle(0.10)
    await touch(console, writer, "alerts-")
    await stream.idle(0.10)
    await touch(console, writer, "dismiss-")
    assert (await receive(stream, 1))[2] == struct.pack("<BBI", 1, 0x81, 7)
    # Wait for the ordinary one-minute storage owner to commit a real summary.
    await stream.idle(65)
    await touch(console, writer, "")
    await stream.idle(0.10)
    await touch(console, writer, "sync-")
    _, _, window = await receive(stream, 1)
    assert window == struct.pack("<BBQQQB", 1, 0x82, 99, 1, 2, 0)
    meta, total, first = await history(stream, 3, 1, first_only=True)
    assert total == 17 and meta[0] == 1 and meta[1] == 0 and meta[3:] == (1, 0, 3, 1)
    flags, utc, steps, pulse, temp = struct.unpack("<BQIHh", first)
    assert flags in (8, 9) and bool(utc) == bool(flags & 1) and (steps, pulse, temp) == (0, 0, 3625)
    await connection.disconnect()
    await asyncio.sleep(0.25)
    connection, stream = await authenticate(phone, "watch")
    await denied(stream, 1, 1, 5)
    await stream.idle(0.10)
    await touch(console, writer, "sync-")
    assert (await receive(stream, 1))[2] == window
    resumed, size, suffix = await history(stream, 2, 1, 5)
    assert (resumed, size, suffix) == (meta, 17, first[5:])
    await stream.idle(0.1)
    await connection.disconnect()
    print("Smartwatch: 36.25°C summary, notification/dismissal and resumed history", flush=True)
    return first


async def qualify(args):
    sources = {"rtc": args.rtc_source, "twim": HERE.parent / "models/NRF52840_TWIM.cs"}
    if args.app == "voice":
        sources["pdm"] = args.pdm_source
        devices = "voice-devices.repl"
        size = 0x14000
    else:
        sources["max30208"] = args.temperature_source
        devices = "watch-devices.repl"
        size = 0x6000
    platform, models = prepare(sources, args.platforms, args.out / "model")
    storage = args.out / "erased.bin"
    storage.write_bytes(bytes([255]) * size)
    entropy = args.out / "entropy.bin"
    entropy.write_bytes(os.urandom(65536))
    commands = [
        f"machine LoadPlatformDescription {monitor_path(HERE.parent / devices)}",
        f"machine LoadPlatformDescription {monitor_path(HERE / 'devices.repl')}",
        f"sysbus LoadBinary {monitor_path(storage)} 0x60000000",
        f"sysbus LoadBinary {monitor_path(entropy)} 0x60040000",
    ]
    if args.app == "voice":
        sys.path.insert(0, str(HERE.parent.parent / "voice"))
        from recording_checks import sample_pcm

        pcm = args.out / "input.pcm"
        pcm.write_bytes(sample_pcm())
        commands.extend([f"sysbus.pdm SetInputFile {monitor_path(pcm)}",
                         *["sysbus.twi0.pmic EnqueueResponseByte 1"] * 100])
        # Preserve guest interrupt and worker timing when a connected capture
        # fails. On Cortex-M, r1 is the native stop function's fault argument.
        for symbol in ("pdm_interrupt", "pdm_worker"):
            commands.append(f'sysbus.cpu AddSymbolHook "{symbol}" '
                            f'"print(\'{symbol} %s ms\' % machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds)"')
        commands.append('sysbus.cpu AddSymbolHook "pdm_request_stop" '
                        '"print(\'pdm_request_stop %s ms fault=%s\' % '
                        '(machine.ElapsedVirtualTime.TimeElapsed.TotalMilliseconds, cpu.GetRegister(1).RawValue))"')
    else:
        commands.append("sysbus.twi0.skin Temperature 36.25")

    async with session(args, platform, models, commands, args.out / "run") as (process, console, writer, phone, _, controller):
        entropy.unlink()
        await monitor(process, "start")
        print((await asyncio.wait_for(console.readuntil(b"nsh> "), 30)).decode(errors="replace"), flush=True)
        reserved = tx_workers(await shell(console, writer, "ps"))
        assert reserved, "no reserved native TX worker"
        assert not await native_link_retained(console, writer)
        await authenticate(phone, args.app, wrong=True,
                           ack_interval=args.voice_ack_ms / 1000 if args.app == "voice" else 0.015)
        await asyncio.sleep(0.25)
        if args.app == "voice":
            try:
                expected = await voice_test(process, console, writer, phone, controller, args.out / "run/renode.log",
                                            ack_interval=args.voice_ack_ms / 1000,
                                            history_notifications=args.voice_history_notifications)
            except Exception:
                try:
                    await shell(console, writer, "ps")
                    await shell(console, writer, "free")
                    records = args.out / "failed-records.bin"
                    await monitor_sequence(process, args.out / "run/renode.log",
                                           ["pause", f'dump_file 0x60004000 65536 "{records.resolve()}"'])
                except Exception as error:
                    print(f"Could not collect capture failure diagnostics: {error!r}", flush=True)
                raise
        else:
            expected = await watch_test(process, console, writer, phone)
        # The slot must release its peer, but its reserved worker must remain
        # alive, with the same TID, blocked between connections.
        async with asyncio.timeout(5):
            while True:
                tasks = await shell(console, writer, "ps")
                owners = ("voice_wearable", "button") if args.app == "voice" else ("smartwatch", "touch", "watch-history")
                for owner in owners:
                    assert re.search(rf"\b{owner}(?:\s|$)", tasks), f"{owner} exited"
                workers = tx_workers(tasks)
                assert workers.keys() == reserved.keys(), f"native TX workers changed: {reserved} -> {workers}"
                if (not await native_link_retained(console, writer)
                        and all(workers.values())
                        and "microphone" not in tasks):
                    break
                await asyncio.sleep(0.1)
        await shell(console, writer, "free")
        records = args.out / "records.bin"
        count = 65536 if args.app == "voice" else 8192
        await monitor_sequence(process, args.out / "run/renode.log",
                               ["pause", f'dump_file 0x60004000 {count} "{records.resolve()}"'])
        sys.path.insert(0, str(HERE.parent.parent / ("voice" if args.app == "voice" else "smartwatch")))
        if args.app == "voice":
            from recording_checks import verify_records
            assert verify_records(records, clip_count=1, warmup_blocks=3) == [(2, expected)]
        else:
            from history_checks import verify_history
            verify_history(records, 1, temperature_only=True)
            assert records.read_bytes()[68:85] == expected
        print(f"PASS {args.app} native authenticated wearable BLE reconnect", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--app", required=True, choices=("voice", "watch"))
    parser.add_argument("--renode", default="renode")
    image = parser.add_mutually_exclusive_group(required=True)
    image.add_argument("--image", type=Path)
    image.add_argument("--build-dir", type=Path, help="Build the authenticated wearable fixture")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--platforms", required=True, type=Path)
    parser.add_argument("--rtc-source", required=True, type=Path)
    parser.add_argument("--pdm-source", type=Path)
    parser.add_argument("--temperature-source", type=Path)
    parser.add_argument("--voice-ack-ms", type=int, choices=(0, 15), default=0)
    parser.add_argument("--voice-history-notifications", action="store_true")
    args = parser.parse_args()
    if args.build_dir is not None:
        fixture = HERE.parent.parent
        if args.app == "voice":
            binary, stack = "voice_wearable", "24576"
            helpers = (fixture / "voice/renode_init.c",)
        else:
            binary, stack = "smartwatch", "12288"
            helpers = (fixture / "display/lcddev_lab.c", fixture / "smartwatch/touch_input.c",
                       fixture / "smartwatch/renode_init.c")
        build_firmware(args.build_dir, "--manifest-path", str(HERE / "Cargo.toml"),
                       "--bin", binary, "--features", f"{args.app},probe", "--stack-size", stack,
                       "--profile", f"nrf52840-dk-{args.app}-renode",
                       overlays=(fixture.parent / "profiles/nrf52840-dk-h4.overlay.toml",
                                 HERE / "peer.overlay.toml"),
                       helpers=(*helpers, fixture / "recording/recording_fixture.c",
                                fixture / "tracker-sim/h4_init.c", HERE / "init.c"))
        args.image = args.build_dir / "nuttx/nuttx"
    asyncio.run(qualify(args))
