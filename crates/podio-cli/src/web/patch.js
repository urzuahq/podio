"use strict";
// Brings the live page up to a newer server render without replacing it. What changes is the
// difference between two renders, never between a render and the page, so whatever the script, the
// kit or the person did to the page since stays: open sections, typed text, enabled buttons.
const podioPatch = (() => {
  const inert = document.implementation.createHTMLDocument("");
  // Each node of the last render applied, to the node it is on the page.
  const live = new WeakMap();
  let base = null;

  function pair(node, on) {
    live.set(node, on);
    for (let a = node.firstChild, b = on.firstChild; a && b; a = a.nextSibling, b = b.nextSibling) pair(a, b);
  }
  /** Reads the page as the server drew it: before any other script has changed it. */
  function start() {
    base = inert.importNode(document.body, true);
    pair(base, document.body);
  }
  function create(node) {
    const made = document.importNode(node, true);
    pair(node, made);
    return made;
  }

  const isEl = (n) => n.nodeType === Node.ELEMENT_NODE;
  /** A card's id carries its head or date, which a new version changes; its subject stays. */
  const subject = (id) => String(id || "").split("@")[0];
  function exactKey(e) {
    const d = e.dataset;
    if (d.for || d.id) return e.localName + " " + (d.for || d.id);
    // A button that would do something else is another button, never the same one relabelled.
    if (d.action) return "act " + [d.action, d.reply, d.gate, d.op, d.free, d.override, d.overrideRed, d.overrideUnmet, d.key].join(" ");
    if (d.pick) return "pick " + d.pick + " " + d.reply;
    if (d.key) return "key " + d.key;
    if (d.section) return "section " + d.section;
    if (e.id) return "#" + e.id;
    return d.field ? "field " + d.field : null;
  }
  const looseKey = (e) => { const k = exactKey(e); return k && !k.startsWith("act ") ? subject(k) : k; };
  const shape = (n) => (isEl(n) ? (exactKey(n) ? null : n.localName + "." + (n.classList[0] || "")) : "#" + n.nodeType);
  /** The unkeyed children that are the only ones of their shape on both sides are each other. */
  function lone(was, now) {
    const count = (l) => { const m = new Map(); for (const n of l) { const s = shape(n); if (s !== null) m.set(s, m.has(s) ? null : n); } return m; };
    const a = count(was), b = count(now), pairs = [];
    for (const [s, n] of b) if (n && a.get(s) && a.get(s).nodeName === n.nodeName) pairs.push([n, a.get(s)]);
    return pairs;
  }
  const whole = (n) => (isEl(n) ? (exactKey(n) ? null : n.outerHTML) : "#" + n.nodeValue);

  /** Which old child each new child is. */
  function match(was, now) {
    const of = new Map(), taken = new Set();
    // Most need no closer look, which writes each out as text: a whole list, for one.
    for (const [n, b] of lone(was, now)) { of.set(n, b); taken.add(b); }
    for (const key of [(n) => (isEl(n) ? exactKey(n) : null), (n) => (isEl(n) ? looseKey(n) : null), whole, shape]) {
      const free = new Map();
      for (const b of was) {
        const k = taken.has(b) ? null : key(b);
        if (k !== null) free.set(k, [...(free.get(k) || []), b]);
      }
      for (const n of now) {
        const k = of.has(n) ? null : key(n), b = k !== null && (free.get(k) || []).find((x) => x.nodeName === n.nodeName);
        if (!b) continue;
        free.set(k, free.get(k).filter((x) => x !== b));
        of.set(n, b);
        taken.add(b);
      }
    }
    return { of, gone: was.filter((b) => !taken.has(b)) };
  }

  // The kit draws some elements again from their contents when they connect, so they change whole.
  const REDRAWN = "uk-batch-approval, uk-notification-feed";
  const sameTime = (b, n) => b.localName === "time" && b.getAttribute("datetime") === n.getAttribute("datetime");
  const onlyText = (e) => e.childNodes.length === 1 && e.firstChild.nodeType === Node.TEXT_NODE;

  /** The steps that turn `b`'s part of the page into `n`. Changes nothing. */
  function diff(b, n, steps = []) {
    // The page keeps its own clock, so a time is only another time when its instant is.
    if (b.isEqualNode(n) || (isEl(b) && sameTime(b, n))) {
      steps.push({ do: "keep", b, n });
      return steps;
    }
    if (isEl(b) && b.matches(REDRAWN)) {
      steps.push({ do: "redraw", b, n, on: live.get(b) });
      return steps;
    }
    steps.push({ do: "pair", b, n });
    if (!isEl(b)) {
      steps.push({ do: "text", n, on: live.get(b), within: live.get(b.parentNode), alone: onlyText(b.parentNode) });
      return steps;
    }
    for (const name of new Set([...b.getAttributeNames(), ...n.getAttributeNames()])) {
      if (b.getAttribute(name) !== n.getAttribute(name)) steps.push({ do: "attr", on: live.get(b), name, was: b.getAttribute(name), now: n.getAttribute(name), b, n });
    }
    const was = [...b.childNodes], now = [...n.childNodes], { of, gone } = match(was, now);
    const fresh = new Set(now.filter((c) => !of.has(c))), moved = new Set();
    let last = -1;
    for (const c of now) {
      if (!of.has(c)) continue;
      const at = was.indexOf(of.get(c));
      if (at < last) moved.add(c);
      last = Math.max(last, at);
    }
    for (const [c, old] of of) diff(old, c, steps);
    if (gone.length || fresh.size || moved.size) steps.push({ do: "children", on: live.get(b), gone, now, fresh, moved, of });
    return steps;
  }

  /** The page nodes a step would take out, move or rewrite. */
  function touched(step) {
    if (step.do === "text") return { rewritten: [step.on.isConnected ? step.on : step.within] };
    if (step.do === "redraw") return { removed: [step.on] };
    if (step.do === "children") return { removed: [...step.gone, ...[...step.moved].map((c) => step.of.get(c))].map((c) => live.get(c)) };
    return {};
  }

  /** `node`, or what the page wrapped it in, as a child of `parent`; null when it is elsewhere. */
  function childOf(node, parent) {
    let at = node;
    while (at && at.parentNode !== parent) at = at.parentNode;
    return at;
  }
  function setAttr(on, name, was, now) {
    if (name === "class") {
      const old = new Set((was || "").split(/\s+/)), next = new Set((now || "").split(/\s+/));
      for (const c of old) if (c && !next.has(c)) on.classList.remove(c);
      for (const c of next) if (c && !old.has(c)) on.classList.add(c);
    } else if (now === null) on.removeAttribute(name);
    else on.setAttribute(name, now);
  }
  /** Takes a node out, with the hold button the page wrapped it in. */
  const wrapped = (node) => (node.parentElement && node.parentElement.localName === "uk-hold-button" ? node.parentElement : node);
  const detach = (node) => wrapped(node).remove();

  /** Whether the kit has a button say something else for a moment, such as "Copied". It keeps the
   * button's own words aside and puts the same ones back. */
  const kitSays = (within) => { const b = within.closest("button"); return !!b && ["copied", "failed"].includes(b.dataset.state); };
  /** Carries the steps out on the page; `made` gets every element that wasn't on it. */
  function carryOut(steps, made) {
    // Children are placed before their old parts are swapped into the new render, which moves them.
    for (const s of steps) {
      if (s.do === "pair") live.set(s.n, live.get(s.b));
      else if (s.do === "attr") setAttr(s.on, s.name, s.was, s.now);
      else if (s.do === "text") {
        if (s.within.contains(s.on)) s.on.data = s.n.data;
        // The script writes some texts itself, such as a time.
        else if (s.alone && !kitSays(s.within)) {
          const words = s.within.querySelector(":scope > :is(.uk-btn__label, .uk-option__label)") || s.within;
          words.textContent = s.n.data;
          live.set(s.n, words.firstChild);
        }
      } else if (s.do === "redraw") {
        const on = create(s.n);
        s.on.replaceWith(on);
        made.push(on);
      } else if (s.do === "children") {
        for (const b of s.gone) detach(live.get(b));
        const place = (node, after, i) => {
          if (after) return after.after(node);
          for (const c of s.now.slice(i + 1)) {
            const at = s.fresh.has(c) ? null : childOf(live.get(s.of.get(c)), s.on);
            if (at && at !== node) return at.before(node);
          }
          s.on.append(node);
        };
        let after = null;
        s.now.forEach((c, i) => {
          if (s.fresh.has(c)) {
            const node = create(c);
            place(node, after, i);
            if (isEl(node)) made.push(node);
            after = node;
            return;
          }
          const at = childOf(live.get(s.of.get(c)), s.on);
          if (at && s.moved.has(c)) place(at, after, i);
          after = at || after;
        });
      }
    }
  }
  function commit(steps, made) {
    carryOut(steps, made);
    for (const s of steps) {
      if (s.do === "keep") s.n.replaceWith(s.b);
      else if (s.do === "text" && !s.on.isConnected && kitSays(s.within)) s.on.data = s.n.data;
    }
  }

  /**
   * Applies a newer render's body. What `may` refuses keeps its old render, so the next call sees
   * the same difference again. `may` answers:
   * - `skip(b)`: whether the kit alone draws an element
   * - `unit(b)`: whether an element changes whole or not at all
   * - `change(b, n, steps)`: whether it may change now
   * - `add(n)`, `drop(b, node)`: whether a new element may come in, or an old one go
   * - `order(b, node)`: whether what places a row in its list may change now
   * - `settled(b)`: whether an element that has just come in or gone may stay so
   * Returns the elements it added, and whether anything was refused.
   */
  function apply(next, may) {
    const made = [];
    // The same render again: the base keeps its nodes, which know theirs on the page.
    if (base.isEqualNode(next)) return { made, held: false };
    let held = false;
    const hold = (n, b) => { held = true; if (n) n.replaceWith(b); };
    const unit = (b, n) => {
      const steps = diff(b, n);
      if (steps.length === 1 && steps[0].do === "keep") return commit(steps, made);
      if (!may.change(b, n, steps)) return hold(n, b);
      if (isEl(b) && b.matches(".uk-session") && !may.order(b, live.get(b))) {
        for (const s of steps.filter((x) => x.do === "attr" && x.b === b && ORDER.has(x.name))) {
          held = true;
          if (s.was === null) n.removeAttribute(s.name);
          else n.setAttribute(s.name, s.was);
          steps.splice(steps.indexOf(s), 1);
        }
      }
      commit(steps, made);
    };
    const drop = (b, keepIn, after) => {
      if (may.drop(b, live.get(b))) {
        const node = live.get(b), out = node.parentNode && wrapped(node), parent = out && out.parentNode, next = out && out.nextSibling;
        detach(node);
        if (!parent || may.settled(b)) return;
        parent.insertBefore(out, next);
      }
      held = true;
      if (after) after.after(b);
      else keepIn.prepend(b);
    };
    // The kit moves rows between sections and makes and drops sections itself, so a list is only
    // its rows.
    const rows = (b, n) => {
      live.set(n, live.get(b));
      const list = live.get(b);
      const { of, gone } = match([...b.querySelectorAll(".uk-session")], [...n.querySelectorAll(".uk-session")]);
      for (const r of [...n.querySelectorAll(".uk-session")]) {
        if (of.has(r)) { unit(of.get(r), r); continue; }
        if (!may.add(r)) { held = true; r.remove(); continue; }
        const from = r.closest(".uk-section"), name = from ? from.dataset.section : "";
        let into = list.querySelector(`:scope > .uk-section[data-section="${CSS.escape(name)}"]`);
        if (!into && from) {
          into = document.importNode(from, true);
          for (const x of into.querySelectorAll(".uk-session")) x.remove();
          list.prepend(into);
        }
        const node = create(r);
        ((into && into.querySelector(".uk-section__rows")) || list).prepend(node);
        made.push(node);
      }
      for (const r of gone) drop(r, n, null);
    };
    const walk = (b, n) => {
      if (b.isEqualNode(n)) return n.replaceWith(b);
      if (b.matches("#inbox")) return rows(b, n);
      if (may.skip(b)) return n.replaceWith(b);
      if (may.unit(b)) return unit(b, n);
      const on = live.get(b);
      live.set(n, on);
      for (const name of new Set([...b.getAttributeNames(), ...n.getAttributeNames()])) {
        if (b.getAttribute(name) !== n.getAttribute(name)) setAttr(on, name, b.getAttribute(name), n.getAttribute(name));
      }
      const was = [...b.childNodes], { of, gone } = match(was, [...n.childNodes]);
      let after = null;
      for (const c of [...n.childNodes]) {
        const old = of.get(c);
        if (old) {
          const at = childOf(live.get(old), on);
          if (isEl(c)) walk(old, c);
          else unit(old, c);
          after = at && at.isConnected ? at : childOf(live.get(c), on) || after;
          continue;
        }
        if (isEl(c) && !may.add(c)) { held = true; c.remove(); continue; }
        const node = create(c);
        if (after) after.after(node);
        else on.prepend(node);
        if (!may.settled(c)) { node.remove(); held = true; c.remove(); continue; }
        if (isEl(node)) made.push(node);
        after = node;
      }
      for (const old of gone) {
        const before = was.slice(0, was.indexOf(old)).reverse().map((x) => [...of].find(([, o]) => o === x)).find(Boolean);
        const near = before && [before[0], before[1]].find((x) => x.parentNode === n);
        drop(old, n, near || null);
      }
    };
    walk(base, next);
    base = next;
    return { made, held };
  }
  const ORDER = new Set(["data-state", "data-since", "data-pinned"]);

  return { start, diff, touched, carryOut, apply, subject, nodeOf: (b) => live.get(b), get base() { return base; } };
})();
podioPatch.start();
