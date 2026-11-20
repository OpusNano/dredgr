// Apps (docs/GUI.md screen 5; G5a, U-22): the apps dredgr syncs its indexers into, how each is
// doing, syncing or testing one now. A handful of rows (one per *arr instance): no filter, sort or
// pages. #/apps/{id} opens the detail beside the list. Status as Indexers' (Back-off, Failing, OK),
// Sync off, or Not checked: dredgr has neither synced it nor seen it fail since it started, and
// this page has not seen a test pass (the API keeps no passing test: an API ask). Sync and Test
// count for the status, so the app is read again after. A sync's report stays for the page's life
// in a box of fixed height (a sync waits for the app's tests: a box appearing then would move what
// is below). Read again every 30 s while visible. Styles in apps.css, loaded with this.
// #/apps/add[/{kind}] and #/apps/edit/{id} are the app form (app-form.js, G5b), loaded with them.
// Under the list the sync profiles (G5c); #/apps/profiles/{id|new} opens one's dialog (profiles.js).

import {api} from "../api.js";
import {h, icon, fill, when, clock, count, plural, pending, path} from "../dom.js";
import {has} from "../openapi.js";
import {toast, mount} from "../toast.js";
import {categoryName} from "../categories.js";

export const title = "Apps";

export const KIND = {sonarr: "Sonarr", radarr: "Radarr", lidarr: "Lidarr", whisparr: "Whisparr"};
export const LEVEL = {fullSync: "Full sync", addOnly: "Add and remove", disabled: "Off"};
export const LEVEL_MEANS = {
  fullSync: "dredgr adds and removes the app's indexers and keeps their settings as dredgr has them.",
  addOnly: "dredgr adds and removes the app's indexers; their settings are left as the app has them.",
  disabled: "dredgr writes nothing into the app.",
};
const STATUS = {
  backoff: {label: "Back-off", icon: "error", cls: "danger"},
  failing: {label: "Failing", icon: "warning", cls: "warn"},
  ok: {label: "OK", icon: "ok", cls: "ok"},
  off: {label: "Sync off", icon: "off", cls: "off"},
  unchecked: {label: "Not checked", icon: "notice", cls: "off"},
};
const BUSY = {test: "Testing…", sync: "Syncing…", delete: "Deleting…"};
const COLUMNS = [["Name", "c-name"], ["App", "c-app"], ["Status", "c-status"], ["Sync", "c-level"], ["Last sync", "c-sync"], ["Tags", "c-tags"]];
const EVERY = 30_000;
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

const busy = new Map(); // id -> "test" | "sync" | "delete"
const tests = new Map(); // id -> this page's last test: {ok, version, reason, at}
const syncs = new Map(); // id -> this page's last sync: {report, at} or {error, at}
let names = null; // indexer id -> name, for a sync's report
let all = false; // Test all under way
let data = null; // {apps (by name), byId, labels, at}
let ui = null;
let want = null; // {id}
let form = null; // app-form.js while a form shows

let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../apps.css", import.meta.url).href, onload: done, onerror: done})));

function statusOf(a, now = Date.now()) {
  const st = a.status;
  if (st.disabledUntil && Date.parse(st.disabledUntil) > now) return "backoff";
  if (st.failingSince) return "failing"; // a test fails an app whose sync is off too
  if (a.syncLevel === "disabled") return "off";
  return st.lastSync || st.lastFailure || tests.get(a.id)?.ok ? "ok" : "unchecked";
}

function prepare(apps, tags, profiles) {
  const labels = new Map(tags.map(t => [t.id, t.label]));
  const sorted = apps.toSorted((a, b) => collate(a.name, b.name) || a.id - b.id);
  return {apps: sorted, byId: new Map(sorted.map(a => [a.id, a])), labels, profiles: profiles?.toSorted((a, b) => a.id - b.id), at: Date.now()};
}

function put(a) {
  if (!data?.byId.has(a.id)) return;
  data.apps[data.apps.findIndex(x => x.id === a.id)] = a;
  data.byId.set(a.id, a);
}

function drop(id) {
  if (!data?.byId.has(id)) return;
  data.apps = data.apps.filter(a => a.id !== id);
  data.byId.delete(id);
}

const load = signal => Promise.all([api("apps", {signal}), has("GET /tags") ? api("tags", {signal}) : [],
  has("GET /syncprofiles") ? api("syncprofiles", {signal}) : null]);
const tagsOf = a => a.tags.map(t => data.labels.get(t) ?? `#${t}`);
const href = id => `#/apps${id === null ? "" : `/${id}`}`;

function parse(params) {
  if (params[0] === "profiles") return {id: null, profile: params[1] === "new" ? "new" : Number(params[1])};
  if (params[0] === undefined) return {id: null};
  const id = Number(params[0]);
  return {id: Number.isInteger(id) && id >= 0 ? id : NaN};
}

const isForm = params => params[0] === "add" || params[0] === "edit";

export async function render({el, params, signal}) {
  ui = form = null;
  mount();
  if (isForm(params)) {
    const [m] = await Promise.all([import("./app-form.js"), styled()]);
    form = m;
    return m.render({el, params, signal});
  }
  want = parse(params);
  const [[apps, tags, profiles]] = await pending(el, Promise.all([load(signal), styled()]), skeleton);
  data = prepare(apps, tags, profiles);
  build(el, signal);
  poll(signal);
  draw();
}

export function update({params}) {
  if (!ui || !data || isForm(params)) return false;
  const before = want.id;
  want = parse(params);
  draw(before !== want.id ? before : undefined);
  return true;
}

function poll(signal) {
  let timer = 0;
  const run = async () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible" && !all) {
      try {
        const [apps, tags, profiles] = await load(signal);
        if (signal.aborted || !ui) return;
        data = prepare(apps.map(a => busy.has(a.id) && data.byId.get(a.id) || a), tags, profiles);
        draw();
      } catch (e) {
        if (e.name === "AbortError") return;
      }
    }
    if (!signal.aborted) timer = setTimeout(run, EVERY);
  };
  timer = setTimeout(run, EVERY);
  const onVisible = () => {
    if (document.visibilityState === "visible" && Date.now() - data.at >= EVERY) run();
  };
  document.addEventListener("visibilitychange", onVisible);
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", onVisible);
  });
}

function table(body) {
  return h("table", {class: "table apps-table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[1]}))),
    h("thead", null, h("tr", null, COLUMNS.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
    h("tbody", null, body));
}

function skeleton() {
  return h("div", {class: "ix apps", "aria-busy": "true"}, h("div", {class: "ix-list apps-list"},
    h("div", {class: "toolbar"}, h("p", {class: "muted apps-lead"}, h("span", {class: "skeleton-bar"}))),
    table(Array.from({length: 3}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[1]}, h("span", {class: "skeleton-bar"}))))))));
}

function build(el, signal) {
  const testAll = has("POST /apptests") ? h("button", {type: "button", class: "btn", id: "apps-test-all"}) : null;
  const add = words => has("POST /apps") ? h("a", {class: words ? "btn primary" : "btn primary add-btn", href: "#/apps/add", "aria-label": words ? null : "Add app"},
    icon("plus"), h("span", {class: words ? null : "add-words"}, "Add app")) : null;
  testAll?.addEventListener("click", () => { if (!all) runAll(); });
  const tbody = h("tbody");
  const tbl = table([]);
  tbl.querySelector("tbody").replaceWith(tbody);
  const none = h("div", {class: "ix-none", hidden: true});
  const detail = h("aside", {class: "ix-detail", id: "app-detail", "aria-labelledby": "app-detail-title", hidden: true});
  const root = h("div", {class: "ix apps"},
    h("div", {class: "ix-list apps-list"},
      h("div", {class: "toolbar"},
        h("p", {class: "muted apps-lead"}, "dredgr writes its indexers into these apps and keeps them in step."),
        testAll, add()),
      tbl, none, data.profiles ? profileBox() : null),
    detail);
  el.replaceChildren(root);
  ui = {root, tbody, tbl, none, detail, testAll, add, toolbar: root.querySelector(".toolbar"), panel: null, profiles: root.querySelector("#profiles")};

  // A row's whole width opens its detail (the name is the link).
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    if (!tr || e.target.closest("a, button") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.key !== "Escape" || e.defaultPrevented || want.id === null || document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    location.hash = href(null);
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => {
    document.removeEventListener("keydown", onKey);
    if (ui?.root === root) ui = null;
  });
}

const redraw = () => { if (ui) draw(); };

// `closed`: the id whose detail was open before, when the selection changed.
function draw(closed) {
  const {tbody, tbl, none, toolbar, testAll} = ui;
  const f = document.activeElement;
  const keep = tbody.contains(f) ? f.closest("tr")?.dataset.id : null;
  fill(tbody, data.apps.map(row));
  if (keep) tbody.querySelector(`tr[data-id="${keep}"] .row-link`)?.focus({preventScroll: true});
  const empty = data.apps.length === 0;
  tbl.hidden = toolbar.hidden = empty;
  if (ui.profiles) {
    ui.profiles.hidden = empty;
    fill(ui.profiles.querySelector("tbody"), data.profiles.map(profileRow));
    if (back !== null) ui.profiles.querySelector(`tr[data-profile="${back}"] .row-link`)?.focus();
    back = null;
  }
  none.hidden = !empty;
  if (empty) {
    fill(none, h("h2", null, "No apps yet"),
      h("p", {class: "muted"}, "Add Sonarr, Radarr, Lidarr or Whisparr, and dredgr keeps their indexers in step with its own."),
      ui.add(true));
  }
  if (testAll) {
    fill(testAll, all ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon("test"), h("span", null, all ? "Testing…" : "Test all"));
    testAll.setAttribute("aria-disabled", String(all));
  }
  drawDetail(closed);
  if (want.profile !== undefined) openProfile();
}

// ---- the sync profiles (G5c): a table under the apps; a profile's dialog in profiles.js ----------

export const SEARCHES = [["enableRss", "RSS"], ["enableAutomaticSearch", "Automatic search"], ["enableInteractiveSearch", "Interactive search"]];
const PCOLS = [["Name", "c-name"], ["Searches", "c-searches"], ["Minimum seeders", "c-seeders"], ["Indexers", "c-held"]];

function profileBox() {
  return h("section", {class: "profiles", id: "profiles", "aria-labelledby": "profiles-title"},
    h("div", {class: "toolbar"}, h("h2", {id: "profiles-title"}, "Sync profiles"),
      has("POST /syncprofiles") ? h("a", {class: "btn", href: "#/apps/profiles/new"}, icon("plus"), h("span", null, "Add profile")) : null),
    h("p", {class: "muted"}, "Each indexer has one: which of the apps' searches it serves, and its minimum seeders. New indexers get the default."),
    h("table", {class: "table profiles-table"},
      h("colgroup", null, PCOLS.map(c => h("col", {class: c[1]}))),
      h("thead", null, h("tr", null, PCOLS.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
      h("tbody")));
}

function profileRow(p) {
  const on = SEARCHES.filter(([k]) => p[k]).map(s => s[1].replace(" search", ""));
  return h("tr", {"data-profile": String(p.id)},
    h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: `#/apps/profiles/${p.id}`, title: p.name}, p.name),
      p.id === 1 ? h("span", {class: "tag used"}, "Default") : null),
    h("td", {class: "c-searches"}, on.length > 2 ? "All" : on.length ? on.join(", ") : none("None")),
    h("td", {class: "c-seeders"}, count(p.minimumSeeders)),
    h("td", {class: "c-held"}, count(p.indexerIds.length)));
}

let dialogOpen = false;
let back = null; // the profile whose row takes the focus once its dialog is closed
async function openProfile() {
  if (dialogOpen) return;
  dialogOpen = true;
  const m = await import("./profiles.js");
  const id = want.profile;
  m.profileDialog({p: id === "new" ? null : data.profiles?.find(x => x.id === id), id, names: async () => {
    if (!names && has("GET /indexers")) names = new Map((await api("indexers")).map(ix => [ix.id, ix.name]));
    return names;
  }, done: async (changed, saved) => {
    dialogOpen = false;
    if (changed) try { data.profiles = (await api("syncprofiles")).toSorted((a, b) => a.id - b.id); } catch (e) { /* the next read */ }
    back = saved;
    if (location.hash.startsWith("#/apps/profiles")) location.hash = "#/apps";
    else redraw();
  }});
}

function span(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.round(s / 60)} min` : s < 172800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86400)} d`;
}
const absFmt = new Intl.DateTimeFormat("en", {dateStyle: "medium", timeStyle: "medium"});
const abs = iso => absFmt.format(new Date(iso));

function statusCell(a) {
  const doing = busy.get(a.id);
  if (doing) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, BUSY[doing]));
  const k = statusOf(a);
  const s = STATUS[k];
  const st = a.status;
  const more = (iso, text) => h("time", {class: "muted status-more", datetime: iso, title: abs(iso)}, ` · ${text}`);
  return h("span", {class: `status ${s.cls}`}, icon(s.icon), h("span", null, s.label),
    k === "backoff" ? more(st.disabledUntil, `${span(Date.parse(st.disabledUntil) - Date.now())} left`)
      : k === "failing" ? more(st.failingSince, `for ${span(Date.now() - Date.parse(st.failingSince))}`) : null);
}

function row(a) {
  const st = a.status;
  // A sync tried while it fails (none has worked since) failed.
  const tried = st.lastSync && st.failingSince && Date.parse(st.lastSync) >= Date.parse(st.failingSince) - 1000;
  const last = st.lastSync ? h("span", {class: tried ? "muted" : null}, tried ? "Tried " : null, when(st.lastSync)) : h("span", {class: "muted"}, "Not yet");
  return h("tr", {"data-id": String(a.id), class: [a.id === want.id ? "selected" : "", a.syncLevel === "disabled" ? "is-off" : ""].join(" ").trim() || null},
    h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: href(a.id), title: a.name,
      "aria-current": a.id === want.id ? "true" : null}, a.name)),
    h("td", {class: "c-app"}, KIND[a.kind] || a.kind),
    h("td", {class: "c-status", "data-status": statusOf(a)}, statusCell(a)),
    h("td", {class: "c-level", title: LEVEL_MEANS[a.syncLevel] || null}, LEVEL[a.syncLevel] || a.syncLevel),
    h("td", {class: "c-sync", title: [tried ? "It failed" : "", st.nextSync ? `Next: ${abs(st.nextSync)}` : ""].filter(Boolean).join(". ") || null}, last),
    h("td", {class: "c-tags"}, a.tags.length ? tagsOf(a).map(t => h("span", {class: "tag"}, t)) : h("span", {class: "muted"}, "All indexers")));
}

// ---- the detail: built once per app, its parts refreshed in place (the focus stays) -----------------

function drawDetail(closed) {
  const {detail, root} = ui;
  const changed = closed !== undefined;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    ui.panel = null;
    if (changed) (ui.tbody.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.tbody.querySelector(".row-link"))?.focus();
    return;
  }
  const a = data.byId.get(want.id);
  const close = () => h("a", {class: "btn icon-btn detail-close", href: href(null), "aria-label": "Close the details"}, icon("close"));
  const back = () => h("a", {class: "back-link", href: href(null)}, icon("back"), h("span", null, "All apps"));
  if (!a) {
    ui.panel = null;
    fill(detail, back(), h("div", {class: "detail-head"}, h("h2", {id: "app-detail-title", tabindex: "-1"}, "Not found"), close()),
      h("p", {class: "detail-body"}, `No app has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== a.id) {
      ui.panel = panel(a.id);
      fill(detail, back(), h("div", {class: "detail-head"}, ui.panel.title, close()), ui.panel.body);
    }
    refresh(a);
  }
  if (changed) detail.querySelector("h2").focus({preventScroll: true});
}

function panel(id) {
  const title = h("h2", {id: "app-detail-title", tabindex: "-1", dir: "auto"});
  const sync = has("POST /apps/{id}/sync") ? h("button", {type: "button", class: "btn", id: "app-sync"}) : null;
  const test = has("POST /apps/{id}/test") ? h("button", {type: "button", class: "btn", id: "app-test"}) : null;
  const edit = has("PUT /apps/{id}") ? h("a", {class: "btn", id: "app-edit", href: `#/apps/edit/${id}`}, icon("edit"), h("span", null, "Edit")) : null;
  sync?.addEventListener("click", () => { if (!busy.has(id) && data.byId.get(id)?.syncLevel !== "disabled") runSync(id); });
  test?.addEventListener("click", () => { if (!busy.has(id)) runTest(id); });
  const result = h("p", {class: "test-result", "aria-live": "polite"});
  const status = h("div");
  const report = h("section", {class: "sync-box", "aria-label": "Sync", "aria-live": "polite"});
  const facts = h("dl", {class: "facts"});
  const del = has("DELETE /apps/{id}") ? h("button", {type: "button", class: "btn danger-outline", id: "app-delete"},
    icon("trash"), h("span", null, "Delete app")) : null;
  del?.addEventListener("click", () => confirmDelete(id, del));
  const body = h("div", {class: "detail-body"},
    sync || test || edit ? h("div", {class: "detail-actions"}, h("div", {class: "detail-buttons"}, sync, test, edit)) : null,
    status, sync ? report : null, facts, del ? h("div", {class: "delete-zone"}, del) : null);
  return {id, title, body, sync, test, edit, result, status, report, facts, del};
}

function refresh(a) {
  const p = ui.panel;
  const doing = busy.get(a.id);
  fill(p.title, a.name);
  if (p.sync) {
    fill(p.sync, doing === "sync" ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon("refresh"),
      h("span", null, doing === "sync" ? "Syncing…" : "Sync now"));
    p.sync.setAttribute("aria-disabled", String(!!doing || a.syncLevel === "disabled"));
    p.sync.title = a.syncLevel === "disabled" ? "Its sync level is off: a sync writes nothing into it." : "";
  }
  if (p.test) {
    fill(p.test, doing === "test" ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon("test"),
      h("span", null, doing === "test" ? "Testing…" : "Test"));
    p.test.setAttribute("aria-disabled", String(!!doing));
  }
  p.del?.setAttribute("aria-disabled", String(!!doing));
  fill(p.result, testLine(a.id));
  fill(p.status, statusBox(a, p.result));
  p.report.hidden = a.syncLevel === "disabled" && !syncs.has(a.id); // the status and the facts say it is off
  fill(p.report, syncLine(a));
  fill(p.facts, facts(a));
}

// This page's last test, at the end of the status's first line.
function testLine(id) {
  const t = tests.get(id);
  if (!t) return null;
  const tip = `Tested ${absFmt.format(new Date(t.at))}`;
  return t.ok
    ? h("span", {class: "status ok", title: tip}, icon("ok"), h("span", null, t.version ? `Works: ${t.version}` : "Works"))
    : h("span", {class: "status danger", title: [tip, t.reason].filter(Boolean).join(". ")}, icon("error"), h("span", null, "Test failed"),
      t.reason ? h("span", {class: "visually-hidden"}, `: ${t.reason}`) : null);
}

const none = text => h("span", {class: "muted"}, text);
const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));

// A box of fixed height (word, two lines of reason, one of times), as Indexers'.
function statusBox(a, result) {
  const st = a.status;
  const k = statusOf(a);
  const s = STATUS[k];
  const reason = st.lastFailureReason || "No reason given.";
  const head = k === "backoff" ? `${span(Date.parse(st.disabledUntil) - Date.now())} left`
    : k === "failing" ? `for ${span(Date.now() - Date.parse(st.failingSince))}` : "";
  const why = k === "backoff" || k === "failing" ? h("p", {class: "reason", dir: "auto", title: reason}, reason)
    : k === "unchecked" ? h("p", {class: "reason quiet"}, "dredgr has not synced or tested it since it started. Test checks it now.")
    : k === "off" && !st.lastFailure ? h("p", {class: "reason quiet"}, "Its sync level is off: dredgr writes nothing into it. A test still checks it.")
    : st.lastFailure ? h("p", {class: "reason quiet", title: reason}, "Last failed ", when(st.lastFailure), ": ", h("bdi", null, reason))
    : h("p", {class: "reason quiet"}, "No failure since dredgr started.");
  const next = st.nextSync ? [" · next ", clock(st.nextSync)] : null;
  const times = k === "backoff" ? ["Automatic syncs wait until ", clock(st.disabledUntil), " · failing since ", clock(st.failingSince)]
    : k === "failing" ? ["Since ", clock(st.failingSince), st.lastFailure !== st.failingSince ? [" · last failed ", when(st.lastFailure)] : null, next]
    : st.lastSync ? ["Last synced ", when(st.lastSync), next]
    : k === "off" ? null : ["Not synced since dredgr started", next];
  const line = h("p", {class: "status-times muted"}, times);
  line.title = line.textContent;
  return h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("div", {class: "status-head"},
      h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label), head ? h("span", {class: "muted status-more"}, ` · ${head}`) : null),
      result),
    why, line);
}

// Under the status: what Sync now does, then its outcome (a summary opening to the indexers by name,
// the warnings, the problems). A head and two lines in every state.
function syncLine(a) {
  const s = syncs.get(a.id);
  const app = KIND[a.kind] || "the app";
  if (busy.get(a.id) === "sync") {
    return [h("p", {class: "sync-head"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("strong", null, "Syncing…")),
      h("p", {class: "muted sync-note"}, `${app} tests each indexer it is sent; this can take a while.`)];
  }
  if (!s) {
    return [h("p", {class: "sync-head"}, h("strong", null, "Sync")),
      h("p", {class: "muted sync-note"}, `Sync now writes dredgr's indexers into ${app}; dredgr also syncs every 6 h.`)];
  }
  const at = clock(s.at);
  if (s.error) {
    return [h("p", {class: "sync-head status danger"}, icon("error"), h("strong", null, "Sync failed "), at),
      h("p", {class: "sync-note reason-line", dir: "auto", title: s.error}, s.error)];
  }
  const r = s.report;
  const warned = r.warnings.length + r.problems.length;
  const parts = [[r.addedIndexerIds, "added"], [r.updatedIndexerIds, "updated"], [r.deletedIndexerIds, "removed"]]
    .filter(([ids]) => ids.length).map(([ids, w]) => `${count(ids.length)} ${w}`);
  const tone = r.problems.length ? "danger" : r.warnings.length ? "warn" : "ok";
  const list = (label, ids) => ids.length ? h("div", {class: "sync-part"}, h("h3", null, label),
    h("ul", null, ids.map(id => h("li", null, h("a", {href: `#/indexers/${id}`, dir: "auto"}, names?.get(id) ?? `Indexer ${id}`))))) : null;
  // dredgr's notes start "Indexer 6 ..." (an API ask: the id apart): its name and a link instead.
  const named = t => {
    const m = /^Indexer (\d+) ([^]*)$/.exec(t);
    return m && names?.has(Number(m[1])) ? [h("a", {href: `#/indexers/${m[1]}`, dir: "auto"}, names.get(Number(m[1]))), ` ${m[2]}`] : t;
  };
  const notes = (label, items, cls) => items.length ? h("div", {class: "sync-part"}, h("h3", {class: cls}, label),
    h("ul", null, items.map(t => h("li", {dir: "auto"}, named(t))))) : null;
  const body = [list("Added", r.addedIndexerIds), list("Updated", r.updatedIndexerIds), list("Removed", r.deletedIndexerIds),
    notes("Problems (tried again at the next sync)", r.problems, "danger"), notes("Warnings", r.warnings, "warn")].filter(Boolean);
  const head = h("p", {class: `sync-head status ${tone}`}, icon(tone === "ok" ? "ok" : tone === "warn" ? "warning" : "error"),
    h("strong", null, "Synced "), at, r.version ? h("span", {class: "muted"}, ` · ${KIND[a.kind] || ""} ${r.version}`) : null);
  const summary = [parts.length ? parts.join(", ") : "Nothing changed",
    ...[[r.problems, "problem"], [r.warnings, "warning"]].filter(([l]) => l.length).map(([l, w]) => plural(l.length, w))].join(" · ");
  if (!body.length) return [head, h("p", {class: "muted sync-note"}, `Nothing changed: ${app} had what it should.`)];
  return [head, h("details", {class: "sync-details"}, h("summary", null, summary), h("div", {class: "sync-parts"}, body))];
}

function facts(a) {
  const tags = tagsOf(a);
  const t = tests.get(a.id);
  const version = t?.ok && t.version || syncs.get(a.id)?.report?.version || "";
  const cats = list => h("span", {title: list.join(", ")}, list.map(categoryName).join(", "));
  return [
    fact("App", [KIND[a.kind] || a.kind, version ? h("span", {class: "muted"}, ` ${version}`) : null]),
    fact("App address", path(a.baseUrl)),
    fact("dredgr address", h("span", {title: "dredgr's address as the app reaches it: its indexers search there."}, path(a.dredgrUrl))),
    fact("Sync", [LEVEL[a.syncLevel] || a.syncLevel, h("span", {class: "muted"}, `: ${LEVEL_MEANS[a.syncLevel] || ""}`)]),
    fact("Indexers", tags.length
      ? ["Those tagged ", tags.flatMap((l, i) => [i ? " or " : null, h("span", {class: "tag app-tag"}, l)]), h("span", {class: "muted"}, " with a category below")]
      : ["All", h("span", {class: "muted"}, " with a category below (it has no tags)")]),
    fact("Categories", a.syncCategories.length ? cats(a.syncCategories) : none("None")),
    a.animeSyncCategories ? fact("Anime", [a.animeSyncCategories.length ? cats(a.animeSyncCategories) : none("No categories"),
      a.animeStandardFormatSearch ? h("span", {class: "muted"}, " · also searched by standard episode numbers") : null]) : null,
    // The whole reason, which the status cuts to two lines (no tooltip on a touch screen).
    a.status.lastFailure ? fact("Last failure", [h("bdi", null, a.status.lastFailureReason || "No reason given."), h("span", {class: "muted"}, " · ", when(a.status.lastFailure))]) : null,
  ];
}

// ---- the actions ------------------------------------------------------------------------------

const describe = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.problem?.title || String(e.message || e);
const nameOf = id => data?.byId.get(id)?.name ?? `App ${id}`;
const home = (id, part) => (ui?.panel?.id === id && ui.panel[part]) || ui?.tbody.querySelector(`tr[data-id="${id}"] .row-link`);

// Deleted by someone else meanwhile.
function gone(id) {
  const name = nameOf(id);
  drop(id);
  busy.delete(id);
  redraw();
  toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
}

// The app read again after an action that counts for its status.
async function reread(id) {
  try {
    put(await api(`apps/${id}`));
  } catch (e) {
    if (e.status === 404) drop(id); // the next poll or the caller says so
  }
}

async function runTest(id) {
  const name = nameOf(id);
  busy.set(id, "test");
  redraw();
  let found = null;
  let failure = null;
  try {
    found = await api(`apps/${id}/test`, {method: "POST"});
    tests.set(id, {...found, at: new Date().toISOString()});
  } catch (e) {
    failure = e;
  }
  if (failure?.status === 404) return gone(id);
  if (found) await reread(id);
  busy.delete(id);
  redraw();
  if (failure) {
    if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure), back: () => home(id, "test")});
  } else if (ui?.panel?.id !== id) {
    if (found.ok) toast(`${name} works${found.version ? `: ${found.version}` : ""}.`);
    else toast(`${name} failed its test`, {tone: "danger", detail: found.reason || "No reason given."});
  }
}

async function runSync(id) {
  const name = nameOf(id);
  busy.set(id, "sync");
  redraw();
  let report = null;
  let failure = null;
  try {
    report = await api(`apps/${id}/sync`, {method: "POST"});
    const ids = [...report.addedIndexerIds, ...report.updatedIndexerIds, ...report.deletedIndexerIds,
      ...[...report.warnings, ...report.problems].map(t => Number(/^Indexer (\d+) /.exec(t)?.[1])).filter(Number.isInteger)];
    if (ids.some(i => !names?.has(i)) && has("GET /indexers")) {
      try { names = new Map((await api("indexers")).map(ix => [ix.id, ix.name])); } catch (e) { /* ids shown */ }
    }
  } catch (e) {
    failure = e;
  }
  if (failure?.status === 404) return gone(id);
  if (failure?.kind === "unauthorized") return busy.delete(id);
  syncs.set(id, failure ? {error: describe(failure), at: new Date().toISOString()} : {report, at: new Date().toISOString()});
  await reread(id);
  busy.delete(id);
  redraw();
  if (ui?.panel?.id === id) return; // its detail shows the outcome
  if (failure) toast(`${name} was not synced`, {tone: "danger", detail: describe(failure)});
  else {
    const n = report.addedIndexerIds.length + report.updatedIndexerIds.length + report.deletedIndexerIds.length;
    const w = report.warnings.length + report.problems.length;
    toast(`Synced ${name}: ${n ? plural(n, "change") : "nothing to change"}.`, {tone: w ? "warn" : "ok",
      detail: w ? `${plural(w, "warning")}; its detail lists them.` : "", action: w ? {label: "Show", run: () => { location.hash = href(id); }} : null});
  }
}

async function runAll() {
  all = true;
  const ids = data.apps.map(a => a.id).filter(id => !busy.has(id));
  for (const id of ids) busy.set(id, "test");
  redraw();
  let found = null;
  let failure = null;
  try {
    found = await api("apptests", {method: "POST"});
    const at = new Date().toISOString();
    for (const t of found) tests.set(t.id, {ok: t.ok, version: t.version, reason: t.reason, at});
  } catch (e) {
    failure = e;
  }
  for (const id of ids) busy.delete(id);
  try {
    const [apps, tags, profiles] = await load();
    data = prepare(apps.map(a => busy.has(a.id) && data.byId.get(a.id) || a), tags, profiles);
  } catch (e) { /* the shell says when dredgr does not answer */ }
  all = false;
  redraw();
  if (failure) {
    if (failure.kind !== "unauthorized") toast("The apps could not be tested", {tone: "danger", detail: describe(failure), back: () => ui?.testAll});
    return;
  }
  const bad = found.filter(t => !t.ok);
  if (!bad.length) toast(found.length === 1 ? `${found[0].name} works.` : `All ${count(found.length)} apps work.`);
  else toast(`${count(bad.length)} of ${plural(found.length, "app")} failed the test: ${bad.map(t => t.name).join(", ")}.`, {tone: "danger",
    detail: `${bad.length === 1 ? "Its detail says" : "Their details say"} why.`, back: () => ui?.testAll});
}

// Asks first; `back` is where the focus returns when the answer is no.
function confirmDelete(id, back) {
  if (busy.has(id)) return;
  const name = nameOf(id);
  const kind = KIND[data.byId.get(id)?.kind] || "the app";
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "app-delete-title", "aria-describedby": "app-delete-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "app-delete-title"}, "Delete ", h("bdi", null, name), "?"),
      h("p", {id: "app-delete-what", class: "muted"}, `dredgr stops syncing it. The indexers dredgr wrote into ${kind} stay there: delete them in ${kind} if they should go.`),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "delete", class: "btn danger-btn"}, "Delete"))));
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (dialog.returnValue === "delete") remove(id);
    else (back?.isConnected ? back : home(id, "del"))?.focus();
  });
  (ui?.root || document.body).append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
}

async function remove(id) {
  if (!data?.byId.has(id) || busy.has(id)) return;
  const name = nameOf(id);
  busy.set(id, "delete");
  redraw();
  try {
    await api(`apps/${id}`, {method: "DELETE"});
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) return gone(id);
    redraw();
    if (e.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(e), back: () => home(id, "del")});
    return;
  }
  busy.delete(id);
  const at = data.apps.findIndex(a => a.id === id);
  drop(id);
  tests.delete(id);
  syncs.delete(id);
  toast(`Deleted ${name}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {id: null};
    history.replaceState(history.state, "", href(null));
  }
  draw();
  // The focus to the row that takes its place, or the next control there is.
  const next = data.apps[at] || data.apps[at - 1];
  (next && ui.tbody.querySelector(`tr[data-id="${next.id}"] .row-link`) || document.getElementById("title"))?.focus();
}

// ---- for the command palette --------------------------------------------------------------------

/** This screen's actions now: on the app whose detail shows, testing every app, adding one. */
export function commands() {
  if (!ui || !data) return [];
  const out = [];
  const a = want.id !== null && ui.panel?.id === want.id ? data.byId.get(want.id) : null;
  if (a && !busy.has(a.id)) {
    const on = (label, more) => ({label, target: a.name, keywords: "app", ...more});
    if (ui.panel.sync) out.push(on("Sync", {after: " now", icon: "refresh", keywords: "app write indexers", run: () => runSync(a.id)}));
    if (ui.panel.test) out.push(on("Test", {icon: "test", run: () => runTest(a.id)}));
    if (ui.panel.edit) out.push(on("Edit", {icon: "edit", keywords: "app change settings", run: () => { location.hash = `#/apps/edit/${a.id}`; }}));
    if (ui.panel.del) out.push(on("Delete", {after: "…", icon: "trash", danger: true, run: () => confirmDelete(a.id, ui.panel.del)}));
  }
  if (a) out.push({label: "Close the details", icon: "close", group: "View", run: () => { location.hash = href(null); }});
  if (ui.testAll && data.apps.length && !all) out.push({label: "Test every app", icon: "test", keywords: "apps check all", run: () => runAll()});
  if (has("POST /apps")) out.push({label: "Add app…", icon: "plus", keywords: "new create sonarr radarr lidarr whisparr", run: () => { location.hash = "#/apps/add"; }});
  if (data.profiles && has("POST /syncprofiles")) out.push({label: "Add sync profile…", icon: "plus", keywords: "new rss search seeders", run: () => { location.hash = "#/apps/profiles/new"; }});
  return out;
}

/** Every app for the palette to find by name or kind; opening one shows its detail. */
export async function findable(signal) {
  const apps = data && ui && Date.now() - data.at < EVERY ? data.apps : await api("apps", {signal});
  return apps.toSorted((x, y) => collate(x.name, y.name)).map(a => {
    const s = STATUS[statusOf(a)];
    return {label: "", target: a.name, keywords: `app ${KIND[a.kind] || a.kind}`, icon: s.icon, tone: s.cls, hint: s.label,
      hintTone: s.cls === "ok" || s.cls === "off" ? "" : s.cls, run: () => { location.hash = href(a.id); }};
  });
}

/** Leaving a form with changes not saved asks first (main.js). */
export const leave = () => form?.leave() ?? null;
