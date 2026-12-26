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
  const subjectOf = podioPatch.subject, hand = podioHand;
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
    if (y > 0) hand.moves(() => window.scrollTo(0, y));
  }
  /** `ask`, for a dialog that takes the end of a press for itself. */
  const asking = (ask) => (...words) => { hand.release(); return ask(...words); };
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
    hand.write("notice", drawNotices);
  }
  const renderNotices = () => hand.write("notice", drawNotices, timeNotices);
  function drawNotices() {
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
        onDismiss: (reason) => { if (reason === "close" || reason === "link") { hand.open(true); dismiss(n); } },
      });
    }
    placeNotice();
  }
  /** Starts the clock of each notice, once. */
  function timeNotices() {
    for (const n of notices) if (!shown.has(n)) {
      shown.add(n);
      setTimeout(() => dismiss(n), Math.max(0, n.until - Date.now()));
    }
  }
  // Where the buttons and fields in view are, in the columns `r` spans.
  function pressable(r) {
    const boxes = [...document.querySelectorAll("header input, header select, .detail-item:not([hidden]) :is(input, textarea)")];
    return [...hand.controls().map((x) => x.el).filter((e) => e.matches("button, select, summary, a.uk-btn, .views a")), ...boxes].map((e) => Object.assign(e.getBoundingClientRect(), { e }))
      .filter((b) => b.width && b.height && b.right > r.left && b.left < r.right && b.bottom > 0 && b.top < innerHeight);
  }
  function inTheWay() {
    const box = $("#notices"), t = box && box.lastElementChild;
    if (!t) return false;
    const r = t.getBoundingClientRect();
    return pressable(r).some((b) => b.bottom > r.top && b.top < r.bottom);
  }
  // Moves the notice up to the nearest place where it covers nothing the person can press; with
  // none, to where it covers the fewest, and not the one under a hand. It lies over the page and never pushes anything.
  function placeNotice() {
    const box = $("#notices");
    if (!box) return;
    box.style.removeProperty("--uk-toast-offset");
    const t = box.lastElementChild;
    if (!t) return;
    // Where it comes to rest: it moves as it appears.
    const home = box.getBoundingClientRect(), top = home.top + t.offsetTop, left = home.left + t.offsetLeft;
    const r = { left, right: left + t.offsetWidth, top, bottom: top + t.offsetHeight }, gap = 8, taken = pressable(r);
    const aimed = new Set(hand.aims().filter((x) => x.far <= gap).map((x) => x.el));
    let best = { up: 0, over: Infinity };
    for (let up = 0; r.top - up >= gap && best.over; up += gap) {
      const over = taken.filter((b) => b.bottom + gap > r.top - up && b.top - gap < r.bottom - up).reduce((n, b) => n + (aimed.has(b.e) ? 1000 : 1), 0);
      if (over < best.over) best = { up, over };
    }
    if (!best.up) return;
    const base = parseFloat(getComputedStyle(box).bottom) - parseFloat(getComputedStyle(box).getPropertyValue("--_inset") || 0);
    const from = Number.isFinite(base) ? base : 0;
    box.style.setProperty("--uk-toast-offset", from + best.up + "px");
    const off = box.getBoundingClientRect().top + t.offsetTop - (r.top - best.up);
    if (Math.abs(off) > 1) box.style.setProperty("--uk-toast-offset", from + best.up + off + "px");
  }
  let placing = 0;
  const placeSoon = () => { clearTimeout(placing); placing = setTimeout(() => hand.write("notice place", placeNotice), 120); };
  addEventListener("scroll", placeSoon, { passive: true, capture: true });
  addEventListener("resize", () => { placeSoon(); hand.own(drawHeadline); });
  // A live update can bring a button in under a notice that is already up.
  setInterval(() => { if (inTheWay()) hand.write("notice place", placeNotice); }, 1000);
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
    // It lies over the page, and never over the button under a hand.
    hand.own(drawNotices);
    timeNotices();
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
  const tick = () => hand.write("times", drawTimes);
  function drawTimes(root = document) {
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
      if (t.textContent !== text) t.textContent = text;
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
    try { label = asking(prompt)("Name this passkey, so you can tell it apart later:", newName()); } catch (_) {}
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
    try { cred = await asking((o) => navigator.credentials.create(o))({ publicKey: pk }); } catch (e) {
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
    const cred = await asking((o) => navigator.credentials.get(o))({ publicKey: pk });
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
      button("Not now", () => { offerHere.set(""); try { localStorage.setItem(NOT_HERE, "1"); } catch (_) {} redraw(); }, "quiet"));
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
      button("Not now", () => { offerShare.set(""); redraw(); }, "quiet"));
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
    try { ok = asking(confirm)("Remove the passkey from " + madeOn(k) + " (" + k.name + ")?" + why + "\n\nYou'll confirm with a passkey."); } catch (_) {}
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
    box.append(button("Keep it", () => { keep(old.map((k) => k.id)); redraw(); }, "quiet"));
    return box;
  }
  function redraw() {
    // They have gone on to type in the settings: it is drawn once they are done there.
    if (!hand.still(cause) && [$("#auth"), $("#account")].some((b) => b && holdsWork(b))) return void (authLate = true);
    hand.result("sign-in", cause, renderAuth, authDrawn);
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
        const shown = settingNow("page_auth");
        req.onclick = () => setSetting("page_auth", "passkey", false, shown);
        add(req);
      }
    }
    if (me && me.session && me.can_answer) add(settingsPanel());
    const older = me && me.session && me.can_answer && olderOffer();
    const signed = me && me.session && me.can_answer;
    for (const o of signed ? [shareOffer(), older, hereOffer()] : []) if (o) top.appendChild(o);
    if (me && me.can_answer && me.github) githubBox(top, account || top);
    restoreOpen(box);
    drawTimes(box);
    enableAll();
  }
  function authDrawn() {
    drawn = JSON.stringify(me);
    authLate = false;
  }
  // The sign-in state as last drawn, and whether a newer one waits for the person to finish there.
  let drawn = "", authLate = false;
  // The press in the sign-in box or the settings that the work under way there came from.
  let cause = null, loaded = false;
  document.addEventListener("click", (e) => { if (e.target.closest("#auth button, #account button")) cause = hand.press; }, true);
  const authInUse = () => busy > 0 || !!signing || hand.down || [$("#auth"), $("#account")].some((b) => b && (inUse(b) || holdsWork(b)));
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
      try { await run(); } finally { hand.own(() => { b.disabled = false; }); }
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
      button(ok ? "Done" : "Close", () => { setup.on = setup.stuck = false; setup.error = ""; ghDone(); redraw(); }, ok ? "primary" : "quiet"));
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
      box.append(el("p", { class: "stale", role: "alert" }, setup.error), button("Try again", async () => { setup.stuck = false; redraw(); }, "primary"));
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
    const start = async () => { setup.on = true; setup.error = ""; setup.test = null; redraw(); top.scrollIntoView({ block: "start" }); };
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
    try { ok = asking(confirm)("Remove the GitHub sign-in from this page? The App stays on GitHub until you delete it there."); } catch (_) {}
    if (!ok) return;
    if (await githubPost("/github/forget", {})) notice("GitHub sign-in removed.");
    return whoami();
  }
  const SETTING_CHOICES = {
    page_auth: ["passkey", "off"], override_person_classes: ["refuse", "allow"], bypass_warning: ["info", "warn", "off"],
    decision_merge_asks: ["refuse", "warn", "allow"], github_reads: ["user", "app"],
  };
  /** A setting as last read: this scope's value, and the machine's where the scope's own hides it. */
  const settingNow = (key) => ({ value: ((me && me.security) || {})[key], machine: ((me && me.security_machine) || {})[key] });
  /** Changes a setting from the values `shown` to the person, whatever was read since. */
  async function setSetting(key, value, scopeOnly, shown) {
    const body = { key, value, from: shown.value, from_machine: shown.machine, scope_only: scopeOnly };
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
  /** A setting's row. An answer brings all of it up to date, also while the panel waits to be drawn
   * because someone types in it; what was typed since the change was sent stays. */
  function settingRow(k, control, only) {
    const li = el("li", {}, k + " "), beside = el("span", { class: "muted" }), said = (v) => [].concat(v || "").join(",");
    let shown;
    const draw = (sent) => {
      if (!shown || (me && me.security)) shown = settingNow(k);
      const typed = sent !== undefined && control.value !== sent, now = said(shown.value);
      if (control.matches("input")) control.defaultValue = now;
      if (!typed) control.value = now;
      beside.textContent = (typed ? " now " + (now || "not set") : "")
        + (shown.machine === undefined ? "" : " this scope's own; the whole machine's is " + (said(shown.machine) || "not set"));
    };
    control.addEventListener("change", async () => {
      const sent = control.value;
      await setSetting(k, sent, only.checked, shown);
      if (li.isConnected) hand.own(() => draw(sent));
    });
    li.append(control, beside);
    draw();
    return li;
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
      ul.appendChild(settingRow(k, sel, only));
    }
    for (const k of ["page_auth_actions", "gates_off", "github_read_token_cmd"]) {
      const inp = el("input", { type: "text", class: "uk-input uk-input--sm", "aria-label": k });
      ul.appendChild(settingRow(k, inp, only));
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
      const shown = settingNow("notify_tool");
      b.addEventListener("click", () => setSetting("notify_tool", value, true, shown));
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
      if (authInUse()) { authLate = true; return void hand.write("buttons", enableAll); }
    }
    if (quiet === true) drawAuth();
    else {
      await hand.over();
      // The first is part of loading the page: its buttons work from here on.
      if (!loaded) { hand.own(renderAuth); authDrawn(); }
      else {
        // Whether a button works moves nothing, and doesn't wait with the box.
        hand.own(() => { for (const b of document.querySelectorAll("button.act")) if (!b.closest("[data-busy], [data-acted], [data-gone]")) enable(b); });
        redraw();
      }
      loaded = true;
    }
    placeSoon();
  }
  /** Draws a sign-in box the person didn't ask for. */
  function drawAuth() {
    // Until it is in, what is on the page is of no state known, and the next read draws again.
    if (!hand.write("sign-in", renderAuth, authDrawn)) { drawn = ""; authLate = false; }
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
  /** The element a button's own words are in. They stay there as the server drew them, whatever else
   * the button says for a while, so an update finds them and nothing has to put them back. */
  function wordsOf(b) {
    let own = $(".uk-btn__label, .uk-option__label", b);
    if (!own) {
      own = el("span", { class: "uk-btn__label" });
      own.append(...b.childNodes);
      b.append(own);
    }
    return own;
  }
  /** Has a button say `words` in place of its own, until `sayOwn`. */
  function sayFor(b, words) {
    sayOwn(b);
    wordsOf(b).after(el("span", { class: "said" }, words));
    b.dataset.said = "";
  }
  const sayOwn = (b) => { delete b.dataset.said; for (const x of b.querySelectorAll(".said")) x.remove(); };
  /** What an armed button asks for. One that a phone holds is held, not tapped again. */
  function armedWords(b) {
    const asks = b.dataset.arm || b.dataset.confirm || "Tap again: " + wordsOf(b).textContent.trim();
    return heldOnPhone(b) ? asks.replace(/^Tap again:? ?(to )?/, "Hold to send: ") : asks;
  }
  /** What a button is, in full: an armed one is armed for this, and for nothing it becomes later. */
  const recordOf = (b) => { const { data, card, text, label, target: t } = hand.read(b, true); return JSON.stringify([data, card, text, label, t && [t.data, t.label]]); };
  const isArmed = (b) => b.dataset.state === "armed" && b._armedOn === recordOf(b);
  /** Has a button ask for a second press. Any other that was waiting for one stops. */
  function arm(b) {
    disarmAll();
    b._armedOn = recordOf(b);
    sayFor(b, armedWords(b));
    b.dataset.state = "armed";
    batchOpen(b, true);
    ruleShown(b, true);
    // At its time, whatever hand is there: only the button's own size changes. A press under way on it
    // has the last word.
    const mine = b._disarm = setTimeout(() => hand.over().then(() => { if (b._disarm === mine) hand.after(() => disarm(b)); }), b.dataset.action === "merge-batch" ? 60000 : 4000);
  }
  function disarm(b) {
    clearTimeout(b._disarm);
    b._disarm = 0;
    if (b.dataset.state !== "armed") return;
    sayOwn(b);
    delete b.dataset.state;
    batchOpen(b, false);
    ruleShown(b, false);
  }
  function disarmAll() {
    for (const b of document.querySelectorAll("button[data-state=armed]")) disarm(b);
  }
  document.addEventListener("focusout", (e) => { if (e.target.matches && e.target.matches("button[data-state=armed]")) hand.own(() => disarm(e.target)); });
  // Escape takes back the first press before it does anything else.
  window.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || !$("button[data-state=armed]")) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    hand.own(disarmAll);
  }, true);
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
    if (c) hand.own(() => disarm($("button.merge-btn", c.closest(".batch"))));
  });
  function mergeRequest(d) {
    const todo = d.todo, head = d.head, card = d.card;
    switch (d.action) {
      case "merge": return d.overrideRed
        ? ["/merge", { todo, override_red: JSON.parse(d.overrideRed), head, card }]
        : ["/merge", { todo, override: !!d.override, head, card }];
      case "approve-merge": return ["/approve-merge", { todo, head, card }];
      case "approve-todo": return ["/approve", { todo, head, card }];
      case "gate": return ["/gate", { todo, gate: d.gate, action: d.op, head, card }];
      case "merge-batch": return ["/merge-batch", { items: JSON.parse(d.items), card }];
      case "approve-batch": return ["/approve-batch", { items: JSON.parse(d.items), policy: d.policy, card }];
      case "allow": return ["/security/set", { key: d.key, value: "on", rule: d.rule }];
      case "revoke-allow": return ["/security/set", { key: d.key, value: "off" }];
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
  /** What the button does beyond its own words: its card, the text it would send, and for a row's
   * button the card's own button it presses. */
  function more(b) {
    const at = b.closest(".detail-item, .uk-session"), box = b.matches("button.act") && holder(b) ? field(b) : null;
    const on = b.matches(".row-act") && at ? pickButton(at.dataset.id, b) : null;
    return { card: at ? at.dataset.for || at.dataset.id : "", text: box ? box.value : "", target: on ? hand.read(on) : undefined };
  }
  const heldOnPhone = (b) => !!b.closest("uk-hold-button");
  const twoTaps = (p) => !!(p.data.confirm || p.data.arm) && !p.el.closest(".approve-batch");
  /** A press that ended on the button it began on, unchanged. */
  function perform(p) {
    const b = p.el;
    if (b.matches(".row-act")) return pressRow(p);
    if (refusal(p)) return;
    if ((p.data.action === "note" || p.data.free) && !p.text.trim()) {
      const box = field(b);
      const d = box.closest("details");
      if (d) d.open = true;
      return box.focus();
    }
    if (twoTaps(p) && !p.armed) return arm(b);
    if (heldOnPhone(b)) return notice(p.data.action === "approve-batch" ? "Hold the button to approve them all." : "Hold the button to send this on a phone.", true);
    act(p);
  }
  /** Presses the card's own button for a row's button, with its second tap. */
  function pressRow(p) {
    const opt = p.el, id = opt.closest(".uk-session").dataset.id, t = p.target;
    if (!narrow.matches) select(id);
    if (!t || t.disabled) return fail("Not sent: " + p.label + (me && me.session ? " isn't available on this card now." : ". Sign in first."));
    // A phone holds a risky button, which needs the card open to read.
    if (heldOnPhone(t.el) && phone.matches) return openItem(id);
    if (!p.armed) return arm(opt);
    hand.own(() => disarm(opt));
    if (!refusal(t)) act(t);
  }
  /** Carries out a press. Everything sent comes from `p`, the button as it was when it was pressed. */
  async function act(p) {
    const b = p.el, d = p.data, by = cause = hand.press;
    if (b.dataset.state === "armed") hand.own(() => disarm(b));
    if (d.prompt && !asking(confirm)(d.prompt)) return;
    const card = holder(b), result = $(".result", card), action = d.action;
    const id = (d.subject || "").slice((d.subject || "").indexOf(":") + 1), text = p.text.trim();
    let path, body;
    const mr = mergeRequest(d);
    if (mr && d.overrideUnmet) mr[1].override_unmet = JSON.parse(d.overrideUnmet);
    if (mr) {
      [path, body] = mr;
    } else if (action === "answer") {
      path = "/answer";
      body = d.free ? { id, reply: text, free: true, card: d.card } : { id, reply: d.reply, card: d.card };
    } else if (action === "accept") {
      path = "/accept"; body = { id, card: d.card, head: d.head };
    } else if (action === "apply") {
      path = "/apply"; body = { id, sha256: d.sha256, head: d.head, card: d.card };
    } else if (action === "approve") {
      path = "/approve"; body = { subject: d.subject, head: d.head, card: d.card };
    } else {
      path = "/todo"; body = { id, action, text: text || undefined, card: d.card };
    }
    const needsStepUp = STEP_UP.has(path) || !!d.stepup;
    const say = (words) => hand.result("result " + d.subject, by, () => { result.textContent = words; });
    const attempt = async () => {
      const w = await post(path, body);
      if (!needsStepUp || !(w.status === 401 && w.out.auth === "step_up_required")) return w;
      say("Confirm with your passkey…");
      const su = await stepUp(path, body);
      if (!su.ok) return su;
      say("Working…");
      const r = await post(path, { ...body, stepup: su.stepup });
      whoami();
      return r;
    };
    busy++;
    acts++;
    // It goes out before the page draws that it has, which takes a slow phone a moment.
    const going = attempt();
    hand.own(() => {
      card.dataset.busy = "1";
      for (const x of card.querySelectorAll("button.act")) x.disabled = true;
      result.className = "result";
      result.textContent = "Working…";
    });
    let r;
    try {
      r = await going;
      if (r.status === 401) {
        say("Sign in with your passkey…");
        if (await signIn()) r = await attempt();
        else await whoami();
      }
    } finally {
      busy--;
      acts++;
      await hand.over();
      // A mark that no style moves anything for.
      hand.own(() => { delete card.dataset.busy; });
    }
    const name = NAMES[action] || "Action", key = subjectOf(p.card);
    const extra = [r.out.gate ? "" : r.out.warning, r.out.github_note].filter(Boolean).join("; ");
    const open = r.ok && SETTLES.has(action) && !settles(r.out, r.status), moved = r.status === 409;
    // The card on the page is the old one: what is said about it comes with the new one.
    const now = moved || open ? await showNewest(key, d.card, by) : true;
    const msg = open && !r.out.merged ? withLook(cap(noReload(r.out.warning)), now)
      : r.ok ? done(r.out) + (extra ? " (" + extra + ")" : "")
        : moved ? lookAgain(r.out.error, r.out.github_asked, now) : (r.out.error || "Failed.");
    // Another card takes this one's place: what is pressed there is ignored at first (`finished`).
    if (r.ok && !open && SETTLES.has(action)) hand.settled().then(() => setTimeout(() => hand.settled().then(() => hand.after(() => { advance(p); settle(true); })), 200));
    // What a press does next depends on these, so they don't wait. None of them moves anything.
    hand.own(() => { if (r.ok && !open) acted(p, r.out); });
    hand.result("result " + d.subject, by, () => {
      const on = result.isConnected ? result : (itemFor(key) && $(".result", itemFor(key))) || result;
      on.className = "result " + (r.ok && !open ? "ok" : "bad");
      on.textContent = msg;
      enableAll();
    });
    if (r.ok && action === "note" && field(b)) clearSent(field(b), p.text);
    // The bar a batch ran from can go with its cards, so what didn't go through stays in the notice.
    const all = r.ok && r.out.results || [], missed = all.filter((x) => !wentThrough(x));
    if (missed.length) notice(name + ": " + (all.length - missed.length) + " of " + all.length + " went through. " + done({ ...r.out, results: missed }).split("\n").join("; "), true);
    else if (r.ok) notice(name + ": " + msg.split("\n")[0], open, r.out.url);
    else notice(name + " failed: " + msg.split("\n")[0], true);
    if (r.ok && path === "/security/set") whoami();
    sync();
  }
  const itemFor = (key) => [...document.querySelectorAll(".detail-item")].find((x) => subjectOf(x.dataset.for) === key) || null;
  /** Whether the card on the page is the newest version the server has given, or gone from it. */
  const isNewest = (key) => { const on = itemFor(key); return !on || on.dataset.gone !== undefined || !latest || latest.ids.has(on.dataset.for); };
  /** Brings in the version of a card that came after `was`. Returns whether it is on the page. */
  async function showNewest(key, was, by) {
    const current = () => { const on = itemFor(key); return !key || !on || (on.dataset.for !== was && isNewest(key)) || on.dataset.gone !== undefined; };
    const until = Date.now() + 2500, pause = (ms) => new Promise((ok) => setTimeout(ok, ms));
    do {
      await Promise.race([sync(), pause(Math.max(0, until - Date.now()))]);
      await hand.over();
      bring(key, by);
      if (current()) return true;
      await pause(250);
    } while (Date.now() < until);
    return false;
  }
  /** Puts a card's newest version in, whatever holds it but an action under way or text it has no
   * box for. */
  function bring(key, by = hand.press, bar) {
    settle(true, key, by, bar);
    return isNewest(key);
  }
  const cap = (t) => t.replace(/^./, (c) => c.toUpperCase());
  const withLook = (t, now) => t + (now ? ". Look again." : outdated ? ". Reload the page to see it as it is now." : ". A newer version is waiting: it shows here as soon as it can.");
  // The page brings the new version itself, so an error's own advice to reload is left out.
  const noReload = (why) => String(why || "").replace(/[;:,.]?\s*(and )?reload\b.*$/, "");
  /** Whether an action settled its card. One answered 200 with a warning did something, such as an
   * approval on GitHub, but its card changed and is still open. */
  const settles = (out, status) => status === 202 || (status === 200 && !out.warning);
  /** What an item of a batch says that did part of it and left its card open. */
  const stopped = (x) => (x.status === 200 && x.warning && !x.merged ? itemWhy({ error: x.warning }) : "");
  const wentThrough = (x) => !!x.merged || settles(x, x.status);
  /** One item of a batch that didn't go through: why, and to look again when its card changed. */
  const itemWhy = (r) => { const why = r.error || "HTTP " + r.status, said = noReload(why); return said === why ? why : said + "; look again"; };
  /** What a refused action says. Whether anything was sent is said only as the server reports it. */
  function lookAgain(why, asked, now) {
    const said = cap(noReload(why || "Refused"));
    return asked === true ? said + ". GitHub may already have been asked: check there before you press again." : withLook(asked === false ? said + ", so nothing was sent" : said, now);
  }
  function tell(b, text) {
    const at = b && b.isConnected && holder(b), result = at && $(".result", at);
    if (result) hand.result("result " + (b.dataset.subject || ""), hand.press, () => { result.className = "result bad"; result.textContent = text; });
    notice(text, true);
    return true;
  }
  /** Whether the card a press was made on is still the newest known. */
  const stands = (p) => !p.el.closest("[data-gone]") && !(latest && p.data.card && !latest.cards.has(p.data.card));
  /** Whether a press on `p` can't count: its card is over, or a newer one waits to be shown, or its
   * text was written on another version. Says so. */
  const refusal = (p) => (stands(p) ? unconfirmed(p) : overtaken(p));
  function overtaken(p) {
    const b = p.el, key = subjectOf(p.card);
    if (b.closest("[data-gone]")) return refuse(b, "This is done, so nothing was sent.");
    // A bar has no card of its own: it is the newest while its list is.
    const now = bring(key, hand.press, key ? null : b.closest(".batch, .approve-batch")) && (!!key || !b.isConnected || latest.cards.has(b.dataset.card));
    return refuse(b, lookAgain("the card changed", false, now), key);
  }
  /** Refuses a press: no button stays armed by it, and the words go on the card as it is now. */
  function refuse(b, text, key) {
    hand.own(disarmAll);
    const on = key && !b.isConnected ? itemFor(key) && $("button.act", itemFor(key)) : b;
    return tell(on, text);
  }
  /** Text typed on another version of the card isn't sent until the person has pressed once with
   * this version in front of them. */
  function unconfirmed(p) {
    const b = p.el, t = field(b);
    if (!t || !p.text.trim() || !t.closest(".detail-item") || writtenOn(t) === p.data.card) return false;
    const id = t.closest(".detail-item").dataset.for;
    if (paneShown() && shownId === id) {
      bind(t, p.data.card);
      hand.own(() => showItem(shownId, true));
    } else openItem(id);
    return refuse(b, p.data.free ? "The question changed. Check your answer still fits, then send." : "This changed. Check what you wrote still fits, then press again.");
  }
  /** Says why a press that didn't end as it began does nothing. `was` is the button pressed, and `on`
   * the one under the hand at the end; either may be none. */
  function refused(was, on, tooSoon) {
    const at = was || on, key = at ? subjectOf(at.card) : "";
    if (tooSoon === "lost") return void refuse(null, "That press was interrupted, so nothing was sent. Press again.");
    if (tooSoon) return void refuse(null, withLook("This changed just before you pressed it, so nothing was sent", !key || bring(key)));
    if (was && was.disabled && (!on || on.el === was.el)) {
      const box = was.el.isConnected && was.el.closest("[data-busy], [data-acted]");
      if (box) return;
      return void tell(null, was.el.closest("[data-gone]") ? "This is done, so nothing was sent." : !me || !me.session ? "Sign in first: that button isn't available yet." : "That button isn't available now, so nothing was sent.");
    }
    hand.own(disarmAll);
    const now = !key || bring(key);
    refuse(at && at.el.isConnected ? at.el : null, withLook("This changed as you pressed it, so nothing was sent", now), key);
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
    d._head = d.dataset.head;
    const box = $(".diffbox", d), key = d.dataset.todo + "@" + d.dataset.head;
    const fill = (r) => hand.write("diff " + key, () => {
      if (key !== d.dataset.todo + "@" + d.dataset.head) return;
      if (r.error) { box.replaceChildren(el("div", { class: "merge-error" }, "Couldn't load the diff: " + r.error)); return; }
      diffView(box, r.diff);
      if (r.truncated) {
        const a = el("a", { href: r.more, target: "_blank", rel: "noopener noreferrer" },
          "Showing " + r.diff.split("\n").length + " of " + r.lines + " lines; see the rest on GitHub");
        box.appendChild(a);
      }
    });
    if (diffs.has(key)) return fill(diffs.get(key));
    hand.own(() => box.replaceChildren(el("div", { class: "muted" }, "Loading…")));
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
  document.addEventListener("uk-batch", (e) => {
    const bar = e.target.closest && e.target.closest(".approve-batch");
    if (!bar) return;
    e.preventDefault();
    const b = $("button.act", bar);
    if (b && !b.disabled) held(b);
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
    c.dataset.state = "copied";
    sayFor(c, "Copied");
    setTimeout(() => hand.write("copied", () => { delete c.dataset.state; sayOwn(c); }), 1500);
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
  const rowOf = (list, id) => (id ? list.querySelector(`.uk-session[data-id="${CSS.escape(id)}"]`) : null);
  let items = null;
  function itemOf(id) {
    if (!id) return null;
    // Every row on the screen asks for its own, many times over one update.
    if (!items) {
      items = new Map([...document.querySelectorAll(".detail-item")].map((d) => [d.dataset.for, d]));
      queueMicrotask(() => { items = null; });
    }
    const found = items.get(id);
    return found && found.isConnected && found.dataset.for === id ? found : document.querySelector(`.detail-item[data-for="${CSS.escape(id)}"]`);
  }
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
      hand.moves(apply);
    });
    apply();
  }
  /** The shown card's button a number key presses: its answers in order. */
  function byNumber(e) {
    const a = document.activeElement, item = itemOf(shownId);
    if (!e.target.closest || !e.target.closest(".inbox") || (a && a.matches("textarea, select, input:not([type=checkbox]):not([type=radio])"))) return null;
    const opt = item && item.querySelectorAll(".detail-options .uk-option")[+e.key - 1];
    const b = opt && pickButton(shownId, opt);
    if (b && !b.disabled) b.focus({ preventScroll: true });
    return b;
  }
  function holdOnPhone(root = document) {
    if (!phone.matches) return;
    for (const b of root.querySelectorAll("button.act[data-risky]")) {
      if (b.closest("uk-hold-button")) continue;
      const parent = b.parentNode, next = b.nextSibling, h = document.createElement("uk-hold-button");
      h.append(b);
      parent.insertBefore(h, next);
    }
  }
  /** A hold on `b` that has run its time. */
  function held(b) {
    const p = hand.held(b), was = p || hand.read(b);
    // The finger is still down, and the new version would come in under it.
    if (!p || !stands(p)) hand.over().then(() => (p ? overtaken(p) : refused(was, null)));
    else if ((p.data.action === "note" || p.data.free) && !p.text.trim()) field(b).focus();
    else if (!unconfirmed(p)) act(p);
  }
  document.addEventListener("uk-hold", (e) => {
    const h = e.target.closest("uk-hold-button");
    const b = h && h.querySelector("button.act[data-risky]");
    if (!b) return;
    // The kit lets a button with a second tap be held only once armed.
    held(b);
    h.reset();
    hand.own(() => disarm(b));
  });
  phone.addEventListener("change", () => hand.own(() => holdOnPhone()));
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
    if (!$("#detail")) return;
    if (id !== shownId && !quiet) {
      hand.giveBackRoom();
      hand.open(true);
    }
    drawItem(id, quiet);
    nowShown(id);
  }
  /** What the script remembers of the item shown. Apart from the drawing, which can be taken back. */
  function nowShown(id) {
    if (id !== shownId) {
      hand.arrived();
      setTimeout(settle, 0);
    }
    shownId = id;
    session.set(SEL_KEY, id || "");
  }
  function drawItem(id, quiet = false) {
    const pane = $("#detail");
    if (id !== shownId) pane.scrollTop = 0;
    for (const d of pane.querySelectorAll(".detail-item")) d.hidden = d.dataset.for !== id;
    const ids = rowIds(), at = ids.indexOf(id), item = itemOf(id), over = !!item && item.dataset.gone !== undefined;
    pane.hidden = !id;
    const rewritten = !!item && [...item.querySelectorAll("textarea[data-field]")].some((t) => (t.value.trim() || t === document.activeElement) && writtenOn(t) !== id);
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
    if ($("main").hasAttribute("data-full") !== on) hand.arrived();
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
    window.addEventListener("hashchange", () => hand.own(() => followHash(false)));
    narrow.addEventListener("change", () => hand.own(() => setFull(full())));
    // Tapping the open tab again goes to its top, as phone apps do.
    $("#views").addEventListener("click", (e) => {
      const a = e.target.closest("[data-view-link]");
      if (a && a.hash === location.hash) hand.moves(() => window.scrollTo(0, 0));
    });
    const was = session.get(SEL_KEY), pane = Number(session.get(PANE_KEY));
    followHash(true);
    const kept = !full() && was && same(rowIds(), was);
    if (kept) select(kept);
    if (pane > 0 && subjectOf(was) === subjectOf(shownId)) $("#detail").scrollTop = pane;
  }
  /** What the person writes in each card, kept in the tab under the card's subject, with the full id
   * of the card it is written on: the one shown when the box got focus, or the one the text was last
   * confirmed on. */
  const drafts = parse(session.get(DRAFT_KEY), {});
  const saveDrafts = () => session.set(DRAFT_KEY, JSON.stringify(drafts));
  const draftKey = (t) => subjectOf(t.closest(".detail-item").dataset.for) + " " + t.dataset.field;
  const isDraft = (t) => !!t.matches && t.matches(".detail-item textarea[data-field]");
  function restoreDrafts(root = document) {
    for (const t of root.querySelectorAll("textarea[data-field]")) {
      const draft = t.closest(".detail-item") && drafts[draftKey(t)];
      if (!draft || !(draft.text || typeof draft === "string") || t.value) continue;
      t.value = typeof draft === "string" ? draft : draft.text;
      if (t.parentNode.refresh) t.parentNode.refresh();
      const d = t.closest("details");
      if (d) d.open = true;
    }
  }
  function bind(t, card) {
    drafts[draftKey(t)] = { text: t.value, card };
    saveDrafts();
  }
  function unbind(t) {
    delete drafts[draftKey(t)];
    saveDrafts();
  }
  /** The card a box's text was written on; "" when it isn't known, as for text the browser put back. */
  const writtenOn = (t) => (drafts[draftKey(t)] || {}).card || "";
  const signs = () => hand.own(() => showItem(shownId, true));
  document.addEventListener("focusin", (e) => {
    const t = e.target;
    if (!isDraft(t) || t.value || drafts[draftKey(t)]) return;
    bind(t, t.closest(".detail-item").dataset.for);
  });
  document.addEventListener("input", (e) => {
    const t = e.target;
    if (isDraft(t)) bind(t, drafts[draftKey(t)] ? writtenOn(t) : t.closest(".detail-item").dataset.for);
  });
  // An empty box that is left holds nothing to ask about.
  document.addEventListener("focusout", (e) => {
    const t = e.target;
    if (!isDraft(t) || t.value || !document.hasFocus()) return;
    unbind(t);
    signs();
  });
  function clearBox(t) {
    t.value = "";
    if (t.parentNode.refresh) t.parentNode.refresh();
    if (!t.closest(".detail-item")) return;
    unbind(t);
  }
  /** Takes what was sent out of its box, and leaves what was typed while it was being sent. The box
   * gets its size through the gate. */
  function clearSent(t, sent) {
    if (!t.value.startsWith(sent)) return;
    const more = t.value.slice(sent.length).replace(/^\s+/, ""), cut = t.value.length - more.length, at = [t.selectionStart - cut, t.selectionEnd - cut].map((n) => Math.max(0, n));
    t.value = more;
    if (t === document.activeElement) t.setSelectionRange(...at);
    if (more) bind(t, writtenOn(t));
    else unbind(t);
    hand.write("box " + draftKey(t), () => { if (t.parentNode && t.parentNode.refresh) t.parentNode.refresh(); });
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
    const needs = $("#view-needs > section"), inbox = needs && $(".inbox", needs);
    if (needs) needs.toggleAttribute("data-none", !!needs.querySelector(":scope > .empty:not([id])"));
    if (inbox) inbox.toggleAttribute("data-none", !inbox.querySelector(".uk-session"));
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
    pill.onclick = () => { bringIn = true; hand.own(() => settle(true)); };
    over.append(pill);
    list.closest(".inbox__list").prepend(over);
    let clearing = null;
    list.addEventListener("uk-clear", (e) => {
      const m = clearedMap();
      m[e.detail.id] = Date.now();
      saveCleared(m);
      clearing = e.detail.id;
      setTimeout(() => hand.own(() => { recount(list); showCleared(); updateAttention(); }));
    });
    list.addEventListener("uk-undo", () => {
      const row = clearing && rowOf(list, clearing);
      if (row && !row.hidden) {
        const m = clearedMap();
        delete m[clearing];
        saveCleared(m);
      }
      clearing = null;
      hand.own(() => { recount(list); showCleared(); updateAttention(); });
      settle();
    });
    for (const ev of ["uk-remove", "uk-archive"]) list.addEventListener(ev, (e) => e.preventDefault());
    list.addEventListener("uk-open", (e) => openItem(e.detail.id));
    setupSort(list);
    // The kit selects a row on a click or an arrow key; the detail follows the selection.
    new MutationObserver(() => {
      const other = () => (list.selected && list.selected !== shownId && rowIds().includes(list.selected) ? list.selected : null);
      // The kit also selects another row by itself, when the one it had goes.
      if (hand.acting) hand.own(() => { if (other()) showItem(other()); });
      else hand.write("selected", () => { if (other()) drawItem(other()); }, () => { if (other()) nowShown(other()); });
    }).observe(list, { subtree: true, attributes: true, attributeFilter: ["aria-selected"] });
    // When its undo runs out the kit takes the cleared row away, and with it a newer version of the
    // card that came in meanwhile, which nobody has cleared.
    new MutationObserver(() => {
      const lost = () => { const gone = clearedMap(); return listedRows().some((r) => !r.isConnected && !gone[r.dataset.id]); };
      if (lost()) hand.write("counts", () => { if (lost()) placeCleared(list); recount(list); showCleared(); updateAttention(); });
    }).observe(list, { subtree: true, childList: true });
    list.addEventListener("click", (e) => {
      const row = e.target.closest(".uk-session");
      if (row && narrow.matches && !e.target.closest("button, a")) openItem(row.dataset.id);
    });
    // Space opens like Enter: the kit's own would draw a second, empty reply box in the row.
    list.addEventListener("keydown", (e) => {
      if (e.key !== " " && e.key !== "Enter") return;
      if (e.key !== " " || !list.selected) return;
      e.preventDefault();
      e.stopPropagation();
      openItem(list.selected);
    }, true);
    list.closest(".inbox").addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || !pane.contains(e.target) || e.target.matches("[data-state=armed]")) return;
      if (full()) return closeItem();
      const row = rowOf(list, shownId);
      if (row) hand.moves(() => row.focus());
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
    const into = $(".uk-palette__list", palette), rows = new Map([...list.querySelectorAll(".uk-session")].map((r) => [r.dataset.id, r]));
    for (const item of listed) {
      const row = rows.get(item.dataset.id), on = !!row && row.dataset.gone === undefined;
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
    if (!palette) return;
    trimPalette();
    palette.addEventListener("uk-command", (e) => {
      const row = rowOf(list, e.detail.id);
      if (!row) return;
      hand.moves(() => {
        if (view === "more" || !inView(row)) {
          // pushState sends no hashchange, which would select the tab's first row over this one.
          history.pushState(null, "", "#needs");
          showView("needs");
        }
        row.scrollIntoView({ block: "nearest" });
        if (!narrow.matches) row.focus();
        openItem(row.dataset.id);
      });
    });
  }
  /** Whether a box in `node` holds text the person typed. A setting shown with its stored value isn't
   * typed. */
  const typed = (node) => [node, ...node.querySelectorAll("textarea, input:not([type=radio]):not([type=checkbox])")].some((x) => x.matches("textarea, input:not([type=radio]):not([type=checkbox])") && x.value !== x.defaultValue);
  const undoing = () => [...document.querySelectorAll("uk-undo-bar")].some((u) => u.active);
  // Live updates. The page takes each newer render in place, one card at a time and each card whole:
  // its row, its detail and its palette entry together, so what a button sends is what its card says.
  // What the person is using waits, and is tried again once they are done with it.
  // Asking the selection brings the layout up to date, and with hundreds of cards it is asked often.
  let picked = false;
  document.addEventListener("selectionchange", () => { picked = !getSelection().isCollapsed; });
  const selected = (node) => picked && getSelection().containsNode(node, true);
  /** Whether taking `node` out would lose focus, a selection or typed text. */
  const holdsWork = (node) => (node.contains(document.activeElement) && !barFocused(node)) || selected(node) || typed(node);
  /** A bar's button keeps the focus after it is pressed. That holds back no newer list, which has the
   * same button; one focused by keyboard is still aimed at, and the gate keeps it. */
  const barFocused = (node) => node.nodeType === Node.ELEMENT_NODE && node.matches(".approve-batch") && document.activeElement.matches("button");
  const UNSENT = "[data-state=armed], [data-holding], [data-busy]";
  /** Whether something in `node` is pressed, held, waiting for its second tap or being sent. */
  const inUse = (node) => node.matches(UNSENT) || !!node.querySelector(UNSENT) || (!!hand.pressed && node.contains(hand.pressed));

  let bringIn = false;
  /** The headline keeps its height, so a long one is cut there. All of it opens over the page. */
  function drawHeadline() {
    const h = $(".headline"), head = h && h.parentNode;
    if (!h || !("view" in $("main").dataset)) return;
    let more = $("#headline-more"), all = $("#headline-all");
    if (!more) {
      more = el("button", { type: "button", id: "headline-more", class: "uk-btn uk-btn--sm", "aria-expanded": "false", "aria-controls": "headline-all" }, "Show all");
      all = el("div", { id: "headline-all", hidden: "" });
      const shade = el("div", { id: "headline-shade", hidden: "" });
      // Safari sends a tap's click only to something that listens for one.
      shade.onclick = all.onclick = () => {};
      const open = (on) => { all.hidden = shade.hidden = !on; more.setAttribute("aria-expanded", String(on)); hand.open(true); };
      more.onclick = () => hand.own(() => open(all.hidden));
      document.addEventListener("click", (e) => { if (!all.hidden && !more.contains(e.target) && !picked) hand.own(() => open(false)); });
      document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !all.hidden) hand.own(() => open(false)); });
      h.before(more);
      h.after(shade, all);
    }
    if (all.textContent !== h.textContent) all.textContent = h.textContent;
    h.removeAttribute("data-cut");
    const cut = h.scrollHeight > h.clientHeight + 2 || h.scrollWidth > h.clientWidth + 2;
    more.hidden = !cut;
    h.toggleAttribute("data-cut", cut);
    if (!cut) all.hidden = $("#headline-shade").hidden = true;
  }
  /** Whether a row coming, going or moving would shift the list under the person. */
  function listInUse() {
    const list = $("#inbox");
    if (!list || bringIn || view === "more") return false;
    return hand.scrolled || undoing() || inUse(list) || selected(list) || hand.holds;
  }
  const paneShown = () => !!shownId && view !== "more" && (full() || !narrow.matches);

  const CONTAINERS = "body, main, .view, #view-needs > section, .inbox, .inbox__list, #detail, uk-command-palette, uk-command-palette > dialog, .uk-palette__list";
  const KIT_DRAWN = "uk-toast-region, uk-count-header, uk-shortcut-sheet";
  /** Whether a step would take away what the person has focused, selected or typed. */
  function disturbs(step) {
    if (step.do === "attr") return step.name === "data-head" && step.on.matches("details.diff") && selected(step.on);
    const { rewritten = [], removed = [] } = podioPatch.touched(step);
    return rewritten.some(selected) || removed.some((n) => n && n.isConnected && (n.nodeType === Node.ELEMENT_NODE ? holdsWork(n) : selected(n)));
  }
  /** Whether a step would take away a box that holds text. */
  const dropsText = (step) => (podioPatch.touched(step).removed || []).some((n) => n && n.isConnected && n.nodeType === Node.ELEMENT_NODE && typed(n));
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
  // How many changed cards go in at a time, so that a page with hundreds never stops for long. It
  // follows how long the last ones took.
  let pace = 6, later = 0, asked = null;
  const PASS_MS = 60, ASK_MS = 40;
  // Cards the person has settled here, by subject, until the server's render shows it.
  const settled = new Map();
  // Rows held back from a list in use.
  let late = [];

  const real = (s) => s.do !== "keep" && s.do !== "pair";
  /** Brings the newest render in: up to `pace` changed cards of it, and the rest a moment later.
   * `forced` is a card whose new version the person has asked for, by pressing on the old one, and
   * `bar` a bar they asked it of. */
  function applyLatest(forced, by, bar) {
    const began = performance.now(), next = latest.take();
    keepList(next);
    const list = $("#inbox"), keys = new Map(), at = podioPatch.nodeOf;
    const was = cardsOf(podioPatch.base, keys), now = cardsOf(next, keys);
    const still = listInUse(), holding = new Set(), newer = new Set(), staying = new Set(), waiting = new Set();
    const gone = clearedMap(), readingKey = paneShown() ? subjectOf(shownId) : null;
    // The hand that asked is still on what it pressed, so what it asked for may move that.
    const free = (key) => key === forced && hand.still(by), changed = new Map(), queued = new Set(), differ = [];
    // The cards a hand has been found to hold, which needs no asking again until it moves.
    const hold = hand.stance();
    if (!asked || asked.version !== latest.version) asked = { version: latest.version, before: new Set() };
    if (asked.hold !== hold) Object.assign(asked, { hold, keys: new Set() });
    for (const [key, o] of was) {
      const n = now.get(key), parts = [o.row, o.item].filter(Boolean).map(at), using = parts.some(inUse);
      if (!n) {
        const ending = settled.has(key) && settled.get(key).advancing;
        if (using || ending || (!settled.has(key) && (still || subjectOf(key) === readingKey))) staying.add(key);
        continue;
      }
      if (o.row.isEqualNode(n.row) && (!o.item || !n.item || o.item.isEqualNode(n.item))) continue;
      differ.push(key);
    }
    const fresh = [...now.keys()].filter((key) => !was.has(key));
    if (still) for (const key of fresh) waiting.add(key);
    // The card pressed on goes first, then the one being read. One a hand held before comes after
    // those not asked about yet, so each turn gets further.
    const turn = (key) => (key === forced ? 0 : key === readingKey ? 1 : asked.before.has(key) ? 3 : 2);
    for (const key of differ.sort((a, b) => turn(a) - turn(b))) {
      if (changed.size >= pace) { queued.add(key); holding.add(key); continue; }
      const o = was.get(key), n = now.get(key), parts = [o.row, o.item].filter(Boolean).map(at), using = parts.some(inUse);
      const steps = [...podioPatch.diff(o.row, n.row), ...(o.item && n.item ? podioPatch.diff(o.item, n.item) : [])];
      const back = !at(o.row).isConnected && o.id !== n.id && !gone[n.id];
      const sending = parts.some((e) => e.matches("[data-busy]") || e.querySelector("[data-busy]"));
      const pressed = !!hand.pressed && parts.some((e) => e.contains(hand.pressed));
      if (key === forced ? sending || pressed || steps.some(dropsText) : using || (still && back) || steps.some(disturbs)) holding.add(key);
      if (holding.has(key) && steps.some(real)) newer.add(key);
      if (still && back && holding.has(key)) waiting.add(key);
      if (!holding.has(key) && steps.some(real)) {
        if (asked.keys.has(key) && !free(key)) { holding.add(key); newer.add(key); } else changed.set(key, steps);
      }
    }
    if (!still) for (const key of fresh.slice(Math.max(0, pace - changed.size))) queued.add(key);
    // A card changes whole or not at all, so each is asked about on its own.
    const shifts = (steps) => steps.some(real) && hand.wouldMove(() => {
      const made = [];
      podioPatch.carryOut(steps, made);
      for (const e of made) dress(e);
    });
    // All of them at once, and only if something would move, by halves. Each asking takes a layout, so
    // it stops after a while: what is then still in doubt waits for the hand to leave.
    const until = performance.now() + ASK_MS;
    const ask = (keys) => {
      if (!keys.length || !shifts(keys.flatMap((key) => changed.get(key)))) return;
      if (keys.length === 1 || performance.now() > until) {
        for (const key of keys) { holding.add(key); newer.add(key); asked.keys.add(key); asked.before.add(key); }
        return;
      }
      ask(keys.slice(0, keys.length >> 1));
      ask(keys.slice(keys.length >> 1));
    };
    ask([...changed.keys()].filter((key) => !free(key)));
    late = [...waiting].map((key) => now.get(key).row.cloneNode(true)).filter((r) => !gone[r.dataset.id]);
    const moved = [], stays = hand.mark();
    const may = {
      skip: (b) => b.matches(KIT_DRAWN),
      unit: (b) => !b.matches(CONTAINERS),
      change: (b, n, steps) => {
        const key = keys.get(b), on = at(b);
        const ok = key !== undefined ? !holding.has(key) : bar && on === bar && hand.still(by) ? !inUse(on) : !steps.some(disturbs) && !(on.nodeType === Node.ELEMENT_NODE && inUse(on)) && !shifts(steps);
        if (ok && key !== undefined && b.matches(".uk-session") && b.dataset.id !== n.dataset.id) moved.push([b.dataset.id, n.dataset.id]);
        return ok;
      },
      add: (n) => !waiting.has(keys.get(n)) && !queued.has(keys.get(n)),
      drop: (b, on) => (keys.has(b) ? !staying.has(keys.get(b)) : b.nodeType !== Node.ELEMENT_NODE ? !selected(on) : !inUse(on) && !holdsWork(on)),
      order: (b) => !still || free(keys.get(b)),
      settled: (b) => keys.has(b) || stays(),
    };
    if (holding.size || queued.size || waiting.size) latest.keep(next.cloneNode(true));
    const order = () => (list ? [...list.querySelectorAll(".uk-session")].map((r) => [r.dataset.id, r.dataset.state, r.dataset.since, r.dataset.pinned].join()).join("|") : "");
    hand.steps(() => {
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
          if (!queued.has(key)) at(e).toggleAttribute("data-newer", newer.has(key));
        }
      }
      noteSettled(now);
      document.title = latest.title;
      drawHeadline();
      setupInbox();
      setupAttention();
      const l = $("#inbox");
      if (l) {
        if (!undoing()) placeCleared(l);
        if (order() !== placed) arrange(l);
        trimPalette();
      }
      enableAll();
      updateAttention();
      showItem(shownId, true);
      for (const b of document.querySelectorAll("button[data-state=armed]")) if (!isArmed(b)) disarm(b);
      if (!shownId && !narrow.matches && rowIds().length) moveTo(rowIds()[0]);
    });
    if (bringIn) hand.own(showLate);
    else hand.write("new rows", showLate);
    tick();
    for (const d of document.querySelectorAll("details.diff")) {
      if (!d._head || d._head === d.dataset.head) continue;
      if (d.open) loadDiff(d);
      else { hand.own(() => $(".diffbox", d).replaceChildren()); delete d._head; }
    }
    if (bringIn) {
      bringIn = false;
      const l = $("#inbox"), fresh = l && [...l.querySelectorAll(".uk-session")].find((r) => keysAdded(r, was));
      if (fresh) fresh.scrollIntoView({ block: "center" });
      if (fresh && document.activeElement === document.body) fresh.focus({ preventScroll: true });
      hand.open(true);
    }
    // A hand that left while this ran was still taken to be there: it is asked about once more.
    posture = hand.stance() === hold ? stance() : "";
    const took = performance.now() - began, went = changed.size + (still ? 0 : fresh.filter((key) => !queued.has(key)).length);
    if (went >= pace) pace = Math.max(4, Math.min(100, Math.round(pace * Math.max(0.5, Math.min(2, PASS_MS / took)))));
    if (queued.size) bringMore();
    if (!dirty) latest.keep(null);
    placeSoon();
  }
  /** Goes on with an update that takes more than one turn, once the page has drawn and heard input. */
  function bringMore() {
    clearTimeout(later);
    later = setTimeout(() => { if (hand.busy) posture = ""; else if (latest && !outdated && dirty) attempt(applyLatest); }, 0);
  }
  /** Gives an element from the server what the script adds to it. */
  function dress(e) {
    restoreOpen(e);
    drawTimes(e);
    holdOnPhone(e);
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
    pill.hidden = !n;
  }

  const cardsOn = (key) => [...document.querySelectorAll(".uk-session, .detail-item")].filter((e) => subjectOf(e.dataset.for || e.dataset.id) === key);
  /** Shows at once that an action went through, on the card's row and on each card a batch settled. */
  function acted(p, out) {
    const item = !p.el.closest(".batch, .approve-batch"), keys = item && SETTLES.has(p.data.action) ? [subjectOf(p.card)] : [];
    const scope = ((p.data.card || "").match(/^[^~@]+~/) || [""])[0];
    for (const r of out.results || []) if (settles(r, r.status)) keys.push(scope + "todo:" + r.todo);
    for (const key of keys) {
      const on = cardsOn(key), row = on.find((e) => e.matches(".uk-session"));
      if (!row) continue;
      settled.set(key, { id: row.dataset.id, state: row.dataset.state, at: Date.now(), advancing: item });
      for (const e of on) e.dataset.acted = "";
    }
    updateAttention();
  }
  /** Opens a settled card again once the server shows it changed, such as a merge that is landing. */
  function noteSettled(now) {
    for (const [key, a] of settled) {
      const n = now.get(key);
      // Gone from the server's page, but still here until the page moves on and the press has ended.
      if (!n && cardsOn(key).length) continue;
      if (n && n.id === a.id && n.row.dataset.state === a.state && Date.now() - a.at < 30000) continue;
      settled.delete(key);
      for (const e of cardsOn(key)) {
        delete e.dataset.acted;
        const result = $(".result", e);
        if (result) { result.className = "result"; result.textContent = ""; }
      }
    }
  }

  /** What decides whether a card that waits may come in; the same answer needs no second try. */
  function stance() {
    const a = document.activeElement;
    return [listInUse(), shownId, view, full(), picked ? getSelection().toString().length : 0,
      a ? [...document.querySelectorAll("button, textarea, input, select, summary, a")].indexOf(a) : -1,
      document.querySelectorAll(UNSENT).length, [...settled.keys()].join(), hand.stance()].join("|");
  }
  /** Brings in what was held back, once the person is done with it. */
  function settle(now, forced, by, bar) {
    if (authLate && !authInUse()) drawAuth();
    const unshown = [...settled.values()].some((a) => Date.now() - a.at >= 30000);
    if (!latest || outdated || (now !== true && !unshown && (!dirty || stance() === posture))) return;
    if (hand.busy && forced === undefined && now !== true) return void (posture = "");
    attempt(() => applyLatest(forced, by, bar));
  }
  /** Only a page this script can't bring up to date asks for a reload. */
  let outdated = false;
  function outOfDate() {
    outdated = true;
    hand.write("stale note", () => { if ($("#stale")) $("#stale").hidden = false; });
  }
  function attempt(run) {
    try { run(); } catch (e) {
      console.error("podio: this page can't take the update", e);
      outOfDate();
    }
  }

  // One read at a time. `acts` moves when an action starts and ends, so an answer older than the
  // person's own action is dropped and read again.
  let syncing = false, reading = null, wanted = "", acts = 0, tries = 0, retry = 0;
  const SPEAKS = document.body.dataset.page;
  /** A render of the page. Parsing a long one takes a while, so that waits until it is brought in; what
   * a press asks of it is read from its text. */
  function render(html, version) {
    let body = null, title = "", ids = null, cards = null;
    const plain = { amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'", "#x27": "'" };
    const all = (name) => new Set([...html.matchAll(new RegExp(" data-" + name + '="([^"]*)"', "g"))].map((m) => m[1].replace(/&(#?\w+);/g, (x, k) => plain[k] ?? x)));
    const read = () => {
      if (body) return body;
      ({ body, title } = new DOMParser().parseFromString(html, "text/html"));
      for (const e of body.querySelectorAll("script, style, link, meta")) e.remove();
      return body;
    };
    return {
      version, read,
      get title() { return title; },
      get ids() { return (ids ??= all("for")); },
      get cards() { return (cards ??= all("card")); },
      /** What to bring in, which takes it apart. */
      take() { const it = read(); body = null; return it; },
      /** Has a copy ready for the rest, which costs less than parsing it again. */
      keep(copy) { body = copy; },
    };
  }
  async function read() {
    const at = acts, r = await fetch(BASE || "/", { cache: "no-store", credentials: "same-origin", signal: AbortSignal.timeout(20000) });
    if (!r.ok) return "failed";
    const html = await r.text();
    if (at !== acts) return "old";
    const body = (html.match(/<body\b[^>]*>/) || [""])[0], says = (name) => (body.match(new RegExp(" data-" + name + '="([^"]*)"')) || [])[1], v = says("version");
    // A server that has only just started has no page yet.
    if (!v || !html.includes("<main")) return "failed";
    if (says("page") !== SPEAKS) { outOfDate(); return "read"; }
    const had = latest ? latest.version : document.body.dataset.version;
    if (!latest || v !== had) latest = render(html, v);
    if (v === had && !dirty) return "read";
    // A scroll goes on undisturbed, and what came meanwhile goes in once it is over.
    dirty = true;
    posture = "";
    if (hand.busy) return "read";
    latest.read();
    await new Promise((ok) => setTimeout(ok, 0));
    if (at !== acts) return "old";
    if (!hand.busy) attempt(applyLatest);
    return "read";
  }
  function sync() {
    if (outdated) return Promise.resolve();
    if (syncing) syncing = "again";
    else reading = readOn();
    return reading;
  }
  async function readOn() {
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
  /** Shows an item the page picks. */
  function moveTo(id) {
    if (full()) location.replace(itemHash(id));
    else select(id);
  }
  /** After an action went through on a card, moves on to the next one. The card stays until then. */
  function advance(p) {
    const item = itemFor(subjectOf(p.card));
    if (!item) return;
    const mine = settled.get(subjectOf(item.dataset.for));
    if (mine) mine.advancing = false;
    dropDrafts(item);
    const id = item.dataset.for, ids = rowIds(), at = ids.indexOf(id);
    const next = ids[at + 1] || ids[at - 1];
    if (shownId !== id) return;
    // Its place is taken by another card, or by the list, under a hand that may press again.
    hand.finished(full());
    if (!next) return full() ? closeItem() : showItem(null);
    moveTo(next);
  }
  async function tabCounts() {
    if (!$("#tabs")) return;
    try {
      const r = await fetch("/tabs.json", { cache: "no-store", credentials: "same-origin" });
      if (!r.ok) return;
      const { tabs } = await r.json();
      hand.write("tab counts", () => {
        for (const t of tabs) {
          const el = document.querySelector(`[data-tab-count="${CSS.escape(t.scope)}"]`);
          if (el && el.textContent !== String(t.count)) { el.textContent = String(t.count); el.setAttribute("aria-label", `${t.count} need you`); }
        }
      });
    } catch (_) {}
  }

  // The stream and the reads come back by themselves, so trouble is only worth saying once it has
  // lasted: when each began, or 0. A page that was hidden gets a moment to reconnect first.
  const FALLBACK_MS = 60000, SAY_LOST_MS = 30000, WAKE_MS = 5000;
  // How long a press may hold an update back unsaid, and a hand at rest: that one lets in by itself
  // what leaves its button in place, after ten seconds.
  const PRESS_SAID_MS = 5000, REST_SAID_MS = 12000;
  let heldAt = 0;
  /** Whether an update has waited so long for a hand that the person may not know is holding it. */
  function paused() {
    if (!dirty && !hand.waiting) { heldAt = 0; return false; }
    heldAt = heldAt || Date.now();
    if (Date.now() - heldAt < PRESS_SAID_MS) return false;
    return hand.pressing >= PRESS_SAID_MS || (Date.now() - heldAt >= REST_SAID_MS && !hand.down && hand.aims().length > 0);
  }
  const lost = { stream: 0, read: 0 };
  let poll = null, es = null, hiddenAt = 0, wokeAt = 0;
  function sayLost() {
    const note = $("#live"), now = Date.now();
    if (!note) return;
    const over = (at) => at > 0 && now - at >= SAY_LOST_MS;
    const text = over(lost.stream) ? "Not connected. Trying again…" : over(lost.read) ? "Not up to date. Trying again…" : paused() ? "Updates paused" : "";
    const show = !!text && !outdated && (!note.hidden || now - wokeAt >= WAKE_MS);
    if (note.hidden === !show && (!show || note.textContent === text)) return;
    // It takes no room and no presses, so it needn't wait for a hand, which may be what it is about.
    hand.own(() => {
      if (show) note.textContent = text;
      note.hidden = !show;
      const box = note.closest(".page-note");
      if (show) for (const at of ["top", "bottom"]) { box.dataset.at = at; if (!hand.covers(note)) break; }
    });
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
    hand.start({ actions: "button.act, .row-act", more, perform, refused, byNumber, armed: isArmed, free: settle, waits: () => dirty || authLate || settled.size > 0,
      armsFirst: (p) => heldOnPhone(p.el) && twoTaps(p) && !p.armed,
      holds: (p) => heldOnPhone(p.el) && (p.armed || !twoTaps(p)) });
    restoreDrafts();
    showItem(shownId, true);
    drawHeadline();
    restoreScroll();
    tick();
    setInterval(tick, 30000);
    setInterval(sayLost, 1000);
    if ($("#tabs")) setInterval(tabCounts, 30000);
    const rb = $("#reload");
    if (rb) rb.onclick = reload;
    whoami().then(() => { restoreScroll(); session.del(SCROLL_KEY); });
    listen();
  });
})();
