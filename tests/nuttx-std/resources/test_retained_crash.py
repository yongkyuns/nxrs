"""Exercise the reset console reader with fragmented UART output."""
import io
from pathlib import Path
import runpy
import unittest
from unittest.mock import Mock, call, patch


RUNNER = runpy.run_path(str(Path(__file__).with_name("retained-crash.py")))


class PromptTests(unittest.TestCase):
    def test_waits_for_readline_after_every_split_of_the_prompt(self):
        prefix = b"retained status mentioning nsh>\r\n"
        prompt = b"nsh> \x1b[K"
        for split in range(len(prompt)):
            with self.subTest(split=split):
                log = io.BytesIO()
                sel = Mock()
                sel.select.return_value = [object()]
                with patch("os.read", side_effect=[prefix + prompt[:split], prompt[split:]]):
                    self.assertEqual(RUNNER["read_prompt"](sel, Mock(), log), prefix + prompt)
                self.assertEqual(log.getvalue(), prefix + prompt)

    def test_truncated_prompt_is_not_ready(self):
        sel = Mock()
        sel.select.return_value = [object()]
        with patch("os.read", side_effect=[b"nsh> \x1b[", b""]):
            with self.assertRaisesRegex(AssertionError, "no NuttShell prompt"):
                RUNNER["read_prompt"](sel, Mock(), io.BytesIO())

    def test_command_waits_for_each_echo_before_sending_the_next_byte(self):
        proc = Mock()
        sel = Mock()
        sel.select.return_value = [object()]
        chunks = iter([(1, b"a"), (2, b"b"), (3, b"\r\n"), (3, b"nsh> \x1b[K")])

        def read(*_):
            count, data = next(chunks)
            self.assertEqual(proc.stdin.write.call_args_list,
                             [call(byte) for byte in (b"a", b"b", b"\n")[:count]])
            return data

        with patch("os.read", side_effect=read):
            self.assertEqual(RUNNER["send_command"](proc, sel, io.BytesIO(), "ab"),
                             b"ab\r\nnsh> \x1b[K")

    def test_wrong_echo_never_submits_the_command(self):
        proc = Mock()
        sel = Mock()
        sel.select.return_value = [object()]
        with patch("os.read", return_value=b"x"):
            with self.assertRaises(AssertionError):
                RUNNER["send_command"](proc, sel, io.BytesIO(), "ab")
        proc.stdin.write.assert_called_once_with(b"a")


if __name__ == "__main__":
    unittest.main()
