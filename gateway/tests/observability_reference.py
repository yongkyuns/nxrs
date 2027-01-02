#!/usr/bin/env python3
"""Matched host qualification using the real stream server, publisher, archive and scrapers.

Generate sensor_pb2 and capture_info_pb2 from service/navigation/proto and add
that directory to PYTHONPATH. The source camera is a synthetic Rust fixture.
"""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import statistics
import struct
import subprocess
import sys
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen

from rust_camera import RustCamera
import sensor_pb2
import capture_info_pb2

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'deploy'))
import observability
import strict_vpn


def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def write(path, data):
    path.write_text(json.dumps(data) if not isinstance(data, str) else data)
    path.chmod(0o600)


def get(url, token=None):
    headers = {'Authorization': token} if token else {}
    with urlopen(Request(url, headers=headers), timeout=3) as response:
        return response.read().decode()


async def until(fn, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            value = fn()
            if value:
                return value
        except (OSError, ValueError):
            pass
        await asyncio.sleep(.2)
    raise AssertionError('gateway readiness deadline')


def record(kind, schema, data, seq):
    schema = schema.encode()
    return struct.pack('<4sBBHQ', b'NXL1', kind, len(schema), len(data), seq) + schema + data


def batch(i, record_seq):
    frames = []
    if i == 0:
        capture = capture_info_pb2.CaptureInfo(gnss_rate_millihertz=2000)
        for source in (1, 2):
            capture.imu.add(source=source, rate_millihertz=100000)
        frames.append(record(1, 'nxrs.telemetry.v1.CaptureInfo', capture.SerializeToString(), record_seq))
    data = sensor_pb2.SensorBatch()
    for blocks in (data.imu1, data.imu2):
        block = blocks.add(first_sequence=i*10+1, first_time_ms=i*100)
        block.elapsed_ms.extend([10]*9)
        block.counts.extend([0, 0, 1000, 0, 0, 0]*10)
    if i % 5 == 0:
        data.gnss.add(sequence=i//5+1, time_ms=i*100, latitude_deg=43., longitude_deg=-79., speed_mps=0.)
    frames.append(record(1, 'nxrs.telemetry.v1.SensorBatch', data.SerializeToString(), record_seq+len(frames)))
    if i % 10 == 0:
        frames.append(record(2, '', b'fixture diagnostic\n', record_seq+len(frames)))
    last = record_seq+len(frames)-1
    payload = b''.join(frames)
    assert len(payload) <= 4080
    return struct.pack('<4sIQ', b'NXP1', len(payload), last)+payload, payload, last


async def feed(proc, seconds):
    started = time.monotonic()
    expected = hashlib.sha256()
    sequence, times = 0, []
    for i in range(seconds*10):
        await asyncio.sleep(max(0, started+i*.1-time.monotonic()))
        wire, payload, last = batch(i, sequence)
        expected.update(payload)
        start = time.monotonic()
        proc.stdin.write(wire)
        await proc.stdin.drain()
        assert await asyncio.wait_for(proc.stdout.readexactly(12), 2) == struct.pack('<4sQ', b'NXA1', last)
        times.append((time.monotonic()-start)*1000)
        sequence=last+1
    return {'sha256': expected.hexdigest(), 'batches': len(times), 'ack_median_ms': statistics.median(times),
            'ack_p95_ms': sorted(times)[int(len(times)*.95)-1], 'ack_max_ms': max(times)}


def usage(roots):
    """Sample cumulative CPU and RSS for each process tree, without inspecting argv."""
    rows = {}
    for row in subprocess.check_output(['ps', '-axo', 'pid=,ppid=,time=,rss='], text=True).splitlines():
        pid, parent, elapsed, rss = row.split()
        cpu = 0.
        for field in elapsed.split(':'):
            cpu = cpu*60 + float(field)
        rows[int(pid)] = (int(parent), cpu, int(rss))
    results = {}
    for label, root in roots.items():
        pids = {root}
        while True:
            children = {pid for pid, (ppid, _, _) in rows.items() if ppid in pids}
            if children <= pids: break
            pids |= children
        results[label] = [sum(rows[p][index] for p in pids if p in rows) for index in (1, 2)]
    return results


async def run(args, root, monitored):
    processes, logs = [], []
    camera = None
    refresh_task = None
    stop_refresh = asyncio.Event()
    refresh_count = 0
    async def launch(command, name, **kwargs):
        log = (root/(name+'.log')).open('wb'); logs.append(log)
        child = await asyncio.create_subprocess_exec(*map(str, command), stderr=log, stdout=kwargs.pop('stdout', log), **kwargs)
        processes.append(child)
        return child
    try:
        camera = await RustCamera.start(args.camera_source, root, detections=True, colors=True, cadence_17fps=True)
        ports_selected = set()
        while len(ports_selected) < 12: ports_selected.add(port())
        api, auth, management, rtsp, media, ice, cam_port, tracker_port, media_port, prom_port, grafana_port, node_port = ports_selected
        tokens = {name: secrets.token_hex(32) for name in ('publisher','reader','management','grafana')}
        digest = lambda token: hashlib.sha256(token.encode()).hexdigest()
        origin = f'https://127.0.0.1:{media}'
        control = {'listen':f'127.0.0.1:{api}', 'auth_listen':f'127.0.0.1:{auth}', 'grant_ttl_seconds':60, 'max_grants':64,
            'media_origins':[origin], 'cameras':[{'camera_id':'reference','gateway_id':'gateway','site_id':'site','name':'Synthetic fixture','source':'synthetic','stream_path':'reference','whep_endpoint':origin+'/reference/whep'}],
            'viewers':[{'viewer_id':'reader','site_id':'site','camera_ids':['reference'],'scope':'camera_source','token_sha256':digest(tokens['reader'])}],
            'publishers':[{'username':'publisher','camera_id':'reference','token_sha256':digest(tokens['publisher'])}]}
        write(root/'control.json',control)
        state = root/'state'; state.mkdir(mode=0o700)
        write(state/'revocations.json', {'version':1,'revoked':[]})
        write(root/'security.json', {'revocations_file':str(state/'revocations.json'),'media_api':f'127.0.0.1:{management}','media_api_token':tokens['management']})
        ports = dict(observability.vpn.PORTS, api=api, auth=auth, rtsp=rtsp, media=media, ice=ice)
        media_config = strict_vpn.media_config('127.0.0.1', ports, management_port=management)
        if monitored:
            media_config.update(metrics=True,metricsAddress=f'127.0.0.1:{media_port}',authHTTPExclude=[{'action':'metrics','path':''}])
        write(root/'media.json',media_config)
        write(root/'publisher.token',tokens['publisher']+'\n')
        write(root/'ingest.json',{'camera':f'127.0.0.1:{camera.port}', 'allow_insecure_camera_http':True, 'rtsp':f'127.0.0.1:{rtsp}', 'stream_path':'reference','publisher_user':'publisher','publisher_token_file':str(root/'publisher.token'),'ffmpeg':args.ffmpeg,'publisher':str(args.binaries/'nxrs-rtsp-publisher'),'width':320,'height':240,'frame_timeout_ms':2000,'detections':{'control':f'127.0.0.1:{auth}','camera_id':'reference'}})
        control_proc=await launch([args.binaries/'nxrs-gateway-control',root/'control.json','--security',root/'security.json'],'control')
        media_proc=await launch([args.mediamtx,root/'media.json'],'media')
        await until(lambda: 'nxrs_gateway_rtsp_management_ready 1' in get(f'http://127.0.0.1:{auth}/metrics'))
        from urllib.error import HTTPError
        try: get(f'http://127.0.0.1:{api}/metrics')
        except HTTPError as error: assert error.code==404
        else: raise AssertionError('metrics exposed on public control listener')
        ingest_args=[args.binaries/'nxrs-camera-ingest',root/'ingest.json']+(['--metrics-port',cam_port] if monitored else [])
        ingest=await launch(ingest_args,'ingest')
        await until(lambda: json.loads(get(f'http://127.0.0.1:{management}/v3/paths/get/reference','Bearer '+tokens['management'])).get('ready'))
        tracker_args=[args.binaries/'nxrs-gateway-telemetry',root/'tracker.nxl','10485760','--acknowledged']+(['--metrics-port',tracker_port] if monitored else [])
        tracker=await launch(tracker_args,'tracker',stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE)
        roots={'control':control_proc.pid,'camera_pipeline':ingest.pid,'media':media_proc.pid,'tracker':tracker.pid}
        if monitored:
            # Use exactly the shipped jobs/dashboard definitions, relocating
            # listeners and file paths to this isolated test directory.
            bundle={'mediamtx.json':json.dumps(media_config),'nxrs-ingest.service':'ExecStart=ingest\n'}
            rendered=observability.files({'reference':cam_port},{'tracker':tracker_port},bundle)
            cfg=json.loads(rendered['prometheus.yml']); cfg['rule_files']=[str(root/'alerts.yml')]
            replacements={'nxrs-control':auth,'nxrs-media':media_port,'prometheus':prom_port}
            if args.node_exporter:
                node_args=[args.node_exporter,f'--web.listen-address=127.0.0.1:{node_port}','--collector.disable-defaults']
                node_args.extend(f'--collector.{collector}' for collector in ('cpu','meminfo','filesystem','diskstats','loadavg','netdev','time'))
                if sys.platform.startswith('linux'): node_args.append('--collector.stat')
                elif sys.platform=='darwin': node_args.append('--collector.boottime')
                node=await launch(node_args,'node-exporter');roots['node_exporter']=node.pid
                await until(lambda: 'node_cpu_seconds_total' in get(f'http://127.0.0.1:{node_port}/metrics'))
                replacements['nxrs-host']=node_port
            else:
                cfg['scrape_configs']=[j for j in cfg['scrape_configs'] if j['job_name']!='nxrs-host']
            for job in cfg['scrape_configs']:
                if job['job_name'] in replacements: job['static_configs'][0]['targets']=[f'127.0.0.1:{replacements[job["job_name"]]}']
            write(root/'prometheus.yml',cfg); write(root/'alerts.yml',rendered['alerts.yml'])
            subprocess.run([str(args.prometheus.with_name('promtool')),'check','config',str(root/'prometheus.yml')],check=True,stdout=subprocess.DEVNULL)
            prom=await launch([args.prometheus,f'--config.file={root}/prometheus.yml',f'--storage.tsdb.path={root}/prom-data',f'--web.listen-address=127.0.0.1:{prom_port}'],'prometheus')
            roots['prometheus']=prom.pid
            await until(lambda: get(f'http://127.0.0.1:{prom_port}/-/ready'))
            if args.grafana:
                provision=root/'provisioning'; (provision/'datasources').mkdir(parents=True); (provision/'dashboards').mkdir(); dashboard_dir=root/'dashboards';dashboard_dir.mkdir()
                write(provision/'datasources/nxrs.yaml',rendered['grafana-datasource.yaml'].replace('127.0.0.1:9090',f'127.0.0.1:{prom_port}'))
                write(provision/'dashboards/nxrs.yaml',rendered['grafana-dashboards.yaml'].replace('/etc/nxrs-observability/dashboards',str(dashboard_dir)))
                for name in ('nxrs-gateway','nxrs-home-cam','nxrs-motion-tracker'): write(dashboard_dir/(name+'.json'),rendered[name+'.json'])
                write(root/'grafana-admin-password',tokens['grafana'])
                config=rendered['grafana.ini'].replace('http_port = 3000',f'http_port = {grafana_port}').replace('/run/credentials/nxrs-grafana.service/admin',str(root/'grafana-admin-password'))
                write(root/'grafana.ini',config)
                grafana=await launch([args.grafana,'server','--homepath',args.grafana.parent.parent,'--config',root/'grafana.ini'],'grafana',env=dict(os.environ,GF_PATHS_DATA=str(root/'grafana-data'),GF_PATHS_PROVISIONING=str(provision),GF_PATHS_PLUGINS=str(root/'plugins')))
                roots['grafana']=grafana.pid
                await until(lambda: get(f'http://127.0.0.1:{grafana_port}/api/health'),timeout=40)
                import base64
                credentials='Basic '+base64.b64encode(('admin:'+tokens['grafana']).encode()).decode()
                for name in ('nxrs-gateway','nxrs-home-cam','nxrs-motion-tracker'):
                    dashboard=await until(lambda: json.loads(get(f'http://127.0.0.1:{grafana_port}/api/dashboards/uid/{name}',credentials)))
                    assert dashboard['dashboard']['panels']
                expressions = [target['expr'].replace('$device','.*')
                               for name in ('nxrs-gateway','nxrs-home-cam','nxrs-motion-tracker')
                               for panel in json.loads(rendered[name+'.json'])['panels']
                               for target in panel['targets']]
                def refresh_dashboards():
                    now=time.time()
                    for expr in expressions:
                        params=urlencode({'query':expr,'start':now-3600,'end':now,'step':'15s'})
                        response=json.loads(get(f'http://127.0.0.1:{grafana_port}/api/datasources/proxy/uid/nxrs-prometheus/api/v1/query_range?'+params,credentials))
                        assert response['status']=='success', expr
                async def refresh():
                    nonlocal refresh_count
                    while not stop_refresh.is_set():
                        await asyncio.to_thread(refresh_dashboards)
                        refresh_count+=1
                        try: await asyncio.wait_for(stop_refresh.wait(),10)
                        except asyncio.TimeoutError: pass
                refresh_task=asyncio.create_task(refresh())
        before=await camera.command('status')
        decoder=await launch([args.ffmpeg,'-nostdin','-hide_banner','-loglevel','error','-rtsp_transport','tcp','-i',f'rtsp://reader:{tokens["reader"]}@127.0.0.1:{rtsp}/reference','-an','-t',args.seconds,'-f','null','-','-progress','pipe:1'],'decode',stdout=asyncio.subprocess.PIPE)
        start=time.monotonic(); first=usage(roots)
        tracker_result, (decoded, _) = await asyncio.gather(feed(tracker,args.seconds),asyncio.wait_for(decoder.communicate(),args.seconds+20))
        elapsed=time.monotonic()-start; last=usage(roots)
        if refresh_task:
            stop_refresh.set(); await refresh_task
            assert refresh_count>=2
        assert decoder.returncode==0
        frames=int([line.split('=')[1] for line in decoded.decode().splitlines() if line.startswith('frame=')][-1])
        assert frames/args.seconds >= 10, frames
        result={'monitored':monitored,'frames':frames,'decoded_fps':frames/args.seconds,'wall_fps':frames/elapsed,'elapsed_s':elapsed,'source':await camera.command('status'),'tracker':tracker_result,
            'dashboard_refreshes':refresh_count, 'cpu_percent':{name:100*(last[name][0]-first[name][0])/elapsed for name in roots},'rss_kib':{name:last[name][1] for name in roots}}
        assert result['source']['connections']==before['connections']==1
        if monitored:
            snapshot=get(f'http://127.0.0.1:{tracker_port}/metrics')
            assert f'nxrs_telemetry_durable_write_duration_seconds_count {args.seconds*10}\n' in snapshot
            for source,count in [('imu1',args.seconds*100),('imu2',args.seconds*100),('gnss',args.seconds*2)]:
                assert f'nxrs_tracker_samples_total{{source="{source}"}} {count}\n' in snapshot
                assert f'nxrs_tracker_missed_samples_total{{source="{source}"}} 0\n' in snapshot
            write(root/'tracker-metrics.txt',snapshot)
            camera_snapshot=get(f'http://127.0.0.1:{cam_port}/metrics')
            assert 'nxrs_camera_admission_duration_seconds_count 1\n' in camera_snapshot
            write(root/'camera-metrics.txt',camera_snapshot)
            write(root/'mediamtx-metrics.txt',get(f'http://127.0.0.1:{media_port}/metrics'))
            for expr in ['nxrs_tracker_samples_total','nxrs_camera_frames_total','paths'] + (['node_cpu_seconds_total'] if args.node_exporter else []):
                query=lambda: json.loads(get(f'http://127.0.0.1:{prom_port}/api/v1/query?'+urlencode({'query':expr})))['data']['result']
                assert await until(query)
            for name in ('nxrs-gateway','nxrs-home-cam','nxrs-motion-tracker'):
                dashboard=json.loads(rendered[name+'.json'])
                for panel in dashboard['panels']:
                    for target in panel['targets']:
                        expr=target['expr'].replace('$device','.*')
                        response=json.loads(get(f'http://127.0.0.1:{prom_port}/api/v1/query?'+urlencode({'query':expr})))
                        assert response['status']=='success', expr
            if args.grafana:
                query=lambda: json.loads(get(f'http://127.0.0.1:{grafana_port}/api/datasources/proxy/uid/nxrs-prometheus/api/v1/query?'+urlencode({'query':'nxrs_tracker_samples_total'}),credentials))['data']['result']
                assert await until(query)
            # Force progress failure after timing, then verify existing retry
            # owner recovers and counters report the actual failure.
            await camera.command('pause')
            await until(lambda: 'nxrs_camera_connection_failures_total 0\n' not in get(f'http://127.0.0.1:{cam_port}/metrics'),timeout=12)
            await camera.command('resume')
            deadline=time.monotonic()+15
            while time.monotonic()<deadline:
                recovered=await camera.command('status')
                if recovered['connections']>=2 and recovered['active']==1 and recovered['frames']>=result['source']['frames']+10: break
                await asyncio.sleep(.2)
            else: raise AssertionError('camera failed to recover after source stall')
            result['source_recovery']=recovered
            write(root/'camera-recovery-metrics.txt',get(f'http://127.0.0.1:{cam_port}/metrics'))
        tracker.stdin.close(); assert await asyncio.wait_for(tracker.wait(),5)==0
        assert hashlib.sha256((root/'tracker.nxl').read_bytes()).hexdigest()==tracker_result['sha256']
        return result
    finally:
        if refresh_task and not refresh_task.done():
            stop_refresh.set(); await asyncio.gather(refresh_task,return_exceptions=True)
        for child in reversed(processes):
            if child.returncode is None: child.terminate()
        for child in reversed(processes):
            try: await asyncio.wait_for(child.wait(),5)
            except asyncio.TimeoutError: child.kill(); await child.wait()
        if camera: await camera.close()
        for log in logs: log.close()


async def main(args):
    args.output.mkdir(mode=0o700,parents=True,exist_ok=False)
    for i in range(args.pairs):
        for enabled in ([False,True] if i%2==0 else [True,False]):
            root=args.output/f'{i+1}-{"on" if enabled else "off"}';root.mkdir(mode=0o700)
            result=await run(args,root,enabled)
            print(json.dumps(result),flush=True)
            with (args.output/'results.jsonl').open('a') as out: out.write(json.dumps(result)+'\n')


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('binaries','camera-source','mediamtx','prometheus','output'): p.add_argument('--'+name,type=Path,required=True)
    p.add_argument('--grafana',type=Path)
    p.add_argument('--node-exporter',type=Path)
    p.add_argument('--ffmpeg',default=shutil.which('ffmpeg'))
    p.add_argument('--seconds',type=int,default=30)
    p.add_argument('--pairs',type=int,default=2)
    asyncio.run(main(p.parse_args()))
