// The only way the GUI builds DOM (docs/GUI.md, "Hostile text"): text goes in as text nodes, never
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

// 24 px stroke icons; each status icon is drawn differently, so status never rests on colour alone.
const ICONS = {
  ok: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M8 12.5l2.7 2.7L16.2 9.5"],
  warning: ["M10.3 4.2L2.6 17.6A2 2 0 0 0 4.3 20.6h15.4a2 2 0 0 0 1.7-3L13.7 4.2a2 2 0 0 0-3.4 0z", "M12 9.5v4", "M12 17h.01"],
  error: ["M8.1 2.8h7.8l5.3 5.3v7.8l-5.3 5.3H8.1l-5.3-5.3V8.1z", "M15 9l-6 6", "M9 9l6 6"],
  notice: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M12 11v5.5", "M12 7.5h.01"],
  menu: ["M4 6.5h16", "M4 12h16", "M4 17.5h16"],
  close: ["M6 6l12 12", "M18 6L6 18"],
  refresh: ["M20 11.5A8 8 0 0 0 6.1 6.6L4 8.5", "M4 4v4.5h4.5", "M4 12.5a8 8 0 0 0 13.9 4.9l2.1-1.9", "M20 20v-4.5h-4.5"],
  eye: ["M2.5 12s3.5-6.5 9.5-6.5 9.5 6.5 9.5 6.5-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"],
  eyeOff: ["M3 3l18 18", "M10.6 5.6A9.9 9.9 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a17 17 0 0 1-3 3.8", "M6.6 6.6A16.4 16.4 0 0 0 2.5 12s3.5 6.5 9.5 6.5a9.4 9.4 0 0 0 4.4-1.1", "M9.9 9.9a3 3 0 0 0 4.2 4.2"],
  logout: ["M9.5 20.5H5.5a1.5 1.5 0 0 1-1.5-1.5V5a1.5 1.5 0 0 1 1.5-1.5h4", "M16 16.5l4.5-4.5L16 7.5", "M20.5 12H9.5"],
  clock: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M12 7v5l3.5 2"],
  pulse: ["M3 12h4l2.5-6.5 5 13 2.5-6.5h4"],
  off: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M8 12h8"],
  list: ["M9 6h11", "M9 12h11", "M9 18h11", "M4.5 6h.01", "M4.5 12h.01", "M4.5 18h.01"],
  copy: ["M9 9h11v11H9z", "M5 15H4V4h11v1"],
  back: ["M19 12H5", "M11 6l-6 6 6 6"],
  up: ["M12 19V5", "M6 11l6-6 6 6"],
  down: ["M12 5v14", "M18 13l-6 6-6-6"],
  download: ["M12 4v11", "M7.5 10.5L12 15l4.5-4.5", "M4 16v4h16v-4"],
  chevron: ["M6 9.5l6 6 6-6"],
  sort: ["M8 9l4-4 4 4", "M8 15l4 4 4-4"],
  more: ["M5.5 12h.01", "M12 12h.01", "M18.5 12h.01"],
  test: ["M5 4.5v15l14-7.5z"],
  trash: ["M4 7h16", "M10 11v6", "M14 11v6", "M6 7l1 13h10l1-13", "M9 7V4h6v3"],
  search: ["M10.5 17.5a7 7 0 1 0 0-14 7 7 0 0 0 0 14z", "M15.5 15.5L20.5 20.5"],
  arrow: ["M5 12h14", "M13 6l6 6-6 6"],
  theme: ["M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z", "M12 3v18", "M12 8l4.5-4", "M12 13l7-6.5", "M12 18l8-7"],
  filter: ["M4 5h16l-6 7.5V19l-4-2v-4.5z"],
  tick: ["M5 4h14v16H5z", "M8.5 12l2.5 2.5 4.5-5"],
  upload: ["M12 15.5V4", "M7 9l5-5 5 5", "M4 15v4.5h16V15"],
  plus: ["M12 5v14", "M5 12h14"],
  edit: ["M4 20h4L19 9l-4-4L4 16z", "M13.5 6.5l4 4"],
  apps: ["M4 4h6.5v6.5H4z", "M13.5 4H20v6.5h-6.5z", "M4 13.5h6.5V20H4z", "M13.5 13.5H20V20h-6.5z"],
};

// Each icon built once, then cloned: a list redraw makes two per row (U-11).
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
    s.setAttribute("class", "icon" + (cls ? " " + cls : ""));
    for (const d of ICONS[name] || []) {
      const p = document.createElementNS(SVG, "path");
      p.setAttribute("d", d);
      s.append(p);
    }
    built.set(key, s);
  }
  return s.cloneNode(true);
}

/** A file path that may wrap after each "/" (and only inside a part too long for the line). */
export function path(text) {
  const parts = String(text).split("/");
  return h("span", {class: "mono path"}, parts.flatMap((p, i) => i ? [document.createElement("wbr"), "/" + p] : [p]));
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
 * Shows `skeleton()` in `el` only if `promise` takes longer than 300 ms (docs/GUI.md, States:
 * nothing for quick loads), then whatever the caller renders. Resolves to the promise's value.
 */
export async function pending(el, promise, skeleton) {
  const t = setTimeout(() => fill(el, skeleton()), 300);
  try {
    return await promise;
  } finally {
    clearTimeout(t);
  }
}
