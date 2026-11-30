// Proxies (GUI.md screen 9, U-38): the proxies and FlareSolverrs that carry indexers' requests to
// their sites (GET /proxies), in the order dredgr chooses them (the lowest id of those sharing a tag
// with an indexer carries it), the detail beside the list (#/proxies/{id}): what it carries and why,
// a test (each site reached through it), edit and delete. The form is proxy-form.js (#/proxies/add,
// #/proxies/add/flaresolverr, #/proxies/edit/{id}). Status: each proxy's `status` (what dredgr's
// connections and tests found since it started); a test run here adds the sites it tried. Read again
// when it changed, the health too (live.js). Styles: proxies.css.

import {api} from "../api.js";
import {h, icon, fill, clock, when, count, plural, pending, path} from "../dom.js";
import {has} from "../openapi.js";
import {toast, mount} from "../toast.js";
import {poll, rows, ask, describe, styled, sentence} from "./listing.js";

export const title = "Indexer proxies";
export const KIND = {http: "HTTP", socks4: "SOCKS4", socks5: "SOCKS5", flaresolverr: "FlareSolverr"};
export const KIND_MEANS = {
  http: "Plain sites' requests go to it whole; HTTPS sites through a tunnel (CONNECT).",
  socks4: "dredgr looks up the sites' addresses (IPv4 only).",
  socks5: "The proxy looks up the sites' addresses.",
  flaresolverr: "Solves the bot checks (Cloudflare's, DDoS-Guard's) that stop an indexer's request; the indexer reaches its site as it would without it.",
};


const STATUS = {
  // Amber as an indexer's or app's "Failing"; red for what the user ran and saw fail (P6c2).
  failing: {label: "Failing", icon: "warning", cls: "warn"},
  failed: {label: "Test failed", icon: "error", cls: "danger"},
  ok: {label: "Works", icon: "ok", cls: "ok"},
  idle: {label: "Carries nothing", icon: "off", cls: "off"},
  unseen: {label: "Not checked", icon: "notice", cls: "off"},
};
const BUSY = {test: "Testing…", delete: "Deleting…"};
const COLUMNS = [["Name", "c-name"], ["Kind", "c-kind"], ["Address", "c-addr"], ["Status", "c-status"], ["Indexers", "c-carries"], ["Tags", "c-tags"]];

const busy = new Map(); // id -> "test" | "delete"
const tests = new Map(); // id -> this page's last test: ProxyTest and {at}
let data = null; // {proxies (by id), byId, labels, ixs (id -> indexer), at}
let ui = null;
let want = null; // {id}

const isForm = params => params[0] === "add" || params[0] === "edit";
const solver = p => p.kind === "flaresolverr";
const carried = p => [...new Set([...p.indexerIds, ...p.namedIndexerIds])];
/** Where it listens: host and port (an IPv6 address in brackets), or a FlareSolverr's URL. */
export const address = p => solver(p) ? p.url : `${p.host.includes(":") ? `[${p.host}]` : p.host}:${p.port}`;
const href = id => `#/proxies${id === null ? "" : `/${id}`}`;
const ixName = id => data.ixs.get(id)?.name ?? `Indexer ${id}`;

// Failing as dredgr sees it; else this page's test; else the last outcome dredgr saw.
function statusOf(p) {
  if (p.status.failingSince) return "failing";
  const t = tests.get(p.id);
  if (t) return t.ok ? "ok" : "failed";
  if (p.status.lastCheckOk) return "ok";
  return carried(p).length ? "unseen" : "idle";
}

function prepare(proxies, tags, ixs) {
  const sorted = proxies.toSorted((a, b) => a.id - b.id);
  return {proxies: sorted, byId: new Map(sorted.map(p => [p.id, p])), labels: new Map(tags.map(t => [t.id, t.label])),
    ixs: new Map(ixs.map(i => [i.id, i])), at: Date.now()};
}

const load = signal => Promise.all([api("proxies", {signal}), has("GET /tags") ? api("tags", {signal}) : [],
  has("GET /indexers") ? api("indexers", {signal}) : []]);

function parse(params) {
  if (params[0] === undefined) return {id: null};
  const id = Number(params[0]);
  return {id: Number.isInteger(id) && id >= 0 && params.length === 1 ? id : NaN};
}

let form = null; // proxy-form.js while it shows

export async function render(ctx) {
  ui = form = null;
  if (isForm(ctx.params)) {
    const [m] = await Promise.all([import("./proxy-form.js"), styled()]);
    form = m;
    return m.render(ctx);
  }
  const {el, params, signal} = ctx;
  mount();
  want = parse(params);
  const asked = Date.now();
  const [[proxies, tags, ixs]] = await pending(el, Promise.all([load(signal), styled()]), skeleton);
  data = prepare(proxies, tags, ixs);
  build(el, signal);
  draw();
  // "health": a proxy starting or stopping to fail is a health change.
  poll(signal, ["proxies", "tags", "indexers", "health"], async () => {
    const [p, t, i] = await load(signal);
    if (signal.aborted || !ui) return;
    data = prepare(p.map(x => busy.has(x.id) && data.byId.get(x.id) || x), t, i);
    draw();
  }, asked);
}

export function update({params}) {
  if (!ui || !data || isForm(params)) return false;
  const before = want.id;
  want = parse(params);
  draw(before !== want.id ? before : undefined);
  return true;
}

export const leave = () => form?.leave?.() ?? null;

function table(body) {
  return h("table", {class: "table px-table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[1]}))),
    h("thead", null, h("tr", null, COLUMNS.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
    h("tbody", null, body));
}

function skeleton() {
  return h("div", {class: "ix px", "aria-busy": "true"}, h("div", {class: "ix-list"},
    h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, h("span", {class: "skeleton-bar"}))),
    table(Array.from({length: 3}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[1]}, h("span", {class: "skeleton-bar"}))))))));
}

const addLinks = () => has("POST /proxies") ? [h("a", {class: "btn", href: "#/proxies/add/flaresolverr", id: "px-add-fs"}, "Add FlareSolverr"),
  h("a", {class: "btn primary", href: "#/proxies/add", id: "px-add"}, "Add proxy")] : [];

function build(el, signal) {
  const tbody = h("tbody");
  const tbl = table([]);
  tbl.querySelector("tbody").replaceWith(tbody);
  const none = h("div", {class: "ix-none", hidden: true});
  const detail = h("aside", {class: "ix-detail", id: "px-detail", "aria-labelledby": "px-detail-title", hidden: true});
  const root = h("div", {class: "ix px"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"},
        h("p", {class: "muted px-lead"}, "Each indexer goes through the first proxy and the first FlareSolverr here sharing a tag with it",
          has("GET /settings") ? [", else the ", h("a", {href: "#/settings/proxy"}, "global proxy"), " if one is set."] : "."),
        addLinks()),
      tbl, none),
    detail);
  el.replaceChildren(root);
  ui = {root, tbody, tbl, none, detail, toolbar: root.querySelector(".toolbar"), panel: null};
  rows(tbody, signal, () => want.id !== null, () => { location.hash = href(null); });
  signal.addEventListener("abort", () => { if (ui?.root === root) ui = null; });
}

const redraw = () => { if (ui) draw(); };

// `closed`: the id whose detail was open before, when the selection changed.
function draw(closed) {
  const {tbody, tbl, none, toolbar} = ui;
  const keep = tbody.contains(document.activeElement) ? document.activeElement.closest("tr")?.dataset.id : null;
  fill(tbody, data.proxies.map(row));
  if (keep) tbody.querySelector(`tr[data-id="${keep}"] .row-link`)?.focus({preventScroll: true});
  const empty = data.proxies.length === 0;
  tbl.hidden = toolbar.hidden = empty;
  none.hidden = !empty;
  if (empty) {
    fill(none, h("h2", null, "No proxies yet"),
      h("p", {class: "muted"}, "Add a proxy for the indexers that need one, or a FlareSolverr for sites behind a bot check."),
      h("div", {class: "px-adds"}, addLinks().reverse()));
  }
  drawDetail(closed);
}

const none_ = text => h("span", {class: "muted"}, text);
const tagChips = (p, link) => p.tags.map(t => {
  const label = data.labels.get(t) ?? `#${t}`;
  return link && has("GET /tags") ? h("a", {class: "tag tag-link", href: `#/tags/${t}`}, label) : h("span", {class: "tag"}, label);
});

function statusCell(p) {
  const doing = busy.get(p.id);
  if (doing) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, BUSY[doing]));
  const s = STATUS[statusOf(p)];
  return h("span", {class: `status ${s.cls}`}, icon(s.icon), h("span", null, s.label));
}

function row(p) {
  const ids = carried(p);
  return h("tr", {"data-id": String(p.id), class: p.id === want.id ? "selected" : null},
    h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: href(p.id), title: p.name,
      "aria-current": p.id === want.id ? "true" : null}, p.name)),
    h("td", {class: "c-kind"}, KIND[p.kind] || p.kind),
    h("td", {class: "c-addr mono", title: address(p)}, address(p)),
    h("td", {class: "c-status", "data-status": statusOf(p), title: p.status.failingSince ? sentence(p.status.lastFailureReason) : null}, statusCell(p)),
    h("td", {class: "c-carries num", title: ids.map(ixName).join(", ") || null}, ids.length ? count(ids.length) : none_("0")),
    h("td", {class: "c-tags"}, p.tags.length ? tagChips(p) : none_("No tags")));
}

// ---- the detail: built once per proxy, its parts refreshed in place (the focus stays) ---------------

function drawDetail(closed) {
  const {detail, root} = ui;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    ui.panel = null;
    if (closed !== undefined) (ui.tbody.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.tbody.querySelector(".row-link"))?.focus();
    return;
  }
  const p = data.byId.get(want.id);
  const close = h("a", {class: "btn icon-btn detail-close", href: href(null), "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", href: href(null)}, h("span", null, "All proxies"));
  if (!p) {
    ui.panel = null;
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: "px-detail-title", tabindex: "-1"}, "Not found"), close),
      h("p", {class: "detail-body"}, `No proxy has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== p.id) {
      ui.panel = panel(p);
      fill(detail, back, h("div", {class: "detail-head"}, ui.panel.title, close), ui.panel.body);
    }
    refresh(p);
  }
  if (closed !== undefined) detail.querySelector("h2").focus({preventScroll: true});
}

function panel(p) {
  const id = p.id;
  const mine = p.source === "api";
  const title = h("h2", {id: "px-detail-title", tabindex: "-1", dir: "auto"});
  const test = has("POST /proxies/{id}/test") ? h("button", {type: "button", class: "btn", id: "px-test"}) : null;
  const edit = mine && has("PUT /proxies/{id}") ? h("a", {class: "btn", id: "px-edit", href: `#/proxies/edit/${id}`}, h("span", null, "Edit")) : null;
  test?.addEventListener("click", () => { if (!busy.has(id)) runTest(id); });
  const del = mine && has("DELETE /proxies/{id}") ? h("button", {type: "button", class: "btn danger-outline", id: "px-delete"}, h("span", null, solver(p) ? "Delete FlareSolverr" : "Delete proxy")) : null;
  del?.addEventListener("click", () => confirmDelete(id, del));
  const status = h("div");
  const sites = h("section", {class: "px-sites", "aria-label": "Sites tried", "aria-live": "polite"});
  const facts = h("dl", {class: "facts"});
  const body = h("div", {class: "detail-body"},
    test || edit ? h("div", {class: "detail-actions"}, h("div", {class: "detail-buttons"}, test, edit)) : null,
    mine ? null : h("p", {class: "muted"}, "Listed in dredgr's config file: change or remove it there, then restart dredgr."),
    status, sites, facts, del ? h("div", {class: "delete-zone"}, del) : null);
  return {id, title, body, test, del, status, sites, facts};
}

function refresh(p) {
  const x = ui.panel;
  const doing = busy.get(p.id);
  fill(x.title, p.name);
  if (x.test) {
    fill(x.test, doing === "test" ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, doing === "test" ? "Testing…" : "Test"));
    x.test.setAttribute("aria-disabled", String(!!doing));
  }
  x.del?.setAttribute("aria-disabled", String(!!doing));
  fill(x.status, statusBox(p));
  const t = tests.get(p.id);
  x.sites.hidden = !t?.sites.length;
  // A site's reason the status already says (the health check's words) is not said again.
  const said = flat(x.status.querySelector(".reason")?.textContent);
  if (t?.sites.length) fill(x.sites, h("h3", null, "Sites tried"), h("ul", null, t.sites.map(s => site(s, said))));
  fill(x.facts, facts(p));
}

const flat = t => (t || "").trim().replace(/\.$/, "").toLowerCase();

function site(s, said) {
  return h("li", {class: "px-site"},
    h("p", {class: `status ${s.ok ? "ok" : "danger"}`}, icon(s.ok ? "ok" : "error"), h("span", {class: "mono"}, s.site)),
    h("p", {class: "muted"}, s.indexerIds.map(ixName).join(", ")),
    s.detail && flat(s.detail) !== said ? h("p", {class: "px-site-detail", dir: "auto"}, s.detail) : null);
}

// Why it carries nothing, when it does not.
function idle(p) {
  if (!p.tags.length) return "It has no tags: it would carry the indexers sharing one.";
  const shared = [...data.ixs.values()].filter(i => i.tags?.some(t => p.tags.includes(t)));
  if (!shared.length) return "No indexer has its tags.";
  return `The indexers with its tags go through ${solver(p) ? "a FlareSolverr" : "a proxy"} listed above it.`;
}

// The status box (word, the reason whole, times), as Apps' and Indexers'.
function statusBox(p) {
  const k = statusOf(p);
  const s = STATUS[k];
  const t = tests.get(p.id);
  const doing = busy.get(p.id) === "test";
  const st = p.status;
  const reason = k === "failing" ? sentence(st.lastFailureReason)
    : k === "failed" ? t.reason || "No reason given."
    : k === "ok" ? solver(p) ? "The FlareSolverr answered." : !t ? "dredgr's last connection through it worked." : t.sites.length ? "Each site it carries was reached through it." : "The proxy itself was reached; it carries no enabled indexer."
    : k === "idle" ? idle(p)
    : "dredgr has not used or tested it since it started. Test checks it now.";
  const failed = st.lastFailure && k !== "failing" ? [" · last failed ", when(st.lastFailure)] : null;
  const times = doing ? "Testing…" : t ? ["Tested ", clock(t.at), failed]
    : k === "failing" ? ["Failing since ", clock(st.failingSince), st.lastFailure !== st.failingSince ? [" · last failed ", when(st.lastFailure)] : null]
    : st.lastCheck ? ["Last used ", when(st.lastCheck), failed] : "Not used or tested since dredgr started";
  return h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label)),
    h("p", {class: `reason${k === "failing" || k === "failed" ? "" : " quiet"}`, dir: "auto", title: reason}, reason),
    h("p", {class: "status-times muted"}, times));
}

const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));
const ixLinks = ids => ids.map((id, n) => [n ? ", " : null, h("a", {href: `#/indexers/${id}`, dir: "auto"}, ixName(id))]);

function facts(p) {
  const fs = solver(p);
  // Indexers sharing one of its tags that another of its kind, listed above, carries.
  const other = [...data.ixs.values()].filter(i => i.tags?.some(t => p.tags.includes(t)) && !p.indexerIds.includes(i.id))
    .map(i => [i, data.proxies.find(q => solver(q) === fs && q.indexerIds.includes(i.id))]).filter(([, q]) => q);
  return [
    fact("Kind", [KIND[p.kind] || p.kind, h("span", {class: "muted"}, `: ${KIND_MEANS[p.kind] || ""}`)]),
    fact(fs ? "URL" : "Address", fs ? path(address(p)) : h("span", {class: "mono"}, address(p))), // a URL wraps after a "/"
    fs ? fact("Timeout", `${count(p.timeoutSeconds)} s to solve a challenge`)
      : fact("Sign-in", p.username ? [h("span", {class: "mono"}, p.username), h("span", {class: "muted"}, p.passwordSet ? " · password set" : " · no password")]
        : p.passwordSet ? "A password, no user name" : none_("None")),
    fact("Tags", p.tags.length ? h("span", {class: "tags"}, tagChips(p, true)) : none_("None: it carries nothing")),
    fact("Carries", p.indexerIds.length ? ixLinks(p.indexerIds) : none_("No indexer")),
    p.namedIndexerIds.length ? fact("Named in file", ixLinks(p.namedIndexerIds)) : null,
    other.length ? fact("Tagged, routed elsewhere", other.map(([i, q], n) => [n ? ", " : null, h("a", {href: `#/indexers/${i.id}`, dir: "auto"}, i.name),
      h("span", {class: "muted"}, " through "), h("a", {href: href(q.id), dir: "auto"}, q.name)])) : null,
  ];
}

// ---- the actions --------------------------------------------------------------------------------

const nameOf = id => data?.byId.get(id)?.name ?? `Proxy ${id}`;
const home = (id, part) => (ui?.panel?.id === id && ui.panel[part]) || ui?.tbody.querySelector(`tr[data-id="${id}"] .row-link`);

function gone(id) {
  const name = nameOf(id);
  drop(id);
  busy.delete(id);
  redraw();
  toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
}

// A proxy read again (its status after a test).
function put(p) {
  if (!data?.byId.has(p.id)) return;
  data.proxies[data.proxies.findIndex(x => x.id === p.id)] = p;
  data.byId.set(p.id, p);
}

function drop(id) {
  if (!data?.byId.has(id)) return;
  data.proxies = data.proxies.filter(p => p.id !== id);
  data.byId.delete(id);
  tests.delete(id);
}

async function runTest(id) {
  const name = nameOf(id);
  busy.set(id, "test");
  redraw();
  let found = null, failure = null;
  try {
    found = await api(`proxies/${id}/test`, {method: "POST"});
    tests.set(id, {...found, at: new Date().toISOString()});
  } catch (e) {
    failure = e;
  }
  if (failure?.status === 404) return gone(id);
  // What the test found of the proxy itself is in its status now.
  if (found) try { put(await api(`proxies/${id}`)); } catch (e) { /* the list's next read */ }
  busy.delete(id);
  redraw();
  if (failure) {
    if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure), back: () => home(id, "test")});
  } else if (ui?.panel?.id !== id) {
    if (found.ok) toast(`${name} works.`);
    else toast(`${name} failed its test`, {tone: "danger", detail: found.reason || "No reason given."});
  }
}

async function confirmDelete(id, back) {
  if (busy.has(id)) return;
  const p = data.byId.get(id);
  const n = carried(p).length;
  const one = n === 1;
  const they = one ? "The indexer it carries" : `The ${plural(n, "indexer")} it carries`;
  const what = !n ? "It carries no indexer now." : solver(p)
    ? `${they} ${one ? "is" : "are"} no longer helped past bot checks, unless another FlareSolverr shares a tag with ${one ? "it" : "them"}.`
    : `${they} ${one ? "reaches its site" : "reach their sites"} through the next proxy sharing a tag with ${one ? "it" : "them"}, or straight, from ${one ? "its" : "their"} next request.`;
  if (await ask("px-delete", ["Delete ", h("bdi", null, p.name), "?"], `${what} This cannot be undone.`)) return remove(id);
  (back?.isConnected ? back : home(id, "del"))?.focus();
}

async function remove(id) {
  if (!data?.byId.has(id) || busy.has(id)) return;
  const name = nameOf(id);
  busy.set(id, "delete");
  redraw();
  try {
    await api(`proxies/${id}`, {method: "DELETE"});
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) return gone(id);
    redraw();
    if (e.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(e), back: () => home(id, "del")});
    return;
  }
  busy.delete(id);
  const at = data.proxies.findIndex(p => p.id === id);
  drop(id);
  toast(`Deleted ${name}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {id: null};
    history.replaceState(history.state, "", href(null));
  }
  draw();
  const next = data.proxies[at] || data.proxies[at - 1];
  (next && ui.tbody.querySelector(`tr[data-id="${next.id}"] .row-link`) || document.getElementById("title"))?.focus();
}

// ---- for the command palette --------------------------------------------------------------------

/** This screen's actions now: on the proxy whose detail shows, adding one. */
export function commands() {
  if (form) return [];
  if (!ui || !data) return [];
  const out = [];
  const p = want.id !== null && ui.panel?.id === want.id ? data.byId.get(want.id) : null;
  if (p && !busy.has(p.id)) {
    const on = (label, more) => ({label, target: p.name, keywords: "proxy", ...more});
    if (ui.panel.test) out.push(on("Test", {run: () => runTest(p.id)}));
    if (p.source === "api" && has("PUT /proxies/{id}")) out.push(on("Edit", {keywords: "proxy change", run: () => { location.hash = `#/proxies/edit/${p.id}`; }}));
    if (ui.panel.del) out.push(on("Delete", {after: "…", danger: true, run: () => confirmDelete(p.id, ui.panel.del)}));
  }
  if (p) out.push({label: "Close the details", group: "View", run: () => { location.hash = href(null); }});
  if (has("POST /proxies")) {
    out.push({label: "Add proxy…", keywords: "new http socks", run: () => { location.hash = "#/proxies/add"; }},
      {label: "Add FlareSolverr…", keywords: "new proxy cloudflare bot check captcha", run: () => { location.hash = "#/proxies/add/flaresolverr"; }});
  }
  return out;
}

/** Every proxy for the palette to find by name or kind; opening one shows its detail. */
export async function findable(signal) {
  const list = data && ui ? data.proxies : await api("proxies", {signal});
  return list.map(p => ({label: "", target: p.name, keywords: `proxy ${KIND[p.kind] || p.kind}`, hint: KIND[p.kind] || p.kind,
    run: () => { location.hash = href(p.id); }}));
}
