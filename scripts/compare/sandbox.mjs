// The box an agent's tools work in: the job's files, a Rust toolchain and the crates it needs, no
// network, and nothing else of this machine.

import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

export function boxArgs({ work, readOnly = false, home = homedir(), toolchain = "1.87.0-x86_64-unknown-linux-gnu" }) {
  const set = {
    HOME: "/home/agent", PATH: "/rust/bin:/usr/bin:/bin", LANG: "C.UTF-8",
    CARGO_HOME: "/cargo", CARGO_NET_OFFLINE: "true", CARGO_BUILD_JOBS: "4",
    GIT_AUTHOR_NAME: "agent", GIT_AUTHOR_EMAIL: "agent@example.com",
    GIT_COMMITTER_NAME: "agent", GIT_COMMITTER_EMAIL: "agent@example.com",
  };
  return [
    "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
    "--ro-bind", "/usr", "/usr",
    "--symlink", "usr/bin", "/bin", "--symlink", "usr/sbin", "/sbin",
    "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
    "--ro-bind", "/etc/alternatives", "/etc/alternatives",
    "--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache",
    "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/home/agent",
    "--ro-bind", join(home, ".rustup/toolchains", toolchain), "/rust",
    "--dir", "/cargo",
    "--ro-bind", join(home, ".cargo/registry"), "/cargo/registry",
    readOnly ? "--ro-bind" : "--bind", work, "/work",
    "--chdir", "/work",
    ...Object.entries(set).flatMap(([k, v]) => ["--setenv", k, v]),
  ];
}

/// Runs `argv` in the box; its processes end with it, or at `timeoutMs`.
export function inBox(box, argv, { stdin = "", timeoutMs = 600_000, keep = 30_000 } = {}) {
  return new Promise((resolve) => {
    const child = spawn("nice", ["bwrap", ...boxArgs(box), ...argv], { detached: true, env: { PATH: process.env.PATH } });
    let out = "";
    let dropped = 0;
    let late = false;
    const take = (b) => {
      const s = b.toString();
      const room = Math.max(0, keep - out.length);
      out += s.slice(0, room);
      dropped += Math.max(0, s.length - room);
    };
    child.stdout.on("data", take);
    child.stderr.on("data", take);
    child.stdin.on("error", () => {});
    child.stdin.end(stdin);
    const timer = setTimeout(() => {
      late = true;
      try { process.kill(-child.pid, "SIGKILL"); } catch {}
    }, timeoutMs);
    child.on("error", (e) => { clearTimeout(timer); resolve({ code: -1, out: String(e), dropped: 0, late }); });
    child.on("close", (code) => { clearTimeout(timer); resolve({ code, out, dropped, late }); });
  });
}
