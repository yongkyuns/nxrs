import contextlib
import io
from pathlib import Path
import tomllib
import unittest

from stack_headroom import STACK_TASKS, check_stack_headroom


def snapshot(used, tracker_size=1000):
    names = [name for name, count in STACK_TASKS.items() for _ in range(count)]
    rows = [f'{pid} {tracker_size if name == "motion_tracker" else 1000} '
            f'{used if name == "motion_tracker" else 700} {name}'
            for pid, name in enumerate(names, 1)]
    return ('\n'.join(['PID   SIZE   USED   THREAD NAME', *rows]) + '\n').encode()


class StackHeadroomTests(unittest.TestCase):
    def test_entry_reservation_covers_retained_peak_and_native_overhead(self):
        # Run 45913615465 at 66c57797: 46 samples retained this peak in
        # coexist.log. Native reporting exposed 520 fewer usable bytes.
        observed_request, observed_size, observed_used = 14848, 14328, 12352
        with self.assertRaisesRegex(AssertionError, '1976/14328 B free'):
            check_stack_headroom(snapshot(observed_used, observed_size))

        manifest = Path(__file__).resolve().parents[3] / 'app/motion-tracker/Cargo.toml'
        request = tomllib.loads(manifest.read_text())['package']['metadata']['nxrs']['firmware']['stack-size']
        projected_size = request - (observed_request - observed_size)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            check_stack_headroom(snapshot(observed_used, projected_size))
        # This is a budget regression, not a new target stack measurement.
        self.assertIn('PASS: motion_tracker', output.getvalue())

    def test_headroom_boundaries_use_the_highest_recorded_usage(self):
        for used, status in [(800, 'PASS'), (801, 'WARN'), (850, 'WARN')]:
            with self.subTest(used=used), contextlib.redirect_stdout(io.StringIO()) as output:
                check_stack_headroom(snapshot(used) + snapshot(700))
                self.assertIn(f'{status}: motion_tracker', output.getvalue())
        with self.assertRaisesRegex(AssertionError, 'below the 15% stack headroom floor'):
            check_stack_headroom(snapshot(851) + snapshot(700))

    def test_missing_acquisition_or_fusion_worker_cannot_pass(self):
        for name in ('imu-acquire', 'fusion-service'):
            with self.subTest(name=name):
                incomplete = snapshot(800).replace(f' {name}\n'.encode(), b' absent\n', 1)
                with self.assertRaisesRegex(AssertionError, 'never observed all tracker tasks'):
                    check_stack_headroom(incomplete)

    def test_fusion_peak_cannot_be_hidden_by_a_later_lower_sample(self):
        peak = snapshot(700).replace(b' 700 fusion-service\n', b' 851 fusion-service\n')
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(AssertionError, r'fusion-service .*below the 15% stack headroom floor'):
                check_stack_headroom(peak + snapshot(700))

    def test_zero_stack_sample_is_rejected_even_after_a_valid_peak(self):
        complete = snapshot(700)
        cellular = next(row for row in complete.splitlines() if row.endswith(b' cellular'))
        pid = cellular.split()[0]
        for row in (cellular.replace(b' 700 ', b' 0 '), pid + b' 0 0 cellular'):
            terminal = b'PID   SIZE   USED   THREAD NAME\n' + row + b'\n'
            with self.subTest(row=row), self.assertRaisesRegex(AssertionError, 'invalid stack sample'):
                check_stack_headroom(complete + terminal)

    def test_playback_cannot_omit_one_of_its_two_acquisition_workers(self):
        required = {'motion_tracker': 1, 'fusion-service': 1, 'imu-acquire': 2, 'gnss-acquire': 1}
        with contextlib.redirect_stdout(io.StringIO()):
            rows = check_stack_headroom(snapshot(700), required)
        self.assertEqual(len(rows), 5)
        incomplete = snapshot(700).replace(b' imu-acquire\n', b' absent\n', 1)
        with self.assertRaisesRegex(AssertionError, 'never observed all tracker tasks'):
            check_stack_headroom(incomplete, required)
