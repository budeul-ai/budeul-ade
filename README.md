<div align="center">

<img src="src/dashboard/ade.svg" alt="" width="80" height="80">

# budeul ADE

**Start, follow and resume Claude Code sessions over MCP.**

[Download](https://github.com/budeul-ai/budeul-ade/releases/latest) · [macOS](docs/desktop.md) · [Linux](docs/linux.md) · [MCP guide](docs/protocol.md) · [한국어](README.ko.md)

</div>

budeul Agent Development Environment lets an agent control Claude Code in a prepared workspace. If the connection drops, reconnect with the same request ID to find the original turn. A separate process keeps supervising the CLI through listener restarts.

[![The offline demo shows a Claude Code session, its final answer and the changes to two Rust files.](docs/images/dashboard.png)](#inspect-a-run-locally)

## Desktop or headless

[Build and publish](docs/releases.md) · [Operator UI](DESIGN.md)

New Desktop folders use a persistent private operator connection. The app restores
the previous session and restarts a lost local listener after verifying its
identity. External MCP callers need a separate access token.

On macOS, install the universal **budeul ADE.app** from the DMG. The [Tauri desktop client](docs/desktop.md) can launch its own daemon over a private pipe or attach to a running local console. Use ⌘O to connect, review the launcher and permissions in the app, and use ⌘N to open a session. Install Claude Code separately.

In **New Session** (⌘N), choose a recent **Workspace** or use **Choose Folder…** to select the directory Claude Code will work in. Check the path before selecting **Create Session**. A session name only labels a conversation. Existing sessions stay with their original workspace.

Use ⌘O to return to a recent workspace. The desktop remembers your session selection separately for each verified workspace and controller. Switching views keeps open MCP endpoints available to agents. Disconnecting an app-managed workspace or quitting the app closes its listener.

If the operator replaces a console file at the same location, select the recent workspace and [review the new connection](docs/desktop.md#reconnect). For a new console directory, choose its new private `open.html`.

On Linux, use the standalone binary and `budeul-ade serve --config FILE`. The default daemon only exposes MCP. No window system, desktop dependencies or browser listener are required.

### Configure Claude Code

For new local folders choose **Use Claude Code login** or **Use JSON…**.
The trusted CLI supplies available models and the desktop applies allowed
user preferences. **Refresh models** updates the catalog. Native login
uses Claude Code's user home and transcript storage. See the
[profile and isolation guide](docs/linux.md#personal-claude-code-profile).

Choose an allowed **Model** for a new session. The composer overrides **Model**, **Effort** and **Permission mode** for one turn. The menu shows Claude Code values such as `dontAsk`, `plan`, `acceptEdits` and `manual`. Open the sliders
to save a session profile, import selected fields from Claude settings, or
choose registered extensions. For headless control see [MCP settings and one-use
approvals](docs/protocol.md#execution-settings-and-permissions) and
[operator policy](docs/linux.md#claude-code-execution-policy). Use **Workspace settings** to enable built-in aliases on an existing workspace without an execution block. An explicit operator catalog remains authoritative.

Existing workspaces can save model aliases and profiles through
[`workspace_settings`](docs/protocol.md#workspace-profiles). For headless
management issue a [separate operator token](docs/linux.md#settings-client).
Back up idle state before upgrading to database version 4.

For a [persistent local workspace](docs/linux.md#personal-headless-workspace)
use `scripts/workspace.py local`. A trusted local owner can reopen an idle
conversation without a workspace expiration. Use [per-client roles](docs/linux.md#independent-local-mcp-clients) for worker, reviewer and settings access. The demo below uses the
short-lived managed compatibility path.

## Try two turns offline

Use an unprivileged account on macOS or Linux with Rust 1.97+, a C compiler, Git and Python 3.9+. The fixture uses no provider credentials or network service.

```sh
cargo build --locked
python3 scripts/smoke.py
```

The script starts the actual server on a random loopback port. It negotiates MCP, lists the available tools, opens one conversation and asks a deterministic CLI to remember its previous input. It removes the disposable workspace on exit.

```text
Connected: workspace_capabilities, session_open, turn_start, turn_read, turn_cancel
Turn a: first
Turn b: first -> second
```

### Control Claude Code in the browser

Start the listener with the optional local operator console. Use the [workspace setup](#set-up-a-workspace) below first. Select a new output directory on each launch.

```sh
budeul-ade serve --config "$HOME/ade-demo/config.json" --ui "$HOME/ade-console"
```

Open `$HOME/ade-console/open.html` locally. The page launches the authenticated console on a separate loopback port. Use **New Session** to name a conversation in this workspace, or type directly to start one. Enter sends, Shift+Enter inserts a newline. Enable `"allow_followups": true` in a new assignment to queue and withdraw a next instruction during execution. The console and MCP clients share the same durable execution slot, permissions, history and cancellation outcomes.

Keep the launch file private. It grants operator access while this listener is running and the assignment permits it. For details see [interactive console](docs/linux.md#interactive-console). The ordinary `serve` command opens only MCP.

### Inspect a run locally

```sh
python3 scripts/smoke.py --dashboard "$PWD/target/ade-demo"
```

Open `target/ade-demo/index.html` in a browser. Use a new directory on each run. Select a session, read Claude's progress and final response, compare line-by-line changes, and inspect test output. The offline demo uses synthetic replies and test excerpts. The operator page needs no web server or bearer. Protect the generated files as private exports. Pass `--metadata-only` to the `dashboard` command for a view without the text or file contents. For read-only monitoring see [the operator dashboard](docs/linux.md#local-dashboard).

### Drive ADE from Codex

An optional [Codex CLI exercise](docs/codex.md) uses an authenticated Codex agent as the MCP client. It can check replay and recall or decide how to delegate a small file edit to Claude Code. The test creates a disposable assignment and leaves user-wide Codex settings alone.

### Drive ADE from StoneTread

With a sibling [StoneTread](https://github.com/budeul-ai/stonetread) checkout and Rust 1.100+, run `python3 examples/stonetread/run.py`. A scripted controller uses StoneTread's Runtime and MCP toolset to retry two starts, discover the session, check the answer and close it. See [the example](examples/stonetread/README.md) for the optional live trial, including a GPT-6.1 Terra planner using the OpenAI Responses API and a separate loopback protocol fixture. The ADE server has no framework dependency.

For development trials, the [live controller](examples/stonetread/README.md#review-a-repository-with-a-live-model)
can use Claude Code on the host as a StoneTread planner. This consumes
model quota and requires the separate debug example `ade-stonetread-dev`.
The ordinary `ade-stonetread` host handles MCP operations such as
`--status` and `--collect`. Claude Code on the VM uses its own login.

For long jobs, enable `"worker_features":["events"]` and use the
[StoneTread status observer](examples/stonetread/README.md#observe-a-long-running-request).
The host waits for a state change and checks the original request before
asking the planner to act again. You can [compare two real observers](examples/stonetread/README.md#compare-model-calls-and-elapsed-time)
on the same turn. The [two-VM example](examples/stonetread/multi-vm.md)
shows how to approve a patch, build it independently and review the PR in
a fresh session.

## Set up a workspace

Use a separate service account and a fresh private directory per assignment. Prepare the [isolated launcher](docs/linux.md) before connecting a real model to untrusted code.

```sh
cargo install --locked --path .
python3 scripts/workspace.py init "$HOME/ade-demo" "$PWD/fixtures/claude.py"
budeul-ade check --config "$HOME/ade-demo/config.json"
budeul-ade serve --config "$HOME/ade-demo/config.json"
```

The helper creates an empty `work/`, a private `data/` for SQLite, a `homes/` directory for separate CLI histories, a configuration file, a lease and a short-lived `client.token`. Keep the token outside the repository and model context. Provision the client through its secret store. Rotate the demo lease with `python3 scripts/workspace.py renew "$HOME/ade-demo"` and update the client's credential. For same-worker renewal, handoff or revocation, use the [operator commands](docs/linux.md#lease-commands).

Point a native Streamable HTTP MCP client at `http://127.0.0.1:7823/mcp`. Supply the trimmed token as a Bearer credential. The server rejects requests with an Origin header and accepts loopback listeners only. For a remote client, place the listener behind an authenticated private TLS gateway.

A default MCP worker sees **five tools**. Call `tools/list` with each
credential to discover its current permissions.

| Tool | What it does |
| --- | --- |
| `workspace_capabilities` | Reports the caller, active slot, execution policy and limits. Use `status_only: true` to skip model discovery. |
| `session_open` | Returns an opaque conversation ID. Reuse the same request ID after a lost response. |
| `turn_start` | Delegates one instruction. Keep the same session for follow-up instructions. |
| `turn_read` | Looks up status, progress and results by turn or request ID. |
| `turn_cancel` | Requests termination. Confirm the outcome with `turn_read`. |

**For existing hosts**, add `"worker_features":["sessions","events"]` to
the private configuration to restore session management and event
subscriptions. Restart the listener, reconnect and refresh `tools/list`.
Operators can grant workers preference access with `settings`. Approval
decisions require separate reviewer authority. See [all optional tools and upgrade
steps](docs/protocol.md#optional-tools-and-migration).

For repository inspection choose [approved text and captured
evidence](docs/protocol.md#read-approved-files-and-captured-evidence)
or enable [`exec_command`](docs/linux.md#read-only-development-commands)
in a dedicated Linux assignment. Commands read the entire working tree.
[`check_start`](docs/protocol.md#run-an-independent-check) runs named
checks against an approved snapshot. Each requires explicit configuration.

Each listener serves **one preassigned working tree**. Sessions have separate CLI histories and share that tree. Use different assignments for unrelated users or tasks. One turn runs at a time. Operators choose the account, CLI, endpoint, image and working tree.

## Use Claude Code

Configure `claude_path` as an absolute trusted launcher. The launcher receives the Claude Code argument list and the prompt on stdin. The first turn uses print mode with verbose stream JSON. Later turns use the recorded session ID with `--resume`. ADE uses the [Claude Code CLI](https://code.claude.com/docs/en/cli-reference) with `--restricted`, `--strict-mcp-config`, `--disable-slash-commands` and noninteractive `dontAsk` permissions by default.

The default profile allows file reads. Select `"tools": "edit"` for file changes. Named test entry points require a separate OS sandbox. The daemon enforces access and records outcomes. The launcher, VM, and operator enforce process isolation, network policy, resource quotas and cleanup. Do not attach a personal home, source-control credentials or deployment keys.

An interrupted CLI can leave changes on disk. An `unknown` outcome blocks further execution in that assignment. Inspect the workspace, recover evidence and retire the assignment. Never use a new request ID to guess whether a previous operation ran.

### Authenticate with a Claude subscription

For your own isolated workspace, run [`claude setup-token`](https://code.claude.com/docs/en/authentication#generate-a-long-lived-token) in a trusted terminal. Complete the browser authorization yourself. Save the generated value in a JSON file owned by the ADE service account with mode `0600`, outside the working tree and session homes. Use your secret manager to provision the file. Its only entry must be the token.

```json
{"CLAUDE_CODE_OAUTH_TOKEN":"<generated-token>"}
```

In the operator configuration, point `claude_path` at the trusted CLI, set `model_env_file` to the absolute file path and leave `test_commands` empty. Run `budeul-ade check --config <config-file>` before serving. This checks local settings without contacting the provider. Keep the subscription credential separate from the MCP client token. Never send it through a prompt, an MCP argument or a command line.

Claude Code [ignores the token in bare mode](https://code.claude.com/docs/en/headless#start-faster-with-bare-mode). ADE selects `--safe-mode` for this file and uses `--bare` for existing API and isolated relay setups. A client cannot select authentication. The token cannot be combined with endpoint overrides, other credentials, custom headers, any other model environment setting or named test commands. See [Linux deployment](docs/linux.md#subscription-token) for the isolation requirements.

## Review a change

Enable `events` to [subscribe to workspace activity](docs/protocol.md#workspace-events-and-approval-alerts).
Call `workspace_events` with the last cursor after reconnecting. Enable
`approval_status` to inspect pending requests and subscribe to approval alerts.
The [StoneTread watcher](examples/stonetread/README.md#watch-multiple-workspaces)
uses both features to monitor several listeners.

With `sessions` enabled, use [`session_history`](docs/protocol.md#batched-history) to read turns from up to 50 selected sessions. The [StoneTread reviewer](examples/stonetread/README.md#human-approval-over-mcp) can ask a person to allow or deny one pending edit and recover its recorded decision on reconnect.

The operator can [verify approved starting files](docs/linux.md#approved-snapshots), enable [isolated checks](docs/linux.md#independent-linux-checks) and [export a sequence of turns](docs/protocol.md#multi-turn-export). The default configuration leaves these features off. Before upgrading an existing installation, review [database compatibility](docs/protocol.md#upgrades).

## Verify and build

```sh
scripts/check.sh
rustup target add x86_64-unknown-linux-musl
scripts/build-linux.sh
# Optional ARM64 build
rustup target add aarch64-unknown-linux-musl
scripts/build-linux.sh aarch64
```

The check runs formatting, Clippy, unit and loopback integration tests, and the two-turn demonstration. With Chrome and Python Playwright installed, `python3 scripts/test-dashboard.py` also tests navigation, filtering and review across phone, tablet and desktop widths. The Linux build requires Zig and cargo-zigbuild. It emits a static executable and SHA-256 checksum under `target/<architecture>-unknown-linux-musl/release/`. The default architecture is `x86_64`. No model or VM is provisioned by these commands.

## License

budeul ADE is licensed under the [Apache License, Version 2.0](LICENSE). Install Claude Code separately under its own terms.
