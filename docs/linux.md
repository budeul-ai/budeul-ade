# Operating one Linux workspace

One ADE assignment covers one owner, one permitted job and one prepared working tree. Separate unrelated jobs at the OS boundary. A session ID separates conversation histories. Sessions in one assignment can read the same files.

## Operator configuration

Run the daemon as a dedicated unprivileged service account. Use a private local filesystem with working SQLite WAL and advisory locks. The JSON configuration, lease and optional model environment must be regular, owner-only files. Create the state and home directories with mode 0700. Place administrative files outside the workspace and all session homes.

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

Use `scripts/workspace.py` for a disposable local example. In production a trusted controller should choose a high-entropy random bearer, hand the plaintext only to the client, and atomically replace the owner-only lease file. The file contains `workspace_id`, `generation`, `worker_epoch`, `expires_at` as a Unix timestamp in seconds and `token_sha256` as 64 lowercase hexadecimal characters. A bearer is 32–512 printable bytes without spaces. Keep leases short and renew before expiry.

- **Controller handoff** keeps the workspace and generation. Increment the epoch and rotate the token. The replacement controller can inspect and cancel the existing turn. Stale commands are rejected.
- **Assignment change** requires a new generation and fresh directories. Never transfer a previous owner's token, session history or SQLite database.
- **Revocation** invalidates the lease. A live supervisor checks authorization while the CLI runs and stops the process group when the lease disappears or expires.
- **Retirement** requires confirmed termination, evidence export and deletion of the working tree, state, every session home, capabilities and any external snapshots. A closed MCP session alone leaves these on disk.

The connector should reach ADE through a private HTTPS gateway with verified client identity and exact path routing. Pass the bearer over TLS, preserve Origin, set Host to the loopback upstream, and disable request, response and header logging. Permit only selected agent workers. Do not expose the listener or forward an administration socket to model tools.

## Isolate the actual subprocess

The built-in runner clears the parent environment, gives each session a private HOME and config directory, and starts a separate process group. It supplies a fixed Claude Code argument list. The default read profile allows Read, Glob and Grep. The edit profile adds Write and Edit. Bash is absent unless the operator configures up to eight exact entry points named `ade-test-*`. The API and relay paths run in bare mode. A dedicated subscription workspace can use the separate [setup token](#subscription-token) path.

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
3. Check the configuration with `budeul-ade check --config <config-file>`. This does not verify a subscription, its expiration or network access. For this path the CLI receives `--safe-mode --restricted` with the same fixed tools, MCP restrictions, disabled slash commands, isolated HOME and noninteractive permission mode on new and resumed turns.

## What to monitor

Observe pending and expired leases, supervisor exits, unknown results, disk consumption and request latency. Avoid logging protocol payloads, model prompts, headers and raw CLI streams. The service stores response text and approved evidence in a private SQLite database. Claude also stores its own history in the per-session home for explicit resume. Treat both locations as sensitive and set a retention window. A 24-step CLI limit and the configurable 1–86400 second deadline supplement the external resource limits.
