#!/usr/bin/env python3
"""Sanitized copies of the per-run data for publication, with a checker that fails loudly.

Usage: sanitize_data.py CUTOFF    writes mx/sanitized/data/{runs.jsonl, runs-explore.jsonl, analysis-final.json,
                                  analysis-explore.json, MANIFEST.json}; exits 1 if the checker finds anything.
"""
import hashlib, json, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import sweep as S

CUTOFF = sys.argv[1] if __name__ == "__main__" else None
OUT = os.path.join(S.SCR, "mx", "sanitized", "data")

# free text that can describe a defect, quote a review, or hold a raw CLI reply
DROP_KEYS = {"delegator_final", "findings", "items", "quote", "why", "out", "raw", "error", "key", "idempotencyKey",
             "worktree", "grade", "prompt", "signals", "description", "rubric_line", "summary", "body", "text", "line"}
# per-variant frozen scores are ground truth: held for the release commit
HOLD_KEYS = {"frozen_total", "rank1_total", "rank1_must_clean", "d_frozen_total", "d_frozen_totals", "per_submission",
             "supplement_scores_start", "supplement_scores_end", "rank1_totals", "rubric_lines", "c_total"}
ADDR = re.compile(r"0x[0-9a-fA-F]{40}(?![0-9a-fA-F])")
PATH = re.compile(r"(?:/home|/tmp|~)/[^\s\"'<>,;)\]]*")
DEFECT = re.compile(r"\b(?:retired/)?(d\d{1,2})-(?:[a-z]{2,}[a-z0-9-]*|[0-9a-f]{6})\b")


def labels():
    m = {}
    for role, (home, addr) in S.WALLETS.items():
        m[addr.lower()] = home
    m.update({S.WORKER_ADDR.lower(): "podio-worker2", S.EVAL_ADDR.lower(): "podio-requester2",
              "<podio wallet address>": "podio", "<platform runner address>": "platform-runner"})
    for f in ("runs.jsonl", "runs-explore.jsonl"):
        for l in open(os.path.join(HERE, f)):
            r = json.loads(l)
            for e in r.get("entrants") or []:
                if e.get("addr") and e.get("home"):
                    m[e["addr"].lower()] = e["home"]
    return m


LABELS = labels()


def s_str(v):
    v = PATH.sub(lambda m: os.path.basename(m.group(0).rstrip("/")) or "<path>", v)
    v = ADDR.sub(lambda m: LABELS.get(m.group(0).lower(), "<address>"), v)
    return DEFECT.sub(lambda m: m.group(1), v)


def clean(x, held):
    if isinstance(x, dict):
        out = {}
        for k, v in x.items():
            if k in DROP_KEYS:
                continue
            if k in HOLD_KEYS:
                held.add(k)
                continue
            if k in ("transcript", "path") and isinstance(v, str):
                out[k] = os.path.basename(v)
                continue
            if k == "confirm_payout_not_ready" and isinstance(v, dict):
                out[k] = {kk: vv for kk, vv in v.items() if kk in ("count", "first", "last")}
                continue
            if k == "ground_truth" and isinstance(v, dict):
                out[k] = dict(attempts=v.get("attempts"), reached=v.get("reached"))
                continue
            out[s_str(k)] = clean(v, held)
        return out
    if isinstance(x, list):
        return [clean(v, held) for v in x]
    if isinstance(x, str):
        return s_str(x)
    return x


def last_per_run(path, cutoff=None):
    rows = {}
    for l in open(path):
        if l.strip():
            r = json.loads(l)
            rows[r["run"]] = r
    return [r for r in rows.values() if cutoff is None or (r.get("end") or "") <= cutoff]


def check(name, text, token):
    bad = []
    pats = {"local path": r"/home/|/tmp/|scratchpad|claude-[0-9]+|\.claude/", "wallet address": ADDR.pattern,
            "descriptive defect id": DEFECT.pattern, "oracle or task file": r"\.test\.ts|good\.patch|defects\.json|demo-tasks|task-template",
            "secret": r"BEGIN [A-Z ]*PRIVATE|sk-ant|ghp_|github_pat_|CLAUDE_CODE_OAUTH|OAUTH_TOKEN|PRIVATE_KEY|privateKey|mnemonic",
            "env dump": r"\bPATH=|HOME=|SWEEP_[A-Z_]+="}
    for label, p in pats.items():
        for m in re.finditer(p, text):
            bad.append((label, text[max(0, m.start() - 60):m.end() + 60]))
            break
    if token and token in text:
        bad.append(("oauth token value", "<redacted>"))
    for m in re.finditer(r'"((?:[^"\\]|\\.){600,})"', text):
        bad.append(("long free text", m.group(1)[:120]))
        break
    return [f"{name}: {k}: {v}" for k, v in bad]


def sha(b):
    return hashlib.sha256(b).hexdigest()


def main():
    os.makedirs(OUT, exist_ok=True)
    token = open(os.path.join(HERE, ".oauth-token")).read().strip()
    held, manifest, problems = set(), {}, []
    plan = [("runs.jsonl", os.path.join(HERE, "runs.jsonl"), None),
            ("runs-explore.jsonl", os.path.join(HERE, "runs-explore.jsonl"), CUTOFF),
            ("analysis-final.json", os.path.join(HERE, "analysis-final.json"), None),
            ("analysis-explore.json", os.path.join(HERE, "analysis-explore.json"), None)]
    for name, src, cut in plan:
        raw = open(src, "rb").read()
        if name.endswith(".jsonl"):
            rows = last_per_run(src, cut)
            text = "".join(json.dumps(clean(r, held), sort_keys=True) + "\n" for r in rows)
            n = len(rows)
        else:
            o = json.loads(raw)
            if isinstance(o.get("inputs"), list):
                o["inputs"] = [dict(file=os.path.basename(x["path"]) if isinstance(x, dict) else os.path.basename(x[0]),
                                    sha256=x["sha256"] if isinstance(x, dict) else x[1]) for x in o["inputs"]]
            text = json.dumps(clean(o, held), indent=1, sort_keys=True) + "\n"
            n = None
        problems += check(name, text, token)
        open(os.path.join(OUT, name), "w").write(text)
        manifest[name] = dict(original_sha256=sha(raw), sanitized_sha256=sha(text.encode()), bytes=len(text.encode()),
                              rows=n, cutoff=cut, selection="last line per run" if n is not None else None)
    manifest["_held_for_release"] = sorted(held)
    manifest["_dropped_free_text_keys"] = sorted(DROP_KEYS)
    json.dump(manifest, open(os.path.join(OUT, "MANIFEST.json"), "w"), indent=1, sort_keys=True)
    if problems:
        print("CHECK FAILED")
        for p in problems:
            print(" ", p)
        sys.exit(1)
    print("CHECK PASSED:", ", ".join(f"{k} {v['bytes']} bytes" for k, v in manifest.items() if not k.startswith("_")))


if __name__ == "__main__":
    main()
