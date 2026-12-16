//! What to publish: `podio publish` names the skill (`publish.types.<type>.skill`, else
//! `publish.skill`) that hosts a path. podio hosts nothing itself.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{json, Map, Value};

use super::common::{invalid, out, Res};
use crate::scope::Ctx;
use crate::settings;

const BUILT_IN: [&str; 2] = ["page", "file"];

#[derive(clap::Args)]
pub(crate) struct Args {
    path: String,
    /// page or file, or a type added with `publish.types.<type>.skill`; default from the path.
    #[arg(long = "type", value_name = "TYPE")]
    kind: Option<String>,
    /// How long it stays up: a whole number and m, h or d (30m, 24h, 7d).
    #[arg(long, value_name = "DURATION")]
    expires: Option<String>,
    /// private (tailnet only) or public (internet).
    #[arg(long, value_parser = ["private", "public"])]
    visibility: Option<String>,
}

fn setting(meta: &Map<String, Value>, key: &str) -> Value {
    settings::resolve(key, None, meta).map_or_else(|_| settings::default_value(key), |r| r.value)
}

fn skill_of(meta: &Map<String, Value>, key: &str) -> Option<String> {
    settings::resolve(key, None, meta)
        .ok()
        .and_then(|r| r.value.as_str().map(str::to_string))
}

fn infer(path: &Path) -> &'static str {
    let html = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    if (path.is_file() && html) || path.join("index.html").is_file() {
        "page"
    } else {
        "file"
    }
}

fn refuse(reason: String) -> ExitCode {
    out(&json!({"published": false, "reason": reason}));
    ExitCode::from(3)
}

fn is_span(d: &str) -> bool {
    d.ends_with(['m', 'h', 'd']) && settings::number(&Value::from(d)).is_some()
}

fn is_name(t: &str) -> bool {
    t.starts_with(|c: char| c.is_ascii_alphanumeric())
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(super) fn run(a: &Args, ctx: &Ctx) -> Res<ExitCode> {
    if let Some(d) = a.expires.as_deref().filter(|d| !is_span(d)) {
        return Ok(refuse(format!(
            "{d:?} isn't a duration: use a whole number and m, h or d, like 30m, 24h or 7d"
        )));
    }
    let Ok(full) = std::fs::canonicalize(&a.path) else {
        return Ok(refuse(format!("{} doesn't exist", a.path)));
    };
    let kind = a.kind.clone().unwrap_or_else(|| infer(&full).to_string());
    if !is_name(&kind) {
        return Ok(refuse(format!(
            "{kind:?} isn't a type name: use letters, digits, - and _"
        )));
    }
    let meta = settings::scope_meta(ctx).map_err(|e| invalid(&e))?;
    let typed = skill_of(&meta, &format!("publish.types.{kind}.skill"));
    if typed.is_none() && !BUILT_IN.contains(&kind.as_str()) {
        return Ok(refuse(format!(
            "unknown publish type {kind}: page and file are built in; add one with podio config publish.types.{kind}.skill=<skill>"
        )));
    }
    let Some(skill) = typed.or_else(|| skill_of(&meta, "publish.skill")) else {
        return Ok(refuse(format!(
            "no publish skill is set: podio config publish.skill=<skill> (or publish.types.{kind}.skill=<skill>)"
        )));
    };
    let visibility = a.visibility.clone().unwrap_or_else(|| {
        setting(&meta, "publish.visibility")
            .as_str()
            .unwrap_or("private")
            .to_string()
    });
    let expires = match &a.expires {
        Some(d) => Value::from(d.as_str()),
        None if visibility == "public" => setting(&meta, "publish.public_expires"),
        None => setting(&meta, "publish.expires"),
    };
    out(&json!({"publish": {
        "skill": skill,
        "type": kind,
        "path": full.display().to_string(),
        "expires": expires,
        "visibility": visibility,
    }}));
    Ok(ExitCode::SUCCESS)
}
