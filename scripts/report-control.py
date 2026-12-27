#!/usr/bin/env python3
"""Print comparative Markdown tables from a completed benchmark-control.py JSONL file."""

import argparse
import json
import math
import statistics
from collections import Counter, defaultdict
from pathlib import Path

OPERATIONS = (
    "unchanged",
    "refresh",
    "progress",
    "verified_reuse",
    "all_turns",
    "approval_respond",
    "turn_cancel",
)
VARIANTS = ("reference", "full", "selection")


def stat(entries, metric, percentile):
    values = sorted(row[metric] for row in entries)
    if percentile:
        return values[math.ceil(len(values) * 0.95) - 1]
    return statistics.median(values)


def delta(before, number):
    return f"{(number / before - 1):+.2%}" if before else "—"


def table(group, metric, percentile):
    def show(number):
        if metric == "ms":
            return f"{number:.3f}"
        return (
            f"{number:,.1f}" if not float(number).is_integer() else f"{int(number):,}"
        )

    print("| Operation | Reference | Full | Full Δ | Selection | Selection Δ |")
    print("| --- | ---: | ---: | ---: | ---: | ---: |")
    for operation in OPERATIONS:
        if metric != "ms" and operation in {"turn_cancel", "approval_respond"}:
            continue
        before, full, selection = (
            stat(group[operation, variant], metric, percentile) for variant in VARIANTS
        )
        print(
            f"| `{operation}` | {show(before)} | {show(full)} | {delta(before, full)} "
            f"| {show(selection)} | {delta(before, selection)} |"
        )
    print()


def render(path):
    workloads = defaultdict(lambda: defaultdict(list))
    with path.open() as raw:
        for line in raw:
            row = json.loads(line)
            workloads[row["workload"]][row["operation"], row["variant"]].append(row)
    if not workloads:
        raise ValueError("no benchmark records")
    for name, group in sorted(workloads.items(), reverse=True):
        if set(group) != {(op, variant) for op in OPERATIONS for variant in VARIANTS}:
            raise ValueError(f"{name} has missing or unknown measurements")
        reference = Counter(row["round"] for row in group["refresh", "reference"])
        if len(set(reference.values())) != 1 or any(
            Counter(row["round"] for row in entries) != reference
            for entries in group.values()
        ):
            raise ValueError(f"{name} sample counts differ by round or variant")
        print(f"## {name.title()} workload\n")
        print(
            f"Each cell uses {reference.total()} samples across {len(reference)} rounds. Both deltas use the reference for that row.\n"
        )
        for metric, percentile, label in [
            ("ms", False, "Median elapsed time in ms"),
            ("ms", True, "p95 elapsed time in ms"),
            ("sql", False, "Median SQL statements per operator request or traversal"),
            ("bytes", False, "Median JSON response bytes per request or traversal"),
        ]:
            print(f"### {label}\n")
            table(group, metric, percentile)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("raw", type=Path)
    render(parser.parse_args().raw)
