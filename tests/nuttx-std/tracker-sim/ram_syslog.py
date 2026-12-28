#!/usr/bin/env python3
"""Qualify the production RAMLOG sink through real tracker PPP/TLS in QEMU."""
import json
import os
from pathlib import Path
import re
import select
import tempfile
import time

NATIVE = b'log witness: BMI270 configured'
STARTUP = b'syslog: RAM log online'
RUST = b'motion-tracker collector TLS online'
MARKERS = (NATIVE, STARTUP, RUST)
TAIL = max(map(len, MARKERS)) - 1


class Witness:
    """Find known markers without joining different sessions or sequence gaps.

    Native overwrite loss is unknown even for consecutive chunk sequences.
    This checks marker delivery, not general completeness of the log stream.
    """
    def __init__(self, reject=False):
        self.reject = reject
        self.tails = {}
        self.seen = {}

    def accept(self, connection, sample):
        assert not self.reject, 'wrong pin let a record reach the collector'
        if sample['kind'] != 'syslog':
            return
        sequence = sample['seq']
        previous, tail = self.tails.get(connection, (None, b''))
        if previous is None or sequence != (previous + 1) % 2**64:
            tail = b''
        data = tail + bytes.fromhex(sample['hex'])
        self.tails[connection] = (sequence, data[-TAIL:])
        self.seen.setdefault(connection, set()).update(m for m in MARKERS if m in data)

    def has(self, connection, *markers):
        return set(markers) <= self.seen.get(connection, set())


def check_console(transcript):
    for marker in MARKERS:
        assert marker not in transcript, f'diagnostic escaped RAMLOG to console: {marker!r}'
    assert not re.search(rb'PANIC|panicked at|Assertion failed', transcript), transcript[-2000:]


def qualify(process, modem, gnss_wire, transcript, log, ethernet, server, pin,
            reject, timeout, capture_path):
    from upload import (CELLULAR_INTERVAL_S, COLLECTOR, REPORT_INTERVAL_MS, TcpStamp,
                        imu_time, is_live, LOG_TAG)
    from sensors import NeoM9n, check_fix, check_live

    stamp = TcpStamp(modem, ethernet, server.server_address[1])
    gnss = NeoM9n(gnss_wire)
    console = process.stdout.fileno()
    lines = bytearray()
    usb = []
    live = {}
    secure = set()
    witness = Witness(reject)
    started = reached_shell = False
    first = None
    before = None
    count = 160 if reject else 200
    start = time.monotonic()
    for wire in (modem, gnss_wire):
        wire.settimeout(1)

    def send(command):
        process.stdin.write(command.encode() + b'\n')
        process.stdin.flush()

    with capture_path.open('w', encoding='utf-8') as capture:
        while time.monotonic() - start < timeout and len(transcript) < 512 * 1024:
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
                        usb.append(json.loads(line))
                        if gnss.rate == 1 and len(usb) % 4 == 1:
                            gnss_wire.sendall(gnss.fix_packet(len(usb) * REPORT_INTERVAL_MS))
                if not started and b'nsh> ' in transcript:
                    send(f'motion_tracker --frames {count} --interval-ms {REPORT_INTERVAL_MS} --stream-usb '
                         f'--cellular-apn nxrs.test --collector {COLLECTOR}:{stamp.port} '
                         f'--collector-pin {pin} --cellular-report-secs {CELLULAR_INTERVAL_S} --collector-log-format protobuf')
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
                if event == 'secure':
                    secure.add(connection)
                elif event == 'partial':
                    assert not reject, 'a wrong pin let partial application bytes reach the collector'
                elif event in ('frame', 'syslog'):
                    raw, sample = value
                    if event == 'syslog':
                        assert raw[0] == LOG_TAG, 'collector received legacy JSON logs in Protobuf mode'
                    capture.write(json.dumps({'connection': connection, 'record': sample}) + '\n')
                    capture.flush()
                    witness.accept(connection, sample)
                    if event == 'frame' and is_live(sample):
                        check_fix(sample)
                        live.setdefault(connection, []).append(sample)
            if first is None and not reject and usb:
                for connection in live:
                    if witness.has(connection, *MARKERS):
                        # Drop the link only after both independent producers
                        # and live sensors have reached the authenticated peer.
                        assert stamp.dials == 2, stamp.commands
                        first = connection
                        before = live[connection][-1]
                        stamp.terminate_link()
                        break
            if re.search(rb'^NXRS_STATUS_\d+\n', transcript, re.M):
                break

    assert b'\nNXRS_STATUS_0\n' in transcript, transcript[-2000:]
    check_console(transcript)
    assert len(usb) == count and gnss.writes == [1, 7], (len(usb), gnss.writes)
    check_live(usb[-1])
    if reject:
        assert len(secure) >= 2 and stamp.dials == 2, (secure, stamp.commands)
        print('PASS: wrong pin rejects all native log chunks and sensor reports')
        return
    assert first is not None, ('missing native/startup/Rust markers', witness.seen)
    recovered = [sample for connection, samples in live.items()
                 if connection != first and witness.has(connection, RUST)
                 for sample in samples]
    assert stamp.terminate_ack and stamp.dials >= 3 and recovered, (stamp.commands, witness.seen)
    assert recovered[-1]['imu1_received_ms'] > before['imu1_received_ms']
    assert recovered[-1]['gnss']['seq'] > before['gnss']['seq']
    assert imu_time(usb[-1]) > before['imu1_received_ms']
    print('PASS: native and Rust RAMLOG markers delivered over TLS, no console leakage; '
          'fresh logs and sensor reports after PPP loss')


def main():
    from upload import collector, network
    from run import parser, run

    cli = parser(__doc__)
    cli.add_argument('--network-qemu', default='qemu-system-xtensa')
    cli.add_argument('--timeout', type=float, default=120)
    cli.set_defaults(shift=5, log=Path('target/tracker-ram-syslog/upload.log'))
    args = cli.parse_args()
    if args.wall_clock:
        args.shift = None
    log = args.log
    for reject in (False, True):
        with tempfile.TemporaryDirectory(prefix='nxrs-ramlog-', dir='/tmp') as folder:
            directory = Path(folder)
            with collector(directory, close_first=False) as (server, pin), network(
                    directory, args.network_qemu, server.server_address[1]) as ethernet:
                selected_pin = 'ab' * 32 if reject else pin
                args.log = log.with_name(f'{log.stem}-bad-pin{log.suffix}') if reject else log

                def scenario(process, modem, gnss, transcript, shift, console_log):
                    qualify(process, modem, gnss, transcript, console_log, ethernet, server,
                            selected_pin, reject, args.timeout,
                            args.log.with_suffix('.collector.ndjson'))

                try:
                    run(args, scenario)
                except Exception:
                    print((directory / 'network.log').read_text())
                    raise


if __name__ == '__main__':
    main()
