import asyncio
from collections import deque
from datetime import datetime, timezone
import shlex
import struct
from types import SimpleNamespace
import unittest

from offline_aiding import (GPS_EPOCH_S, PULSE_UTC_S, SOURCE_ACCURACY_NS, WEEK_S,
                            PulseNeoM9n, check_cached_frames, check_restart_lifetime,
                            native_monotonic, offline_command)
from sensors import ubx
from time_aiding import CACHE_PATH, orbital_fixture


class Wire:
    def __init__(self):
        self.sent = []

    def sendall(self, data):
        self.sent.append(data)


class PulseReceiverTests(unittest.TestCase):
    def test_fragmented_config_get_set_restore_preserves_shared_aiding_parser(self):
        wire = Wire()
        receiver = PulseNeoM9n(wire)
        query = ubx(6, 0x8B, bytes(4) + receiver.PULSE_KEY)
        enable = ubx(6, 0x8A, b'\0\1\0\0' + receiver.PULSE_KEY + b'\1')
        disable = ubx(6, 0x8A, b'\0\1\0\0' + receiver.PULSE_KEY + b'\0')
        artifact, _ = orbital_fixture(True)
        packets = query + enable + query + artifact + disable + query
        for byte in packets:
            receiver.receive(bytes((byte,)))
        self.assertEqual(receiver.pulse_rate, 0)
        self.assertEqual(receiver.pulse_writes, [1, 0])
        self.assertEqual(wire.sent, [
            ubx(6, 0x8B, b'\1\0\0\0' + receiver.PULSE_KEY + b'\0'),
            ubx(5, 1, b'\x06\x8a'),
            ubx(6, 0x8B, b'\1\0\0\0' + receiver.PULSE_KEY + b'\1'),
            ubx(5, 1, b'\x06\x8a'),
            ubx(6, 0x8B, b'\1\0\0\0' + receiver.PULSE_KEY + b'\0'),
        ])
        self.assertEqual(len(receiver.time_aids), 1)
        self.assertEqual(len(receiver.orbit_aids), 14)
        self.assertEqual(receiver.input, bytearray())

    def test_bad_checksum_and_invalid_config_never_change_pulse_rate(self):
        for packet in (
            ubx(6, 0x8A, b'\0\1\0\0' + PulseNeoM9n.PULSE_KEY),
            ubx(6, 0x8A, b'\0\2\0\0' + PulseNeoM9n.PULSE_KEY + b'\1'),
            ubx(6, 0x8B, b'\1\0\0\0' + PulseNeoM9n.PULSE_KEY),
            ubx(6, 0x8A, b'\0\1\0\0' + PulseNeoM9n.PULSE_KEY + b'\1')[:-1] + b'\xff',
        ):
            with self.subTest(packet=packet.hex()):
                receiver = PulseNeoM9n(Wire())
                with self.assertRaises(AssertionError):
                    receiver.receive(packet)
                self.assertEqual(receiver.pulse_rate, 0)
                self.assertEqual(receiver.pulse_writes, [])

    def test_pulse_and_nav_calendar_agree_across_utc_week_rollover(self):
        end = GPS_EPOCH_S + 2400 * WEEK_S - 1
        for seconds in (PULSE_UTC_S, end, end + 1):
            with self.subTest(seconds=seconds):
                pulse = PulseNeoM9n.pulse_packet(seconds)
                nav = PulseNeoM9n.pulse_fix(seconds)
                self.assertEqual(pulse[:6], b'\xb5\x62\x0d\x01\x10\0')
                self.assertEqual(pulse, ubx(0x0D, 1, pulse[6:-2]))
                self.assertEqual(nav, ubx(1, 7, nav[6:-2]))
                tow, sub_ms, qerr, week, flags, reference = struct.unpack('<IIiHBB', pulse[6:-2])
                self.assertEqual((sub_ms, qerr, flags, reference), (0, 0, 3, 0))
                self.assertEqual(GPS_EPOCH_S + week * WEEK_S + tow // 1000, seconds)
                self.assertEqual(tow % 1000, 0)
                payload = nav[6:-2]
                fields = struct.unpack_from('<H6B', payload, 4)
                stamp = datetime(*fields[:6], tzinfo=timezone.utc)
                self.assertEqual(int(stamp.timestamp()), seconds)
                self.assertEqual(fields[6], 7)  # Date, time and fully-resolved UTC.
                self.assertEqual(payload[20:22], b'\3\1')  # Valid 3D fix.
                self.assertEqual(struct.unpack_from('<I', payload, 12)[0], SOURCE_ACCURACY_NS)
                self.assertEqual((struct.unpack_from('<I', payload)[0] - tow) % (WEEK_S * 1000), 18_000)


class OfflineOracleTests(unittest.TestCase):
    def test_cached_delivery_oracle_rejects_wrong_bytes_stale_seed_and_false_accuracy(self):
        captured, records = orbital_fixture(True)
        seed = {'frame': b'fresh initial time', 'unix_ns': PULSE_UTC_S * 1_000_000_000,
                'accuracy_ns': 1_020_000_000}
        receiver = SimpleNamespace(aiding_frames=[seed['frame'], *records[0]], time_aids=[seed])
        check_cached_frames(receiver, 0, records[0], PULSE_UTC_S, PULSE_UTC_S, captured[:32])
        for frames, change in (
            ([seed['frame'], *records[1]], {}),
            ([seed['frame'], *reversed(records[0])], {}),
            ([seed['frame'], *records[0], records[0][0]], {}),
            ([seed['frame'], *records[0]], {'unix_ns': (PULSE_UTC_S - 1) * 1_000_000_000}),
            ([seed['frame'], *records[0]], {'unix_ns': (PULSE_UTC_S + 6) * 1_000_000_000}),
            ([seed['frame'], *records[0]], {'accuracy_ns': 0}),
            ([seed['frame'], *records[0]], {'accuracy_ns': 10_000_000_000}),
            ([captured[:32], *records[0]], {'frame': captured[:32]}),
        ):
            with self.subTest(change=change, frames=frames):
                changed = SimpleNamespace(aiding_frames=frames, time_aids=[{**seed, **change}])
                with self.assertRaises(AssertionError):
                    check_cached_frames(changed, 0, records[0], PULSE_UTC_S, PULSE_UTC_S, captured[:32])

    def test_restart_oracle_requires_young_reference_and_retained_realtime(self):
        check_restart_lifetime(10_000_000, 10_500_000, 12_000_000, PULSE_UTC_S + 1, PULSE_UTC_S)
        check_restart_lifetime(10_000_000, 10_500_000, 14_999_999, PULSE_UTC_S + 1, PULSE_UTC_S)
        for values in (
            (10_000_000, 9_500_000, 12_000_000, PULSE_UTC_S + 1, PULSE_UTC_S),
            (10_000_000, 12_500_000, 12_000_000, PULSE_UTC_S + 1, PULSE_UTC_S),
            (10_000_000, 10_500_000, 15_000_000, PULSE_UTC_S + 1, PULSE_UTC_S),
            (10_000_000, 10_500_000, 15_100_000, PULSE_UTC_S + 1, PULSE_UTC_S),
            (10_000_000, 10_500_000, 12_000_000, 0, PULSE_UTC_S),
        ):
            with self.subTest(values=values), self.assertRaises(AssertionError):
                check_restart_lifetime(*values)

    def test_offline_launch_has_no_network_or_bluetooth_options(self):
        for frames, interval in ((26, 500), (50, 200)):
            with self.subTest(frames=frames, interval=interval):
                args = shlex.split(offline_command(frames, interval))
                self.assertEqual(args[args.index('--frames') + 1], str(frames))
                self.assertEqual(args[args.index('--interval-ms') + 1], str(interval))
                self.assertEqual(args[args.index('--aiding') + 1], 'predicted')
                self.assertEqual(args[args.index('--aiding-cache') + 1], CACHE_PATH)
                self.assertTrue({'--ble', '--cellular-apn', '--collector', '--time-relay', '--time-pin',
                                 '--aiding-relay', '--map-relay'}.isdisjoint(args))


class NativeSnapshotTests(unittest.IsolatedAsyncioTestCase):
    class Panel:
        addresses = {'tracker_pps_clock_state': 0x1000}

        def __init__(self, states):
            self.states = deque(states)
            self.commands = []
            self.reads = 0
            self.state = None

        async def query(self, command):
            self.commands.append(command)

        async def word(self, symbol):
            assert symbol == 'tracker_pps_clock_state'
            assert self.commands == ['writel 0x1000 1']
            self.state = self.states[0]
            if len(self.states) > 1:
                self.states.popleft()
            return self.state

        async def read(self, symbol, length):
            assert (symbol, length, self.state) == ('tracker_pps_clock_us', 8, 2)
            self.reads += 1
            return struct.pack('<Q', 0x100000002)

    async def test_waits_for_acknowledgment_before_reading_both_timestamp_words(self):
        panel = self.Panel([1, 1, 2])
        self.assertEqual(await native_monotonic(panel), 0x100000002)
        self.assertEqual(panel.reads, 1)

    async def test_native_read_failure_never_uses_stale_snapshot(self):
        for state in (0, 3):
            panel = self.Panel([1, state])
            with self.subTest(state=state), self.assertRaises(AssertionError):
                await native_monotonic(panel)
            self.assertEqual(panel.reads, 0)

    async def test_missing_acknowledgment_times_out_without_reading(self):
        panel = self.Panel([1])
        with self.assertRaises(asyncio.TimeoutError):
            await native_monotonic(panel, timeout=0.02)
        self.assertEqual(panel.reads, 0)


if __name__ == '__main__':
    unittest.main()
