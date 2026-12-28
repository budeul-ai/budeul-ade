#!/usr/bin/env python3
"""Run real StoneTread checks against one approved snapshot on independent VMs."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def digest(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value) is not None


def validate(plan):
    if set(plan) != {"snapshot_sha256", "request_id", "workspaces"}:
        raise ValueError("expected a snapshot, a request ID and a workspace list")
    if not digest(plan["snapshot_sha256"]) or not re.fullmatch(
        "[a-zA-Z0-9_-]{1,96}", plan["request_id"]
    ):
        raise ValueError("invalid snapshot or request ID")
    jobs = plan["workspaces"]
    if not isinstance(jobs, list) or not 2 <= len(jobs) <= 16:
        raise ValueError("supply 2 to 16 independent workspaces")
    for job in jobs:
        if set(job) != {"name", "port", "token_file", "assignment_id", "check"}:
            raise ValueError("unexpected workspace fields")
        if (
            not re.fullmatch("[a-z0-9][a-z0-9_-]{0,47}", job["name"])
            or not digest(job["assignment_id"])
            or type(job["port"]) is not int
            or not 1 <= job["port"] <= 65535
            or not re.fullmatch("ade-test-[a-zA-Z0-9-]{1,55}", job["check"])
            or not Path(job["token_file"]).is_absolute()
        ):
            raise ValueError("invalid workspace")
    for key in ("name", "port", "assignment_id"):
        if len({job[key] for job in jobs}) != len(jobs):
            raise ValueError(f"duplicate {key}")


def verify(job, plan, folder, controller):
    name = job["name"]
    request = {
        "assignment_id": job["assignment_id"],
        "request_id": plan["request_id"],
        "verify_snapshot": plan["snapshot_sha256"],
        "check": job["check"],
        "goal": "Verify the named check and summarize only results in its captured log.",
    }
    env = {
        key: os.environ[key]
        for key in ("HOME", "LANG", "PATH", "SHELL", "TMPDIR", "USER", "ADE_LIVE_CLAUDE")
        if key in os.environ
    }
    env.update(ADE_PORT=str(job["port"]), ADE_TOKEN_FILE=job["token_file"])
    report = folder / f"{name}.json"
    row = {"name": name, "assignment_id": job["assignment_id"], "check": job["check"]}
    try:
        with report.open("xb") as output, (folder / f"{name}.log").open("xb") as trace:
            subprocess.run(
                [controller, "--repository"],
                input=json.dumps(request).encode(),
                env=env,
                stdout=output,
                stderr=trace,
                timeout=1900,
                check=True,
            )
        result = json.loads(report.read_bytes())
        proof = result["verification"]
        if (
            result["completed"] is True
            and result["assignment_id"] == request["assignment_id"]
            and result["request_id"] == request["request_id"]
            and result["turn_id"] is None
            and result["check_id"]
            and result["session_id"]
            and proof["snapshot_sha256"] == request["verify_snapshot"]
            and digest(proof["tests_sha256"])
        ):
            return dict(
                row,
                verified=True,
                session_id=result["session_id"],
                check_id=result["check_id"],
                tests_sha256=proof["tests_sha256"],
            )
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        # The operation may already have committed. Keep its recovery trace.
        pass
    return dict(row, verified=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("results", type=Path, help="a new private output directory")
    args = parser.parse_args()
    os.umask(0o077)
    controller = Path(__file__).resolve().parent / "target/debug/ade-stonetread"
    cli = Path(os.environ.get("ADE_LIVE_CLAUDE", ""))
    if not controller.is_file() or not cli.is_absolute() or not cli.is_file():
        parser.error("build with claude-planner and set ADE_LIVE_CLAUDE to an absolute path")
    try:
        plan = json.loads(args.plan.read_bytes())
        validate(plan)
    except (TypeError, KeyError, ValueError, OSError) as error:
        parser.error(f"invalid plan ({type(error).__name__})")
    args.results.mkdir(mode=0o700)
    # A workspace named "summary" must keep its own controller result.
    reports = args.results / "workspaces"
    reports.mkdir(mode=0o700)
    with ThreadPoolExecutor(max_workers=4) as pool:
        jobs = [
            pool.submit(verify, job, plan, reports, controller)
            for job in plan["workspaces"]
        ]
        checks = [job.result() for job in jobs]
    verified = all(row["verified"] for row in checks)
    summary = {"verified": verified, "snapshot_sha256": plan["snapshot_sha256"], "checks": checks}
    data = json.dumps(summary, indent=2) + "\n"
    (args.results / "summary.json").write_text(data)
    print(data, end="")
    return 0 if verified else 1


if __name__ == "__main__":
    sys.exit(main())
