"""Prove the conformance harness with a stand-in engine: equal runs match, altered runs are reported."""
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
import conformance  # noqa: E402

ENGINE = r'''
import json, os, sqlite3, sys, time
alter = os.environ.get("ALTER", "")
db = sqlite3.connect(os.path.join(os.environ["HOME"], "store.db"))
now = time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime())
seq = json.loads(db.execute("SELECT value FROM meta WHERE key='seq'").fetchone()[0]) + 1
doc = {"id": seq, "title": sys.argv[1], "since": now}
if alter == "doc":
    doc["title"] += "!"
db.execute("INSERT INTO records VALUES ('todos', ?, ?, ?)", (str(seq), seq, json.dumps(doc)))
db.execute("INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, 'central', 'todo.add', ?, ?)",
           (now, str(seq), json.dumps(doc)))
db.execute("UPDATE meta SET value=? WHERE key='seq'", (str(seq + (1 if alter == "seq" else 0)),))
db.commit()
out = {"id": seq, "at": now}
if alter == "out":
    out["id"] += 100
print(json.dumps(out))
if alter == "exit":
    sys.exit(3)
'''


def make_store(path):
    db = sqlite3.connect(path)
    db.executescript("""
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                              PRIMARY KEY (coll, key));
        CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                             kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
        INSERT INTO meta VALUES ('seq', '4');
    """)
    db.commit()
    db.close()


class Conformance(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = Path(self.tmp.name)
        self.engine = t / "engine.py"
        self.engine.write_text(ENGINE)
        self.source = t / "source.db"
        make_store(self.source)
        self.seq = t / "seq.json"
        self.seq.write_text(json.dumps({"steps": [{"argv": ["one"]}, {"argv": ["two"]}]}))

    def tearDown(self):
        self.tmp.cleanup()

    def run_pair(self):
        cmd = shlex.join([sys.executable, str(self.engine)])
        args = ["--sequence", str(self.seq), "--source", str(self.source), "--place", "store.db",
                "--scope", "x", "--a", cmd, "--b", cmd]
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = conformance.main(args)
        return code, json.loads(buf.getvalue())

    def test_identical_runs_match(self):
        code, result = self.run_pair()
        self.assertEqual((code, result["ok"], result["diffs"]), (0, True, []))
        self.assertEqual(len(result["steps"]), 2)

    def test_source_is_untouched(self):
        before = self.source.read_bytes()
        self.run_pair()
        self.assertEqual(self.source.read_bytes(), before)

    def test_altered_runs_are_reported(self):
        wrapper = Path(self.tmp.name) / "alt.py"
        for alter, where in (("doc", "store:records:todos/5"), ("seq", "store:meta:seq"),
                             ("out", "step 1:stdout"), ("exit", "step 1:exit")):
            wrapper.write_text("import os, runpy, sys\nos.environ['ALTER'] = %r\nsys.argv = sys.argv[1:]\n"
                               "runpy.run_path(sys.argv[0], run_name='__main__')\n" % alter)
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = conformance.main(["--sequence", str(self.seq), "--source", str(self.source),
                                         "--place", "store.db", "--scope", "x",
                                         "--a", shlex.join([sys.executable, str(self.engine)]),
                                         "--b", shlex.join([sys.executable, str(wrapper), str(self.engine)])])
            result = json.loads(buf.getvalue())
            self.assertEqual(code, 1, alter)
            self.assertFalse(result["ok"])
            self.assertIn(where, [d["where"] for d in result["diffs"]], alter)

    def test_setup_error(self):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = conformance.main(["--sequence", str(self.seq), "--source", "/nonexistent", "--place", "x",
                                     "--scope", "x", "--a", "true", "--b", "true"])
        self.assertEqual(code, 2)

    def test_place_cannot_leave_home(self):
        for place in (str(self.source), "../escape.db"):
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                code = conformance.main(["--sequence", str(self.seq), "--source", str(self.source), "--place", place,
                                         "--scope", "x", "--a", "true", "--b", "true"])
            self.assertEqual(code, 2, place)

    def test_masking(self):
        self.assertEqual(conformance.mask({"a": "at 2026-12-09T21:14:08+00:00 in /h/x"}, "/h/x"),
                         {"a": "at <ts> in <home>"})
        self.assertEqual(conformance.mask({"2026-12-10T00:00:00Z": 2, "2026-12-09T00:00:00Z": 1}, "/h"),
                         {"<ts>": 1, "<ts>#1": 2})

    def main_code(self, *extra, a="true", b="true"):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = conformance.main(["--sequence", str(self.seq), "--source", str(self.source), "--place",
                                     "store.db", "--scope", "x", "--a", a, "--b", b, *extra])
        return code, json.loads(buf.getvalue())

    def test_env_cannot_move_an_engine_off_its_copy(self):
        for kv in ("HOME=/tmp", "PODIO_STATE_ROOT=/tmp", "PODIO_SCOPE=y"):
            self.assertEqual(self.main_code("--env", kv)[0], 2, kv)
        self.assertEqual(self.main_code("--env", "PODIO_KIT=/kit")[0], 0, "the kit is read-only input")

    def test_files_are_seeded_and_steps_take_env(self):
        reader = Path(self.tmp.name) / "reader.py"
        reader.write_text("import os\nprint(open('in/a.txt').read().strip(), os.environ.get('WHO', '-'))\n")
        self.seq.write_text(json.dumps({"files": {"in/a.txt": "seeded\n"},
                                        "steps": [{"argv": []}, {"argv": [], "env": {"WHO": "me"}}]}))
        steps, files = conformance.load_sequence(self.seq)
        home = Path(self.tmp.name, "home").resolve()
        conformance.seed(home, files)
        db = home / "store.db"
        out = conformance.run_engine([sys.executable, str(reader)], steps, home, "x", {}, 30, db)
        self.assertEqual([o["stdout"] for o in out], ["seeded -\n", "seeded me\n"])
        for bad in ({"files": {"../x": "y"}, "steps": []}, {"steps": [{"argv": [], "env": {"PODIO_SCOPE": "y"}}]}):
            self.seq.write_text(json.dumps(bad))
            self.assertEqual(self.main_code()[0], 2, bad)

    def test_engine_command_takes_options(self):
        code, result = self.main_code(a=shlex.join([sys.executable, "-I", str(self.engine)]),
                                      b=shlex.join([sys.executable, "-I", str(self.engine)]))
        self.assertEqual((code, result["ok"]), (0, True))

    def test_both_engines_failing_is_a_diff(self):
        code, result = self.main_code(a="/nonexistent/engine", b="/nonexistent/engine")
        self.assertEqual(code, 1)
        self.assertIn("step 1:exit", [d["where"] for d in result["diffs"]])


if __name__ == "__main__":
    unittest.main()
