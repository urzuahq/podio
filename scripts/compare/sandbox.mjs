// Two boxes, one in the other. Claude Code runs in the outer one: it has the network and the login
// in its environment, and of this machine's files only what the job needs. An agent's tools work in
// the inner one, which has no network and no login either.

import { spawn } from "node:child_process";
import { mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { StringDecoder } from "node:string_decoder";
import { fileURLToPath } from "node:url";

const TOOLCHAIN = join(homedir(), ".rustup/toolchains/1.87.0-x86_64-unknown-linux-gnu");
const CRATES = join(homedir(), ".cargo/registry");
const HERE = fileURLToPath(new URL(".", import.meta.url));

const SYSTEM = [
  "--ro-bind", "/usr", "/usr",
  "--symlink", "usr/bin", "/bin", "--symlink", "usr/sbin", "/sbin",
  "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
  "--ro-bind", "/etc/alternatives", "/etc/alternatives",
  "--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache",
  "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
];

/// The inner box. Inside the outer one the same things have other names, which it is told.
export function boxArgs({ work, readOnly = false, toolchain = TOOLCHAIN, crates = CRATES }) {
  const set = {
    HOME: "/home/agent", PATH: "/rust/bin:/usr/bin:/bin", LANG: "C.UTF-8",
    CARGO_HOME: "/cargo", CARGO_NET_OFFLINE: "true", CARGO_BUILD_JOBS: "4",
    GIT_AUTHOR_NAME: "agent", GIT_AUTHOR_EMAIL: "agent@example.com",
    GIT_COMMITTER_NAME: "agent", GIT_COMMITTER_EMAIL: "agent@example.com",
  };
  return [
    "--unshare-all", "--die-with-parent", "--new-session", "--clearenv", ...SYSTEM,
    "--dir", "/home/agent",
    "--ro-bind", toolchain, "/rust", "--dir", "/cargo", "--ro-bind", crates, "/cargo/registry",
    readOnly ? "--ro-bind" : "--bind", work, "/work", "--chdir", "/work",
    ...Object.entries(set).flatMap(([k, v]) => ["--setenv", k, v]),
  ];
}

/// An empty folder for a job's files. An agent can find out what it is called on this machine, so the
/// name says nothing about the job or the arm.
export function jobFolder() {
  return mkdtempSync("/var/tmp/job-");
}

/// The most output tokens of one answer. Claude Code lets an agent go on after an answer that was cut.
export const ANSWER = 32_000;

/// What of the environment goes into the outer box: the login, and nothing that names this machine.
const KEPT = ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL"];

const quoted = (s) => `'${s.replaceAll("'", "'\\''")}'`;

/// Writes the program that the login command finds where it expects Claude Code. It clears the
/// environment but for the login, and starts the real one in the outer box. The login is never in
/// a command line, which every process of the machine could read.
export function writeLauncher(file, { program, settings, work, readOnly }) {
  const passwd = join(dirname(file), "passwd");
  writeFileSync(passwd, `agent:x:${process.getuid()}:${process.getgid()}::/agent:/bin/bash\n`);
  const set = {
    HOME: "/agent", PATH: "/app/node:/usr/bin:/bin", LANG: "C.UTF-8", CLAUDE_CONFIG_DIR: "/agent",
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_AUTOUPDATER: "1", ENABLE_TOOL_SEARCH: "false",
    // Without these it goes on with another model when one is refused or busy.
    CLAUDE_CODE_DISABLE_REFUSAL_FALLBACK: "1", CLAUDE_CODE_NO_MODEL_FALLBACK: "1",
    MCP_TOOL_TIMEOUT: "1260000", CLAUDE_CODE_MAX_OUTPUT_TOKENS: String(ANSWER),
  };
  const box = [
    "--die-with-parent", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--hostname", "box", "--new-session", ...SYSTEM,
    "--ro-bind", realpathSync("/etc/resolv.conf"), "/etc/resolv.conf", "--ro-bind", "/etc/hosts", "/etc/hosts",
    "--ro-bind", "/etc/nsswitch.conf", "/etc/nsswitch.conf", "--ro-bind", "/etc/ssl", "/etc/ssl", "--ro-bind", passwd, "/etc/passwd",
    "--ro-bind", realpathSync(program), "/app/claude", "--ro-bind", dirname(process.execPath), "/app/node", ...["tools.mjs", "sandbox.mjs"].flatMap((f) => ["--ro-bind", join(HERE, f), `/app/tools/${f}`]),
    "--ro-bind", TOOLCHAIN, "/rust", "--ro-bind", CRATES, "/crates",
    readOnly ? "--ro-bind" : "--bind", work, "/work", "--bind", settings, "/agent", "--chdir", "/agent",
    ...Object.entries(set).flatMap(([k, v]) => ["--setenv", k, v]),
  ];
  const lines = [
    "#!/bin/bash",
    `for v in $(compgen -e); do case " ${KEPT.join(" ")} " in *" $v "*) ;; *) unset "$v" ;; esac; done`,
    `exec /usr/bin/bwrap ${box.map(quoted).join(" ")} /app/claude "$@"`,
  ];
  writeFileSync(file, lines.join("\n") + "\n", { mode: 0o755 });
}

/// Everything an agent starts, its login command too, shares one process namespace. The kernel ends
/// it with its first process, and that one with the runner: nothing goes on without a meter, however
/// the runner dies. In it, `launcher` lies over the place where the login command finds Claude Code.
export function tiedArgs({ launcher, place }) {
  return [
    "--die-with-parent", "--unshare-pid", "--dev-bind", "/", "/", "--proc", "/proc",
    "--overlay-src", dirname(place), "--overlay-src", dirname(launcher), "--ro-overlay", dirname(place),
  ];
}

/// Runs `argv` in the box; its processes end with it, or at `timeoutMs`. `out` is what it printed, up
/// to `keep` characters; `stdout` is the bytes of its output, whole unless `dropped` isn't 0.
export function inBox(box, argv, { stdin = "", timeoutMs = 600_000, keep = 30_000 } = {}) {
  return new Promise((resolve) => {
    const child = spawn("nice", ["bwrap", ...boxArgs(box), ...argv], { detached: true, env: { PATH: process.env.PATH } });
    let out = "";
    let dropped = 0;
    let late = false;
    const bytes = [];
    const add = (s) => {
      const room = Math.max(0, keep - out.length);
      out += s.slice(0, room);
      dropped += Math.max(0, s.length - room);
    };
    // A character can be split between two pieces of a stream.
    for (const stream of [child.stdout, child.stderr]) {
      const text = new StringDecoder("utf8");
      stream.on("data", (b) => {
        if (stream === child.stdout && dropped === 0) bytes.push(b);
        add(text.write(b));
      });
      stream.on("end", () => add(text.end()));
    }
    child.stdin.on("error", () => {});
    child.stdin.end(stdin);
    const timer = setTimeout(() => {
      late = true;
      try { process.kill(-child.pid, "SIGKILL"); } catch {}
    }, timeoutMs);
    child.on("error", (e) => { clearTimeout(timer); resolve({ code: -1, out: String(e), stdout: Buffer.alloc(0), dropped: 0, late }); });
    child.on("close", (code) => { clearTimeout(timer); resolve({ code, out, stdout: Buffer.concat(bytes), dropped, late }); });
  });
}
