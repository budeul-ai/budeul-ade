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
# Exercise the actual release binaries without a CLI, endpoint or credentials.
cargo test --manifest-path "$manifest" --release --all-features --test provider_isolation
cargo build --manifest-path "$manifest" --release --all-features --example ade-stonetread-dev
planner=examples/stonetread/target/release/examples/ade-stonetread-dev
for flag in --repository --claude-planner; do
  if message=$(env -i "$planner" "$flag" 2>&1) || [[ "$message" != *"requires a development build"* ]]; then
    echo "The optimized example must reject $flag before looking up a workspace" >&2
    exit 1
  fi
done
cargo build --manifest-path "$manifest" --bin ade-stonetread
python3 examples/stonetread/test_human.py
python3 examples/stonetread/test_watch.py
python3 examples/stonetread/test_headless.py
python3 examples/stonetread/test_verify_workspaces.py
python3 examples/stonetread/test_compare_observation.py
python3 examples/stonetread/test_package_change.py
