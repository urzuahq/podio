//! Verifying a receipt against a pull request head (spec/receipt.md, Verifying a receipt against a pull request).

use std::path::Path;

use podio_contracts::Receipt;

use crate::{git, Error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullHead {
    pub repo: String,
    pub head: String,
}

impl std::str::FromStr for PullHead {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Error> {
        let bad = || Error::Usage(format!("expected OWNER/REPO@<full head sha>, got {s:?}"));
        let (repo, head) = s.rsplit_once('@').ok_or_else(bad)?;
        let (owner, name) = repo.split_once('/').ok_or_else(bad)?;
        let sha = matches!(head.len(), 40 | 64)
            && head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if owner.is_empty() || name.is_empty() || name.contains('/') || !sha {
            return Err(bad());
        }
        Ok(PullHead {
            repo: repo.into(),
            head: head.into(),
        })
    }
}

/// Every reason the receipt in `text` doesn't verify for `pr`, whose head must exist in `checkout`. Empty means it verifies.
pub fn verify(text: &str, pr: &PullHead, checkout: &Path) -> Vec<String> {
    let receipt = match Receipt::from_json(text) {
        Ok(r) => r,
        Err(e) => return vec![format!("not a valid receipt: {e}")],
    };
    let mut problems: Vec<String> = receipt.problems().iter().map(ToString::to_string).collect();
    if receipt.repo != pr.repo {
        problems.push(format!("it ran in {}, not {}", receipt.repo, pr.repo));
    }
    if receipt.exit_code != 0 {
        problems.push(format!("its command exited {}", receipt.exit_code));
    }
    if let Err(e) = tree_matches(&receipt, pr, checkout) {
        problems.push(e);
    }
    problems
}

fn tree_matches(receipt: &Receipt, pr: &PullHead, checkout: &Path) -> Result<(), String> {
    let short = |s: &str| s.chars().take(12).collect::<String>();
    let commit = format!("{}^{{commit}}", pr.head);
    if git::git(checkout, &["cat-file", "-e", &commit], &[]).is_err() {
        return Err(format!(
            "head {} isn't in {}: fetch it first",
            short(&pr.head),
            checkout.display()
        ));
    }
    let tree = git::git(
        checkout,
        &["rev-parse", &format!("{}^{{tree}}", pr.head)],
        &[],
    )
    .map_err(|e| format!("can't read the head's tree: {e}"))?;
    if tree == receipt.tree {
        return Ok(());
    }
    let paths = git::changed_paths(checkout, &tree, &receipt.tree);
    let why = if paths.is_empty() {
        "the head changed after the check, or the check ran with uncommitted or untracked files"
            .to_string()
    } else {
        format!("they differ in {}", git::summarize(&paths, 10))
    };
    Err(format!(
        "it ran against tree {}, but the head's tree is {}: {why}",
        short(&receipt.tree),
        short(&tree)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pull_heads() {
        let sha = "a".repeat(40);
        let pr: PullHead = format!("o/r@{sha}").parse().unwrap();
        assert_eq!((pr.repo.as_str(), pr.head.as_str()), ("o/r", sha.as_str()));
        for bad in [
            format!("o@{sha}"),
            "o/r@abc".into(),
            format!("o/r/x@{sha}"),
            format!("o/r@{}", "A".repeat(40)),
            "o/r".into(),
        ] {
            assert!(bad.parse::<PullHead>().is_err(), "{bad}");
        }
    }
}
