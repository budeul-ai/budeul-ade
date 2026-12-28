#!/usr/bin/env python3
"""Export the single commit that reproduces a verified ADE edit from a pinned base."""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path

from verify_workspaces import digest, revision


def package(repo, base, head, report, patch, output):
    proof = report["verification"]
    if (
        not revision(base)
        or not revision(head)
        or report["completed"] is not True
        or not digest(report["assignment_id"])
        or not report["turn_id"]
        or not digest(proof["receipt_sha256"])
        or proof["base_revision"] != base
        or proof["patch_sha256"] != hashlib.sha256(patch).hexdigest()
        or not digest(proof["before_sha256"])
        or proof["initial_sha256"] != proof["before_sha256"]
        or not digest(proof["after_sha256"])
        or proof["before_sha256"] == proof["after_sha256"]
    ):
        raise ValueError("expected a verified single edit of the pinned base")
    # Compare the whole candidate tree using a disposable index. Never change
    # the operator's working tree or stage a file in their index.
    with tempfile.TemporaryDirectory() as folder:
        env = dict(
            os.environ,
            GIT_INDEX_FILE=str(Path(folder) / "index"),
            GIT_NO_REPLACE_OBJECTS="1",
        )

        def git(*args, data=None):
            return (
                subprocess.check_output(
                    ["git", "-c", "core.hooksPath=/dev/null", *args],
                    env=env,
                    input=data,
                    cwd=repo,
                )
                .decode()
                .strip()
            )

        if git("rev-list", "--parents", "-1", head).split() != [head, base]:
            raise ValueError("candidate must be one commit directly on the pinned base")
        git("read-tree", base)
        git("apply", "--cached", "--whitespace=nowarn", "-", data=patch)
        tree = git("write-tree")
        if tree != git("rev-parse", head + "^{tree}"):
            raise ValueError("candidate contains changes outside the approved patch")
        output.mkdir(mode=0o700)
        archive = (output / "source.tar").resolve()
        git("archive", "--format=tar", "--output=" + str(archive), head)
    checksum = hashlib.sha256()
    with archive.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            checksum.update(block)
    manifest = {
        "assignment_id": report["assignment_id"],
        "turn_id": report["turn_id"],
        "base_revision": base,
        "revision": head,
        "tree": tree,
        "archive_sha256": checksum.hexdigest(),
        "snapshot_sha256": proof["after_sha256"],
        "patch_sha256": proof["patch_sha256"],
        "receipt_sha256": proof["receipt_sha256"],
    }
    (output / "handoff.json").write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", help="pinned full source commit ID")
    parser.add_argument("candidate", help="full commit ID after applying the patch")
    parser.add_argument("report", type=Path, help="verified StoneTread edit report")
    parser.add_argument("patch", type=Path, help="approved patch from the same turn")
    parser.add_argument("output", type=Path, help="new private directory")
    parser.add_argument(
        "--repo", type=Path, default=Path.cwd(), help="trusted repository root"
    )
    args = parser.parse_args()
    os.umask(0o077)
    try:
        manifest = package(
            args.repo,
            args.base,
            args.candidate,
            json.loads(args.report.read_bytes()),
            args.patch.read_bytes(),
            args.output,
        )
    except (
        OSError,
        ValueError,
        TypeError,
        KeyError,
        subprocess.SubprocessError,
    ) as error:
        parser.error(f"cannot verify or package this change ({type(error).__name__})")
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    main()
