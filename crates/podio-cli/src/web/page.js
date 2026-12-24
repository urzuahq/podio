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
  const subjectOf = podioPatch.subject;
  let openMap = parse(session.get(OPEN_KEY), {});
  function saveOpen() {
    const keys = Object.keys(openMap);
    for (const k of keys.slice(0, Math.max(0, keys.length - 200))) delete openMap[k];
    session.set(OPEN_KEY, JSON.stringify(openMap));
  }
  function restoreOpen(root = document) {
    for (const d of root.querySelectorAll("details[data-key]")) {
      const k = subjectOf(d.dataset.key);
      if (Object.prototype.hasOwnProperty.call(openMap, k)) d.open = !!openMap[k];
    }
  }
  document.addEventListener("toggle", (e) => {
    const d = e.target;
    if (!d || d.tagName !== "DETAILS" || !d.dataset.key) return;
    openMap[subjectOf(d.dataset.key)] = d.open;
    saveOpen();
  }, true);
  function restoreScroll() {
    const y = Number(session.get(SCROLL_KEY));
    if (y > 0) window.scrollTo(0, y);
  }
  /** Only ever at the person's own press, for a page build this script can't show. */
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
        // It stays while the pointer is on it, or while its going would move what the pointer is on.
        const end = () => (handOn($("#notices")) || ($("#notices").dataset.inline !== undefined && aims().length) ? setTimeout(end, 500) : dismiss(n));
        setTimeout(end, Math.max(0, n.until - Date.now()));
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
    // In the page's flow it moves what is below it, which waits for a hand to leave.
    const aimed = aims();
    box.dataset.inline = "";
    if (!moves(aimed)) return;
    delete box.dataset.inline;
    const clear = (up) => !aimed.some((a) => a.top + a.height > r.top - up && a.top < r.bottom - up);
    for (let up = 0; r.top - up >= gap; up += gap) if (clear(up)) { box.style.setProperty("--uk-toast-offset", up + "px"); break; }
  }
  let placing = 0;
  const placeSoon = () => { clearTimeout(placing); placing = setTimeout(() => (handOn($("#notices")) ? placeSoon() : placeNotice()), 120); };
  addEventListener("scroll", placeSoon, { passive: true, capture: true });
  addEventListener("resize", placeSoon);
  // A live update can bring a button in under a notice that is already up.
  setInterval(() => { if (inTheWay() && !handOn($("#notices"))) placeNotice(); }, 1000);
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
    const aimed = aims();
    for (const t of root.querySelectorAll("time[datetime]")) {
      const iso = t.getAttribute("datetime");
      if ((!t.dataset.rel && t.textContent !== iso) || selected(t)) continue;
      const d = new Date(iso);
      if (isNaN(d)) continue;
      if (!t.dataset.rel) {
        t.dataset.rel = "ago";
        t.title = d.toLocaleString();
      }
      const a = rel(d);
      const text = t.dataset.rel === "waiting" ? a.replace(/ ago$/, "") : a;
      if (t.textContent === text) continue;
      const had = t.textContent;
      t.textContent = text;
      if (aimed.length && moves(aimed)) t.textContent = had;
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
  async function post(path, body, again) {
    const headers = { "Content-Type": "application/json", "X-Podio": "1" };
    if (me && me.csrf) headers["X-Podio-Csrf"] = me.csrf;
    let r;
    try { r = await fetch(BASE + path, { method: "POST", headers, body: JSON.stringify(body), credentials: "same-origin" }); } catch (_) {
      return { ok: false, status: 0, out: { error: "No answer from podio, so this page can't tell whether it went through. Check before you press again." } };
    }
    let out = {};
    try { out = await r.json(); } catch (_) { out = { error: "no answer" }; }
    // Signing in on another tab changes the token this page holds.
    if (r.status === 403 && !again && /token is missing or stale/.test(out.error || "")) {
      const had = me && me.csrf;
      await whoami(true);
      if (me && me.csrf && me.csrf !== had) return post(path, body, true);
    }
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
  // Kept for the tab, since a step can leave for GitHub and come back.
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
    // Two confirmations in a row: the sign-in box stays as it is between them.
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
    drawn = JSON.stringify(me);
    authLate = false;
    enableAll();
  }
  // The sign-in state as last drawn, and whether a newer one waits for the person to finish there.
  let drawn = "", authLate = false;
  const authInUse = () => busy > 0 || !!signing || [$("#auth"), $("#account")].some((b) => b && (inUse(b) || holdsWork(b)));
  function enableAll() {
    for (const b of document.querySelectorAll("button.act")) {
      if (!b.closest("[data-busy], [data-acted], [data-gone]")) enable(b);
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
    const text = asYouText(p);
    if (p.textContent !== text) p.textContent = text;
  }
  function asYouText(p) {
    if (!me || !me.can_answer) return "";
    if (me.github_login) {
      return p.dataset.as === "apply"
        ? "Commits it as you (" + me.github_login + ") and pushes to " + p.dataset.branch + "; it never merges."
        : "Accepts it as you (" + me.github_login + "): your GitHub login is recorded as the decider.";
    } else {
      return "Your GitHub login isn't known: podio config github_logins=" + me.login + "=<github login>";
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
  // Posts an action a passkey may have to confirm. Until it ends, no update draws the sign-in box.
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
  /** Reads who is signed in. A `quiet` read, one the person didn't ask for, draws only a change, and
   * not while they are using the box it is drawn in. */
  async function whoami(quiet) {
    try {
      const r = await fetch(BASE + "/whoami", { credentials: "same-origin" });
      if (quiet === true && !r.ok) return;
      me = await r.json();
    } catch (_) {
      if (quiet === true) return;
      me = null;
    }
    if (quiet === true) {
      if (JSON.stringify(me) === drawn) return;
      if (authInUse()) { authLate = true; return enableAll(); }
    }
    if (quiet === true) drawAuth();
    else keepPlace(renderAuth);
    placeSoon();
  }
  /** Draws a sign-in box the person didn't ask for, unless that would move what they are aiming at. */
  function drawAuth() {
    const aimed = aims(), boxes = [$("#auth"), $("#account")].filter(Boolean);
    if (aimed.length && !ghReturn()) {
      const had = boxes.map((b) => [...b.childNodes]), was = drawn, put = scrolls();
      renderAuth();
      const moved = moves(aimed);
      boxes.forEach((b, i) => b.replaceChildren(...had[i]));
      put();
      drawn = was;
      authLate = moved;
      if (moved) return;
    }
    keepPlace(renderAuth);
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
        : ["/merge", { todo, override: !!b.dataset.override, override_unmet: b.dataset.overrideUnmet ? JSON.parse(b.dataset.overrideUnmet) : undefined, head, card }];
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
      return out.results.map((r) => "#" + r.todo + ": " + (stopped(r) || (r.status === 200 ? (r.already ? "already approved" : "approved at " + String(r.approved).slice(0, 7))
        : r.status === 202 ? (r.message || "queued") : "not approved: " + itemWhy(r)))).join("\n");
    }
    if (out.results) {
      return out.results.map((r) => "#" + r.todo + ": " + (stopped(r) || (r.merged ? "merged as " + String(r.merged).slice(0, 7)
        : r.status === 202 ? (r.message || "approved; merges when green") : "not merged: " + itemWhy(r)))).join("\n");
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
    const refused = refusal(b);
    if (refused) return refused();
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
    acts++;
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
      acts++;
      delete card.dataset.busy;
    }
    const name = NAMES[action] || "Action";
    const extra = [r.out.gate ? "" : r.out.warning, r.out.github_note].filter(Boolean).join("; ");
    const moved = r.status === 409;
    const open = r.ok && SETTLES.has(action) && !settles(r.out, r.status);
    const msg = open && !r.out.merged ? stopped({ ...r.out, status: r.status }).replace(/^./, (c) => c.toUpperCase()) : r.ok ? done(r.out) + (extra ? " (" + extra + ")" : "") : moved ? lookAgain(r.out.error, r.out.github_asked) : (r.out.error || "Failed.");
    result.className = "result " + (r.ok && !open ? "ok" : "bad");
    if (r.ok && !open) acted(b, r.out);
    if (r.ok && !open && SETTLES.has(action)) setTimeout(() => { advance(b); settle(true); }, 900);
    if (r.ok && action === "note" && box) clearBox(box);
    if (moved || open) forced.add(cardOf(b));
    result.textContent = msg;
    // The bar a batch ran from can go with its cards, so what didn't go through stays in the notice.
    const all = r.ok && r.out.results || [], missed = all.filter((x) => !wentThrough(x));
    if (missed.length) notice(name + ": " + (all.length - missed.length) + " of " + all.length + " went through. " + done({ ...r.out, results: missed }).split("\n").join("; "), true);
    else if (r.ok) notice(name + ": " + msg.split("\n")[0], open, r.out.url);
    else notice(name + " failed: " + msg.split("\n")[0], true);
    enableAll();
    if (r.ok && path === "/security/set") whoami();
    if (moved || open) settle(true);
    sync();
  }
  // The page brings the new version itself, so an error's own advice to reload is left out.
  const noReload = (why) => String(why || "").replace(/[;:,.]?\s*(and )?reload\b.*$/, "");
  /** Whether an action settled its card. One answered 200 with a warning did something, such as an
   * approval on GitHub, but its card changed and is still open. */
  const settles = (out, status) => status === 202 || (status === 200 && !out.warning);
  /** What an action says that did part of it and left its card open. */
  const stopped = (x) => (x.status === 200 && x.warning && !x.merged ? itemWhy({ error: x.warning }) : "");
  const wentThrough = (x) => !!x.merged || settles(x, x.status);
  /** One item of a batch that didn't go through: why, and to look again when its card changed. */
  const itemWhy = (r) => { const why = r.error || "HTTP " + r.status, said = noReload(why); return said === why ? why : said + "; look again"; };
  /** What a refused action says. Whether anything was sent is said only as the server reports it. */
  function lookAgain(why, asked) {
    const said = noReload(why || "Refused").replace(/^./, (c) => c.toUpperCase());
    return asked === false ? said + ", so nothing was sent. Look again." : asked === true ? said + ". GitHub may already have been asked: check there before you press again." : said + ". Look again.";
  }
  /** Why a button may not be pressed: its card is over, or a newer one waits to be shown. */
  function refusal(b) {
    const say = (text) => () => {
      const result = $(".result", holder(b));
      if (result) { result.className = "result bad"; result.textContent = text; }
      notice(text, true);
    };
    if (b.closest("[data-gone]")) return say("This is done, so nothing was sent.");
    if (!latest || !b.dataset.card || latest.cards.has(b.dataset.card)) return unconfirmed(b, say);
    return () => {
      disarmMerge(b);
      forced.add(cardOf(b));
      settle(true);
      say(lookAgain("the card changed", false))();
    };
  }
  /** Text typed on another version of the card isn't sent until the person has pressed once with
   * this version in front of them. */
  function unconfirmed(b, say) {
    const t = field(b);
    if (!t || !t.value.trim() || !t.closest(".detail-item") || writtenOn(t) === b.dataset.card) return null;
    return () => {
      const id = t.closest(".detail-item").dataset.for;
      if (paneShown() && shownId === id) {
        keepDraft(t, b.dataset.card);
        showItem(shownId, true);
      } else openItem(id);
      say(b.dataset.free ? "The question changed. Check your answer still fits, then send." : "This changed. Check what you wrote still fits, then press again.")();
    };
  }

  const JUST_MS = 500;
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
    d._head = d.dataset.head;
    const box = $(".diffbox", d), key = d.dataset.todo + "@" + d.dataset.head;
    const fill = (r) => {
      if (key !== d.dataset.todo + "@" + d.dataset.head) return;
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
      if (out.head !== d.dataset.head) return fill({ error: "the PR moved to another commit; the card will follow" });
      diffs.set(key, out);
      fill(out);
    } catch (e) { fill({ error: String(e) }); }
  }
  document.addEventListener("toggle", (e) => {
    const d = e.target;
    if (d.matches && d.matches("details.diff") && d.open) loadDiff(d);
  }, true);
  // Where each button on the screen was before the page last changed, which of them stayed there,
  // and when it did.
  let before = { at: -JUST_MS, boxes: [], stayed: new Set() };
  /** Notes a change that moved buttons, given where they were. */
  function noteMoved(were) {
    const now = new Map(buttonsNow());
    const stayed = new Set(were.filter(([b, r]) => { const n = now.get(b); return n && Math.abs(n.top - r.top) < 1 && Math.abs(n.left - r.left) < 1; }).map(([b]) => b));
    if (stayed.size < were.length || stayed.size < now.size) before = { at: performance.now(), boxes: were, stayed };
  }
  const buttonsNow = () => [...document.querySelectorAll("button.act, .row-act")]
    .map((b) => [b, b.getBoundingClientRect()]).filter(([, r]) => r.width && r.bottom > 0 && r.top < innerHeight);
  /** Whether the page changed a moment ago so that a click meets another button than the one that was
   * there, or none. A key acts on what has focus, wherever it is. */
  function missed(e, on) {
    if (!e.detail || performance.now() - before.at >= JUST_MS) return false;
    const was = before.boxes.find(([, r]) => e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom);
    return was && was[0] === on ? false : (!!was && !before.stayed.has(was[0])) || (!!on && !before.stayed.has(on));
  }
  // The updates hold still under a hand, so this is for what gets past them.
  window.addEventListener("click", (e) => {
    const b = e.target.closest("button.act, .row-act");
    const stop = () => { e.preventDefault(); e.stopImmediatePropagation(); };
    const enabled = b && !b.disabled ? b : null;
    if (missed(e, enabled)) {
      stop();
      return notice("This just changed. Look again before you press.", true);
    }
    if (!enabled) return;
    const item = b.closest(".detail-item");
    // What the card asks changed a moment ago, so the press was meant for the old one.
    if (item && performance.now() - (item._changed ?? -JUST_MS) < JUST_MS) {
      stop();
      return notice("This just changed. Look again before you press.", true);
    }
    if (b.matches(".row-act")) return;
    // Before the kit arms it, so the press after this one is the first of the usual two.
    const refused = b.dataset.state !== "armed" && refusal(b);
    if (refused) {
      stop();
      return refused();
    }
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
      if (/^Tap again/.test(b.dataset.confirm || "")) b.dataset.confirm = "Hold to send: " + b.dataset.confirm.replace(/^Tap again:? ?(to )?/, "");
      if (b.closest("uk-hold-button")) continue;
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
    const rows = waitingRows().filter((r) => !r.hidden && !gone[r.dataset.id]);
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
      none.hidden = !NONE[view] || rows.some(inView) || !!$("#view-needs p.empty:not([id])");
      none.textContent = NONE[view] || "";
    }
  }
  /** The rows still open: those listed, and the new ones held back from a list in use. */
  function waitingRows() {
    const list = $("#inbox");
    return [...(list ? list.querySelectorAll(".uk-session:not([data-gone]):not([data-acted])") : []), ...late];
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
  const same = (ids, id) => ids.find((x) => x === id) || ids.find((x) => subjectOf(x) === subjectOf(id)) || null;
  const rowIds = () => { const l = $("#inbox"); return l && l.visibleRows ? l.visibleRows().map((r) => r.dataset.id) : []; };
  const full = () => $("main").hasAttribute("data-full");
  function select(id, focus = false) {
    const list = $("#inbox");
    if (list && list.select) list.select(id, focus);
    showItem(id);
  }
  /** Shows an item in the detail; a `quiet` call only brings what surrounds it up to date. */
  function showItem(id, quiet = false) {
    const pane = $("#detail");
    if (!pane) return;
    if (id !== shownId) {
      pane.scrollTop = 0;
      for (const p of ["height", "padding-bottom"]) pane.style.removeProperty(p);
      if (itemOf(shownId)) itemOf(shownId).style.removeProperty("margin-top");
      if (!quiet) giveBackRoom();
      setTimeout(settle, 0);
    }
    shownId = id;
    session.set(SEL_KEY, id || "");
    for (const d of pane.querySelectorAll(".detail-item")) d.hidden = d.dataset.for !== id;
    const ids = rowIds(), at = ids.indexOf(id), item = itemOf(id), over = !!item && item.dataset.gone !== undefined;
    pane.hidden = !id;
    const rewritten = !!item && [...item.querySelectorAll("textarea[data-field]")].some((t) => t.value.trim() && writtenOn(t) !== id);
    const note = item && item.dataset.newer !== undefined ? " · new version waiting" : rewritten ? " · changed since you wrote" : "";
    const pos = $(".detail__pos", pane), text = over ? "This is done" : at < 0 ? "" : at + 1 + " of " + ids.length + note;
    pos.setAttribute("aria-live", quiet ? "off" : "polite");
    if (pos.textContent !== text) pos.textContent = text;
    pos.toggleAttribute("data-gone", over);
    $(".detail__prev", pane).disabled = at <= 0;
    $(".detail__next", pane).disabled = !over && (at < 0 || at >= ids.length - 1);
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
    const ids = rowIds(), at = ids.indexOf(shownId), id = ids[at + by] || (itemOf(shownId) && itemOf(shownId).dataset.gone !== undefined ? ids[at - by] : null);
    if (!id) return full() ? closeItem() : showItem(null);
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
    window.addEventListener("hashchange", () => followHash(false));
    narrow.addEventListener("change", () => setFull(full()));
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
  /** What the person typed in each card, kept in the tab under the card's subject, with the full id
   * of the card it was started on or last confirmed on. */
  const drafts = parse(session.get(DRAFT_KEY), {});
  const saveDrafts = () => session.set(DRAFT_KEY, JSON.stringify(drafts));
  const draftKey = (t) => subjectOf(t.closest(".detail-item").dataset.for) + " " + t.dataset.field;
  function restoreDrafts(root = document) {
    for (const t of root.querySelectorAll("textarea[data-field]")) {
      const draft = t.closest(".detail-item") && drafts[draftKey(t)];
      if (!draft || t.value) continue;
      t.value = typeof draft === "string" ? draft : draft.text;
      if (t.parentNode.refresh) t.parentNode.refresh();
      const d = t.closest("details");
      if (d) d.open = true;
    }
  }
  document.addEventListener("input", (e) => {
    const t = e.target;
    if (!t.matches || !t.matches(".detail-item textarea[data-field]")) return;
    const had = drafts[draftKey(t)];
    if (t.value) return keepDraft(t, had ? writtenOn(t) : t.closest(".detail-item").dataset.for);
    delete drafts[draftKey(t)];
    saveDrafts();
  });
  function keepDraft(t, card) {
    drafts[draftKey(t)] = { text: t.value, card };
    saveDrafts();
  }
  /** The card a box's text was written on; "" when it isn't known, as for text the browser put back. */
  const writtenOn = (t) => (drafts[draftKey(t)] || {}).card || "";
  function clearBox(t) {
    t.value = "";
    if (t.parentNode.refresh) t.parentNode.refresh();
    if (!t.closest(".detail-item")) return;
    delete drafts[draftKey(t)];
    saveDrafts();
  }
  const dropDrafts = (item) => { for (const t of item.querySelectorAll("textarea[data-field]")) clearBox(t); };
  const listedRows = () => [...podioPatch.base.querySelectorAll("#inbox .uk-session")].map((b) => podioPatch.nodeOf(b));
  function showCleared() {
    const show = $("#show-cleared"), list = $("#inbox");
    if (!show || !list) return;
    const gone = clearedMap(), n = listedRows().filter((r) => gone[r.dataset.id] && (!r.isConnected || r.hidden)).length;
    show.hidden = !n;
    show.textContent = "Show cleared (" + n + ")";
  }
  /** Takes the cleared rows out of the list, and puts back any that is no longer cleared. */
  function placeCleared(list) {
    const gone = clearedMap();
    let hid = 0, back = 0;
    for (const row of listedRows()) {
      if (gone[row.dataset.id]) { row.remove(); hid++; }
      else if (!row.isConnected) { row.hidden = false; list.prepend(row); back++; }
    }
    if (back) arrange(list);
    if (hid) recount(list);
    showCleared();
  }
  /** Has the kit put the rows in their order now, with the shown item's row still selected. */
  function arrange(list) {
    if (!list.regroup) return;
    list.regroup();
    if (shownId && list.selected !== shownId && rowOf(list, shownId)) list.select(shownId, false);
  }
  /** Sets up the list, the detail and the palette; again only for ones that weren't there before. */
  function setupInbox() {
    holdOnPhone();
    const list = $("#inbox");
    if (!list || list._ready) return;
    list._ready = true;
    if (list.visibleRows) {
      const all = list.visibleRows.bind(list);
      list.visibleRows = () => all().filter(inView);
    }
    placeCleared(list);
    const pane = $("#detail"), show = $("#show-cleared");
    if (show) show.onclick = () => {
      const m = clearedMap();
      for (const row of listedRows()) delete m[row.dataset.id];
      saveCleared(m);
      placeCleared(list);
      updateAttention();
      if (!shownId) showView(view);
    };
    const pill = el("button", { type: "button", id: "new-rows", class: "uk-btn uk-btn--primary uk-btn--sm", hidden: "" }), over = el("div", { class: "new-rows" });
    pill.onclick = () => { bringIn = true; settle(true); };
    over.append(pill);
    list.closest(".inbox__list").prepend(over);
    list.addEventListener("pointerdown", () => { listTouched = Date.now(); });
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
    const keys = $("#keys");
    if (keys) keys.onclick = () => document.dispatchEvent(new CustomEvent("uk-shortcuts"));
  }
  // A filter hides rows too, so only a cleared id takes a row out of the count.
  function updateAttention() {
    const gone = clearedMap(), n = waitingRows().filter((r) => r.hasAttribute("data-needs") && !gone[r.dataset.id]).length;
    const title = (n ? "(" + n + ") " : "") + document.title.replace(/^\(\d+\) /, "");
    if (document.title !== title) document.title = title;
    const badge = $("#attn-badge");
    if (badge) {
      badge.hidden = !n;
      if (badge.textContent !== String(n)) badge.textContent = String(n);
      badge.setAttribute("aria-label", n + " need you");
    }
    countViews();
  }
  /** Leaves in the palette only what the list has. */
  function trimPalette() {
    const list = $("#inbox"), palette = $("uk-command-palette");
    if (!list || !palette) return;
    const listed = new Set(podioPatch.base ? [...podioPatch.base.querySelectorAll(".uk-palette__item")].map((b) => podioPatch.nodeOf(b)) : []);
    const into = $(".uk-palette__list", palette);
    for (const item of listed) {
      const row = rowOf(list, item.dataset.id), on = !!row && row.dataset.gone === undefined;
      if (!on && item.isConnected) item.remove();
      else if (on && !item.isConnected) into.append(item);
    }
    if (palette.refresh) palette.refresh();
  }
  function setupAttention() {
    const list = $("#inbox"), palette = $("uk-command-palette");
    updateAttention();
    if (!list || list._counted) return;
    list._counted = true;
    new MutationObserver(updateAttention).observe(list, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden"] });
    for (const ev of ["uk-clear", "uk-undo"]) list.addEventListener(ev, () => setTimeout(updateAttention));
    if (!palette) return;
    trimPalette();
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
  /** Whether a box in `node` holds text the person typed. A setting shown with its stored value isn't
   * typed. */
  const typed = (node) => [node, ...node.querySelectorAll("textarea, input:not([type=radio]):not([type=checkbox])")].some((x) => x.matches("textarea, input:not([type=radio]):not([type=checkbox])") && x.value !== x.defaultValue);
  const undoing = () => [...document.querySelectorAll("uk-undo-bar")].some((u) => u.active);
  // Live updates. The page takes each newer render in place, one card at a time and each card whole:
  // its row, its detail and its palette entry together, so what a button sends is what its card says.
  // What the person is using waits, and is tried again once they are done with it.
  const selected = (node) => { const s = getSelection(); return !!s && !s.isCollapsed && s.containsNode(node, true); };
  /** Whether taking `node` out would lose focus, a selection or typed text. */
  const holdsWork = (node) => node.contains(document.activeElement) || selected(node) || typed(node);
  const UNSENT = "[data-state=armed], [data-armed], [data-holding], [data-busy]";
  let pressed = null, releasing = 0;
  const press = (e) => { clearTimeout(releasing); pressed = e.target; };
  // The click comes after the release.
  const release = () => { clearTimeout(releasing); releasing = setTimeout(() => { pressed = null; settle(); }, 400); };
  document.addEventListener("pointerdown", press, true);
  document.addEventListener("keydown", (e) => { if ((e.key === " " || e.key === "Enter") && e.target.matches("button, summary, a")) press(e); }, true);
  for (const ev of ["pointerup", "pointercancel", "keyup"]) document.addEventListener(ev, release, true);
  window.addEventListener("blur", release);
  /** Whether something in `node` is pressed, held, waiting for its second tap or being sent. */
  const inUse = (node) => node.matches(UNSENT) || !!node.querySelector(UNSENT) || (!!pressed && node.contains(pressed));

  let listTouched = 0, bringIn = false;
  const hovers = window.matchMedia("(hover: hover)");
  /** Whether a row coming, going or moving would shift the list under the person. */
  function listInUse() {
    const list = $("#inbox");
    if (!list || bringIn || view === "more") return false;
    const pointed = mouse && hovers.matches && clock() - mouse.since < REST_MS && handOn(list.closest(".inbox__list"));
    return window.scrollY > 4 || undoing() || inUse(list) || selected(list) || Date.now() - listTouched < 2500 || pointed
      || aims().some((a) => !a.rested && list.contains(a.el));
  }
  // What the person is aiming at. No update may move it: not the control the pointer or a finger is
  // on or near, nor a button with keyboard focus. After a while at rest an update may come in if the
  // page can scroll by as much as it would have moved the control.
  const NEAR = 24, REST_MS = 10000, LIFT_MS = 700, SCROLL_MS = 300;
  const AIMABLE = "button, summary, select, a[href], .uk-session";
  let mouse = null, finger = null, keyedAt = 0, scrolledAt = -SCROLL_MS, ownScroll = -SCROLL_MS;
  const clock = () => performance.now();
  const reachable = (e) => { const r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight && !e.closest("[inert]") ? r : null; };
  const distance = (r, p) => Math.hypot(Math.max(r.left - p.x, 0, p.x - r.right), Math.max(r.top - p.y, 0, p.y - r.bottom));
  /** Whether the pointer or a finger is on or near `e`. */
  function handOn(e) {
    const r = e && e.getBoundingClientRect();
    return !!r && r.width > 0 && [mouse, finger].some((p) => p && distance(r, p) <= NEAR);
  }
  /** Each control aimed at, nearest first, with where it is and whether the hand has been at rest. */
  function aims() {
    const found = new Map(), now = clock();
    const add = (el, r, far, rested) => {
      const had = found.get(el);
      found.set(el, { el, left: r.left, top: r.top, height: r.height, far: had ? Math.min(had.far, far) : far, rested: rested && (!had || had.rested) });
    };
    const scrolling = now - scrolledAt < SCROLL_MS || (!!finger && finger.drags);
    if (scrolling) {
      // A scroll in progress can't be corrected without stopping it, so what is read holds still too.
      const read = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
      if (read && reachable(read)) add(read, reachable(read), 0, false);
    }
    if (mouse || finger || scrolling) {
      for (const e of document.querySelectorAll(AIMABLE)) {
        if (e.closest("#notices, dialog, .page-note")) continue;
        const r = reachable(e);
        if (!r) continue;
        if (scrolling) add(e, r, 0, false);
        for (const p of [mouse, finger]) if (p && distance(r, p) <= NEAR) add(e, r, distance(r, p), now - p.since >= REST_MS);
      }
    }
    const a = document.activeElement;
    if (a && a.matches("button, .uk-session") && a.matches(":focus-visible") && reachable(a)) add(a, reachable(a), 0, now - keyedAt >= REST_MS);
    const all = [...found.values()].sort((x, y) => x.rested - y.rested || x.far - y.far);
    // A box being typed in holds still too, and can't be scrolled for apart from the control.
    if (all.length && !all[0].rested && a && a.matches("#detail textarea") && reachable(a)) all.push({ el: a, ...pick(reachable(a)), far: Infinity, rested: false });
    return all;
  }
  const pick = (r) => ({ left: r.left, top: r.top, height: r.height });
  /** Whether any of `aimed` is gone or elsewhere now; one at rest may have moved up or down only. */
  const moves = (aimed) => aimed.some((a) => {
    if (!a.el.isConnected) return true;
    const r = a.el.getBoundingClientRect();
    return !r.width || Math.abs(r.left - a.left) > 0.5 || (!a.rested && Math.abs(r.top - a.top) > 0.5);
  });
  /** How to put the page's and the detail's scroll back, which a change tried and undone can clamp. */
  function scrolls() {
    const pane = $("#detail"), x = window.scrollX, y = window.scrollY, at = pane ? pane.scrollTop : 0;
    return () => {
      if (window.scrollY !== y) { ownScroll = clock(); window.scrollTo(x, y); }
      if (pane && pane.scrollTop !== at) { ownScroll = clock(); pane.scrollTop = at; }
    };
  }
  let looking = 0;
  /** Lets in what was held as soon as the hand has left it. */
  const lookAgainSoon = () => { if (!looking && (dirty || authLate)) looking = requestAnimationFrame(() => { looking = 0; settle(); }); };
  const pointer = (e) => {
    if (e.pointerType !== "mouse") return;
    if (!mouse || mouse.x !== e.clientX || mouse.y !== e.clientY) mouse = { x: e.clientX, y: e.clientY, since: clock() };
    lookAgainSoon();
  };
  for (const ev of ["pointermove", "pointerdown", "pointerup"]) document.addEventListener(ev, pointer, { passive: true, capture: true });
  document.documentElement.addEventListener("pointerleave", () => { mouse = null; lookAgainSoon(); });
  let lifting = 0;
  const touched = (e) => {
    const t = e.touches[0];
    clearTimeout(lifting);
    if (t) {
      mouse = null;
      if (!finger || finger.x !== t.clientX || finger.y !== t.clientY) finger = { x: t.clientX, y: t.clientY, since: clock(), drags: e.type === "touchmove" };
    } else lifting = setTimeout(() => { finger = null; lookAgainSoon(); }, LIFT_MS);
  };
  for (const ev of ["touchstart", "touchmove", "touchend", "touchcancel"]) document.addEventListener(ev, touched, { passive: true, capture: true });
  document.addEventListener("scroll", () => { if (clock() - ownScroll > 100) scrolledAt = clock(); }, { passive: true, capture: true });
  document.addEventListener("keydown", () => { keyedAt = clock(); }, true);
  document.addEventListener("focusin", () => { keyedAt = clock(); }, true);

  /** Takes back the room that kept a control in place, once the person moves on. */
  function giveBackRoom() {
    for (const e of [$("main"), ...$("main").children]) for (const p of ["margin-top", "padding-bottom"]) e.style.removeProperty(p);
  }
  const paneShown = () => !!shownId && view !== "more" && (full() || !narrow.matches);

  /** Runs a change to the page with what the person is looking at kept where it is on the screen. */
  function keepPlace(change) {
    const pane = $("#detail"), a = document.activeElement;
    const inItem = pane && paneShown() ? itemOf(shownId) : null;
    const box = (e) => e.getBoundingClientRect();
    const near = (all, top, bottom) => all.filter((e) => { const r = box(e); return r.height > 0 && r.top >= top && r.top < bottom; }).slice(0, 20);
    const marks = (all) => all.map((e) => [e, box(e).top]);
    const drift = (ms) => { const m = ms.find(([e]) => e.isConnected && box(e).height > 0); return m ? box(m[0]).top - m[1] : 0; };
    const aimed = aims(), aim = aimed[0], inPane = !!aim && !!inItem && pane.contains(aim.el);
    const page = aim ? marks([inPane ? pane : aim.el]) : window.scrollY > 0 || listInUse()
      ? marks(near([...document.querySelectorAll(".uk-session, .view:not([hidden]) li, .view:not([hidden]) summary, .view:not([hidden]) section")], 0, innerHeight)) : [];
    const typing = inItem && a && inItem.contains(a) ? a : null;
    const using = inPane && inItem.contains(aim.el) && (!aim.rested || !typing) ? aim.el : aim && !aim.rested ? null : typing;
    const reading = !inItem ? [] : using ? marks([using]) : pane.scrollTop > 0 ? marks(near([...inItem.querySelectorAll("*")].filter((e) => !e.firstElementChild), box(pane).top, box(pane).bottom)) : [];
    const tall = pane ? pane.offsetHeight : 0;
    change();
    ownScroll = clock();
    const by = drift(page);
    if (Math.abs(by) >= 1) window.scrollBy(0, by);
    if (aim && page[0][0].isConnected && Math.abs(drift(page)) >= 1) {
      // Nowhere left to scroll: room below, or above what holds it, makes up the rest.
      const main = $("main"), left = drift(page), block = [...main.children].find((e) => e.contains(page[0][0]));
      if (left > 0) {
        const short = left + innerHeight - main.getBoundingClientRect().bottom;
        main.style.paddingBottom = parseFloat(getComputedStyle(main).paddingBottom) + Math.max(0, short) + 1 + "px";
        window.scrollBy(0, left);
      }
      else if (block) block.style.marginTop = parseFloat(getComputedStyle(block).marginTop) - left + "px";
    }
    if (!reading.length) return;
    const off = drift(reading);
    if (Math.abs(off) < 1) return;
    pane.scrollTop += off;
    if (using && drift(reading) <= -1) inItem.style.marginTop = (parseFloat(inItem.style.marginTop) || 0) - drift(reading) + "px";
    if (!using || drift(reading) < 1) return;
    // Too short to scroll that far: the box keeps the height it had, with room below if it needs it.
    pane.style.height = tall + "px";
    const to = pane.scrollTop + drift(reading), room = to + pane.clientHeight - pane.scrollHeight;
    if (room > 0) pane.style.paddingBottom = parseFloat(getComputedStyle(pane).paddingBottom) + room + "px";
    pane.scrollTop = to;
  }

  const CONTAINERS = "body, main, .view, #view-needs > section, .inbox, .inbox__list, #detail, uk-command-palette, uk-command-palette > dialog, .uk-palette__list";
  const KIT_DRAWN = "uk-toast-region, uk-count-header, uk-shortcut-sheet";
  /** Whether a step would take away what the person has focused, selected or typed. */
  function disturbs(step) {
    if (step.do === "attr") return step.name === "data-head" && step.on.matches("details.diff") && selected(step.on);
    const { rewritten = [], removed = [] } = podioPatch.touched(step);
    return rewritten.some(selected) || removed.some((n) => n && n.isConnected && (n.nodeType === Node.ELEMENT_NODE ? holdsWork(n) : selected(n)));
  }
  /** A render's cards by subject, each with its row, detail and palette entry. */
  function cardsOf(body, keys) {
    const cards = new Map(), ids = new Map();
    for (const row of body.querySelectorAll("#inbox .uk-session")) {
      const id = row.dataset.id, sub = subjectOf(id), key = cards.has(sub) ? id : sub;
      cards.set(key, { id, row });
      ids.set(id, key);
      keys.set(row, key);
    }
    for (const e of body.querySelectorAll(".detail-item, .uk-palette__item")) {
      const key = ids.get(e.dataset.for || e.dataset.id);
      if (key === undefined) continue;
      keys.set(e, key);
      if (e.dataset.for) cards.get(key).item = e;
    }
    return cards;
  }
  const cardOf = (b) => { const i = b.closest(".detail-item"); return i ? subjectOf(i.dataset.for) : ""; };
  /** With no card left the server draws no list. The page keeps its own, empty, for what the person
   * still has open and for the next card. */
  function keepList(body) {
    const had = podioPatch.base.querySelector("#view-needs > section"), into = body.querySelector("#view-needs > section");
    if (!had || !into || body.querySelector(".inbox") || !had.querySelector(".inbox")) return;
    for (const part of had.querySelectorAll(":scope > :is(.for-you-bar, uk-count-header, .inbox, uk-shortcut-sheet, uk-command-palette)")) {
      const shell = part.cloneNode(true);
      for (const e of shell.querySelectorAll(".uk-section, .uk-session, .detail-item, .uk-palette__item")) e.remove();
      into.insertBefore(shell, into.querySelector("#view-empty"));
    }
  }

  // The newest render read, and the cards whose next version the person has asked for.
  let latest = null, dirty = false, posture = "";
  const forced = new Set();
  // Cards the person has settled here, by subject, until the server's render shows it.
  const settled = new Map();
  // Rows held back from a list in use.
  let late = [];

  /** Whether a step makes a button do something else, which a card's id doesn't always show. */
  const asksElse = (s) => s.do === "attr" && /^data-(override|head|items|sha256|reply)/.test(s.name) && s.on.matches("button.act");
  const real = (s) => s.do !== "keep" && s.do !== "pair";
  function applyLatest() {
    const doc = new DOMParser().parseFromString(latest.html, "text/html"), next = doc.body;
    for (const e of next.querySelectorAll("script, style, link, meta")) e.remove();
    keepList(next);
    const list = $("#inbox"), keys = new Map(), at = podioPatch.nodeOf;
    const was = cardsOf(podioPatch.base, keys), now = cardsOf(next, keys);
    const still = listInUse(), holding = new Set(), newer = new Set(), staying = new Set(), waiting = new Set();
    const gone = clearedMap(), readingKey = paneShown() ? subjectOf(shownId) : null;
    for (const [key, o] of was) {
      const n = now.get(key), parts = [o.row, o.item].filter(Boolean).map(at), using = parts.some(inUse);
      if (!n) {
        const ending = settled.has(key) && settled.get(key).advancing;
        if (using || ending || (!settled.has(key) && (still || subjectOf(key) === readingKey))) staying.add(key);
        continue;
      }
      const steps = [...podioPatch.diff(o.row, n.row), ...(o.item && n.item ? podioPatch.diff(o.item, n.item) : [])];
      const back = !at(o.row).isConnected && o.id !== n.id && !gone[n.id];
      if (using || (!forced.has(key) && ((still && back) || steps.some(disturbs)))) holding.add(key);
      if (holding.has(key) && steps.some(real)) newer.add(key);
      if (still && back && holding.has(key)) waiting.add(key);
    }
    if (still) for (const key of now.keys()) if (!was.has(key)) waiting.add(key);
    // What would move the control aimed at waits. It is tried on the page and undone before it is
    // drawn, since only the layout knows.
    const aimed = aims();
    const shifts = (steps) => {
      if (!aimed.length || !steps.some(real)) return false;
      const put = scrolls(), moved = podioPatch.trial(steps, (made) => {
        for (const e of made) dress(e);
        return moves(aimed);
      });
      put();
      return moved;
    };
    for (const [key, o] of was) {
      const n = now.get(key);
      if (!n || holding.has(key) || forced.has(key)) continue;
      const steps = [...podioPatch.diff(o.row, n.row), ...(o.item && n.item ? podioPatch.diff(o.item, n.item) : [])];
      if (shifts(steps)) { holding.add(key); newer.add(key); }
    }
    late = [...waiting].map((key) => now.get(key).row.cloneNode(true)).filter((r) => !gone[r.dataset.id]);
    const moved = [], changed = [], asked = [];
    const may = {
      skip: (b) => b.matches(KIT_DRAWN),
      unit: (b) => !b.matches(CONTAINERS),
      change: (b, n, steps) => {
        const key = keys.get(b), on = at(b);
        const ok = key !== undefined ? !holding.has(key) : !steps.some(disturbs) && !(on.nodeType === Node.ELEMENT_NODE && inUse(on)) && !shifts(steps);
        if (ok && b.nodeType === Node.ELEMENT_NODE && b.matches(".detail-item") && steps.some(real)) { changed.push(on); if (b.dataset.for !== n.dataset.for || steps.some(asksElse)) asked.push(on); }
        if (ok && key !== undefined && b.matches(".uk-session") && b.dataset.id !== n.dataset.id) moved.push([b.dataset.id, n.dataset.id]);
        return ok;
      },
      add: (n) => !waiting.has(keys.get(n)),
      drop: (b, on) => (keys.has(b) ? !staying.has(keys.get(b)) : b.nodeType !== Node.ELEMENT_NODE ? !selected(on) : !inUse(on) && !holdsWork(on)),
      order: (b) => !still || forced.has(keys.get(b)),
      settled: (b) => keys.has(b) || !aimed.length || !moves(aimed),
    };
    const order = () => (list ? [...list.querySelectorAll(".uk-session")].map((r) => [r.dataset.id, r.dataset.state, r.dataset.since, r.dataset.pinned].join()).join("|") : "");
    const were = buttonsNow();
    keepPlace(() => {
      const placed = order(), { made, held } = podioPatch.apply(next, may);
      dirty = held;
      for (const [from, to] of moved) if (shownId === from) follow(from, to);
      for (const e of made) {
        if (e.matches(".detail-item")) e.hidden = e.dataset.for !== shownId;
        dress(e);
        restoreDrafts(e);
      }
      for (const [key, o] of was) {
        for (const e of [o.row, o.item]) if (e) {
          at(e).toggleAttribute("data-gone", staying.has(key) && !settled.has(key));
          at(e).toggleAttribute("data-newer", newer.has(key));
        }
      }
      noteSettled(now);
      document.title = latest.title;
      setupInbox();
      setupAttention();
      const l = $("#inbox");
      if (l) {
        if (!undoing()) placeCleared(l);
        if (order() !== placed) arrange(l);
        trimPalette();
      }
      enableAll();
      showLate();
      updateAttention();
      showItem(shownId, true);
      if (!shownId && !narrow.matches && rowIds().length) moveTo(rowIds()[0]);
      tick();
    });
    for (const item of asked) if (!item.hidden && paneShown()) item._changed = performance.now();
    if (!bringIn) noteMoved(were);
    for (const d of document.querySelectorAll("details.diff")) {
      if (!d._head || d._head === d.dataset.head) continue;
      if (d.open) loadDiff(d);
      else { $(".diffbox", d).replaceChildren(); delete d._head; }
    }
    forced.clear();
    if (bringIn) {
      bringIn = false;
      const l = $("#inbox"), fresh = l && [...l.querySelectorAll(".uk-session")].find((r) => keysAdded(r, was));
      if (fresh) fresh.scrollIntoView({ block: "center" });
      if (fresh && document.activeElement === document.body) fresh.focus({ preventScroll: true });
    }
    posture = stance();
    placeSoon();
  }
  /** Gives an element from the server what the script adds to it. */
  function dress(e) {
    restoreOpen(e);
    tick(e);
    for (const p of e.matches("p.as-you") ? [e] : e.querySelectorAll("p.as-you")) asYou(p);
  }
  const keysAdded = (row, was) => !was.has(subjectOf(row.dataset.id)) && inView(row);
  /** The shown item has a new id: the selection and the address follow it. */
  function follow(from, to) {
    const list = $("#inbox");
    shownId = to;
    session.set(SEL_KEY, to);
    if (location.hash === itemHash(from)) history.replaceState(history.state, "", itemHash(to));
    if (list && list.select && list.selected === from) list.select(to, false);
  }
  function showLate() {
    const pill = $("#new-rows"), n = late.filter(inView).length;
    if (!pill) return;
    if (pill.textContent !== n + " new") pill.textContent = n + " new";
    const shown = !pill.hidden;
    pill.hidden = !n;
    // It lies over the list, so it doesn't come up under a hand.
    if (n && !shown && [mouse, finger].some((p) => p && distance(pill.getBoundingClientRect(), p) <= NEAR)) pill.hidden = dirty = true;
  }

  const marks = (key) => [...document.querySelectorAll(".uk-session, .detail-item")].filter((e) => subjectOf(e.dataset.for || e.dataset.id) === key);
  /** Shows at once that an action went through, on the card's row and on each card a batch settled. */
  function acted(b, out) {
    const item = b.closest(".detail-item"), keys = item && SETTLES.has(b.dataset.action) ? [subjectOf(item.dataset.for)] : [];
    const scope = ((b.dataset.card || "").match(/^[^~@]+~/) || [""])[0];
    for (const r of out.results || []) if (settles(r, r.status)) keys.push(scope + "todo:" + r.todo);
    for (const key of keys) {
      const on = marks(key), row = on.find((e) => e.matches(".uk-session"));
      if (!row) continue;
      settled.set(key, { id: row.dataset.id, state: row.dataset.state, at: Date.now(), advancing: !!item });
      for (const e of on) e.dataset.acted = "";
    }
    updateAttention();
  }
  /** Opens a settled card again once the server shows it changed, such as a merge that is landing. */
  function noteSettled(now) {
    for (const [key, a] of settled) {
      const n = now.get(key);
      // Gone from the server's page, but still here until the page moves on and the press has ended.
      if (!n && marks(key).length) continue;
      if (n && n.id === a.id && n.row.dataset.state === a.state && Date.now() - a.at < 30000) continue;
      settled.delete(key);
      for (const e of marks(key)) {
        delete e.dataset.acted;
        const result = $(".result", e);
        if (result) { result.className = "result"; result.textContent = ""; }
      }
    }
  }

  /** What decides whether a held change may come in; the same answer needs no second try. */
  function stance() {
    const s = getSelection(), a = document.activeElement;
    return [listInUse(), shownId, view, full(), !!pressed, s && !s.isCollapsed ? s.toString().length : 0,
      a ? [...document.querySelectorAll("button, textarea, input, select, summary, a")].indexOf(a) : -1,
      document.querySelectorAll(UNSENT).length, [...settled.keys()].join(), aimKey()].join("|");
  }
  const aimIds = new WeakMap();
  let aimId = 0;
  const aimKey = () => aims().map((a) => { if (!aimIds.has(a.el)) aimIds.set(a.el, ++aimId); return aimIds.get(a.el) + (a.rested ? "r" : ""); }).join();
  /** Brings in what was held back, once the person is done with it. */
  function settle(now) {
    if (authLate && !authInUse()) drawAuth();
    if (outdated && $("#stale") && $("#stale").hidden) outOfDate();
    const unshown = [...settled.values()].some((a) => Date.now() - a.at >= 30000);
    if (!latest || outdated || (now !== true && !unshown && (!dirty || stance() === posture))) return;
    attempt(applyLatest);
  }
  /** Only a page this script can't bring up to date asks for a reload. */
  let outdated = false;
  function outOfDate() {
    outdated = true;
    const note = $("#stale");
    if (!note) return;
    note.hidden = false;
    if (handOn(note)) note.hidden = true;
  }
  function attempt(run) {
    try { run(); } catch (e) {
      console.error("podio: this page can't take the update", e);
      outOfDate();
    }
  }

  // One read at a time. `acts` moves when an action starts and ends, so an answer older than the
  // person's own action is dropped and read again.
  let syncing = false, wanted = "", acts = 0, tries = 0, retry = 0;
  const SPEAKS = document.body.dataset.page;
  async function read() {
    const at = acts, r = await fetch(BASE || "/", { cache: "no-store", credentials: "same-origin", signal: AbortSignal.timeout(20000) });
    if (!r.ok) return "failed";
    const html = await r.text();
    if (at !== acts) return "old";
    const doc = new DOMParser().parseFromString(html, "text/html"), v = doc.body.dataset.version;
    // A server that has only just started has no page yet.
    if (!v || !doc.querySelector("main")) return "failed";
    if (doc.body.dataset.page !== SPEAKS) { outOfDate(); return "read"; }
    latest = { html, version: v, title: doc.title, cards: new Set([...doc.querySelectorAll("[data-card]")].map((e) => e.dataset.card)) };
    if (v !== document.body.dataset.version || dirty) attempt(applyLatest);
    return "read";
  }
  async function sync() {
    if (outdated) return;
    if (syncing) { syncing = "again"; return; }
    clearTimeout(retry);
    const began = Date.now();
    let got = "old";
    do {
      syncing = true;
      try { got = await read(); } catch (_) { got = "failed"; }
    } while (got === "old" || (got === "read" && !outdated && syncing === "again" && wanted !== latest.version));
    syncing = false;
    if (got === "read") { tries = 0; lost.read = 0; sayLost(); return; }
    lost.read = lost.read || began;
    retry = setTimeout(sync, Math.min(30000, 1000 * 2 ** tries++));
  }
  function onVersion(v) {
    if (!v) return;
    wanted = v;
    if (v !== document.body.dataset.version) sync();
  }
  const SETTLES = new Set(["answer", "accept", "apply", "approve", "done", "skip", "merge", "approve-merge", "approve-todo"]);
  /** Shows an item the person didn't pick, so a press right after it isn't meant for it. */
  function moveTo(id) {
    const item = itemOf(id);
    if (item) item._changed = performance.now();
    before = { at: performance.now(), boxes: buttonsNow(), stayed: new Set() };
    if (full()) location.replace(itemHash(id));
    else select(id);
  }
  /** After an action went through on a card, moves on to the next one. The card stays until then. */
  function advance(b) {
    const item = b.closest(".detail-item");
    if (!item || !SETTLES.has(b.dataset.action)) return;
    const mine = settled.get(subjectOf(item.dataset.for));
    if (mine) mine.advancing = false;
    dropDrafts(item);
    const id = item.dataset.for, ids = rowIds(), at = ids.indexOf(id);
    const next = ids[at + 1] || ids[at - 1];
    if (shownId !== id) return;
    if (!next) return full() ? closeItem() : showItem(null);
    moveTo(next);
  }
  async function tabCounts() {
    if (!$("#tabs")) return;
    try {
      const r = await fetch("/tabs.json", { cache: "no-store", credentials: "same-origin" });
      if (!r.ok) return;
      for (const t of (await r.json()).tabs) {
        const el = document.querySelector(`[data-tab-count="${CSS.escape(t.scope)}"]`);
        if (el && el.textContent !== String(t.count)) { el.textContent = String(t.count); el.setAttribute("aria-label", `${t.count} need you`); }
      }
    } catch (_) {}
  }

  // The stream and the reads come back by themselves, so trouble is only worth saying once it has
  // lasted: when each began, or 0. A page that was hidden gets a moment to reconnect first.
  const FALLBACK_MS = 60000, SAY_LOST_MS = 30000, WAKE_MS = 5000;
  const lost = { stream: 0, read: 0 };
  let poll = null, es = null, hiddenAt = 0, wokeAt = 0;
  function sayLost() {
    const note = $("#live"), now = Date.now();
    if (!note) return;
    const over = (at) => at > 0 && now - at >= SAY_LOST_MS;
    const text = over(lost.stream) ? "Not connected. Trying again…" : over(lost.read) ? "Not up to date. Trying again…" : "";
    if (!text || outdated) note.hidden = true;
    else if (!note.hidden || now - wokeAt >= WAKE_MS) {
      if (note.textContent !== text) note.textContent = text;
      note.hidden = false;
    }
  }
  function setDown(d) {
    if (!d) {
      clearInterval(poll);
      poll = null;
      lost.stream = 0;
    } else if (!lost.stream) {
      lost.stream = Date.now();
      poll = setInterval(sync, FALLBACK_MS);
    }
    sayLost();
  }
  function listen() {
    if (!window.EventSource) return setDown(true);
    if (es) es.close();
    const own = es = new EventSource(BASE + "/events");
    own.addEventListener("open", () => {
      if (!lost.stream) return;
      setDown(false);
      sync();
      whoami(true);
    });
    own.addEventListener("status", (ev) => {
      let v = "";
      try { v = JSON.parse(ev.data).version; } catch (_) { return; }
      onVersion(v);
    });
    own.addEventListener("error", () => {
      if (own !== es) return;
      setDown(true);
      if (own.readyState === EventSource.CLOSED) setTimeout(() => { if (own === es) listen(); }, 5000);
    });
  }
  function refocus() {
    if (document.hidden) { hiddenAt = Date.now(); return; }
    // A device that slept can hold a stream that is dead and never says so.
    if (hiddenAt && Date.now() - hiddenAt > FALLBACK_MS) listen();
    if (hiddenAt) wokeAt = Date.now();
    hiddenAt = 0;
    tabCounts();
    sync();
    whoami(true);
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
    restoreDrafts();
    restoreScroll();
    tick();
    setInterval(() => tick(), 30000);
    setInterval(() => { settle(); sayLost(); }, 1000);
    if ($("#tabs")) setInterval(tabCounts, 30000);
    const rb = $("#reload");
    if (rb) rb.onclick = reload;
    whoami().then(() => { restoreScroll(); session.del(SCROLL_KEY); });
    listen();
  });
})();
