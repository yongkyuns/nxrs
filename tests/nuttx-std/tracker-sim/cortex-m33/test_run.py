import unittest

from run import allocation_requests, cpu_load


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


class AllocationRequestTests(unittest.TestCase):
    metadata = {'time': {'duration_us': 240_000_000}, 'gnss_gaps': [
        {'previous_relative_us': 117_000_000, 'next_relative_us': 176_000_000},
    ]}

    def test_steady_worker_counts_reject_real_and_missing_allocations(self):
        row = ('REPLAY_ALLOC begin_ms=1000 end_ms=239100 imu=0 gnss=0 fusion=0 total=52\n'
               'REPLAY_ALLOC_EOF imu=1 gnss=1 fusion=0 total=4')
        self.assertEqual(allocation_requests(row, self.metadata)['all_heap_requests'], 52)
        for invalid in ('', row.replace('imu=0', 'imu=1'), row.replace('gnss=0', 'gnss=1'),
                        row.replace('fusion=0', 'fusion=1'), row.replace('begin_ms=1000', 'begin_ms=118000'),
                        row.replace('end_ms=239100', 'end_ms=175000'), row.splitlines()[0]):
            with self.subTest(invalid=invalid), self.assertRaises(AssertionError):
                allocation_requests(invalid, self.metadata)
