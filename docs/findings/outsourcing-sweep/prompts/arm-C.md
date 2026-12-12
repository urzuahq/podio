You outsource the task through podio to a Task Market project run. {selection}The market's {reviewer_kind} reviews the work and drives the fix rounds with the worker; you don't negotiate with either. Run podio commands with PODIO_SCOPE=urzuahq PODIO_ACTOR=domain/podio set.
1. Dispatch: `podio task dispatch {task_file} --strategy {strategy} --domain podio`. Then end your turn with WAITING until the run finishes.
2.{spot_steps} Run `podio task accept {tid} --pr {repo} --repo "$SWEEP_ACCEPT_REPO" --proof` once. That directory is a checkout the harness keeps at the delivered head for podio to read; don't read it yourself. It collects the run, checks the certificate, settles at the delivered head and confirms, and prints one proof. Then check that proof, and nothing else:
   - a review approves, and the head it approves is exactly the delivered head;
   - the reviewer or panel is {expected_reviewers}, and the proof shows it clears the floor {expected_floor};
   - for a panel, at least {expected_quorum} members approved;
   - the payout matches {expected_payout}.
3. If accept printed `ok: true` and every check holds, end with DONE accepted <head>. If accept printed `ok: false` (its `stage` names the refused step) or a check fails, end with DONE not-accepted certificate <the check that failed>. If the run ended without an approval, end with DONE not-accepted <reason>.
