// The shell (docs/GUI.md screen 1, G0f, U-7): the key gate or login or the frame (navigation, the screen's
// header with the health indicator, the screen), the router, and the states every screen shares:
// dredgr not answering, the key refused, a problem loading.
//
// Routing is by hash (#/system, #/indexers/12?tag=3): the document is always {base}/, so relative
// URLs hold under any URL base and dredgr serves one file for every screen. A screen is a module
// under screens/ exporting `title` and `render({el, params, query, signal})`, loaded when first
// shown; it throws ApiError on failure and the shell shows the state. A screen that also exports
// `update({params, query})` takes a change of its own URL (a filter, a selection) in place: it
// returns true when it did, and the shell then leaves the screen, its data and the focus alone.
// A screen may export `commands()`: its actions for the command palette now (palette.js), and
// `findable(signal)`: items the palette finds by typing (its entry's `find` names the group).

import {h, icon, fill} from "./dom.js";
import {api, events, ApiError} from "./api.js";
import * as auth from "./auth.js";
import {healthIndicator} from "./health.js";
import * as openapi from "./openapi.js";

// The screens, in navigation order; each hidden when dredgr lacks its operation (openapi.js).
const SCREENS = [
  {route: "indexers", label: "Indexers", op: "GET /indexers", find: 1, load: () => import("./screens/indexers.js")},
  {route: "search", label: "Search", op: "GET /search", keywords: "find release query",
    load: () => import("./screens/search.js")},
  {route: "apps", label: "Apps", op: "GET /apps", find: 1, load: () => import("./screens/apps.js")},
  {route: "history", label: "History", op: "GET /history", keywords: "queries grabs rss activity log",
    load: () => import("./screens/history.js")},
  // History's other view (G8b): its tabs lead here; in the palette's Go to (`go`).
  {route: "stats", label: "Stats", op: "GET /stats", nav: false, go: true, parent: "history",
    keywords: "statistics history numbers failures times", load: () => import("./screens/stats.js")},
  {route: "proxies", label: "Indexer proxies", op: "GET /proxies", find: 1, keywords: "flaresolverr socks http cloudflare",
    load: () => import("./screens/proxies.js")},
  {route: "tags", label: "Tags", op: "GET /tags", find: 1, keywords: "labels", load: () => import("./screens/tags.js")},
  {route: "system", label: "Health", op: "GET /system/status", keywords: "system status version",
    load: () => import("./screens/system.js")},
  // A notice of where the log is until the API can read it (U-40).
  {route: "logs", label: "Logs", op: "GET /system/status", keywords: "log file level debug", load: () => import("./screens/logs.js")},
  {route: "settings", label: "Settings", op: "GET /settings", keywords: "configuration options backup restore webhooks definitions global proxy",
    load: () => import("./screens/settings.js")},
  // Not in the navigation: reached from the Indexers empty state and the palette (G3a, U-13).
  {route: "import", label: "Import from Prowlarr", op: "POST /import", nav: false, parent: "indexers",
    load: () => import("./screens/import.js")},
  // Not in the navigation: Indexers' toolbar, its empty state and the palette lead here (G4a).
  {route: "add", label: "Add indexer", op: "POST /indexers", nav: false, parent: "indexers",
    load: () => import("./screens/add.js")},
  // Not in the navigation: an indexer's detail, its row menu and the palette lead here (G4d).
  {route: "edit", label: "Edit indexer", op: "PATCH /indexers/{id}", nav: false, parent: "indexers",
    load: () => import("./screens/edit.js")},
];
const listed = () => SCREENS.filter(s => s.nav !== false && openapi.has(s.op));
const home = () => (listed()[0] || SCREENS[0]);
const RETRY = [2, 4, 8, 15, 30]; // seconds between tries while dredgr does not answer
const MAC = /Mac|iPhone|iPad/.test(navigator.platform);
const PALETTE_KEY = MAC ? "⌘K" : "Ctrl K";

const root = document.body;
let frame = null; // the frame's parts while it shows
let shown = null; // {abort, name, mod} of the screen on show
let focusTitle = false; // after the first screen, a navigation moves focus to the new title
let gating = false;
let palette = null; // palette.js once loaded (a promise of it)

function route() {
  const [path, q = ""] = location.hash.replace(/^#\/?/, "").split("?");
  const parts = path.split("/").filter(Boolean).map(p => { try { return decodeURIComponent(p); } catch (e) { return p; } });
  return {name: parts[0] || "", params: parts.slice(1), query: new URLSearchParams(q)};
}

const describe = e => e instanceof ApiError && e.problem
  ? [e.problem.title, e.problem.detail].filter(Boolean).join(": ") || `HTTP ${e.status}` : String(e?.message || e);

// ---- the key ----------------------------------------------------------------------------------

async function toGate(reason, a) {
  if (gating) return;
  gating = true;
  closeFrame();
  await (await import("./login.js")).enter(root, reason, a);
  gating = false;
  focusTitle = false;
  openFrame();
}

// ---- the frame ----------------------------------------------------------------------------------

// The theme: three toggle buttons (System, Light, Dark), the pressed one in effect; kept in
// localStorage for theme.js to apply before the next first paint.
function themeControl() {
  let current = "system";
  try { current = localStorage.getItem("dredgr.theme") || "system"; } catch (e) { /* the system's */ }
  const buttons = ["system", "light", "dark"].map(t => h("button", {type: "button", class: "segment", "data-theme-value": t,
    "aria-pressed": String(t === current)}, t[0].toUpperCase() + t.slice(1)));
  for (const b of buttons) b.addEventListener("click", () => {
    const t = b.dataset.themeValue;
    try {
      if (t === "system") localStorage.removeItem("dredgr.theme");
      else localStorage.setItem("dredgr.theme", t);
    } catch (e) { /* this page only */ }
    if (t === "system") delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = t;
    for (const o of buttons) o.setAttribute("aria-pressed", String(o === b));
  });
  return h("div", {class: "theme"}, h("span", {id: "theme-label", class: "label"}, "Theme"),
    h("div", {class: "segmented", role: "group", "aria-labelledby": "theme-label"}, buttons));
}

// "Sign out" either way (G-5); with the key it asks first: without the key this browser cannot get back in.
function forgetControl() {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "forget-title"},
    h("form", {method: "dialog"},
      h("h2", {id: "forget-title"}, "Sign out?"),
      h("p", {class: "muted"}, "This browser forgets the API key and asks for it again; you need the key to get back in."),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "forget", class: "btn danger-btn"}, "Sign out"))));
  dialog.addEventListener("close", () => {
    if (dialog.returnValue !== "forget") return;
    auth.forget();
    toGate();
  });
  const out = auth.usesLogin();
  const button = h("button", {type: "button", class: "btn quiet", id: "forget-key", title: out ? null : "Forgets the API key on this browser"}, h("span", null, "Sign out"));
  button.addEventListener("click", () => out ? toGate("out") : (dialog.returnValue = "", dialog.showModal()));
  return [button, dialog];
}

function openFrame() {
  const nav = h("ul", {class: "nav-list"});
  const menu = h("button", {type: "button", class: "btn icon-btn menu-button", "aria-expanded": "false",
    "aria-controls": "side-body", "aria-label": "Menu"}, icon("menu"));
  // The palette's way in for the pointer, showing its key: in the sidebar, or an icon in the top bar.
  const go = h("button", {type: "button", class: "go-button", "aria-keyshortcuts": "Control+K Meta+K"},
    h("span", null, "Go to…"), h("kbd", {class: "go-key", "aria-hidden": "true"}, PALETTE_KEY));
  const goSmall = h("button", {type: "button", class: "btn icon-btn go-small", "aria-label": "Go to…"}, icon("search"));
  for (const b of [go, goSmall]) b.addEventListener("click", togglePalette);
  const body = h("div", {class: "side-body", id: "side-body"},
    go,
    h("nav", {"aria-label": "Screens"}, nav),
    h("div", {class: "side-foot"}, themeControl(), forgetControl()));
  const title = h("h1", {id: "title", tabindex: "-1"});
  const health = healthIndicator();
  const conn = h("div", {class: "conn", role: "alert", hidden: true});
  const content = h("div", {id: "content", class: "content"});
  const main = h("main", {id: "main", tabindex: "-1"}, conn, h("div", {class: "bar"}, title, health.slot), health.panel, content);
  const skip = h("a", {href: "#main", class: "skip"}, "Skip to the screen");
  skip.addEventListener("click", e => { e.preventDefault(); main.focus(); });
  menu.addEventListener("click", () => setMenu(menu.getAttribute("aria-expanded") !== "true"));
  // The phone's menu: a press on the scrim under it (its ::after, so the menu's own target) closes it.
  body.addEventListener("click", e => { if (e.target === body && e.clientY > body.getBoundingClientRect().bottom) setMenu(false); });
  root.replaceChildren(skip, h("div", {class: "app"},
    h("header", {class: "side"},
      h("div", {class: "side-top"},
        h("a", {class: "brand", href: "#/"}, h("img", {src: new URL("icon.svg", import.meta.url).href, alt: "", width: 24, height: 24}), h("span", null, "dredgr")),
        h("div", {class: "side-buttons"}, goSmall, menu)),
      body),
    main));
  frame = {nav, menu, body, title, health, conn, content, retry: 0, retryTimer: 0, tick: 0, status: false};
  renderNav();
  // Health after the screen's own data: dredgr's first health check after a start holds other
  // answers back (GET /indexers waited 0.36 s behind it, release build; U-8).
  show().finally(() => frame?.health.poll(true));
  loadStatus();
}

function setMenu(open) {
  frame.menu.setAttribute("aria-expanded", String(open));
  frame.menu.replaceChildren(icon(open ? "close" : "menu"));
  frame.body.classList.toggle("open", open);
}

function closeFrame() {
  if (!frame) return;
  palette?.then(m => { if (m.isOpen()) m.toggle(); });
  frame.health.stop();
  clearTimeout(frame.retryTimer);
  clearInterval(frame.tick);
  shown?.abort.abort();
  shown = null;
  frame = null;
}

// The process behind the page: which operations it documents (openapi.js).
async function loadStatus() {
  try {
    const s = await api("system/status");
    if (!frame) return;
    frame.status = true;
    await openapi.sync(s);
  } catch (e) { /* the screen and the connection state say it */ }
}

function renderNav() {
  const name = route().name || home().route;
  const current = SCREENS.find(s => s.route === name)?.parent || name;
  fill(frame.nav, listed().map(s => h("li", null,
    h("a", {href: `#/${s.route}`, class: "nav-link", "aria-current": s.route === current ? "page" : null},
      h("span", null, s.label)))));
}

// ---- the command palette (palette.js, loaded at its first opening; G2d, U-12) ---------------------
// What it offers is gathered when it opens: the screen's own actions, the screens, the general
// ones; the indexers are found by typing.

async function offer() {
  const r = route();
  const ready = frame.content.dataset.state === "ready";
  const screens = SCREENS.filter(s => (s.nav !== false || s.go) && openapi.has(s.op));
  const theme = document.documentElement.dataset.theme || "system";
  const own = ready && shown?.mod?.commands ? await shown.mod.commands() : []; // a promise from one read on use
  const groups = [
    {name: "Actions", items: [...own.filter(c => c.group !== "View"), ...openapi.has("POST /indexers") && r.name !== "add"
      ? [{label: "Add indexer…", keywords: "new create site tracker definition torznab newznab",
        run: () => { location.hash = "#/add"; }}] : []]},
    {name: "Go to", items: screens.map(s => ({label: s.label, keywords: "screen go " + (s.keywords || ""),
      hint: s.route === r.name ? "Here" : s.go ? `In ${SCREENS.find(p => p.route === s.parent).label}` : null, run: () => { location.hash = `#/${s.route}`; }}))},
    {name: "View", items: own.filter(c => c.group === "View")},
    {name: "General", items: [
      ...["system", "light", "dark"].filter(t => t !== theme).map(t => ({label: `Theme: ${t[0].toUpperCase() + t.slice(1)}`,
        keywords: t === "system" ? "appearance auto" : "appearance mode",
        run: () => document.querySelector(`[data-theme-value=${t}]`)?.click()})),
      {label: auth.usesLogin() ? "Sign out" : "Sign out…", keywords: "api key forget log out", run: () => document.getElementById("forget-key")?.click()},
    ]},
  ];
  const finds = screens.filter(s => s.find).map(s => ({name: s.label, load: signal => s.load().then(m => m.findable(signal))}));
  return {groups, finds};
}

async function togglePalette() {
  if (!frame || gating) return;
  const mod = await (palette ||= import("./palette.js"));
  const what = await offer();
  if (frame) mod.toggle(what);
}

document.addEventListener("keydown", e => {
  if (e.key?.toLowerCase() !== "k" || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || !frame) return;
  // Not over another dialog (a delete being confirmed): Escape that first.
  if (document.querySelector("dialog[open]:not(.palette)")) return;
  e.preventDefault();
  togglePalette();
});

// ---- the screen ---------------------------------------------------------------------------------

function setTitle(text) {
  fill(frame.title, text);
  document.title = `${text} · dredgr`;
}

function state(kind, ...kids) {
  frame.content.dataset.state = kind;
  fill(frame.content, h("div", {class: "state"}, kids));
}

async function show() {
  if (!frame) return;
  const r = route();
  if (!r.name) {
    location.replace(`#/${home().route}`);
    return;
  }
  if (frame.health.panel.matches(":popover-open")) frame.health.panel.hidePopover();
  if (frame.menu.getAttribute("aria-expanded") === "true") setMenu(false);
  const el = frame.content;
  if (shown?.name === r.name && shown.mod?.update && el.dataset.state === "ready"
      && shown.mod.update({params: r.params, query: r.query})) return;
  shown?.abort.abort();
  const mine = shown = {abort: new AbortController(), name: r.name, mod: null, href: location.hash};
  renderNav();
  const def = SCREENS.find(s => s.route === r.name);
  el.dataset.screen = r.name;
  el.dataset.state = "loading";
  el.replaceChildren();
  if (!def || !openapi.has(def.op)) {
    setTitle("Not found");
    state("missing", h("p", null, "There is no page at ", h("code", null, location.hash), "."),
      h("a", {class: "btn primary", href: `#/${home().route}`}, `Go to ${home().label}`));
  } else {
    setTitle(def.label);
    try {
      const mod = await def.load();
      if (shown !== mine) return;
      mine.mod = mod;
      await mod.render({el, params: r.params, query: r.query, signal: mine.abort.signal});
      if (shown !== mine) return;
      el.dataset.state = "ready";
    } catch (e) {
      if (shown !== mine || e.name === "AbortError") return;
      if (e instanceof ApiError && e.kind === "unauthorized") return; // the gate shows
      if (e instanceof ApiError && e.kind === "unreachable") unreachableState();
      else state("error", h("h2", null, `${def.label} could not be loaded`),
        h("p", null, describe(e)), retryButton("Try again", show));
    }
  }
  if (focusTitle) frame.title.focus();
  focusTitle = true;
}

function retryButton(text, f) {
  const b = h("button", {type: "button", class: "btn"}, h("span", null, text));
  b.addEventListener("click", f);
  return b;
}

// ---- dredgr not answering ---------------------------------------------------------------------
// The screen itself says so when it could not load; over a screen already on show (its data
// getting old), a strip above the header does. Either way dredgr is tried again with growing
// pauses, and the screen loads again once it answers.

function unreachableState() {
  frame.health.offline(true);
  state("unreachable", h("h2", null, "dredgr is not answering"),
    h("p", {class: "muted"}, "It may be stopped or restarting. This page tries again by itself."),
    h("p", {class: "retry-line"}, h("span", {class: "countdown"}), retryButton("Try now", probe)));
  countdown();
}

function countdown() {
  const until = Date.now() + RETRY[Math.min(frame.retry, RETRY.length - 1)] * 1000;
  clearTimeout(frame.retryTimer);
  clearInterval(frame.tick);
  const say = () => {
    const s = Math.max(0, Math.ceil((until - Date.now()) / 1000));
    for (const c of document.querySelectorAll(".countdown")) c.textContent = `Trying again in ${s} s.`;
  };
  say();
  frame.tick = setInterval(say, 1000);
  frame.retryTimer = setTimeout(probe, until - Date.now());
}

async function probe() {
  if (!frame) return;
  clearTimeout(frame.retryTimer);
  clearInterval(frame.tick);
  for (const c of document.querySelectorAll(".countdown")) c.textContent = "Trying…";
  frame.retry++;
  try {
    await api("system/status"); // "reachable" then does the rest
  } catch (e) {
    if (frame && e.kind === "unreachable") countdown();
  }
}

events.addEventListener("unreachable", () => {
  if (!frame || frame.conn.hidden === false || frame.content.dataset.state === "unreachable") return;
  if (frame.content.dataset.state !== "ready") return; // the screen's own failure shows it
  fill(frame.conn, icon("error"), h("span", null, "dredgr is not answering; what shows may be out of date."),
    h("span", {class: "countdown"}), retryButton("Try now", probe));
  frame.conn.hidden = false;
  frame.health.offline(true);
  countdown();
});

events.addEventListener("reachable", () => {
  if (!frame || (frame.conn.hidden && frame.content.dataset.state !== "unreachable")) return;
  clearTimeout(frame.retryTimer);
  clearInterval(frame.tick);
  frame.retry = 0;
  const reload = frame.content.dataset.state === "unreachable";
  frame.conn.hidden = true;
  frame.conn.replaceChildren();
  frame.health.offline(false);
  if (reload) show();
  frame.health.poll();
  if (!frame.status) loadStatus();
});

events.addEventListener("unauthorized", () => { if (frame) toGate("refused"); });

// Leaving a screen with changes not saved (a form): its `leave()` asks, the URL back meanwhile; the
// way out the user took (a link, the palette, Back) follows once they say so.
let leaving = false, asking = false;
window.addEventListener("hashchange", () => {
  if (!frame) return;
  if (asking) return history.replaceState(history.state, "", shown.href); // one question at a time
  const ask = leaving || frame.content.dataset.state !== "ready" ? null : shown?.mod?.leave?.();
  leaving = false;
  if (!ask) return show();
  const to = location.hash;
  asking = true;
  history.replaceState(history.state, "", shown.href);
  ask.then(go => {
    asking = false;
    if (!go) return;
    leaving = true;
    location.hash = to;
  });
});
openapi.onChange(() => { if (frame) { renderNav(); if (frame.content.dataset.state === "missing") show(); } });

const kept = auth.signedIn();
api("auth", {key: ""}).catch(() => null).then(a => {
  if (a) auth.told(a);
  if (auth.signedIn() && a?.loginSet !== false) openFrame();
  else toGate(kept && "refused", a);
});
