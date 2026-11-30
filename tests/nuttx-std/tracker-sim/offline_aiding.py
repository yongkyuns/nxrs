#!/usr/bin/env python3
"""Exercise cached prediction through the real tracker clock, GPIO and GNSS path.

The provider and receiver are synthetic. This qualifies transport, clock-source
admission and tracker lifetime; it makes no orbital quality or physical TTFF claim.
"""
import argparse
import asyncio
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import struct
import tempfile

from sensors import NeoM9n, check_imus, ubx
from time_aiding import (ArtifactSource, CACHE_PATH, SOURCE_UTC_MS, TimeReceive,
                        check_seed)
from upload import COLLECTOR, collector, network

GPS_EPOCH_S = 315_964_800
WEEK_S = 604_800
PULSE_UTC_S = SOURCE_UTC_MS // 1000
SOURCE_ACCURACY_NS = 250_000
HOLDOVER_US = 5_000_000  # The unchanged Motion Tracker controller policy.


class PulseNeoM9n(NeoM9n):
    """Add the receiver's existing TIM-TP configuration to the shared UART model."""
    PULSE_KEY = struct.pack('<I', 0x2091017E)

    def __init__(self, wire):
        super().__init__(wire)
        self.input = bytearray()
        self.pulse_rate = 0
        self.pulse_writes = []

    def receive(self, chunk):
        self.input.extend(chunk)
        while len(self.input) >= 6:
            assert self.input[:2] == b'\xb5\x62', self.input.hex()
            size = int.from_bytes(self.input[4:6], 'little')
            assert size <= 92, 'unexpected outbound receiver frame'
            if len(self.input) < size + 8:
                return
            packet = bytes(self.input[:size + 8])
            del self.input[:size + 8]
            kind, identifier, payload = packet[2], packet[3], packet[6:-2]
            assert packet == ubx(kind, identifier, payload), 'UBX checksum'
            if kind != 6 or payload[4:8] != self.PULSE_KEY:
                super().receive(packet)
                continue
            if identifier == 0x8A:
                assert len(payload) == 9 and payload[:4] == b'\0\1\0\0'
                self.pulse_rate = payload[8]
                self.pulse_writes.append(self.pulse_rate)
                self.wire.sendall(ubx(5, 1, b'\x06\x8a'))
            else:
                assert identifier == 0x8B and payload == bytes(4) + self.PULSE_KEY
                self.wire.sendall(ubx(6, 0x8B, b'\1\0\0\0' + self.PULSE_KEY +
                                     bytes((self.pulse_rate,))))

    @staticmethod
    def pulse_packet(utc_seconds):
        # TIM-TP's UTC timebase labels the next edge. qErr is zero, the pulse
        # is locked, and UTC is available. NAV iTOW remains a separate field.
        since_gps = utc_seconds - GPS_EPOCH_S
        return ubx(0x0D, 1, struct.pack('<IIiHBB',
                   (since_gps % WEEK_S) * 1000, 0, 0, since_gps // WEEK_S, 3, 0))

    @staticmethod
    def pulse_fix(utc_seconds):
        utc = datetime.fromtimestamp(utc_seconds, timezone.utc)
        # This synthetic receiver uses an explicit 18-second GPS/UTC offset.
        # The product matches UTC TIM-TP to the calendar fields, not this constant.
        tow = ((utc_seconds - GPS_EPOCH_S + 18) % WEEK_S) * 1000
        payload = bytearray(NeoM9n.fix_packet(tow, utc=utc, replay=True)[6:-2])
        struct.pack_into('<I', payload, 12, SOURCE_ACCURACY_NS)
        return ubx(1, 7, payload)


def offline_command(frames, interval_ms=500):
    # No BLE, modem, collector, relay, or time-source endpoint is requested.
    return (f'motion_tracker --frames {frames} --interval-ms {interval_ms} --stream-usb '
            f'--aiding predicted --aiding-cache {CACHE_PATH}')


def check_cached_frames(receiver, start, expected, pulse_first, pulse_last, captured_time):
    """Compare exact opaque bytes and a fresh UTC envelope independently."""
    frames = receiver.aiding_frames[start:]
    assert len(frames) == len(expected) + 1, 'missing or repeated cached frames'
    seed = receiver.time_aids[-1]
    assert frames == [seed['frame'], *expected], 'cached selection/order changed'
    assert seed['frame'] != captured_time, 'captured INI-TIME_UTC was replayed'
    assert pulse_first * 1_000_000_000 <= seed['unix_ns'] <= (pulse_last + 5) * 1_000_000_000
    # The real driver includes its one-second frame-write/serialization bound.
    assert SOURCE_ACCURACY_NS < seed['accuracy_ns'] < 2_000_000_000, seed


def check_restart_lifetime(last_edge, opened, observed, realtime, last_pulse):
    assert last_edge <= opened <= observed < last_edge + HOLDOVER_US, (
        'restart did not exercise the previous reference lifetime', last_edge, opened, observed)
    assert realtime >= last_pulse, 'native realtime did not survive tracker restart'


async def native_monotonic(panel, timeout=2):
    """Request one native read after the caller's observation, then await its ack."""
    await panel.query(f'writel {panel.addresses["tracker_pps_clock_state"]:#x} 1')

    async def acknowledged():
        while True:
            state = await panel.word('tracker_pps_clock_state')
            if state == 2:
                # Native keeps both words immutable until another request.
                return struct.unpack('<Q', await panel.read('tracker_pps_clock_us', 8))[0]
            assert state == 1, f'native monotonic observation failed: state={state}'
            await asyncio.sleep(0.005)

    return await asyncio.wait_for(acknowledged(), timeout)


class Scenario:
    def __init__(self, links, source, pin):
        self.links, self.source, self.pin = links, source, pin
        self.pulse_task = None
        self.last_pulse = None
        self.first_pulse = None
        self.first_edge_us = None

    def poll(self):
        if self.pulse_task is not None and self.pulse_task.done():
            self.pulse_task.result()
        while not self.links.server.events.empty():
            _, event, value = self.links.server.events.get_nowait()
            assert event != 'invalid', f'provider fixture failed: {value}'
        return True

    async def until(self, predicate, label, timeout=12):
        from dashboard import wait_until
        await wait_until(lambda: self.poll() and predicate(), label, timeout)

    @staticmethod
    async def value64(panel, symbol):
        return struct.unpack('<Q', await panel.read(symbol, 8))[0]

    async def pulse_feed(self, receiver, panel):
        tick = await panel.word('tracker_pps_tick')
        # Start just after an unasserted timer boundary. TIM-TP then has almost
        # a full second to reach the real decoder before the first GPIO edge.
        while await panel.word('tracker_pps_tick') == tick:
            await asyncio.sleep(0.005)
        tick = await panel.word('tracker_pps_tick')
        receiver.wire.sendall(receiver.pulse_packet(PULSE_UTC_S + tick + 1))
        await panel.query(f'writel {panel.addresses["tracker_pps_enabled"]:#x} 1')
        while True:
            next_tick = await panel.word('tracker_pps_tick')
            if next_tick != tick:
                # The real IRQ timestamp is retained until the UART owner
                # consumes it. NAV wakes that owner after the pulse, then the
                # following TIM-TP labels the next pulse. A missed host cycle
                # makes the real PPS matcher lose lock; it cannot invent one.
                tick = next_tick
                if receiver.pulse_rate == 1:
                    utc = PULSE_UTC_S + tick
                    self.first_pulse = self.first_pulse or utc
                    if self.first_edge_us is None:
                        self.first_edge_us = await self.value64(panel, 'tracker_pps_edge_us')
                    self.last_pulse = utc
                    receiver.wire.sendall(receiver.pulse_fix(utc) +
                                          receiver.pulse_packet(utc + 1))
            await asyncio.sleep(0.005)

    async def exercise(self, guest, panel, phone, args):
        del phone
        source, modem = self.source, self.links.stamp
        receiver = guest.gnss
        assert isinstance(receiver, PulseNeoM9n)
        await guest.wait_text(b'nsh>')

        async def shell(command):
            offset = len(guest.buffer)
            guest.command(command)
            await guest.wait_text(b'\nnsh>', offset)
            offset = len(guest.buffer)
            guest.command('echo offline-setup:$?')
            await guest.wait_text(b'\noffline-setup:0\n', offset)

        async def finish(offset, frames, interval_ms=500):
            await guest.wait_text(f'{frames} frames, interval={interval_ms} ms'.encode(), offset, 40)
            await guest.wait_text(b'\nnsh>', offset)
            offset = len(guest.buffer)
            guest.command('echo offline-exit:$?')
            await guest.wait_text(b'\noffline-exit:0\n', offset)
            self.poll()
            assert receiver.rate == 7 and receiver.pulse_rate == 0, 'GNSS configuration not restored'

        def no_network(queries, commands):
            self.poll()
            assert len(source.queries) == queries, 'offline run requested network time/data'
            assert len(modem.commands) == commands, 'offline run acquired the cellular modem'

        await shell('mkdir /aiding')
        await shell('mount -t tmpfs /aiding')
        # Populate through the real authenticated provider and ArtifactCache
        # writer. Temporary storage survives tracker restarts, not reboots.
        guest.moving_fix = {'replay': True, 'utc': None, 'valid_fix': False}
        offset = len(guest.buffer)
        guest.command(
            f'motion_tracker --frames 60 --interval-ms 500 --stream-usb '
            f'--cellular-apn nxrs.test --time-relay {COLLECTOR}:{modem.port} '
            f'--time-pin {self.pin} --aiding predicted --aiding-cache {CACHE_PATH}')
        source.release.set()
        await self.until(lambda: len(receiver.orbit_aids) == len(source.records[0]),
                         'initial cached prediction from the pinned provider', 25)
        assert len(source.queries) == 1 and source.queries[0]['protocol'] == 'NXA1'
        assert len(receiver.time_aids) == 1
        check_seed(receiver.time_aids[0], source.queries[0])
        await finish(offset, 60)
        assert await panel.word('tracker_pps_sequence') == 0, 'preload unexpectedly emitted PPS'
        queries, commands = len(source.queries), len(modem.commands)

        # A valid ordinary NAV-PVT date alone must not release the cached data.
        start = len(receiver.aiding_frames)
        samples = len(guest.samples)
        guest.moving_fix = {}
        offset = len(guest.buffer)
        guest.command(offline_command(26))
        await self.until(lambda: len(guest.samples) >= samples + 18 and
                         guest.samples[-1]['gnss'].get('utc_ms') is not None,
                         'ordinary receiver UTC without a qualified PPS clock')
        assert len(receiver.aiding_frames) == start, 'ordinary NAV UTC admitted cached aiding'
        no_network(queries, commands)
        print('PASS: cache-only tracker stays autonomous before PPS qualification', flush=True)

        guest.publish_fix = False
        self.pulse_task = asyncio.create_task(self.pulse_feed(receiver, panel))
        try:
            await self.until(lambda: len(receiver.aiding_frames) == start + 1 + len(source.records[0]),
                             'PPS-qualified offline cache delivery')
            assert await panel.word('tracker_pps_sequence') >= 2
            check_cached_frames(receiver, start, source.records[0], self.first_pulse,
                                self.last_pulse, source.body[:32])
            no_network(queries, commands)
            # This short final phase keeps even its first GPIO edge within the
            # 5 s window at the next launch. Thus the restart check cannot
            # silently rely on a later sample having passed clock admission.
            await finish(offset, 26)
        finally:
            await panel.query(f'writel {panel.addresses["tracker_pps_enabled"]:#x} 0')
            self.pulse_task.cancel()
            await asyncio.gather(self.pulse_task, return_exceptions=True)
            self.pulse_task = None
        first_edge = self.first_edge_us
        assert first_edge is not None and first_edge > 0
        print('PASS: qualified GPIO/TIM-TP/NAV-PVT clock released exact cached ANO bytes with no network',
              flush=True)

        start = len(receiver.aiding_frames)
        samples = len(guest.samples)
        guest.publish_fix = True
        guest.moving_fix = {}
        offset = len(guest.buffer)
        # Observe three early reports sooner without shortening this run's
        # total observation duration or the unchanged native expiry gate.
        guest.command(offline_command(50, interval_ms=200))
        await self.until(lambda: len(guest.samples) >= samples + 3 and
                         guest.samples[-1]['gnss'].get('utc_ms') is not None,
                         'restarted tracker with ordinary receiver UTC')
        assert len(receiver.aiding_frames) == start, 'restarted controller reused previous qualification'
        opened = await self.value64(panel, 'tracker_pps_open_us')
        realtime = await self.value64(panel, 'tracker_pps_open_realtime')
        # Legacy received_ms may be a FIFO capture timestamp. An acknowledged
        # native read proves this no-aid observation itself precedes expiry.
        observed = await native_monotonic(panel)
        check_restart_lifetime(first_edge, opened, observed, realtime, self.last_pulse)
        print('offline clock evidence: ' + json.dumps({
            'first_edge_us': first_edge, 'restart_open_us': opened,
            'restart_observed_us': observed, 'restart_realtime_s': realtime,
            'last_pulse_utc_s': self.last_pulse,
            'seed_unix_ns': receiver.time_aids[-1]['unix_ns'],
            'seed_accuracy_ns': receiver.time_aids[-1]['accuracy_ns'],
            'provider_queries': len(source.queries), 'modem_commands': len(modem.commands),
        }, sort_keys=True), flush=True)
        assert len(receiver.aiding_frames) == start, 'restarted controller reused previous qualification'
        await finish(offset, 50, interval_ms=200)
        assert len(receiver.aiding_frames) == start, 'unqualified restart injected cached aiding'
        no_network(queries, commands)
        check_imus(guest.samples[-1])
        assert guest.samples[-1]['imu'][0]['seq'] > guest.samples[samples]['imu'][0]['seq']
        assert receiver.pulse_writes == [1, 0] * 3
        assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
        print('PASS: same-boot restart rejected prior qualification while native realtime and valid NAV UTC remained',
              flush=True)


def main():
    import dashboard
    from coexist import Scenario as Links

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--timeout', type=float, default=150)
    parser.add_argument('--log', type=Path, default=Path('target/tracker-aiding-offline/offline.log'))
    args = parser.parse_args()
    args.wall_clock = True
    args.log.parent.mkdir(parents=True, exist_ok=True)
    # Test-only UART model injection before run() constructs and binds its pump.
    dashboard.NeoM9n = PulseNeoM9n
    source = ArtifactSource('predicted')
    with tempfile.TemporaryDirectory(prefix='nxrs-offline-aiding-', dir='/tmp') as folder:
        directory = Path(folder)
        with collector(directory, close_first=False, idle_timeout=30, handler=TimeReceive) as (server, pin):
            server.time_source = source
            with network(directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
                links = Links(server, pin, ethernet)
                scenario = Scenario(links, source, pin)
                try:
                    asyncio.run(dashboard.run(args, log, scenario.exercise, links.attach))
                finally:
                    source.release.set()
                    source.finish.set()


if __name__ == '__main__':
    main()
