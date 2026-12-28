#!/usr/bin/env python3
"""Time two model-backed StoneTread observers of the same read-only coding turn."""

import argparse
import json
import os
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier, BrokenBarrierError

from verify_workspaces import digest


def request(checkpoint):
    if (
        checkpoint.get("observe_only") is not True
        or checkpoint.get("edit", False) is not False
        or "check" in checkpoint
        or "verify_snapshot" in checkpoint
        or not digest(checkpoint.get("assignment_id"))
        or not all(
            isinstance(checkpoint.get(k), str) and checkpoint[k].strip()
            for k in ("session_id", "request_id")
        )
    ):
        raise ValueError("use the recovery record of an active read-only coding turn")
    return {
        **{k: checkpoint[k] for k in ("assignment_id", "session_id", "request_id")},
        "observe_only": True,
        "goal": (
            "Observe the existing request. While active use turn_read view=status wait_ms=5000. "
            "Read the full answer and receipt. Summarize the verified result in two sentences."
        ),
    }


def measure(mode, controller, payload, folder, barrier):
    env = {
        k: os.environ[k]
        for k in (
            "HOME",
            "LANG",
            "PATH",
            "SHELL",
            "TMPDIR",
            "USER",
            "ADE_LIVE_CLAUDE",
            "ADE_PORT",
            "ADE_TOKEN_FILE",
        )
        if k in os.environ
    }
    env["ADE_OBSERVATION"] = mode
    with (
        (folder / f"{mode}.json").open("xb") as output,
        (folder / f"{mode}.log").open("xb") as trace,
    ):
        barrier.wait(timeout=15)
        start = time.monotonic_ns()
        subprocess.run(
            [controller, "--repository"],
            env=env,
            input=payload,
            stderr=trace,
            stdout=output,
            check=True,
            timeout=1900,
        )
        wall = time.monotonic_ns() - start
    return start, wall, json.loads((folder / f"{mode}.json").read_bytes())


def summarize(task, results):
    summary = {}
    reference = None
    for mode, (start, wall, result) in results.items():
        rows = result["observations"]
        steps = result["decisions"]
        proof = result["verification"]
        identity = (result["turn_id"], proof)
        if (
            result["completed"] is not True
            or any(
                result[k] != task[k]
                for k in ("assignment_id", "session_id", "request_id")
            )
            or not result["turn_id"]
            or result["check_id"] is not None
            or not digest(proof["receipt_sha256"])
            or not digest(proof["answer_sha256"])
            or (reference is not None and identity != reference)
            or len(steps) != result["model_calls"]
            or any(
                step["tool"]
                not in (
                    "workspace_capabilities",
                    "turn_read",
                    "artifact_read",
                    "report",
                )
                or step.get("rejected")
                for step in steps
            )
            or not any(row["mode"] == mode and row["active"] for row in rows)
            or any(
                row["fallback"] or row["mode"] not in (mode, "single") for row in rows
            )
        ):
            raise ValueError(
                "incomplete evidence, inactive turn or mixed observation modes"
            )
        reference = identity
        summary[mode] = {
            "wall_ms": round(wall / 1_000_000),
            "model_calls": result["model_calls"],
            "model_ms": sum(step["elapsed_ms"] for step in steps),
            "status_requests": sum(row["status_requests"] for row in rows),
            "status_ms": sum(row["elapsed_ms"] for row in rows),
            "connections": sum(row["connections"] for row in rows),
            "notifications": sum(row["notifications"] for row in rows),
            "probes": sum(row["probes"] for row in rows),
        }
        for step in steps:
            if step.get("status") == "succeeded" and "status_at_ms" in step:
                summary[mode]["terminal_ms"] = step["status_at_ms"]
                break
        for field in (
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ):
            usage = [step.get("usage", {}).get(field) for step in steps]
            if all(type(count) is int for count in usage):
                summary[mode][field] = sum(usage)
    summary["start_skew_ms"] = (
        abs(results["poll"][0] - results["events"][0]) / 1_000_000
    )
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recovery", type=Path)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    controller = Path(__file__).resolve().parent / "target/debug/examples/ade-stonetread-dev"
    if not controller.is_file():
        parser.error("build --features claude-planner --example ade-stonetread-dev first")
    try:
        task = request(json.loads(args.recovery.read_bytes()))
        args.results.mkdir(mode=0o700)
        payload = json.dumps(task).encode()
        barrier = Barrier(2)
        with ThreadPoolExecutor(max_workers=2) as pool:
            jobs = {
                mode: pool.submit(
                    measure, mode, controller, payload, args.results, barrier
                )
                for mode in ("poll", "events")
            }
            summary = summarize(
                task, {mode: job.result() for mode, job in jobs.items()}
            )
    except (
        OSError,
        ValueError,
        KeyError,
        AttributeError,
        TypeError,
        BrokenBarrierError,
        subprocess.SubprocessError,
    ) as err:
        parser.error(
            f"no valid comparison ({type(err).__name__}), inspect the private traces"
        )
    text = json.dumps(summary, indent=2) + "\n"
    (args.results / "summary.json").write_text(text)
    print(text, end="")


if __name__ == "__main__":
    main()
