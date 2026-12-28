<a href="../../README.md"><img src="../../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# StoneTread controller

Use sibling checkouts of `budeul-ade` and `stonetread`. The standalone Cargo manifest uses the local StoneTread crate with its `mcp` feature. The recovery and review tests use StoneTread 0.3.12 (`7585bac`) and Rust 1.100. Run from the ADE root as an unprivileged user.

```sh
python3 examples/stonetread/run.py
```

The script builds both programs, creates a fresh read-only assignment and starts the listener on a random loopback port. A StoneTread `Agent` with a `ScriptedProvider` uses the real `McpToolset` and Runtime for each operation. The host retains IDs between runs. It replays both starts, reads status with a bounded wait, reconstructs answers, verifies recall and closes the session. The offline fixture must record exactly two launches.

For a trusted, disposable trial with Claude Code on PATH, supply the absolute path to a private [model environment file](../../docs/linux.md#subscription-token). This sends two small instructions to the provider and consumes account quota. The script removes its disposable workspace and leaves your operator file intact.

```sh
python3 examples/stonetread/run.py --model-env "$HOME/ade-private/model.json"
```

## Exercise GPT-6.1 Terra as the planner

The optional `terra` Cargo feature enables StoneTread's typed OpenAI Responses provider. The example starts an isolated assignment containing one JSON file with a random timeout and a separate marker. The agent must delegate a change to Claude, confirm the patch, then ask for the old timeout from the same conversation. The host verifies the original number, the edited JSON, preservation of the marker, patch and receipt digests, and the two-turn execution record.

| Mode | Controller | Coding agent |
| --- | --- | --- |
| `--responses-fixture` | Local deterministic Responses stream | Offline CLI |
| `--responses-fixture --model-env FILE` | Local deterministic Responses stream | Real Claude Code |
| `--terra --model-env FILE` | Real OpenAI GPT-6.1 Terra | Real Claude Code |

```sh
python3 examples/stonetread/run.py --responses-fixture
python3 examples/stonetread/run.py --responses-fixture --model-env "$HOME/ade-private/model.json"
python3 examples/stonetread/run.py --terra --model-env "$HOME/ade-private/model.json"
```

The last mode requires a funded OpenAI API project with access to `gpt-6.1-terra` and an `OPENAI_API_KEY` supplied by the host. It sends tool definitions, requests and their results to the OpenAI Responses endpoint. It limits the planner to 22 model calls, one tool at a time and 200 seconds. The permission gate limits model-initiated starts to the two expected request IDs. The host also verifies the contents independently. Do not use real project data here.

The loopback fixture uses a dummy key and a fixed loopback address. It exercises HTTP streaming, tool arguments, MCP results and conversation continuity. It cannot validate a live model's planning, model access or account credit. A refused live request fails explicitly. There is no automatic switch to the fixture.

## Integrating a planner

- Restrict tools per agent. Only the fixed script uses an unconditional open gate. Apply the application's permission policy to real instructions, including follow-ups and cancellation.
- Provide a short-lived assignment bearer through the credentials callback. The example reads a disposable token once. In production resolve the current account and credential on each request. Keep model credentials with the ADE operator.
- Persist the session mapping and request IDs outside model context. After uncertain transport outcomes look up the original request. Use `session_list` if a checkpoint is lost. Do not assume the newest conversation belongs to a particular user.
- Keep tool responses within the framework budget. Treat events, answers, test excerpts and edits as untrusted data. Verify the workspace and approved checks independently before publishing.

## Switch the foreground workspace during a live turn

On macOS, choose one planner explicitly. Both commands consume provider quota. The Claude planner requires the private JSON file to contain only a Claude Code setup token. The Terra planner also requires a funded OpenAI project and `OPENAI_API_KEY`. These opt-in tests are excluded from CI.

```sh
scripts/test-stonetread-switch.sh "$HOME/ade-private/model.json" claude-planner
scripts/test-stonetread-switch.sh "$HOME/ade-private/model.json" claude-planner review
scripts/test-stonetread-switch.sh "$HOME/ade-private/model.json" terra
```

The test starts two disposable assignments through the same native connection manager used by the Tauri app. It supplies only workspace A's MCP endpoint and credential to a StoneTread agent. The controller delegates an edit of a synthetic retry policy to Claude Code. Once the turn is running the test switches to B and verifies that A still reports that specific turn as running. The controller continues with the same endpoint and asks the coding agent to recall the original timeout. The test checks the resulting file, marker, patch, recall, closure and isolation of B. It exercises the native switch without driving the graphical file picker.

With the optional `review` argument, the test switches to B during the edit.
While A waits for approval, it verifies the background review count and stale
view rejection, switches to A and back, and checks the original decision ID.
A separate scripted StoneTread reviewer inspects and answers the decision
over A's MCP endpoint while B stays visible. The original controller finishes
the second turn in `plan` mode. The test then requests A's selected history
and checks that it contains exactly two successful turns.

The Claude planner uses a minimal StoneTread `ModelProvider` for this example. Each decision comes from a separate tool-free Sonnet CLI invocation in an empty directory with no persisted conversation. The model receives tool schemas and the synthetic transcript. StoneTread validates and dispatches tool calls through its MCP toolset. The planner CLI receives no MCP token. The coding CLI has its own ADE session home and the configured editing permissions. Use these tests only with their disposable data.

## Test a separate reviewer

This opt-in example uses two StoneTread runtimes, an empty disposable workspace
and real Claude Code. The Claude planner and Terra variants both consume model
quota. Run only against test credentials approved for the trial.

```sh
python3 examples/stonetread/review_trial.py --planner claude-planner --model-env "$HOME/ade-private/model.json"
python3 examples/stonetread/review_trial.py --planner terra --model-env "$HOME/ade-private/model.json"
```

The planner starts the development profile in a workspace that requires
approval for edits. Its MCP client cannot make decisions. The second runtime
uses a separate bearer and a scripted reviewer. It checks `approval_list`
against the fix turn and requires a fresh `approval_read` preview. Its narrow
test policy accepts at most two single-line Edit requests for the disposable
`retry.json`. The diff must start at the expected document and change only
`attempts` toward 3 or `timeoutMs` toward 2500. The host checks the exact
final document, including the random marker, and retries the same decision
to verify replay. Never deploy this preauthorization on a real checkout.
A production reviewer must
apply the host's policy and obtain any required user decision.

The trial checks the stored settings, the exact approval targets and the
resulting file. It verifies the original value through a second, plan-mode
turn, checks the patch hash and closes the session. The controller and
reviewer run under the same local OS account. Credentials are separated at
the MCP client level. Use separate OS principals for mutually untrusted hosts.

## Replace a listener while Claude Code waits for review

These opt-in tests use a new directory, loopback listener and real Claude Code
for each invocation. They consume provider quota. All actions use MCP. The
harness also reads the disposable database and filesystem to check the
reported outcomes independently. Run the commands from the ADE root.

```sh
cargo build --locked
cargo build --manifest-path examples/stonetread/Cargo.toml
model="$HOME/ade-private/model.json"
python3 scripts/test-claude-recovery.py --model-env "$model" --mode rotate
python3 scripts/test-claude-recovery.py --model-env "$model" --mode cancel
python3 scripts/test-claude-recovery.py --model-env "$model" --mode expire
python3 scripts/test-claude-recovery.py --model-env "$model" --mode deny
python3 scripts/test-claude-recovery.py --model-env "$model" --old /path/to/v0.1.3/budeul-ade
python3 scripts/test-claude-recovery.py --model-env "$model" --old /path/to/v0.1.5/budeul-ade
```

Fresh trials use independent local worker and reviewer tokens. In `rotate`
the original worker loses access while a Write waits. Its replacement can
read the turn. The reviewer allows only the exact disposable file creation.
The running job finishes and the original worker's pending follow-up is
discarded. With `--old` the assignment retains its managed authorization.
For v0.1.5 the script also compares database rows, file contents, receipts,
provider history and access before continuing the conversation.

The Python host starts a Write, queues a correction and replaces the listener
while approval is pending. In `cancel` and `expire` a new StoneTread runtime
with a scripted provider and worker authority finds the original decision
via MCP. It cancels only the pinned turn or waits for expiry. A late approval
fails. The host verifies that no file was written, the queue was discarded
and another restart returns the same turn and receipt. A successful
`turn_read` can contain an execution `error` such as `approval_expired`.
Keep the returned terminal outcome even when the CLI failed.

The `deny` trial uses separate direct MCP clients for submission and refusal.
A final turn must recall a generated marker using the original conversation.
With `--old` the first two listeners use a trusted v0.1.3 binary. The current
daemon checks the old data and the host explicitly reopens the eligible
session via `session_resume`. These tests never open an installed workspace.

## Human approval over MCP

Run this from a trusted host using a separate [reviewer credential](../../docs/protocol.md#one-use-approval).
Keep the coding agent's worker token separate. A desktop picker and the private
operator pipe are unnecessary. Start a manual edit from the worker, then run

```sh
cargo build --manifest-path examples/stonetread/Cargo.toml
export ADE_PORT=7823
export ADE_TOKEN_FILE="$HOME/ade-private/reviewer.token"
examples/stonetread/target/debug/ade-stonetread --review
```

The file must be private and contain the operator-provisioned reviewer bearer.
Optionally set `ADE_REVIEW_TURN` to pin one expected turn. The example waits up
to five seconds for a pending request and emits an idle record if none arrives.
It uses StoneTread's `PermissionDecision::Approval`, `Outcome::Interrupted` and
`Runtime::answer`. A deterministic provider stages only the exact proposed
call. The operator supplies the decision. No approval is remembered.

In a terminal inspect the proposed change, then type `allow` or `deny`. The
trusted local process owns the StoneTread reviewer identity. A multi-user host
must authenticate the person and check ownership before passing their input.
Do not forward a planning model's output to this prompt. Only a current,
complete preview supports allow. Declining the StoneTread call blocks approval,
then explicitly sends deny for that same request so the CLI can continue.

With a pipe, read one JSON line with `event=approval_required`. Return a
newline-terminated JSON object with exactly `review_id` from that line and
`decision` equal to `allow` or `deny`. Keep the three selection IDs and
`review_id`, excluding the diff, for recovery. EOF and wrong IDs leave the
decision unanswered. One invocation handles one decision. To recover after
a disconnect run `--review-status` and pass the saved IDs as a JSON line
on stdin. If still pending, run `--review` again against the current endpoint
and compare the review ID. The in-memory StoneTread question is reconstructed
from ADE's durable state. A new assignment or controller needs a new review.

For an offline exercise that drives both decisions, interruption, timeout,
lost replies and listener replacement, build the daemon and run

```sh
cargo build --locked
python3 examples/stonetread/test_human.py
```

## Read selected sessions

Enable `sessions` in the operator’s `worker_features` before starting the listener.

With the worker token in `ADE_TOKEN_FILE` and the current `ADE_PORT`,
use the read-only StoneTread client to fetch a bounded MCP page.

```sh
examples/stonetread/target/debug/ade-stonetread --history "$FIRST_SESSION" "$SECOND_SESSION"
```

Set `ADE_INCLUDE_ANSWERS=1` to opt into short verified answers. When
`has_more` is true set `ADE_HISTORY_CURSOR` to the returned `next_cursor`
and repeat with the same ordered session IDs. Keep this output private.
The example limits each result to 16,000 bytes.

## Watch multiple workspaces

The watcher uses both `events` and `approval_status`. Set
`"worker_features":["events","approval_status"]` in each private configuration,
restart the listeners, then reconnect. Add `sessions` if the same worker
also reads session history. Approval decisions require a separate reviewer.

The operator can watch up to 16 local ADE assignments without sending a
turn or giving the planning model a reviewer credential. Each entry names a
separate worker token file and an endpoint file. The endpoint file contains
only `http://127.0.0.1:<port>/mcp`. Keep the list and its files private
(mode 0600, under a trusted parent). Example host configuration

```json
[
  {"name":"kanban","endpoint_file":"/private/a/endpoint","token_file":"/private/a/client.token"},
  {"name":"review","endpoint_file":"/private/b/endpoint","token_file":"/private/b/client.token"}
]
```

```sh
cargo build --manifest-path examples/stonetread/Cargo.toml
examples/stonetread/target/debug/ade-stonetread --watch "$HOME/ade-private/sources.json"
```

Each monitor opens one native MCP subscription using rmcp. It uses StoneTread
and a read-only `McpToolset` to drain `workspace_events` pages after an
acknowledgement or update. A deterministic provider issues these exact read
operations. A host can forward the resulting JSON lines to its own agent or UI.
Check `page.pending_approvals` on both `connected` and `activity`. Retrieve
the live decision separately from that workspace. Each notification is an
invalidation, so several committed changes can arrive together.

Save `page.next_cursor` separately for each workspace after handling a page.
Include it as `cursor` in that entry to resume after process exit. On
`disconnected`, the watcher waits up to 30 seconds for the operator to replace
the same endpoint file. It resumes with its in-memory cursor and original
credential. It never adopts a different credential or resets a rejected
cursor automatically. For a handoff, stop the old watcher, independently
check the new assignment and start a new monitor with the new token.
Use `python3 examples/stonetread/test_watch.py` after building the daemon
and the example to exercise two workspaces and reconnect offline.

## Verify the complete flow

The independent CI job checks out StoneTread 0.3.12 at `7585bac` and runs
`scripts/check-stonetread.sh`. It uses temporary files, a fixture CLI and
real protocol transports for interrupts, rejections, timeouts, listener
replacement, event subscriptions and history projection. The main daemon
still builds from its own Cargo manifest.

For a paid live trial, build the example with the `claude-planner` feature
and supply a protected Claude Code setup file. Both commands use a fresh
temporary folder. Choose one decision mode for each run.

```sh
cargo build --locked
cargo build --manifest-path examples/stonetread/Cargo.toml --features claude-planner
python3 examples/stonetread/test_live.py --model-env "$HOME/ade-private/model.json" --ask
python3 examples/stonetread/test_live.py --model-env "$HOME/ade-private/model.json" --allow-test-diff
```

The primary trial uses a synthetic preference file and a real isolated
Claude Code session. Add `--worker-login` to exercise the coding CLI's own
login, settings and transcript storage on a trusted computer. The planner
continues to use the separate setup file. The test expects Opus, Sonnet and
a personal default that differs from Opus with low Effort. It rotates a
reviewer and retires two independent clients while an edit waits. Old
credentials must receive HTTP 401. It verifies a one-turn override followed
by a return to the configured Model and Effort.

The live planner must use `workspace_capabilities`, `workspace_events` and `session_history` in
addition to the editing tools. A second, offline assignment demonstrates
isolation during approval. The test closes the first interrupted reviewer,
reconstructs the question and checks the recorded decision in a new process.
With `--ask` a human answers via the terminal. With `--allow-test-diff`
a test adapter responds only to the expected disposable JSON edits.
An approval run checks the patch, receipt digest, unmodified marker and
conversation recall. A deliberate denial checks the blocked operation.
Set `ADE_TEST_BINARY` to an absolute path to exercise a verified release
daemon directly, including a sidecar from the installed macOS app. For
cross-compiled tests, set `ADE_TEST_CONTROLLER` to the matching StoneTread
example executable.

### Direct profile trial

The following paid, opt-in checks drive ADE MCP directly. Each uses three
turns in one read-only assignment with two listener replacements. Choose an
alternate Model and Effort different from your configured defaults.
The test checks CLI-reported Model IDs, requested Effort, replay, exact
recall and an inert project hook. Native login uses the CLI user's transcript
storage. Use the second command for isolated session homes.

```sh
python3 examples/stonetread/test_profile.py --login --alternate sonnet --effort low
python3 examples/stonetread/test_profile.py --model-env "$HOME/ade-private/model.json" --alternate sonnet
```

Add `--preferences /absolute/owner/settings.json` to read a specific trusted
settings projection. Never put authentication in the preferences file.
