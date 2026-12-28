<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# Operating one Linux workspace

One ADE assignment covers one owner, one permitted job and one prepared working tree. Separate unrelated jobs at the OS boundary. A session ID separates conversation histories. Sessions in one assignment can read the same files.

For a personal development machine start with the
[persistent local configuration](#personal-headless-workspace). Issue each
agent its own [access credential](#independent-local-mcp-clients).
The following example covers temporary assignments controlled by a host.

## Operator configuration

Run the daemon as a dedicated unprivileged service account. Use a private local filesystem with working SQLite WAL and advisory locks. The JSON configuration, managed lease and optional model environment must be regular, owner-only files. Create the state and home directories with mode 0700. Place administrative files outside the workspace and all session homes.

```json
{
  "listen": "127.0.0.1:7823",
  "workspace_id": "example-7",
  "generation": 1,
  "workspace": "/srv/ade/job-7/work",
  "state_dir": "/srv/ade/job-7/data",
  "runner_home": "/srv/ade/job-7/homes",
  "lease_file": "/srv/ade/job-7/lease.json",
  "claude_path": "/opt/ade/launch-claude",
  "tools": "edit",
  "test_commands": ["ade-test-unit"],
  "evidence_files": ["src/example.rs", "tests/example.rs"],
  "timeout_seconds": 900
}
```

The service rejects non-loopback listeners, overlapping roots, executable paths inside work or session homes and group-writable launchers. The launcher and its ancestors must be owned by root or the service account and protected against group or public writes. A root-owned sticky ancestor is permitted. The listener pins the launcher identity and rechecks it at each launch. Linux executes the verified descriptor through /proc/self/fd. After an intentional launcher upgrade, restart the listener. Protect every parent directory of an administrative path. The worker must not be able to replace a launcher, lease, configuration file, workspace root or database.

Use `scripts/workspace.py init` for a disposable managed example. In production a trusted controller should choose a high-entropy random bearer, hand the plaintext only to the client, and atomically replace the owner-only lease file. The file contains `workspace_id`, `generation`, `worker_epoch`, `expires_at` as a Unix timestamp in seconds and `token_sha256` as 64 lowercase hexadecimal characters. A bearer is 32–512 printable bytes without spaces. Keep leases short and renew before expiry.

- **Controller handoff** keeps the workspace and generation. Increment the epoch and rotate the token. The replacement controller can inspect and cancel the existing turn. Stale commands are rejected.
- **Assignment change** requires a new generation and fresh directories. Never transfer a previous owner's token, session history or SQLite database.
- **Revocation** invalidates the lease. A live supervisor checks authorization while the CLI runs and stops the process group when the lease disappears or expires.
- **Retirement** requires confirmed termination, evidence export and deletion of the working tree, state, every session home, capabilities and any external snapshots. A closed MCP session alone leaves these on disk.

The connector should reach ADE through a private HTTPS gateway with verified client identity and exact path routing. Pass the bearer over TLS, preserve Origin, set Host to the loopback upstream, and disable request, response and header logging. Permit only selected agent workers. Do not expose the listener or forward an administration socket to model tools.

## Isolate the actual subprocess

The built-in runner clears the parent environment, gives each session a private HOME and config directory by default, and starts a separate process group. It supplies a fixed Claude Code argument list. The default read profile allows Read, Glob and Grep. The edit profile adds Write and Edit. Bash is absent unless the operator configures up to eight exact entry points named `ade-test-*`. The API and relay paths run in bare mode. A dedicated subscription workspace can use the separate [setup token](#subscription-token) path.

**A process group and CLI permission settings cannot isolate hostile code.** For an untrusted checkout, install a separately controlled launcher. The Linux examples require unprivileged user namespaces, Bubblewrap and a dedicated image layout. Validate the examples against your distribution before enabling them.

1. Install [launch-claude](../examples/linux/launch-claude) outside the workspace. Create a read-only minimal root at `/opt/ade/cli-root` containing Claude Code, its runtime libraries, Bash, a POSIX shell, curl, sleep, socat and Bubblewrap. Install [ade-relay-entry](../examples/linux/ade-relay-entry) as /usr/local/bin/ade-relay-entry in the CLI root. Include empty directories for the bind mounts. Do not mount a host home or the host root.
2. Supply a private model relay socket at `/run/ade-model/relay.sock`. The relay must replace the placeholder authorization with its own upstream credential and restrict model, endpoint, cost and rate. The CLI namespace has a private loopback and the relay socket. It has no host network, database or tool token. Implement a local GET /healthz returning 200 or 204 when ready. The launcher waits for that endpoint and stops on failure. The read profile uses a read-only workspace bind. Only the edit profile receives a writable bind.
3. If tests are needed, install [ade-test-unit](../examples/linux/ade-test-unit) in the CLI image under `/usr/local/bin`. Provide another read-only root at `/opt/ade/test-root` **inside that image**. Include the compiler, offline dependencies and an operator-controlled `/usr/local/bin/test-project`. Write build products to private temporary storage. The nested namespace should expose only the repository, test toolchain, private process table and temporary files.
4. Apply CPU, process, memory, wall-clock and disk limits at the VM or cgroup boundary. Provide a lifecycle manager that can stop all descendants, including detached processes. A listener restart that also kills the supervisor results in `unknown`. Keep the supervisor alive for a listener-only handoff, or drain running turns first.
5. Before onboarding code, test that the CLI cannot read the ADE database or lease and that a test process cannot read model credentials, session files, sockets, parent processes or any external network. Test cancellation and expiration with a real child process. If nested namespaces are unavailable, leave `test_commands` empty and use a separate verification environment.

For a trusted read-only trial, the administrator may instead point `claude_path` directly at Claude Code and provide a private `model_env_file`. For API authentication the JSON object accepts only `ANTHROPIC_BASE_URL`, `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_MODEL`, `ANTHROPIC_CUSTOM_HEADERS` and `NODE_EXTRA_CA_CERTS`. Supplying model environment values together with named test commands is rejected. Prefer an isolated relay for any shared deployment. Do not copy personal CLI credentials or enable permission bypass.

## Subscription token

Use this option only with a dedicated, trusted workspace for the subscription owner. Configure an operator-controlled Claude Code binary that supports the [required CLI flags](https://code.claude.com/docs/en/cli-reference). Use a separate service account with no other saved login or provider overrides. The [example relay launcher](../examples/linux/launch-claude) rejects a subscription token because it sets its own endpoint and credentials.

1. Generate a token using [`claude setup-token`](https://code.claude.com/docs/en/authentication#generate-a-long-lived-token) on a trusted device. Provision a new owner-only `0600` file outside the workspace and session homes. The only JSON member is `CLAUDE_CODE_OAUTH_TOKEN`, a nonempty string without spaces or control characters.
2. Set `model_env_file` to its absolute path and remove named test commands. The daemon validates the file at startup and before each launch. The CLI receives the value in its process environment. Keep the service account and process table isolated from other jobs. Rotate credentials by replacing the private file atomically between turns. Use a new assignment and fresh directories when changing accounts.
3. Check the configuration with `budeul-ade check --config <config-file>`. This does not verify a subscription, its expiration or network access. For this path the CLI receives `--safe-mode --restricted` with workspace-bounded tools, MCP restrictions, disabled slash commands, isolated HOME and the selected permission mode on new and resumed turns.

## What to monitor

Observe pending and expired leases, supervisor exits, unknown results, disk consumption and request latency. Avoid logging protocol payloads, model prompts, headers and raw CLI streams. The service stores response text and approved evidence in a private SQLite database. Claude also stores its own history in the per-session home for explicit resume. Treat both locations as sensitive and set a retention window. A 24-step CLI limit and the configurable 1–86400 second deadline supplement the external resource limits.

## Personal headless workspace

Use `python3 scripts/workspace.py local "$HOME/ade-local" "$(command -v claude)" --ephemeral-port`
for a fresh private folder. Edit its owner-only configuration to select the
appropriate provider input before starting the daemon. The local configuration
sets `"access":"local"` and omits `lease_file`. It does not create a
client credential. Start with `serve --config "$HOME/ade-local/config.json"
--ui "$HOME/ade-local/console"` for a private operator console.
Use a separate, fresh directory for the console. Normal headless use
requires no desktop or display server.

Omitting `access` selects the legacy managed contract and requires a valid
`lease_file`. Mixing both policies returns `invalid_access_policy`.
A managed workspace remains under the host's lifecycle policy. See
[lease commands](#lease-commands) for this compatibility path.

## Discover Claude Code choices

Set `"model_discovery":true` on a trusted configuration and check
`budeul-ade models --config "$CONFIG"`. [Discovery](protocol.md#claude-code-model-discovery)
runs only the pinned executable with a bounded timeout. It can contact the
configured account. Keep discovery disabled for wrappers that cannot handle
control requests. Existing configurations default to static operator policy.

### Personal Claude Code profile

Use this opt-in configuration only for trusted personal projects. Add these
fields to an existing **local** configuration and leave `model_env_file`
unset when using the OS login.

```json
{
  "access": "local",
  "model_discovery": true,
  "claude_login": true,
  "claude_settings": true
}
```

- Check the selected user's sign-in with `claude auth status` outside ADE.
  `claude_login` lets the installed CLI use its usual account and transcript
  location under the OS user's home. ADE does not read credential contents.
  Keep the same account and storage mode when resuming sessions.
- `claude_settings` reads only a projection of `~/.claude/settings.json`.
  To use another file, set the absolute `claude_settings_file` outside the
  workspace and session homes. Use an owned regular file up to 256 KiB without
  group or public writes. A missing user default is allowed. Explicit paths
  must exist. Unsafe or malformed profiles return `invalid_claude_profile`.
  The settings projection also works with isolated setup-token sessions.
- The CLI receives an explicit tool list, restricted execution, a strict MCP
  configuration and disabled slash commands. Native login uses
  [safe mode](https://code.claude.com/docs/en/cli-reference). Administrator
  policies can still apply. An OS account with private credentials and
  history is a trust boundary. Keep remote or untrusted assignments in a
  separate sandbox with their own homes. Named shell tests and executable
  extension profiles are incompatible with personal profile integration.

## Independent local MCP clients

Create a local assignment first. Use a separate protected directory outside
the coding tree, session homes and any isolated check root. The operator can
issue a worker, an independent reviewer or a settings client.

```sh
CONFIG="$HOME/ade-local/config.json"
mkdir -m 700 "$HOME/ade-clients"
END=$(( $(date +%s) + 3600 ))
budeul-ade access issue --config "$CONFIG" --client planner --role worker --token-out "$HOME/ade-clients/planner.token"
budeul-ade access issue --config "$CONFIG" --client human --role reviewer --token-out "$HOME/ade-clients/review.token" --until "$END"
budeul-ade access list --config "$CONFIG"
budeul-ade access rotate --config "$CONFIG" --client planner --expect 1 --token-out "$HOME/ade-clients/next.token"
budeul-ade access revoke --config "$CONFIG" --client planner --expect 2
```

Use an absolute Unix time for `END`. Omit `--until` at issuance for no
expiration. Rotation keeps an existing expiry unless a new one is supplied.
Use a new absolute token path in a user-owned directory with mode 0700.
An unsafe path returns `invalid_credential_destination`. Access files are created exclusively with mode 0600. Keep them out of model
context. List returns public client names, roles, versions and state. A failed
file write rolls back the operation. If a reply is lost, inspect the current
version and state before using the file. Retire unused files locally.

All changes are local CLI operations outside MCP. Versions are per client.
Rotation and revocation require the expected version. Revoke retains a
tombstone. To replace an expired or revoked identity, issue a new name.
A time limit on a client does not expire the workspace. For assignment-wide
deadlines and host-controlled termination, use managed operation.

## Connect a host to a VM

Run `budeul-ade serve --config "$CONFIG"` inside the VM. Keep the listener
on loopback. Use its actual port in the forward. For example, with verified
SSH host keys and an ADE listener on port 17823 in each VM, run each command
in a separate host terminal.

```sh
ssh -NT -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:17823:127.0.0.1:17823 developer-vm
ssh -NT -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:17824:127.0.0.1:17823 verifier-vm
```

Use the local `/mcp` endpoint for each connection. Deliver the corresponding
worker file to a separate private host directory through a trusted operator
channel. Keep the reviewer identity separate. Bind each route to the
`assignment_id` from the operator's workspace record. Recheck it after a
reconnect and recover the original turn by request ID. Replacing a tunnel
does not require signing Claude Code in again.

## Lease commands

Only the local operator can update a lease. Use an absolute lease path under a trusted parent. Do not mix the commands with writers that ignore the lock in the assignment state directory.

```sh
budeul-ade lease status --config "$CONFIG"
budeul-ade lease renew --config "$CONFIG" --expect "$WORKSPACE" "$GEN" "$EPOCH" "$EXPIRY" --until "$END"
budeul-ade lease handoff --config "$CONFIG" --expect "$WORKSPACE" "$GEN" "$EPOCH" "$EXPIRY" \
  --until "$END" --token-out "$HOME/private/worker-next.token"
budeul-ade lease revoke --config "$CONFIG" --expect "$WORKSPACE" "$GEN" "$EPOCH" "$EXPIRY"
```

These are separate examples. Read status before each change and compare it with the host's assignment records. Use `workspace_id`, `generation`, `worker_epoch` and `expires_at` for the four expected values. Times are absolute Unix seconds. When another update wins, `stale_lease` or `lease_update_busy` requires a fresh inspection. Never retry a stale write blindly.

- **Renew** extends a valid lease without changing the credential or epoch. The demo helper's historical `renew` action still **rotates** the credential using the handoff command.
- **Handoff** creates a new owner-only file in a private directory before publishing a new epoch and token hash. The destination must not already exist. Read the credential from the protected file only after confirming the new epoch. A live CLI can continue. A follow-up queued by the old controller loses authorization.
- **Recovery** starts with status. If the previous epoch is still active after a write failure, the new file is unused. Remove it securely and retry with a new destination. If the epoch advanced, use its delivered credential or perform another authorized handoff. Never restore an old lease file. The demo helper stages its replacement in `client.<epoch>.token` before renaming it to `client.token`.
- **Revoke** records a tombstone with expiry zero. Renew and handoff reject that assignment. `state: revoked` confirms loss of access. Inspect `last_turn` separately for the latest committed supervisor outcome. It can still be running. An absent terminal record or an unknown outcome requires external inspection. Status never signals a stored PID.

## Local dashboard

```sh
budeul-ade dashboard --config "$CONFIG" --out "$HOME/ade-view" --watch
```

Open `index.html` directly in a browser. Choose a new directory under a trusted parent. With `--watch`, keep the writer running and leave the companion `state.js` and `watch.js` beside the page. The writer checks for database commits every second. The live indicator shows when updates stop. Without `--watch` you get a standalone snapshot.

**The default view includes potentially sensitive output.** Keep it private. Use `--metadata-only` to exclude assistant text, answers, file contents and test logs. Retire the entire directory with the assignment. A revoked lease does not delete local exports. The operator view has no HTTP server, bearer or write controls. Use the authorized MCP client to cancel a turn.

- **Sessions** shows the 50 most recently active conversations, then idle ones if space remains. Search by public label, session ID or turn ID with Cmd+K or Ctrl+K. The status filters apply to the latest turn. Set an optional public `workspace_label` for the breadcrumb. The host can name a conversation with `session_open.label`. Neither label should contain private data.
- **Output** separates filtered assistant progress and named tool requests from a successful final response. It renders text, basic Markdown and code blocks. It excludes raw prompts, request IDs, provider IDs, reasoning, tool arguments and stderr. A response can still repeat sensitive input. A tool request alone does not establish execution. Live updates follow committed events, not every terminal keystroke.
- **History** selects one of the latest 20 turns in that conversation. Switch using the turn picker or its arrows. **Changes** shows approved per-turn patches with line numbers, counts and foldable files. Copy the patch for a complete file beyond the 1,500-line display limit. **Tests** shows only captured check logs or approved command excerpts. **Details** includes the state sequence and artifact digests. Drag the separator to resize, or focus it and press the arrow keys.
- The operator output budget is 8 MiB of serialized payload across sessions, with priority given to recent sessions and recent turns inside them. When a whole turn no longer fits, the remaining turns keep their metadata. A missing receipt or a digest mismatch suppresses the affected terminal output. The view never fetches assets, sends model requests or grants additional access.

## Approved snapshots

Set `evidence_files` to an explicit list of non-sensitive, relative text paths. On a trusted clean copy of the expected source run the following.

```sh
budeul-ade snapshot --config "$CLEAN_CONFIG"
```

The JSON includes a `files` map and `sha256`. The digest covers the compact UTF-8 JSON map of sorted paths to lowercase SHA-256 content hashes. Absence is encoded as null, distinct from an empty file. Use the returned digest as `expected_snapshot_sha256` in the new assignment configuration. Keep the independently verified source revision in `base_revision` if available. Do not compute a trusted expectation from the unchecked job itself.

`check` compares the initial files before preparation. The supervisor repeats the comparison before the first execution, under the assignment lock. A mismatch produces `snapshot_mismatch` without starting the CLI. The verification record survives handoffs, edits and listener restarts in that generation. Changes to the expected digest or approved scope require fresh state.

The scope is `approved_text_files_v1`. Unlisted files and directories are outside the claim. Listed deletions and creations change the digest. Symlinks, hardlinks, non-text files, executable files and unsafe paths are rejected under the same limits as [evidence capture](protocol.md#collecting-evidence). Ordinary permission bits, ownership and timestamps are outside the digest. Protect the prepared tree from concurrent external writers. Use an immutable source and separate OS isolation for complete repository integrity.

## Read-only development commands

Leave `commands` absent on general installations. To offer `exec_command`,
prepare a fresh Linux assignment with an independently maintained image.
The following example adds one tool to the default five.

```json
{"commands":{"root":"/opt/ade/command-root","timeout_seconds":60}}
```

This grants **every worker of the assignment** read access to the full
working tree, including untracked files, hidden files and Git history.
Use a clean checkout and remove credentials, sensitive remotes, host
sockets, device nodes and nested mounts. Keep source-control publishing,
model profiles and ADE state outside both roots. Use `mcp_workspace_files`
instead when sharing only approved text. The shell grant is independent of
the Claude read or edit policy. Enabling, changing or removing `commands`
changes the assignment binding. Keep an existing assignment and prepare
separate state to give a new controller shell access.

Install `/usr/bin/bwrap` with unprivileged user namespaces. Allow Linux
[`openat2`](https://man7.org/linux/man-pages/man2/openat2.2.html) so the
image shell can be validated relative to the image root. Use an absolute,
canonical, trusted image directory with `/bin/sh`, required libraries,
empty `/dev`, `/proc`, `/tmp` and `/workspace` mount points and only the
desired development tools. Include Git or other utilities as needed. Keep
the image and its parents protected against changes. Configure a deadline
of 1 to 3600 seconds. Run `budeul-ade check --config "$CONFIG"` before
serving. Startup probes the actual sandbox, including its script transport.
Unsupported platforms and failed probes reject the configuration.

ADE uses [Bubblewrap](https://github.com/containers/bubblewrap) with private
namespaces, cleared environment, dropped capabilities, read-only image and
workspace mounts, and a fresh 64 MiB temporary filesystem. The command
starts at `/workspace` with `HOME=/tmp` and a fixed `PATH`. Stdin is closed
to interaction. Commands have no external network, provider credential or
writable checkout. Start with `git status --short` or `git diff --stat`
if the image includes Git. Builds and tests need preinstalled dependencies
and must fit their writable files under the 64 MiB temporary filesystem.
Prefer a prebuilt test executable for larger projects. Use named checks for
reproducible verification on the approved inputs.

Treat an arbitrary command as untrusted code. Enforce process, memory,
CPU, disk and other limits at the VM or cgroup boundary. Review the
[Bubblewrap options](https://manpages.debian.org/trixie/bubblewrap/bwrap.1.en.html)
for your distribution. Output screening is a last check. It cannot make a
checkout containing secrets safe to share. See [command recovery and
errors](protocol.md#run-a-development-command).

## Independent Linux checks

This opt-in path uses `check_start`. It runs independently of Claude Code and does not grant Bash access to the agent. Example configuration fields follow.

```json
{
  "evidence_files": ["src/demo.rs", "tests/demo.rs"],
  "checks": {
    "root": "/opt/ade/check-root",
    "targets": ["ade-test-unit"],
    "timeout_seconds": 60
  }
}
```

Provide a trusted, dedicated, immutable minimal Linux root with `/bin/sh`, runtime libraries, the offline toolchain and fixed executable targets under `/usr/local/bin`. Include empty `/dev`, `/proc`, `/tmp` and `/workspace` mount points. Use up to eight simple `ade-test-*` names. Each operator-installed entry point fixes the arguments and environment, reads source under `/workspace` and writes temporary products under `/tmp`. Never put host homes, credentials, sockets, administrative files, deployment keys or nested host mounts in the image. Use dedicated VM or cgroup limits for memory, processes, CPU and disk.

The listener probes `/usr/bin/bwrap`, user namespaces and the image shell on startup. A configured check failure at startup rejects the configuration. Remove `checks` for a fresh assignment on unsupported machines. Every check runs inside Bubblewrap with private namespaces, no external network, cleared environment, dropped capabilities, a read-only image, a read-only copy of the approved text files and a 64 MiB temporary filesystem. The runner never falls back to host execution. The snapshot hash in the check record identifies the tested copy. This approach is intended for small approved inputs, under the existing evidence limits.

Exit zero indicates success. Codes 1–125 indicate test failure. Reserve 126–255 for runner errors or signal termination. Keep combined output within 24 KiB. Excessive output stops the check. Unsafe text, invalid UTF-8 or excessive serialized evidence withholds the log. Use local export to inspect `tests.jsonl`. The test target and logs remain untrusted observations. Run `scripts/test-linux-checks.sh` on an unprivileged Linux host with Bubblewrap to exercise an offline failure, edit, success, cancellation and timeout.

The [two-VM example](../examples/stonetread/multi-vm.md) keeps the
development workspace separate from a clean offline build. It compares the
source archive, approved file snapshot and named check receipt, then sends
the PR to a fresh read-only session.

## Optional conversation settings

- `allow_followups` defaults to false. When enabled, the next prompt and authorization fingerprint are temporarily stored in an owner-only `pending-*.json` file in the state directory. The supervisor removes it at resolution. Include orphaned files in private-state cleanup after crashes. See [delivery states](protocol.md#target-a-running-turn).
- `public_models` maps exact operator-known model strings to public labels. An example is `{"team-alias":"requested-small","canonical-model-name":"observed-small"}`. Only local receipts include these labels. `model.requested` reflects a mapped `ANTHROPIC_MODEL`. `model.observed` requires an unambiguous mapped assistant message model. Missing or conflicting observations and unsupported effort fields are null. A failed provider call triggers no ADE model substitution or automatic retry.

## Interactive console

```sh
budeul-ade serve --config "$CONFIG" --ui "$HOME/ade-console"
```

Use a new absolute directory under a trusted parent outside administrative, work and runner directories. Open its owner-only `open.html` on the same computer. This file is a private launch capability. The server binds a second ephemeral port on IPv4 loopback. The main MCP route continues to reject browser origins. Plain `serve` has no browser listener.

The launcher passes a separate random UI ticket in the fragment and the page immediately removes it from the address bar. The tab keeps that ticket in session storage for reloads. Each command uses a custom header, an exact browser origin and a server-side check of the lease bound at startup. There is no permissive CORS or cookie-based login. The operator must trust the local browser profile and its extensions. Keep launch files out of sync folders, screenshots and chat. Use a separate profile for sensitive jobs.

A valid console can see approved local evidence and control conversations across this assignment. It can open and close sessions, send an instruction, queue or withdraw a follow-up, and request cancellation. All execution shares the MCP store, authorization, slot and supervisor. Closing the tab does not cancel a turn. The UI never receives the model credential or MCP bearer. Browser-submitted prompts are held in page memory for display. ADE retains hashes, answers and evidence as described in the [protocol](protocol.md). Claude's own session history may also retain inputs. Do not enter secrets.

The composer sends on Enter and inserts a newline on Shift+Enter. During a running coding turn it offers a single explicit queue when enabled. It never treats a queued item as immediate input. Withdrawal targets the specific pending item. Once scheduled, use the new turn's cancel control. Cancellation can leave edits on disk. Wait for a terminal status. An uncertain outcome quarantines the assignment.

Same-controller renewal keeps a connected page usable. A rotated or revoked lease denies the prior UI ticket. A replacement controller can use MCP immediately. To issue a fresh browser ticket, restart only the listener with a valid lease and a new UI directory. Delete old launch files when retiring them. Never forward the UI port through an unauthenticated reverse proxy.

## Claude Code execution policy

The optional `execution` object in the private configuration controls Claude Code
launches. An omitted policy keeps the existing 24-step, noninteractive defaults.
Use public names as keys in `models`. The values are the actual CLI model names.
Never put secrets in either field. Example for an edit workspace

```json
{
  "execution": {
    "models": {"quick":"sonnet","deep":"opus"},
    "defaults": {"model":"quick","max_turns":12},
    "max_turns": 32, "max_budget_usd": 5,
    "profiles": {"review":{"permission_mode":"plan","effort":"high"}}
  }
}
```

Use `auto: true` only with a compatible provider and model. Plan removes write
tools. Only dontAsk retains any configured named test commands. A budget limits
the CLI estimate for one run and may be exceeded. The workspace timeout still
applies. Operator model routing and authentication stay private.

### Operator extension catalog

Set `execution.extensions` to a map of public IDs to approved definitions.
Example for an ordinary restricted runner

```json
{
  "guide":{"kind":"context","text":"Check the public protocol guide for compatibility."},
  "review-notes":{"kind":"skill","text":"Report a reproduction and the smallest regression test."},
  "style":{"kind":"system_prompt","text":"Keep final reports under 200 words."}
}
```

These are explicit instruction blocks appended via a private prompt file.
A skill here is its reviewed text, without auto-discovery, scripts or slash
commands. Copy only the reviewed instructions from a SKILL.md or CLAUDE.md.
The CLI refreshes prompt sections each turn when a catalog is configured.
Old messages remain in the conversation. Removing an extension cannot erase
context already sent. Use a new session for a clean context.

The following definitions may execute programs or connect to services.
Use an independently isolated launcher with out-of-band authentication, no
`model_env_file` or named tests, edit access and explicit
`execution.isolated_extensions=true`. Example objects for an operator to
adapt after reviewing the binaries, paths, data and network permissions

```json
{
  "docs":{"kind":"mcp","server":{"command":"/opt/ade/docs-mcp"},"tools":["lookup"]},
  "audit":{"kind":"hook","event":"PostToolUse","command":"/opt/ade/record-check"},
  "reviewer":{"kind":"agent","description":"Review code","prompt":"Review the requested change."},
  "local":{"kind":"plugin","directory":"/opt/ade/plugins/local","skills":["local:review"]}
}
```

The settings UI and MCP select IDs. The operator controls all definitions,
including the MCP tool names to preapprove. Use one custom main agent per
run. The accepted hook events are SessionStart, PreToolUse, PostToolUse and
Stop. Enable executable entries only with dontAsk and an edit-capable
profile. A native extension run keeps restricted mode, empty setting sources,
strict MCP configuration and disabled slash commands unless an operator lists
native plugin skills. The optional plugin `skills` array enables the Skill tool
and preapproves the listed exact `plugin:skill` names. This also enables Claude
skill discovery. Use a trusted plugin and ensure the isolated runner cannot
discover unreviewed project or user skills. Native extension runs omit bare and safe
modes to allow explicit extensions. The isolation boundary must prevent all
untrusted configuration, executable or plugin changes, including symlinks
and plugin dependencies. Pin the external files outside the working tree.
Validate with `budeul-ade check --config FILE` before starting the listener.
The opt-in flag does not create an OS sandbox or verify third-party behavior.

Keep secrets out of extension definitions, even static server arguments.
The configuration is limited to 32 KiB. A turn uses temporary private
`inputs-*.json` files in the state directory. The supervisor unlinks them
after the CLI exits. Include orphaned files in cleanup after a crash.

## Settings client

For a persistent local workspace issue a dedicated settings client.

```sh
budeul-ade access issue --config "$CONFIG" --client preferences --role settings --token-out "$PRIVATE/settings.token"
```

For a managed workspace, start a listener with a fresh file
in a private operator directory outside the workspace and runner homes.

```sh
budeul-ade serve --config "$CONFIG" --settings-token-out "$PRIVATE/settings.token"
```

Configure a dedicated trusted MCP client to use the file's contents as its
bearer. The credential permits only `workspace_settings` and
`workspace_capabilities`. Its lifetime ends on lease handoff, revocation,
expiry or listener exit. Remove the unused private file at shutdown. Other
tools return `settings_only`. Never put this bearer in model context, CLI
arguments, workspace files or tool inputs. A normal listener does not issue
this capability. The existing private operator view can also manage preferences.

Back up the state database while idle before upgrading. Version 4 adds a separate empty client registry and preserves
workspace settings and replay tables across both version 2 schema shapes and version 3.
Older daemons reject the upgraded database. Restore a matching backup if
you need to roll back. Provider homes and conversation IDs stay in place.
