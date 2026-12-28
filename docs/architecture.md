<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# Execution and recovery

The headless Rust daemon owns one assignment. The macOS client can hold
connections to several such daemons. Switching views changes the active
connection in the desktop process. It does not move a lease, a turn or a
conversation between assignments.

## Independent lifetimes

- A workspace binding identifies a generation, its prepared tree, state and policy.
- A session indexes a provider conversation and its immutable completed turns.
- A caller grant authorizes operations. The [authorization boundary](../src/authorization.rs)
  separates admission, checking the acting client and continuing a running job.
  A legacy lease governs access and execution under the original managed policy.
  Losing access does not delete the assignment or its session homes.
- The supervisor claims the execution slot and holds the process lock. Only
  verified termination can release uncertain work. An interrupted request
  never transfers ownership of the process to a new HTTP connection.

## Current ownership

| Boundary | Owner | Invariant |
| --- | --- | --- |
| HTTP and MCP | [server](../src/server.rs) and [protocol](../src/protocol.rs) | Check the client grant or managed lease on admission and authorize again when reading or committing. |
| Private operator | [operator](../src/server/operator.rs) and [desktop connection](../desktop/src/connection.rs) | Validate the connection instance and keep credentials out of the webview. |
| Settings | [execution](../src/execution.rs), [extensions](../src/integrations/claude/extensions.rs) and [settings store](../src/store/settings.rs) | Resolve public selections against the operator catalog. Never accept arbitrary CLI flags or program paths. |
| Reservation | [store](../src/store.rs) and [schema](../src/schema.sql) | An immediate transaction reserves the sole execution slot. Only a new committed request can trigger a supervisor. |
| Execution | [runner](../src/runner.rs) and [CLI stream](../src/integrations/claude/stream.rs) | The detached supervisor owns the process group and validates the provider session ID. |
| Decisions | [approval store](../src/store/approval.rs) and [permission frames](../src/integrations/claude/permissions.rs) | Bind decisions to one request, turn and epoch. Only the supervisor holds the full tool input. |
| Completion | [store](../src/store.rs), [evidence](../src/evidence.rs) and [queue](../src/store/followup.rs) | Record the terminal outcome, receipts and any queue promotion in one transaction. |

## Three independent identities

- The workspace binding pins the generation, working tree and protected
  assignment scope. A new owner needs fresh directories and a new generation.
- A local credential version or managed lease epoch rotates authority. An old
  controller cannot act on a pending decision after the handoff.
- A private execution policy revision pins the definitions behind public
  choices. Changing an alias does not invalidate an older session. A listener
  with a different policy cannot queue work for the existing supervisor.

The policy digest covers the typed execution policy, timeout, tool policy,
pinned launcher identity and model environment file path. With
[discovery](../src/integrations/claude/catalog.rs) enabled, a private revision
also covers the provider input and projected capabilities. The supervisor receives the revision on a private pipe.
Model credentials stay in the original operator-controlled source. The [profile](../src/integrations/claude/profile.rs)
projects safe choices before the single resolver runs. No profile content,
credential or endpoint can be supplied in a tool call. The digest does not attest
to every external file. Keep external plugin installations and dependencies
immutable. Model environment files are revalidated on each turn.

Each local listener reuses a dedicated read-only SQLite connection for
client verification. Every check opens a fresh transaction, verifies the
assignment binding and checks that the database is still the same file.
The write transaction rechecks the grant. A subscription also rechecks
authority on a timer independent of update traffic and before delivery.

## Request and retry path

```text
MCP or operator request
  └─ authorize and validate
      └─ immediate transaction
          ├─ existing request → original identity or conflict
          └─ new request → reserve slot and freeze settings → COMMIT
              └─ start independent supervisor
                  ├─ claim slot and verify authority
                  ├─ launch CLI and service scoped decisions
                  └─ commit outcome, evidence and queue promotion
                      ├─ no child → release execution lock
                      └─ child → same supervisor claims the reserved turn
```

If the listener loses a response, look up the original request ID. If the
supervisor disappears without a verified terminal state, reconciliation
quarantines the assignment. Never retry uncertain work automatically.

## Boundaries in the daemon

[Commands](../src/command.rs) represent typed operations. The MCP
[decoder](../src/protocol.rs) validates arguments, and its [page
encoder](../src/protocol/page.rs) measures the entire serialized MCP result,
including both structured data and escaped text. The local HTTP adapter and
desktop pipe share an [allowlist](../src/channels.rs). The desktop identity
handshake stays private. An explicit [error mapping](../src/error.rs) keeps
the same public codes across CLI, JSON and persisted outcomes.

Tool discovery projects the shared registry through the caller's grant and
the operator's policy. The same decision protects direct calls and event
access. The [worker defaults and opt-ins](protocol.md#optional-tools-and-migration)
are part of the protocol. The operator console retains its separate allowlist.

The [application](../src/application.rs) checks the caller's role and consumes
the optional launch instruction from a successful transaction after dropping
the writer lock. A duplicate request can recover the reply but cannot obtain
a second launch. A crash between commit and dispatch is reconciled as
`unknown`. Starting a replacement listener never authorizes a replay.

A coding turn, an isolated command and a named check share the reservation
and [process monitor](../src/runner.rs). Their operation kinds are distinct
even for identical input bytes. [Command output](../src/store/commands.rs)
stays outside provider history. Commands mount a read-only checkout. Named
checks see a staged copy of approved text. A successful command therefore
cannot substitute for a check receipt.

The [resolver](../src/execution.rs) turns profile, session and turn
`ExecutionOverrides` into a validated `ResolvedExecution`. Preview uses the
same resolver with each candidate mode. A plan can temporarily restrict writes
without permanently making the session read-only. The private
[Claude integration](../src/integrations/claude/mod.rs) selects the executable
arguments, authentication mode, resume behavior and permission protocol.
Keep a requested alias, the CLI routing decision and an allowlisted observed
model distinct. An observed model can be absent.

A confirmed denial terminates its turn and discards queued work. A separately
submitted instruction can continue the verified conversation. A closed session
from an older installation needs an eligible `session_resume` with a matching
receipt. [Migrations](../src/store/migrations.rs) handle both historical shapes
of schema 2 and check the assignment binding before committing schema 4. Future
versions are rejected. Back up a stopped assignment before upgrading. See
the [protocol guide](protocol.md) for recovery and compatibility.

## Client state

The native [workspace manager](../desktop/src/studio.rs) keeps a listener
connected when its window switches workspaces. The shared [operator
API](../src/dashboard/api.js) and [state helpers](../src/dashboard/state.js)
keep pending responses, uncertain retries, drafts and turn overrides tied to
the originating connection and session. Pending decision badges refer to the
workspace that owns the request. Each MCP endpoint needs its own authorization.
The daemon embeds JavaScript modules directly and builds on Linux without
Node or Tauri.

## Operator read path

The desktop and local console ask for `state` with `format=selection`. The
listener admits the caller, checks for lost work, drops the writer lock and
reads a bounded snapshot over a separate read-only WAL connection. It checks
the assignment and current lease again before releasing the response.
A listener-specific revision covers the requested selection. An unchanged
poll returns no data. A new listener cannot reuse the prior revision.

The selector includes the workspace's 50 most recent conversations and the
selected session's last 20 turn headers. Only the requested turn loads output.
History asks for that session's outputs together. Search can request the
remaining turn IDs. A progress delta is tied to the known turn ID and sequence.
Reuse of completed output requires the same digest after verifying artifact,
receipt and answer hashes. Legacy and offline views still use bounded full
snapshots. The reader keeps the existing 8 MiB output limit.

## Reproduce the operator benchmark

From a clone with the v0.1.4 series history fetch the baseline commit
`5acf17beaa7d2c25bc5273894e582c6111f7c606` if needed. Run

```sh
scripts/benchmark-reference.sh
cargo build --release --locked --features query-metrics
python3 scripts/benchmark-control.py --raw target/operator-raw.jsonl --rounds 3 --samples 20
python3 scripts/report-control.py target/operator-raw.jsonl > target/operator-results.md
```

Choose a fresh filename for each run. The driver refuses to overwrite raw
measurements. The table generator uses nearest-rank p95 and compares each
variant to the matching reference. It rejects missing measurements or unequal
sample counts. Only operator reads count SQL statements and response bytes.
The two MCP operations measure elapsed time under concurrent read load.

The reference script applies only the same full-request SQL counter to a
temporary source copy. This counts admission and reconciliation too. It emits
counts without SQL or parameters. The benchmark uses 50 sessions × 20 turns,
rotating the order each round. One dataset has small answers, the other has
long UTF-8 answers and approved patches. It verifies all reconstructed turns
against the reference by content hash. Measured bytes are compact JSON responses
on the local desktop pipe without a trailing newline. The unchanged value is
four bytes (`null`). Times include pipe transfer, excluding client JSON parsing.

Use a single operator request for bulk work. Selecting all 50 histories one at a time repeats
the summary. The benchmark reports the cost of that traversal separately.
It also times approvals and cancellations issued two milliseconds after starting
a refresh. Each latency sample ends at the MCP reply. Process termination and
remote network delays are outside this local diagnostic.

### Selected histories

The private operator `state` command accepts
`{"format":"histories","session_ids":["<first>","<second>"]}`. One WAL
snapshot covers up to 50 sessions, in request order, with each session's
latest 20 turns and its total `turnCount`. The existing 8 MiB output budget
and evidence checks apply. An `output_truncated` result means a smaller
selection is needed. Revisions include the ordered IDs. For complete,
paginated metadata or short final answers over MCP, use
[`session_history`](protocol.md#batched-history).

Build the baseline in a checkout of `24c94f6` and the candidate in the
current checkout with `cargo build --locked --release --features query-metrics`.
Use a new output filename. This comparison verifies the same 1,000 turns
through 50 baseline selection requests, one baseline full snapshot, and one
candidate batch. The default operator report tool is for the original
multi-operation benchmark. This mode prints its own medians and p95.

```sh
python3 scripts/benchmark-control.py --batch-history --reference /path/to/baseline/budeul-ade \
  --rounds 3 --samples 20 --raw target/histories.jsonl
```

## Subscription lifetime

The [monitor](../src/store/events.rs) observes SQLite commits from the
independent supervisor and the listener over a read-only WAL connection.
[One shared task](../src/server/subscriptions.rs) samples the head and the set
of live approvals every 100 ms while there are subscribers or bounded waits.
While observers are active, the listener also checks once per second for
a lost supervisor and records an uncertain result through normal recovery.
No subscription query runs while idle. A watch channel coalesces wake-ups
without queuing output. Each stream filters its own URIs, rechecks the lease
before delivery and ends on shutdown. Metadata reconstruction uses the
existing turn event journal. No second event table or migration is required.

The same sample includes the newest turn row and status. The single
execution slot ensures that a brief turn is still visible after it finishes
between samples. Comparing this pair and pending decision IDs lets the
[turn status resource](protocol.md#follow-one-long-running-turn) ignore
progress messages. A cached sample from a previous worker epoch cannot
close the new controller's subscription. A newer epoch closes old streams.

A listener replacement drops streams but leaves the supervisor and journal
intact. Resume over the new authenticated endpoint with a cursor scoped to
the same assignment and lease. The [protocol guide](protocol.md#workspace-events-and-approval-alerts)
defines projection, budgets and replay behavior.
