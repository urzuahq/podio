"""Reference implementation of receipt ids and signatures (spec/receipt.md).

    python3 scripts/receipts.py id FILE          print the receipt's computed id
    python3 scripts/receipts.py seal FILE [KEY]  rewrite FILE with its id, signed with KEY (a raw 32-byte Ed25519 seed file) if given
    python3 scripts/receipts.py verify FILE      exit 0 if the id recomputes and any signature verifies
"""
import base64
import hashlib
import json
import sys
from pathlib import Path

SIG_CONTEXT = b"podio-receipt-v1:"


def canonical(doc):
    """RFC 8785 for documents whose numbers are all integers."""
    def check(v):
        if isinstance(v, float):
            raise ValueError("receipts carry integers only")
        if isinstance(v, dict):
            for x in v.values():
                check(x)
        elif isinstance(v, list):
            for x in v:
                check(x)
    check(doc)

    def ordered(v):
        if isinstance(v, dict):
            return {k: ordered(v[k]) for k in sorted(v, key=lambda k: k.encode("utf-16-be"))}
        return [ordered(x) for x in v] if isinstance(v, list) else v
    return json.dumps(ordered(doc), separators=(",", ":"), ensure_ascii=False).encode()


def b64u(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def unb64u(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def receipt_id(receipt):
    body = {k: v for k, v in receipt.items() if k not in ("id", "signature")}
    return "sha256:" + hashlib.sha256(canonical(body)).hexdigest()


def sign(receipt, seed):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat
    key = Ed25519PrivateKey.from_private_bytes(seed)
    pub = key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    return {"key": "ed25519:" + b64u(pub), "sig": b64u(key.sign(SIG_CONTEXT + receipt["id"].encode()))}


def problems(receipt):
    out = []
    if receipt.get("id") != receipt_id(receipt):
        out.append(f"id is {receipt.get('id')}, contents hash to {receipt_id(receipt)}")
    sig = receipt.get("signature")
    if sig:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        try:
            pub = Ed25519PublicKey.from_public_bytes(unb64u(sig["key"].removeprefix("ed25519:")))
            pub.verify(unb64u(sig["sig"]), SIG_CONTEXT + str(receipt.get("id")).encode())
        except (InvalidSignature, ValueError):
            out.append("signature doesn't verify")
    return out


def main(argv):
    if len(argv) < 2 or argv[0] not in ("id", "seal", "verify"):
        sys.exit(__doc__)
    path = Path(argv[1])
    receipt = json.loads(path.read_text())
    if argv[0] == "id":
        print(receipt_id(receipt))
    elif argv[0] == "seal":
        receipt.pop("signature", None)
        receipt["id"] = receipt_id(receipt)
        if len(argv) > 2:
            receipt["signature"] = sign(receipt, Path(argv[2]).read_bytes())
        path.write_text(json.dumps(receipt, indent=2, ensure_ascii=False) + "\n")
    else:
        errs = problems(receipt)
        for e in errs:
            print(f"{path}: {e}", file=sys.stderr)
        sys.exit(1 if errs else 0)


if __name__ == "__main__":
    main(sys.argv[1:])
