"use strict";
(() => {
  let me = null;
  const $ = (s, el = document) => el.querySelector(s);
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
    const o = await post("/auth/register/options", {});
    if (!o.ok) return say(o.out.error);
    const pk = o.out.options.publicKey;
    pk.challenge = b64uToBuf(pk.challenge);
    pk.user.id = b64uToBuf(pk.user.id);
    for (const c of pk.excludeCredentials || []) c.id = b64uToBuf(c.id);
    let cred;
    try { cred = await navigator.credentials.create({ publicKey: pk }); } catch (e) { return say(String(e)); }
    const credential = {
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions: cred.getClientExtensionResults(),
      response: { clientDataJSON: bufToB64u(cred.response.clientDataJSON), attestationObject: bufToB64u(cred.response.attestationObject) },
    };
    const r = await post("/auth/register", { attempt: o.out.attempt, credential, code });
    if (!r.ok) return say(r.out.error);
    say("Passkey added: " + r.out.label);
    if (!me.session) return signIn();
    return whoami();
  }
  async function signIn() {
    const o = await post("/auth/login/options", {});
    if (!o.ok) return say(o.out.error);
    const pk = o.out.options.publicKey;
    pk.challenge = b64uToBuf(pk.challenge);
    for (const c of pk.allowCredentials || []) c.id = b64uToBuf(c.id);
    let cred;
    try { cred = await navigator.credentials.get({ publicKey: pk }); } catch (e) { return say(String(e)); }
    const r0 = cred.response;
    const credential = {
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions: cred.getClientExtensionResults(),
      response: {
        clientDataJSON: bufToB64u(r0.clientDataJSON), authenticatorData: bufToB64u(r0.authenticatorData),
        signature: bufToB64u(r0.signature), userHandle: r0.userHandle ? bufToB64u(r0.userHandle) : null,
      },
    };
    const r = await post("/auth/login", { attempt: o.out.attempt, credential });
    if (!r.ok) return say(r.out.error);
    return whoami();
  }
  async function signOut() {
    await post("/auth/logout", {});
    return whoami();
  }
  function say(msg) {
    const s = $("#auth-msg");
    if (s) s.textContent = msg || "";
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
    add(el("span", { id: "auth-msg", role: "status" }));
    for (const b of document.querySelectorAll("button.act")) enable(b);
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
  async function act(b) {
    const card = b.closest("article");
    const result = $(".result", card);
    const subject = b.dataset.subject;
    const id = subject.slice(subject.indexOf(":") + 1);
    const action = b.dataset.action;
    const text = () => { const t = $("details.free[open] textarea", card) || b.closest("details")?.querySelector("textarea"); return t ? t.value : ""; };
    let path, body;
    if (action === "answer") {
      path = "/answer";
      body = b.dataset.free ? { id, reply: text(), free: true, card: b.dataset.card } : { id, reply: b.dataset.reply, card: b.dataset.card };
    } else if (action === "accept") {
      path = "/accept"; body = { id, card: b.dataset.card, head: b.dataset.head };
    } else if (action === "apply") {
      path = "/apply"; body = { id, sha256: b.dataset.sha256, head: b.dataset.head, card: b.dataset.card };
    } else if (action === "approve") {
      path = "/approve"; body = { subject, head: b.dataset.head, card: b.dataset.card };
    } else {
      path = "/todo"; body = { id, action, text: action === "note" ? text() : undefined, card: b.dataset.card };
    }
    for (const x of card.querySelectorAll("button.act")) x.disabled = true;
    result.className = "result"; result.textContent = "Working…";
    const r = await post(path, body);
    if (r.status === 401) await whoami();
    result.className = "result " + (r.ok ? "ok" : "bad");
    result.textContent = r.ok ? (r.out.message || "Done.") : (r.out.error || "Failed.");
    if (!r.ok) for (const x of card.querySelectorAll("button.act")) enable(x);
  }
  document.addEventListener("click", (e) => {
    const b = e.target.closest("button.act");
    if (b && !b.disabled) act(b);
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
    const a = document.activeElement;
    return a && (a.tagName === "TEXTAREA" || a.tagName === "INPUT") && a.value;
  }
  function listen() {
    const es = new EventSource("/events");
    es.addEventListener("status", (ev) => {
      let v = "";
      try { v = JSON.parse(ev.data).version; } catch (_) { return; }
      if (v && v !== document.body.dataset.version) {
        if (typing()) { const h = $(".headline"); if (h) h.textContent += " (updated: reload)"; }
        else location.reload();
      }
    });
  }
  document.addEventListener("DOMContentLoaded", () => { setupSort(); waiting(); setInterval(waiting, 60000); whoami(); listen(); });
})();
