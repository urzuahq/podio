use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What a finished process left behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ran {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    pub(crate) fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fail {
    Timeout,
    Spawn(String),
}

/// One process to run: its argv, what goes on stdin, and how long it may take.
#[derive(Debug, Clone, Default)]
pub(crate) struct Call {
    pub argv: Vec<String>,
    pub stdin: Option<String>,
    pub timeout: Option<Duration>,
}

impl Call {
    pub(crate) fn new<S: AsRef<str>>(argv: &[S]) -> Call {
        Call {
            argv: argv.iter().map(|a| a.as_ref().to_string()).collect(),
            ..Call::default()
        }
    }

    pub(crate) fn stdin(mut self, text: impl Into<String>) -> Call {
        self.stdin = Some(text.into());
        self
    }

    pub(crate) fn timeout(mut self, t: Duration) -> Call {
        self.timeout = Some(t);
        self
    }
}

/// Every process these commands start goes through here, so tests can stand in for the hosts.
pub(crate) trait Sys: Sync {
    fn run(&self, call: &Call) -> Result<Ran, Fail>;
}

#[derive(Debug)]
pub(crate) struct Real;

impl Sys for Real {
    fn run(&self, call: &Call) -> Result<Ran, Fail> {
        run(call)
    }
}

fn reader(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

fn kill_group(pid: u32) {
    // SAFETY: signals the process group this call created; no memory is touched.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

fn run(call: &Call) -> Result<Ran, Fail> {
    let (program, args) = call
        .argv
        .split_first()
        .ok_or_else(|| Fail::Spawn("nothing to run".into()))?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(if call.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| Fail::Spawn(format!("{program}: {e}")))?;
    if let (Some(text), Some(mut pipe)) = (call.stdin.clone(), child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = reader(child.stdout.take().expect("stdout is piped"));
    let err = reader(child.stderr.take().expect("stderr is piped"));
    let deadline = call.timeout.map(|t| Instant::now() + t);
    let give_up = |child: &mut std::process::Child| {
        kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
        Err(Fail::Timeout)
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if deadline.is_some_and(|d| Instant::now() >= d) => {
                return give_up(&mut child)
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(Fail::Spawn(e.to_string())),
        }
    };
    let wait = |rx: &mpsc::Receiver<String>| match deadline {
        Some(d) => rx
            .recv_timeout(d.saturating_duration_since(Instant::now()))
            .ok(),
        None => rx.recv().ok(),
    };
    // A grandchild holding the pipes past the deadline counts as the call hanging.
    let (Some(stdout), Some(stderr)) = (wait(&out), wait(&err)) else {
        return give_up(&mut child);
    };
    Ok(Ran {
        code: status.code(),
        stdout,
        stderr,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn output_and_exit_code_come_back() {
        let r = Real
            .run(&Call::new(&["sh", "-c", "cat; echo err >&2; exit 3"]).stdin("in"))
            .unwrap();
        assert_eq!(r.code, Some(3));
        assert_eq!(r.stdout, "in");
        assert_eq!(r.stderr, "err\n");
    }

    #[test]
    fn a_slow_call_times_out() {
        let started = Instant::now();
        let r = Real.run(&Call::new(&["sh", "-c", "sleep 30"]).timeout(Duration::from_millis(200)));
        assert_eq!(r, Err(Fail::Timeout));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_missing_program_is_a_spawn_failure() {
        assert!(matches!(
            Real.run(&Call::new(&["/nonexistent/podio-test"])),
            Err(Fail::Spawn(_))
        ));
    }
}
