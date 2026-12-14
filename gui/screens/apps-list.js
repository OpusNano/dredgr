// `lastCheck`: the last sync or test since dredgr started, null before any. A sync waits for the
// app's tests.

import {api, watch} from "../api.js";
import {h, icon, fill, when, clock, count, plural, path} from "../dom.js";
import {has} from "../openapi.js";
import {toast, mount} from "../toast.js";
import {categoryName} from "../categories.js";
import {KIND, LEVEL, LEVEL_MEANS, SEARCHES, styled} from "./apps.js";
import {APP_STATUS, appStatus} from "../health.js";
import {masterDetail, describe} from "./listing.js";
import {fact, quiet as none, abs, testLine, statusBox} from "./detail.js";

const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

const syncs = new Map();
let names = null;
let all = false;

/** By app id, how many indexers `GET /sync/targets` (by indexer id, the app ids) gives it; null without it. */
function heldBy(targets) {
  if (!targets) return null;
  const n = new Map();
  for (const ids of Object.values(targets)) for (const id of ids) n.set(id, (n.get(id) || 0) + 1);
  return n;
}

const tagsOf = a => a.tags.map(t => screen.data.labels.get(t) ?? `#${t}`);
const failed = k => k === "backoff" || k === "failing";
const kindOf = a => KIND[a.kind] || "the app";
const add = words => has("POST /apps") ? h("a", {class: words ? "btn primary" : "btn primary add-btn", href: "#/apps/add", "aria-label": words ? null : "Add app"},
  words ? null : icon("plus"), h("span", {class: words ? null : "add-words"}, "Add app")) : null;
const testAll = h("button", {type: "button", class: "btn", id: "apps-test-all"});
testAll.addEventListener("click", () => { if (!all) runAll(); });

const screen = masterDetail({
  noun: "app", nouns: "apps", api: "apps", base: "#/apps", prefix: "app", look: "apps", styled, lists: ["apps", "tags", "syncProfiles"],
  load: signal => Promise.all([api("apps", {signal}), has("GET /tags") ? api("tags", {signal}) : [],
    has("GET /syncprofiles") ? api("syncprofiles", {signal}) : null, has("GET /sync/targets") ? api("sync/targets", {signal}) : null]),
  prepare: (tags, profiles, targets) => ({labels: new Map(tags.map(t => [t.id, t.label])), profiles: profiles?.toSorted((a, b) => a.id - b.id),
    held: heldBy(targets)}),
  order: (a, b) => collate(a.name, b.name) || a.id - b.id,
  route: params => params[0] === "profiles" ? {id: null, profile: params[1] === "new" ? "new" : Number(params[1])} : null,
  hold: () => all,
  started: (signal, from) => {
    if (has("GET /sync/targets")) watch(signal, ["indexers"], async () => {
      try {
        const targets = await api("sync/targets", {signal});
        if (signal.aborted || !screen.ui) return;
        screen.data.held = heldBy(targets);
        screen.redraw();
      } catch (e) {
        if (e.name !== "AbortError") throw e;
      }
    }, {least: 1000, from});
  },
  table: "apps-table", skeleton: 3,
  get columns() {
    return [["Name", "c-name"], ["Address", "c-addr"], ["Status", "c-status"], ["Sync", "c-level"], ["Last sync / failed", "c-failure"],
      has("GET /sync/targets") ? ["Indexers", "c-held num"] : null].filter(Boolean);
  },
  lead: () => "dredgr writes its indexers into these apps and keeps them in step.",
  adds: () => [has("POST /apptests") ? testAll : null, add()],
  empty: () => [h("h2", null, "No apps yet"),
    h("p", {class: "muted"}, "Add Sonarr, Radarr, Lidarr or Whisparr, and dredgr keeps their indexers in step with its own."), add(true)],
  below: () => screen.data.profiles ? profileBox() : null,
  drawn: drawProfiles,
  statuses: APP_STATUS, statusOf: a => appStatus(a),
  statusTitle: (k, a) => failed(k) ? a.status.lastFailureReason || "No reason given." : a.status.lastCheck ? `Checked ${abs(a.status.lastCheck)}` : null,
  nameAfter: (k, a) => {
    const reason = a.status.lastFailureReason || "No reason given.";
    const kind = KIND[a.kind] || a.kind;
    return [a.name.trim().toLowerCase() === kind.toLowerCase() ? null : h("span", {class: "muted"}, ` · ${kind}`),
      failed(k) ? h("span", {class: "row-why muted", dir: "auto", title: reason}, reason) : null];
  },
  cells: (a, status, k) => [
    h("td", {class: "c-addr mono", title: a.baseUrl}, a.baseUrl),
    status(),
    h("td", {class: "c-level", title: LEVEL_MEANS[a.syncLevel] || null}, a.syncLevel === "disabled" ? none(LEVEL.disabled) : LEVEL[a.syncLevel] || a.syncLevel),
    lastCell(a, k),
    heldCell(a)],
  buttons: id => {
    if (!has("POST /apps/{id}/sync")) return {};
    const sync = h("button", {type: "button", class: "btn", id: "app-sync"});
    sync.addEventListener("click", () => { if (!screen.busy.has(id) && screen.data.byId.get(id)?.syncLevel !== "disabled") runSync(id); });
    return {sync};
  },
  sections: () => has("POST /apps/{id}/sync") ? {report: h("section", {class: "sync-box", "aria-label": "Sync", "aria-live": "polite"})} : {},
  statusBox: detailStatus,
  refresh: (a, p) => {
    const doing = screen.busy.get(a.id);
    if (p.sync) {
      fill(p.sync, doing === "sync" ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, doing === "sync" ? "Syncing…" : "Sync now"));
      p.sync.setAttribute("aria-disabled", String(!!doing || a.syncLevel === "disabled"));
      p.sync.title = a.syncLevel === "disabled" ? "Sync is off for this app: dredgr writes nothing into it."
        : `Writes dredgr's indexers into ${KIND[a.kind] || "the app"} now; dredgr also syncs every 6 h.`;
    }
    if (!p.report) return;
    const line = syncLine(a);
    p.report.hidden = !line;
    fill(p.report, line);
  },
  facts,
  forget: id => syncs.delete(id),
  worked: (name, t) => `${name} works${t.version ? `: ${t.version}` : ""}.`,
  deleteLabel: () => "Delete app", askInside: true,
  deleteWhat: a => `dredgr stops syncing it. The indexers dredgr wrote into ${kindOf(a)} stay there: delete them in ${kindOf(a)} if they should go.`,
  commandsOn: (a, on) => screen.ui.panel.sync ? [on("Sync", {after: " now", keywords: "app write indexers", run: () => runSync(a.id)})] : [],
  addCommands: () => [
    has("POST /apptests") && screen.data.items.length && !all ? {label: "Test all apps", keywords: "every check", run: () => runAll()} : null,
    has("POST /apps") ? {label: "Add app…", keywords: "new create sonarr radarr lidarr whisparr", run: () => { location.hash = "#/apps/add"; }} : null,
    screen.data.profiles && has("POST /syncprofiles")
      ? {label: "Add sync profile…", keywords: "new rss search seeders", run: () => { location.hash = "#/apps/profiles/new"; }} : null,
  ].filter(Boolean),
  find: a => {
    const s = APP_STATUS[appStatus(a)];
    return {label: "", target: a.name, keywords: `app ${KIND[a.kind] || a.kind}`, icon: s.icon, tone: s.cls,
      hint: a.syncLevel === "disabled" ? `${s.label} · Sync: ${LEVEL.disabled}` : s.label, hintTone: s.cls === "ok" || s.cls === "off" ? "" : s.cls,
      run: () => { location.hash = screen.href(a.id); }};
  },
});

export const {update, commands, findable} = screen;
export function render(ctx) {
  mount();
  return screen.render(ctx);
}

function drawProfiles(empty) {
  if (has("POST /apptests")) {
    fill(testAll, all ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, all ? "Testing…" : "Test all"));
    testAll.setAttribute("aria-disabled", String(all));
  }
  const box = screen.ui.root.querySelector("#profiles");
  if (!box) return;
  box.hidden = empty;
  const f = document.activeElement;
  const had = box.contains(f) ? f.closest("tr")?.dataset.profile : null;
  fill(box.querySelector("tbody"), screen.data.profiles.map(profileRow));
  const to = back !== null && profileLink(back);
  if (to) to.focus();
  else if (had) profileLink(had)?.focus({preventScroll: true});
  back = null;
  if (screen.want.profile !== undefined) openProfile();
}

const PCOLS = [["Name", "c-name"], ["Searches", "c-searches"], ["Minimum seeders", "c-seeders"], ["Indexers", "c-held"]];

function profileBox() {
  return h("section", {class: "profiles", id: "profiles", "aria-labelledby": "profiles-title"},
    h("div", {class: "toolbar"}, h("div", {class: "apps-lead"}, h("h2", {id: "profiles-title"}, "Sync profiles"),
      h("p", {class: "muted"}, "Each indexer has one: which of the apps' searches it serves, and its minimum seeders. New indexers get the default.")),
      has("POST /syncprofiles") ? h("a", {class: "btn", href: "#/apps/profiles/new"}, h("span", null, "Add profile")) : null),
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
    h("td", {class: "c-held"}, p.indexerIds.length ? count(p.indexerIds.length) : none("0")));
}

const profileLink = id => screen.ui.root.querySelector(`#profiles tr[data-profile="${id}"] .row-link`);

let dialogOpen = false;
/** The profile whose row takes the focus when next drawn: the one the dialog closed on. */
let back = null;
async function openProfile() {
  if (dialogOpen) return;
  dialogOpen = true;
  const id = screen.want.profile, at = location.hash;
  const p = id === "new" ? null : screen.data.profiles?.find(x => x.id === id);
  const [m] = await Promise.all([import("./profiles.js"), p?.indexerIds.length && !names && has("GET /indexers")
    && api("indexers").then(l => { names = new Map(l.map(ix => [ix.id, ix.name])); }, () => {})]);
  m.profileDialog({p, id, names, done: async (changed, saved) => {
    back = saved;
    const to = location.hash === at && screen.ui && profileLink(saved);
    if (to) {
      to.focus();
      back = null;
    }
    if (changed) try { screen.data.profiles = (await api("syncprofiles")).toSorted((a, b) => a.id - b.id); } catch (e) {}
    dialogOpen = false;
    if (location.hash !== at) {
      back = null;
      return screen.redraw();
    }
    location.hash = "#/apps";
  }});
}

function lastCell(a, k) {
  const st = a.status;
  if (failed(k)) {
    const reason = st.lastFailureReason || "No reason given.";
    return h("td", {class: "c-failure", title: reason}, h("bdi", null, reason), h("span", {class: "muted"}, " · ", when(st.lastFailure || st.failingSince)));
  }
  if (st.lastSync) return h("td", {class: "c-failure"}, when(st.lastSync));
  if (a.syncLevel === "disabled") return h("td", {class: "c-failure"}, none("—"));
  return h("td", {class: "c-failure", title: st.nextSync ? `Next sync ${abs(st.nextSync)}` : null}, none("Not yet"));
}

function heldCell(a) {
  const held = screen.data.held;
  if (!held) return null;
  if (a.syncLevel === "disabled") return h("td", {class: "c-held num", title: "Sync is off: nothing is sent"}, none("—"));
  const n = held.get(a.id) || 0;
  const who = a.tags.length ? `Tagged ${tagsOf(a).join(" or ")}` : "Every indexer with a category the app takes";
  return h("td", {class: "c-held num", title: `${who}. An indexer whose categories are not known yet is not counted.`},
    n ? count(n) : none("0"));
}

function detailStatus(a, p) {
  const st = a.status;
  const k = appStatus(a);
  const t = screen.tests.get(a.id);
  p.result ||= h("p", {class: "test-result", "aria-live": "polite"});
  fill(p.result, t ? t.ok ? testLine(t, "ok", t.version ? `Works: ${t.version}` : "Works") : testLine(t, "danger", "Test failed", t.reason) : null);
  const reason = st.lastFailureReason || "No reason given.";
  const off = a.syncLevel === "disabled";
  const why = failed(k) ? h("p", {class: "reason", dir: "auto", title: reason}, reason)
    : k === "unchecked" ? h("p", {class: "reason quiet"}, off ? "dredgr has not tested it since it started."
      : "dredgr has not synced or tested it since it started. Test checks it now.")
    : st.lastFailure ? h("p", {class: "reason quiet", title: reason}, "Last failed ", when(st.lastFailure), ": ", h("bdi", null, reason))
    : h("p", {class: "reason quiet"}, "No failure since dredgr started.");
  const note = off ? h("p", {class: "reason quiet"}, `Sync is off: dredgr changes nothing in ${kindOf(a)}. Test still checks it.`) : null;
  const next = st.nextSync ? [" · next sync ", clock(st.nextSync)] : null;
  const times = k === "backoff" ? ["Automatic syncs wait until ", clock(st.disabledUntil), " · failing since ", clock(st.failingSince)]
    : k === "failing" ? ["First failed ", clock(st.failingSince), st.lastFailure !== st.failingSince ? [" · last failed ", when(st.lastFailure)] : null, next]
    : off && !st.lastSync ? (st.lastCheck ? ["Checked ", when(st.lastCheck)] : null)
    : [st.lastCheck ? ["Checked ", when(st.lastCheck), st.lastSync ? " · last synced " : " · not synced since dredgr started"]
      : st.lastSync ? "Last synced " : "Not synced since dredgr started", st.lastSync ? when(st.lastSync) : null, next];
  return statusBox(k, APP_STATUS[k], st, p.result, why, note, h("p", {class: "status-times muted"}, times));
}

function syncLine(a) {
  const s = syncs.get(a.id);
  const app = kindOf(a);
  if (screen.busy.get(a.id) === "sync") {
    return [h("p", {class: "sync-head"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("strong", null, "Syncing…")),
      h("p", {class: "muted sync-note"}, `${app} tests each indexer it is sent; this can take a while.`)];
  }
  if (!s) return null;
  const at = clock(s.at);
  if (s.error) {
    return [h("p", {class: "sync-head status danger"}, icon("error"), h("strong", null, "Sync failed "), at),
      h("p", {class: "sync-note reason-line", dir: "auto", title: s.error}, s.error)];
  }
  const r = s.report;
  const parts = [[r.addedIndexerIds, "added"], [r.updatedIndexerIds, "updated"], [r.deletedIndexerIds, "removed"]]
    .filter(([ids]) => ids.length).map(([ids, w]) => `${count(ids.length)} ${w}`);
  const tone = r.problems.length ? "danger" : r.warnings.length ? "warn" : "ok";
  const list = (label, ids) => ids.length ? h("div", {class: "sync-part"}, h("h3", null, label),
    h("ul", null, ids.map(id => h("li", null, h("a", {href: `#/indexers/${id}`, dir: "auto"}, names?.get(id) ?? `Indexer ${id}`))))) : null;
  const named = n => n.indexerId === null ? n.text
    : [h("a", {href: `#/indexers/${n.indexerId}`, dir: "auto"}, names?.get(n.indexerId) ?? `Indexer ${n.indexerId}`), ": ", n.text];
  const notes = (label, items, cls) => items.length ? h("div", {class: "sync-part"}, h("h3", {class: cls}, label),
    h("ul", null, items.map(n => h("li", {dir: "auto"}, named(n))))) : null;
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
  const t = screen.tests.get(a.id);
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
  ];
}

async function runSync(id) {
  const {busy, redraw} = screen;
  const name = screen.nameOf(id);
  busy.set(id, "sync");
  redraw();
  let report = null;
  let failure = null;
  try {
    report = await api(`apps/${id}/sync`, {method: "POST"});
    const ids = [...report.addedIndexerIds, ...report.updatedIndexerIds, ...report.deletedIndexerIds,
      ...[...report.warnings, ...report.problems].map(n => n.indexerId).filter(i => i !== null)];
    if (ids.some(i => !names?.has(i)) && has("GET /indexers")) {
      try { names = new Map((await api("indexers")).map(ix => [ix.id, ix.name])); } catch (e) {}
    }
  } catch (e) {
    failure = e;
  }
  if (failure?.status === 404) return screen.gone(id);
  if (failure?.kind === "unauthorized") return busy.delete(id);
  syncs.set(id, failure ? {error: describe(failure), at: new Date().toISOString()} : {report, at: new Date().toISOString()});
  await screen.reread(id);
  busy.delete(id);
  redraw();
  if (screen.ui?.panel?.id === id) return;
  if (failure) toast(`${name} was not synced`, {tone: "danger", detail: describe(failure)});
  else {
    const n = report.addedIndexerIds.length + report.updatedIndexerIds.length + report.deletedIndexerIds.length;
    const w = report.warnings.length + report.problems.length;
    toast(`Synced ${name}: ${n ? plural(n, "change") : "nothing to change"}.`, {tone: w ? "warn" : "ok",
      detail: w ? `${plural(w, "warning")}; its detail lists them.` : "", action: w ? {label: "Show", run: () => { location.hash = screen.href(id); }} : null});
  }
}

async function runAll() {
  const {busy, tests} = screen;
  all = true;
  const ids = screen.data.items.map(a => a.id).filter(id => !busy.has(id));
  for (const id of ids) busy.set(id, "test");
  screen.redraw();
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
  try { await screen.reload(); } catch (e) {}
  all = false;
  screen.redraw();
  const back = () => screen.ui && testAll;
  if (failure) {
    if (failure.kind !== "unauthorized") toast("The apps could not be tested", {tone: "danger", detail: describe(failure), back});
    return;
  }
  const bad = found.filter(t => !t.ok);
  if (!bad.length) toast(found.length === 1 ? `${found[0].name} works.` : `All ${count(found.length)} apps work.`);
  else toast(`${count(bad.length)} of ${plural(found.length, "app")} failed ${bad.length === 1 ? "its" : "their"} test`, {tone: "danger",
    detail: [bad.flatMap((t, i) => [i ? ", " : null, h("a", {href: screen.href(t.id), dir: "auto"}, t.name)]),
      `: ${bad.length === 1 ? "its detail says" : "their details say"} why.`], back});
}
