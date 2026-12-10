#!/usr/bin/env python3
"""Nightly half of shadow mode: replay each scope's recorded day against both engines.

  shadow_nightly.py --record DIR --out DIR --state-root DIR [--state-file NAME] --a CMD --b CMD
                    [--place TEMPLATE] [--scope NAME ...] [--keep-days N] [--timeout S]

Reads are diffed live by `podio shadow`; writes can't be, since running one twice would write
twice. Instead PODIO_RECORD=<DIR> logs every invocation to <DIR>/<scope>.jsonl, and each night,
per scope, this script:

  1. moves the scope's log into the day that is waiting for it, out/nightly/<scope>/<day>/log.jsonl
     (or to out/nightly/<scope>/unpaired-<time>.jsonl when no day is waiting: the first night);
  2. snapshots the store (SQLite backup API, read-only on the live store) as the next day's start,
     <next day>/start.db, with its store version in start.json;
  3. replays the waiting day's log against a copy of that day's start.db through engine A (--a)
     and engine B (--b) with scripts/replay.py, and writes <day>/report.json and <day>/summary.json.

A case logged after its day's snapshot was taken (the log moves before the snapshot, so a write
can slip in between) has a store_version_before below the snapshot's version: it is already in the
snapshot and is dropped from that day's replay, and counted. --place is where each engine's
copy goes under its temp home, "{scope}" filled in (default .local/share/podio/{scope}/state.db;
for an engine that finds its store by HOME, give that engine's own layout). --scope adds scopes
to snapshot even before they have a log, so the first replay can start the next night; a scope
with a day under out/nightly is always included.

start.db files older than --keep-days are deleted; reports are kept. Prints one JSON object,
{ok, scopes: [summary...]}; exit 0 when every replay is ok, 1 when any differs, 2 on a setup error.
"""
import argparse
import datetime
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path

REPLAY = Path(__file__).resolve().parent / "replay.py"


def now():
    return datetime.datetime.now(datetime.timezone.utc)


def store_version(db):
    """As the Rust store computes it: the larger of meta.version and the last event id."""
    con = sqlite3.connect(f"{db.resolve().as_uri()}?mode=ro", uri=True)
    try:
        row = con.execute("SELECT value FROM meta WHERE key = 'version'").fetchone()
        try:
            stored = int(json.loads(row[0])) if row else 0
        except (TypeError, ValueError):
            stored = 0
        last = con.execute("SELECT COALESCE(MAX(id), 0) FROM events").fetchone()[0]
        return max(stored, last)
    finally:
        con.close()


def snapshot(store, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    src = sqlite3.connect(f"{store.resolve().as_uri()}?mode=ro", uri=True)
    out = sqlite3.connect(dest)
    try:
        src.backup(out)
    finally:
        out.close()
        src.close()
    os.chmod(dest, 0o600)


def waiting_day(sdir):
    days = sorted(d for d in sdir.iterdir() if d.is_dir() and (d / "start.json").exists()
                  and not (d / "summary.json").exists()) if sdir.is_dir() else []
    return days[-1] if days else None


def new_day_dir(sdir, at):
    name = at.strftime("%Y-%m-%d")
    path = sdir / name
    if path.exists():
        path = sdir / f"{name}T{at.strftime('%H%M%S')}"
    path.mkdir(parents=True)
    return path


def filtered_log(day, start_version):
    kept, dropped = [], 0
    src = day / "log.jsonl"
    for line in src.read_text().splitlines() if src.exists() else []:
        if not line.strip():
            continue
        try:
            before = json.loads(line).get("store_version_before")
        except (ValueError, AttributeError):
            before = None
        if isinstance(before, int) and before < start_version:
            dropped += 1
            continue
        kept.append(line)
    out = day / "log.replayed.jsonl"
    out.write_text("".join(f"{line}\n" for line in kept))
    return out, len(kept), dropped


def replay_day(scope, day, args):
    start = json.loads((day / "start.json").read_text())
    log, n, dropped = filtered_log(day, start["version"])
    summary = {"scope": scope, "day": day.name, "start_version": start["version"], "cases": n,
               "dropped_before_snapshot": dropped}
    if n == 0:
        summary.update(ok=True, diffs=0, skipped=0)
        return summary
    cmd = [sys.executable, "-I", str(REPLAY), "--log", str(log), "--source", str(day / "start.db"),
           "--scope", scope, "--place", args.place.format(scope=scope), "--a", args.a, "--b", args.b,
           "--timeout", str(args.timeout)]
    run = subprocess.run(cmd, capture_output=True, text=True)
    (day / "report.json").write_text(run.stdout)
    try:
        report = json.loads(run.stdout)
    except ValueError:
        report = {"ok": False, "error": (run.stderr or run.stdout).strip()[-2000:]}
    kinds = {}
    for c in report.get("cases", []):
        kinds[c["kind"]] = kinds.get(c["kind"], 0) + 1
    summary.update(ok=bool(report.get("ok")), kinds=kinds,
                   diffs=len(report.get("diffs", [])), skipped=len(report.get("skipped", [])),
                   mismatched_cases=[c["case"] for c in report.get("cases", []) if not c.get("match")][:50],
                   diff_places=[d.get("where") for d in report.get("diffs", [])][:50])
    if "error" in report:
        summary["error"] = report["error"]
    return summary


def prune(sdir, keep_days, at):
    cutoff = (at - datetime.timedelta(days=keep_days)).strftime("%Y-%m-%d")
    for day in sdir.iterdir() if sdir.is_dir() else []:
        db = day / "start.db"
        if day.is_dir() and day.name[:10] < cutoff and db.exists() and (day / "summary.json").exists():
            db.unlink()


def run_scope(scope, args, at):
    sdir = Path(args.out) / "nightly" / scope
    sdir.mkdir(parents=True, exist_ok=True)
    log = Path(args.record) / f"{scope}.jsonl"
    day = waiting_day(sdir)
    if day is not None:
        if log.exists():
            os.replace(log, day / "log.jsonl")
    elif log.exists():
        os.replace(log, sdir / f"unpaired-{at.strftime('%Y%m%dT%H%M%S')}.jsonl")

    store = Path(args.state_root) / scope / args.state_file
    if store.exists():
        nxt = new_day_dir(sdir, at)
        snapshot(store, nxt / "start.db")
        (nxt / "start.json").write_text(json.dumps({"version": store_version(nxt / "start.db"),
                                                    "at": at.isoformat(timespec="seconds")}))

    if day is None:
        return {"scope": scope, "day": None, "ok": True, "note": "first night: snapshot taken, nothing to replay"}
    summary = replay_day(scope, day, args)
    (day / "summary.json").write_text(json.dumps(summary))
    prune(sdir, args.keep_days, at)
    return summary


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--record", required=True, help="the PODIO_RECORD directory")
    ap.add_argument("--out", required=True, help="the shadow directory; days go under nightly/<scope>/")
    ap.add_argument("--state-root", required=True, help="the live stores' root: <root>/<scope>/<file>")
    ap.add_argument("--state-file", default="state.db")
    ap.add_argument("--a", required=True, metavar="CMD", help="engine A (the primary), one shell-quoted string")
    ap.add_argument("--b", required=True, metavar="CMD", help="engine B (the candidate), one shell-quoted string")
    ap.add_argument("--place", default=".local/share/podio/{scope}/state.db")
    ap.add_argument("--scope", action="append", default=[], help="also snapshot this scope; repeatable")
    ap.add_argument("--keep-days", type=int, default=7)
    ap.add_argument("--timeout", type=float, default=120, help="seconds per replayed case")
    args = ap.parse_args(argv)
    record = Path(args.record)
    if not Path(args.state_root).is_dir():
        print(json.dumps({"ok": False, "error": f"no state root at {args.state_root}"}))
        return 2
    scopes = set(args.scope)
    if record.is_dir():
        scopes |= {p.stem for p in record.glob("*.jsonl") if p.stem != "_none"}
    nightly = Path(args.out) / "nightly"
    if nightly.is_dir():
        scopes |= {d.name for d in nightly.iterdir() if d.is_dir()}
    at = now()
    out = []
    for scope in sorted(scopes):
        try:
            out.append(run_scope(scope, args, at))
        except (OSError, ValueError, sqlite3.Error) as e:
            out.append({"scope": scope, "ok": False, "error": str(e)})
    ok = all(s.get("ok") for s in out)
    print(json.dumps({"ok": ok, "scopes": out}))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
