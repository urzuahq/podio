#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::path::{Path, PathBuf};

use podio_contracts::{Error, Receipt, RepoConfig, Settlement, Task};

fn examples(contract: &str, kind: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(contract)
        .join(kind);
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no examples in {}", dir.display());
    paths
}

fn check(contract: &str, text: &str) -> Result<(), Error> {
    match contract {
        "settlement" => Settlement::from_json(text).map(|_| ()),
        "receipt" => Receipt::from_json(text)?.verify(),
        "repo-config" => RepoConfig::from_yaml(text).map(|_| ()),
        "task" => Task::from_json(text).map(|_| ()),
        _ => unreachable!(),
    }
}

fn conforms(contract: &str) {
    for path in examples(contract, "valid") {
        let text = fs::read_to_string(&path).unwrap();
        if let Err(e) = check(contract, &text) {
            panic!("{} should pass: {e}", path.display());
        }
    }
    for path in examples(contract, "invalid") {
        let text = fs::read_to_string(&path).unwrap();
        match check(contract, &text) {
            Ok(()) => panic!("{} should fail but passes", path.display()),
            Err(e) => eprintln!("{}: {e}", path.display()),
        }
    }
}

#[test]
fn settlement_examples() {
    conforms("settlement");
}

#[test]
fn receipt_examples() {
    conforms("receipt");
}

#[test]
fn repo_config_examples() {
    conforms("repo-config");
}

#[test]
fn task_examples() {
    conforms("task");
}

fn example(rel: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(rel),
    )
    .unwrap()
}

#[test]
fn signed_receipt_known_answer() {
    let receipt = Receipt::from_json(&example("receipt/valid/signed.json")).unwrap();
    assert_eq!(
        receipt.compute_id().unwrap(),
        "sha256:50449ed71f223551ee376937f3f92567287257ed26b7ff2093b37305478b3d1e"
    );
    assert!(receipt.signature.as_ref().unwrap().verifies(&receipt.id));
    receipt.verify().unwrap();
}

#[test]
fn tampering_is_detected() {
    let mut receipt = Receipt::from_json(&example("receipt/valid/signed.json")).unwrap();
    receipt.exit_code = 1;
    assert!(matches!(receipt.verify(), Err(Error::IdMismatch { .. })));

    let mut receipt = Receipt::from_json(&example("receipt/valid/signed.json")).unwrap();
    receipt.id = receipt.id.replace("50449e", "50449f");
    let problems = receipt.problems();
    assert!(matches!(problems[0], Error::IdMismatch { .. }));
    assert!(matches!(problems[1], Error::Signature));

    let mut receipt = Receipt::from_json(&example("receipt/valid/signed.json")).unwrap();
    let sig = receipt.signature.as_mut().unwrap();
    sig.sig = format!("A{}", &sig.sig[1..]);
    assert!(matches!(receipt.verify(), Err(Error::Signature)));
}

#[test]
fn float_is_rejected_naming_the_field() {
    let err = Receipt::from_json(&example("receipt/invalid/float-duration.json")).unwrap_err();
    assert_eq!(err.to_string(), "duration_ms: must be an integer");
}

#[test]
fn full_task_redacts_internal_only() {
    let task = Task::from_json(&example("task/valid/full.json")).unwrap();
    assert!(task.internal.is_some());
    let redacted = task.redacted();
    assert_eq!(redacted.internal, None);
    let (mut a, mut b) = (
        serde_json::to_value(&task).unwrap(),
        serde_json::to_value(&redacted).unwrap(),
    );
    a.as_object_mut().unwrap().remove("internal");
    assert_eq!(a, b.take());
    assert_ne!(task.id().unwrap(), redacted.id().unwrap());
}
