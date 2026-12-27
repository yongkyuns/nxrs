#!/usr/bin/env python3
"""Run the actual NuttX HCI proxies across a pair of SIM RPTUN processes."""
import argparse
import ctypes
import os
from pathlib import Path
import subprocess
import selectors
import tempfile
import time


def main(client, controller):
    # This is the native SIM board's shared-memory name. Never remove a
    # pre-existing region, which could belong to another test.
    libc = ctypes.CDLL(None, use_errno=True)
    libc.shm_open.argtypes = [ctypes.c_char_p, ctypes.c_int]
    name = b"server-proxy"
    fd = libc.shm_open(name, os.O_CREAT | os.O_EXCL | os.O_RDWR, ctypes.c_uint(0o600))
    if fd < 0:
        raise OSError(ctypes.get_errno(), "SIM RPTUN shared memory is already in use or unavailable")
    os.close(fd)
    processes = []
    transcripts = {}
    try:
        with tempfile.TemporaryDirectory(prefix="nxrs-rpmsghci-") as directory, \
                selectors.DefaultSelector() as selector:
            def launch(role, image):
                process = subprocess.Popen([str(image.resolve())], cwd=directory,
                                           stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                           stderr=subprocess.STDOUT)
                processes.append(process)
                transcripts[role] = bytearray()
                selector.register(process.stdout, selectors.EVENT_READ, role)
                return process

            launch("client", client)
            peer = None
            restarts = 0
            deadline = time.monotonic() + 60
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError("HCI SIM test timed out")
                for key, _ in selector.select(remaining):
                    role = key.data
                    chunk = os.read(key.fileobj.fileno(), 4096)
                    if not chunk:
                        raise RuntimeError(f"{role} exited during HCI SIM test")
                    transcript = transcripts[role]
                    transcript.extend(chunk.replace(b"\r", b""))
                    if (len(transcript) > 64 * 1024 or b"failed at line" in transcript or
                            b"Assertion failed" in transcript):
                        raise RuntimeError(f"{role} HCI SIM test failed")

                client_log = transcripts["client"]
                if peer is None and b"missing controller timed out" in client_log:
                    peer = launch("controller-0", controller)
                restart_credit = restarts == 0 and b"restarting with TX credit exhausted" in client_log
                restart_ack = (restarts == 1 and
                               b"restart with command in flight" in transcripts["controller-1"])
                if restart_credit or restart_ack:
                    selector.unregister(peer.stdout)
                    peer.kill()
                    peer.wait(timeout=5)
                    restarts += 1
                    peer = launch(f"controller-{restarts}", controller)
                if (restarts == 2 and b"controller restart recovered ACK wait" in client_log and
                        b"recursive RX deadline passed" in transcripts["controller-0"]):
                    for marker in (b"bound and nested receive verified",
                                   b"late ACK ignored, fresh request passed",
                                   b"exhausted TX buffers recovered on return",
                                   b"100 close/open cycles passed",
                                   b"controller restart recovered TX credit wait"):
                        assert marker in client_log, marker.decode()
                    break
    finally:
        for process in reversed(processes):
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        libc.shm_unlink(name)
        for role, transcript in transcripts.items():
            print(f"[{role}]\n{transcript.decode(errors='replace')}", end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("controller", type=Path)
    args = parser.parse_args()
    main(args.client, args.controller)
