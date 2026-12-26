#!/usr/bin/env bash
# Produce one relocatable release executable. Requires cargo-zigbuild and Zig.
set -euo pipefail
cd "$(dirname "$0")/.."
target=x86_64-unknown-linux-musl
out="${CARGO_TARGET_DIR:-target}/$target/release/budeul-ade"
# Panic messages compiled into dependencies can contain absolute build paths.
sep=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+${CARGO_ENCODED_RUSTFLAGS}$sep}--remap-path-prefix=$HOME=/builder${sep}--remap-path-prefix=$PWD=/src"
cargo zigbuild --locked --release --target "$target"
python3 - "$out" <<'PY'
from hashlib import sha256
from pathlib import Path
from struct import unpack_from
import sys

binary = Path(sys.argv[1])
data = binary.read_bytes()
if len(data) < 64 or data[:6] != b"\x7fELF\x02\x01" or data[18:20] != b"\x3e\x00":
    raise SystemExit("expected a little-endian ELF64 x86-64 executable")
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
