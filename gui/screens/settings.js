// Settings (GUI.md screen 10, U-39): dredgr's own settings, in tabs (#/settings/<tab>): General
// (GET and PATCH /settings: requests, logs and history, the address), Global proxy, Definitions
// (definitions.js: the source, its refresh, the files), Backups (backup.js: download, restore, the
// schedule) and Webhooks (webhooks.js, its form webhook-form.js). A setting the config file, the
// environment or a flag sets is shown, not changed (dredgr refuses it); one set here can be reset
// to its default (DELETE /settings/{name}). Each form saves only what changed, all or nothing.
// This module is the tabs and what they share; General and Global proxy are settings-general.js,
// the form of settings rows settings-form.js.
// Styles: settings.css; the webhooks' list is Proxies' (proxies.css).

import {h, fill, icon, pending} from "../dom.js";
import {has} from "../openapi.js";
import {mount} from "../toast.js";

export const title = "Settings";

const forms = () => import("./settings-general.js");
const TABS = [
  {route: "", label: "General", op: "GET /settings", load: forms},
  {route: "proxy", label: "Global proxy", op: "GET /settings", keywords: "socks http bypass", load: forms},
  {route: "definitions", label: "Definitions", op: "GET /definition-refresh", also: "GET /definition-files", keywords: "refresh files refused cardigann",
    load: () => import("./definitions.js")},
  {route: "backup", label: "Backups", op: "GET /backup", also: "POST /restore", keywords: "restore schedule", load: () => import("./backup.js")},
  {route: "webhooks", label: "Webhooks", op: "GET /webhooks", keywords: "notifications health grab", load: p => p[0] === "add" || p[0] === "edit" ? import("./webhook-form.js") : import("./webhooks.js")},
];
const tabOn = t => has(t.op) || (t.also && has(t.also));

let sheet = null;
export const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../settings.css", import.meta.url).href, onload: done, onerror: done})));

let sub = null; // {tab, mod} on show
let shownForm = null; // {dirty(), name} of the form on show (General, Global proxy, a tab's)

/** The tab's form with changes not saved: tells leave() (one form at a time per tab). */
export const watch = (form, signal) => {
  shownForm = form;
  const unload = e => { if (form.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shownForm === form) shownForm = null;
  });
};

export function leave() {
  const own = sub?.mod?.leave?.();
  if (own) return own;
  // discard.js asks (read then; unread, the tab stays), not form.js: this module stays small.
  return shownForm?.dirty() ? import("../discard.js").then(m => m.discard(shownForm.name), () => false) : null;
}

const tabOf = params => TABS.find(t => t.route === (params[0] ?? "") && tabOn(t));

/** A tab's reads: after 300 ms the tabs and a skeleton of setting rows (dom.js pending's rule). */
export const loading = (el, promise, route) => pending(el, promise, () => h("div", {class: "set-page", "aria-busy": "true"}, tabs(route),
  h("div", {class: "set"}, h("div", {class: "set-rows"}, Array.from({length: 4}, () =>
    h("div", {class: "set-row"}, h("span", {class: "skeleton-bar"}), h("div", {class: "input skeleton-box"})))))));

/** The tabs over every view of Settings; the current one marked. Too wide (a phone), they scroll,
 *  an edge that has more fading out (U-51). */
export function tabs(route) {
  const nav = h("nav", {class: "set-tabs", "aria-label": "Settings"},
    TABS.filter(tabOn).map(t => h("a", {href: `#/settings${t.route ? `/${t.route}` : ""}`, "aria-current": t.route === route ? "page" : null}, t.label)));
  const edges = () => {
    nav.classList.toggle("more-start", nav.scrollLeft > 1);
    nav.classList.toggle("more-end", nav.scrollLeft < nav.scrollWidth - nav.clientWidth - 1);
  };
  nav.addEventListener("scroll", edges, {passive: true});
  new ResizeObserver(edges).observe(nav);
  return nav;
}

/** A form's answer beside its Save: done (a dot and the words) or not (the words in red). */
export const said = (status, ok, ...words) => fill(status, icon(ok ? "ok" : "error"), h("span", {class: ok ? null : "said-bad"}, words));

export async function render(ctx) {
  const {el, params, signal} = ctx;
  sub = null;
  shownForm = null;
  mount();
  const tab = tabOf(params);
  if (!tab) {
    fill(el, h("div", {class: "state"}, h("p", null, "There is no page at ", h("code", null, location.hash), "."),
      h("a", {class: "btn primary", href: "#/settings"}, "Go to Settings")));
    return;
  }
  const [mod] = await Promise.all([tab.load(params.slice(1)), styled()]);
  sub = {tab, mod};
  await mod.render({...ctx, params: params.slice(1), route: tab.route});
  // On a phone the tabs scroll: the current one in view.
  el.querySelector(".set-tabs [aria-current]")?.scrollIntoView({block: "nearest", inline: "nearest"});
}

export function update({params, query}) {
  const tab = tabOf(params);
  if (!sub || !tab || tab !== sub.tab || !sub.mod.update) return false;
  return sub.mod.update({params: params.slice(1), query});
}

export function commands() {
  const own = sub?.mod?.commands?.() || [];
  const here = sub?.tab.route;
  return [...own, ...TABS.filter(t => tabOn(t) && t.route !== here).map(t => ({label: `Settings: ${t.label}`, group: "View",
    keywords: `settings ${t.keywords || ""}`, run: () => { location.hash = `#/settings${t.route ? `/${t.route}` : ""}`; }}))];
}

export function urlProblem(v) {
  if (!v) return null;
  try {
    const u = new URL(v);
    return /^https?:$/.test(u.protocol) && !/\s/.test(v) ? null : "Enter an address starting with http:// or https://.";
  } catch (e) { return "Enter a whole address, starting with http:// or https://."; }
}

/** A problem box (`.import-problem`) saying `head` and `detail`; `ways` (buttons) under it. Scrolled
 *  into view: it may sit under the window's edge (a restore's, under the drop zone). */
export function problemBox(box, head, detail, ...ways) {
  ways = ways.filter(Boolean);
  requestAnimationFrame(() => box.scrollIntoView({block: "nearest"}));
  return fill(box, icon("error"), h("div", null, h("p", {class: "problem-head"}, head),
    detail ? h("p", {class: "problem-detail", dir: "auto"}, detail) : null, ways.length ? h("p", {class: "problem-ways"}, ways) : null));
}
