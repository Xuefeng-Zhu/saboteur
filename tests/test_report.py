import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "report.py"


class ReportTest(unittest.TestCase):
    def test_report_from_mixed_sessions(self):
        with TemporaryDirectory() as directory:
            results = Path(directory) / "results"
            results.mkdir()
            out = results / "report"
            fixtures = {
                "short-i2c-silent_corrupt-s42.json": {
                    "device": "virtio-i2c",
                    "driver": "I2C driver",
                    "kernel_alive": True,
                    "silent_corruptions": 5,
                    "hang": False,
                    "replay": "run <original>",
                    "guest_log": "results/guest-i2c-silent_corrupt-s42.log",
                    "events": "events-i2c-silent_corrupt-s42.jsonl",
                    "restart_ms_samples": [],
                    "recovered_benign_iter_ok": True,
                    "observation": "<script>alert(1)</script>",
                },
                "short-hang-s901.json": {
                    "driver_alive": True,
                    "workload_timed_out": True,
                },
                "short-i2c-silent_corrupt-s42-replay.json": {
                    "kernel_alive": False,
                    "silent_corruptions": 7,
                    "restart_ms_samples": [20],
                    "replay_command": "recorded replay",
                },
            }
            for name, data in fixtures.items():
                (results / name).write_text(json.dumps(data), encoding="utf-8")
            (results / "guest-i2c-silent_corrupt-s42.log").touch()
            (results / "events-i2c-silent_corrupt-s42.jsonl").touch()

            run = subprocess.run(
                [sys.executable, str(SCRIPT), "--results", str(results), "--out", str(out),
                 "--glob", "short-*.json", "--private"],
                check=True, capture_output=True, text=True,
            )
            report = json.loads((out / "report.json").read_text(encoding="utf-8"))
            html = (out / "index.html").read_text(encoding="utf-8")
            pub_out = out.parent / "public"
            subprocess.run(
                [sys.executable, str(SCRIPT), "--results", str(results), "--out", str(pub_out)],
                check=True, capture_output=True, text=True,
            )
            public = json.loads((pub_out / "report.json").read_text(encoding="utf-8"))
            public_html = (pub_out / "index.html").read_text(encoding="utf-8")

        # public mode: the devb-virtio (QNX-supplied) hang keeps only its category; third-party detail stays
        self.assertIsNotNone(public["redaction"])
        self.assertNotIn("hang-s901", public_html)
        self.assertIn("hang", [f["kind"] for f in public["findings"] if f["id"] == "redacted"])
        self.assertIn("i2c-silent_corrupt-s42", [c["id"] for c in public["cases"]])
        self.assertEqual(public["summary"]["hangs"], report["summary"]["hangs"])

        cases = {case["id"]: case for case in report["cases"]}
        i2c = cases["i2c-silent_corrupt-s42"]
        self.assertEqual(i2c["mutator"], "silent_corrupt")
        self.assertEqual(i2c["seed"], 42)
        self.assertEqual(i2c["driver"], "I2C driver")
        self.assertIsNone(i2c["crashed"])
        self.assertIs(i2c["hung"], False)
        self.assertIs(i2c["recovered"], True)
        self.assertEqual(i2c["replay"], "run <original>")
        self.assertFalse(i2c["replay_generated"])
        self.assertCountEqual(i2c["raw"], [
            "../guest-i2c-silent_corrupt-s42.log",
            "../events-i2c-silent_corrupt-s42.jsonl",
        ])

        blk = cases["hang-s901"]
        self.assertEqual(blk["device"], "virtio-blk")
        self.assertEqual(blk["driver"], "devb-virtio")
        self.assertIs(blk["crashed"], False)
        self.assertIs(blk["hung"], True)
        self.assertIsNone(blk["kernel_alive"])
        self.assertIsNone(blk["silent_corruptions"])
        self.assertEqual(blk["replay"], "scripts/short-run.sh hang 901")
        self.assertTrue(blk["replay_generated"])

        replay = cases["i2c-silent_corrupt-s42-replay"]
        self.assertEqual(replay["replay_of"], i2c["id"])
        self.assertEqual(replay["device"], "virtio-i2c")
        self.assertIsNone(replay["driver"])
        self.assertIsNone(replay["hung"])
        self.assertEqual(replay["replay"], "recorded replay")

        summary = report["summary"]
        self.assertEqual(json.loads(run.stdout), summary)
        self.assertEqual(summary["cases_run"], 2)
        self.assertEqual(summary["kernel_known"], 1)
        self.assertEqual(summary["kernel_survived_pct"], 100.0)
        self.assertEqual(summary["silent_corrupt_bytes_total"], 5)
        self.assertIsNone(summary["median_restart_ms"])
        self.assertEqual(summary["restart_samples"], 0)
        self.assertIsNone(report["by_device"]["virtio-blk"]["kernel_survived_pct"])
        self.assertIn((i2c["id"], "silent_corruption"),
                      {(item["id"], item["kind"]) for item in report["findings"]})
        self.assertIn('<a href="../guest-i2c-silent_corrupt-s42.log">', html)
        self.assertIn("<code>run &lt;original&gt;</code>", html)
        self.assertIn("not measured", html)
        self.assertIn("(suggested, not the original command)", html)
        self.assertIn("&lt;script&gt;alert(1)&lt;/script&gt;", html)


if __name__ == "__main__":
    unittest.main()


class LongRunFieldsTest(unittest.TestCase):
    def test_forced_restart_and_degraded(self):
        with TemporaryDirectory() as directory:
            results = Path(directory) / "results"; out = Path(directory) / "out"
            results.mkdir()
            cases = {
                "short-hang-s1.json": {"device": "virtio-blk", "driver": "devb-virtio", "mutator": "hang", "seed": 1,
                                        "hang": True, "driver_alive": True, "driver_downs": 0, "kernel_alive": True,
                                        "forced_restart_ms": 100, "recovered_benign_iter_ok": True},
                "short-irq_none-s2.json": {"device": "virtio-blk", "driver": "devb-virtio", "mutator": "irq_none", "seed": 2,
                                            "hang": False, "driver_alive": True, "driver_downs": 0, "kernel_alive": True,
                                            "forced_restart_ms": 300, "recovered_benign_iter_ok": True},
                "short-i2c-irq_storm-s3.json": {"device": "virtio-i2c", "driver": "Patchbay i2c-virtio", "mutator": "irq_storm",
                                                 "seed": 3, "hang": False, "driver_alive": True, "driver_downs": 0,
                                                 "kernel_alive": True, "degraded_after_recovery": True,
                                                 "recovered_benign_iter_ok": True},
            }
            for name, data in cases.items():
                (results / name).write_text(json.dumps(data), encoding="utf-8")
            subprocess.run([sys.executable, str(SCRIPT), "--results", str(results), "--out", str(out)],
                           check=True, capture_output=True, text=True)
            report = json.loads((out / "report.json").read_text(encoding="utf-8"))
        s = report["summary"]
        self.assertEqual(s["forced_restarts"], 2)
        self.assertEqual(s["median_forced_restart_ms"], 200)
        self.assertEqual(s["degraded_cases"], 1)
        self.assertEqual(s["recovered_pct"], 100.0)
        kinds = sorted(f["kind"] for f in report["findings"])
        self.assertIn("degraded_after_recovery", kinds)
        forced = [f for f in report["findings"] if f["kind"] == "needed_forced_restart"]
        self.assertEqual([(f["id"], f["count"]) for f in forced], [("redacted", 2)])
        self.assertEqual(len(report["cases"]), 1)  # devb-virtio fault rows removed in public mode
        # public mode hides the devb-virtio cases' mutator names
        self.assertNotIn("irq_none", json.dumps(report))
