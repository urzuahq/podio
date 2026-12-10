"""Prove the nightly replay with the stand-in engine: logs move into the waiting day, the store is snapshotted, cases
already in the snapshot are dropped, and a diverging engine fails the night."""
import contextlib
import io
import json
import shlex
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import shadow_nightly  # noqa: E402
from test_conformance import make_store  # noqa: E402
from test_replay import ENGINE, case  # noqa: E402


class Nightly(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = Path(self.tmp.name)
        self.engine = self.t / "engine.py"
        self.engine.write_text(ENGINE)
        self.store = self.t / "state" / "x" / "state.db"
        self.store.parent.mkdir(parents=True)
        make_store(self.store)
        db = sqlite3.connect(self.store)
        db.executemany("INSERT INTO events (id, ts, actor, kind, key, payload) VALUES (?, 't', 'central', 'k', NULL, '{}')",
                       [(i,) for i in range(1, 6)])
        db.commit()
        db.close()
        self.record = self.t / "rec"
        self.record.mkdir()
        self.out = self.t / "shadow"

    def tearDown(self):
        self.tmp.cleanup()

    def log(self, cases):
        (self.record / "x.jsonl").write_text("".join(json.dumps(c) + "\n" for c in cases))

    def night(self, b_env=""):
        eng = f"{shlex.quote(sys.executable)} -I {shlex.quote(str(self.engine))}"
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = shadow_nightly.main(["--record", str(self.record), "--out", str(self.out),
                                        "--state-root", str(self.t / "state"), "--place", "store.db", "--scope", "x",
                                        "--a", eng, "--b", f"env {b_env} {eng}" if b_env else eng])
        return code, json.loads(buf.getvalue())

    def days(self):
        return sorted(d for d in (self.out / "nightly" / "x").iterdir() if d.is_dir())

    def test_first_night_snapshots_and_sets_the_log_aside(self):
        self.log([case(["who"], before=5, after=5)])
        code, result = self.night()
        self.assertEqual(code, 0)
        self.assertIsNone(result["scopes"][0]["day"])
        self.assertFalse((self.record / "x.jsonl").exists())
        self.assertEqual(len(list((self.out / "nightly" / "x").glob("unpaired-*.jsonl"))), 1)
        [day] = self.days()
        self.assertEqual(json.loads((day / "start.json").read_text())["version"], 5)
        self.assertTrue((day / "start.db").exists())

    def test_second_night_replays_the_day_and_drops_cases_in_the_snapshot(self):
        self.night()
        self.log([case(["add", "early"], before=3, after=4), case(["add", "one"], before=5, after=6),
                  case(["who"], before=6, after=6)])
        code, result = self.night()
        self.assertEqual(code, 0, result)
        s = result["scopes"][0]
        self.assertEqual((s["ok"], s["cases"], s["dropped_before_snapshot"]), (True, 2, 1))
        self.assertEqual(s["kinds"], {"write": 1, "read": 1})
        first, second = self.days()
        self.assertTrue((first / "report.json").exists())
        self.assertEqual(json.loads((first / "summary.json").read_text())["cases"], 2)
        self.assertFalse((second / "summary.json").exists(), "the new day waits for tomorrow's log")
        self.assertEqual(shadow_nightly.waiting_day(self.out / "nightly" / "x"), second)

    def test_a_diverging_write_fails_the_night(self):
        self.night()
        self.log([case(["add", "one"], before=5, after=6)])
        code, result = self.night(b_env="ALTER=doc")
        self.assertEqual(code, 1)
        s = result["scopes"][0]
        self.assertFalse(s["ok"])
        self.assertGreater(s["diffs"], 0)
        self.assertEqual(s["mismatched_cases"], [], "stdout matched; the store didn't")
        self.assertIn("store:records:todos/5", s["diff_places"])

    def test_a_quiet_day_is_ok(self):
        self.night()
        code, result = self.night()
        self.assertEqual((code, result["scopes"][0]["cases"]), (0, 0))

    def test_missing_state_root_is_a_setup_error(self):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = shadow_nightly.main(["--record", str(self.record), "--out", str(self.out),
                                        "--state-root", str(self.t / "nope"), "--a", "x", "--b", "y"])
        self.assertEqual(code, 2)


if __name__ == "__main__":
    unittest.main()
