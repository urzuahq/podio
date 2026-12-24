---
Stable-Id: 01MAMH2MPSN4DEPHQGB1D6GP9D
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 38 — Text from outside is quoted in podio's messages

## What

Messages, inbox lines and notifications show text podio didn't write itself as short quoted data, and say whose words are whose ([page.md](../../spec/page.md), Whose words a message carries).

## Why

A thread acts on a message by its header and by who said it. A check name or a title should read as what it is, whatever it contains.

## Done means

- Outside text in a message is on one line, without control or invisible characters, at most 200 characters, in quotes.
- Every message passes one last step before delivery: only its first line reads as a header.
- A message sent in the person's name carries what they tapped or typed, in full, and marks a title or an offered reply as the agent's words.
- A one-line summary says whose words it shows, and commands print a stored title on one line.
- What podio says by itself, a failure or a delay, is sent as `kit/page`.
- Titles and offered replies are one plain line when they are stored.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
> | 2026-12-24 | Summaries, command output, look-alike headers and long lists. | additive |
> | 2026-12-24 | Code, tables and diffs are no headers; a cut summary leaves no lone quote. | additive |
