# Budeul ADE roadmap

Our goal is to let an AI agent work through a development task from the first
question about a codebase to a change that someone else can reproduce and
review. A client using the Model Context Protocol (MCP) should be able to
do this on a machine the user controls.

The first milestone is in progress. Later milestones describe proposed work.
Their order reflects current priorities and can change with user feedback.

## 1. Reliable Claude Code sessions

**Available today**

An MCP client can open a conversation, submit an instruction, disconnect,
look up the original turn, and send a follow-up in the same session. The
[protocol guide](docs/protocol.md) covers all five tools.

| Tool | Current behavior |
| --- | --- |
| `session_open` | Open a conversation or recover its ID after a lost response. |
| `turn_start` | Queue one instruction and recognize retries by request ID. |
| `turn_read` | Page through progress and retrieve the outcome and artifact references. |
| `turn_cancel` | Request termination and check the final state with `turn_read`. |
| `session_close` | Close an idle conversation and retain its recorded results. |

One assignment serves one prepared working tree and runs one turn at a time.
Sessions have independent histories and share files. The operator can enable
edits, named test commands, and local export of selected evidence. A separate
supervisor can continue a turn through a listener restart. If the outcome
becomes uncertain, ADE blocks further execution in that assignment.

Try the [two-turn demo](README.md#try-two-turns-offline) without a model account.

**Next**

- List sessions and inspect their status within the caller's assignment.
- Stream progress from a saved cursor while keeping polling available.
- Test long turns through repeated disconnects, controller handoffs, and
  listener restarts.
- Explore follow-up instructions during execution. Let the client distinguish
  immediate delivery, queued delivery, and unsupported input.

**Milestone check** — A replacement client can discover its active session,
recover missed progress, and continue or cancel the original turn. Tests
verify that the instruction ran once and that a stale client lost access.

## 2. Development workspaces

Give clients direct tools to inspect and verify work in an authorized workspace.

- Prepare Git checkouts, branches, and worktrees from operator-approved sources.
- Browse files, search code, inspect diffs, and apply scoped edits.
- Run builds and tests with explicit limits. Add opt-in shell sessions and
  background process controls with bounded output and cancellation.
- Track changes across turns and export a reviewable patch with test results.
- Support cleanup after the host has collected the evidence it needs.

**Milestone check** — With general shell access disabled, an agent can run an
approved test against a known revision, reproduce the failure, edit the code,
and rerun the test. A reviewer can apply the resulting patch in a clean
checkout and reproduce the passing result.

## 3. Multiple coding agents

Let operators choose a coding agent while preserving the session workflow.

- Separate Claude Code invocation, resume behavior, and output parsing from
  shared execution and storage.
- Evaluate Codex CLI and OpenCode as additional integrations. Use a second
  implementation to identify which behaviors belong in a common interface.
- Advertise supported capabilities such as resume, cancellation, and live
  input. Return a clear error for unsupported operations.

**Milestone check** — The same MCP test client can run a two-turn conversation
with two different integrations. Each integration passes the shared retry,
cancellation, recovery, and credential isolation tests.

## 4. Parallel work and independent review

Support concurrent development in isolated workspaces. Keep task assignment
and approval decisions with the calling application.

- Run independent sessions in separate working trees with resource limits.
- Let an authorized reviewer receive selected changes and test evidence
  without inheriting the author's credentials or conversation history.
- Detect conflicting edits before combining changes. Preserve the base
  revision and the evidence from each contributor.

**Milestone check** — Two coding agents can work from the same base revision
in parallel. A reviewer can reproduce each change independently, identify a
conflict, and stop one job without interrupting the other.

## 5. Client libraries and human supervision

Make it easier to integrate ADE and inspect work in progress.

- Publish examples for independent MCP clients and agent frameworks.
- Explore Rust, Python, and TypeScript libraries for reconnecting, following
  progress, and handling uncertain outcomes.
- Offer an optional web interface for session timelines, diffs, test results,
  and authorized intervention.

**Milestone check** — An operator can inspect and stop a task through the UI.
A headless client can observe the same result and finish its workflow with
the UI disabled.

## Contributing

Use [AGENTS.md](AGENTS.md) for the architecture, execution rules, and local
checks. For a proposed feature, describe a task a client cannot complete
today, the permissions it needs, and how the client recovers if it disconnects.
