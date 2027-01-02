import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'deploy'))
import strict_vpn
import vpn


class StrictDeploymentTests(unittest.TestCase):
    def test_strict_services_preserve_hardening_and_bind_failstop_group(self):
        units = strict_vpn.services()
        for name in ['nxrs-control', 'nxrs-media', 'nxrs-proxy']:
            unit = units[name + '.service']
            for directive in ['NoNewPrivileges=yes', 'ProtectSystem=strict', 'ProtectHome=yes',
                              'PrivateDevices=yes', 'CapabilityBoundingSet=', 'Restart=no',
                              'PartOf=nxrs-monitor.target', 'Requires=wg-quick@wg-nxrs.service nxrs-firewall.service']:
                self.assertIn(directive, unit)
            self.assertNotIn('WantedBy=multi-user.target', unit)
            self.assertNotIn('ExecStartPre=/usr/bin/python', unit)
        control = units['nxrs-control.service']
        self.assertIn('--security /run/nxrs-control/security.json', control)
        self.assertIn('ExecStartPre=/usr/bin/install -m 0600 %d/security /run/nxrs-control/security.json', control)
        self.assertIn('RuntimeDirectoryMode=0700', control)
        self.assertIn('DynamicUser=no', control)
        self.assertIn('StateDirectory=nxrs-control', control)
        self.assertIn('StateDirectoryMode=0700', control)
        for name in ['nxrs-media', 'nxrs-proxy']:
            self.assertIn('BindsTo=nxrs-control.service', units[name + '.service'])
            self.assertIn('After=nxrs-control.service', units[name + '.service'])
            self.assertIn('DynamicUser=yes', units[name + '.service'])
        self.assertIn('BindsTo=nxrs-control.service nxrs-media.service nxrs-proxy.service', units['nxrs-monitor.target'])
        self.assertIn('WantedBy=multi-user.target', units['nxrs-monitor.target'])

    @unittest.skipUnless(os.name == 'posix' and shutil.which('install'), 'Unix install tool')
    def test_staging_credential_has_private_mode_without_altering_source_or_state(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            source, target, state = root/'credential', root/'runtime', root/'revocations.json'
            source.write_bytes(b'test-only credential')
            source.chmod(0o440)  # Mode mask resembling named-user ACL credential access.
            state.write_bytes(b'{"version":1,"revoked":["lost_phone"]}')
            subprocess.run([shutil.which('install'), '-m', '0600', str(source), str(target)], check=True)
            self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o600)
            self.assertEqual(target.stat().st_nlink, 1)
            self.assertEqual(target.stat().st_uid, os.geteuid())
            self.assertEqual(target.read_bytes(), source.read_bytes())
            self.assertEqual(stat.S_IMODE(source.stat().st_mode), 0o440)
            self.assertEqual(json.loads(state.read_text())['revoked'], ['lost_phone'])

    def test_management_is_loopback_only_and_not_exempt_from_auth(self):
        config = strict_vpn.media_config('10.77.0.1')
        self.assertTrue(config['api'])
        self.assertEqual(config['apiAddress'], '127.0.0.1:9997')
        self.assertEqual(config['authHTTPExclude'], [])
        self.assertEqual(config['webrtcAdditionalHosts'], ['10.77.0.1'])
        self.assertNotIn('9997', vpn.nginx_config('camera.test', '10.77.0.1'))
        self.assertNotIn('9997', vpn.firewall('10.77.0.1', '10.77.0.2'))
        self.assertFalse(vpn.media_config('10.77.0.1')['api'])
        self.assertNotIn('--security', vpn.services()['nxrs-control.service'])

    def test_tracker_enrollment_is_private_and_observability_uses_existing_control(self):
        public = base64.b64encode(bytes(range(32))).decode()
        responses = [subprocess.CompletedProcess([], 0, stdout=b'private-test-key\n'),
                     subprocess.CompletedProcess([], 0, stdout=(public+'\n').encode())]
        with tempfile.TemporaryDirectory() as parent, patch.object(vpn.subprocess, 'run', side_effect=responses):
            root = Path(parent) / 'bundle'
            strict_vpn.generate(root, 'camera.test', '10.77.0.1', '10.77.0.2', 'endpoint.test', public,
                                trackers=['car-01'], observability=True)
            token_file = root/'tracker-car-01.token'
            config = json.loads((root/'config.json').read_text())
            tracker = config['trackers'][0]
            token = token_file.read_text().strip()
            self.assertEqual(tracker['token_sha256'], hashlib.sha256(token.encode()).hexdigest())
            self.assertEqual(tracker['archive_directory'], '/var/lib/nxrs-control/trackers/car-01')
            self.assertEqual(stat.S_IMODE(token_file.stat().st_mode), 0o600)
            self.assertNotIn(token, (root/'config.json').read_text())
            self.assertNotEqual(token, (root/'viewer.token').read_text().strip())
            proxy = (root/'nginx.conf').read_text()
            self.assertIn('proxy_set_header X-NXRS-Journal $http_x_nxrs_journal;', proxy)
            self.assertIn('proxy_set_header X-NXRS-Compression $http_x_nxrs_compression;', proxy)
            scrape = json.loads((root/'prometheus.yml').read_text())
            self.assertIn('nxrs-control', [job['job_name'] for job in scrape['scrape_configs']])

    def test_generated_credentials_are_distinct_private_and_no_state_is_reset(self):
        public = base64.b64encode(bytes(range(32))).decode()
        responses = [subprocess.CompletedProcess([], 0, stdout=b'private-test-key\n'),
                     subprocess.CompletedProcess([], 0, stdout=(public+'\n').encode())]
        with tempfile.TemporaryDirectory() as parent, patch.object(vpn.subprocess, 'run', side_effect=responses) as run:
            root = Path(parent) / 'bundle'
            strict_vpn.generate(root, 'camera.test', '10.77.0.1', '10.77.0.2', 'endpoint.test', public)
            self.assertEqual(run.call_count, 2)
            config = json.loads((root/'config.json').read_text())
            security = json.loads((root/'security.json').read_text())
            digest = hashlib.sha256(security['media_api_token'].encode()).hexdigest()
            self.assertNotEqual(digest, config['viewers'][0]['token_sha256'])
            self.assertNotEqual(digest, config['publishers'][0]['token_sha256'])
            self.assertEqual(security['revocations_file'], strict_vpn.STATE)
            self.assertFalse((root/'revocations.json').exists())
            self.assertEqual(json.loads((root/'deployment.json').read_text())['mode'], 'strict')
            if os.name == 'posix':
                self.assertEqual(stat.S_IMODE(root.stat().st_mode), 0o700)
                for file in root.iterdir():
                    self.assertEqual(stat.S_IMODE(file.stat().st_mode), 0o600)
            original = (root/'security.json').read_bytes()
            with self.assertRaises(FileExistsError):
                strict_vpn.generate(root, 'camera.test', '10.77.0.1', '10.77.0.2', 'endpoint.test', public)
            self.assertEqual((root/'security.json').read_bytes(), original)
            self.assertEqual(run.call_count, 2)

    def camera_manifest(self):
        return {
            'site_id': 'home', 'gateway_id': 'gateway',
            'cameras': [
                {'id': 'front', 'name': 'Front', 'source': 'physical', 'camera': '192.168.1.2:8443',
                 'bootstrap_port': 18444, 'width': 320, 'height': 240},
                {'id': 'back', 'name': 'Back', 'source': 'physical', 'camera': '192.168.1.3:8443',
                 'bootstrap_port': 18445, 'width': 640, 'height': 480, 'detections': False},
            ],
        }

    def test_multiple_cameras_have_independent_enrollment_and_media_routes(self):
        public = base64.b64encode(bytes(range(32))).decode()
        responses = [subprocess.CompletedProcess([], 0, stdout=b'private-test-key\n'),
                     subprocess.CompletedProcess([], 0, stdout=(public+'\n').encode())]
        with tempfile.TemporaryDirectory() as parent, patch.object(vpn.subprocess, 'run', side_effect=responses):
            root = Path(parent)/'bundle'
            strict_vpn.generate(root, 'camera.test', '10.77.0.1', '10.77.0.2', 'endpoint.test', public,
                                cameras=self.camera_manifest(), recording_volume='42d890ef-5868-4f81-ab3a-fdbc08c88919',
                                observability=True, tracker_metrics=['Tracker01=19100'])
            control = json.loads((root/'config.json').read_text())
            media = json.loads((root/'mediamtx.json').read_text())
            self.assertEqual(control['viewers'][0]['camera_ids'], ['front', 'back'])
            self.assertEqual(set(media['paths']), {'front', 'back'})
            self.assertTrue(media['metrics'])
            self.assertEqual(media['metricsAddress'], '127.0.0.1:9998')
            manifest = json.loads((root/'deployment.json').read_text())
            self.assertEqual(manifest['observability']['camera_metrics_ports'], {'back': 19000, 'front': 19001})
            self.assertEqual(manifest['observability']['tracker_metrics_ports'], {'Tracker01': 19100})
            self.assertFalse((root/'publisher.token').exists())
            self.assertFalse((root/'revocations.json').exists())
            hashes = {control['viewers'][0]['token_sha256']}
            for index, camera in enumerate(control['cameras']):
                camera_id = camera['camera_id']
                ingest = json.loads((root/f'ingest-{camera_id}.json').read_text())
                token = (root/f'publisher-{camera_id}.token').read_text().strip()
                digest = hashlib.sha256(token.encode()).hexdigest()
                self.assertNotIn(digest, hashes)
                hashes.add(digest)
                publisher = control['publishers'][index]
                self.assertEqual(publisher, dict(username=ingest['publisher_user'], camera_id=camera_id,
                                                 token_sha256=digest))
                self.assertEqual(camera['whep_endpoint'], f'https://camera.test:8443/{camera_id}/whep')
                self.assertEqual(ingest['stream_path'], camera_id)
                self.assertFalse(ingest['allow_insecure_camera_http'])
                self.assertEqual(ingest['bootstrap']['camera_id'], camera_id)
                self.assertEqual(ingest['bootstrap']['listen'], f'0.0.0.0:{18444+index}')
                self.assertEqual(ingest['bootstrap']['directory'], f'/var/lib/nxrs-ingest-{camera_id}/authority')
                self.assertEqual('detections' in ingest, index == 0)
                self.assertTrue(media['paths'][camera_id]['record'])
                proxy = (root/'nginx.conf').read_text()
                self.assertIn(f'location = /{camera_id}/whep', proxy)
                self.assertIn(f'/{camera_id}/whep/[A-Za-z0-9_-]', proxy)
                unit = (root/f'nxrs-ingest-{camera_id}.service').read_text()
                init = (root/f'nxrs-enroll-{camera_id}.service').read_text()
                for text in (unit, init):
                    self.assertIn(f'User=nxrs-ingest-{camera_id}', text)
                    self.assertIn(f'StateDirectory=nxrs-ingest-{camera_id}', text)
                    self.assertIn(f'/etc/nxrs-monitor/ingest-{camera_id}.json', text)
                self.assertIn(f'/etc/nxrs-monitor/publisher-{camera_id}.token', unit)
                self.assertIn('--require-camera-tls --check-config', unit)
                self.assertIn(f'--metrics-port {manifest["observability"]["camera_metrics_ports"][camera_id]}', unit)
                self.assertNotIn('--metrics-port', init)
                self.assertIn('--init-bootstrap', init)
                self.assertNotIn('--init-bootstrap', unit)
                self.assertIn(f'Wants=nxrs-ingest-{camera_id}.service', (root/'nxrs-monitor.target').read_text())
            self.assertNotIn('location = /reference/whep', (root/'nginx.conf').read_text())
            self.assertEqual(json.loads((root/'deployment.json').read_text())['cameras'], ['front', 'back'])
            for file in root.iterdir():
                self.assertEqual(stat.S_IMODE(file.stat().st_mode), 0o600)

    def test_invalid_camera_manifest_refused_before_rendering(self):
        for update in ({'id': 'front'}, {'id': '../back'}, {'id': 'x'*20},
                       {'bootstrap_port': 18444}, {'bootstrap_port': 8443}, {'bootstrap_port': True},
                       {'camera': '192.168.1.2:8443'}, {'camera': '8.8.8.8:8443'},
                       {'camera': '127.0.0.1:18444'},
                       {'width': 319}, {'source': 'unknown'}, {'name': ''}, {'unexpected': True}):
            manifest = self.camera_manifest()
            manifest['cameras'][1].update(update)
            with self.subTest(update=update), patch.object(vpn, 'generate') as base, self.assertRaises(ValueError):
                strict_vpn.generate(Path('/unused'), 'camera.test', 'a', 'b', 'e', 'k', cameras=manifest)
            base.assert_not_called()

    def test_large_unicode_catalog_fits_the_rust_configuration_limit(self):
        from init_reference import initialize
        from ingest_service import camera_configurations
        home = self.camera_manifest()
        home['cameras'] = [
            dict(home['cameras'][0], id=f'camera-{index}', name='📷'*128,
                 camera=f'192.168.1.{index+1}:8443', bootstrap_port=19000+index)
            for index in range(64)
        ]
        catalog, _ = camera_configurations(home)
        with tempfile.TemporaryDirectory() as parent:
            root = Path(parent)/'bundle'
            path = initialize(root, 'https://camera.test:8443', catalog)
            self.assertLessEqual(path.stat().st_size, 65536)
            self.assertEqual(len(json.loads(path.read_text())['cameras']), 64)

    def test_template_drift_fails_instead_of_silently_disabling_security(self):
        with self.assertRaises(ValueError):
            strict_vpn.replace_once('no match', 'old', 'new')
        with self.assertRaises(ValueError):
            strict_vpn.replace_once('old old', 'old', 'new')


@unittest.skipUnless(os.name == 'posix', 'Unix state provisioning')
class StateInitializationTests(unittest.TestCase):
    def test_explicit_empty_private_seed_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            strict_vpn.initialize_state(root)
            path = root/'revocations.json'
            self.assertEqual(json.loads(path.read_text()), {'version': 1, 'revoked': []})
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            path.write_text('{"version":1,"revoked":["lost_phone"]}')
            before = path.read_bytes()
            with self.assertRaises(FileExistsError):
                strict_vpn.initialize_state(root)
            self.assertEqual(path.read_bytes(), before)

    def test_missing_corrupt_and_leftover_state_are_not_repaired(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            with self.assertRaises(OSError):
                strict_vpn.initialize_state(root/'missing')
            for filename in ['revocations.json', '.nxrs-revocations.lock', '.nxrs-initializing', 'backup.json']:
                path = root/filename
                path.write_text('corrupt or previous enrollment')
                with self.assertRaises(FileExistsError):
                    strict_vpn.initialize_state(root)
                self.assertEqual(path.read_text(), 'corrupt or previous enrollment')
                path.unlink()

    def test_symlinks_and_public_directories_rejected(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            link = root/'link'
            link.symlink_to(root)
            with self.assertRaises(OSError):
                strict_vpn.initialize_state(link)
            link.unlink()
            root.chmod(0o755)
            with self.assertRaises(ValueError):
                strict_vpn.initialize_state(root)
            self.assertEqual(list(root.iterdir()), [])

    def test_failed_sync_keeps_marker_and_blocks_automatic_retry(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            with patch.object(strict_vpn.os, 'fsync', side_effect=OSError('test sync failure')):
                with self.assertRaises(OSError):
                    strict_vpn.initialize_state(root)
            self.assertTrue((root/'.nxrs-initializing').exists())
            with self.assertRaises(FileExistsError):
                strict_vpn.initialize_state(root)


if __name__ == '__main__':
    unittest.main()
