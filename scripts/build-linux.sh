#!/usr/bin/env bash
# Produce one relocatable release executable. Requires cargo-zigbuild and Zig.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=${1:-x86_64}
case "$arch" in
  x86_64|aarch64) ;;
  *) echo "usage: scripts/build-linux.sh [x86_64|aarch64]" >&2; exit 2 ;;
esac
target="$arch-unknown-linux-musl"
out="${CARGO_TARGET_DIR:-target}/$target/release/budeul-ade"
# Panic messages compiled into dependencies can contain absolute build paths.
sep=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+${CARGO_ENCODED_RUSTFLAGS}$sep}--remap-path-prefix=$HOME=/builder${sep}--remap-path-prefix=$PWD=/src"
cargo zigbuild --locked --release --target "$target"
python3 - "$out" "$arch" <<'PY'
from hashlib import sha256
from pathlib import Path
from struct import unpack_from
import sys

binary = Path(sys.argv[1])
data = binary.read_bytes()
machine = {"x86_64": 62, "aarch64": 183}[sys.argv[2]]
if len(data) < 64 or data[:6] != b"\x7fELF\x02\x01" or unpack_from("<H", data, 18)[0] != machine:
    raise SystemExit(f"expected a little-endian ELF64 {sys.argv[2]} executable")
phoff = unpack_from("<Q", data, 32)[0]
size, count = unpack_from("<HH", data, 54)
if size < 56 or not count or phoff + size * count > len(data):
    raise SystemExit("invalid program headers")
executable = False
for i in range(count):
    tag, flags, offset, _, _, length, _, _ = unpack_from("<IIQQQQQQ", data, phoff + i * size)
    if offset + length > len(data):
        raise SystemExit("segment extends beyond file")
    if tag == 1 and flags & 1:
        executable = True
    if tag == 3:
        raise SystemExit("unexpected PT_INTERP")
    if tag == 2:
        if length % 16:
            raise SystemExit("invalid PT_DYNAMIC")
        for pos in range(offset, offset + length, 16):
            entry = unpack_from("<q", data, pos)[0]
            if entry == 0:
                break
            if entry == 1:
                raise SystemExit("unexpected DT_NEEDED")
if not executable:
    raise SystemExit("missing executable PT_LOAD")
if any(str(path).encode() in data for path in (Path.home(), Path.cwd())):
    raise SystemExit("the executable contains a local build path")
checksum = f"{sha256(data).hexdigest()}  {binary.name}\n"
binary.with_suffix(".sha256").write_text(checksum)
print(checksum, end="")
PY
