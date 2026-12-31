import json
import re
import unittest
from pathlib import Path

from compare_memory import query_matches
from measure_memory import CASES, PROFILES, full_read, measure


class BaselineTests(unittest.TestCase):
    def test_profiles(self):
        for profile in PROFILES:
            result = measure(profile, full_read)
            self.assertEqual(len(result["cases"]), 12)
            self.assertTrue(all(c["correct"] and c["tokens"] is None for c in result["cases"]))
        self.assertEqual(len({case[0] for case in CASES}), 12)

    def test_incomplete_response(self):
        report = measure("solo", lambda *_: (["missing", "missing"], 14))
        self.assertFalse(report["cases"][0]["correct"])
        self.assertEqual(report["cases"][0]["repeatedBytes"], 7)

    def test_cold_miss_survives_warm_success(self):
        def reader(docs, key, iteration):
            if iteration == 0 and key == "TEST-4":
                return ["continuity/CHANGELOG.md\n## TEST-4\nverification pending"], 0
            return full_read(docs, key, iteration)

        report = measure("solo", reader)
        self.assertEqual(report["corpusVersion"], 2)
        self.assertEqual([c["case"] for c in report["cases"] if not c["correct"]], ["TEST-4"])

    def test_query_requires_same_item_source_and_heading(self):
        path = "continuity/CHANGELOG.md"
        fact = "verification failed: timeout"
        items = [{"path": f".voktty/{path}", "text": f"## TEST-4\nverification pending\n## OTHER\n{fact}"},
                 {"path": f"other/{path}", "text": f"## TEST-4\n{fact}"}]

        def matches():
            reply = json.dumps({"result": {"items": items}})
            return query_matches([reply], "TEST-4", path, fact, external=False)

        self.assertFalse(matches())
        items[1]["path"] = f".voktty/{path}"
        self.assertTrue(matches())

    def test_preservation_limits(self):
        root = Path(__file__).resolve().parents[2]
        for path in ["src-tauri/crates/voktty-workspace-kit/src/preservation.rs",
                     "src/modules/workspace-kit/lib/preservation.ts"]:
            source = (root / path).read_text(encoding="utf-8")
            for name, limit in [("FILES", "2048"), ("BYTES", "16*1024*1024")]:
                value = re.search(rf"MAX_PRESERVATION_{name}[^=]*=([^;]+);", source)[1]
                self.assertEqual("".join(value.split()), limit)
        self.assertIn("2,048-observation and 16 MiB", (root /
            "src-tauri/crates/voktty-workspace-kit/CHECK.md").read_text(encoding="utf-8"))
