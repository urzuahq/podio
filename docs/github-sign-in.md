# Approving on GitHub as yourself

When you approve or merge from podio's page, GitHub should record that **you** did it, and nobody else should be able to do it for you. Signing the page in with GitHub does the first. Your passkey does the second as far as podio's page can enforce it: the limits are below.

Without it, the page still asks for your passkey, but it writes to GitHub with the machine's `gh` login, which your agents may share.

## Set it up

You need a passkey on the page and a browser that supports the WebAuthn PRF extension. The page tells you when a passkey is too old for this.

1. On the page, open **More** and press **Set up GitHub sign-in**.
2. Confirm with your passkey. podio opens GitHub, where you create a GitHub App of your own. It's yours, not podio's.
3. Authorize it, then choose the repositories it may reach.
4. The page tests it and lists any repository it can't reach.

To let a second device do this too, open **More**, then your passkeys, and press **Use it for GitHub** beside that device's passkey.

## What happens when you tap Merge

1. Your device asks for your fingerprint, face or PIN.
2. The passkey returns a value that unlocks your GitHub token. The value isn't stored on the machine.
3. podio merges the exact commit the card showed, with your token.

By default it asks every time. `page.stepup_ttl` sets a window, such as `12h`, in which one confirmation covers your actions on that device.

## What it doesn't do

- **It doesn't limit agents that already hold your login.** An agent on a machine where `gh` is signed in as you can act as you without podio. Give agents a GitHub login of their own, such as a GitHub App, and protect your branches so that login can't approve.
- **It protects the token at rest.** While an action runs, or for as long as a window is open, another process of the same user on that machine could read it.
- **It can fall back.** If your token can't be used, the action runs on the machine's login and the page says so.
- **A merge that waits for checks** is made later by the server, as you only if your sign-in is still unlocked.

The full rules are in [spec/page.md](../spec/page.md), under Sign in with GitHub.
