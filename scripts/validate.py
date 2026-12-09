"""Check every example against its schema: examples/<contract>/valid/* must pass, invalid/* must fail.

Receipts must also pass (valid) or may fail (invalid) the id and signature checks in receipts.py.
State examples are one doc each, checked against the $defs entry named by the file name before its first dot.
Tasks must also have unique ids within acceptance and within checks, and only integers (each within
i64 or u64, as podio task check reads them) as numbers anywhere, which the schema can't say.
"""
import json
import sys
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator, FormatChecker

sys.path.insert(0, str(Path(__file__).parent))
from receipts import problems  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
SCHEMAS = {"settlement": "settlement.v1", "receipt": "receipt.v1", "repo-config": "repo-config.v1",
           "task": "task.v1", "state": "state-docs.v1"}


def load(path):
    text = path.read_text()
    return yaml.safe_load(text) if path.suffix in (".yml", ".yaml") else json.loads(text)


def duplicate_ids(doc):
    out = []
    for key in ("acceptance", "checks"):
        ids = [item["id"] for item in doc.get(key, []) if isinstance(item, dict) and "id" in item]
        out += [f"{key}: id {i!r} appears twice" for i in sorted({i for i in ids if ids.count(i) > 1})]
    return out


def non_integers(value, path="task"):
    if isinstance(value, bool):
        return []
    if isinstance(value, float) or (isinstance(value, int) and not -(2**63) <= value < 2**64):
        return [f"{path}: {value!r} is not an integer podio can hash"]
    if isinstance(value, dict):
        return [e for k, v in value.items() for e in non_integers(v, f"{path}.{k}")]
    if isinstance(value, list):
        return [e for i, v in enumerate(value) for e in non_integers(v, f"{path}[{i}]")]
    return []


def errors(contract, doc, path):
    schema = json.loads((ROOT / "schema" / f"{SCHEMAS[contract]}.schema.json").read_text())
    Draft202012Validator.check_schema(schema)
    if contract == "state":
        name = path.name.split(".")[0]
        if name not in schema["$defs"]:
            raise LookupError(f"{path.relative_to(ROOT)}: no $defs entry {name!r}")
        schema = {**schema, "$ref": f"#/$defs/{name}"}
    out = [e.message for e in Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(doc)]
    if contract == "receipt" and not out:
        out += problems(doc)
    if contract == "task" and not out:
        out += duplicate_ids(doc) + non_integers(doc)
    return out


def main():
    failed, count = [], 0
    for contract in SCHEMAS:
        for kind in ("valid", "invalid"):
            for path in sorted((ROOT / "examples" / contract / kind).glob("*")):
                count += 1
                rel = path.relative_to(ROOT)
                try:
                    errs = errors(contract, load(path), path)
                except LookupError as e:
                    failed.append(str(e))
                    continue
                if kind == "valid" and errs:
                    failed.append(f"{rel} should pass: {errs}")
                if kind == "invalid" and not errs:
                    failed.append(f"{rel} should fail but passes")
    for f in failed:
        print(f, file=sys.stderr)
    print(f"{count - len(failed)}/{count} examples behave as expected")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
