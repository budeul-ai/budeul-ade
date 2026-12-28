"""Exercise local plan admission, without a provider or active MCP server."""

import unittest

from verify_workspaces import validate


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

    def test_duplicate_assignments_endpoints_or_names(self):
        for field in ("name", "port", "assignment_id"):
            with self.subTest(field=field):
                data = plan()
                jobs = data["workspaces"]
                jobs[1][field] = jobs[0][field]
                with self.assertRaises(ValueError):
                    validate(data)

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
        for field, value in (("request_id", ""), ("snapshot_sha256", ""), ("workspaces", [])):
            with self.assertRaises(ValueError):
                validate({**plan(), field: value})


if __name__ == "__main__":
    unittest.main()
