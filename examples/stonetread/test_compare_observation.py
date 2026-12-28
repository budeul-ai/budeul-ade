"""Guard the live comparison against mismatched turns and invalid timings."""

import unittest
from copy import deepcopy

from compare_observation import request, summarize


class Comparison(unittest.TestCase):
    def setUp(self):
        self.task = request(
            {
                "assignment_id": "a" * 64,
                "session_id": "s",
                "request_id": "r",
                "observe_only": True,
            }
        )
        self.results = {}
        for i, mode in enumerate(("poll", "events")):
            result = dict(
                **self.task,
                completed=True,
                turn_id="same",
                check_id=None,
                verification={"receipt_sha256": "c" * 64, "answer_sha256": "d" * 64},
                model_calls=1,
                decisions=[
                    {
                        "tool": "turn_read",
                        "elapsed_ms": 8,
                        "status": "succeeded",
                        "status_at_ms": 1510,
                    }
                ],
                observations=[
                    {
                        "mode": mode,
                        "fallback": False,
                        "active": True,
                        "status_requests": 4 - i,
                        "elapsed_ms": 1500,
                        "notifications": i,
                        "connections": i,
                        "probes": 0,
                    }
                ],
            )
            self.results[mode] = (i * 1000000, 1600000000, result)

    def test_observe_only_is_mandatory(self):
        for key, value in (
            ("observe_only", False),
            ("session_id", None),
            ("edit", True),
            ("check", "ade-test-unit"),
        ):
            with self.assertRaises(ValueError):
                request({**self.task, key: value})

    def test_measure_calls_and_mcp_reads_separately(self):
        output = summarize(self.task, self.results)
        self.assertEqual(output["start_skew_ms"], 1)
        self.assertEqual(output["events"]["model_calls"], 1)
        self.assertEqual(output["events"]["status_requests"], 3)
        self.assertEqual(output["poll"]["wall_ms"], 1600)
        self.assertEqual(output["events"]["terminal_ms"], 1510)
        self.assertEqual(output["events"]["connections"], 1)
        self.assertNotIn("input_tokens", output["poll"])

    def test_reject_different_evidence_and_fallbacks(self):
        for group, key, value in (
            ("", "turn_id", "other"),
            ("", "session_id", "other"),
            ("", "completed", False),
            ("verification", "receipt_sha256", "0" * 64),
            ("verification", "answer_sha256", "1" * 64),
            ("decisions", "tool", "turn_start"),
            ("observations", "mode", "poll"),
            ("observations", "active", False),
            ("observations", "fallback", True),
        ):
            results = deepcopy(self.results)
            row = results["events"][2]
            row = row[group] if group else row
            if isinstance(row, list):
                row = row[0]
            row[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                summarize(self.task, results)


if __name__ == "__main__":
    unittest.main()
