"""Prepare the pinned Cactus models and native runtime for a voice-enabled build."""
import argparse
import hashlib
from pathlib import Path
import urllib.request

RUNTIME = "https://huggingface.co/Cactus-Compute/cactus/resolve/d5ad8824d2f5305114f9b2eceb1e7c682b4edfc1/releases/4.2.2"
FILES = {
    "iphoneos/libcactus.a": (
        RUNTIME + "/ios-arm64/libcactus.a",
        "af29815a0518dfe1ec792dfc99fcadc8dc64eb2ba7d2648648f58b8d5d6324a4",
    ),
    "iphonesimulator/libcactus.a": (
        RUNTIME + "/ios-sim-arm64/libcactus.a",
        "4c1603c6a692ff7de41a3e62ba28ea0b8ba67f04f79132b53c891f4971606259",
    ),
    "whistle.cact": (
        "https://huggingface.co/Cactus-Compute/whistle/resolve/88cb00eeb8928ddbcd410b491584f938ba030b07/whistle.cact",
        "b6e02f048568ac5d01a2042556c658061e699acbc0aa2a1439f52f3d461dffeb",
    ),
    "needle3.cact": (
        "https://huggingface.co/Cactus-Compute/needle3/resolve/c95d25b4efa1e9601e785d92438e4ade0dbddbf8/needle3.cact",
        "c9d915eca282ed42d1a09b143b592adb4cc6744ffe2d294adf5cfc5548170c38",
    ),
    "Cactus-LICENSE.txt": (
        RUNTIME + "/LICENSE",
        "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
    ),
}


def fetch(path, url, expected):
    if path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == expected:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".download")
    try:
        with urllib.request.urlopen(url, timeout=60) as response, temporary.open("wb") as output:
            while chunk := response.read(1024 * 1024):
                output.write(chunk)
        if hashlib.sha256(temporary.read_bytes()).hexdigest() != expected:
            raise ValueError(f"Checksum mismatch for {path.name}")
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Local model and runtime directory")
    args = parser.parse_args()
    directory = args.output.resolve()
    for name, (url, checksum) in FILES.items():
        fetch(directory / name, url, checksum)
    # The vendor archives declare iOS 27.2. Preserve the SDK's minimum OS
    # contract and retain the normal app's deployment target in other builds.
    config = directory / "Voice.xcconfig"
    config.write_text(
        f"NXRS_VOICE_MODELS = {directory}\n"
        "NXRS_VOICE_CONDITIONS = NXRS_CACTUS\n"
        'NXRS_VOICE_LDFLAGS = -lc++ "$(NXRS_VOICE_MODELS)/$(PLATFORM_NAME)/libcactus.a"\n'
        "IPHONEOS_DEPLOYMENT_TARGET = 27.2\n"
        "ARCHS = arm64\n"
    )
    print(config)


if __name__ == "__main__":
    main()
