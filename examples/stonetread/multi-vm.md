# Verify a Claude Code change on a second VM

Use a StoneTread planner on the host, Claude Code on a development VM,
and a named offline check on a separate Linux VM. The host decides which
patch to publish. A fresh read-only session reviews the resulting PR.
This development trial uses the host Claude CLI and consumes model quota.

| Stage | Host input | Evidence to keep |
| --- | --- | --- |
| Author on VM A | Pinned base, approved files and one manual edit request | Edit receipt, answer, patch and snapshot digests |
| Package on host | Approved patch and one candidate commit | Git tree and archive digest |
| Build on VM B | Verified archive, toolchain and locked dependencies | Complete source and binary manifests, build log |
| Check on VM B | Fixed named target, separately issued worker token | Check receipt, test log and matching snapshot |
| Review in a fresh assignment | Actual PR head, base and diff | Read-only review receipt and findings |

## Prepare the two workspaces

Run host commands from the ADE root with Bash, Python 3, Git and jq.
Follow the [live controller setup](README.md#review-a-repository-with-a-live-model)
for the sibling StoneTread checkout and native Claude login. Pin the source
commit on a trusted clean checkout. Choose a small change that fits one
turn and an explicit set of ordinary text files.

Prepare [VM A](../../docs/linux.md#personal-headless-workspace) with
`tools: "edit"`, manual approvals, `worker_features: ["events"]`,
`mcp_artifacts: ["turn_receipt", "patch"]` and the approved `evidence_files`.
Set `base_revision` to the full commit ID. Compute the
[initial snapshot](../../docs/linux.md#approved-snapshots) from that clean
base and set `expected_snapshot_sha256` before issuing access. Use a fresh
assignment for this edit. Keep the reviewer credential separate.

On VM B, use a different VM instance, private state directory, assignment
and worker credential. Give it no provider login, developer home mount or
publishing credential. Plan the toolchain and a fixed
[Linux check](../../docs/linux.md#independent-linux-checks) in advance.
Populate its checkout and finalize its configuration after the edit.
Choose distinct SSH forwards to loopback listeners on both VMs.

## 1. Delegate one edit

Set `REPO` to the trusted repository root and `RECORDS` to a new absolute
path outside it. Set `A_PORT` and `A_TOKEN` to the local forwarded port and
the absolute path of VM A's private worker file. The model never needs its
contents. Use fresh request IDs for every new job.

```sh
set -euo pipefail
umask 077
mkdir -m 700 "$RECORDS"
cargo build --manifest-path examples/stonetread/Cargo.toml --features claude-planner \
  --bin ade-stonetread --example ade-stonetread-dev
host="$PWD/examples/stonetread/target/debug/ade-stonetread"
planner="$PWD/examples/stonetread/target/debug/examples/ade-stonetread-dev"
base=$(git -C "$REPO" rev-parse origin/main)
export ADE_LIVE_CLAUDE="$(command -v claude)"
export ADE_PORT="$A_PORT" ADE_TOKEN_FILE="$A_TOKEN"
"$host" --status > "$RECORDS/a.json"
jq -e '.caller.role == "worker" and .strict_snapshot and
       .execution_slot.state == "idle" and .access == "edit"' "$RECORDS/a.json"
```

Match the returned assignment ID against the operator's record. Replace
`EDIT_KEY` and `GOAL` with the new request ID and approved task. Have the
[separate reviewer](README.md#human-approval-over-mcp) inspect each proposed
edit while the controller runs.

```sh
jq --arg id "$EDIT_KEY" --arg goal "$GOAL" \
  '{assignment_id, request_id:$id, edit:true, goal:$goal}' \
  "$RECORDS/a.json" > "$RECORDS/edit.json"
"$planner" --repository < "$RECORDS/edit.json" \
  > "$RECORDS/author.json" 2> "$RECORDS/author.log"
jq -e --arg base "$base" '.completed and .verification.base_revision == $base' \
  "$RECORDS/author.json"
jq '{assignment_id,session_id,request_id}' "$RECORDS/author.json" \
  > "$RECORDS/collect.json"
"$host" --collect < "$RECORDS/collect.json" > "$RECORDS/evidence.json"
jq -ej '.evidence.patch' "$RECORDS/evidence.json" > "$RECORDS/change.patch"
```

Stop on missing evidence, an unexpected change or a denied operation.
If a connection breaks, [recover by request ID](README.md#recover-and-verify).
A timeout says nothing about whether a turn started.

## 2. Reproduce and package the candidate

Inspect the patch. Set `CLEAN` to a new worktree path. Apply the approved
patch in isolation. Review `git diff --cached` and the file list before
committing. Keep unrelated edits out of this candidate.

```sh
git -C "$REPO" worktree add --detach "$CLEAN" "$base"
git -C "$CLEAN" apply --check "$RECORDS/change.patch"
git -C "$CLEAN" apply --index "$RECORDS/change.patch"
git -C "$CLEAN" diff --cached --check
git -C "$CLEAN" diff --cached
```

After accepting the diff, use a local branch for the candidate. The
[packager](package_change.py) compares the patch digest to the host report,
replays the patch in a temporary Git index, and verifies the entire tree
and single parent. Run it from the repository root or pass `--repo`.
It checks every exported Git blob and executable bit. It rejects partial or
transformed exports and leaves the operator's index untouched. This example
packages regular files. For submodules or links, use an operator-verified
checkout that accounts for those inputs.

```sh
git -C "$CLEAN" switch -c "$BRANCH"
git -C "$CLEAN" commit -m "$SUBJECT"
head=$(git -C "$CLEAN" rev-parse HEAD)
python3 examples/stonetread/package_change.py --repo "$CLEAN" \
  "$base" "$head" "$RECORDS/author.json" "$RECORDS/change.patch" "$RECORDS/bundle"
```

## 3. Build independently and run the named check

Transfer only `bundle/source.tar` to VM B. Pin the expected archive
SHA-256 from `bundle/handoff.json` through the trusted operator channel.
In a fresh VM B directory, verify the bytes before extracting them.

```sh
set -euo pipefail
printf '%s  source.tar\n' "$ARCHIVE_SHA256" | sha256sum --check -
mkdir source
tar -xf source.tar -C source
```

For a Rust project, stage the locked dependencies separately. Build as an
unprivileged user in an isolated builder with read-only source, no network
and a separate writable target directory. Generate manifests outside the
source tree. Check for missing and additional files as well as hash changes.
Create a new build directory per candidate. Reusing a previous Cargo target
can keep stale binaries when archive entries have older timestamps. Verify
any external dependencies or large file objects separately.

```sh
set -euo pipefail
cd source
find . -type f -print0 | sort -z | xargs -0 sha256sum > ../source.sha256
CARGO_TARGET_DIR=$(mktemp -d -p "$HOME" ade-build.XXXXXXXX)
export CARGO_TARGET_DIR
cargo build --locked --offline
cargo test --locked --offline --no-run --message-format=json > ../build.json
find . -type f -print0 | sort -z | xargs -0 sha256sum | cmp - ../source.sha256
```

Select the intended test executables from `build.json`. Record their
digests. For a full build, install the verified binaries, libraries and
matching source in an immutable check image. Include only approved inputs.
A small test can also compile directly in the check's 64 MiB scratch space.
An operator-installed `/usr/local/bin/ade-test-rust` for prebuilt tests
can use this pattern. Generate each manifest in the corresponding working
directory and include `sha256sum` in the image.

```sh
#!/bin/sh
set -eu
cd /workspace
sha256sum --quiet -c /opt/approved.sha256
cd /project
sha256sum --quiet -c /opt/source.sha256
sha256sum --quiet -c /opt/tests.sha256
/opt/test-controller --quiet --test-threads=2
/opt/test-daemon --quiet --test-threads=2
```

Set VM B's `base_revision` to the candidate commit. Use the same file
list as VM A and set `expected_snapshot_sha256` to the handoff's
`snapshot_sha256`. Compare an independent `budeul-ade snapshot` on VM B
before starting its listener. Enable `worker_features: ["events"]`,
`mcp_artifacts: ["turn_receipt", "tests"]` and the fixed check. Use
`tools: "read"` and leave shell access off. The check report covers the
approved snapshot. Keep the separate build evidence for the whole project.

Back on the host, pin the verifier's assignment from a trusted `--status`
call and set `B_ASSIGNMENT`, `B_PORT`, `B_TOKEN` and `CHECK_KEY`.
The planner can open a session, run the selected check once and collect
results. It has no tool to start a coding turn on VM B.

```sh
jq --arg key "$CHECK_KEY" --arg assignment "$B_ASSIGNMENT" \
  --argjson port "$B_PORT" --arg token "$B_TOKEN" \
  '{revision,snapshot_sha256,request_id:$key,workspaces:[
    {name:"linux",assignment_id:$assignment,port:$port,
     token_file:$token,check:"ade-test-rust"}]}' \
  "$RECORDS/bundle/handoff.json" > "$RECORDS/plan.json"
python3 examples/stonetread/verify_workspaces.py "$RECORDS/plan.json" \
  "$RECORDS/results" --author "$RECORDS/author.json" \
  --handoff "$RECORDS/bundle/handoff.json"
jq -e '.verified' "$RECORDS/results/summary.json"
```

Read the check log as well as the summary. Confirm the intended suites
ran and count skipped tests. In a separate process with VM B's credentials,
use `--collect` on the check session with request ID `$CHECK_KEY-check`.
Recover a lost response with the saved `recover` object from
`results/workspaces/linux.log`. Keep each result directory private and
never reuse it for a retry.

## 4. Review the hosted PR

The host may now open a PR using the verified commit. Fetch the actual
base, head and diff. Check the head against `handoff.json`. Prepare a new
read-only assignment at that head on VM A or another VM with Claude Code.
Supply the exact PR diff as a reviewed input, separate from the approved
source files. Set the same candidate snapshot, grant only receipt access
and provide a fresh worker token. Omit `session_id` so the authoring
conversation is never reused.

```sh
export ADE_PORT="$REVIEW_PORT" ADE_TOKEN_FILE="$REVIEW_TOKEN"
jq -n --arg id "$REVIEW_KEY" --arg assignment "$REVIEW_ASSIGNMENT" \
  '{assignment_id:$assignment,request_id:$id,
    goal:"Review the supplied PR diff and affected source. Cite reproducible defects with file and line, or explain why none block release. No edits or publication."}' \
  > "$RECORDS/review.json"
"$planner" --repository < "$RECORDS/review.json" \
  > "$RECORDS/review-result.json" 2> "$RECORDS/review.log"
jq -e --slurpfile h "$RECORDS/bundle/handoff.json" --slurpfile a "$RECORDS/author.json" \
  '.completed and .session_id != $a[0].session_id and .assignment_id != $a[0].assignment_id
   and .verification.base_revision == $h[0].revision
   and .verification.initial_sha256 == $h[0].snapshot_sha256
   and .verification.before_sha256 == $h[0].snapshot_sha256
   and .verification.after_sha256 == $h[0].snapshot_sha256' "$RECORDS/review-result.json"
```

The host checks findings and CI, then publishes a review against that
specific head. A comment works when the reviewer and author share a GitHub
account. If code changes, repeat the build and review on the new revision.
The example has no GitHub credentials or merge command.
