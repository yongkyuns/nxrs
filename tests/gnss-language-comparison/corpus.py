#!/usr/bin/env python3
"""Independent byte corpus/oracle inputs; no firmware algorithm is imported."""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import struct
import zlib

HERE = Path(__file__).resolve().parent
INF = 0xffffffff
FORMAT = b'MGA1'
UTC = int(dt.datetime(2026, 11, 29, 12, 34, 56, 123000,
                      tzinfo=dt.timezone.utc).timestamp() * 1000)
OK, INVALID, UNSUPPORTED, EXPIRED, UNAVAILABLE, IO, CANCELLED, TIMEOUT, NOMEM, BASELINE = range(10)
INPUT_DEFAULTS = dict(product=0, horizon=0, max_bytes=65536, acquisition=0,
                      busy_polls=0, cancel_after_tx=INF, cache_fault=0,
                      fail_allocation=0, fresh_error_ms=10, fresh_utc_ms=UTC,
                      fresh_observed_us=1000000)
FAULT_DEFAULTS = dict(tick_us=1000, source_chunk=4096, request_chunk=4096,
                      uart_chunk=4096, read_block_every=0, read_intr_every=0,
                      request_block_every=0, request_intr_every=0,
                      uart_block_every=0, uart_intr_every=0, flush_blocks=0,
                      source_fail_after=INF, source_stall_after=INF,
                      uart_fail_after=INF, uart_stall_after=INF,
                      uart_zero_after=INF, clock_jump_after_tx=INF,
                      clock_jump_us=0)


def ubx(message, payload, cls=0x13):
    core = bytes((cls, message)) + struct.pack('<H', len(payload)) + payload
    a = b = 0
    for value in core:
        a = (a + value) & 255
        b = (b + a) & 255
    return b'\xb5\x62' + core + bytes((a, b))


def gps(kind, sv=1):
    sizes = {1: 68, 2: 36, 4: 40, 5: 20, 6: 16}
    p = bytearray((i * 17 + sv * 13) & 255 for i in range(sizes[kind]))
    p[0:4] = bytes((kind, 0, sv, 0))
    return ubx(0, p)


def ano(day, sv=1, month=11, year=26):
    p = bytearray((i * 19 + sv * 7) & 255 for i in range(76))
    p[:8] = bytes((0, 0, sv, 0, year, month, day, 0))
    return ubx(0x20, p)


def stored_ini():
    p = bytearray(24)
    p[0] = 0x10
    p[3] = 0x80
    struct.pack_into('<H', p, 4, 2021)
    p[6:11] = bytes((1, 31, 18, 34, 26))
    struct.pack_into('<I', p, 12, 551000000)
    return ubx(0x40, p)


def expand(segments):
    return b''.join(value * repeat for value, repeat in segments)


def parts(data):
    return [(bytes(data), 1)] if data else []


def response(body, product=0, utc=UTC, error_ms=10, status=0, fmt=FORMAT, length=None):
    n = len(body) if length is None else length
    return b'NXA1' + bytes((status,)) + fmt + bytes((product,)) + struct.pack('>qII', utc, error_ms, n)


def cache_header(body, product=1, fmt=FORMAT):
    prefix = b'NXAC\x01' + fmt + bytes((product,)) + struct.pack('>I', len(body))
    return prefix + struct.pack('>I', zlib.crc32(prefix + body))


def request(case):
    p = case['input']
    return b'NXA1' + case['format'] + bytes((p['product'], p['horizon'])) + p['max_bytes'].to_bytes(3, 'big')


def mutate_frame(frame, offset, value):
    p = bytearray(frame[6:-2])
    p[offset] = value
    return ubx(frame[3], p, frame[2])


def cases():
    out = []
    ini = stored_ini()
    live_records = [gps(1, 1), gps(2, 1), gps(4), gps(5), gps(6)]
    live = ini + b''.join(live_records)
    predicted = ini + ano(29, 1) + ano(30, 1) + gps(2, 1)
    old_body = ano(28, 1)
    old_cache = cache_header(old_body) + old_body

    def add(name, body=live, *, source=None, initial_cache=None, temporary=None,
            selected=None, result=OK, quarantine=0, allocation=1, tx_limit=None,
            request_expected=True, saved=False, fmt=FORMAT, **kwargs):
        inp = dict(INPUT_DEFAULTS)
        fault = dict(FAULT_DEFAULTS)
        for key, value in kwargs.items():
            if key in inp:
                inp[key] = value
            elif key in fault:
                fault[key] = value
            else:
                raise ValueError('unknown corpus field ' + key)
        if inp['product'] == 1 and 'horizon' not in kwargs:
            inp['horizon'] = 7
        body_parts = body if isinstance(body, list) else parts(body)
        data = expand(body_parts)
        if source is None:
            source = [(response(data, inp['product']), 1)] + body_parts
        elif isinstance(source, bytes):
            source = parts(source)
        initial = initial_cache or []
        if isinstance(initial, bytes):
            initial = parts(initial)
        temp = temporary or []
        if isinstance(temp, bytes):
            temp = parts(temp)
        if selected is None:
            selected = live_records if inp['product'] == 0 else [ano(29, 1), gps(2, 1)]
        item = dict(name=name, input=dict(id=len(out), **inp), fault=fault,
                    format=fmt, body=data, source=source, cache=initial, temporary=temp,
                    expected=dict(result=result, quarantine=quarantine, allocation=allocation,
                                  tx_limit=tx_limit, request=request_expected, saved=saved,
                                  selected=b''.join(selected)))
        out.append(item)
        return item

    add('live_all_record_types')
    historical = HERE.parents[1] / 'driver/ubx/src/tests/fixtures/pyubx2-gps-20210201.ubx'
    if not historical.is_file():
        historical = HERE / 'historical.ubx'  # Local read-only staging only.
    history = historical.read_bytes()
    assert hashlib.sha256(history).hexdigest() == 'ed18c9c3986acb67fdfa87e71ed5ae6c67bb34367c09da0dd3340047cdf6d629'
    add('historical_live_10sv', history, selected=[history[32:]])
    add('fragmented_all_operations', source_chunk=7, request_chunk=2, uart_chunk=3,
        read_block_every=3, read_intr_every=5, request_block_every=2,
        request_intr_every=3, uart_block_every=4, uart_intr_every=7, flush_blocks=2)
    add('single_byte_stream', source_chunk=1, request_chunk=1, uart_chunk=1)
    add('busy_retains_payload', busy_polls=4)
    add('predicted_save', predicted, product=1, acquisition=1, saved=True)
    add('predicted_save_orphan', predicted, product=1, acquisition=1,
        temporary=b'interrupted old temp', initial_cache=old_cache, saved=True)
    add('predicted_save_sync_failure', predicted, product=1, acquisition=1,
        cache_fault=1, initial_cache=old_cache)
    add('predicted_save_rename_failure', predicted, product=1, acquisition=1,
        cache_fault=2, initial_cache=old_cache)
    pred_cache = cache_header(predicted) + predicted
    add('predicted_cache_today', predicted, product=1, acquisition=2,
        source=b'', initial_cache=pred_cache, request_expected=False)
    add('predicted_cache_next_day', predicted, product=1, acquisition=2,
        source=b'', initial_cache=pred_cache, fresh_utc_ms=UTC+86400000,
        request_expected=False, selected=[ano(30, 1), gps(2, 1)])
    many = ini + b''.join(ano(day, sv) for day in (28, 29, 30) for sv in range(1, 33))
    add('predicted_32sv', many, product=1, selected=[ano(29, sv) for sv in range(1, 33)])
    max_parts = [(ano(29), 1), (gps(2), 1), (ini, 2044)]
    assert len(expand(max_parts)) == 65536
    add('maximum_64k_download', max_parts, product=1, selected=[ano(29), gps(2)])
    maximum = expand(max_parts)
    add('maximum_64k_cache', max_parts, product=1, acquisition=2, source=b'',
        initial_cache=[(cache_header(maximum), 1)]+max_parts,
        request_expected=False, selected=[ano(29), gps(2)])

    header = response(live)
    for name, changed in (
        ('bad_envelope_magic', b'BAD!' + header[4:]),
        ('wrong_format_echo', header[:5]+b'XXXX'+header[9:]),
        ('wrong_product_echo', header[:9]+b'\x01'+header[10:]),
        ('zero_length', response(live, length=0)),
        ('oversize_length', response(live, length=65537)),
        ('maximum_u32_length', response(live, length=INF)),
        ('unavailable_with_nonzero_fields', response(live, status=1)),
    ):
        add(name, source=changed+live, result=INVALID, allocation=0, tx_limit=0)
    add('source_unavailable', source=response(b'', status=1, utc=0, error_ms=0),
        result=UNAVAILABLE, allocation=0, tx_limit=0)
    add('bad_request_horizon', horizon=1, result=INVALID, allocation=0,
        request_expected=False, tx_limit=0)
    add('bad_request_zero_cap', max_bytes=0, result=INVALID, allocation=0,
        request_expected=False, tx_limit=0)
    add('truncated_header', source=header[:25], result=IO, allocation=0, tx_limit=0)
    add('truncated_body', source=header+live[:-1], result=IO, tx_limit=0)
    add('source_loss_after_allocation', source_fail_after=31, result=IO, tx_limit=0)
    add('source_deadline', source_stall_after=0, tick_us=1000000,
        result=TIMEOUT, allocation=0, tx_limit=0)
    add('download_allocation_failure', fail_allocation=1, result=NOMEM,
        allocation=0, tx_limit=0)
    add('cache_allocation_failure', predicted, product=1, acquisition=2,
        source=b'', initial_cache=pred_cache, fail_allocation=1, result=NOMEM,
        allocation=0, request_expected=False, tx_limit=0)
    add('cache_live_forbidden', acquisition=2, source=b'', result=INVALID,
        allocation=0, request_expected=False, tx_limit=0)

    bad_checksum = bytearray(live); bad_checksum[-1] ^= 1
    add('bad_ubx_checksum', bytes(bad_checksum), result=INVALID, tx_limit=0)
    add('valid_prefix_bad_suffix', live+b'\xb5\x62\x13', result=INVALID, tx_limit=0)
    add('unsupported_ubx_class', ubx(0, gps(1)[6:-2], cls=1), result=UNSUPPORTED, tx_limit=0)
    add('unsupported_version', mutate_frame(gps(1), 1, 1), result=UNSUPPORTED, tx_limit=0)
    add('invalid_sv', mutate_frame(gps(1), 2, 0), result=INVALID, tx_limit=0)
    add('duplicate_ephemeris', gps(1)+gps(1), result=INVALID, tx_limit=0)
    add('duplicate_almanac', gps(1)+gps(2)+gps(2), result=INVALID, tx_limit=0)
    add('duplicate_support', gps(1)+gps(4)+gps(4), result=INVALID, tx_limit=0)
    add('no_live_ephemeris', gps(2), result=INVALID, tx_limit=0)
    add('invalid_ano_date', ano(30, month=2), product=1, result=INVALID, tx_limit=0)
    add('unsupported_ano_constellation', mutate_frame(ano(29), 3, 2),
        product=1, result=UNSUPPORTED, tx_limit=0)
    add('missing_current_day', ano(28), product=1, result=EXPIRED, tx_limit=0)
    add('duplicate_current_ano', ano(29)+ano(29), product=1, result=INVALID, tx_limit=0)
    add('utc_outside_domain', source=response(live, utc=-1)+live, result=INVALID, tx_limit=0)
    midnight = int(dt.datetime(2026,11,29,tzinfo=dt.timezone.utc).timestamp()*1000)
    add('uncertainty_crosses_midnight', predicted, product=1,
        source=response(predicted, 1, utc=midnight, error_ms=100)+predicted,
        result=INVALID, tx_limit=0)
    add('time_expires_while_busy', busy_polls=12001, result=EXPIRED, tx_limit=0)
    add('future_cache_observation', predicted, product=1, acquisition=2,
        source=b'', initial_cache=pred_cache, fresh_observed_us=2000000,
        result=INVALID, request_expected=False, tx_limit=0)
    for name, broken, alloc in (
        ('cache_bad_crc', pred_cache[:-1]+bytes((pred_cache[-1]^1,)), 1),
        ('cache_trailing_bytes', pred_cache+b'x', 1),
        ('cache_short_header', pred_cache[:17], 0),
        ('cache_short_body', pred_cache[:-1], 1),
    ):
        add(name, predicted, product=1, acquisition=2, source=b'',
            initial_cache=broken, result=INVALID, allocation=alloc,
            request_expected=False, tx_limit=0)
    add('cancel_before_uart', cancel_after_tx=0, result=CANCELLED, tx_limit=0)
    add('cancel_mid_initial', cancel_after_tx=2, uart_chunk=1,
        result=CANCELLED, quarantine=1, tx_limit=2)
    add('cancel_between_frames', cancel_after_tx=32, uart_chunk=32,
        result=CANCELLED, tx_limit=32)
    add('uart_zero_write', uart_zero_after=0, result=IO, tx_limit=0)
    add('uart_loss_mid_initial', uart_fail_after=6, uart_chunk=3,
        result=IO, quarantine=1, tx_limit=6)
    add('uart_loss_mid_orbit', uart_fail_after=36, uart_chunk=4,
        result=IO, quarantine=1, tx_limit=36)
    add('uart_deadline_before_write', uart_stall_after=0,
        result=TIMEOUT, tx_limit=0)
    add('uart_deadline_mid_frame', uart_stall_after=3, uart_chunk=3,
        result=TIMEOUT, quarantine=1, tx_limit=3)
    add('transaction_clock_jump_between_frames', clock_jump_after_tx=32,
        clock_jump_us=31000000, uart_chunk=32, result=TIMEOUT, tx_limit=32)
    return out


def render_header(all_cases):
    lines = ['/* Generated by corpus.py. Synthetic protocol fixtures except the',
             ' * exact historical pyubx2 subset (SHA256 ed18c9c3...), licensed under',
             ' * driver/ubx/src/tests/fixtures/LICENSE.pyubx2.txt; provenance beside it.',
             ' * Inputs are intentionally observable through runtime I/O. */',
             '#include "fixture_schema.h"']
    blobs = {}
    for case in all_cases:
        for kind in ('source','cache','temporary'):
            for data, _ in case[kind]:
                if data not in blobs:
                    name = 'fixture_blob_' + str(len(blobs))
                    blobs[data] = name
                    lines += [f'static const uint8_t {name}[] = {{']
                    lines += ['  '+','.join(f'0x{x:02x}' for x in data[i:i+16])+','
                              for i in range(0,len(data),16)]
                    lines += ['};']
            if case[kind]:
                name = f'fixture_{case["input"]["id"]}_{kind}'
                lines += [f'static const struct bench_segment {name}[] = {{']
                lines += [f'  {{{blobs[data]}, {len(data)}u, {repeat}u}},' for data,repeat in case[kind]]
                lines += ['};']
    lines += ['static const struct bench_fixture fixtures[] = {']
    for case in all_cases:
        lines += [f'  {{ /* {case["name"]} */', '    .input = {']
        for key,value in case['input'].items():
            suffix = 'LL' if key=='fresh_utc_ms' else 'ULL' if key=='fresh_observed_us' else 'u'
            lines += [f'      .{key} = {value}{suffix},']
        lines += ['      .format = {'+','.join(str(x) for x in case['format'])+'},',
                  '      .reserved = 0, .cache_path = BENCH_CACHE, .temporary_path = BENCH_TEMP,', '    },']
        for kind in ('source','cache','temporary'):
            if case[kind]:
                lines += [f'    .{kind} = fixture_{case["input"]["id"]}_{kind}, .{kind}_count = {len(case[kind])}u,']
        lines += [f'    .{key} = {value}u,' for key,value in case['fault'].items()]
        lines += ['  },']
    lines += ['};', f'#define FIXTURE_COUNT {len(all_cases)}u', '']
    return '\n'.join(lines)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out',type=Path,default=HERE)
    parser.add_argument('--check',action='store_true')
    args=parser.parse_args()
    all_cases=cases()
    content=render_header(all_cases)
    path=args.out/'fixtures.h'
    if args.check:
        if path.read_text()!=content:
            raise SystemExit('generated fixture header differs')
    else:
        args.out.mkdir(parents=True,exist_ok=True)
        path.write_text(content)
    print(json.dumps(dict(cases=len(all_cases),header_sha256=hashlib.sha256(content.encode()).hexdigest())))


if __name__=='__main__':
    main()
