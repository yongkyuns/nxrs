import contextlib
import copy
import io
import re
import unittest

from fusion_playback import resources, validate as validate_with_receipt


METADATA = {
    'schema': 'nxrs-sensor-playback-v1', 'dataset_id': 'recorded-drive',
    'output': {'path': 'recorded-drive.bin', 'sha256': 'ab' * 32},
    'time': {'duration_us': 30_000_000},
    'streams': {'imu': {'rows': 3000}, 'gnss': {'rows': 42}},
    'gnss_gaps': [{'previous_relative_us': 10_000_000,
                   'next_relative_us': 20_000_000, 'gap_us': 10_000_000}],
}
RECEIPT = {
    'version': 1, 'graph': {'aliases': {'imu': 'onboard', 'imu_secondary': 'imu'}},
    'data': {'playback': {'dataset': 'recorded-drive.bin'}},
    'dependencies': [{'path': '/build/recorded-drive.bin', 'sha256': 'ab' * 32}],
}
START = ('[INFO imu::playback] playback id=onboard capture_us=1000000 '
         'duration_us=30000000 imu_records=3000 gnss_records=42\n')
SECOND_START = START.replace('id=onboard', 'id=imu')
STOP = ('[INFO motion-tracker::fusion] stopped inputs=6042 outputs=600 '
        'continuity_resets=0\n')


def validate(metadata, text):
    return validate_with_receipt(metadata, text, RECEIPT)


def transcript(transform=lambda lane, row: row):
    rows = [START, SECOND_START]
    for seconds, gnss in [(5, 10), (7, 14), (12, 21), (18, 21), (22, 25), (29, 39)]:
        for lane in (1, 2):
            usable = 'false' if 10 < seconds < 20 else 'true'
            row = (f'[INFO motion-tracker::fusion] IMU {lane} Running, fresh=true, '
                   f'usable={usable}, tilt=true, yaw=true, t_us=Some({(seconds + 1) * 1000000}), '
                   f'seq={seconds * 100}/{gnss}, gaps=0, rejected=0/0, issue=None\n')
            rows.append(transform(lane, row))
    return ''.join(rows) + STOP


def console():
    heaps = ('     total used free maxused maxfree nused nfree name\n'
             '8388608 100000 8288608 150000 8100000 100 5 Umem\n'
             '300000 30000 270000 40000 250000 50 2 Kmem\n')
    return ('NXRS_PLAYBACK_HEAP before\n' + heaps +
            'NXRS_PLAYBACK_HEAP active\n' + heaps +
            'PID   SIZE   USED   THREAD NAME\n'
            '1 16000 12000 motion_tracker\n'
            '2 131072 60000 fusion-service\n'
            '3 3500 2000 imu-acquire\n'
            '4 3500 2000 imu-acquire\n'
            '5 4500 3000 gnss-acquire\n' +
            'NXRS_PLAYBACK_HEAP after\n' + heaps)


class FusionPlaybackTests(unittest.TestCase):
    def test_both_lanes_compute_through_outage_even_when_health_withholds_selection(self):
        result = validate(METADATA, transcript())
        self.assertEqual([lane['outage_pose_reports'] for lane in result['lanes']], [2, 2])
        self.assertEqual(result['inputs'], 6042)
        self.assertEqual(result['outage_relative_us'], [10_000_000, 20_000_000])
        self.assertEqual(result['device_ids'], ['imu', 'onboard'])

    def test_single_configured_imu_requires_its_complete_playback(self):
        receipt = copy.deepcopy(RECEIPT)
        del receipt['graph']['aliases']['imu_secondary']
        text = transcript(lambda lane, row: row if lane == 1 else '')
        text = text.replace(SECOND_START, '').replace('inputs=6042', 'inputs=3042')
        result = validate_with_receipt(METADATA, text, receipt)
        self.assertEqual(result['device_ids'], ['onboard'])
        self.assertEqual(result['inputs'], 3042)
        self.assertEqual(len(result['lanes']), 1)
        with contextlib.redirect_stdout(io.StringIO()):
            result = resources(console().replace('4 3500 2000 imu-acquire\n', ''), 1)
        self.assertEqual(sum(row['name'] == 'imu-acquire' for row in result['stack_peaks']), 1)

    def test_dataset_digest_and_both_configured_device_ids_are_bound_independently(self):
        for bad in (transcript().replace(SECOND_START, START),
                    transcript().replace('id=imu ', 'id=unknown ')):
            with self.assertRaisesRegex(AssertionError, 'configured IMU device'):
                validate(METADATA, bad)
        receipt = copy.deepcopy(RECEIPT)
        receipt['dependencies'][0]['sha256'] = 'cd' * 32
        with self.assertRaisesRegex(AssertionError, 'digest does not match'):
            validate_with_receipt(METADATA, transcript(), receipt)

    def test_one_working_filter_cannot_hide_a_stalled_secondary(self):
        def freeze(lane, row):
            if lane == 2:
                return re.sub(r'Some\(\d+\)', 'Some(6000000)', row)
            return row
        with self.assertRaisesRegex(AssertionError, 'IMU 2:'):
            validate(METADATA, transcript(freeze))

    def test_raw_input_delivery_and_shutdown_do_not_prove_initialization(self):
        with self.assertRaisesRegex(AssertionError, 'no estimator reports'):
            validate(METADATA, START + SECOND_START + STOP)

    def test_conflicting_capture_origins_cannot_share_one_pass(self):
        text = transcript().replace(START, START.replace('capture_us=1000000', 'capture_us=2000000'), 1)
        with self.assertRaisesRegex(AssertionError, 'conflicting playback capture clocks'):
            validate(METADATA, text)

    def test_premature_eof_and_queue_losses_fail(self):
        for old, new, message in [
            ('inputs=6042', 'inputs=6041', 'incomplete playback'),
            ('continuity_resets=0', 'continuity_resets=1', 'input continuity reset'),
            ('continuity_resets=0', 'continuity_resets=1', 'continuity reset'),
            ('rejected=0/0', 'rejected=0/1', 'rejected input'),
        ]:
            with self.subTest(new=new), self.assertRaisesRegex(AssertionError, message):
                validate(METADATA, transcript().replace(old, new))

    def test_reported_gnss_must_pause_and_then_recover(self):
        text = transcript().replace('seq=1800/21', 'seq=1800/22')
        with self.assertRaisesRegex(AssertionError, 'GNSS did not remain paused'):
            validate(METADATA, text)
        text = transcript().replace('seq=2200/25', 'seq=2200/21').replace('seq=2900/39', 'seq=2900/21')
        with self.assertRaisesRegex(AssertionError, 'GNSS did not resume'):
            validate(METADATA, text)

    def test_metadata_outage_and_final_pose_coverage_are_required(self):
        metadata = copy.deepcopy(METADATA)
        metadata['gnss_gaps'] = []
        with self.assertRaisesRegex(AssertionError, 'no GNSS outage'):
            validate(metadata, transcript())
        text = transcript().replace('t_us=Some(30000000)', 't_us=Some(24000000)')
        with self.assertRaisesRegex(AssertionError, 'did not advance to the end'):
            validate(METADATA, text)

    def test_full_delivery_allows_existing_eof_failure_but_not_a_later_panic(self):
        text = transcript() + ('IMU 2 Uninitialized, fresh=false, usable=false, tilt=false, '
                               'yaw=false, t_us=None, seq=3000/42, gaps=1, rejected=0/0, '
                               'issue=Some(SourceFailed)\n')
        result = validate(METADATA, text)
        self.assertEqual(result['lanes'][1]['terminal_sequences'], [3000, 42])
        with self.assertRaisesRegex(AssertionError, 'incomplete terminal input sequences'):
            validate(METADATA, text.replace('seq=3000/42', 'seq=2999/42'))
        with self.assertRaisesRegex(AssertionError, 'fatal diagnostic'):
            validate(METADATA, text + 'xtensa_debug_handler: Unhandled debug cause 0x8\n')

    def test_target_report_retains_both_heaps_and_actual_stack_peaks(self):
        with contextlib.redirect_stdout(io.StringIO()):
            result = resources(console())
        self.assertEqual(result['heaps']['active']['Umem']['total'], 8388608)
        self.assertEqual(result['heaps']['active']['Kmem']['maxfree'], 250000)
        fusion = next(row for row in result['stack_peaks'] if row['name'] == 'fusion-service')
        self.assertEqual(fusion['used'], 60000)
        self.assertIn('separate', result['cpu_timing'])

    def test_missing_target_measurements_or_one_acquisition_worker_fail(self):
        for text, error in [
            (console().replace('fusion-service', 'absent'), 'all tracker tasks'),
            (console().replace('imu-acquire', 'absent', 1), 'all tracker tasks'),
            (console().replace('NXRS_PLAYBACK_HEAP active', 'missing'), 'duplicate meminfo heap'),
        ]:
            with self.subTest(error=error), contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaisesRegex(AssertionError, error):
                    resources(text)


if __name__ == '__main__':
    unittest.main()
