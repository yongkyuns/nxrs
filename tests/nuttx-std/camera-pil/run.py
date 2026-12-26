#!/usr/bin/env python3
"""Run the real signed Home Cam and gateway against an installed raw clip."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

import av
import serial

from measure import identify, luma_psnr, summarize
from prepare import HEADER

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "stream"))
from commission import provision, RUN

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tracker-sim"))
from stack_headroom import STACK_ROW, check_stack_headroom

METRIC_FIELDS = {
    "epoch_us", "epoch_ms", "wall_us", "cpu_count", "idle0_us", "idle1_us",
    "user_used", "kernel_used", "user_free", "user_largest", "kernel_free",
    "kernel_largest", "delivered", "skipped", "borrowed", "max_copy_us",
    "total_copy_us", "cache_heap_bytes",
}


def private_json(path, value):
    with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as file:
        json.dump(value, file)


def port(address="127.0.0.1"):
    with socket.socket() as sock:
        sock.bind((address, 0))
        return sock.getsockname()[1]


def retire(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def gateway(args, root, stack, manifest):
    ports = set()
    while len(ports) < 3:
        ports.add(port())
    api, auth, rtsp = sorted(ports)
    bootstrap = port(args.host_ip)
    publisher_token, viewer_token = secrets.token_hex(32), secrets.token_hex(32)
    digest = lambda text: hashlib.sha256(text.encode()).hexdigest()
    (root / "publisher.token").write_text(publisher_token + "\n")
    (root / "authority").mkdir(mode=0o700)
    origin = "https://127.0.0.1:8443"
    private_json(root / "control.json", {
        "listen": f"127.0.0.1:{api}", "auth_listen": f"127.0.0.1:{auth}",
        "grant_ttl_seconds": 60, "max_grants": 128, "media_origins": [origin],
        "cameras": [dict(camera_id="pil", gateway_id="gateway", site_id="test", name="Home Cam PIL",
                         source="synthetic", stream_path="pil", whep_endpoint=origin + "/pil/whep")],
        "viewers": [dict(viewer_id="viewer", site_id="test", camera_ids=["pil"], token_sha256=digest(viewer_token))],
        "publishers": [dict(username="publisher", camera_id="pil", token_sha256=digest(publisher_token))],
    })
    private_json(root / "media.json", {
        "logLevel": "error", "authMethod": "internal",
        "authInternalUsers": [dict(user="publisher", **{"pass": publisher_token}, permissions=[dict(action="publish", path="pil")]),
                              dict(user="any", ips=["127.0.0.1"], permissions=[dict(action="read", path="pil")])],
        "api": False, "metrics": False, "pprof": False,
        "playback": False, "rtmp": False, "hls": False, "srt": False, "moq": False,
        "rtsp": True, "rtspAddress": f"127.0.0.1:{rtsp}", "rtspTransports": ["tcp"], "rtspAuthMethods": ["basic"],
        "webrtc": False, "paths": {"pil": {"source": "publisher", "overridePublisher": False}},
    })
    private_json(root / "ingest.json", {
        "camera": "127.0.0.1:8443", "allow_insecure_camera_http": False,
        "bootstrap": dict(listen=f"{args.host_ip}:{bootstrap}", directory=str(root / "authority"),
                          site_id="test", camera_id="pil", gateway_id="gateway"),
        "rtsp": f"127.0.0.1:{rtsp}", "stream_path": "pil", "publisher_user": "publisher",
        "publisher_token_file": str(root / "publisher.token"), "ffmpeg": str(args.ffmpeg),
        "publisher": str(args.publisher), "width": manifest["width"], "height": manifest["height"], "frame_timeout_ms": 3000,
        "detections": dict(control=f"127.0.0.1:{auth}", camera_id="pil"),
    })
    subprocess.run([args.ingest, root / "ingest.json", "--init-bootstrap"], check=True, timeout=20)
    processes = []
    for name, command in (
        ("control", [args.control, root / "control.json"]),
        ("media", [args.mediamtx, root / "media.json"]),
        ("ingest", [args.ingest, root / "ingest.json", "--require-camera-tls"]),
    ):
        log = stack.enter_context((root / f"{name}.log").open("wb"))
        process = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        stack.callback(retire, process)
        processes.append(process)
    return f"rtsp://127.0.0.1:{rtsp}/pil", processes


def monitor(console, stopped, samples, events, stacks):
    pending = bytearray()
    while not stopped.is_set():
        pending.extend(console.read(max(1, min(console.in_waiting, 4096))))
        if len(pending) > 16384:
            pending.clear()
        while b"\n" in pending:
            row, _, pending = pending.partition(b"\n")
            host_us = time.monotonic_ns() // 1000
            line = row.decode("ascii", errors="replace").strip()
            if line.startswith("PIL_METRICS "):
                sample = {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", line)}
                if METRIC_FIELDS <= sample.keys():
                    sample["host_us"] = host_us
                    samples.append(sample)
                else:
                    # The native stack monitor and resource printer can share
                    # the same serial line. Keep only complete observations.
                    events.append("Incomplete PIL_METRICS sample")
                print(line, flush=True)
            elif re.fullmatch(r"PID +SIZE +USED +THREAD NAME", line) or STACK_ROW.fullmatch(row.strip()):
                stacks.append(line)
            elif line.startswith(("PIL_BEGIN ", "PIL_REGISTER ", "PIL_LOAD ", "CAMERA_FAIL ", "CAMERA_RETRY ", "CAMERA_GRANT_RETRY ")):
                events.append(line)
                print(line, flush=True)
            elif line.startswith(("ESP-ROM", "rst:")) or any(marker in line for marker in
                        ("Assertion failed", "Guru Meditation", "PANIC", "User Exception")):
                events.append("Device reset or fatal diagnostic")
                print(events[-1], flush=True)


def capture(url, processes, raw, seconds):
    _, width, height, _, _, unique, _ = HEADER.unpack_from(raw)
    deadline = time.monotonic() + 180
    while True:
        if any(process.poll() is not None for process in processes):
            raise RuntimeError("gateway process exited before publication")
        try:
            source = av.open(url, options={"rtsp_transport": "tcp", "analyzeduration": "0"}, timeout=(3, 5))
            break
        except (av.FFmpegError, OSError):
            if time.monotonic() >= deadline:
                raise RuntimeError("camera publication deadline") from None
            time.sleep(.5)
    rows = []
    start = None
    invalid = 0
    with source:
        source.streams.video[0].codec_context.thread_count = 1
        for frame in source.decode(video=0):
            now = time.monotonic_ns() // 1000
            if start is None:
                start = now
            try:
                marker, annotation, pixels = identify(frame, width, height)
                if marker >= unique:
                    raise ValueError("picture marker outside recording cache")
            except ValueError:
                invalid += 1
                if invalid > 5:
                    raise RuntimeError("repeated invalid recorded-frame identities") from None
                continue
            rows.append(dict(host_us=now, marker=marker, epoch=annotation["epoch"],
                             frame_sequence=annotation["frame_sequence"], capture_ms=annotation["frame_capture_ms"],
                             latest=(annotation.get("source") or {}).get("latest"),
                             psnr=luma_psnr(pixels, raw, marker)))
            if now - start >= seconds * 1_000_000:
                break
    return rows, invalid


def run(args):
    os.umask(0o077)
    args.output.mkdir(parents=True, exist_ok=True)
    raw = args.recording.read_bytes()
    manifest = json.loads(args.recording.with_suffix(".json").read_text())
    if hashlib.sha256(raw).hexdigest() != manifest["sha256"]:
        raise ValueError("raw recording digest differs from manifest")
    case = json.loads(args.labels.read_text())
    if any(manifest[k] != case[k] for k in ("source_sha256", "start_seconds", "crop", "frames", "width", "height") if k in case):
        raise ValueError("labels do not describe the selected recording")
    metrics, events, stacks = [], [], []
    with tempfile.TemporaryDirectory(prefix="nxrs-camera-pil-") as temporary, ExitStack() as stack:
        root = Path(temporary)
        # Use the existing credential file validation without changing the user's file permissions.
        wifi = root / "wifi"
        shutil.copyfile(args.wifi_file, wifi)
        credentials = RUN.read_wifi_file(wifi)
        wifi.unlink()
        url, processes = gateway(args, root, stack, manifest)
        console = serial.Serial(port=None, baudrate=115200, timeout=.1, write_timeout=5)
        console.port, console.dtr, console.rts, console.exclusive = args.port, False, False, True
        console.open()
        stack.callback(console.close)
        if args.reset:
            # Start the USB reader before the one-time commissioning prompt.
            console.rts = True
            time.sleep(.2)
            console.rts = False
        if args.nsh_start:
            deadline = time.monotonic() + 15
            received = bytearray()
            while time.monotonic() < deadline:
                console.write(b"\n\n\n")
                received.extend(console.read(1024))
                if b"nsh>" in received:
                    break
            else:
                raise RuntimeError("NuttShell did not become ready")
            console.write(b"home_cam\n")
            console.flush()
        boot_log = stack.enter_context((args.output / "boot.log").open("w"))
        def boot_observation(line):
            # The commissioning helper runs before network traffic. Retain only
            # structural boot messages; never copy credential/packet input.
            if line.startswith(("ESP-ROM", "Build:", "rst:", "load:", "entry", "NuttShell", "PIL_", "CAMERA_FAIL", "NXRS_BOOTSTRAP_PROVISION_READY")):
                boot_log.write(line + "\n")
                boot_log.flush()
            if line.startswith(("PIL_REGISTER ", "PIL_BEGIN ", "PIL_LOAD ", "CAMERA_FAIL ", "NXRS_BOOTSTRAP_PROVISION_READY ")):
                events.append(line)
                print(line, flush=True)
            elif any(marker in line for marker in ("Assertion failed", "Guru Meditation", "PANIC", "User Exception")):
                raise RuntimeError("Device reported a fatal error during commissioning")
        provision(console, (root / "authority/commission.bin").read_bytes(), credentials, boot_observation)
        print("Commissioning complete; waiting for authenticated publication", flush=True)
        stop = threading.Event()
        reader = threading.Thread(target=monitor, args=(console, stop, metrics, events, stacks))
        reader.start()
        try:
            rows, invalid = capture(url, processes, raw, args.seconds)
        finally:
            stop.set()
            reader.join(timeout=3)
            if reader.is_alive():
                raise RuntimeError("serial measurement owner did not retire")
            (args.output / "metrics.json").write_text(json.dumps(metrics, indent=2) + "\n")
            (args.output / "events.json").write_text(json.dumps(events, indent=2) + "\n")
            (args.output / "stacks.log").write_text("\n".join(stacks) + "\n")
            for name in ("control", "media", "ingest"):
                shutil.copyfile(root / f"{name}.log", args.output / f"{name}.log")
        (args.output / "frames.json").write_text(json.dumps(rows, indent=2) + "\n")
        peaks = None
        if args.check_stack:
            required = {"camera-tls": 1}
            if case["labels"]:
                required["person-detection"] = 1
            peaks = check_stack_headroom(("\n".join(stacks) + "\n").encode(), required)
            (args.output / "stack-peaks.json").write_text(json.dumps(peaks, indent=2) + "\n")
        data = summarize(rows, metrics, case["labels"], raw, manifest["frames"], case.get("dma_buffers", 3))
        data["invalid_images"] = invalid
        data["recording_sha256"] = manifest["sha256"]
        if peaks is not None:
            data["stack_peaks"] = peaks
        for name, value in (("report", data), ("metrics", metrics), ("events", events)):
            (args.output / f"{name}.json").write_text(json.dumps(value, indent=2) + "\n")
        print(json.dumps(data, indent=2), flush=True)
        classification = data["classification"]
        required_classes = {label["person"] for label in case["labels"]}
        if (data["seconds"] < args.seconds
                or data["decoded_fps"] < 10 or data["raw_scheduled_fps"] < 16.5
                or (required_classes and (data["fresh_detection_hz"] < .8 or data["accuracy"] is None))
                or (not required_classes and data["fresh_detections"] != 0)
                or data["luma_psnr_db_min"] < 20
                or (True in required_classes and not (classification["tp"] + classification["fn"]))
                or (False in required_classes and not (classification["tn"] + classification["fp"]))
                or invalid or data["sequence_errors"] or data["marker_errors"] or data["capture_timeline_errors"]
                or "Device reset or fatal diagnostic" in events):
            raise RuntimeError("camera PIL qualification did not meet its media/measurement requirements")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("ingest", "publisher", "control", "mediamtx", "ffmpeg", "recording", "labels", "wifi-file", "output"):
        parser.add_argument(f"--{name}", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--port", required=True)
    parser.add_argument("--host-ip", required=True, help="Private LAN IPv4 address reached by the board")
    parser.add_argument("--nsh-start", action="store_true", help="Start Home Cam from the NuttShell qualification prompt")
    parser.add_argument("--reset", action="store_true", help="Reset a connected CoreS3 after opening its USB console")
    parser.add_argument("--seconds", type=int, default=75)
    parser.add_argument("--check-stack", action="store_true",
                        help="Require the native stack-monitor samples and 15% free stack")
    args = parser.parse_args()
    if args.seconds < 20:
        parser.error("at least 20 seconds are needed for resource sampling")
    run(args)
