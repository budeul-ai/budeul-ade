<a href="../../README.md"><img src="../../src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# StoneTread controller

Use sibling checkouts of `budeul-ade` and `stonetread`. The standalone Cargo manifest uses the local StoneTread crate with its `mcp` feature. The desktop exercise was checked with StoneTread 0.3.7 (`2519184`) and Rust 1.100. Run from the ADE root as an unprivileged user.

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
scripts/test-stonetread-switch.sh "$HOME/ade-private/model.json" terra
```

The test starts two disposable assignments through the same native connection manager used by the Tauri app. It supplies only workspace A's MCP endpoint and credential to a StoneTread agent. The controller delegates an edit of a synthetic retry policy to Claude Code. Once the turn is running the test switches to B and verifies that A still reports that specific turn as running. The controller continues with the same endpoint and asks the coding agent to recall the original timeout. The test checks the resulting file, marker, patch, recall, closure and isolation of B. It exercises the native switch without driving the graphical file picker.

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
uses a separate bearer and a scripted reviewer. Its only preauthorization is
up to three Edit requests for the disposable retry.json on the fix turn.
This is a test policy, not an assessment of the proposed contents. Never
deploy this preauthorization on a real checkout. A production reviewer must
apply the host's policy and obtain any required user decision.

The trial checks the stored settings, the exact approval targets and the
resulting file. It verifies the original value through a second, plan-mode
turn, checks the patch hash and closes the session. The controller and
reviewer run under the same local OS account. Credentials are separated at
the MCP client level. Use separate OS principals for mutually untrusted hosts.
