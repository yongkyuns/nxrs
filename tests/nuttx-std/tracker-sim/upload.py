#!/usr/bin/env python3
"""Run the full tracker against an independent local TLS collector over PPP."""
from bisect import bisect_left
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path

import queue
import re
import select
import shlex
import shutil
import socket
import socketserver
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time

from run import ADDRESS, Stamp, frame, listener, parser, run
from sensors import NeoM9n, check_fix, check_live

COLLECTOR = '192.0.2.3'
MAC = bytes.fromhex('525400000002')
ROUTER_MAC = bytes.fromhex('5255c0000203')
REPORT_INTERVAL_MS = 200
CELLULAR_INTERVAL_S = 1
CELLULAR_FRAME_BYTES = 288
SENSOR_STATES = {'live', 'waiting', 'stale', 'fault'}


sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/log-stream"))
from log_wire import TAG as LOG_TAG, decode_protobuf, read_frame

class Collector(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, context, close_first, idle_timeout, handler=None):
        super().__init__(('127.0.0.1', 0), handler or Receive)
        self.context = context
        self.close_first = close_first
        self.idle_timeout = idle_timeout
        self.events = queue.Queue()
        self.connections = 0
        self.lock = threading.Lock()


class Receive(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(3)
        with self.server.lock:
            self.server.connections += 1
            connection = self.server.connections
        try:
            with self.server.context.wrap_socket(self.request, server_side=True) as secure:
                assert secure.version() == 'TLSv1.3'
                secure.settimeout(self.server.idle_timeout)
                self.server.events.put((connection, 'secure', None))
                with secure.makefile('rb') as stream:
                    self.receive(secure, stream, connection)
        except (ssl.SSLError, OSError) as error:
            self.server.events.put((connection, 'closed', str(error)))
        except (AssertionError, ValueError, KeyError, TypeError) as error:
            # The request runs on a separate thread; surface protocol violations
            # to the qualification loop instead of losing them in a traceback.
            self.server.events.put((connection, 'invalid', repr(error)))
            raise

    def receive(self, secure, stream, connection):
        while (record := read_frame(stream, CELLULAR_FRAME_BYTES)) is not None:
            raw, complete = record
            assert len(raw) <= CELLULAR_FRAME_BYTES, raw
            if not complete:
                # EOF during a write may retire an incomplete frame.
                # Never admit it or join it to the next TLS stream.
                self.server.events.put((connection, 'partial', len(raw)))
                return
            sample = decode_protobuf(raw) if raw[0] == LOG_TAG else json.loads(raw)
            assert isinstance(sample, dict), sample
            if sample.get('kind') == 'syslog':
                assert set(sample) == {'v', 'kind', 'seq', 'lost', 'hex'}, sample
                assert sample['v'] == 1 and sample['lost'] is None, sample
                assert type(sample['seq']) is int and 0 <= sample['seq'] < 2**64, sample
                assert isinstance(sample['hex'], str), sample
                assert re.fullmatch(r'(?:[0-9a-f]{2}){1,96}', sample['hex']), sample
                self.server.events.put((connection, 'syslog', (raw, sample)))
                continue
            assert set(sample) == {'v', 'kind', 'imu', 'imu1_received_ms', 'gnss'}, sample
            assert sample['v'] == 1 and sample['kind'] == 'summary', sample
            assert len(sample['imu']) == 2 and set(sample['imu']) <= SENSOR_STATES, sample
            state = sample['gnss']['state']
            assert state in SENSOR_STATES
            keys = {'state', 'seq', 'received_ms', 'lat_deg', 'lon_deg', 'speed_mps', 'utc_ms'}
            assert set(sample['gnss']) == (keys if state == 'live' else {'state'}), sample
            stamp = sample['imu1_received_ms']
            if sample['imu'][0] == 'live':
                assert type(stamp) is int and stamp >= 0, sample
            else:
                assert stamp is None, sample
            self.server.events.put((connection, 'frame', (raw, sample)))
            # First collector connection closes after its first usable fix.
            if self.server.close_first and connection == 1 and is_live(sample):
                secure.shutdown(socket.SHUT_RDWR)
                return


@contextmanager
def collector(directory, *, close_first=True, idle_timeout=3, handler=None):
    key = directory / 'key.pem'
    certificate = directory / 'cert.pem'
    subprocess.run([
        'openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
        '-pkeyopt', 'ec_param_enc:named_curve', '-sha256', '-nodes', '-keyout', str(key), '-out', str(certificate), '-days', '1', '-subj', '/CN=tracker-test',
    ], check=True, capture_output=True)
    pin = hashlib.sha256(ssl.PEM_cert_to_DER_cert(certificate.read_text())).hexdigest()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.load_cert_chain(certificate, key)
    with Collector(context, close_first, idle_timeout, handler) as server:
        task = threading.Thread(target=server.serve_forever, kwargs={'poll_interval': 0.05})
        task.start()
        try:
            yield server, pin
        finally:
            server.shutdown()
            task.join()


def forward_command(port):
    # Propagate guest EOF to the server while still forwarding its final reply.
    # macOS's system nc does this by default; its -N means TCP write probes.
    if sys.platform == 'darwin':
        return ['/usr/bin/nc', '127.0.0.1', str(port)]
    return [shutil.which('nc') or 'nc', '-N', '127.0.0.1', str(port)]


@contextmanager
def network(directory, qemu, port):
    """Use a restricted QEMU user network solely as the peer TCP stack."""
    path = directory / 'ethernet'
    log_path = directory / 'network.log'
    # Older libslirp reserves the default DNS address (.3) against guest forwarding.
    network = ('user,id=host,net=192.0.2.0/24,host=192.0.2.1,dns=192.0.2.53,ipv6=off,restrict=on,'
               f'guestfwd=tcp:{COLLECTOR}:{port}-cmd:{shlex.join(forward_command(port))}')
    with listener(path) as ethernet, log_path.open('wb') as log:
        process = subprocess.Popen([
            qemu, '-machine', 'none', '-nodefaults', '-display', 'none', '-monitor', 'none',
            '-serial', 'none', '-netdev', network,
            '-netdev', f'stream,id=ppp,server=off,addr.type=unix,addr.path={path}',
            '-netdev', 'hubport,id=tohost,hubid=0,netdev=host',
            '-netdev', 'hubport,id=toguest,hubid=0,netdev=ppp',
        ], stdout=log, stderr=subprocess.STDOUT)
        try:
            try:
                wire, _ = ethernet.accept()
            except TimeoutError as error:
                detail = log_path.read_text(errors='replace').strip()
                raise RuntimeError(
                    f'QEMU network peer did not connect (exit status {process.poll()}): {detail}'
                ) from error
            with wire:
                wire.settimeout(1)
                yield wire
        finally:
            process.terminate()
            process.wait(timeout=5)


class TcpStamp(Stamp):
    def __init__(self, modem, ethernet, port):
        super().__init__(modem)
        self.ethernet = ethernet
        self.port = port
        self.lost_dial = None
        self.silent_dial = None
        self.unanswered_echoes = []
        self.packets = bytearray()
        self.tcp_trace = []
        self.tcp_trace_omitted = 0

    def terminate_link(self):
        super().terminate_link()
        self.lost_dial = self.dials

    def silence_link(self):
        assert self.data_mode and self.silent_dial is None
        self.silent_dial = self.lost_dial = self.dials

    def packet(self, packet):
        # Drop every data-mode frame on this dial. The UART still accepts the
        # guard sequence and answers AT commands after leaving data mode.
        if self.dials != self.silent_dial:
            super().packet(packet)
        elif packet[2:5] == b'\xc0\x21\x09':
            self.unanswered_echoes.append(packet[5])

    def send_ethernet(self, packet):
        self.ethernet.sendall(struct.pack('!I', len(packet)) + packet)

    def trace_ipv4(self, direction, body):
        # Retain bounded header evidence only; never capture TLS payload bytes.
        if len(body) < 40 or body[0] >> 4 != 4 or body[9] != socket.IPPROTO_TCP:
            return
        ip_length = (body[0] & 0xf) * 4
        if ip_length < 20 or len(body) < ip_length + 20:
            return
        tcp_length = (body[ip_length + 12] >> 4) * 4
        if tcp_length < 20 or len(body) < ip_length + tcp_length:
            return
        if len(self.tcp_trace) == 64:
            self.tcp_trace_omitted += 1
            return
        source, destination, sequence, acknowledgment = struct.unpack_from('!HHII', body, ip_length)
        self.tcp_trace.append({
            'monotonic_ns': time.monotonic_ns(), 'direction': direction,
            'source_port': source, 'destination_port': destination,
            'flags': body[ip_length + 13], 'sequence': sequence,
            'acknowledgment': acknowledgment,
            'payload_length': len(body) - ip_length - tcp_length,
        })

    def ipv4(self, body):
        assert body[0] == 0x45 and body[9] == socket.IPPROTO_TCP, body.hex()
        assert body[12:20] == ADDRESS + socket.inet_aton(COLLECTOR), body.hex()
        assert int.from_bytes(body[22:24], 'big') == self.port, body.hex()
        self.trace_ipv4('guest-to-peer', body)
        self.send_ethernet(ROUTER_MAC + MAC + b'\x08\x00' + body)

    def receive_ethernet(self, data):
        self.packets.extend(data)
        while len(self.packets) >= 4:
            size = int.from_bytes(self.packets[:4], 'big')
            assert 14 <= size <= 1518, size
            if len(self.packets) < 4 + size:
                return
            packet = bytes(self.packets[4:4 + size])
            del self.packets[:4 + size]
            protocol = packet[12:14]
            if protocol == b'\x08\x00':
                length = int.from_bytes(packet[16:18], 'big')
                if self.data_mode and self.ipcp and self.dials != self.lost_dial:
                    self.trace_ipv4('peer-to-guest', packet[14:14 + length])
                    self.wire.sendall(frame(0x0021, packet[14:14 + length]))
            elif protocol == b'\x08\x06' and packet[20:22] == b'\0\1' and packet[38:42] == ADDRESS:
                source = packet[22:28]
                self.send_ethernet(source + MAC + b'\x08\x06' + packet[14:20] + b'\0\2'
                                   + MAC + ADDRESS + source + packet[28:32])


def is_live(sample):
    return sample['gnss']['state'] == 'live' and sample['imu'] == ['live', 'live']


def imu_time(sample):
    return sample['imu'][0].get('received_ms', 0)


def check_offline(samples, start, end, recovered):
    # The model sends a new GNSS fix every four USB reports.
    offline = samples[start:end]
    assert len(offline) >= 5, f'only {len(offline)} USB reports while PPP was down'
    for sample in offline:
        check_live(sample)
    assert imu_time(offline[0]) < imu_time(offline[-1]) < recovered['imu1_received_ms']
    assert offline[0]['gnss']['seq'] < offline[-1]['gnss']['seq'] < recovered['gnss']['seq']
    for start, end in zip(offline[0]['imu'], offline[-1]['imu']):
        assert start['seq'] < end['seq']
    return offline


def qualify(process, modem, gnss_wire, transcript, log, ethernet, server, pin, reject, timeout):
    stamp = TcpStamp(modem, ethernet, server.server_address[1])
    gnss = NeoM9n(gnss_wire)
    console = process.stdout.fileno()
    lines = bytearray()
    usb = []
    received = []
    records = []
    secure_connections = set()
    collector_closures = []
    reached_shell = False
    started = False
    dropped_at_usb = None
    offline_from = None
    redial_at_usb = None
    last_recovered = {}
    silent_at = None
    detected_at_usb = None
    recovered_at = None
    frame_count = 160 if reject else 300
    started_at = time.monotonic()
    # The collector certificate is generated at test startup. Advance the
    # receiver clock on the guest timeline from within its validity window.
    utc_start = datetime.now(timezone.utc) + timedelta(seconds=5)
    for wire in (modem, gnss_wire):
        wire.settimeout(1)

    def send(command):
        process.stdin.write(command.encode() + b'\n')
        process.stdin.flush()

    while time.monotonic() - started_at < timeout and len(transcript) < 512 * 1024:
        ready, _, _ = select.select((console, modem, gnss_wire, ethernet), (), (), 0.025)
        if console in ready:
            chunk = os.read(console, 8192)
            assert chunk, 'QEMU console closed'
            chunk = chunk.replace(b'\r', b'')
            transcript.extend(chunk)
            log.write(chunk)
            log.flush()
            lines.extend(chunk)
            while b'\n' in lines:
                line, _, rest = lines.partition(b'\n')
                lines[:] = rest
                if line.startswith(b'{"v":1,'):
                    usb.append(bytes(line) + b'\n')
                    if gnss.rate == 1 and len(usb) % 4 == 1:
                        tow_ms = len(usb) * REPORT_INTERVAL_MS
                        gnss_wire.sendall(gnss.fix_packet(
                            tow_ms, replay=True, utc=utc_start + timedelta(milliseconds=tow_ms)))
                elif line.endswith(b'cellular Retrying(LinkLost)') and silent_at is not None:
                    assert detected_at_usb is None, 'unexpected additional PPP link loss'
                    detected_at_usb = len(usb)
            if not started and b'nsh> ' in transcript:
                send(f'motion_tracker --frames {frame_count} --interval-ms {REPORT_INTERVAL_MS} --stream-usb '
                     f'--cellular-apn nxrs.test '
                     f'--collector {COLLECTOR}:{stamp.port} --collector-pin {pin} '
                     f'--cellular-report-secs {CELLULAR_INTERVAL_S}')
                started = True
            if not reached_shell and b'nsh> ' in transcript[transcript.find(b'nsh> ') + 5:]:
                reached_shell = True
                send('echo NXRS_STATUS_$?')
        for wire, receive in ((modem, stamp.receive), (gnss_wire, gnss.receive),
                              (ethernet, stamp.receive_ethernet)):
            if wire in ready:
                data = wire.recv(4096)
                assert data, 'simulated device connection closed'
                receive(data)
                if wire is modem and stamp.terminate_ack:
                    if offline_from is None:
                        offline_from = len(usb)
                    if stamp.dials > stamp.lost_dial and redial_at_usb is None:
                        redial_at_usb = len(usb)
        while not server.events.empty():
            connection, event, value = server.events.get_nowait()
            assert event != 'invalid', value
            if event == 'secure':
                secure_connections.add(connection)
            elif event == 'closed':
                collector_closures.append((connection, value))
            elif event == 'partial':
                assert not reject, 'a wrong pin let partial application bytes reach the collector'
            elif event == 'syslog':
                assert not reject, 'a wrong pin let diagnostics reach the collector'
            elif event == 'frame':
                assert not reject, 'a wrong pin let telemetry reach the collector'
                _, sample = value
                if is_live(sample):
                    check_fix(sample)
                    records.append((connection, sample))
                    if connection in (3, 4):
                        last_recovered[connection] = sample
                    if not any(previous == connection for previous, _ in received):
                        received.append((connection, sample))
                        if connection == 2:
                            assert stamp.dials == 2, stamp.commands
                            dropped_at_usb = len(usb)
                            stamp.terminate_link()
                        elif connection == 3:
                            assert stamp.dials == 3 and stamp.terminate_ack, stamp.negotiation
                            assert dropped_at_usb is not None and len(usb) > dropped_at_usb + 2
                        elif connection == 4:
                            assert stamp.dials == 4 and detected_at_usb is not None, stamp.commands
                            recovered_at = time.monotonic()
                    if connection == 3 and silent_at is None:
                        assert redial_at_usb is not None
                        last_offline = json.loads(usb[redial_at_usb - 1])
                        if sample['gnss']['seq'] > last_offline['gnss']['seq']:
                            stamp.silence_link()
                            silent_at = (time.monotonic(), len(usb))
        if re.search(rb'^NXRS_STATUS_\d+\n', transcript, re.M):
            break

    assert b'\nNXRS_STATUS_0\n' in transcript, transcript[-2000:]
    assert not re.search(rb'PANIC|panicked at|Assertion failed', transcript), transcript[-2000:]
    assert len(usb) == frame_count and gnss.writes == [1, 7], (len(usb), gnss.writes)
    assert transcript.count(b"cellular Retrying(Rejected)") == 1
    check_live(json.loads(usb[-1]))
    if reject:
        assert len(secure_connections) >= 2, secure_connections
        assert b'collector TLS: Authentication' in transcript
        assert b'collector TLS online' not in transcript
        assert stamp.dials == 2, stamp.commands
        print('PASS: wrong pin rejected across concurrent sensor updates and repeated TLS attempts')
    else:
        assert [connection for connection, _ in received] == [1, 2, 3, 4], (received, secure_connections, collector_closures)
        # Both outputs sample the same acquisition clock on their own deadlines.
        usb_samples = [json.loads(raw) for raw in usb]
        usb_times = [imu_time(sample) for sample in usb_samples]
        upload_times = [sample['imu1_received_ms'] for _, sample in records]
        for (left, _), (right, _), start, end in zip(records, records[1:], upload_times, upload_times[1:]):
            if left == right:
                # The acquisition clock can lag the report start by one FIFO drain.
                assert end - start >= CELLULAR_INTERVAL_S * 1000 - 100, (start, end)
        assert usb_times == sorted(usb_times) and upload_times == sorted(upload_times)
        assert usb_times[0] <= upload_times[0] <= upload_times[-1] <= usb_times[-1] + REPORT_INTERVAL_MS
        positions = [bisect_left(usb_times, sample['imu1_received_ms']) for _, sample in received]
        assert positions == sorted(set(positions)), positions
        assert offline_from is not None and redial_at_usb is not None
        assert dropped_at_usb <= offline_from and positions[2] >= redial_at_usb, positions
        offline = check_offline(usb_samples, offline_from, redial_at_usb, last_recovered[3])
        assert silent_at is not None and detected_at_usb is not None and recovered_at is not None
        started_at_host, start = silent_at
        # The collector's live sample triggered silence. Its USB timestamp
        # match can arrive on a later console report.
        assert start < detected_at_usb <= positions[3], (start, detected_at_usb, positions)
        assert len(stamp.unanswered_echoes) == len(set(stamp.unanswered_echoes)) == 3, stamp.unanswered_echoes
        assert stamp.echo_replies > 0, 'recovered PPP did not answer any echo requests'
        silent = check_offline(usb_samples, start - 1, detected_at_usb, last_recovered[4])
        elapsed_ms = silent[-1]['imu'][0]['received_ms'] - silent[0]['imu'][0]['received_ms']
        # Three five-second reply windows, plus time until the first probe.
        # Allow for observing the fault between successive USB reports.
        assert 14_000 <= elapsed_ms <= 22_000, f'silent PPP detection took {elapsed_ms} ms'
        assert transcript.count(b'cellular Retrying(LinkLost)') == 2
        assert transcript.count(b'motion-tracker collector TLS online') == 4
        print(f'PASS: {len(offline)} live USB reports while PPP was down, with advancing IMU and GNSS samples')
        print(f'PASS: {len(silent)} live USB reports during silent PPP loss, detected in '
              f'{elapsed_ms / 1000:.2f} s guest time, TLS resumed after {recovered_at - started_at_host:.2f} s host time')
        print(f'PASS: TLS 1.3 uploads aligned with USB acquisition times at reports {positions} before and after collector/PPP loss '
              f'({time.monotonic() - started_at:.2f} s host time)')


def main():
    cli = parser(__doc__)
    cli.add_argument('--network-qemu', default='qemu-system-xtensa', help='host QEMU with user networking')
    cli.add_argument('--timeout', type=float, default=120, help='host seconds allowed per boot')
    cli.set_defaults(shift=5, log=Path('target/tracker-sim/upload.log'))
    args = cli.parse_args()
    if args.wall_clock:
        args.shift = None
    log = args.log
    for reject in (False, True):
        with tempfile.TemporaryDirectory(prefix='nxrs-upload-', dir='/tmp') as folder:
            directory = Path(folder)
            with collector(directory) as (server, pin), network(directory, args.network_qemu,
                                                                 server.server_address[1]) as ethernet:
                selected_pin = 'ab' * 32 if reject else pin
                args.log = log.with_name(f'{log.stem}-bad-pin{log.suffix}') if reject else log

                def scenario(process, modem, gnss, transcript, shift, console_log):
                    qualify(process, modem, gnss, transcript, console_log, ethernet, server,
                            selected_pin, reject, args.timeout)

                try:
                    run(args, scenario)
                except Exception:
                    print((directory / 'network.log').read_text())
                    raise


if __name__ == '__main__':
    main()
