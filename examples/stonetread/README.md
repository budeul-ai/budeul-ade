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

## Control a headless workspace

Use a [dedicated worker credential and a loopback forward](../../docs/linux.md#connect-a-host-to-a-vm).
The [example host](src/headless.rs) uses StoneTread's `McpToolset` and
`Runtime` with a deterministic provider. It never opens ADE's database or
working tree. Each invocation creates a new process. Only the selected
operation's tools are available. The host must authorize the instruction
before calling `--submit`. It can consume quota and change files on a
real workspace. Start with the offline CLI fixture in the Linux guide.

```sh
cargo build --manifest-path examples/stonetread/Cargo.toml
host=examples/stonetread/target/debug/ade-stonetread
export ADE_PORT=17823
export ADE_TOKEN_FILE="$HOME/ade-private/planner.token"
"$host" --status
```

Use a private, regular file for the bearer. The host reads it once per
invocation. Verify the endpoint, `assignment_id`, caller role and execution
slot. The following JSON objects are stdin for separate commands. Replace
placeholders and generate fresh opaque keys for each new instruction. Store
these keys outside model context before sending. Treat stdout as private.

**Submit one authorized instruction** with `"$host" --submit`.

```json
{"assignment_id":"<pinned assignment>","session_request_id":"<open key>","request_id":"<turn key>","prompt":"Describe the failing check.","read_only":true}
```

Use the returned `session_id` in place of `session_request_id` for a new turn
in the same conversation. Omit `read_only` to use workspace and session
policy. No flag expands that policy. If the submission response was lost
and the session ID is known, collect by the original request ID first.
If both IDs were lost in transit, the original submission with both saved
keys and identical arguments recovers its identity. Never generate a
replacement key to resolve uncertainty.

**Read the current outcome** with `"$host" --collect`.

```json
{"assignment_id":"<pinned assignment>","session_id":"<session>","request_id":"<turn key>"}
```

The host waits up to four seconds per status read. Repeat collection for
queued, running or cancelling turns. For `phase:"waiting_for_approval"`,
use the [independent reviewer](#human-approval-over-mcp). Stop on `unknown`.
Collection has no execution, approval or cancellation tools. A terminal
result includes any successful answer and an `evidence` object containing
only [explicitly shared artifacts](../../docs/protocol.md#read-approved-files-and-captured-evidence).
The host reassembles UTF-8 pages, verifies the reference digest of each
shared body and checks the receipt against the answer and inventory when
available. Empty evidence gives no assurance about file contents.

**Run a named Linux check** with `"$host" --check` on an assignment with
`check_targets`. Pick an exact target from `--status`.

```json
{"assignment_id":"<pinned assignment>","session_id":"<session>","request_id":"<check key>","target":"ade-test-unit"}
```

Use `--collect` with the check key. Verify the exit status and compare
`check.snapshot_sha256` with the edit receipt's `after_sha256`. A match
covers only the approved snapshot. Review changes and repeat the check
in a trusted clean checkout before publishing.

### Reproduce the headless tests

After building both binaries, run `python3 examples/stonetread/test_headless.py`
without provider credentials. The offline test replaces the listener twice,
interrupts a separate StoneTread reviewer, checks one synthetic edit, applies
the patch to a clean copy and continues the original conversation. The test
automatically accepts only the exact fixture diff. Never reuse this policy
for repository edits.

## Review a repository with a live model

**Development only.** The [Claude CLI adapter](dev/claude_cli.rs) runs in
the separate `ade-stonetread-dev` Cargo example. It uses the host's model
quota. The regular `ade-stonetread` binary handles MCP operations such as
`--status` and `--collect` and refuses both CLI planner flags, including
when all features are enabled. The development example also refuses to run
in release builds. VM-side Claude Code sessions are unaffected.

The [repository controller](dev/repository.rs) uses StoneTread's
`Runtime`, a live `ModelProvider` and the real `McpToolset`. Each planning
decision is a tool-free Claude Code invocation in an empty directory under
the host's native login. The CLI receives the StoneTread messages and
available tool schemas. StoneTread checks and executes the chosen call.
The controller requires `claude-opus-5-6` with `--effort max`. The example
does not fall back to a different model or a scripted response.

**These runs consume model quota.** The planner sees results, including
any shared patch and test output it reads. Use a disposable, approved copy
of a repository. Keep the MCP token out of model input. Do not pass secrets
in `goal`. The coding CLI on the VM and the planning CLI on the host each
need their own working [Claude Code authentication](https://code.claude.com/docs/en/authentication).
A Mac login stays on that Mac. A trusted Linux operator may sign in to
Claude Code inside the VM, or supply a dedicated
[operator-managed environment file](../../docs/linux.md#subscription-token).

### Prepare the coding endpoint

Use one [headless assignment](../../docs/linux.md#connect-a-host-to-a-vm)
per disposable checkout. The following fields are a configuration fragment
for an operator who wants to review a single Rust file with the option to
approve an edit. For inspection alone, use `tools: "read"` and omit
`require_approval`. With a native CLI login on the VM set
`access: "local"`, `model_discovery: true` and `claude_login: true` and
omit `model_env_file`. For a native sandbox launcher preserve the absolute
working directory. For a separate token file follow the Linux guide.

```json
{
  "tools": "edit",
  "worker_features": ["events"],
  "timeout_seconds": 900,
  "execution": {
    "models": {"claude-opus-5-6": "claude-opus-5-6"},
    "defaults": {"model": "claude-opus-5-6", "effort": "max"},
    "max_turns": 64,
    "require_approval": true,
    "approval_seconds": 600
  },
  "public_models": {"claude-opus-5-6": "claude-opus-5-6"},
  "evidence_files": ["src/protocol/page.rs"],
  "mcp_artifacts": ["turn_receipt", "patch", "tests"]
}
```

Set at least one `evidence_files` path for every repository job, including
read-only reviews. Both snapshot hashes must be present and valid. Equal
hashes confirm that the approved files were unchanged. Unlisted files need
an independent check. Enforce the editable scope through
isolation and a separate [reviewer](#human-approval-over-mcp). To run
a check, provision a [named Linux target](../../docs/linux.md#independent-linux-checks)
that compiles or tests the staged bytes. A successful CLI turn alone
does not verify the patch. If a test requires other files, the operator
must provide a matching immutable base and dependencies to the check image.

### Connect and review

Build on the host. Use a private terminal, an already authenticated SSH
forward to the VM, and the worker credential. Read the assignment ID from
a trusted first connection, then keep it with the task record.

```sh
umask 077
cargo build --manifest-path examples/stonetread/Cargo.toml --features claude-planner \
  --bin ade-stonetread --example ade-stonetread-dev
host=examples/stonetread/target/debug/ade-stonetread
planner=examples/stonetread/target/debug/examples/ade-stonetread-dev
export ADE_PORT=17823
export ADE_TOKEN_FILE="$HOME/ade-private/planner.token"
export ADE_LIVE_CLAUDE="$(command -v claude)"
"$host" --status
"$planner" --repository < review.json > review-result.json 2> review-trace.log
```

Use a new, opaque `request_id` for every intentional new instruction.
The controller opens at most one session with the same key in the session
namespace. Replace the placeholders in these example input files.

```json
{
  "assignment_id": "<trusted assignment_id>",
  "request_id": "review-01",
  "goal": "Delegate a read-only review of src/protocol/page.rs against docs/protocol.md. Find a concrete functional bug or explain why no proposed defect is reproducible. No edits or shell commands."
}
```

To delegate a new fix in a verified session, include `session_id`, set
`edit` explicitly and select an operator-provisioned `check` if available.
A separate reviewer handles each proposed edit. Only a worker can submit
the task. The planner has no reviewer credentials or approval tools.

```json
{
  "assignment_id": "<same assignment_id>",
  "session_id": "<review session_id>",
  "request_id": "fix-02",
  "edit": true,
  "check": "ade-test-unit",
  "goal": "Fix the reproduced issue in src/protocol/page.rs. Add a regression test there. Inspect the patch and compare the actual test result with the expected behavior."
}
```

The host validates the configured assignment and model before dispatch.
It also requires the exact public Model and Effort on the turn, so saved
session preferences cannot silently change the selection. A review uses
`read_only: true`. An edit requires `permission_mode: "manual"` and MCP
review support. Turn options do not modify the session preferences.

### Observe a long-running request

Keep the model outside the waiting loop. When the model requests
`turn_read` with `view: "status"` and `wait_ms: 5000`, the
[host](dev/repository/wait.rs) chooses the transport. Each read uses the
same credentials and the original session and turn or request ID.

| Host setting | Behavior |
| --- | --- |
| `ADE_OBSERVATION=auto` (default) | Prefer turn status notifications when offered. Fall back to the bounded polling policy if unavailable. |
| `ADE_OBSERVATION=events` | Require the `events` feature and a subscription. Stop if the connection cannot be restored. |
| `ADE_OBSERVATION=poll` | Use the original policy of up to 12 five-second reads per planning step, with a one-minute budget. |

The controller subscribes to [turn status](../../docs/protocol.md#follow-one-long-running-turn)
and checks the acknowledged URI before taking a fresh status snapshot.
A notification prompts an immediate read. It never certifies completion.
Progress alone causes no wake-up. A silent stream gets a status probe
after two minutes. Before reconnecting, the host waits one second for
the listener to return. It tries once with the same endpoint and worker,
then takes a new snapshot after acknowledgement. In automatic mode a
failed subscription can fall back to bounded reads. Transient transport
errors during fallback share the same one-minute and 12-read limits.
Authorization and tool errors stop that wait. An event wait lasts at most 15 minutes
plus transport time. The controller allows 32 decisions and 30 minutes in
total. The VM has its own turn timeout.

Each new pending decision returns to the planner. If it chooses to wait
again, the same approval does not repeatedly wake it. The reviewer retains
sole control of the decision. Use a new `observe_only` process with the
saved IDs if either the host or the server stops.

The JSON report counts StoneTread `model_calls`, `elapsed_ms` and
`observations`. Each observation records status requests, stream connections,
notifications, watchdog probes and any fallback. The trace omits the
credential and prompt. The provider can make additional internal requests.

### Compare model calls and elapsed time

This opt-in benchmark runs **two real planners** on a single read-only
coding turn. Only the original controller submits work. Both observers
use the same assignment, session, request, goal and model. Open a second
terminal with the same `ADE_PORT`, `ADE_TOKEN_FILE` and `ADE_LIVE_CLAUDE`.
Wait for the first controller to log `recover` and confirm the request is
running. Run the following while it is active.

```sh
umask 077
jq -Rse '[split("\n")[] | fromjson? | select(.recover? or .start_rejected?)] | last | .recover // empty' \
  review-trace.log > observe.json &&
  python3 examples/stonetread/compare_observation.py observe.json comparison
```

Use a new output directory. The [comparison](compare_observation.py)
starts both processes together, forces one transport per process and
rejects fallback, failed reports, different evidence or a turn that was
already complete. Keep the individual logs for investigation. The summary
counts planner calls including the final report, connections, status requests including
probes, time to the first confirmed terminal status (`terminal_ms`), and
wall time through process exit. It reports token counters when
the CLI returns them for every decision. The model and status durations
are components of wall time. Compare multiple long turns. A shared coding
turn can dominate wall time even when the host makes far fewer calls.
The VM's internal provider traffic is outside these counters.

### Recover and verify

Keep a separate private trace for each run. Immediately before authorizing
`turn_start` or `check_start`, the host writes one JSON line with a `recover`
object to stderr. That object is a new read-only input for `--repository`.
It carries the original assignment, session and request IDs, with no prompt
or credential. A checkpoint records an attempt. It does not prove that the
server accepted the request. If the server refuses a start, including
`request_conflict`, the trace records `start_rejected` and the run fails.
Do not collect an older success under the same key as proof of this attempt.
Only explicit `observe_only` recovery can look up a request without a
matching start acknowledgement. Resolve any known rejection first.

For example, after reconnecting to the same assignment, extract the last
checkpoint from the original trace. Use a fresh trace for the recovery.

```sh
jq -Rse '[split("\n")[] | fromjson? | select(.recover? or .start_rejected?)] | last | .recover // empty' \
  review-trace.log > observe.json &&
  "$planner" --repository < observe.json > observed.json 2> observe-trace.log
```

For an interrupted controller, use `observe_only: true` with the saved
assignment, session and request IDs. Keep `edit: true` if a patch is
required and include `check` only for an already submitted check. This
mode offers only discovery and read tools. It cannot resend the coding
instruction or start a test. A check uses the key `<request_id>-check`.
If the checkpoint predates acceptance and the request cannot be found,
reconcile the original submission before authorizing more work. An
`unknown` outcome requires operator review.

```json
{
  "assignment_id": "<same assignment_id>",
  "session_id": "<original session_id>",
  "request_id": "review-01",
  "observe_only": true,
  "goal": "Check the original answer and receipt, then summarize the evidence."
}
```

To verify an independent copy, apply the reviewed patch to a clean checkout.
Pin its [approved snapshot](../../docs/linux.md#approved-snapshots) in a
separate check assignment. Set `verify_snapshot` to the original receipt's
`after_sha256` and include a named `check`. The example offers no coding
start in this mode. Only the host's planner uses a model.

```json
{
  "assignment_id": "<independent assignment_id>",
  "request_id": "verify-03",
  "check": "ade-test-unit",
  "verify_snapshot": "<approved post-edit SHA-256>",
  "goal": "Verify the exact snapshot and report the result and scope of the unit suite."
}
```

Output includes the controller's `report`, an action trace and the host's
[verification](dev/repository/evidence.rs). Require a successful process
exit and `completed: true`. A planner that stopped while its coding turn
was still active does not satisfy this check. The host requires the actual
terminal status, complete answer, matching receipt and observed coding model.
It checks the requested effort because the worker receipt can omit observed
effort. Edit and check runs additionally require the corresponding patch and
test log hashes. The host compares the check snapshot with the post-edit
digest, or the separately pinned digest in independent mode. The operator
still needs to review change scope and decide whether to apply the patch.

### Check the same snapshot on multiple VMs

For the full workflow, follow the [two-VM change and review example](multi-vm.md).
It uses a development VM, an independent verifier and a fresh review session.
The following variant starts with an existing snapshot and uses multiple
check VMs.

The [batch example](verify_workspaces.py) runs the live verification mode on
independent loopback forwards. Each workspace needs a worker credential,
its own trusted assignment ID, a strict initial snapshot, a named check
and access to test logs and receipts. Set `ADE_LIVE_CLAUDE` on the host as
above. These runs consume host model quota. The VM processes run checks
only.

Prepare a private plan with 2 to 16 workspaces. The snapshot must cover
the same selected paths and bytes on each VM. Check the full source
revision separately. Replace the placeholders with the values the operator
verified when preparing the workspaces.

```json
{
  "request_id": "pr-41-check",
  "snapshot_sha256": "<expected SHA-256>",
  "workspaces": [
    {"name":"build","port":17823,"assignment_id":"<build assignment>","token_file":"/private/build/worker.token","check":"ade-test-project"},
    {"name":"portable","port":17824,"assignment_id":"<portable assignment>","token_file":"/private/portable/worker.token","check":"ade-test-portable"}
  ]
}
```

```sh
umask 077
python3 examples/stonetread/verify_workspaces.py plan.json checks-41
```

Use a fresh output directory for each plan. At most four checks run
concurrently. The host validates the plan before dispatch. Each controller
verifies its own test log and snapshot. `summary.json` lists the check ID
and log hash for every verified result. Different targets can legitimately
produce different logs. On failure, inspect the private JSON and trace
in `workspaces/`, then [recover by the saved IDs](#recover-and-verify). The batch
command never automatically restarts submitted work.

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
still builds from its own Cargo manifest. CI also checks an all-features
release build. The regular host refuses the two CLI planner modes and the
optimized example exits before reading endpoint settings. Keep the Claude
CLI adapter and provider in `dev/` only.

For a paid live trial, build the example with the `claude-planner` feature
and supply a protected Claude Code setup file. Both commands use a fresh
temporary folder. Choose one decision mode for each run.

```sh
cargo build --locked
cargo build --manifest-path examples/stonetread/Cargo.toml --features claude-planner \
  --bin ade-stonetread --example ade-stonetread-dev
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
example executable. Place the matching development planner under
`examples/ade-stonetread-dev` next to that executable.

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
