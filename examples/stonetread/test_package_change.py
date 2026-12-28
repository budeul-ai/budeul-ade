"""A clean candidate, changed evidence and a commit with an extra file."""

import hashlib
import json
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

from package_change import package
from verify_workspaces import validate_handoff


class Candidate(unittest.TestCase):
    def test_only_the_verified_tree_can_be_handed_off(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            repo = root / "source"
            repo.mkdir()

            def git(*args):
                return subprocess.check_output(
                    [
                        "git",
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@example.invalid",
                        "-c",
                        "commit.gpgSign=false",
                        "-c",
                        "core.hooksPath=/dev/null",
                        *args,
                    ],
                    env={"HOME": folder, "PATH": os.environ["PATH"]},
                    cwd=repo,
                )

            git("init", "-q", "-b", "main")
            (repo / "src").mkdir()
            (repo / "outside.txt").write_text("unchanged\n")
            source = repo / "src/change.txt"
            source.write_text("before\n")
            git("add", "src/change.txt", "outside.txt")
            git("commit", "-qm", "Base")
            base = git("rev-parse", "HEAD").decode().strip()
            source.write_text("after\n")
            patch = git("diff")
            git("commit", "-qam", "Approved change")
            candidate = git("rev-parse", "HEAD").decode().strip()
            (repo / "extra").write_text("unrelated\n")
            git("add", "extra")
            index = git("write-tree")
            report = {
                "completed": True,
                "assignment_id": "a" * 64,
                "turn_id": "edit",
                "verification": {
                    "base_revision": base,
                    "initial_sha256": "b" * 64,
                    "before_sha256": "b" * 64,
                    "after_sha256": "c" * 64,
                    "patch_sha256": hashlib.sha256(patch).hexdigest(),
                    "receipt_sha256": "d" * 64,
                },
            }
            out = root / "bundle"
            manifest = package(repo, base, candidate, report, patch, out)
            self.assertEqual(manifest, json.loads((out / "handoff.json").read_bytes()))
            self.assertEqual(manifest["revision"], candidate)
            plan = {"revision": candidate, "snapshot_sha256": "c" * 64}
            validate_handoff(plan, report, manifest)
            for field in manifest:
                with self.subTest(field=field), self.assertRaises(ValueError):
                    validate_handoff(plan, report, {**manifest, field: "other"})
            self.assertEqual(
                manifest["archive_sha256"],
                hashlib.sha256((out / "source.tar").read_bytes()).hexdigest(),
            )
            with tarfile.open(out / "source.tar") as tar:
                self.assertEqual(
                    tar.getnames(), ["outside.txt", "src", "src/change.txt"]
                )
                self.assertEqual(tar.extractfile("src/change.txt").read(), b"after\n")
            with self.assertRaisesRegex(ValueError, "root"):
                package(repo / "src", base, candidate, report, patch, root / "partial")
            self.assertFalse((root / "partial").exists())
            attributes = repo / ".git/info/attributes"
            attributes.parent.mkdir(parents=True, exist_ok=True)
            attributes.write_text("outside.txt export-ignore\n")
            with self.assertRaisesRegex(ValueError, "incomplete"):
                package(repo, base, candidate, report, patch, root / "omitted")
            self.assertFalse((root / "omitted").exists())
            attributes.write_text("")
            self.assertEqual(git("write-tree"), index)
            with self.assertRaises(ValueError):
                package(repo, base, candidate, report, patch + b"changed", root / "bad")
            git("commit", "--amend", "-qm", "Contains an unrelated change")
            extra = git("rev-parse", "HEAD").decode().strip()
            with self.assertRaisesRegex(ValueError, "outside"):
                package(repo, base, extra, report, patch, root / "extra")
            self.assertFalse((root / "extra").exists())


if __name__ == "__main__":
    unittest.main()
