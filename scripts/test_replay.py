"""Prove the replay harness with a stand-in engine: a recorded log runs through both engines and divergences are reported per case."""
import contextlib
import io
import json
import os
import shlex
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import conformance  # noqa: E402
import replay  # noqa: E402
from test_conformance import make_store  # noqa: E402

ENGINE = r'''
import json, os, sqlite3, subprocess, sys, time
alter = os.environ.get("ALTER", "")
cmd = sys.argv[1]
if cmd == "add":
    db = sqlite3.connect(os.path.join(os.environ["HOME"], "store.db"))
    now = time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime())
    seq = json.loads(db.execute("SELECT value FROM meta WHERE key='seq'").fetchone()[0]) + 1
    doc = {"id": seq, "title": sys.argv[2] + ("!" if alter == "doc" else ""), "since": now}
    db.execute("INSERT INTO records VALUES ('todos', ?, ?, ?)", (str(seq), seq, json.dumps(doc)))
    db.execute("UPDATE meta SET value=? WHERE key='seq'", (str(seq),))
    db.commit()
    print(json.dumps({"id": seq}))
elif cmd == "who":
    print(os.environ["PODIO_ACTOR"])
elif cmd == "notify":
    if alter != "quiet":
        subprocess.run(["t3", "thread", "send", "abc", "-"], input=sys.argv[2], text=True)
    print("sent")
elif cmd == "echo":
    print(sys.stdin.read())
'''


def case(argv, *, before=1, after=1, **extra):
    return {"v": 1, "ts": "2026-12-10T00:00:00+00:00", "scope": "x", "actor": None, "argv": argv, "stdin": "",
            "stdin_truncated": False, "exit": 0, "stdout": "", "stderr": "", "engine": "rust",
            "store_version_before": before, "store_version_after": after, **extra}


class Replay(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = Path(self.tmp.name)
        self.engine = t / "engine.py"
        self.engine.write_text(ENGINE)
        self.source = t / "source.db"
        make_store(self.source)
        self.log = t / "x.jsonl"
        self.write_log([case(["add", "one"], before=1, after=2),
                        case(["who"], actor="domain/web"),
                        case(["notify", "hello"]),
                        case(["echo"], stdin="piped")])

    def tearDown(self):
        self.tmp.cleanup()

    def write_log(self, cases):
        self.log.write_text("".join(json.dumps(c) + "\n" for c in cases))

    def run_replay(self, *extra, b_env=""):
        eng = f"{shlex.quote(sys.executable)} -I {shlex.quote(str(self.engine))}"
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = replay.main(["--log", str(self.log), "--source", str(self.source), "--place", "store.db",
                                "--a", eng, "--b", f"env {b_env} {eng}" if b_env else eng, *extra])
        return code, json.loads(buf.getvalue())

    def test_identical_engines_match_every_case(self):
        code, result = self.run_replay()
        self.assertEqual((code, result["ok"], result["diffs"], result["skipped"]), (0, True, [], []))
        self.assertEqual([c["kind"] for c in result["cases"]], ["write", "read", "read", "read"])
        self.assertTrue(all(c["match"] for c in result["cases"]))

    def test_actor_and_stdin_reach_the_engine(self):
        steps = [replay.to_step(c["entry"]) for c in replay.load_log(self.log)]
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp, "h").resolve()
            db = conformance.place(self.source, "store.db", home)
            replay.install_fakes(Path(tmp, "bin"))
            out = replay.run_cases([sys.executable, "-I", str(self.engine)], steps, home, "x",
                                   {"PATH": f"{tmp}/bin:{os.environ['PATH']}"}, 60, db)
        self.assertEqual(out[1]["stdout"], "domain/web\n")
        self.assertEqual(out[2]["calls"], [{"tool": "t3", "argv": ["thread", "send", "abc", "-"], "stdin": "hello"}])
        self.assertEqual(out[3]["stdout"], "piped\n")

    def test_a_delivery_only_one_engine_makes_is_a_diff(self):
        code, result = self.run_replay(b_env="ALTER=quiet")
        self.assertEqual(code, 1)
        diffs = [d for d in result["diffs"] if d["where"] == "step 3:calls"]
        self.assertEqual(len(diffs), 1)
        self.assertEqual(diffs[0]["case"], 3)
        self.assertEqual(diffs[0]["a"][0]["tool"], "t3")
        self.assertEqual(diffs[0]["b"], [])
        self.assertEqual([c["match"] for c in result["cases"]], [True, True, False, True])

    def test_a_diverging_write_shows_in_the_store(self):
        code, result = self.run_replay(b_env="ALTER=doc")
        self.assertEqual(code, 1)
        self.assertIn("store:records:todos/5", [d["where"] for d in result["diffs"]])
        self.assertFalse(result["ok"])

    def test_only_reads_skips_writes_and_leaves_the_source_alone(self):
        before = self.source.read_bytes()
        code, result = self.run_replay("--only-reads", b_env="ALTER=doc")
        self.assertEqual(code, 0)
        self.assertEqual([c["argv"][0] for c in result["cases"]], ["who", "notify", "echo"])
        self.assertEqual(self.source.read_bytes(), before)

    def test_a_truncated_stdin_is_skipped_and_fails_the_run(self):
        self.write_log([case(["echo"], stdin="abc", stdin_truncated=True), case(["who"])])
        code, result = self.run_replay()
        self.assertEqual(code, 1)
        self.assertEqual([s["case"] for s in result["skipped"]], [1])
        self.assertEqual([c["case"] for c in result["cases"]], [2])
        self.assertEqual(result["diffs"], [])

    def test_bad_input_is_a_setup_error(self):
        self.log.write_text("not json\n")
        self.assertEqual(self.run_replay()[0], 2)
        self.write_log([case(["who"], scope="x"), case(["who"], scope="y")])
        self.assertEqual(self.run_replay()[0], 2)
        self.assertEqual(self.run_replay("--scope", "x")[0], 0)

    def test_unknown_versions_are_not_reads(self):
        self.write_log([case(["add", "two"], before=None, after=None, engine="relay"),
                        case(["add", "three"], before=1, after=None), case(["who"])])
        code, result = self.run_replay("--only-reads")
        self.assertEqual(code, 0)
        self.assertEqual([c["argv"][0] for c in result["cases"]], ["who"])
        self.assertEqual([replay.kind(c) for c in map(json.loads, self.log.read_text().splitlines())],
                         ["unknown", "unknown", "read"])


if __name__ == "__main__":
    unittest.main()
