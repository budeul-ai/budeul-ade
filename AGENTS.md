# Working on Budeul ADE

## Mission

Budeul Agent Development Environment (ADE) gives AI agents a self-hosted
development environment they can operate through the Model Context Protocol
(MCP). An agent should be able to inspect a codebase, delegate a change to a
coding agent, follow its progress, and collect evidence for independent review.

The first priority is reliable control of Claude Code sessions. If a client
starts a turn and loses the response, it must be able to reconnect after a
listener restart, find the original turn, and continue the conversation
without running the instruction twice.

See the [roadmap](ROADMAP.md) for future capabilities and the
[protocol guide](docs/protocol.md) for behavior clients can rely on today.

## Who owns what

| Component | Responsibility |
| --- | --- |
| Calling agent or host application | Plan work, choose who does it, obtain approvals, verify results, and decide what to publish or deploy. |
| ADE | Enforce workspace access, manage sessions and turns, supervise execution, and record outcomes and artifact references. |
| Coding agent integration | Translate a turn into a CLI invocation, resume the right conversation, and interpret provider-specific output. |
| Operator and infrastructure | Prepare and retire workspaces, provision credentials, isolate processes and files, and enforce network and resource limits. |

Design for standard MCP clients across agent frameworks. Leave application
workflows, organization policies, and infrastructure choices to the host.
Handle CLI flags and output formats inside the integration. Add shared
abstractions when multiple implementations need the same behavior.

## Preserve these behaviors

- **Separate the workspace, session, and turn.** One assignment has one
  prepared working tree. Sessions share its files and have separate conversation
  histories. Only one turn may run in an assignment at a time.
- **Make retries safe.** A repeated start with the same session, request ID,
  and prompt returns the original turn. A changed prompt with that ID returns
  `request_conflict`. Keep lookup by request ID available after a lost response.
- **Keep execution independent of HTTP.** A disconnect does not cancel work.
  Cancellation requires a confirmed outcome and can leave edits on disk. When
  the outcome is `unknown`, quarantine the assignment and never replay the turn.
- **Check authorization on every request.** In local workspaces check the
  individual client grant and role, including when approving or promoting
  queued work. Client expiry leaves the running supervisor and owner intact.
  In managed workspaces check the lease on every request. A controller
  handoff rotates the credential and advances `worker_epoch` within the
  same `generation`. A new assignment requires a new generation and fresh
  directories. Never transfer a previous owner's history.
- **Limit access by default.** Start with read access. The operator selects
  the workspace, executable, credentials, and allowed tools. Keep these out of
  MCP arguments. Require OS isolation for untrusted code. See the
  [Linux guide](docs/linux.md).
- **Make results inspectable.** Keep progress separate from final answers.
  Bound output, protect secrets, and export approved patches and test excerpts
  locally. A successful turn still needs independent verification.

## Where to work

| Change | Start here |
| --- | --- |
| MCP tools, schemas, and HTTP admission | [protocol.rs](src/protocol.rs), [server.rs](src/server.rs) |
| Configuration, leases, and trusted executables | [config.rs](src/config.rs), [launcher.rs](src/launcher.rs) |
| Caller authorization and local grants | [authorization.rs](src/authorization.rs), [access.rs](src/store/access.rs) |
| Trusted Claude Code choices | [catalog.rs](src/integrations/claude/catalog.rs), [profile.rs](src/integrations/claude/profile.rs), [execution.rs](src/execution.rs) |
| Command admission and dispatch | [command.rs](src/command.rs), [application.rs](src/application.rs), [channels.rs](src/channels.rs) |
| Request replay, cancellation, and recovery | [store.rs](src/store.rs), [schema.sql](src/schema.sql) |
| Process supervision and Claude Code output | [runner.rs](src/runner.rs), [integration](src/integrations/claude/mod.rs), [stream.rs](src/integrations/claude/stream.rs) |
| Event replay and MCP subscriptions | [events.rs](src/store/events.rs), [subscriptions.rs](src/server/subscriptions.rs) |
| Operator snapshots and session state | [dashboard.rs](src/store/dashboard.rs), [state.js](src/dashboard/state.js) |
| Evidence capture and local export | [evidence.rs](src/evidence.rs), [main.rs](src/main.rs) |

## Scope worker tools and commands

- **Keep worker access narrow.** The default tools are
  `workspace_capabilities`, `session_open`, `turn_start`, `turn_read`, and
  `turn_cancel`. Require matching role and operator scope at discovery, direct
  calls, reads, and subscription acknowledgements. Apply the same checks to
  approval and event features, each enabled independently.
- **Use subscriptions as hints.** Keep progress out of turn status alerts.
  After acknowledgement or reconnect, read the original request to confirm
  its state. Test approval changes and controller handoff with a live stream.
- **Treat commands as turns.** The opt-in Linux `exec_command` shares turn
  recovery and cancellation, excludes provider credentials, and keeps output
  distinct from provider answers and named check evidence.
- **Keep the host Claude CLI planner in development builds.** Its adapters
  live in `examples/stonetread/dev/`. The regular host handles MCP operations,
  including status and evidence collection. Preserve the separate VM-side
  Claude Code integration in ADE.
- **Test every affected boundary.** Cover both MCP versions, both ownership
  modes, and calls to hidden tools for protocol changes. Include
  `scripts/test-linux-checks.sh` for Linux execution changes.

## Before opening a pull request

1. Add a regression test for a bug or a client-visible behavior change. Use
   the [offline CLI fixture](fixtures/claude.py) and [MCP tests](tests/mcp.rs)
   to exercise retries, cancellation, or restart paths affected by the change.
2. Run `scripts/check.sh` as an unprivileged user. It checks formatting, Clippy,
   tests, the build, and a two-turn smoke test. Keep the default suite usable
   without provider credentials, paid services, or private infrastructure.
3. Preserve existing clients when extending tools. Document changes to inputs,
   outputs, errors, and recovery in the [protocol guide](docs/protocol.md).
   Update the [English](README.md) and [Korean](README.ko.md) quick starts
   when setup changes. Explain any compatibility impact and untested paths.
