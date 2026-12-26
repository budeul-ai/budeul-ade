# Budeul ADE

Budeul Agent Development Environment gives an MCP client a small set of tools to drive Claude Code in a prepared workspace. Start a turn, disconnect, reconnect with the same request ID, and continue the conversation. The listener can restart while a separate process supervises the CLI.

[한국어 안내](README.ko.md) · [MCP operations](docs/protocol.md) · [Linux isolation](docs/linux.md)

## Try two turns offline

Use an unprivileged account on macOS or Linux with Rust 1.97+, a C compiler, Git and Python 3.9+. The fixture uses no provider credentials or network service.

```sh
cargo build --locked
python3 scripts/smoke.py
```

The script starts the actual server on a random loopback port. It negotiates MCP, lists all five tools, opens one conversation and asks a deterministic CLI to remember its previous input. It removes the disposable workspace on exit.

```text
Connected: session_open, turn_start, turn_read, turn_cancel, session_close
Turn a: first
Turn b: first -> second
```

## Set up a workspace

Use a separate service account and a fresh private directory per assignment. Prepare the [isolated launcher](docs/linux.md) before connecting a real model to untrusted code.

```sh
cargo install --locked --path .
python3 scripts/workspace.py init "$HOME/ade-demo" "$PWD/fixtures/claude.py"
budeul-ade check --config "$HOME/ade-demo/config.json"
budeul-ade serve --config "$HOME/ade-demo/config.json"
```

The helper creates an empty `work/`, a private `data/` for SQLite, a `homes/` directory for separate CLI histories, a configuration file, a lease and a short-lived `client.token`. Keep the token outside the repository and model context. Provision the client through its secret store. Renew the local test lease with `python3 scripts/workspace.py renew "$HOME/ade-demo"` and update the client's credential. The running listener reads the lease on each request.

Point a native Streamable HTTP MCP client at `http://127.0.0.1:7823/mcp`. Supply the trimmed token as a Bearer credential. The server rejects requests with an Origin header and accepts loopback listeners only. For a remote client, place the listener behind an authenticated private TLS gateway.

| Tool | What it does |
| --- | --- |
| `session_open` | Returns an opaque conversation ID. |
| `turn_start` | Records one prompt by request ID and queues the CLI. |
| `turn_read` | Returns bounded progress, a final answer and local artifact references. |
| `turn_cancel` | Requests process group termination. Confirm the result with `turn_read`. |
| `session_close` | Seals an idle conversation while retaining its results. |

Each listener serves **one preassigned working tree**. Sessions have separate CLI histories and share that tree. Use different assignments for unrelated users or tasks. One turn runs at a time. No MCP argument selects an account, executable, endpoint or directory.

## Use Claude Code

Configure `claude_path` as an absolute trusted launcher. The launcher receives the Claude Code argument list and the prompt on stdin. The first turn uses print mode with verbose stream JSON. Later turns use the recorded session ID with `--resume`. ADE uses the [Claude Code CLI](https://code.claude.com/docs/en/cli-reference) with `--restricted`, `--strict-mcp-config`, `--disable-slash-commands` and noninteractive `dontAsk` permissions on every turn.

The default profile allows file reads. Select `"tools": "edit"` for file changes. Named test entry points require a separate OS sandbox. The daemon enforces access and records outcomes. The launcher, VM, and operator enforce process isolation, network policy, resource quotas and cleanup. Do not attach a personal home, source-control credentials or deployment keys.

An interrupted CLI can leave changes on disk. An `unknown` outcome blocks further execution in that assignment. Inspect the workspace, recover evidence and retire the assignment. Never use a new request ID to guess whether a previous operation ran.

### Authenticate with a Claude subscription

For your own isolated workspace, run [`claude setup-token`](https://code.claude.com/docs/en/authentication#generate-a-long-lived-token) in a trusted terminal. Complete the browser authorization yourself. Save the generated value in a JSON file owned by the ADE service account with mode `0600`, outside the working tree and session homes. Use your secret manager to provision the file. Its only entry must be the token.

```json
{"CLAUDE_CODE_OAUTH_TOKEN":"<generated-token>"}
```

In the operator configuration, point `claude_path` at the trusted CLI, set `model_env_file` to the absolute file path and leave `test_commands` empty. Run `budeul-ade check --config <config-file>` before serving. This checks local settings without contacting the provider. Keep the subscription credential separate from the MCP client token. Never send it through a prompt, an MCP argument or a command line.

Claude Code [ignores the token in bare mode](https://code.claude.com/docs/en/headless#start-faster-with-bare-mode). ADE selects `--safe-mode` for this file and uses `--bare` for existing API and isolated relay setups. A client cannot select authentication. The token cannot be combined with endpoint overrides, other credentials, custom headers, any other model environment setting or named test commands. See [Linux deployment](docs/linux.md#subscription-token) for the isolation requirements.

## Verify and build

```sh
scripts/check.sh
rustup target add x86_64-unknown-linux-musl
scripts/build-linux.sh
```

The check runs formatting, Clippy, unit and loopback integration tests, and the two-turn demonstration. The Linux build requires Zig and cargo-zigbuild. It emits a static x86-64 executable and SHA-256 checksum under `target/x86_64-unknown-linux-musl/release/`. No model or VM is provisioned by these commands.

## License

Budeul ADE is licensed under the [Apache License, Version 2.0](LICENSE). Install Claude Code separately under its own terms.
