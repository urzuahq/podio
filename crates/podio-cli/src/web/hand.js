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
  // A second tap in the same place, within this many pixels.
  const SAME = 48;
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

  /** The controls on the screen. Reads the place of no more than that: a long list has hundreds of rows
   * below, and each card has a hidden detail. */
  function controls() {
    const found = [], add = (el) => { const r = el.getBoundingClientRect(); if (r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight) found.push({ el, r }); };
    const visit = (e) => {
      for (const c of e.children) {
        if (c.hidden || c.inert || c.id === "notices" || (c.localName === "dialog" && !c.open)) continue;
        if (c.matches(".uk-section__rows")) {
          for (const row of c.children) {
            if (row.hidden) continue;
            const r = row.getBoundingClientRect();
            if (r.height && r.top >= innerHeight) break;
            if (!r.height || r.bottom <= 0) continue;
            add(row);
            for (const b of row.querySelectorAll(CONTROLS)) add(b);
          }
          continue;
        }
        if (c.matches(CONTROLS)) add(c);
        if (c.localName === "details" && !c.open) { for (const s of c.children) if (s.localName === "summary") add(s); } else visit(c);
      }
    };
    visit(document.body);
    return found;
  }
  const isScrolling = () => now() - scrolledAt < SCROLL_MS || (down && !!finger && !finger.up && finger.drags);

  /**
   * The controls an update must not move, nearest first; none when no hand is on the page. While a
   * hand is near one, every control on the screen counts. At rest only the nearest does.
   */
  function aims() {
    if (known) return known;
    // Asked many times over one update, and the same until something changes.
    queueMicrotask(() => { known = null; });
    return (known = findAims());
  }
  let known = null, spot = null;
  function findAims() {
    const t = now(), touch = finger && (!finger.up || t - liftedAt < LIFT_MS) ? finger : null, points = [mouse, touch].filter(Boolean);
    const scrolling = t - scrolledAt < SCROLL_MS || (!!touch && touch.drags);
    const a = document.activeElement;
    const keyed = a && a.matches(CONTROLS) && a.matches(":focus-visible") && seen(a);
    if (!points.length && !scrolling && !keyed && !down) return [];
    const all = [];
    for (const { el, r } of controls()) all.push({ el, left: r.left, top: r.top, far: Math.min(Infinity, ...points.map((p) => distance(r, p)), ...(keyed && el === a ? [0] : [])) });
    all.sort((x, y) => x.far - y.far);
    // Whether something lies over it is asked of the nearest few alone: finding out draws the page.
    for (const x of all.slice(0, 3)) if (x.far <= NEAR) x.seen = reaches(x.el, x.el.getBoundingClientRect());
    const near = all.length && all[0].far <= NEAR;
    if (!near && !touch && !scrolling && !down) return [];
    const since = Math.max(...points.map((p) => p.since), keyed ? keyedAt : 0, liftedAt);
    if (near && !down && !scrolling && t - since >= REST_MS) {
      // Measured from where it was as the hand came to rest: what a scroll can't make up for, part of a
      // pixel each time, would add up over many updates.
      const { el, top } = all[0];
      if (!spot || spot.el !== el || spot.since !== since || Math.abs(spot.top - top) > 1) spot = { el, top, since };
      return [{ ...all[0], top: spot.top, rested: true }];
    }
    const add = (el) => { const r = el && seen(el); if (r) all.push({ el, left: r.left, top: r.top, far: Infinity, seen: true }); };
    // What is read or typed in holds still too: correcting the scroll for it would move the control.
    if (scrolling || touch) add(document.elementFromPoint(innerWidth / 2, innerHeight / 2));
    if (a && a.matches("#detail textarea")) add(a);
    return all;
  }
  /** Whether `e` lies over a control the hand is near. */
  function covers(e) {
    const a = e.getBoundingClientRect();
    return aims().some((x) => { if (x.far > NEAR) return false; const b = x.el.getBoundingClientRect(); return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top; });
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
    const put = scrolls(), was = { lent, fixed };
    watch.observe(document, { subtree: true, childList: true, attributes: true, attributeOldValue: true, characterData: true, characterDataOldValue: true });
    let kept = false, records = [];
    try {
      run();
      records = watch.takeRecords();
      kept = keep(records.length);
    } finally {
      records.push(...watch.takeRecords());
      if (!kept) for (const r of records.reverse()) {
        if (r.type === "attributes") {
          // The CSP lets no script set a style attribute, and one the script's own styles made isn't
          // always there to be removed: a style is put back as a style.
          if (r.attributeName === "style") { r.target.style.cssText = r.oldValue || ""; if (r.oldValue === null) r.target.removeAttribute("style"); }
          else if (r.oldValue === null) r.target.removeAttributeNS(r.attributeNamespace, r.attributeName);
          else r.target.setAttributeNS(r.attributeNamespace, r.attributeName, r.oldValue);
        } else if (r.type === "characterData") r.target.data = r.oldValue;
        else {
          for (const n of r.addedNodes) n.remove();
          for (const n of r.removedNodes) r.target.insertBefore(n, r.nextSibling);
        }
      }
      watch.takeRecords();
      watch.disconnect();
      if (!kept) { put(); ({ lent, fixed } = was); }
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
   *
   * `run` is carried out more than once and taken back in between, so it changes the document and
   * nothing else. What the script has to remember of it goes in `then`, which runs once it is in.
   */
  function write(name, run, then) {
    // Nothing goes in under a press, and asking what it would move takes a layout, which a page that
    // scrolls has no time for.
    if (down || isScrolling()) return waiting.set(name, [run, then]), false;
    // Most have nothing to change, which needs no layout to find out.
    let idle = false;
    scope(() => attempt(run, (records) => { idle = !records; return idle; }));
    const aimed = idle ? [] : aims();
    let again = 0;
    const went = idle || noted(() => scope(() => attempt(() => keepPlace(run, aimed), (records) => { again = records; return !moved(aimed); })));
    known = null;
    if (!idle && !again && window.podioGateWatch) window.podioGateWatch.once(name);
    if (!went) return waiting.set(name, [run, then]), false;
    waiting.delete(name);
    if (then) then();
    return true;
  }
  /** A scroll or another order the person asked for. Like every change of the page's own it is recorded,
   * so that a press on what it brought is judged by what stood there before. */
  const moves = (run) => recorded(() => scope(run), true);
  /** A change the person asked for. It isn't held: the press behind it is over. */
  const own = (run) => recorded(() => {
    const near = aims().slice(0, 1).map((x) => ({ ...x, rested: true }));
    known = null;
    return scope(() => keepPlace(run, near));
  }, true);
  /** A change that follows from what the person did, a while after they did it. */
  const after = (run) => noted(() => own(run));
  /** Whether the hand is where it was as it made the press `by`, with nothing done since. */
  const still = (by) => !!by && by === press && !down && (press.via === "key" || press.touch ? !mouse || mouse.since < press.at : !!mouse && Math.hypot(mouse.x - press.x, mouse.y - press.y) <= 4);
  /** What came of a press, a while after it. The hand may be on something else by then, and what is
   * under it stays: only one that never left sees it at once. */
  const result = (name, by, run, then) => { if (!still(by)) return write(name, run, then); waiting.delete(name); after(run); if (then) then(); return true; };

  /** Calls `then` once what has just changed is drawn: a slow page draws it long after the change. */
  const drawn = (then) => requestAnimationFrame(() => setTimeout(then, 0));
  // The person has had something else shown. Another press on the same spot was made for what was
  // there before; one anywhere else, or on the button they had pressed, is on what they see.
  let opened = null;
  /** With `keep`, what stood on the page before its last change still counts. */
  function open(keep) {
    // The page's own change, which has something else shown too, doesn't make them aim at it.
    if (noting) return;
    if (!keep) last = { at: -SEE_MS, was: [], kept: new Set() };
    if (!press || press.via !== "pointer") return;
    const mine = opened = { at: now(), x: press.x, y: press.y, on: press.was && press.was.el };
    drawn(() => { mine.at = now(); });
  }
  // An action has finished its card, and another takes its place: nothing pressed counts until that
  // one has been shown for as long as the eye takes. `moving` until it is there.
  let hush = null;
  const finished = (moving) => { hush = { until: now() + (moving ? 5000 : SEE_MS), moving }; };
  function arrived() {
    if (!hushed()) return;
    const mine = hush = { until: now() + 5000 };
    drawn(() => { mine.until = now() + SEE_MS; });
  }
  const hushed = () => !!hush && now() < hush.until;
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
  const steps = (run) => {
    const aimed = aims();
    known = null;
    return noted(() => scope(() => keepPlace(run, aimed)));
  };

  // The buttons as they were before each change of the last moments, for a press made too soon after
  // one. `kept` are those that no change touched.
  let last = { at: -SEE_MS, was: [], kept: new Set() };
  const shown = () => (page ? controls().filter((x) => x.el.matches(page.actions)).map((x) => ({ r: x.r, is: read(x.el) })) : []);
  const does = (p) => JSON.stringify([p.data, p.card, p.disabled, p.target && p.target.data]);
  const recent = (step) => now() - step.at < SEE_MS;
  let noting = false, recording = null, atPress = null;
  /** The buttons as a press or a key finds them, for what it has the kit move by itself. */
  const found = () => { atPress = shown(); drawn(() => { atPress = null; }); };
  /** A change the page makes by itself. */
  function noted(run) {
    if (noting) return run();
    noting = true;
    try { return recorded(run, false); } finally { noting = false; }
  }
  function recorded(run, asked) {
    // One change made of others is one to the eye.
    if (recording) { recording.asked &&= asked; return run(); }
    const turn = recording = { asked }, start = shown(), pressed = atPress;
    let out;
    try { out = run(); } finally { recording = null; }
    const was = (turn.asked && pressed) || start, is = shown(), same = (p, q) => does(p) === does(turn.asked ? { ...q, disabled: p.disabled } : q);
    // One that asks for a second press has only grown where it was.
    const asWas = (x) => is.some((y) => y.is.el === x.is.el && same(x.is, y.is) && Math.abs(x.r.top - y.r.top) < 1 && (Math.abs(x.r.left - y.r.left) < 1 || (turn.asked && x.is.armed !== y.is.armed)));
    const kept = new Set(was.filter(asWas).map((x) => x.is.el));
    if (kept.size === was.length && kept.size === is.length) return out;
    // One change soon after another: the eye may have what was there before either. What was never
    // drawn it hasn't, so there is at most one of these to a frame.
    const more = now() - last.at < SEE_MS, steps = last.was.filter(recent), step = steps.at(-1);
    const mine = step && !step.drawn ? step : { all: was, drawn: false, asked: true };
    mine.asked &&= turn.asked;
    const change = last = { at: now(), was: mine === step ? steps : [...steps, mine], kept: more ? new Set([...kept].filter((e) => last.kept.has(e))) : kept };
    mine.at = change.at;
    drawn(() => { change.at = mine.at = now(); mine.drawn = true; });
    return out;
  }
  /** Whether a press on `el` was aimed at something else, which was there until a moment ago. */
  function tooSoon(el, point) {
    if (isAction(el) && hushed()) return true;
    if (isAction(el) && opened && opened.on !== el && point && now() - opened.at < SEE_MS && Math.hypot(point.x - opened.x, point.y - opened.y) <= SAME) return true;
    if (now() - last.at >= SEE_MS) return false;
    const there = (all) => all.find((x) => (point ? point.x >= x.r.left && point.x <= x.r.right && point.y >= x.r.top && point.y <= x.r.bottom : x.is.el === el));
    const on = isAction(el) ? el : null;
    if (on && last.kept.has(on)) return false;
    return last.was.filter(recent).some(({ all, asked }) => {
      // The card they opened is what they asked to see.
      if (asked && on && on.closest("#detail")) return false;
      const old = there(all);
      return old && on ? old.is.el !== on || does(old.is) !== does(read(on)) : !!old !== !!on;
    });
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
    const page = aim ? (inPane ? marks([pane]) : [[aim.el, aim.top]]) : scrollY > 0
      ? marks(near([...document.querySelectorAll(".uk-session, .view:not([hidden]) li, .view:not([hidden]) summary, .view:not([hidden]) section")], 0, innerHeight)) : [];
    const typing = item && a && a !== document.body && item.contains(a) ? a : null;
    const using = inPane && item && item.contains(aim.el) && (hard || !typing) ? aim.el : hard ? null : typing;
    const reading = !item ? [] : using ? (aim && using === aim.el ? [[using, aim.top]] : marks([using])) : pane.scrollTop > 0 ? marks(near([...item.querySelectorAll("*")].filter((e) => !e.firstElementChild), box(pane).top, box(pane).bottom)) : [];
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
    fixed = true;
    const to = pane.scrollTop + drift(reading), room = to + pane.clientHeight - pane.scrollHeight;
    if (room > 0) pane.style.paddingBottom = parseFloat(getComputedStyle(pane).paddingBottom) + room + "px";
    pane.scrollTop = to;
  }
  // Whether the detail is held at the height it had, which cuts a card that has grown.
  let fixed = false;
  const freePane = () => { const pane = document.querySelector("#detail"); for (const p of ["height", "padding-bottom"]) pane.style.removeProperty(p); };
  /** Takes back the room that kept a control in place, once the person moves on. */
  function giveBackRoom() {
    // The page's own change may show another item too, with the hand still where it was.
    if (noting) return;
    lent = 0;
    const main = document.querySelector("main"), pane = document.querySelector("#detail");
    for (const e of [main, ...main.children]) for (const p of ["margin-top", "padding-bottom"]) e.style.removeProperty(p);
    if (!pane) return;
    fixed = false;
    freePane();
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
      for (const [name, [run, then]] of [...waiting]) write(name, run, then);
    }
    // A box being typed in is kept in its place too.
    if (fixed && !aims().length && !(document.activeElement && document.activeElement.matches("#detail textarea")) && write("room", freePane)) fixed = false;
    onFree();
  }
  // Looking reads the layout, so it is done only while something waits, and not in the way of a scroll.
  const due = () => (waiting.size > 0 || fixed || (!!page && page.waits())) && !isScrolling();
  const lookSoon = () => { if (!frame && due()) frame = requestAnimationFrame(() => { frame = 0; if (due()) look(); }); };
  let later = 0;
  // Nothing comes in under a press, so one whose end never reaches the page would stop the updates. It
  // is over when any event says that no button, finger or key is down any more, when the page can't
  // hear its end, and after this long without a sign of it, well over the longest hold. A press that
  // ends so is lost: what comes of it later is refused.
  const LOST_MS = 10000;
  let heardAt = 0;
  // How many fingers the touch events last said are down; 0 in a browser that sends none.
  let fingers = 0;
  const release = () => {
    if (!down) return;
    spoil();
    if (finger) finger.up = true;
    fingers = 0;
    lift();
  };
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
  const LOOKS = new Set(["state", "said", "holding", "done"]);
  /** A button as it is now: which one, what it does, what it says, and whether it is armed. */
  function read(el, bare) {
    const data = {};
    for (const [k, v] of Object.entries(el.dataset)) if (!LOOKS.has(k)) data[k] = v;
    // What it says for now, or its `bare` own words.
    const own = el.querySelector(".uk-btn__label, .uk-option__label, .uk-session__title, .uk-palette__title") || el, label = (!bare && el.querySelector(".said")) || own;
    return { el, data, label: label.textContent.trim(), own: own.textContent.trim(), armed: !bare && page.armed(el), disabled: !!el.disabled, ...page.more(el) };
  }
  const sameAs = (a, b) => a.el === b.el && JSON.stringify([a.data, a.label, a.own, a.armed, a.disabled, a.card, a.text, a.target && [a.target.data, a.target.label, a.target.disabled]])
    === JSON.stringify([b.data, b.label, b.own, b.armed, b.disabled, b.card, b.text, b.target && [b.target.data, b.target.label, b.target.disabled]]);
  const isAction = (el) => !!el && el.matches(page.actions);
  const stop = (e) => { e.preventDefault(); e.stopImmediatePropagation(); };
  /** Ends a press: hands it on when it is still good, and otherwise says so. */
  function finish(p, on) {
    p.used = true;
    const good = !p.stale && p.was && !p.was.disabled && on === p.was.el && on.isConnected && sameAs(p.was, read(on));
    // What a press did is on the button pressed, where another press may follow at once.
    if (good) scope(() => page.perform(p.was));
    else moves(() => page.refused(p.was, on && isAction(on) ? read(on) : null, p.stale));
    return good;
  }

  /** A press the page lost sight of. It is kept, so that its click isn't taken for one without a press. */
  const spoil = () => { if (press && !press.used) press.stale = "lost"; };
  function begin(via, el, more) {
    heardAt = now();
    press = { via, was: el ? read(el) : null, used: false, at: now(), stale: tooSoon(el, via === "pointer" ? more : null), ...more };
    down = true;
  }
  window.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse") mouse = { x: e.clientX, y: e.clientY, since: now() };
    // A second finger's press would go unrecorded, and the kit would start its hold all the same.
    if (!e.isPrimary && isAction(buttonAt(e.target))) return stop(e);
    if (!e.isPrimary) return;
    chord = e.pointerType === "mouse" && e.button !== 0;
    if (e.button === 0) pointerDown(e, e.pointerType !== "mouse");
  }, true);
  function pointerDown(e, touch) {
    const el = buttonAt(document.elementFromPoint(e.clientX, e.clientY)) || buttonAt(e.target);
    begin("pointer", el, { x: e.clientX, y: e.clientY, touch });
    // The kit arms a button it holds as it goes down. Here a press counts when it is let go.
    if (isAction(el) && page.armsFirst(press.was)) e.stopImmediatePropagation();
  }
  // With another mouse button already down, the left one has mouse events of its own and no pointer
  // events: `chord` while that is so.
  let chord = false;
  window.addEventListener("mousedown", (e) => { if (chord && e.button === 0) pointerDown(e, false); }, true);
  window.addEventListener("mouseup", (e) => { if (chord && e.button === 0) pointerUp(e); }, true);
  window.addEventListener("pointerup", (e) => {
    if (e.pointerType === "mouse") mouse = { x: e.clientX, y: e.clientY, since: now() };
    if (!e.isPrimary) return;
    chord = false;
    if (e.button === 0 || down) pointerUp(e);
  }, true);
  function pointerUp(e) {
    if (!press || press.via !== "pointer") return;
    const p = press;
    p.dragged = Math.hypot(e.clientX - p.x, e.clientY - p.y) > NEAR;
    lift();
    // A button that was taken out or switched off under the press gets no click to answer.
    setTimeout(() => {
      if (p.used || p.dragged || (!p.stale && (!p.was || !isAction(p.was.el)))) return;
      if (p.stale || p.was.disabled || !p.was.el.isConnected || !sameAs(p.was, read(p.was.el))) finish(p, null);
    }, 350);
  }
  for (const ev of ["pointercancel", "lostpointercapture"]) window.addEventListener(ev, (e) => {
    // The capture also ends after a finger was lifted as it should.
    if (!down || !e.isPrimary || !press || press.via !== "pointer" || (ev === "lostpointercapture" && e.buttons)) return;
    // A finger that starts to scroll loses its pointer and stays on the glass: the press is over, and
    // the touch events say when the finger has gone.
    if (press.touch && fingers) spoil();
    else release();
  }, true);
  window.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse") return;
    if (!mouse || mouse.x !== e.clientX || mouse.y !== e.clientY) mouse = { x: e.clientX, y: e.clientY, since: now() };
    // Its button was let go where the page couldn't hear it.
    if (e.buttons) heardAt = now();
    else if (press && press.via === "pointer" && !press.touch) release();
    lookSoon();
  }, { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", () => { mouse = null; lookSoon(); });
  const touching = (e) => {
    const t = e.touches[0];
    fingers = e.touches.length;
    // What a finger is on can be taken out under it, and its end is then told to that node alone.
    if (e.type === "touchstart") for (const end of ["touchend", "touchcancel"]) e.target.addEventListener(end, touching, { once: true, passive: true });
    if (t) {
      mouse = null;
      down = true;
      heardAt = now();
      if (!finger || finger.up || finger.x !== t.clientX || finger.y !== t.clientY) finger = { x: t.clientX, y: t.clientY, since: now(), drags: e.type === "touchmove" };
    } else {
      if (finger) finger.up = true;
      lift();
    }
  };
  for (const ev of ["touchstart", "touchmove", "touchend", "touchcancel"]) window.addEventListener(ev, touching, { passive: true, capture: true });
  document.addEventListener("scroll", () => { if (now() - ownScroll > 100) scrolledAt = now(); lookSoon(); }, { passive: true, capture: true });
  document.addEventListener("focusin", () => { keyedAt = now(); }, true);
  for (const ev of ["blur", "pagehide"]) window.addEventListener(ev, release);
  document.addEventListener("visibilitychange", () => { if (document.hidden) release(); });

  window.addEventListener("click", (e) => {
    found();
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
    // One the browser says a pointer made, with no press on record, is no assistive technology's.
    finish(p || { was, stale: hushed() || (e.isTrusted && !!e.pointerType && "lost") }, on);
  }, true);

  const keyOf = (e) => (e.key === " " || e.key === "Enter" || /^[1-9]$/.test(e.key) ? e.key : null);
  window.addEventListener("keydown", (e) => {
    keyedAt = now();
    if (!e.target.matches || !e.target.matches("textarea, input")) found();
    const key = keyOf(e);
    const other = e.ctrlKey || e.metaKey || e.altKey;
    if (!key || (other && /[1-9]/.test(key))) return;
    const el = /[1-9]/.test(key) ? page.byNumber(e) : e.target.closest && e.target.closest("button, summary, a[href]");
    if (!el) return;
    // A held key is one press, with whatever other key beside it: its repeats would send what the first
    // only armed.
    if (isAction(el) && e.repeat) { heardAt = now(); return stop(e); }
    if (other) return;
    if (!isAction(el)) { if (!e.repeat) begin("key", el, { key, code: e.code }); return; }
    begin("key", el, { key, code: e.code });
    // An armed button the kit holds is held by key too.
    if (page.holds(press.was) && !press.stale) return;
    stop(e);
  }, true);
  window.addEventListener("keyup", (e) => {
    // With Shift let go or pressed meanwhile, the same key ends under another name.
    if (!press || press.via !== "key") return;
    if (press.key !== e.key && press.code !== e.code) return release();
    const p = press;
    lift();
    if (p.used || !p.was || !isAction(p.was.el) || page.holds(p.was)) return;
    stop(e);
    finish(p, /[1-9]/.test(p.key) || document.activeElement === p.was.el ? p.was.el : null);
  }, true);
  /** The press a kit's own event came from, once a hold is over: null when it isn't good any more. */
  function held(el) {
    const p = press && !press.used && press.was && press.was.el === el ? press : null;
    if (!p) return null;
    p.used = true;
    if (p.stale) return null;
    const is = read(el);
    return sameAs({ ...p.was, armed: false }, { ...is, armed: false }) && !is.disabled ? p.was : null;
  }

  const over = () => new Promise((ok) => { const see = () => (down ? setTimeout(see, 50) : ok()); see(); });
  /** Once no press is under way and the last was a moment ago: another may follow on the same spot. */
  const settled = () => new Promise((ok) => { const see = () => (down || now() - liftedAt < LIFT_MS ? setTimeout(see, 50) : ok()); see(); });

  return {
    write, own, moves, after, covers, release, controls, result, still, open, finished, arrived, steps, mark, wouldMove, aims, giveBackRoom, held, over, settled, read,
    get down() { return down; },
    /** How long a press has gone on, or 0. */
    get pressing() { return down && press ? now() - press.at : 0; },
    /** Whether a change waits for the hand to leave. */
    get waiting() { return waiting.size > 0; },
    /** Whether the person has just pressed something, so that what happens is their doing. */
    get acting() { return down || now() - Math.max(keyedAt, liftedAt) < 1000; },
    /** The last press, for what comes of it later. */
    get press() { return press; },
    /** Whether a press or a scroll is under way, which no update comes into. */
    get busy() { return down || isScrolling(); },
    /** Whether the person has scrolled the page down. */
    get scrolled() { return Math.abs(scrollY - lent) > 4 && scrollY > 4; },
    get holds() { return aims().some((x) => !x.rested); },
    /** The button a press in progress is on. */
    get pressed() { return down && press && press.was ? press.was.el : null; },
    stance,
    start(handlers) {
      page = handlers;
      onFree = handlers.free;
      setInterval(() => {
        if (now() - heardAt > LOST_MS) release();
        if (due()) look();
      }, 250);
    },
  };
})();
