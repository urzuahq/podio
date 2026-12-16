// src/core/dom.ts
function define(name, ctor) {
  if (typeof customElements === "undefined") return;
  if (!customElements.get(name)) customElements.define(name, ctor);
}
function prefersReducedMotion() {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}
var uid = 0;
function nextId(prefix) {
  uid += 1;
  return `${prefix}-${uid}`;
}
function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === "class") node.className = value;
    else node.setAttribute(key, value);
  }
  node.append(...children);
  return node;
}
function isTyping(event) {
  const target = event.target;
  if (!target) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    const type = target.type;
    return !["checkbox", "radio", "button", "submit", "range"].includes(type);
  }
  return false;
}
function whenParsed(fn) {
  if (typeof document !== "undefined" && document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", fn, { once: true });
  } else {
    fn();
  }
}

// src/states.ts
var STATES = [
  {
    id: "failed",
    label: "Failed",
    precedence: 1,
    section: "needs",
    tone: "error",
    glyph: "triangle",
    motion: "none"
  },
  {
    id: "needs-approval",
    label: "Needs approval",
    precedence: 2,
    section: "needs",
    tone: "needs",
    glyph: "shield",
    motion: "arrival"
  },
  {
    id: "needs-answer",
    label: "Needs answer",
    precedence: 3,
    section: "needs",
    tone: "needs",
    glyph: "bubble",
    motion: "arrival"
  },
  {
    id: "ready",
    label: "Ready for review",
    precedence: 4,
    section: "review",
    tone: "done",
    glyph: "check-circle",
    motion: "none"
  },
  {
    id: "unverified",
    label: "Unverified",
    precedence: 5,
    section: "review",
    tone: "needs",
    glyph: "dashed-ring",
    motion: "none"
  },
  {
    id: "working",
    label: "Working",
    precedence: 6,
    section: "working",
    tone: "working",
    glyph: "arc",
    motion: "spin"
  },
  {
    id: "starting",
    label: "Starting",
    precedence: 7,
    section: "working",
    tone: "working",
    glyph: "dotted-ring",
    motion: "breathe"
  },
  {
    id: "sleeping",
    label: "Sleeping",
    precedence: 8,
    section: "working",
    tone: "muted",
    glyph: "asterisk",
    motion: "none"
  },
  {
    id: "landing",
    label: "Landing",
    precedence: 9,
    section: "working",
    tone: "merged",
    glyph: "merge-outline",
    motion: "none"
  },
  {
    id: "merged",
    label: "Merged",
    precedence: 10,
    section: "completed",
    tone: "merged",
    glyph: "merge",
    motion: "none"
  },
  {
    id: "done",
    label: "Done",
    precedence: 11,
    section: "completed",
    tone: "muted",
    glyph: "check",
    motion: "none"
  },
  {
    id: "stopped",
    label: "Stopped",
    precedence: 12,
    section: "completed",
    tone: "muted",
    glyph: "square",
    motion: "none"
  },
  {
    id: "idle",
    label: "Idle",
    precedence: 13,
    section: "more",
    tone: "idle",
    glyph: "ring",
    motion: "none"
  },
  {
    id: "offline",
    label: "Offline",
    precedence: 14,
    section: "more",
    tone: "idle",
    glyph: "slashed-ring",
    motion: "none"
  }
];
var SECTIONS = [
  { id: "pinned", label: "Pinned" },
  { id: "needs", label: "Needs you" },
  { id: "review", label: "Ready for review" },
  { id: "working", label: "Working" },
  { id: "completed", label: "Completed" },
  { id: "more", label: "More" }
];
var byId = new Map(STATES.map((s) => [s.id, s]));
function isStateId(value) {
  return typeof value === "string" && byId.has(value);
}
function stateInfo(id) {
  return byId.get(id ?? "") ?? byId.get("idle");
}
function loudestState(ids) {
  let best = null;
  for (const id of ids) {
    const s = byId.get(id);
    if (s && (!best || s.precedence < best.precedence)) best = s;
  }
  return best?.id ?? null;
}

// src/components/session-list/group.ts
var OLDEST_FIRST = /* @__PURE__ */ new Set(["needs", "review"]);
function sectionOf(session) {
  return session.pinned ? "pinned" : stateInfo(session.state).section;
}
function groupSessions(sessions) {
  const buckets = /* @__PURE__ */ new Map();
  for (const s of sessions) {
    const id = sectionOf(s);
    buckets.set(id, [...buckets.get(id) ?? [], s]);
  }
  return SECTIONS.flatMap((section) => {
    const items = buckets.get(section.id);
    if (!items?.length) return [];
    const sorted = OLDEST_FIRST.has(section.id) ? [...items].sort(
      (a, b) => (a.since ?? Infinity) - (b.since ?? Infinity) || stateInfo(a.state).precedence - stateInfo(b.state).precedence
    ) : items;
    return [{ id: section.id, label: section.label, items: sorted }];
  });
}
function countSessions(sessions) {
  const counts = {
    needs: 0,
    review: 0,
    working: 0,
    completed: 0,
    total: sessions.length
  };
  for (const s of sessions) {
    const section = stateInfo(s.state).section;
    if (section === "needs") counts.needs += 1;
    else if (section === "review") counts.review += 1;
    else if (section === "working") counts.working += 1;
    else if (section === "completed") counts.completed += 1;
  }
  return counts;
}

// src/components/ambient-strip/ambient-strip.ts
var PEEK_DELAY = 400;
function ambientSummary(sessions) {
  const c = countSessions(sessions.map((s) => ({ ...s, since: null })));
  const parts = [];
  if (c.needs) parts.push(`${c.needs} need${c.needs === 1 ? "s" : ""} you`);
  if (c.review) parts.push(`${c.review} to review`);
  if (c.working) parts.push(`${c.working} working`);
  if (!parts.length) parts.push(c.total ? `${c.total} idle` : "No sessions");
  return parts.join(" \xB7 ");
}
function allWorking(sessions) {
  return sessions.length > 0 && sessions.every((s) => stateInfo(s.state).section === "working");
}
var AmbientStrip = class extends HTMLElement {
  static observedAttributes = ["sessions"];
  peekTimer = null;
  peek = el("ul", { class: "uk-ambient__peek", hidden: "" });
  connectedCallback() {
    this.classList.add("uk-ambient");
    if (this.hasAttribute("edge")) this.classList.add("uk-ambient--edge");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    if (!this.getAttribute("role")) this.setAttribute("role", "status");
    this.renderStrip();
    this.addEventListener("pointerenter", this.schedulePeek);
    this.addEventListener("pointerleave", this.hidePeek);
    this.addEventListener("focusin", this.schedulePeek);
    this.addEventListener("focusout", this.onFocusOut);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("click", this.onClick);
  }
  disconnectedCallback() {
    this.hidePeek();
    this.removeEventListener("pointerenter", this.schedulePeek);
    this.removeEventListener("pointerleave", this.hidePeek);
    this.removeEventListener("focusin", this.schedulePeek);
    this.removeEventListener("focusout", this.onFocusOut);
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("click", this.onClick);
  }
  attributeChangedCallback() {
    if (this.isConnected) this.renderStrip();
  }
  get sessions() {
    try {
      const parsed = JSON.parse(this.getAttribute("sessions") ?? "[]");
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }
  set sessions(value) {
    this.setAttribute("sessions", JSON.stringify(value));
  }
  get peekOpen() {
    return !this.peek.hidden;
  }
  renderStrip() {
    const sessions = [...this.sessions].sort(
      (a, b) => stateInfo(a.state).precedence - stateInfo(b.state).precedence
    );
    const summary = ambientSummary(sessions);
    const needs = sessions.filter(
      (s) => stateInfo(s.state).section === "needs"
    ).length;
    const parts = [];
    if (allWorking(sessions)) {
      parts.push(
        el("span", { class: "uk-ambient__bar", "aria-hidden": "true" })
      );
    } else {
      parts.push(
        el(
          "span",
          { class: "uk-ambient__dots", "aria-hidden": "true" },
          ...sessions.slice(0, 12).map(
            (s) => el("span", {
              class: "uk-glyph",
              "data-state": stateInfo(s.state).id,
              title: `${s.title}: ${stateInfo(s.state).label}`
            })
          )
        )
      );
      if (needs)
        parts.push(
          el(
            "span",
            { class: "uk-ambient__count", "aria-hidden": "true" },
            String(needs)
          )
        );
    }
    parts.push(
      el(
        "span",
        {
          class: this.hasAttribute("compact") ? "uk-sr-only" : "uk-ambient__summary"
        },
        summary
      )
    );
    this.peek.replaceChildren(
      ...sessions.map(
        (s) => el(
          "li",
          { "data-id": s.id },
          el("span", {}, s.title),
          el(
            "span",
            { class: "uk-state", "data-tone": stateInfo(s.state).tone },
            el("span", {
              class: "uk-glyph",
              "data-state": stateInfo(s.state).id,
              "aria-hidden": "true"
            }),
            el("span", { class: "uk-state__label" }, stateInfo(s.state).label)
          )
        )
      )
    );
    this.dataset.allWorking = String(allWorking(sessions));
    this.replaceChildren(...parts, this.peek);
  }
  schedulePeek = () => {
    if (this.peekTimer || this.peekOpen) return;
    this.peekTimer = setTimeout(() => {
      this.peekTimer = null;
      this.peek.hidden = false;
    }, PEEK_DELAY);
  };
  hidePeek = () => {
    if (this.peekTimer) clearTimeout(this.peekTimer);
    this.peekTimer = null;
    this.peek.hidden = true;
  };
  onFocusOut = (event) => {
    if (event.relatedTarget instanceof Node && this.contains(event.relatedTarget))
      return;
    this.hidePeek();
  };
  onKeyDown = (event) => {
    if (event.key === "Escape" && this.peekOpen) {
      event.preventDefault();
      this.hidePeek();
    }
  };
  onClick = (event) => {
    const row = event.target.closest(
      ".uk-ambient__peek li[data-id]"
    );
    if (row?.dataset.id) {
      this.dispatchEvent(
        new CustomEvent("uk-open", {
          bubbles: true,
          detail: { id: row.dataset.id }
        })
      );
    }
  };
};
define("uk-ambient-strip", AmbientStrip);

// src/core/keys.ts
function isApple() {
  if (typeof navigator === "undefined") return false;
  return /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
}
var KEY_ALIASES = {
  esc: "escape",
  return: "enter",
  up: "arrowup",
  down: "arrowdown",
  left: "arrowleft",
  right: "arrowright",
  space: " ",
  del: "backspace"
};
function parseCombo(combo) {
  const parts = combo.toLowerCase().split("+");
  const raw = parts.pop() ?? "";
  const key = KEY_ALIASES[raw] ?? (raw === "" ? "+" : raw);
  return {
    key,
    mod: parts.includes("mod"),
    ctrl: parts.includes("ctrl"),
    shift: parts.includes("shift"),
    alt: parts.includes("alt")
  };
}
function eventKey(event) {
  if (/^Digit\d$/.test(event.code)) return event.code.slice(5);
  if (/^Key[A-Z]$/.test(event.code)) return event.code.slice(3).toLowerCase();
  if (event.code === "Slash") return "/";
  return event.key.toLowerCase();
}
function matches(event, combo, apple = isApple()) {
  const c = typeof combo === "string" ? parseCombo(combo) : combo;
  const wantMeta = apple ? c.mod : false;
  const wantCtrl = apple ? c.ctrl : c.mod || c.ctrl;
  const wantAlt = c.alt || !apple && c.mod && c.ctrl;
  if (event.metaKey !== wantMeta) return false;
  if (event.ctrlKey !== wantCtrl) return false;
  if (event.altKey !== wantAlt) return false;
  const key = eventKey(event);
  if (c.key === "?") return key === "?" || event.shiftKey && key === "/";
  if (event.shiftKey !== c.shift) return false;
  return key === c.key;
}
var GLYPHS = {
  escape: "Esc",
  enter: "\u21B5",
  arrowup: "\u2191",
  arrowdown: "\u2193",
  arrowleft: "\u2190",
  arrowright: "\u2192",
  " ": "Space",
  backspace: "\u232B",
  tab: "Tab"
};
function comboLabel(combo, apple = isApple()) {
  const c = parseCombo(combo);
  const key = GLYPHS[c.key] ?? c.key.toUpperCase();
  if (apple) {
    return `${c.ctrl ? "\u2303" : ""}${c.alt ? "\u2325" : ""}${c.shift ? "\u21E7" : ""}${c.mod ? "\u2318" : ""}${key}`;
  }
  const mods = [
    c.mod || c.ctrl ? "Ctrl" : "",
    c.alt || c.mod && c.ctrl ? "Alt" : "",
    c.shift ? "Shift" : ""
  ].filter(Boolean);
  return [...mods, key].join("+");
}
var KEYMAP = [
  { id: "next", combos: ["j", "arrowdown"], label: "Next item", group: "Move" },
  {
    id: "prev",
    combos: ["k", "arrowup"],
    label: "Previous item",
    group: "Move"
  },
  {
    id: "jump-row",
    combos: ["mod+1"],
    label: "Jump to row 1\u20139 (hold the modifier for hints)",
    group: "Move"
  },
  { id: "pick", combos: ["1"], label: "Pick option 1\u20139", group: "Answer" },
  {
    id: "confirm",
    combos: ["enter"],
    label: "Confirm or open",
    group: "Answer"
  },
  { id: "peek", combos: ["space"], label: "Peek inline", group: "Answer" },
  {
    id: "escape",
    combos: ["escape"],
    label: "Undo, then close peek, then clear selection",
    group: "Answer"
  },
  { id: "clear", combos: ["e"], label: "Clear the card", group: "Act" },
  {
    id: "remove",
    combos: ["backspace"],
    label: "Remove (press twice)",
    group: "Act"
  },
  { id: "merge", combos: ["mod+shift+m"], label: "Merge", group: "Act" },
  { id: "archive", combos: ["mod+shift+a"], label: "Archive", group: "Act" },
  {
    id: "latest-needs",
    combos: ["mod+shift+u"],
    label: "Jump to the latest needs-you",
    group: "Jump"
  },
  {
    id: "to-back",
    combos: ["ctrl+mod+u"],
    label: "Send to the back of the queue",
    group: "Jump"
  },
  { id: "palette", combos: ["mod+k"], label: "Command palette", group: "Find" },
  {
    id: "shortcuts",
    combos: ["mod+/"],
    label: "Shortcut sheet",
    group: "Find"
  }
];
function bindingFor(event, apple = isApple()) {
  for (const binding of KEYMAP) {
    if (binding.id === "jump-row" || binding.id === "pick") continue;
    if (binding.combos.some((c) => matches(event, c, apple))) return binding;
  }
  return null;
}
function digitOf(event, withMod = false, apple = isApple()) {
  const m = /^Digit([1-9])$/.exec(event.code) ?? /^([1-9])$/.exec(event.key);
  if (!m?.[1]) return null;
  const mod = apple ? event.metaKey : event.ctrlKey;
  if (withMod !== mod || event.altKey || event.shiftKey) return null;
  if (!withMod && (event.metaKey || event.ctrlKey)) return null;
  return Number(m[1]);
}
var escapeLayers = [];
function pushEscape(layer) {
  escapeLayers.push(layer);
  return () => {
    const i = escapeLayers.lastIndexOf(layer);
    if (i >= 0) escapeLayers.splice(i, 1);
  };
}
function handleEscape() {
  for (let i = escapeLayers.length - 1; i >= 0; i -= 1) {
    const layer = escapeLayers[i];
    if (layer && layer() !== false) return true;
  }
  return false;
}

// src/components/policy/pattern.ts
function commandPattern(command) {
  const tokens = command.trim().split(/\s+/).filter(Boolean);
  if (tokens.length <= 1) return tokens[0] ?? "";
  const keep = tokens[1]?.startsWith("-") ? 1 : 2;
  const head = tokens.slice(0, keep).join(" ");
  return tokens.length > keep ? `${head} *` : head;
}
function escape(text) {
  return text.replace(/[.+?^${}()|[\]\\]/g, "\\$&");
}
function matchesPattern(pattern, command) {
  const re = new RegExp(
    `^${pattern.trim().split("*").map(escape).join(".*")}$`
  );
  return re.test(command.trim());
}
function readPolicy(root) {
  const rule = { pattern: "", scope: "agent", expires: "never" };
  for (const field of root.querySelectorAll("input[name], select[name]")) {
    if (field instanceof HTMLInputElement && (field.type === "radio" || field.type === "checkbox") && !field.checked) {
      continue;
    }
    rule[field.name] = field.value;
  }
  return rule;
}
function describeMatches(pattern, samples) {
  if (!pattern.trim()) return "Enter a pattern. An empty rule allows nothing.";
  if (pattern.trim() === "*") return "Matches every command this agent runs.";
  const hits = samples.filter((s) => matchesPattern(pattern, s));
  if (samples.length === 0) return "";
  if (hits.length === 0)
    return `Matches none of the ${samples.length} recent commands.`;
  return `Also matches ${hits.length} of ${samples.length} recent commands: ${hits.slice(0, 3).join(", ")}${hits.length > 3 ? ", \u2026" : ""}`;
}

// src/components/approval-card/approval-card.ts
var LOCK_MS = 500;
var KEYS = {
  deny: "n",
  "allow-once": "enter",
  "always-allow": "mod+enter"
};
var PAST = {
  deny: "Denied",
  "allow-once": "Allowed once",
  "always-allow": "Always allowed",
  bypass: "Bypassed"
};
function clock(at) {
  return at.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false
  });
}
var ApprovalCard = class extends HTMLElement {
  lockTimer = null;
  popEscape = null;
  submitted = el("p", {
    class: "uk-approval__submitted",
    hidden: "",
    role: "status"
  });
  connectedCallback() {
    this.classList.add("uk-approval");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    if (!this.getAttribute("role")) this.setAttribute("role", "group");
    if (!this.contains(this.submitted)) this.append(this.submitted);
    if (!this.hasAttribute("data-decided")) {
      this.dataset.locked = "";
      this.lockTimer = setTimeout(() => delete this.dataset.locked, LOCK_MS);
    }
    this.preparePolicy();
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("uk-hold", this.onHold);
    this.addEventListener("input", this.onPolicyInput);
  }
  disconnectedCallback() {
    if (this.lockTimer) clearTimeout(this.lockTimer);
    this.closePolicy();
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("uk-hold", this.onHold);
    this.removeEventListener("input", this.onPolicyInput);
  }
  get policy() {
    return this.querySelector(".uk-policy");
  }
  get policyOpen() {
    return this.hasAttribute("data-policy-open");
  }
  preparePolicy() {
    const policy = this.policy;
    if (!policy) return;
    const pattern = policy.querySelector(
      'input[name="pattern"]'
    );
    const command = this.querySelector(".uk-code")?.textContent ?? "";
    if (pattern && !pattern.value) pattern.value = commandPattern(command);
    this.updateMatches();
  }
  updateMatches() {
    const policy = this.policy;
    const out = policy?.querySelector(".uk-policy__matches");
    if (!policy || !out) return;
    let samples = [];
    try {
      const parsed = JSON.parse(policy.dataset.samples ?? "[]");
      if (Array.isArray(parsed)) samples = parsed.map(String);
    } catch {
      samples = [];
    }
    out.textContent = describeMatches(readPolicy(policy).pattern, samples);
  }
  openPolicy() {
    const policy = this.policy;
    if (!policy) return;
    policy.hidden = false;
    this.dataset.policyOpen = "";
    policy.querySelector('input[name="pattern"]')?.focus();
    this.popEscape = pushEscape(() => {
      this.closePolicy();
      this.focus();
      return true;
    });
  }
  closePolicy() {
    this.popEscape?.();
    this.popEscape = null;
    if (!this.policyOpen) return;
    delete this.dataset.policyOpen;
    const policy = this.policy;
    if (policy) policy.hidden = true;
  }
  get locked() {
    return this.hasAttribute("data-locked");
  }
  /** Records a decision. Returns false while locked, already decided, or unsupported. */
  decide(decision, via = "click") {
    if (this.locked || this.hasAttribute("data-decided")) return false;
    const button = this.querySelector(
      `[data-decision="${decision}"]`
    );
    if (!button || button.disabled) return false;
    if (via !== "hold" && button.closest("uk-hold-button")) return false;
    const policy = this.policy;
    if (decision === "always-allow" && policy && !this.policyOpen) {
      this.openPolicy();
      return false;
    }
    const detail = {
      decision,
      by: this.getAttribute("by") ?? "you",
      at: /* @__PURE__ */ new Date(),
      via
    };
    if (decision === "always-allow" && policy) {
      detail.policy = readPolicy(policy);
      if (!detail.policy.pattern.trim()) return false;
    }
    const go = this.dispatchEvent(
      new CustomEvent("uk-decision", {
        bubbles: true,
        cancelable: true,
        detail
      })
    );
    if (!go) return false;
    this.closePolicy();
    this.dataset.decided = decision;
    this.submitted.hidden = false;
    const rule = detail.policy ? ` \xB7 rule ${detail.policy.pattern}` : "";
    this.submitted.textContent = `Submitted \xB7 ${PAST[decision]} by ${detail.by}, ${clock(detail.at)}${rule}`;
    return true;
  }
  onClick = (event) => {
    const button = event.target.closest(
      "[data-decision]"
    );
    if (button?.dataset.decision)
      this.decide(button.dataset.decision);
  };
  onHold = (event) => {
    const button = event.target.querySelector(
      "[data-decision]"
    );
    if (button?.dataset.decision)
      this.decide(button.dataset.decision, "hold");
  };
  onPolicyInput = (event) => {
    if (event.target.closest(".uk-policy")) this.updateMatches();
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    const typing = isTyping(event);
    if (event.target.closest("button") && event.key === "Enter")
      return;
    for (const [decision, combo] of Object.entries(KEYS)) {
      if (typing && !combo?.includes("mod")) continue;
      if (combo && matches(event, combo)) {
        event.preventDefault();
        this.decide(decision, "key");
        return;
      }
    }
  };
};
define("uk-approval-card", ApprovalCard);

// src/components/attention/attention.ts
var TITLE_COUNT = /^\(\d+\)\s/;
function titleWithCount(title, count) {
  const bare = title.replace(TITLE_COUNT, "");
  return count > 0 ? `(${count}) ${bare}` : bare;
}
var flashTimers = /* @__PURE__ */ new WeakMap();
function flash(target, attribute = "data-attention-flash", ms = 600) {
  if (prefersReducedMotion()) return;
  const prev = flashTimers.get(target);
  if (prev) clearTimeout(prev);
  target.removeAttribute(attribute);
  void target.offsetWidth;
  target.setAttribute(attribute, "");
  flashTimers.set(
    target,
    setTimeout(() => target.removeAttribute(attribute), ms)
  );
}
var AttentionBadge = class extends HTMLElement {
  static observedAttributes = ["count", "combo", "label"];
  button = el("button", { class: "uk-attn", type: "button" });
  shown = -1;
  connectedCallback() {
    if (!this.contains(this.button)) {
      this.replaceChildren(this.button);
      this.button.addEventListener("click", this.onClick);
    }
    this.renderBadge();
  }
  disconnectedCallback() {
    if (this.hasAttribute("tab-title"))
      document.title = titleWithCount(document.title, 0);
  }
  attributeChangedCallback() {
    if (this.isConnected) this.renderBadge();
  }
  get count() {
    const n = Number(this.getAttribute("count"));
    return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
  }
  set count(value) {
    this.setAttribute("count", String(value));
  }
  renderBadge() {
    const n = this.count;
    const label = this.getAttribute("label") ?? "need you";
    const combo = this.getAttribute("combo") ?? "mod+shift+u";
    this.button.dataset.count = String(n);
    if (n === 0) {
      this.button.replaceChildren("All clear");
      this.button.setAttribute("aria-label", "Nothing needs you");
    } else {
      this.button.replaceChildren(
        el("span", { "aria-hidden": "true" }, "\u2190"),
        el("span", { class: "uk-attn__count" }, String(n)),
        ` ${label}`,
        el("kbd", { class: "uk-kbd" }, comboLabel(combo))
      );
      this.button.setAttribute(
        "aria-label",
        `${n} ${label}. Jump to the latest`
      );
    }
    if (this.hasAttribute("tab-title"))
      document.title = titleWithCount(document.title, n);
    if (this.shown >= 0 && n > this.shown) flash(this.button, "data-flash");
    this.shown = n;
  }
  onClick = () => {
    if (this.count > 0)
      this.dispatchEvent(new CustomEvent("uk-latest-needs", { bubbles: true }));
  };
};
define("uk-attention-badge", AttentionBadge);

// src/components/audit-trail/audit-trail.ts
var AUDIT_LABEL = {
  deny: "Denied",
  "allow-once": "Allowed once",
  "always-allow": "Always allowed",
  bypass: "Bypassed",
  "batch-allow": "Allowed batch",
  expired: "Expired"
};
var AUDIT_TONE = {
  deny: "muted",
  "allow-once": "done",
  "always-allow": "merged",
  bypass: "error",
  "batch-allow": "done",
  expired: "muted"
};
function clock2(at) {
  return at.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false
  });
}
function auditRow(entry) {
  const label = entry.count && entry.count > 1 ? `${AUDIT_LABEL[entry.decision]} \xD7${entry.count}` : AUDIT_LABEL[entry.decision];
  const via = el("span", { class: "uk-audit__via" });
  if (entry.via && /[\s*]/.test(entry.via)) {
    via.append("by rule ", el("code", {}, entry.via));
  } else if (entry.via) {
    via.append(`via ${entry.via}`);
  }
  if (entry.agent) via.append(`${entry.via ? " \xB7 " : ""}${entry.agent}`);
  return el(
    "li",
    { class: "uk-audit__row", "data-decision": entry.decision },
    el(
      "time",
      { class: "uk-audit__time", datetime: entry.at.toISOString() },
      clock2(entry.at)
    ),
    el("span", { class: "uk-audit__who" }, entry.by),
    el(
      "span",
      { class: "uk-chip", "data-tone": AUDIT_TONE[entry.decision] },
      label
    ),
    el("span", { class: "uk-audit__what", title: entry.what }, entry.what),
    via
  );
}

// src/components/batch-approval/batch-approval.ts
function clock3(at) {
  return at.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false
  });
}
var BatchApproval = class extends HTMLElement {
  popEscape = null;
  submitted = el("p", {
    class: "uk-batch__submitted",
    hidden: "",
    role: "status"
  });
  connectedCallback() {
    this.classList.add("uk-batch");
    if (!this.getAttribute("role")) this.setAttribute("role", "group");
    if (!this.contains(this.submitted)) this.append(this.submitted);
    this.sync();
    this.addEventListener("change", this.sync);
    this.addEventListener("uk-hold", this.onHold);
    this.addEventListener("click", this.onClick);
    this.addEventListener("focusin", this.onFocusIn);
    this.addEventListener("focusout", this.onFocusOut);
  }
  disconnectedCallback() {
    this.popEscape?.();
    this.popEscape = null;
    this.removeEventListener("change", this.sync);
    this.removeEventListener("uk-hold", this.onHold);
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("focusin", this.onFocusIn);
    this.removeEventListener("focusout", this.onFocusOut);
  }
  get pattern() {
    return this.getAttribute("pattern") ?? "";
  }
  get checked() {
    return [
      ...this.querySelectorAll(
        '.uk-batch__item input[type="checkbox"]'
      )
    ].filter((i) => i.checked);
  }
  get ids() {
    return this.checked.map(
      (i) => i.closest(".uk-batch__item")?.dataset.id ?? i.value
    );
  }
  sync = () => {
    const n = this.checked.length;
    for (const node of this.querySelectorAll("[data-count]"))
      node.textContent = String(n);
    const hold = this.querySelector("uk-hold-button");
    const button = hold?.querySelector("button");
    if (button) button.disabled = n === 0;
  };
  onHold = (event) => {
    event.stopPropagation();
    const ids = this.ids;
    if (ids.length === 0) return;
    const detail = {
      pattern: this.pattern,
      ids,
      by: this.getAttribute("by") ?? "you",
      at: /* @__PURE__ */ new Date()
    };
    const go = this.dispatchEvent(
      new CustomEvent("uk-batch", {
        bubbles: true,
        cancelable: true,
        detail
      })
    );
    if (!go) {
      this.querySelector("uk-hold-button")?.reset();
      return;
    }
    this.popEscape?.();
    this.popEscape = null;
    this.dataset.decided = "";
    this.submitted.hidden = false;
    this.submitted.textContent = `Submitted \xB7 Allowed ${ids.length} matching ${detail.pattern} by ${detail.by}, ${clock3(detail.at)}`;
  };
  dismiss() {
    this.dispatchEvent(new CustomEvent("uk-batch-dismiss", { bubbles: true }));
  }
  onClick = (event) => {
    if (event.target.closest("[data-dismiss]")) this.dismiss();
  };
  onFocusIn = () => {
    if (this.popEscape || this.hasAttribute("data-decided")) return;
    this.popEscape = pushEscape(() => {
      this.dismiss();
      return true;
    });
  };
  onFocusOut = (event) => {
    if (event.relatedTarget instanceof Node && this.contains(event.relatedTarget))
      return;
    this.popEscape?.();
    this.popEscape = null;
  };
};
define("uk-batch-approval", BatchApproval);

// src/components/command-palette/query.ts
var FILTER_LABEL = {
  s: "State",
  a: "Agent",
  m: "Machine",
  pr: "PR"
};
function parseQuery(input) {
  const q = { s: [], a: [], m: [], pr: [], text: [] };
  for (const raw of input.trim().toLowerCase().split(/\s+/)) {
    if (!raw) continue;
    const filter = /^([sam]):(.+)$/.exec(raw);
    if (filter?.[1] && filter[2]) {
      q[filter[1]].push(filter[2]);
    } else if (/^#\d+$/.test(raw)) {
      q.pr.push(raw.slice(1));
    } else {
      q.text.push(raw);
    }
  }
  return q;
}
function stateMatches(state, want) {
  if (!state) return false;
  const info = stateInfo(state);
  return state.startsWith(want) || info.section === want || info.tone === want;
}
function matchesQuery(item, q) {
  const any = (wants, test) => wants.length === 0 || wants.some(test);
  const text = item.text.toLowerCase();
  return any(q.s, (w) => stateMatches(item.state, w)) && any(q.a, (w) => (item.agent ?? "").toLowerCase().includes(w)) && any(q.m, (w) => (item.machine ?? "").toLowerCase().includes(w)) && any(q.pr, (w) => (item.pr ?? "").startsWith(w)) && q.text.every((w) => text.includes(w));
}
function hasFilters(q) {
  return q.s.length + q.a.length + q.m.length + q.pr.length > 0;
}

// src/components/command-palette/command-palette.ts
function itemData(item) {
  return {
    text: `${item.textContent ?? ""} ${item.dataset.keywords ?? ""}`,
    state: item.dataset.state,
    agent: item.dataset.agent,
    machine: item.dataset.machine,
    pr: item.dataset.pr
  };
}
var CommandPalette = class extends HTMLElement {
  filters = el("div", {
    class: "uk-palette__filters",
    "aria-live": "polite"
  });
  connectedCallback() {
    const { dialog, input, list } = this;
    if (!dialog || !input || !list) return;
    if (!list.id) list.id = nextId("uk-palette-list");
    list.setAttribute("role", "listbox");
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-controls", list.id);
    input.setAttribute("aria-expanded", "true");
    input.setAttribute("autocomplete", "off");
    if (!this.contains(this.filters)) input.after(this.filters);
    input.addEventListener("input", this.filter);
    dialog.addEventListener("keydown", this.onKeyDown);
    list.addEventListener("click", this.onClick);
    list.addEventListener("pointermove", this.onPointerMove);
    if (this.hasAttribute("global")) {
      document.addEventListener("keydown", this.onGlobalKey);
      document.addEventListener("uk-palette", this.open);
    }
    this.filter();
  }
  disconnectedCallback() {
    this.input?.removeEventListener("input", this.filter);
    this.dialog?.removeEventListener("keydown", this.onKeyDown);
    this.list?.removeEventListener("click", this.onClick);
    this.list?.removeEventListener("pointermove", this.onPointerMove);
    document.removeEventListener("keydown", this.onGlobalKey);
    document.removeEventListener("uk-palette", this.open);
  }
  get dialog() {
    return this.querySelector("dialog");
  }
  get input() {
    return this.querySelector(".uk-palette__input");
  }
  get list() {
    return this.querySelector(".uk-palette__list");
  }
  get items() {
    return [...this.querySelectorAll(".uk-palette__item")];
  }
  get visible() {
    return this.items.filter((i) => !i.hidden);
  }
  get selected() {
    return this.querySelector('.uk-palette__item[aria-selected="true"]');
  }
  get isOpen() {
    return this.dialog?.open ?? false;
  }
  open = () => {
    const dialog = this.dialog;
    if (!dialog || dialog.open) return;
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    this.input?.select();
    this.input?.focus();
  };
  close() {
    const dialog = this.dialog;
    if (!dialog) return;
    if (typeof dialog.close === "function") dialog.close();
    else dialog.removeAttribute("open");
  }
  /** Sets the query text, as if typed. */
  search(text) {
    if (!this.input) return;
    this.input.value = text;
    this.filter();
  }
  /** Re-applies the query; call after adding or removing items. */
  refresh() {
    this.filter();
  }
  filter = () => {
    const q = parseQuery(this.input?.value ?? "");
    for (const item of this.items) {
      item.setAttribute("role", "option");
      if (!item.id) item.id = nextId("uk-palette-item");
      item.hidden = !matchesQuery(itemData(item), q);
    }
    for (const heading of this.querySelectorAll(
      ".uk-palette__heading[data-group]"
    )) {
      heading.hidden = !this.items.some(
        (i) => !i.hidden && i.dataset.group === heading.dataset.group
      );
    }
    const empty = this.querySelector(".uk-palette__empty");
    const count = this.visible.length;
    if (empty) empty.hidden = count > 0;
    this.filters.replaceChildren(
      ...["s", "a", "m", "pr"].flatMap(
        (key) => q[key].map(
          (v) => el(
            "span",
            { class: "uk-chip", "data-tone": "working" },
            `${FILTER_LABEL[key]}: ${key === "pr" ? "#" : ""}${v}`
          )
        )
      )
    );
    if (this.filters.childElementCount) {
      this.filters.append(
        el(
          "span",
          { class: "uk-palette__count" },
          `${count} ${count === 1 ? "match" : "matches"}`
        )
      );
    }
    const current = this.selected;
    this.select(
      current && !current.hidden ? current : this.visible[0] ?? null
    );
  };
  select(item) {
    for (const i of this.items)
      i.setAttribute("aria-selected", String(i === item));
    if (item) {
      this.input?.setAttribute("aria-activedescendant", item.id);
      this.reveal(item);
    } else {
      this.input?.removeAttribute("aria-activedescendant");
    }
  }
  /** Scrolls only the list, never the page, to keep `item` in view. */
  reveal(item) {
    const list = this.list;
    if (!list) return;
    const top = item.offsetTop;
    const bottom = top + item.offsetHeight;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (bottom > list.scrollTop + list.clientHeight)
      list.scrollTop = bottom - list.clientHeight;
  }
  move(delta) {
    const visible = this.visible;
    if (!visible.length) return;
    const at = this.selected ? visible.indexOf(this.selected) : -1;
    const next = visible[(at + delta + visible.length) % visible.length] ?? null;
    this.select(next);
  }
  run(item) {
    if (!item?.dataset.id) return;
    const go = this.dispatchEvent(
      new CustomEvent("uk-command", {
        bubbles: true,
        cancelable: true,
        detail: { id: item.dataset.id, item }
      })
    );
    if (go) this.close();
  }
  onKeyDown = (event) => {
    if (matches(event, "arrowdown") || matches(event, "ctrl+n")) {
      event.preventDefault();
      this.move(1);
    } else if (matches(event, "arrowup") || matches(event, "ctrl+p")) {
      event.preventDefault();
      this.move(-1);
    } else if (matches(event, "enter")) {
      event.preventDefault();
      this.run(this.selected);
    } else if (matches(event, "mod+/")) {
      event.preventDefault();
      this.close();
      this.dispatchEvent(new CustomEvent("uk-shortcuts", { bubbles: true }));
    }
  };
  onClick = (event) => {
    const item = event.target.closest(
      ".uk-palette__item"
    );
    if (item) this.run(item);
  };
  /** The pointer only hovers (4% fill); selection follows it so Enter and click agree. */
  onPointerMove = (event) => {
    const item = event.target.closest(
      ".uk-palette__item"
    );
    if (item && item !== this.selected) this.select(item);
  };
  onGlobalKey = (event) => {
    if (event.defaultPrevented || !matches(event, "mod+k")) return;
    event.preventDefault();
    if (this.isOpen) this.close();
    else this.open();
  };
};
define("uk-command-palette", CommandPalette);

// src/components/count-header/count-header.ts
var LABELS = [
  {
    key: "needs",
    text: (n) => n === 1 ? "needs you" : "need you",
    tone: "needs"
  },
  { key: "review", text: () => "to review" },
  { key: "working", text: () => "working" },
  { key: "completed", text: () => "done" }
];
var CountHeader = class extends HTMLElement {
  counts = null;
  connectedCallback() {
    this.classList.add("uk-counts");
    if (!this.getAttribute("aria-label"))
      this.setAttribute("aria-label", "Filter sessions");
    document.addEventListener("uk-counts", this.onCounts);
    this.addEventListener("click", this.onClick);
    const list = this.list();
    if (list && "counts" in list) {
      this.counts = list.counts;
      this.render();
    }
  }
  disconnectedCallback() {
    document.removeEventListener("uk-counts", this.onCounts);
    this.removeEventListener("click", this.onClick);
  }
  list() {
    const id = this.getAttribute("for");
    return id ? document.getElementById(id) : null;
  }
  onCounts = (event) => {
    if (event.target !== this.list()) return;
    this.counts = event.detail;
    this.render();
  };
  onClick = (event) => {
    const button = event.target.closest(
      "[data-filter]"
    );
    const list = this.list();
    if (!button || !list) return;
    const next = button.dataset.filter ?? "";
    if (list.getAttribute("filter") === next) list.removeAttribute("filter");
    else list.setAttribute("filter", next);
    this.render();
  };
  render() {
    if (!this.counts) return;
    const active = this.list()?.getAttribute("filter");
    const parts = [];
    for (const { key, text, tone } of LABELS) {
      const n = this.counts[key];
      if (!n) continue;
      const button = el(
        "button",
        {
          class: "uk-count",
          type: "button",
          "data-filter": key,
          "aria-pressed": String(active === key)
        },
        el("b", {}, String(n)),
        text(n)
      );
      if (tone) button.dataset.tone = tone;
      parts.push(
        button,
        el("span", { class: "uk-counts__sep", "aria-hidden": "true" }, "\xB7")
      );
    }
    if (parts.length === 0) parts.push(document.createTextNode("Nothing here"));
    this.replaceChildren(...parts);
  }
};
define("uk-count-header", CountHeader);

// src/components/segmented-control/segmented-control.ts
var SegmentedControl = class extends HTMLElement {
  thumb = el("span", {
    class: "uk-segmented__thumb",
    "aria-hidden": "true"
  });
  resize = null;
  connectedCallback() {
    this.classList.add("uk-segmented");
    if (!this.getAttribute("role")) this.setAttribute("role", "radiogroup");
    this.prepend(this.thumb);
    this.dataset.enhanced = "";
    this.addEventListener("change", this.place);
    if (typeof ResizeObserver !== "undefined") {
      this.resize = new ResizeObserver(this.place);
      this.resize.observe(this);
    }
    this.place();
  }
  disconnectedCallback() {
    this.removeEventListener("change", this.place);
    this.resize?.disconnect();
  }
  get value() {
    return this.checked()?.value ?? null;
  }
  set value(next) {
    const input = [...this.inputs()].find((i) => i.value === next);
    if (input) {
      input.checked = true;
      this.place();
    }
  }
  inputs() {
    return this.querySelectorAll('input[type="radio"]');
  }
  checked() {
    return this.querySelector('input[type="radio"]:checked');
  }
  place = () => {
    const label = this.checked()?.closest("label");
    if (!label) {
      this.thumb.hidden = true;
      return;
    }
    this.thumb.hidden = false;
    this.thumb.style.setProperty("--_x", `${label.offsetLeft}px`);
    this.thumb.style.setProperty("--_w", `${label.offsetWidth}px`);
  };
};
define("uk-segmented", SegmentedControl);

// src/components/diff-view/parse.ts
var HUNK = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/;
function cleanPath(raw) {
  const path = raw.trim().replace(/\t.*$/, "");
  if (path === "/dev/null") return null;
  return path.replace(/^[ab]\//, "");
}
function parseUnifiedDiff(text) {
  const files = [];
  let file = null;
  let hunk = null;
  let oldNo = 0;
  let newNo = 0;
  const start = (path, oldPath) => {
    const next = {
      path,
      oldPath,
      added: 0,
      removed: 0,
      hunks: [],
      binary: false
    };
    files.push(next);
    hunk = null;
    return next;
  };
  for (const line of text.replace(/\r\n/g, "\n").replace(/\n+$/, "").split("\n")) {
    if (line.startsWith("diff --git ")) {
      const m = /^diff --git a\/(.+) b\/(.+)$/.exec(line);
      file = start(m?.[2] ?? "", m?.[1] ?? null);
      continue;
    }
    if (line.startsWith("--- ") && (!hunk || !file)) {
      const oldPath = cleanPath(line.slice(4));
      if (!file) file = start(oldPath ?? "", oldPath);
      else file.oldPath = oldPath;
      continue;
    }
    if (line.startsWith("+++ ") && file && !hunk) {
      const path = cleanPath(line.slice(4));
      file.path = path ?? file.oldPath ?? file.path;
      continue;
    }
    if (line.startsWith("Binary files") && file) {
      file.binary = true;
      continue;
    }
    const h = HUNK.exec(line);
    if (h && file) {
      oldNo = Number(h[1]);
      newNo = Number(h[2]);
      hunk = { header: line, lines: [] };
      file.hunks.push(hunk);
      continue;
    }
    if (!hunk || !file) continue;
    const current = hunk;
    if (line.startsWith("+")) {
      current.lines.push({
        kind: "add",
        text: line.slice(1),
        oldNo: null,
        newNo: newNo++
      });
      file.added += 1;
    } else if (line.startsWith("-")) {
      current.lines.push({
        kind: "del",
        text: line.slice(1),
        oldNo: oldNo++,
        newNo: null
      });
      file.removed += 1;
    } else if (line.startsWith(" ") || line === "") {
      current.lines.push({
        kind: "ctx",
        text: line.slice(1),
        oldNo: oldNo++,
        newNo: newNo++
      });
    }
  }
  return files;
}
var GENERATED = [
  /(^|\/)(pnpm-lock\.yaml|package-lock\.json|yarn\.lock|Cargo\.lock|go\.sum|poetry\.lock)$/,
  /(^|\/)(dist|build|vendor|node_modules)\//,
  /\.min\.(js|css)$/,
  /\.snap$/,
  /\.(map|lock)$/
];
var TESTS = [
  /(^|\/)(__tests__|tests?|spec)\//,
  /\.(test|spec)\.[cm]?[jt]sx?$/,
  /_test\.(go|rs|py)$/
];
function fileKind(path) {
  if (GENERATED.some((r) => r.test(path))) return "generated";
  if (TESTS.some((r) => r.test(path))) return "test";
  return "source";
}
function splitRows(hunk) {
  const rows = [];
  let dels = [];
  let adds = [];
  const flush = () => {
    const n = Math.max(dels.length, adds.length);
    for (let i = 0; i < n; i += 1)
      rows.push([dels[i] ?? null, adds[i] ?? null]);
    dels = [];
    adds = [];
  };
  for (const line of hunk.lines) {
    if (line.kind === "del") dels.push(line);
    else if (line.kind === "add") adds.push(line);
    else {
      flush();
      rows.push([line, line]);
    }
  }
  flush();
  return rows;
}

// src/components/diff-view/diff-view.ts
var BASE_LABELS = {
  session: "Session",
  uncommitted: "Uncommitted",
  branch: "Branch"
};
var instance = 0;
var DiffView = class extends HTMLElement {
  static observedAttributes = ["layout"];
  files = [];
  comments = [];
  body = el("div", { class: "uk-diff__files" });
  toolbar = el("div", { class: "uk-diff__toolbar" });
  sendButton = el("button", {
    class: "uk-btn uk-btn--primary uk-diff__send",
    type: "button",
    hidden: ""
  });
  collapsed = /* @__PURE__ */ new Set();
  expanded = /* @__PURE__ */ new Set();
  closeEditor = null;
  uid = instance += 1;
  connectedCallback() {
    this.classList.add("uk-diff");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    const source = this.querySelector(".uk-diff__source");
    if (source && !this.files.length)
      this.files = parseUnifiedDiff(source.textContent ?? "");
    if (!this.contains(this.body)) {
      this.buildToolbar();
      this.append(this.toolbar, this.body);
    }
    this.dataset.enhanced = "";
    this.render();
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("click", this.onClick);
    this.addEventListener("change", this.onChange);
  }
  disconnectedCallback() {
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("change", this.onChange);
    this.closeEditor?.();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  set patch(text) {
    this.files = parseUnifiedDiff(text);
    this.comments = [];
    if (this.isConnected) this.render();
  }
  get layout() {
    return this.getAttribute("layout") === "split" ? "split" : "unified";
  }
  get pending() {
    return this.comments.filter((c) => !c.sent).map(({ sent: _sent, ...c }) => c);
  }
  segmented(label, name, values, labels = {}) {
    const seg = el("uk-segmented", { "aria-label": label });
    values.forEach((value, i) => {
      const input = el("input", {
        type: "radio",
        name: `${name}-${this.uid}`,
        value,
        "data-control": name
      });
      if (i === values.length - 1 && name !== "layout") input.checked = true;
      if (name === "layout" && value === this.layout) input.checked = true;
      seg.append(el("label", {}, input, labels[value] ?? value));
    });
    return seg;
  }
  buildToolbar() {
    const bases = (this.getAttribute("bases") ?? "").split(",").filter(Boolean);
    const turns = (this.getAttribute("turns") ?? "").split(",").filter(Boolean);
    const parts = [];
    if (bases.length)
      parts.push(this.segmented("Compare against", "base", bases, BASE_LABELS));
    if (turns.length)
      parts.push(this.segmented("Changes from turn", "turn", turns));
    parts.push(
      this.segmented("Layout", "layout", ["unified", "split"], {
        unified: "Unified",
        split: "Split"
      })
    );
    this.toolbar.replaceChildren(...parts, this.sendButton);
  }
  onChange = (event) => {
    const input = event.target;
    const control = input.dataset.control;
    if (control === "layout") {
      this.setAttribute("layout", input.value);
      return;
    }
    if (control === "base" || control === "turn") {
      const value = (name) => this.toolbar.querySelector(
        `input[data-control="${name}"]:checked`
      )?.value ?? "";
      this.dispatchEvent(
        new CustomEvent("uk-diff-source", {
          bubbles: true,
          detail: { base: value("base"), turn: value("turn") }
        })
      );
    }
  };
  isCollapsed(path) {
    if (this.expanded.has(path)) return false;
    return this.collapsed.has(path) || fileKind(path) !== "source";
  }
  render() {
    this.dataset.layout = this.layout;
    const cursor = this.cursorRow();
    const cursorKey = cursor ? `${cursor.dataset.file}:${cursor.dataset.side}:${cursor.dataset.line}` : null;
    this.body.replaceChildren(...this.files.map((f) => this.renderFile(f)));
    const rows = this.lineRows();
    const keep = cursorKey ? rows.find(
      (r) => `${r.dataset.file}:${r.dataset.side}:${r.dataset.line}` === cursorKey
    ) : void 0;
    this.setCursor(keep ?? rows[0] ?? null, false);
    this.updateSend();
  }
  renderFile(file) {
    const kind = fileKind(file.path);
    const section = el("section", {
      class: "uk-diff__file",
      "data-path": file.path,
      "data-kind": kind
    });
    const collapsed = this.isCollapsed(file.path);
    if (collapsed) section.dataset.collapsed = "";
    const head = el(
      "button",
      {
        class: "uk-diff__filehead",
        type: "button",
        "aria-expanded": String(!collapsed),
        "data-action": "toggle-file"
      },
      el(
        "span",
        { class: "uk-diff__path" },
        file.oldPath && file.oldPath !== file.path ? `${file.oldPath} \u2192 ${file.path}` : file.path
      )
    );
    if (kind !== "source")
      head.append(
        el(
          "span",
          { class: "uk-chip" },
          kind === "generated" ? "Generated" : "Test"
        )
      );
    head.append(
      el(
        "span",
        {
          class: "uk-diff__stat",
          "aria-label": `${file.added} added, ${file.removed} removed`
        },
        el("span", { class: "uk-diff__stat-add" }, `+${file.added}`),
        el("span", { class: "uk-diff__stat-del" }, `\u2212${file.removed}`)
      )
    );
    section.append(head);
    if (file.binary) {
      section.append(
        el("p", { class: "uk-diff__code" }, "Binary file changed")
      );
      return section;
    }
    const table = el("table", { class: "uk-diff__table" });
    const cols = this.layout === "split" ? 4 : 3;
    const widths = this.layout === "split" ? ["num", "code", "num", "code"] : ["num", "num", "code"];
    table.append(
      el(
        "colgroup",
        {},
        ...widths.map((w) => el("col", { class: `uk-diff__col-${w}` }))
      )
    );
    for (const hunk of file.hunks) {
      table.append(
        el(
          "tr",
          { class: "uk-diff__hunk" },
          el("td", { colspan: String(cols) }, hunk.header)
        )
      );
      if (this.layout === "split") {
        for (const [left, right] of splitRows(hunk)) {
          const row = this.lineRow(file.path, right ?? left);
          row.replaceChildren(
            this.num(left?.oldNo ?? null),
            this.code(left, left?.kind === "add" ? null : left),
            this.num(right?.newNo ?? null, true),
            this.code(right, right?.kind === "del" ? null : right)
          );
          table.append(row, ...this.notesFor(file.path, right ?? left, cols));
        }
      } else {
        for (const line of hunk.lines) {
          const row = this.lineRow(file.path, line);
          row.dataset.kind = line.kind;
          row.append(
            this.num(line.oldNo),
            this.num(line.newNo),
            this.code(line, line)
          );
          table.append(row, ...this.notesFor(file.path, line, cols));
        }
      }
    }
    section.append(table);
    return section;
  }
  lineRow(path, line) {
    const side = line?.kind === "del" ? "old" : "new";
    const no = side === "old" ? line?.oldNo : line?.newNo;
    return el("tr", {
      class: "uk-diff__line",
      tabindex: "-1",
      "data-file": path,
      "data-side": side,
      "data-line": String(no ?? "")
    });
  }
  num(n, sep = false) {
    return el(
      "td",
      { class: `uk-diff__num${sep ? " uk-diff__split-sep" : ""}` },
      n == null ? "" : String(n)
    );
  }
  code(line, shown) {
    if (!line || !shown)
      return el("td", { class: "uk-diff__code", "data-kind": "empty" });
    const sign = shown.kind === "add" ? "+" : shown.kind === "del" ? "\u2212" : " ";
    return el(
      "td",
      { class: "uk-diff__code", "data-kind": shown.kind },
      el("span", { class: "uk-diff__sign", "aria-hidden": "true" }, sign),
      el(
        "span",
        { class: "uk-sr-only" },
        shown.kind === "add" ? "added: " : shown.kind === "del" ? "removed: " : ""
      ),
      shown.text
    );
  }
  notesFor(path, line, cols) {
    if (!line) return [];
    const side = line.kind === "del" ? "old" : "new";
    const no = side === "old" ? line.oldNo : line.newNo;
    return this.comments.filter((c) => c.file === path && c.side === side && c.line === no).map(
      (c) => el(
        "tr",
        { class: "uk-diff__note" },
        el(
          "td",
          { colspan: String(cols) },
          el(
            "div",
            { class: "uk-diff__notebody" },
            el("p", {}, c.text),
            el(
              "span",
              { class: "uk-chip", "data-tone": c.sent ? "done" : "needs" },
              c.sent ? "Sent" : "Pending"
            )
          )
        )
      )
    );
  }
  lineRows() {
    return [
      ...this.body.querySelectorAll(
        ".uk-diff__file:not([data-collapsed]) .uk-diff__line"
      )
    ];
  }
  cursorRow() {
    return this.body.querySelector(".uk-diff__line[data-cursor]");
  }
  setCursor(row, focus = true) {
    for (const r of this.body.querySelectorAll(".uk-diff__line[data-cursor]"))
      r.removeAttribute("data-cursor");
    if (!row) return;
    row.dataset.cursor = "";
    if (focus) row.focus({ preventScroll: true });
    if (focus) row.scrollIntoView?.({ block: "nearest" });
  }
  moveCursor(delta) {
    const rows = this.lineRows();
    const i = rows.indexOf(this.cursorRow());
    this.setCursor(
      rows[Math.min(rows.length - 1, Math.max(0, i + delta))] ?? null
    );
  }
  /** Opens a comment box under the cursor line. */
  openComment() {
    const row = this.cursorRow();
    if (!row?.dataset.line) return;
    this.closeEditor?.();
    const cols = this.layout === "split" ? 4 : 3;
    const textarea = el("textarea", {
      class: "uk-reply",
      rows: "2",
      placeholder: "Comment for the agent \xB7 Enter to add, Esc to cancel",
      "aria-label": `Comment on line ${row.dataset.line}`
    });
    const editor = el(
      "tr",
      { class: "uk-diff__note uk-diff__editor" },
      el(
        "td",
        { colspan: String(cols) },
        el("div", { class: "uk-diff__notebody" }, textarea)
      )
    );
    row.after(editor);
    textarea.focus();
    const close = () => {
      editor.remove();
      popEscape();
      this.closeEditor = null;
      row.focus({ preventScroll: true });
    };
    const popEscape = pushEscape(close);
    this.closeEditor = close;
    textarea.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && !event.shiftKey && !event.metaKey && !event.ctrlKey) {
        event.preventDefault();
        event.stopPropagation();
        const text = textarea.value.trim();
        if (text) {
          this.comments.push({
            file: row.dataset.file ?? "",
            line: Number(row.dataset.line),
            side: row.dataset.side === "old" ? "old" : "new",
            text,
            sent: false
          });
        }
        close();
        this.render();
        this.focusCursor();
      } else if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close();
      }
    });
  }
  focusCursor() {
    this.cursorRow()?.focus({ preventScroll: true });
  }
  /** Sends every pending comment as one batch. */
  send() {
    const batch = this.pending;
    if (!batch.length) return false;
    this.dispatchEvent(
      new CustomEvent("uk-comments", {
        bubbles: true,
        detail: { comments: batch }
      })
    );
    for (const c of this.comments) c.sent = true;
    this.render();
    return true;
  }
  updateSend() {
    const n = this.pending.length;
    this.sendButton.hidden = n === 0;
    this.sendButton.replaceChildren(
      `Send ${n} comment${n === 1 ? "" : "s"} to agent `,
      el("kbd", { class: "uk-kbd" }, comboLabel("mod+enter"))
    );
  }
  onClick = (event) => {
    const target = event.target;
    if (target.closest(".uk-diff__send")) {
      this.send();
      return;
    }
    const head = target.closest('[data-action="toggle-file"]');
    if (head) {
      const path = head.closest(".uk-diff__file")?.dataset.path ?? "";
      if (this.isCollapsed(path)) {
        this.expanded.add(path);
        this.collapsed.delete(path);
      } else {
        this.collapsed.add(path);
        this.expanded.delete(path);
      }
      this.render();
      return;
    }
    const row = target.closest(".uk-diff__line");
    if (row) this.setCursor(row);
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    if (matches(event, "mod+enter")) {
      if (this.send()) event.preventDefault();
      return;
    }
    if (isTyping(event)) return;
    if (matches(event, "j") || matches(event, "arrowdown")) {
      this.moveCursor(1);
      event.preventDefault();
    } else if (matches(event, "k") || matches(event, "arrowup")) {
      this.moveCursor(-1);
      event.preventDefault();
    } else if (matches(event, "c")) {
      this.openComment();
      event.preventDefault();
    }
  };
};
define("uk-diff-view", DiffView);

// src/components/hold-button/hold-button.ts
var DEFAULT_MS = 600;
var HoldButton = class extends HTMLElement {
  ring = el("span", { class: "uk-hold__ring", "aria-hidden": "true" });
  timer = null;
  frame = 0;
  startedAt = 0;
  connectedCallback() {
    const button = this.button;
    if (!button) return;
    button.classList.add("uk-hold");
    if (!button.contains(this.ring)) button.prepend(this.ring);
    if (!button.hasAttribute("aria-describedby")) {
      const hint = el(
        "span",
        { class: "uk-sr-only", id: nextId("uk-hold") },
        `Press and hold for ${(this.duration / 1e3).toFixed(1)} seconds`
      );
      this.append(hint);
      button.setAttribute("aria-describedby", hint.id);
    }
    button.addEventListener("pointerdown", this.onPointerDown);
    button.addEventListener("keydown", this.onKeyDown);
    button.addEventListener("keyup", this.cancel);
    button.addEventListener("pointerup", this.cancel);
    button.addEventListener("pointerleave", this.cancel);
    button.addEventListener("pointercancel", this.cancel);
    button.addEventListener("blur", this.cancel);
    button.addEventListener("click", this.swallowClick);
  }
  disconnectedCallback() {
    this.cancel();
    const button = this.button;
    if (!button) return;
    button.removeEventListener("pointerdown", this.onPointerDown);
    button.removeEventListener("keydown", this.onKeyDown);
    button.removeEventListener("keyup", this.cancel);
    button.removeEventListener("pointerup", this.cancel);
    button.removeEventListener("pointerleave", this.cancel);
    button.removeEventListener("pointercancel", this.cancel);
    button.removeEventListener("blur", this.cancel);
    button.removeEventListener("click", this.swallowClick);
  }
  get button() {
    return this.querySelector("button");
  }
  get duration() {
    const v = Number(this.getAttribute("duration"));
    return v > 0 ? v : DEFAULT_MS;
  }
  get holding() {
    return this.timer !== null;
  }
  /** Resets so the button can be held again. */
  reset() {
    this.cancel();
    delete this.button?.dataset.done;
    this.setProgress(0);
  }
  setProgress(p) {
    this.button?.style.setProperty(
      "--uk-hold-progress",
      String(Math.max(0, Math.min(1, p)))
    );
  }
  start() {
    const button = this.button;
    if (!button || button.disabled || this.timer || button.hasAttribute("data-done"))
      return;
    this.startedAt = performance.now();
    button.dataset.holding = "";
    const tick = () => {
      this.setProgress((performance.now() - this.startedAt) / this.duration);
      this.frame = requestAnimationFrame(tick);
    };
    this.frame = requestAnimationFrame(tick);
    this.timer = setTimeout(this.complete, this.duration);
  }
  complete = () => {
    this.stopTimers();
    const button = this.button;
    if (!button) return;
    delete button.dataset.holding;
    button.dataset.done = "";
    this.setProgress(1);
    this.dispatchEvent(new CustomEvent("uk-hold", { bubbles: true }));
  };
  stopTimers() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    cancelAnimationFrame(this.frame);
  }
  cancel = () => {
    if (!this.timer) return;
    this.stopTimers();
    delete this.button?.dataset.holding;
    this.setProgress(0);
  };
  onPointerDown = (event) => {
    if (event.button !== 0) return;
    this.start();
  };
  onKeyDown = (event) => {
    if (event.key !== " " && event.key !== "Enter") return;
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) this.start();
  };
  /** A plain click is not a hold. */
  swallowClick = (event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  };
};
define("uk-hold-button", HoldButton);

// src/core/time.ts
function formatAge(ms) {
  const safe = Number.isFinite(ms) && ms > 0 ? ms : 0;
  const s = Math.floor(safe / 1e3);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return m % 60 ? `${h}h${m % 60}m` : `${h}h`;
  const d = Math.floor(h / 24);
  return h % 24 ? `${d}d${h % 24}h` : `${d}d`;
}
function parseSince(value, now = Date.now()) {
  if (value == null || value.trim() === "") return null;
  const v = value.trim();
  if (/^-\d+(\.\d+)?$/.test(v)) return now + Number(v) * 1e3;
  if (/^\d+$/.test(v)) return Number(v);
  const t = Date.parse(v);
  return Number.isNaN(t) ? null : t;
}
var subscribers = /* @__PURE__ */ new Set();
var timer = null;
function run() {
  if (typeof document !== "undefined" && document.hidden) return;
  const now = Date.now();
  for (const fn of subscribers) fn(now);
}
function onTick(fn) {
  subscribers.add(fn);
  if (!timer) timer = setInterval(run, 1e3);
  return () => {
    subscribers.delete(fn);
    if (subscribers.size === 0 && timer) {
      clearInterval(timer);
      timer = null;
    }
  };
}

// src/components/hub-tile/hub-tile.ts
var PIPS = 8;
function summariseHub(sessions, now = Date.now()) {
  const withSince = sessions.map((s) => ({
    ...s,
    since: typeof s.since === "number" ? s.since : parseSince(s.since ?? null, now)
  }));
  const groups = groupSessions(withSince);
  const ordered = groups.flatMap((g) => g.items);
  const needs = groups.find((g) => g.id === "needs")?.items ?? [];
  const loudest = loudestState(sessions.map((s) => s.state));
  const tone = loudest ? stateInfo(loudest).tone : "idle";
  const working = ordered.filter(
    (s) => stateInfo(s.state).section === "working"
  ).length;
  let label = "All clear";
  if (needs.length) label = needs.length === 1 ? "Needs you" : "Need you";
  else if (working) label = "Working";
  else if (!sessions.length) label = "No sessions";
  return {
    waiting: needs.length,
    lead: needs[0] ?? ordered[0] ?? null,
    ordered,
    tone: needs.length ? tone : working ? "working" : sessions.length ? "done" : "idle",
    label
  };
}
var HubTile = class extends HTMLElement {
  static observedAttributes = ["sessions"];
  button = el("button", { class: "uk-hub", type: "button" });
  connectedCallback() {
    if (!this.contains(this.button)) {
      this.replaceChildren(this.button);
      this.button.addEventListener("click", this.onClick);
    }
    this.renderTile();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.renderTile();
  }
  get sessions() {
    try {
      const parsed = JSON.parse(this.getAttribute("sessions") ?? "[]");
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }
  set sessions(value) {
    this.setAttribute("sessions", JSON.stringify(value));
  }
  get summary() {
    return summariseHub(this.sessions);
  }
  renderTile() {
    const s = this.summary;
    const working = s.ordered.filter(
      (x) => stateInfo(x.state).section === "working"
    ).length;
    const count = s.waiting || working || s.ordered.length;
    const pips = s.ordered.slice(0, PIPS).map(
      (x) => el("span", {
        class: "uk-glyph uk-hub__pip",
        "data-state": stateInfo(x.state).id,
        "aria-hidden": "true"
      })
    );
    for (let i = pips.length; i < PIPS; i += 1) {
      pips.push(
        el("span", { class: "uk-hub__pip--empty", "aria-hidden": "true" })
      );
    }
    if (s.ordered.length > PIPS) {
      pips.push(
        el("span", { class: "uk-hub__more" }, `+${s.ordered.length - PIPS}`)
      );
    }
    this.button.dataset.tone = s.tone;
    this.button.replaceChildren(
      el("span", { class: "uk-hub__label" }, s.label),
      el(
        "span",
        { class: "uk-hub__count" },
        s.ordered.length ? String(count) : "0"
      ),
      el(
        "span",
        { class: "uk-hub__lead" },
        s.lead ? `${s.lead.title} \xB7 ${stateInfo(s.lead.state).label}` : "Nothing running"
      ),
      el("span", { class: "uk-hub__pips" }, ...pips)
    );
    const lead = s.lead ? ` Oldest: ${s.lead.title}, ${stateInfo(s.lead.state).label}.` : "";
    this.button.setAttribute(
      "aria-label",
      s.waiting ? `${s.waiting} ${s.label.toLowerCase()}.${lead} Open it.` : `${s.label}. ${count} sessions.${lead}`
    );
  }
  onClick = () => {
    const lead = this.summary.lead;
    if (lead)
      this.dispatchEvent(
        new CustomEvent("uk-open", { bubbles: true, detail: { id: lead.id } })
      );
  };
};
define("uk-hub-tile", HubTile);

// src/components/notification-feed/notification-feed.ts
var DELIVERY_LABEL = {
  queued: "Queued",
  delivered: "Delivered",
  read: "Read",
  failed: "Not sent"
};
var NotificationFeed = class extends HTMLElement {
  lastUnread = -1;
  connectedCallback() {
    this.refresh();
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onLocalKey);
    const target = this.hasAttribute("global") ? document : this;
    target.addEventListener("keydown", this.onKeyDown);
    document.addEventListener("keyup", this.onKeyUp);
    window.addEventListener("blur", this.hideHints);
  }
  disconnectedCallback() {
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("keydown", this.onLocalKey);
    document.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("keydown", this.onKeyDown);
    document.removeEventListener("keyup", this.onKeyUp);
    window.removeEventListener("blur", this.hideHints);
  }
  get notes() {
    return [...this.querySelectorAll(".uk-note")];
  }
  get unread() {
    return this.notes.filter((n) => n.hasAttribute("data-unread")).length;
  }
  /** Re-labels hints and the unread count after notes are added or removed. */
  refresh() {
    this.notes.forEach((note, i) => {
      if (!note.hasAttribute("tabindex")) note.tabIndex = 0;
      const hint = note.querySelector(".uk-note__hint");
      if (hint) hint.textContent = i < 9 ? comboLabel(`mod+${i + 1}`) : "";
      this.labelNote(note);
    });
    for (const d of this.querySelectorAll(
      ".uk-delivery[data-delivery]"
    )) {
      d.textContent = DELIVERY_LABEL[d.dataset.delivery] ?? d.textContent;
    }
    this.emitUnread();
  }
  markRead(note) {
    if (!note.hasAttribute("data-unread")) return;
    note.removeAttribute("data-unread");
    this.labelNote(note);
    this.emitUnread();
  }
  markAllRead() {
    for (const note of this.notes) {
      note.removeAttribute("data-unread");
      this.labelNote(note);
    }
    this.emitUnread();
  }
  /** Moves a reply along Queued → Delivered → Read. */
  setDelivery(id, state) {
    const d = this.querySelector(
      `.uk-note[data-id="${CSS.escape(id)}"] .uk-delivery`
    );
    if (!d) return;
    d.dataset.delivery = state;
    d.textContent = DELIVERY_LABEL[state];
  }
  open(note) {
    if (!note?.dataset.id) return;
    this.markRead(note);
    this.dispatchEvent(
      new CustomEvent("uk-open", {
        bubbles: true,
        detail: { id: note.dataset.id, note }
      })
    );
  }
  labelNote(note) {
    const unread = note.hasAttribute("data-unread");
    const title = note.querySelector(".uk-note__title")?.textContent?.trim() ?? "";
    note.setAttribute("aria-label", `${unread ? "Unread. " : ""}${title}`);
  }
  emitUnread() {
    const count = this.unread;
    if (count === this.lastUnread) return;
    this.lastUnread = count;
    this.dataset.unreadTotal = String(count);
    for (const n of this.querySelectorAll("[data-unread-count]"))
      n.textContent = String(count);
    this.dispatchEvent(
      new CustomEvent("uk-unread", { bubbles: true, detail: { count } })
    );
  }
  onClick = (event) => {
    const target = event.target;
    if (target.closest("[data-mark-all]")) {
      this.markAllRead();
      return;
    }
    const note = target.closest(".uk-note");
    if (note && !target.closest("a, button")) this.open(note);
  };
  onLocalKey = (event) => {
    const note = event.target.closest(".uk-note");
    if (!note || event.target !== note || isTyping(event)) return;
    if (matches(event, "enter")) {
      event.preventDefault();
      this.open(note);
    }
  };
  onKeyDown = (event) => {
    if (event.key === "Meta" || event.key === "Control") {
      this.dataset.hints = "";
      return;
    }
    if (event.defaultPrevented) return;
    const digit = digitOf(event, true);
    if (digit == null) return;
    const note = this.notes[digit - 1];
    if (!note) return;
    event.preventDefault();
    this.open(note);
  };
  onKeyUp = (event) => {
    if (event.key === "Meta" || event.key === "Control") this.hideHints();
  };
  hideHints = () => {
    delete this.dataset.hints;
  };
};
define("uk-notification-feed", NotificationFeed);

// src/components/pr-badge/pr-badge.ts
var PR_ORDER = [
  "failing",
  "changes",
  "pending",
  "ready",
  "draft",
  "merged",
  "closed"
];
var PR_LABEL = {
  failing: "checks failing",
  changes: "changes requested",
  pending: "checks running",
  ready: "ready to merge",
  draft: "draft",
  merged: "merged",
  closed: "closed"
};
var SHORT = {
  failing: "failing",
  changes: "changes",
  pending: "pending",
  ready: "ready",
  draft: "draft",
  merged: "merged",
  closed: "closed"
};
function loudestPr(prs) {
  return [...prs].sort(
    (a, b) => PR_ORDER.indexOf(a.state) - PR_ORDER.indexOf(b.state)
  )[0] ?? null;
}
var PrBadge = class extends HTMLElement {
  static observedAttributes = ["number", "state", "prs", "href"];
  connectedCallback() {
    this.render();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  prs() {
    const raw = this.getAttribute("prs");
    if (raw) {
      try {
        return JSON.parse(raw).filter(
          (p) => PR_ORDER.includes(p.state)
        );
      } catch {
        return [];
      }
    }
    const number = Number(this.getAttribute("number"));
    const state = this.getAttribute("state") ?? "pending";
    return number ? [{ number, state, url: this.getAttribute("href") ?? void 0 }] : [];
  }
  render() {
    const prs = this.prs();
    const top = loudestPr(prs);
    this.classList.add("uk-pr");
    if (!top) {
      this.replaceChildren();
      return;
    }
    this.dataset.pr = top.state;
    if (prs.length === 1) {
      this.replaceChildren(
        el("span", { class: "uk-pr__num" }, `#${top.number}`),
        el("span", { class: "uk-pr__state" }, SHORT[top.state])
      );
      this.title = `PR #${top.number}: ${PR_LABEL[top.state]}`;
    } else {
      const same = prs.filter((p) => p.state === top.state).length;
      this.replaceChildren(
        el("span", { class: "uk-pr__num" }, `${prs.length} PRs`),
        el("span", { class: "uk-pr__state" }, `${same} ${SHORT[top.state]}`)
      );
      this.title = prs.map((p) => `#${p.number}: ${PR_LABEL[p.state]}`).join("\n");
    }
    this.setAttribute("aria-label", this.title.replaceAll("\n", ", "));
  }
};
define("uk-pr-badge", PrBadge);

// src/components/pr-panel/pr-panel.ts
var CLEAR = /* @__PURE__ */ new Set(["done", "ready", "merged"]);
var PrPanel = class extends HTMLElement {
  blockedNote = el("p", {
    class: "uk-prpanel__blocked",
    role: "status"
  });
  archiveTimer = null;
  observer = null;
  connectedCallback() {
    this.classList.add("uk-prpanel");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    const actions = this.querySelector(".uk-prpanel__actions");
    if (actions && !this.contains(this.blockedNote))
      actions.after(this.blockedNote);
    this.wireTabs();
    this.update();
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onKeyDown);
    this.observer = new MutationObserver(() => this.update());
    this.observer.observe(this, {
      subtree: true,
      attributes: true,
      attributeFilter: ["data-state", "data-blocking"]
    });
  }
  disconnectedCallback() {
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("keydown", this.onKeyDown);
    this.observer?.disconnect();
    if (this.archiveTimer) clearTimeout(this.archiveTimer);
  }
  /** Blocking checks that are not yet done. */
  get blockers() {
    return [
      ...this.querySelectorAll(".uk-check[data-blocking]")
    ].filter((c) => !CLEAR.has(c.dataset.state ?? ""));
  }
  button(action) {
    return this.querySelector(`[data-action="${action}"]`);
  }
  update() {
    const merge = this.button("merge");
    const n = this.blockers.length;
    const merged = this.dataset.pr === "merged";
    if (merge) merge.disabled = n > 0 || merged;
    this.blockedNote.hidden = n === 0 || merged;
    this.blockedNote.textContent = `Merge blocked by ${n} ${n === 1 ? "check" : "checks"}`;
  }
  wireTabs() {
    const tabs = [...this.querySelectorAll('[role="tab"]')];
    for (const tab of tabs) {
      tab.classList.add("uk-tab");
      tab.tabIndex = tab.getAttribute("aria-selected") === "true" ? 0 : -1;
    }
  }
  selectTab(tab) {
    for (const t of this.querySelectorAll('[role="tab"]')) {
      const on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      const panel = this.querySelector(
        `#${t.getAttribute("aria-controls")}`
      );
      if (panel) panel.hidden = !on;
    }
    tab.focus();
  }
  act(action) {
    const button = this.button(action);
    if (!button || button.disabled) return;
    const go = this.dispatchEvent(
      new CustomEvent(`uk-${action}`, {
        bubbles: true,
        cancelable: true,
        detail: { panel: this }
      })
    );
    if (!go) return;
    if (action === "merge") {
      this.dataset.pr = "merged";
      this.querySelector("uk-pr-badge")?.setAttribute("state", "merged");
      this.update();
      const delay = Number(this.getAttribute("auto-archive"));
      if (delay > 0)
        this.archiveTimer = setTimeout(() => this.act("archive"), delay);
    }
    if (action === "archive") this.dataset.archived = "";
  }
  onClick = (event) => {
    const target = event.target;
    const tab = target.closest('[role="tab"]');
    if (tab) {
      this.selectTab(tab);
      return;
    }
    const action = target.closest("[data-action]")?.dataset.action;
    if (action) this.act(action);
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    const tab = event.target.closest('[role="tab"]');
    if (tab && (event.key === "ArrowRight" || event.key === "ArrowLeft")) {
      const tabs = [...this.querySelectorAll('[role="tab"]')];
      const i = tabs.indexOf(tab) + (event.key === "ArrowRight" ? 1 : -1);
      const next = tabs[(i + tabs.length) % tabs.length];
      if (next) this.selectTab(next);
      event.preventDefault();
      return;
    }
    if (isTyping(event)) return;
    if (matches(event, "mod+shift+m")) this.act("merge");
    else if (matches(event, "mod+shift+a")) this.act("archive");
    else if (matches(event, "f")) this.act("fix");
    else return;
    event.preventDefault();
  };
};
define("uk-pr-panel", PrPanel);

// src/components/undo-bar/undo-bar.ts
var UndoBar = class extends HTMLElement {
  pending = null;
  connectedCallback() {
    this.classList.add("uk-undo");
    this.setAttribute("role", "status");
    if (!this.pending) this.hidden = true;
  }
  get active() {
    return this.pending !== null;
  }
  start(options) {
    this.pending?.commit();
    const duration = options.duration ?? 2e3;
    let settled = false;
    let popEscape = () => {
    };
    const finish = () => {
      settled = true;
      clearTimeout(timer2);
      popEscape();
      if (this.pending === handle) {
        this.pending = null;
        this.hidden = true;
        this.replaceChildren();
      }
    };
    const handle = {
      undo: () => {
        if (settled) return;
        finish();
        options.onUndo?.();
        this.dispatchEvent(new CustomEvent("uk-undo", { bubbles: true }));
      },
      commit: () => {
        if (settled) return;
        finish();
        options.onCommit?.();
      }
    };
    const timer2 = setTimeout(handle.commit, duration);
    popEscape = pushEscape(() => handle.undo());
    const button = el(
      "button",
      { class: "uk-btn uk-btn--quiet", type: "button" },
      "Undo ",
      el("kbd", { class: "uk-kbd" }, "Esc")
    );
    button.addEventListener("click", handle.undo);
    const progress = el("span", {
      class: "uk-undo__progress",
      "aria-hidden": "true"
    });
    progress.style.setProperty("--uk-undo-duration", `${duration}ms`);
    this.replaceChildren(
      el(
        "span",
        { class: "uk-undo__message" },
        options.message,
        " \xB7 Esc to undo"
      ),
      button,
      progress
    );
    this.hidden = false;
    this.pending = handle;
    return handle;
  }
};
define("uk-undo-bar", UndoBar);

// src/core/options.ts
function optionsIn(root) {
  return [...root.querySelectorAll(".uk-option")];
}
function optionValue(option) {
  return option.dataset.value ?? option.querySelector(".uk-option__label")?.textContent?.trim() ?? option.textContent?.trim() ?? "";
}
function optionLabel(option) {
  return option.querySelector(".uk-option__label")?.textContent?.trim() ?? optionValue(option);
}
function prepareOptions(root) {
  optionsIn(root).forEach((option, i) => {
    if (option.tagName === "BUTTON") {
      option.type = "button";
    }
    if (!option.hasAttribute("aria-pressed")) {
      option.setAttribute("aria-pressed", "false");
    }
    const num = option.querySelector(".uk-option__num");
    if (num && !num.textContent?.trim() && i < 9)
      num.textContent = String(i + 1);
  });
}
function pickOption(root, index, multi = false) {
  const options = optionsIn(root);
  const target = options[index];
  if (!target) return null;
  if (multi) {
    const on = target.getAttribute("aria-pressed") === "true";
    target.setAttribute("aria-pressed", String(!on));
  } else {
    for (const option of options) {
      option.setAttribute("aria-pressed", String(option === target));
    }
  }
  return target;
}
function pickedOptions(root) {
  return optionsIn(root).filter((o) => o.getAttribute("aria-pressed") === "true");
}
function resetOptions(root) {
  for (const option of optionsIn(root))
    option.setAttribute("aria-pressed", "false");
}

// src/components/question-card/question-card.ts
var QuestionCard = class extends HTMLElement {
  undo = null;
  sent = el("p", { class: "uk-qcard__sent", hidden: "" });
  connectedCallback() {
    this.classList.add("uk-qcard");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    if (!this.getAttribute("role")) this.setAttribute("role", "group");
    whenParsed(() => {
      prepareOptions(this);
      const list = this.querySelector(".uk-options");
      list?.setAttribute("aria-multiselectable", String(this.multiple));
    });
    if (!this.contains(this.sent)) this.append(this.sent);
    this.undo = this.querySelector("uk-undo-bar");
    if (!this.undo) {
      this.undo = el("uk-undo-bar");
      this.append(this.undo);
    }
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("uk-hold", this.onHold);
  }
  disconnectedCallback() {
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("uk-hold", this.onHold);
  }
  get multiple() {
    return this.hasAttribute("multiple");
  }
  /** Picks option `index` (0-based); single-select sends immediately. */
  pick(index, held = false) {
    if (this.hasAttribute("data-answered")) return;
    if (!held && optionsIn(this)[index]?.closest("uk-hold-button")) return;
    const option = pickOption(this, index, this.multiple);
    if (option && !this.multiple) this.submit();
  }
  submit(held = false) {
    const send = this.querySelector('[data-action="send"]');
    if (!held && send?.closest("uk-hold-button")) return;
    const picked = pickedOptions(this);
    if (!picked.length || this.hasAttribute("data-answered")) return;
    const detail = {
      values: picked.map(optionValue),
      labels: picked.map(optionLabel)
    };
    this.dataset.answered = "";
    this.undo?.start({
      message: el(
        "span",
        {},
        el("strong", {}, "Answer sent"),
        ` \xB7 ${detail.labels.join(", ")}`
      ),
      onUndo: () => {
        delete this.dataset.answered;
        resetOptions(this);
        this.focus();
      },
      onCommit: () => {
        this.dataset.sent = "";
        this.sent.hidden = false;
        this.sent.textContent = `Answer sent \xB7 ${detail.labels.join(", ")}`;
        this.dispatchEvent(
          new CustomEvent("uk-answer", { bubbles: true, detail })
        );
      }
    });
  }
  onClick = (event) => {
    const target = event.target;
    const option = target.closest(".uk-option");
    if (option) {
      this.pick(optionsIn(this).indexOf(option));
      return;
    }
    if (target.closest('[data-action="send"]')) this.submit();
  };
  onHold = (event) => {
    const hold = event.target;
    const option = hold.querySelector(".uk-option");
    if (option && this.multiple) {
      pickOption(this, optionsIn(this).indexOf(option), true);
      hold.reset?.();
    } else if (option) {
      this.pick(optionsIn(this).indexOf(option), true);
    } else if (hold.querySelector('[data-action="send"]')) {
      this.submit(true);
    }
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    if (event.key === "Escape") {
      if (handleEscape()) event.preventDefault();
      return;
    }
    if (isTyping(event)) return;
    const digit = digitOf(event);
    if (digit) {
      event.preventDefault();
      this.pick(digit - 1);
      return;
    }
    if (event.key === "Enter" && this.multiple && event.target === this) {
      event.preventDefault();
      this.submit();
    }
  };
};
define("uk-question-card", QuestionCard);

// src/components/review-card/review-card.ts
var KEYS2 = [
  ["w", "walk"],
  ["f", "fix"],
  ["enter", "open"]
];
var ReviewQueue = class extends HTMLElement {
  current = null;
  count = el("span", { class: "uk-review-queue__count" });
  connectedCallback() {
    this.classList.add("uk-review-queue");
    if (!this.getAttribute("role")) this.setAttribute("role", "feed");
    if (!this.getAttribute("aria-label"))
      this.setAttribute("aria-label", "Review queue");
    const head = this.querySelector(".uk-review-queue__head");
    if (head && !head.contains(this.count)) head.append(this.count);
    for (const card of this.cards()) {
      card.tabIndex = -1;
      card.setAttribute("role", "article");
    }
    this.setCurrent(this.cards()[0] ?? null, false);
    this.updateCount();
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("click", this.onClick);
    this.addEventListener("focusin", this.onFocusIn);
  }
  disconnectedCallback() {
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("focusin", this.onFocusIn);
  }
  cards() {
    return [...this.querySelectorAll(".uk-review")];
  }
  updateCount() {
    const open = this.cards().filter((c) => !c.hasAttribute("data-done"));
    const agents = new Set(open.map((c) => c.dataset.agent).filter(Boolean));
    this.count.textContent = `${open.length} to review${agents.size ? ` \xB7 ${agents.size} agent${agents.size === 1 ? "" : "s"}` : ""}`;
  }
  setCurrent(card, focus = true) {
    for (const c of this.cards()) {
      const on = c === card;
      c.setAttribute("aria-current", String(on));
      c.tabIndex = on ? 0 : -1;
    }
    this.current = card;
    if (card && focus) card.focus();
  }
  move(delta) {
    const cards = this.cards();
    const i = this.current ? cards.indexOf(this.current) : -1;
    this.setCurrent(
      cards[Math.min(cards.length - 1, Math.max(0, i + delta))] ?? null
    );
  }
  act(card, action) {
    if (!card.querySelector(`[data-action="${action}"]`)) return;
    const go = this.dispatchEvent(
      new CustomEvent("uk-review", {
        bubbles: true,
        cancelable: true,
        detail: { action, id: card.dataset.id ?? "", card }
      })
    );
    if (go && action === "open") {
      card.dataset.done = "";
      this.updateCount();
    }
  }
  onFocusIn = (event) => {
    const card = event.target.closest(".uk-review");
    if (card && card !== this.current) this.setCurrent(card, false);
  };
  onClick = (event) => {
    const button = event.target.closest(
      "[data-action]"
    );
    const card = button?.closest(".uk-review");
    if (button && card) this.act(card, button.dataset.action);
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented || isTyping(event)) return;
    if (event.target.closest("button")) return;
    if (matches(event, "j") || matches(event, "arrowdown")) {
      this.move(1);
      event.preventDefault();
      return;
    }
    if (matches(event, "k") || matches(event, "arrowup")) {
      this.move(-1);
      event.preventDefault();
      return;
    }
    if (!this.current) return;
    for (const [combo, action] of KEYS2) {
      if (matches(event, combo)) {
        this.act(this.current, action);
        event.preventDefault();
        return;
      }
    }
  };
};
define("uk-review-queue", ReviewQueue);

// src/components/status-glyph/status-glyph.ts
var SPIN_MS = 900;
var StatusGlyph = class extends HTMLElement {
  static observedAttributes = ["state", "process", "size", "label"];
  connectedCallback() {
    this.style.setProperty(
      "--uk-spin-phase",
      String(Math.round(performance.now() % SPIN_MS))
    );
    this.sync();
  }
  attributeChangedCallback() {
    this.sync();
  }
  get state() {
    return this.getAttribute("state") ?? "idle";
  }
  set state(value) {
    this.setAttribute("state", value);
  }
  sync() {
    const info = stateInfo(this.state);
    this.dataset.state = info.id;
    const size = this.getAttribute("size");
    if (size) this.dataset.size = size;
    else delete this.dataset.size;
    const process = this.getAttribute("process");
    if (process && process !== "alive") this.dataset.process = process;
    else delete this.dataset.process;
    const label = this.getAttribute("label") ?? info.label;
    const name = process === "exited" ? `${label} (process exited)` : process === "sleeping" ? `${label} (process sleeping)` : label;
    if (this.hasAttribute("decorative")) {
      this.setAttribute("aria-hidden", "true");
      this.removeAttribute("role");
      this.removeAttribute("aria-label");
    } else {
      this.setAttribute("role", "img");
      this.setAttribute("aria-label", name);
      this.removeAttribute("aria-hidden");
    }
    this.title = name;
  }
};
define("uk-status-glyph", StatusGlyph);

// src/components/state-label/state-label.ts
var StateLabel = class extends HTMLElement {
  static observedAttributes = ["state", "label", "since", "overdue-after"];
  glyph = el("uk-status-glyph", { decorative: "" });
  word = el("span", { class: "uk-state__label" });
  timer = el("span", { class: "uk-state__timer" });
  stop = null;
  /** Resolved once, so a relative `since` ("-720") keeps ageing. */
  since = null;
  connectedCallback() {
    if (!this.contains(this.word)) {
      this.replaceChildren(this.glyph, this.word, this.timer);
    }
    this.render();
    this.stop = onTick((now) => this.renderTimer(now));
  }
  disconnectedCallback() {
    this.stop?.();
    this.stop = null;
  }
  attributeChangedCallback(name) {
    if (name === "since") {
      this.since = parseSince(this.getAttribute("since"));
    }
    if (this.isConnected) this.render();
  }
  render() {
    const info = stateInfo(this.getAttribute("state"));
    this.dataset.state = info.id;
    this.dataset.tone = info.tone;
    this.glyph.setAttribute("state", info.id);
    this.glyph.dataset.state = info.id;
    this.word.textContent = this.getAttribute("label") ?? info.label;
    this.renderTimer(Date.now());
  }
  renderTimer(now) {
    const since = this.since;
    if (since == null) {
      this.timer.hidden = true;
      delete this.dataset.overdue;
      return;
    }
    const age = now - since;
    this.timer.hidden = false;
    this.timer.textContent = formatAge(age);
    const overdue = Number(this.getAttribute("overdue-after"));
    if (overdue > 0 && age >= overdue * 1e3) this.dataset.overdue = "";
    else delete this.dataset.overdue;
  }
};
define("uk-state-label", StateLabel);

// src/components/session-list/session-list.ts
var FREEZE_MS = 1500;
var DOUBLE_PRESS_MS = 600;
var SessionList = class extends HTMLElement {
  static observedAttributes = ["filter", "density"];
  counts = countSessions([]);
  selectedId = null;
  peekRow = null;
  closePeekLayer = null;
  undo = el("uk-undo-bar");
  observer = null;
  frozenUntil = 0;
  regroupTimer = null;
  lastBackspace = 0;
  sectionIds = /* @__PURE__ */ new Map();
  connectedCallback() {
    this.classList.add("uk-session-list");
    this.setAttribute("role", "listbox");
    if (!this.getAttribute("aria-label"))
      this.setAttribute("aria-label", "Sessions");
    this.undo.classList.add("uk-session-list__undo");
    this.append(this.undo);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("keyup", this.onKeyUp);
    this.addEventListener("click", this.onClick);
    this.addEventListener("focusout", this.onFocusOut);
    this.observer = new MutationObserver(() => this.scheduleRegroup());
    whenParsed(() => this.regroup());
  }
  disconnectedCallback() {
    this.observer?.disconnect();
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("keyup", this.onKeyUp);
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("focusout", this.onFocusOut);
    this.closePeekLayer?.();
  }
  attributeChangedCallback(name) {
    if (!this.isConnected) return;
    if (name === "density") {
      const density = this.getAttribute("density");
      if (density) this.dataset.density = density;
      else delete this.dataset.density;
    }
    this.applyFilter();
  }
  /** The selected row's id. */
  get selected() {
    return this.selectedId;
  }
  select(id, focus = true) {
    this.selectedId = id;
    for (const row of this.rowEls()) {
      const on = row.dataset.id === id;
      row.setAttribute("aria-selected", String(on));
      row.tabIndex = on ? 0 : -1;
      if (on && focus) {
        row.focus({ preventScroll: true });
        row.scrollIntoView?.({ block: "nearest" });
      }
    }
    if (this.peekRow && id && this.peekRow.dataset.id !== id) {
      const target = this.rowById(id);
      if (target) this.openPeek(target);
    }
  }
  /** Rows in visual order, skipping hidden ones. */
  visibleRows() {
    return this.rowEls().filter((row) => {
      if (row.hidden) return false;
      const section = row.closest(".uk-section");
      if (!section) return true;
      if (this.hasAttribute("filter") && !section.hasAttribute("data-match"))
        return false;
      return section.dataset.section !== "more" || section.hasAttribute("data-expanded");
    });
  }
  regroup() {
    this.observer?.disconnect();
    const rows = this.readRows();
    for (const old of this.querySelectorAll(":scope > .uk-section")) {
      if (!old.querySelector(".uk-session")) old.remove();
    }
    const groups = groupSessions(rows);
    const fragment = document.createDocumentFragment();
    groups.forEach((group) => {
      const section = this.sectionFor(
        group.id,
        group.label,
        group.items.length
      );
      const body = section.querySelector(".uk-section__rows");
      body.append(...group.items.map((r) => r.el));
      fragment.append(section);
    });
    for (const stale of this.querySelectorAll(":scope > .uk-section"))
      stale.remove();
    this.insertBefore(fragment, this.undo);
    rows.forEach((row, i) => this.syncRow(row, i));
    this.numberRows();
    if (!this.selectedId || !this.rowById(this.selectedId)) {
      this.selectedId = this.visibleRows()[0]?.dataset.id ?? null;
    }
    this.select(this.selectedId, false);
    this.applyFilter();
    this.counts = countSessions(rows);
    this.dispatchEvent(
      new CustomEvent("uk-counts", { bubbles: true, detail: this.counts })
    );
    this.observer?.observe(this, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["data-state", "data-since", "data-pinned", "hidden"]
    });
  }
  scheduleRegroup() {
    if (this.regroupTimer) return;
    const wait = Math.max(0, this.frozenUntil - Date.now());
    this.regroupTimer = setTimeout(() => {
      this.regroupTimer = null;
      if (Date.now() < this.frozenUntil) {
        this.scheduleRegroup();
        return;
      }
      this.regroup();
    }, wait);
  }
  freeze() {
    this.frozenUntil = Date.now() + FREEZE_MS;
  }
  rowEls() {
    return [...this.querySelectorAll(".uk-session")];
  }
  rowById(id) {
    return this.rowEls().find((r) => r.dataset.id === id) ?? null;
  }
  readRows() {
    const now = Date.now();
    return this.rowEls().filter((row) => !row.hidden).map((row) => {
      if (!row.dataset.id) row.dataset.id = nextId("uk-session");
      const raw = row.dataset.since;
      if (raw && /^-\d/.test(raw)) {
        row.dataset.since = String(parseSince(raw, now));
      }
      return {
        id: row.dataset.id,
        state: row.dataset.state ?? "idle",
        since: parseSince(row.dataset.since, now),
        pinned: row.hasAttribute("data-pinned"),
        el: row
      };
    });
  }
  sectionFor(id, label, count) {
    const existing = this.querySelector(
      `:scope > .uk-section[data-section="${id}"]`
    );
    const section = existing ?? el("section", { class: "uk-section", "data-section": id });
    let headerId = this.sectionIds.get(id);
    if (!headerId) {
      headerId = nextId("uk-section");
      this.sectionIds.set(id, headerId);
    }
    section.setAttribute("role", "group");
    section.setAttribute("aria-labelledby", headerId);
    const header = el(
      "h3",
      { class: "uk-section__header", id: headerId },
      el("span", {}, label),
      el("span", { class: "uk-section__count" }, String(count))
    );
    const rows = section.querySelector(".uk-section__rows") ?? el("div", { class: "uk-section__rows" });
    const children = [header, rows];
    if (id === "more") {
      const expanded = section.hasAttribute("data-expanded");
      const toggle = el(
        "button",
        {
          class: "uk-btn uk-btn--quiet uk-section__more",
          type: "button",
          "aria-expanded": String(expanded),
          "data-action": "toggle-more"
        },
        expanded ? "Show less" : `\u2026 ${count} more`
      );
      children.push(toggle);
    }
    section.replaceChildren(...children);
    return section;
  }
  syncRow(row, _index) {
    const { el: node, state } = row;
    node.setAttribute("role", "option");
    if (!node.hasAttribute("aria-selected"))
      node.setAttribute("aria-selected", "false");
    for (const target of node.querySelectorAll(
      ".uk-session__glyph, .uk-session__state"
    )) {
      if (target.getAttribute("state") !== state)
        target.setAttribute("state", state);
      if (target.classList.contains("uk-glyph")) target.dataset.state = state;
      if (target.classList.contains("uk-session__state") && node.dataset.since) {
        if (target.getAttribute("since") !== node.dataset.since) {
          target.setAttribute("since", node.dataset.since);
        }
      }
    }
    let more = node.querySelector(".uk-session__more");
    if (!more) {
      more = el(
        "button",
        {
          class: "uk-session__more",
          type: "button",
          tabindex: "-1",
          "aria-label": "More actions",
          "data-action": "more"
        },
        "\u22EF"
      );
      const peek = node.querySelector(".uk-peek");
      node.insertBefore(more, peek);
    }
  }
  numberRows() {
    for (const hint of this.querySelectorAll(".uk-session__digit"))
      hint.remove();
    const mod = isApple() ? "\u2318" : "Ctrl+";
    this.visibleRows().slice(0, 9).forEach((row, i) => {
      row.prepend(
        el(
          "kbd",
          { class: "uk-kbd uk-session__digit", "aria-hidden": "true" },
          `${mod}${i + 1}`
        )
      );
    });
  }
  applyFilter() {
    const filter = this.getAttribute("filter");
    if (filter) this.dataset.filtered = "";
    else delete this.dataset.filtered;
    for (const section of this.querySelectorAll(
      ":scope > .uk-section"
    )) {
      if (!filter || section.dataset.section === filter)
        section.dataset.match = "";
      else delete section.dataset.match;
    }
    const selected = this.selectedId ? this.rowById(this.selectedId) : null;
    if (filter && selected && !this.visibleRows().includes(selected)) {
      this.select(this.visibleRows()[0]?.dataset.id ?? null, false);
    }
  }
  move(delta) {
    const rows = this.visibleRows();
    if (!rows.length) return;
    const current = rows.findIndex((r) => r.dataset.id === this.selectedId);
    const next = rows[Math.min(rows.length - 1, Math.max(0, current + delta))];
    if (next?.dataset.id) this.select(next.dataset.id);
  }
  emit(type, row, extra = {}) {
    return this.dispatchEvent(
      new CustomEvent(type, {
        bubbles: true,
        cancelable: true,
        detail: { id: row.dataset.id ?? "", row, ...extra }
      })
    );
  }
  titleOf(row) {
    return row.querySelector(".uk-session__title")?.textContent?.trim() ?? "session";
  }
  /** Hides a row behind an undo window, then removes it unless undone. */
  dismiss(row, verb) {
    const rows = this.visibleRows();
    const index = rows.indexOf(row);
    if (this.peekRow === row) this.closePeek();
    row.hidden = true;
    const next = rows[index + 1] ?? rows[index - 1];
    this.select(next?.dataset.id ?? null);
    this.undo.start({
      message: el("span", {}, el("strong", {}, verb), ` ${this.titleOf(row)}`),
      onUndo: () => {
        row.hidden = false;
        this.select(row.dataset.id ?? null);
      },
      onCommit: () => row.remove()
    });
  }
  // Peek
  peekFor(row) {
    let peek = row.querySelector(".uk-peek");
    if (!peek) {
      const summary = row.querySelector(".uk-session__summary")?.textContent?.trim() ?? "";
      peek = el(
        "div",
        { class: "uk-peek", hidden: "" },
        el("p", { class: "uk-peek__question" }, summary),
        el("textarea", { class: "uk-reply", rows: "2", placeholder: "Reply\u2026" }),
        el(
          "div",
          { class: "uk-peek__actions" },
          el(
            "button",
            {
              class: "uk-btn uk-btn--primary",
              type: "button",
              "data-action": "send"
            },
            "Send ",
            el("kbd", { class: "uk-kbd" }, "\u21B5")
          )
        )
      );
      row.append(peek);
    }
    prepareOptions(peek);
    const meta = peek.querySelector(".uk-peek__waiting");
    const since = parseSince(row.dataset.since);
    if (meta && since)
      meta.textContent = `waiting ${formatAge(Date.now() - since)}`;
    return peek;
  }
  openPeek(row) {
    if (this.peekRow && this.peekRow !== row) {
      this.peekFor(this.peekRow).hidden = true;
      delete this.peekRow.dataset.peek;
    }
    const peek = this.peekFor(row);
    peek.hidden = false;
    row.dataset.peek = "";
    row.setAttribute("aria-expanded", "true");
    this.peekRow = row;
    if (!this.closePeekLayer) {
      this.closePeekLayer = pushEscape(() => {
        this.closePeek();
        return true;
      });
    }
  }
  closePeek() {
    if (this.peekRow) {
      this.peekFor(this.peekRow).hidden = true;
      delete this.peekRow.dataset.peek;
      this.peekRow.setAttribute("aria-expanded", "false");
      const row = this.peekRow;
      this.peekRow = null;
      if (this.contains(document.activeElement) && document.activeElement !== row) {
        row.focus();
      }
    }
    this.closePeekLayer?.();
    this.closePeekLayer = null;
  }
  replyOf(peek) {
    return peek.querySelector("textarea.uk-reply");
  }
  send(row) {
    const peek = this.peekFor(row);
    const reply = this.replyOf(peek);
    const answer = reply?.value.trim() || pickedOptions(peek).map((o) => optionLabel(o)).join(", ");
    if (!answer) {
      reply?.focus();
      return;
    }
    peek.dataset.answered = "";
    const previousState = row.dataset.state;
    this.closePeek();
    row.focus();
    this.undo.start({
      message: el(
        "span",
        {},
        el("strong", {}, "Answer sent"),
        ` to ${this.titleOf(row)}`
      ),
      onUndo: () => {
        delete peek.dataset.answered;
        if (previousState) row.dataset.state = previousState;
        this.openPeek(row);
      },
      onCommit: () => {
        delete peek.dataset.answered;
        if (reply) reply.value = "";
        resetOptions(peek);
        this.emit("uk-answer", row, { answer });
      }
    });
  }
  pickInPeek(index) {
    if (!this.peekRow) return false;
    const peek = this.peekFor(this.peekRow);
    if (!optionsIn(peek)[index]) return false;
    const picked = pickOption(peek, index);
    const reply = this.replyOf(peek);
    if (picked && reply) reply.value = optionLabel(picked);
    return true;
  }
  // Input
  onClick = (event) => {
    const target = event.target;
    const action = target.closest("[data-action]");
    const row = target.closest(".uk-session");
    this.freeze();
    if (action?.dataset.action === "toggle-more") {
      const section = action.closest(".uk-section");
      if (section) {
        section.toggleAttribute("data-expanded");
        this.regroup();
      }
      return;
    }
    if (row?.dataset.id && row.dataset.id !== this.selectedId)
      this.select(row.dataset.id);
    if (!row) return;
    const option = target.closest(".uk-option");
    if (option && this.peekRow === row) {
      this.pickInPeek(optionsIn(this.peekFor(row)).indexOf(option));
      return;
    }
    if (action?.dataset.action === "send") this.send(row);
    else if (action?.dataset.action === "more") this.emit("uk-more", row);
  };
  onFocusOut = (event) => {
    if (!this.contains(event.relatedTarget)) delete this.dataset.hints;
  };
  onKeyUp = (event) => {
    if (event.key === "Meta" || event.key === "Control")
      delete this.dataset.hints;
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    const apple = isApple();
    if (event.key === (apple ? "Meta" : "Control")) {
      this.dataset.hints = "";
      return;
    }
    const row = this.selectedId ? this.rowById(this.selectedId) : null;
    const typing = isTyping(event);
    const handled = () => {
      event.preventDefault();
      this.freeze();
    };
    if (event.key === "Escape") {
      if (handleEscape()) return handled();
      if (this.selectedId) {
        this.select(null, false);
        return handled();
      }
      return;
    }
    if (typing) {
      if (event.key === "Enter" && !event.shiftKey && row && this.peekRow === row) {
        this.send(row);
        handled();
      }
      return;
    }
    const jump = digitOf(event, true, apple);
    if (jump) {
      const target = this.visibleRows()[jump - 1];
      if (target?.dataset.id) this.select(target.dataset.id);
      return handled();
    }
    const digit = digitOf(event, false, apple);
    if (digit) {
      if (this.pickInPeek(digit - 1)) handled();
      return;
    }
    const binding = bindingFor(event, apple);
    if (binding?.id !== "remove") this.lastBackspace = 0;
    switch (binding?.id) {
      case "next":
        this.move(1);
        return handled();
      case "prev":
        this.move(-1);
        return handled();
      case "peek":
        if (!row) return;
        if (this.peekRow === row) this.closePeek();
        else this.openPeek(row);
        return handled();
      case "confirm":
        if (!row) return;
        if (this.peekRow === row) this.send(row);
        else this.emit("uk-open", row);
        return handled();
      case "clear":
        if (row && this.emit("uk-clear", row)) this.dismiss(row, "Cleared");
        return handled();
      case "remove": {
        if (!row) return;
        const now = Date.now();
        if (now - this.lastBackspace < DOUBLE_PRESS_MS) {
          this.lastBackspace = 0;
          if (this.emit("uk-remove", row)) this.dismiss(row, "Removed");
        } else {
          this.lastBackspace = now;
        }
        return handled();
      }
      case "archive":
        if (row && this.emit("uk-archive", row)) this.dismiss(row, "Archived");
        return handled();
      case "merge":
        if (row) this.emit("uk-merge", row);
        return handled();
      case "latest-needs": {
        const needs = this.readRows().filter(
          (r) => r.el.closest('[data-section="needs"]')
        );
        const latest = needs.sort((a, b) => (b.since ?? 0) - (a.since ?? 0))[0];
        if (latest) this.select(latest.id);
        return handled();
      }
      case "to-back":
        if (!row) return;
        row.dataset.since = String(Date.now());
        this.emit("uk-to-back", row);
        return handled();
      case "shortcuts":
        this.emit("uk-shortcuts", row ?? this);
        return handled();
      case "palette":
        this.emit("uk-palette", row ?? this);
        return handled();
      default:
        return;
    }
  };
};
define("uk-session-list", SessionList);

// src/components/shortcut-sheet/shortcut-sheet.ts
var EXTRA_LABELS = {
  "jump-row": ["mod+1", "\u2026", "mod+9"],
  pick: ["1", "\u2026", "9"],
  remove: ["backspace", "backspace"]
};
function renderKeymap(bindings = KEYMAP) {
  const root = el("div", { class: "uk-keymap" });
  const groups = /* @__PURE__ */ new Map();
  for (const b of bindings)
    groups.set(b.group, [...groups.get(b.group) ?? [], b]);
  for (const [group, items] of groups) {
    const section = el(
      "div",
      { class: "uk-keymap__group" },
      el("h4", {}, group)
    );
    for (const b of items) {
      const combos = EXTRA_LABELS[b.id] ?? b.combos;
      const keys = el("span", { class: "uk-keymap__keys" });
      for (const combo of combos) {
        keys.append(
          combo === "\u2026" ? el("span", {}, "\u2026") : el("kbd", { class: "uk-kbd" }, comboLabel(combo))
        );
      }
      section.append(
        el(
          "div",
          { class: "uk-keymap__row", "data-binding": b.id },
          el("span", {}, b.label),
          keys
        )
      );
    }
    root.append(section);
  }
  return root;
}
var ShortcutSheet = class extends HTMLElement {
  dialog = el("dialog", {
    class: "uk-sheet",
    "aria-label": "Keyboard shortcuts"
  });
  connectedCallback() {
    if (!this.contains(this.dialog)) {
      const close = el(
        "button",
        {
          class: "uk-btn uk-btn--quiet",
          type: "button",
          "aria-label": "Close"
        },
        "Close ",
        el("kbd", { class: "uk-kbd" }, "Esc")
      );
      close.addEventListener("click", () => this.close());
      this.dialog.append(
        el(
          "div",
          { class: "uk-sheet__head" },
          el("span", {}, "Keyboard shortcuts"),
          close
        ),
        renderKeymap()
      );
      this.append(this.dialog);
    }
    document.addEventListener("uk-shortcuts", this.open);
  }
  disconnectedCallback() {
    document.removeEventListener("uk-shortcuts", this.open);
  }
  open = () => {
    if (typeof this.dialog.showModal === "function") this.dialog.showModal();
    else this.dialog.setAttribute("open", "");
  };
  close() {
    if (typeof this.dialog.close === "function") this.dialog.close();
    else this.dialog.removeAttribute("open");
  }
};
define("uk-shortcut-sheet", ShortcutSheet);

// src/components/toast/toast.ts
var LEAVE_MS = 120;
var ToastRegion = class extends HTMLElement {
  connectedCallback() {
    this.classList.add("uk-toast-region");
    this.setAttribute("role", "region");
    this.setAttribute(
      "aria-label",
      this.getAttribute("label") ?? "Notifications"
    );
  }
  show(options) {
    const { message, title, tone = "info", action, duration = 4e3 } = options;
    const toast2 = el("div", {
      class: "uk-toast",
      "data-tone": tone,
      role: tone === "error" ? "alert" : "status"
    });
    const text = el("div", { class: "uk-toast__message" });
    if (title) {
      text.append(el("span", { class: "uk-toast__tone" }, title), " \xB7 ");
    }
    text.append(message);
    toast2.append(text);
    let timer2 = null;
    let remaining = duration;
    let startedAt = 0;
    let gone = false;
    const dismiss = () => {
      if (gone) return;
      gone = true;
      if (timer2) clearTimeout(timer2);
      toast2.dataset.leaving = "";
      setTimeout(() => toast2.remove(), LEAVE_MS);
    };
    const actions = el("div", { class: "uk-toast__actions" });
    if (action) {
      const button = el(
        "button",
        { class: "uk-btn uk-btn--quiet", type: "button" },
        action.label
      );
      if (action.key) {
        button.append(el("kbd", { class: "uk-kbd" }, action.key));
      }
      button.addEventListener("click", () => {
        action.onSelect();
        dismiss();
      });
      actions.append(button);
    }
    const close = el(
      "button",
      {
        class: "uk-btn uk-btn--quiet",
        type: "button",
        "aria-label": "Dismiss"
      },
      "\u2715"
    );
    close.addEventListener("click", dismiss);
    actions.append(close);
    toast2.append(actions);
    if (duration > 0) {
      const progress = el("div", { class: "uk-toast__progress" });
      toast2.style.setProperty("--uk-toast-duration", `${duration}ms`);
      toast2.append(progress);
      const start = () => {
        startedAt = Date.now();
        timer2 = setTimeout(dismiss, remaining);
        progress.style.animationPlayState = "running";
      };
      const pause = () => {
        if (!timer2) return;
        clearTimeout(timer2);
        timer2 = null;
        remaining -= Date.now() - startedAt;
        progress.style.animationPlayState = "paused";
      };
      toast2.addEventListener("pointerenter", pause);
      toast2.addEventListener("pointerleave", start);
      toast2.addEventListener("focusin", pause);
      toast2.addEventListener("focusout", start);
      start();
    }
    this.append(toast2);
    return { element: toast2, dismiss };
  }
};
define("uk-toast-region", ToastRegion);
function toast(options) {
  let region = document.querySelector(
    "uk-toast-region:not([data-inline])"
  );
  if (!region) {
    region = document.createElement("uk-toast-region");
    document.body.append(region);
  }
  return region.show(options);
}

// src/components/usage-meter/usage-meter.ts
function usageLevel(used) {
  if (used >= 0.9) return "high";
  if (used >= 0.7) return "warn";
  return "ok";
}
var LEVEL_TEXT = {
  ok: "",
  warn: "getting close",
  high: "near limit"
};
function resetsAt(value, now) {
  if (value == null) return null;
  if (typeof value === "number") return value;
  const v = value.trim();
  if (/^\+\d+(\.\d+)?$/.test(v)) return now + Number(v.slice(1)) * 1e3;
  return parseSince(v, now);
}
function windowNode(win, now) {
  const pct = Math.round(Math.max(0, Math.min(1, win.used)) * 100);
  const level = usageLevel(win.used);
  const node = el(
    "span",
    { class: "uk-usage__window", "data-level": level },
    el("span", { class: "uk-usage__name" }, win.name),
    el("span", {
      class: "uk-usage__bar",
      "aria-hidden": "true",
      style: `--uk-usage: ${pct}%`
    }),
    el("span", { class: "uk-usage__pct" }, `${pct}%`)
  );
  if (level !== "ok") {
    node.append(el("span", { class: "uk-usage__level" }, LEVEL_TEXT[level]));
  }
  const at = resetsAt(win.resets, now);
  if (at != null) {
    const reset = el(
      "span",
      { class: "uk-usage__reset", "data-at": String(at) },
      formatAge(at - now)
    );
    reset.title = `Resets at ${new Date(at).toLocaleString()}`;
    node.append(reset);
  }
  return node;
}
var UsageMeter = class extends HTMLElement {
  static observedAttributes = ["windows"];
  stop = null;
  connectedCallback() {
    this.classList.add("uk-usage");
    if (!this.getAttribute("role")) this.setAttribute("role", "group");
    if (!this.hasAttribute("aria-label"))
      this.setAttribute("aria-label", "Usage");
    if (this.hasAttribute("windows")) this.renderWindows();
    this.stop = onTick(this.tick);
  }
  disconnectedCallback() {
    this.stop?.();
    this.stop = null;
  }
  attributeChangedCallback() {
    if (this.isConnected) this.renderWindows();
  }
  get windows() {
    try {
      const parsed = JSON.parse(this.getAttribute("windows") ?? "[]");
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }
  set windows(value) {
    this.setAttribute("windows", JSON.stringify(value));
  }
  renderWindows() {
    const now = Date.now();
    const wins = this.windows;
    const row = el(
      "span",
      { class: "uk-usage__row" },
      ...wins.map((w) => windowNode(w, now))
    );
    if (wins.length > 1) {
      const hidden = wins.slice(1).map((w) => `${w.name} ${Math.round(w.used * 100)}%`).join(", ");
      row.append(
        el(
          "span",
          { class: "uk-chip uk-usage__more", title: hidden },
          `+${wins.length - 1}`
        )
      );
    }
    this.replaceChildren(row);
  }
  tick = (now) => {
    for (const reset of this.querySelectorAll(
      ".uk-usage__reset[data-at]"
    )) {
      reset.textContent = formatAge(Number(reset.dataset.at) - now);
    }
  };
};
define("uk-usage-meter", UsageMeter);

export { AUDIT_LABEL, AUDIT_TONE, AmbientStrip, ApprovalCard, AttentionBadge, BatchApproval, CommandPalette, CountHeader, DELIVERY_LABEL, DiffView, HoldButton, HubTile, KEYMAP, NotificationFeed, PR_LABEL, PR_ORDER, PrBadge, PrPanel, QuestionCard, ReviewQueue, SECTIONS, STATES, SegmentedControl, SessionList, ShortcutSheet, StateLabel, StatusGlyph, ToastRegion, UndoBar, UsageMeter, allWorking, ambientSummary, auditRow, comboLabel, commandPattern, countSessions, define, describeMatches, fileKind, flash, formatAge, groupSessions, handleEscape, hasFilters, isStateId, isTyping, loudestPr, loudestState, matches, matchesPattern, matchesQuery, onTick, parseCombo, parseQuery, parseSince, parseUnifiedDiff, pushEscape, readPolicy, renderKeymap, sectionOf, splitRows, stateInfo, summariseHub, titleWithCount, toast, usageLevel };
//# sourceMappingURL=ui-kit.js.map
//# sourceMappingURL=ui-kit.js.map