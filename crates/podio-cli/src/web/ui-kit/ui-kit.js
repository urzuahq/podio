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
  const node2 = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === "class") node2.className = value;
    else node2.setAttribute(key, value);
  }
  node2.append(...children);
  return node2;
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
function groupSessions(sessions, compare2 = null) {
  const buckets = /* @__PURE__ */ new Map();
  for (const s of sessions) {
    const id = sectionOf(s);
    const bucket = buckets.get(id);
    if (bucket) bucket.push(s);
    else buckets.set(id, [s]);
  }
  return SECTIONS.flatMap((section) => {
    const items = buckets.get(section.id);
    if (!items?.length) return [];
    const oldestFirst = (a, b) => (a.since ?? Infinity) - (b.since ?? Infinity) || stateInfo(a.state).precedence - stateInfo(b.state).precedence;
    const order = compare2 ?? (OLDEST_FIRST.has(section.id) ? oldestFirst : null);
    const sorted = order ? [...items].sort(order) : items;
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
    const summary2 = ambientSummary(sessions);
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
        summary2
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
function isComposing(event) {
  return event.isComposing || event.keyCode === 229;
}
function matches(event, combo, apple = isApple()) {
  if (isComposing(event)) return false;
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
  if (isComposing(event)) return null;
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
var KIND_LABEL = {
  command: "Command",
  merge: "PR merge",
  deploy: "Deploy",
  status: "Status change"
};
function kindLabel(kind) {
  const key = kind.trim().toLowerCase();
  return KIND_LABEL[key] ?? (kind.trim().replace(/[-_]+/g, " ") || "Command");
}
function subjectPattern(subject) {
  const text = subject.trim();
  const hash = text.lastIndexOf("#");
  if (hash > 0 && hash < text.length - 1) return `${text.slice(0, hash + 1)}*`;
  if (/\s/.test(text)) return commandPattern(text);
  const slash = text.lastIndexOf("/");
  if (slash > 0 && slash < text.length - 1)
    return `${text.slice(0, slash + 1)}*`;
  return text;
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
function describeMatches(pattern, samples, noun = "command") {
  if (!pattern.trim()) return "Enter a pattern. An empty rule allows nothing.";
  if (pattern.trim() === "*")
    return `Matches every ${noun} this agent ${noun === "command" ? "runs" : "makes"}.`;
  const hits = samples.filter((s) => matchesPattern(pattern, s));
  if (samples.length === 0) return "";
  if (hits.length === 0)
    return `Matches none of the ${samples.length} recent ${noun}s.`;
  return `Also matches ${hits.length} of ${samples.length} recent ${noun}s: ${hits.slice(0, 3).join(", ")}${hits.length > 3 ? ", \u2026" : ""}`;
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
  shown = false;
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
    for (const code of this.querySelectorAll(".uk-code")) {
      if (!code.hasAttribute("tabindex")) code.tabIndex = 0;
      if (!code.hasAttribute("aria-label"))
        code.setAttribute("aria-label", kindLabel(this.subjectKind));
    }
    for (const label of this.querySelectorAll("[data-subject-kind-label]")) {
      if (!label.textContent?.trim())
        label.textContent = kindLabel(this.subjectKind);
    }
    if (!this.shown && !this.hasAttribute("data-decided")) {
      this.shown = true;
      this.setLocked(true);
      this.lockTimer = setTimeout(() => this.setLocked(false), LOCK_MS);
    }
    this.preparePolicy();
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("uk-hold", this.onHold);
    this.addEventListener("input", this.onPolicyInput);
  }
  setLocked(on) {
    if (on) this.dataset.locked = "";
    else delete this.dataset.locked;
    for (const button of this.querySelectorAll(
      ".uk-approval__actions button"
    )) {
      if (on) button.setAttribute("aria-disabled", "true");
      else button.removeAttribute("aria-disabled");
    }
  }
  disconnectedCallback() {
    queueMicrotask(() => {
      if (this.isConnected) return;
      this.shown = false;
      if (this.lockTimer) clearTimeout(this.lockTimer);
      this.lockTimer = null;
      this.setLocked(false);
      this.closePolicy();
    });
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("uk-hold", this.onHold);
    this.removeEventListener("input", this.onPolicyInput);
  }
  get subjectKind() {
    return this.dataset.subjectKind?.trim().toLowerCase() || "command";
  }
  get subject() {
    return (this.dataset.subject ?? this.querySelector(".uk-code")?.textContent ?? "").trim();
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
    if (pattern && !pattern.value)
      pattern.value = this.subjectKind === "command" ? commandPattern(this.subject) : subjectPattern(this.subject);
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
    out.textContent = describeMatches(
      readPolicy(policy).pattern,
      samples,
      this.subjectKind === "command" ? "command" : "request"
    );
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
      kind: this.subjectKind,
      subject: this.subject,
      via
    };
    if (decision === "always-allow" && policy) {
      detail.policy = readPolicy(policy);
      if (this.dataset.subjectKind) detail.policy.kind ||= detail.kind;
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
    const kind = this.dataset.subjectKind ? `${kindLabel(detail.kind)} \xB7 ` : "";
    this.submitted.textContent = `Submitted \xB7 ${kind}${PAST[decision]} by ${detail.by}, ${clock(detail.at)}${rule}`;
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
  const bare2 = title.replace(TITLE_COUNT, "");
  return count > 0 ? `(${count}) ${bare2}` : bare2;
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
      this.button.setAttribute("aria-label", "All clear. Nothing needs you");
    } else {
      this.button.replaceChildren(
        el("span", { "aria-hidden": "true" }, "\u2190"),
        el("span", { class: "uk-attn__count" }, String(n)),
        ` ${label}`,
        el("span", { class: "uk-sr-only" }, ". Jump to the latest"),
        el("kbd", { class: "uk-kbd", "aria-hidden": "true" }, comboLabel(combo))
      );
      this.button.removeAttribute("aria-label");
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
  const what = entry.subject ?? entry.what ?? "";
  const kind = entry.kind ? el("span", { class: "uk-audit__kind" }, kindLabel(entry.kind)) : null;
  const attrs = {
    class: "uk-audit__row",
    "data-decision": entry.decision
  };
  if (entry.kind) attrs["data-kind"] = entry.kind.trim().toLowerCase();
  const row = el(
    "li",
    attrs,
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
    ...kind ? [kind] : [],
    el("span", { class: "uk-audit__what", title: what }, what),
    via
  );
  return row;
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
  attempt = null;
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
  get fixed() {
    return this.hasAttribute("fixed");
  }
  get pending() {
    return this.dataset.state === "pending";
  }
  get checked() {
    return [
      ...this.querySelectorAll(
        '.uk-batch__item input[type="checkbox"]'
      )
    ].filter((i) => i.checked);
  }
  get items() {
    return [...this.querySelectorAll(".uk-batch__item")];
  }
  get ids() {
    if (this.fixed)
      return this.items.map((i) => i.dataset.id ?? i.textContent?.trim() ?? "");
    return this.checked.map(
      (i) => i.closest(".uk-batch__item")?.dataset.id ?? i.value
    );
  }
  sync = () => {
    const n = this.ids.length;
    const busy = this.pending;
    for (const node2 of this.querySelectorAll("[data-count]"))
      node2.textContent = String(n);
    const hold = this.querySelector("uk-hold-button");
    const button = hold?.querySelector("button");
    if (button) button.disabled = n === 0 || busy;
    for (const box of this.querySelectorAll(
      '.uk-batch__item input[type="checkbox"]'
    ))
      box.disabled = busy;
    for (const dismiss of this.querySelectorAll(
      "button[data-dismiss]"
    ))
      dismiss.disabled = busy;
  };
  onHold = (event) => {
    event.stopPropagation();
    const ids = this.ids;
    if (ids.length === 0 || this.pending) return;
    const detail = {
      pattern: this.pattern,
      ids,
      by: this.getAttribute("by") ?? "you",
      at: /* @__PURE__ */ new Date(),
      confirm: () => this.confirm(detail),
      fail: (message) => this.fail(message, detail)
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
    this.attempt = detail;
    if (this.hasAttribute("optimistic")) {
      this.confirm(detail);
      return;
    }
    this.dataset.state = "pending";
    this.setAttribute("aria-busy", "true");
    this.submitted.hidden = false;
    this.submitted.setAttribute("role", "status");
    this.submitted.textContent = `Submitting\u2026 Allowing ${ids.length} matching ${detail.pattern}`;
    this.sync();
  };
  /** Ends the pending state: the server accepted the batch. */
  confirm(attempt = this.attempt) {
    if (!attempt || attempt !== this.attempt || this.hasAttribute("data-decided"))
      return;
    this.attempt = null;
    this.removeAttribute("aria-busy");
    delete this.dataset.state;
    this.dataset.decided = "";
    this.submitted.hidden = false;
    this.submitted.setAttribute("role", "status");
    this.submitted.textContent = `Submitted \xB7 Allowed ${attempt.ids.length} matching ${attempt.pattern} by ${attempt.by}, ${clock3(attempt.at)}`;
    this.sync();
  }
  /** Ends the pending state: the server refused. The hold can be tried again. */
  fail(message, attempt = this.attempt) {
    if (!attempt || attempt !== this.attempt || !this.pending) return;
    this.attempt = null;
    this.removeAttribute("aria-busy");
    this.dataset.state = "failed";
    this.submitted.hidden = false;
    this.submitted.setAttribute("role", "alert");
    this.submitted.textContent = `Failed \xB7 ${message?.trim() || "Nothing was allowed"}. Hold to try again.`;
    this.querySelector("uk-hold-button")?.reset();
    this.sync();
  }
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

// src/core/layer.ts
var listening = false;
function onKeyDown(event) {
  if (event.key !== "Escape" || event.defaultPrevented) return;
  if (handleEscape()) event.preventDefault();
}
function openLayer(close) {
  if (!listening && typeof document !== "undefined") {
    document.addEventListener("keydown", onKeyDown);
    listening = true;
  }
  return pushEscape(() => {
    close();
    return true;
  });
}

// src/components/button/button.ts
var COPIED_MS = 1500;
var FAILED_MS = 3e3;
var ARMED_MS = 4e3;
var restore = /* @__PURE__ */ new WeakMap();
function setLabel(button, text) {
  const label = button.querySelector(
    ".uk-btn__label, .uk-option__label"
  );
  const target = label ?? button;
  const before = [...target.childNodes];
  target.textContent = text;
  return () => target.replaceChildren(...before);
}
function markCopied(button, label = "Copied") {
  restore.get(button)?.();
  const undoLabel = setLabel(button, label);
  button.dataset.state = "copied";
  const timer3 = setTimeout(done, COPIED_MS);
  function done() {
    clearTimeout(timer3);
    undoLabel();
    if (button.dataset.state === "copied") delete button.dataset.state;
    restore.delete(button);
  }
  restore.set(button, done);
}
function markCopyFailed(button, label = "Copy failed") {
  restore.get(button)?.();
  const undoLabel = setLabel(button, label);
  button.dataset.state = "failed";
  const timer3 = setTimeout(done, FAILED_MS);
  function done() {
    clearTimeout(timer3);
    undoLabel();
    if (button.dataset.state === "failed") delete button.dataset.state;
    restore.delete(button);
  }
  restore.set(button, done);
}
function copyWithSelection(text) {
  const active2 = document.activeElement;
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.setAttribute("aria-hidden", "true");
  area.style.cssText = "position:fixed;inset:0 auto auto 0;width:1px;height:1px;opacity:0;pointer-events:none";
  document.body.append(area);
  area.focus({ preventScroll: true });
  area.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  area.remove();
  active2?.focus({ preventScroll: true });
  return ok;
}
async function copyText(text) {
  try {
    if (!navigator.clipboard) throw new Error("no clipboard");
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return copyWithSelection(text);
  }
}
function arm(button, label) {
  restore.get(button)?.();
  const undoLabel = setLabel(button, label);
  button.dataset.state = "armed";
  const popEscape = openLayer(disarm2);
  const timer3 = setTimeout(disarm2, ARMED_MS);
  button.addEventListener("blur", disarm2, { once: true });
  function disarm2() {
    clearTimeout(timer3);
    popEscape();
    button.removeEventListener("blur", disarm2);
    undoLabel();
    if (button.dataset.state === "armed") delete button.dataset.state;
    restore.delete(button);
  }
  restore.set(button, disarm2);
}
function disarm(button) {
  if (button.dataset.state === "armed") restore.get(button)?.();
}
function textToCopy(button) {
  const from = button.dataset.copyFrom;
  if (from) {
    const source = document.querySelector(from);
    if (!source) return null;
    return source instanceof HTMLInputElement || source instanceof HTMLTextAreaElement ? source.value : source.textContent ?? "";
  }
  return button.dataset.copy ?? null;
}
function onClick(event) {
  const target = event.target;
  const confirmButton = target?.closest("[data-confirm]");
  if (confirmButton && !confirmButton.closest("uk-hold-button") && !confirmButton.matches(":disabled")) {
    if (confirmButton.dataset.state === "armed") {
      restore.get(confirmButton)?.();
      confirmButton.dispatchEvent(
        new CustomEvent("uk-confirm", {
          bubbles: true,
          detail: { button: confirmButton }
        })
      );
    } else {
      event.preventDefault();
      event.stopImmediatePropagation();
      arm(confirmButton, confirmButton.dataset.confirm || "Press again");
    }
    return;
  }
  const copyButton = target?.closest(
    "[data-copy], [data-copy-from]"
  );
  if (!copyButton) return;
  const text = textToCopy(copyButton);
  const failed = () => markCopyFailed(copyButton, copyButton.dataset.failedLabel || "Copy failed");
  if (text === null) {
    failed();
    return;
  }
  void copyText(text).then((ok) => {
    if (ok) markCopied(copyButton, copyButton.dataset.copiedLabel || "Copied");
    else failed();
  });
}
if (typeof document !== "undefined") {
  document.addEventListener("click", onClick, true);
}

// src/components/choice/choice.ts
function syncIndeterminate(root = document) {
  for (const input of root.querySelectorAll(
    ".uk-checkbox__input[data-indeterminate]"
  )) {
    input.indeterminate = true;
  }
}
function setIndeterminate(input, mixed) {
  input.indeterminate = mixed;
  input.toggleAttribute("data-indeterminate", mixed);
}

// src/components/combobox/combobox.ts
var UkCombobox = class extends HTMLElement {
  chosen = [];
  active = null;
  typed = false;
  popEscape = null;
  chips = el("span", { class: "uk-combobox__chips" });
  status = el("span", {
    class: "uk-sr-only",
    role: "status",
    "aria-live": "polite"
  });
  connectedCallback() {
    const { input, list } = this;
    if (!input || !list) return;
    if (!list.id) list.id = nextId("uk-combobox-list");
    list.setAttribute("role", "listbox");
    if (this.multiple) list.setAttribute("aria-multiselectable", "true");
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-autocomplete", "list");
    input.setAttribute("aria-haspopup", "listbox");
    input.setAttribute("aria-controls", list.id);
    input.setAttribute("aria-expanded", "false");
    input.setAttribute("autocomplete", "off");
    input.disabled = this.hasAttribute("disabled") || input.disabled;
    for (const option of this.options) {
      option.setAttribute("role", "option");
      if (!option.id) option.id = nextId("uk-option");
    }
    if (!this.empty) {
      list.append(
        el(
          "li",
          { class: "uk-combobox__empty", role: "presentation", hidden: "" },
          "No matches"
        )
      );
    }
    (this.control ?? this).prepend(this.chips);
    this.append(this.status);
    const initial = this.options.filter((o) => o.getAttribute("aria-selected") === "true").map((o) => o.dataset.value ?? "");
    this.chosen = this.multiple ? initial : initial.slice(0, 1);
    this.paint();
    input.addEventListener("input", this.onInput);
    input.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("focusout", this.onFocusOut);
    this.control?.addEventListener("click", this.onControlClick);
    this.chips.addEventListener("click", this.onChipClick);
    list.addEventListener("mousedown", this.onListMouseDown);
    list.addEventListener("click", this.onListClick);
    list.addEventListener("pointermove", this.onPointerMove);
    document.addEventListener("pointerdown", this.onOutside);
    if (this.hasAttribute("data-open")) this.open();
  }
  disconnectedCallback() {
    this.input?.removeEventListener("input", this.onInput);
    this.input?.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("focusout", this.onFocusOut);
    this.control?.removeEventListener("click", this.onControlClick);
    this.chips.removeEventListener("click", this.onChipClick);
    this.list?.removeEventListener("mousedown", this.onListMouseDown);
    this.list?.removeEventListener("click", this.onListClick);
    this.list?.removeEventListener("pointermove", this.onPointerMove);
    document.removeEventListener("pointerdown", this.onOutside);
    this.popEscape?.();
    this.popEscape = null;
  }
  get input() {
    return this.querySelector(".uk-combobox__input");
  }
  get list() {
    return this.querySelector(".uk-combobox__list");
  }
  get control() {
    return this.querySelector(".uk-combobox__control");
  }
  get empty() {
    return this.querySelector(".uk-combobox__empty");
  }
  get options() {
    return [
      ...this.querySelectorAll('[role="option"], li[data-value]')
    ];
  }
  get multiple() {
    return this.hasAttribute("multiple");
  }
  get isOpen() {
    return this.hasAttribute("data-open");
  }
  get values() {
    return [...this.chosen];
  }
  set values(values) {
    this.chosen = this.multiple ? [...values] : values.slice(0, 1);
    this.paint();
  }
  open() {
    const input = this.input;
    if (this.isOpen && this.popEscape) return;
    if (!input || input.disabled) return;
    this.setAttribute("data-open", "");
    input.setAttribute("aria-expanded", "true");
    this.popEscape ??= pushEscape(() => {
      if (!this.isOpen) return false;
      this.close();
    });
    this.filter();
    this.setActive(
      this.visible.find((o) => this.chosen.includes(o.dataset.value ?? "")) ?? this.visible[0] ?? null
    );
  }
  close() {
    this.removeAttribute("data-open");
    this.input?.setAttribute("aria-expanded", "false");
    this.input?.removeAttribute("aria-activedescendant");
    this.popEscape?.();
    this.popEscape = null;
    this.setActive(null);
    this.typed = false;
    this.paintInput();
    this.filter();
  }
  get visible() {
    return this.options.filter((o) => !o.hidden && !this.isDisabled(o));
  }
  isDisabled(option) {
    return option.getAttribute("aria-disabled") === "true";
  }
  labelOf(option) {
    return option.dataset.label ?? option.textContent?.trim() ?? "";
  }
  optionFor(value) {
    return this.options.find((o) => o.dataset.value === value);
  }
  filter() {
    const query = this.typed ? this.input?.value.trim().toLowerCase() ?? "" : "";
    for (const option of this.options) {
      const text = `${this.labelOf(option)} ${option.dataset.keywords ?? ""}`;
      option.hidden = query !== "" && !text.toLowerCase().includes(query);
    }
    const shown = this.options.filter((o) => !o.hidden).length;
    const empty = this.empty;
    if (empty) empty.hidden = shown > 0 || !this.isOpen;
    this.status.textContent = !this.isOpen ? "" : shown === 0 ? empty?.textContent ?? "No matches" : `${shown} ${shown === 1 ? "option" : "options"}`;
    if (this.active && (this.active.hidden || !this.isOpen)) {
      this.setActive(this.isOpen ? this.visible[0] ?? null : null);
    } else if (!this.active && this.isOpen) {
      this.setActive(this.visible[0] ?? null);
    }
  }
  setActive(option) {
    for (const o of this.options)
      o.toggleAttribute("data-active", o === option);
    this.active = option;
    const input = this.input;
    if (option) {
      input?.setAttribute("aria-activedescendant", option.id);
      this.reveal(option);
    } else {
      input?.removeAttribute("aria-activedescendant");
    }
  }
  reveal(option) {
    const list = this.list;
    if (!list) return;
    const top = option.offsetTop;
    const bottom = top + option.offsetHeight;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (bottom > list.scrollTop + list.clientHeight)
      list.scrollTop = bottom - list.clientHeight;
  }
  move(delta) {
    const visible = this.visible;
    if (!visible.length) return;
    const at = this.active ? visible.indexOf(this.active) : -1;
    const next = at < 0 ? delta > 0 ? 0 : visible.length - 1 : at + delta;
    this.setActive(visible[(next + visible.length) % visible.length] ?? null);
  }
  pick(option) {
    const value = option?.dataset.value;
    if (!option || value === void 0 || this.isDisabled(option)) return;
    const before = this.chosen.join("\n");
    if (this.multiple) {
      this.chosen = this.chosen.includes(value) ? this.chosen.filter((v) => v !== value) : [...this.chosen, value];
      this.typed = false;
      if (this.input) this.input.value = "";
      this.paint();
      this.filter();
      this.setActive(option.hidden ? null : option);
    } else {
      this.chosen = [value];
      this.close();
      this.paint();
    }
    if (before !== this.chosen.join("\n")) this.emit();
  }
  removeValue(value) {
    this.chosen = this.chosen.filter((v) => v !== value);
    this.paint();
    this.emit();
    this.input?.focus();
  }
  emit() {
    this.dispatchEvent(
      new CustomEvent("uk-change", {
        bubbles: true,
        detail: { values: this.values }
      })
    );
  }
  paintInput() {
    const input = this.input;
    if (!input) return;
    const first = this.chosen[0];
    const option = first === void 0 ? void 0 : this.optionFor(first);
    input.value = this.multiple || !option ? "" : this.labelOf(option);
  }
  paint() {
    for (const option of this.options) {
      option.setAttribute(
        "aria-selected",
        String(this.chosen.includes(option.dataset.value ?? ""))
      );
    }
    this.paintInput();
    this.chips.replaceChildren(
      ...(this.multiple ? this.chosen : []).map((value) => {
        const option = this.optionFor(value);
        const label = option ? this.labelOf(option) : value;
        return el(
          "span",
          { class: "uk-chip uk-combobox__chip", "data-value": value },
          label,
          el(
            "button",
            {
              type: "button",
              class: "uk-combobox__chip-remove",
              "aria-label": `Remove ${label}`,
              "data-value": value,
              ...this.input?.disabled ? { disabled: "" } : {}
            },
            el("span", {
              class: "uk-icon uk-icon--sm",
              "data-icon": "x",
              "aria-hidden": "true"
            })
          )
        );
      })
    );
    for (const stale of this.querySelectorAll(".uk-combobox__value")) {
      stale.remove();
    }
    const name = this.getAttribute("name");
    if (!name) return;
    const disabled = this.input?.disabled ?? false;
    for (const value of this.chosen.length ? this.chosen : this.multiple ? [] : [""]) {
      const hidden = el("input", {
        type: "hidden",
        class: "uk-combobox__value",
        name,
        value
      });
      hidden.disabled = disabled;
      this.append(hidden);
    }
  }
  onInput = () => {
    this.typed = true;
    if (!this.isOpen) this.open();
    this.filter();
    this.setActive(this.visible[0] ?? null);
  };
  onKeyDown = (event) => {
    if (event.isComposing) return;
    if (matches(event, "arrowdown") || matches(event, "alt+arrowdown")) {
      event.preventDefault();
      if (this.isOpen) this.move(1);
      else this.open();
    } else if (matches(event, "arrowup") || matches(event, "alt+arrowup")) {
      event.preventDefault();
      if (this.isOpen) this.move(-1);
      else {
        this.open();
        this.setActive(this.visible[this.visible.length - 1] ?? null);
      }
    } else if (this.isOpen && matches(event, "home")) {
      event.preventDefault();
      this.setActive(this.visible[0] ?? null);
    } else if (this.isOpen && matches(event, "end")) {
      event.preventDefault();
      this.setActive(this.visible[this.visible.length - 1] ?? null);
    } else if (this.isOpen && matches(event, "enter")) {
      event.preventDefault();
      this.pick(this.active);
    } else if (this.isOpen && matches(event, "escape")) {
      event.preventDefault();
      event.stopPropagation();
      this.close();
    } else if (matches(event, "backspace") && this.multiple && this.input?.value === "") {
      const last = this.chosen[this.chosen.length - 1];
      if (last !== void 0) this.removeValue(last);
    }
  };
  onFocusOut = (event) => {
    if (!this.contains(event.relatedTarget)) this.close();
  };
  onOutside = (event) => {
    if (this.isOpen && !this.contains(event.target)) this.close();
  };
  onControlClick = (event) => {
    const target = event.target;
    if (target.closest(".uk-combobox__chip-remove")) return;
    if (this.isOpen && target.closest(".uk-icon")) {
      this.close();
      this.input?.focus();
      return;
    }
    this.input?.focus();
    this.open();
  };
  onChipClick = (event) => {
    const button = event.target.closest(
      ".uk-combobox__chip-remove"
    );
    if (button?.dataset.value !== void 0)
      this.removeValue(button.dataset.value);
  };
  onListMouseDown = (event) => {
    event.preventDefault();
  };
  onListClick = (event) => {
    const option = event.target.closest(
      '[role="option"]'
    );
    this.pick(option);
  };
  onPointerMove = (event) => {
    const option = event.target.closest(
      '[role="option"]'
    );
    if (option && option !== this.active && !this.isDisabled(option)) {
      this.setActive(option);
    }
  };
};
define("uk-combobox", UkCombobox);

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
  observer = null;
  refreshQueued = false;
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
    if (!this.querySelector(".uk-palette__empty")) {
      list.after(
        el(
          "p",
          { class: "uk-palette__empty", role: "status", hidden: "" },
          "No matches"
        )
      );
    }
    this.observer ??= new MutationObserver(() => {
      if (this.refreshQueued) return;
      this.refreshQueued = true;
      queueMicrotask(() => {
        this.refreshQueued = false;
        this.filter();
      });
    });
    this.observer.observe(list, { childList: true, subtree: true });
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
    this.observer?.disconnect();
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
      heading.setAttribute("role", "presentation");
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
    if (button.hasAttribute("data-confirm") && !button.querySelector(".uk-btn__label")) {
      const label = el("span", { class: "uk-btn__label" });
      label.append(
        ...[...button.childNodes].filter((node2) => node2 !== this.ring)
      );
      button.append(label);
    }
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
    if (this.button) disarm(this.button);
    delete this.button?.dataset.done;
    this.setProgress(0);
  }
  setProgress(p) {
    this.button?.style.setProperty(
      "--uk-hold-progress",
      String(Math.max(0, Math.min(1, p)))
    );
  }
  get confirming() {
    return !!this.button?.hasAttribute("data-confirm");
  }
  get armed() {
    return this.button?.dataset.state === "armed";
  }
  press() {
    const button = this.button;
    if (!button || button.disabled || this.timer) return;
    if (this.confirming && !this.armed) {
      if (!button.hasAttribute("data-done"))
        arm(button, button.dataset.confirm || "Press again");
      return;
    }
    this.start();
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
    if (this.confirming && !this.armed) {
      this.setProgress(0);
      return;
    }
    button.dataset.done = "";
    this.setProgress(1);
    if (this.confirming) disarm(button);
    this.dispatchEvent(new CustomEvent("uk-hold", { bubbles: true }));
    if (this.confirming)
      button.dispatchEvent(
        new CustomEvent("uk-confirm", { bubbles: true, detail: { button } })
      );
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
    this.press();
  };
  onKeyDown = (event) => {
    if (event.key !== " " && event.key !== "Enter") return;
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) this.press();
  };
  /** A plain click is not a hold. */
  swallowClick = (event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  };
};
define("uk-hold-button", HoldButton);

// src/components/composer/composer.ts
function formatSize(bytes) {
  if (bytes < 1024) return `${Math.max(0, Math.round(bytes))} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb < 10 ? kb.toFixed(1) : Math.round(kb)} KB`;
  const mb = kb / 1024;
  return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}
function parseCommands(raw) {
  return (raw ?? "").split(",").map((part) => part.trim()).filter(Boolean).map((part) => {
    const [name = "", ...rest] = part.split("=");
    return {
      name: name.trim().startsWith("/") ? name.trim() : `/${name.trim()}`,
      hint: rest.join("=").trim()
    };
  });
}
var Composer = class extends HTMLElement {
  static observedAttributes = ["hold", "sending", "maxlength"];
  files = [];
  input;
  list;
  sendBtn;
  label;
  hint;
  count;
  menu = el("ul", {
    class: "uk-composer__commands",
    role: "listbox",
    "aria-label": "Commands",
    hidden: "",
    id: nextId("uk-composer-cmds")
  });
  live = el("div", {
    class: "uk-sr-only",
    role: "status",
    "aria-live": "polite"
  });
  matchesNow = [];
  active = 0;
  popEscape = null;
  ready = false;
  connectedCallback() {
    this.classList.add("uk-composer");
    this.build();
    this.input.addEventListener("input", this.onInput);
    this.input.addEventListener("keydown", this.onKeyDown);
    this.input.addEventListener("blur", this.closeMenu);
    this.list.addEventListener("click", this.onListClick);
    this.menu.addEventListener("mousedown", this.onMenuDown);
    this.addEventListener("uk-hold", this.onHold);
    this.sendBtn.addEventListener("click", this.onSendClick);
    this.ready = true;
    this.sync();
    if (this.input.value.startsWith("/")) this.updateMenu();
  }
  disconnectedCallback() {
    this.input.removeEventListener("input", this.onInput);
    this.input.removeEventListener("keydown", this.onKeyDown);
    this.input.removeEventListener("blur", this.closeMenu);
    this.list.removeEventListener("click", this.onListClick);
    this.menu.removeEventListener("mousedown", this.onMenuDown);
    this.removeEventListener("uk-hold", this.onHold);
    this.sendBtn.removeEventListener("click", this.onSendClick);
    this.closeMenu();
    this.ready = false;
  }
  attributeChangedCallback() {
    if (this.ready) this.sync();
  }
  get value() {
    return this.input.value;
  }
  set value(text) {
    this.input.value = text;
    this.sync();
  }
  get attachments() {
    return [...this.files];
  }
  get sending() {
    return this.hasAttribute("sending");
  }
  set sending(on) {
    this.toggleAttribute("sending", on);
  }
  focus(options) {
    this.input.focus(options);
  }
  addAttachment(file) {
    this.files.push({ name: file.name, size: file.size });
    this.renderAttachments();
    this.say(`Attached ${file.name}`);
    this.sync();
  }
  send() {
    if (!this.canSend) return;
    const detail = {
      text: this.input.value.trim(),
      attachments: this.attachments
    };
    const sent = this.dispatchEvent(
      new CustomEvent("uk-send", {
        bubbles: true,
        cancelable: true,
        detail
      })
    );
    this.holdButton?.reset();
    if (!sent) return;
    this.input.value = "";
    this.files = [];
    this.renderAttachments();
    this.closeMenu();
    this.sync();
  }
  get hold() {
    return this.hasAttribute("hold");
  }
  get holdButton() {
    return this.sendBtn.closest("uk-hold-button");
  }
  get canSend() {
    return !this.sending && (this.input.value.trim() !== "" || this.files.length > 0);
  }
  build() {
    let input = this.querySelector(".uk-composer__input");
    if (!input) {
      input = el("textarea", {
        class: "uk-composer__input",
        rows: "1",
        placeholder: "Reply to the agent",
        "aria-label": "Reply"
      });
      this.append(input);
    }
    this.input = input;
    if (!input.hasAttribute("aria-label") && !input.id) {
      input.setAttribute("aria-label", "Reply");
    }
    input.setAttribute("aria-controls", this.menu.id);
    input.setAttribute("aria-autocomplete", "list");
    let list = this.querySelector(".uk-composer__attachments");
    if (!list) {
      list = el("ul", {
        class: "uk-composer__attachments",
        "aria-label": "Attachments"
      });
      this.insertBefore(list, input);
    }
    this.list = list;
    for (const chip of this.files.length === 0 ? list.querySelectorAll(".uk-composer__file") : []) {
      this.files.push({
        name: chip.querySelector(".uk-composer__name")?.textContent ?? "",
        size: Number(chip.dataset.size) || 0
      });
    }
    let bar = this.querySelector(".uk-composer__bar");
    if (!bar) {
      bar = el(
        "div",
        { class: "uk-composer__bar" },
        el("span", { class: "uk-composer__hint" }),
        el("span", { class: "uk-composer__count" }),
        el(
          "button",
          { class: "uk-btn uk-btn--primary uk-composer__send", type: "button" },
          el("span", { class: "uk-composer__send-label" })
        )
      );
      this.append(bar);
    }
    this.hint = bar.querySelector(".uk-composer__hint") ?? bar.appendChild(el("span", { class: "uk-composer__hint" }));
    this.count = bar.querySelector(".uk-composer__count") ?? bar.appendChild(el("span", { class: "uk-composer__count" }));
    this.sendBtn = bar.querySelector(
      ".uk-composer__send"
    );
    let label = this.sendBtn.querySelector(
      ".uk-composer__send-label"
    );
    if (!label) {
      for (const node2 of [...this.sendBtn.childNodes]) {
        if (node2.nodeType === Node.TEXT_NODE) node2.remove();
      }
      label = this.sendBtn.appendChild(
        el("span", { class: "uk-composer__send-label" })
      );
    }
    this.label = label;
    this.append(this.menu, this.live);
    this.renderAttachments();
  }
  sync() {
    const hold = this.hold;
    const wrapper = this.holdButton;
    if (hold && !wrapper) {
      const holder = document.createElement("uk-hold-button");
      const parent = this.sendBtn.parentNode;
      const next = this.sendBtn.nextSibling;
      holder.append(this.sendBtn);
      parent.insertBefore(holder, next);
    } else if (!hold && wrapper) {
      const btn = this.sendBtn;
      wrapper.replaceWith(btn);
      btn.classList.remove("uk-hold");
      btn.removeAttribute("aria-describedby");
      btn.removeAttribute("data-done");
      btn.querySelector(".uk-hold__ring")?.remove();
    }
    const sending = this.sending;
    this.label.textContent = sending ? "Sending\u2026" : hold ? "Hold to send" : "Send";
    this.sendBtn.disabled = !this.canSend;
    this.dataset.sending = String(sending);
    this.input.readOnly = sending;
    this.input.toggleAttribute("aria-busy", sending);
    this.hint.textContent = hold ? "Hold the button to send" : `${comboLabel("mod+enter")} to send \xB7 Enter for a new line`;
    const max = Number(this.getAttribute("maxlength"));
    if (max > 0) {
      this.input.maxLength = max;
      const used = this.input.value.length;
      const near = used >= max * 0.9;
      this.count.hidden = false;
      this.count.dataset.level = near ? "high" : "ok";
      this.count.textContent = `${used} / ${max}${near ? " \xB7 near limit" : ""}`;
    } else {
      this.input.removeAttribute("maxlength");
      this.count.hidden = true;
      this.count.textContent = "";
    }
    this.autosize();
  }
  autosize() {
    const input = this.input;
    input.style.height = "auto";
    if (input.scrollHeight > 0) input.style.height = `${input.scrollHeight}px`;
  }
  say(text) {
    this.live.textContent = text;
  }
  renderAttachments() {
    this.list.hidden = this.files.length === 0;
    this.list.replaceChildren(
      ...this.files.map(
        (file, i) => el(
          "li",
          { class: "uk-composer__file", "data-index": String(i) },
          el("span", {
            class: "uk-icon uk-icon--sm",
            "data-icon": "attach",
            "aria-hidden": "true"
          }),
          el("span", { class: "uk-composer__name" }, file.name),
          el("span", { class: "uk-composer__size" }, formatSize(file.size)),
          el(
            "button",
            {
              class: "uk-composer__remove",
              type: "button",
              "aria-label": `Remove ${file.name}`
            },
            el("span", {
              class: "uk-icon uk-icon--sm",
              "data-icon": "x",
              "aria-hidden": "true"
            })
          )
        )
      )
    );
  }
  onListClick = (event) => {
    const button = event.target.closest(
      ".uk-composer__remove"
    );
    const item = button?.closest(".uk-composer__file");
    if (!item) return;
    const [removed] = this.files.splice(Number(item.dataset.index), 1);
    this.renderAttachments();
    if (removed) this.say(`Removed ${removed.name}`);
    this.sync();
    this.input.focus();
  };
  onSendClick = () => {
    if (!this.hold) this.send();
  };
  onHold = () => {
    this.send();
  };
  onInput = () => {
    this.sync();
    this.updateMenu();
  };
  onKeyDown = (event) => {
    if (event.isComposing) return;
    if (!this.menu.hidden) {
      const n = this.matchesNow.length;
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const step = event.key === "ArrowDown" ? 1 : -1;
        this.setActive((this.active + step + n) % n);
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
        event.preventDefault();
        this.choose(this.active);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        this.closeMenu();
        return;
      }
    }
    if (matches(event, "mod+enter")) {
      event.preventDefault();
      if (!this.hold) this.send();
    }
  };
  updateMenu() {
    const value = this.input.value;
    const commands = parseCommands(this.getAttribute("data-commands"));
    if (!value.startsWith("/") || /\s/.test(value) || commands.length === 0) {
      this.closeMenu();
      return;
    }
    const typed = value.toLowerCase();
    this.matchesNow = commands.filter(
      (c) => c.name.toLowerCase().startsWith(typed)
    );
    if (this.matchesNow.length === 0) {
      this.closeMenu();
      return;
    }
    const wasOpen = !this.menu.hidden;
    this.menu.replaceChildren(
      ...this.matchesNow.map(
        (c, i) => el(
          "li",
          {
            class: "uk-composer__command",
            role: "option",
            id: `${this.menu.id}-${i}`,
            "data-index": String(i)
          },
          el("span", { class: "uk-composer__cmd-name" }, c.name),
          el("span", { class: "uk-composer__cmd-hint" }, c.hint)
        )
      )
    );
    this.menu.hidden = false;
    this.setActive(0);
    if (!wasOpen) {
      this.popEscape = pushEscape(() => {
        if (this.menu.hidden) return false;
        this.closeMenu();
        return true;
      });
      this.say(
        `${this.matchesNow.length} commands. Up and down to choose, Enter to insert.`
      );
    }
  }
  setActive(index) {
    this.active = index;
    this.menu.querySelectorAll('[role="option"]').forEach((node2, i) => {
      node2.setAttribute("aria-selected", String(i === index));
    });
    this.input.setAttribute(
      "aria-activedescendant",
      `${this.menu.id}-${index}`
    );
  }
  choose(index) {
    const command = this.matchesNow[index];
    if (!command) return;
    this.input.value = `${command.name} `;
    this.closeMenu();
    this.sync();
    this.input.focus();
  }
  onMenuDown = (event) => {
    event.preventDefault();
    const item = event.target.closest(
      "[data-index]"
    );
    if (item) this.choose(Number(item.dataset.index));
  };
  closeMenu = () => {
    this.menu.hidden = true;
    this.menu.replaceChildren();
    this.matchesNow = [];
    this.input?.removeAttribute("aria-activedescendant");
    this.popEscape?.();
    this.popEscape = null;
  };
};
define("uk-composer", Composer);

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
    const active2 = this.list()?.getAttribute("filter");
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
          "aria-pressed": String(active2 === key)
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

// src/components/counter-badge/counter-badge.ts
function formatCount(count, max, showZero = false) {
  if (!(count > 0)) return showZero ? "0" : "";
  return max > 0 && count > max ? `${max}+` : String(count);
}
var CounterBadge = class extends HTMLElement {
  static observedAttributes = ["count", "max", "label", "show-zero", "tone"];
  connectedCallback() {
    this.render();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  render() {
    const raw = Number(this.getAttribute("count"));
    const count = Number.isFinite(raw) && raw > 0 ? Math.floor(raw) : 0;
    const maxAttr = this.getAttribute("max");
    const max = maxAttr == null ? 99 : Number(maxAttr);
    const text = formatCount(count, max, this.hasAttribute("show-zero"));
    this.hidden = text === "";
    this.textContent = text;
    const tone = this.getAttribute("tone");
    if (tone) this.dataset.tone = tone;
    else delete this.dataset.tone;
    const label = this.getAttribute("label");
    this.setAttribute("role", "img");
    this.setAttribute(
      "aria-label",
      label ? `${count} ${label}` : String(count)
    );
  }
};
define("uk-counter-badge", CounterBadge);

// src/components/dialog/dialog.ts
var SIZES = ["sm", "md", "lg"];
var UkDialog = class extends HTMLElement {
  opener = null;
  input = null;
  confirmButton = null;
  get dialog() {
    return this.querySelector("dialog");
  }
  connectedCallback() {
    whenParsed(() => {
      const { dialog } = this;
      if (!dialog) return;
      const size = this.getAttribute("size");
      if (size && SIZES.includes(size))
        dialog.classList.add(`uk-dialog--${size}`);
      dialog.addEventListener("close", this.onClose);
      dialog.addEventListener("click", this.onClick);
      this.setupConfirm();
    });
  }
  disconnectedCallback() {
    this.dialog?.removeEventListener("close", this.onClose);
    this.dialog?.removeEventListener("click", this.onClick);
    this.input?.removeEventListener("input", this.syncConfirm);
  }
  get isOpen() {
    return !!this.dialog?.hasAttribute("open");
  }
  open(opener = null) {
    const { dialog } = this;
    if (!dialog || this.isOpen) return;
    this.opener = opener ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    dialog.returnValue = "";
    if (this.input) this.input.value = "";
    this.syncConfirm();
    if (typeof dialog.showModal === "function") dialog.showModal();
    else dialog.setAttribute("open", "");
    (this.input ?? dialog.querySelector("[autofocus]"))?.focus();
  }
  close(returnValue = "") {
    const { dialog } = this;
    if (!dialog || !this.isOpen) return;
    if (typeof dialog.close === "function") {
      dialog.close(returnValue);
    } else {
      dialog.returnValue = returnValue;
      dialog.removeAttribute("open");
      dialog.dispatchEvent(new Event("close"));
    }
  }
  setupConfirm() {
    const text = this.getAttribute("confirm-text");
    const { dialog } = this;
    if (!text || !dialog) return;
    this.confirmButton = dialog.querySelector("[data-dialog-confirm]");
    this.input = dialog.querySelector("[data-confirm-input]");
    if (!this.input) {
      const id = nextId("uk-confirm");
      this.input = el("input", {
        class: "uk-dialog__confirm-input",
        id,
        type: "text",
        autocomplete: "off",
        spellcheck: "false",
        "data-confirm-input": ""
      });
      const label = el(
        "label",
        { class: "uk-dialog__confirm-label", for: id },
        "Type ",
        el("code", {}, text),
        " to confirm"
      );
      (dialog.querySelector(".uk-dialog__body") ?? dialog).append(
        label,
        this.input
      );
    }
    this.input.addEventListener("input", this.syncConfirm);
    this.syncConfirm();
  }
  syncConfirm = () => {
    const text = this.getAttribute("confirm-text");
    if (!text || !this.confirmButton || !this.input) return;
    const ok = this.input.value === text;
    this.confirmButton.disabled = !ok;
  };
  onClick = (event) => {
    const target = event.target;
    if (target === this.dialog) return this.close("dismiss");
    const button = target.closest("[data-dialog-close]");
    if (button && !button.disabled) this.close(button.value);
  };
  onClose = () => {
    const opener = this.opener;
    this.opener = null;
    if (opener?.isConnected) opener.focus();
    this.dispatchEvent(
      new CustomEvent("uk-close", {
        detail: { returnValue: this.dialog?.returnValue ?? "" },
        bubbles: true
      })
    );
  };
};
function onTriggerClick(event) {
  const trigger = event.target.closest(
    "[data-dialog-open]"
  );
  if (!trigger) return;
  const host = document.getElementById(trigger.dataset.dialogOpen ?? "");
  if (host?.localName === "uk-dialog") {
    event.preventDefault();
    host.open(trigger);
  }
}
if (typeof document !== "undefined") {
  const root = document.documentElement;
  if (!root.hasAttribute("data-uk-dialogs")) {
    root.setAttribute("data-uk-dialogs", "");
    document.addEventListener("click", onTriggerClick);
  }
}
define("uk-dialog", UkDialog);

// src/components/segmented-control/segmented-control.ts
var SegmentedControl = class extends HTMLElement {
  static observedAttributes = ["value"];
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
    const initial = this.getAttribute("value");
    if (initial !== null) this.value = initial;
    this.place();
  }
  attributeChangedCallback() {
    const next = this.getAttribute("value");
    if (next !== null && this.isConnected) this.value = next;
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

// src/components/feedback/feedback.ts
var Banner = class extends HTMLElement {
  connectedCallback() {
    whenParsed(() => {
      if (!this.hasAttribute("dismissible")) return;
      if (!this.querySelector("[data-dismiss]")) {
        this.append(
          el(
            "button",
            {
              class: "uk-btn uk-btn--quiet uk-banner__dismiss",
              type: "button",
              "data-dismiss": "",
              "aria-label": "Dismiss"
            },
            el("span", {
              class: "uk-icon",
              "data-icon": "x",
              "aria-hidden": "true"
            })
          )
        );
      }
      this.addEventListener("click", this.onClick);
    });
  }
  disconnectedCallback() {
    this.removeEventListener("click", this.onClick);
  }
  dismiss() {
    if (this.hidden) return;
    this.hidden = true;
    this.dispatchEvent(new CustomEvent("uk-dismiss", { bubbles: true }));
  }
  onClick = (event) => {
    if (event.target.closest("[data-dismiss]")) this.dismiss();
  };
};
define("uk-banner", Banner);

// src/components/field/field.ts
var VALIDITY_KEYS = [
  ["valueMissing", "value-missing"],
  ["typeMismatch", "type-mismatch"],
  ["patternMismatch", "pattern-mismatch"],
  ["tooShort", "too-short"],
  ["tooLong", "too-long"],
  ["rangeUnderflow", "range-underflow"],
  ["rangeOverflow", "range-overflow"],
  ["stepMismatch", "step-mismatch"],
  ["badInput", "bad-input"],
  ["customError", "custom-error"]
];
function camel(name) {
  return name.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
}
var Field = class extends HTMLElement {
  message = "";
  own = /* @__PURE__ */ new Set();
  connectedCallback() {
    this.classList.add("uk-field");
    const control = this.control;
    if (!control) return;
    if (!control.id) control.id = nextId("uk-control");
    const label = this.querySelector("label");
    if (label && !label.htmlFor && !label.contains(control)) {
      label.htmlFor = control.id;
    }
    const hint = this.querySelector(".uk-field__hint");
    if (hint) {
      if (!hint.id) hint.id = nextId("uk-hint");
      this.own.add(hint.id);
    }
    const error = this.errorEl;
    if (error) {
      if (!error.id) error.id = nextId("uk-error");
      this.own.add(error.id);
    }
    if (this.hasAttribute("data-invalid") || control.getAttribute("aria-invalid") === "true") {
      this.message = error?.querySelector(".uk-field__message")?.textContent ?? error?.textContent?.trim() ?? "";
      this.render(true);
    } else {
      this.render(false);
    }
    control.addEventListener("blur", this.onBlur);
    control.addEventListener("input", this.onInput);
    control.addEventListener("change", this.onInput);
    control.addEventListener("invalid", this.onInvalid);
  }
  disconnectedCallback() {
    const control = this.control;
    control?.removeEventListener("blur", this.onBlur);
    control?.removeEventListener("input", this.onInput);
    control?.removeEventListener("change", this.onInput);
    control?.removeEventListener("invalid", this.onInvalid);
  }
  get control() {
    return this.querySelector(
      'input:not([type="hidden"]), select, textarea'
    );
  }
  get errorEl() {
    return this.querySelector(".uk-field__error");
  }
  get invalid() {
    return this.hasAttribute("data-invalid");
  }
  /** Validates now; returns true when the control is valid. */
  validate() {
    const control = this.control;
    if (!control || typeof control.validity === "undefined") return true;
    if (control.validity.valid) {
      this.clearError();
      return true;
    }
    this.setError(this.messageFor(control));
    return false;
  }
  /** Shows `text` as the error, for example one returned by the server. */
  setError(text) {
    this.message = text;
    this.render(true);
  }
  clearError() {
    this.message = "";
    this.render(false);
  }
  messageFor(control) {
    for (const [key, name] of VALIDITY_KEYS) {
      if (!control.validity[key]) continue;
      const custom = this.dataset[camel(`error-${name}`)] ?? control.dataset[camel(`error-${name}`)];
      if (custom) return custom;
    }
    return this.dataset.error ?? control.dataset.error ?? control.validationMessage;
  }
  render(invalid) {
    const control = this.control;
    if (!control) return;
    this.toggleAttribute("data-invalid", invalid);
    if (invalid) control.setAttribute("aria-invalid", "true");
    else control.removeAttribute("aria-invalid");
    let error = this.errorEl;
    if (invalid && !error) {
      error = el("p", { class: "uk-field__error" });
      error.id = nextId("uk-error");
      this.own.add(error.id);
      this.append(error);
    }
    if (error) {
      if (invalid) {
        const text = this.message || "Check this value.";
        let msg = error.querySelector(".uk-field__message");
        if (!msg) {
          error.replaceChildren(
            el("span", {
              class: "uk-icon",
              "data-icon": "warning",
              "aria-hidden": "true"
            }),
            el("span", { class: "uk-field__message" })
          );
          msg = error.querySelector(".uk-field__message");
        }
        if (msg && msg.textContent !== text) msg.textContent = text;
      }
      error.hidden = !invalid;
    }
    this.describe(control, invalid);
  }
  describe(control, invalid) {
    const outside = (control.getAttribute("aria-describedby") ?? "").split(/\s+/).filter((id) => id && !this.own.has(id));
    const hint = this.querySelector(".uk-field__hint");
    const ids = [...outside];
    if (hint?.id) ids.push(hint.id);
    if (invalid && this.errorEl?.id) ids.push(this.errorEl.id);
    if (ids.length) control.setAttribute("aria-describedby", ids.join(" "));
    else control.removeAttribute("aria-describedby");
  }
  onBlur = () => {
    this.validate();
  };
  onInput = () => {
    if (this.invalid) this.validate();
  };
  onInvalid = (event) => {
    event.preventDefault();
    const control = this.control;
    if (!control) return;
    this.setError(this.messageFor(control));
    const first = [...control.form?.elements ?? []].find(
      (e) => "validity" in e && !e.validity.valid
    );
    if (first === control) control.focus();
  };
};
define("uk-field", Field);

// src/components/file-tree/file-tree.ts
var TYPEAHEAD_MS = 600;
var FileTree = class extends HTMLElement {
  typed = "";
  typedTimer = null;
  connectedCallback() {
    for (const item of this.items) {
      item.tabIndex = -1;
      if (this.isFolder(item)) {
        const group = this.group(item);
        if (group) group.hidden = item.getAttribute("aria-expanded") !== "true";
        this.ensureCount(item);
      }
    }
    const first = this.querySelector(
      '[role="treeitem"][aria-selected="true"]'
    ) ?? this.visible[0];
    if (first) first.tabIndex = 0;
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("click", this.onClick);
  }
  disconnectedCallback() {
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("click", this.onClick);
    if (this.typedTimer) clearTimeout(this.typedTimer);
    this.typedTimer = null;
  }
  get items() {
    return [...this.querySelectorAll('[role="treeitem"]')];
  }
  /** Items whose ancestors are all expanded, in reading order. */
  get visible() {
    return this.items.filter(
      (item) => !item.parentElement?.closest('[role="group"][hidden]')
    );
  }
  get selected() {
    const item = this.querySelector(
      '[role="treeitem"][aria-selected="true"]'
    );
    return item?.dataset.path ?? null;
  }
  select(path) {
    const item = this.items.find((i) => i.dataset.path === path);
    if (item && !this.isFolder(item)) this.choose(item);
  }
  expand(path, open = true) {
    const item = this.items.find((i) => i.dataset.path === path);
    if (item && this.isFolder(item)) this.setOpen(item, open);
  }
  isFolder(item) {
    return item.hasAttribute("aria-expanded");
  }
  group(item) {
    return item.querySelector(':scope > [role="group"]');
  }
  nameOf(item) {
    return (item.querySelector(":scope > .uk-tree__row .uk-tree__name")?.textContent ?? item.dataset.path ?? "").trim();
  }
  ensureCount(folder) {
    const row = folder.querySelector(":scope > .uk-tree__row");
    if (!row || row.querySelector(".uk-tree__count")) return;
    const n = folder.querySelectorAll('[role="treeitem"][data-status]').length;
    if (n === 0) return;
    row.append(el("span", { class: "uk-tree__count" }, `${n} changed`));
  }
  setOpen(item, open) {
    item.setAttribute("aria-expanded", String(open));
    const group = this.group(item);
    if (group) group.hidden = !open;
  }
  focusItem(item) {
    if (!item) return;
    for (const other of this.items) other.tabIndex = other === item ? 0 : -1;
    item.focus();
    item.scrollIntoView?.({ block: "nearest" });
  }
  choose(item) {
    for (const other of this.items) other.removeAttribute("aria-selected");
    item.setAttribute("aria-selected", "true");
    this.focusItem(item);
    this.dispatchEvent(
      new CustomEvent("uk-select", {
        bubbles: true,
        detail: { path: item.dataset.path ?? this.nameOf(item) }
      })
    );
  }
  activate(item) {
    if (this.isFolder(item)) {
      this.setOpen(item, item.getAttribute("aria-expanded") !== "true");
      this.focusItem(item);
    } else {
      this.choose(item);
    }
  }
  onClick = (event) => {
    const item = event.target.closest(
      '[role="treeitem"]'
    );
    if (item && this.contains(item)) this.activate(item);
  };
  onKeyDown = (event) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const item = event.target.closest(
      '[role="treeitem"]'
    );
    if (!item) return;
    const visible = this.visible;
    const at = visible.indexOf(item);
    const folder = this.isFolder(item);
    const open = item.getAttribute("aria-expanded") === "true";
    let handled = true;
    switch (event.key) {
      case "ArrowDown":
        this.focusItem(visible[Math.min(at + 1, visible.length - 1)]);
        break;
      case "ArrowUp":
        this.focusItem(visible[Math.max(at - 1, 0)]);
        break;
      case "Home":
        this.focusItem(visible[0]);
        break;
      case "End":
        this.focusItem(visible[visible.length - 1]);
        break;
      case "ArrowRight":
        if (folder && !open) this.setOpen(item, true);
        else if (folder) this.focusItem(visible[at + 1]);
        break;
      case "ArrowLeft":
        if (folder && open) this.setOpen(item, false);
        else
          this.focusItem(
            item.parentElement?.closest('[role="treeitem"]') ?? void 0
          );
        break;
      case "Enter":
      case " ":
        this.activate(item);
        break;
      default:
        handled = this.typeahead(event, visible, at);
    }
    if (handled) event.preventDefault();
  };
  typeahead(event, visible, at) {
    if (event.key.length !== 1 || isTyping(event)) return false;
    this.typed += event.key.toLowerCase();
    if (this.typedTimer) clearTimeout(this.typedTimer);
    this.typedTimer = setTimeout(() => {
      this.typed = "";
    }, TYPEAHEAD_MS);
    const start = this.typed.length === 1 ? at + 1 : at;
    for (let i = 0; i < visible.length; i += 1) {
      const candidate = visible[(start + i) % visible.length];
      if (this.nameOf(candidate).toLowerCase().startsWith(this.typed)) {
        this.focusItem(candidate);
        break;
      }
    }
    return true;
  }
};
define("uk-file-tree", FileTree);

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

// src/components/icon/names.ts
var ICON_NAMES = [
  "check",
  "x",
  "plus",
  "minus",
  "chevron-down",
  "chevron-up",
  "chevron-left",
  "chevron-right",
  "arrow-right",
  "arrow-left",
  "arrow-up-right",
  "search",
  "filter",
  "more",
  "settings",
  "terminal",
  "file",
  "folder",
  "branch",
  "pull-request",
  "commit",
  "clock",
  "bell",
  "user",
  "server",
  "copy",
  "external",
  "trash",
  "edit",
  "play",
  "pause",
  "stop",
  "refresh",
  "lock",
  "eye",
  "link",
  "info",
  "warning",
  "sparkle",
  "send",
  "attach",
  "download",
  "upload",
  "sun",
  "moon",
  "dollar",
  "cpu",
  "message",
  "tool"
];

// src/components/input/input.ts
var NEAR_RATIO = 0.1;
var ANNOUNCE_DELAY = 600;
var UkTextarea = class extends HTMLElement {
  counter = null;
  live = null;
  timer;
  connectedCallback() {
    const area = this.area;
    if (!area) return;
    area.addEventListener("input", this.update);
    this.setup();
    this.update();
  }
  disconnectedCallback() {
    this.area?.removeEventListener("input", this.update);
    clearTimeout(this.timer);
  }
  get area() {
    return this.querySelector("textarea");
  }
  get maxRows() {
    const rows = Number(this.getAttribute("max-rows"));
    return Number.isFinite(rows) && rows > 0 ? rows : Infinity;
  }
  get limit() {
    const max = Number(this.area?.getAttribute("maxlength"));
    return Number.isFinite(max) && max > 0 ? max : 0;
  }
  /** Re-measures after a programmatic value change. */
  refresh() {
    this.update();
  }
  setup() {
    const area = this.area;
    if (!area || !this.limit) return;
    this.counter = this.querySelector(".uk-field__count");
    if (!this.counter) {
      this.counter = el("span", { class: "uk-field__count" });
      this.append(this.counter);
    }
    this.counter.setAttribute("aria-hidden", "true");
    this.live = el("span", {
      class: "uk-sr-only",
      role: "status",
      "aria-live": "polite"
    });
    this.append(this.live);
  }
  update = () => {
    this.grow();
    this.count();
  };
  grow() {
    const area = this.area;
    if (!area) return;
    const style = getComputedStyle(area);
    const line = parseFloat(style.lineHeight) || 20;
    const box = (...sides) => sides.reduce(
      (sum, s) => sum + (parseFloat(style.getPropertyValue(s)) || 0),
      0
    );
    const chrome = box("padding-top", "padding-bottom") + box("border-top-width", "border-bottom-width");
    const max = this.maxRows * line + chrome;
    area.style.height = "auto";
    if (!area.scrollHeight) {
      area.style.height = "";
      return;
    }
    const wanted = area.scrollHeight + box("border-top-width", "border-bottom-width");
    area.style.height = `${Math.min(wanted, max)}px`;
    area.style.overflowY = wanted > max ? "auto" : "hidden";
  }
  count() {
    const area = this.area;
    const counter = this.counter;
    if (!area || !counter) return;
    const max = this.limit;
    const used = area.value.length;
    const left = max - used;
    counter.textContent = `${used} / ${max}`;
    const near = left <= Math.max(1, Math.ceil(max * NEAR_RATIO));
    counter.toggleAttribute("data-near", near);
    counter.toggleAttribute("data-limit", left <= 0);
    clearTimeout(this.timer);
    if (!near) {
      if (this.live) this.live.textContent = "";
      return;
    }
    this.timer = setTimeout(() => {
      if (!this.live) return;
      this.live.textContent = left <= 0 ? "Character limit reached" : `${left} ${left === 1 ? "character" : "characters"} left`;
    }, ANNOUNCE_DELAY);
  }
};
define("uk-textarea", UkTextarea);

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
  const node2 = el(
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
    node2.append(el("span", { class: "uk-usage__level" }, LEVEL_TEXT[level]));
  }
  const at = resetsAt(win.resets, now);
  if (at != null) {
    const reset = el(
      "span",
      { class: "uk-usage__reset", "data-at": String(at) },
      formatAge(at - now)
    );
    reset.title = `Resets at ${new Date(at).toLocaleString()}`;
    node2.append(reset);
  }
  return node2;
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

// src/components/spend/spend.ts
var LEVEL_TEXT2 = { ok: "", warn: "getting close", high: "near limit" };
function money(amount, currency, locale, whole = false) {
  const digits = whole && Number.isInteger(amount) ? 0 : 2;
  try {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency,
      minimumFractionDigits: digits,
      maximumFractionDigits: digits
    }).format(amount);
  } catch {
    return `${amount.toFixed(digits)} ${currency}`;
  }
}
function num(value) {
  if (value === null || value.trim() === "") return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}
var SpendMeter = class extends HTMLElement {
  static observedAttributes = [
    "budget",
    "spent",
    "currency",
    "locale",
    "label",
    "breakdown"
  ];
  connectedCallback() {
    this.render();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  get breakdown() {
    try {
      const parsed = JSON.parse(
        this.getAttribute("breakdown") ?? "[]"
      );
      return Array.isArray(parsed) ? parsed.filter(
        (s) => s && typeof s.name === "string" && s.amount > 0
      ) : [];
    } catch {
      return [];
    }
  }
  set breakdown(value) {
    this.setAttribute("breakdown", JSON.stringify(value));
  }
  render() {
    const currency = this.getAttribute("currency") ?? "USD";
    const locale = this.getAttribute("locale") ?? void 0;
    const shares = this.breakdown;
    const sum = shares.reduce((t, s) => t + s.amount, 0);
    const spent = num(this.getAttribute("spent")) ?? sum;
    const budget = num(this.getAttribute("budget"));
    const hasBudget = budget !== null && budget > 0;
    const used = hasBudget ? spent / budget : 0;
    const over = hasBudget && spent > budget;
    const level = over ? "over" : usageLevel(used);
    this.classList.add("uk-spend");
    this.dataset.level = hasBudget ? level : "ok";
    const trend = this.querySelector(".uk-spend__trend");
    const figures = el(
      "p",
      { class: "uk-spend__figures" },
      el(
        "span",
        { class: "uk-spend__label" },
        this.getAttribute("label") ?? "Today"
      ),
      el("span", { class: "uk-spend__amount" }, money(spent, currency, locale))
    );
    if (hasBudget) {
      figures.append(
        " of ",
        el(
          "span",
          { class: "uk-spend__budget" },
          money(budget, currency, locale, true)
        ),
        " \xB7 ",
        el("span", { class: "uk-spend__pct" }, `${Math.round(used * 100)}%`)
      );
    }
    const parts = [figures];
    if (hasBudget) {
      const word = over ? `Over budget by ${money(spent - budget, currency, locale)}` : LEVEL_TEXT2[usageLevel(used)];
      if (word) parts.push(el("p", { class: "uk-spend__status" }, word));
      const bar = el(
        "div",
        {
          class: "uk-spend__bar",
          role: "meter",
          "aria-label": "Spend against budget",
          "aria-valuemin": "0",
          "aria-valuemax": String(budget),
          "aria-valuenow": String(Math.min(spent, budget)),
          "aria-valuetext": `${money(spent, currency, locale)} of ${money(budget, currency, locale, true)}`,
          style: `--uk-spend: ${Math.min(100, Math.round(used * 100))}%`
        },
        el("span", { class: "uk-spend__fill" })
      );
      parts.push(bar);
    }
    if (shares.length > 0) {
      const total = sum;
      parts.push(
        el(
          "div",
          {
            class: "uk-spend__stack",
            role: "img",
            "aria-label": `Spend by agent: ${shares.map((s) => `${s.name} ${money(s.amount, currency, locale)}`).join(", ")}`
          },
          ...shares.map(
            (s, i) => el("span", {
              class: "uk-spend__seg",
              "data-series": String(i % 8 + 1),
              style: `--uk-share: ${s.amount}`,
              title: s.name
            })
          )
        ),
        el(
          "ul",
          { class: "uk-spend__legend" },
          ...shares.map(
            (s, i) => el(
              "li",
              { class: "uk-spend__item" },
              el("span", {
                class: "uk-spend__swatch",
                "data-series": String(i % 8 + 1),
                "aria-hidden": "true"
              }),
              el("span", { class: "uk-spend__name" }, s.name),
              el(
                "span",
                { class: "uk-spend__share" },
                `${money(s.amount, currency, locale)} \xB7 ${Math.round(s.amount / total * 100)}%`
              )
            )
          )
        )
      );
    }
    parts.push(trend ?? el("div", { class: "uk-spend__trend" }));
    this.replaceChildren(...parts);
  }
};
define("uk-spend-meter", SpendMeter);

// src/components/item-cost/item-cost.ts
function num2(value) {
  if (value === null || value.trim() === "") return null;
  const n = Number(value);
  return Number.isFinite(n) && n >= 0 ? n : null;
}
function formatCost(amount, currency, unit, locale) {
  if (unit) {
    const short = new Intl.NumberFormat(locale, {
      notation: "compact",
      maximumFractionDigits: 1
    }).format(amount);
    const full = new Intl.NumberFormat(locale).format(amount);
    return { short: `${short} ${unit}`, full: `${full} ${unit}` };
  }
  if (amount > 0 && amount < 0.01) {
    const text2 = `<${money(0.01, currency, locale)}`;
    return { short: text2, full: `less than ${money(0.01, currency, locale)}` };
  }
  const text = money(amount, currency, locale);
  return { short: text, full: text };
}
var ItemCost = class extends HTMLElement {
  static observedAttributes = [
    "amount",
    "currency",
    "unit",
    "estimate",
    "label",
    "locale"
  ];
  connectedCallback() {
    this.render();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  render() {
    this.classList.add("uk-cost");
    const amount = num2(this.getAttribute("amount"));
    const estimate = this.hasAttribute("estimate");
    const word = this.getAttribute("label") ?? (estimate ? "Estimated cost" : "Cost");
    if (amount === null) {
      this.dataset.unknown = "";
      this.replaceChildren(
        el("span", { "aria-hidden": "true" }, "No estimate"),
        el("span", { class: "uk-sr-only" }, `${word} unknown`)
      );
      return;
    }
    delete this.dataset.unknown;
    const { short, full } = formatCost(
      amount,
      this.getAttribute("currency") ?? "USD",
      this.getAttribute("unit"),
      this.getAttribute("locale") ?? void 0
    );
    const visible = el("span", {
      class: "uk-cost__value",
      "aria-hidden": "true"
    });
    if (estimate) visible.append(el("span", { class: "uk-cost__marker" }, "\u2248"));
    visible.append(short);
    this.replaceChildren(
      visible,
      el("span", { class: "uk-sr-only" }, `${word} ${full}`)
    );
  }
};
define("uk-item-cost", ItemCost);

// src/components/log/log.ts
var SEVERITY = {
  debug: 0,
  info: 1,
  warn: 2,
  error: 3
};
var TAG = {
  debug: "DEBUG",
  info: "INFO",
  warn: "WARN",
  error: "ERROR"
};
var DEFAULT_MAX = 2e3;
var BOTTOM_SLACK = 8;
function isLevel(value) {
  return value !== void 0 && value in SEVERITY;
}
function lineNode(entry) {
  const { n, line } = entry;
  const node2 = el("div", { class: "uk-log__line", "data-n": String(n) });
  if (line.level) node2.dataset.level = line.level;
  node2.append(
    el("span", { class: "uk-log__no", "aria-hidden": "true" }, String(n)),
    el("time", { class: "uk-log__time" }, line.time ?? ""),
    el("span", { class: "uk-log__level" }, line.level ? TAG[line.level] : ""),
    el("span", { class: "uk-log__text" }, line.text)
  );
  return node2;
}
var Log = class extends HTMLElement {
  static observedAttributes = ["max-lines"];
  entries = [];
  queue = [];
  frame = 0;
  nextN = 1;
  following = true;
  filter = "";
  minLevel = -1;
  copyTimer = null;
  followBtn = el(
    "button",
    {
      class: "uk-btn uk-btn--quiet uk-log__follow",
      type: "button",
      "aria-pressed": "true"
    },
    "Follow"
  );
  wrapBtn = el(
    "button",
    {
      class: "uk-btn uk-btn--quiet uk-log__wrap",
      type: "button",
      "aria-pressed": "false"
    },
    "Wrap"
  );
  copyBtn = el(
    "button",
    { class: "uk-btn uk-btn--quiet uk-log__copy", type: "button" },
    "Copy all"
  );
  filterInput = el("input", {
    class: "uk-log__filter",
    type: "search",
    placeholder: "Filter lines",
    "aria-label": "Filter lines",
    autocomplete: "off"
  });
  levelSelect = el(
    "select",
    { class: "uk-log__levels", "aria-label": "Level" },
    el("option", { value: "all" }, "All levels"),
    el("option", { value: "info" }, "Info and above"),
    el("option", { value: "warn" }, "Warnings and above"),
    el("option", { value: "error" }, "Errors only")
  );
  status = el(
    "span",
    { class: "uk-log__status", role: "status" },
    "Following"
  );
  count = el("span", { class: "uk-log__count" });
  connectedCallback() {
    this.classList.add("uk-log");
    const scroller = this.scroller;
    scroller.setAttribute("role", "log");
    scroller.setAttribute("aria-live", "off");
    if (!scroller.hasAttribute("tabindex")) scroller.tabIndex = 0;
    if (!scroller.hasAttribute("aria-label")) {
      scroller.setAttribute("aria-label", "Log");
    }
    this.adopt();
    this.querySelector(".uk-log__toolbar")?.remove();
    this.buildToolbar();
    this.followBtn.addEventListener("click", this.onFollow);
    this.wrapBtn.addEventListener("click", this.onWrap);
    this.copyBtn.addEventListener("click", this.onCopy);
    this.filterInput.addEventListener("input", this.onFilter);
    this.levelSelect.addEventListener("change", this.onLevel);
    scroller.addEventListener("scroll", this.onScroll);
    this.renderStatus();
    this.toTail();
  }
  disconnectedCallback() {
    this.followBtn.removeEventListener("click", this.onFollow);
    this.wrapBtn.removeEventListener("click", this.onWrap);
    this.copyBtn.removeEventListener("click", this.onCopy);
    this.filterInput.removeEventListener("input", this.onFilter);
    this.levelSelect.removeEventListener("change", this.onLevel);
    this.scroller.removeEventListener("scroll", this.onScroll);
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    if (this.copyTimer) clearTimeout(this.copyTimer);
    this.copyTimer = null;
  }
  attributeChangedCallback() {
    if (this.isConnected) this.trim();
  }
  get scroller() {
    let lines = this.querySelector(".uk-log__lines");
    if (!lines) {
      lines = el("div", { class: "uk-log__lines" });
      this.append(lines);
    }
    return lines;
  }
  get maxLines() {
    const v = Number(this.getAttribute("max-lines"));
    return v > 0 ? Math.floor(v) : DEFAULT_MAX;
  }
  get size() {
    return this.entries.length;
  }
  get follow() {
    return this.following;
  }
  set follow(value) {
    this.following = value;
    this.renderStatus();
    if (value) this.toTail();
  }
  /** Queues lines; they paint together on the next frame. */
  write(...inputs) {
    for (const input of inputs.flat()) {
      if (typeof input === "string") {
        for (const text of input.split("\n")) this.queue.push({ text });
      } else {
        this.queue.push(input);
      }
    }
    if (this.queue.length > 0 && !this.frame) {
      this.frame = requestAnimationFrame(() => this.flush());
    }
  }
  /** Paints anything queued now. */
  flush() {
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    if (this.queue.length === 0) return;
    const batch = this.queue;
    this.queue = [];
    const fragment = document.createDocumentFragment();
    for (const line of batch) {
      const entry = this.makeEntry(line);
      this.entries.push(entry);
      this.paint(entry);
      fragment.append(entry.node);
    }
    this.scroller.append(fragment);
    this.trim();
    this.renderCount();
    if (this.following) this.toTail();
  }
  clear() {
    this.queue = [];
    this.entries = [];
    this.scroller.replaceChildren();
    this.renderCount();
  }
  /** Plain text of the lines currently shown. */
  text() {
    return this.entries.filter((e) => e.shown).map(
      (e) => [e.line.time, e.line.level && TAG[e.line.level], e.line.text].filter(Boolean).join(" ")
    ).join("\n");
  }
  adopt() {
    for (const node2 of this.scroller.querySelectorAll(
      ".uk-log__line"
    )) {
      const level = node2.dataset.level;
      const line = {
        text: node2.querySelector(".uk-log__text")?.textContent ?? "",
        level: isLevel(level) ? level : void 0,
        time: node2.querySelector(".uk-log__time")?.textContent || void 0
      };
      const entry = { n: this.nextN, line, node: node2, shown: true };
      this.nextN += 1;
      node2.dataset.n = String(entry.n);
      node2.querySelector(".uk-log__no")?.replaceChildren(String(entry.n));
      this.entries.push(entry);
    }
    this.trim();
  }
  buildToolbar() {
    const bar = el(
      "div",
      { class: "uk-log__toolbar" },
      this.filterInput,
      this.levelSelect,
      this.count,
      this.status,
      this.followBtn,
      this.wrapBtn,
      this.copyBtn
    );
    this.insertBefore(bar, this.firstChild);
  }
  makeEntry(line) {
    const n = this.nextN;
    this.nextN += 1;
    return { n, line, node: lineNode({ n, line }), shown: true };
  }
  severity(line) {
    return SEVERITY[line.level ?? "info"];
  }
  passes(line) {
    if (this.minLevel >= 0 && this.severity(line) < this.minLevel) return false;
    if (!this.filter) return true;
    return line.text.toLowerCase().includes(this.filter);
  }
  /** Applies the filters and the match highlight to one line. */
  paint(entry) {
    const shown = this.passes(entry.line);
    entry.shown = shown;
    entry.node.hidden = !shown;
    if (!shown) return;
    const target = entry.node.querySelector(".uk-log__text");
    if (!target) return;
    const { text } = entry.line;
    if (!this.filter) {
      if (target.childElementCount > 0 || target.textContent !== text) {
        target.textContent = text;
      }
      return;
    }
    const lower = text.toLowerCase();
    const parts = [];
    let from = 0;
    for (; ; ) {
      const at = lower.indexOf(this.filter, from);
      if (at < 0) break;
      parts.push(text.slice(from, at));
      parts.push(el("mark", {}, text.slice(at, at + this.filter.length)));
      from = at + this.filter.length;
    }
    parts.push(text.slice(from));
    target.replaceChildren(...parts);
  }
  repaint() {
    for (const entry of this.entries) this.paint(entry);
    this.renderCount();
  }
  trim() {
    const extra = this.entries.length - this.maxLines;
    if (extra <= 0) return;
    for (const entry of this.entries.splice(0, extra)) entry.node.remove();
    this.renderCount();
  }
  renderCount() {
    const shown = this.entries.filter((e) => e.shown).length;
    const total = this.entries.length;
    this.count.textContent = shown === total ? `${total} lines` : `${shown} of ${total} lines`;
  }
  renderStatus() {
    this.dataset.following = String(this.following);
    this.status.textContent = this.following ? "Following" : "Paused";
    this.followBtn.setAttribute("aria-pressed", String(this.following));
  }
  toTail() {
    const s = this.scroller;
    s.scrollTop = s.scrollHeight;
  }
  onScroll = () => {
    const s = this.scroller;
    const atTail = s.scrollHeight - s.scrollTop - s.clientHeight <= BOTTOM_SLACK;
    if (atTail !== this.following) {
      this.following = atTail;
      this.renderStatus();
    }
  };
  onFollow = () => {
    this.follow = !this.following;
  };
  onWrap = () => {
    const on = !this.hasAttribute("data-wrap");
    this.toggleAttribute("data-wrap", on);
    this.wrapBtn.setAttribute("aria-pressed", String(on));
  };
  onFilter = () => {
    this.filter = this.filterInput.value.trim().toLowerCase();
    this.repaint();
  };
  onLevel = () => {
    const v = this.levelSelect.value;
    this.minLevel = isLevel(v) ? SEVERITY[v] : -1;
    this.repaint();
  };
  onCopy = () => {
    void navigator.clipboard?.writeText(this.text());
    this.copyBtn.textContent = "Copied";
    if (this.copyTimer) clearTimeout(this.copyTimer);
    this.copyTimer = setTimeout(() => {
      this.copyBtn.textContent = "Copy all";
    }, 1500);
  };
};
define("uk-log", Log);

// src/components/machine/machine.ts
var MACHINE_STATUS = {
  online: { label: "Online", glyph: "ready" },
  degraded: { label: "Degraded", glyph: "unverified" },
  offline: { label: "Offline", glyph: "offline" }
};
var LEVEL_TEXT3 = {
  ok: "",
  warn: "getting close",
  high: "near limit"
};
function machineLevel(percent) {
  return usageLevel(percent / 100);
}
function lastSeenText(ms) {
  return ms < 5e3 ? "just now" : `${formatAge(ms)} ago`;
}
var METERS = [
  ["cpu", "CPU"],
  ["memory", "Memory"],
  ["disk", "Disk"]
];
function status(value) {
  return value === "degraded" || value === "offline" ? value : "online";
}
function meter(label, percent) {
  const pct = Math.round(Math.max(0, Math.min(100, percent)));
  const level = machineLevel(pct);
  const row = el(
    "div",
    { class: "uk-machine-card__meter", "data-level": level },
    el("dt", { class: "uk-machine-card__label" }, label),
    el(
      "dd",
      { class: "uk-machine-card__reading" },
      el("span", {
        class: "uk-machine-card__bar",
        "aria-hidden": "true",
        style: `--uk-usage: ${pct}%`
      }),
      el("span", { class: "uk-machine-card__pct" }, `${pct}%`)
    )
  );
  if (level !== "ok") {
    row.querySelector("dd")?.append(
      el("span", { class: "uk-machine-card__level" }, LEVEL_TEXT3[level])
    );
  }
  return row;
}
var Machine = class extends HTMLElement {
  static observedAttributes = [
    "name",
    "status",
    "since",
    "cpu",
    "memory",
    "disk",
    "sessions"
  ];
  stop = null;
  /** Resolved once, so a relative `since` ("-240") keeps ageing. */
  at = null;
  connectedCallback() {
    this.at = parseSince(this.getAttribute("since"));
    this.classList.add("uk-machine-card");
    if (this.hasAttribute("name")) this.render();
    this.stop = onTick(this.tick);
    this.tick(Date.now());
  }
  disconnectedCallback() {
    this.stop?.();
    this.stop = null;
  }
  attributeChangedCallback(name) {
    if (name === "since") this.at = parseSince(this.getAttribute("since"));
    if (!this.isConnected) return;
    if (this.hasAttribute("name")) this.render();
    this.tick(Date.now());
  }
  render() {
    const st = status(this.getAttribute("status"));
    const info = MACHINE_STATUS[st];
    this.dataset.status = st;
    const meters = METERS.flatMap(([attr, label]) => {
      const raw = this.getAttribute(attr);
      return raw === null || raw === "" ? [] : [meter(label, Number(raw))];
    });
    const parts = [
      el(
        "header",
        { class: "uk-machine-card__head" },
        el(
          "h3",
          { class: "uk-machine-card__name" },
          this.getAttribute("name") ?? ""
        ),
        el(
          "span",
          { class: "uk-machine-card__status" },
          el("span", {
            class: "uk-glyph",
            "data-state": info.glyph,
            "aria-hidden": "true"
          }),
          info.label
        )
      ),
      el(
        "p",
        { class: "uk-machine-card__seen" },
        "Last seen ",
        el("span", { class: "uk-machine-card__ago" })
      )
    ];
    if (meters.length > 0) {
      parts.push(el("dl", { class: "uk-machine-card__meters" }, ...meters));
    }
    const sessions = this.getAttribute("sessions");
    if (sessions !== null && sessions !== "") {
      const n = Number(sessions);
      parts.push(
        el(
          "p",
          { class: "uk-machine-card__sessions" },
          el("strong", {}, String(n)),
          n === 1 ? " running session" : " running sessions"
        )
      );
    }
    this.replaceChildren(...parts);
  }
  tick = (now) => {
    for (const ago of this.querySelectorAll(
      ".uk-machine-card__ago"
    )) {
      const at = this.at ?? Number(ago.dataset.at);
      if (Number.isFinite(at) && at > 0)
        ago.textContent = lastSeenText(now - at);
    }
  };
};
define("uk-machine", Machine);

// src/core/position.ts
var MARGIN = 8;
function place(anchor, floating, placement = "bottom-start", gap = 6) {
  const a = anchor.getBoundingClientRect();
  const f = floating.getBoundingClientRect();
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const start = placement.endsWith("-start");
  const above = a.top - gap;
  const below = vh - a.bottom - gap;
  let side = placement.startsWith("top") ? "top" : "bottom";
  if (side === "top" && f.height > above && below > above) side = "bottom";
  else if (side === "bottom" && f.height > below && above > below) side = "top";
  const wanted = start ? a.left : a.left + a.width / 2 - f.width / 2;
  const left = Math.max(MARGIN, Math.min(wanted, vw - f.width - MARGIN));
  const top = side === "top" ? a.top - gap - f.height : a.bottom + gap;
  const s = floating.style;
  s.position = "fixed";
  s.inset = "auto";
  s.margin = "0";
  s.left = `${left}px`;
  s.top = `${Math.max(MARGIN, top)}px`;
  floating.dataset.side = side;
  return side;
}

// src/components/menu/menu.ts
var ITEMS = '[role="menuitem"],[role="menuitemcheckbox"],[role="menuitemradio"]';
var TYPEAHEAD_MS2 = 600;
var Menu = class extends HTMLElement {
  trigger = null;
  list = null;
  release = null;
  search = "";
  searchTimer = null;
  connectedCallback() {
    whenParsed(() => {
      this.trigger = this.querySelector('[aria-haspopup="menu"]');
      this.list = this.querySelector('[role="menu"]');
      const { trigger, list } = this;
      if (!trigger || !list) return;
      if (!list.id) list.id = nextId("uk-menu");
      trigger.setAttribute("aria-controls", list.id);
      trigger.setAttribute("aria-expanded", "false");
      list.hidden = true;
      for (const item of this.items) item.tabIndex = -1;
      trigger.addEventListener("click", this.onTriggerClick);
      trigger.addEventListener("keydown", this.onTriggerKey);
      list.addEventListener("keydown", this.onListKey);
      list.addEventListener("click", this.onItemClick);
      list.addEventListener("pointermove", this.onPointerMove);
    });
  }
  disconnectedCallback() {
    this.trigger?.removeEventListener("click", this.onTriggerClick);
    this.trigger?.removeEventListener("keydown", this.onTriggerKey);
    this.stopWatching();
  }
  get isOpen() {
    return !!this.list && !this.list.hidden;
  }
  get items() {
    return [...this.list?.querySelectorAll(ITEMS) ?? []];
  }
  open(focus = "first") {
    const { trigger, list } = this;
    if (!trigger || !list || this.isOpen) return;
    list.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    this.reposition();
    const items = this.items;
    this.focusItem(focus === "last" ? items.at(-1) : items[0]);
    this.release = openLayer(() => this.close(true));
    window.addEventListener("resize", this.reposition);
    window.addEventListener("scroll", this.reposition, true);
    document.addEventListener("pointerdown", this.onOutside);
  }
  close(restoreFocus = false) {
    const { trigger, list } = this;
    if (!trigger || !list || !this.isOpen) return;
    list.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    this.stopWatching();
    if (restoreFocus) trigger.focus();
  }
  stopWatching() {
    this.release?.();
    this.release = null;
    window.removeEventListener("resize", this.reposition);
    window.removeEventListener("scroll", this.reposition, true);
    document.removeEventListener("pointerdown", this.onOutside);
  }
  reposition = () => {
    if (this.trigger && this.list) place(this.trigger, this.list);
  };
  onOutside = (event) => {
    if (!this.contains(event.target)) this.close();
  };
  focusItem(item) {
    if (!item) return;
    for (const other of this.items) other.tabIndex = other === item ? 0 : -1;
    item.focus();
  }
  move(delta) {
    const items = this.items;
    if (!items.length) return;
    const at = items.indexOf(document.activeElement);
    let next;
    if (delta === "first") next = 0;
    else if (delta === "last") next = items.length - 1;
    else next = (at + delta + items.length) % items.length;
    this.focusItem(items[next]);
  }
  onTriggerClick = () => {
    if (this.isOpen) this.close(true);
    else this.open("first");
  };
  onTriggerKey = (event) => {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      this.open("first");
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      this.open("last");
    }
  };
  onListKey = (event) => {
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        return this.move(1);
      case "ArrowUp":
        event.preventDefault();
        return this.move(-1);
      case "Home":
        event.preventDefault();
        return this.move("first");
      case "End":
        event.preventDefault();
        return this.move("last");
      case "Tab":
        return this.close();
      case "Enter":
      case " ": {
        event.preventDefault();
        const item = event.target.closest(ITEMS);
        if (item) this.activate(item);
        return;
      }
    }
    if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      if (!isTyping(event)) this.typeahead(event.key);
    }
  };
  onItemClick = (event) => {
    const item = event.target.closest(ITEMS);
    if (item) this.activate(item);
  };
  onPointerMove = (event) => {
    const item = event.target.closest(ITEMS);
    if (item && item !== document.activeElement) this.focusItem(item);
  };
  typeahead(key) {
    if (this.searchTimer) clearTimeout(this.searchTimer);
    this.search += key.toLowerCase();
    this.searchTimer = setTimeout(() => {
      this.search = "";
    }, TYPEAHEAD_MS2);
    const items = this.items;
    const at = items.indexOf(document.activeElement);
    const repeated = [...this.search].every((c) => c === this.search[0]);
    const needle = repeated ? this.search[0] ?? "" : this.search;
    const from = repeated || this.search.length === 1 ? at + 1 : at;
    for (let i = 0; i < items.length; i += 1) {
      const item = items[(from + i + items.length) % items.length];
      if (item && textOf(item).toLowerCase().startsWith(needle)) {
        this.focusItem(item);
        return;
      }
    }
  }
  activate(item) {
    if (item.getAttribute("aria-disabled") === "true") return;
    const role = item.getAttribute("role");
    const value = item.dataset.value ?? textOf(item);
    const detail = { value };
    if (role === "menuitemcheckbox") {
      detail.checked = item.getAttribute("aria-checked") !== "true";
      item.setAttribute("aria-checked", String(detail.checked));
    } else if (role === "menuitemradio") {
      const group = item.parentElement;
      for (const other of group?.querySelectorAll('[role="menuitemradio"]') ?? []) {
        other.setAttribute("aria-checked", String(other === item));
      }
      detail.checked = true;
    }
    this.close(true);
    this.dispatchEvent(
      new CustomEvent("uk-select", { detail, bubbles: true })
    );
  }
};
function textOf(item) {
  const text = item.querySelector(".uk-menu__text") ?? item;
  return (text.textContent ?? "").trim();
}
define("uk-menu", Menu);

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

// src/components/popover/popover.ts
var Popover = class extends HTMLElement {
  release = null;
  trigger = null;
  panel = null;
  fallbackOpen = false;
  connectedCallback() {
    whenParsed(() => {
      this.trigger = this.querySelector("[popovertarget]");
      this.panel = this.querySelector("[popover]");
      const { trigger, panel } = this;
      if (!trigger || !panel) return;
      if (!panel.id) panel.id = nextId("uk-popover");
      trigger.setAttribute("popovertarget", panel.id);
      trigger.setAttribute("aria-expanded", "false");
      trigger.setAttribute("aria-controls", panel.id);
      if (this.native) {
        panel.addEventListener("toggle", this.onToggle);
      } else {
        panel.hidden = true;
        trigger.addEventListener("click", this.onTriggerClick);
      }
    });
  }
  disconnectedCallback() {
    this.panel?.removeEventListener("toggle", this.onToggle);
    this.trigger?.removeEventListener("click", this.onTriggerClick);
    this.stopWatching();
  }
  get native() {
    return typeof this.panel?.showPopover === "function";
  }
  get isOpen() {
    if (!this.panel) return false;
    if (!this.native) return this.fallbackOpen;
    try {
      return this.panel.matches(":popover-open");
    } catch {
      return false;
    }
  }
  open() {
    if (!this.panel || this.isOpen) return;
    if (this.native) {
      this.panel.showPopover();
      return;
    }
    this.panel.hidden = false;
    this.fallbackOpen = true;
    this.opened();
  }
  close() {
    if (!this.panel || !this.isOpen) return;
    const hadFocus = this.panel.contains(document.activeElement);
    if (this.native) {
      this.panel.hidePopover();
    } else {
      this.panel.hidden = true;
      this.fallbackOpen = false;
      this.closed();
    }
    if (hadFocus) this.trigger?.focus();
  }
  onTriggerClick = () => {
    if (this.isOpen) this.close();
    else this.open();
  };
  onToggle = (event) => {
    if (event.newState === "open") this.opened();
    else this.closed();
  };
  opened() {
    const { trigger, panel } = this;
    if (!trigger || !panel) return;
    trigger.setAttribute("aria-expanded", "true");
    this.reposition();
    this.stopWatching();
    this.release = openLayer(() => this.close());
    window.addEventListener("resize", this.reposition);
    window.addEventListener("scroll", this.reposition, true);
    if (!this.native) document.addEventListener("pointerdown", this.onOutside);
  }
  closed() {
    this.stopWatching();
    this.trigger?.setAttribute("aria-expanded", "false");
  }
  stopWatching() {
    this.release?.();
    this.release = null;
    window.removeEventListener("resize", this.reposition);
    window.removeEventListener("scroll", this.reposition, true);
    document.removeEventListener("pointerdown", this.onOutside);
  }
  reposition = () => {
    if (this.trigger && this.panel) {
      place(this.trigger, this.panel, "bottom-start");
    }
  };
  onOutside = (event) => {
    if (!this.contains(event.target)) this.close();
  };
};
define("uk-popover", Popover);

// src/components/pr-badge/pr-badge.ts
var PR_ORDER = [
  "failing",
  "changes",
  "approval",
  "pending",
  "ready",
  "draft",
  "merged",
  "closed"
];
var PR_LABEL = {
  failing: "checks failing",
  changes: "changes requested",
  approval: "needs your approval",
  pending: "checks running",
  ready: "ready to merge",
  draft: "draft",
  merged: "merged",
  closed: "closed"
};
var SHORT = {
  failing: "failing",
  changes: "changes",
  approval: "needs approval",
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
var Pr = class extends PrBadge {
};
define("uk-pr-badge", PrBadge);
define("uk-pr", Pr);

// src/components/pr-panel/pr-panel.ts
var CLEAR = /* @__PURE__ */ new Set(["done", "ready", "merged"]);
var REVIEW_NOTE = {
  approval: "Needs your approval",
  changes: "Changes requested"
};
var PrPanel = class extends HTMLElement {
  reviewNote = el("p", {
    class: "uk-prpanel__review",
    role: "status"
  });
  currentCheck = null;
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
      actions.after(this.reviewNote, this.blockedNote);
    this.wireTabs();
    this.update();
    this.syncChecks();
    this.addEventListener("click", this.onClick);
    this.addEventListener("keydown", this.onKeyDown);
    this.observer = new MutationObserver(() => this.update());
    this.observer.observe(this, {
      subtree: true,
      attributes: true,
      attributeFilter: ["data-state", "data-blocking", "data-pr"]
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
    const note = REVIEW_NOTE[this.dataset.pr];
    this.reviewNote.hidden = !note;
    this.reviewNote.textContent = note ?? "";
    this.blockedNote.hidden = n === 0 || merged;
    this.blockedNote.textContent = `Merge blocked by ${n} ${n === 1 ? "check" : "checks"}`;
  }
  get tabs() {
    return [...this.querySelectorAll('[role="tab"]')];
  }
  wireTabs() {
    const tabs = this.tabs;
    const panels = [...this.querySelectorAll('[role="tabpanel"]')];
    for (const list of this.querySelectorAll(".uk-tabs"))
      if (!list.getAttribute("role")) list.setAttribute("role", "tablist");
    tabs.forEach((tab, i) => {
      tab.classList.add("uk-tab");
      if (!tab.id) tab.id = nextId("uk-tab");
      const panel = this.panelOf(tab) ?? panels[i];
      if (!panel) return;
      if (!panel.id) panel.id = nextId("uk-tabpanel");
      tab.setAttribute("aria-controls", panel.id);
      if (!panel.getAttribute("aria-labelledby"))
        panel.setAttribute("aria-labelledby", tab.id);
    });
    const current = tabs.find((t) => t.getAttribute("aria-selected") === "true") ?? tabs[0];
    for (const tab of tabs) {
      const on = tab === current;
      tab.setAttribute("aria-selected", String(on));
      tab.tabIndex = on ? 0 : -1;
      const panel = this.panelOf(tab);
      if (panel) panel.hidden = !on;
    }
  }
  panelOf(tab) {
    const id = tab.getAttribute("aria-controls");
    return id ? this.querySelector(`[id="${id}"]`) : null;
  }
  selectTab(tab, focus = true) {
    for (const t of this.tabs) {
      const on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      const panel = this.panelOf(t);
      if (panel) panel.hidden = !on;
    }
    if (focus) tab.focus();
    this.syncChecks();
    this.dispatchEvent(
      new CustomEvent("uk-tab", {
        bubbles: true,
        detail: { id: tab.getAttribute("aria-controls") ?? tab.id, tab }
      })
    );
  }
  /** Check rows in panels that are showing. */
  get checks() {
    return [...this.querySelectorAll(".uk-check")].filter(
      (c) => !c.closest("[hidden]")
    );
  }
  syncChecks() {
    const checks = this.checks;
    for (const c of this.querySelectorAll(".uk-check")) {
      if (!checks.includes(c)) {
        c.removeAttribute("aria-current");
        c.tabIndex = -1;
      }
    }
    if (!this.currentCheck || !checks.includes(this.currentCheck))
      this.currentCheck = checks[0] ?? null;
    this.setCheck(this.currentCheck, false);
  }
  setCheck(check, focus) {
    this.currentCheck = check;
    for (const c of this.checks) {
      const on = c === check;
      c.setAttribute("aria-current", String(on));
      c.tabIndex = on ? 0 : -1;
    }
    if (check && focus) check.focus();
  }
  moveCheck(delta) {
    const checks = this.checks;
    if (!checks.length) return;
    const i = this.currentCheck ? checks.indexOf(this.currentCheck) : -1;
    const next = Math.min(checks.length - 1, Math.max(0, i + delta));
    this.setCheck(checks[next] ?? null, true);
  }
  openCheck(check) {
    this.dispatchEvent(
      new CustomEvent("uk-check", {
        bubbles: true,
        cancelable: true,
        detail: {
          id: check.dataset.id ?? "",
          state: check.dataset.state ?? "",
          check
        }
      })
    );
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
      this.querySelector("uk-pr-badge, uk-pr")?.setAttribute("state", "merged");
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
    const check = target.closest(".uk-check");
    if (check && !target.closest("a, button, input, select, textarea")) {
      this.setCheck(check, false);
      this.openCheck(check);
      return;
    }
    const action = target.closest("[data-action]")?.dataset.action;
    if (action) this.act(action);
  };
  onKeyDown = (event) => {
    if (event.defaultPrevented) return;
    const target = event.target;
    const tab = target.closest('[role="tab"]');
    if (tab) {
      const tabs = this.tabs;
      const at = tabs.indexOf(tab);
      let next = -1;
      if (event.key === "ArrowRight") next = (at + 1) % tabs.length;
      else if (event.key === "ArrowLeft")
        next = (at - 1 + tabs.length) % tabs.length;
      else if (event.key === "Home") next = 0;
      else if (event.key === "End") next = tabs.length - 1;
      if (next >= 0) {
        this.selectTab(tabs[next]);
        event.preventDefault();
        return;
      }
    }
    if (isTyping(event)) return;
    const row = target.closest(".uk-check");
    if (target === this || row) {
      if (matches(event, "j") || matches(event, "arrowdown")) {
        this.moveCheck(1);
        event.preventDefault();
        return;
      }
      if (matches(event, "k") || matches(event, "arrowup")) {
        this.moveCheck(-1);
        event.preventDefault();
        return;
      }
      if (row && target === row && matches(event, "enter") && !event.repeat) {
        this.openCheck(row);
        event.preventDefault();
        return;
      }
    }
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
      clearTimeout(timer3);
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
    const timer3 = setTimeout(handle.commit, duration);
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
    const num3 = option.querySelector(".uk-option__num");
    if (num3 && !num3.textContent?.trim() && i < 9)
      num3.textContent = String(i + 1);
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
  observer = null;
  connectedCallback() {
    this.classList.add("uk-qcard");
    if (!this.hasAttribute("tabindex")) this.tabIndex = 0;
    if (!this.getAttribute("role")) this.setAttribute("role", "group");
    whenParsed(() => prepareOptions(this));
    this.observer ??= new MutationObserver(() => prepareOptions(this));
    this.observer.observe(this, { childList: true, subtree: true });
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
    this.observer?.disconnect();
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
var CARD = ".uk-review, uk-review";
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
    return [...this.querySelectorAll(CARD)];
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
    const card = event.target.closest(CARD);
    if (card && card !== this.current) this.setCurrent(card, false);
  };
  onClick = (event) => {
    const button = event.target.closest(
      "[data-action]"
    );
    const card = button?.closest(CARD);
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
var Review = class extends HTMLElement {
  connectedCallback() {
    this.classList.add("uk-review");
    if (!this.hasAttribute("role")) this.setAttribute("role", "article");
    if (!this.hasAttribute("tabindex")) this.tabIndex = -1;
  }
};
define("uk-review-queue", ReviewQueue);
define("uk-review", Review);

// src/components/search/search.ts
var DEBOUNCE = 150;
var UkSearch = class extends HTMLElement {
  timer;
  last = "";
  clearButton = null;
  connectedCallback() {
    const input = this.input;
    if (!input) return;
    this.last = input.value;
    this.clearButton = this.querySelector(".uk-search__clear");
    if (!this.clearButton) {
      this.clearButton = el(
        "button",
        {
          class: "uk-search__clear",
          type: "button",
          "aria-label": "Clear search"
        },
        el("span", {
          class: "uk-icon",
          "data-icon": "x",
          "aria-hidden": "true"
        })
      );
      input.after(this.clearButton);
    }
    const key = this.shortcut;
    if (key) {
      input.setAttribute("aria-keyshortcuts", key);
      if (!this.querySelector(".uk-search__kbd")) {
        const kbd = el("kbd", { class: "uk-kbd uk-search__kbd" }, key);
        kbd.setAttribute("aria-hidden", "true");
        (this.querySelector(".uk-search") ?? this).append(kbd);
      }
      document.addEventListener("keydown", this.onShortcut);
    }
    input.addEventListener("input", this.onInput);
    input.addEventListener("keydown", this.onKeyDown);
    this.clearButton.addEventListener("click", this.onClear);
    this.reflect();
  }
  disconnectedCallback() {
    clearTimeout(this.timer);
    document.removeEventListener("keydown", this.onShortcut);
    this.input?.removeEventListener("input", this.onInput);
    this.input?.removeEventListener("keydown", this.onKeyDown);
    this.clearButton?.removeEventListener("click", this.onClear);
  }
  get input() {
    return this.querySelector("input");
  }
  get shortcut() {
    if (!this.hasAttribute("shortcut")) return null;
    return this.getAttribute("shortcut") || "/";
  }
  get query() {
    return this.input?.value ?? "";
  }
  clear() {
    const input = this.input;
    if (!input) return;
    input.value = "";
    this.reflect();
    this.emit();
    input.focus();
  }
  reflect() {
    const filled = this.query !== "";
    if (this.clearButton) this.clearButton.hidden = !filled;
    (this.querySelector(".uk-search") ?? this).toggleAttribute(
      "data-filled",
      filled
    );
  }
  emit = () => {
    clearTimeout(this.timer);
    const query = this.query;
    if (query === this.last) return;
    this.last = query;
    this.dispatchEvent(
      new CustomEvent("uk-search", {
        bubbles: true,
        detail: { query }
      })
    );
  };
  onInput = () => {
    this.reflect();
    clearTimeout(this.timer);
    this.timer = setTimeout(this.emit, DEBOUNCE);
  };
  onClear = () => {
    this.clear();
  };
  onKeyDown = (event) => {
    if (event.key === "Enter") {
      this.emit();
    } else if (event.key === "Escape" && this.query !== "") {
      event.preventDefault();
      event.stopPropagation();
      this.clear();
    }
  };
  onShortcut = (event) => {
    const key = this.shortcut;
    if (!key || event.defaultPrevented || isTyping(event)) return;
    if (!matches(event, key)) return;
    const input = this.input;
    if (!input || input.disabled) return;
    event.preventDefault();
    input.focus();
    input.select();
  };
};
define("uk-search", UkSearch);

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
var RISK = {
  high: { label: "High risk", tone: "error" },
  medium: { label: "Medium risk", tone: "needs" },
  low: { label: "Low risk", tone: "done" }
};
var HIGH_WORDS = [
  "high",
  "risky",
  "danger",
  "dangerous",
  "critical",
  "unsafe",
  "true",
  "yes"
];
var MEDIUM_WORDS = [
  "medium",
  "med",
  "moderate",
  "mid",
  "caution",
  "warn",
  "warning"
];
var LOW_WORDS = ["low", "safe", "ok", "none", "false", "no"];
function riskLevel(value, opts = {}) {
  if (typeof value === "boolean") return value ? "high" : "low";
  let score = null;
  if (typeof value === "number") score = value;
  else if (typeof value === "string") {
    const word = value.trim().toLowerCase();
    if (HIGH_WORDS.includes(word)) return "high";
    if (MEDIUM_WORDS.includes(word)) return opts.levels === 2 ? null : "medium";
    if (LOW_WORDS.includes(word)) return "low";
    if (word !== "") score = Number(word);
  }
  if (score == null || Number.isNaN(score)) return null;
  const n = Math.min(1, Math.max(0, score));
  if (opts.levels === 2) return n >= 0.5 ? "high" : "low";
  if (n >= 0.67) return "high";
  return n >= 0.34 ? "medium" : "low";
}
function riskBars(level) {
  return el(
    "span",
    { class: "uk-risk", "data-level": level, "aria-hidden": "true" },
    el("i"),
    el("i"),
    el("i")
  );
}
var StateLabel = class extends HTMLElement {
  static observedAttributes = [
    "state",
    "label",
    "since",
    "overdue-after",
    "risk"
  ];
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
    const mapped = riskLevel(this.getAttribute("risk"));
    const state = this.getAttribute("state") ?? (mapped ? `risk-${mapped}` : "");
    this.querySelector(".uk-risk")?.remove();
    const level = state.startsWith("risk-") ? state.slice(5) : null;
    if (level && level in RISK) {
      this.dataset.state = state;
      this.dataset.tone = RISK[level].tone;
      this.glyph.hidden = true;
      this.glyph.after(riskBars(level));
      this.word.textContent = this.getAttribute("label") ?? RISK[level].label;
      this.renderTimer(Date.now());
      return;
    }
    if (state === "tag") {
      this.dataset.state = "tag";
      this.dataset.tone = "tag";
      this.glyph.hidden = true;
      this.word.textContent = this.getAttribute("label") ?? "";
      this.renderTimer(Date.now());
      return;
    }
    this.glyph.hidden = false;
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
function placeInOrder(parent, nodes, ref) {
  let next = ref;
  for (let i = nodes.length - 1; i >= 0; i -= 1) {
    const node2 = nodes[i];
    if (node2.parentNode !== parent || node2.nextSibling !== next)
      parent.insertBefore(node2, next);
    next = node2;
  }
}
function touchesRows(change) {
  if (change.type === "attributes")
    return change.target.classList.contains("uk-session");
  return [...change.addedNodes, ...change.removedNodes].some(
    (node2) => node2 instanceof Element && (node2.classList.contains("uk-session") || node2.querySelector(".uk-session") !== null)
  );
}
function isField(node2) {
  return !!node2?.matches(
    'input, textarea, select, [contenteditable=""], [contenteditable="true"]'
  );
}
var SessionList = class extends HTMLElement {
  static observedAttributes = ["filter", "density"];
  counts = countSessions([]);
  order = null;
  /** The rows as they stood before the page's first order, for going back to it. */
  unordered = null;
  selectedId = null;
  peekRow = null;
  closePeekLayer = null;
  undo = el("uk-undo-bar");
  observer = null;
  frozenUntil = 0;
  regroupTimer = null;
  lastBackspace = 0;
  regroupWhenIdle = false;
  sectionIds = /* @__PURE__ */ new Map();
  empty = null;
  connectedCallback() {
    this.classList.add("uk-session-list");
    this.setAttribute("role", "listbox");
    if (!this.getAttribute("aria-label"))
      this.setAttribute("aria-label", "Sessions");
    this.undo.classList.add("uk-session-list__undo");
    this.empty = this.querySelector(":scope > .uk-session-list__empty") ?? el("p", { class: "uk-session-list__empty", hidden: "" });
    this.empty.dataset.text ??= this.empty.textContent?.trim() ?? "";
    this.empty.setAttribute("role", "status");
    this.append(this.empty, this.undo);
    this.addEventListener("keydown", this.onKeyDown);
    this.addEventListener("keyup", this.onKeyUp);
    this.addEventListener("click", this.onClick);
    this.addEventListener("uk-hold", this.onHold);
    this.addEventListener("focusout", this.onFocusOut);
    this.observer = new MutationObserver((changes) => {
      if (changes.some(touchesRows)) this.scheduleRegroup();
    });
    whenParsed(() => this.regroup());
  }
  disconnectedCallback() {
    this.observer?.disconnect();
    this.removeEventListener("keydown", this.onKeyDown);
    this.removeEventListener("keyup", this.onKeyUp);
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("uk-hold", this.onHold);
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
    if (name !== "filter") return;
    if (!this.selectedId)
      this.select(this.visibleRows()[0]?.dataset.id ?? null, false);
    this.numberRows();
  }
  /** Orders rows inside each section; null for the built-in order. */
  get compare() {
    return this.order;
  }
  set compare(order) {
    if (order && !this.order) this.unordered ??= this.rowEls();
    this.order = order;
    if (!this.isConnected || !this.observer) return;
    if (this.busyAt(document.activeElement)) this.regroupWhenIdle = true;
    else this.regroup();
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
    try {
      this.arrange();
    } finally {
      this.observer?.observe(this, {
        subtree: true,
        childList: true,
        attributes: true,
        attributeFilter: ["data-state", "data-since", "data-pinned", "hidden"]
      });
    }
  }
  arrange() {
    const active2 = this.contains(document.activeElement) ? document.activeElement : null;
    const caret = active2 instanceof HTMLTextAreaElement || active2 instanceof HTMLInputElement ? [active2.selectionStart, active2.selectionEnd] : null;
    const rows = this.readRows();
    if (!this.order && this.unordered) {
      const at = new Map(this.unordered.map((row, i) => [row, i]));
      const place2 = (row) => at.get(row.el) ?? at.size;
      rows.sort((a, b) => place2(a) - place2(b));
      this.unordered = null;
    }
    const groups = groupSessions(rows, this.order);
    const sections = groups.map((group) => {
      const section = this.sectionFor(
        group.id,
        group.label,
        group.items.length
      );
      const body = section.querySelector(".uk-section__rows");
      placeInOrder(
        body,
        group.items.map((r) => r.el),
        null
      );
      return section;
    });
    placeInOrder(this, sections, this.empty);
    for (const stale of this.querySelectorAll(
      ":scope > .uk-section"
    )) {
      if (sections.includes(stale)) continue;
      if (stale.querySelector(".uk-session")) stale.hidden = true;
      else stale.remove();
    }
    if (active2?.isConnected && document.activeElement !== active2) {
      active2.focus({ preventScroll: true });
      if (caret && (active2 instanceof HTMLTextAreaElement || active2 instanceof HTMLInputElement))
        active2.setSelectionRange(caret[0] ?? null, caret[1] ?? null);
    }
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
      if (this.busyAt(document.activeElement)) {
        this.regroupWhenIdle = true;
        return;
      }
      this.regroup();
    }, wait);
  }
  /** Whether focus at `node` is in one of the list's fields or in the open peek. */
  busyAt(node2) {
    if (!node2 || !this.contains(node2)) return false;
    return isField(node2) || !!node2.closest(".uk-peek");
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
    section.hidden = false;
    let headerId = this.sectionIds.get(id);
    if (!headerId) {
      headerId = nextId("uk-section");
      this.sectionIds.set(id, headerId);
    }
    section.setAttribute("role", "group");
    section.setAttribute("aria-labelledby", headerId);
    let header = section.querySelector(
      ":scope > .uk-section__header"
    );
    if (!header) {
      header = el(
        "h3",
        { class: "uk-section__header" },
        el("span", {}),
        el("span", { class: "uk-section__count" })
      );
      section.prepend(header);
    }
    header.id = headerId;
    const [name, tally] = header.children;
    if (name && name.textContent !== label) name.textContent = label;
    if (tally && tally.textContent !== String(count))
      tally.textContent = String(count);
    let rows = section.querySelector(":scope > .uk-section__rows");
    if (!rows) {
      rows = el("div", { class: "uk-section__rows" });
      header.after(rows);
    }
    if (id === "more") {
      const expanded = section.hasAttribute("data-expanded");
      let toggle = section.querySelector(
        ":scope > .uk-section__more"
      );
      if (!toggle) {
        toggle = el("button", {
          class: "uk-btn uk-btn--quiet uk-section__more",
          type: "button",
          "data-action": "toggle-more"
        });
        section.append(toggle);
      }
      toggle.setAttribute("aria-expanded", String(expanded));
      toggle.textContent = expanded ? "Show less" : `\u2026 ${count} more`;
    }
    return section;
  }
  syncRow(row, _index) {
    const { el: node2, state } = row;
    node2.setAttribute("role", "option");
    if (!node2.hasAttribute("aria-selected"))
      node2.setAttribute("aria-selected", "false");
    for (const target of node2.querySelectorAll(
      ".uk-session__glyph, .uk-session__state"
    )) {
      if (target.getAttribute("state") !== state)
        target.setAttribute("state", state);
      if (target.classList.contains("uk-glyph")) target.dataset.state = state;
      if (target.classList.contains("uk-session__state") && node2.dataset.since) {
        if (target.getAttribute("since") !== node2.dataset.since) {
          target.setAttribute("since", node2.dataset.since);
        }
      }
    }
    let more = node2.querySelector(".uk-session__more");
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
      const peek = node2.querySelector(".uk-peek");
      node2.insertBefore(more, peek);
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
    this.updateEmpty(filter);
    const selected = this.selectedId ? this.rowById(this.selectedId) : null;
    if (filter && selected && !this.visibleRows().includes(selected)) {
      this.select(this.visibleRows()[0]?.dataset.id ?? null, false);
    }
  }
  updateEmpty(filter) {
    const empty = this.empty;
    if (!empty) return;
    const shown = [
      ...this.querySelectorAll(":scope > .uk-section")
    ].some((s) => !s.hidden && (!filter || s.hasAttribute("data-match")));
    empty.hidden = shown;
    if (shown || empty.dataset.text) return;
    const label = SECTIONS.find((s) => s.id === filter)?.label;
    empty.textContent = label ? `Nothing in ${label}` : "No sessions";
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
      const summary2 = row.querySelector(".uk-session__summary")?.textContent?.trim() ?? "";
      peek = el(
        "div",
        { class: "uk-peek", hidden: "" },
        el("p", { class: "uk-peek__question" }, summary2),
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
    this.ensureSend(peek);
    prepareOptions(peek);
    const meta = peek.querySelector(".uk-peek__waiting");
    const since = parseSince(row.dataset.since);
    if (meta && since)
      meta.textContent = `waiting ${formatAge(Date.now() - since)}`;
    return peek;
  }
  ensureSend(peek) {
    if (peek.querySelector('[data-action="send"]')) return;
    if (peek.hasAttribute("data-send-on-pick") && !this.replyOf(peek)) return;
    let actions = peek.querySelector(".uk-peek__actions");
    if (!actions) {
      actions = el("div", { class: "uk-peek__actions" });
      peek.append(actions);
    }
    actions.append(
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
    );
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
    this.disarmOptions();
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
  send(row, held = false) {
    const peek = this.peekFor(row);
    if (peek.hasAttribute("data-answered")) return;
    if (!held && peek.querySelector('[data-action="send"]')?.closest("uk-hold-button"))
      return;
    this.disarmOptions();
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
  disarmOptions() {
    if (!this.peekRow) return;
    for (const option of optionsIn(this.peekRow)) disarm(option);
  }
  /**
   * Arms a `data-confirm` option on its first key press, as a first click does.
   * Returns false when the press should pick; a held key is still one press.
   */
  armOption(index, repeat) {
    if (!this.peekRow) return false;
    const option = optionsIn(this.peekFor(this.peekRow))[index];
    if (!option?.hasAttribute("data-confirm")) return false;
    if (option.closest("uk-hold-button")) return false;
    if (repeat) return true;
    if (option.dataset.state === "armed") {
      disarm(option);
      return false;
    }
    arm(option, option.dataset.confirm || "Press again");
    return true;
  }
  pickInPeek(index, held = false) {
    const row = this.peekRow;
    if (!row) return false;
    const peek = this.peekFor(row);
    const option = optionsIn(peek)[index];
    if (!option) return false;
    if (!held && option.closest("uk-hold-button")) return false;
    const picked = pickOption(peek, index);
    const reply = this.replyOf(peek);
    if (picked && reply) reply.value = optionLabel(picked);
    if (picked && peek.hasAttribute("data-send-on-pick")) this.send(row, true);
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
  onHold = (event) => {
    const hold = event.target;
    const row = hold.closest(".uk-session");
    if (!row || this.peekRow !== row || !hold.closest(".uk-peek")) return;
    const option = hold.querySelector(".uk-option");
    if (option) {
      this.pickInPeek(optionsIn(this.peekFor(row)).indexOf(option), true);
      if (!this.peekFor(row).hasAttribute("data-send-on-pick"))
        hold.reset?.();
    } else if (hold.querySelector('[data-action="send"]')) {
      this.send(row, true);
      hold.reset?.();
    }
  };
  onFocusOut = (event) => {
    if (!this.contains(event.relatedTarget)) delete this.dataset.hints;
    if (!this.peekRow?.contains(event.relatedTarget))
      this.disarmOptions();
    if (this.regroupWhenIdle && !this.busyAt(event.relatedTarget)) {
      this.regroupWhenIdle = false;
      this.scheduleRegroup();
    }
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
      if (event.key === "Enter" && !event.shiftKey && !isComposing(event) && row && this.peekRow === row) {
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
      if (this.armOption(digit - 1, event.repeat) || this.pickInPeek(digit - 1))
        handled();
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

// src/components/slider/slider.ts
var UkSlider = class extends HTMLElement {
  connectedCallback() {
    const input = this.input;
    if (!input) return;
    input.addEventListener("input", this.sync);
    input.addEventListener("change", this.sync);
    this.sync();
  }
  disconnectedCallback() {
    this.input?.removeEventListener("input", this.sync);
    this.input?.removeEventListener("change", this.sync);
  }
  get input() {
    return this.querySelector('input[type="range"]');
  }
  get output() {
    return this.querySelector("output");
  }
  get formatted() {
    const value = this.input?.value ?? "";
    return `${this.getAttribute("prefix") ?? ""}${value}${this.getAttribute("suffix") ?? ""}`;
  }
  /** Re-reads the input after its value was set from script. */
  refresh() {
    this.sync();
  }
  sync = () => {
    const input = this.input;
    if (!input) return;
    const min = Number(input.min || 0);
    const max = Number(input.max || 100);
    const span = max - min;
    const pct = span > 0 ? (Number(input.value) - min) / span * 100 : 0;
    input.style.setProperty("--_value", String(Math.round(pct * 100) / 100));
    let out = this.output;
    if (!out) {
      out = el("output", { class: "uk-slider__value" });
      this.prepend(out);
    }
    if (!input.id) input.id = nextId("uk-slider");
    const label = this.querySelector("label");
    if (label && !label.htmlFor) label.htmlFor = input.id;
    out.setAttribute("for", input.id);
    out.setAttribute("aria-live", "off");
    out.textContent = this.formatted;
    input.setAttribute("aria-valuetext", this.formatted);
  };
};
define("uk-slider", UkSlider);

// src/components/sparkline/sparkline.ts
var SVG_NS = "http://www.w3.org/2000/svg";
var W = 100;
var H = 24;
var PAD = 3;
function parseValues(raw) {
  return (raw ?? "").split(",").map((v) => v.trim()).filter((v) => v !== "").map(Number).filter(Number.isFinite);
}
function trendOf(values) {
  if (values.length < 2) return "flat";
  const min = Math.min(...values);
  const range = Math.max(...values) - min;
  const delta = values[values.length - 1] - values[0];
  if (range === 0 || Math.abs(delta) < range * 0.1) return "flat";
  return delta > 0 ? "rising" : "falling";
}
function summary(values, label) {
  if (values.length === 0) return `${label}: no data`;
  const last = values[values.length - 1];
  return `${label}: last ${last}, min ${Math.min(...values)}, max ${Math.max(...values)}, ${trendOf(values)}`;
}
function point(values, i, min, range) {
  const x = values.length === 1 ? W / 2 : i / (values.length - 1) * W;
  const y = range === 0 ? H / 2 : PAD + (1 - (values[i] - min) / range) * (H - PAD * 2);
  return [Math.round(x * 100) / 100, Math.round(y * 100) / 100];
}
function node(tag, attrs) {
  const n = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  return n;
}
var Sparkline = class extends HTMLElement {
  static observedAttributes = [
    "values",
    "label",
    "tone",
    "area",
    "dot",
    "extremes"
  ];
  connectedCallback() {
    this.render();
  }
  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }
  get values() {
    return parseValues(this.getAttribute("values"));
  }
  set values(value) {
    this.setAttribute("values", value.join(","));
  }
  render() {
    const values = this.values;
    const label = this.getAttribute("label") ?? "Trend";
    this.classList.add("uk-sparkline");
    const tone = this.getAttribute("tone");
    if (tone) this.dataset.tone = tone;
    else delete this.dataset.tone;
    this.toggleAttribute("data-empty", values.length === 0);
    if (values.length === 0) {
      this.replaceChildren();
      return;
    }
    const min = Math.min(...values);
    const max = Math.max(...values);
    const range = max - min;
    const pts = values.map((_, i) => point(values, i, min, range));
    const list = pts.map(([x, y]) => `${x},${y}`).join(" ");
    const svg = node("svg", {
      class: "uk-sparkline__svg",
      viewBox: `0 0 ${W} ${H}`,
      preserveAspectRatio: "none",
      role: "img",
      "aria-label": summary(values, label)
    });
    if (this.hasAttribute("area") && values.length > 1) {
      svg.append(
        node("polygon", {
          class: "uk-sparkline__area",
          points: `${list} ${W},${H} 0,${H}`
        })
      );
    }
    svg.append(
      values.length > 1 ? node("polyline", { class: "uk-sparkline__line", points: list }) : node("path", {
        class: "uk-sparkline__line",
        d: `M0,${pts[0]?.[1]} H${W}`
      })
    );
    const dot = (kind, i) => {
      const [x, y] = pts[i];
      return node("path", {
        class: "uk-sparkline__dot",
        "data-kind": kind,
        d: `M${x},${y} h0`
      });
    };
    if (this.hasAttribute("extremes") && range > 0) {
      svg.append(
        dot("min", values.indexOf(min)),
        dot("max", values.indexOf(max))
      );
    }
    if (this.hasAttribute("dot")) svg.append(dot("last", values.length - 1));
    this.replaceChildren(svg);
  }
};
define("uk-sparkline", Sparkline);

// src/components/tab-title/tab-title.ts
var bare = (title) => title.replace(/^\(\d+\+?\)\s+/, "");
var defaultFormat = (count, base) => `(${count}) ${base}`;
function createTabTitle(options = {}) {
  const format = options.format ?? defaultFormat;
  let base = options.base ?? bare(document.title);
  let applied = null;
  const sync = () => {
    if (options.base == null && applied !== null && document.title !== applied) {
      base = bare(document.title);
      applied = null;
    }
  };
  return {
    set(count) {
      sync();
      const n = Number.isFinite(count) ? Math.floor(count) : 0;
      if (n > 0) {
        applied = format(n, base);
        document.title = applied;
      } else {
        applied = null;
        document.title = base;
      }
    },
    restore() {
      sync();
      applied = null;
      document.title = base;
    }
  };
}
var TabTitleElement = class extends HTMLElement {
  static observedAttributes = ["count", "base"];
  controller = null;
  connectedCallback() {
    this.hidden = true;
    this.make();
  }
  disconnectedCallback() {
    this.controller?.restore();
    this.controller = null;
  }
  attributeChangedCallback(name) {
    if (!this.isConnected) return;
    if (name === "base") {
      this.controller?.restore();
      this.make();
    } else this.controller?.set(Number(this.getAttribute("count")));
  }
  make() {
    const base = this.getAttribute("base");
    this.controller = createTabTitle(base == null ? {} : { base });
    this.controller.set(Number(this.getAttribute("count")));
  }
};
define("uk-tab-title", TabTitleElement);

// src/components/table/table.ts
function cellValue(cell) {
  if (!cell) return "";
  return cell.dataset.value ?? (cell.textContent ?? "").trim();
}
function compare(a, b, type) {
  if (type === "number") {
    return (parseFloat(a) || 0) - (parseFloat(b) || 0);
  }
  if (type === "date") return (Date.parse(a) || 0) - (Date.parse(b) || 0);
  return a.localeCompare(b, void 0, { numeric: true, sensitivity: "base" });
}
var UkTable = class extends HTMLElement {
  status = el("div", {
    class: "uk-sr-only",
    role: "status",
    "aria-live": "polite"
  });
  connectedCallback() {
    whenParsed(() => {
      this.append(this.status);
      for (const th of this.querySelectorAll("th[data-sort]")) {
        if (!th.hasAttribute("aria-sort")) th.setAttribute("aria-sort", "none");
      }
      this.syncSelection(false);
      this.addEventListener("click", this.onClick);
      this.addEventListener("change", this.onChange);
    });
  }
  disconnectedCallback() {
    this.removeEventListener("click", this.onClick);
    this.removeEventListener("change", this.onChange);
  }
  get body() {
    return this.querySelector("tbody");
  }
  get rows() {
    return [...this.body?.querySelectorAll("tr") ?? []];
  }
  get selectedIds() {
    return this.rows.filter((r) => r.hasAttribute("data-selected")).map((r) => r.dataset.id ?? "");
  }
  sortBy(th, direction) {
    const next = direction ?? (th.getAttribute("aria-sort") === "ascending" ? "descending" : "ascending");
    for (const other of this.querySelectorAll("th[data-sort]")) {
      other.setAttribute("aria-sort", other === th ? next : "none");
    }
    const type = th.dataset.sortType ?? "string";
    const sign = next === "ascending" ? 1 : -1;
    const index = [...th.parentElement?.children ?? []].indexOf(th);
    const sorted = this.rows.map((row, i) => ({ row, i, v: cellValue(row.children[index]) })).sort((a, b) => sign * compare(a.v, b.v, type) || a.i - b.i);
    this.body?.append(...sorted.map((s) => s.row));
    const name = (th.textContent ?? "").trim();
    this.status.textContent = `Sorted by ${name}, ${next}`;
    this.dispatchEvent(
      new CustomEvent("uk-sort", {
        detail: { column: th.dataset.sort ?? "", direction: next },
        bubbles: true
      })
    );
  }
  onClick = (event) => {
    const button = event.target.closest(
      "th[data-sort] button"
    );
    const th = button?.closest("th");
    if (th) this.sortBy(th);
  };
  onChange = (event) => {
    const input = event.target;
    if (input.matches("[data-select-all]")) {
      for (const row of this.rows) this.setRow(row, input.checked);
    } else if (input.matches("[data-select]")) {
      const row = input.closest("tr");
      if (row) this.setRow(row, input.checked);
    } else {
      return;
    }
    this.syncSelection(true);
  };
  setRow(row, on) {
    row.toggleAttribute("data-selected", on);
    const box = row.querySelector("[data-select]");
    if (box) box.checked = on;
  }
  syncSelection(announce) {
    const rows = this.rows;
    for (const row of rows) {
      const box = row.querySelector("[data-select]");
      if (box)
        this.setRow(row, box.checked || row.hasAttribute("data-selected"));
    }
    const all = this.querySelector("[data-select-all]");
    const count = rows.filter((r) => r.hasAttribute("data-selected")).length;
    if (all) {
      all.checked = rows.length > 0 && count === rows.length;
      all.indeterminate = count > 0 && count < rows.length;
    }
    if (!announce) return;
    this.dispatchEvent(
      new CustomEvent("uk-selection", {
        detail: { ids: this.selectedIds },
        bubbles: true
      })
    );
  }
};
define("uk-table", UkTable);

// src/components/tabs/tabs.ts
var Tabs = class extends HTMLElement {
  list = null;
  connectedCallback() {
    whenParsed(() => {
      this.list = this.querySelector('[role="tablist"]');
      if (!this.list) return;
      const tabs = this.tabs;
      for (const tab of tabs) {
        if (!tab.id) tab.id = nextId("uk-tab");
      }
      const current = tabs.find((t) => t.getAttribute("aria-selected") === "true") ?? tabs.find((t) => !t.hasAttribute("disabled"));
      if (current) this.select(current, false);
      this.list.addEventListener("click", this.onClick);
      this.list.addEventListener("keydown", this.onKeyDown);
    });
  }
  disconnectedCallback() {
    this.list?.removeEventListener("click", this.onClick);
    this.list?.removeEventListener("keydown", this.onKeyDown);
  }
  get manual() {
    return this.hasAttribute("manual");
  }
  get tabs() {
    return [
      ...this.list?.querySelectorAll('[role="tab"]') ?? []
    ];
  }
  panelOf(tab) {
    const id = tab.getAttribute("aria-controls");
    return id ? document.getElementById(id) : null;
  }
  select(tab, announce = true) {
    for (const t of this.tabs) {
      const on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      const panel = this.panelOf(t);
      if (panel) {
        panel.hidden = !on;
        if (!panel.getAttribute("aria-labelledby")) {
          panel.setAttribute("aria-labelledby", t.id);
        }
      }
    }
    if (announce) {
      this.dispatchEvent(
        new CustomEvent("uk-tab", {
          detail: { id: tab.getAttribute("aria-controls") ?? tab.id, tab },
          bubbles: true
        })
      );
    }
  }
  onClick = (event) => {
    const tab = event.target.closest(
      '[role="tab"]'
    );
    if (tab && !tab.hasAttribute("disabled")) this.select(tab);
  };
  onKeyDown = (event) => {
    const tabs = this.tabs.filter((t) => !t.hasAttribute("disabled"));
    const at = tabs.indexOf(
      event.target.closest(
        '[role="tab"]'
      )
    );
    if (at < 0) return;
    let next;
    switch (event.key) {
      case "ArrowRight":
        next = (at + 1) % tabs.length;
        break;
      case "ArrowLeft":
        next = (at - 1 + tabs.length) % tabs.length;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = tabs.length - 1;
        break;
      case "Enter":
      case " ":
        event.preventDefault();
        if (this.manual) this.select(tabs[at]);
        return;
      default:
        return;
    }
    event.preventDefault();
    const tab = tabs[next];
    if (this.manual) {
      for (const t of this.tabs) t.tabIndex = t === tab ? 0 : -1;
    } else {
      this.select(tab);
    }
    tab.focus();
  };
};
define("uk-tabs", Tabs);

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
    const {
      message,
      title,
      tone = "info",
      action,
      link,
      onDismiss,
      duration = 4e3
    } = options;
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
    let timer3 = null;
    let remaining = duration;
    let startedAt = 0;
    let gone = false;
    const dismiss = (reason = "api") => {
      if (gone) return;
      gone = true;
      if (timer3) clearTimeout(timer3);
      toast2.dataset.leaving = "";
      onDismiss?.(reason);
      toast2.dispatchEvent(
        new CustomEvent("uk-toast-dismiss", {
          bubbles: true,
          detail: { reason }
        })
      );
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
        dismiss("action");
      });
      actions.append(button);
    }
    if (link) {
      const anchor = el(
        "a",
        { class: "uk-btn uk-btn--quiet uk-toast__link", href: link.href },
        link.label
      );
      if (link.target) {
        anchor.target = link.target;
        if (link.target === "_blank") anchor.rel = "noopener";
      }
      anchor.addEventListener("click", () => dismiss("link"));
      actions.append(anchor);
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
    close.addEventListener("click", () => dismiss("close"));
    actions.append(close);
    toast2.append(actions);
    if (duration > 0) {
      const progress = el("div", { class: "uk-toast__progress" });
      toast2.style.setProperty("--uk-toast-duration", `${duration}ms`);
      toast2.append(progress);
      const start = () => {
        startedAt = Date.now();
        timer3 = setTimeout(() => dismiss("timeout"), remaining);
        progress.style.animationPlayState = "running";
      };
      const pause = () => {
        if (!timer3) return;
        clearTimeout(timer3);
        timer3 = null;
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
    if (options.position) region.setAttribute("position", options.position);
    document.body.append(region);
  }
  return region.show(options);
}

// src/components/tooltip/tooltip.ts
var DELAY = 500;
var sharedTip = null;
var timer2 = null;
var active = null;
function shared() {
  if (!sharedTip?.isConnected) {
    sharedTip = document.createElement("div");
    sharedTip.className = "uk-tooltip";
    sharedTip.id = nextId("uk-tooltip");
    sharedTip.setAttribute("role", "tooltip");
    sharedTip.hidden = true;
    document.body.append(sharedTip);
  }
  return sharedTip;
}
function describe(target, id, on) {
  const ids = (target.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(Boolean);
  const next = on ? [.../* @__PURE__ */ new Set([...ids, id])] : ids.filter((x) => x !== id);
  if (next.length) target.setAttribute("aria-describedby", next.join(" "));
  else target.removeAttribute("aria-describedby");
}
function resolve(node2) {
  for (let n = node2; n; n = n.parentElement) {
    const text = n.getAttribute("data-tooltip");
    if (text) return { target: n, tip: shared(), text };
    if (n.id) {
      const tip = [
        ...document.querySelectorAll("uk-tooltip")
      ].find((t) => t.getAttribute("for") === n.id);
      if (tip) return { target: n, tip, text: null };
    }
  }
  return null;
}
function hide() {
  if (timer2) clearTimeout(timer2);
  timer2 = null;
  if (!active) return;
  const { tip, target, text, release } = active;
  active = null;
  tip.hidden = true;
  if (text !== null) describe(target, tip.id, false);
  release();
}
function show(hit) {
  hide();
  const { tip, target, text } = hit;
  if (text !== null) {
    tip.textContent = text;
    describe(target, tip.id, true);
  }
  tip.hidden = false;
  place(target, tip, "top");
  active = { ...hit, release: openLayer(hide) };
}
function schedule(hit) {
  if (active?.target === hit.target) return;
  if (timer2) clearTimeout(timer2);
  timer2 = setTimeout(() => show(hit), DELAY);
}
function onOver(event) {
  if (event.pointerType === "touch") return;
  const hit = resolve(event.target);
  if (hit) schedule(hit);
}
function onOut(event) {
  const hit = resolve(event.target);
  if (!hit) return;
  const to = event.relatedTarget;
  if (to && hit.target.contains(to)) return;
  if (!active || active.target === hit.target) hide();
}
function onFocusIn(event) {
  const hit = resolve(event.target);
  if (hit) show(hit);
}
function onFocusOut(event) {
  if (resolve(event.target)) hide();
}
if (typeof document !== "undefined") {
  const root = document.documentElement;
  if (!root.hasAttribute("data-uk-tooltips")) {
    root.setAttribute("data-uk-tooltips", "");
    document.addEventListener("pointerover", onOver);
    document.addEventListener("pointerout", onOut);
    document.addEventListener("pointerdown", hide);
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", onFocusOut);
  }
}
var Tooltip = class extends HTMLElement {
  connectedCallback() {
    this.classList.add("uk-tooltip");
    this.setAttribute("role", "tooltip");
    if (!this.id) this.id = nextId("uk-tooltip");
    if (active?.tip !== this) this.hidden = true;
    whenParsed(() => {
      const target = document.getElementById(this.getAttribute("for") ?? "");
      if (target) describe(target, this.id, true);
    });
  }
  disconnectedCallback() {
    if (active?.tip === this) hide();
  }
};
define("uk-tooltip", Tooltip);

// src/components/transcript/transcript.ts
var BOTTOM_SLACK2 = 24;
var ANNOUNCE_MS = 1200;
var Transcript = class extends HTMLElement {
  jump = el("button", {
    class: "uk-btn uk-transcript__jump",
    type: "button",
    hidden: ""
  });
  live = el("div", {
    class: "uk-sr-only",
    role: "status",
    "aria-live": "polite"
  });
  unseen = 0;
  pending = 0;
  announceTimer = null;
  connectedCallback() {
    const scroller = this.scroller;
    if (!scroller.hasAttribute("tabindex")) scroller.tabIndex = 0;
    if (!scroller.hasAttribute("role")) scroller.setAttribute("role", "region");
    if (!scroller.hasAttribute("aria-label") && !scroller.hasAttribute("aria-labelledby")) {
      scroller.setAttribute("aria-label", "Transcript");
    }
    for (const turn of this.turns) turn.tabIndex = -1;
    if (!this.contains(this.jump)) this.append(this.jump, this.live);
    this.addEventListener("keydown", this.onKeyDown);
    scroller.addEventListener("scroll", this.onScroll);
    this.jump.addEventListener("click", this.toTail);
    this.toTail();
  }
  disconnectedCallback() {
    this.removeEventListener("keydown", this.onKeyDown);
    this.scroller.removeEventListener("scroll", this.onScroll);
    this.jump.removeEventListener("click", this.toTail);
    if (this.announceTimer) clearTimeout(this.announceTimer);
    this.announceTimer = null;
  }
  get scroller() {
    return this.querySelector(".uk-transcript") ?? this;
  }
  get turns() {
    return [...this.scroller.querySelectorAll(".uk-turn")];
  }
  /** Turns added while the reader was scrolled away from the tail. */
  get newCount() {
    return this.unseen;
  }
  get atTail() {
    const s = this.scroller;
    return s.scrollHeight - s.scrollTop - s.clientHeight <= BOTTOM_SLACK2;
  }
  addTurns(...nodes) {
    const follow = this.atTail;
    this.scroller.append(...nodes);
    for (const node2 of nodes) {
      if (node2 instanceof HTMLElement && node2.classList.contains("uk-turn")) {
        node2.tabIndex = -1;
      }
    }
    this.pending += nodes.length;
    if (follow) {
      this.toTail();
    } else {
      this.unseen += nodes.length;
      this.renderJump();
    }
    this.scheduleAnnounce();
  }
  toTail = () => {
    const s = this.scroller;
    s.scrollTop = s.scrollHeight;
    this.unseen = 0;
    this.renderJump();
  };
  renderJump() {
    this.jump.hidden = this.unseen === 0;
    this.jump.textContent = this.unseen > 0 ? `Jump to latest \xB7 ${this.unseen} new` : "";
  }
  scheduleAnnounce() {
    if (this.announceTimer) return;
    this.announceTimer = setTimeout(() => {
      this.announceTimer = null;
      const n = this.pending;
      this.pending = 0;
      this.live.textContent = n === 1 ? "1 new message" : `${n} new messages`;
    }, ANNOUNCE_MS);
  }
  onScroll = () => {
    if (this.unseen > 0 && this.atTail) {
      this.unseen = 0;
      this.renderJump();
    }
  };
  currentTurn() {
    const active2 = document.activeElement;
    return active2 instanceof HTMLElement && this.contains(active2) ? active2.closest(".uk-turn") : null;
  }
  onKeyDown = (event) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (isTyping(event)) return;
    if (event.key === "j" || event.key === "k") {
      const turns = this.turns;
      if (turns.length === 0) return;
      const at = this.currentTurn();
      const i = at ? turns.indexOf(at) : -1;
      const next = event.key === "j" ? turns[Math.min(i + 1, turns.length - 1)] : turns[i < 0 ? turns.length - 1 : Math.max(i - 1, 0)];
      event.preventDefault();
      next?.focus();
      next?.scrollIntoView?.({ block: "nearest" });
    } else if (event.key === "e") {
      const active2 = document.activeElement;
      const tool = active2?.closest("details.uk-tool") ?? this.currentTurn()?.querySelector(
        "details.uk-tool"
      );
      if (!tool) return;
      event.preventDefault();
      tool.open = !tool.open;
    }
  };
};
define("uk-transcript", Transcript);
export {
  AUDIT_LABEL,
  AUDIT_TONE,
  AmbientStrip,
  ApprovalCard,
  AttentionBadge,
  Banner,
  BatchApproval,
  CommandPalette,
  Composer,
  CountHeader,
  CounterBadge,
  DELIVERY_LABEL,
  DiffView,
  Field,
  FileTree,
  HoldButton,
  HubTile,
  ICON_NAMES,
  ItemCost,
  KEYMAP,
  Log,
  MACHINE_STATUS,
  Machine,
  Menu,
  NotificationFeed,
  PR_LABEL,
  PR_ORDER,
  Popover,
  Pr,
  PrBadge,
  PrPanel,
  QuestionCard,
  RISK,
  Review,
  ReviewQueue,
  SECTIONS,
  STATES,
  SegmentedControl,
  SessionList,
  ShortcutSheet,
  Sparkline,
  SpendMeter,
  StateLabel,
  StatusGlyph,
  TabTitleElement,
  Tabs,
  ToastRegion,
  Tooltip,
  Transcript,
  UkCombobox,
  UkDialog,
  UkSearch,
  UkSlider,
  UkTable,
  UkTextarea,
  UndoBar,
  UsageMeter,
  allWorking,
  ambientSummary,
  arm,
  auditRow,
  comboLabel,
  commandPattern,
  copyText,
  countSessions,
  createTabTitle,
  define,
  describeMatches,
  disarm,
  fileKind,
  flash,
  formatAge,
  formatCost,
  formatCount,
  formatSize,
  groupSessions,
  handleEscape,
  hasFilters,
  isStateId,
  isTyping,
  kindLabel,
  lastSeenText,
  loudestPr,
  loudestState,
  machineLevel,
  markCopied,
  markCopyFailed,
  matches,
  matchesPattern,
  matchesQuery,
  money,
  onTick,
  parseCombo,
  parseQuery,
  parseSince,
  parseUnifiedDiff,
  parseValues,
  pushEscape,
  readPolicy,
  renderKeymap,
  riskLevel,
  sectionOf,
  setIndeterminate,
  splitRows,
  stateInfo,
  subjectPattern,
  summariseHub,
  summary,
  syncIndeterminate,
  titleWithCount,
  toast,
  trendOf,
  usageLevel
};
//# sourceMappingURL=ui-kit.js.map