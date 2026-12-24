"use strict";
// The two rules that keep a press honest.
// - The gate: nothing moves under a hand. Everything the page writes by itself goes through `write`,
//   which carries a change out, measures it and takes it back before it is drawn when it would move
//   a control the person is aiming at. What was taken back waits until the hand has left.
// - The press: what a button is gets recorded as it goes down. It counts when it is let go on the
//   same button and nothing about the button has changed; the action is then built from the record.
const podioHand = (() => {
  // Near enough to a control to be aiming at it, in pixels.
  const NEAR = 24;
  // A finger that has just lifted may come down again on the same spot.
  const LIFT_MS = 700;
  // A hand at rest this long lets a change in that leaves its control exactly where it is.
  const REST_MS = 10000;
  // A touch scroll goes on by itself after the finger has gone.
  const SCROLL_MS = 300;
  // How long the eye takes: a press this soon after a change was aimed at what was there before it.
  const SEE_MS = 700;
  const CONTROLS = "button, summary, select, a[href], .uk-session, .uk-palette__item";
  const now = () => performance.now();

  let mouse = null, finger = null, keyedAt = 0, scrolledAt = -SCROLL_MS, ownScroll = -1000;
  // How far the page was scrolled to keep a control in place, which isn't the person's scrolling.
  let lent = 0;
  let down = false, liftedAt = -LIFT_MS;

  function seen(e) {
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight && !e.closest("[inert]") ? r : null;
  }
  const distance = (r, p) => Math.hypot(Math.max(r.left - p.x, 0, p.x - r.right), Math.max(r.top - p.y, 0, p.y - r.bottom));
  /** What is on top at the middle of what shows of a control: something else there covers it. */
  const atTop = (r) => document.elementFromPoint((Math.max(r.left, 0) + Math.min(r.right, innerWidth)) / 2, (Math.max(r.top, 0) + Math.min(r.bottom, innerHeight)) / 2);
  const reaches = (e, r) => { const t = atTop(r); return !!t && (e.contains(t) || t.contains(e)); };

  /**
   * The controls an update must not move, nearest first; none when no hand is on the page. While a
   * hand is near one, every control on the screen counts. At rest only the nearest does.
   */
  function aims() {
    const t = now(), touch = finger && (!finger.up || t - liftedAt < LIFT_MS) ? finger : null, points = [mouse, touch].filter(Boolean);
    const scrolling = t - scrolledAt < SCROLL_MS || (!!touch && touch.drags);
    const a = document.activeElement;
    const keyed = a && a.matches(CONTROLS) && a.matches(":focus-visible") && seen(a);
    if (!points.length && !scrolling && !keyed && !down) return [];
    const all = [];
    for (const el of document.querySelectorAll(CONTROLS)) {
      if (el.closest("#notices")) continue;
      const r = seen(el);
      if (r) all.push({ el, left: r.left, top: r.top, far: Math.min(Infinity, ...points.map((p) => distance(r, p)), ...(keyed && el === a ? [0] : [])) });
    }
    all.sort((x, y) => x.far - y.far);
    for (const x of all) if (x.far <= NEAR) x.seen = reaches(x.el, x.el.getBoundingClientRect());
    const near = all.length && all[0].far <= NEAR;
    if (!near && !touch && !scrolling && !down) return [];
    const since = Math.max(...points.map((p) => p.since), keyed ? keyedAt : 0, liftedAt);
    if (near && !down && !scrolling && t - since >= REST_MS) return [{ ...all[0], rested: true }];
    const add = (el) => { const r = el && seen(el); if (r) all.push({ el, left: r.left, top: r.top, far: Infinity, seen: true }); };
    // What is read or typed in holds still too: correcting the scroll for it would move the control.
    if (scrolling || touch) add(document.elementFromPoint(innerWidth / 2, innerHeight / 2));
    if (a && a.matches("#detail textarea")) add(a);
    return all;
  }
  /** Whether any of these is gone, elsewhere, or covered now. */
  const moved = (aimed) => aimed.some((x) => {
    if (!x.el.isConnected) return true;
    const r = x.el.getBoundingClientRect();
    return !r.width || Math.abs(r.left - x.left) > 0.5 || Math.abs(r.top - x.top) > (x.rested ? 1 : 0.5) || (x.seen && x.far <= NEAR && !reaches(x.el, r));
  });

  /** How to put the scroll back that a change tried and taken back has clamped. */
  function scrolls() {
    const pane = document.querySelector("#detail"), x = scrollX, y = scrollY, at = pane ? pane.scrollTop : 0;
    return () => {
      if (scrollY !== y) { ownScroll = now(); window.scrollTo(x, y); }
      if (pane && pane.scrollTop !== at) { ownScroll = now(); pane.scrollTop = at; }
    };
  }
  const watch = new MutationObserver(() => {});
  /** Carries `run` out and takes every change to the document back unless `keep` says to keep it. */
  function attempt(run, keep) {
    const put = scrolls();
    watch.observe(document, { subtree: true, childList: true, attributes: true, attributeOldValue: true, characterData: true, characterDataOldValue: true });
    let kept = false;
    try {
      run();
      kept = keep();
    } finally {
      const records = watch.takeRecords();
      if (!kept) for (const r of records.reverse()) {
        if (r.type === "attributes") {
          if (r.oldValue === null) r.target.removeAttributeNS(r.attributeNamespace, r.attributeName);
          else r.target.setAttributeNS(r.attributeNamespace, r.attributeName, r.oldValue);
        } else if (r.type === "characterData") r.target.data = r.oldValue;
        else {
          for (const n of r.addedNodes) n.remove();
          for (const n of r.removedNodes) r.target.insertBefore(n, r.nextSibling);
        }
      }
      watch.takeRecords();
      watch.disconnect();
      if (!kept) put();
    }
    return kept;
  }

  // Tells a test when the page writes, so one that goes around the gate shows.
  const scope = (run) => {
    const w = window.podioGateWatch;
    if (w) w.enter();
    try { return run(); } finally { if (w) w.leave(); }
  };
  const waiting = new Map();
  /**
   * Has the page change itself: at once when no hand is there or nothing moves under it, and
   * otherwise when it has left. `run` draws from what is so when it runs, so only the last change of
   * each name waits. Returns whether it went in.
   */
  function write(name, run) {
    const aimed = aims();
    const went = noted(() => scope(() => attempt(() => keepPlace(run, aimed), () => !moved(aimed))));
    if (went) waiting.delete(name);
    else waiting.set(name, run);
    return went;
  }
  /** A change the person asked for. It isn't held: the press behind it is over. */
  const own = (run) => scope(() => keepPlace(run, aims().slice(0, 1).map((x) => ({ ...x, rested: true }))));
  /** A change that follows from what the person did, a while after they did it. */
  const after = (run) => noted(() => own(run));
  /** The person has just had something else shown, so what was there before isn't what they aim at. */
  const forget = () => { last = { at: -SEE_MS, was: [], kept: new Set() }; };
  /** Whether a change would move what is aimed at. It is taken back either way. */
  function wouldMove(run) {
    const aimed = aims();
    if (!aimed.length) return false;
    let does = false;
    scope(() => attempt(() => keepPlace(run, aimed), () => { does = moved(aimed); return false; }));
    return does;
  }

  /** Asks whether the controls aimed at now are still where they are. One at rest may have gone up or
   * down, which the end of the change makes up for. */
  function mark() {
    const aimed = aims();
    return () => !moved(aimed.map((x) => (x.rested && x.el.isConnected ? { ...x, top: x.el.getBoundingClientRect().top } : x)));
  }
  /** A change made in steps, each asked about on its own with `wouldMove` and `mark`. */
  const steps = (run) => noted(() => scope(() => keepPlace(run, aims())));

  // The buttons as they were before the page last changed one, for a press made too soon after it.
  let last = { at: -SEE_MS, was: [], kept: new Set() };
  const shown = () => (page ? [...document.querySelectorAll(page.actions)].map((el) => ({ r: seen(el), el })).filter((x) => x.r).map((x) => ({ r: x.r, is: read(x.el) })) : []);
  const does = (p) => JSON.stringify([p.data, p.card, p.disabled, p.target && p.target.data]);
  let noting = false;
  function noted(run) {
    // One change made of others is one to the eye.
    if (noting) return run();
    noting = true;
    const was = shown();
    let out;
    try { out = run(); } finally { noting = false; }
    const is = shown();
    const asWas = (x) => is.some((y) => y.is.el === x.is.el && does(x.is) === does(y.is) && Math.abs(x.r.top - y.r.top) < 1 && Math.abs(x.r.left - y.r.left) < 1);
    const kept = new Set(was.filter(asWas).map((x) => x.is.el));
    if (kept.size === was.length && kept.size === is.length) return out;
    // One change soon after another: the eye still has what was there before the first.
    const more = now() - last.at < SEE_MS;
    last = { at: now(), was: more ? last.was : was, kept: more ? new Set([...kept].filter((e) => last.kept.has(e))) : kept };
    return out;
  }
  /** Whether a press on `el` was aimed at something else, which was there until a moment ago. */
  function tooSoon(el, point) {
    if (now() - last.at >= SEE_MS) return false;
    const old = last.was.find((x) => (point ? point.x >= x.r.left && point.x <= x.r.right && point.y >= x.r.top && point.y <= x.r.bottom : x.is.el === el));
    const on = isAction(el) ? el : null;
    if (on && last.kept.has(on)) return false;
    if (!old || !on) return !!old !== !!on;
    return old.is.el !== on || does(old.is) !== does(read(on));
  }

  /** Runs a change with what the person is looking at kept where it is on the screen. */
  function keepPlace(run, aimed) {
    const pane = document.querySelector("#detail"), main = document.querySelector("main"), a = document.activeElement;
    const box = (e) => e.getBoundingClientRect();
    const item = pane && seen(pane) ? pane.querySelector(".detail-item:not([hidden])") : null;
    const marks = (all) => all.map((e) => [e, box(e).top]);
    const near = (all, top, bottom) => all.filter((e) => { const r = box(e); return r.height > 0 && r.top >= top && r.top < bottom; }).slice(0, 20);
    const drift = (ms) => { const m = ms.find(([e]) => e.isConnected && box(e).height > 0); return m ? box(m[0]).top - m[1] : 0; };
    const aim = aimed[0], hard = !!aim && !aim.rested, inPane = !!aim && !!pane && pane.contains(aim.el);
    const page = aim ? marks([inPane ? pane : aim.el]) : scrollY > 0
      ? marks(near([...document.querySelectorAll(".uk-session, .view:not([hidden]) li, .view:not([hidden]) summary, .view:not([hidden]) section")], 0, innerHeight)) : [];
    const typing = item && a && a !== document.body && item.contains(a) ? a : null;
    const using = inPane && item && item.contains(aim.el) && (hard || !typing) ? aim.el : hard ? null : typing;
    const reading = !item ? [] : using ? marks([using]) : pane.scrollTop > 0 ? marks(near([...item.querySelectorAll("*")].filter((e) => !e.firstElementChild), box(pane).top, box(pane).bottom)) : [];
    const tall = pane ? pane.offsetHeight : 0;
    run();
    // A hand that isn't at rest is measured where the change left things, not where a scroll put them.
    if (hard) return;
    ownScroll = now();
    const by = drift(page);
    const from = scrollY;
    if (Math.abs(by) >= 1) window.scrollBy(0, by);
    if (aim && page[0][0].isConnected && Math.abs(drift(page)) >= 1) {
      // Nowhere left to scroll: room below, or above what holds it, makes up the rest.
      const left = drift(page), block = [...main.children].find((e) => e.contains(page[0][0]));
      if (left > 0) {
        const short = left + innerHeight - box(main).bottom;
        main.style.paddingBottom = parseFloat(getComputedStyle(main).paddingBottom) + Math.max(0, short) + 1 + "px";
        window.scrollBy(0, left);
      } else if (block) block.style.marginTop = parseFloat(getComputedStyle(block).marginTop) - left + "px";
    }
    if (aim) lent = Math.max(0, (Math.abs(from - lent) < 2 ? lent : 0) + scrollY - from);
    if (!reading.length) return;
    const off = drift(reading);
    if (Math.abs(off) < 1) return;
    pane.scrollTop += off;
    if (using && drift(reading) <= -1) item.style.marginTop = (parseFloat(item.style.marginTop) || 0) - drift(reading) + "px";
    if (!using || drift(reading) < 1) return;
    // Too short to scroll that far: the box keeps the height it had, with room below if it needs it.
    pane.style.height = tall + "px";
    const to = pane.scrollTop + drift(reading), room = to + pane.clientHeight - pane.scrollHeight;
    if (room > 0) pane.style.paddingBottom = parseFloat(getComputedStyle(pane).paddingBottom) + room + "px";
    pane.scrollTop = to;
  }
  /** Takes back the room that kept a control in place, once the person moves on. */
  function giveBackRoom() {
    lent = 0;
    const main = document.querySelector("main"), pane = document.querySelector("#detail");
    for (const e of [main, ...main.children]) for (const p of ["margin-top", "padding-bottom"]) e.style.removeProperty(p);
    if (!pane) return;
    for (const p of ["height", "padding-bottom"]) pane.style.removeProperty(p);
    for (const e of pane.children) e.style.removeProperty("margin-top");
  }

  // What the page does when the hand has moved, beside the changes that wait here.
  let onFree = () => {};
  let frame = 0, was = "";
  const ids = new WeakMap();
  let count = 0;
  const idOf = (e) => { if (!ids.has(e)) ids.set(e, ++count); return ids.get(e); };
  /** What decides whether a change that waits may come in; the same answer needs no second try. */
  const stance = () => aims().map((x) => idOf(x.el) + (x.rested ? "r" : "")).join() + (down ? "d" : "");
  function look() {
    const is = stance();
    if (is !== was) {
      was = is;
      for (const [name, run] of [...waiting]) write(name, run);
    }
    onFree();
  }
  const lookSoon = () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; look(); }); };
  let later = 0;
  const lift = () => {
    down = false;
    liftedAt = now();
    clearTimeout(later);
    later = setTimeout(lookSoon, LIFT_MS + 20);
  };

  // The press in progress, or the last one: the button under it when it went down, as it was.
  let press = null, page = null;
  const PRESSABLE = "button, summary, a[href], .uk-session, .uk-palette__item";
  const buttonAt = (t) => (t && t.closest ? t.closest("button, summary, a[href], .uk-palette__item") || t.closest(PRESSABLE) : null);
  // What the page and the kit put on a button for its looks says nothing about what it does.
  const LOOKS = new Set(["state", "holding", "done", "label"]);
  /** A button as it is now: which one, what it does, what it says, and whether it is armed. */
  function read(el) {
    const data = {};
    for (const [k, v] of Object.entries(el.dataset)) if (!LOOKS.has(k)) data[k] = v;
    const label = el.querySelector(".uk-btn__label, .uk-option__label, .uk-session__title, .uk-palette__title") || el;
    return { el, data, label: label.textContent.trim(), armed: el.dataset.state === "armed", disabled: !!el.disabled, ...page.more(el) };
  }
  const sameAs = (a, b) => a.el === b.el && JSON.stringify([a.data, a.label, a.armed, a.disabled, a.card, a.text, a.target && [a.target.data, a.target.label, a.target.disabled]])
    === JSON.stringify([b.data, b.label, b.armed, b.disabled, b.card, b.text, b.target && [b.target.data, b.target.label, b.target.disabled]]);
  const isAction = (el) => !!el && el.matches(page.actions);
  const stop = (e) => { e.preventDefault(); e.stopImmediatePropagation(); };
  /** Ends a press: hands it on when it is still good, and otherwise says so. */
  function finish(p, on) {
    p.used = true;
    const good = !p.stale && p.was && !p.was.disabled && on === p.was.el && on.isConnected && sameAs(p.was, read(on));
    scope(() => (good ? page.perform(p.was) : page.refused(p.was, on && isAction(on) ? read(on) : null, p.stale)));
    return good;
  }

  function begin(via, el, more) {
    press = { via, was: el ? read(el) : null, used: false, stale: tooSoon(el, via === "pointer" ? more : null), ...more };
    down = true;
  }
  window.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse") mouse = { x: e.clientX, y: e.clientY, since: now() };
    if (!e.isPrimary || e.button !== 0) return;
    const el = buttonAt(document.elementFromPoint(e.clientX, e.clientY)) || buttonAt(e.target);
    begin("pointer", el, { x: e.clientX, y: e.clientY });
    // The kit arms a button it holds as it goes down. Here a press counts when it is let go.
    if (isAction(el) && page.armsFirst(press.was)) e.stopImmediatePropagation();
  }, true);
  window.addEventListener("pointerup", (e) => {
    if (e.pointerType === "mouse") mouse = { x: e.clientX, y: e.clientY, since: now() };
    if (!press || press.via !== "pointer" || !e.isPrimary) return;
    const p = press;
    p.dragged = Math.hypot(e.clientX - p.x, e.clientY - p.y) > NEAR;
    lift();
    // A button that was taken out or switched off under the press gets no click to answer.
    setTimeout(() => {
      if (p.used || p.dragged || (!p.stale && (!p.was || !isAction(p.was.el)))) return;
      if (p.stale || p.was.disabled || !p.was.el.isConnected || !sameAs(p.was, read(p.was.el))) finish(p, null);
    }, 350);
  }, true);
  window.addEventListener("pointercancel", () => { if (press && press.via === "pointer") press = null; lift(); }, true);
  window.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse") return;
    if (!mouse || mouse.x !== e.clientX || mouse.y !== e.clientY) mouse = { x: e.clientX, y: e.clientY, since: now() };
    lookSoon();
  }, { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", () => { mouse = null; lookSoon(); });
  const touching = (e) => {
    const t = e.touches[0];
    // What a finger is on can be taken out under it, and its end is then told to that node alone.
    if (e.type === "touchstart") for (const end of ["touchend", "touchcancel"]) e.target.addEventListener(end, touching, { once: true, passive: true });
    if (t) {
      mouse = null;
      down = true;
      if (!finger || finger.up || finger.x !== t.clientX || finger.y !== t.clientY) finger = { x: t.clientX, y: t.clientY, since: now(), drags: e.type === "touchmove" };
    } else {
      if (finger) finger.up = true;
      lift();
    }
  };
  for (const ev of ["touchstart", "touchmove", "touchend", "touchcancel"]) window.addEventListener(ev, touching, { passive: true, capture: true });
  document.addEventListener("scroll", () => { if (now() - ownScroll > 100) scrolledAt = now(); lookSoon(); }, { passive: true, capture: true });
  document.addEventListener("focusin", () => { keyedAt = now(); }, true);
  window.addEventListener("blur", () => { if (down) { press = null; lift(); } });

  window.addEventListener("click", (e) => {
    const on = buttonAt(e.target);
    // A press made by a script or an assistive technology has nothing recorded: it is judged by
    // what is shown now.
    const p = press && !press.used && (e.detail > 0) === (press.via === "pointer") ? press : null;
    // A press that has been answered, as a hold is, has a click left. It counts for nothing, also
    // when another button has taken the place of the one held.
    if (press && press.used && !press.clicked && press.via === "pointer" && e.detail > 0 && press.was && (on === press.was.el || now() - liftedAt < 350)) {
      press.clicked = true;
      return isAction(on) || isAction(press.was.el) ? stop(e) : undefined;
    }
    const was = p ? p.was : on && read(on);
    if (p && p.stale && !p.dragged) { stop(e); return void finish(p, on); }
    if (!on && !was) return;
    if (!isAction(on) && !(was && isAction(was.el))) {
      // Any other button, link or row: it opens or folds what was there when it was pressed.
      if (p) p.used = true;
      if (!p || (was && on === was.el && was.label === read(on).label)) return;
      if (!on || !was) { if (!on) return; }
      stop(e);
      return scope(() => page.refused(was, read(on)));
    }
    stop(e);
    if (p && p.dragged) { p.used = true; return; }
    finish(p || { was }, on);
  }, true);

  const keyOf = (e) => (e.key === " " || e.key === "Enter" || /^[1-9]$/.test(e.key) ? e.key : null);
  window.addEventListener("keydown", (e) => {
    keyedAt = now();
    const key = keyOf(e);
    if (!key || e.ctrlKey || e.metaKey || e.altKey) return;
    const el = /[1-9]/.test(key) ? page.byNumber(e) : e.target.closest && e.target.closest("button, summary, a[href]");
    if (!el) return;
    if (!isAction(el)) { if (!e.repeat) begin("key", el, { key }); return; }
    // A held key is one press: its repeats would send what the first only armed.
    if (e.repeat) return stop(e);
    begin("key", el, { key });
    // An armed button the kit holds is held by key too.
    if (page.holds(press.was) && !press.stale) return;
    stop(e);
  }, true);
  window.addEventListener("keyup", (e) => {
    if (!press || press.via !== "key" || press.key !== e.key) return;
    const p = press;
    lift();
    if (p.used || !p.was || !isAction(p.was.el) || page.holds(p.was)) return;
    stop(e);
    finish(p, /[1-9]/.test(p.key) || document.activeElement === p.was.el ? p.was.el : null);
  }, true);
  /** The press a kit's own event came from, once a hold is over: null when it isn't good any more. */
  function held(el) {
    const p = press && !press.used && press.was && press.was.el === el ? press : null;
    if (!p) return read(el);
    p.used = true;
    if (p.stale) return null;
    const is = read(el);
    return sameAs({ ...p.was, armed: false }, { ...is, armed: false }) && !is.disabled ? p.was : null;
  }

  const over = () => new Promise((ok) => { const see = () => (down ? setTimeout(see, 50) : ok()); see(); });
  /** Once no press is under way and the last was a moment ago: another may follow on the same spot. */
  const settled = () => new Promise((ok) => { const see = () => (down || now() - liftedAt < LIFT_MS ? setTimeout(see, 50) : ok()); see(); });

  return {
    write, own, after, forget, steps, mark, wouldMove, aims, giveBackRoom, held, over, settled, read,
    get down() { return down; },
    /** Whether the person has scrolled the page down. */
    get scrolled() { return Math.abs(scrollY - lent) > 4 && scrollY > 4; },
    get holds() { return aims().some((x) => !x.rested); },
    /** The button a press in progress is on. */
    get pressed() { return down && press && press.was ? press.was.el : null; },
    stance,
    start(handlers) {
      page = handlers;
      onFree = handlers.free;
      setInterval(look, 250);
    },
  };
})();
