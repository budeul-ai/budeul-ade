#!/usr/bin/env python3
"""Export the single commit that reproduces a verified ADE edit from a pinned base."""

import argparse
import hashlib
import json
import os
import subprocess
import tarfile
import tempfile
from pathlib import Path

from verify_workspaces import digest, revision


def verify_archive(archive, listing):
    """Reject partial or transformed exports before creating a handoff."""
    expected = {}
    for entry in listing.rstrip("\0").split("\0"):
        info, path = entry.split("\t", 1)
        mode, kind, oid = info.split()
        if kind != "blob" or mode not in ("100644", "100755"):
            raise ValueError("this build example needs a tree of regular files")
        expected[path] = (mode, oid)
    with tarfile.open(archive, "r:") as bundle:
        for item in bundle:
            if item.isdir():
                continue
            if not item.isfile() or item.name not in expected:
                raise ValueError("unexpected archive entry")
            mode, oid = expected.pop(item.name)
            # Git hashes the type and size header along with each blob.
            blob = hashlib.new("sha1" if len(oid) == 40 else "sha256")
            blob.update(f"blob {item.size}\0".encode())
            with bundle.extractfile(item) as content:
                for block in iter(lambda: content.read(1024 * 1024), b""):
                    blob.update(block)
            if blob.hexdigest() != oid or bool(item.mode & 0o111) != (mode == "100755"):
                raise ValueError("exported file differs from the candidate")
    if expected:
        raise ValueError("incomplete source archive")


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

        if git("rev-parse", "--show-prefix"):
            raise ValueError("select the repository root")
        if git("rev-list", "--parents", "-1", head).split() != [head, base]:
            raise ValueError("candidate must be one commit directly on the pinned base")
        git("read-tree", base)
        git("apply", "--cached", "--whitespace=nowarn", "-", data=patch)
        tree = git("write-tree")
        if tree != git("rev-parse", head + "^{tree}"):
            raise ValueError("candidate contains changes outside the approved patch")
        archive = (output / "source.tar").resolve()
        with tempfile.TemporaryDirectory(dir=archive.parent.parent) as temp:
            candidate = Path(temp) / "source.tar"
            git("archive", "--format=tar", "--output=" + str(candidate), head)
            verify_archive(candidate, git("ls-tree", "-rz", "--full-tree", head))
            output.mkdir(mode=0o700)
            candidate.rename(archive)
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
        tarfile.TarError,
        subprocess.SubprocessError,
    ) as error:
        parser.error(f"cannot verify or package this change ({type(error).__name__})")
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    main()
