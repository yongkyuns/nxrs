#!/usr/bin/env python3
"""Qualify compact logs and live summaries on the actual tracker TLS/PPP path."""
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import socket
import socketserver
import ssl
import subprocess
import sys
import tempfile
import time

FIXTURE = Path(__file__).resolve().parents[1] / 'nuttx-std/tracker-sim'
sys.path.insert(0, str(FIXTURE))
SPEC = importlib.util.spec_from_file_location('tracker_upload', FIXTURE / 'upload.py')
tracker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(tracker)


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
                saw_logs = False
                with secure.makefile('rb') as stream:
                    for raw in iter(lambda: stream.readline(769), b''):
                        assert len(raw) <= 768 and raw.endswith(b'\n'), raw
                        sample = json.loads(raw)
                        assert sample['v'] == 1
                        if sample['kind'] == 'logs':
                            assert set(sample) == {'v', 'kind', 'encoding', 'firmware', 'dropped', 'lengths', 'data'}
                            assert sample['encoding'] == 'defmt-rzcobs'
                            assert sample['firmware'] == self.server.identity
                            data = bytes.fromhex(sample['data'])
                            assert len(data) <= 256 and len(sample['lengths']) <= 16
                            assert all(0 < size <= 256 for size in sample['lengths'])
                            assert sum(sample['lengths']) == len(data)
                            saw_logs |= bool(sample['lengths'])
                        else:
                            assert sample['kind'] == 'summary' and len(raw) <= 288
                            assert set(sample) == {'v', 'kind', 'imu', 'imu1_received_ms', 'gnss'}
                        self.server.events.put((connection, sample['kind'], (raw, sample)))
                        if (sample['kind'] == 'summary' and connection == 1
                                and saw_logs and tracker.is_live(sample)):
                            secure.shutdown(socket.SHUT_RDWR)
                            return
        except (ssl.SSLError, OSError) as error:
            self.server.events.put((connection, 'closed', str(error)))
        except Exception as error:
            self.server.events.put((connection, 'invalid', repr(error)))


class Collector(tracker.Collector):
    identity = None

    def __init__(self, *args):
        super().__init__(*args)
        self.RequestHandlerClass = Receive


def qualify(process, modem, gnss_wire, transcript, log, ethernet, server, pin, timeout, capture):
    stamp = tracker.TcpStamp(modem, ethernet, server.server_address[1])
    gnss = tracker.NeoM9n(gnss_wire)
    console = process.stdout.fileno()
    lines = bytearray()
    usb = []
    summaries = []
    logs = []
    started = reached_shell = False
    lost_at = recovered_at = None
    started_at = time.monotonic()

    def send(command):
        process.stdin.write(command.encode() + b'\n')
        process.stdin.flush()

    for wire in (modem, gnss_wire):
        wire.settimeout(1)
    with capture.open('wb') as captured:
        while time.monotonic() - started_at < timeout and len(transcript) < 512 * 1024:
            ready, _, _ = select.select((console, modem, gnss_wire, ethernet), (), (), 0.025)
            if console in ready:
                chunk = os.read(console, 8192).replace(b'\r', b'')
                assert chunk, 'QEMU console closed'
                transcript.extend(chunk)
                log.write(chunk)
                log.flush()
                lines.extend(chunk)
                while b'\n' in lines:
                    line, _, rest = lines.partition(b'\n')
                    lines[:] = rest
                    if line.startswith(b'{"v":1,'):
                        usb.append(json.loads(line))
                        if gnss.rate == 1 and len(usb) % 4 == 1:
                            gnss_wire.sendall(gnss.fix_packet(len(usb) * tracker.REPORT_INTERVAL_MS))
                if not started and b'nsh> ' in transcript:
                    send(f'motion_tracker --frames 220 --interval-ms {tracker.REPORT_INTERVAL_MS} --stream-usb '
                         f'--cellular-apn nxrs.test --collector {tracker.COLLECTOR}:{stamp.port} '
                         f'--collector-pin {pin} --cellular-report-secs 1')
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
            while not server.events.empty():
                connection, event, value = server.events.get_nowait()
                assert event != 'invalid', value
                if event not in ('summary', 'logs'):
                    continue
                raw, sample = value
                captured.write(raw)
                captured.flush()
                if event == 'logs':
                    logs.append((connection, sample))
                    continue
                if tracker.is_live(sample):
                    tracker.check_fix(sample)
                    summaries.append((connection, sample))
                    # Exercise collector reconnect, then explicit PPP loss, while
                    # acquisition and USB reporting continue on their owners.
                    if connection == 2 and lost_at is None and any(
                            c == 2 and batch['lengths'] for c, batch in logs):
                        lost_at = len(usb)
                        stamp.terminate_link()
                    elif connection >= 3 and recovered_at is None:
                        recovered_at = len(usb)
            if re.search(rb'^NXRS_STATUS_\d+\n', transcript, re.M):
                break
    assert b'\nNXRS_STATUS_0\n' in transcript, transcript[-2000:]
    assert not re.search(rb'PANIC|panicked at|Assertion failed', transcript), transcript[-2000:]
    assert len(usb) == 220 and gnss.writes == [1, 7], (len(usb), gnss.writes)
    assert {connection for connection, _ in summaries} >= {1, 2, 3}, summaries
    assert {connection for connection, batch in logs if batch['lengths']} >= {1, 2, 3}, logs
    assert stamp.terminate_ack and stamp.lost_dial == 2 and stamp.dials == 3, stamp.commands
    assert lost_at is not None and recovered_at is not None and recovered_at > lost_at
    # This spans the host's terminate request through the later TLS summary.
    # The PPP acknowledgement and redial checks above establish link recovery;
    # these samples do not isolate the narrower acknowledged-down interval.
    recovery = usb[lost_at:recovered_at]
    assert len(recovery) >= 2
    for sample in recovery:
        tracker.check_live(sample)
    assert tracker.imu_time(recovery[0]) < tracker.imu_time(recovery[-1])
    for (left, first), (right, second) in zip(summaries, summaries[1:]):
        if left == right:
            assert second['imu1_received_ms'] - first['imu1_received_ms'] >= 900
    return {'summaries': len(summaries), 'batches': len(logs),
            'records': sum(len(batch['lengths']) for _, batch in logs),
            'usb_reports_during_recovery': len(recovery), 'connections': server.connections}


def main():
    cli = tracker.parser(__doc__)
    cli.add_argument('--network-qemu', default='qemu-system-xtensa')
    cli.add_argument('--elf', type=Path, required=True)
    cli.add_argument('--decoder', type=Path, required=True)
    cli.add_argument('--capture', type=Path, required=True)
    cli.add_argument('--timeout', type=float, default=180)
    cli.set_defaults(shift=5)
    args = cli.parse_args()
    if args.wall_clock:
        args.shift = None
    Collector.identity = subprocess.check_output([str(args.decoder), 'verify', str(args.elf)], text=True).strip()
    args.capture.parent.mkdir(parents=True, exist_ok=True)
    report = None
    with tempfile.TemporaryDirectory(prefix='nxrs-compact-upload-', dir='/tmp') as folder:
        directory = Path(folder)
        with tracker.collector(directory, server_class=Collector) as (server, pin), \
                tracker.network(directory, args.network_qemu, server.server_address[1]) as ethernet:
            def scenario(process, modem, gnss, transcript, shift, console_log):
                nonlocal report
                report = qualify(process, modem, gnss, transcript, console_log, ethernet, server,
                                 pin, args.timeout, args.capture)
            tracker.run(args, scenario)
    decoded = subprocess.check_output([str(args.decoder), str(args.elf), str(args.capture)], text=True)
    assert 'collector TLS online' in decoded and 'cellular' in decoded, decoded
    args.capture.with_suffix('.decoded.txt').write_text(decoded)
    args.capture.with_suffix('.results.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report))
    print('PASS: exact-dictionary logs and live summaries across collector and PPP reconnects')


if __name__ == '__main__':
    main()
