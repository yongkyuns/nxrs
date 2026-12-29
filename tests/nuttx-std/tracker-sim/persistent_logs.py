#!/usr/bin/env python3
"""Run the production rotating archive with FAT, full-rate BLE, and PPP loss."""
import argparse
import asyncio
from dataclasses import asdict
import errno
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import struct
import tempfile

import capture_info_pb2
from coexist import (Scenario, authenticated_link, read_active_heap, read_heap,
                     start_stack_monitor, stop_stack_monitor, COEXIST_STACK_TASKS,
                     check_export_lag)
from dashboard import decode_protobuf_batch, run, wait_until
from ram_syslog import MARKERS
from stack_headroom import check_stack_headroom
from upload import COLLECTOR, Receive, collector, network


class ArchiveReceiver(Receive):
    """Validate and sync whole batches before acknowledging their last sequence."""
    def receive(self, secure, stream, connection):
        while header := stream.read(16):
            if len(header) != 16:
                return
            magic, length, last = struct.unpack('<4sIQ', header)
            assert magic == b'NXP1' and 0 < length <= 4080
            body = stream.read(length)
            if len(body) != length:
                return
            records = []
            offset = 0
            while offset < length:
                magic, kind, name_len, size, seq = struct.unpack_from('<4sBBHQ', body, offset)
                end = offset + 16 + name_len + size
                assert magic == b'NXL1' and kind in (1, 2) and end <= length
                assert end - offset <= 768
                name = body[offset + 16:offset + 16 + name_len].decode('ascii')
                assert (kind == 1 and 0 < name_len <= 63) or (kind == 2 and name_len == 0 and 0 < size <= 96)
                assert not records or seq == records[-1][0] + 1
                records.append((seq, name, body[offset + 16 + name_len:end]))
                offset = end
            assert records and records[-1][0] == last
            with self.server.lock:
                with self.server.archive.open('ab') as file:
                    file.write(body)
                    file.flush()
                    os.fsync(file.fileno())
                self.server.events.put((connection, 'batch', (hashlib.sha256(body).digest(), records)))
                # Persist the first batch, then lose its acknowledgment.
                if connection == 1:
                    secure.shutdown(socket.SHUT_RDWR)
                    return
                secure.sendall(struct.pack('<4sQ', b'NXA1', last))


async def format_archive(guest, reserve=False):
    await guest.wait_text(b'PASS: TCP interface selection with two live IPv4 routes')
    await guest.wait_text(b'nsh>')
    commands = ['mkfatfs -F 12 /dev/ram7', 'mount -t vfat /dev/ram7 /mnt']
    if reserve:
        commands.append('dd if=/dev/zero of=/mnt/KEEP.BIN bs=512 count=256')
    for command in commands:
        offset = len(guest.buffer)
        guest.command(command)
        await guest.wait_text(b'\nnsh>', offset)
        assert b'failed' not in guest.buffer[offset:], guest.buffer[offset:]


async def archive_exit(guest, offset, timeout):
    # This profile routes diagnostics to RAM syslog instead of the console.
    await guest.wait_text(b'\nnsh>', offset, timeout)
    offset = len(guest.buffer)
    guest.command('echo archive-exit:$?')
    await guest.wait_text(b'\narchive-exit:0\n', offset)


async def read_ramlog(memory, size, since=0):
    # Read the pinned NuttX RAMLOG header and circular bytes without opening
    # another reader while the archive owns the native log stream.
    raw = await memory.read('g_sysbuffer', size)
    magic, head = struct.unpack_from('<II', raw)
    assert magic == 0x12345678 and head >= since, (magic, head, since)
    ring = raw[8:]
    start = max(since, head - len(ring))
    count = head - start
    offset = start % len(ring)
    return head, (ring + ring)[offset:offset + count]


class Persistent(Scenario):
    @staticmethod
    async def segments(guest, tail_bytes=0):
        offset = len(guest.buffer)
        guest.command('ls -l /mnt/NXRSLOG/SEGMENTS/00/00/00')
        await guest.wait_text(b'\nnsh>', offset)
        listing = guest.buffer[offset:]
        files = {name: int(size) for size, name in re.findall(
            rb'(?m)^.*?\b(\d+)\s+(?:[^\n]*\s)?([0-9A-F]{2}\.NXL)\s*$', listing)}
        assert len(files) >= 3 and all(0 < size <= 64 * 1024 + tail_bytes for size in files.values()), listing
        return files

    async def exercise(self, guest, panel, phone, args):
        await format_archive(guest, reserve=True)
        joined_before = await read_heap(guest)
        await start_stack_monitor(guest)
        offset = len(guest.buffer)
        frames = (args.seconds + 30) * 2
        guest.command(f'motion_tracker --frames {frames} --interval-ms 500 --stream-usb --ble '
                      f'--cellular-apn nxrs.test --collector {COLLECTOR}:{self.stamp.port} --collector-pin {self.pin} '
                      '--collector-logs --log-dir /mnt/NXRSLOG --log-segment-kib 64')
        key = await panel.pairing_key()
        connection, stream, disconnected = await authenticated_link(phone, key)
        capability = await asyncio.wait_for(stream.sample(), 5)
        assert capability['export_version'] >= 5 and all(stream.scales)
        guest.ble_link.notification_rate = 5500
        stream.tls.write(b'NXRS\x45')
        latest = -1
        seen = {}
        scales = [None, None]
        archive_counts = [0, 0, 0]
        sequences = [None, None, None]
        first_times = [None, None, None]
        last_times = [None, None, None]
        info_records = 0
        syslog = bytearray()
        lost_receipt = None
        duplicate = False
        outage = False
        recovered = False
        heap = []
        heap_next = 1000
        panel_before = await panel.memory.word('tracker_frame_sequence')
        while min(stream.sample_counts[:2]) < args.seconds * 100 or not recovered:
            record = await asyncio.wait_for(stream.export_record(), 15)
            assert not disconnected.is_set(), 'BLE disconnected during archive replay'
            if isinstance(record, tuple):
                stream.count_export(record)
            while not self.server.events.empty():
                number, event, value = self.server.events.get_nowait()
                assert event != 'invalid', value
                if event != 'batch':
                    continue
                digest, records = value
                if number == 1:
                    lost_receipt = digest
                elif digest == lost_receipt:
                    duplicate = True
                for seq, name, payload in records:
                    if seq in seen:
                        assert seen[seq] == (name, payload), 'replayed sequence changed'
                        continue
                    assert seq == latest + 1, (latest, seq)
                    seen[seq] = (name, payload)
                    latest = seq
                    if not name:
                        syslog.extend(payload)
                    elif name.endswith('.CaptureInfo'):
                        info_records += 1
                        info = capture_info_pb2.CaptureInfo.FromString(payload)
                        assert info.IsInitialized() and info.gnss_rate_millihertz == 2000
                        for imu in info.imu:
                            scales[imu.source - 1] = tuple(struct.unpack('<f', struct.pack('<I', bits))[0]
                                                         for bits in (imu.accel_scale_bits, imu.gyro_scale_bits))
                    elif name.endswith('.SensorBatch'):
                        for source, seq, stamp, _, _ in decode_protobuf_batch(payload, scales):
                            i = source - 1
                            assert sequences[i] is None or seq == (sequences[i] + 1) & 0xffffffff
                            sequences[i] = seq
                            archive_counts[i] += 1
                            first_times[i] = stamp if first_times[i] is None else first_times[i]
                            last_times[i] = stamp
                            recovered |= outage and number >= 3
                    else:
                        raise AssertionError(name)
            if not outage and duplicate and min(archive_counts[:2]) >= 1000:
                self.stamp.terminate_link()
                outage = True
            if outage and self.stamp.denied:
                self.stamp.hold = False
            if min(stream.sample_counts[:2]) >= heap_next:
                assert all(stream.sample_ticks)
                check_export_lag(guest.samples[-1], list(zip(stream.sample_sequences, (ticks[1] for ticks in stream.sample_ticks))))
                heap.append(await read_active_heap(panel.memory))
                for name, peak, scattered in (('Kmem', 32 * 1024, 4 * 1024), ('Umem', 384 * 1024, 32 * 1024)):
                    row = heap[-1][name]
                    assert row.maxused <= peak and row.free - row.maxfree <= scattered, (name, row)
                print(f'Active {stream.sample_counts}, archive {archive_counts}, connections {self.server.connections}, heap {heap[-1]}', flush=True)
                heap_next += 1000
        assert duplicate and outage and recovered and self.stamp.terminate_ack and self.stamp.dials >= 3
        assert await panel.memory.word('tracker_frame_sequence') > panel_before
        rates = stream.export_rates()
        archive_rates = [(count - 1) * 1000 / (last - first) for count, first, last in
                         zip(archive_counts, first_times, last_times)]
        for values in (rates, archive_rates):
            assert all(92 <= rate <= 108 for rate in values[:2]) and 1.8 <= values[2] <= 2.2, values
        assert min(archive_counts[:2]) >= (args.seconds - 5) * 100, archive_counts
        assert info_records >= 2, info_records
        assert all(marker in syslog for marker in MARKERS), syslog[-1000:]
        print(f'PASS: BLE {stream.sample_counts} at {rates} Hz; archive {archive_counts} at {archive_rates} Hz, '
              'zero sample gaps, lost receipt replayed, PPP recovered', flush=True)
        await connection.disconnect()
        await archive_exit(guest, offset, args.timeout)
        assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
        list_offset = len(guest.buffer)
        guest.command('ls -l /mnt/NXRSLOG')
        await guest.wait_text(b'\nnsh>', list_offset)
        listing = guest.buffer[list_offset:]
        assert b'INDEX0.BIN' in listing and b'INDEX1.BIN' in listing, listing
        segments = await self.segments(guest)
        assert b'00.NXL' not in segments, 'oldest segment was not retired under capacity pressure'
        print('PASS: rotation on production FAT:', segments, flush=True)
        list_offset = len(guest.buffer)
        guest.command('ls -l /mnt')
        await guest.wait_text(b'\nnsh>', list_offset)
        assert re.search(rb'\b131072\s+KEEP\.BIN', guest.buffer[list_offset:]), guest.buffer[list_offset:]
        peaks = check_stack_headroom(bytes(guest.buffer[offset:]), {**COEXIST_STACK_TASKS, 'telemetry-store': 1})
        await stop_stack_monitor(guest)
        joined_after = await read_heap(guest)
        for name, allowed in (('Kmem', 2 * 1024), ('Umem', 8 * 1024)):
            assert joined_after[name].used <= joined_before[name].used + allowed, (joined_before, joined_after)
        # Interrupt the final record on native FAT, then reopen the same
        # mounted volume. Recovery must truncate the tail and append safely.
        newest = max(segments)
        offset = len(guest.buffer)
        guest.command(f'echo -n NXL >> /mnt/NXRSLOG/SEGMENTS/00/00/00/{newest.decode()}')
        await guest.wait_text(b'\nnsh>', offset)
        torn = await self.segments(guest, 3)
        assert torn[newest] == segments[newest] + 3, (segments, torn)
        offset = len(guest.buffer)
        guest.command('motion_tracker --frames 12 --interval-ms 500 --stream-usb '
                      '--log-dir /mnt/NXRSLOG --log-segment-kib 64')
        await guest.wait_text(b'\nnsh>', offset, args.timeout)
        exit_offset = len(guest.buffer)
        guest.command('echo archive-restart:$?')
        await guest.wait_text(b'\narchive-restart:0\n', exit_offset)
        reopened = await self.segments(guest)
        assert max(reopened) > newest or reopened[newest] > segments[newest], (segments, reopened)
        print('PASS: recording resumed after restart:', reopened, flush=True)
        free_offset = len(guest.buffer)
        guest.command('df')
        await guest.wait_text(b'\nnsh>', free_offset)
        free = re.search(rb'(?m)^\s*(\d+)\s+\d+\s+\d+\s+(\d+)\s+/mnt\s*$', guest.buffer[free_offset:])
        assert free and int(free[1]) * int(free[2]) >= 64 * 1024, guest.buffer[free_offset:]
        restart_heap = await read_heap(guest)
        for name, allowed in (('Kmem', 2 * 1024), ('Umem', 8 * 1024)):
            assert restart_heap[name].used <= joined_before[name].used + allowed, (joined_before, restart_heap)
            assert restart_heap[name].used <= joined_after[name].used + 512, (joined_after, restart_heap)
        resources = {'active': heap, 'before': joined_before, 'after': joined_after,
                     'after_restart': restart_heap, 'stacks': peaks}
        args.log.with_suffix('.resources.json').write_text(json.dumps(resources, default=asdict, indent=2) + '\n')


class StorageFault(Scenario):
    async def exercise(self, guest, panel, phone, args):
        await format_archive(guest)
        memory = panel.memory
        config = args.image.with_name('.config').read_text()
        ramlog_size = int(re.search(r'^CONFIG_RAMLOG_BUFSIZE=(\d+)$', config, re.M)[1])
        log_error = b'motion-tracker persistent log stopped:'
        before = await memory.word('tracker_archive_written_sectors')
        offset = len(guest.buffer)
        frames = 60
        guest.command(f'motion_tracker --frames {frames} --interval-ms 500 --stream-usb --ble '
                      f'--cellular-apn nxrs.test --collector {COLLECTOR}:{self.stamp.port} '
                      f'--collector-pin {self.pin} --cellular-report-secs 1 '
                      '--log-dir /mnt/NXRSLOG --log-segment-kib 64')
        key = await panel.pairing_key()
        connection, stream, disconnected = await authenticated_link(phone, key)
        capability = await asyncio.wait_for(stream.sample(), 5)
        assert capability['export_version'] >= 5 and all(stream.scales)
        guest.ble_link.notification_rate = 5500
        stream.tls.write(b'NXRS\x45')

        async def sample():
            record = await asyncio.wait_for(stream.export_record(), 5)
            assert not disconnected.is_set(), 'BLE disconnected during storage fault'
            if isinstance(record, tuple):
                stream.count_export(record)
            self.collector_live(1)

        # Establish all four active paths before rejecting actual FAT writes.
        async with asyncio.timeout(12):
            while (min(stream.sample_counts[:2]) < 300 or not self.collector_live(1)
                   or await memory.word('tracker_archive_written_sectors') <= before):
                await sample()
        before_fault = stream.sample_counts.copy()
        panel_before = await memory.word('tracker_frame_sequence')
        collector_before = self.collector_samples[1]['imu1_received_ms']
        log_before, _ = await read_ramlog(memory, ramlog_size)
        error = errno.EIO if args.storage_fault == 'io' else errno.ENOSPC
        await memory.write_word_at(memory.addresses['tracker_archive_write_error'], error)
        reported = False
        async with asyncio.timeout(10):
            while not await memory.word('tracker_archive_rejected_writes'):
                await sample()
            while (not reported
                   or min(a - b for a, b in zip(stream.sample_counts[:2], before_fault[:2])) < 600
                   or stream.sample_counts[2] - before_fault[2] < 12
                   or self.collector_samples[1]['imu1_received_ms'] < collector_before + 5000):
                await sample()
                if not reported:
                    _, logs = await read_ramlog(memory, ramlog_size, log_before)
                    reported = log_error in logs
                    if reported:
                        print(logs[logs.index(log_error):].splitlines()[0].decode(errors='replace'), flush=True)
        assert await memory.word('tracker_frame_sequence') > panel_before
        assert self.stamp.ipcp and self.stamp.data_mode
        assert self.tls_connections == {1} and not self.collector_closures
        rates = stream.export_rates()
        assert all(92 <= rate <= 108 for rate in rates[:2]) and 1.8 <= rates[2] <= 2.2, rates
        assert stream.max_batch_gap <= 2.5, stream.max_batch_gap
        rejected = await memory.word('tracker_archive_rejected_writes')
        print(f'{args.storage_fault}: rejected {rejected} native writes, '
              f'BLE {stream.sample_counts} at {rates} Hz; display and cellular progressed', flush=True)
        await connection.disconnect()
        await archive_exit(guest, offset, 45)
        assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
        offset = len(guest.buffer)
        guest.command('cat /dev/kmsg')
        await guest.wait_text(f'{frames} frames, interval=500 ms, IMU 1 live, IMU 2 live, GNSS live'.encode(), offset)
        await guest.wait_text(b'\nnsh>', offset)
        print(f'PASS: {args.storage_fault} rejected {rejected} native writes; '
              f'BLE {stream.sample_counts} at {rates} Hz, display and cellular TLS continued', flush=True)

        # The production owner is retired after a failed filesystem operation.
        # Restore the device and start the existing app again on the same disk.
        await memory.write_word_at(memory.addresses['tracker_archive_write_error'], 0)
        before = await memory.word('tracker_archive_written_sectors')
        log_before, _ = await read_ramlog(memory, ramlog_size)
        reports_before = len(guest.samples)
        offset = len(guest.buffer)
        guest.command('motion_tracker --frames 12 --interval-ms 500 --stream-usb '
                      '--log-dir /mnt/NXRSLOG --log-segment-kib 64')
        await archive_exit(guest, offset, 15)
        assert len(guest.samples) > reports_before
        assert all(reading['state'] == 'live' for reading in [*guest.samples[-1]['imu'], guest.samples[-1]['gnss']])
        assert await memory.word('tracker_archive_written_sectors') > before
        _, logs = await read_ramlog(memory, ramlog_size, log_before)
        assert b'motion-tracker persistent log rotated records=' in logs, logs
        assert log_error not in logs, logs
        print('PASS: archive reopened and committed after restoring the block device', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    parser.add_argument('--seconds', type=int, default=60)
    parser.add_argument('--timeout', type=float, default=240)
    parser.add_argument('--storage-fault', choices=('io', 'full'),
                        help='Reject native FAT writes with EIO or ENOSPC during live export')
    parser.add_argument('--log', type=Path, required=True)
    args = parser.parse_args()
    args.wall_clock = True
    if args.storage_fault:
        args.memory_symbols = ('g_sysbuffer',)
    with tempfile.TemporaryDirectory(prefix='nxrs-persistent-', dir='/tmp') as folder:
        directory = Path(folder)
        handler = Receive if args.storage_fault else ArchiveReceiver
        with collector(directory, close_first=False, idle_timeout=15, handler=handler) as (server, pin), network(
                directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
            server.archive = args.log.with_suffix('.nxl')
            server.archive.write_bytes(b'')
            scenario = (StorageFault if args.storage_fault else Persistent)(server, pin, ethernet)
            asyncio.run(run(args, log, scenario.exercise, scenario.attach))


if __name__ == '__main__':
    main()
