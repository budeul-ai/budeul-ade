#!/usr/bin/env bash
# Paid, opt-in QA on a disposable assignment. Never called by check.sh or CI.
set -euo pipefail
cd "$(dirname "$0")/.."
export ADE_LIVE_PLANNER="${2:?choose terra or claude-planner}"
case "$ADE_LIVE_PLANNER" in
  terra) : "${OPENAI_API_KEY:?a funded OpenAI project with Terra access is required}" ;;
  claude-planner) unset OPENAI_API_KEY ;;
  *) echo "choose terra or claude-planner" >&2; exit 2 ;;
esac
unset ADE_LIVE_APPROVAL
case "${3:-direct}" in
  direct) ;;
  review) export ADE_LIVE_APPROVAL=1 ;;
  *) echo "choose direct or review" >&2; exit 2 ;;
esac
export ADE_LIVE_MODEL_FILE="${1:?path to a private Claude environment file}"
export ADE_LIVE_CLAUDE
ADE_LIVE_CLAUDE=$(command -v claude)
unset CLAUDE_CODE_OAUTH_TOKEN
unset CARGO_TARGET_DIR
if [[ -z "${ADE_TEST_BINARY:-}" ]]; then
  cargo build --locked
  export ADE_TEST_BINARY="$PWD/target/debug/budeul-ade"
fi
target=(--bin ade-stonetread)
controller=ade-stonetread
if [[ "$ADE_LIVE_PLANNER" = claude-planner ]]; then
  target=(--example ade-stonetread-dev)
  controller=examples/ade-stonetread-dev
fi
cargo build --manifest-path examples/stonetread/Cargo.toml --features "$ADE_LIVE_PLANNER" "${target[@]}"
export ADE_LIVE_CONTROLLER="$PWD/examples/stonetread/target/debug/$controller"
cargo test --manifest-path desktop/Cargo.toml --features live-qa --locked \
  studio::tests::live_stonetread_switch -- --ignored --exact --nocapture
