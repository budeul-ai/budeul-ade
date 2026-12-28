<a href="README.md"><img src="src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# budeul ADE roadmap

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
[protocol guide](docs/protocol.md) lists the supported tools. The
[architecture guide](docs/architecture.md) describes execution, recovery and operator reads.

Default workers see `workspace_capabilities`, `session_open`, `turn_start`,
`turn_read` and `turn_cancel`. Other tools depend on [caller role and
operator configuration](docs/protocol.md#optional-tools-and-migration).

| Tool | Current behavior |
| --- | --- |
| `workspace_capabilities` | Inspect policy, authorization mode and available CLI choices without starting a turn. |
| `workspace_events` | Resume a workspace event cursor or wait for activity and pending approvals. |
| `session_history` | Read bounded pages across selected conversations with optional verified answers. |
| `session_list` | Discover sessions and their latest turns within an assignment. |
| `session_settings` | Inspect allowed modes and replace future defaults using a revision check. |
| `workspace_settings` | Configure public profiles with dedicated operator authority. |
| `session_resume` | Explicitly reopen eligible historical denials. |
| `approval_list` | Discover waiting decisions on one authenticated endpoint. |
| `approval_read` | Inspect a pending proposed edit with reviewer authority. |
| `approval_respond` | Allow or deny a pending edit with separate reviewer authority. |
| `session_open` | Open a conversation or recover its ID after a lost response. |
| `turn_start` | Queue one instruction and recognize retries by request ID. |
| `turn_read` | Read a turn after a [status notification](docs/protocol.md#follow-one-long-running-turn) or bounded wait. Page through the result. |
| `turn_followup` | Queue a next turn, check delivery or withdraw a pending instruction. |
| `workspace_files`, `workspace_read` | List and read approved text at a pinned digest while idle. |
| `exec_command` | Run an isolated noninteractive command on a read-only Linux working tree. |
| `artifact_read` | Retrieve explicitly shared receipts, patches and test excerpts. |
| `check_start` | Run a named Linux check against approved files without invoking a model. |
| `turn_cancel` | Request termination and check the final state with `turn_read`. |
| `session_close` | Close an idle conversation and retain its recorded results. |

One assignment serves one prepared working tree and runs one turn at a time.
Sessions have independent histories and share files. The operator can enable
edits, named test commands, and local export of selected evidence. A separate
supervisor can continue a turn through a listener restart. If the outcome
becomes uncertain, ADE blocks further execution in that assignment.

Personal workspaces persist across restarts. The [local operator](docs/linux.md#personal-headless-workspace)
can grant each MCP client independent worker, reviewer or settings access.
A host can still assign work using an expiring managed lease. The
[Claude Code integration](docs/protocol.md#claude-code-model-discovery) can
query the installed CLI for allowed Model and Effort choices and apply
trusted preferences to future turns.

Try the [two-turn demo](README.md#try-two-turns-offline) without a model account.

**Next**

- Measure reconnect latency and alert delivery with longer-lived multi-workspace subscriptions.
- Evaluate immediate input only with provider confirmation of delivery.
- Extend handoff and disconnect tests to longer, resource-limited deployments.

**Milestone check** — A replacement client can discover its active session,
recover missed progress, and continue or cancel the original turn. Tests
verify that the instruction ran once and that a stale client lost access.

## 2. Development workspaces

Operators can pin an initial snapshot of approved text files, enable isolated Linux checks and export up to 32 consecutive turns for one session. Broader workspace operations remain proposed.

- Prepare Git checkouts, branches, and worktrees from operator-approved sources.
- Browse files, search code, inspect diffs, and apply scoped edits.
- Run builds and tests with explicit limits. Add opt-in shell sessions and
  background process controls with bounded output and cancellation.
- Extend reviewable changes beyond the current allowlist and per-turn patch series.
- Support cleanup after the host has collected the evidence it needs.

**Milestone check** — With general shell access disabled, an agent can run an
approved test against a known revision, reproduce the failure, edit the code,
and rerun the test. A reviewer can apply the resulting patch in a clean
checkout and reproduce the passing result.

## 3. Multiple coding agents

Let operators choose a coding agent while preserving the session workflow.

Claude Code invocation, resume behavior and output parsing now live in the
[Claude integration](src/integrations/claude/mod.rs).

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

- Extend the existing Python, Codex CLI and StoneTread examples to more frameworks.
- Explore Rust, Python, and TypeScript libraries for reconnecting, following
  progress, and handling uncertain outcomes.
- Extend the local operator console and read-only exports with independent review workflows.

**Milestone check** — An operator can inspect and stop a task through the UI.
A headless client can observe the same result and finish its workflow with
the UI disabled.

## Contributing

Use [AGENTS.md](AGENTS.md) for the architecture, execution rules, and local
checks. For a proposed feature, describe a task a client cannot complete
today, the permissions it needs, and how the client recovers if it disconnects.
