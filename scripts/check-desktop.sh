#!/usr/bin/env bash
# No model credentials, login or system-wide installation required.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -r -- "$tmp"' EXIT
if [[ -z "${ADE_TEST_BINARY:-}" ]]; then
  cargo build --locked
  export ADE_TEST_BINARY="${CARGO_TARGET_DIR:-$PWD/target}/debug/budeul-ade"
fi
python3 scripts/workspace.py init "$tmp/qa" "$PWD/fixtures/claude.py" --ephemeral-port
export ADE_TEST_CONFIG="$tmp/qa/config.json"
if command -v node >/dev/null && node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  node --test scripts/test-state.mjs
fi
cargo fmt --manifest-path desktop/Cargo.toml -- --check
cargo clippy --manifest-path desktop/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path desktop/Cargo.toml --locked -- --include-ignored
