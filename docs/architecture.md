<a href="../README.md"><img src="../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# Execution and recovery

The headless Rust daemon owns one assignment. The macOS client can hold
connections to several such daemons. Switching views changes the active
connection in the desktop process. It does not move a lease, a turn or a
conversation between assignments.

## Current ownership

| Boundary | Owner | Invariant |
| --- | --- | --- |
| HTTP and MCP | [server](../src/server.rs) and [protocol](../src/protocol.rs) | Check the lease on admission and authorize again when reading or committing. |
| Private operator | [operator](../src/server/operator.rs) and [desktop connection](../desktop/src/connection.rs) | Validate the connection instance and keep credentials out of the webview. |
| Settings | [execution](../src/execution.rs), [extensions](../src/integrations/claude/extensions.rs) and [settings store](../src/store/settings.rs) | Resolve public selections against the operator catalog. Never accept arbitrary CLI flags or program paths. |
| Reservation | [store](../src/store.rs) and [schema](../src/schema.sql) | An immediate transaction reserves the sole execution slot. Only a new committed request can trigger a supervisor. |
| Execution | [runner](../src/runner.rs) and [CLI stream](../src/integrations/claude/stream.rs) | The detached supervisor owns the process group and validates the provider session ID. |
| Decisions | [approval store](../src/store/approval.rs) and [permission frames](../src/integrations/claude/permissions.rs) | Bind decisions to one request, turn and epoch. Only the supervisor holds the full tool input. |
| Completion | [store](../src/store.rs), [evidence](../src/evidence.rs) and [queue](../src/store/followup.rs) | Record the terminal outcome, receipts and any queue promotion in one transaction. |

## Three independent identities

- The workspace binding pins the generation, working tree and protected
  assignment scope. A new owner needs fresh directories and a new generation.
- A lease epoch rotates authority within the same assignment. An old
  controller cannot act on a pending decision after the handoff.
- A private execution policy revision pins the definitions behind public
  choices. Changing an alias does not invalidate an older session. A listener
  with a different policy cannot queue work for the existing supervisor.

The policy digest covers the typed execution policy, timeout, tool policy,
pinned launcher identity and model environment file path. It does not attest
to every external file. Keep external plugin installations and dependencies
immutable. Model environment files are revalidated on each turn.

## Request and retry path

```text
MCP or operator request
  └─ authorize and validate
      └─ immediate transaction
          ├─ existing request → original identity or conflict
          └─ new request → reserve slot and freeze settings → COMMIT
              └─ start independent supervisor
                  ├─ claim slot and verify lease
                  ├─ launch CLI and service scoped decisions
                  └─ commit outcome, evidence and queue promotion
                      ├─ no child → release execution lock
                      └─ child → same supervisor claims the reserved turn
```

If the listener loses a response, look up the original request ID. If the
supervisor disappears without a verified terminal state, reconciliation
quarantines the assignment. Never retry uncertain work automatically.

## Proposed refactoring order

1. Extract reusable integration fixtures and record protocol, migration,
   latency and snapshot baselines. Check tool discovery against each
   transport's allowlist before moving dispatch.
2. Separate request overrides from validated execution values. Keep a single
   resolver for preview, admission and persisted choices. Keep secrets and
   private launch definitions outside public types.
3. Move Claude flags, stream decoding, authentication mode selection and
   permission framing into a Claude integration module. Leave deadlines,
   process groups, cancellation and lease checks in the supervisor. Introduce
   shared provider interfaces when a second implementation needs them.
4. Return a committed reply and optional launch instruction from storage.
   The application layer dispatches committed work once. Keep evidence and
   queue promotion in the same transaction. Move MCP result sizing behind a
   transport boundary with exact serialized-size tests.
5. Measure read contention, batch summaries and load details for the selected
   turn on demand. Keep a bounded legacy snapshot adapter. Evaluate separate
   WAL readers after measuring the batched implementation. Recheck authority
   after every read and verify receipts before exposing content.
6. Isolate workspace, session and view state, including drafts, overrides,
   stale replies and uncertain retries. Use small modules with a shared
   operator adapter. Preserve a standalone Linux build without Node or Tauri.
7. Test the full upgrade and recovery matrix again. Remove obsolete paths
   only after their callers and supported data versions are accounted for.

These are proposed boundaries. The [application](../src/application.rs) consumes a committed launch once
after dropping the store lock. The [MCP page encoder](../src/protocol/page.rs)
enforces wire-size limits outside SQLite. The [protocol guide](protocol.md) defines the external
contract.

## Repeat the operator baseline

Run `cargo build --release --locked --features query-metrics` followed by
`python3 scripts/benchmark-control.py`. The optional diagnostic build emits
one statement count on stderr for each assembled snapshot. It never prints
SQL text or parameter values. The standard build omits the counter.

The fixture seeds 50 sessions with 20 small turns each. It times three full
refreshes and then sends a reviewer decision or a cancellation two milliseconds
after requesting another refresh. Each latency sample ends at the MCP reply.
Run on the same host and compare identical workloads. These are local diagnostic
measurements. They do not measure process termination or a remote network.
