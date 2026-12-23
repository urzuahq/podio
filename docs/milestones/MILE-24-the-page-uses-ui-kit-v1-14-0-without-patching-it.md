---
Stable-Id: 01MAFCPVC8SSNSB4PP93CATV2H
Status: InProgress
Phase: 17
Track: page
Priority: P2
---
# 24 — The page uses ui-kit v1.14.0 without patching it

## What

The page pins ui-kit v1.14.0 and sets its order through the list's `compare`, in place of the two patches it carried over the kit's `regroup`. Holding a number key on an open card counts as one press.

## Why

podio now looks after ui-kit (urzuahq decision 4590), and v1.14.0 (decision 4651) does what the page had to patch in. The kit's review also showed that a held number key could send an answer the first press had only armed; the page's own key handler had the same fault.

## Done means

- The served page names v1.14.0, and the vendored files match its manifest. — evidence: test:crates/podio-cli/tests/serve.rs, test:crates/podio-cli/src/web/kit.rs
- `page.js` no longer replaces the kit's `regroup`. — evidence: test:crates/podio-cli/src/web/inbox.rs
- A repeated number key is ignored. — evidence: test:crates/podio-cli/src/web/inbox.rs
- The person's page runs it.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record, per urzuahq decisions 4590 and 4651. | **structural** |
