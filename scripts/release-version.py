#!/usr/bin/env python3
"""Reject mismatched daemon, app and tag versions before spending a build."""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def version(directory):
    result = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--no-deps"], cwd=directory
    )
    (package,) = json.loads(result)["packages"]
    return package["version"]


expected = version(ROOT)
desktop = ROOT / "desktop"
if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", expected):
    raise SystemExit("Expected a stable x.y.z version")
if (
    version(desktop) != expected
    or json.loads((desktop / "tauri.conf.json").read_text())["version"] != expected
):
    raise SystemExit("Daemon, desktop and Tauri versions must match")
if len(sys.argv) > 1 and sys.argv[1:] != [f"v{expected}"]:
    raise SystemExit("Release tag must equal v followed by the package version")
print(expected)
