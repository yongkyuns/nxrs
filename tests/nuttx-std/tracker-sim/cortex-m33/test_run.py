import unittest

from run import cpu_load


class CpuLoadTests(unittest.TestCase):
    def test_guest_idle_and_fusion_counters(self):
        text = '\n'.join(f'REPLAY_CPU elapsed_us={i*10_000_000} idle_us={i*8_000_000} fusion_us={i*1_000_000}' for i in range(25))
        result = cpu_load(text)
        self.assertAlmostEqual(result['mean_busy_percent'], 20)
        self.assertAlmostEqual(result['mean_fusion_percent'], 10)
        self.assertEqual(result['virtual_seconds'], 240)

    def test_unavailable_counters_do_not_become_full_cpu_load(self):
        text = '\n'.join(f'REPLAY_CPU elapsed_us={i*10_000_000} idle_us=0 fusion_us=0' for i in range(25))
        with self.assertRaisesRegex(AssertionError, 'did not advance'):
            cpu_load(text)
