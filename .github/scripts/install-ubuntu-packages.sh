#!/usr/bin/env bash
# Package setup for disposable GitHub-hosted Ubuntu runners.
set -euo pipefail
if (($# == 0)); then
  echo 'usage: install-ubuntu-packages.sh <package> ...' >&2
  exit 2
fi

# Hosted Azure and regional EC2 mirrors have stalled on package downloads.
# Keep the runner's suites and Ubuntu signature verification unchanged.
apt_mirrors=/etc/apt/apt-mirrors.txt
apt_sources=/etc/apt/sources.list.d/ubuntu.sources
sudo sed -Ei 's@^https?://(azure|[a-z0-9-]+\.ec2)\.archive\.ubuntu\.com/ubuntu([[:space:]/]|$)@https://archive.ubuntu.com/ubuntu\2@' "$apt_mirrors"
# These jobs install Ubuntu packages only. Unrelated preinstalled vendor feeds
# can fail (for example, Microsoft's 403) before any requested package is read.
# Keep the runner's Ubuntu suites, mirrors and Signed-By settings intact.
sudo test -s "$apt_sources"
apt_empty_parts=$(mktemp -d)
trap 'rmdir -- "$apt_empty_parts"' EXIT
# Hosted runners can lack an IPv6 route even when a mirror advertises one.
apt_options=(-o Acquire::ForceIPv4=true -o Acquire::Retries=2
             -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30
             -o "Dir::Etc::sourcelist=$apt_sources"
             -o "Dir::Etc::sourceparts=$apt_empty_parts")
if ! timeout --kill-after=15s 2m sudo apt-get "${apt_options[@]}" --error-on=any update; then
  echo 'Ubuntu archive update failed; retrying with the MIT Ubuntu mirror' >&2
  sudo sed -Ei 's@(^|[[:space:]])https?://(archive|security)\.ubuntu\.com/ubuntu([[:space:]/]|$)@\1https://mirrors.mit.edu/ubuntu\3@g' "$apt_mirrors" "$apt_sources"
  timeout --kill-after=15s 2m sudo apt-get "${apt_options[@]}" --error-on=any update
fi
timeout --kill-after=15s 5m sudo apt-get "${apt_options[@]}" install -y --no-install-recommends -- "$@"
