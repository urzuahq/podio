"use strict";
(() => {
  let me = null;
  const $ = (s, el = document) => el.querySelector(s);
  const session = {
    get(k) { try { return sessionStorage.getItem(k); } catch (_) { return null; } },
    set(k, v) { try { sessionStorage.setItem(k, v); } catch (_) {} },
    del(k) { try { sessionStorage.removeItem(k); } catch (_) {} },
  };
  const parse = (s, d) => { try { const v = JSON.parse(s); return v == null ? d : v; } catch (_) { return d; } };
  const THEMES = ["auto", "dark", "light"];
  function savedTheme() {
    try { const t = localStorage.getItem("theme"); return THEMES.includes(t) ? t : "auto"; } catch (_) { return "auto"; }
  }
  function applyTheme(t) {
    if (t === "auto") delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = t;
  }
  applyTheme(savedTheme());
  function setupTheme() {
    const b = $("#theme");
    if (!b) return;
    const label = () => { b.textContent = "Theme: " + savedTheme(); };
    label();
    b.onclick = () => {
      const next = THEMES[(THEMES.indexOf(savedTheme()) + 1) % THEMES.length];
      try { localStorage.setItem("theme", next); } catch (_) {}
      applyTheme(next);
      b.textContent = "Theme: " + next;
    };
  }

  const OPEN_KEY = "podio.open", SCROLL_KEY = "podio.scroll", NOTICE_KEY = "podio.notices";
  let openMap = parse(session.get(OPEN_KEY), {});
  function saveOpen() {
    const keys = Object.keys(openMap);
    for (const k of keys.slice(0, Math.max(0, keys.length - 200))) delete openMap[k];
    session.set(OPEN_KEY, JSON.stringify(openMap));
  }
  function restoreOpen(root = document) {
    for (const d of root.querySelectorAll("details[data-key]")) {
      if (Object.prototype.hasOwnProperty.call(openMap, d.dataset.key)) d.open = !!openMap[d.dataset.key];
    }
  }
  document.addEventListener("toggle", (e) => {
    const d = e.target;
    if (!d || d.tagName !== "DETAILS" || !d.dataset.key) return;
    openMap[d.dataset.key] = d.open;
    saveOpen();
  }, true);
  function restoreScroll() {
    const y = Number(session.get(SCROLL_KEY));
    if (y > 0) window.scrollTo(0, y);
  }
  function reload() {
    session.set(SCROLL_KEY, String(Math.round(window.scrollY)));
    location.reload();
  }

  const NOTICE_MS = 60000;
  let notices = parse(session.get(NOTICE_KEY), []).filter((n) => n && n.until > Date.now());
  const shown = new Set();
  const webUrl = (u) => (typeof u === "string" && /^https?:\/\//.test(u) ? u : "");
  function saveNotices() { session.set(NOTICE_KEY, JSON.stringify(notices)); }
  function dismiss(n) {
    notices = notices.filter((x) => x !== n);
    shown.delete(n);
    saveNotices();
    renderNotices();
  }
  function renderNotices() {
    const box = $("#notices");
    if (!box) return;
    box.replaceChildren();
    for (const n of notices) {
      const d = el("div", { class: n.bad ? "notice bad" : "notice" });
      d.appendChild(el("span", {}, n.text));
      const u = webUrl(n.url);
      if (u) d.appendChild(el("a", { href: u, target: "_blank", rel: "noopener noreferrer" }, " (view)"));
      const x = el("button", { type: "button", class: "close", "aria-label": "Dismiss" }, "×");
      x.onclick = () => dismiss(n);
      d.appendChild(x);
      box.appendChild(d);
      if (!shown.has(n)) {
        shown.add(n);
        setTimeout(() => dismiss(n), Math.max(0, n.until - Date.now()));
      }
    }
  }
  function notice(text, bad, url) {
    notices.unshift({ text: String(text), bad: !!bad, url: webUrl(url), until: Date.now() + NOTICE_MS });
    notices = notices.slice(0, 8);
    saveNotices();
    renderNotices();
  }

  function rel(d) {
    const s = Math.round((Date.now() - d.getTime()) / 1000);
    const m = Math.floor(Math.abs(s) / 60);
    const span = (n, u) => (s < 0 ? "in " + n + " " + u : n + " " + u + " ago");
    if (m < 1) return "just now";
    if (m < 60) return span(m, "min");
    const hr = Math.round(m / 60);
    if (hr < 48) return span(hr, "h");
    return span(Math.round(hr / 24), "days");
  }
  function tick(root = document) {
    for (const t of root.querySelectorAll("time[datetime]")) {
      const iso = t.getAttribute("datetime");
      if (!t.dataset.rel && t.textContent !== iso) continue;
      const d = new Date(iso);
      if (isNaN(d)) continue;
      t.dataset.rel = "1";
      t.textContent = rel(d);
      t.title = d.toLocaleString();
    }
  }
  const timeEl = (iso) => el("time", { datetime: iso }, iso);
  const b64uToBuf = (s) => {
    const b = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
    return Uint8Array.from(b, (c) => c.charCodeAt(0)).buffer;
  };
  const bufToB64u = (buf) => {
    let s = "";
    for (const x of new Uint8Array(buf)) s += String.fromCharCode(x);
    return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  };
  async function post(path, body) {
    const headers = { "Content-Type": "application/json", "X-Podio": "1" };
    if (me && me.csrf) headers["X-Podio-Csrf"] = me.csrf;
    const r = await fetch(path, { method: "POST", headers, body: JSON.stringify(body), credentials: "same-origin" });
    let out = {};
    try { out = await r.json(); } catch (_) { out = { error: "no answer" }; }
    return { ok: r.ok, status: r.status, out };
  }
  function el(tag, attrs = {}, text = "") {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    if (text) e.textContent = text;
    return e;
  }
  async function enroll() {
    const code = $("#enroll-code") ? $("#enroll-code").value : undefined;
    let label = null;
    try { label = prompt("Name this passkey (device):", navigator.platform || ""); } catch (_) {}
    if (label === null) return;
    const o = await post("/auth/register/options", {});
    if (!o.ok) return fail(o.out.error);
    const pk = o.out.options.publicKey;
    pk.challenge = b64uToBuf(pk.challenge);
    pk.user.id = b64uToBuf(pk.user.id);
    for (const c of pk.excludeCredentials || []) c.id = b64uToBuf(c.id);
    let cred;
    try { cred = await navigator.credentials.create({ publicKey: pk }); } catch (e) { return fail(String(e)); }
    const credential = {
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions: cred.getClientExtensionResults(),
      response: { clientDataJSON: bufToB64u(cred.response.clientDataJSON), attestationObject: bufToB64u(cred.response.attestationObject) },
    };
    const r = await post("/auth/register", { attempt: o.out.attempt, credential, label: label.trim() || undefined, code });
    if (!r.ok) return fail(r.out.error);
    notice("Passkey added: " + r.out.label);
    if (!me.session) return signIn();
    return whoami();
  }
  async function assertion(options) {
    const pk = options.publicKey;
    pk.challenge = b64uToBuf(pk.challenge);
    for (const c of pk.allowCredentials || []) c.id = b64uToBuf(c.id);
    const cred = await navigator.credentials.get({ publicKey: pk });
    const r0 = cred.response;
    return {
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions: cred.getClientExtensionResults(),
      response: {
        clientDataJSON: bufToB64u(r0.clientDataJSON), authenticatorData: bufToB64u(r0.authenticatorData),
        signature: bufToB64u(r0.signature), userHandle: r0.userHandle ? bufToB64u(r0.userHandle) : null,
      },
    };
  }
  let signing = null;
  function signIn() {
    if (!signing) signing = signInOnce().finally(() => { signing = null; });
    return signing;
  }
  async function signInOnce() {
    const o = await post("/auth/login/options", {});
    if (!o.ok) return fail(o.out.error);
    let credential;
    try { credential = await assertion(o.out.options); } catch (e) { return fail("Passkey sign-in failed: " + String(e)); }
    const r = await post("/auth/login", { attempt: o.out.attempt, credential });
    if (!r.ok) return fail(r.out.error);
    await whoami();
    return true;
  }
  async function signOut() {
    await post("/auth/logout", {});
    return whoami();
  }
  function fail(msg) {
    notice(msg || "Failed.", true);
    return false;
  }
  async function removeKey(k) {
    let ok = false;
    try { ok = confirm("Remove passkey " + k.label + "?"); } catch (_) {}
    if (!ok) return;
    const r = await authed(() => post("/auth/passkey/remove", { id: k.id }));
    if (r.ok) notice("Passkey removed: " + k.label);
    else fail("Couldn't remove " + k.label + ": " + (r.out.error || "failed"));
    await whoami();
  }
  function passkeyList() {
    const keys = (me && me.passkeys) || [];
    const d = el("details", { class: "passkeys", "data-key": "passkeys" });
    d.appendChild(el("summary", {}, keys.length + " passkey" + (keys.length === 1 ? "" : "s")));
    const ul = el("ul", { class: "list" });
    for (const k of keys) {
      const li = el("li");
      li.append(k.label + " · " + k.id + " · added ", timeEl(k.created));
      if (k.last_used) li.append(" · last used ", timeEl(k.last_used));
      else li.append(" · never used");
      const rm = el("button", { type: "button" }, "Remove");
      rm.onclick = () => removeKey(k);
      li.append(" ", rm);
      ul.appendChild(li);
    }
    d.appendChild(ul);
    return d;
  }
  function renderAuth() {
    const box = $("#auth");
    if (!box) return;
    box.replaceChildren();
    const add = (e) => box.appendChild(e);
    if (!me || !me.login) {
      add(el("span", {}, "Open this page through its tailnet address to act on it."));
    } else if (!me.can_answer) {
      add(el("span", {}, me.login + " may not act from this page."));
    } else if (me.session) {
      add(el("span", {}, "Signed in as " + me.login + " until " + new Date(me.session_expires).toLocaleString()));
      const out = el("button", { type: "button" }, "Sign out");
      out.onclick = signOut;
      add(out);
      const more = el("button", { type: "button" }, "Add a passkey");
      more.onclick = enroll;
      add(more);
      add(passkeyList());
    } else if (me.first_enrollment) {
      add(el("span", {}, "Set up a passkey. Run `podio page passkeys --enroll-code` on the machine, then enter the code:"));
      add(el("input", { id: "enroll-code", autocomplete: "off", placeholder: "XXXX-XXXX-XXXX" }));
      const go = el("button", { type: "button", class: "primary" }, "Set up passkey");
      go.onclick = enroll;
      add(go);
    } else {
      const go = el("button", { type: "button", class: "primary" }, "Sign in with your passkey");
      go.onclick = signIn;
      add(go);
    }
    restoreOpen(box);
    tick(box);
    for (const b of document.querySelectorAll("button.act")) {
      if (!b.closest("article[data-busy]")) enable(b);
    }
    for (const p of document.querySelectorAll("p.as-you")) asYou(p);
  }
  const ready = () => !!(me && me.session && me.can_answer);
  const canAct = (b) => ready() && (!b.dataset.needsGh || !!me.github_login);
  function enable(b) {
    b.disabled = !canAct(b);
    if (b.dataset.needsGh && ready() && !me.github_login) b.title = "Your GitHub login isn't known";
    else b.removeAttribute("title");
  }
  function asYou(p) {
    if (!me || !me.can_answer) { p.textContent = ""; return; }
    if (me.github_login) {
      p.textContent = p.dataset.as === "apply"
        ? "Commits it as you (" + me.github_login + ") and pushes to " + p.dataset.branch + "; it never merges."
        : "Accepts it as you (" + me.github_login + "): your GitHub login is recorded as the decider.";
    } else {
      p.textContent = "Your GitHub login isn't known: podio config github_logins=" + me.login + "=<github login>";
    }
  }
  async function whoami() {
    try {
      const r = await fetch("/whoami", { credentials: "same-origin" });
      me = await r.json();
    } catch (_) { me = null; }
    renderAuth();
  }
  const STEP_UP = new Set(["/accept", "/approve", "/apply"]);
  async function stepUp(path, body) {
    const o = await post("/auth/stepup/options", { path, body });
    if (!o.ok) return o;
    try {
      const credential = await assertion(o.out.options);
      return { ok: true, stepup: { attempt: o.out.attempt, credential } };
    } catch (e) {
      return { ok: false, status: 0, out: { error: String(e) } };
    }
  }
  async function authed(run) {
    let r = await run();
    if (r.status === 401 && (await signIn())) r = await run();
    return r;
  }
  const NAMES = { answer: "Answer", accept: "Accept", apply: "Apply", approve: "Approve", done: "Done", skip: "Not doing", note: "Note" };
  let busy = 0;
  const field = (b) => {
    const t = [...b.closest("article").querySelectorAll("textarea[data-field]")].find((x) => x.dataset.field === b.dataset.field);
    return t || null;
  };
  async function act(b) {
    const card = b.closest("article");
    const result = $(".result", card);
    const subject = b.dataset.subject;
    const id = subject.slice(subject.indexOf(":") + 1);
    const action = b.dataset.action;
    const box = field(b);
    const text = box ? box.value.trim() : "";
    let path, body;
    if (action === "answer") {
      path = "/answer";
      body = b.dataset.free ? { id, reply: text, free: true, card: b.dataset.card } : { id, reply: b.dataset.reply, card: b.dataset.card };
    } else if (action === "accept") {
      path = "/accept"; body = { id, card: b.dataset.card, head: b.dataset.head };
    } else if (action === "apply") {
      path = "/apply"; body = { id, sha256: b.dataset.sha256, head: b.dataset.head, card: b.dataset.card };
    } else if (action === "approve") {
      path = "/approve"; body = { subject, head: b.dataset.head, card: b.dataset.card };
    } else {
      path = "/todo"; body = { id, action, text: text || undefined, card: b.dataset.card };
    }
    const needsStepUp = STEP_UP.has(path) || !!b.dataset.stepup;
    const attempt = async () => {
      if (!needsStepUp) return post(path, body);
      result.textContent = "Confirm with your passkey…";
      const su = await stepUp(path, body);
      if (!su.ok) return su;
      result.textContent = "Working…";
      return post(path, { ...body, stepup: su.stepup });
    };
    card.dataset.busy = "1";
    busy++;
    for (const x of card.querySelectorAll("button.act")) x.disabled = true;
    result.className = "result"; result.textContent = "Working…";
    let r;
    try {
      r = await attempt();
      if (r.status === 401) {
        result.textContent = "Sign in with your passkey…";
        if (await signIn()) r = await attempt();
        else await whoami();
      }
    } finally {
      busy--;
      delete card.dataset.busy;
    }
    const name = NAMES[action] || "Action";
    const msg = r.ok ? (r.out.message || "Done.") : (r.out.error || "Failed.");
    result.className = "result " + (r.ok ? "ok" : "bad");
    result.textContent = msg;
    if (r.ok) notice(name + ": " + msg.split("\n")[0], false, r.out.url);
    else notice(name + " failed: " + msg.split("\n")[0], true);
    if (!r.ok) for (const x of card.querySelectorAll("button.act")) enable(x);
    settle();
  }

  const TWO_TAP = new Set(["answer", "accept", "apply", "approve"]);
  const ARM_MS = 5000;
  let armed = null;
  function disarm() {
    if (!armed) return;
    clearTimeout(armed.timer);
    armed.b.textContent = armed.label;
    armed.b.classList.remove("armed");
    armed = null;
  }
  document.addEventListener("click", (e) => {
    const b = e.target.closest("button.act");
    if (!b || b.disabled) return;
    const action = b.dataset.action;
    const box = field(b);
    if (box && (action === "note" || b.dataset.free) && !box.value.trim()) { box.focus(); return; }
    if (TWO_TAP.has(action)) {
      if (!armed || armed.b !== b) {
        disarm();
        armed = { b, label: b.textContent, timer: setTimeout(disarm, ARM_MS) };
        b.textContent = "Tap again: " + armed.label;
        b.classList.add("armed");
        return;
      }
      disarm();
    }
    act(b);
  });
  async function copyText(text, b) {
    let ok = false;
    try { await navigator.clipboard.writeText(text); ok = true; } catch (_) {
      const ta = el("textarea", { class: "offscreen" });
      ta.value = text;
      document.body.append(ta);
      ta.select();
      try { ok = document.execCommand("copy"); } catch (_) {}
      ta.remove();
    }
    if (!ok) return;
    const label = b.dataset.label || b.textContent;
    b.dataset.label = label;
    b.classList.add("copied");
    b.textContent = "Copied";
    setTimeout(() => { b.classList.remove("copied"); b.textContent = label; }, 1500);
  }
  document.addEventListener("click", (e) => {
    const t = e.target.closest("button.copy, button.copy-all, button.show-all");
    if (!t) return;
    if (t.classList.contains("copy-all")) {
      const all = [...t.closest(".stepbox").querySelectorAll(".cmd code")].map((c) => c.textContent);
      copyText(all.join("\n"), t);
    } else if (t.classList.contains("copy")) {
      const code = t.closest(".cmd") && $("code", t.closest(".cmd"));
      copyText(t.dataset.copy !== undefined ? t.dataset.copy : code ? code.textContent : "", t);
    } else {
      const all = t.previousElementSibling.classList.toggle("all");
      t.textContent = all ? "Show less" : "Show all";
    }
  });
  const SORT_KEY = "for-you-sort";
  const cmp = (x, y) => (x < y ? -1 : x > y ? 1 : 0);
  const SORTS = {
    oldest: (a, b) => cmp(+(a.dataset.since || Infinity), +(b.dataset.since || Infinity)),
    newest: (a, b) => cmp(+(b.dataset.since || -Infinity), +(a.dataset.since || -Infinity)),
    domain: (a, b) => (a.dataset.domain || "~").localeCompare(b.dataset.domain || "~") || SORTS.newest(a, b),
    size: (a, b) => cmp(+a.dataset.mins, +b.dataset.mins) || SORTS.newest(a, b),
  };
  function sortCards(how) {
    const box = $(".cards");
    if (!box || !SORTS[how]) return;
    const by = SORTS[how];
    const cards = [...box.children].sort((a, b) => cmp(+b.dataset.urgent, +a.dataset.urgent) || by(a, b));
    box.append(...cards);
  }
  function setupSort() {
    const sel = $("#sort");
    if (!sel) return;
    let saved = null;
    try { saved = localStorage.getItem(SORT_KEY); } catch (_) {}
    if (saved && SORTS[saved]) { sel.value = saved; sortCards(saved); }
    sel.addEventListener("change", () => {
      try { localStorage.setItem(SORT_KEY, sel.value); } catch (_) {}
      sortCards(sel.value);
    });
  }
  function waiting() {
    for (const t of document.querySelectorAll("time.waiting")) {
      const m = Math.round((Date.now() - Date.parse(t.getAttribute("datetime"))) / 60000);
      if (isNaN(m)) continue;
      const hr = Math.round(m / 60);
      t.textContent = "waiting " + (m < 1 ? "<1 min" : m < 60 ? m + " min" : hr < 48 ? hr + " h" : Math.round(hr / 24) + " days");
    }
  }
  function typing() {
    return [...document.querySelectorAll("main textarea, main input")].some((x) => x.value);
  }
  let pending = false;
  function settle() {
    if (!pending) return;
    const note = $("#stale");
    if (busy || typing()) { if (note) note.hidden = false; return; }
    reload();
  }
  function onVersion(v) {
    if (!v || v === document.body.dataset.version) return;
    pending = true;
    settle();
  }
  async function check() {
    try {
      const r = await fetch("/cards.json", { cache: "no-store", credentials: "same-origin" });
      if (!r.ok) return false;
      onVersion((await r.json()).version);
      return true;
    } catch (_) { return false; }
  }

  const FALLBACK_MS = 60000;
  let down = false, poll = null, es = null;
  function setDown(d) {
    down = d;
    const live = $("#live");
    if (live) live.hidden = !d;
    if (d && !poll) poll = setInterval(check, FALLBACK_MS);
    if (!d && poll) { clearInterval(poll); poll = null; }
  }
  function listen() {
    if (!window.EventSource) return setDown(true);
    es = new EventSource("/events");
    es.addEventListener("open", () => {
      const again = down;
      setDown(false);
      if (again) check();
    });
    es.addEventListener("status", (ev) => {
      let v = "";
      try { v = JSON.parse(ev.data).version; } catch (_) { return; }
      onVersion(v);
    });
    es.addEventListener("error", () => {
      setDown(true);
      if (es.readyState === EventSource.CLOSED) { es.close(); setTimeout(listen, 5000); }
    });
  }
  function refocus() {
    if (document.hidden) return;
    check();
    if (!typing()) whoami();
  }

  document.addEventListener("focusout", () => setTimeout(settle, 0));
  document.addEventListener("visibilitychange", refocus);
  window.addEventListener("focus", refocus);
  document.addEventListener("DOMContentLoaded", () => {
    setupTheme();
    restoreOpen();
    restoreScroll();
    renderNotices();
    setupSort();
    tick();
    waiting();
    setInterval(waiting, 60000);
    setInterval(tick, 60000);
    const rb = $("#reload");
    if (rb) rb.onclick = reload;
    whoami().then(() => { restoreScroll(); session.del(SCROLL_KEY); });
    listen();
  });
})();
