"""Exercise local plan admission, without a provider or active MCP server."""

import unittest

from verify_workspaces import validate, verified_check


def plan():
    return {
        "snapshot_sha256": "a" * 64,
        "request_id": "ci-41",
        "workspaces": [
            {
                "name": name,
                "port": 18000 + index,
                "assignment_id": str(index) * 64,
                "token_file": f"/example/{name}.token",
                "check": "ade-test-unit",
            }
            for index, name in enumerate(("arm", "x86"), start=1)
        ],
    }


class Plans(unittest.TestCase):
    def test_independent_assignments(self):
        validate(plan())

    def test_duplicate_assignments_endpoints_names_or_credentials(self):
        for field in ("name", "port", "assignment_id", "token_file"):
            with self.subTest(field=field):
                data = plan()
                jobs = data["workspaces"]
                jobs[1][field] = jobs[0][field]
                with self.assertRaises(ValueError):
                    validate(data)

    def test_edited_snapshot_requires_a_distinct_assignment(self):
        job = plan()
        job["revision"] = "f" * 40
        job["workspaces"].pop()
        with self.assertRaises(ValueError):
            validate(job)
        proof = {
            "base_revision": "b" * 40,
            "initial_sha256": "c" * 64,
            "before_sha256": "c" * 64,
            "after_sha256": job["snapshot_sha256"],
            "patch_sha256": "d" * 64,
            "receipt_sha256": "e" * 64,
        }
        author = {
            "completed": True,
            "session_id": "s",
            "turn_id": "t",
            "assignment_id": "9" * 64,
            "verification": proof,
        }
        validate(job, author)
        for key, value in (
            ("initial_sha256", "1" * 64),
            ("before_sha256", "2" * 64),
            ("after_sha256", "0" * 64),
            ("patch_sha256", ""),
            ("receipt_sha256", None),
            ("base_revision", job["revision"]),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                validate(job, dict(author, verification={**proof, key: value}))
        with self.assertRaises(ValueError):
            validate(job, dict(author, completed=False))
        with self.assertRaises(ValueError):
            validate(
                job, dict(author, assignment_id=job["workspaces"][0]["assignment_id"])
            )

    def test_every_report_must_match_the_intended_build(self):
        request = {
            "assignment_id": "b" * 64,
            "request_id": "run",
            "verify_snapshot": "a" * 64,
            "check": "ade-test-unit",
        }
        revision = "f" * 40
        proof = {
            "base_revision": revision,
            "target": request["check"],
            "snapshot_sha256": request["verify_snapshot"],
            "receipt_sha256": "d" * 64,
            "tests_sha256": "c" * 64,
        }
        result = {
            "completed": True,
            "assignment_id": request["assignment_id"],
            "request_id": "run",
            "session_id": "s",
            "turn_id": None,
            "check_id": "t",
            "verification": proof,
        }
        self.assertTrue(verified_check(result, request, revision))
        for key in proof:
            wrong = {**proof, key: "mismatch"}
            self.assertFalse(
                verified_check(dict(result, verification=wrong), request, revision)
            )
        for key, value in (
            ("completed", False),
            ("assignment_id", "a" * 64),
            ("request_id", "other"),
            ("turn_id", "unexpected"),
            ("check_id", None),
        ):
            self.assertFalse(verified_check({**result, key: value}, request, revision))

    def test_invalid_inputs_fail_before_any_dispatch(self):
        for field, value in (
            ("name", "../logs"),
            ("port", True),
            ("port", 65536),
            ("check", "unrestricted"),
            ("check", "ade-test-"),
            ("token_file", "relative"),
            ("assignment_id", "x" * 64),
            ("edit", True),
        ):
            with self.subTest(field=field):
                data = plan()
                data["workspaces"][1][field] = value
                with self.assertRaises(ValueError):
                    validate(data)
        for field, value in (
            ("request_id", ""),
            ("snapshot_sha256", ""),
            ("workspaces", []),
        ):
            with self.assertRaises(ValueError):
                validate({**plan(), field: value})


if __name__ == "__main__":
    unittest.main()
