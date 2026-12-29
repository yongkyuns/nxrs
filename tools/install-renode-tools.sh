#!/usr/bin/env bash
# Pinned x86-64 Linux Renode and model inputs for Nordic qualification.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target/renode-tools"}
mkdir -p "$out/install" "$out/models"
out=$(cd "$out" && pwd -P)
archive=renode-1.17.1.linux-portable.tar.gz
url=https://github.com/renode/renode/releases/download/v1.17.1/$archive
hash=ac94177678f0ad8f76f0a95bb1b8ad666b448d9a71545b1a06c80b3a847f8d9c
if [[ ! -f "$out/$archive" ]] || ! printf '%s  %s\n' "$hash" "$out/$archive" | sha256sum -c --status; then
  curl --proto '=https' -fsSL --retry 3 "$url" -o "$out/$archive"
fi
printf '%s  %s\n' "$hash" "$out/$archive" | sha256sum -c -
tar -xzf "$out/$archive" --strip-components=1 -C "$out/install"
test -x "$out/install/renode"

# The fixture's prepare.py validates the pinned model bytes before applying its corrections.
base=https://raw.githubusercontent.com/renode/renode-infrastructure/137582ff0564c25f0bf3ea24870018c87a66f88c/src/Emulator/Peripherals/Peripherals
for model in Timers/NRF52840_RTC.cs Sound/NRF52840_PDM.cs Sensors/MAX30208.cs; do
  curl --proto '=https' -fsSL --retry 3 "$base/$model" -o "$out/models/${model##*/}"
done
