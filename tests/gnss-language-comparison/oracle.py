#!/usr/bin/env python3
"""Check each implementation against independently constructed exact bytes."""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import struct

from corpus import (BASELINE, OK, UTC, cache_header, cases, expand, request, ubx)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fields(line):
    return dict(token.split('=', 1) for token in line.split()[1:] if '=' in token)


def fresh_initial(case, result):
    """Python integer/datetime oracle; timing comes from common I/O observations."""
    inp = case['input']
    if inp['acquisition'] == 2:
        utc = inp['fresh_utc_ms']
        observed = inp['fresh_observed_us']
        base_error_ns = inp['fresh_error_ms'] * 1000000
    else:
        src = expand(case['source'])
        utc, source_error_ms, _ = struct.unpack('>qII', src[10:26])
        observed = result['last_source_us']
        elapsed = observed - result['first_request_us'] + 1000
        require(elapsed >= 0, 'negative observed source interval')
        base_error_ns = source_error_ms * 1000000 + (elapsed + (elapsed+999)//1000) * 1000
    now = result['first_uart_accept_us']
    admission = result['first_uart_attempt_us'] - case['fault']['tick_us']
    transport = admission + 1000000 - now + (32*10*1000000 + 115199)//115200
    require(transport >= 0, 'initial delivery beyond its budget')
    require(result['initial_us'] == now, 'INI timestamp was not first accepted byte time')
    require(result['transport_us'] == transport,
            f'INI transport bound {result["transport_us"]} != {transport}')
    age = now - observed
    latest_age = now + transport - observed
    require(0 <= age <= latest_age <= 12000000, 'INI uses expired/future time')
    current_ms = utc + age//1000
    latest_error = base_error_ns + latest_age + (latest_age%1000)*1000
    accuracy = latest_error + transport*1000 + 1000000
    instant = dt.datetime(1970,1,1,tzinfo=dt.timezone.utc) + dt.timedelta(milliseconds=current_ms)
    payload=bytearray(24)
    payload[0]=0x10
    payload[3]=0x80
    struct.pack_into('<H',payload,4,instant.year)
    payload[6:11]=bytes((instant.month,instant.day,instant.hour,instant.minute,instant.second))
    struct.pack_into('<I',payload,12,instant.microsecond*1000)
    struct.pack_into('<H',payload,16,accuracy//1000000000)
    struct.pack_into('<I',payload,20,accuracy%1000000000)
    return ubx(0x40,payload)


def verify(text, baseline=False):
    text=re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]','',text)
    layout=[]
    records={}
    channels={}
    ends=[]
    for raw in text.splitlines():
        where=raw.find('BENCH_')
        if where<0:
            continue
        line=raw[where:].strip()
        if line.startswith('BENCH_LAYOUT '):
            layout.append(fields(line))
        elif line.startswith('BENCH_RESULT '):
            item={k:int(v) for k,v in fields(line).items()}
            ident=item['id']
            require(ident not in records,'duplicate result case '+str(ident))
            records[ident]=item
        elif line.startswith('BENCH_BYTES '):
            f=fields(line)
            ident=int(f['id']); channel=f['channel']; offset=int(f['offset'])
            require(channel in ('request','uart','cache'),'unexpected transcript channel')
            data=bytes.fromhex(f.get('hex',''))
            require(data and len(data)<=64,'invalid transcript chunk')
            bucket=channels.setdefault((ident,channel),bytearray())
            require(offset==len(bucket),'out-of-order/truncated transcript chunk')
            bucket.extend(data)
        elif line.startswith('BENCH_END '):
            ends.append({k:int(v) for k,v in fields(line).items()})
        elif line.startswith(('BENCH_ERROR','BENCH_FATAL')):
            raise ValueError(line)
    expected=cases()
    require(len(layout)==1,'missing/duplicate ABI layout')
    layout=layout[0]
    actual=[int(x) for x in layout['actual'].split(',')]
    want=[int(x) for x in layout['expected'].split(',')]
    require(len(actual)==8 and actual==want,'independently compiled ABI layouts differ')
    require(int(layout['pointer_bytes']) in (4,8),'unexpected pointer width')
    require(actual[0] in (72,80) and actual[2]==48,'unexpected case/report ABI size')
    require(actual[4:]==[40,64,16,40],'unexpected scalar field offsets')
    require(ends==[{'cases':len(expected),'failed':0}],'missing/failed final corpus marker')
    require(set(records)==set(range(len(expected))),'missing/extra corpus cases')
    require(all(ident in records for ident,_ in channels),'bytes for an unknown case')
    checked=[]
    for case in expected:
        ident=case['input']['id']; r=records[ident]; e=case['expected']; name=case['name']
        prefix=f'{ident}:{name}: '
        def check(condition,message):
            require(condition,prefix+message)
        check(r['result']==(BASELINE if baseline else e['result']),
              f'outcome {r["result"]} != {BASELINE if baseline else e["result"]}')
        check(r['quarantine']==(0 if baseline else e['quarantine']),'quarantine differs')
        check(r['cache_saved']==(0 if baseline else int(e['saved'])),'cache publication differs')
        allocations=0 if baseline else e['allocation']
        check(r['allocs']==allocations and r['frees']==allocations and r['payload_live']==0,
              f'payload lifetime allocs={r["allocs"]} frees={r["frees"]} live={r["payload_live"]}')
        check(r['payload_peak']==(len(case['body']) if allocations else 0),'payload peak differs')
        check(r['max_read']<=1024,'unbounded stream read')
        check(r['max_io']<=1,'more than one stream operation per owner turn')
        check(r['steps']<=100000,'unbounded owner loop')
        check(r['state_bytes']==0 if baseline else r['state_bytes']>0,'invalid state-size record')
        check(0<=r['stack_used']<=r['stack_usable'],'invalid stack observation')
        check(r['heap_peak']>=max(r['heap_before'],r['heap_after']),'invalid sampled heap observation')

        actual_req=bytes(channels.get((ident,'request'),b''))
        want_req=b'' if baseline or not e['request'] else request(case)
        check(actual_req==want_req,'exact request bytes differ')
        check(r['request_bytes']==len(actual_req),'request byte accounting differs')
        check(r['source_bytes']<=len(expand(case['source'])),'source overread')
        if baseline:
            check(r['source_bytes']==0 and r['uart_bytes']==0 and r['steps']==0,
                  'baseline performed pipeline work')
        elif case['input']['acquisition']==2:
            check(r['source_bytes']==0 and r['reads']==0 and r['request_writes']==0 and r['flushes']==0,
                  'cache path acquired source data')
            check(r['started_us']==0 and r['received_us']==case['input']['fresh_observed_us'],
                  'cache time provenance differs')
        else:
            check(r['started_us']==r['first_request_us'],'request stamp differs from observer')
            if r['received_us']:
                check(r['received_us']==r['last_source_us'],'receipt stamp differs from observer')
                src=expand(case['source'])
                check(len(src)>=26 and r['source_bytes']==26+int.from_bytes(src[22:26],'big'),
                      'receipt recorded before declared body completion')

        actual_uart=bytes(channels.get((ident,'uart'),b''))
        if baseline or e['tx_limit']==0:
            want_uart=b''
            check(r['initial_us']==0 and r['transport_us']==0,'INI recorded with no accepted byte')
        else:
            want_uart=fresh_initial(case,r)+e['selected']
            if e['tx_limit'] is not None:
                want_uart=want_uart[:e['tx_limit']]
        check(actual_uart==want_uart,
              f'exact UART bytes differ (actual {len(actual_uart)}, expected {len(want_uart)})')
        check(r['uart_bytes']==len(actual_uart),'UART byte accounting differs')
        if actual_uart:
            check(r['first_uart_accept_us']>=r['first_uart_attempt_us']>0,'invalid UART timestamps')
        actual_cache=bytes(channels.get((ident,'cache'),b''))
        want_cache=expand(case['cache'])
        if not baseline and e['saved']:
            want_cache=cache_header(case['body'],case['input']['product'],case['format'])+case['body']
        check(actual_cache==want_cache,'exact published cache bytes differ')
        checked.append(dict(name=name,**r,
                            output_sha256={k:hashlib.sha256(v).hexdigest() for k,v in
                                           [('request',actual_req),('uart',actual_uart),('cache',actual_cache)]}))
    resource_summary={
        'max_state_bytes':max(r['state_bytes'] for r in checked),
        'max_payload_bytes':max(r['payload_peak'] for r in checked),
        'max_payload_allocations_per_case':max(r['allocs'] for r in checked),
        'max_stack_used':max(r['stack_used'] for r in checked),
        'stack_usable':sorted(set(r['stack_usable'] for r in checked)),
        'max_observed_heap_bytes':max(r['heap_peak'] for r in checked),
        'max_instrumented_elapsed_us':max(r['elapsed_us'] for r in checked),
    }
    return dict(status='passed',baseline=baseline,case_count=len(checked),
                layout=layout,resource_summary=resource_summary,cases=checked,
                limits=['Heap peak is sampled, not a bound on transient allocations.',
                        'Stack watermark is cumulative within this common runner task.',
                        'Elapsed time includes observation hooks; emulator time is not physical latency.'])


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--transcript',required=True,type=Path)
    p.add_argument('--baseline',action='store_true')
    p.add_argument('--out',type=Path)
    args=p.parse_args()
    result=verify(args.transcript.read_text(errors='replace'),args.baseline)
    if args.out:
        args.out.write_text(json.dumps(result,indent=2)+'\n')
    print(json.dumps({k:v for k,v in result.items() if k!='cases'},indent=2))


if __name__=='__main__':
    main()
