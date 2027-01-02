# Receipt v1

Status: draft. Schema: [`schema/receipt.v1.schema.json`](../schema/receipt.v1.schema.json).

A receipt records that a command ran against an exact git tree, and how it ended. A domain verifies a receipt in one step instead of re-running the work, and audits a sample to keep receipts honest.

A receipt is a run artifact, not a decision record: it is never committed to the repo it describes. A record that needs to cite one cites its id.

## Fields

- `receipt`: the format version, `1`.
- `id`: the receipt's content id (below).
- `repo`: the GitHub repository, `owner/name`.
- `tree`: the git tree the command ran against (below). 40 or 64 lowercase hex characters.
- `commit`: optional, the commit checked out when the command ran. It is informational: `tree` is what verification compares.
- `cwd`: optional, the working directory relative to the repo root, without `..`. Empty or absent means the root.
- `command`: the argv, one string per argument. A shell pipeline is `["sh", "-c", "..."]`.
- `exit_code`: the command's exit status. A command killed by a signal records minus the signal number.
- `started_at`: RFC 3339. `duration_ms`: whole milliseconds.
- `output_sha256`: lowercase hex SHA-256 of the bytes the command wrote to stdout, followed by the bytes it wrote to stderr.
- `runner.tool` and `runner.version`: the program that ran the command and issued the receipt. `runner.host` is optional.
- `signature`: optional (below).

Every number is an integer. No other fields are allowed.

## The tree

`tree` is the tree of the working directory as the command saw it, uncommitted changes included and ignored files excluded. A runner computes it without touching the real index:

```sh
idx=$(mktemp) && cp "$(git rev-parse --git-path index)" "$idx"
GIT_INDEX_FILE=$idx git add -A && GIT_INDEX_FILE=$idx git write-tree
rm -f "$idx"
```

A runner computes the tree before it runs the command. If the command changes tracked or untracked files, the runner computes the tree again afterwards and refuses to issue the receipt when the two differ.

## The id

1. Take the receipt without `id` and `signature`.
2. Serialize it with the JSON Canonicalization Scheme ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)). Because every number is an integer, this is: object keys sorted by their UTF-16 code units, no insignificant whitespace, UTF-8, and only the escapes RFC 8785 requires.
3. `id` is `sha256:` and the lowercase hex SHA-256 of those bytes.

A receipt whose `id` doesn't match its contents, or that has a number that isn't an integer, is invalid. One already in a store may have its id in an older form, with keys sorted by code point and any number as it was written: podio still verifies it there, and neither issues nor takes in another. Anyone can recompute the id, so it proves integrity, not authorship.

## Signature

An unsigned receipt binds nothing to an identity, and inside one organization that is accepted: every in-house agent runs as the same user, so there is nowhere to keep a key from them. Outside agents sign:

- `signature.key`: `ed25519:` and the base64url (no padding) 32-byte Ed25519 public key.
- `signature.sig`: the base64url (no padding) Ed25519 signature over the UTF-8 bytes of `podio-receipt-v1:` followed by `id`.

A verifier that requires signatures checks the signature, and checks that `signature.key` is the key the agent registered: for a settlement, the settlement's `agent.key`.

## Verifying a receipt against a pull request

A receipt verifies for a pull request head `H` in repo `R` when:

1. it matches the schema and its `id` recomputes;
2. its `repo` is `R`;
3. its `tree` equals `git rev-parse H^{tree}`;
4. its `exit_code` is `0`;
5. where signatures are required, its signature verifies against the expected key.

## Audits

To audit a receipt, the domain re-runs its command on its own machine against the receipt's tree, in a fresh checkout. A commit for that tree can be made with `git commit-tree`, then checked out into a new worktree. The audit compares only the exit code. Output can differ legitimately between runs, through timestamps or ordering, so `output_sha256` is evidence, not a pass condition. A receipt with `exit_code` 0 whose audit fails is a mismatch. The domain records the mismatch and sends the task back as `partial`.

The audit rate is the domain's choice. A sensible default is 1 in 10 for in-house agents, and every job for a new outside agent, falling as its verified history grows.
