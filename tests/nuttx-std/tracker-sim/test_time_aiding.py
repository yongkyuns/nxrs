import hashlib
import io
import json
from pathlib import Path
import shutil
import socket
import ssl
import struct
import subprocess
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from sensors import NeoM9n, orbital_record, time_initialization, ubx
from time_aiding import (ARTIFACT_FORMAT, ARTIFACT_LIMIT, CACHE_PATH, REQUEST, SOURCE_ERROR_MS,
                        SOURCE_UTC_MS, ArtifactSource, Scenario, TimeReceive, TimeSource,
                        check_seed, check_unseeded, orbital_fixture, tracker_command, write_tcp_trace)
from upload import MAC, ROUTER_MAC, TcpStamp, collector, forward_command
from run import frame


class Wire:
    def __init__(self):
        self.sent = []

    def sendall(self, packet):
        self.sent.append(packet)


def initialization():
    # Independent calendar/fraction fixture: 2024-02-29 23:59:58.123 UTC,
    # 2.345 seconds of accuracy. The wire fields follow UBX-21022436 R02.
    return bytes.fromhex('10000080e807021d173b3a00c0d454070200000040489014')


class ReceiverAidingTests(unittest.TestCase):
    def test_fragmented_time_record_and_configuration_share_one_parser(self):
        wire = Wire()
        receiver = NeoM9n(wire)
        packet = ubx(0x13, 0x40, initialization())
        for byte in packet[:-1]:
            receiver.receive(bytes([byte]))
            self.assertEqual(receiver.time_aids, [])
        receiver.receive(packet[-1:] + ubx(6, 0x8b, bytes(4) + receiver.KEY))
        self.assertEqual(len(receiver.time_aids), 1)
        self.assertEqual(receiver.time_aids[0]['unix_ns'], 1_709_251_198_123_000_000)
        self.assertEqual(receiver.time_aids[0]['accuracy_ns'], 2_345_000_000)
        self.assertGreater(receiver.time_aids[0]['received_ns'], 0)
        # Only the existing configuration query receives a response; no MGA ACK.
        self.assertEqual(wire.sent, [ubx(6, 0x8b, b'\1\0\0\0' + receiver.KEY + b'\7')])

    def test_corrupt_or_wrong_type_frames_cannot_be_recorded(self):
        for packet in (
            ubx(0x13, 0x40, initialization())[:-1] + b'\0',
            ubx(0x13, 0x41, initialization()),
            ubx(0x13, 0x40, initialization()[:-1]),
            ubx(1, 7, bytes(92)),
        ):
            receiver = NeoM9n(Wire())
            with self.assertRaises(AssertionError):
                receiver.receive(packet)
            self.assertEqual(receiver.time_aids, [])

    def test_calendar_reference_reserved_and_fraction_fields_are_validated(self):
        for offset, value in ((0, 0x11), (1, 1), (2, 1), (3, 0), (6, 13),
                              (7, 30), (8, 24), (9, 60), (10, 60), (11, 1), (18, 1)):
            with self.subTest(offset=offset):
                payload = bytearray(initialization())
                payload[offset] = value
                with self.assertRaises((AssertionError, ValueError)):
                    time_initialization(payload)
        for offset in (12, 20):
            payload = bytearray(initialization())
            struct.pack_into('<I', payload, offset, 1_000_000_000)
            with self.assertRaisesRegex(AssertionError, 'fraction'):
                time_initialization(payload)

    def test_no_fix_and_missing_utc_are_independent_of_report_delivery(self):
        packet = NeoM9n.fix_packet(123_000, replay=True, utc=None, valid_fix=False)
        payload = packet[6:-2]
        self.assertEqual(packet[:4], b'\xb5\x62\1\7')
        self.assertEqual(struct.unpack_from('<I', payload)[0], 123_000)
        self.assertEqual(payload[4:12], bytes(8))
        self.assertEqual(payload[20:22], bytes(2))
        normal = NeoM9n.fix_packet(123_500)[6:-2]
        self.assertEqual(normal[20:22], b'\3\1')
        self.assertEqual(normal[11], 7)

    def test_expected_source_interval_detects_wrong_epoch_or_understated_error(self):
        query = {'unix_ms': SOURCE_UTC_MS, 'sampled_ns': 100_000_000}
        aid = {'unix_ns': SOURCE_UTC_MS * 1_000_000, 'received_ns': 1_100_000_000,
               'accuracy_ns': 1_500_000_000}
        check_seed(aid, query)
        for changed in ({'unix_ns': 0}, {'accuracy_ns': 1_000_000},
                        {'unix_ns': (SOURCE_UTC_MS + 10_000) * 1_000_000}):
            with self.assertRaises(AssertionError):
                check_seed({**aid, **changed}, query)


class TimeFixtureTests(unittest.TestCase):
    def test_guest_forwarder_selects_the_supported_host_eof_behavior(self):
        with patch('upload.sys.platform', 'darwin'):
            self.assertEqual(forward_command(1234), ['/usr/bin/nc', '127.0.0.1', '1234'])
        with patch('upload.sys.platform', 'linux'), patch('upload.shutil.which', return_value='/usr/bin/nc'):
            self.assertEqual(forward_command(1234), ['/usr/bin/nc', '-N', '127.0.0.1', '1234'])

    @unittest.skipUnless(shutil.which('nc'), 'OpenBSD nc is required for the guest-forwarding EOF witness')
    def test_guest_forwarder_propagates_eof_and_keeps_the_reply_direction_open(self):
        request, response = b'guest request', b'server reply after input EOF'
        # Omitting Linux's explicit half-close flag is a negative control;
        # macOS's system nc already half-closes on input EOF.
        cases = (False, True) if '-N' in forward_command(0) else (True,)
        for propagate in cases:
            with self.subTest(propagate_eof=propagate), socket.socket() as server:
                server.bind(('127.0.0.1', 0))
                server.listen()
                server.settimeout(3)
                command = forward_command(server.getsockname()[1])
                if not propagate:
                    command = [part for part in command if part != '-N']
                with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      stderr=subprocess.PIPE) as relay:
                    try:
                        peer, _ = server.accept()
                        with peer:
                            peer.settimeout(3)
                            relay.stdin.write(request)
                            relay.stdin.flush()
                            received = b''
                            while len(received) < len(request):
                                chunk = peer.recv(len(request) - len(received))
                                self.assertTrue(chunk, 'forwarder closed before delivering the request')
                                received += chunk
                            self.assertEqual(received, request)
                            relay.stdin.close()
                            if propagate:
                                self.assertEqual(peer.recv(1), b'', 'guest EOF did not reach the server')
                            else:
                                # The old command leaves the server waiting for input.
                                peer.settimeout(0.1)
                                with self.assertRaises(TimeoutError):
                                    peer.recv(1)
                            self.assertIsNone(relay.poll())
                            peer.sendall(response)
                            peer.shutdown(socket.SHUT_WR)
                        relay.wait(timeout=3)
                        self.assertEqual(relay.returncode, 0, relay.stderr.read())
                        self.assertEqual(relay.stdout.read(), response)
                    finally:
                        if relay.poll() is None:
                            relay.kill()

    def test_tcp_header_trace_retains_both_flows_in_one_burst_and_stays_bounded(self):
        # Two independently checksummed IPv4/TCP SYN flows and their SYN-ACKs.
        syn = [bytes.fromhex(packet) for packet in (
            '45000028000000004006f6cac0000202c0000203a410c3a1000000640000000050021000b3c60000',
            '45000028000000004006f6cac0000202c0000203a411c3a1000000650000000050021000b3c40000',
        )]
        syn_ack = [bytes.fromhex(packet) for packet in (
            '45000028000000004006f6cac0000203c0000202c3a1a410000003e80000006550121000afcd0000',
            '45000028000000004006f6cac0000203c0000202c3a1a411000003e90000006650121000afca0000',
        )]
        modem, ethernet = Wire(), Wire()
        stamp = TcpStamp(modem, ethernet, 50081)
        stamp.data_mode = stamp.ipcp = True
        stamp.dials = 2
        incoming = [MAC + ROUTER_MAC + b'\x08\x00' + packet for packet in syn_ack]
        with patch('upload.time.monotonic_ns', side_effect=(10, 20, 30, 40)):
            stamp.receive(b''.join(frame(0x21, packet) for packet in syn))
            stamp.receive_ethernet(b''.join(struct.pack('!I', len(packet)) + packet for packet in incoming))
        self.assertEqual(ethernet.sent, [struct.pack('!I', 54) + ROUTER_MAC + MAC + b'\x08\x00' + packet for packet in syn])
        self.assertEqual(modem.sent, [frame(0x21, packet) for packet in syn_ack])
        for i, header in enumerate(stamp.tcp_trace):
            inbound = i >= 2
            flow = i % 2
            self.assertEqual(header, {
                'monotonic_ns': (i + 1) * 10,
                'direction': 'peer-to-guest' if inbound else 'guest-to-peer',
                'source_port': 50081 if inbound else 42000 + flow,
                'destination_port': 42000 + flow if inbound else 50081,
                'flags': 0x12 if inbound else 2,
                'sequence': (1000 if inbound else 100) + flow,
                'acknowledgment': 101 + flow if inbound else 0,
                'payload_length': 0,
            })
        data = bytes.fromhex(
            '4500002f000000004006f6c3c0000202c0000203a410c3a100000065000003e9501810000f62000070726976617465')
        for _ in range(64):
            stamp.ipv4(data)
        self.assertEqual(len(stamp.tcp_trace), 64)
        self.assertEqual(stamp.tcp_trace_omitted, 4)
        self.assertEqual(len(ethernet.sent), 66, 'trace bound must not suppress forwarding')
        self.assertEqual(stamp.tcp_trace[-1]['payload_length'], 7)
        log = io.BytesIO(b'guest console\n')
        log.seek(0, io.SEEK_END)
        write_tcp_trace(log, stamp)
        self.assertTrue(log.getvalue().startswith(b'guest console\n\n[time-aiding TCP headers; first 64 only] '))
        self.assertNotIn(b'private', log.getvalue())
        trace = json.loads(log.getvalue().split(b'] ', 1)[1])
        self.assertEqual(trace, {'attached': True, 'omitted': 4, 'headers': stamp.tcp_trace})

    def test_tcp_failure_trace_is_available_before_attachment_or_a_time_query(self):
        for stamp in (None, TcpStamp(Wire(), Wire(), 50081)):
            log = io.BytesIO()
            write_tcp_trace(log, stamp)
            trace = json.loads(log.getvalue().split(b'] ', 1)[1])
            self.assertEqual(trace, {'attached': stamp is not None, 'omitted': 0, 'headers': []})

    def test_unseeded_telemetry_accepts_null_utc_but_rejects_every_timestamp(self):
        # The pre-reply CI trace uses the existing live-IMU wire schema: UTC
        # is explicitly null when unanchored, while stale GNSS has no UTC field.
        reading = json.loads('''{
            "v": 1,
            "imu": [
                {"state":"live","seq":121,"interval_us":10000,
                 "accel_mps2":[-9.80665,0,9.80665],"gyro_rps":[0,0,0],
                 "received_ms":2241,"timestamp_us":2241024,"time_source":"capture","utc_ms":null},
                {"state":"live","seq":60,"interval_us":10000,
                 "accel_mps2":[9.80665,0,9.80665],"gyro_rps":[0,0,0],
                 "received_ms":2236,"timestamp_us":2236024,"time_source":"capture","utc_ms":null}
            ],
            "gnss": {"state":"stale"}
        }''')
        check_unseeded(reading)
        for source in reading['imu']:
            for utc_ms in (0, SOURCE_UTC_MS):
                source['utc_ms'] = utc_ms
                with self.assertRaisesRegex(AssertionError, 'telemetry clock anchor'):
                    check_unseeded(reading)
            source['utc_ms'] = None

    def test_complete_launch_fits_the_qualification_console(self):
        config = Path(__file__).resolve().parents[2] / 'profiles/esp32s3-qemu-tracker-coexist.conf'
        limits = dict(line.split('=', 1) for line in config.read_text().splitlines()
                      if line.startswith('CONFIG_'))
        # NSH counts argv[0] too; the input also needs newline and NUL space.
        for product, cache in ((None, None), ('live', None), ('predicted', CACHE_PATH)):
            command = tracker_command(180, 65535, '0' * 64, '1' * 64, product, cache)
            self.assertLessEqual(len(command.split()), int(limits['CONFIG_NSH_MAXARGUMENTS']))
            self.assertLessEqual(len(command.encode()) + 2, int(limits['CONFIG_LINE_MAX']))

    def test_reply_modes_use_one_fixed_packet_and_a_controlled_clock(self):
        for case, length, status in [('valid', 17, 0), ('unavailable', 17, 1), ('truncated', 9, 0)]:
            with self.subTest(case=case), patch('time_aiding.time.monotonic_ns', side_effect=[10, 2_000_010, 3_000_010]):
                source = TimeSource(case)
                source.release.set()
                wire = Wire()
                source.reply(wire, io.BytesIO(REQUEST), 4)
            packet, = wire.sent
            self.assertEqual(len(packet), length)
            self.assertEqual(packet[:5], b'NXT1' + bytes([status]))
            self.assertEqual(source.queries[0]['unix_ms'], SOURCE_UTC_MS + 2)
            if case == 'valid':
                self.assertEqual(struct.unpack('>4sBqI', packet),
                                 (b'NXT1', 0, SOURCE_UTC_MS + 2, SOURCE_ERROR_MS))
            elif case == 'unavailable':
                self.assertEqual(packet[5:], bytes(12))

    def test_wrong_or_short_request_never_samples_or_replies(self):
        for request in (REQUEST[:-1], REQUEST[:-1] + b'\1', b'NXM5' + bytes(9)):
            source = TimeSource('valid')
            source.release.set()
            wire = Wire()
            with self.assertRaisesRegex(AssertionError, 'invalid NXT1 request'):
                source.reply(wire, io.BytesIO(request), 1)
            self.assertEqual(source.queries, [])
            self.assertEqual(wire.sent, [])

    def test_real_tls_demultiplexes_collector_while_time_reply_is_held(self):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        source = TimeSource('valid')
        with tempfile.TemporaryDirectory() as folder, collector(
            Path(folder), close_first=False, idle_timeout=3, handler=TimeReceive
        ) as (server, pin):
            server.time_source = source
            scenario = Scenario(SimpleNamespace(server=server), source, pin)
            try:
                with context.wrap_socket(socket.create_connection(server.server_address), server_hostname='fixture') as relay:
                    self.assertEqual(hashlib.sha256(relay.getpeercert(binary_form=True)).hexdigest(), pin)
                    relay.sendall(REQUEST[:1])
                    relay.sendall(REQUEST[1:])
                    deadline = time.monotonic() + 3
                    while not source.queries:
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.001)
                    with context.wrap_socket(socket.create_connection(server.server_address), server_hostname='fixture') as upload:
                        upload.sendall(b'{"v":1,"kind":"summary","imu":["live","live"],'
                                       b'"imu1_received_ms":1000,"gnss":{"state":"stale"}}\n')
                        deadline = time.monotonic() + 3
                        while not scenario.frames:
                            scenario.poll()
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.001)
                        relay_connection = source.queries[0]['connection']
                        collector_connection = scenario.frames[-1][0]
                        self.assertEqual(scenario.secure, {relay_connection, collector_connection})
                        self.assertIsNone(source.queries[0]['sent_ns'])
                    # Historical collector frames must not prove coexistence
                    # after the peer has observed that TLS connection closing.
                    deadline = time.monotonic() + 3
                    while not any(number == collector_connection for number, _ in scenario.closed):
                        scenario.poll()
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.001)
                    self.assertEqual(scenario.secure, {relay_connection})
                    self.assertIsNone(source.queries[0]['sent_ns'])
                    source.release.set()
                    with relay.makefile('rb') as reply:
                        packet = reply.read(17)
                    self.assertEqual(struct.unpack('>4sBqI', packet),
                                     (b'NXT1', 0, source.queries[0]['unix_ms'], SOURCE_ERROR_MS))
            finally:
                source.release.set()

    def test_tls_clean_eof_and_invalid_query_are_reported_without_a_seed(self):
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        source = TimeSource('valid')
        with tempfile.TemporaryDirectory() as folder, collector(
            Path(folder), close_first=False, idle_timeout=3, handler=TimeReceive
        ) as (server, _):
            server.time_source = source
            for request, expected in ((b'', 'finished'), (b'Nbad' + bytes(9), 'invalid')):
                with context.wrap_socket(socket.create_connection(server.server_address), server_hostname='fixture') as relay:
                    if request:
                        relay.sendall(request)
                events = []
                while not any(event == expected for _, event, _ in events):
                    events.append(server.events.get(timeout=3))
                if not request:
                    self.assertFalse(any(event == 'invalid' for _, event, _ in events))
                self.assertEqual(source.queries, [])


class ArtifactFixtureTests(unittest.TestCase):
    def request(self, predicted=False):
        # Independent fixed NXA1 request vector: format MGA1, 24-KiB bound.
        return bytes.fromhex('4e5841314d4741310107006000' if predicted else
                             '4e5841314d4741310000006000')

    def test_live_and_predicted_fragments_keep_exact_frames_and_no_ack(self):
        for predicted, size, count in ((False, 640, 8), (True, 1208, 14)):
            body, records = orbital_fixture(predicted)
            self.assertEqual(len(body), size)
            wire = Wire()
            receiver = NeoM9n(wire)
            for byte in body:
                receiver.receive(bytes([byte]))
            self.assertEqual(receiver.buffer, b'')
            self.assertEqual(len(receiver.time_aids), 1)
            self.assertEqual(len(receiver.orbit_aids), count)
            self.assertEqual(b''.join(receiver.aiding_frames), body)
            self.assertEqual([record['frame'] for record in receiver.orbit_aids],
                             [packet for selected in records.values() for packet in selected])
            self.assertEqual(wire.sent, [])
            if not predicted:
                self.assertEqual([record['sv'] for record in receiver.orbit_aids], [1, 2, 3, 4, 5, 7, 16, 32])
                self.assertEqual(receiver.orbit_aids[-1]['iodc'], 288)
                self.assertEqual(receiver.orbit_aids[-1]['toe_s'], 345_600)
                self.assertEqual(receiver.orbit_aids[-1]['toc_s'], 345_600)

    def test_orbital_allowlist_rejects_wrong_version_system_date_and_checksum(self):
        _, live = orbital_fixture(False)
        _, predicted = orbital_fixture(True)
        for identifier, packet, changes in (
            (0, live[0][0], ((0, 2), (1, 1), (2, 0), (2, 33))),
            (0x20, predicted[0][0], ((0, 1), (1, 1), (2, 0), (3, 6), (5, 0),
                                    (6, 32), (7, 1), (72, 1))),
        ):
            for offset, value in changes:
                payload = bytearray(packet[6:-2])
                payload[offset] = value
                receiver = NeoM9n(Wire())
                with self.subTest(identifier=identifier, offset=offset, value=value):
                    with self.assertRaises((AssertionError, ValueError)):
                        receiver.receive(ubx(0x13, identifier, payload))
                    self.assertEqual(receiver.aiding_frames, [])
            with self.assertRaisesRegex(AssertionError, 'checksum'):
                NeoM9n(Wire()).receive(packet[:-1] + bytes((packet[-1] ^ 1,)))
        with self.assertRaises(AssertionError):
            NeoM9n(Wire()).receive(ubx(0x13, 0x21, bytes(76)))

    def test_predicted_oracle_distinguishes_same_satellites_on_successive_dates(self):
        _, records = orbital_fixture(True)
        first = [orbital_record(0x20, packet[6:-2]) for packet in records[0]]
        next_day = [orbital_record(0x20, packet[6:-2]) for packet in records[1]]
        self.assertEqual([record['sv'] for record in first], [1, 32])
        self.assertEqual([record['sv'] for record in next_day], [1, 32])
        self.assertEqual({record['date'] for record in first}, {'2027-01-15'})
        self.assertEqual({record['date'] for record in next_day}, {'2027-01-16'})
        self.assertTrue(all(old != new for old, new in zip(records[0], records[1])))

    def test_artifact_reply_envelopes_retain_each_negative_case(self):
        for case in ('live', 'predicted', 'artifact-malformed', 'artifact-truncated',
                     'artifact-oversize', 'artifact-format'):
            with self.subTest(case=case):
                source = ArtifactSource(case)
                source.release.set()
                wire = Wire()
                source.reply(wire, io.BytesIO(self.request(source.predicted)), 8)
                self.assertTrue(all(len(chunk) <= 1024 for chunk in wire.sent))
                packet = b''.join(wire.sent)
                magic, status, format_id, product, utc, error, length = struct.unpack('>4sB4sBqII', packet[:26])
                self.assertEqual((magic, status, product), (b'NXA1', 0, int(source.predicted)))
                self.assertEqual((utc, error), (source.queries[0]['unix_ms'], SOURCE_ERROR_MS))
                self.assertEqual(format_id, b'BAD1' if case == 'artifact-format' else ARTIFACT_FORMAT)
                expected_length = {'live': ARTIFACT_LIMIT, 'artifact-oversize': ARTIFACT_LIMIT + 1}
                self.assertEqual(length, expected_length.get(case, len(source.body)))
                if case == 'artifact-truncated':
                    self.assertEqual(packet[26:], source.body[:-13])
                    self.assertLess(len(packet) - 26, length)
                elif case == 'artifact-oversize':
                    self.assertEqual(len(packet), 26)
                elif case == 'artifact-malformed':
                    self.assertEqual(packet[26:-1], source.body[:-1])
                    self.assertNotEqual(packet[-1], source.body[-1])
                    with self.assertRaisesRegex(AssertionError, 'checksum'):
                        NeoM9n(Wire()).receive(packet[26:])
                else:
                    self.assertEqual(packet[26:], source.body)

    def test_artifact_request_requires_exact_format_product_horizon_and_bound(self):
        valid = self.request()
        invalid = [valid[:-1], b'', REQUEST]
        for offset in (0, 4, 8, 9, 10, 12):
            changed = bytearray(valid)
            changed[offset] ^= 1
            invalid.append(bytes(changed))
        for request in invalid:
            source = ArtifactSource('live')
            source.release.set()
            wire = Wire()
            with self.assertRaises(AssertionError):
                source.reply(wire, io.BytesIO(request), 1)
            self.assertEqual(source.queries, [])
            self.assertEqual(wire.sent, [])

    def test_cached_run_permits_only_a_new_time_sample_after_advancing_the_day(self):
        source = ArtifactSource('predicted')
        source.release.set()
        with self.assertRaisesRegex(AssertionError, 'time-only fallback'):
            source.reply(Wire(), io.BytesIO(REQUEST), 1)
        source.reply(Wire(), io.BytesIO(self.request(True)), 1)
        source.utc_offset_ms = 86_400_000
        wire = Wire()
        source.reply(wire, io.BytesIO(REQUEST), 2)
        packet, = wire.sent
        self.assertEqual(len(packet), 17)
        self.assertEqual([query['protocol'] for query in source.queries], ['NXA1', 'NXT1'])
        self.assertGreaterEqual(source.queries[1]['unix_ms'] - source.queries[0]['unix_ms'], 86_400_000)
        self.assertEqual(struct.unpack('>4sBqI', packet),
                         (b'NXT1', 0, source.queries[1]['unix_ms'], SOURCE_ERROR_MS))

    def test_source_loss_stops_mid_body_and_second_attempt_is_unavailable(self):
        source = ArtifactSource('artifact-loss')
        source.release.set()
        source.finish.set()
        first, second = Wire(), Wire()
        source.reply(first, io.BytesIO(self.request()), 1)
        source.reply(second, io.BytesIO(self.request()), 2)
        partial, = first.sent
        unavailable, = second.sent
        self.assertEqual(len(partial), 26 + len(source.body) // 2)
        self.assertEqual(partial[26:], source.body[:len(source.body) // 2])
        self.assertIsNotNone(source.queries[0]['partial_ns'])
        self.assertEqual(unavailable, b'NXA1\1MGA1\0' + bytes(16))


if __name__ == '__main__':
    unittest.main()
