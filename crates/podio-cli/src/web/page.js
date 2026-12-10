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
    const ready = !!(me && me.session && me.can_answer);
    for (const b of document.querySelectorAll("button.act")) b.disabled = !ready;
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
    if (!r.ok) for (const x of card.querySelectorAll("button.act")) x.disabled = !(me && me.session);
  }
  document.addEventListener("click", (e) => {
    const b = e.target.closest("button.act");
    if (b && !b.disabled) act(b);
  });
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
  function age(secs) {
    const m = Math.round(secs / 60);
    if (m < 1) return "just now";
    if (m < 60) return m + " min ago";
    const hr = Math.round(m / 60);
    return hr < 48 ? hr + " h ago" : Math.round(hr / 24) + " days ago";
  }
  function tick() {
    const now = Date.now();
    for (const t of document.querySelectorAll("time[data-rel]")) {
      const at = Date.parse(t.getAttribute("datetime"));
      if (isNaN(at)) continue;
      const a = age((now - at) / 1000);
      t.textContent = t.dataset.rel === "waiting" ? a.replace(" ago", "") : a;
    }
    for (const u of document.querySelectorAll("[data-stale-min]")) {
      const t = $("time", u);
      const at = t ? Date.parse(t.getAttribute("datetime")) : NaN;
      if (!isNaN(at)) u.classList.toggle("stale", (now - at) / 60000 > Number(u.dataset.staleMin));
    }
  }
  document.addEventListener("DOMContentLoaded", () => { whoami(); listen(); tick(); setInterval(tick, 30000); });
})();
