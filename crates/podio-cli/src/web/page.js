"use strict";
(() => {
  let me = null;
  const $ = (s, el = document) => el.querySelector(s);
  const BASE = document.body.dataset.base || "";
  const session = {
    get(k) { try { return sessionStorage.getItem(BASE + k); } catch (_) { return null; } },
    set(k, v) { try { sessionStorage.setItem(BASE + k, v); } catch (_) {} },
    del(k) { try { sessionStorage.removeItem(BASE + k); } catch (_) {} },
  };
  const parse = (s, d) => { try { const v = JSON.parse(s); return v == null ? d : v; } catch (_) { return d; } };
  const THEMES = ["auto", "dark", "light"];
  function savedTheme() {
    try { const t = localStorage.getItem("theme"); return THEMES.includes(t) ? t : "auto"; } catch (_) { return "auto"; }
  }
  function applyTheme(t) { document.documentElement.dataset.theme = t; }
  applyTheme(savedTheme());
  function setupTheme() {
    const g = $("#theme");
    if (!g) return;
    g.value = savedTheme();
    g.addEventListener("change", (e) => {
      const t = e.target.value;
      if (!THEMES.includes(t)) return;
      try { localStorage.setItem("theme", t); } catch (_) {}
      applyTheme(t);
    });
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
    const pane = $("#detail");
    if (pane) session.set(PANE_KEY, String(Math.round(pane.scrollTop)));
    location.reload();
  }

  // An outcome goes by itself; an error stays until it is dismissed or something works.
  const DONE_MS = 6000, LINK_MS = 12000, ERROR_MS = 60000;
  let notices = parse(session.get(NOTICE_KEY), []).filter((n) => n && n.until > Date.now()).slice(0, 1);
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
    const kit = typeof box.show === "function";
    for (const n of notices) {
      const u = webUrl(n.url);
      if (!kit) {
        const row = el("div", { class: "notice" + (n.bad ? " bad" : ""), role: n.bad ? "alert" : "status" }, (n.bad ? "Error: " : "Done: ") + n.text);
        if (u) row.append(" ", el("a", { href: u, target: "_blank", rel: "noopener noreferrer" }, "View"));
        const x = el("button", { type: "button", "aria-label": "Dismiss" }, "\u2715");
        x.addEventListener("click", () => dismiss(n), { once: true });
        row.append(" ", x);
        box.appendChild(row);
      } else box.show({
        message: n.text,
        title: n.bad ? "Error" : "Done",
        tone: n.bad ? "error" : "done",
        duration: 0,
        link: u ? { label: "View", href: u, target: "_blank" } : undefined,
        onDismiss: (reason) => { if (reason === "close" || reason === "link") dismiss(n); },
      });
      if (!shown.has(n)) {
        shown.add(n);
        setTimeout(() => dismiss(n), Math.max(0, n.until - Date.now()));
      }
    }
    placeNotice();
  }
  // Where the buttons and fields in view are, in the columns `r` spans.
  function pressable(r) {
    return [...document.querySelectorAll("button, input, select, textarea, summary, a.uk-btn, .views a")]
      .filter((e) => !e.closest("#notices")).map((e) => e.getBoundingClientRect())
      .filter((b) => b.width && b.height && b.right > r.left && b.left < r.right && b.bottom > 0 && b.top < innerHeight);
  }
  function inTheWay() {
    const box = $("#notices"), t = box && box.lastElementChild;
    if (!t || box.dataset.inline !== undefined) return false;
    const r = t.getBoundingClientRect();
    return pressable(r).some((b) => b.bottom > r.top && b.top < r.bottom);
  }
  // Moves the notice up to the nearest place where it covers nothing the person can press; with
  // none, it sits in the page's own flow instead.
  function placeNotice() {
    const box = $("#notices");
    if (!box) return;
    delete box.dataset.inline;
    box.style.removeProperty("--uk-toast-offset");
    const t = box.lastElementChild;
    if (!t) return;
    const r = t.getBoundingClientRect(), gap = 8, taken = pressable(r);
    for (let up = 0; r.top - up >= gap; up += gap) {
      if (taken.some((b) => b.bottom + gap > r.top - up && b.top - gap < r.bottom - up)) continue;
      if (up) {
        const base = parseFloat(getComputedStyle(box).bottom) - parseFloat(getComputedStyle(box).getPropertyValue("--_inset") || 0);
        box.style.setProperty("--uk-toast-offset", (Number.isFinite(base) ? base : 0) + up + "px");
        const off = t.getBoundingClientRect().top - (r.top - up);
        if (Math.abs(off) > 1) box.style.setProperty("--uk-toast-offset", (Number.isFinite(base) ? base : 0) + up + off + "px");
      }
      return;
    }
    box.dataset.inline = "";
  }
  let placing = 0;
  const placeSoon = () => { clearTimeout(placing); placing = setTimeout(placeNotice, 120); };
  addEventListener("scroll", placeSoon, { passive: true, capture: true });
  addEventListener("resize", placeSoon);
  // A live update can bring a button in under a notice that is already up.
  setInterval(() => { if (inTheWay()) placeNotice(); }, 1000);
  function clearErrors() {
    for (const n of notices.filter((x) => x.bad)) dismiss(n);
  }
  if (window.customElements && !customElements.get("uk-toast-region")) {
    customElements.whenDefined("uk-toast-region").then(() => renderNotices());
  }
  function notice(text, bad, url) {
    const u = webUrl(url);
    notices = [{ text: String(text), bad: !!bad, url: u, until: Date.now() + (bad ? ERROR_MS : u ? LINK_MS : DONE_MS) }];
    shown.clear();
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
      if (!t.dataset.rel) {
        t.dataset.rel = "ago";
        t.title = d.toLocaleString();
      }
      const a = rel(d);
      t.textContent = t.dataset.rel === "waiting" ? a.replace(/ ago$/, "") : a;
    }
    const now = Date.now();
    for (const u of root.querySelectorAll("[data-stale-min]")) {
      const t = $("time", u);
      const at = t ? Date.parse(t.getAttribute("datetime")) : NaN;
      if (!isNaN(at)) u.classList.toggle("stale", (now - at) / 60000 > Number(u.dataset.staleMin));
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
    const r = await fetch(BASE + path, { method: "POST", headers, body: JSON.stringify(body), credentials: "same-origin" });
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
  function newName() {
    const base = (me && me.device) || "", taken = ((me && me.passkeys) || []).map((k) => k.name);
    let name = base;
    for (let n = 2; name && taken.includes(name); n++) name = base + " " + n;
    return name;
  }
  async function enroll(thisDevice) {
    const code = $("#enroll-code") ? $("#enroll-code").value : undefined;
    let label = null;
    try { label = prompt("Name this passkey, so you can tell it apart later:", newName()); } catch (_) {}
    if (label === null) return;
    const o = await post("/auth/register/options", {});
    if (!o.ok) return fail(o.out.error);
    const pk = o.out.options.publicKey;
    pk.challenge = b64uToBuf(pk.challenge);
    pk.user.id = b64uToBuf(pk.user.id);
    for (const c of pk.excludeCredentials || []) c.id = b64uToBuf(c.id);
    if (thisDevice === true) pk.authenticatorSelection = { ...pk.authenticatorSelection, authenticatorAttachment: "platform" };
    // Some authenticators give PRF output later only for a passkey made with it asked for.
    pk.extensions = { ...pk.extensions, prf: {} };
    let cred;
    try { cred = await navigator.credentials.create({ publicKey: pk }); } catch (e) {
      return fail(e && e.name === "InvalidStateError" ? "This device already has one of your passkeys. Pick it when you're asked to confirm." : String(e));
    }
    const { prf, ...extensions } = cred.getClientExtensionResults();
    const credential = {
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions,
      response: { clientDataJSON: bufToB64u(cred.response.clientDataJSON), attestationObject: bufToB64u(cred.response.attestationObject) },
    };
    const r = await post("/auth/register", { attempt: o.out.attempt, credential, label: label.trim() || undefined, code, prf: !!(prf && prf.enabled) });
    if (!r.ok) return fail(r.out.error);
    if (r.out.prf) notice("Passkey added: " + r.out.label + ".");
    else notice("Passkey added: " + r.out.label + ". It signs you in here, but it won't work for GitHub sign-in: this browser or device made an older kind.");
    offerHere.set("");
    if (r.out.prf) offerShare.set(r.out.registered);
    if (!me.session) return signIn();
    return whoami();
  }
  async function assertion(options, prf) {
    const pk = options.publicKey;
    if (prf) pk.extensions = { ...pk.extensions, prf: { eval: { first: b64uToBuf(prf) } } };
    pk.challenge = b64uToBuf(pk.challenge);
    for (const c of pk.allowCredentials || []) c.id = b64uToBuf(c.id);
    const cred = await navigator.credentials.get({ publicKey: pk });
    const r0 = cred.response;
    const { prf: made, ...extensions } = cred.getClientExtensionResults();
    const first = made && made.results && made.results.first;
    usedElsewhere = cred.authenticatorAttachment === "cross-platform";
    return {
      prf: first ? bufToB64u(first) : undefined,
      id: cred.id, rawId: bufToB64u(cred.rawId), type: cred.type, extensions,
      response: {
        clientDataJSON: bufToB64u(r0.clientDataJSON), authenticatorData: bufToB64u(r0.authenticatorData),
        signature: bufToB64u(r0.signature), userHandle: r0.userHandle ? bufToB64u(r0.userHandle) : null,
      },
    };
  }
  let signing = null;
  function signIn() {
    if (!signing) signing = signInOnce().finally(() => { signing = null; setTimeout(settle, 0); });
    return signing;
  }
  async function signInOnce() {
    const o = await post("/auth/login/options", {});
    if (!o.ok) return fail(o.out.error);
    let credential;
    let prf;
    try { ({ prf, ...credential } = await assertion(o.out.options, o.out.prf)); } catch (e) { return fail("Passkey sign-in failed: " + String(e)); }
    const r = await post("/auth/login", { attempt: o.out.attempt, credential, prf });
    if (!r.ok) return fail(r.out.error);
    clearErrors();
    offerHere.set(usedElsewhere && !notHere() && (await thisDeviceCan()) ? 1 : "");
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
  // Whether the last passkey used is on another device, such as a phone confirming for a computer.
  let usedElsewhere = false;
  // Kept for the tab, since the page reloads itself between one step and the next.
  const offer = (k) => ({ get: () => session.get("podio.offer." + k) || "", set: (v) => (v ? session.set("podio.offer." + k, String(v)) : session.del("podio.offer." + k)) });
  const offerHere = offer("here"), offerShare = offer("share");
  const NOT_HERE = "podio.passkey.not-here";
  const notHere = () => { try { return !!localStorage.getItem(NOT_HERE); } catch (_) { return false; } };
  const thisDeviceCan = async () => { try { return await PublicKeyCredential.isUserVerifyingPlatformAuthenticatorAvailable(); } catch (_) { return false; } };
  function hereOffer() {
    if (!offerHere.get()) return null;
    const box = el("div", { class: "github-box offer" });
    box.append(el("strong", {}, "Add a passkey for this computer?"),
      el("p", {}, "You signed in with another device. With a passkey here, you confirm on this computer and don't need the other one."),
      button("Add this computer", () => enroll(true), "primary"), " ",
      button("Not now", () => { offerHere.set(""); try { localStorage.setItem(NOT_HERE, "1"); } catch (_) {} renderAuth(); }, "quiet"));
    return box;
  }
  const canShare = (k) => k.prf !== false && k.rp_id === location.hostname && !!(me.github && me.github.registered) && !locksGitHub(k);
  function shareOffer() {
    const k = here().find((x) => x.id === offerShare.get());
    if (!k || !canShare(k)) return null;
    const box = el("div", { class: "github-box offer" });
    box.append(el("strong", {}, "Use this passkey for GitHub too?"),
      el("p", {}, me.github.unlocked_until
        ? "Confirm once with " + k.name + ". After that, either passkey works."
        : "First confirm with a passkey that already opens your GitHub sign-in, then with " + k.name + ". After that, either one works."),
      button("Use it for GitHub", () => shareKey(k), "primary"), " ",
      button("Not now", () => { offerShare.set(""); renderAuth(); }, "quiet"));
    return box;
  }
  async function shareKey(k) {
    let r;
    // Two confirmations in a row: a reload between them would lose the first.
    busy++;
    try {
      const u = await confirmed("/github/unlock", {});
      r = u.ok ? await confirmed("/github/share", { id: k.id, ticket: u.out.ticket }) : u;
    } finally { busy--; }
    if (r.ok) { offerShare.set(""); notice(k.name + " now opens your GitHub sign-in."); }
    else fail("Couldn't use " + k.name + " for GitHub: " + (r.out.error || "failed"));
    await whoami();
  }
  // The older passkeys the person chose to keep beside one that works for the GitHub sign-in.
  const KEPT = "podio.passkeys.kept";
  const kept = () => { try { return parse(localStorage.getItem(KEPT), []); } catch (_) { return []; } };
  function keep(ids) { try { localStorage.setItem(KEPT, JSON.stringify([...new Set([...kept(), ...ids])])); } catch (_) {} }
  function madeOn(k) {
    const d = new Date(k.created), now = new Date();
    return d.toLocaleDateString("en-GB", { day: "numeric", month: "long", ...(d.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
  }
  const dated = (k) => "the one from " + madeOn(k) + " (" + k.name + ")";
  const here = () => ((me && me.passkeys) || []).filter((k) => k.rp_id === location.hostname);
  const locksGitHub = (k) => ((me.github && me.github.passkeys) || []).includes(k.id);
  const isLast = (k) => me.passkeys.length === 1 || (k.rp_id === location.hostname && here().length === 1);
  async function removeKey(k) {
    const github = locksGitHub(k) && me.github.passkeys.length === 1;
    const why = github ? "\n\nNo other passkey opens your GitHub sign-in. That goes too, and you'd set it up again." : "";
    let ok = false;
    try { ok = confirm("Remove the passkey from " + madeOn(k) + " (" + k.name + ")?" + why + "\n\nYou'll confirm with a passkey."); } catch (_) {}
    if (!ok) return;
    const r = await confirmed("/auth/passkey/remove", github ? { id: k.id, github } : { id: k.id });
    if (r.ok) notice("Passkey removed: " + k.name + ". You can delete it from that device's password manager too.");
    else fail("Couldn't remove " + k.name + ": " + (r.out.error || "failed"));
    await whoami();
  }
  function summary(text) {
    const s = el("summary");
    s.append(el("span", { class: "uk-icon uk-disclosure__chevron", "data-icon": "chevron-right", "aria-hidden": "true" }), text);
    return s;
  }
  const FOR_GITHUB = (k) => k.prf === true ? "yes" : k.prf === false ? "no (older kind)" : "not tried yet";
  function passkeyList() {
    const keys = (me && me.passkeys) || [];
    const d = el("details", { class: "uk-disclosure passkeys", "data-key": "passkeys" });
    d.appendChild(summary(keys.length + " passkey" + (keys.length === 1 ? "" : "s")));
    const ul = el("ul", { class: "list" });
    for (const k of keys) {
      const li = el("li");
      const facts = el("div", { class: "muted" });
      facts.append("Added ", timeEl(k.created), " · ", ...(k.last_used ? ["last used ", timeEl(k.last_used)] : ["never used"]));
      li.append(el("strong", {}, k.name), facts, el("div", {}, "Works for GitHub sign-in: " + FOR_GITHUB(k)));
      if (locksGitHub(k)) li.append(el("div", {}, "Opens your GitHub sign-in"));
      else if (canShare(k)) li.append(button("Use it for GitHub", () => shareKey(k)), " ");
      if (k.rp_id !== location.hostname) li.append(el("div", { class: "muted" }, "For another address: " + k.rp_id));
      if (isLast(k)) li.append(el("div", { class: "muted" }, "Your only passkey here. Add another before you remove it."));
      else li.append(button("Remove", () => removeKey(k)));
      ul.appendChild(li);
    }
    d.appendChild(ul);
    return d;
  }
  function olderOffer() {
    const old = here().filter((k) => k.prf === false && !kept().includes(k.id)), best = here().find((k) => k.prf === true);
    if (!old.length || !best) return null;
    const box = el("div", { class: "github-box older-offer" });
    box.append(el("strong", {}, "Remove the older passkey?"),
      el("p", {}, "It can't be used for the GitHub sign-in. If it's on the same device as " + dated(best) + ", that one does everything it did, and your device may offer the wrong one. Keep it if it's your only passkey on another device."));
    for (const k of old) box.append(button("Remove " + dated(k), () => removeKey(k), "primary"), " ");
    box.append(button("Keep it", () => { keep(old.map((k) => k.id)); renderAuth(); }, "quiet"));
    return box;
  }
  function renderAuth() {
    // What to do to act stays at the top of every tab; the signed-in account is a setting.
    const top = $("#auth"), account = $("#account");
    if (!top) return;
    for (const b of [top, account]) if (b) b.replaceChildren();
    const box = (me && me.session && me.can_answer && account) || top;
    const add = (e) => box.appendChild(e);
    if (!me || !me.login) {
      add(el("span", {}, "Open this page through its tailnet address to act on it."));
    } else if (!me.can_answer) {
      add(el("span", {}, me.login + " may not act from this page."));
    } else if (me.session) {
      add(el("span", {}, "Signed in as " + me.login + " until " + new Date(me.session_expires).toLocaleString()));
      if (windowOpen()) add(el("span", { class: "muted" }, " · Passkey confirmed until " + new Date(me.stepped_up_until).toLocaleString()));
      const out = el("button", { type: "button", class: "uk-btn" }, "Sign out");
      out.onclick = signOut;
      add(out);
      const more = el("button", { type: "button", class: "uk-btn" }, "Add a passkey");
      more.onclick = () => enroll();
      add(more);
      add(passkeyList());
    } else if (me.first_enrollment) {
      add(el("span", {}, "Set up a passkey. Run `podio page passkeys --enroll-code` on the machine, then enter the code:"));
      add(el("input", { id: "enroll-code", class: "uk-input uk-input--sm", autocomplete: "off", placeholder: "XXXX-XXXX-XXXX" }));
      const go = el("button", { type: "button", class: "uk-btn uk-btn--primary" }, "Set up passkey");
      go.onclick = enroll;
      add(go);
    } else {
      const go = el("button", { type: "button", class: "uk-btn uk-btn--primary" }, "Sign in with your passkey");
      go.onclick = signIn;
      add(go);
    }
    if (me && me.can_answer && !me.auth_required) {
      add(el("span", { class: "stale" }, "Page actions aren't passkey-protected; anyone on this machine can act as you."));
      if (me.session) {
        const req = el("button", { type: "button", class: "uk-btn" }, "Require passkey");
        req.onclick = () => setSetting("page_auth", "passkey", false);
        add(req);
      }
    }
    if (me && me.session && me.can_answer) add(settingsPanel());
    const older = me && me.session && me.can_answer && olderOffer();
    const signed = me && me.session && me.can_answer;
    for (const o of signed ? [shareOffer(), older, hereOffer()] : []) if (o) top.appendChild(o);
    if (me && me.can_answer && me.github) githubBox(top, account || top);
    restoreOpen(box);
    tick(box);
    for (const b of document.querySelectorAll("button.act")) {
      if (!b.closest("[data-busy]")) enable(b);
    }
    for (const p of document.querySelectorAll("p.as-you")) asYou(p);
  }
  const OPEN_ACTIONS = { answer: "answer", done: "todo", skip: "todo", note: "todo" };
  function canRun(b) {
    if (!me || !me.can_answer || b.dataset.blocked) return false;
    if (me.session) return true;
    const route = OPEN_ACTIONS[b.dataset.action];
    if (!route || b.dataset.stepup) return false;
    const acts = (me.security && me.security.page_auth_actions) || [];
    return !me.auth_required || !acts.includes(route);
  }
  const canAct = (b) => canRun(b) && (!b.dataset.needsGh || !!me.github_login);
  function enable(b) {
    b.disabled = !canAct(b);
    if (b.dataset.needsGh && canRun(b) && !me.github_login) b.title = "Your GitHub login isn't known";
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
  const GH_RETURN = "podio.github", GH_BASE = "podio.github.base";
  const ghReturn = () => { try { return sessionStorage.getItem(GH_RETURN); } catch (_) { return null; } };
  const ghDone = () => { try { sessionStorage.removeItem(GH_RETURN); } catch (_) {} };
  function button(text, run, kind) {
    const b = el("button", { type: "button", class: "uk-btn" + (kind ? " uk-btn--" + kind : "") }, text);
    b.onclick = async () => {
      b.disabled = true;
      try { await run(); } finally { b.disabled = false; }
    };
    return b;
  }
  const GH_SETUP = "podio.github.setup";
  const setup = {
    get on() { try { return !!sessionStorage.getItem(GH_SETUP); } catch (_) { return false; } },
    set on(v) { try { if (v) sessionStorage.setItem(GH_SETUP, "1"); else sessionStorage.removeItem(GH_SETUP); } catch (_) {} },
    // Why the last step stopped, shown on the step itself.
    error: "",
    // GitHub couldn't be reached on the way back: its answer still counts, so it is kept.
    stuck: false,
    get test() { try { return JSON.parse(sessionStorage.getItem(GH_SETUP + ".test")); } catch (_) { return null; } },
    set test(v) { try { sessionStorage.setItem(GH_SETUP + ".test", JSON.stringify(v)); } catch (_) {} },
  };
  const passkeyRule = () => me.each_time
    ? "Each merge and approval asks for your passkey."
    : "Your passkey is asked for once, then not again until your session here ends, at most a day.";
  // Every passkey here was asked and none can lock a secret.
  const olderOnly = () => !!here().length && here().every((k) => k.prf === false);
  function githubSteps() {
    const gh = me.github, older = olderOnly(), reached = setup.test && setup.test.repositories > 0;
    return [
      {
        title: "Passkey", done: !older,
        text: older
          ? ["Your passkey is an older kind that can't keep the GitHub sign-in locked. Add a new one; the old one keeps working.",
            "Your device asks where to save it. Choose this device or your password manager."]
          : [],
        did: "The one you have works.",
        run: ["Add a passkey", async () => { await enroll(); }],
      },
      {
        title: "Create your GitHub App", done: gh.registered,
        text: ["GitHub needs to know which page is asking. The App is that page's name badge: it belongs to you, and you can delete it on GitHub at any time.",
          "First you confirm with your passkey. Then GitHub shows Create GitHub App with a name filled in. Press the green button; there's nothing to type."],
        run: ["Create it on GitHub", githubRegister],
      },
      {
        title: "Sign in", done: gh.signed_in,
        text: ["GitHub shows Authorize, with your account and the App's name. Press the green button and you come back here."],
        run: ["Sign in with GitHub", githubStart],
      },
      {
        title: "Choose repositories", done: reached,
        text: [setup.test ? "The App can't reach any repository yet." : "The App can only touch repositories you pick.",
          "GitHub shows Install, and asks which account. Pick the one that owns your repositories, then All repositories or the ones you want. You can change this later."],
        run: ["Choose on GitHub", async () => { const u = webUrl(gh.install); if (u) toGitHub(u); }],
        also: ["I've already chosen", githubTest],
      },
      { title: "Test", note: "runs by itself", done: reached },
    ];
  }
  function githubSetup(back) {
    const steps = githubSteps(), at = steps.findIndex((s) => !s.done), t = setup.test;
    const ok = t && t.repositories > 0;
    const box = el("section", { class: "github-setup", "aria-label": "Set up GitHub sign-in" });
    const head = el("div", { class: "github-setup-head" });
    head.append(el("h2", {}, ok ? "GitHub sign-in works" : "Set up GitHub sign-in"),
      button(ok ? "Done" : "Close", () => { setup.on = setup.stuck = false; setup.error = ""; ghDone(); renderAuth(); }, ok ? "primary" : "quiet"));
    box.append(head);
    if (ok) {
      box.append(el("p", {}, "This page merges and approves as " + t.login + " in " + t.repositories + (t.whole ? "" : " or more") + (t.repositories === 1 ? " repository. " : " repositories. ") + passkeyRule()));
      if (t.missing.length) {
        const p = el("p", { class: "warn" }, "Not covered: " + t.missing.join(", ") + ". Merges there use this machine's own GitHub login. ");
        p.append(button("Add them on GitHub", async () => { const u = webUrl(me.github.install); if (u) toGitHub(u); }));
        box.append(p);
      }
      return box;
    }
    box.append(el("p", {}, "This page signs in to GitHub itself so that your merges and approvals are made by you, and only after your passkey. Without it they use the GitHub login on this machine, which the agents here share."));
    if (setup.stuck) {
      box.append(el("p", { class: "stale", role: "alert" }, setup.error), button("Try again", async () => { setup.stuck = false; renderAuth(); }, "primary"));
    } else if (back) box.append(el("p", { role: "status" }, "Back from GitHub. Finishing…"));
    const ol = el("ol", { class: "github-steps" });
    steps.forEach((s, i) => {
      const state = s.done ? "done" : i === at ? "now" : "next";
      const li = el("li", { "data-state": state });
      if (state === "now") li.setAttribute("aria-current", "step");
      li.append(el("strong", {}, s.title), el("span", { class: "muted" }, state === "done" ? " · Done" : state === "now" ? " · Step " + (i + 1) + " of " + steps.length : s.note ? " · " + s.note : ""));
      if (state === "done" && s.did) li.append(el("p", { class: "muted" }, s.did));
      if (state === "now") {
        for (const line of s.text) li.append(el("p", {}, line));
        if (setup.error && !setup.stuck) li.append(el("p", { class: "stale", role: "alert" }, setup.error));
        if (!back) {
          li.append(button(s.run[0], s.run[1], "primary"));
          if (s.also) li.append(" ", button(s.also[0], s.also[1], "quiet"));
        }
      }
      ol.append(li);
    });
    box.append(ol);
    return box;
  }
  let finishing = false;
  function githubBox(top, account) {
    const gh = me.github, back = ghReturn();
    if (back && me.session && !finishing && !setup.stuck) {
      finishing = true;
      setup.on = true;
      setTimeout(() => githubReturn().finally(() => { finishing = false; whoami(); }), 0);
    } else if (back && !me.session) {
      top.appendChild(el("div", { class: "github-box" }, "Back from GitHub. Sign in with your passkey to finish."));
    }
    if (!me.session) return;
    if (setup.on) {
      top.appendChild(githubSetup(!!back));
      return;
    }
    const p = el("div", { class: "github-box" });
    const start = async () => { setup.on = true; setup.error = ""; setup.test = null; renderAuth(); top.scrollIntoView({ block: "start" }); };
    if (gh.signed_in) {
      const now = gh.unlocked_until ? "Unlocked until " + new Date(gh.unlocked_until).toLocaleString() + "." : passkeyRule();
      p.append(el("div", {}, "GitHub: signed in as " + gh.login + ". Merges and approvals run as you. " + now));
      const a = el("a", { href: webUrl(gh.install) || "#", target: "_blank", rel: "noopener noreferrer" }, "Choose repositories");
      p.append(button("Test it", async () => { setup.on = true; await githubTest(); }), " ", a, " ", button("Remove GitHub sign-in", githubForget, "quiet"));
    } else if (gh.registered) {
      p.append(el("div", {}, "GitHub: signed out."), button("Sign in with GitHub", start, "primary"), " ", button("Remove GitHub App", githubForget, "quiet"));
    } else {
      p.append(button("Set up GitHub sign-in", start, "primary"),
        el("div", { class: "muted" }, "A few short steps, once. Then your merges and approvals on GitHub are made by you. " + passkeyRule()));
    }
    account.appendChild(p);
  }
  // Posts an action a passkey may have to confirm. It holds off the reload a live update asks for,
  // which would drop the passkey prompt.
  async function confirmed(path, body) {
    const run = async () => {
      const r = await post(path, body);
      if (r.status !== 401 || r.out.auth !== "step_up_required") return r;
      const su = await stepUp(path, body);
      return su.ok ? post(path, { ...body, stepup: su.stepup }) : su;
    };
    busy++;
    try {
      const r = await run();
      return r.status === 401 && r.out.auth === "required" && (await signIn()) ? await run() : r;
    } finally { busy--; }
  }
  async function githubPost(path, body) {
    const r = await confirmed(path, body);
    setup.error = r.ok ? "" : r.out.error || "That didn't work. Try again.";
    if (r.ok) clearErrors();
    if (!r.ok) {
      if (!setup.on) fail("GitHub sign-in: " + setup.error);
      await whoami();
    }
    return r.ok ? r.out : null;
  }
  function leave(go) {
    ghDone();
    try { sessionStorage.setItem(GH_BASE, location.pathname); } catch (_) {}
    go();
  }
  const toGitHub = (url) => {
    if (String(url).startsWith("https://github.com/")) leave(() => location.assign(url));
    else fail("GitHub sign-in: unexpected address");
  };
  async function githubRegister() {
    const out = await githubPost("/github/register", {});
    if (!out) return;
    try { sessionStorage.setItem("podio.github.new", JSON.stringify(out)); } catch (e) { return fail("GitHub sign-in: " + String(e)); }
    leave(() => location.assign("/github/new"));
  }
  async function githubStart() {
    const out = await githubPost("/github/start", {});
    if (out) toGitHub(out.next);
  }
  // GitHub sent the browser back: from creating the App, from signing in, or from choosing its
  // repositories, which carries no code.
  async function githubReturn() {
    const q = new URLSearchParams(ghReturn() || "");
    if (q.get("setup_action") && !q.get("state")) {
      ghDone();
      return githubTest();
    }
    if (!q.get("code")) {
      ghDone();
      setup.error = q.get("error") === "access_denied" ? "You cancelled on GitHub. Try again when you're ready."
        : q.get("error_description") || q.get("error") || "GitHub sent no code. Try again.";
      return;
    }
    const out = await githubPost("/github/finish", { state: q.get("state") || "", code: q.get("code") });
    setup.stuck = !out && setup.error.startsWith("can't reach GitHub");
    if (setup.stuck) return;
    ghDone();
    if (out && out.next) toGitHub(out.next);
  }
  async function githubTest() {
    const out = await githubPost("/github/test", {});
    setup.test = out;
    if (out && !out.repositories) setup.error = "GitHub says the App isn't installed on any repository.";
    await whoami();
  }
  async function githubForget() {
    setup.test = null;
    let ok = false;
    try { ok = confirm("Remove the GitHub sign-in from this page? The App stays on GitHub until you delete it there."); } catch (_) {}
    if (!ok) return;
    if (await githubPost("/github/forget", {})) notice("GitHub sign-in removed.");
    return whoami();
  }
  const SETTING_CHOICES = {
    page_auth: ["passkey", "off"], override_person_classes: ["refuse", "allow"], bypass_warning: ["info", "warn", "off"],
    decision_merge_asks: ["refuse", "warn", "allow"], github_reads: ["user", "app"],
  };
  async function setSetting(key, value, scopeOnly) {
    const body = { key, value, scope_only: scopeOnly };
    let r = await post("/security/set", body);
    if (r.status === 401 && r.out.auth === "required" && (await signIn())) r = await post("/security/set", body);
    if (r.status === 401 && r.out.auth === "step_up_required") {
      const su = await stepUp("/security/set", body);
      r = su.ok ? await post("/security/set", { ...body, stepup: su.stepup }) : su;
    }
    if (r.ok && key === "notify_tool") notice(value ? "This page now sends your notifications." : "Your orchestrator sends your notifications again.");
    else if (r.ok) notice("Security: " + key + " " + JSON.stringify(r.out.from) + " → " + JSON.stringify(r.out.to) + " (" + r.out.scope + ")");
    else fail("Couldn't change " + key + ": " + (r.out.error || "failed"));
    return whoami();
  }
  function settingsPanel() {
    const sec = (me && me.security) || {};
    const d = el("details", { class: "uk-disclosure settings", "data-key": "settings" });
    d.appendChild(summary("Security settings"));
    const only = el("input", { type: "checkbox", class: "uk-checkbox__input" });
    const ul = el("ul", { class: "files" });
    for (const [k, opts] of Object.entries(SETTING_CHOICES)) {
      const sel = el("select", { class: "uk-select uk-select--sm", "aria-label": k });
      for (const o of opts) sel.appendChild(el("option", { value: o }, o));
      sel.value = sec[k];
      sel.addEventListener("change", () => setSetting(k, sel.value, only.checked));
      const li = el("li", {}, k + " ");
      li.appendChild(sel);
      ul.appendChild(li);
    }
    for (const k of ["page_auth_actions", "gates_off", "github_read_token_cmd"]) {
      const inp = el("input", { type: "text", class: "uk-input uk-input--sm", "aria-label": k });
      inp.defaultValue = Array.isArray(sec[k]) ? sec[k].join(",") : (sec[k] || "");
      inp.addEventListener("change", () => setSetting(k, inp.value, only.checked));
      const li = el("li", {}, k + " ");
      li.appendChild(inp);
      ul.appendChild(li);
    }
    d.appendChild(ul);
    d.appendChild(notifyTool(sec.notify_tool));
    const lab = el("label", { class: "uk-checkbox" });
    lab.appendChild(only);
    const text = el("span", { class: "uk-checkbox__text" });
    text.appendChild(el("span", { class: "uk-checkbox__label" }, "this scope only (else every page on this machine)"));
    lab.appendChild(text);
    d.appendChild(lab);
    d.appendChild(el("div", { class: "muted" }, "Loosening a setting, or changing a command this page runs, asks for your passkey."));
    d.appendChild(allowRules());
    return d;
  }
  function notifyTool(on) {
    const box = el("div", { class: "allow-rules" });
    box.appendChild(el("h3", {}, "Notifications"));
    const named = (v) => v.slice(65) + " (fingerprint " + v.slice(0, 12) + ")";
    const button = (label, value) => {
      const b = el("button", { type: "button", class: "uk-btn uk-btn--sm" }, label);
      b.addEventListener("click", () => setSetting("notify_tool", value, true));
      return b;
    };
    box.appendChild(el("p", {}, on ? "This page sends them with your tool: " + named(on) : "Your orchestrator sends them with its skill, when it next checks."));
    if (on) box.appendChild(button("Turn off", ""));
    const offered = me && me.notify_tool_offered;
    if (offered) {
      box.appendChild(el("p", {}, (on ? "A changed tool is ready: " : "This page can send them itself, with no agent, using: ") + named(offered)));
      box.appendChild(button("Turn on", offered));
    }
    return box;
  }
  function allowRules() {
    const box = el("div", { class: "allow-rules" });
    box.appendChild(el("h3", {}, "Always allow rules"));
    const rules = (me && me.allow_rules) || [];
    if (!rules.length) {
      box.appendChild(el("p", { class: "muted" }, "None. An Approve card's Always allow saves one, with your passkey."));
      return box;
    }
    const ul = el("ul", { class: "files" });
    for (const r of rules) {
      const li = el("li", { class: "allow-item" });
      li.appendChild(el("code", {}, r.rule || r.key));
      li.appendChild(el("div", { class: "muted" }, "set by " + r.by + " " + r.at + " (" + r.auth + ")"));
      const b = el("button", { type: "button", class: "uk-btn uk-btn--quiet uk-btn--sm act merge-btn", "data-action": "revoke-allow", "data-key": r.key, "data-arm": "Tap again to revoke" }, "Revoke");
      li.appendChild(b);
      li.appendChild(el("p", { class: "result", role: "status" }));
      ul.appendChild(li);
    }
    box.appendChild(ul);
    return box;
  }
  async function whoami() {
    try {
      const r = await fetch(BASE + "/whoami", { credentials: "same-origin" });
      me = await r.json();
    } catch (_) { me = null; }
    renderAuth();
    placeSoon();
  }
  function windowOpen() {
    return !!(me && me.stepped_up_until && Date.parse(me.stepped_up_until) > Date.now());
  }
  const STEP_UP = new Set(["/accept", "/approve", "/apply", "/merge", "/approve-merge", "/merge-batch", "/approve-batch", "/security/set"]);
  async function stepUp(path, body) {
    const o = await post("/auth/stepup/options", { path, body });
    if (!o.ok) return o;
    try {
      const { prf, ...credential } = await assertion(o.out.options, o.out.prf);
      return { ok: true, stepup: { attempt: o.out.attempt, credential, prf } };
    } catch (e) {
      return { ok: false, status: 0, out: { error: String(e) } };
    }
  }
  async function authed(run) {
    let r = await run();
    if (r.status === 401 && (await signIn())) r = await run();
    return r;
  }
  const NAMES = {
    answer: "Answer", accept: "Accept", apply: "Apply", approve: "Approve", done: "Done", skip: "Not doing", note: "Note",
    merge: "Merge", "approve-merge": "Approve and merge", "approve-todo": "Approve", gate: "Gate", "merge-batch": "Merge all", "approve-batch": "Approve all",
    allow: "Always allow", "revoke-allow": "Revoke",
  };
  let busy = 0;
  const holder = (b) => b.closest("article") || b.closest(".batch") || b.closest(".approve-batch") || b.closest(".allow-item");
  const field = (b) => {
    const t = [...holder(b).querySelectorAll("textarea[data-field]")].find((x) => x.dataset.field === b.dataset.field);
    return t || null;
  };
  function armMerge(b) {
    if (!b.dataset.arm || b.dataset.armed) return false;
    b.dataset.label = b.textContent;
    b.dataset.armed = "1";
    b.textContent = b.dataset.arm;
    b.dataset.state = "armed";
    batchOpen(b, true);
    ruleShown(b, true);
    const wait = b.dataset.action === "merge-batch" ? 60000 : 6000;
    b._disarm = setTimeout(() => disarmMerge(b), wait);
    return true;
  }
  function disarmMerge(b) {
    clearTimeout(b._disarm);
    if (!b.dataset.armed) return;
    delete b.dataset.armed;
    b.textContent = b.dataset.label;
    delete b.dataset.state;
    batchOpen(b, false);
    ruleShown(b, false);
  }
  function ruleShown(b, open) {
    const rule = b.dataset.action === "allow" && b.parentElement.querySelector(".allow-rule");
    if (rule) rule.hidden = !open;
  }
  function batchOpen(b, open) {
    const bar = b.dataset.action === "merge-batch" && b.closest(".batch");
    if (!bar) return;
    for (const el of bar.querySelectorAll(".batch-list, .batch-cancel")) el.hidden = !open;
  }
  document.addEventListener("click", (e) => {
    const c = e.target.closest("button.batch-cancel");
    if (c) disarmMerge($("button.merge-btn", c.closest(".batch")));
  });
  function mergeRequest(b) {
    const todo = b.dataset.todo, head = b.dataset.head, card = b.dataset.card;
    switch (b.dataset.action) {
      case "merge": return b.dataset.overrideRed
        ? ["/merge", { todo, override_red: JSON.parse(b.dataset.overrideRed), head, card }]
        : ["/merge", { todo, override: !!b.dataset.override, head, card }];
      case "approve-merge": return ["/approve-merge", { todo, head, card }];
      case "approve-todo": return ["/approve", { todo, head, card }];
      case "gate": return ["/gate", { todo, gate: b.dataset.gate, action: b.dataset.op, head, card }];
      case "merge-batch": return ["/merge-batch", { items: JSON.parse(b.dataset.items), card }];
      case "approve-batch": return ["/approve-batch", { items: JSON.parse(b.dataset.items), policy: b.dataset.policy, card }];
      case "allow": return ["/security/set", { key: b.dataset.key, value: "on", rule: b.dataset.rule }];
      case "revoke-allow": return ["/security/set", { key: b.dataset.key, value: "off" }];
      default: return null;
    }
  }
  function done(out) {
    if (out.key) return out.to ? "Saved: " + out.to.rule : "Revoked " + out.key;
    if (out.results && out.policy) {
      return out.results.map((r) => "#" + r.todo + ": " + (r.status === 200 ? (r.already ? "already approved" : "approved at " + String(r.approved).slice(0, 7))
        : r.status === 202 ? (r.message || "queued") : "not approved: " + (r.error || "HTTP " + r.status))).join("\n");
    }
    if (out.results) {
      return out.results.map((r) => "#" + r.todo + ": " + (r.merged ? "merged as " + String(r.merged).slice(0, 7)
        : r.status === 202 ? (r.message || "approved; merges when green") : "not merged: " + (r.error || "HTTP " + r.status))).join("\n");
    }
    if (out.queued) return "In the merge queue";
    if (out.auto) return "Auto-merge on";
    if (out.merged) return "Merged as " + String(out.merged).slice(0, 7);
    if (out.approved) return out.message || (out.already ? "Already approved" : "Approved");
    if (out.gate) return out.gate + ": " + out.state + (out.warning ? " (" + out.warning + ")" : "");
    return out.message || "Done.";
  }
  const phone = window.matchMedia("(max-width: 480px)");
  async function act(b, keyed, held) {
    if (b.dataset.risky && phone.matches && !held) {
      notice("Hold the button to send this on a phone.", true);
      return;
    }
    if (b.classList.contains("merge-btn")) {
      if (!keyed && armMerge(b)) return;
      disarmMerge(b);
      if (b.dataset.prompt && !confirm(b.dataset.prompt)) return;
    }
    const card = holder(b);
    const result = $(".result", card);
    const subject = b.dataset.subject || "";
    const id = subject.slice(subject.indexOf(":") + 1);
    const action = b.dataset.action;
    const box = field(b);
    const text = box ? box.value.trim() : "";
    let path, body;
    const mr = mergeRequest(b);
    if (mr && b.dataset.overrideUnmet) mr[1].override_unmet = JSON.parse(b.dataset.overrideUnmet);
    if (mr) {
      [path, body] = mr;
    } else if (action === "answer") {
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
      const w = await post(path, body);
      if (!needsStepUp || !(w.status === 401 && w.out.auth === "step_up_required")) return w;
      result.textContent = "Confirm with your passkey…";
      const su = await stepUp(path, body);
      if (!su.ok) return su;
      result.textContent = "Working…";
      const r = await post(path, { ...body, stepup: su.stepup });
      whoami();
      return r;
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
    const extra = [r.out.gate ? "" : r.out.warning, r.out.github_note].filter(Boolean).join("; ");
    const msg = r.ok ? done(r.out) + (extra ? " (" + extra + ")" : "") : (r.out.error || "Failed.");
    result.className = "result " + (r.ok ? "ok" : "bad");
    if (r.ok) setTimeout(() => { advance(b); touched = 0; settle(); }, 900);
    result.textContent = msg;
    if (r.ok) notice(name + ": " + msg.split("\n")[0], false, r.out.url);
    else notice(name + " failed: " + msg.split("\n")[0], true);
    if (!r.ok) for (const x of card.querySelectorAll("button.act")) enable(x);
    if (r.ok && path === "/security/set") whoami();
    settle();
  }

  const diffs = new Map();
  function diffView(box, text) {
    const pre = el("pre", { class: "diff" });
    const block = el("div", { class: "uk-codeblock" });
    for (const l of text.split("\n")) {
      const kind = /^(diff --git|index |--- |\+\+\+ |new file|deleted file|old mode|new mode|rename |copy |similarity )/.test(l) ? "file"
        : l.startsWith("@@") ? "hunk" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "";
      pre.appendChild(el("span", kind ? { class: kind } : {}, l || " "));
    }
    block.append(pre);
    box.replaceChildren(block);
  }
  async function loadDiff(d) {
    const box = $(".diffbox", d), key = d.dataset.todo + "@" + d.dataset.head;
    const fill = (r) => {
      if (r.error) { box.replaceChildren(el("div", { class: "merge-error" }, "Couldn't load the diff: " + r.error)); return; }
      diffView(box, r.diff);
      if (r.truncated) {
        const a = el("a", { href: r.more, target: "_blank", rel: "noopener noreferrer" },
          "Showing " + r.diff.split("\n").length + " of " + r.lines + " lines; see the rest on GitHub");
        box.appendChild(a);
      }
    };
    if (diffs.has(key)) return fill(diffs.get(key));
    box.replaceChildren(el("div", { class: "muted" }, "Loading…"));
    try {
      const r = await fetch(BASE + "/diff?todo=" + encodeURIComponent(d.dataset.todo), { credentials: "same-origin", cache: "no-store" });
      const out = await r.json();
      if (!r.ok) return fill({ error: out.error || "HTTP " + r.status });
      if (out.head !== d.dataset.head) return fill({ error: "the card moved to another head; reload" });
      diffs.set(key, out);
      fill(out);
    } catch (e) { fill({ error: String(e) }); }
  }
  document.addEventListener("toggle", (e) => {
    const d = e.target;
    if (d.matches && d.matches("details.diff") && d.open) loadDiff(d);
  }, true);
  window.addEventListener("click", (e) => {
    const b = e.target.closest("button.act");
    if (!b || b.disabled) return;
    const box = field(b);
    if (box && (b.dataset.action === "note" || b.dataset.free) && !box.value.trim()) {
      box.focus();
      e.stopImmediatePropagation();
    }
  }, true);
  document.addEventListener("click", (e) => {
    const b = e.target.closest("button.act");
    if (!b || b.disabled) return;
    act(b);
  });
  document.addEventListener("uk-batch", (e) => {
    const bar = e.target.closest && e.target.closest(".approve-batch");
    if (!bar) return;
    e.preventDefault();
    const b = $("button.act", bar);
    if (b && !b.disabled) act(b, true);
  });
  document.addEventListener("click", (e) => {
    const t = e.target.closest("button.show-all");
    if (t) {
      const all = t.previousElementSibling.firstElementChild.classList.toggle("all");
      t.textContent = all ? "Show less" : "Show all";
      return;
    }
    const c = e.target.closest("button[data-copy]");
    if (!c) return;
    // The kit swallows a rejected clipboard write, so retry it here and fall back on failure.
    if (navigator.clipboard) navigator.clipboard.writeText(c.dataset.copy).catch(() => copyByHand(c));
    else copyByHand(c);
  });
  function copyByHand(c) {
    const ta = el("textarea", { class: "offscreen" });
    ta.value = c.dataset.copy;
    document.body.append(ta);
    ta.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch (_) {}
    ta.remove();
    if (!ok) return;
    const label = c.textContent;
    c.dataset.state = "copied";
    c.textContent = "Copied";
    setTimeout(() => { delete c.dataset.state; c.textContent = label; }, 1500);
  }
  const CLEARED_KEY = "podio.cleared";
  function clearedMap() {
    try { return parse(localStorage.getItem(CLEARED_KEY), {}); } catch (_) { return {}; }
  }
  function saveCleared(m) {
    const keys = Object.keys(m).sort((a, b) => (Number(m[a]) || 0) - (Number(m[b]) || 0));
    for (const k of keys.slice(0, Math.max(0, keys.length - 200))) delete m[k];
    try { localStorage.setItem(CLEARED_KEY, JSON.stringify(m)); } catch (_) {}
  }
  const rowOf = (list, id) => [...list.querySelectorAll(".uk-session")].find((r) => r.dataset.id === id) || null;
  const optionLabel = (o) => o.dataset.label || ($(".uk-option__label, .uk-btn__label", o) || o).textContent.trim();
  const itemOf = (id) => [...document.querySelectorAll(".detail-item")].find((d) => d.dataset.for === id) || null;
  function pickButton(id, opt) {
    const want = opt.dataset.pick, home = itemOf(id);
    if (!home) return null;
    return [...home.querySelectorAll("article button.act")].find((b) => b.dataset.action === want
      && !b.dataset.override && !b.dataset.overrideRed && !b.dataset.free
      && (want !== "answer" || b.dataset.reply === opt.dataset.reply)) || null;
  }
  // The inbox's order inside each section: newest first unless the reader picks another, kept
  // across visits.
  const SORT_KEY = "inbox-sort";
  const cmp = (x, y) => (x < y ? -1 : x > y ? 1 : 0);
  const sinceOf = (r) => +(r.dataset.since || 0);
  const SORTS = {
    newest: (a, b) => cmp(sinceOf(b), sinceOf(a)),
    oldest: (a, b) => cmp(sinceOf(a), sinceOf(b)),
    quick: (a, b) => cmp(+b.dataset.click || 0, +a.dataset.click || 0) || SORTS.newest(a, b),
    domain: (a, b) => (a.dataset.domain || "~").localeCompare(b.dataset.domain || "~") || SORTS.newest(a, b),
    size: (a, b) => cmp(+a.dataset.mins || 0, +b.dataset.mins || 0) || SORTS.newest(a, b),
  };
  const SORT_NAMES = [["newest", "Newest first"], ["oldest", "Oldest first"], ["quick", "Quickest first"], ["domain", "By domain"], ["size", "Shortest task first"]];
  function setupSort(list) {
    let how = "newest";
    try { const saved = localStorage.getItem(SORT_KEY); if (SORTS[saved]) how = saved; } catch (_) {}
    const sel = el("select", { id: "sort", class: "uk-select uk-select--sm", "aria-label": "Sort" });
    for (const [v, l] of SORT_NAMES) {
      const o = el("option", { value: v }, l);
      if (v === how) o.selected = true;
      sel.append(o);
    }
    const bar = el("div", { class: "inbox-sort" });
    bar.append(sel);
    list.before(bar);
    // Set before the kit defines the element, the property would only hide the kit's own.
    const apply = () => { if (list.regroup) list.compare = (a, b) => SORTS[how](a.el, b.el); };
    sel.addEventListener("change", () => {
      how = SORTS[sel.value] ? sel.value : "newest";
      try { localStorage.setItem(SORT_KEY, how); } catch (_) {}
      apply();
    });
    apply();
  }
  function armOption(opt) {
    for (const o of document.querySelectorAll(".row-act[data-state=armed]")) disarmOption(o);
    const label = $(".uk-option__label, .uk-btn__label", opt) || opt;
    opt.dataset.label = label.textContent;
    label.textContent = "Tap again: " + opt.dataset.label;
    opt.dataset.state = "armed";
    opt._disarm = setTimeout(() => disarmOption(opt), 4000);
  }
  function disarmOption(opt) {
    clearTimeout(opt._disarm);
    if (opt.dataset.state !== "armed") return;
    ($(".uk-option__label, .uk-btn__label", opt) || opt).textContent = opt.dataset.label;
    delete opt.dataset.state;
    delete opt.dataset.label;
  }
  function holdOnPhone() {
    if (!phone.matches) return;
    for (const b of document.querySelectorAll("button.act[data-risky]")) {
      if (b.closest("uk-hold-button")) continue;
      if (b.dataset.confirm) b.dataset.confirm = "Hold to send: " + b.dataset.confirm.replace(/^Tap again:? ?(to )?/, "");
      const parent = b.parentNode, next = b.nextSibling, h = document.createElement("uk-hold-button");
      h.append(b);
      parent.insertBefore(h, next);
    }
  }
  document.addEventListener("uk-hold", (e) => {
    const h = e.target.closest("uk-hold-button");
    const b = h && h.querySelector("button.act[data-risky]");
    if (!b) return;
    const box = field(b);
    const emptyBox = box && (b.dataset.action === "note" || b.dataset.free) && !box.value.trim();
    if (emptyBox) box.focus();
    // The kit lets a button with a second tap be held only once armed, and has disarmed it by now.
    if (!emptyBox && !b.disabled) act(b, false, true);
    h.reset();
  });
  phone.addEventListener("change", holdOnPhone);
  function recount(list) {
    const rows = [...list.querySelectorAll(".uk-session")].filter((r) => !r.hidden);
    for (const sec of list.querySelectorAll(".uk-section")) {
      const n = sec.querySelectorAll(".uk-session:not([hidden])").length;
      sec.hidden = !n;
      if (!n) continue;
      const c = $(".uk-section__count", sec);
      if (c) c.textContent = String(n);
      const more = $(".uk-section__more", sec);
      if (more && more.getAttribute("aria-expanded") !== "true") more.textContent = "\u2026 " + n + " more";
    }
    for (const b of document.querySelectorAll("uk-count-header .uk-count[data-filter]")) {
      const n = rows.filter((r) => r.dataset.count === b.dataset.filter).length;
      const sep = b.nextElementSibling;
      b.hidden = !n;
      if (sep && sep.classList.contains("uk-counts__sep")) sep.hidden = !n;
      b.replaceChildren(el("b", {}, String(n)), n === 1 ? b.dataset.one : b.dataset.many);
    }
  }
  // One tab at a time: Needs you has every card, Decisions, PRs and To-do are the same list
  // filtered, and More is the rest. The tab is the URL's hash, so Back and a link
  // to a card work. Without this script every tab's content shows, one under the other.
  const VIEWS = ["needs", "decisions", "prs", "todo", "more"];
  const QUEUE = { decisions: "decision", prs: "pr", todo: "todo" };
  const NONE = { needs: "Nothing needs you.", decisions: "No decisions are waiting on you.", prs: "No PRs are waiting on you.", todo: "No tasks are waiting on you." };
  let view = "needs";
  const inView = (r) => !QUEUE[view] || r.dataset.queue === QUEUE[view];
  function countViews() {
    const list = $("#inbox");
    const gone = clearedMap();
    const rows = list ? [...list.querySelectorAll(".uk-session")].filter((r) => !r.hidden && !gone[r.dataset.id]) : [];
    const needs = rows.filter((r) => r.hasAttribute("data-needs"));
    const n = { needs: needs.length };
    for (const [v, q] of Object.entries(QUEUE)) n[v] = needs.filter((r) => r.dataset.queue === q).length;
    for (const b of document.querySelectorAll("[data-view-count]")) {
      const c = n[b.dataset.viewCount];
      if (c === undefined) continue;
      if (b.textContent !== String(c)) b.textContent = String(c);
      b.toggleAttribute("data-some", c > 0);
    }
    const none = $("#view-empty");
    if (none && list) {
      none.hidden = !NONE[view] || rows.some(inView);
      none.textContent = NONE[view] || "";
    }
  }
  const VIEW_KEY = "podio.view";
  function showView(name) {
    const list = $("#inbox"), moved = name !== view;
    view = name;
    session.set(VIEW_KEY, name);
    $("main").dataset.view = name;
    for (const v of document.querySelectorAll(".view")) v.hidden = !v.dataset.in.split(" ").includes(name);
    for (const a of document.querySelectorAll("[data-view-link]")) {
      if (a.dataset.viewLink === name) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }
    countViews();
    if (!list || !list.visibleRows) return;
    list.numberRows();
    const rows = list.visibleRows();
    if (rows.length && (moved || !rows.some((r) => r.dataset.id === list.selected))) select((rows.find((r) => r.dataset.id === shownId) || rows[0]).dataset.id);
    else showItem(rows.length ? list.selected : null);
  }

  // List and detail: the selected row's card shows beside the list, or on a phone over the whole
  // screen once its row is tapped. Every kind of row does the same, and none leaves the page.
  const SEL_KEY = "podio.selected", DRAFT_KEY = "podio.drafts", PANE_KEY = "podio.pane";
  const narrow = window.matchMedia("(max-width: 899px)");
  let shownId = null;
  // A card's id carries its head or date, which a new version changes; its subject stays.
  const subjectOf = (id) => String(id || "").split("@")[0];
  const same = (ids, id) => ids.find((x) => x === id) || ids.find((x) => subjectOf(x) === subjectOf(id)) || null;
  const rowIds = () => { const l = $("#inbox"); return l && l.visibleRows ? l.visibleRows().map((r) => r.dataset.id) : []; };
  const full = () => $("main").hasAttribute("data-full");
  function select(id, focus = false) {
    const list = $("#inbox");
    if (list && list.select) list.select(id, focus);
    showItem(id);
  }
  function showItem(id) {
    const pane = $("#detail");
    if (!pane) return;
    if (id !== shownId) pane.scrollTop = 0;
    shownId = id;
    session.set(SEL_KEY, id || "");
    for (const d of pane.querySelectorAll(".detail-item")) d.hidden = d.dataset.for !== id;
    const ids = rowIds(), at = ids.indexOf(id);
    pane.hidden = !id;
    $(".detail__pos", pane).textContent = at < 0 ? "" : at + 1 + " of " + ids.length;
    $(".detail__prev", pane).disabled = at <= 0;
    $(".detail__next", pane).disabled = at < 0 || at >= ids.length - 1;
  }
  const itemHash = (id) => "#item-" + encodeURIComponent(id);
  /** Opens an item from its row: over the page on a phone, and beside the list otherwise. */
  function openItem(id) {
    if (narrow.matches) {
      if (location.hash === itemHash(id)) followHash(false);
      else { opened = true; location.hash = itemHash(id); }
      return;
    }
    select(id);
    const pane = $("#detail");
    const b = pane && pane.querySelector(".detail-item:not([hidden]) button.act:not([disabled])");
    if (b && document.activeElement && document.activeElement.closest(".uk-session")) b.focus({ preventScroll: true });
  }
  // Whether the item was opened from this page, so the phone's own Back leads to the list.
  let opened = false;
  function closeItem() {
    if (!full()) return;
    if (opened) { opened = false; history.back(); }
    else location.replace("#" + view);
  }
  function step(by) {
    const ids = rowIds(), id = ids[ids.indexOf(shownId) + by];
    if (!id) return;
    if (full()) location.replace(itemHash(id));
    else select(id);
  }
  function setFull(on) {
    $("main").toggleAttribute("data-full", on);
    for (const x of document.querySelectorAll("header, #views, .inbox__list, #view-prs, .for-you-bar, .inbox-sort")) x.inert = on && narrow.matches;
  }
  /** Shows the tab the hash names, or the item it names in the tab it was opened from. */
  function followHash(first) {
    let id = location.hash.slice(1);
    try { id = decodeURIComponent(id); } catch (_) {}
    const named = /^(item|review)-/.test(id) ? id.replace(/^(item|review)-/, "") : null;
    const item = named && same([...document.querySelectorAll(".detail-item")].map((d) => d.dataset.for), named);
    if (item) {
      const row = rowOf($("#inbox"), item), was = first ? session.get(VIEW_KEY) : view;
      showView(VIEWS.includes(was) && was !== "more" && row && (!QUEUE[was] || row.dataset.queue === QUEUE[was]) ? was : "needs");
      select(item);
      setFull(true);
      if (narrow.matches) $(".detail__back").focus({ preventScroll: true });
      return;
    }
    if (named) { opened = false; return location.replace("#" + (VIEWS.includes(session.get(VIEW_KEY)) ? session.get(VIEW_KEY) : "needs")); }
    const wasFull = full(), before = view;
    setFull(false);
    const at = VIEWS.includes(id) ? null : id && document.getElementById(id);
    const home = at && at.closest(".view");
    showView(home ? home.dataset.in.split(" ")[0] : VIEWS.includes(id) ? id : "needs");
    if (at) {
      const d = at.matches("details") ? at : at.querySelector("details");
      if (d) d.open = true;
      at.scrollIntoView({ block: "start" });
    } else if (wasFull && before === view) {
      const row = rowOf($("#inbox"), shownId);
      if (row) row.focus({ preventScroll: true });
    } else if (!first) window.scrollTo(0, 0);
  }
  function setupViews() {
    if (!$("#views")) return;
    const list = $("#inbox");
    if (list && list.visibleRows) {
      const all = list.visibleRows.bind(list);
      list.visibleRows = () => all().filter(inView);
    }
    window.addEventListener("hashchange", () => followHash(false));
    // Tapping the open tab again goes to its top, as phone apps do.
    $("#views").addEventListener("click", (e) => {
      const a = e.target.closest("[data-view-link]");
      if (a && a.hash === location.hash) window.scrollTo(0, 0);
    });
    const was = session.get(SEL_KEY), pane = Number(session.get(PANE_KEY));
    followHash(true);
    const kept = !full() && was && same(rowIds(), was);
    if (kept) select(kept);
    if (pane > 0 && subjectOf(was) === subjectOf(shownId)) $("#detail").scrollTop = pane;
  }
  /** What the person typed in each card, kept over a reload under the card's subject. */
  function setupDrafts() {
    const drafts = parse(session.get(DRAFT_KEY), {});
    const save = () => session.set(DRAFT_KEY, JSON.stringify(drafts));
    const boxes = () => document.querySelectorAll(".detail-item textarea[data-field]");
    const keyOf = (t) => subjectOf(t.closest(".detail-item").dataset.for) + " " + t.dataset.field;
    for (const t of boxes()) {
      const text = drafts[keyOf(t)];
      if (!text) continue;
      t.value = text;
      const d = t.closest("details");
      if (d) d.open = true;
    }
    document.addEventListener("input", (e) => {
      const t = e.target;
      if (!t.matches || !t.matches(".detail-item textarea[data-field]")) return;
      if (t.value) drafts[keyOf(t)] = t.value;
      else delete drafts[keyOf(t)];
      save();
    });
    dropDrafts = (item) => {
      for (const t of item.querySelectorAll("textarea[data-field]")) { delete drafts[keyOf(t)]; t.value = ""; }
      save();
    };
  }
  let dropDrafts = () => {};
  function setupInbox() {
    holdOnPhone();
    const list = $("#inbox");
    if (!list) return;
    const gone = clearedMap();
    const here = new Set([...list.querySelectorAll(".uk-session")].map((r) => r.dataset.id));
    let hid = 0;
    for (const row of list.querySelectorAll(".uk-session")) {
      if (gone[row.dataset.id]) { row.remove(); hid++; }
    }
    if (hid) recount(list);
    const pane = $("#detail");
    const show = $("#show-cleared");
    const showCleared = () => {
      const n = Object.keys(clearedMap()).filter((id) => here.has(id) && (rowOf(list, id) === null || rowOf(list, id).hidden)).length;
      if (!show) return;
      show.hidden = !n;
      show.textContent = "Show cleared (" + n + ")";
    };
    if (show) show.onclick = () => {
      const m = clearedMap();
      for (const id of here) delete m[id];
      saveCleared(m);
      reload();
    };
    showCleared();
    let clearing = null;
    list.addEventListener("uk-clear", (e) => {
      const m = clearedMap();
      m[e.detail.id] = Date.now();
      saveCleared(m);
      clearing = e.detail.id;
      setTimeout(() => { recount(list); showCleared(); });
    });
    list.addEventListener("uk-undo", () => {
      const row = clearing && rowOf(list, clearing);
      if (row && !row.hidden) {
        const m = clearedMap();
        delete m[clearing];
        saveCleared(m);
      }
      clearing = null;
      recount(list);
      showCleared();
      settle();
    });
    for (const ev of ["uk-remove", "uk-archive"]) list.addEventListener(ev, (e) => e.preventDefault());
    list.addEventListener("uk-open", (e) => openItem(e.detail.id));
    /** Presses the card's own button for a row's button or a number key, with its second tap. */
    const press = (id, opt) => {
      const b = pickButton(id, opt);
      if (!b || b.disabled) {
        fail("Not sent: " + optionLabel(opt) + (me && me.session ? " isn't available on this card now." : ". Sign in first."));
        return;
      }
      // A phone holds a risky button, which needs the card open to read.
      if (b.closest("uk-hold-button") && phone.matches) return openItem(id);
      if (opt.dataset.state !== "armed") return armOption(opt);
      disarmOption(opt);
      act(b, true);
    };
    list.addEventListener("click", (e) => {
      const opt = e.target.closest(".row-act");
      if (!opt) return;
      e.stopPropagation();
      const id = opt.closest(".uk-session").dataset.id;
      if (!narrow.matches) select(id);
      press(id, opt);
    }, true);
    setupSort(list);
    // The kit selects a row on a click or an arrow key; the detail follows the selection.
    new MutationObserver(() => {
      if (list.selected && list.selected !== shownId && rowIds().includes(list.selected)) showItem(list.selected);
    }).observe(list, { subtree: true, attributes: true, attributeFilter: ["aria-selected"] });
    list.addEventListener("click", (e) => {
      const row = e.target.closest(".uk-session");
      if (row && narrow.matches && !e.target.closest("button, a")) openItem(row.dataset.id);
    });
    // Space opens like Enter: the kit's own would draw a second, empty reply box in the row.
    list.addEventListener("keydown", (e) => {
      if (e.key !== " " && e.key !== "Enter") return;
      if (e.target.closest(".row-act")) return e.stopPropagation();
      if (e.key !== " " || !list.selected) return;
      e.preventDefault();
      e.stopPropagation();
      openItem(list.selected);
    }, true);
    // A number key presses the shown card's matching button, as a tap would: the first press arms
    // "Tap again" where it shows, the second sends.
    list.closest(".inbox").addEventListener("keydown", (e) => {
      if (e.key === "Escape" && pane.contains(e.target) && !e.target.matches("[data-state=armed]")) {
        if (full()) return closeItem();
        const row = rowOf(list, shownId);
        if (row) row.focus();
        return;
      }
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || !/^[1-9]$/.test(e.key)) return;
      const a = document.activeElement;
      if (a && a.matches("textarea, select, input:not([type=checkbox]):not([type=radio])")) return;
      const item = itemOf(shownId);
      const opt = item && item.querySelectorAll(".detail-options .uk-option")[+e.key - 1];
      if (!opt) return;
      e.preventDefault();
      e.stopPropagation();
      // A held key is one press: its repeats would send what the first only armed.
      if (e.repeat) return;
      const b = pickButton(shownId, opt);
      if (!b || b.disabled) {
        fail("Not sent: " + optionLabel(opt) + (me && me.session ? " isn't available on this card now." : ". Sign in first."));
        return;
      }
      b.focus();
      b.click();
    }, true);
    $(".detail__back").onclick = closeItem;
    $(".detail__prev").onclick = () => step(-1);
    $(".detail__next").onclick = () => step(1);
    narrow.addEventListener("change", () => setFull(full()));
    const keys = $("#keys");
    if (keys) keys.onclick = () => document.dispatchEvent(new CustomEvent("uk-shortcuts"));
  }
  function setupAttention() {
    const list = $("#inbox");
    const badge = $("#attn-badge");
    const palette = $("uk-command-palette");
    const rows = () => (list ? [...list.querySelectorAll(".uk-session")] : []);
    // A filter hides rows too, so only a cleared id takes a row out of the count.
    const count = () => {
      const gone = clearedMap();
      return rows().filter((r) => r.hasAttribute("data-needs") && !gone[r.dataset.id]).length;
    };
    function update() {
      const n = count();
      document.title = (n ? "(" + n + ") " : "") + document.title.replace(/^\(\d+\) /, "");
      if (badge) {
        badge.hidden = !n;
        badge.textContent = String(n);
        badge.setAttribute("aria-label", n + " need you");
      }
      countViews();
    }
    if (list) new MutationObserver(update).observe(list, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden"] });
    if (list) for (const ev of ["uk-clear", "uk-undo"]) list.addEventListener(ev, () => setTimeout(update));
    update();
    if (!palette || !list) return;
    for (const item of palette.querySelectorAll(".uk-palette__item")) {
      if (!rowOf(list, item.dataset.id)) item.remove();
    }
    if (palette.refresh) palette.refresh();
    palette.addEventListener("uk-command", (e) => {
      const row = rowOf(list, e.detail.id);
      if (!row) return;
      if (view === "more" || !inView(row)) {
        // pushState sends no hashchange, which would select the tab's first row over this one.
        history.pushState(null, "", "#needs");
        showView("needs");
      }
      row.scrollIntoView({ block: "nearest" });
      if (!narrow.matches) row.focus();
      openItem(row.dataset.id);
    });
  }
  function typing() {
    // A card's own text is kept over a reload; anything else typed isn't. A setting shown with its
    // stored value isn't typed.
    return [...document.querySelectorAll("main textarea, main input:not([type=radio]):not([type=checkbox])")].some((x) => x.value !== x.defaultValue && !x.closest(".detail-item"));
  }
  const undoing = () => [...document.querySelectorAll("uk-undo-bar")].some((u) => u.active);
  let pending = false;
  function settle() {
    if (!pending) return;
    const note = $("#stale");
    if (busy || signing || typing() || undoing() || engaged()) { if (note) note.hidden = false; return; }
    reload();
  }
  // A reload never lands under a hand: not while a field has focus or a button waits for its second
  // tap, nor within a moment of the last press.
  let touched = 0;
  for (const ev of ["pointerdown", "keydown"]) document.addEventListener(ev, () => { touched = Date.now(); }, true);
  const engaged = () => Date.now() - touched < 2500
    || !!document.querySelector("main [data-state=armed], main [data-holding]")
    || !!(document.activeElement && document.activeElement.matches("main textarea, main select"));
  const SETTLES = new Set(["answer", "accept", "apply", "approve", "done", "skip", "merge", "approve-merge", "approve-todo"]);
  /** After an action went through on a card, moves on to the next one. */
  function advance(b) {
    const item = b.closest(".detail-item");
    if (!item || !SETTLES.has(b.dataset.action)) return;
    dropDrafts(item);
    const id = item.dataset.for, ids = rowIds(), at = ids.indexOf(id);
    const next = ids[at + 1] || ids[at - 1];
    const row = rowOf($("#inbox"), id);
    if (row) row.dataset.acted = "";
    if (shownId !== id) return;
    if (!next) return closeItem();
    if (full()) location.replace(itemHash(next));
    else select(next);
  }
  setInterval(settle, 3000);
  function onVersion(v) {
    if (!v || v === document.body.dataset.version) return;
    pending = true;
    settle();
  }
  async function tabCounts() {
    if (!$("#tabs")) return;
    try {
      const r = await fetch("/tabs.json", { cache: "no-store", credentials: "same-origin" });
      if (!r.ok) return;
      for (const t of (await r.json()).tabs) {
        const el = document.querySelector(`[data-tab-count="${CSS.escape(t.scope)}"]`);
        if (el) { el.textContent = String(t.count); el.setAttribute("aria-label", `${t.count} need you`); }
      }
    } catch (_) {}
  }
  async function check() {
    tabCounts();
    try {
      const r = await fetch(BASE + "/cards.json", { cache: "no-store", credentials: "same-origin" });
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
    es = new EventSource(BASE + "/events");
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
    renderNotices();
    setupInbox();
    setupAttention();
    setupViews();
    setupDrafts();
    restoreScroll();
    tick();
    setInterval(tick, 30000);
    if ($("#tabs")) setInterval(tabCounts, 30000);
    const rb = $("#reload");
    if (rb) rb.onclick = reload;
    whoami().then(() => { restoreScroll(); session.del(SCROLL_KEY); });
    listen();
  });
})();
