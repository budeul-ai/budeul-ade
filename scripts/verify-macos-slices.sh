#!/usr/bin/env bash
# Check each executable separately. A bare [[ ... ]] can continue under
# macOS Bash 3.2 even when errexit is enabled.
set -euo pipefail
if [[ $# -eq 0 ]]; then
  echo "Pass the universal executable paths" >&2
  exit 2
fi
for exe in "$@"; do
  archs=$(lipo -archs "$exe") || exit 1
  if [[ " $archs " != *" arm64 "* || " $archs " != *" x86_64 "* ]]; then
    printf 'Expected arm64 and x86_64 in %s, found %s\n' "$exe" "$archs" >&2
    exit 1
  fi
done
