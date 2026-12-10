"""Prove the cutover driver with stand-in engines: equal engines pass, declared differences are checked, wrong ones fail."""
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
import cutover_conformance as cc  # noqa: E402

ENGINE = r'''
import os, sys
mode, argv = sys.argv[1], sys.argv[2:]
cmd = " ".join(argv)
older = mode == "older"
if older and cmd in %(missing)r:
    sys.stderr.write("usage: orch\n")
    sys.exit(2)
if "999999" in argv or os.environ.get("PODIO_ACTOR") == "task/nobody":
    sys.stderr.write(("orch: " if older else "podio: ") + "no such thing\n")
    sys.exit(1)
print(%(out)s)
'''


def make_store(path):
    db = sqlite3.connect(path)
    db.executescript("""
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                              PRIMARY KEY (coll, key));
        CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                             kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
        INSERT INTO meta VALUES ('seq', '100');
        INSERT INTO records VALUES ('threads', 'web', 1, '{"name": "web", "tier": "domain"}');
        INSERT INTO records VALUES ('messages', '5', 1, '{"id": 5, "sent": "2020-01-01T00:00:00+00:00"}');
        INSERT INTO records VALUES ('messages', '6', 2, '{"id": 6, "sent": "2999-01-01T00:00:00+00:00"}');
    """)
    db.commit()
    db.close()


class Driver(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.t = Path(self.tmp.name)
        self.source = self.t / "source.db"
        make_store(self.source)

    def tearDown(self):
        self.tmp.cleanup()

    def engine(self, name, out='"[]"'):
        path = self.t / f"{name}.py"
        path.write_text(ENGINE % {"missing": set(cc.NOT_IN_OLDER), "out": out})
        return path

    def run_driver(self, new_out='"[]"', *extra):
        older, new = self.engine("older"), self.engine("new", new_out)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = cc.main(["--source", str(self.source), "--scope", "x", "--timeout", "30", *extra,
                            "--older", shlex.join([sys.executable, str(older), "older"]),
                            "--rust", shlex.join([sys.executable, str(new), "new"])])
        return code, json.loads(buf.getvalue())

    def test_agreeing_engines_pass_with_the_declared_gaps_listed(self):
        code, r = self.run_driver()
        self.assertEqual((code, r["ok"]), (0, True), r)
        self.assertEqual(r["reads"]["summary"]["declared"], len(cc.NOT_IN_OLDER))
        self.assertEqual(r["reads"]["summary"]["differ"], 0)
        self.assertEqual(r["reads"]["not_in_older_engine"], sorted(cc.NOT_IN_OLDER))
        declared = {tuple(d["argv"]) for d in r["reads"]["declared"]}
        self.assertIn(("messages", "list"), declared)
        self.assertEqual(r["writes"]["summary"]["declared"], 3, "the three steps meant to fail differ in the program name")
        self.assertEqual(r["writes"]["unexpected_exits"], [])

    def test_a_wrong_answer_fails_the_run(self):
        code, r = self.run_driver('"{}" if sys.argv[2:4] == ["thread", "list"] else "[]"')
        self.assertEqual((code, r["ok"]), (1, False))
        self.assertIn("step 1:stdout", [d["where"] for d in r["reads"]["diffs"]])

    def test_a_command_the_older_engine_has_cannot_be_declared_missing(self):
        older = self.t / "older.py"
        older.write_text("print('[]')\n")
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = cc.main(["--source", str(self.source), "--scope", "x", "--only", "reads",
                            "--older", shlex.join([sys.executable, str(older)]),
                            "--rust", shlex.join([sys.executable, str(older)])])
        r = json.loads(buf.getvalue())
        self.assertEqual((code, r["ok"]), (1, False))
        self.assertTrue(all(d["where"].endswith("declared") for d in r["reads"]["diffs"]))

    def test_steps_that_should_succeed_but_fail_in_both_engines_are_reported(self):
        steps = cc.write_steps(cc.facts(self.source))
        result = {"steps": [{"argv": s["argv"], "exit_a": 1, "exit_b": 1} for s in steps]}
        bad = cc.wrong_exits(result, steps)
        self.assertEqual(len(bad), 2 * sum(1 for s in steps if not s.get("fails")))

    def test_setup_error(self):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            code = cc.main(["--source", "/nonexistent", "--scope", "x", "--older", "true", "--rust", "true"])
        self.assertEqual(code, 2)

    def test_the_source_store_is_only_read(self):
        before = self.source.read_bytes()
        self.run_driver()
        self.assertEqual(self.source.read_bytes(), before)


class Explanations(unittest.TestCase):
    def test_expiry_list_is_the_older_list_minus_the_expired(self):
        a = [{"id": 1}, {"id": 2}, {"id": 3}]
        self.assertEqual(cc.explain_list(a, [{"id": 2}, {"id": 3}], {1}, set()), (None, 1))
        self.assertIn("minus the expired", cc.explain_list(a, [{"id": 3}], {1}, set())[0])
        self.assertIn("minus the expired", cc.explain_list(a, [{"id": 1}, {"id": 2}, {"id": 3}], {1}, set())[0])
        self.assertEqual(cc.explain_list(a, [{"id": 3}], {1}, {2}), (None, 1), "an id at the window's edge is left out")
        self.assertIn("minus the expired", cc.explain_list(a, [{"id": 2, "x": 1}, {"id": 3}], {1}, set())[0])

    def test_classify_by_age(self):
        now = 10 * cc.WINDOW
        items = {1: "1970-01-01T00:00:00+00:00", 2: "1970-01-10T12:00:00+00:00", 3: "1970-01-10T00:00:00+00:00",
                 4: None, 5: "not a stamp"}
        old, edge = cc.classify(items, now)
        self.assertEqual((old, edge), ({1}, {3}))

    def test_digest_differs_only_in_its_message_lists(self):
        a = {"n": 1, "unanswered_messages": [{"s": 1}, {"s": 2}], "undelivered_messages": []}
        b = {"n": 1, "unanswered_messages": [{"s": 2}], "undelivered_messages": []}
        self.assertEqual(cc.explain_digest(a, b), (None, 1))
        self.assertIn("outside", cc.explain_digest(a, {**b, "n": 2})[0])
        self.assertIn("subset", cc.explain_digest(a, {**b, "unanswered_messages": [{"s": 9}]})[0])

    def test_program_name(self):
        d = {"fields": ["stderr"], "exit_a": 1, "exit_b": 1, "a": {"stderr": "orch: no todo 'x'\n"},
             "b": {"stderr": "podio: no todo 'x'\n"}}
        self.assertIsNone(cc.explain_program_name(d))
        self.assertIsNotNone(cc.explain_program_name({**d, "b": {"stderr": "podio: no todo 'y'\n"}}))
        self.assertIsNotNone(cc.explain_program_name({**d, "exit_b": 2}))

    def test_message_from(self):
        a = '1 <ts> central message.add 5 {"id": 5, "sent": "<ts>", "summary": "x"}\n2 <ts> central todo.add 6 {"id": 6}'
        b = a.replace('"sent": "<ts>", ', '"sent": "<ts>", "from": "central", ')
        d = {"fields": ["stdout"], "a": {"stdout": a}, "b": {"stdout": b}}
        self.assertIsNone(cc.explain_message_from(d))
        cut = {"fields": ["stdout"], "a": {"stdout": 'x message.add 5 {"id": 5, "summary": "a long…'},
               "b": {"stdout": 'x message.add 5 {"id": 5, "from": "central", "summary": "a lo…'}}
        self.assertIsNone(cc.explain_message_from(cut))
        other = {"fields": ["stdout"], "a": {"stdout": a}, "b": {"stdout": b.replace("todo.add 6", "todo.add 7")}}
        self.assertIsNotNone(cc.explain_message_from(other))

    def test_write_ids_follow_the_store_counter(self):
        with tempfile.TemporaryDirectory() as tmp:
            db = Path(tmp, "s.db")
            make_store(db)
            steps = cc.write_steps(cc.facts(db))
        ids = [s["argv"][2] for s in steps if s["argv"][:2] in (["decision", "close"], ["todo", "skip"], ["risk", "rm"])]
        self.assertEqual(ids, ["102", "104", "105"])


if __name__ == "__main__":
    unittest.main()
