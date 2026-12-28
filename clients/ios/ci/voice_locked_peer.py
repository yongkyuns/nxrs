"""Emulate a voice wearable on a Mac and measure its authenticated BLE reply.

Python 3.13+, macOS CoreBluetooth, Swift/Rust compilers, and a physical iPhone.
Enter e.g. 'foreground 5' or 'locked 5' once the phone authenticates.
"""
import argparse
import os
import pathlib
import queue
import secrets
import socket
import ssl
import statistics
import struct
import subprocess
import sys
import threading
import time
import wave


def prepare(directory):
    """Record a repeatable spoken command and encode with the firmware codec."""
    directory.mkdir(parents=True, exist_ok=True)
    speech = directory / "command.aiff"
    wav = directory / "command.wav"
    subprocess.run(["say", "-v", "Samantha", "-o", str(speech),
                    "Take a note that this is a voice qualification test"], check=True)
    subprocess.run(["afconvert", "-f", "WAVE", "-d", "LEI16@16000", "-c", "1",
                    str(speech), str(wav)], check=True)
    codec = pathlib.Path(__file__).resolve().parents[3] / "hal/audio/src/codec/ima_adpcm.rs"
    source = directory / "encode.rs"
    source.write_text('''
use std::io::{Read, Write};
pub const SAMPLES_PER_BLOCK: usize = 320;
#[path = "CODEC"] mod adpcm;
fn main() {
    let mut pcm = Vec::new();
    std::io::stdin().read_to_end(&mut pcm).unwrap();
    for block in pcm.chunks(640) {
        let mut samples = [0i16; 320];
        for (out, bytes) in samples.iter_mut().zip(block.chunks_exact(2)) {
            *out = i16::from_le_bytes([bytes[0], bytes[1]]);
        }
        let mut bytes = [0u8; adpcm::BLOCK_BYTES];
        adpcm::encode(&samples, &mut bytes);
        std::io::stdout().write_all(&bytes).unwrap();
    }
}
'''.replace("CODEC", str(codec)))
    encoder = directory / "encode"
    subprocess.run(["rustc", "--edition=2024", "-O", str(source), "-o", str(encoder)], check=True)
    with wave.open(str(wav), "rb") as recording:
        assert recording.getframerate() == 16000 and recording.getnchannels() == 1
        pcm = recording.readframes(recording.getnframes())
    audio = subprocess.check_output([str(encoder)], input=pcm)
    assert len(audio) % 164 == 0
    return [audio[i:i + 164] for i in range(0, len(audio), 164)]


def compile_peer(directory):
    info = directory / "Info.plist"
    info.write_text('''<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.nxrs.voice.lab</string>
<key>NSBluetoothAlwaysUsageDescription</key><string>Emulate the NXRS wearable for local testing.</string>
</dict></plist>
''')
    peer = directory / "peer"
    subprocess.run(["swiftc", "-O", str(pathlib.Path(__file__).with_name("voice_ble_peer.swift")),
                    "-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist",
                    "-Xlinker", str(info), "-o", str(peer)], check=True)
    return peer


def frame(kind, sequence, body):
    return struct.pack("<2sBBHI", b"NW", 1, kind, len(body), sequence) + body


def read_exact(connection, count):
    data = bytearray()
    while len(data) < count:
        chunk = connection.recv(count - len(data))
        if not chunk:
            raise EOFError("BLE/TLS connection closed")
        data.extend(chunk)
    return bytes(data)


def accept_connections(server, context, arrivals):
    generation = 0
    while True:
        try:
            client, _ = server.accept()
        except OSError:
            return
        try:
            client.settimeout(10)
            connection = context.wrap_socket(client, server_side=True)
        except (OSError, ssl.SSLError) as error:
            print(f"Handshake failed: {error}", flush=True)
            client.close()
            continue
        generation += 1
        try:
            _, superseded = arrivals.get_nowait()
            superseded.close()
        except queue.Empty:
            pass
        arrivals.put((generation, connection))
        print(f"Authenticated connection {generation}", flush=True)


def measure(arrivals, blocks):
    generation, connection = arrivals.get()
    sequence, clip = 1, 1
    for line in sys.stdin:
        parts = line.split()
        if not parts:
            continue
        if parts == ["quit"]:
            return
        if len(parts) != 2 or not parts[1].isdigit() or not 1 <= int(parts[1]) <= 100:
            print("Enter a batch label and a count from 1 to 100.")
            continue
        label, count = parts[0], int(parts[1])
        results = []
        for turn in range(count):
            # A locked phone may reconnect while the fixture is idle. Use the
            # new authenticated lifetime, never replay a partially sent clip.
            try:
                next_generation, replacement = arrivals.get_nowait()
            except queue.Empty:
                pass
            else:
                connection.close()
                generation, connection = next_generation, replacement
                sequence = 1
            identity = struct.pack("<IQQ", generation, 1, clip)
            try:
                connection.sendall(frame(1, sequence, b"\x01\x01" + identity))
                sequence += 1
                started = time.monotonic()
                for index, block in enumerate(blocks):
                    body = struct.pack("<QQQIIHH", clip, index * 320, (index + 1) * 20000, 320, 0, 1, 1) + block
                    connection.sendall(frame(4, 0, body))
                    time.sleep(max(0, started + (index + 1) * 0.02 - time.monotonic()))
                finished = time.monotonic()
                connection.sendall(frame(1, sequence, b"\x01\x02" + identity + struct.pack("<Q", len(blocks) * 320)))
                sequence += 1
                header = struct.unpack("<2sBBHI", read_exact(connection, 10))
                assert header[:4] == (b"NW", 1, 1, 31), header
                reply = read_exact(connection, 31)
                assert reply[:22] == b"\x01\x04" + identity and reply[22] == 1, "wrong command or reply kind"
                elapsed = (time.monotonic() - finished) * 1000
                results.append(elapsed)
                print(f"{label} {turn + 1}/{count} connection {generation}: {elapsed:.1f} ms", flush=True)
            except (OSError, EOFError, AssertionError) as error:
                print(f"{label} {turn + 1}/{count} FAILED: {error}", flush=True)
                break
            finally:
                clip += 1
            if turn + 1 < count:
                time.sleep(1)
        print(f"{label}: {len(results)}/{count} replies", flush=True)
        if results:
            print(f"Median {statistics.median(results):.1f} ms, max {max(results):.1f} ms", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=pathlib.Path)
    args = parser.parse_args()
    directory = args.directory.resolve()
    blocks = prepare(directory)
    peer = compile_peer(directory)
    key = secrets.token_bytes(32)
    key_path = directory / "voice-qualification-key"
    with os.fdopen(os.open(key_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as output:
        output.write(key.hex())
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_2
    context.set_ciphers("PSK-AES128-GCM-SHA256")
    context.set_psk_server_callback(lambda identity: key if identity == "nxrs-tracker-v1" else b"")
    with socket.create_server(("127.0.0.1", 0)) as server:
        peripheral = subprocess.Popen([str(peer), str(server.getsockname()[1])])
        try:
            print(f"Copy the one-use lab key from {key_path} into the iPhone app Documents directory.")
            print("Waiting for BLE/TLS connection...", flush=True)
            arrivals = queue.Queue()
            threading.Thread(target=accept_connections, args=(server, context, arrivals), daemon=True).start()
            print("Enter a batch label and count after authentication.", flush=True)
            measure(arrivals, blocks)
        finally:
            peripheral.terminate()
            peripheral.wait()
            key_path.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
