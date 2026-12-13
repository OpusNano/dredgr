import {h, pending, bar} from "../dom.js";
import {guard, leave as formLeave, missing, explain} from "../form.js";
import {has} from "../openapi.js";
import {mount} from "../toast.js";

export const title = "Settings";

const forms = () => import("./settings-general.js");
const TABS = [
  {route: "", label: "General", op: "GET /settings", load: forms},
  {route: "sign-in", label: "Sign-in", op: "PUT /auth", keywords: "login password username authentication", load: () => import("./settings-auth.js")},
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

let sub = null;
export const watch = guard;

export const leave = () => sub?.mod?.leave?.() || formLeave();

const tabOf = params => TABS.find(t => t.route === (params[0] ?? "") && tabOn(t));

export const loading = (el, promise, route) => pending(el, promise, () => h("div", {class: "set-page", "aria-busy": "true"}, tabs(route),
  h("div", {class: "set"}, h("div", {class: "set-rows"}, Array.from({length: 4}, () =>
    h("div", {class: "set-row"}, bar(), h("div", {class: "input skeleton-box"})))))));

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

export async function render(ctx) {
  const {el, params, signal} = ctx;
  sub = null;
  mount();
  const tab = tabOf(params);
  if (!tab) {
    missing(el, ["There is no page at ", h("code", null, location.hash), "."], "#/settings", "Go to Settings");
    return;
  }
  const [mod] = await Promise.all([tab.load(params.slice(1)), styled()]);
  sub = {tab, mod};
  await mod.render({...ctx, params: params.slice(1), route: tab.route});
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

export function problemBox(box, head, detail, ...ways) {
  requestAnimationFrame(() => box.scrollIntoView({block: "nearest"}));
  return explain(box, head, detail, {ways});
}
