#!/usr/bin/env python3
"""Run real StoneTread checks against one approved snapshot on independent VMs."""

import argparse
import json
import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def digest(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value) is not None


def revision(value):
    return (
        isinstance(value, str)
        and re.fullmatch("[a-f0-9]{40}|[a-f0-9]{64}", value) is not None
    )


def validate(plan, author=None):
    required = {"snapshot_sha256", "request_id", "workspaces"}
    if set(plan) not in (required, required | {"revision"}):
        raise ValueError("expected a snapshot, a request ID and a workspace list")
    if "revision" in plan and not revision(plan["revision"]):
        raise ValueError("pin the complete candidate revision")
    if not digest(plan["snapshot_sha256"]) or not re.fullmatch(
        "[a-zA-Z0-9_-]{1,96}", plan["request_id"]
    ):
        raise ValueError("invalid snapshot or request ID")
    jobs = plan["workspaces"]
    minimum = 1 if author is not None else 2
    if not isinstance(jobs, list) or not minimum <= len(jobs) <= 16:
        raise ValueError(f"supply {minimum} to 16 independent check workspaces")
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
    for key in ("name", "port", "assignment_id", "token_file"):
        if len({job[key] for job in jobs}) != len(jobs):
            raise ValueError(f"duplicate {key}")

    if author is not None:
        proof = author["verification"]
        if (
            "revision" not in plan
            or author["completed"] is not True
            or not digest(author["assignment_id"])
            or any(job["assignment_id"] == author["assignment_id"] for job in jobs)
            or not author["session_id"]
            or not author["turn_id"]
            or not revision(proof["base_revision"])
            or proof["base_revision"] == plan["revision"]
            or not digest(proof["receipt_sha256"])
            or not digest(proof["patch_sha256"])
            or not digest(proof["initial_sha256"])
            or proof["initial_sha256"] != proof["before_sha256"]
            or proof["before_sha256"] == proof["after_sha256"]
            or proof["after_sha256"] != plan["snapshot_sha256"]
        ):
            raise ValueError("expected a verified edit on a separate base assignment")


def validate_handoff(plan, author, handoff):
    proof = author["verification"]
    if (
        handoff["assignment_id"] != author["assignment_id"]
        or handoff["turn_id"] != author["turn_id"]
        or handoff["revision"] != plan["revision"]
        or handoff["snapshot_sha256"] != plan["snapshot_sha256"]
        or not digest(handoff["archive_sha256"])
        or not revision(handoff["tree"])
        or any(
            handoff[k] != proof[k]
            for k in ("receipt_sha256", "patch_sha256", "base_revision")
        )
    ):
        raise ValueError("the handoff must match the edit, candidate and check plan")


def verified_check(result, request, revision_pin):
    proof = result["verification"]
    return (
        result["completed"] is True
        and result["assignment_id"] == request["assignment_id"]
        and result["request_id"] == request["request_id"]
        and result["turn_id"] is None
        and result["check_id"]
        and result["session_id"]
        and proof["target"] == request["check"]
        and proof["snapshot_sha256"] == request["verify_snapshot"]
        and (revision_pin is None or proof["base_revision"] == revision_pin)
        and digest(proof["receipt_sha256"])
        and digest(proof["tests_sha256"])
    )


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
        for key in (
            "HOME",
            "LANG",
            "PATH",
            "SHELL",
            "TMPDIR",
            "USER",
            "ADE_LIVE_CLAUDE",
            "ADE_OBSERVATION",
        )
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
        if verified_check(result, request, plan.get("revision")):
            return dict(
                row,
                verified=True,
                session_id=result["session_id"],
                check_id=result["check_id"],
                tests_sha256=proof["tests_sha256"],
                receipt_sha256=proof["receipt_sha256"],
            )
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        # The operation may already have committed. Keep its recovery trace.
        pass
    return dict(row, verified=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("results", type=Path, help="a new private output directory")
    parser.add_argument(
        "--author", type=Path, help="verified StoneTread edit report from a separate VM"
    )
    parser.add_argument(
        "--handoff", type=Path, help="manifest from package_change.py for this edit"
    )
    args = parser.parse_args()
    if bool(args.author) != bool(args.handoff):
        parser.error("use --author and --handoff together")
    os.umask(0o077)
    controller = Path(__file__).resolve().parent / "target/debug/examples/ade-stonetread-dev"
    cli = Path(os.environ.get("ADE_LIVE_CLAUDE", ""))
    if not controller.is_file() or not cli.is_absolute() or not cli.is_file():
        parser.error(
            "build --features claude-planner --example ade-stonetread-dev and set ADE_LIVE_CLAUDE to an absolute path"
        )
    try:
        plan = json.loads(args.plan.read_bytes())
        author = json.loads(args.author.read_bytes()) if args.author else None
        if args.author and not isinstance(author, dict):
            raise ValueError("invalid author report")
        validate(plan, author)
        if author is not None:
            handoff = json.loads(args.handoff.read_bytes())
            validate_handoff(plan, author, handoff)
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
    summary = {
        "verified": verified,
        "snapshot_sha256": plan["snapshot_sha256"],
        "checks": checks,
    }
    if "revision" in plan:
        summary["revision"] = plan["revision"]
    if author is not None:
        summary["archive_sha256"] = handoff["archive_sha256"]
        summary["tree"] = handoff["tree"]
        summary["author"] = {
            "assignment_id": author["assignment_id"],
            "turn_id": author["turn_id"],
            "base_revision": author["verification"]["base_revision"],
            "patch_sha256": author["verification"]["patch_sha256"],
            "receipt_sha256": author["verification"]["receipt_sha256"],
        }
    data = json.dumps(summary, indent=2) + "\n"
    (args.results / "summary.json").write_text(data)
    print(data, end="")
    return 0 if verified else 1


if __name__ == "__main__":
    sys.exit(main())
