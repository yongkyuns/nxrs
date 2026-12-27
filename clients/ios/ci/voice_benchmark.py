"""Matched Mac CPU benchmark for Whistle and Parakeet, both with Needle."""
import argparse
import ctypes
import json
import re
import resource
import statistics
import subprocess
import time
import wave
from pathlib import Path

import numpy as np

from prepare_voice import FILES, RUNTIME, fetch

CASES = [
    ("Set a timer for five minutes", "timer", 300),
    ("Start a thirty second timer", "timer", 30),
    ("Count down for two minutes and ten seconds", "timer", 130),
    ("Take a note that the package is on the porch", "note", "package"),
    ("Make a note to bring the blue notebook", "note", "blue notebook"),
    ("Remember to call Sam", "reminder", "call sam"),
    ("Remind me to pick up groceries", "reminder", "groceries"),
    ("What is the capital of France", None, None),
    ("Do not start a timer", None, None),
    ("Set a timer for an hour", "timer", 3600),
]

SOURCE = Path(__file__).resolve().parents[1] / "Sources/NxrsTrackerCore/VoiceAction.swift"


def words(text):
    return re.findall(r"[a-z0-9']+", text.lower())


def distance(first, second):
    row = list(range(len(second) + 1))
    for index, word in enumerate(first, 1):
        result = [index]
        for offset, other in enumerate(second, 1):
            result.append(min(result[-1] + 1, row[offset] + 1, row[offset - 1] + (word != other)))
        row = result
    return row[-1]


def fixtures(directory):
    for voice in ("Samantha", "Alex", "Daniel"):
        for index, (text, kind, value) in enumerate(CASES):
            path = directory / f"{voice}-{index}.wav"
            if not path.exists():
                aiff = path.with_suffix(".aiff")
                subprocess.run(["say", "-v", voice, "-o", str(aiff), text], check=True)
                subprocess.run(
                    ["afconvert", "-f", "WAVE", "-d", "LEI16@16000", "-c", "1", str(aiff), str(path)],
                    check=True,
                )
                aiff.unlink()
            yield path, text, kind, value


def pcm(path):
    with wave.open(str(path)) as source:
        assert source.getframerate() == 16000 and source.getnchannels() == 1
        return np.frombuffer(source.readframes(source.getnframes()), dtype="<i2").astype("float32") / 32768


def peak_mib():
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 2**20


def scorer(directory):
    """Use the production Swift action validator for the accuracy score."""
    main = directory / "main.swift"
    main.write_text('''
import Foundation
print(VoiceAction.tools)
print(VoiceAction.prompt)
fflush(stdout)

while let line = readLine() {
    let row = try JSONSerialization.jsonObject(with: Data(line.utf8)) as! [String: Any]
    let data = try JSONSerialization.data(withJSONObject: row["result"]!)
    let action = VoiceAction.decode(data, transcript: row["text"] as! String)
    let result: [String: Any]
    switch action {
    case .timer(let seconds): result = ["kind": "timer", "value": seconds]
    case .note(let text): result = ["kind": "note", "value": text]
    case .reminder(let text): result = ["kind": "reminder", "value": text]
    case nil: result = [:]
    }
    print(String(decoding: try JSONSerialization.data(withJSONObject: result), as: UTF8.self))
    fflush(stdout)
}
''')
    binary = directory / "score"
    subprocess.run(["swiftc", "-O", str(SOURCE), str(main), "-o", str(binary)], check=True)
    return subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("whistle", "parakeet"))
    parser.add_argument("directory", type=Path)
    parser.add_argument("--parakeet", type=Path, help="Extracted sherpa-onnx Parakeet TDT v3 int8")
    parser.add_argument("--recorded", type=Path, help="Optional JSON array of [16 kHz WAV path, transcript] pairs")
    args = parser.parse_args()
    directory = args.directory.resolve()
    directory.mkdir(parents=True, exist_ok=True)
    names = ["needle3.cact"] + (["whistle.cact"] if args.mode == "whistle" else [])
    for name in names:
        fetch(directory / name, *FILES[name])
    archive = directory / "libcactus.a"
    fetch(archive, RUNTIME + "/macos-arm64/libcactus.a",
          "752bbc33ebe4ddf0028d0aaec20f006800c79f90e96248aa888017823f4870d5")
    library = directory / "libcactus.dylib"
    subprocess.run(["clang++", "-dynamiclib", "-Wl,-force_load," + str(archive), "-o", str(library)], check=True)
    score = scorer(directory)
    tools, prompt = score.stdout.readline().strip(), score.stdout.readline().strip()
    engine = ctypes.CDLL(str(library))
    engine.cactus_load.argtypes = [ctypes.c_char_p, ctypes.c_ulonglong]
    engine.cactus_transcribe.argtypes = [
        ctypes.c_void_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_char_p,
        ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
    ]
    engine.cactus_init.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p]
    engine.cactus_complete.argtypes = [
        ctypes.c_char_p, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
    ]
    engine.cactus_set_threads(2)
    start = time.monotonic()
    weights = [(directory / name).read_bytes() for name in names]
    for weight in weights:
        assert engine.cactus_load(weight, len(weight)) >= 0
    assert engine.cactus_init(prompt.encode(), tools.encode(), None) >= 0
    if args.mode == "parakeet":
        if args.parakeet is None:
            parser.error("--parakeet is required")
        import sherpa_onnx
        model = args.parakeet.resolve()
        recognizer = sherpa_onnx.OfflineRecognizer.from_transducer(
            encoder=str(model / "encoder.int8.onnx"),
            decoder=str(model / "decoder.int8.onnx"),
            joiner=str(model / "joiner.int8.onnx"),
            tokens=str(model / "tokens.txt"),
            num_threads=2, provider="cpu:" + str(model / "ort.config"), model_type="nemo_transducer",
        )
    startup_ms = (time.monotonic() - start) * 1000
    output = ctypes.create_string_buffer(16384)

    def transcribe(samples):
        if args.mode == "whistle":
            assert engine.cactus_transcribe(samples.ctypes.data, len(samples), b"en", None, 0, output, len(output)) >= 0
            return json.loads(output.value)["text"]
        stream = recognizer.create_stream()
        stream.accept_waveform(16000, samples)
        recognizer.decode_stream(stream)
        return stream.result.text

    def run(path, expected, kind, value):
        samples = pcm(path)
        start = time.monotonic()
        text = transcribe(samples)
        engine.cactus_reset()
        assert engine.cactus_complete(text.encode(), None, 0, 128, output, len(output)) >= 0
        elapsed = (time.monotonic() - start) * 1000
        result = json.loads(output.value)
        score.stdin.write(json.dumps({"text": text, "result": result}) + "\n")
        score.stdin.flush()
        action = json.loads(score.stdout.readline())
        actual = action.get("value")
        correct = (not action if kind is None else action.get("kind") == kind and
                   (actual == value if kind == "timer" else isinstance(actual, str) and value in actual.lower()))
        return elapsed, correct, distance(words(expected), words(text)), len(words(expected))

    def summary(rows):
        return {
            "actions_correct": sum(row[1] for row in rows), "clips": len(rows),
            "word_error_rate": sum(row[2] for row in rows) / sum(row[3] for row in rows),
            "median_ms": statistics.median(row[0] for row in rows),
            "p95_ms": sorted(row[0] for row in rows)[max(0, int(np.ceil(len(rows) * .95)) - 1)],
        }

    try:
        commands = [run(*fixture) for fixture in fixtures(directory)]
        report = {"commands": summary(commands), "startup_ms": startup_ms}
        if args.recorded:
            recordings = json.loads(args.recorded.read_text())
            rows = [run(args.recorded.parent / path, text, None, None) for path, text in recordings]
            report["recorded"] = summary(rows)
        report["peak_mib"] = peak_mib()
        print(json.dumps(report, indent=2))
    finally:
        score.stdin.close()
        score.wait()


if __name__ == "__main__":
    main()
