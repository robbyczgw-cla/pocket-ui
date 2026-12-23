#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Card curl, deliberately limited: large bursts can wedge the TrimUI SDIO/Wi-Fi driver.
set -eu
url=${1:?https URL}; dest=${2:?destination}
case "$url" in https://*) ;; *) echo 'PortMaster: HTTPS download required' >&2; exit 1;; esac
app=${BRICK_APP:-$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)}
if [ -n "${BRICK_PORTMASTER_CURL:-}" ]; then
  curl=$BRICK_PORTMASTER_CURL
elif [ -f "$app/bin/curl" ] && [ -x "$app/bin/curl" ]; then
  curl=$app/bin/curl
elif curl=$(command -v curl 2>/dev/null) && [ -n "$curl" ]; then
  :
else
  echo 'PortMaster: curl not found' >&2
  exit 127
fi
trap 'rm -f "$dest.part" "$dest.headers"' EXIT HUP INT TERM
"$curl" --fail --location --proto '=https' --proto-redir '=https' --tlsv1.2 \
  --connect-timeout 20 --max-time 3600 --retry 3 --retry-delay 2 --limit-rate 512k \
  --dump-header "$dest.headers" --output "$dest.part" "$url"
mv "$dest.part" "$dest"
sleep 0.2
