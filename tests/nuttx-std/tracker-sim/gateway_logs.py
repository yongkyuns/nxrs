#!/usr/bin/env python3
"""Exercise unified Protobuf and RAM syslog delivery over authenticated PPP/TLS."""
import hashlib
import os
from pathlib import Path
import re
import select
import struct
import tempfile
import time

from dashboard import decode_protobuf_batch
from ram_syslog import MARKERS, check_console
from run import parser, run
from sensors import NeoM9n
from upload import COLLECTOR, REPORT_INTERVAL_MS, Receive, TcpStamp, collector, network


class LogReceiver(Receive):
    """Independent parser for the common length-framed logging stream."""
    def receive(self, secure, stream, connection):
        while header := stream.read(16):
            if len(header) != 16:
                self.server.events.put((connection, 'partial', len(header)))
                return
            magic, kind, name_len, length, seq = struct.unpack('<4sBBHQ', header)
            assert magic == b'NXL1' and kind in (1, 2)
            assert 16 + name_len + length <= 768
            body = stream.read(name_len + length)
            if len(body) != name_len + length:
                self.server.events.put((connection, 'partial', len(body)))
                return
            name = body[:name_len].decode('ascii')
            if kind == 1:
                assert 0 < name_len <= 63 and re.fullmatch(r'[A-Za-z0-9_.]+', name)
            else:
                assert name_len == 0 and 1 <= length <= 96
            self.server.events.put((connection, 'record', (header + body, kind, seq, name, body[name_len:])))


def qualify(process, modem, gnss_wire, transcript, log, ethernet, server, pin,
            timeout, archive_path, seconds):
    import capture_info_pb2

    stamp = TcpStamp(modem, ethernet, server.server_address[1])
    gnss = NeoM9n(gnss_wire)
    console = process.stdout.fileno()
    lines = bytearray()
    frame_count = seconds * 1000 // REPORT_INTERVAL_MS
    started = reached_shell = False
    usb_count = 0
    next_fix = None
    sequences = {}
    last = {}
    first_times = {}
    counts = {1: 0, 2: 0, 3: 0}
    scales = [None, None]
    syslog = bytearray()
    secure = set()
    lost_link = False
    survived = False
    next_record = 0
    start = time.monotonic()
    for wire in (modem, gnss_wire):
        wire.settimeout(1)

    def send(command):
        process.stdin.write(command.encode() + b'\n')
        process.stdin.flush()

    with archive_path.open('wb') as archive:
        while time.monotonic() - start < timeout and len(transcript) < 1024 * 1024:
            ready, _, _ = select.select((console, modem, gnss_wire, ethernet), (), (), .025)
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
                        usb_count += 1
                        guest_ms = usb_count * REPORT_INTERVAL_MS
                        if gnss.rate == 1:
                            if next_fix is None:
                                next_fix = guest_ms
                            if guest_ms >= next_fix:
                                gnss_wire.sendall(gnss.fix_packet(guest_ms))
                                next_fix += 500
                if not started and b'nsh> ' in transcript:
                    send(f'motion_tracker --frames {frame_count} --interval-ms {REPORT_INTERVAL_MS} --stream-usb '
                         f'--cellular-apn nxrs.test --collector {COLLECTOR}:{stamp.port} '
                         f'--collector-pin {pin} --collector-logs')
                    started = True
                if not reached_shell and started and b'nsh> ' in transcript[transcript.find(b'nsh> ') + 5:]:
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
                if event != 'record':
                    continue
                raw, kind, seq, name, payload = value
                if seq in sequences:
                    assert sequences[seq] == hashlib.sha256(raw).digest(), 'conflicting retry'
                    continue
                assert seq == next_record, ('unified log sequence gap', seq, next_record)
                next_record += 1
                sequences[seq] = hashlib.sha256(raw).digest()
                archive.write(raw)
                if kind == 2:
                    syslog.extend(payload)
                    continue
                if name == 'nxrs.telemetry.v1.CaptureInfo':
                    info = capture_info_pb2.CaptureInfo.FromString(payload)
                    assert info.IsInitialized() and info.gnss_rate_millihertz == 2000
                    for imu in info.imu:
                        assert imu.rate_millihertz == 100000
                        if imu.HasField('accel_scale_bits') and imu.HasField('gyro_scale_bits'):
                            scales[imu.source - 1] = tuple(struct.unpack('<f', struct.pack('<I', n))[0]
                                                          for n in (imu.accel_scale_bits, imu.gyro_scale_bits))
                    continue
                assert name == 'nxrs.telemetry.v1.SensorBatch', name
                for source, sequence, stamp_ms, *_ in decode_protobuf_batch(payload, scales):
                    if source not in counts:
                        continue
                    if source in last:
                        assert sequence == (last[source][0] + 1) & 0xffffffff, (source, last[source], sequence)
                    else:
                        first_times[source] = stamp_ms
                    last[source] = (sequence, stamp_ms)
                    counts[source] += 1
                    survived |= lost_link and len(secure) >= 2
            if not lost_link and min(counts[1], counts[2]) >= 500 and all(marker in syslog for marker in MARKERS):
                stamp.terminate_link()
                lost_link = True
            if re.search(rb'^NXRS_STATUS_\d+\n', transcript, re.M):
                break
    if b'\nNXRS_STATUS_0\n' not in transcript:
        send('cat /dev/kmsg')
        end = time.monotonic() + 3
        while time.monotonic() < end:
            if console in select.select((console,), (), (), .1)[0]:
                chunk = os.read(console, 8192)
                if not chunk:
                    break
                log.write(chunk)
                log.flush()
                transcript.extend(chunk)
        raise AssertionError(transcript[-4000:])
    check_console(transcript)
    assert lost_link and survived and stamp.terminate_ack, (lost_link, survived, stamp.commands)
    assert all(marker in syslog for marker in MARKERS), syslog[-1000:]
    rates = {source: 1000 * (counts[source] - 1) / (last[source][1] - first_times[source])
             for source in counts}
    assert min(counts[1], counts[2]) >= (seconds - 12) * 100, counts
    assert abs(rates[1] - 100) < 0.5 and abs(rates[2] - 100) < 0.5, rates
    assert counts[3] >= (seconds - 12) * 2 and abs(rates[3] - 2) < 0.1, (counts, rates)
    print(f'PASS: unified logs {next_record} frames, sensor counts {counts}, source rates {rates}, '
          'zero sequence gaps through PPP reconnect and native and Rust syslog bytes preserved')


def main():
    cli = parser(__doc__)
    cli.add_argument('--network-qemu', default='qemu-system-xtensa')
    cli.add_argument('--timeout', type=float, default=240)
    cli.add_argument('--seconds', type=int, default=60)
    cli.add_argument('--archive', type=Path, required=True)
    cli.set_defaults(shift=5)
    args = cli.parse_args()
    if args.wall_clock:
        args.shift = None
    with tempfile.TemporaryDirectory(prefix='nxrs-gateway-logs-', dir='/tmp') as folder:
        directory = Path(folder)
        with collector(directory, close_first=False, idle_timeout=10, handler=LogReceiver) as (server, pin), network(
                directory, args.network_qemu, server.server_address[1]) as ethernet:
            def scenario(process, modem, gnss, transcript, shift, console_log):
                qualify(process, modem, gnss, transcript, console_log, ethernet, server, pin,
                        args.timeout, args.archive, args.seconds)
            try:
                run(args, scenario)
            except Exception:
                print((directory / 'network.log').read_text())
                raise


if __name__ == '__main__':
    main()
