#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --test-threads=2
cargo build --locked
python3 scripts/smoke.py
if command -v shellcheck >/dev/null; then
  shellcheck scripts/*.sh examples/linux/*
fi
