//! `podio launch`: start a T3 thread with a tier's filled prompt, mark it so the prompt hook can
//! re-load the prompt after compaction, and optionally add it to the roster.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::exec::{Call, Fail, Ran, Sys};
use super::{out, Exit, Result};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    tier: String,
    /// The tier's variables: a JSON file, or `-` for stdin.
    #[arg(long)]
    vars: String,
    #[arg(long)]
    project: String,
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    provider: Option<String>,
    #[arg(long)]
    model: Option<String>,
    /// Model option, repeatable.
    #[arg(long = "option", value_name = "ID=VALUE")]
    options: Vec<String>,
    /// Branch, tag or commit for a new worktree (not a path).
    #[arg(long, value_name = "REF")]
    worktree: Option<String>,
    #[arg(long)]
    dry_run: bool,
    /// Also add the thread to the scope's roster (needs the scope's state on this machine).
    #[arg(long, value_name = "NAME")]
    roster: Option<String>,
    /// Run a kit skill's charter (domain only). The person approves the launch on the page first.
    #[arg(long, value_name = "NAME")]
    skill: Option<String>,
    /// The decision in which the person approved this skill launch on the page.
    #[arg(long, value_name = "DECISION", requires = "skill")]
    approved: Option<String>,
    /// Record the launch mark for a thread already running, one started before `podio launch`,
    /// so the prompt hook re-loads its instructions. Starts no thread and sends nothing.
    #[arg(long, value_name = "THREAD", conflicts_with_all = ["skill", "worktree", "roster", "title", "provider", "model"])]
    adopt: Option<String>,
}

fn self_exe() -> Result<String> {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .map_err(|e| format!("can't find this binary: {e}"))
}

fn ran(sys: &dyn Sys, call: &Call) -> Result<Ran> {
    sys.run(call).map_err(|e| match e {
        Fail::Timeout => format!("{} timed out", call.argv.join(" ")),
        Fail::Spawn(e) => e,
    })
}

/// The tier's filled prompt, from `podio prompt`, so launch fills exactly what `prompt` prints.
fn render(
    sys: &dyn Sys,
    tier: &str,
    vars: &str,
    stdin: Option<&str>,
    skill: Option<&Skilled>,
) -> std::result::Result<String, Exit> {
    let mut argv = vec![
        self_exe()?,
        "prompt".into(),
        tier.into(),
        "--vars".into(),
        vars.into(),
    ];
    if let Some(s) = skill {
        argv.extend([
            "--skill".into(),
            s.ask.skill.name.clone(),
            "--skill-version".into(),
            s.ask.skill.version.to_string(),
            "--skill-hash".into(),
            s.ask.skill_hash.clone(),
        ]);
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let mut call = Call::new(&argv);
    if let Some(s) = stdin {
        call = call.stdin(s);
    }
    let r = ran(sys, &call)?;
    if r.ok() {
        return Ok(r.stdout);
    }
    eprint!("{}", r.stderr);
    Err(Exit {
        code: r
            .code
            .and_then(|c| u8::try_from(c).ok())
            .filter(|c| *c != 0)
            .unwrap_or(1),
        message: None,
    })
}

fn t3_bin() -> Result<PathBuf> {
    super::which("t3", &[".local/bin/t3", ".t3/bin/t3"]).ok_or_else(|| "t3 CLI not found".into())
}

fn absolute(p: &str) -> PathBuf {
    let p = Path::new(p);
    p.canonicalize()
        .unwrap_or_else(|_| std::env::current_dir().map_or_else(|_| p.to_path_buf(), |d| d.join(p)))
}

fn expand(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), super::home()) {
        (Some(rest), Ok(h)) => h.join(rest),
        _ if p == "~" => super::home().unwrap_or_else(|_| PathBuf::from(p)),
        _ => PathBuf::from(p),
    }
}

fn start_argv(a: &Args, t3: &Path) -> Result<Vec<String>> {
    let mut argv = vec![
        t3.display().to_string(),
        "thread".into(),
        "start".into(),
        a.project.clone(),
        "-".into(),
        "--json".into(),
    ];
    if let Some(t) = a.title.as_ref().filter(|t| !t.is_empty()) {
        argv.extend(["--title".into(), t.clone()]);
    }
    let (provider, model) = (
        a.provider.as_ref().filter(|p| !p.is_empty()),
        a.model.as_ref().filter(|m| !m.is_empty()),
    );
    if provider.is_some() || model.is_some() {
        let (Some(p), Some(m)) = (provider, model) else {
            return Err("--provider and --model go together".into());
        };
        argv.extend(["--provider".into(), p.clone(), "--model".into(), m.clone()]);
    }
    if !a.options.is_empty() && model.is_none() {
        return Err("--option needs --provider and --model".into());
    }
    for o in &a.options {
        argv.extend(["--option".into(), o.clone()]);
    }
    if let Some(w) = a.worktree.as_ref().filter(|w| !w.is_empty()) {
        if w.starts_with(['/', '~', '.']) || expand(w).exists() {
            return Err(format!(
                "--worktree takes the branch, tag or commit to base a new worktree on, not a path: {}",
                crate::records::common::repr(w)
            ));
        }
        argv.extend(["--worktree".into(), w.clone()]);
    }
    Ok(argv)
}

fn thread_id(started: &Map<String, Value>) -> Option<String> {
    ["threadId", "id", "thread_id"]
        .iter()
        .filter_map(|k| started.get(*k))
        .find_map(|v| match v {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
}

pub(crate) fn markable(id: &str) -> bool {
    let n = id.chars().count();
    (1..=200).contains(&n)
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'))
}

/// `podio launch --adopt`: writes the marks file `podio launch` would have written for a thread
/// started before it, after checking the vars render. The vars must sit in the launch folder, as
/// the hook reads only those; a skill thread needs a real launch, since its approval binds there.
fn adopt(sys: &dyn Sys, a: &Args, thread: &str) -> std::result::Result<(), Exit> {
    if !markable(thread) {
        return Err(format!("{thread}: not a thread id").into());
    }
    if a.vars == "-" {
        return Err("--adopt needs --vars FILE: the hook re-reads it on every reload".into());
    }
    let vars = absolute(&a.vars);
    if !crate::skill::vars_in_launch_folder(&vars, None) {
        return Err(format!(
            "{}: --adopt takes vars under <config root>/launch/, the only ones the prompt hook reads",
            vars.display()
        )
        .into());
    }
    render(sys, &a.tier, &vars.display().to_string(), None, None)?;
    let mark = json!({
        "tier": a.tier,
        "vars": vars.display().to_string(),
        "cwd": absolute(&expand(&a.project).display().to_string()).display().to_string(),
        "thread": thread,
        "at": crate::records::clock::iso_local(crate::records::clock::now_secs()),
        "adopted": true,
    });
    let dir = marks_dir()?;
    let file = dir.join(format!("{}.json", thread.replace(':', "_")));
    // Only an earlier adoption may be replaced: a launch's mark can carry a skill and its approval,
    // which a plain tier mark would silently drop.
    let existing = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(format!(
                "{}: {e}; not replacing a mark it can't read",
                file.display()
            )
            .into())
        }
    };
    if let Some(text) = existing {
        // A file that doesn't parse may be a cut-off launch mark with a skill: say so and keep it.
        let Ok(old) = serde_json::from_str::<Value>(&text) else {
            return Err(format!(
                "{}: not a valid mark; check it was no podio launch's, remove it, then adopt",
                file.display()
            )
            .into());
        };
        if old.get("adopted") != Some(&Value::Bool(true)) {
            return Err(format!(
                "{thread} already has a mark from podio launch ({}); --adopt replaces only an earlier --adopt",
                file.display()
            )
            .into());
        }
    }
    if a.dry_run {
        out(&json!({"thread": thread, "marks_file": file.display().to_string(), "mark": mark}));
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    super::status::atomic_write(&file, &mark)?;
    out(&json!({"thread": thread, "marks_file": file.display().to_string(), "adopted": true}));
    Ok(())
}

/// Where launched threads' marks live, read by the prompt and guard hooks: `<state root>/marks`.
pub(crate) fn marks_dir() -> Result<PathBuf> {
    Ok(crate::paths::state_root()?.join("marks"))
}

fn local_env() -> Option<String> {
    let text =
        std::fs::read_to_string(super::home().ok()?.join(".t3/userdata/environment-id")).ok()?;
    Some(text.trim().to_string()).filter(|s| !s.is_empty())
}

/// A skill launch the person approved: what it runs and the decision that approved it.
struct Skilled {
    ask: crate::skill::LaunchAsk,
    decision: String,
}

impl Skilled {
    /// Uses the approval up, once the prompt rendered and just before the thread starts.
    fn take(&self, ctx: &Ctx) -> std::result::Result<(), Exit> {
        crate::skill::snapshot(ctx, &self.ask.skill)?;
        crate::records::write(ctx, |st, _| {
            crate::skill::take_launch(st, &self.decision, &self.ask, true)
        })
        .map_err(store_err)
    }
}

fn store_err(e: podio_state::Error) -> Exit {
    match e {
        podio_state::Error::Invalid { message, .. } if !message.is_empty() => Exit::from(message),
        e => Exit::from(e.to_string()),
    }
}

/// A skill launch waits for the person: without `--approved` it opens the decision and stops;
/// with it, the decision must have approved exactly this launch on the page, and is used up.
fn skill_gate(ctx: &Ctx, a: &Args, name: &str) -> std::result::Result<Option<Skilled>, Exit> {
    if a.tier != "domain" {
        return Err(format!("skills are for domains, not {}", a.tier).into());
    }
    if a.vars == "-" {
        return Err(
            "a skill launch reads its vars from a file, so a re-render can check them: --vars FILE"
                .into(),
        );
    }
    match crate::records::actor(ctx).map_err(store_err)? {
        podio_state::Actor::Central => {}
        other => {
            return Err(format!("{other} may not launch a skill domain: it is central's").into())
        }
    }
    ctx.scope()?;
    if !ctx.store_path()?.exists() {
        return Err(
            "a skill launch needs the scope's store on this machine: run it on central's".into(),
        );
    }
    let skill = crate::skill::from_kit(name)?;
    let meta = crate::settings::scope_meta(ctx)?;
    if let Some((v, h)) = crate::skill::pin_of(&meta, name) {
        if h != skill.files_hash() {
            return Err(format!(
                "the {name} skill is v{} but this scope pins v{v}, and the files differ: podio skill update {name}",
                skill.version
            )
            .into());
        }
    }
    let p = &a.project;
    let relative =
        (p.contains('/') || p == "." || p == "..") && !p.starts_with('/') && !p.starts_with("~/");
    if relative {
        return Err(format!("a skill launch's --project is an absolute path or a project name, so the one the person approves is the one that starts: not {p}").into());
    }
    let vars_path = absolute(&a.vars);
    if vars_path
        .display()
        .to_string()
        .chars()
        .any(char::is_whitespace)
    {
        return Err("a skill launch's vars path can't hold whitespace: the launch mark carries it as one word".into());
    }
    let (vars_text, common_text) = crate::skill::launch_texts(&vars_path, ctx.scope()?)?;
    let ask = crate::skill::LaunchAsk {
        kit: skill.origin.clone(),
        start: json!({
            "title": a.title, "provider": a.provider, "model": a.model,
            "options": a.options, "worktree": a.worktree,
        }),
        skill_hash: skill.launch_hash(
            vars_text.as_bytes(),
            common_text.as_deref().map(str::as_bytes),
        ),
        skill,
        vars: vars_path.display().to_string(),
        vars_text,
        common_text,
        project: a.project.clone(),
        roster: a.roster.clone(),
    };
    let Some(id) = &a.approved else {
        if a.dry_run {
            out(&json!({"skill": name, "needs_approval": true}));
            return Ok(None);
        }
        let id = crate::records::write(ctx, |st, _| crate::skill::ask_launch(st, &ask))
            .map_err(store_err)?;
        out(&json!({
            "awaiting_page": {"decision": id},
            "skill": name,
            "next": format!("The person approves this launch on the status page; then run the same command with --approved {}. Run `podio build` and give them the link.", crate::records::common::py_str(Some(&id))),
        }));
        return Ok(None);
    };
    let scope_dir = crate::skill::scope_dir(ctx)?;
    crate::records::write(ctx, |st, _| {
        crate::records::config::apply_page_policies(st, &scope_dir)?;
        crate::skill::take_launch(st, id, &ask, false)
    })
    .map_err(store_err)?;
    Ok(Some(Skilled {
        ask,
        decision: id.clone(),
    }))
}

pub(super) fn run(sys: &dyn Sys, ctx: &Ctx, a: &Args) -> std::result::Result<(), Exit> {
    if a.tier == "handoff" {
        return Err("handoff is a message, not a thread: podio prompt handoff --vars FILE | podio send <thread> --kind request -".into());
    }
    if let Some(thread) = &a.adopt {
        return adopt(sys, a, thread);
    }
    let skilled = match &a.skill {
        None => None,
        Some(name) => match skill_gate(ctx, a, name)? {
            Some(s) => Some(s),
            None => return Ok(()),
        },
    };
    let from_file = a.vars != "-";
    let stdin = if from_file {
        None
    } else {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("stdin: {e}"))?;
        Some(s)
    };
    let vars_path = skilled
        .as_ref()
        .map_or_else(|| absolute(&a.vars), |s| PathBuf::from(&s.ask.vars));
    let vars_arg = if skilled.is_some() {
        vars_path.display().to_string()
    } else {
        a.vars.clone()
    };
    let mut text = render(sys, &a.tier, &vars_arg, stdin.as_deref(), skilled.as_ref())?;
    let marked_skill = skilled.as_ref().map(|s| {
        (
            s.ask.skill.name.as_str(),
            s.ask.skill.version,
            s.ask.skill_hash.as_str(),
        )
    });
    if from_file {
        let mark =
            crate::prompt::mark_text(&a.tier, &vars_path.display().to_string(), marked_skill);
        text = format!("{mark}\n{text}");
    }
    let argv = start_argv(a, &t3_bin()?)?;
    if a.dry_run {
        out(&json!({"argv": argv, "prompt_chars": text.chars().count()}));
        return Ok(());
    }
    if let Some(s) = &skilled {
        s.take(ctx)?;
    }
    let r = ran(sys, &Call::new(&argv).stdin(text))?;
    if !r.ok() {
        let why = if r.stderr.trim().is_empty() {
            r.stdout.trim()
        } else {
            r.stderr.trim()
        };
        return Err(format!("t3 thread start failed: {why}").into());
    }
    let mut started = if let Ok(Value::Object(o)) = serde_json::from_str::<Value>(&r.stdout) {
        o
    } else {
        let mut o = Map::new();
        o.insert("output".into(), json!(r.stdout.trim()));
        o
    };
    let id = thread_id(&started);
    if let Some(id) = id.as_deref().filter(|i| from_file && markable(i)) {
        let mut mark = json!({
            "tier": a.tier,
            "vars": vars_path.display().to_string(),
            "cwd": absolute(&expand(&a.project).display().to_string()).display().to_string(),
            "thread": id,
            "at": crate::records::clock::iso_local(crate::records::clock::now_secs()),
        });
        if let (Some((n, v, h)), Some(s)) = (marked_skill, &skilled) {
            mark["skill"] = json!(n);
            mark["skill_version"] = json!(v);
            mark["skill_hash"] = json!(h);
            mark["scope"] = json!(ctx.scope()?);
            mark["decision"] = json!(s.decision);
        }
        let dir = marks_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        super::status::atomic_write(&dir.join(format!("{}.json", id.replace(':', "_"))), &mark)?;
    }
    if let Some(s) = &skilled {
        let bound = match id.as_deref().filter(|i| markable(i)) {
            Some(i) => {
                crate::records::write(ctx, |st, _| crate::skill::record_thread(st, &s.decision, i))
                    .map_err(|e| store_err(e).message.unwrap_or_default())
            }
            None => Err("t3 returned no thread id to bind the approval to".to_string()),
        };
        if let Err(e) = bound {
            started.insert(
                "skill_unbound".into(),
                json!(match id.as_deref().filter(|i| markable(i)) {
                    Some(i) => format!(
                        "{e}; the hook refuses to re-render this thread's skill until podio skill bind {} {i}",
                        s.decision
                    ),
                    None => format!("{e}; the hook will refuse to re-render this thread's skill"),
                }),
            );
        }
    }
    if let Some(name) = &a.roster {
        let mut roster = vec![
            self_exe()?,
            "thread".into(),
            "add".into(),
            name.clone(),
            "--tier".into(),
            a.tier.clone(),
            "--machine".into(),
            crate::proof::hostname(),
        ];
        if let Some(s) = ctx.scope.as_ref().filter(|s| !s.is_empty()) {
            roster.extend(["--scope".into(), s.clone()]);
        }
        let env = local_env();
        if let Some(id) = &id {
            roster.extend(["--id".into(), id.clone()]);
        }
        if let Some(e) = &env {
            roster.extend(["--env".into(), e.clone()]);
        }
        if let (Some(id), Some(e)) = (&id, &env) {
            roster.extend(["--link".into(), format!("t3-thread://v2/{e}/{id}")]);
        }
        let added = match sys.run(&Call::new(&roster)) {
            Ok(r) if r.ok() => json!(name),
            Ok(r) => json!(format!("not added: {}", r.stderr.trim())),
            Err(Fail::Timeout) => json!("not added: timed out"),
            Err(Fail::Spawn(e)) => json!(format!("not added: {e}")),
        };
        if let (Some(s), true, Some(tid)) = (&skilled, added == json!(name), &id) {
            let recorded = crate::records::write(ctx, |st, _| {
                crate::skill::set_row(
                    st,
                    name,
                    tid,
                    (&s.ask.skill.name, s.ask.skill.version, &s.ask.skill_hash),
                )
            });
            if let Err(e) = recorded {
                started.insert(
                    "skill_row".into(),
                    json!(format!(
                        "not recorded: {}",
                        store_err(e).message.unwrap_or_default()
                    )),
                );
            }
        }
        started.insert("roster".into(), added);
    }
    if let Some(s) = &skilled {
        started.insert(
            "skill".into(),
            json!({"name": s.ask.skill.name, "version": s.ask.skill.version, "skill_hash": s.ask.skill_hash}),
        );
        if a.roster.is_none() {
            started.insert("skill_next".into(), json!("Point the roster row at this thread (podio thread set <name> thread_id=<thread>), then podio skill reload <name> records the skill on it."));
        }
    }
    started.insert(
        "next".into(),
        json!("In the T3 app, set this thread to full access and pin it; t3 thread start sets neither."),
    );
    out(&Value::Object(started));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(extra: &[&str]) -> Args {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct P {
            #[command(flatten)]
            a: Args,
        }
        let mut argv = vec!["x", "domain", "--vars", "v.json", "--project", "p"];
        argv.extend(extra);
        P::parse_from(argv).a
    }

    #[test]
    fn flags_become_t3_arguments() {
        let a = args(&[
            "--title",
            "API",
            "--provider",
            "claude",
            "--model",
            "opus",
            "--option",
            "effort=high",
            "--worktree",
            "main",
        ]);
        let argv = start_argv(&a, Path::new("/bin/t3")).unwrap();
        assert_eq!(
            argv,
            [
                "/bin/t3",
                "thread",
                "start",
                "p",
                "-",
                "--json",
                "--title",
                "API",
                "--provider",
                "claude",
                "--model",
                "opus",
                "--option",
                "effort=high",
                "--worktree",
                "main"
            ]
        );
    }

    #[test]
    fn half_a_model_choice_or_a_worktree_path_is_refused() {
        let t3 = Path::new("/bin/t3");
        assert_eq!(
            start_argv(&args(&["--model", "opus"]), t3).unwrap_err(),
            "--provider and --model go together"
        );
        assert_eq!(
            start_argv(&args(&["--option", "a=b"]), t3).unwrap_err(),
            "--option needs --provider and --model"
        );
        assert!(start_argv(&args(&["--worktree", "./x"]), t3)
            .unwrap_err()
            .starts_with("--worktree takes the branch"));
    }

    #[test]
    fn only_plain_thread_ids_are_marked() {
        assert!(markable("mcp:36b2-a.b_c"));
        assert!(!markable("../x"));
        assert!(!markable(""));
        assert!(!markable(&"a".repeat(201)));
    }
}
