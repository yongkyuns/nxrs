import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'deploy'))
import observability
import strict_vpn


class Observability(unittest.TestCase):
    def test_opt_in_keeps_services_private_and_independent(self):
        files = strict_vpn.services(include_ingest=True)
        files['mediamtx.json'] = json.dumps(strict_vpn.media_config('10.77.0.1'))
        original = dict(files)
        cameras, trackers = observability.ports({}, {'camera': '192.168.1.2:8443'}, ['tracker=19100'])
        extra = observability.files(cameras, trackers, files)
        media = json.loads(files['mediamtx.json'])
        self.assertEqual(media['metricsAddress'], '127.0.0.1:9998')
        self.assertEqual(media['authHTTPExclude'], [{'action': 'metrics', 'path': ''}])
        self.assertEqual(files['nxrs-monitor.target'], original['nxrs-monitor.target'])
        self.assertEqual(files['nxrs-control.service'], original['nxrs-control.service'])
        self.assertIn('--metrics-port 19000\n', files['nxrs-ingest.service'])
        jobs = json.loads(extra['prometheus.yml'])['scrape_configs']
        self.assertTrue(all(t.startswith('127.0.0.1:') for j in jobs for c in j['static_configs'] for t in c['targets']))
        self.assertIn({'targets': ['127.0.0.1:19100'], 'labels': {'device': 'tracker'}}, jobs[-1]['static_configs'])
        for name in ('nxrs-home-cam', 'nxrs-motion-tracker', 'nxrs-gateway'):
            dashboard = json.loads(extra[f'{name}.json'])
            self.assertEqual(dashboard['uid'], name)
            self.assertTrue(dashboard['panels'])
        self.assertNotIn('prometheus', files['nxrs-monitor.target'])

    def test_observability_ports_reject_collision_and_invalid_identity(self):
        for trackers in (['name=9090'], ['name=19100', 'again=19100'], ['bad/id=19100']):
            with self.assertRaises(ValueError):
                observability.ports({}, None, trackers)
        with self.assertRaises(ValueError):
            observability.ports({'front': {'camera': '192.168.1.2:8443', 'bootstrap': {'listen': '0.0.0.0:9998'}}}, None, [])


if __name__ == '__main__':
    unittest.main()
