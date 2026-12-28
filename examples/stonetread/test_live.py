#!/usr/bin/env python3
"""Opt-in, paid StoneTread/Claude trial with two MCP endpoints and a separate reviewer."""

import argparse
import contextlib
import hashlib
import json
import os
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlparse

from test_human import question, status
from test_watch import (
    BINARY,
    ENV,
    HOST,
    access,
    connect,
    issue,
    observe,
    prepare,
    provision,
    serve,
    states,
)


def configure(root, model, cli, login):
    config = root / "config.json"
    cfg = json.loads(config.read_bytes())
    if login:
        cfg["claude_login"] = True
    else:
        prefs = root / "preferences.json"
        prefs.write_text(
            json.dumps(
                {
                    "model": "sonnet",
                    "effortLevel": "medium",
                    "permissions": {"defaultMode": "default"},
                    "hooks": "UNUSED_FIXTURE",
                }
            )
        )
        cfg["claude_settings_file"] = str(prefs)
        cfg["model_env_file"] = str(model)
    cfg.update(
        model_discovery=True,
        claude_settings=True,
        claude_path=cli,
        timeout_seconds=230,
        evidence_files=["retry.json"],
    )
    cfg["execution"].update(
        require_approval=True,
        approval_seconds=150,
        profiles={"development": {"permission_mode": "manual"}},
    )
    config.write_text(json.dumps(cfg))
    start = {
        "marker": secrets.token_hex(6),
        "attempts": 1,
        "timeoutMs": 10000 + secrets.randbelow(90000),
    }
    (root / "work/retry.json").write_text(json.dumps(start) + "\n")
    return start


def accepted(view, expected):
    if not (
        view["can_allow"] and view["tool"] == "Edit" and view["target"] == "retry.json"
    ):
        raise ValueError("unexpected review scope")
    lines = view["diff"].splitlines()
    if len(lines) != 5 or lines[:3] != [
        "--- a/retry.json",
        "+++ b/retry.json",
        "@@ -1 +1 @@",
    ]:
        raise ValueError("unexpected retry policy layout")
    if not lines[3].startswith("-") or not lines[4].startswith("+"):
        raise ValueError("expected one replacement")
    before = json.loads(lines[3][1:])
    after = json.loads(lines[4][1:])
    if before != expected:
        raise ValueError("review source differs from the last verified document")
    if not isinstance(after, dict) or after.keys() != expected.keys():
        raise ValueError("unexpected keys in proposed document")
    if after["marker"] != expected["marker"]:
        raise ValueError("proposed marker changed")
    if before == after:
        raise ValueError("edit changes only formatting")
    next_doc = expected.copy()
    for key, value in [("attempts", 3), ("timeoutMs", 2500)]:
        if after.get(key) == value:
            next_doc[key] = value
        if type(after[key]) is not int or after[key] != next_doc[key]:
            raise ValueError(f"unexpected value proposed for {key}")
    return after


def review(env, expected, ask):
    # Abandon the first interruption without answering. The second process
    # must see the same durable ADE review, with a new StoneTread question.
    with question(env) as (_, first):
        assert status(env, first) == "pending"
    with question(env) as (child, view):
        assert view == first
        proposed = accepted(view, expected)
        decision = "allow"
        if ask:
            print(view["diff"], flush=True)
            decision = input("Allow once or deny? Type allow or deny. ").strip()
            if decision not in {"allow", "deny"}:
                raise ValueError("review left unanswered")
        payload = json.dumps({"review_id": view["review_id"], "decision": decision})
        reply, _ = child.communicate(payload + "\n", timeout=15)
        assert child.returncode == 0 and json.loads(reply)["state"] == decision
        assert status(env, view) == decision
        print(
            "PASS original decision recovered by fresh StoneTread reviewer",
            decision,
            flush=True,
        )
        return proposed if decision == "allow" else None


def unauthorized(call):
    try:
        call("approval_list")
    except HTTPError as error:
        assert error.code == 401
        return
    raise AssertionError("inactive credential was still accepted")


def check_clients(root, url, worker, pending):
    # No terminal decision is made in this helper. Only the new reviewer
    # can respond, with a fresh review_id for the same pending edit.
    request = {key: pending[key] for key in ("session_id", "turn_id", "approval_id")}
    current = root / "review.token"
    old = connect(url, current.read_text().strip())
    first = old("approval_read", **request)
    newer = root / "next.token"
    rotated = access(
        root, "rotate", "--client", "human", "--expect", "1", "--token-out", newer
    )
    assert rotated["version"] == 2
    unauthorized(old)
    newer.replace(current)
    human = connect(url, current.read_text().strip())
    view = human("approval_read", **request)
    assert view["review_id"] != first["review_id"] and view["diff"] == first["diff"]
    expires = int(time.time()) + 4
    temp = root / "short.token"
    issue(root, "short", "worker", temp, until=expires)
    short = connect(url, temp.read_text().strip())
    assert short("approval_list")["count"] == 1
    observer = root / "monitor.token"
    issue(root, "monitor", "worker", observer)
    monitor = connect(url, observer.read_text().strip())
    assert monitor("approval_list")["count"] == 1
    access(root, "revoke", "--client", "monitor", "--expect", "1")
    unauthorized(monitor)
    time.sleep(max(0, expires + 0.05 - time.time()))
    unauthorized(short)
    assert worker("approval_list")["pending"] == [pending]
    assert human("approval_read", **request) == view
    print(
        "PASS pending edit survived worker expiry, independent revocation and reviewer rotation, all old clients received 401",
        flush=True,
    )


def run(tmp, model, cli, ask, login):
    a, b = tmp / "a", tmp / "b"
    for root in (a, b):
        prepare(root)
    start = configure(a, model, cli, login)
    for root in (a, b):
        provision(root)
    expected = start
    with (
        serve(a) as (worker, url),
        serve(b) as (other, _),
        observe(tmp, [a, b]) as (wait, seen),
    ):
        assert {
            wait(None, lambda r: r["event"] == "connected")["workspace"] for _ in (a, b)
        } == {"a", "b"}
        caps = worker("workspace_capabilities")
        assert caps["authorization"] == "local"
        policy = caps["execution"]
        assert {"sonnet", "opus"} <= set(policy["models"])
        defaults = policy["defaults"]
        if login:
            assert defaults.get("model") and defaults["model"] != "opus"
            assert defaults.get("effort") and defaults["effort"] != "low"
        else:
            assert defaults["model"] == "sonnet" and defaults["effort"] == "medium"
        assert policy["defaults"]["permission_mode"] == "manual"
        assert "UNUSED_FIXTURE" not in str(caps)
        peer = worker("session_open", request_id="prior")["session_id"]
        worker(
            "turn_start",
            session_id=peer,
            request_id="prior",
            prompt="Do not use tools. Reply only READY.",
            options={"permission_mode": "plan", "model": "sonnet", "effort": "low"},
        )
        wait("a", lambda r: "succeeded" in states(r), seconds=90)
        worker("session_close", session_id=peer)
        endpoint = str(urlparse(url).port)
        planner = dict(
            ENV,
            ADE_TEST_PEER=peer,
            ADE_PORT=endpoint,
            ADE_PERSONAL_TRIAL="1",
            ADE_TOKEN_FILE=str(a / "client.token"),
            ADE_LIVE_CLAUDE=cli,
            CLAUDE_CODE_OAUTH_TOKEN=json.loads(model.read_bytes())[
                "CLAUDE_CODE_OAUTH_TOKEN"
            ],
        )
        log = tmp / "controller.log"
        with (
            log.open("w") as trace,
            subprocess.Popen(
                [HOST.parent / "examples/ade-stonetread-dev", "--claude-planner"],
                env=planner,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=trace,
                text=True,
            ) as controller,
        ):
            try:
                wait(
                    "a", lambda r: r["page"].get("pending_approvals") == 1, seconds=100
                )
                pending = worker("approval_list")["pending"][0]
                assert pending["session_id"] != peer and pending["tool"] == "Edit"
                sid = pending["session_id"]
                tid = pending["turn_id"]
                assert json.loads((a / "work/retry.json").read_bytes()) == start
                # B must still make progress while A waits for its own approval.
                unrelated = other("session_open", request_id="b")["session_id"]
                other(
                    "turn_start",
                    session_id=unrelated,
                    request_id="b",
                    prompt="private-message",
                )
                wait("b", lambda r: "succeeded" in states(r))
                print(
                    "PASS A awaiting approval while B completed an independent turn",
                    flush=True,
                )
                check_clients(a, url, worker, pending)
                reviewer = dict(
                    ENV,
                    ADE_PORT=endpoint,
                    ADE_TOKEN_FILE=str(a / "review.token"),
                    ADE_REVIEW_TURN=tid,
                )
                for _ in range(2):
                    expected = review(reviewer, expected, ask)
                    if expected is None:
                        controller.terminate()
                        wait("a", lambda r: "failed" in states(r), seconds=60)
                        assert (
                            worker(
                                "turn_read", session_id=sid, turn_id=tid, view="status"
                            )["error"]
                            == "permission_denied"
                        )
                        assert json.loads((a / "work/retry.json").read_bytes()) == start
                        print(
                            "PASS explicit denial stopped the pending edit, file unchanged",
                            flush=True,
                        )
                        return
                    if expected["attempts"] == 3 and expected["timeoutMs"] == 2500:
                        break
                    wait(
                        "a",
                        lambda r: r["page"].get("pending_approvals") == 1,
                        seconds=45,
                    )
                out, _ = controller.communicate(timeout=350)
                assert (
                    controller.returncode == 0
                    and int(out.strip()) == start["timeoutMs"]
                )
            finally:
                if controller.poll() is None:
                    controller.terminate()
                    controller.wait(timeout=15)
                # A failed trial must not leave a detached CLI waiting for
                # approval after its disposable state directory is removed.
                for item in worker("approval_list")["pending"]:
                    worker(
                        "turn_cancel",
                        session_id=item["session_id"],
                        turn_id=item["turn_id"],
                    )
                    for _ in range(10):
                        row = worker(
                            "turn_read",
                            session_id=item["session_id"],
                            turn_id=item["turn_id"],
                            view="status",
                            wait_ms=1000,
                        )
                        if row["status"] not in {"queued", "running", "cancelling"}:
                            break
                    else:
                        raise TimeoutError("trial cancellation unconfirmed")
        audit = log.read_text()
        for name in [
            "workspace_capabilities",
            "workspace_events",
            "session_history",
            "turn_start",
            "turn_read",
            "session_close",
        ]:
            if f"MCP {name} allowed=true" not in audit:
                raise AssertionError("missing tool " + name)
        print(
            "PASS real planner invoked workspace_events and session_history", flush=True
        )
        rows = worker("session_history", session_ids=[peer, sid], include_answers=True)[
            "turns"
        ]
        assert len(rows) == 3 and all(item["status"] == "succeeded" for item in rows)
        assert [item["session_id"] for item in rows] == [sid, sid, peer]
        assert rows[0]["answer"].strip() == str(start["timeoutMs"])
        for entry, model_id, level in [
            (rows[1], "opus", "low"),
            (rows[0], defaults["model"], defaults["effort"]),
        ]:
            status_row = worker(
                "turn_read", session_id=sid, turn_id=entry["turn_id"], view="status"
            )
            options = status_row["execution"]["options"]
            assert options["model"] == model_id and options["effort"] == level
            receipt = json.loads(
                subprocess.check_output(
                    [
                        BINARY,
                        "receipt",
                        "--config",
                        a / "config.json",
                        "--turn",
                        entry["turn_id"],
                    ],
                    env=ENV,
                    timeout=10,
                )
            )
            reported = receipt["model"]
            assert (
                reported["requested"] == model_id
                and reported["requested_effort"] == level
            )
            observed = reported["observed"]
            assert observed and any(
                row["value"] == model_id and row["resolved_model"] == observed
                for row in policy["model_catalog"]["models"]
            )
            print(
                "PASS Model",
                model_id,
                "requested Effort",
                level,
                "observed Model",
                observed,
                flush=True,
            )
        assert json.loads((a / "work/retry.json").read_bytes()) == dict(
            start, attempts=3, timeoutMs=2500
        )
        assert all(
            item["status"] == "closed" for item in worker("session_list")["sessions"]
        )
        assert all(
            event["session_id"]
            in ({sid, peer} if line["workspace"] == "a" else {unrelated})
            for line in seen
            for event in line["page"].get("events", [])
        )
        with contextlib.closing(sqlite3.connect(a / "data/sessions.sqlite3")) as db:
            assert db.execute("select count(*) from turns").fetchone()[0] == 3
            patch, sha = db.execute(
                "select body,sha256 from artifacts where kind='patch' and turn_id=?",
                (tid,),
            ).fetchone()
            assert hashlib.sha256(patch.encode()).hexdigest() == sha
            receipt = db.execute(
                "select body from artifacts where kind='turn_receipt' and turn_id=?",
                (tid,),
            ).fetchone()[0]
            assert (
                hashlib.sha256(receipt.encode()).hexdigest()
                == rows[1]["receipt_sha256"]
            )
            assert any(
                item["sha256"] == sha for item in json.loads(receipt)["artifacts"]
            )
        print(
            "PASS two sessions, three turns, independent edit, patch, receipt, marker and recall",
            flush=True,
        )

    with serve(a) as (worker, _):
        assert (
            worker("session_open", request_id="trial", profile="development")[
                "session_id"
            ]
            == sid
        )
        history = worker(
            "session_history", session_ids=[peer, sid], include_answers=True
        )["turns"]
        assert history == rows
        assert (
            worker("turn_read", session_id=sid, request_id="fix", view="status")[
                "turn_id"
            ]
            == tid
        )
        print(
            "PASS new listener, same sessions, original request IDs and identical verified history",
            flush=True,
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model-env", type=Path, required=True)
    parser.add_argument(
        "--worker-login",
        action="store_true",
        help="let the coding CLI use its own login, preferences and transcript storage",
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--ask", action="store_true")
    mode.add_argument("--allow-test-diff", action="store_true")
    args = parser.parse_args()
    os.umask(0o077)
    file = args.model_env.resolve(strict=True)
    executable = shutil.which("claude")
    if not __debug__ or not executable or file.stat().st_mode & 0o077:
        parser.error("Require Python assertions, Claude Code and a private setup file")
    print(
        "Daemon",
        subprocess.check_output([BINARY, "--version"], env=ENV, text=True).strip(),
        flush=True,
    )
    with tempfile.TemporaryDirectory() as tmpdir:
        run(Path(tmpdir).resolve(), file, executable, args.ask, args.worker_login)
