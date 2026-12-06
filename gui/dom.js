// The only way the GUI builds DOM: text goes in as text nodes, never
// as markup. Names, messages and titles come from trackers and sites; nothing here parses HTML.
// tools/gui/lint.py refuses innerHTML, outerHTML, insertAdjacentHTML, document.write and inline
// style attributes in the GUI's scripts.

const SVG = "http://www.w3.org/2000/svg";

function append(el, kids) {
  for (const k of kids) {
    if (k == null || k === false) continue;
    if (Array.isArray(k)) append(el, k);
    else el.append(k instanceof Node ? k : document.createTextNode(String(k)));
  }
}

function props(el, p) {
  for (const [k, v] of Object.entries(p || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
    else if (k === "style") throw new Error("h: no style attribute (the CSP refuses it); use a class");
    else el.setAttribute(k, v === true ? "" : String(v));
  }
}

/** An element: h("a", {href: "#/x", class: "link", onclick: f}, "text", child, [more]). */
export function h(tag, p, ...kids) {
  const el = document.createElement(tag);
  props(el, p);
  append(el, kids);
  return el;
}

/** Replaces the children of `el` with `kids` (text or nodes). */
export function fill(el, ...kids) {
  el.replaceChildren();
  append(el, kids);
  return el;
}

// Icons only where they say what words cannot fit: a status dot beside its
// word, a chevron, close, menu, the sort arrows, and the icon-only buttons of dense rows. 24 px
// stroke paths; the status names are dots (filled; "off" a ring), always beside a word.
const DOT = "M12 5.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13z";
const DOTS = new Set(["ok", "warning", "error", "notice", "off"]);
const ICONS = {
  menu: ["M4 7h16", "M4 12h16", "M4 17h16"],
  close: ["M7 7l10 10", "M17 7L7 17"],
  eye: ["M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"],
  eyeOff: ["M3 3l18 18", "M10.6 5.6A9.9 9.9 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-3 3.8", "M6.6 6.6A16.4 16.4 0 0 0 2.5 12s3.5 6.5 9.5 6.5a9.4 9.4 0 0 0 4.4-1.1", "M9.9 9.9a3 3 0 0 0 4.2 4.2"],
  copy: ["M9 9h11v11H9z", "M5 15H4V4h11v1"],
  up: ["M12 18V6", "M7 11l5-5 5 5"],
  down: ["M12 6v12", "M17 13l-5 5-5-5"],
  download: ["M12 4v11", "M7.5 10.5L12 15l4.5-4.5", "M4 16v4h16v-4"],
  chevron: ["M7 10l5 5 5-5"],
  sort: ["M8 9l4-4 4 4", "M8 15l4 4 4-4"],
  more: ["M5.5 12h.01", "M12 12h.01", "M18.5 12h.01"],
  search: ["M10.5 17.5a7 7 0 1 0 0-14 7 7 0 0 0 0 14z", "M15.5 15.5L20.5 20.5"],
  plus: ["M12 5v14", "M5 12h14"],
};

// Each icon built once, then cloned: a list redraw makes two per row.
const built = new Map();

/** An icon, hidden from assistive technology (the text beside it says the same). */
export function icon(name, cls) {
  const key = name + " " + (cls || "");
  let s = built.get(key);
  if (!s) {
    s = document.createElementNS(SVG, "svg");
    s.setAttribute("viewBox", "0 0 24 24");
    s.setAttribute("aria-hidden", "true");
    s.setAttribute("focusable", "false");
    s.setAttribute("class", "icon" + (DOTS.has(name) ? ` dot dot-${name}` : "") + (cls ? " " + cls : ""));
    for (const d of DOTS.has(name) ? [DOT] : ICONS[name] || []) {
      const p = document.createElementNS(SVG, "path");
      p.setAttribute("d", d);
      s.append(p);
    }
    built.set(key, s);
  }
  return s.cloneNode(true);
}

/** A file path that may wrap after each "/" (and only inside a part too long for the line); a
 * trailing "/" stays with what it ends. */
export function path(text) {
  const parts = String(text).split("/");
  return h("span", {class: "mono path"}, parts.flatMap((p, i) => !i ? [p] : p ? [document.createElement("wbr"), "/" + p] : ["/"]));
}

const rel = new Intl.RelativeTimeFormat("en", {numeric: "auto"});
const abs = new Intl.DateTimeFormat("en", {dateStyle: "medium", timeStyle: "medium"});
const STEPS = [[60, "second"], [60, "minute"], [24, "hour"], [7, "day"], [4.348, "week"], [12, "month"], [Infinity, "year"]];

/** A relative time ("5 minutes ago") with the absolute one as its tooltip, in a <time>. */
export function when(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return h("span", null, String(iso));
  let v = (d.getTime() - Date.now()) / 1000;
  let unit = "second";
  for (const [n, u] of STEPS) {
    unit = u;
    if (Math.abs(v) < n) break;
    v /= n;
  }
  return h("time", {datetime: d.toISOString(), title: abs.format(d)}, rel.format(Math.round(v), unit));
}

const hm = new Intl.DateTimeFormat("en", {timeStyle: "short"});
const dhm = new Intl.DateTimeFormat("en", {month: "short", day: "numeric", hour: "numeric", minute: "2-digit"});

/** A moment as a clock time ("10:55 PM"; with the date when it is not today), the full one as its tooltip. */
export function clock(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return h("span", null, String(iso));
  const today = d.toDateString() === new Date().toDateString();
  return h("time", {datetime: d.toISOString(), title: abs.format(d)}, (today ? hm : dhm).format(d));
}

const num = new Intl.NumberFormat("en");
export const count = n => num.format(n);

/** "1 indexer", "2 indexers". */
export const plural = (n, one, many) => `${count(n)} ${n === 1 ? one : many || one + "s"}`;

/**
 * Shows `skeleton()` in `el` only if `promise` takes longer than 300 ms (nothing
 * for quick loads), then whatever the caller renders. Resolves to the promise's value.
 */
export async function pending(el, promise, skeleton) {
  const t = setTimeout(() => fill(el, skeleton()), 300);
  try {
    return await promise;
  } finally {
    clearTimeout(t);
  }
}

// ---- the theme ----------------------------------------------------------------------------------
// "system", "light" or "dark": this browser's choice, kept in localStorage for theme.js to apply
// before the next first paint ("system" is no entry: prefers-color-scheme decides, tokens.css).
// Not a server setting. Set here, not by clicking a control, so the palette's commands work on
// every screen; a theme control on the page (`[data-theme-value]`, Settings, General) follows.

/** The theme in effect: "system", "light" or "dark". */
export const theme = () => document.documentElement.dataset.theme || "system";

/** Applies and keeps theme `t`, and shows it pressed on any theme control on the page. */
export function setTheme(t) {
  try {
    if (t === "system") localStorage.removeItem("dredgr.theme");
    else localStorage.setItem("dredgr.theme", t);
  } catch (e) { /* this page only */ }
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  for (const b of document.querySelectorAll("[data-theme-value]")) b.setAttribute("aria-pressed", String(b.dataset.themeValue === t));
}
