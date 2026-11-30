"""Independent controls for the QEMU RAMLOG delivery oracle."""
import unittest

from ram_syslog import MARKERS, NATIVE, RUST, Witness, check_console


def chunk(seq, payload):
    return {'kind': 'syslog', 'seq': seq, 'hex': payload.hex()}


class WitnessTests(unittest.TestCase):
    def test_all_markers_required_and_split_chunks(self):
        witness = Witness()
        for seq, marker in enumerate(MARKERS):
            witness.accept(1, chunk(2 * seq, marker[:7]))
            self.assertFalse(witness.has(1, marker))
            witness.accept(1, chunk(2 * seq + 1, marker[7:]))
        self.assertTrue(witness.has(1, *MARKERS))
        self.assertFalse(witness.has(2, *MARKERS))

    def test_never_join_sessions_or_missing_chunk(self):
        witness = Witness()
        witness.accept(1, chunk(1, NATIVE[:7]))
        witness.accept(2, chunk(2, NATIVE[7:]))
        witness.accept(1, chunk(3, NATIVE[7:]))
        self.assertFalse(witness.has(1, NATIVE))
        self.assertFalse(witness.has(2, NATIVE))

    def test_wrapping_sequence_and_unrelated_summary(self):
        witness = Witness()
        witness.accept(1, chunk(2**64 - 1, RUST[:7]))
        witness.accept(1, {'kind': 'summary'})
        witness.accept(1, chunk(0, RUST[7:]))
        self.assertTrue(witness.has(1, RUST))

    def test_wrong_pin_rejects_both_record_types(self):
        for sample in (chunk(0, NATIVE), {'kind': 'summary'}):
            with self.assertRaises(AssertionError):
                Witness(reject=True).accept(1, sample)

    def test_console_markers_are_failures(self):
        check_console(b'nsh>\n{"v":1,"kind":"summary"}\n')
        for marker in (*MARKERS, b'panicked at'):
            with self.assertRaises(AssertionError):
                check_console(b'console\n' + marker)


if __name__ == '__main__':
    unittest.main()
