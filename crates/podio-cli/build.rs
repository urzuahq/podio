use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Writes `framework_skills.rs`: each `kit/skills/<name>/` of this repo as `(name, [(file, bytes)])`.
fn framework_skills() {
    let manifest =
        std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let root = manifest.join("../../kit/skills");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut dirs: Vec<_> = match std::fs::read_dir(&root) {
        Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(e) => {
            println!(
                "cargo:warning=no framework skills: can't read {}: {e}",
                root.display()
            );
            Vec::new()
        }
    };
    dirs.retain(|d| d.join("skill.json").is_file());
    dirs.sort();
    let mut code = String::from("&[\n");
    for d in dirs {
        let name = d
            .file_name()
            .and_then(|n| n.to_str())
            .expect("a UTF-8 skill folder name")
            .to_string();
        code.push_str(&format!("    ({name:?}, &[\n"));
        for f in ["charter.md", "skill.json", "vars.schema.json"] {
            let p = d.join(f);
            if p.is_file() {
                let abs = p.canonicalize().expect("a readable skill file");
                code.push_str(&format!(
                    "        ({f:?}, include_bytes!({:?})),\n",
                    abs.display().to_string()
                ));
            }
        }
        code.push_str("    ]),\n");
    }
    code.push_str("]\n");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo"))
        .join("framework_skills.rs");
    std::fs::write(out, code).expect("OUT_DIR is writable");
}

fn main() {
    framework_skills();
    println!("cargo:rerun-if-env-changed=PODIO_BUILD_SHA");
    let sha = std::env::var("PODIO_BUILD_SHA")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| git(&["rev-parse", "--short", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=PODIO_BUILD_SHA={sha}");
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
    // A commit moves the branch's ref, not HEAD itself.
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        if let Some(path) = git(&["rev-parse", "--git-path", &branch]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
