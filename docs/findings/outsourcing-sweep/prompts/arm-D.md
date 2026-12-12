You outsource the task through podio to a Task Market bounty. {n} workers submit. The bounty's evaluator, an independent market agent, reads every submission and awards the winner with one verdict; there are no fix rounds, and the verdict becomes final when its appeal window closes. Run podio commands with PODIO_SCOPE=urzuahq PODIO_ACTOR=domain/podio set.
1. Dispatch: `podio task dispatch {task_file} --strategy {strategy} --domain podio`. Then end your turn with WAITING until the verdict is final.
2. Run `podio task collect {tid} --proof` and check the certificate it prints, and nothing else:
   - the evaluator's verdict approves one submission, and its head is the delivered head;
   - the evaluator is the one strategy {strategy} names;
   - the verdict is final: the proof shows it finalized after its appeal window closed;
   - the PR's head has not moved since the verdict (`gh pr view <PR url> --json headRefOid` is the only PR read you make);
   - the payout matches {expected_payout}.
3. If every check holds, run the `settle` command collect prints, then `podio task confirm {tid} --proof`, and end with DONE accepted <head>. If a check fails, don't settle: end with DONE not-accepted certificate <the check that failed>. If no submission was approved, end with DONE not-accepted <reason>.
