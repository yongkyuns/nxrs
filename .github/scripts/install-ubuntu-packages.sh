#!/usr/bin/env bash
# Package setup for disposable GitHub-hosted Ubuntu runners.
set -euo pipefail
if (($# == 0)); then
  echo 'usage: install-ubuntu-packages.sh <package> ...' >&2
  exit 2
fi

apt_mirrors=/etc/apt/apt-mirrors.txt
apt_sources=/etc/apt/sources.list.d/ubuntu.sources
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
install_packages() {
  timeout --kill-after=15s 2m sudo apt-get "${apt_options[@]}" --error-on=any update &&
    timeout --kill-after=15s 5m sudo apt-get "${apt_options[@]}" install -y --no-install-recommends -- "$@"
}
# Both the cloud mirrors and the main archive have stalled on hosted runners.
# Switch the URLs while keeping the runner's suites and signing keys.
select_mirror() {
  local hosts='archive\.ubuntu\.com|security\.ubuntu\.com|azure\.archive\.ubuntu\.com|[a-z0-9-]+\.ec2\.archive\.ubuntu\.com|mirrors\.mit\.edu'
  sudo sed -Ei "s@(^|[[:space:]])https?://($hosts)/ubuntu([[:space:]/]|$)@\1https://$1/ubuntu\3@g" "$apt_mirrors" "$apt_sources"
}
select_mirror mirrors.mit.edu
if ! install_packages "$@"; then
  echo 'MIT Ubuntu mirror setup failed; retrying with the main Ubuntu archive' >&2
  select_mirror archive.ubuntu.com
  install_packages "$@"
fi
