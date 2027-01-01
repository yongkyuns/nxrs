"""Keep one authenticated BLE stream open across loss of the tracker's PPP link."""
import argparse
import asyncio
from dataclasses import asdict
import json
from pathlib import Path
import re
import struct
import sys
import tempfile
import time

from bumble.device import Peer
from bumble.gatt import GATT_CLIENT_CHARACTERISTIC_CONFIGURATION_DESCRIPTOR

from dashboard import SecureStream, Stream, connect, pump, run, wait_until, connect_map_export, luminance
from qtest import RamUart
import tile_fixture
from sensors import check_fix, check_imus, check_live, check_no_fix_window
from stack_headroom import STACK_TASKS, check_stack_headroom
from upload import CELLULAR_INTERVAL_S, COLLECTOR, TcpStamp, collector, is_live, network

sys.path.append(str(Path(__file__).resolve().parents[2] / 'host'))
from test_nuttx_memory import HeapRow, parse_meminfo, validate_heap_cycles

RAM_UART_SIZE = 2048
FRAMES = 80
INTERVAL_MS = 500
BLE_READ_TIMEOUT = 5
EXPORT_RECORD_WATCHDOG = 15
MAX_WALL_BLE_GAP = 2.5
TCP_HOLD_MS = 3200
SPACED_NOTIFICATION_LOSSES = 10
EXPORT_SAMPLES_PER_MINUTE = 6_000
RECONNECT_TIMEOUT = 35
HEAP_SAMPLE_COUNT = 5
REQUEST_FIELDS = ('Kmem', 'Umem', 'imu-acquire', 'gnss-acquire', 'fusion-service',
                  'motion_tracker', 'tracker-comms', 'wifi', 'cellular', 'touch',
                  'BT_HCI_Tx', 'BT_Conn_Tx', 'telemetry-store', 'other')
ALLOCATION_FREE_WORKERS = ('imu-acquire', 'gnss-acquire', 'fusion-service', 'touch', 'motion_tracker', 'cellular')
ESTABLISHED_ALLOCATION_FREE_WORKERS = (*ALLOCATION_FREE_WORKERS, 'tracker-comms', 'BT_HCI_Tx', 'BT_Conn_Tx')
HEAP_RESTARTS = 3
COEXIST_STACK_TASKS = {
    **STACK_TASKS, 'Idle_Task': 1, 'hpwork': 1, 'lpwork': 1,
    'tracker_sim_init': 1, 'Stack_Monitor': 1, 'BT_HCI_Tx': 1, 'BT_Conn_Tx': 1,
}
STACK_GUARD_BYTES = 256
STACK_GUARD_ASSERTION = re.compile(
    rb'Assertion failed stack margin overwritten[^\n]+task(?:\(CPU\d+\))?: tracker_sim_init\b')
EXPORT_HEAP_FLOOR = 44 * 1024
# Measured coexistence peaks were 25.3 KiB SRAM and 286.5 KiB PSRAM.
# Reserve small fixed budgets for transient TLS and allocator variation.
# The common communications stack adds 2 KiB in PSRAM after physical profiling.
# The 16 KiB arena for the BLE + collector owner is admitted up front.
HEAP_PEAK_BUDGET = {'Kmem': 28 * 1024, 'Umem': 310 * 1024}
# Largest observed scattered free space while running was 480 B SRAM and
# 17,336 B PSRAM, including dial failures. Bound it independently of the
# exact placement of temporary allocations in a recreated TLS session.
ACTIVE_FRAGMENT_BUDGET = {'Kmem': 1024, 'Umem': 20 * 1024}
# The dual-IMU tracker admission contract reserves a 4.5-second stall
# plus 64 burst records, using the configured source periods. Each BMI270
# adds a reserved 1 Hz temperature record even before a peer requests it.
SOURCE_PERIOD_MS = (10, 10, 500)
TEMPERATURE_PERIOD_MS = 1_000
EXPORT_RETENTION_MS = 4_500
EXPORT_BURST_RECORDS = 64
EXPORT_CAPACITY = sum((EXPORT_RETENTION_MS + period - 1) // period
                      for period in (*SOURCE_PERIOD_MS, SOURCE_PERIOD_MS[2],
                                     TEMPERATURE_PERIOD_MS, TEMPERATURE_PERIOD_MS)) + EXPORT_BURST_RECORDS
CATCH_UP_MS = 2 * INTERVAL_MS
DASHBOARD_GAP_MS = 4_000
EXPORT_FAULTS = (
    (500, 'hold credits'),
    (1_400, 'slow link'),
    (2_500, 'hold individual credits'),
    (2_800, 'spaced losses'),
    (4_100, 'restore link rate'),
    (4_500, 'hold credits'),
    (5_850, 'check recovery'),
)


def export_rates(intervals, elapsed_ms):
    assert all(duration > 0 for duration in elapsed_ms), elapsed_ms
    rates = [samples * 1000 / duration for samples, duration in zip(intervals, elapsed_ms)]
    assert all(92 <= rate <= 108 for rate in rates[:2]) and 1.8 <= rates[2] <= 2.2, rates
    return rates


def export_duration_met(minimum, count, first, latest):
    if min(count[:2]) < minimum or count[2] < minimum // 50:
        return False
    # Require source-clock coverage as well as record counts. A compressed
    # burst cannot stand in for the requested observation window.
    return all(end[1] - start >= minimum * SOURCE_PERIOD_MS[0] - period
               for start, end, period in zip(first, latest, SOURCE_PERIOD_MS))


def check_capture_capacity(high_water, capacity, expected=EXPORT_CAPACITY):
    assert capacity == expected, (capacity, expected)
    assert 0 < high_water < capacity, (high_water, capacity)


def check_export_lag(snapshot, latest, limit_ms=EXPORT_RETENTION_MS):
    # USB reports are independent observations of the production sources.
    # They can be older than an exported record, so only positive lag counts.
    check_live(snapshot)
    lag = [max(0, reading['received_ms'] - sample[1])
           for reading, sample in zip([*snapshot['imu'], snapshot['gnss']], latest, strict=True)]
    assert max(lag) <= limit_ms, f'BLE source lag {lag} ms exceeded {limit_ms} ms'
    return lag


def check_dashboard_gap(start, snapshots, end):
    ticks = [start, *snapshots, end]
    assert all(after >= before for before, after in zip(ticks, ticks[1:])), ticks
    gap = max(after - before for before, after in zip(ticks, ticks[1:]))
    assert gap <= DASHBOARD_GAP_MS, f'dashboard stale for {gap} ms of source time'
    return gap


async def start_stack_monitor(guest):
    offset = len(guest.buffer)
    guest.command('stackmonitor_start')
    await guest.wait_text(b'Stack Monitor: Started:', offset)
    await guest.wait_text(b'\nnsh>', offset)


async def stop_stack_monitor(guest):
    offset = len(guest.buffer)
    guest.command('stackmonitor_stop')
    await guest.wait_text(b'\nnsh>', offset)
    stopped = re.compile(rb'Stack Monitor: Stopped: (\d+)\n')
    await wait_until(lambda: len(stopped.findall(guest.buffer[offset:])) >= 2,
                     'stack monitor stopping')
    pids = stopped.findall(guest.buffer[offset:])
    assert len(pids) == 2 and pids[0] == pids[1], 'stack monitor stop PID mismatch'
    pid = int(pids[0])
    # The daemon prints its final message before returning from its entry
    # point. Wait for the NuttX task to retire before sampling either heap.
    async with asyncio.timeout(5):
        while True:
            offset = len(guest.buffer)
            guest.command(f'test -d /proc/{pid}')
            await guest.wait_text(b'\nnsh>', offset)
            offset = len(guest.buffer)
            guest.command('echo monitor-present:$?')
            await guest.wait_text(b'\nnsh>', offset)
            result = re.search(rb'\nmonitor-present:([01])\n', guest.buffer[offset:])
            assert result, 'stack monitor task check failed'
            if result[1] == b'1':
                return
            await asyncio.sleep(0.05)


async def check_stack_guard(guest, memory):
    base = await memory.word('tracker_console_stack_base')
    # The adjusted stack base follows TLS data; the guard consists of uint32_t words.
    assert base and base % 4 == 0, f'missing or unaligned console stack base: {base:#x}'
    # Xtensa checks the frame-aligned range inside the configured margin.
    last_word = ((base + STACK_GUARD_BYTES) & ~15) - 4
    assert await memory.read_word_at(last_word) == 0xdeadbeef, (
        'console stack margin was already touched before the control')
    offset = len(guest.buffer)
    await memory.write_word_at(last_word, 0)
    guest.command('echo stack-guard-control')
    await wait_until(
        lambda: STACK_GUARD_ASSERTION.search(guest.buffer[offset:]),
        'scheduler guard assertion in the console task')
    print(f'PASS: scheduler asserted after a write inside the {STACK_GUARD_BYTES}-byte stack margin',
          flush=True)


async def authenticated_link(phone, key, *, retain_out_of_order=True):
    connection, rx, tx = await connect(phone, export=True)
    disconnected = asyncio.Event()
    connection.once(connection.EVENT_DISCONNECTION, lambda _: disconnected.set())
    assert await Peer(connection).request_mtu(247) >= 64
    await tx.discover_descriptors()
    ccc = tx.get_descriptor(GATT_CLIENT_CHARACTERISTIC_CONFIGURATION_DESCRIPTOR)
    assert ccc is not None and await ccc.read_value(no_long_read=True) == b'\0\0'
    stream = SecureStream(rx, tx, key, retain_out_of_order=retain_out_of_order)
    await stream.subscribe()
    await asyncio.wait_for(stream.handshake(), 8)
    return connection, stream, disconnected


async def tracker_exit(guest, offset, frames, timeout):
    await guest.wait_text(
        f'{frames} frames, interval={INTERVAL_MS} ms, IMU 1 live, IMU 2 live, GNSS live'.encode(),
        offset, timeout)
    await guest.wait_text(b'\nnsh>', offset)
    exit_offset = len(guest.buffer)
    guest.command('echo coexist-exit:$?')
    await guest.wait_text(b'\ncoexist-exit:0\n', exit_offset)


async def read_heap(guest):
    offset = len(guest.buffer)
    guest.command('cat /proc/meminfo')
    await guest.wait_text(b'\nnsh>', offset)
    return check_heap_rows(parse_meminfo(guest.buffer[offset:].decode(errors='replace')))


def check_heap_rows(rows):
    assert set(rows) == {'Kmem', 'Umem'}, f'expected distinct SRAM and PSRAM heaps: {rows}'
    for name, row in rows.items():
        assert row.used + row.free == row.total, (name, row)
        assert 0 < row.used <= row.maxused <= row.total, (name, row)
        assert 0 < row.maxfree <= row.free, (name, row)
        assert row.nused > 0 and row.nfree >= 0, (name, row)
    return rows


async def read_active_heap(memory):
    request = await memory.word('tracker_heap_ready') + 1
    assert not await memory.word('tracker_heap_error'), 'heap observer failed to schedule'
    await memory.write_word_at(memory.addresses['tracker_heap_request'], request)
    async with asyncio.timeout(5):
        while await memory.word('tracker_heap_ready') != request:
            assert not await memory.word('tracker_heap_error'), 'heap observer failed to schedule'
            await asyncio.sleep(0.05)
    values = struct.unpack('<14I', await memory.read('tracker_heap_rows', 56))
    return check_heap_rows({'Kmem': HeapRow(*values[:7]), 'Umem': HeapRow(*values[7:])})


async def read_published_allocation_requests(memory):
    assert await memory.word('tracker_heap_requests_status') == 1, 'allocation positive control failed'
    values = struct.unpack(f'<{len(REQUEST_FIELDS)}Q',
                           await memory.read('tracker_heap_requests', len(REQUEST_FIELDS) * 8))
    return dict(zip(REQUEST_FIELDS, values, strict=True))


async def read_allocation_requests(memory):
    # The existing low-priority observer publishes both native heap counters
    # and task attribution before acknowledging the sample.
    assert {'tracker_heap_requests', 'tracker_heap_requests_status'} <= memory.addresses.keys(), (
        'diagnostic heap request witness is missing')
    await read_active_heap(memory)
    return await read_published_allocation_requests(memory)


def allocation_delta(before, after, *, zero_workers=()):
    assert set(before) == set(after) == set(REQUEST_FIELDS), 'missing native allocation counts'
    delta = {name: after[name] - before[name] for name in REQUEST_FIELDS}
    assert all(value >= 0 for value in delta.values()), 'allocation counters moved backward'
    violating = {name: delta[name] for name in zero_workers if delta[name]}
    assert not violating, f'native heap requests from allocation-free workers: {violating}'
    return delta


def check_active_heap(rows):
    for name, row in check_heap_rows(rows).items():
        assert row.maxused <= HEAP_PEAK_BUDGET[name], (
            f'{name} historical heap peak {row.maxused} B exceeds {HEAP_PEAK_BUDGET[name]} B budget')
        scattered = row.free - row.maxfree
        assert scattered <= ACTIVE_FRAGMENT_BUDGET[name], (
            f'{name} active scattered free space {scattered} B exceeds {ACTIVE_FRAGMENT_BUDGET[name]} B budget')
    return rows


def validate_active_heaps(warm, checked):
    # Recreated TLS sessions can have different allocation sizes and free-block
    # layouts. Require recovery of live capacity against the warm lifetime and
    # leave exact reclamation to the joined heap checks.
    assert len(warm) == HEAP_SAMPLE_COUNT and checked, 'missing active heap windows'
    for index, window in enumerate(checked, 1):
        assert len(window) == HEAP_SAMPLE_COUNT, f'incomplete active heap window {index}'
        for name in ('Kmem', 'Umem'):
            reference = [check_active_heap(rows)[name] for rows in warm]
            samples = [check_active_heap(rows)[name] for rows in window]
            assert all(row.total == reference[0].total for row in reference + samples), (name, index)
            assert min(row.used for row in samples) <= max(row.maxused for row in reference), (
                f'{name} active cycle {index}: retained heap exceeds warm peak', samples, reference)
            assert min(row.nused for row in samples) <= max(row.nused for row in reference), (
                f'{name} active cycle {index}: used block count regressed outside warm range', samples, reference)


def validate_tracker_heap_cycles(baseline, warm, checked):
    snapshots = [check_heap_rows(rows) for rows in (baseline, warm, *checked)]
    validate_heap_cycles('motion-tracker', snapshots[0], snapshots[1], snapshots[2:])
    for snapshot in snapshots:
        for name, row in snapshot.items():
            assert row.maxused <= HEAP_PEAK_BUDGET[name], (
                f'{name} historical heap peak {row.maxused} B exceeds {HEAP_PEAK_BUDGET[name]} B budget')
    for index, snapshot in enumerate(checked, 1):
        for name, row in snapshot.items():
            assert row.nused == warm[name].nused, f'{name} cycle {index}: retained block count changed'
            assert row.nfree <= warm[name].nfree, f'{name} cycle {index}: free block count increased'
    assert all(snapshot['Umem'].maxfree >= EXPORT_HEAP_FLOOR for snapshot in [warm, *checked]), (
        'largest free block cannot accommodate the next BLE export capture allocation')


class OutageStamp(TcpStamp):
    def __init__(self, modem, ethernet, port):
        super().__init__(modem, ethernet, port)
        self.hold = True
        self.denied = 0
        self.tcp_port = None
        self.hold_tcp = False
        self.held_tcp = None
        self.held_at = None
        self.released_at = None
        self.retransmissions = 0
        self.drop_syn = False
        self.dropped_syn = 0

    def command(self, line):
        if line == b'ATD*99#' and self.terminated and self.hold:
            self.commands.append(line)
            self.dials += 1
            self.denied += 1
            self.wire.sendall(b'\r\nNO CARRIER\r\n')
        else:
            super().command(line)

    def terminate_link(self):
        if self.terminated:
            assert self.terminate_ack and self.ipcp and self.dials > self.lost_dial
            self.terminated = self.terminate_ack = False
        super().terminate_link()

    def ipv4(self, body):
        ip_length = (body[0] & 0xf) * 4
        tcp_length = (body[ip_length + 12] >> 4) * 4
        src, _, sequence = struct.unpack_from('!HHI', body, ip_length)
        if body[ip_length + 13] & 0x12 == 0x02:  # SYN without ACK
            self.tcp_port = src
            if self.drop_syn:
                self.dropped_syn += 1
                return
        if self.hold_tcp and src == self.tcp_port and len(body) > ip_length + tcp_length:
            if self.held_tcp is None:
                self.held_tcp = (sequence, body)
                self.held_at = time.monotonic()
                return
            if sequence == self.held_tcp[0]:
                self.retransmissions += 1
                return
        super().ipv4(body)

    def begin_hold(self):
        assert not self.hold_tcp
        self.held_tcp = self.held_at = self.released_at = None
        self.retransmissions = 0
        self.hold_tcp = True

    def release_tcp(self):
        _, body = self.held_tcp
        self.hold_tcp = False
        self.released_at = time.monotonic()
        super().ipv4(body)


class Scenario:
    def __init__(self, server, pin, ethernet):
        self.server = server
        self.pin = pin
        self.ethernet = ethernet
        self.stamp = None
        self.collector_samples = {}
        self.tls_connections = set()
        self.collector_closures = []
        self.resources = {'active': {}, 'joined': {}, 'stacks': {}}
        self.require_allocations = False

    async def attach(self, memory, modem_reader, modem_writer, receive_hci, tasks):
        host_reader, host_writer = await asyncio.open_connection(sock=self.ethernet)
        self.stamp = OutageStamp(Stream(modem_writer), Stream(host_writer), self.server.server_address[1])
        hci = RamUart(memory, memory.addresses['tracker_hci_buffers'], RAM_UART_SIZE)

        async def receive_ethernet():
            try:
                await pump(host_reader, self.stamp.receive_ethernet)
            finally:
                host_writer.close()
                await host_writer.wait_closed()

        tasks.extend([
            asyncio.create_task(hci.serve(receive_hci)),
            asyncio.create_task(pump(modem_reader, self.stamp.receive)),
            asyncio.create_task(receive_ethernet()),
        ])
        return hci

    def check_collector_frame(self, sample):
        if not is_live(sample):
            return False
        check_fix(sample)
        return True

    def collector_live(self, connection):
        while not self.server.events.empty():
            number, event, value = self.server.events.get_nowait()
            if event == 'secure':
                self.tls_connections.add(number)
            elif event == 'closed':
                self.collector_closures.append((number, value))
            elif event == 'invalid':
                raise AssertionError(f'collector connection {number}: {value}')
            elif event == 'frame' and self.check_collector_frame(value[1]):
                self.collector_samples[number] = value[1]
        return connection in self.tls_connections and connection in self.collector_samples

    async def disconnect_export(self, guest, connection, expected_capacity=EXPORT_CAPACITY):
        after = len(guest.buffer)
        await connection.disconnect()
        metrics = re.compile(rb'motion-tracker BLE export: high_water=(\d+) samples max_service_gap=(\d+) us capacity=(\d+) samples\n')
        await wait_until(lambda: metrics.search(guest.buffer[after:]), 'completed export metrics', timeout=5)
        peak, gap, capacity = map(int, metrics.search(guest.buffer[after:]).groups())
        check_capture_capacity(peak, capacity, expected_capacity)
        print(f'PASS: capture high-water {peak}/{capacity} samples', flush=True)
        print(f'BLE service gap (diagnostic): {gap} us', flush=True)
        return {'high_water': peak, 'capacity': capacity, 'max_service_gap_us': gap}

    async def reject_export(self, phone, key):
        _, rejected, retired = await authenticated_link(phone, key)
        rejected.tls.write(b'!')
        await rejected.flush()
        await asyncio.wait_for(retired.wait(), 5)
        print('PASS: tracker retires the link after an invalid export request', flush=True)

    async def stall_export(self, guest, phone, key):
        _, stream, disconnected = await authenticated_link(phone, key)
        await asyncio.wait_for(stream.sample(), BLE_READ_TIMEOUT)
        await stream.sendall(b'NXRS\x03')
        while isinstance(record := await asyncio.wait_for(stream.export_record(), BLE_READ_TIMEOUT), dict):
            check_live(record)
        # Withhold every cumulative ACK after useful export has started. The
        # radio can still complete ACL packets, but ciphertext cannot retire.
        link = guest.ble_link
        offset = len(guest.buffer)
        started = guest.samples[-1]['imu'][0]['received_ms']
        link.acknowledgements_to_drop = 1_000_000
        peer = asyncio.create_task(stream.idle(EXPORT_RECORD_WATCHDOG))
        try:
            await guest.wait_text(b'BLE notification progress timed out', offset, EXPORT_RECORD_WATCHDOG)
            await asyncio.wait_for(disconnected.wait(), BLE_READ_TIMEOUT)
            assert link.acknowledgements_to_drop < 1_000_000
            elapsed = guest.samples[-1]['imu'][0]['received_ms'] - started
            assert 0 < elapsed <= EXPORT_RETENTION_MS + INTERVAL_MS, elapsed
            metrics = re.compile(rb'motion-tracker BLE export: high_water=(\d+) samples max_service_gap=(\d+) us capacity=(\d+) samples')
            await wait_until(lambda: metrics.search(guest.buffer[offset:]), 'stalled export metrics')
            peak, _, capacity = map(int, metrics.search(guest.buffer[offset:]).groups())
            check_capture_capacity(peak, capacity)
            print(f'PASS: sustained ACK loss retired the link in {elapsed} ms (capture {peak}/{capacity})', flush=True)
        finally:
            peer.cancel()
            await asyncio.gather(peer, return_exceptions=True)
            link.acknowledgements_to_drop = 0

    async def allocation_sample(self, panel, label):
        if not self.require_allocations:
            return None
        values = await read_allocation_requests(panel.memory)
        self.resources.setdefault('allocations', {}).setdefault('snapshots', {})[label] = values
        return values

    def allocation_window(self, label, before, after, *, zero_workers=()):
        if before is None:
            return
        delta = allocation_delta(before, after)
        self.resources.setdefault('allocations', {}).setdefault('windows', {})[label] = delta
        print(f'HEAP requests {label}: {delta}', flush=True)
        if zero_workers:
            allocation_delta(before, after, zero_workers=zero_workers)

    async def heap_window(self, guest, panel, label, samples=HEAP_SAMPLE_COUNT):
        window = self.resources['active'].setdefault(label, [])
        assert not window, f'duplicate heap window {label}'
        for index in range(samples):
            if index:
                floor = guest.samples[-1]['imu'][0]['received_ms'] + INTERVAL_MS
                await wait_until(lambda: guest.samples[-1]['imu'][0]['received_ms'] >= floor,
                                 'source progress between heap observations')
            window.append(await read_active_heap(panel.memory))
            check_active_heap(window[-1])
            if self.require_allocations:
                # The same guest acknowledgement already contains request counters.
                self.resources.setdefault('allocations', {}).setdefault('snapshots', {})[
                    f'{label}-{index}'] = await read_published_allocation_requests(panel.memory)
        if self.require_allocations and samples > 1:
            snapshots = self.resources['allocations']['snapshots']
            self.allocation_window(label, snapshots[f'{label}-0'],
                                   snapshots[f'{label}-{samples - 1}'],
                                   zero_workers=ESTABLISHED_ALLOCATION_FREE_WORKERS)
        for name in ('Kmem', 'Umem'):
            rows = [sample[name] for sample in window]
            print(f'HEAP active {label} {name}: used {min(row.used for row in rows)}–{max(row.used for row in rows)} B, '
                  f'largest free {min(row.maxfree for row in rows)}–{max(row.maxfree for row in rows)} B, '
                  f'historical peak {max(row.maxused for row in rows)} B', flush=True)

    async def joined_heap(self, guest, label):
        rows = await read_heap(guest)
        self.resources['joined'][label] = rows
        for name, row in rows.items():
            print(f'HEAP joined {label} {name}: used {row.used} B, free {row.free} B, '
                  f'largest free {row.maxfree} B, peak {row.maxused} B, blocks {row.nused}/{row.nfree}, '
                  f'free space outside largest block {100 * (row.free - row.maxfree) / row.free:.2f}%', flush=True)
        return rows

    def stack_peaks(self, guest, offset, label):
        self.resources['stacks'][label] = check_stack_headroom(
            bytes(guest.buffer[offset:]), COEXIST_STACK_TASKS)

    async def sample_export(self, guest, panel, phone, key, seconds, reconnects, extended_gnss=False, protobuf=False):
        panel_work = panel.memory.addresses['tracker_panel_work_us']
        await panel.memory.write_word_at(panel_work, 0x7d0)
        busy_before = await panel.memory.word('tracker_panel_busy_rows')

        before = self.collector_samples[1]['imu1_received_ms']
        previous = None
        collector_connection = 1
        for minimum in (100 * seconds, 200):
            if previous is not None:
                await self.stall_export(guest, phone, key)
                await self.reject_export(phone, key)
            connection, stream, disconnected = await authenticated_link(
                phone, key, retain_out_of_order=previous is None)
            latest, collector_connection = await self.export_window(
                guest, panel, stream, minimum, previous, disconnected, collector_connection,
                reconnects if previous is None else 0, 'live', extended_gnss=extended_gnss, protobuf=protobuf)
            await self.disconnect_export(guest, connection)
            previous = latest
        assert guest.gnss.navigation == (500, 1)
        assert self.collector_live(collector_connection)
        assert self.collector_samples[collector_connection]['imu1_received_ms'] > before
        assert len(self.tls_connections) == 1 + reconnects
        assert collector_connection not in {number for number, _ in self.collector_closures}
        assert await panel.memory.word('tracker_panel_busy_rows') > busy_before
        await panel.memory.write_word_at(panel_work, 0)
        print('PASS: full-rate export reconnected with the same pairing key and continuing cellular TLS', flush=True)
        await panel.wait_pixel(275, 33, 0x57f4)
        await panel.tap(275, 20)
        assert await panel.pairing_key() == key
        print('PASS: the tracker offers its pairing code again after disconnect', flush=True)

    async def export_window(self, guest, panel, stream, minimum, previous, disconnected,
                            collector_connection, reconnects, heap_label, *, extended_gnss=False, protobuf=False):
        version = (5 if protobuf else 4 if extended_gnss else 3) if previous is None else 1
        link = guest.ble_link
        if version >= 3:
            capabilities = await asyncio.wait_for(stream.sample(), 5)
            assert capabilities['export_version'] >= (5 if protobuf else 4 if extended_gnss else 2) and all(stream.scales)
            link.notification_rate = 5_500
            assert all(reading['utc_ms'] is not None for reading in
                       [*capabilities['imu'], capabilities['gnss']])
            offsets = {reading['utc_ms'] - reading['received_ms'] for reading in
                       [*capabilities['imu'], capabilities['gnss']]}
            assert len(offsets) == 1
            clock_offset, = offsets
        notifications_before = link.notifications_sent
        bytes_before = link.notification_bytes
        link.notification_max_payload = 0
        request = 0x45 if version == 5 else 0x63 if version == 4 else version
        stream.tls.write(b'NXRS' + bytes([request]))
        fixed_bytes = 0
        wire_bytes = 0
        first = [None] * 3
        latest = [None] * 3
        count = [0] * 3
        started = time.monotonic()
        source_started = guest.samples[-1]['imu'][0]['received_ms']
        dashboard = []
        dashboard_ticks = []
        last_dashboard_sample = None
        max_lag = [0] * 3
        initial_connections = self.tls_connections.copy()
        minutes = minimum // EXPORT_SAMPLES_PER_MINUTE if version >= 3 else 0
        faults = iter(
            (minute * EXPORT_SAMPLES_PER_MINUTE + count, action)
            for minute in range(minutes)
            for count, action in EXPORT_FAULTS
        )
        if not minutes:
            faults = iter(((40, 'drop notifications'),))
        fault = next(faults, None)
        recovery = None
        # The outer scenario timeout bounds host execution. Source progress and
        # retention below establish the workload deadline independently.
        async with asyncio.TaskGroup() as stalls:
            while True:
                if export_duration_met(minimum, count, first, latest) and len(dashboard) >= 2:
                    if not reconnects or (recovery is not None and recovery.done()):
                        break
                    if recovery is None:
                        # Keep reading the same export stream while the modem loses
                        # and restores its link. No new BLE session may hide a gap.
                        assert fault is None, f'export finished before scheduled fault at {fault}'
                        assert self.collector_live(collector_connection)
                        assert self.tls_connections == initial_connections
                        assert collector_connection not in {number for number, _ in self.collector_closures}
                        recovery = stalls.create_task(self.reconnect_export(
                            guest, panel, latest, count, collector_connection, reconnects, heap_label))
                try:
                    record = await asyncio.wait_for(stream.export_record(), timeout=EXPORT_RECORD_WATCHDOG)
                except TimeoutError as error:
                    raise AssertionError(f'BLE export stalled at ciphertext byte {stream.offset}, after {count} samples '
                                         f'and {len(dashboard)} dashboard snapshots. '
                                         f'Last ACK {stream.last_acknowledged}, sent through byte '
                                         f'{link.notification_end}, replayed {link.replayed_bytes} bytes, '
                                         f'{stream.out_of_order} notifications beyond a gap') from error
                assert not disconnected.is_set(), 'unexpected BLE disconnect during export'
                snapshot = guest.samples[-1]
                if all(sample is not None for sample in latest):
                    lag = check_export_lag(snapshot, latest)
                    max_lag = [max(old, current) for old, current in zip(max_lag, lag)]
                if isinstance(record, dict):
                    check_live(record)
                    dashboard.append(time.monotonic())
                    source_tick = snapshot['imu'][0]['received_ms']
                    sample_tick = record['imu'][0]['received_ms']
                    assert last_dashboard_sample is None or sample_tick > last_dashboard_sample
                    assert source_tick - sample_tick <= DASHBOARD_GAP_MS, 'stale dashboard payload'
                    last_dashboard_sample = sample_tick
                    dashboard_ticks.append(source_tick)
                    continue
                record, encoded = record
                wire_bytes += encoded
                for tag, seq, tick, utc, values in record:
                    index = tag - 1
                    fixed_bytes += (65 if version >= 4 else 29) if tag == 3 else 33
                    if tag == 3:
                        lat, lon, _ = values
                        assert abs(lat - 48.1173) < 1e-6 and abs(lon + 11.5166667) < 1e-6
                    else:
                        assert values[0] < 0 if tag == 1 else values[0] > 0
                    if version >= 3:
                        assert utc == tick + clock_offset, (tag, seq, tick, utc, clock_offset)
                    if latest[index] is None:
                        first[index] = tick
                        assert previous is None or seq > previous[index][0], (tag, seq, previous)
                    else:
                        assert seq == latest[index][0] + 1, (tag, seq, latest[index], count)
                        assert tick >= latest[index][1]
                    latest[index] = (seq, tick)
                    count[index] += 1
                if fault is None or count[0] < fault[0]:
                    continue
                _, action = fault
                match action:
                    case 'hold credits' | 'hold individual credits':
                        # Keep consuming packets the controller has already sent.
                        stalls.create_task(self.hold_acl_credits(guest, individual=action == 'hold individual credits'))
                    case 'slow link':
                        link.notification_rate = 4_800
                        link.notifications_to_drop = 2
                        link.acknowledgements_to_drop = 2
                    case 'spaced losses':
                        # A sparse missing ATT notification still consumes airtime.
                        # Later packets and controller completions keep arriving.
                        link.next_spaced_loss = link.notification_end
                        link.spaced_losses_remaining = SPACED_NOTIFICATION_LOSSES
                    case 'restore link rate':
                        link.notification_rate = 5_500
                    case 'check recovery':
                        assert not (link.notifications_to_drop or link.acknowledgements_to_drop
                                    or link.spaced_losses_remaining), 'the test did not inject every scheduled loss'
                        check_export_lag(snapshot, latest, CATCH_UP_MS)
                        print(f'PASS: export caught up after minute {1 + fault[0] // EXPORT_SAMPLES_PER_MINUTE}',
                              flush=True)
                    case 'drop notifications':
                        link.notifications_to_drop = 2
                fault = next(faults, None)
        assert fault is None, f'export finished before scheduled fault at {fault}'
        if recovery is not None:
            collector_connection = recovery.result()
        assert not link.notifications_to_drop and stream.out_of_order > 0
        if version >= 3:
            link.notification_rate = 0
            assert link.paced_notifications > 100
            assert wire_bytes < 0.65 * fixed_bytes, (wire_bytes, fixed_bytes)
            snapshot = guest.samples[-1]
            for reading in [*snapshot['imu'], snapshot['gnss'], self.collector_samples[collector_connection]['gnss']]:
                assert reading['utc_ms'] - reading['received_ms'] == clock_offset
            print('PASS: the 4.8–5.5 kB/s BLE limit retained all samples, with one UTC mapping on BLE, USB and TLS',
                  flush=True)
            print(f'PASS: compact export used {wire_bytes} payload bytes versus {fixed_bytes} fixed bytes',
                  flush=True)
            if minutes:
                print(f'PASS: recovered {minutes * (SPACED_NOTIFICATION_LOSSES + 2)} lost notifications and {minutes * 2} lost '
                      f'acknowledgments, replaying {link.replayed_bytes} ciphertext bytes',
                      flush=True)
        else:
            print('PASS: a receiver that discards out-of-order packets still recovers', flush=True)
        if version >= 4:
            assert stream.position_frames > 0, 'negotiated position stream missing'
        notifications = link.notifications_sent - notifications_before
        ciphertext = link.notification_bytes - bytes_before
        if version >= 3 and guest.controller.le_acl_data_packet_length == 251:
            assert 200 <= link.notification_max_payload <= 240, link.notification_max_payload
        print(f'BLE packing v{version}: {notifications} notifications, {ciphertext} ciphertext bytes, '
              f'{sum(count)} records, {stream.position_frames} position frames, '
              f'max payload {link.notification_max_payload} bytes, '
              f'{202 * notifications / sum(count):.2f} notifications per 202 records', flush=True)
        elapsed = [end[1] - start for end, start in zip(latest, first)]
        rates = export_rates([n - 1 for n in count], elapsed)
        final_lag = check_export_lag(guest.samples[-1], latest, CATCH_UP_MS)
        source_gap = check_dashboard_gap(source_started, dashboard_ticks,
                                         guest.samples[-1]['imu'][0]['received_ms'])
        times = [started, *dashboard, time.monotonic()]
        host_gap = max(end - start for start, end in zip(times, times[1:]))
        print(f'PASS: BLE export counts {count}, rates {[round(rate, 2) for rate in rates]}, '
              f'source spans {elapsed} ms, '
              f'zero sequence gaps and {len(dashboard)} dashboard snapshots with max source gap {source_gap} ms', flush=True)
        print(f'PASS: source lag peak {max_lag} ms (budget {EXPORT_RETENTION_MS} ms), '
              f'final {final_lag} ms (catch-up limit {CATCH_UP_MS} ms)', flush=True)
        print(f'Host timing (diagnostic): {times[-1] - started:.2f}s elapsed, '
              f'dashboard gap {host_gap:.2f}s', flush=True)
        return latest, collector_connection

    async def reconnect_export(self, guest, panel, latest, count, connection, reconnects, heap_label,
                               *, sources=(0, 1, 2), force_dial_timeout=False):
        stamp = self.stamp
        await self.heap_window(guest, panel, f'{heap_label}-before')
        for cycle in range(reconnects):
            assert self.collector_live(connection) and stamp.ipcp and stamp.data_mode
            floor = guest.samples[-1]['imu'][0]['received_ms']
            before = count.copy()
            before_ticks = latest.copy()
            denied = stamp.denied
            dial = stamp.dials
            stamp.hold = True
            stamp.terminate_link()
            # The USB clock supplies a floor independent of the buffered BLE
            # records. A new dial must actually be refused while export advances.
            try:
                await wait_until(
                    lambda: stamp.terminate_ack and stamp.denied > denied
                    and all(latest[index][1] > floor + 1500 for index in sources)
                    and all(count[index] - before[index] >= (150, 150, 3)[index] for index in sources),
                    'fresh full-rate BLE samples while PPP redial is refused', timeout=15)
                await self.heap_window(guest, panel, f'{heap_label}-outage-{cycle + 1}', samples=1)
            finally:
                stamp.hold = False
            offline = [after - start for after, start in zip(count, before)]
            elapsed = [latest[index][1] - before_ticks[index][1] for index in sources]
            assert all(duration > 0 for duration in elapsed)
            rates = [offline[index] * 1000 / duration for index, duration in zip(sources, elapsed)]
            assert all((1.8 <= rate <= 2.2) if index == 2 else (92 <= rate <= 108)
                       for index, rate in zip(sources, rates)), rates
            floor = guest.samples[-1]['imu'][0]['received_ms']

            if cycle == 1 or force_dial_timeout:
                # Exercise retirement of a pending TCP dial as well as loss of
                # an already authenticated TLS connection during this long run.
                offset = len(guest.buffer)
                dropped = stamp.dropped_syn
                stamp.drop_syn = True
                try:
                    await wait_until(lambda: stamp.dropped_syn > dropped
                                     and b'collector TCP: timed out' in guest.buffer[offset:],
                                     'collector dial timeout during full-rate export', timeout=15)
                    await self.heap_window(guest, panel, f'{heap_label}-dial-timeout', samples=1)
                    print('PASS: collector dial timed out during continued BLE export', flush=True)
                finally:
                    stamp.drop_syn = False

            def recovered():
                self.collector_live(connection)  # Drain independent collector events.
                if not (stamp.data_mode and stamp.ipcp and stamp.dials > dial):
                    return None
                return next((number for number, sample in self.collector_samples.items()
                             if number > connection and number in self.tls_connections
                             and sample['imu1_received_ms'] > floor), None)

            await wait_until(recovered, 'fresh collector TLS on redialed PPP', timeout=15)
            connection = recovered()
            assert connection is not None
            floor = self.collector_samples[connection]['imu1_received_ms']
            await wait_until(lambda: all(latest[index][1] > floor for index in sources),
                             'available BLE sources after collector TLS recovery', timeout=5)
            await self.heap_window(guest, panel, f'{heap_label}-recovered-{cycle + 1}')
            print(f'PASS: PPP reconnect {cycle + 1}/{reconnects}, BLE exported {offline} samples '
                  f'at {[round(rate, 2) for rate in rates]} Hz during link loss, '
                  f'fresh collector TLS connection {connection}', flush=True)
        return connection

    async def check_heap_recovery(self, guest, panel, phone, previous_key, timeout):
        await stop_stack_monitor(guest)
        baseline = await self.joined_heap(guest, 'before-restarts')
        snapshots = []
        active = []
        for cycle in range(HEAP_RESTARTS + 1):
            label = f'restart-{cycle}'
            await start_stack_monitor(guest)
            frames = 80
            offset = len(guest.buffer)
            received = len(guest.samples)
            self.collector_live(0)
            prior_connections = self.tls_connections.copy()
            floor = guest.samples[-1]['imu'][0]['received_ms']
            guest.command(
                f'motion_tracker --frames {frames} --interval-ms {INTERVAL_MS} --stream-usb --ble '
                f'--cellular-apn nxrs.test --collector {COLLECTOR}:{self.stamp.port} --collector-pin {self.pin} '
                f'--cellular-report-secs {CELLULAR_INTERVAL_S}')
            await wait_until(lambda: len(guest.samples) > received, 'restarted tracker sensor report')
            key = await panel.pairing_key(previous=previous_key)
            previous_key = key

            def collector_ready():
                self.collector_live(0)
                return next((number for number in self.tls_connections - prior_connections
                             if number in self.collector_samples
                             and self.collector_samples[number]['imu1_received_ms'] > floor), None)

            await wait_until(collector_ready, 'initial collector TLS after tracker restart', timeout=15)
            collector_connection = collector_ready()
            assert collector_connection is not None
            await self.reject_export(phone, key)
            connection, stream, disconnected = await authenticated_link(phone, key)
            _, collector_connection = await self.export_window(
                guest, panel, stream, 200, None, disconnected, collector_connection, 1, label)
            await self.disconnect_export(guest, connection)
            assert self.collector_live(collector_connection)
            assert len(self.tls_connections - prior_connections) == 2
            await tracker_exit(guest, offset, frames, timeout)
            self.stack_peaks(guest, offset, label)
            await stop_stack_monitor(guest)
            snapshots.append(await self.joined_heap(guest, label))
            active.append(self.resources['active'][f'{label}-recovered-1'])

        warm, *checked = snapshots
        validate_tracker_heap_cycles(baseline, warm, checked)
        validate_active_heaps(active[0], active[1:])
        print(f'PASS: {HEAP_RESTARTS} checked complete tracker restart, reconnect and failure cycles '
              'reclaimed both heaps without fragmentation regression', flush=True)

    async def hold_acl_credits(self, guest, individual=False):
        def source_time():
            return guest.samples[-1]['imu'][0].get('received_ms', 0)

        assert self.collector_live(1)
        before = self.collector_samples[1]['imu1_received_ms']
        start = source_time()
        guest.controller.hold_acl_credits()
        try:
            await wait_until(lambda: source_time() - start >= 1_800, 'ACL credit hold')
            assert self.collector_live(1) and self.collector_samples[1]['imu1_received_ms'] > before, (
                'cellular upload made no progress during the BLE credit hold')
        finally:
            withheld = guest.controller.release_acl_credits(individual)
        assert withheld > 0, 'the test did not withhold any controller credits'
        print(f'Withheld {withheld} ACL credits for {source_time() - start} ms guest time '
              f'and returned them in {"individual events" if individual else "one event"}', flush=True)

    async def exercise_tiles(self, guest, panel, phone, args):
        await guest.wait_text(b'nsh>')
        offset = len(guest.buffer)
        guest.command(f'motion_tracker --cellular-apn nxrs.test --map-relay {COLLECTOR}:{self.stamp.port} --map-pin {self.pin}')
        await guest.wait_text(b'direct map relay is unavailable with cellular', offset)
        await guest.wait_text(b'nsh>', offset)
        await start_stack_monitor(guest)
        offset = len(guest.buffer)
        guest.command(
            f'motion_tracker --frames {FRAMES} --interval-ms {INTERVAL_MS} --stream-usb --ble '
            '--cellular-apn nxrs.test')
        key = await panel.pairing_key()
        await guest.wait_text(b"cellular Online", offset)
        connection, stream = await asyncio.wait_for(connect_map_export(phone, key), 8)
        assert stream.windowed_writes and stream.ingress_payload == 239, stream.ingress_payload

        async def consume_during(operation):
            async with asyncio.TaskGroup() as pending:
                operation = pending.create_task(operation)
                while not operation.done():
                    await sample()
            return operation.result()

        async def sample():
            try:
                return await asyncio.wait_for(stream.sample(), 6)
            except TimeoutError as error:
                raise AssertionError(f'no BLE snapshot after {stream.sample_counts} export samples '
                                     f'at ciphertext offset {stream.offset}') from error

        async def select_map():
            await panel.reveal_menu()
            await panel.tap(155, 20)

        map_fix = tile_fixture.tile_center(18, 48.1173, -11.5166667)
        guest.moving_fix = map_fix
        while abs((await sample())['gnss']['lon_deg'] - map_fix['longitude_deg']) >= 1e-6:
            pass
        await consume_during(select_map())
        async with asyncio.timeout(30):
            while 'tile' not in (snapshot := await sample()):
                pass
            zoom, x, y = snapshot['tile']
            assert zoom == 18, snapshot['tile']
            await stream.send_tile(zoom, x, y)
            try:
                await consume_during(panel.wait_pixel(90, 50, 0x001f, timeout=15))
            except ExceptionGroup:
                (await panel.capture()).save(args.log.with_suffix('.png'))
                raise
            # The next tile comes back over BLE while the export is still active.
            before = stream.sample_counts.copy()
            boundary = (x + 1) * 360 / (1 << zoom) - 180
            distance = min(0.0003, (boundary - snapshot['gnss']['lon_deg']) / 2)
            guest.moving_fix = {**map_fix, 'longitude_deg': boundary - distance, 'speed_mps': 15}
            ahead = [zoom, x + 1, y]
            while (await sample()).get('tile') != ahead:
                pass
            # Alternate two palette indexes with the same color. The wire
            # encoder emits full-width rows so this exercises the largest tile.
            pixels = bytes.fromhex('f800f800') + bytes(28) + bytes([0x01]) * (170 * 85)
            start_writes = stream.acknowledged_writes
            start_retries = stream.write_retries
            if args.tile_write_loss:
                # Deliver the first write but drop the next one. The tail
                # must reject the gap, then the replay must skip the first.
                guest.ble_link.drop_ingress_at = (stream.ingress_offset + stream.ingress_payload) & 0xffffffff
            start_tile = time.monotonic()
            transferred = await stream.send_tile(*ahead, pixels=pixels)
            writes = stream.acknowledged_writes - start_writes
            seconds = time.monotonic() - start_tile
            assert transferred == 14_666, transferred
            # TLS adds 29 bytes per 512-byte record in this fixture.
            # Each window has one acknowledged tail.
            record_sizes = [min(512, transferred - offset) + 29
                            for offset in range(0, transferred, 512)]
            payload = stream.ingress_payload
            window = payload * (4 if stream.windowed_writes else 1)
            assert writes == sum((size + window - 1) // window for size in record_sizes), writes
            if args.tile_write_loss:
                assert guest.ble_link.drop_ingress_at is None, 'no ingress write was dropped'
                assert stream.write_retries > start_retries, 'the missing bytes were not replayed'
                print('PASS: dropped ingress write recovered without duplicating TLS bytes', flush=True)
            print(f'Tile transfer: {transferred} bytes in {writes} acknowledged writes '
                  f'with {payload}-byte payloads, {seconds:.3f} s wall time', flush=True)
            before_crossing = await consume_during(panel.wait_pixel(220, 50, 0xf800))
            guest.moving_fix = {**map_fix, 'longitude_deg': boundary + 0.00015, 'speed_mps': 15}
            after_crossing = await consume_during(panel.wait_pixel(160, 50, 0xf800))
            for frame in (before_crossing, after_crossing):
                assert frame.getpixel((160, 123)) == luminance(0xfda6), 'GNSS marker moved off center'
            while min(current - previous for current, previous in zip(stream.sample_counts, before)) < 2:
                await sample()
            assert min(stream.sample_counts[:2]) >= 200 and stream.sample_counts[2] >= 4
            rates = stream.export_rates()
            assert all(92 <= rate <= 108 for rate in rates[:2]) and 1.8 <= rates[2] <= 2.2, rates
        assert self.server.connections == 0, 'tile traffic went to the PPP listener'
        print(f'PASS: BLE map replies with PPP online, tile crossing, export {stream.sample_counts} '
              f'at {[round(rate, 2) for rate in rates]} Hz without gaps', flush=True)
        await connection.disconnect()
        await guest.wait_text(b'nsh>', offset + 8, args.timeout)
        exit_offset = len(guest.buffer)
        guest.command('echo tile-exit:$?')
        await guest.wait_text(b'tile-exit:0', exit_offset)
        check_stack_headroom(bytes(guest.buffer[offset:]))

    async def exercise_source_faults(self, guest, _panel, _phone, args):
        await guest.wait_text(b'nsh>')
        offset = len(guest.buffer)
        frames = 32
        guest.command(f'motion_tracker --frames {frames} --interval-ms {INTERVAL_MS} --stream-usb')

        def all_live():
            if len(guest.samples) < 4:
                return False
            sample = guest.samples[-1]
            return all(source['state'] == 'live' for source in [*sample['imu'], sample['gnss']])

        await wait_until(all_live, 'initial live sensors')
        check_live(guest.samples[-1])
        first_live = len(guest.samples) - 1
        guest.moving_fix = {'valid_fix': False, 'replay': True}
        await wait_until(lambda: len(guest.samples) >= first_live + 9,
                         'valid no-fix reports')
        check_no_fix_window(guest.samples[first_live:])
        guest.moving_fix = {}
        await wait_until(all_live, 'position recovery')
        regained = len(guest.samples)
        guest.publish_fix = False
        await wait_until(lambda: guest.samples[-1]['gnss']['state'] == 'fault',
                         'silent receiver fault', 8)
        first_fault = len(guest.samples) - 1
        await guest.wait_text(b'\nnsh>', offset, args.timeout)
        assert len(guest.samples) == frames
        assert first_fault >= regained
        for sample in guest.samples[first_live:]:
            check_imus(sample)
        assert all(sample['gnss']['state'] == 'fault' for sample in guest.samples[first_fault:])
        assert b'ReportTimeout' in guest.buffer[offset:]
        assert guest.gnss.writes == [1, 7], guest.gnss.writes
        offset = len(guest.buffer)
        guest.command('echo source-fault-exit:$?')
        await guest.wait_text(b'source-fault-exit:1', offset)

        guest.publish_fix = True
        offset = len(guest.buffer)
        guest.command(f'motion_tracker --frames 6 --interval-ms {INTERVAL_MS} --stream-usb')
        await tracker_exit(guest, offset, 6, args.timeout)
        check_live(guest.samples[-1])
        assert guest.gnss.writes == [1, 7, 1, 7], guest.gnss.writes
        print('PASS: valid no-fix recovery, silent UART reported while both IMUs remained live, '
              'and joined tracker restarted with all sources live', flush=True)

    async def exercise(self, guest, panel, phone, args):
        stamp = self.stamp
        await guest.wait_text(b'PASS: TCP interface selection with two live IPv4 routes')
        await guest.wait_text(b'nsh>')
        if args.export:
            await self.joined_heap(guest, 'before-tracker')
            await start_stack_monitor(guest)
        offset = len(guest.buffer)
        frames = 2 * (args.export_seconds + 30 + args.ppp_reconnects * RECONNECT_TIMEOUT) if args.export else FRAMES
        guest.command(
            f'motion_tracker --frames {frames} '
            f'--interval-ms {INTERVAL_MS} --stream-usb --ble '
            f'--cellular-apn nxrs.test --collector {COLLECTOR}:{stamp.port} --collector-pin {self.pin} '
            f'--cellular-report-secs {CELLULAR_INTERVAL_S}')
        key = await panel.pairing_key()
        await wait_until(lambda: self.collector_live(1), 'initial cellular TLS telemetry', 12)
        if args.export:
            try:
                await self.sample_export(guest, panel, phone, key, args.export_seconds, args.ppp_reconnects, args.extended_gnss, args.protobuf)
            finally:
                print(f'Host paced notification scheduling delay (diagnostic): '
                      f'{guest.ble_link.max_notification_delay * 1000:.2f} ms', flush=True)
            if args.expect_display_recovery:
                for marker in (b'NXRS_LCD_INJECT',
                               b'motion-tracker display transfer failed; retrying',
                               b'motion-tracker display recovered'):
                    assert marker in guest.buffer[offset:], marker
                print('PASS: interrupted LCD presentation recovered during BLE export', flush=True)
            await tracker_exit(guest, offset, frames, args.timeout)
            assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
            self.stack_peaks(guest, offset, 'full-rate')
            if args.packing_only:
                return
            if args.ppp_reconnects > 1:
                active = self.resources['active']
                validate_active_heaps(active['live-recovered-1'], [
                    active[f'live-recovered-{cycle}'] for cycle in range(2, args.ppp_reconnects + 1)])
                print(f'PASS: {args.ppp_reconnects - 1} recoveries stayed within warm active heap ranges', flush=True)
            await self.check_heap_recovery(guest, panel, phone, key, args.timeout)
            await panel.memory.write_word_at(panel.memory.addresses['tracker_heap_request'], 0xffffffff)
            assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)
            await check_stack_guard(guest, panel.memory)
            return
        stamp.begin_hold()
        await wait_until(lambda: stamp.held_tcp, 'cellular TLS data to stall before pairing')
        connection, stream, disconnected = await authenticated_link(phone, key)
        capabilities = await asyncio.wait_for(stream.sample(), BLE_READ_TIMEOUT)
        assert capabilities['export_version'] >= 2 and all(stream.scales)
        stream.tls.write(b'NXRS\x03')
        await stream.flush()

        timestamps = []
        arrivals = []
        previous = None

        async def sample():
            nonlocal previous
            reading = await asyncio.wait_for(stream.sample(), BLE_READ_TIMEOUT)
            assert not disconnected.is_set(), 'BLE disconnected during the measurement'
            check_live(reading)
            if previous is not None:
                for current, prior in zip(reading['imu'], previous['imu']):
                    assert current['seq'] > prior['seq'] and current['received_ms'] > prior['received_ms']
            previous = reading
            timestamps.append(reading['imu'][0]['received_ms'])
            arrivals.append(time.monotonic())

        await sample()
        assert stamp.held_at < arrivals[-1] and stamp.released_at is None
        stamp.release_tcp()
        print('PASS: BLE paired and received live telemetry while cellular data was held', flush=True)
        for _ in range(3):
            await sample()
        assert stamp.dials == 2 and stamp.data_mode and stamp.ipcp
        before = len(timestamps)
        outage_offset = len(guest.buffer)
        stamp.terminate_link()
        await guest.wait_text(b'cellular Retrying(LinkLost)', outage_offset)
        lost = timestamps[-1]
        # Exclude a record already buffered by the BLE client at the moment of loss.
        floor = guest.samples[-1]['imu'][0].get('received_ms', lost)
        during = 0
        while during < 4 or not stamp.denied:
            await sample()
            if timestamps[-1] > floor:
                during += 1
            assert not self.collector_live(2), 'collector resumed while the modem still refused calls'
        assert stamp.terminate_ack and during >= 4
        stamp.drop_syn = True
        stamp.hold = False
        tcp_offset = len(guest.buffer)
        while not stamp.dropped_syn:
            await sample()
        blocked_at = len(timestamps)
        counts_before = stream.sample_counts.copy()
        while b'collector TCP: timed out' not in guest.buffer[tcp_offset:]:
            await sample()
            assert len(timestamps) - blocked_at < 10, 'the pending collector dial did not time out'
            assert not self.collector_live(2)
        exported = [after - before for after, before in zip(stream.sample_counts, counts_before)]
        assert min(exported[:2]) >= 150 and exported[2] >= 3, exported
        stamp.drop_syn = False
        print(f'PASS: BLE exported {exported} gap-free samples during the collector dial timeout '
              f'({stamp.dropped_syn} SYN packets dropped)',
              flush=True)

        releasing = len(timestamps)
        while not self.collector_live(2):
            await sample()
            assert len(timestamps) - releasing < 15, 'collector TLS did not recover after redial'
        assert stamp.dials >= 4 and stamp.ipcp and stamp.data_mode
        assert self.collector_samples[2]['imu1_received_ms'] > floor
        await guest.wait_text(b'collector TLS online', outage_offset)
        recovered = len(timestamps)
        stamp.begin_hold()

        def source_time():
            return guest.samples[-1]['imu'][0].get('received_ms', 0)

        async def hold_and_release():
            # Release on the independently observed USB clock. An ACK-blocked
            # BLE task must not be able to end the impairment early.
            await wait_until(lambda: stamp.held_tcp, 'first TLS data to hold')
            deadline = source_time() + TCP_HOLD_MS
            await wait_until(lambda: source_time() >= deadline, 'TCP hold interval')
            release_floor = source_time()
            stamp.release_tcp()
            return release_floor

        async with asyncio.TaskGroup() as group:
            hold = group.create_task(hold_and_release())
            while stamp.released_at is None:
                await sample()
        released = len(timestamps)
        for _ in range(4):
            await sample()
        assert not disconnected.is_set(), 'BLE link did not survive PPP reconnect'
        assert self.collector_live(2)
        assert self.collector_samples[2]['imu1_received_ms'] > hold.result()
        assert stamp.retransmissions > 0, 'NuttX did not retry the held TLS data'
        retry_interval = stamp.released_at - stamp.held_at
        during_retry = sum(stamp.held_at < arrival < stamp.released_at for arrival in arrivals)
        host_gap = max(b - a for a, b in zip(arrivals, arrivals[1:]))
        gaps = [b - a for a, b in zip(timestamps, timestamps[1:])]
        phase_gaps = {
            'before': max(gaps[:before - 1]),
            'offline': max(gaps[before - 1:releasing - 1]),
            'redial and TLS': max(gaps[releasing - 1:recovered], default=0),
            'TCP hold': max(gaps[recovered - 1:released], default=0),
            'after': max(gaps[released:]),
        }
        print(f'BLE IMU-1 timestamp gaps by phase (guest ms): {phase_gaps}', flush=True)
        print(f'TLS data was held for {retry_interval:.3f} host seconds. NuttX retried '
              f'{stamp.retransmissions} times and {during_retry} BLE records arrived.', flush=True)
        if args.wall_clock:
            assert host_gap <= MAX_WALL_BLE_GAP, f'BLE paused for {host_gap:.3f}s during the test'
            assert during_retry > 0, 'BLE did not deliver while the TCP acknowledgment was withheld'
        print(f'PASS: one BLE/TLS session delivered {len(timestamps)} live records '
              f'({before} before loss, {during} while redial was refused, 4 after upload resumed). '
              f'Largest gap {max(gaps)} ms guest time, '
              f'{host_gap:.3f} s between host reads.', flush=True)
        print(f'PASS: TLS upload resumed on the redialed PPP link after {stamp.denied} refused redials',
              flush=True)
        if self.collector_closures:
            print(f'Collector closures {self.collector_closures}', flush=True)

        await connection.disconnect()
        await guest.wait_text(f'{FRAMES} frames, interval={INTERVAL_MS} ms, IMU 1 live, IMU 2 live, GNSS live'.encode(),
                              offset, args.timeout)
        await guest.wait_text(b'nsh>', offset + 8)
        exit_offset = len(guest.buffer)
        guest.command('echo coexist-exit:$?')
        await guest.wait_text(b'coexist-exit:0', exit_offset)
        assert guest.gnss.writes == [1, 7], guest.gnss.writes
        assert not re.search(rb'PANIC|panicked at|Assertion failed', guest.buffer)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    parser.add_argument('--qemu', default='qemu-system-xtensa')
    parser.add_argument('--network-qemu', default='qemu-system-xtensa')
    parser.add_argument('--qemu-data')
    parser.add_argument('--nm', default='xtensa-esp32s3-elf-nm')
    clock = parser.add_mutually_exclusive_group()
    clock.add_argument('--shift', type=int, choices=range(11), help='optional QEMU clock acceleration')
    clock.add_argument('--wall-clock', action='store_true', help='use wall-clock timing (default)')
    scenario_kind = parser.add_mutually_exclusive_group()
    scenario_kind.add_argument('--export', action='store_true', help='qualify authenticated full-rate BLE export')
    parser.add_argument('--export-seconds', type=int, default=60)
    parser.add_argument('--expect-display-recovery', action='store_true',
                        help="require recovery from the fixture's injected LCD transfer error")
    parser.add_argument('--packing-only', action='store_true',
                        help='short export comparison without the complete restart qualification')
    parser.add_argument('--protobuf', action='store_true', help='request version 5 Protobuf sensor batches during --export')
    parser.add_argument('--extended-gnss', action='store_true', help='use extended GNSS and position frames in --export')
    parser.add_argument('--acl-payload', type=int, choices=(27, 251), default=27,
                        help='emulated controller ACL payload length')
    parser.add_argument('--ppp-reconnects', type=int, default=1,
                        help='PPP outages during the same full-rate export (default: one)')
    scenario_kind.add_argument('--tiles', action='store_true', help='verify full-rate export during BLE and PPP tile delivery')
    scenario_kind.add_argument('--source-faults', action='store_true', help='qualify GNSS no-fix, silence and restart')
    parser.add_argument('--tile-write-loss', action='store_true', help='drop one unacknowledged tile write in --tiles')
    parser.add_argument('--timeout', default=100, type=float)
    parser.add_argument('--log', type=Path, default=Path('target/tracker-coexist-sim/coexist.log'))
    args = parser.parse_args()
    if args.protobuf and not args.export:
        parser.error('--protobuf requires --export')
    if args.expect_display_recovery and not args.export:
        parser.error('--expect-display-recovery requires --export')
    if args.extended_gnss and not args.export:
        parser.error('--extended-gnss requires --export')
    if args.tile_write_loss and not args.tiles:
        parser.error('--tile-write-loss requires --tiles')
    if args.packing_only and (not args.export or args.ppp_reconnects != 0 or not 10 <= args.export_seconds < 60):
        parser.error('--packing-only requires --export, 10–59 export seconds and zero PPP reconnects')
    if args.export and not args.packing_only and args.export_seconds < 60:
        parser.error('--export-seconds must be at least 60 for the three credit-stall controls')
    if args.ppp_reconnects < 0:
        parser.error('--ppp-reconnects must be nonnegative')
    args.wall_clock = args.shift is None
    args.log.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='nxrs-coexist-', dir='/tmp') as folder:
        directory = Path(folder)
        with collector(directory, close_first=False, idle_timeout=15) as (server, pin), network(
                directory, args.network_qemu, server.server_address[1]) as ethernet, args.log.open('wb') as log:
            scenario = Scenario(server, pin, ethernet)
            if args.source_faults:
                test = scenario.exercise_source_faults
            elif args.tiles:
                test = scenario.exercise_tiles
            else:
                test = scenario.exercise
            try:
                asyncio.run(run(args, log, test, scenario.attach))
            finally:
                if args.export:
                    args.log.with_suffix('.resources.json').write_text(
                        json.dumps(scenario.resources, default=asdict, indent=2) + '\n')


if __name__ == '__main__':
    main()
