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
if alter == "from":
    doc["from"] = "central"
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

    def test_elapsed_fields_are_masked_in_stdout_only(self):
        out = '{"waiting_hours": 6.1, "took_ms": 3, "age": "4h", "ages": 2, "n": {"elapsed": 1}}'
        self.assertEqual(conformance.json_or_text(out, "/h", elapsed=True),
                         {"waiting_hours": "<elapsed>", "took_ms": "<elapsed>", "age": "<elapsed>", "ages": 2,
                          "n": {"elapsed": "<elapsed>"}})
        self.assertEqual(conformance.json_or_text(out, "/h")["waiting_hours"], 6.1)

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
        steps, files = conformance.load_sequence(self.seq)[:2]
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

    def alt_run(self, alter, doc):
        wrapper = Path(self.tmp.name) / "alt.py"
        wrapper.write_text("import os, runpy, sys\nos.environ['ALTER'] = %r\nsys.argv = sys.argv[1:]\n"
                           "runpy.run_path(sys.argv[0], run_name='__main__')\n" % alter)
        self.seq.write_text(json.dumps(doc))
        return self.main_code(a=shlex.join([sys.executable, str(self.engine)]),
                              b=shlex.join([sys.executable, str(wrapper), str(self.engine)]))

    def declared_doc(self, declaration, declare="d"):
        return {"declarations": {"d": {"why": "the engines differ here on purpose", **declaration}},
                "steps": [{"argv": ["one"], "declare": declare}]}

    def test_declared_divergence_is_counted_not_a_diff(self):
        code, result = self.alt_run("out", self.declared_doc({"fields": ["stdout"], "exit_a": 0, "exit_b": 0}))
        self.assertEqual((code, result["ok"], result["diffs"]), (0, True, []))
        self.assertEqual(result["summary"], {"steps": 1, "match": 0, "declared": 1, "differ": 0, "store_diffs": 0})
        [d] = result["declared"]
        self.assertEqual((d["step"], d["id"], d["fields"]), (1, "d", ["stdout"]))
        self.assertEqual(d["why"], "the engines differ here on purpose")
        self.assertEqual([r.get("declared") for r in result["steps"]], ["d"])

    def test_declaration_that_no_longer_holds_is_a_diff(self):
        cases = (
            ("none", {"fields": ["stdout"]}, "did not occur"),
            ("out", {"fields": ["stderr"]}, "does not cover"),
            ("exit", {"fields": ["exit"], "exit_b": 0}, "declared 0"),
            ("exit", {"fields": ["exit"], "exit_a": "nonzero"}, "declared 'nonzero'"),
        )
        for alter, declaration, note in cases:
            code, result = self.alt_run(alter, self.declared_doc(declaration))
            self.assertEqual(code, 1, (alter, declaration))
            [d] = [d for d in result["diffs"] if d["where"] == "step 1:declared"]
            self.assertIn(note, d["note"])
            self.assertEqual(result["summary"]["differ"], 1)

    def test_nonzero_declaration_takes_a_failing_engine(self):
        code, result = self.alt_run("exit", self.declared_doc({"fields": ["exit"], "exit_a": 0, "exit_b": "nonzero"}))
        self.assertEqual((code, result["summary"]["declared"]), (0, 1))

    def test_optional_declaration_may_match(self):
        code, result = self.alt_run("none", self.declared_doc({"fields": ["stdout"], "optional": True}))
        self.assertEqual((code, result["summary"]["match"], result["summary"]["declared"]), (0, 1, 0))
        self.assertEqual(result["declared"], [])
        code, result = self.alt_run("out", self.declared_doc({"fields": ["stdout"], "optional": True}))
        self.assertEqual((code, result["summary"]["declared"]), (0, 1))
        code, result = self.alt_run("out", self.declared_doc({"fields": ["stderr"], "optional": True}))
        self.assertEqual(code, 1)

    def test_store_ignore_removes_only_the_named_fields(self):
        rule = {"why": "only one engine keeps it", "coll": "todos", "kinds": ["todo.add"], "fields": ["from"]}
        code, result = self.alt_run("from", {"steps": [{"argv": ["one"]}]})
        self.assertEqual(code, 1)
        self.assertEqual({d["where"] for d in result["diffs"]}, {"store:records:todos/5", "store:events:1"})
        code, result = self.alt_run("from", {"store_ignore": [rule], "steps": [{"argv": ["one"]}]})
        self.assertEqual((code, result["diffs"]), (0, []))
        self.assertEqual(result["store_declared"], [{"why": rule["why"], "coll": "todos", "fields": ["from"],
                                                     "removed_a": 0, "removed_b": 2}])
        code, result = self.alt_run("doc", {"store_ignore": [rule], "steps": [{"argv": ["one"]}]})
        self.assertEqual(code, 1, "a different field still differs")
        self.seq.write_text(json.dumps({"store_ignore": [{"coll": "todos", "kinds": [], "fields": ["from"]}], "steps": []}))
        self.assertEqual(self.main_code()[0], 2)

    def test_a_declared_step_does_not_hide_a_store_diff(self):
        code, result = self.alt_run("doc", self.declared_doc({"fields": ["stdout"]}))
        self.assertEqual(code, 1)
        self.assertIn("store:records:todos/5", [d["where"] for d in result["diffs"]])

    def test_bad_declarations_are_setup_errors(self):
        bad = (
            {"declarations": {"d": {"fields": ["stdout"]}}, "steps": []},
            {"declarations": {"d": {"why": "x", "fields": []}}, "steps": []},
            {"declarations": {"d": {"why": "x", "fields": ["stdout"], "exit_a": "1"}}, "steps": []},
            {"declarations": {"d": {"why": "x", "fields": ["stdout"], "optional": "yes"}}, "steps": []},
            {"steps": [{"argv": ["one"], "declare": "missing"}]},
        )
        for doc in bad:
            self.seq.write_text(json.dumps(doc))
            self.assertEqual(self.main_code()[0], 2, doc)

    def test_meta_is_set_in_a_copy_before_the_first_step(self):
        home = Path(self.tmp.name, "home").resolve()
        db = conformance.place(self.source, "store.db", home)
        conformance.seed_meta(db, {"seq": 40, "messages": {"expire_after": "never"}})
        meta = conformance.dump(db, home)["meta"]
        self.assertEqual(meta, {"seq": 40, "messages": {"expire_after": "never"}})
        self.seq.write_text(json.dumps({"meta": {"seq": 40}, "steps": [{"argv": ["one"]}]}))
        code, result = self.main_code(a=shlex.join([sys.executable, str(self.engine)]),
                                      b=shlex.join([sys.executable, str(self.engine)]))
        self.assertEqual((code, result["summary"]["match"]), (0, 1))


if __name__ == "__main__":
    unittest.main()
