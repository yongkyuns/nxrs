#!/usr/bin/env bash
# Build the actual Motion Tracker through its normal validated frontend.
set -euo pipefail
pilot_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
if [[ $# -lt 3 ]]; then
  printf 'Usage: %s text|compact PROFILE OUT [additional cargo nxrs build arguments]\n' "$0" >&2
  exit 2
fi
pilot_mode=$1
pilot_profile=$2
pilot_out=$3
shift 3
cd "$pilot_root"
for pilot_argument in "$@"; do
  case "$pilot_argument" in
    --app|--app=*|--manifest-path|--manifest-path=*|--app-manifest|--app-manifest=*|\
    --app-package|--app-package=*|--bin|--bin=*|--platform|--platform=*|\
    --profile|--profile=*|--out|--out=*|--dry-run|--dry-run=*|--help|-h|--version|-V)
      printf 'The pilot owns application, profile, output and execution: %s is not an extra build argument.\n' "$pilot_argument" >&2
      exit 2
      ;;
  esac
done
rm -f -- "$pilot_out/log-dictionary.sha256"
export DEFMT_LOG=info
case "$pilot_mode" in
  text)
    unset NXRS_LOG_DICTIONARY_ID
    cargo nxrs build --app motion-tracker --profile "$pilot_profile" --out "$pilot_out" "$@"
    ;;
  compact)
    if [[ ${MAKEFLAGS:-} == *EXTRALINKCMDS=* ]]; then
      printf 'Run without an existing EXTRALINKCMDS override; this pilot owns its dictionary layout.\n' >&2
      exit 2
    fi
    export MAKEFLAGS="${MAKEFLAGS:-} EXTRALINKCMDS=-T$pilot_root/tests/logging-pilot/defmt.x"
    export NXRS_LOG_DICTIONARY_ID=0000000000000000000000000000000000000000000000000000000000000000
    # This preliminary image establishes final dictionary addresses. It is not
    # a deployable pilot artifact; the decoder rejects its missing identity.
    cargo nxrs build --app motion-tracker --profile "$pilot_profile" --out "$pilot_out" \
      --features compact-logs "$@"
    pilot_elf="$pilot_out/nuttx/nuttx"
    NXRS_LOG_DICTIONARY_ID=$(cargo run --quiet --locked -p nxrs-log-decode -- identity "$pilot_elf")
    export NXRS_LOG_DICTIONARY_ID
    # option_env! is tracked by Cargo. Only the affected Rust graph and final
    # native image are rebuilt; SDK, profile and receipt validation stay intact.
    cargo nxrs build --app motion-tracker --profile "$pilot_profile" --out "$pilot_out" \
      --features compact-logs "$@"
    pilot_verified=$(cargo run --quiet --locked -p nxrs-log-decode -- verify "$pilot_elf")
    if [[ $pilot_verified != "$NXRS_LOG_DICTIONARY_ID" ]]; then
      printf 'Final dictionary changed while embedding its identity; do not deploy this image.\n' >&2
      exit 1
    fi
    printf '%s\n' "$pilot_verified" > "$pilot_out/log-dictionary.sha256"
    printf 'Verified final log dictionary: %s\n' "$pilot_verified"
    ;;
  *) printf 'Unknown logging mode: %s\n' "$pilot_mode" >&2; exit 2 ;;
esac
