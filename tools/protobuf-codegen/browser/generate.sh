#!/usr/bin/env bash
# Generate an offline ESM decoder from a capability's shared schema.
set -euo pipefail
if [[ $# != 2 ]]; then
  echo "usage: $0 SCHEMA OUTPUT_MODULE" >&2
  exit 2
fi
schema=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
output=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
work=$(mktemp -d "$here/generated.XXXXXX")
trap 'rm -rf "$work"' EXIT
./node_modules/.bin/pbjs -t static-module -w es6 --force-long \
  --no-create --no-encode --no-verify --no-convert --no-delimited --no-typeurl \
  --no-comments --dependency protobufjs/minimal.js -o "$work/decoder.mjs" "$schema"
cat > "$work/entry.mjs" <<'JS'
import protobuf from 'protobufjs/minimal.js';
import Long from 'long';
import root from './decoder.mjs';
protobuf.util.Long = Long;
protobuf.configure();
export default root;
JS
./node_modules/.bin/esbuild "$work/entry.mjs" --bundle --minify --format=esm \
  --platform=browser --legal-comments=inline --outfile="$output"
