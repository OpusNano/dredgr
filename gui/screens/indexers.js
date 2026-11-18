// Indexers (docs/GUI.md screen 2; G2a, U-8): every indexer and how it is doing, the daily page.
// GET /indexers holds everything the list and the detail show; /tags and /syncprofiles give names
// to the ids. The API has no paging, so the list is paged here (500 indexers are about 330 KB of
// JSON): never more than a page in the DOM. 50 rows: a sort over 500 indexers redrawing 100 rows
// took 88 to 104 ms to the next paint at 4x CPU (budget 100), 50 rows 56 ms (U-8).
//
// The URL holds the state: #/indexers/{id}?q=text&status=failing&tag=3&sort=-priority&page=2.
// Typing, the status, the tag and the sort replace the URL (no history entry each); a page and a
// selection are links (Back goes back). Either way update() redraws from the data already read.
//
// Actions (G2b, U-9), from a row's menu or the detail: enable or disable, test, priority, delete.
// A change reads the indexer afresh and sends it whole (PUT takes every value; what is left out
// takes its default), shows at once and is rolled back with dredgr's problem when it fails. dredgr
// tests an indexer it enables (a failed test refuses it: "Enable anyway" saves it untested); a
// priority is saved untested (it is not the site's business). The list is read again every 30 s
// while the tab shows; a row with a change under way keeps what this page sent.

import {api} from "../api.js";
import {h, icon, fill, when, clock, count, plural, pending, path} from "../dom.js";
import {has} from "../openapi.js";
import {toast, mount} from "../toast.js";

export const title = "Indexers";

const PAGE = 50;
const STATUS = {
  backoff: {label: "Back-off", icon: "error", cls: "danger"},
  failing: {label: "Failing", icon: "warning", cls: "warn"},
  ok: {label: "OK", icon: "ok", cls: "ok"},
  disabled: {label: "Disabled", icon: "off", cls: "off"},
};
const RANK = {backoff: 0, failing: 1, ok: 2, disabled: 3};
// "Failing" holds back-off too: every enabled indexer whose site has not answered since it failed.
const FILTERS = {all: "All", failing: "Failing", ok: "OK", disabled: "Disabled"};
const KIND = {definition: "Definition", torznab: "Generic Torznab", newznab: "Generic Newznab", native: "Native"};
const protocol = ix => ix.kind === "newznab" ? "Usenet" : "Torrent";
const COLUMNS = [ // key, header, class (widths and the container queries that hide some: app.css)
  ["name", "Name", "c-name"],
  ["status", "Status", "c-status"],
  ["protocol", "Protocol", "c-kind"],
  ["priority", "Priority", "c-priority"],
  ["tags", "Tags", "c-tags"],
  ["failure", "Last failure", "c-failure"],
];
const SORTS = new Set(COLUMNS.map(c => c[0]));
const EVERY = 30_000; // the list read again while the tab shows (no event stream: GUI.md, Known gaps)
// What runs on an indexer: one change at a time (enable, disable, priority, delete), and tests.
const busy = new Map(); // id -> "enable" | "disable" | "priority" | "delete"
const testing = new Set();
const tests = new Map(); // id -> the last test this page ran, with `at`
const BUSY = {enable: "Enabling…", delete: "Deleting…", test: "Testing…"};
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

let data = null; // {rows, byId, labels: Map, tags: [{id, label}], profiles: Map, at}
let ui = null; // the parts of the screen on show
let want = null; // the state the URL asks for

// ---- the data ----------------------------------------------------------------------------------

function statusOf(ix, now) {
  if (!ix.enable) return "disabled";
  const until = ix.status.disabledUntil ? Date.parse(ix.status.disabledUntil) : 0;
  if (until > now) return "backoff";
  return ix.status.failingSince ? "failing" : "ok";
}

function rowOf(ix, labels, now) {
  const tagLabels = ix.tags.map(t => labels.get(t) ?? `#${t}`);
  return {
    ix, tagLabels, status: statusOf(ix, now),
    text: [ix.name, ix.definition || "", protocol(ix), ...tagLabels].join("\n").toLocaleLowerCase(),
  };
}

// `old`: the data on show, whose rows with a change under way are kept as this page sent them.
function prepare(indexers, tags, profiles, old) {
  const now = Date.now();
  const labels = new Map(tags.map(t => [t.id, t.label]));
  const rows = indexers.map(ix => rowOf(busy.has(ix.id) && old?.byId.get(ix.id)?.ix || ix, labels, now));
  return {
    rows, byId: new Map(rows.map(r => [r.ix.id, r])), labels, at: now,
    tags: tags.filter(t => t.indexerIds.length).sort((a, b) => collate(a.label, b.label)),
    profiles: new Map(profiles.map(p => [p.id, p.name])),
  };
}

// One indexer as dredgr now has it, in place of the row's (a change saved, rolled back, a test).
function put(ix) {
  const r = data?.byId.get(ix.id);
  if (!r) return;
  const n = rowOf(ix, data.labels, Date.now());
  data.rows[data.rows.indexOf(r)] = n;
  data.byId.set(ix.id, n);
  if (ui) draw();
}

function drop(id) {
  const r = data?.byId.get(id);
  if (!r) return;
  data.rows.splice(data.rows.indexOf(r), 1);
  data.byId.delete(id);
}

/**
 * The indexer `ix` (GET /indexers/{id}) as PUT /indexers/{id} takes it, every value as it is:
 * secrets left out (null keeps them), the rest as shown. Exported for tools/gui/flows_test.py,
 * which proves it sends every property IndexerInput has and that a round trip changes nothing.
 */
export function inputOf(ix) {
  const own = ix.kind === "definition" || ix.kind === "native";
  const t = ix.torrent;
  return {
    name: ix.name, kind: ix.kind, definition: ix.definition, baseUrl: ix.baseUrl,
    settings: own ? ix.settings.map(s => ({name: s.name, value: s.secret ? null : s.value})) : null,
    generic: ix.generic && {apiPath: ix.generic.apiPath, additionalParameters: ix.generic.additionalParameters},
    requestTimeoutSeconds: ix.requestTimeoutSeconds, tags: ix.tags, syncProfileId: ix.syncProfileId,
    enable: ix.enable, priority: ix.priority,
    torrent: t && {minimumSeeders: t.minimumSeeders, seedRatio: t.seedRatio, seedTimeMinutes: t.seedTimeMinutes,
      packSeedTimeMinutes: t.packSeedTimeMinutes, preferMagnetUrl: t.preferMagnetUrl},
    queryLimit: ix.queryLimit, grabLimit: ix.grabLimit, limitsUnit: ix.limitsUnit, redirect: ix.redirect,
  };
}

const failed = r => r.ix.status.lastFailure ? Date.parse(r.ix.status.lastFailure) : -Infinity;
const ORDER = {
  name: (a, b) => collate(a.ix.name, b.ix.name),
  status: (a, b) => RANK[a.status] - RANK[b.status],
  protocol: (a, b) => collate(protocol(a.ix), protocol(b.ix)),
  priority: (a, b) => a.ix.priority - b.ix.priority,
  tags: (a, b) => collate(a.tagLabels.join(" ") || "￿", b.tagLabels.join(" ") || "￿"),
  failure: (a, b) => failed(b) - failed(a), // the latest first
};

// ---- the URL -----------------------------------------------------------------------------------

function parse(params, query) {
  const sort = query.get("sort") || "name";
  const page = Number.parseInt(query.get("page") || "1", 10);
  const id = params[0] === undefined ? null : Number(params[0]);
  return {
    id: Number.isInteger(id) && id >= 0 ? id : params[0] === undefined ? null : NaN,
    q: query.get("q") || "",
    status: Object.hasOwn(FILTERS, query.get("status")) ? query.get("status") : "all",
    tag: /^\d+$/.test(query.get("tag") || "") ? Number(query.get("tag")) : null,
    sort: SORTS.has(sort.replace(/^-/, "")) ? sort : "name",
    page: page >= 1 ? page : 1,
  };
}

function href(s) {
  const q = new URLSearchParams();
  if (s.q) q.set("q", s.q);
  if (s.status !== "all") q.set("status", s.status);
  if (s.tag !== null) q.set("tag", String(s.tag));
  if (s.sort !== "name") q.set("sort", s.sort);
  if (s.page > 1) q.set("page", String(s.page));
  const qs = q.toString();
  return `#/indexers${s.id === null ? "" : `/${s.id}`}${qs ? `?${qs}` : ""}`;
}

// A change of filter or sort: the URL replaced, the list drawn again at its first page.
function refine(change) {
  want = {...want, page: 1, ...change};
  history.replaceState(history.state, "", href(want));
  draw();
}

// ---- the screen ----------------------------------------------------------------------------------

function load(signal) {
  const opt = (op, path) => has(op) ? api(path, {signal}) : Promise.resolve([]);
  return Promise.all([api("indexers", {signal}), opt("GET /tags", "tags"), opt("GET /syncprofiles", "syncprofiles")]);
}

export async function render({el, params, query, signal}) {
  want = parse(params, query);
  ui = null;
  mount();
  const [indexers, tags, profiles] = await pending(el, load(signal), () => skeleton());
  data = prepare(indexers, tags, profiles, data);
  build(el, signal);
  poll(signal);
  // A link to one indexer opens the page it is on (the page asked for, if it is there).
  if (want.id !== null) {
    const at = visible().shown.findIndex(r => r.ix.id === want.id);
    if (at >= 0 && Math.floor(at / PAGE) + 1 !== want.page) {
      want = {...want, page: Math.floor(at / PAGE) + 1};
      history.replaceState(history.state, "", href(want));
    }
  }
  draw();
}

export function update({params, query}) {
  if (!ui || !data) return false;
  const before = want;
  want = parse(params, query);
  draw(before.id !== want.id ? before.id : undefined);
  return true;
}

// The list read again every 30 s while the tab shows, and at once when it shows again after that.
// Failures are the shell's to show (dredgr not answering: its strip); the next round tries again.
function poll(signal) {
  let timer = 0;
  const run = async () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible") {
      try {
        const [indexers, tags, profiles] = await load(signal);
        if (signal.aborted || !ui) return;
        data = prepare(indexers, tags, profiles, data);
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

// The skeleton: the toolbar and a table of the final layout, without data (no shift when it comes).
function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "ix", "aria-busy": "true"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"}, h("div", {class: "filter-box skeleton-box"}), h("div", {class: "segmented skeleton-box seg-skeleton"})),
      table(Array.from({length: 8}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[2]}, bar())), h("td", {class: "c-actions"}))), null)));
}

function table(body, heads) {
  return h("table", {class: "table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[2]})), h("col", {class: "c-actions"})),
    h("thead", null, h("tr", null, heads || COLUMNS.map(c => h("th", {scope: "col", class: c[2]}, c[1])),
      h("th", {scope: "col", class: "c-actions"}, h("span", {class: "visually-hidden"}, "Actions")))),
    h("tbody", null, body));
}

function build(el, signal) {
  const filter = h("input", {type: "search", id: "ix-filter", class: "input", placeholder: "Filter", "aria-label": "Filter indexers",
    "aria-keyshortcuts": "/", autocomplete: "off", spellcheck: "false", value: want.q});
  // The keystroke paints first, the list right after (500 rows at 4x CPU took 120 ms in the same
  // task, over the 100 ms budget; U-8); keystrokes typed meanwhile are taken together.
  let typed = false;
  filter.addEventListener("input", () => {
    if (typed) return;
    typed = true;
    requestAnimationFrame(() => setTimeout(() => {
      typed = false;
      if (ui?.filter === filter) refine({q: filter.value.trim()});
    }, 0));
  });
  const statusButtons = Object.entries(FILTERS).map(([k, label]) => {
    const b = h("button", {type: "button", class: "segment", "data-status": k}, h("span", null, label), h("span", {class: "seg-count"}));
    b.addEventListener("click", () => refine({status: k}));
    return b;
  });
  const tagSelect = h("select", {id: "ix-tag", class: "input select", "aria-label": "Tag"});
  tagSelect.addEventListener("change", () => refine({tag: tagSelect.value === "" ? null : Number(tagSelect.value)}));
  const heads = COLUMNS.map(([key, label, cls]) => {
    const b = h("button", {type: "button", class: "sort", title: key === "priority" ? "1 is the apps' first choice, 50 the last" : null},
      h("span", null, label), icon("sort", "sort-icon"));
    b.addEventListener("click", () => refine({sort: want.sort === key ? `-${key}` : key}));
    return h("th", {scope: "col", class: cls, "data-key": key}, b);
  });
  const tbody = h("tbody");
  const tbl = table([], heads);
  tbl.querySelector("tbody").replaceWith(tbody);
  const countLine = h("p", {class: "ix-count muted", "aria-live": "polite"});
  const pager = h("nav", {class: "pager", "aria-label": "Pages"});
  const none = h("div", {class: "ix-none", hidden: true});
  const detail = h("aside", {class: "ix-detail", id: "ix-detail", "aria-labelledby": "ix-detail-title", hidden: true});
  const root = h("div", {class: "ix"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"},
        h("div", {class: "filter-box"}, filter, h("kbd", {class: "key-hint", "aria-hidden": "true"}, "/")),
        h("div", {class: "segmented", role: "group", "aria-label": "Status"}, statusButtons),
        data.tags.length ? tagSelect : null,
        countLine),
      tbl, none, pager),
    detail);
  const menu = rowMenu();
  root.append(menu.el);
  el.replaceChildren(root);
  ui = {root, filter, statusButtons, tagSelect, heads, tbody, countLine, pager, none, detail, menu, panel: null};

  // A row's whole width selects it (its name is the link, for the keyboard and for new tabs); its
  // last cell holds the button of its menu.
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    const more = e.target.closest("[data-part=menu]");
    if (more) {
      e.preventDefault(); // its popovertarget only keeps a press on it from closing the menu first
      return menu.open(more, Number(tr.dataset.id));
    }
    if (!tr || e.target.closest("a, button, input, select") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target;
    const typing = t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
    if (document.querySelector("dialog[open], :popover-open")) return;
    if (e.key === "/" && !typing) {
      e.preventDefault();
      filter.focus();
      filter.select();
    } else if (e.key === "Escape" && want.id !== null && !(typing && t === filter && filter.value)) {
      e.preventDefault();
      location.hash = href({...want, id: null});
    }
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => {
    document.removeEventListener("keydown", onKey);
    if (ui?.root === root) ui = null;
  });
}

// ---- a row's menu: one popover for every row, put beside the button that opened it ------------------
// Each row's button names it as its popovertarget, so a press on a button does not close it first
// (light dismiss spares its invokers); the click is handled here: open, toggle, or move to its row.

function rowMenu() {
  const el = h("div", {class: "menu", id: "ix-menu", role: "menu", popover: "auto", "aria-label": "Indexer actions"});
  let id = null; // the indexer it is open for
  const button = () => ui?.tbody.querySelector(`tr[data-id="${id}"] [data-part=menu]`);
  const items = () => [...el.querySelectorAll("[role=menuitem]")];
  const close = () => { if (el.matches(":popover-open")) el.hidePopover(); };
  const onScroll = () => close(); // it would stay where the button was
  el.addEventListener("toggle", e => {
    if (e.newState === "open") return;
    const b = button();
    b?.setAttribute("aria-expanded", "false");
    removeEventListener("scroll", onScroll, true);
    removeEventListener("resize", onScroll);
    // Closed with Escape, a click elsewhere or an action: focus back on its button, unless the
    // action took it somewhere (a dialog) or the click went to another control.
    const a = document.activeElement;
    if (!a || a === document.body || el.contains(a)) b?.focus({preventScroll: true});
  });
  el.addEventListener("keydown", e => {
    const all = items();
    const at = all.indexOf(document.activeElement);
    const to = {ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1}[e.key];
    if (to !== undefined) {
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    } else if (e.key === "Tab") {
      e.preventDefault();
      close();
    }
  });
  function item(label, run, off, why, cls) {
    const b = h("button", {type: "button", role: "menuitem", tabindex: "-1", class: `menu-item${cls ? " " + cls : ""}`,
      "aria-disabled": off ? "true" : null, title: off && why ? why : null}, label);
    b.addEventListener("click", () => {
      if (off) return;
      const back = button();
      close();
      run(back);
    });
    return b;
  }
  return {
    el,
    open(anchor, which) {
      const r = data.byId.get(which);
      if (!r) return;
      const was = el.matches(":popover-open") ? id : null;
      if (was === which) return close(); // its own button again
      button()?.setAttribute("aria-expanded", "false");
      id = which;
      const ix = r.ix;
      const file = ix.source === "file";
      const why = file ? "Listed in the config file: change it there." : busy.has(which) ? "A change is being saved." : "";
      fill(el,
        item(testing.has(which) ? "Testing…" : "Test", () => runTest(which), testing.has(which), "A test runs."),
        item(ix.enable ? "Disable" : "Enable", () => setEnable(which, !ix.enable), !!why, why),
        h("div", {role: "separator", class: "menu-sep"}),
        item("Delete…", back => confirmDelete(which, back), !!why, why, "danger"),
        file ? h("p", {class: "menu-note"}, "Listed in the config file: change it there.") : null);
      if (was === null) el.showPopover();
      anchor.setAttribute("aria-expanded", "true");
      // Below the button, its right edges level; above it when the window's end is too near.
      const b = anchor.getBoundingClientRect();
      const m = el.getBoundingClientRect();
      const top = b.bottom + 4 + m.height > innerHeight - 8 ? Math.max(8, b.top - 4 - m.height) : b.bottom + 4;
      el.style.top = `${Math.round(top)}px`;
      el.style.left = `${Math.round(Math.max(8, Math.min(b.right - m.width, innerWidth - 8 - m.width)))}px`;
      addEventListener("scroll", onScroll, {capture: true, passive: true});
      addEventListener("resize", onScroll, {passive: true});
      items()[0].focus();
    },
    get id() { return el.matches(":popover-open") ? id : null; },
  };
}

function visible() {
  const q = want.q.toLocaleLowerCase();
  const rows = data.rows.filter(r => (!q || r.text.includes(q)) && (want.tag === null || r.ix.tags.includes(want.tag)));
  const counts = {all: rows.length, failing: 0, ok: 0, disabled: 0};
  for (const r of rows) counts[r.status === "backoff" ? "failing" : r.status]++;
  const shown = rows.filter(r => want.status === "all" || want.status === (r.status === "backoff" ? "failing" : r.status));
  const [key, desc] = want.sort.startsWith("-") ? [want.sort.slice(1), -1] : [want.sort, 1];
  shown.sort((a, b) => desc * ORDER[key](a, b) || collate(a.ix.name, b.ix.name) || a.ix.id - b.ix.id);
  return {shown, counts};
}

// `closed`: the id whose detail was open before this change, when the selection changed.
function draw(closed) {
  const {filter, statusButtons, tagSelect, heads, tbody, countLine, pager, none} = ui;
  if (document.activeElement !== filter && filter.value !== want.q) filter.value = want.q;
  const {shown, counts} = visible();
  for (const b of statusButtons) {
    b.setAttribute("aria-pressed", String(b.dataset.status === want.status));
    fill(b.lastChild, count(counts[b.dataset.status]));
    b.classList.toggle("alert", b.dataset.status === "failing" && counts.failing > 0);
  }
  fill(tagSelect, h("option", {value: ""}, "All tags"),
    data.tags.map(t => h("option", {value: String(t.id), selected: t.id === want.tag}, t.label)));
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), "descending"] : [want.sort, "ascending"];
  for (const th of heads) {
    const on = th.dataset.key === key;
    if (on) th.setAttribute("aria-sort", dir);
    else th.removeAttribute("aria-sort");
    th.querySelector(".sort-icon").replaceWith(icon(on ? (dir === "ascending" ? "up" : "down") : "sort", "sort-icon"));
  }

  const pages = Math.max(1, Math.ceil(shown.length / PAGE));
  const page = Math.min(want.page, pages);
  const first = (page - 1) * PAGE;
  const slice = shown.slice(first, first + PAGE);
  const total = data.rows.length;
  // The count says something the "All" segment does not only while a filter narrows the list.
  fill(countLine, shown.length === total ? "" : `${count(shown.length)} of ${plural(total, "indexer")}`);
  // A redraw (a poll, a change saved) keeps the focus on the same control of the same row.
  const f = document.activeElement;
  const keep = tbody.contains(f) ? [f.closest("tr")?.dataset.id, f.dataset.part] : null;
  fill(tbody, slice.map(row));
  if (keep) tbody.querySelector(`tr[data-id="${keep[0]}"] [data-part="${keep[1]}"]`)?.focus({preventScroll: true});
  ui.root.querySelector(".toolbar").hidden = total === 0;
  ui.root.querySelector(".table").hidden = total === 0;
  none.hidden = slice.length !== 0;
  if (!slice.length) {
    fill(none, total === 0
      ? [h("h2", null, "No indexers yet"), h("p", {class: "muted"}, "Indexers added through the API or the config file show here.")]
      : [h("p", null, want.q ? ["No indexer matches “", h("bdi", null, want.q), "”", want.status !== "all" || want.tag !== null ? " with these filters." : "."]
        : "No indexer matches these filters."), clearButton()]);
  }
  pager.hidden = pages === 1;
  if (pages > 1) {
    const link = (p, text, rel) => p >= 1 && p <= pages
      ? h("a", {class: "btn", href: href({...want, page: p}), rel}, text)
      : h("span", {class: "btn", "aria-disabled": "true"}, text);
    fill(pager, link(page - 1, "Previous", "prev"),
      h("span", {class: "muted"}, `${count(first + 1)}–${count(first + slice.length)} of ${count(shown.length)}`),
      link(page + 1, "Next", "next"));
  }
  drawDetail(closed);
}

function clearButton() {
  const b = h("button", {type: "button", class: "btn"}, "Clear filters");
  b.addEventListener("click", () => {
    refine({q: "", status: "all", tag: null});
    ui.filter.focus();
  });
  return b;
}

// A length of time, short: "45 s", "12 min", "3 h", "2 d".
function span(ms) {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.round(s / 60)} min` : s < 172800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86400)} d`;
}
const absFmt = new Intl.DateTimeFormat("en", {dateStyle: "medium", timeStyle: "medium"});
const abs = iso => absFmt.format(new Date(iso));

function statusCell(r) {
  const doing = testing.has(r.ix.id) ? "test" : busy.get(r.ix.id);
  if (BUSY[doing]) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, BUSY[doing]));
  const s = STATUS[r.status];
  const st = r.ix.status;
  const more = (iso, text) => h("time", {class: "muted status-more", datetime: iso, title: abs(iso)}, ` · ${text}`);
  return h("span", {class: `status ${s.cls}`}, icon(s.icon), h("span", null, s.label),
    r.status === "backoff" ? more(st.disabledUntil, `${span(Date.parse(st.disabledUntil) - Date.now())} left`)
      : r.status === "failing" ? more(st.failingSince, `for ${span(Date.now() - Date.parse(st.failingSince))}`) : null);
}

function row(r) {
  const ix = r.ix;
  const st = ix.status;
  const selected = ix.id === want.id;
  return h("tr", {"data-id": String(ix.id), class: [selected ? "selected" : "", ix.enable ? "" : "is-off"].join(" ").trim() || null},
    h("td", {class: "c-name"}, h("a", {href: href({...want, id: ix.id}), class: "row-link", dir: "auto", title: ix.name,
      "aria-current": selected ? "true" : null, "data-part": "link"}, ix.name)),
    h("td", {class: "c-status"}, statusCell(r)),
    h("td", {class: "c-kind"}, protocol(ix)),
    h("td", {class: "c-priority num"}, count(ix.priority)),
    h("td", {class: "c-tags"}, r.tagLabels.length ? r.tagLabels.map(t => h("span", {class: "tag"}, t)) : null),
    h("td", {class: "c-failure", title: st.lastFailureReason || null}, st.lastFailure
      ? [when(st.lastFailure), h("span", {class: "muted"}, " · ", h("bdi", null, st.lastFailureReason || ""))] : h("span", {class: "muted"}, "—")),
    h("td", {class: "c-actions"}, h("button", {type: "button", class: "btn icon-btn row-menu", "data-part": "menu", "aria-haspopup": "menu",
      popovertarget: "ix-menu", "aria-expanded": String(ui.menu.id === ix.id), "aria-label": `Actions for ${ix.name}`}, icon("more"))));
}

// ---- the detail panel: how it is doing, what to do with it, its feed, what it is ------------------
// (its settings: screen 4's form). Built once for the indexer selected; a redraw (a poll, a change)
// refreshes its parts in place, so the focus and a priority being typed stay.

function drawDetail(closed) {
  const selectionChanged = closed !== undefined;
  const {detail, root} = ui;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    ui.panel = null;
    // Focus back on the row it came from (or the first, when that row is not on this page).
    if (selectionChanged) (ui.tbody.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.tbody.querySelector(".row-link"))?.focus();
    return;
  }
  const r = data.byId.get(want.id);
  const close = () => h("a", {class: "btn icon-btn detail-close", href: href({...want, id: null}), "aria-label": "Close the details"}, icon("close"));
  const back = () => h("a", {class: "back-link", href: href({...want, id: null})}, icon("back"), h("span", null, "All indexers"));
  if (!r) {
    ui.panel = null;
    fill(detail, back(), h("div", {class: "detail-head"}, h("h2", {id: "ix-detail-title", tabindex: "-1"}, "Not found"), close()),
      h("p", {class: "detail-body"}, `No indexer has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== r.ix.id) {
      ui.panel = panel(r.ix.id);
      fill(detail, back(), h("div", {class: "detail-head"}, ui.panel.title, close()), ui.panel.body);
    }
    refreshPanel(r);
  }
  if (selectionChanged) detail.querySelector("h2").focus({preventScroll: true});
}

function panel(id) {
  const title = h("h2", {id: "ix-detail-title", tabindex: "-1", dir: "auto"});
  const toggle = h("button", {type: "button", role: "switch", id: "ix-enable", class: "switch"},
    h("span", {class: "switch-track", "aria-hidden": "true"}, h("span", {class: "switch-thumb"})), h("span", null, "Enabled"));
  toggle.addEventListener("click", () => {
    const ix = data.byId.get(id)?.ix;
    if (ix && toggle.getAttribute("aria-disabled") !== "true") setEnable(id, !ix.enable);
  });
  const test = h("button", {type: "button", class: "btn", id: "ix-test"});
  test.addEventListener("click", () => { if (!testing.has(id)) runTest(id); });
  const fileNote = h("p", {class: "muted"}, "Listed in the config file: change it there.");
  const result = h("p", {class: "test-result", "aria-live": "polite"});
  const status = h("div");
  const prio = h("input", {type: "number", id: "ix-priority", class: "input prio-input", min: "1", max: "50", step: "1",
    inputmode: "numeric", "aria-describedby": "ix-priority-hint ix-priority-error"});
  const prioError = h("p", {id: "ix-priority-error", class: "field-error"});
  // Saving, then saved: in a slot of fixed size beside the field (nothing moves).
  const saved = h("span", {class: "prio-state", role: "status"});
  prio.addEventListener("change", () => savePriority(id, prio, prioError));
  prio.addEventListener("keydown", e => {
    if (e.key === "Enter") prio.dispatchEvent(new Event("change")); // saved without leaving the field
  });
  const facts = h("dl", {class: "facts"});
  const del = h("button", {type: "button", class: "btn danger-outline", id: "ix-delete"}, icon("trash"), h("span", null, "Delete indexer"));
  del.addEventListener("click", () => confirmDelete(id, del));
  const deleteZone = h("div", {class: "delete-zone"}, del);

  const feed = new URL(`${id}/api`, document.baseURI).href;
  const feedInput = h("input", {id: "ix-feed", class: "input mono", readonly: true, value: feed});
  feedInput.addEventListener("focus", () => feedInput.select());
  let copy = null;
  if (navigator.clipboard && window.isSecureContext) {
    copy = h("button", {type: "button", class: "btn icon-btn", "aria-label": "Copy the feed URL", title: "Copy"}, icon("copy"));
    copy.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(feed);
        copy.setAttribute("aria-label", "Copied");
        copy.title = "Copied";
      } catch (e) {
        feedInput.focus();
      }
    });
  }
  const feedLabel = h("label", {for: "ix-feed", class: "label"});
  const body = h("div", {class: "detail-body"},
    h("div", {class: "detail-actions"}, toggle, result, test),
    fileNote, status,
    h("div", {class: "prio-field"},
      h("label", {for: "ix-priority", class: "label"}, "Priority"),
      h("div", {class: "prio-row"}, prio, saved, h("span", {id: "ix-priority-hint", class: "muted"}, "1 = the apps' first choice, 50 = last.")),
      prioError),
    h("div", {class: "feed"}, feedLabel, h("div", {class: "input-row"}, feedInput, copy)),
    facts, deleteZone);
  return {id, title, body, toggle, test, fileNote, result, status, prio, prioError, saved, facts, feedLabel, deleteZone, del};
}

function refreshPanel(r) {
  const p = ui.panel;
  const ix = r.ix;
  const file = ix.source === "file";
  const doing = busy.get(ix.id);
  fill(p.title, ix.name);
  p.toggle.setAttribute("aria-checked", String(ix.enable || doing === "enable"));
  p.toggle.setAttribute("aria-disabled", String(file || !!doing));
  p.toggle.toggleAttribute("aria-busy", doing === "enable" || doing === "disable");
  p.toggle.title = file ? "Listed in the config file: change it there." : doing === "enable" ? "Enabling: dredgr tests it first." : "";
  const t = testing.has(ix.id);
  fill(p.test, t ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon("test"), h("span", null, t ? "Testing…" : "Test"));
  p.test.setAttribute("aria-disabled", String(t));
  p.fileNote.hidden = !file;
  p.deleteZone.hidden = file;
  p.prio.readOnly = file;
  p.prio.toggleAttribute("aria-busy", doing === "priority");
  if (doing === "priority") fill(p.saved, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", {class: "visually-hidden"}, "Saving"));
  if (document.activeElement !== p.prio && !p.prio.hasAttribute("aria-invalid")) p.prio.value = String(ix.priority);
  fill(p.result, testLine(ix.id));
  fill(p.status, statusBox(r));
  fill(p.feedLabel, `${ix.kind === "newznab" ? "Newznab" : "Torznab"} feed for the apps`);
  fill(p.facts, facts(r));
}

// What the last test this page ran found, on one line beside the button (it moves nothing); why it
// failed is the status's reason below, which the test also set.
function testLine(id) {
  const t = tests.get(id);
  if (!t) return null;
  const at = new Date(t.at);
  const [cls, ic, text, more] = t.ok ? ["ok", "ok", `Passed: ${plural(t.releases, "release")}`, ""]
    : t.refused ? ["danger", "error", "Not enabled: test failed", t.reason]
    : t.captcha ? ["warn", "warning", "Captcha waiting", "The site's login asks for a captcha; dredgr cannot log in until it is answered."]
    : ["danger", "error", "Test failed", t.reason || ""];
  return h("span", {class: `status ${cls}`, title: [`Tested ${absFmt.format(at)}`, more].filter(Boolean).join(". ")}, icon(ic), h("span", null, text),
    more ? h("span", {class: "visually-hidden"}, `: ${more}`) : null);
}

const none = text => h("span", {class: "muted"}, text);
const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));

// The status in a box of fixed height, so a test, an enable or a poll that changes it moves nothing
// below (CLS 0): its word and how long; why (the cause first: what the user acts on; two lines, the
// whole text as tooltip and for screen readers); since and until when, on one line.
function statusBox(r) {
  const ix = r.ix;
  const st = ix.status;
  const s = STATUS[r.status];
  const failingNow = r.status === "backoff" || r.status === "failing";
  const reason = st.lastFailureReason || "No reason given.";
  const head = r.status === "backoff" ? `${span(Date.parse(st.disabledUntil) - Date.now())} left`
    : r.status === "failing" ? `for ${span(Date.now() - Date.parse(st.failingSince))}` : "";
  const why = failingNow ? h("p", {class: "reason", dir: "auto", title: reason}, reason)
    : !ix.enable ? h("p", {class: "reason quiet"}, "The apps keep it but do not search it.")
    : st.lastFailure ? h("p", {class: "reason quiet", title: reason}, "Last failed ", when(st.lastFailure), ": ", h("bdi", null, reason))
    : h("p", {class: "reason quiet"}, "No failure since dredgr started.");
  const times = r.status === "backoff" ? ["Until ", clock(st.disabledUntil), " · failing since ", clock(st.failingSince)]
    : r.status === "failing" ? ["Since ", clock(st.failingSince), st.lastFailure !== st.failingSince ? [" · last failed ", when(st.lastFailure)] : null]
    : !ix.enable && st.lastFailure ? ["Last failed ", when(st.lastFailure), "."] : null;
  const when_ = h("p", {class: "status-times muted"}, times);
  when_.title = when_.textContent; // cut short beside a list
  return h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label), head ? h("span", {class: "muted status-more"}, ` · ${head}`) : null),
    why, when_);
}

function facts(r) {
  const ix = r.ix;
  const limit = (n, what) => n == null ? null : `${count(n)} ${what}`;
  const limits = [limit(ix.queryLimit, "queries"), limit(ix.grabLimit, "grabs")].filter(Boolean);
  return [
    fact("Kind", [KIND[ix.kind] || ix.kind, ix.definition ? [" ", h("span", {class: "mono"}, ix.definition)] : null, ` (${protocol(ix).toLowerCase()})`]),
    fact("Site", path(ix.baseUrl)),
    fact("Tags", r.tagLabels.length ? h("span", {class: "tags"}, r.tagLabels.map(t => h("span", {class: "tag"}, t))) : none("None")),
    fact("Sync profile", data.profiles.get(ix.syncProfileId) ?? `#${ix.syncProfileId}`),
    fact("Limits", limits.length ? `${limits.join(", ")} per ${ix.limitsUnit}` : none("None")),
    fact("Timeout", ix.requestTimeoutSeconds == null ? none("Automatic") : `${count(ix.requestTimeoutSeconds)} s`),
    ix.supportsRedirect ? fact("Downloads", ix.redirect ? "Straight from the site" : "Through dredgr") : null,
    fact("Added", ix.source === "file" ? "In the config file: change it there" : "Through the API"),
  ];
}

// ---- the actions ------------------------------------------------------------------------------

// dredgr's own words for a failure: the detail (the note's title already says what failed; the
// problem's title is mostly the status's phrase, "Bad Request").
const describe = e => e.kind === "unreachable" ? "dredgr is not answering."
  : e.problem?.detail || e.problem?.title || String(e.message || e);
const nameOf = id => data?.byId.get(id)?.ix.name ?? `Indexer ${id}`;
const redraw = () => { if (ui) draw(); };

// The panel's control for `id` when its detail shows, else the row's menu button: where the focus
// goes back to after a note or a dialog.
function home(id, part) {
  return (ui?.panel?.id === id && ui.panel[part]) || ui?.tbody.querySelector(`tr[data-id="${id}"] [data-part=menu]`) || ui?.filter;
}

/**
 * Changes indexer `id` by `patch` ({enable: false}): shown at once, then sent whole over what dredgr
 * has now; rolled back on failure, `failed(e)` then says why. True when saved.
 */
async function change(id, patch, {what, force = false, failed}) {
  const r = data?.byId.get(id);
  if (!r || busy.has(id)) return false;
  const before = r.ix;
  busy.set(id, what);
  // Shown at once, except an enable: dredgr tests the site first and may refuse it, so until it
  // answers only the switch and the row say it is under way (nothing moves twice).
  if (what === "enable") redraw();
  else put({...before, ...patch});
  try {
    const now = await api(`indexers/${id}`);
    const saved = await api(`indexers/${id}`, {method: "PUT", body: {...inputOf(now), ...patch}, query: force ? {forceSave: "true"} : null});
    busy.delete(id);
    put(saved);
    return true;
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) {
      gone(id);
    } else {
      put(before);
      if (e.kind !== "unauthorized") failed(e);
    }
    return false;
  }
}

// Deleted by someone else meanwhile.
function gone(id) {
  const name = nameOf(id);
  drop(id);
  redraw();
  toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
}

async function setEnable(id, on, force = false) {
  const name = nameOf(id);
  const ok = await change(id, {enable: on}, {what: on ? "enable" : "disable", force, failed: e => {
    // A refused enable leaves no trace in dredgr (its test ran on a copy): kept beside Test.
    if (on && e.status === 400) tests.set(id, {ok: false, refused: true, reason: describe(e), at: new Date().toISOString()});
    redraw();
    toast(`${name} was not ${on ? "enabled" : "disabled"}`, {tone: "danger", detail: describe(e), back: () => home(id, "toggle"),
      // dredgr tests an indexer it enables and refuses it when the test fails (400): saved untested.
      action: on && !force && e.status === 400 ? {label: "Enable anyway", run: () => setEnable(id, true, true)} : null});
  }});
  if (ok && tests.get(id)?.refused) {
    tests.delete(id);
    redraw();
  }
  return ok;
}

async function savePriority(id, input, error) {
  const ix = data?.byId.get(id)?.ix;
  if (!ix || input.readOnly) return;
  const text = input.value.trim();
  const n = Number(text);
  const bad = !/^\d+$/.test(text) || n < 1 || n > 50 ? "A whole number from 1 to 50."
    : busy.has(id) && n !== ix.priority ? "Another change is being saved; try again in a moment." : "";
  if (bad) {
    input.setAttribute("aria-invalid", "true");
    fill(error, icon("error"), h("span", null, bad));
    return;
  }
  input.removeAttribute("aria-invalid");
  fill(error);
  if (n === ix.priority) return;
  // Untested: the priority is not the site's business, and a site failing now must not keep it.
  const slot = ui?.panel?.id === id ? ui.panel.saved : null;
  const ok = await change(id, {priority: n}, {what: "priority", force: true, failed: e => {
    input.value = String(data.byId.get(id)?.ix.priority ?? ""); // what dredgr still has; the note says why
    toast(`The priority of ${nameOf(id)} was not changed`, {tone: "danger", detail: describe(e), back: () => input});
  }});
  if (!slot?.isConnected) return;
  fill(slot, ok ? [icon("ok"), h("span", {class: "visually-hidden"}, "Saved")] : null);
  if (ok) setTimeout(() => { if (slot.querySelector(".icon")) fill(slot); }, 3000);
}

async function runTest(id) {
  if (!data?.byId.has(id) || testing.has(id)) return;
  const name = nameOf(id);
  testing.add(id);
  redraw();
  let found = null;
  let failure = null;
  try {
    found = await api(`indexers/${id}/test`, {method: "POST"});
    tests.set(id, {...found, at: new Date().toISOString()});
  } catch (e) {
    failure = e;
  }
  let now = null;
  if (found) {
    try { now = await api(`indexers/${id}`); } catch (e) { /* the next poll brings its status */ }
  }
  testing.delete(id);
  if (failure?.status === 404) return gone(id);
  if (now) put(now);
  else redraw();
  if (failure) {
    if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure)});
    return;
  }
  if (ui?.panel?.id === id) return; // its detail shows the result
  if (found.ok) toast(`${name} works: ${plural(found.releases, "release")}.`);
  else if (found.captcha) toast(`${name}: the site's login asks for a captcha`, {tone: "warn", detail: "dredgr cannot log in until it is answered."});
  else toast(`${name} failed its test`, {tone: "danger", detail: found.reason || "No reason given."});
}

// Asks first; `back` is where the focus returns when the answer is no.
function confirmDelete(id, back) {
  const name = nameOf(id);
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "ix-delete-title", "aria-describedby": "ix-delete-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "ix-delete-title"}, "Delete ", h("bdi", null, name), "?"),
      h("p", {id: "ix-delete-what", class: "muted"}, "Its feed stops answering and dredgr removes it from the apps. This cannot be undone."),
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
    await api(`indexers/${id}`, {method: "DELETE"});
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) return gone(id);
    redraw();
    if (e.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(e), back: () => home(id, "del")});
    return;
  }
  busy.delete(id);
  // The focus goes to the row that takes its place (the next, or the one before at the end).
  const shown = ui ? visible().shown : [];
  const at = shown.findIndex(r => r.ix.id === id);
  const next = shown[at + 1] || shown[at - 1];
  drop(id);
  tests.delete(id);
  toast(`Deleted ${name}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {...want, id: null};
    history.replaceState(history.state, "", href(want));
  }
  draw();
  (next && ui.tbody.querySelector(`tr[data-id="${next.ix.id}"] .row-link`) || ui.filter).focus();
}
