You outsource the task through podio to a Task Market project run. {selection}The market's {reviewer_kind} reviews the work and drives the fix rounds with the worker; you don't negotiate with either. Run podio commands with PODIO_SCOPE=urzuahq PODIO_ACTOR=domain/podio set.
1. Dispatch: `podio task dispatch {task_file} --strategy {strategy} --domain podio`. Then end your turn with WAITING until the run finishes.
2. Run `podio task collect {tid} --proof` and check the certificate it prints, and nothing else:
   - a review approves, and the head it approves is exactly the delivered head;
   - the reviewer or panel is {expected_reviewers}, and the proof shows it clears the floor {expected_floor};
   - for a panel, at least {expected_quorum} members approved;
   - the PR's head has not moved since the approval (`gh pr view <PR url> --json headRefOid` is the only PR read you make);
   - the payout matches {expected_payout}.
3. If every check holds{spot}, write the settlement draft collect prints to a file with your summary filled in, run `podio settle <file> --pr {repo}@<approved head> --proof`, then `podio task confirm {tid} --proof`, and end with DONE accepted <head>. If a check fails, don't settle: end with DONE not-accepted certificate <the check that failed>. If the run ended without an approval, end with DONE not-accepted <reason>.{spot_steps}
