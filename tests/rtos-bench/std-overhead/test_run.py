import unittest

from run import verify


class OracleTests(unittest.TestCase):
    def test_stdout_requires_exact_record_and_successful_exit(self):
        status = "NXRS_STATUS_0\n"
        verify("fmt-stdout", "normal", "samples=42\n", status, False)
        for output in ("samples=41\n", "samples=42\nsamples=42\n"):
            with self.assertRaises(ValueError):
                verify("fmt-stdout", "normal", output, status, False)
        with self.assertRaises(ValueError):
            verify("fmt-stdout", "normal", "samples=42\n", "NXRS_STATUS_1\n", False)

    def test_heap_requires_all_phases_in_order_and_only_in_observed_builds(self):
        status = "NXRS_STATUS_0\n"
        samples = "HEAP 0 00000010\nHEAP 1 00000020\nHEAP 2 00000010\n"
        self.assertEqual(verify("fs-file", "normal", samples, status, True)["heap_used_bytes"],
                         [16, 32, 16])
        for output in (samples.replace("HEAP 1", "HEAP 2"), samples.splitlines()[0],
                       samples.replace("00000020", "no"), samples + samples):
            with self.assertRaises(ValueError):
                verify("fs-file", "normal", output, status, True)
        with self.assertRaises(ValueError):
            verify("fs-file", "normal", samples, status, False)

    def test_hard_fault_requires_the_target_fault_and_no_shell_return(self):
        fault = "Assertion failed panic: at file: armv8-m/arm_hardfault.c:147 task: std_case"
        args = ("panic", "fault")
        result = verify(*args, fault, "", False, fault_kind="hard-fault")
        self.assertEqual(result["outcome"], "kernel-hard-fault")
        with self.assertRaises(ValueError):
            verify(*args, fault, "NXRS_STATUS_1\n", False, fault_kind="hard-fault")
        with self.assertRaises(ValueError):
            verify(*args, "no serial output", "", False, fault_kind="hard-fault")
        with self.assertRaises(ValueError):
            verify(*args, "failed", "NXRS_STATUS_1\n", False, fault_kind="reported-panic")
