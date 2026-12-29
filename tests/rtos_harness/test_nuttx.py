"""Identity checks must work without a greeting and reject prompt-only boots."""
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from rtos_harness.nuttx import build_firmware, verify_identity


class FirmwareBuildTests(unittest.TestCase):
    def test_fixture_uses_the_normal_build_entry(self):
        root = Path(__file__).resolve().parents[2]
        out = root / "target/fixture"
        with patch("rtos_harness.nuttx.subprocess.run") as run:
            build_firmware(out, "--app", "std-demo", "--profile", "nrf52840-dk-rtc",
                           helpers=("tests/native.c",), overlays=("tests/example.overlay.toml",))
        run.assert_called_once_with(
            ["cargo", "nxrs", "build", "--app", "std-demo", "--profile", "nrf52840-dk-rtc",
             "--out", str(out), "--target-c-source", "tests/native.c",
             "--overlay", "tests/example.overlay.toml"], cwd=root, check=True)


class NuttxIdentityTests(unittest.TestCase):
    def test_fresh_uname_without_boot_greeting(self):
        command = Mock(return_value="uname\r\nNuttX\r\nnsh> ")
        self.assertEqual(verify_identity(command), command.return_value)
        command.assert_called_once_with("uname")

    def test_banner_prompt_echo_and_other_os_are_not_a_response(self):
        for response in ("nsh> ", "uname\r\nnsh> ",
                         "NuttShell (NSH)\r\nnsh> ", "uname\nLinux\nnsh> ",
                         "NuttX\nNuttX\nnsh> ", "text NuttX\nnsh> "):
            with self.subTest(response=response), self.assertRaises(ValueError):
                verify_identity(Mock(return_value=response))

    def test_transport_failure_is_not_hidden(self):
        with self.assertRaises(TimeoutError):
            verify_identity(Mock(side_effect=TimeoutError))


if __name__ == "__main__":
    unittest.main()
