// Settings, Webhooks (GUI.md screen 10, U-39; #/settings/webhooks): where dredgr sends its health
// and grab events (GET /webhooks), the detail beside the list (#/settings/webhooks/{id}): what it is
// sent, a test, edit and delete. The form is webhook-form.js (#/settings/webhooks/add, .../edit/{id}),
// loaded by settings.js in this one's place.
// Status: the health check `webhooksFailing` names the failing ones (its sentence gives each one's
// why, as Proxies'); a test passed shows only on this page (the API keeps none). Read again when
// it changed (live.js). The list and detail are Proxies' (proxies.css).

import {api} from "../api.js";
import {h, icon, fill, clock, pending} from "../dom.js";
import {has} from "../openapi.js";
import {read as readHealth} from "../health.js";
import {toast} from "../toast.js";
import {poll, rows, ask, describe, styled, why} from "./listing.js";
import {tabs} from "./settings.js";

const STATUS = {
  failing: {label: "Failing", icon: "warning", cls: "warn"}, // amber, as the other screens' "Failing" (P6c2)
  failed: {label: "Test failed", icon: "error", cls: "danger"},
  ok: {label: "Works", icon: "ok", cls: "ok"},
  idle: {label: "Sent nothing", icon: "off", cls: "off"},
  unseen: {label: "No failure seen", icon: "notice", cls: "off"},
};
const COLUMNS = [["Name", "c-name"], ["URL", "c-addr"], ["Events", "c-events"], ["Status", "c-status"]];

const busy = new Map(); // id -> "test" | "delete"
const tests = new Map(); // id -> {ok, reason, at}
let data = null; // {hooks, byId, labels, failing (id -> why), at}
let ui = null;
let want = {id: null};

const isForm = params => params[0] === "add" || params[0] === "edit";
const href = id => `#/settings/webhooks${id === null ? "" : `/${id}`}`;
const sends = w => w.onHealthIssue || w.onHealthRestored || w.onGrab;
/** What it is sent, in words. */
export const events = w => [w.onHealthIssue && (w.includeHealthWarnings ? "Issues and warnings" : "Issues"),
  w.onHealthRestored && "Restored", w.onGrab && "Grabs"].filter(Boolean).join(", ") || "Nothing";

function statusOf(w) {
  if (data.failing.has(w.id)) return "failing";
  const t = tests.get(w.id);
  if (t) return t.ok ? "ok" : "failed";
  return sends(w) ? "unseen" : "idle";
}

const load = signal => Promise.all([api("webhooks", {signal}), has("GET /tags") ? api("tags", {signal}) : []]);
const prepare = (hooks, tags, failing) => ({hooks: hooks.toSorted((a, b) => a.id - b.id), byId: new Map(hooks.map(w => [w.id, w])),
  labels: new Map(tags.map(t => [t.id, t.label])), failing, at: Date.now()});

// The health checks, read with the list (U-52: read after its first paint, a failing one's status
// changed shape under nobody's press); a failure is the indicator's to say.
const readIssues = signal => has("GET /health/checks") ? readHealth(signal).catch(() => null) : Promise.resolve(null);
function failing(issues) {
  if (issues) data.failing = new Map(issues.filter(i => i.check === "webhooksFailing")
    .flatMap(i => (i.webhooks || []).map(id => [id, why(i.message, data.byId.get(id)?.name)])));
}

async function health(signal) {
  const issues = await readIssues(signal);
  if (!data) return;
  failing(issues);
  if (ui) draw();
}

function parse(params) {
  if (params[0] === undefined) return {id: null};
  const id = Number(params[0]);
  return {id: Number.isInteger(id) && id >= 0 && params.length === 1 ? id : NaN};
}

export async function render({el, params, signal}) {
  ui = null;
  want = parse(params);
  const asked = Date.now();
  const [[hooks, tags], issues] = await pending(el, Promise.all([load(signal), readIssues(signal), styled()]), skeleton);
  data = prepare(hooks, tags, data?.failing || new Map());
  failing(issues);
  build(el, signal);
  draw();
  poll(signal, ["webhooks", "tags", "health"], async () => {
    const [[w, t], issues] = await Promise.all([load(signal), readIssues(signal)]);
    if (signal.aborted || !ui) return;
    data = prepare(w.map(x => busy.has(x.id) && data.byId.get(x.id) || x), t, data.failing);
    failing(issues);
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

function table(body) {
  return h("table", {class: "table px-table wh-table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[1]}))),
    h("thead", null, h("tr", null, COLUMNS.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
    h("tbody", null, body));
}

function skeleton() {
  const rows_ = Array.from({length: 2}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[1]}, h("span", {class: "skeleton-bar"})))));
  return h("div", {class: "set-page", "aria-busy": "true"}, tabs("webhooks"), h("div", {class: "ix px"}, h("div", {class: "ix-list"},
    h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, h("span", {class: "skeleton-bar"}))), table(rows_))));
}

const addLink = () => has("POST /webhooks") ? h("a", {class: "btn primary", href: "#/settings/webhooks/add", id: "wh-add"}, "Add webhook") : null;

function build(el, signal) {
  const tbl = table([]);
  const tbody = tbl.querySelector("tbody");
  const none = h("div", {class: "ix-none", hidden: true});
  const detail = h("aside", {class: "ix-detail", id: "wh-detail", "aria-labelledby": "wh-detail-title", hidden: true});
  const root = h("div", {class: "ix px"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, "dredgr sends health issues and grabs to each webhook as JSON, in the shape of Prowlarr's webhook."), addLink()),
      tbl, none),
    detail);
  fill(el, h("div", {class: "set-page"}, tabs("webhooks"), root));
  ui = {root, tbody, tbl, none, detail, toolbar: root.querySelector(".toolbar"), panel: null};
  rows(tbody, signal, () => want.id !== null, () => { location.hash = href(null); });
  signal.addEventListener("abort", () => { if (ui?.root === root) ui = null; });
}

function draw(closed) {
  const {tbody, tbl, none, toolbar} = ui;
  const keep = tbody.contains(document.activeElement) ? document.activeElement.closest("tr")?.dataset.id : null;
  fill(tbody, data.hooks.map(row));
  if (keep) tbody.querySelector(`tr[data-id="${keep}"] .row-link`)?.focus({preventScroll: true});
  const empty = !data.hooks.length;
  tbl.hidden = toolbar.hidden = empty;
  none.hidden = !empty;
  if (empty) fill(none, h("h2", null, "No webhooks yet"),
    h("p", {class: "muted"}, "Add one to hear of dredgr's health issues and grabs in your own service (a chat, a dashboard)."), addLink());
  drawDetail(closed);
}

function statusCell(w) {
  const doing = busy.get(w.id);
  if (doing) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, doing === "test" ? "Testing…" : "Deleting…"));
  const s = STATUS[statusOf(w)];
  return h("span", {class: `status ${s.cls}`}, icon(s.icon), h("span", null, s.label));
}

function row(w) {
  return h("tr", {"data-id": String(w.id), class: w.id === want.id ? "selected" : null},
    h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: href(w.id), title: w.name, "aria-current": w.id === want.id ? "true" : null}, w.name)),
    h("td", {class: "c-addr mono", title: w.url}, w.url),
    h("td", {class: "c-events"}, events(w)),
    h("td", {class: "c-status", title: data.failing.get(w.id) || null}, statusCell(w)));
}

// ---- the detail ---------------------------------------------------------------------------------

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
  const w = data.byId.get(want.id);
  const close = h("a", {class: "btn icon-btn detail-close", href: href(null), "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", href: href(null)}, h("span", null, "All webhooks"));
  if (!w) {
    ui.panel = null;
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: "wh-detail-title", tabindex: "-1"}, "Not found"), close),
      h("p", {class: "detail-body"}, `No webhook has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== w.id) {
      ui.panel = panel(w);
      fill(detail, back, h("div", {class: "detail-head"}, ui.panel.title, close), ui.panel.body);
    }
    refresh(w);
  }
  if (closed !== undefined) detail.querySelector("h2").focus({preventScroll: true});
}

function panel(w) {
  const id = w.id;
  const title = h("h2", {id: "wh-detail-title", tabindex: "-1", dir: "auto"});
  const test = has("POST /webhooks/{id}/test") ? h("button", {type: "button", class: "btn", id: "wh-test"}) : null;
  test?.addEventListener("click", () => { if (!busy.has(id)) runTest(id); });
  const edit = has("PUT /webhooks/{id}") ? h("a", {class: "btn", id: "wh-edit", href: `#/settings/webhooks/edit/${id}`}, h("span", null, "Edit")) : null;
  const del = has("DELETE /webhooks/{id}") ? h("button", {type: "button", class: "btn danger-outline", id: "wh-delete"}, h("span", null, "Delete webhook")) : null;
  del?.addEventListener("click", () => confirmDelete(id, del));
  const status = h("div");
  const facts = h("dl", {class: "facts"});
  const body = h("div", {class: "detail-body"},
    test || edit ? h("div", {class: "detail-actions"}, h("div", {class: "detail-buttons"}, test, edit)) : null,
    status, facts, del ? h("div", {class: "delete-zone"}, del) : null);
  return {id, title, body, test, del, status, facts};
}

const fact = (label, value) => h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));
const none_ = text => h("span", {class: "muted"}, text);

function refresh(w) {
  const x = ui.panel;
  const doing = busy.get(w.id);
  fill(x.title, w.name);
  if (x.test) {
    fill(x.test, doing === "test" ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, doing === "test" ? "Testing…" : "Test"));
    x.test.setAttribute("aria-disabled", String(!!doing));
  }
  x.del?.setAttribute("aria-disabled", String(!!doing));
  const k = statusOf(w), s = STATUS[k], t = tests.get(w.id);
  const reason = k === "failing" ? data.failing.get(w.id) : k === "failed" ? t.reason || "No reason given."
    : k === "ok" ? "The receiver took the test's event." : k === "idle" ? "It is sent no events: edit it to choose some."
    : "No failure sending to it since dredgr started."; // one line, as most answers to a test (no shift)
  fill(x.status, h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status", "aria-live": "polite"},
    h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label)),
    h("p", {class: `reason${k === "failing" || k === "failed" ? "" : " quiet"}`, dir: "auto", title: reason}, reason),
    h("p", {class: "status-times muted"}, doing === "test" ? "Testing…" : t ? ["Tested ", clock(t.at)] : k === "failing" ? "Found by dredgr's health check" : "No test since this page opened")));
  const tags = w.tags.map(id => {
    const label = data.labels.get(id) ?? `#${id}`;
    return has("GET /tags") ? h("a", {class: "tag tag-link", href: `#/tags/${id}`}, label) : h("span", {class: "tag"}, label);
  });
  fill(x.facts,
    fact("URL", h("span", {class: "mono set-wrap"}, w.url)),
    fact("Method", h("span", {class: "mono"}, w.method)),
    fact("Events", events(w)),
    fact("Sign-in", w.username ? [h("span", {class: "mono"}, w.username), h("span", {class: "muted"}, " · Basic")] : none_("None")),
    fact("Tags", tags.length ? [h("span", {class: "tags"}, tags), h("span", {class: "muted"}, " · grabs of their indexers only")] : none_("None: every grab")));
}

// ---- the actions --------------------------------------------------------------------------------

const nameOf = id => data?.byId.get(id)?.name ?? `Webhook ${id}`;
const home = (id, part) => (ui?.panel?.id === id && ui.panel[part]) || ui?.tbody.querySelector(`tr[data-id="${id}"] .row-link`);
const redraw = () => { if (ui) draw(); };

function drop(id) {
  data.hooks = data.hooks.filter(w => w.id !== id);
  data.byId.delete(id);
  tests.delete(id);
}

function gone(id) {
  const name = nameOf(id);
  busy.delete(id);
  drop(id);
  redraw();
  toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
}

async function runTest(id) {
  const name = nameOf(id);
  busy.set(id, "test");
  redraw();
  let found = null, failure = null;
  try {
    found = await api(`webhooks/${id}/test`, {method: "POST"});
    tests.set(id, {...found, at: new Date().toISOString()});
  } catch (e) { failure = e; }
  if (failure?.status === 404) return gone(id);
  busy.delete(id);
  await health(); // a test clears or sets its failing
  redraw();
  if (failure) {
    if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure), back: () => home(id, "test")});
  } else if (ui?.panel?.id !== id) {
    toast(found.ok ? `${name} works.` : `${name} failed its test`, {tone: found.ok ? "ok" : "danger", detail: found.ok ? "" : found.reason || "No reason given."});
  }
}

async function confirmDelete(id, back) {
  if (busy.has(id)) return;
  const w = data.byId.get(id);
  if (await ask("wh-delete", ["Delete ", h("bdi", null, w.name), "?"], `dredgr stops sending it events (${events(w).toLowerCase()}). This cannot be undone.`)) return remove(id);
  (back?.isConnected ? back : home(id, "del"))?.focus();
}

async function remove(id) {
  if (!data?.byId.has(id) || busy.has(id)) return;
  const name = nameOf(id);
  busy.set(id, "delete");
  redraw();
  try {
    await api(`webhooks/${id}`, {method: "DELETE"});
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) return gone(id);
    redraw();
    if (e.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(e), back: () => home(id, "del")});
    return;
  }
  busy.delete(id);
  const at = data.hooks.findIndex(w => w.id === id);
  drop(id);
  toast(`Deleted ${name}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {id: null};
    history.replaceState(history.state, "", href(null));
  }
  draw();
  const next = data.hooks[at] || data.hooks[at - 1];
  (next && ui.tbody.querySelector(`tr[data-id="${next.id}"] .row-link`) || document.getElementById("title"))?.focus();
}

export function commands() {
  if (!ui || !data) return [];
  const out = [];
  const w = want.id !== null && ui.panel?.id === want.id ? data.byId.get(want.id) : null;
  if (w && !busy.has(w.id)) {
    if (ui.panel.test) out.push({label: "Test", target: w.name, keywords: "webhook", run: () => runTest(w.id)});
    if (has("PUT /webhooks/{id}")) out.push({label: "Edit", target: w.name, keywords: "webhook change", run: () => { location.hash = `#/settings/webhooks/edit/${w.id}`; }});
    if (ui.panel.del) out.push({label: "Delete", target: w.name, after: "…", danger: true, keywords: "webhook", run: () => confirmDelete(w.id, ui.panel.del)});
  }
  if (w) out.push({label: "Close the details", group: "View", run: () => { location.hash = href(null); }});
  if (has("POST /webhooks")) out.push({label: "Add webhook…", keywords: "new notification", run: () => { location.hash = "#/settings/webhooks/add"; }});
  return out;
}
