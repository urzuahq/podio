---
Stable-Id: 01MAF8KF5GD2248528RWY7B8A5
Status: InProgress
Phase: 17
Track: page
Priority: P1
---
# 22 — Sign in with GitHub on the status page

## What

A Sign in with GitHub button on the status page. Under it is a GitHub App the person registers with one confirmation, and the web sign-in flow. A merge or approval they confirm with their passkey then runs on their own short-lived token, limited to the repositories the App is installed on. The App's secret and the refresh token rest under a key only the passkey gives.

## Why

The person chose the button on the page (urzuahq decision 4387), and decision 4604 set it on a GitHub App with expiring tokens in place of a classic OAuth App, whose token never ends and reaches every repository.

## Done means

- Registering, signing in, approving and refreshing work against a stand-in for GitHub, and no secret reaches the file, a command line or the store. — evidence: test:crates/podio-cli/tests/serve.rs
- Only the passkey that locked the sign-in opens it. — evidence: test:crates/podio-cli/src/web/github_app.rs
- When the token can't be used, the action still runs and says why. — evidence: test:crates/podio-cli/tests/serve.rs
- A new passkey is discoverable and says whether it can lock the sign-in; an older one is named as such, keeps working, and is not used for the GitHub steps. — evidence: test:crates/podio-cli/tests/serve.rs, test:crates/podio-cli/src/web/auth.rs
- The spec states what this doesn't protect against.
- The person has signed in from their phone, and a merge on GitHub shows it was made through their App.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record, per urzuahq decisions 4387 and 4604. | **structural** |
> | 2026-12-22 | The person's first try stopped before GitHub: their passkey gave no PRF output. podio had asked for a passkey that needn't be discoverable, which Android makes as a key bound to the phone, without PRF. New ones are discoverable. | **substantive** |
