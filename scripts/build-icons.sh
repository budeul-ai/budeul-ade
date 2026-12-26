#!/usr/bin/env bash
# Generate the desktop icons and the shared MCP / browser icon from the ADE mark.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || ( $# -eq 1 && $1 != --check ) ]]; then
  echo "usage: scripts/build-icons.sh [--check]" >&2
  exit 2
fi
tmp=$(mktemp -d)
trap 'rm -r -- "$tmp"' EXIT
if [[ ! -x desktop/node_modules/.bin/tauri ]]; then
  npm ci --prefix desktop --ignore-scripts --no-fund --no-audit
fi
mode=${1:-}
write_icon() {
  if [[ "$mode" == --check ]]; then
    cmp "$1" "$2" || {
      echo "Regenerate $2 with scripts/build-icons.sh" >&2
      exit 1
    }
  else
    cp "$1" "$2"
  fi
}
desktop/node_modules/.bin/tauri icon src/dashboard/ade.svg -o "$tmp"
node -e 'process.stdout.write("data:image/png;base64," + require("fs").readFileSync(process.argv[1], "base64"))' \
  "$tmp/32x32.png" > "$tmp/ade-32.uri"
write_icon "$tmp/icon.png" desktop/icons/icon.png
write_icon "$tmp/icon.icns" desktop/icons/icon.icns
write_icon "$tmp/ade-32.uri" src/dashboard/ade-32.uri
