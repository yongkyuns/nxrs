#!/usr/bin/env python3
"""Actual FFmpeg SDK publisher controls with disposable synthetic media/credentials.

Explicit CLI only: no host SDK/media binary means failure, never a skipped proof.
The complete camera/FFmpeg/WebRTC path is separately qualified by ingest_reference.
"""
import argparse
import json
import os
import re
from pathlib import Path
import secrets
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest

PUBLISHER = None
MEDIAMTX = None
DECODER_GUARD = None


class PublisherTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ffmpeg = shutil.which('ffmpeg')
        if cls.ffmpeg is None: raise RuntimeError('actual FFmpeg required')
        cls.clips = {}
        for codec in ['libx264','mpeg2video']:
            result = subprocess.run([cls.ffmpeg,'-nostdin','-hide_banner','-loglevel','quiet',
                '-f','lavfi','-i','testsrc2=size=320x240:rate=10','-frames:v','12',
                '-an','-c:v',codec,'-bf','0','-f','mpegts','pipe:1'],capture_output=True,timeout=15)
            if result.returncode or not result.stdout: raise RuntimeError('synthetic MPEG-TS generation failed')
            cls.clips[codec] = result.stdout

        result = subprocess.run([cls.ffmpeg,'-nostdin','-hide_banner','-loglevel','quiet',
            '-f','lavfi','-i','testsrc2=size=320x240:rate=10','-frames:v','12',
            '-an','-c:v','libx264','-bf','0','-x264-params','aud=1','-f','h264','pipe:1'],
            capture_output=True,timeout=15)
        if result.returncode or not result.stdout: raise RuntimeError('synthetic Annex-B generation failed')
        cls.clips['annexb']=result.stdout

        result = subprocess.run([cls.ffmpeg,'-nostdin','-hide_banner','-loglevel','quiet',
            '-f','lavfi','-i','testsrc2=size=320x240:rate=10','-frames:v','12',
            '-vf','settb=1/1000,setpts=PTS+1','-an','-c:v','libx264','-bf','0',
            '-enc_time_base:v','1:1000','-fps_mode','passthrough','-f','nut','pipe:1'],
            capture_output=True,timeout=15)
        if result.returncode or not result.stdout: raise RuntimeError('synthetic NUT generation failed')
        cls.clips['nut-video']=result.stdout

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='nxrs-publisher-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.token = secrets.token_hex(32)
        with socket.socket() as sock:
            sock.bind(('127.0.0.1',0)); self.port=sock.getsockname()[1]
        config = dict(logLevel='error',authMethod='internal',authInternalUsers=[
            {'user':'publisher','pass':self.token,'permissions':[dict(action='publish',path='reference')]}],
            api=False,metrics=False,pprof=False,playback=False,rtmp=False,hls=False,srt=False,moq=False,
            rtsp=True,rtspAddress=f'127.0.0.1:{self.port}',rtspTransports=['tcp'],rtspAuthMethods=['basic'],
            webrtc=False,paths=dict(reference=dict(source='publisher',overridePublisher=False)))
        path=self.root/'media.json'
        with open(path,'x',opener=lambda p,f:os.open(p,f,0o600)) as output: json.dump(config,output)
        self.media=subprocess.Popen([str(MEDIAMTX),str(path)],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        self.addCleanup(self.close)
        deadline=time.monotonic()+5
        while True:
            if self.media.poll() is not None: self.fail('actual media fixture failed')
            try:
                with socket.create_connection(('127.0.0.1',self.port),timeout=.2): break
            except OSError:
                if time.monotonic()>=deadline: self.fail('media fixture startup deadline')
                time.sleep(.02)

    def close(self):
        if self.media.poll() is None:
            self.media.terminate()
            try: self.media.wait(3)
            except subprocess.TimeoutExpired: self.media.kill();self.media.wait(3)

    def run_publisher(self,payload,path='reference',stdin=None,*,annexb=False):
        command=[str(PUBLISHER),f'127.0.0.1:{self.port}','publisher',path]
        if annexb: command.append('annexb')
        # Check the executed command itself, without logging credentials or media.
        self.assertTrue(self.token not in ' '.join(command),'credential in command arguments')
        environment={**os.environ}
        if DECODER_GUARD is not None: environment['LD_PRELOAD']=str(DECODER_GUARD)
        result=subprocess.run(command,input=payload if stdin is None else None,stdin=stdin,
                              env=environment,capture_output=True,timeout=8)
        self.assertNotEqual(result.returncode,91,'publisher opened a native decoder')
        self.assertTrue(self.token.encode() not in result.stdout+result.stderr,'credential in process output')
        return result

    def test_continuous_mpegts_publishes_without_waiting_for_more_probe_bytes_or_eof(self):
        environment = {**os.environ}
        if DECODER_GUARD is not None: environment['LD_PRELOAD'] = str(DECODER_GUARD)
        child = subprocess.Popen([str(PUBLISHER), f'127.0.0.1:{self.port}', 'publisher', 'reference'],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment, bufsize=0)
        try:
            payload = self.token.encode()+self.clips['libx264']
            self.assertEqual(child.stdin.write(payload), len(payload))
            self.assertTrue(select.select([child.stdout], [], [], 10)[0], 'publication blocked on extra probe bytes')
            self.assertEqual(child.stdout.readline(), b'packet=1\n', 'real publication before source EOF')
        finally:
            child.stdin.close(); child.stdin = None
            try: output, error = child.communicate(timeout=8)
            except subprocess.TimeoutExpired:
                child.kill(); child.communicate(); raise
        self.assertEqual(child.returncode, 0)
        self.assertEqual(output.splitlines(), [f'packet={i}'.encode() for i in range(2, 13)])
        self.assertFalse(error)
        self.assertNotIn(self.token.encode(), output+error)

    def test_real_sdk_authenticated_publication_and_clean_eof(self):
        result=self.run_publisher(self.token.encode()+self.clips['libx264'])
        self.assertEqual(result.returncode,0,'actual SDK publication must succeed')
        lines=result.stdout.splitlines()
        self.assertTrue(all(re.fullmatch(rb'packet=[0-9]{1,20}',line) for line in lines),'invalid progress envelope')
        counts=[int(line.removeprefix(b'packet=')) for line in lines]
        self.assertGreater(len(counts),0);self.assertEqual(counts,list(range(1,len(counts)+1)))
        self.assertFalse(result.stderr,'unexpected native diagnostic output')

    def test_real_sdk_annexb_publication_and_media_refusals(self):
        result=self.run_publisher(self.token.encode()+self.clips['annexb'],annexb=True)
        self.assertEqual(result.returncode,0,'actual SDK Annex-B publication must succeed')
        self.assertEqual(result.stdout.splitlines(),[f'packet={i}'.encode() for i in range(1,13)])
        self.assertFalse(result.stderr,'unexpected native diagnostic output')
        for media in [b'not H264',self.clips['mpeg2video']]:
            result=self.run_publisher(self.token.encode()+media,annexb=True)
            self.assertNotEqual(result.returncode,0);self.assertFalse(result.stdout)
            self.assertIn(b'Media',result.stderr)
        result=self.run_publisher(secrets.token_hex(32).encode()+self.clips['annexb'],annexb=True)
        self.assertNotEqual(result.returncode,0);self.assertFalse(result.stdout)
        self.assertIn(b'Output',result.stderr)

    def test_nut_video_requires_one_exact_annotation_per_packet(self):
        def record(index, pts):
            body = json.dumps(dict(api_version='1', epoch='0'*32,
                frame_sequence=index+1, frame_capture_ms=100+index*100,
                source=None)).encode()
            return pts.to_bytes(8,'big') + len(body).to_bytes(4,'big') + body

        records = [record(i, 1+i*100) for i in range(12)]
        environment = {**os.environ}
        if DECODER_GUARD is not None:
            environment['LD_PRELOAD'] = str(DECODER_GUARD)
        for name, annotations, accepted, published in [
            ('matched', records, True, 12),
            ('wrong timestamp', [record(0, 2), *records[1:]], False, 0),
            ('missing final picture', records[:-1], False, 11),
            ('excess picture', [*records, record(12, 1201)], False, 12),
        ]:
            with self.subTest(case=name):
                local, peer = socket.socketpair()
                with local, peer:
                    child = subprocess.Popen([str(PUBLISHER),f'127.0.0.1:{self.port}',
                        'publisher','reference','nut-video'],stdin=subprocess.PIPE,
                        stdout=peer,stderr=subprocess.PIPE,env=environment)
                    peer.close()
                    try:
                        local.sendall(b''.join(annotations))
                        local.shutdown(socket.SHUT_WR)
                        _, error = child.communicate(self.token.encode()+self.clips['nut-video'],timeout=8)
                        local.settimeout(2)
                        output = bytearray()
                        while True:
                            try:
                                chunk = local.recv(4096)
                            except ConnectionResetError:
                                # Linux resets a duplex socket closed with
                                # unread input after a rejected annotation.
                                if accepted:
                                    raise
                                break
                            if not chunk:
                                break
                            output.extend(chunk)
                    finally:
                        if child.poll() is None:
                            child.kill(); child.wait(3)
                self.assertNotEqual(child.returncode,91,'publisher opened a native decoder')
                self.assertEqual(child.returncode == 0,accepted)
                self.assertEqual(output.splitlines(),[f'packet={i}'.encode() for i in range(1,published+1)])
                self.assertNotIn(self.token.encode(),output+error)
                if not accepted: self.assertIn(b'Media',error)

    def test_real_media_rejects_wrong_credential_and_wrong_scope(self):
        for token,path in [(secrets.token_hex(32),'reference'),(self.token,'other')]:
            with self.subTest(path=path):
                result=self.run_publisher(token.encode()+self.clips['libx264'],path)
                self.assertNotEqual(result.returncode,0);self.assertFalse(result.stdout,'unexpected publication progress')
                self.assertTrue(b'Output' in result.stderr,'expected fixed failure category absent')
                self.assertTrue(token.encode() not in result.stderr,'credential in rejected process output')

    def test_missing_truncated_and_invalid_credentials_fail_before_publication(self):
        for payload in [b'',b'a'*63,b'Z'*64,b'\n'*64]:
            with self.subTest(length=len(payload)):
                result=self.run_publisher(payload)
                self.assertNotEqual(result.returncode,0);self.assertFalse(result.stdout,'unexpected publication progress')
                self.assertTrue(b'Credential' in result.stderr,'expected fixed failure category absent')

    def test_actual_sdk_rejects_malformed_media_and_non_h264(self):
        for media in [b'not MPEG-TS',self.clips['mpeg2video']]:
            result=self.run_publisher(self.token.encode()+media)
            self.assertNotEqual(result.returncode,0);self.assertFalse(result.stdout,'unexpected publication progress')
            self.assertTrue(b'Media' in result.stderr,'expected fixed failure category absent')

    def test_regular_file_input_is_refused(self):
        path=self.root/'not-a-pipe'
        with open(path,'xb',opener=lambda p,f:os.open(p,f,0o600)) as output:
            output.write(self.token.encode()+self.clips['libx264'])
        with open(path,'rb') as input:
            result=self.run_publisher(None,stdin=input)
        self.assertNotEqual(result.returncode,0);self.assertTrue(b'Credential' in result.stderr,'expected fixed failure category absent')


    def test_public_arguments_refuse_before_credentials(self):
        for args in [
            ['192.168.1.1:8554','publisher','reference'],
            ['localhost:8554','publisher','reference'],
            ['127.0.0.1:8554','user:secret','reference'],
            ['127.0.0.1:8554','publisher','../reference'],
            ['127.0.0.1:8554','publisher','reference','unknown'],
        ]:
            with self.subTest(args=args):
                result=subprocess.run([str(PUBLISHER),*args],input=b'',capture_output=True,timeout=3)
                self.assertNotEqual(result.returncode,0)
                self.assertEqual(result.stdout,b'')
                self.assertEqual(result.stderr,b'nxrs-rtsp-publisher: Configuration\n')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--publisher',type=Path,required=True)
    parser.add_argument('--mediamtx',type=Path,required=True)
    parser.add_argument('--decoder-guard',type=Path,help='Linux-only real SDK decoder-open observer')
    args=parser.parse_args();PUBLISHER=args.publisher.resolve();MEDIAMTX=args.mediamtx.resolve()
    if args.decoder_guard is not None:
        if not sys.platform.startswith('linux'): parser.exit(1,'Linux native observer required.\n')
        DECODER_GUARD=args.decoder_guard.resolve(strict=True)
    unittest.main(argv=[__file__],verbosity=2)
