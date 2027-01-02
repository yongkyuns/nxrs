"""Production recovery policy, device isolation, persistence and rendering."""
import json
from pathlib import Path
import ssl
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'deploy'))
import production
import watchdog


class ProductionWatchdog(unittest.TestCase):
    def setUp(self):
        self.control = {'cameras': [{'camera_id': 'one', 'stream_path': 'one'},
                                    {'camera_id': 'two', 'stream_path': 'two'}]}
        self.settings = {'origin': 'https://camera.test:8443', 'gateway_address': '10.1.0.1',
                         'cameras': [{'id': 'one', 'detections': True}, {'id': 'two', 'detections': False}]}
        self.health = {'version': 1, 'persistence_healthy': True, 'media_control_ready': True,
                       'rtsp_control_ready': True, 'cameras': [{'id': 'one', 'detection_fresh': True}]}
        self.paths = {name: {'ready': True, 'source': {'id': name}, 'bytesReceived': 100}
                      for name in ['one', 'two']}
        self.state = {}
        self.states = {unit: 'active' for unit in [watchdog.GROUP, *watchdog.CORE,
                                                  'nxrs-ingest-one.service', 'nxrs-ingest-two.service']}
        self.https = lambda _: {'status': 'ok'}

    def tick(self, now):
        self.state, report = watchdog.evaluate(self.settings, self.control, {}, self.state, now,
            get_units=lambda _: self.states, get_internal=lambda _: self.health,
            get_media=lambda _: self.paths, get_https=self.https)
        return report

    def test_watchdog_detects_hang_and_rate_limits_restarts(self):
        self.health = None
        actions = []
        for moment in range(0, 300, 5):
            actions.extend(self.tick(moment)['actions'])
        self.assertEqual(actions, [{'unit': watchdog.GROUP}] * 3)
        self.health = {'version': 1, 'persistence_healthy': True, 'media_control_ready': True,
                       'rtsp_control_ready': True, 'cameras': []}
        self.assertEqual(self.tick(305)['actions'], [])
        self.assertTrue(self.tick(310)['gateway']['control_ready'])

    def test_boot_transition_has_bounded_grace_and_metrics_are_operational_only(self):
        self.states[watchdog.GROUP] = 'activating'
        self.health = None
        for moment in range(0, 30, 5):
            self.assertEqual(self.tick(moment)['actions'], [])
        self.tick(30)
        self.tick(35)
        self.assertEqual(self.tick(40)['actions'], [{'unit': watchdog.GROUP}])
        report = self.tick(45)
        report['observed_unix_seconds'] = 123
        report['gateway']['storage_free_bytes'] = 100
        report['gateway']['memory_bytes'] = {'MemAvailable': 50}
        text = watchdog.metrics(report)
        self.assertIn('nxrs_gateway_observation_timestamp_seconds 123', text)
        self.assertIn('nxrs_device_state{device="one",kind="camera",state="stalled"} 1', text)
        self.assertNotIn('token', text)
        self.assertNotIn('source', text)

    def test_storage_failure_and_invalid_certificate_do_not_restart(self):
        self.health['persistence_healthy'] = False
        for moment in range(0, 60, 5):
            self.assertEqual(self.tick(moment)['actions'], [])
        self.health['persistence_healthy'] = True
        def invalid(_):
            raise ssl.SSLCertVerificationError('invalid')
        self.https = invalid
        for moment in range(60, 120, 5):
            report = self.tick(moment)
            self.assertTrue(report['gateway']['tls_invalid'])
            self.assertEqual(report['actions'], [])

    def test_individual_source_stall_cannot_restart_healthy_neighbor(self):
        self.tick(0)
        actions = []
        for moment in range(5, 50, 5):
            self.paths['two']['bytesReceived'] += 50
            report = self.tick(moment)
            actions.extend(report['actions'])
        self.assertEqual(report['devices'][0]['state'], 'stalled')
        self.assertEqual(report['devices'][1]['state'], 'healthy')
        self.assertEqual(actions, [{'unit': 'nxrs-ingest-one.service'}])
        self.paths['one'] = {'ready': True, 'source': {'id': 'new'}, 'bytesReceived': 5}
        self.assertEqual(self.tick(50)['devices'][0]['state'], 'starting')
        self.paths['one']['bytesReceived'] = 20
        self.assertEqual(self.tick(55)['devices'][0]['state'], 'healthy')

    def test_offline_device_and_inactive_service_are_independent(self):
        self.paths.pop('one')
        self.states['nxrs-ingest-two.service'] = 'failed'
        for now in (0, 5):
            self.assertEqual(self.tick(now)['actions'], [])
        self.assertEqual(self.tick(10)['actions'], [{'unit': 'nxrs-ingest-two.service'}])
        self.states['nxrs-ingest-two.service'] = 'active'
        self.paths['two']['bytesReceived'] += 50
        self.assertEqual(self.tick(15)['actions'], [])
        self.paths['one'] = {'ready': True, 'source': {'id': 'rebooted'}, 'bytesReceived': 100}
        self.assertEqual(self.tick(20)['actions'], [])


    def test_many_offline_devices_get_bounded_recovery_without_starvation(self):
        for name in ['three', 'four']:
            self.control['cameras'].append({'camera_id': name, 'stream_path': name})
            self.settings['cameras'].append({'id': name, 'detections': False})
            self.states[f'nxrs-ingest-{name}.service'] = 'active'
        self.paths.clear()
        self.tick(0)
        self.assertEqual(self.tick(55)['actions'], [])
        self.tick(60)
        self.tick(65)
        first = self.tick(70)['actions']
        second = self.tick(75)['actions']
        self.assertEqual(len(first), 2)
        self.assertEqual(len(second), 2)
        self.assertEqual(len({action['unit'] for action in first + second}), 4)

    def test_tracker_archive_progress_is_schema_independent(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / 'device.nxl'
            spec = {'archive': archive, 'deadline': 30}
            self.assertEqual(watchdog.telemetry_progress(spec, {}, 0)[1]['state'], 'offline')
            archive.write_bytes(b'record')
            state, status = watchdog.telemetry_progress(spec, {}, 5)
            self.assertEqual(status['state'], 'starting')
            with archive.open('ab') as stream:
                stream.write(b'more')
            state, status = watchdog.telemetry_progress(spec, state, 10)
            self.assertEqual(status['state'], 'healthy')
            self.assertEqual(watchdog.telemetry_progress(spec, state, 41)[1]['state'], 'stalled')

    def test_production_render_uses_existing_enrollment_without_mutating_it(self):
        with tempfile.TemporaryDirectory() as root:
            bundle, output = Path(root)/'strict', Path(root)/'production'
            bundle.mkdir()
            files = {'deployment.json': {'version': 1, 'mode': 'strict', 'cameras': ['one', 'two']},
                     'config.json': {**self.control, 'media_origins': ['https://camera.test:8443']},
                     'mediamtx.json': {'webrtcLocalUDPAddress': '10.1.0.1:8189'}}
            for name in ['one', 'two']:
                files[f'ingest-{name}.json'] = {'allow_insecure_camera_http': False,
                    'bootstrap': {'camera_id': name, 'directory': f'/var/lib/nxrs-ingest-{name}/authority'}}
            for name, value in files.items():
                (bundle/name).write_text(json.dumps(value))
            before = {p.name: p.read_bytes() for p in bundle.iterdir()}
            production.render(bundle, output)
            self.assertEqual(before, {p.name: p.read_bytes() for p in bundle.iterdir()})
            self.assertEqual(len(watchdog.read_json(output/'monitor.json')['cameras']), 2)
            self.assertIn('TimeoutStartSec=45', (output/'nxrs-watchdog.service').read_text())
            self.assertIn('OnUnitInactiveSec=5', (output/'nxrs-watchdog.timer').read_text())
            self.assertEqual((output/'monitor.json').stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                production.render(bundle, output)
            files['ingest-one.json']['allow_insecure_camera_http'] = True
            (bundle/'ingest-one.json').write_text(json.dumps(files['ingest-one.json']))
            with self.assertRaises(ValueError):
                production.render(bundle, Path(root)/'bad')

    def test_recovery_only_allows_named_units(self):
        with patch.object(watchdog, 'systemctl') as run:
            with self.assertRaises(ValueError):
                watchdog.restart('sshd.service', [watchdog.GROUP])
            run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
