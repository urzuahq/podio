# Notifications

podio tells you when something needs you. It decides **when** and **what**; you supply **how**, so it works with any service you can reach from a command.

| | Tool | Skill |
|---|---|---|
| What it is | A program | Instructions for an agent |
| Who runs it | The page | The orchestrator |
| Uses an agent | No | Yes |
| When it arrives | About two minutes after the item, or your own `notify.gather` | When the orchestrator next pulls |
| Setting | `notify.tool` | `notify.skill` |

Each scope has one sender. With a tool turned on, the page sends and the orchestrator doesn't.

## Use a tool

1. Write a program that reads one JSON object on stdin and exits 0 once it is sent. This one posts to a webhook with `jq` and `curl`:

   ```sh
   #!/bin/sh
   jq '{text: "\(.title): \(.message) \(.link // "")"}' |
     curl -fsS --max-time 15 -H 'Content-Type: application/json' -d @- "$(cat ~/.config/my-webhook)"
   ```

   It gets `{scope, title, message, link, urgency}`. Keep secrets in a file it reads, not in the program or podio's settings.
2. Make it executable and name it: `podio config notify.tool=/home/you/bin/tell-me`
3. On the status page, open **More**, **Security settings**, then **Notifications**, and press **Turn on**. It asks for your passkey.

You turn on that exact file. If it changes, the page stops running it, keeps what is new, and asks you to turn it on again. The page runs its own copy, so give full paths to other files. Programs it calls aren't checked, so keep what matters in the one file.

## Use a skill

`podio config notify.skill=<skill>` names a skill in your harness. `podio pull` prints what is new and the orchestrator follows the skill to send it.

## Settings

- `notify.level`: `default` tells you of every new item, `urgent` only of those marked urgent, `never` of none. Up to three new items come one by one; four or more at once come as one message with their number.
- `notify.gather`: how long the page waits for more new items before its tool sends them. Default `2m`; raise it to hear later, and more often of several at once. A skill ignores it: the orchestrator sends what is new when it pulls.

`podio doctor` and the page say when a tool fails, has changed, or when items keep arriving and nothing is sent. podio knows that your tool reported success, not that the message reached you.

The full rules are in [spec/config.md](../spec/config.md#notify-and-publish).
