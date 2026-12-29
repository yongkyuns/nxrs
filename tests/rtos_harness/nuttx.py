"""Shared NuttX qualification build entry and shell checks."""

from pathlib import Path
import subprocess


def build_firmware(output, *selection, helpers=(), overlays=()):
    """Run the normal firmware build; callers select their own profile and fixtures."""
    root = Path(__file__).resolve().parents[2]
    args = ["cargo", "nxrs", "build", *selection, "--out", str(output.resolve())]
    for helper in helpers:
        args.extend(["--target-c-source", str(helper)])
    for overlay in overlays:
        args.extend(["--overlay", str(overlay)])
    subprocess.run(args, cwd=root, check=True)


def verify_identity(command):
    """Query the running shell; an optional startup greeting is not identity.

    The caller sends one fresh command and returns only its response through
    the next prompt. The command echo itself cannot satisfy the exact line.
    """
    response = command("uname")
    if response.replace("\r", "").splitlines().count("NuttX") != 1:
        raise ValueError("missing or duplicate NuttX uname response")
    return response
