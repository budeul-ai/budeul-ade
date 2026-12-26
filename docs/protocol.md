# Driving a session

Budeul ADE serves stateless Streamable HTTP on `/mcp` through `rmcp`. The implementation tests the 2025-11-25 initialize flow and 2026-07-28 discovery. A reconnect can select a different HTTP connection for every call. The conversation survives because the caller supplies its ADE identifier on each operation.

The service requires exactly one `Authorization: Bearer <credential>` header, a loopback Host, and no Origin or query string. It caps request bodies at 512 KiB, body reads at ten seconds, and simultaneous HTTP requests at sixteen. A native client may poll with backoff. Model and build execution run outside HTTP requests.

## One conversation

The host should generate and persist unique opaque request IDs before dispatch. IDs are case-sensitive printable ASCII without spaces, 1–128 bytes. Do not embed a prompt, private path or credential in one. Do not replace the ID on a timeout.

The following are `tools/call` parameters. Replace the angle-bracketed values with previously returned identifiers.

```json
{"name":"session_open","arguments":{"request_id":"request-93"}}
```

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
| `events` | Up to 32 records, each containing `seq`, `kind` and `text`. State transitions and bounded assistant text only. |
| `next_cursor` | Last sequence returned. Supply this value on the next read. Cursor zero starts at the beginning. |
| `has_more` | More events are available immediately. False on a running turn means check again later. |
| `answer` | Final response on success, up to 128 KiB. An assistant progress event is never a final response. |
| `error` | Stable reason code on an unsuccessful turn when available. |
| `exit_code`, `cost_usd` | CLI exit code and CLI-reported cost estimate when available. |
| `artifacts` | References with `kind`, `id` and `sha256`. Export uses the local operator command. |

Submit the next instruction with a new request ID and the **same** session. An active CLI receives no extra input. A new turn launches a fresh CLI process with the validated prior Claude session ID. Successful answers require a successful process exit, one complete result, a matching session and no permission denials.

```json
{"name":"turn_cancel","arguments":{"session_id":"<session>","turn_id":"<turn>"}}
```

Cancellation asks the supervisor to stop the process group. Read again for the final state. A completion already committed wins. Cancellation leaves previously written files in place.

```json
{"name":"session_close","arguments":{"session_id":"<session>"}}
```

Closing an active session returns `session_busy`. Closing an idle one is idempotent. After a successful close, the host can export the evidence and retire the workspace.

## Failure handling

| State | Host action |
| --- | --- |
| `queued` | The request and input hash are durable. Look up this turn if the connection is lost. |
| `running` | A supervisor claimed the request. Poll with backoff or cancel. |
| `cancelling` | Wait for termination confirmation. |
| `succeeded` | Validate the actual changes and test results independently. |
| `failed` | Check the reason, permissions and tree. A failed live session closes. |
| `cancelled` | Review partial changes before opening more work. |
| `unknown` | Quarantine the assignment. Inspect the supervisor and workspace externally before retiring it. |

A tool rejection carries `isError: true` and a short error code in `structuredContent.error`. Examples include `invalid_arguments`, `invalid_cursor`, `session_not_found`, `turn_not_found`, `request_conflict`, `lease_changed` and `workspace_quarantined`. Successful tool calls include both structured content and a JSON text representation. An unsuccessful CLI turn can be retrieved by a successful read.

SQLite records each state transition and the evidence alongside the terminal state. A file lock fences competing listeners. A separate execution lock remains with the turn supervisor until it commits. If the listener vanishes, another listener can reconnect to the same store. If the supervisor disappears, the service records `unknown` instead of rerunning the prompt or signalling an old PID. If the entire machine is lost, recover the assignment only after confirming its state and backing storage. Do not assign a new owner to the same working tree.

## Collecting evidence

Evidence is opt-in. Configure `evidence_files` with explicit relative text paths to capture changes **within each turn**. For a complete multi-turn patch, apply each exported patch to a clean checkout in turn order. The host can set `base_revision` to its 40- or 64-character source revision. That value records a host assertion. ADE does not inspect Git configuration, execute hooks, or establish source provenance. Compare the actual base and resulting tree independently.

```sh
budeul-ade receipt --config "$HOME/ade-demo/config.json" --turn "$TURN_ID"
budeul-ade export --config "$HOME/ade-demo/config.json" --turn "$TURN_ID" --out "$HOME/ade-review-$TURN_ID"
```

Use an absolute path to a new directory outside the workspace, state and session homes. The operator gets a private directory with `receipt.json` and, when present, `changes.patch` and `tests.jsonl`. The receipt contains the CLI status, timestamp range, response digest and artifact digests. The receipt's own hash is in the MCP response. These digests support comparison with the captured bytes and do not establish trust in a guest.

The file reader walks each component from a directory descriptor and refuses symlinks, hardlinks, executables, hidden paths, non-text files and common credential filenames. The cap is 32 files, 64 KiB each and 512 KiB total. Paths use ASCII letters, digits, hyphen, dot and underscore within components. Test excerpts come only from Claude tool results matching an operator-approved named command. Each excerpt is bounded to 4 KiB, with 24 KiB total. They are untrusted observations. Re-run tests in a clean, independently managed environment.

An unsafe input can withhold the entire patch and log. Check `evidence_withheld` on the receipt. Empty artifacts make no claim about unlisted paths or file modes. Screening catches common credential markers and configured private values. A caller must never assume arbitrary text is free from secrets. Keep real credentials out of the workspace. Capture only files explicitly cleared for review.
