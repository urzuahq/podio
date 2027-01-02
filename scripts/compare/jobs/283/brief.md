# `podio log` prints events as it reads them, and can stop at a point

`podio log` with a large `--limit` holds every event in memory before it prints the first one. On a store with a long history, something like `podio log --limit 200000 --json` can take gigabytes. Small limits are fine already. Large ones are not, and there is no way to ask for one day of the history, because a span can have a start but no end.

## What should be true afterwards

**Rows are printed as they are read.** `podio log` writes each event out as it comes from the store instead of collecting them first, both as text and with `--json`. Its memory doesn't grow with the number of events it prints: an output of a hundred megabytes or more should need no more than a few tens of megabytes. If an event late in the history can't be read, the events from long before it have already been printed.

**`--until` ends the span.** `podio log --until <event id or time>` gives only the events before that point:

- With an event id: the events with a smaller id. The event itself is left out.
- With a time: the events earlier than that time. An event at exactly that time is left out.

It takes the same kinds of value as `--since`, and a value that is neither an id nor a time is refused with an error, without printing events.

`--since` keeps its meaning: events after an id, or at or after a time. Together the two give exactly the events of the span, so reading one day after another neither misses an event nor shows one twice. Times are RFC 3339 times and may carry any UTC offset.

`--until` works together with `--kind`, `--actor`, `--domain` and `--limit`. The limit still counts from the newest event that passes the filters, so `--until X --limit 2` gives the last two events before X.

## What stays the same

- Events come oldest first, in the order of their ids.
- The text lines look as they do now, `--width` included.
- `--json` prints one valid JSON array with the same fields, and `[]` when no event passes.

Keep the change small, and add tests for it.
