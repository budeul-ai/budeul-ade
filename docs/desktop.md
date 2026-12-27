<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# budeul ADE Desktop

The macOS application uses Tauri 2 and the system WebView. It loads its interface from the signed application bundle. It does not open Chrome, serve its frontend from the project or send a model credential to JavaScript. The CLI and desktop client have separate Cargo manifests and lockfiles.

## Install

Open the universal DMG and drag **budeul ADE** into Applications. The package includes the daemon for Intel and Apple Silicon. Install Claude Code separately. The default Linux build runs with no display, Tauri or WebKit. See [releases](releases.md) for build and signing details.

## Choose a workspace

Use **Workspace → 작업 공간 연결** or **⌘O**.

Recent workspaces appear first. Select one to return to its last explicitly selected session, even when another session has more recent activity. The view opens on the latest turn. An ended conversation remains available for reading. Use the pencil to set a local alias, disconnect an open workspace or remove an inactive bookmark. Removing a bookmark leaves the files and history intact.

| Option | What happens |
| --- | --- |
| 프로젝트 폴더 열기 | Pick a trusted folder, choose Claude Code login or a private environment JSON, then confirm read-only or edit access. The app creates a persistent local workspace and enables explicit follow-ups. |
| 로컬 설정 열기 | Pick an existing private `config.json`. This starts the bundled daemon with the selected workspace, launcher, permissions and access policy. Inspect the file before accepting. Use this path for a specific evidence allowlist, check policy or launcher. |
| 실행 중인 ADE 연결 | Pick the owner-only `open.html` from an existing local `serve --ui` instance. The native bridge reads its loopback address and UI capability. The file is never rendered. The external listener keeps its original lifetime. |

Only use trusted projects and operator-controlled configurations. Selecting a configuration can execute its configured launcher. If you choose **Use JSON…**, keep the [model environment](linux.md#subscription-token) outside the project. A browser bearer, a Claude user home and a model environment JSON serve different purposes. Folder setup does not copy or persist a new model secret. It allows no Bash or independent test targets. Approve evidence files explicitly through a prepared configuration before the first turn.

The app stores local bookmarks in a private `workspaces.json` under `~/Library/Application Support/ai.budeul.ade/`. It imports the v0.1.1 `connection.json` once. Each bookmark records a file reference and fingerprint, a label, the last known read or edit access, and a selection scoped to the verified assignment and operator. Prompts, answers and connection tickets stay out of this file. An older daemon without operator identity support can connect without restoring a saved selection.

Folder-created assignments live under `assignments/<id>/` in that directory. New folders use persistent local ownership, with no lease file, timer or auto-issued network credential. The folder picker reuses a known working tree. Reopen the original configuration if the workspace has no bookmark. Use the address displayed by **⌘O** and [issue individual credentials](linux.md#independent-local-mcp-clients) for external MCP clients. Old configurations with a lease retain their original [lease commands](linux.md#lease-commands) and expiry. The app never renews or converts those grants. A handoff fences the original connection. Restart the local listener or select a new valid console file to reconnect.

## Confirm access

The system file picker belongs to the main window. ADE displays the workspace, launcher name, access level and test counts in that window before launching a new local configuration. Review the configuration yourself, including the full executable path. The display deliberately omits private paths and model settings. Cancelling, closing the window or letting the request expire discards the pending choice.

On the first use of a v0.1.1 local bookmark, confirm the executable once. Unchanged approvals are reused. Changes to the selected configuration, resolved working tree or executable require a new review. The bundled daemon checks the reviewed configuration and executable identity before opening a listener. A changed policy cannot override the existing assignment binding.

## Reconnect

The foreground view retries status reads after a temporary interruption, with increasing delays up to 15 seconds. Use **다시 연결** to retry immediately. For an app-created local folder a read can restart a positively exited child.
After sleep or a listener change the app verifies the saved configuration,
working tree, launcher and owner identity again. It updates the displayed
MCP endpoint without replaying a mutation. Reconnect external clients to the
new address. Imported or attached configurations keep explicit reconnect
and approval checks. Unchanged local folders do not depend on a timer.
The private operator connection remains available even with no MCP clients.

| Change | What to do |
| --- | --- |
| A private `open.html` was replaced at its registered location | Choose the recent workspace. Review the new console port and confirm. ADE checks the file again and compares the operator scope before sending the saved session ID. |
| The operator generated a new console directory | Pick the new `open.html` with **실행 중인 ADE 연결**. ADE never scans for connection files. The `--ui` command still requires a fresh output directory. |
| The lease expired, a controller changed, or the worktree was replaced | The old view loses access. Disconnect the old link, obtain a valid grant, then explicitly select and review the new configuration or launcher. A different scope starts without the old pin or drafts. |
| A previously identified listener no longer provides identity metadata | Verify the listener version. Remove the disconnected bookmark before explicitly registering a legacy connection. |

Refusing an update never approves the new file. Reconnection does not resubmit a prompt. A running turn can be found with `session_list` and `turn_read` using its original identifiers.

## Start a session in a specific folder

1. Open **New Session** with **⌘N**. **Workspace** starts on the current connection. Select a recent workspace or click **Choose Folder…**. In the macOS folder picker, **⇧⌘G** accepts a path.
2. Check the working directory under the selector. A local profile shows its reviewed project path. An external listener owns its directory and may only expose a workspace name. The browser console is bound to its current workspace.
3. Enter an optional **Session name** and choose a **Model** when the workspace lists models. The name only labels the conversation. For a workspace whose catalog has yet to load, choose the model in settings after connecting.
4. Select **Create Session**. A new folder follows the same model environment, launcher and access checks as **⌘O**. The desktop checks the folder again and opens the session through the selected connection. A failed connection never falls back to the old workspace.

Choosing a folder alone does not switch projects. Cancelling discards the selection. The native picker keeps the path and directory identity for the current view. The app sends only a temporary selection ID back to the native connection manager. The MCP `session_open` request remains scoped to one assignment. Existing sessions keep their working directories.

## Operate sessions

- **⌘N** opens **New Session**. **⌘K** finds a session. **⌘⇧D** toggles the review pane.
- Send with Enter, or use Shift+Enter for a newline. While a coding turn runs, **예약** queues a single instruction contingent on success. Withdraw it before promotion using **예약 철회**.
- **실행 취소** requests cancellation. Wait for confirmation and inspect partial edits. Use History for earlier turns and Changes for approved patches. Never replay an unknown outcome.

## Process boundaries

The native bridge permits only the ADE control operations. A fresh connection ID prevents a late request from targeting a different workspace. For a desktop-owned listener it runs the sibling `budeul-ade` binary with `serve --config FILE --desktop-pipe`. This private, newline-delimited pipe carries operator requests. The regular loopback MCP endpoint is available concurrently. No browser listener is started. Do not expose the pipe as a network service or log its messages.

Switching projects keeps each open listener and its MCP address alive. Only the foreground view polls for output. Switching back restores in-memory drafts for that same connection. Late responses from the old view are discarded. After a lost turn response the desktop looks up the original request ID before retrying. A failed switch preserves the current connection.

**연결 끊기** or quitting closes app-owned listeners. A claimed turn remains with its separate supervisor. Reopen the same configuration to recover the recorded result. A new listener can receive a different address. On launch the app reconnects only the last active bookmark. An attached external console remains active after the desktop client quits. For uninterrupted remote access operate the separate headless daemon on Linux and use an authenticated gateway for MCP. The current desktop connector is local only.

## Build locally

Use a Mac with Apple command line tools, Rust, Node and npm. From the repository root:

```sh
scripts/check-desktop.sh
# Optional UI exercise with Python Playwright and Chrome
python3 scripts/test-desktop-ui.py
rustup target add aarch64-apple-darwin x86_64-apple-darwin
scripts/package-macos.sh
```

For a single-architecture test build, pass `aarch64` or `x86_64` to the packaging script. The checks use only an isolated CLI fixture and do not need provider credentials.

## Claude Code settings

New folders query your trusted CLI before offering a **Model**. Choose
**Use Claude Code login** for the OS account already signed in to Claude Code.
The CLI manages the account and transcripts in its real user home. Choose
**Use JSON…** for separate session homes. Both paths read the safe subset of
[user preferences](linux.md#personal-claude-code-profile). Neither option
copies a credential into the app or an MCP request. Use an isolated account
for untrusted code. Existing configurations keep the operator's catalog.

**Refresh models** in Claude Code settings requests a fresh list.
If the preferences file becomes unreadable or invalid, existing history and
cancellation remain available. Repair it to re-enable new sessions and turns.
Replacing the bundled daemon also stops automatic restart until a deliberate
reconnect. An empty
list can mean the CLI is unavailable, does not support discovery or uses
private routing. A named choice that disappears requires another explicit
selection. The label next to the picker describes CLI resolution. Check
the completed turn in Details for the actual reported Model.

**Permission mode** and **Effort** use the CLI spellings. Only allowed modes appear. Claude Code settings that use `default` for manual approval import as `manual`.

Use the controls under the prompt to override the next turn. Switching
workspaces keeps unsent choices with the draft in this app instance.
Use the sliders to save defaults in the session. Refreshing or restarting
the app reads these settings from the daemon. Saving during execution affects
future requests only. The Details panel shows the recorded choices for a turn.
An older daemon without a catalog keeps the original composer.

Choose a local settings.json (up to 256 KiB) to preview its `model`, model-specific
`modelSettings[id].effortLevel`, `effortLevel` and `permissions.defaultMode` when they match this workspace. The import
ignores credentials, env, hooks, executable definitions and unsupported
choices. Review the fields and save explicitly. Manage selected [extension
IDs](linux.md#operator-extension-catalog) from the same dialog.

Manual file requests show the tool, relative target, available diff and expiry above the
composer. Allow one operation or deny it. Open the active session to review
a request. A background workspace can continue waiting until the deadline.
For unattended operation see the [reviewer channel](protocol.md#one-use-approval).

For an optional local integration check after `cargo build --locked`, run
`python3 scripts/test-claude-extensions.py` on macOS with Claude Code installed.
It runs the installed CLI in a disposable directory using a local model stub
and loopback-only sandbox profile. It checks a custom agent, selected prompt
blocks, plugin and settings hooks, and actual calls to a fixture MCP tool and a native plugin skill.
It does not require provider credentials.

## Workspace settings

Open **Workspace settings** in the sidebar or in the Claude Code settings
dialog. For a legacy workspace without an execution block, enable the desired
built-in aliases, choose defaults and save. When the operator supplied a catalog
the aliases are displayed as managed. Choose **+ New profile** to save a named
set of options. Existing session IDs and the original config.json are kept.
Use Reset workspace twice to clear custom preferences.

Switching connections keeps drafts, one-turn choices and uncertain requests
with the specific open workspace instance. Returning to a new instance never
restores an old pending operation. A denied operation that preserves the
conversation accepts a new instruction. For an eligible older auto-closed
session, use **Resume session** before typing the new instruction.

The desktop and loopback console share ES modules. The native adapter uses
Tauri IPC and the console adapter uses the private same-origin HTTP endpoint.
Static exports are still standalone files. Run `node --test scripts/test-state.mjs`
with Node 22 or later to test state isolation and lost-response recovery.
Neither the standalone daemon nor the operator console needs a Node build.
