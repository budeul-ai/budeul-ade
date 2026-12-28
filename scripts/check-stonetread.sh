#!/usr/bin/env bash
# Isolated from the headless daemon's build and smoke suite.
set -euo pipefail
cd "$(dirname "$0")/.."
unset OPENAI_API_KEY CLAUDE_CODE_OAUTH_TOKEN CARGO_TARGET_DIR
if [[ -z "${ADE_TEST_BINARY:-}" ]]; then
  cargo build --locked
  export ADE_TEST_BINARY="$PWD/target/debug/budeul-ade"
fi
manifest=examples/stonetread/Cargo.toml
cargo fmt --manifest-path "$manifest" -- --check
cargo clippy --manifest-path "$manifest" --all-targets --features claude-planner -- -D warnings
cargo test --manifest-path "$manifest" --features claude-planner -- --include-ignored
cargo build --manifest-path "$manifest" --features claude-planner
python3 examples/stonetread/test_human.py
python3 examples/stonetread/test_watch.py
python3 examples/stonetread/test_headless.py
python3 examples/stonetread/test_verify_workspaces.py
python3 examples/stonetread/test_compare_observation.py
python3 examples/stonetread/test_package_change.py
