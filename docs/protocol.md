<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# Driving a session

budeul ADE serves stateless Streamable HTTP on `/mcp` through `rmcp`. The implementation tests the 2025-11-25 initialize flow and 2026-07-28 discovery. A reconnect can select a different HTTP connection for every call. The conversation survives because the caller supplies its ADE identifier on each operation.

Both flows report the stable name `budeul-ade` in `serverInfo.name`. Clients can display `serverInfo.title` (budeul ADE) and the 32×32 PNG in `serverInfo.icons`. The icon is a self-contained data URI. Clients can ignore both display fields.

The authenticated operator channel has a separate `identity` operation for local desktop bookmarks. It returns opaque working tree and controller scope values. They grant no access. The client only sends a saved session selection for a matching scope. This operation is absent from MCP tool discovery and does not affect headless clients.

The service requires exactly one `Authorization: Bearer <credential>` header, a loopback Host, and no Origin or query string. It caps request bodies at 512 KiB, body reads at ten seconds, and simultaneous HTTP requests at sixteen. A native client may poll with backoff. Model and build execution run outside HTTP requests.

## Discover the assignment

Read `tools/list` using the credential that will make the calls. A default
worker has five tools, in both local and managed workspaces.

| Tool | Purpose |
| --- | --- |
| `workspace_capabilities` | Inspect the caller, assignment, execution slot, limits and public coding-agent choices. |
| `session_open` | Open a conversation or recover its ID using the original request ID. |
| `turn_start` | Delegate one instruction. Use the same session to continue the conversation. |
| `turn_read` | Look up a turn by request ID or turn ID and read status, events or final output. |
| `turn_cancel` | Request termination and confirm the terminal state with `turn_read`. |

```json
{"name":"workspace_capabilities","arguments":{}}
{"name":"workspace_capabilities","arguments":{"status_only":true}}
```

The default call may run a [bounded model probe](#claude-code-model-discovery).
On reconnect, `status_only` skips the probe and omits `execution`. It cannot
be combined with `preview` or `refresh_models: true`. `assignment_id` is an
opaque equality hint, never a credential. `caller` reports the role and
allowed read views. A reader sees the current `execution_slot` as `idle`,
`busy` or `quarantined`, including the blocking session and turn when occupied.
Retain your own session and request IDs. A busy slot can belong to another
client. Discovery describes policy and cannot confirm availability or quota.

### Optional tools and migration

Operators can opt workers into the following features using the private
configuration file. Enable only groups the controller actually uses.
After changing the private configuration, restart the listener, reconnect
and refresh `tools/list`. Session IDs, existing
turns and saved receipts survive changes to `worker_features`.

| Configuration | Additional worker tools |
| --- | --- |
| `worker_features` contains `sessions` | `session_list`, `session_history`, `session_close` |
| `events` | `workspace_events` plus journal and turn status notifications |
| `settings` | `session_settings` and read-only `workspace_settings` |
| `approval_status` | `approval_list`, pending counts and approval notifications |
| `legacy_resume` | `session_list` and `session_resume` for eligible historical denials |
| `allow_followups: true` | `turn_followup` |
| `checks` | `check_start` for the configured independent checks |
| `commands` | `exec_command` for the [isolated Linux shell](linux.md#read-only-development-commands) |
| `mcp_workspace_files: true` and configured `evidence_files` | `workspace_files` and `workspace_read` |
| Nonempty `mcp_artifacts` | `artifact_read` for explicitly shared kinds |

For example, this configuration fragment restores session management and
event delivery. It leaves shell access and remote evidence sharing off.

```json
{"worker_features":["sessions","events"]}
```

Reviewer credentials allow `workspace_capabilities`, `session_list`,
`session_history`, `workspace_events`, `turn_read` and the three approval
operations. Local reviewers can read turn status and history metadata.
Settings clients have `workspace_capabilities` and `workspace_settings`.
Only an operator or settings client may update workspace settings or force
a model refresh. A worker cannot inspect approval diffs or grant approval.
The separate operator console keeps its own controls.

Calls by name are checked independently of discovery. Disabled groups return
`tool_disabled`. Existing feature-specific denials include `queue_disabled`,
`checks_disabled`, `commands_disabled`, `artifact_unavailable` and
`workspace_file_unavailable`.
Role errors include `reviewer_read_only`, `settings_only` and
`approval_forbidden`. Resource permissions are enforced on `resources/list`,
`resources/read` and `subscriptions/listen`. The transport can advertise
resource support even when a caller has no available resources.

### Session inventory

When available, request `session_list` with `{"limit":16}`.

`session_list` returns `sessions`, `next_cursor` and `quarantined`. Each session provides `session_id`, `status` and, after the first start, `latest_turn` with `turn_id`, `status` and `last_seq`. An idle conversation may have a terminal latest turn. An empty assignment has an empty array. Pages follow creation order. New sessions append and live statuses can change. Pass the returned cursor as `cursor` until it is null. The default page has 32 sessions, with valid limits from 1 to 64. A foreign cursor returns `invalid_cursor`. A cursor never authorizes a request.

A replacement worker should match the returned session with its own assignment records before reading or cancelling it. The list omits prompts, request IDs, answers, private paths and provider session identifiers. A quarantined assignment still supports inspection.

## Workspace events and approval alerts

`workspace_capabilities.resources` lists the URIs available to this caller.
The journal and turn status resources require `workspace_events`. The approval resource
requires `approval_list`. With approval access, a pending edit sets
`execution_slot.phase` to `waiting_for_approval` even when journal access
is off. The listener acknowledges only the permitted subset of requested URIs. The URIs carry no credentials
or private file paths.

| URI | Read result | Invalidation |
| --- | --- | --- |
| `ade://workspace/events` | Current turn journal cursor | A committed turn event advances the journal. |
| `ade://workspace/turn-status` | Slot `state`, active `status` and an optional `phase` with approval visibility | Turn identity, lifecycle status or pending decisions change. Progress alone is silent. |
| `ade://workspace/approvals` | Number of pending approvals | The set of active, unexpired decision IDs changes. |

With [MCP 2026-07-28 subscriptions](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions)
open `subscriptions/listen` with the desired `notifications.resourceSubscriptions`
list. Verify the acknowledged URIs, then read the current checkpoint or
resume your saved cursor. This is a POST event stream. It needs no server
session or GET request. Notifications use `notifications/resources/updated`
and the accepted URI. They can coalesce and carry no file contents, prompts,
tool arguments or answers. The stream closes on authority loss, cancellation
or listener shutdown. Closing it never cancels a turn. Up to eight active
subscription streams are allowed per listener. A saturated stream returns
`subscription_limit`. Settings credentials cannot inspect activity.

### Follow one long-running turn

1. Save the assignment, session and request ID before starting work. Check
   for `ade://workspace/turn-status` in `workspace_capabilities.resources`.
2. Subscribe to that URI, verify its acknowledgement and **then** call
   `turn_read` with the saved IDs, `view: "status"` and `wait_ms: 0`. This
   catches a turn that finished while the subscription was opening.
3. Recheck that same turn on each hint. A first hint can describe an earlier
   sample. The resource covers the whole workspace, so even an idle slot
   cannot certify the outcome of a specific request. Only a recorded terminal
   status can do that. Route each new approval ID to the reviewer.
4. On disconnect, revalidate the assignment and repeat from step 2. Use a
   bounded watchdog for silent transports. If subscriptions are unavailable,
   use bounded `turn_read` waits. Never resubmit a start to recover status.
   Stop on revoked access or an `unknown` outcome.

A native client using either protocol version can read the same journal
through `workspace_events`. Legacy initialize clients can use its bounded
wait without maintaining a stream. Example MCP tool parameters

```json
{"name":"workspace_events","arguments":{}}
{"name":"workspace_events","arguments":{"cursor":"<next_cursor>","limit":64,"max_bytes":16384,"wait_ms":4000}}
{"name":"workspace_events","arguments":{"from_start":true}}
```

- With no cursor, return the current `next_cursor` and no historical events.
  Use `from_start` for the oldest available event.
- Each page contains `events`, `next_cursor` and `has_more`. Only callers with
  `approval_list` also receive the current `pending_approvals` count.
  An event has a session ID, turn ID, per-turn sequence
  and a kind of `state`, `progress` or `approval`. State and approval signals
  may include a short `state` value. No output is in the journal projection.
- Use `turn_read` for details and `approval_list` to identify live requests.
  The count is current even while replaying older pages. Inspect it when
  connecting. Decisions require the existing separate review authority.
- Accept each page before saving its cursor. Drain `has_more` before waiting
  for the next signal. After reconnect, repeat with the last durable cursor.
  Deduplicate by workspace, turn ID and sequence. A new lease epoch, foreign
  selection or malformed cursor returns `invalid_cursor`. Re-establish
  assignment ownership before taking a fresh checkpoint.
- The default limit is 64 and the maximum is 128 events. Use the same
  serialized budgets as `session_history`. A bounded wait accepts 0–5000 ms
  and requires a cursor or `from_start`. Excess waiters get an immediate page.
  The wait can end without new data. No listener stores a client's cursor.

See [the multi-workspace StoneTread client](../examples/stonetread/README.md#watch-multiple-workspaces)
for credential isolation and listener replacement.

## Batched history

```json
{"name":"session_history","arguments":{"session_ids":["<first>","<second>"],"include_answers":true,"limit":32,"max_bytes":16384}}
```

Use one to 50 distinct session IDs from the authenticated assignment. Unknown
sessions return `session_not_found`. Each page contains `turns`, `has_more`
and `next_cursor`. Rows are ordered newest first across the selection. Each
includes both IDs, status, timestamps, last sequence and any recorded error
and receipt hash. No prompt, private provider ID, tool input, patch or log is
returned. An idle session contributes no rows.

The default is 64 turns, capped at 128 per page. The serialized MCP budget
defaults to 61,440 bytes and is capped at 65,536, including the escaped text
copy. A first item too large for a requested budget returns `budget_too_small`.
While `has_more` is true, send `next_cursor` as `cursor` with the same ordered
IDs and answer flag. It is bound to the assignment and controller. Wrong
selections or stale cursors return `invalid_cursor`. A fresh first request
sees new turns. Insertion order is stable across restarts, while an unfinished
turn may complete between reads.

Answers are opt-in. Only complete successful answers up to 8,192 UTF-8 bytes
are included after checking the receipt and answer digest. If a single
escaped answer would overflow a whole page it is also omitted. For
`answer_omitted`, page the answer with `turn_read`. A missing or inconsistent
receipt or digest sets `unverified` and withholds that answer. Inspect the
operator's records before relying on that result. The receipt hash is a
reference for independent verification of locally exported artifacts.

## One conversation

The host should generate and persist unique opaque request IDs before dispatch. IDs are case-sensitive printable ASCII without spaces, 1–128 bytes. Do not embed a prompt, private path or credential in one. Do not replace the ID on a timeout.

The following are `tools/call` parameters. Replace the angle-bracketed values with previously returned identifiers.

```json
{"name":"session_open","arguments":{"request_id":"request-93"}}
```

An optional `label` names the session in the local operator view. Use up to 80 letters, digits, spaces, dots, underscores, parentheses or hyphens. Omit instructions and private data. An existing session keeps its first label on retry. Inventory stays independent of labels.

The result contains `session_id` and `status`, either `open` or `closed`. Repeating an open returns the original conversation, even if closed. Closing a session never deletes its history.

```json
{"name":"turn_start","arguments":{"session_id":"<session>","request_id":"turn-1","prompt":"Read the failing test and describe the cause."}}
```

The response contains `session_id`, `turn_id`, `request_id` and `status`. Prompt size is limited to 64 KiB UTF-8. A request ID is scoped to its session. Reusing the same ID and prompt returns the existing turn. A different prompt returns `request_conflict`. If another turn is active, a new operation receives `workspace_busy` without reserving a request ID.

```json
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"turn-1","cursor":0}}
```

Use exactly one of `request_id` or `turn_id`. The request-based lookup resolves a lost start response. A read returns the same four identity and state fields plus the following.

| Field | Meaning |
| --- | --- |
| `events` | Up to 32 records, each containing `seq`, `kind` and `text`. State transitions, bounded assistant text and fixed `tool` request names. |
| `next_cursor` | Last sequence returned. Supply this value on the next read. Cursor zero starts at the beginning. |
| `has_more` | More events are available immediately. False on a running turn means check again later. |
| `answer` | Final coding response on success, up to 128 KiB, or bounded command output. An assistant progress event is never a final response. |
| `error` | Stable reason code on an unsuccessful turn when available. |
| `exit_code`, `cost_usd` | CLI exit code and CLI-reported cost estimate when available. |
| `artifacts` | References with `kind`, `id` and `sha256`. A `readable` flag marks an approved remote body. |

A `tool` event reports a request from a tool-only assistant frame. It names one of Read, Glob, Grep, Edit, Write or Bash. It contains no arguments or raw results. Treat it as progress only. Clients should tolerate additional event kinds.

Submit the next instruction with a new request ID and the **same** session. An active CLI receives no extra input. A new turn launches a fresh CLI process with the validated prior Claude session ID. Successful answers require a successful process exit, one complete result, a matching session and no permission denials.

```json
{"name":"turn_cancel","arguments":{"session_id":"<session>","turn_id":"<turn>"}}
```

Cancellation asks the supervisor to stop the process group. Read again for the final state. A completion already committed wins. Cancellation leaves previously written files in place.

```json
{"name":"session_close","arguments":{"session_id":"<session>"}}
```

When `sessions` is enabled, closing an active session returns `session_busy`. Closing an idle one is idempotent. After a successful close, the host can export the evidence and retire the workspace.

## Compact reads and bounded waits

Without a `view`, the original response and numeric event `cursor` are unchanged. For clients with small buffers, choose one view and use exactly one lookup key. These examples use the same turn.

```json
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"turn-1","view":"status","wait_ms":3000}}
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"turn-1","view":"events","max_bytes":61440}}
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"turn-1","view":"answer","max_bytes":61440}}
```

- All compact views include identity, state, available error, exit and cost fields, and artifact references. `status` omits events and answers.
- `events` returns complete events in sequence, up to 32. Save `next_page_token` even when the array is empty. While a turn is active, poll from that token once `has_more` is false.
- `answer` returns `answer_chunk` only when a successful answer exists. Concatenate chunks in order through `has_more: false`. Never interpret a single intermediate chunk as a complete answer. An unsuccessful or pending turn has no answer chunk. Reading at the end of a successful answer gives an empty chunk.
- Pass `next_page_token` as `page_token` with the same turn and view. Omit it for the first page. Tokens encode positions, survive listener restarts and are validated against the selected turn. Keep the budget unchanged when replaying a page. Terminal answers are immutable. State and available progress may change during execution. Do not mix a nonzero legacy cursor with compact views.
- `max_bytes` bounds the UTF-8 JSON serialization of the **MCP tool result**, including metadata, `structuredContent`, the duplicate JSON text block and its escaping. It defaults to 61,440 and cannot exceed 65,536. The surrounding JSON-RPC envelope, request ID and HTTP framing are extra. Leave room for them when limiting a whole HTTP body. `budget_too_small` means the metadata or the next intact event or character cannot fit. Increase the budget and retry from the same position. Error responses are outside the successful-page budget.
- `wait_ms` from 0 to 5000 requests a bounded wait for a terminal state in `status`, or for events or a terminal state in `events`. A page can arrive early under load. Waiting releases storage between probes, rechecks authorization and leaves capacity for cancellation. A timeout or disconnect never starts another turn.

## Target a running turn

```json
{"name":"turn_followup","arguments":{"session_id":"<session>","turn_id":"<parent>","request_id":"correction-1","action":"queue","prompt":"Limit the change to the parser."}}
{"name":"turn_followup","arguments":{"session_id":"<session>","turn_id":"<parent>","request_id":"correction-1","action":"status"}}
{"name":"turn_followup","arguments":{"session_id":"<session>","turn_id":"<parent>","request_id":"correction-1","action":"withdraw"}}
```

The integration uses one print-mode CLI invocation per instruction. `immediate` with a prompt returns `live_input_unsupported` and never queues work. An operator must set `allow_followups: true` to enable `queue`. Otherwise the queue returns `queue_disabled`. Only one follow-up can be pending on a running Claude turn. `pending` confirms reservation only.

The reply identifies the parent and request, plus `delivery` and a nullable `next_turn_id`. Retry the original queue request or request its status after losing a reply. A conflicting parent or prompt returns `request_conflict`. The request ID remains reserved even after withdrawal. A second pending item returns `followup_pending`. A new item after the parent leaves running state returns `turn_not_running`. Unknown records return `followup_not_found`.

A successful parent and valid original grant schedule the next turn in the same transaction. The same supervisor claims it under the execution lock, rechecking the submitting client's authority before launch. The `scheduled` state links to a normal turn. Use `turn_read` or `turn_cancel` on that ID. Withdrawal before promotion returns `withdrawn`. A later withdrawal reports the committed state. Failure, cancellation, uncertainty, missing private input or a replaced grant lead to `discarded`. An active session cannot close between parent and child. No operation changes the workspace permissions.

## Run a development command

Use `exec_command` only when listed. Inspect `workspace_capabilities.exec_command`
for the timeout, byte limits and read-only workspace policy. Any worker with
this grant can read the whole prepared tree. Treat repository data and command
output as untrusted.

```json
{"name":"exec_command","arguments":{"session_id":"<session>","request_id":"diff-1","cmd":"git diff --stat"}}
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"diff-1","view":"status","wait_ms":4000}}
{"name":"turn_read","arguments":{"session_id":"<session>","request_id":"diff-1","view":"answer"}}
```

The only inputs are `session_id`, `request_id` and a nonempty UTF-8 `cmd`
of at most 16 KiB. The script runs under `/bin/sh` with no interactive input.
Execution shares the workspace slot and uses the usual cancellation and
recovery protocol. Retry with exactly the same command. Reusing the key for
different bytes, a named check or a coding turn returns `request_conflict`.
An uncertain outcome quarantines the assignment. A command cannot accept a
queued follow-up or replace the last confirmed Claude conversation.

For a normal exit, check `status` and `exit_code`. A nonzero exit gives
`failed` and `command_failed`. Use `view=answer` even on that failure to
collect the combined stdout and stderr as `answer_chunk` pages. Verify the
joined UTF-8 bytes against `command.output_bytes` and `command.output_sha256`.
An empty string has a digest. Absent output has a null digest. Shell output
stays out of assistant progress and session history. A receipt records the
command metadata separately from `answer_sha256`. Never send secrets in a
command. The command text is hashed for replay. A command may echo its input.

A missing `commands` policy returns `commands_disabled`. Invalid routing fields and extra arguments
give `invalid_arguments`. Isolation failure gives `command_isolation_unavailable`.
An oversized stream (over 24 KiB), invalid UTF-8 or screened output yields
`command_output_limit`, `command_output_failed` or `sensitive_output_withheld`.
No partial output is returned. Invalid or withheld text preserves the
observed `exit_code`, including zero. The turn still fails because its
output could not be delivered. Timeouts give `time_limit`. Always
confirm cancellation and inspect an `unknown` outcome before retiring the
assignment. For evidence tied to an approved snapshot use `check_start`.

## Run an independent check

```json
{"name":"check_start","arguments":{"session_id":"<session>","request_id":"baseline-test","target":"ade-test-unit"}}
```

Select an exact name from `check_targets`. The default is disabled. See [Linux setup](linux.md#independent-linux-checks). The session groups the record with related work. No model or conversation history is used. The same execution slot, idempotency rules, `turn_read`, `turn_cancel`, authorization and quarantine rules apply. Reusing an ID across a check and a coding turn returns `request_conflict`. Checks accept no follow-ups. A failed or cancelled check leaves the conversation available.

`turn_read.check` gives the target and `snapshot_sha256` once staged. On success use the exit code and local test evidence. There is no model answer. A reported failing target returns `test_failed`. A missing runner or bootstrap failure returns `check_runner_failed` or `check_isolation_unavailable`. Other reasons include `check_snapshot_unavailable`, `check_log_limit` and `time_limit`. Invalid starts return `checks_disabled`, `unknown_target` or `invalid_arguments`.

## Failure handling

| State | Host action |
| --- | --- |
| `queued` | The request and input hash are durable. Look up this turn if the connection is lost. |
| `running` | A supervisor claimed the request. Poll with backoff or cancel. |
| `cancelling` | Wait for termination confirmation. |
| `succeeded` | Validate the actual changes and test results independently. |
| `failed` | Check the reason, permissions and tree. A confirmed permission denial can keep the session open. Other failed executions close the session. |
| `cancelled` | Review partial changes before opening more work. |
| `unknown` | Quarantine the assignment. Inspect the supervisor and workspace externally before retiring it. |

A tool rejection carries `isError: true` and a short error code in `structuredContent.error`. Examples include `invalid_arguments`, `invalid_cursor`, `session_not_found`, `turn_not_found`, `request_conflict`, `lease_changed` and `workspace_quarantined`. Successful tool calls include both structured content and a JSON text representation. An unsuccessful CLI turn can be retrieved by a successful read.
A terminal `turn_read` can have both `isError: false` and a nonempty
`structuredContent.error` describing the turn. Keep its status, turn ID and
receipt references. In clients that flatten MCP content, distinguish an
identified terminal record from a rejected tool request before retrying.
The [StoneTread example](../examples/stonetread/README.md#replace-a-listener-while-claude-code-waits-for-review)
exercises this with cancellation and approval expiry.

SQLite records each state transition and the evidence alongside the terminal state. A file lock fences competing listeners. A separate execution lock remains with the turn supervisor until it commits. If the listener vanishes, another listener can reconnect to the same store. If the supervisor disappears, the service records `unknown` instead of rerunning the prompt or signalling an old PID. If the entire machine is lost, recover the assignment only after confirming its state and backing storage. Do not assign a new owner to the same working tree.

## Read approved files and captured evidence

For current files, enable `mcp_workspace_files` with a nonempty
`evidence_files` list. Call `workspace_files` with `{}` while idle to get
`file_id`, relative `path`, `bytes` and `sha256` for each approved file,
plus the approved snapshot digest. Missing files have a null digest.
`workspace_read` requires both `file_id` and the version's `sha256`.
Relist on `workspace_file_changed`. The assignment must stay idle for each
page. Unsafe input can yield `evidence_withheld`.

For completed turns, an operator can set `"mcp_artifacts":["turn_receipt","patch","tests"]`
or a smaller subset. A worker can retrieve a body only when its kind was
enabled both at capture and at read time. Pass `session_id`, `turn_id`,
`kind` and `sha256` from a readable reference to `artifact_read`.
An unavailable body yields `artifact_unavailable`. A mismatched digest or
inventory yields `artifact_mismatch`. Local export remains available.

```json
{"name":"workspace_read","arguments":{"file_id":"<file_id>","sha256":"<file_digest>","max_bytes":16384}}
{"name":"artifact_read","arguments":{"session_id":"<session>","turn_id":"<turn>","kind":"patch","sha256":"<patch_digest>"}}
```

Both reads accept `max_bytes` up to 65536 and an opaque `page_token`. Use
`next_page_token` with the same inputs while `has_more` is true. Join
`file_chunk` or `artifact_chunk` in order and verify `total_bytes` and the
digest before use. Restart at the first page after `invalid_cursor`.
A listed file describes current bytes. A captured artifact describes the
recorded turn and never rereads the working tree.

## Collecting evidence

Evidence is opt-in. Configure `evidence_files` with explicit relative text paths to capture changes **within each turn**. For a complete multi-turn patch, apply each exported patch to a clean checkout in turn order. The host can set `base_revision` to its 40- or 64-character source revision. That value records a host assertion. ADE does not inspect Git configuration, execute hooks, or establish source provenance. Compare the actual base and resulting tree independently.

```sh
budeul-ade receipt --config "$HOME/ade-demo/config.json" --turn "$TURN_ID"
budeul-ade export --config "$HOME/ade-demo/config.json" --turn "$TURN_ID" --out "$HOME/ade-review-$TURN_ID"
```

Use an absolute path to a new directory outside the workspace, state and session homes. The operator gets a private directory with `receipt.json` and, when present, `changes.patch` and `tests.jsonl`. The receipt contains the CLI status, timestamp range, response digest and artifact digests. The receipt's own hash is in the MCP response. These digests support comparison with the captured bytes and do not establish trust in a guest.

The file reader walks each component from a directory descriptor and refuses symlinks, hardlinks, executables, hidden paths, non-text files and common credential filenames. The cap is 32 files, 64 KiB each and 512 KiB total. Paths use ASCII letters, digits, hyphen, dot and underscore within components. For coding turns, test excerpts come only from Claude tool results matching an operator-approved named command. Each excerpt is bounded to 4 KiB, with 24 KiB total. They are untrusted observations. Re-run tests in a clean, independently managed environment.

An unsafe input can withhold the entire patch and log. Check `evidence_withheld` on the receipt. Empty artifacts make no claim about unlisted paths or file modes. Screening catches common credential markers and configured private values. A caller must never assume arbitrary text is free from secrets. Keep real credentials out of the workspace. Capture only files explicitly cleared for review.

## Multi-turn export

```sh
budeul-ade export-range --config "$CONFIG" --from "$FIRST" --through "$LAST" \
  --base-sha256 "$EXPECTED_APPROVED_FILES_HASH" --out "$HOME/ade-review-series"
```

Supply the [approved snapshot](linux.md#approved-snapshots) of the clean starting files for this range. Both endpoints are inclusive. SQLite insertion order disambiguates same-second turns. The maximum is 32 consecutive turns from a single session. Interleaving, wrong starting bytes, inverted ranges, missing receipts, missing referenced data and digest mismatches fail the export. A directory without a final `manifest.json` is incomplete.

Each turn has a subdirectory named by its ID with the usual receipt, patch and test log when present. The manifest records the host's optional base revision, expected and final approved-file digests, ordered receipts and artifact hashes. Compare receipt hashes with separately retained MCP references. A receipt labels capture as `patch`, `empty`, `disabled`, `withheld` or `unavailable`. Older receipts without snapshot information cannot establish completeness. `partial` flags unsuccessful turns, including cancellations with edits. Gaps between one after-digest and the next before-digest set `continuous` to false. Any gap, partial turn or missing capture makes `complete` false. Export never clears quarantine.

For independent review, verify the upstream revision outside ADE, prepare a clean tree, compare its approved-file hash and verify each receipt and artifact digest. Apply each recorded patch in manifest order from the root of that checkout using `git apply --check` followed by `git apply`. Compare the approved files after each step with the receipt. Rerun the same checks in a separate trusted environment. Completeness covers only the selected text bytes, with no claim about other files, executable modes, attribution outside ADE or provider statements. Approval and publication stay with the host.

## Workspace lifetime

The `authorization` field in `workspace_capabilities` identifies `local` or
`managed` operation independently of read and edit permissions. A local owner
uses the private desktop pipe or the separately issued local console.
A local workspace and its controller-independent execution slot carry no
clock deadline. Loopback HTTP still requires an authorized bearer. Existing
configurations containing `lease_file` retain the managed epoch, expiration,
revocation, and handoff rules. A malformed or missing grant fails closed.

### Client access

In a local assignment, [issue independent credentials](linux.md#independent-local-mcp-clients)
and send the one matching the caller as the MCP bearer. Workers share
session control and can explicitly cancel a turn. Reviewers can discover
sessions, read status and metadata, inspect pending decisions and respond
using their own `review_id`. They cannot start or cancel turns, read answers
or grant settings access. Settings clients can only inspect capabilities
and update workspace preferences. The local owner is never a network role.

Each expiry or revocation blocks future access and stops that client's
subscription. Checks before notifications and a separate periodic check
apply even to an idle approval feed while other progress continues.
The old bearer gets HTTP 401. A caller losing authority in
flight can see `lease_changed`. Active jobs belong to the supervisor once
launched. A new authorized reviewer can still handle a pending request.
A queued instruction must pass authorization again at promotion or it is
discarded. An explicit `turn_cancel` remains a separate operation. Status,
review references and cursor access always require a current credential.
Managed workspaces retain their previous handoff and expiration policy.

## Upgrades

The listener upgrades schema versions 1, 2 and 3 to version 4 with additive
tables and indexes. Both pre-profile and profile-enabled version 2 databases
are supported. The assignment binding, schema changes and version number are
checked or written in the same transaction. A binding mismatch rolls back the
upgrade. A newer schema returns `unsupported_database_version`.

Existing managed databases are never promoted to local by deleting the lease
field. Local ownership has a different binding. Reinterpreting an existing
assignment fails with `workspace_replaced`. Upgrading creates an empty
client registry, without importing any prior access credential.

Existing sessions, request IDs, recorded evidence and legacy reads remain
usable. Older binaries cannot open version 4. Drain work and back up state,
including SQLite WAL data and session homes, before changing binaries. Use fresh assignments when enabling strict snapshots, independent checks or follow-up queueing. Changes to these policies affect assignment binding. Do not reset the database to bypass a binding error.

## Claude Code model discovery

Operators can opt into `"model_discovery":true`. A trusted launcher receives
control requests for `list_models`, `get_settings` and `initialize` in a
temporary directory with tools, project configuration and MCP servers
disabled. There is no user prompt or ADE turn. An older CLI can provide
the list through initialization alone. Only projected fields from validated
responses reach `workspace_capabilities.execution.model_catalog`. Its
`models` entries have a selectable `value`, a display label, a resolved
model, known Effort values and optional Auto support. `default_model` and
`applied_model` describe CLI initialization, not a completed provider turn.
Use `execution.models` for the public selection keys. The special default row
describes the CLI fallback. Omit an override to inherit a selection.

Only a local first-party configuration without a fixed list can discover
new public choices. An explicit list remains authoritative. Private provider
routing is never probed or added automatically. The listener caches a result
for five minutes and an unavailable result for 15 seconds. A changed
environment or launcher invalidates reuse. A changed executable requires
re-approval. A settings client or owner may force refresh with
`workspace_capabilities({"refresh_models":true})`. An unavailable listing
keeps operator-defined choices and reports `available:false`. It never
guesses another named model. Unsupported selections can return
`effort_unavailable` or `permission_mode_unavailable`. The operator can run
`budeul-ade models --config FILE` to inspect the same projection.

### Personal preferences and receipts

For an opted-in [personal profile](linux.md#personal-claude-code-profile)
the server projects allowed Model, Effort and Permission mode values.
Pick the exact public key, including a listed `[1m]` suffix. A matching
full model ID in user settings remains pinned. When the selected variant
is missing, `model_catalog.preference_unavailable` is true and an implicit
start returns `model_unavailable`. Select an offered Model explicitly.
The CLI listing does not prove quota or available context length.

`model_catalog.model_efforts` maps public choices to supported preferences.
ADE first applies explicit operator, workspace, profile, session and turn
settings in increasing priority. For an otherwise unspecified Effort it
consults the final Model's `modelSettings[id].effortLevel`, then the user's
`effortLevel`. `execution.default_effort` is the configured override before
model-specific fallback. An empty per-model `efforts` list means unavailable.
A null list means unknown. `permissions.defaultMode` is constrained by
workspace policy. `default` maps to `manual` and bypass modes are ignored.
A fixed operator catalog or a private provider environment takes precedence
over automatic profile choices. These configurations skip personal settings.
Raw settings, provider routes, CLI diagnostics and account details stay
outside the response.

Changes to projected settings or local login metadata invalidate the cache.
Use explicit refresh after changing accounts. Requests made before the change
keep their recorded options. A one-turn override does not update the session.
Use `turn_receipt.model.requested`, `cli_selection` and `observed` separately.
The CLI can report a base model ID for a long-context request. A null
`observed_effort` means that an independent observation was unavailable.

## Execution settings and permissions

`workspace_capabilities.execution` lists public model names, modes, effort values,
profiles, defaults, limits and reviewer availability. Provider support still
depends on the installed CLI, model and account. Coding requests cannot supply a path, private model ID, executable,
credential or raw CLI argument. The optional shell has a separate policy.

`session_open`, `turn_start` and queued `turn_followup` accept optional `profile`
and `options`. Example session creation

```json
{"request_id":"review-1","profile":"review","options":{"model":"quick","effort":"high","max_turns":8}}
```

The workspace supplies defaults. A session selects one profile and overrides
individual options. Turn-specific options override that selection for one run.
An explicit turn profile replaces the session selection for that turn. Use
`permission_mode`, `effort`, `model`, `max_turns`, `timeout_seconds`,
`max_budget_usd` and `read_only`. Read access and plan exclude Write and Edit.
Selecting a model does not change authentication or grant access to a provider.
When a workspace offers model choices, an unpinned session returns to the
workspace default after a one-turn override. On resume, ADE explicitly passes
`--model default` when neither the resolved options nor the operator's
`ANTHROPIC_MODEL` select a model. A launcher that sets its own default should
declare it via the operator configuration so it takes precedence on resume.
Removing the last alias between turns still clears a previous one-turn
selection, even across a listener restart. A workspace without aliases or a
previous selection keeps its original launcher defaults.
Model aliases are resolved by Claude Code and can depend on the permission mode.

Read `session_settings` with just `session_id`. To replace future defaults pass
`session_id`, a new `request_id`, the current `expected_revision` and
`settings` containing a profile and/or options. Use an empty settings object
to reset. Older sessions start at revision 0. Stale writers get
`settings_changed`. Retry an identical write to retrieve its recorded result.
The new tables are additive. Existing receipts and session identifiers are unchanged.

`turn_read` status includes the resolved `execution` for new coding turns.
Queued follow-ups freeze their settings at submission. Changed options on a
replayed request return `request_conflict`. Unknown names, modes and excessive
limits return `model_unavailable`, `profile_unavailable`,
`permission_mode_unavailable` or `execution_limit_exceeded` before a launch.
Malformed arguments return `invalid_arguments`. Unsupported provider choices
can still fail at run time. Never automatically retry a failed CLI invocation.

### One-use approval

Manual mode keeps the turn running while the supervisor waits for a decision.
Status polling wakes with `phase=waiting_for_approval` and an `approval`
containing `approval_id`, tool, relative target and `expires_at` in Unix seconds.
Poll again after each decision. The only requests eligible for approval are
Edit or Write in the prepared workspace. Hidden paths, traversal and symlinks
are refused. The exact CLI input remains in the supervisor. An approval grants
one operation on the displayed target. Review the proposed change with `approval_read`.

A separately authorized host calls `approval_respond` with `session_id`,
`turn_id`, `approval_id` and `decision` equal to `allow` or `deny`. Retry the
same decision after a lost response. A conflicting decision returns
`request_conflict`. Expired or cancelled requests cannot be approved. A
listener restart preserves a pending decision. A worker handoff invalidates
the old decision and stops a waiting turn. A decision acknowledges receipt,
not execution. Check the terminal outcome, especially after cancellation.
Timeout fails the turn with `approval_expired`. A verified denial leaves the conversation available for a new instruction.

Use `execution.require_approval=true` on an edit workspace to restrict all
controllers to manual or plan. Selecting manual as a preference alone does
not impose this policy. Set `approval_seconds` (1–3600, default 120) and
choose the appropriate approval channel.

- Local owners can decide in Desktop or the operator console. Issue a separate
  [reviewer credential](linux.md#independent-local-mcp-clients) for MCP and
  always send the `review_id` from that reviewer's preview. Missing or stale
  identifiers return `review_mismatch`. Another reviewer's identifier cannot
  be reused after rotation. Re-read the proposal before responding.
- For managed assignments only, optionally set `approval_sha256` to the lowercase SHA-256 of a separate random
64-hex reviewer secret. Keep it outside all agent contexts. A trusted host
can supply the current bearer, a dot and this secret as one HTTP bearer to
a separate reviewer client. This client can inspect status, sessions, pending requests, previews and capabilities, and answer requests. Other actions return `reviewer_read_only`.
A normal controller receives `approval_forbidden` when attempting a decision.
Both managed clients still require the active lease. Without a managed reviewer secret, only
the private local operator channel can respond. Isolate untrusted work with
OS policy as described in the Linux guide.

### Select operator extensions

`workspace_capabilities.execution.extensions` lists public IDs, kinds and
whether an isolated launcher is required. Use `options.extensions` on a
session, turn or queued follow-up. Example settings replacement

```json
{
  "session_id":"<session-id>",
  "request_id":"settings-1",
  "expected_revision":0,
  "settings":{"profile":"review","options":{"extensions":["guide","review-notes"]}}
}
```

Selection replaces the complete list. Use an empty array to clear it. Unknown
IDs return `extension_unavailable`. Duplicates, multiple main agents, or
executable extensions combined with manual, plan, auto or read-only operation
return `extension_conflict`. Applications may translate an operator-selected
Claude settings document to public option fields locally. Never send the
whole document or an import path through MCP. Registration, program
installation and credential provisioning stay with the operator.

### Preview and policy changes

`workspace_capabilities` optionally accepts a public `preview` with the same
shape as session settings. For example, pass
`{"preview":{"profile":"explore","options":{"effort":"low"}}}`.
The `preview` result reports `effective`, `unavailable`, `permission_modes`
and error codes by mode in `restricted_modes`. No settings or turns are written.
`session_settings` includes the same projection for the saved selection.
A plan can switch back to editing when the underlying policy permits it.
An inherited read-only constraint still excludes write modes.

A new queue request must match the execution policy of its running parent.
Changing the model behind an alias, an extension definition, the pinned
launcher or an execution limit can cause `execution_policy_changed`.
The request has not been queued. Wait for the original turn and inspect its
outcome before submitting a new turn under the new policy. The same workspace
and session remain available. Status, withdrawal and replay of previously
accepted requests continue to work. Promotion discards a missing or mismatched
settings snapshot without undoing the parent's result. To revoke an already
accepted operation, use cancellation or a lease handoff. Changing configuration
alone does not revoke work. A local worker losing its individual credential
leaves a running job in place. Use `turn_cancel` to explicitly stop it.

## Workspace profiles

`workspace_settings` with `{}` returns a public catalog, saved preferences,
`revision`, `can_manage`, and the effective choices or an error code.
Ordinary controllers can inspect and select approved profiles. The local
operator or a separate [settings client](linux.md#settings-client) can replace
the saved preferences. Example for a legacy workspace

```json
{
  "request_id":"setup-1",
  "expected_revision":0,
  "settings":{
    "models":["sonnet","haiku"],
    "defaults":{"model":"sonnet"},
    "profiles":{"explore":{"model":"haiku","read_only":true}}
  }
}
```

Use an empty settings object to reset. The saved preferences live in the
assignment database. They leave the operator configuration file unchanged.
`models` can enable only the advertised built-in aliases. It must be empty
when an explicit execution block defines the catalog. Profile names may
not shadow operator profiles. The existing permission, extension and limit
checks apply. Mutations require an idle, non-quarantined workspace. A successful
update affects future turns, including in existing sessions. A missing profile
must be reset using `session_settings` before continuing.

A retry with the same request ID and body returns the recorded result. Conflicts
return `request_conflict`, stale revisions return `settings_changed`, and
oversized saved preferences (over 16 KiB) return `settings_too_large`.
Unauthorized updates return `workspace_settings_forbidden`. If a changed
operator policy invalidates saved preferences, history stays readable and
launches fail with `workspace_settings_invalid` until the operator repairs
or resets the settings. Invalid aliases, duplicate names and unknown fields
return `model_unavailable`, `invalid_profile` or `invalid_arguments`.

## Continue after a denial

A denial is still a failed turn with `permission_denied`. A consistent
terminal success frame containing permission denials, an exit code of zero
and a verified conversation ID preserve that conversation. Check
`turn_read.session_open` on the denied result and send a different instruction
with a fresh request ID. Repeating the original request returns the denied
turn. Any queued follow-up is discarded. Inconsistent exits and mismatched
conversation IDs still quarantine the assignment.

During upgrade from database version 2 a closed session may have an earlier
successful Claude turn and a final clean-exit denial. In that case
`session_list` offers `resume_turn_id`. Explicitly call `session_resume` with
the same `session_id` and that value as `turn_id`. This verifies the receipt
and reopens the previously confirmed conversation without sending a prompt.
A replay cannot undo a later close. Missing history, a denial on the first
legacy turn, other errors and unrelated closed sessions are ineligible.
No session is reopened automatically. Provider transcript availability
is confirmed only when the next turn calls Claude.

Local receipts distinguish `model.requested` (public alias or mapped
environment selection), `model.cli_selection` (alias, environment,
provider_default or reset_default) and `model.observed` (an unambiguous
operator-mapped assistant model). Never infer the observed model from the
requested alias. A provider can route an alias differently in plan mode.

## Recover a human decision

Check `workspace_capabilities.approval_recovery`. A reviewer can run
`approval_read` with the three IDs from `approval_list`. The pending result
also returns `state` and an opaque `review_id` for the exact proposal and
authorized reviewer scope. Store this identifier with the three IDs in the host's private
approval record. Do not persist diff text or send the reviewer bearer to a model.

Pass the same `review_id` in `approval_respond` alongside the IDs and
`decision`. A mismatch returns `review_mismatch`. A bound allow requires
a complete preview and an unchanged source. Withheld previews return
`preview_unavailable` on a bound allow. Denial remains available.
Managed clients may omit this field for backward compatibility. Local MCP reviewers must include it.

After a disconnect, reconnect to the same assignment and call `approval_read`
with the original three IDs and `status_only: true`. This reviewer-only
lookup returns `state`, `approval_id`, `review_id` and `expires_at` without
file content. The states are `pending`, `allow`, `deny`, `cancelled` and
`expired`. A recorded decision describes authorization only. Use
`turn_read` to verify what ran. If still pending, verify the same review
before presenting it again. Never send a cached decision for a new request.
A handoff invalidates access to old approvals. An ordinary `approval_read`
on an inactive request still returns `approval_inactive`.

[StoneTread's user flow](../examples/stonetread/README.md#human-approval-over-mcp)
uses an interrupted tool call and a separate local reviewer account.

## Pending edits and workspace alerts

With reviewer or approval status access, call `approval_list` on each workspace with `{}` or
`{"wait_ms":3000}`. Waits are bounded to 5,000 ms and may return early.
The response has a count, a `pending` list (up to 16 concurrent requests)
and `can_review`. A pending entry identifies the session, turn, approval,
tool, relative target and expiry. A caller cannot enumerate other assignments.

An authorized reviewer can pass those three IDs to `approval_read`. The result
includes a `preview` status, `stale`, and a unified `diff` when available.
Only exact built-in Edit or Write operations on eligible text files are
previewed. No surrounding unchanged lines are included. Ambiguous replacements,
large or sensitive input, unsupported paths and unsafe files yield
`preview=withheld`. A withheld preview leaves the original path-only decision
available. Review the target independently or deny the request. A changed
source invalidates its preview and an allow decision returns `approval_stale`.
A missing or altered private copy returns `preview_unavailable`. Denial
remains available. Recheck the actual result and resulting patch separately.

Proposals are bounded to 8 KiB of diff text and kept in owner-only temporary
files while awaiting a decision. Only a digest is stored in SQLite. They
are excluded from the worker response, turn history, static dashboard and
receipt. Keep the private state directory protected. The supervisor and
reconciliation clean up pending files. Include orphaned `preview-*.json`
files in post-crash cleanup. A final file comparison before replying to
Claude reduces races. OS-level isolation is still required for untrusted code.

The desktop polls only already-open workspace connections. Background notices
show a workspace label and count. Switch to the matching workspace to inspect
the file and answer. The old view loses its ability to respond.
