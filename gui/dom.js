// Text goes in as text nodes, never as markup: names, messages and titles come from trackers and
// sites.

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

export function fill(el, ...kids) {
  el.replaceChildren();
  append(el, kids);
  return el;
}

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

export function clock(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return h("span", null, String(iso));
  const today = d.toDateString() === new Date().toDateString();
  return h("time", {datetime: d.toISOString(), title: abs.format(d)}, (today ? hm : dhm).format(d));
}

const num = new Intl.NumberFormat("en");
export const count = n => num.format(n);
/** A duration of `ms` milliseconds in one rounded unit ("45 s", "3 min", "5 h", "2 d"); negative reads as 0 s. */
export function span(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.round(s / 60)} min` : s < 172800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86400)} d`;
}

export const plural = (n, one, many) => `${count(n)} ${n === 1 ? one : many || one + "s"}`;

/** Focuses `target()` (null: nothing) once the page is drawn, unless `signal` aborted; only with a fine pointer (a touch screen's keyboard would cover the page). */
export function focusSoon(signal, target) {
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) setTimeout(() => { if (!signal.aborted) target()?.focus(); }, 0);
}

/** A grey bar standing for text still being read. */
export const bar = () => h("span", {class: "skeleton-bar"});

export async function pending(el, promise, skeleton) {
  const t = setTimeout(() => fill(el, skeleton()), 300);
  try {
    return await promise;
  } finally {
    clearTimeout(t);
  }
}

/** The theme in effect: "system", "light" or "dark". */
export const theme = () => document.documentElement.dataset.theme || "system";

export function setTheme(t) {
  try {
    if (t === "system") localStorage.removeItem("dredgr.theme");
    else localStorage.setItem("dredgr.theme", t);
  } catch (e) { /* this page only */ }
  if (t === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = t;
  for (const b of document.querySelectorAll("[data-theme-value]")) b.setAttribute("aria-pressed", String(b.dataset.themeValue === t));
}

const sheets = new Map();

/** Loads the stylesheet at `href` once; resolves when it is applied or failed (a missing sheet must not block a screen). */
export function stylesheet(href) {
  if (!sheets.has(href)) sheets.set(href, new Promise(done => document.head.append(h("link", {rel: "stylesheet", href, onload: done, onerror: done}))));
  return sheets.get(href);
}
