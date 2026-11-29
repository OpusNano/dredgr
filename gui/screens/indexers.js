// Indexers (docs/GUI.md screen 2; G2a, U-8): every indexer and how it is doing, the daily page.
// GET /indexers holds everything the list and the detail show; /tags and /syncprofiles give names
// to the ids. The API has no paging, so the list is paged here (500 indexers are about 330 KB of
// JSON): never more than a page in the DOM. 50 rows: a sort over 500 indexers redrawing 100 rows
// took 88 to 104 ms to the next paint at 4x CPU (budget 100), 50 rows 56 ms (U-8). U-9's and U-10's
// columns took the 50 to a median of 96 ms; a sort now draws the window's rows first (U-11, draw()).
//
// The URL holds the state: #/indexers/{id}?q=text&status=failing&tag=3&sort=-priority&page=2.
// Typing, the status, the tag and the sort replace the URL (no history entry each); a page and a
// selection are links (Back goes back). Either way update() redraws from the data already read.
//
// Actions (G2b, U-9), from a row's menu or the detail: enable or disable, test, priority, delete.
// A change sends only the value it changes (PATCH, D-370: dredgr keeps the rest as it has them),
// shows at once and is rolled back with dredgr's problem when it fails. dredgr
// tests an indexer it enables (a failed test refuses it: "Enable anyway" saves it untested); a
// priority is saved untested (it is not the site's business). The list is read again every 30 s
// while the tab shows; a row with a change under way keeps what this page sent.
//
// Bulk actions (G2c, U-10): rows are ticked by their checkbox (a shift-click ticks the range from
// the last one, `x` the row holding the focus, the header's box the page, the bar every match);
// only rows the filters show stay ticked, so an action never reaches a row out of sight. The bar
// at the window's bottom is here; what its actions do (dialogs, the runs, their reports) is in
// indexers-bulk.js, loaded with the first tick. The detail also names how far the indexer's
// definition is verified (GET /definitions, read when a detail first needs it: about 0.9 MB).
// A captcha waiting (G4e, U-21): "Answer the captcha" in the status, the dialog in captcha.js.

import {api, ApiError} from "../api.js";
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
const CAPTCHA = {cls: "warn", icon: "warning", label: "Captcha waiting"};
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
const captchas = new Map(); // id -> the captcha waiting (null: none)
const asked = new Map(); // id -> the failure its captcha was asked for
const BUSY = {enable: "Enabling…", delete: "Deleting…", test: "Testing…"};
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

const picked = new Set(); // ids ticked for a bulk action
let anchor = null; // the row ticked last: a shift-click ticks the range from it
let bulk = null; // indexers-bulk.js once loaded (a promise of it)
let bulkIn = false; // it and its styles are in: the bar may show (never unstyled)
const loadBulk = () => bulk ||= import("./indexers-bulk.js").then(m => {
  bulkIn = true;
  ui?.bar.show();
  return m;
}, e => { bulk = null; throw e; }); // not read (dredgr down): the next tick asks again
let run = null; // the bulk action under way: {label, done, total, stop}
let levels = null; // definition id -> its verification (GET /definitions), once read
let words = null; // levels.js, read with them (not on the first load: only a detail shows a level)
let levelsAsked = null; // the read under way
let levelsRetry = 0; // after a failed read: when the next detail may ask again

let data = null; // {rows, byId, labels: Map, tags: [{id, label}], allTags, profiles: Map, at}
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
    allTags: tags.toSorted((a, b) => collate(a.label, b.label)),
    profiles: new Map(profiles.map(p => [p.id, p.name])),
  };
}

// One indexer as dredgr now has it, in place of the row's (a change saved, rolled back, a test).
function put(ix) {
  if (set(ix) && ui) draw();
}

// put() without the redraw (several rows at once): whether the row was there.
function set(ix) {
  const r = data?.byId.get(ix.id);
  if (!r) return false;
  const n = rowOf(ix, data.labels, Date.now());
  data.rows[data.rows.indexOf(r)] = n;
  data.byId.set(ix.id, n);
  return true;
}

function drop(id) {
  const r = data?.byId.get(id);
  if (!r) return;
  data.rows.splice(data.rows.indexOf(r), 1);
  data.byId.delete(id);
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

// A change of filter or sort: the URL replaced, the list drawn again at its first page, the rows a
// window shows before the next paint.
function refine(change) {
  want = {...want, page: 1, ...change};
  history.replaceState(history.state, "", href(want));
  draw(undefined, true);
}

// ---- the screen ----------------------------------------------------------------------------------

function load(signal) {
  const opt = (op, path) => has(op) ? api(path, {signal}) : Promise.resolve([]);
  return Promise.all([api("indexers", {signal}), opt("GET /tags", "tags"), opt("GET /syncprofiles", "syncprofiles")]);
}

export async function render({el, params, query, signal}) {
  want = parse(params, query);
  ui = null;
  picked.clear(); // ticks belong to the visit: none waits for the next one
  anchor = null;
  mount();
  document.addEventListener("dredgr:captcha", learnt, {signal});
  // Saved for a captcha (indexer-form.js): one waits, its image on the way (captcha.js's USED).
  const cap = history.state?.captcha;
  if (cap != null) {
    captchas.set(cap, has("POST /indexers/{id}/captcha/answer") && {used: true});
    history.replaceState({...history.state, captcha: null}, "");
  }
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
      table(Array.from({length: 8}, () => h("tr", null, h("td", {class: "c-pick"}), COLUMNS.map(c => h("td", {class: c[2]}, bar())),
        h("td", {class: "c-actions"}))), null)));
}

function table(body, heads, pickAll) {
  return h("table", {class: "table"},
    h("colgroup", null, h("col", {class: "c-pick"}), COLUMNS.map(c => h("col", {class: c[2]})), h("col", {class: "c-actions"})),
    h("thead", null, h("tr", null, h("th", {scope: "col", class: "c-pick"}, pickAll || h("span", {class: "visually-hidden"}, "Select")),
      heads || COLUMNS.map(c => h("th", {scope: "col", class: c[2]}, c[1])),
      h("th", {scope: "col", class: "c-actions"}, h("span", {class: "visually-hidden"}, "Actions")))),
    h("tbody", null, body));
}

function build(el, signal) {
  const filter = h("input", {type: "search", id: "ix-filter", class: "input", placeholder: "Filter by name or tag", "aria-label": "Filter indexers",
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
  const pickAll = h("input", {type: "checkbox", class: "pick", id: "ix-pick-page", "aria-label": "Select the indexers on this page"});
  pickAll.addEventListener("click", () => {
    const ids = [...ui.tbody.querySelectorAll("tr[data-id]")].map(tr => Number(tr.dataset.id));
    const all = ids.length && ids.every(id => picked.has(id));
    for (const id of ids) all ? picked.delete(id) : picked.add(id);
    anchor = null;
    showPicks();
  });
  const tbody = h("tbody");
  const tbl = table([], heads, pickAll);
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
        countLine,
        has("POST /indexers") ? h("a", {class: "btn primary add-btn", href: "#/add", "aria-label": "Add indexer"},
          icon("plus"), h("span", {class: "add-words"}, "Add indexer")) : null),
      tbl, none, pager),
    detail);
  const menu = rowMenu();
  const bar = bulkBar();
  root.append(menu.el, bar.el);
  el.replaceChildren(root);
  ui = {root, filter, statusButtons, tagSelect, heads, tbody, countLine, pager, none, detail, menu, bar, pickAll, panel: null};

  // A row's whole width selects it (its name is the link, for the keyboard and for new tabs); its
  // last cell holds the button of its menu.
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    const more = e.target.closest("[data-part=menu]");
    if (more) {
      e.preventDefault(); // its popovertarget only keeps a press on it from closing the menu first
      return menu.open(more, Number(tr.dataset.id));
    }
    // The checkbox's whole cell ticks it (a larger target); shift ticks the range from the last.
    if (tr && e.target.closest(".c-pick")) {
      const id = Number(tr.dataset.id);
      const box = tr.querySelector("[data-part=pick]");
      return setPick(id, e.target === box ? box.checked : !picked.has(id), e.shiftKey);
    }
    if (!tr || e.target.closest("a, button, input, select") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target;
    const typing = t instanceof HTMLElement && (t.isContentEditable || /^(TEXTAREA|SELECT)$/.test(t.tagName)
      || t.tagName === "INPUT" && !/^(checkbox|radio|button|submit)$/.test(t.type));
    if (document.querySelector("dialog[open], :popover-open")) return;
    const tr = t instanceof Element && ui?.tbody.contains(t) ? t.closest("tr[data-id]") : null;
    if (e.key === "/" && !typing) {
      e.preventDefault();
      filter.focus();
      filter.select();
    } else if (e.key === "x" && tr && !typing) {
      e.preventDefault();
      setPick(Number(tr.dataset.id), !picked.has(Number(tr.dataset.id)), e.shiftKey);
    } else if (e.key === "Escape" && !(typing && t === filter && filter.value)) {
      // The detail first, then the ticks.
      if (want.id !== null) {
        e.preventDefault();
        location.hash = href({...want, id: null});
      } else if (picked.size && !run) {
        e.preventDefault();
        clearPicks();
      }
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
        // Reads, the state's change, the delete: each after a line.
        has("PATCH /indexers/{id}") ? item(file ? "Settings" : "Edit", () => { location.hash = `#/edit/${which}`; }) : null,
        item(testing.has(which) ? "Testing…" : "Test", () => runTest(which), testing.has(which), "A test runs."),
        has("GET /search") ? item("Search", () => { location.hash = `#/search?in=${which}`; }) : null,
        h("div", {role: "separator", class: "menu-sep"}),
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
  counts.backoff = rows.filter(r => r.status === "backoff").length;
  const shown = rows.filter(r => want.status === "all" || want.status === (r.status === "backoff" ? "failing" : r.status));
  const [key, desc] = want.sort.startsWith("-") ? [want.sort.slice(1), -1] : [want.sort, 1];
  shown.sort((a, b) => desc * ORDER[key](a, b) || collate(a.ix.name, b.ix.name) || a.ix.id - b.ix.id);
  return {shown, counts};
}

// `closed`: the id whose detail was open before this change, when the selection changed. `soon`
// (a filter or sort changed, the focus in the toolbar or a header): only the rows one window can
// show (rows are at least 36 px) before the next paint, the rest of the page right after it. A sort
// over 50 rows took 80 to 112 ms to the next paint at 4x CPU, by the machine's load (budget 100,
// U-11). Every other redraw draws the page whole: an action looks its row up at once.
let drawing = 0;

function draw(closed, soon = false) {
  const {filter, statusButtons, tagSelect, heads, tbody, countLine, pager, none} = ui;
  if (document.activeElement !== filter && filter.value !== want.q) filter.value = want.q;
  const {shown, counts} = visible();
  // Only what the filters show stays ticked: an action never reaches a row out of sight.
  if (picked.size) {
    const on = new Set(shown.map(r => r.ix.id));
    for (const id of picked) if (!on.has(id)) picked.delete(id);
  }
  ui.shown = shown;
  for (const b of statusButtons) {
    b.setAttribute("aria-pressed", String(b.dataset.status === want.status));
    fill(b.lastChild, count(counts[b.dataset.status]));
    b.classList.toggle("alert", b.dataset.status === "failing" && counts.failing > 0);
    b.classList.toggle("severe", b.dataset.status === "failing" && counts.backoff > 0);
  }
  // The tags' options and the headers' arrows only when they change (each redraw is on the clock of
  // the click that caused it, U-11).
  if (ui.tagsDrawn !== data.tags || ui.tagDrawn !== want.tag) {
    fill(tagSelect, h("option", {value: ""}, "All tags"),
      data.tags.map(t => h("option", {value: String(t.id), selected: t.id === want.tag}, t.label)));
    ui.tagsDrawn = data.tags;
    ui.tagDrawn = want.tag;
  }
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), "descending"] : [want.sort, "ascending"];
  for (const th of heads) {
    const on = th.dataset.key === key;
    const arrow = on ? (dir === "ascending" ? "up" : "down") : "sort";
    if (on) th.setAttribute("aria-sort", dir);
    else th.removeAttribute("aria-sort");
    if (th.dataset.arrow !== arrow) {
      th.querySelector(".sort-icon").replaceWith(icon(arrow, "sort-icon"));
      th.dataset.arrow = arrow;
    }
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
  const gen = ++drawing;
  const now = soon ? Math.max(10, Math.ceil(innerHeight / 36)) : slice.length;
  fill(tbody, slice.slice(0, now).map(row));
  if (now < slice.length) {
    requestAnimationFrame(() => setTimeout(() => {
      if (gen !== drawing || ui?.tbody !== tbody) return; // drawn again meanwhile, or left
      tbody.append(...slice.slice(now).map(row));
      showPicks();
    }, 0));
  }
  if (keep) tbody.querySelector(`tr[data-id="${keep[0]}"] [data-part="${keep[1]}"]`)?.focus({preventScroll: true});
  ui.root.querySelector(".toolbar").hidden = total === 0;
  ui.root.querySelector(".table").hidden = total === 0;
  none.hidden = slice.length !== 0;
  if (!slice.length) {
    fill(none, total === 0
      ? [h("h2", null, "No indexers yet"),
        h("p", {class: "muted"}, has("POST /import") ? "Bring them over from Prowlarr, or add them one by one."
          : "Indexers added through the API or the config file show here."),
        h("p", {class: "empty-actions"},
          has("POST /import") ? h("a", {class: "btn primary", href: "#/import"}, h("span", null, "Import from Prowlarr")) : null,
          has("POST /indexers") ? h("a", {class: has("POST /import") ? "btn" : "btn primary", href: "#/add"}, h("span", null, "Add indexer")) : null)]
      : [h("p", null, want.q ? ["No indexer matches “", h("bdi", null, want.q), "”", want.status !== "all" || want.tag !== null ? " with these filters." : "."]
        : "No indexer matches these filters."), clearButton()]);
  }
  showPicks();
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
  const st = r.ix.status;
  const cap = captchaWaits(r);
  const s = cap ? {...CAPTCHA, label: "Captcha"} : STATUS[r.status];
  const more = (iso, text) => h("time", {class: "muted status-more", datetime: iso, title: abs(iso)}, ` · ${text}`);
  return h("span", {class: `status ${s.cls}`}, icon(s.icon), h("span", null, s.label),
    r.status === "backoff" ? more(st.disabledUntil, `${span(Date.parse(st.disabledUntil) - Date.now())} left`)
      : r.status === "failing" && !cap ? more(st.failingSince, `for ${span(Date.now() - Date.parse(st.failingSince))}`) : null);
}

// A row is a clone of one built once, filled in: a sort or a page redraws 50 of them, and cloning
// takes about half the script time of building each element (U-11).
let rowShape = null;

function row(r) {
  const ix = r.ix;
  const st = ix.status;
  const selected = ix.id === want.id;
  const on = picked.has(ix.id);
  rowShape ||= h("tr", null,
    h("td", {class: "c-pick"}, h("input", {type: "checkbox", class: "pick", "data-part": "pick", "aria-keyshortcuts": "x"})),
    h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", "data-part": "link"})),
    h("td", {class: "c-status"}),
    h("td", {class: "c-kind"}),
    h("td", {class: "c-priority num"}),
    h("td", {class: "c-tags"}),
    h("td", {class: "c-failure"}),
    h("td", {class: "c-actions"}, h("button", {type: "button", class: "btn icon-btn row-menu", "data-part": "menu",
      "aria-haspopup": "menu", popovertarget: "ix-menu"}, icon("more"))));
  const tr = rowShape.cloneNode(true);
  const [pick, name, status, kind, priority, tags, failure, actions] = tr.children;
  tr.dataset.id = String(ix.id);
  const cls = [selected ? "selected" : "", on ? "picked" : "", ix.enable ? "" : "is-off"].join(" ").trim();
  if (cls) tr.className = cls;
  const box = pick.firstChild;
  box.checked = on;
  box.setAttribute("aria-label", `Select ${ix.name}`);
  const link = name.firstChild;
  link.href = href({...want, id: ix.id});
  link.title = ix.name;
  if (selected) link.setAttribute("aria-current", "true");
  link.textContent = ix.name;
  // Under the name where the failure column gives way.
  if (r.status === "failing" || r.status === "backoff") name.append(h("span", {class: "row-why muted", dir: "auto", title: st.lastFailureReason}, st.lastFailureReason));
  status.append(statusCell(r));
  kind.textContent = protocol(ix);
  priority.textContent = count(ix.priority);
  for (const t of r.tagLabels) tags.append(h("span", {class: "tag"}, t));
  if (st.lastFailureReason) failure.title = st.lastFailureReason;
  // The reason first (the status already says for how long); when, muted after it.
  failure.append(...(st.lastFailure
    ? [st.lastFailureReason ? h("bdi", null, st.lastFailureReason) : null, h("span", {class: "muted"}, st.lastFailureReason ? " · " : "", when(st.lastFailure))]
    : [h("span", {class: "muted"}, "—")]));
  const more = actions.firstChild;
  more.setAttribute("aria-expanded", String(ui.menu.id === ix.id));
  more.setAttribute("aria-label", `Actions for ${ix.name}`);
  return tr;
}

// ---- ticked rows and the bar of their actions ------------------------------------------------------

// Ticks `id` (or not); with `range`, every row the filters show from the last ticked one to it.
function setPick(id, on, range) {
  const shown = ui?.shown || [];
  const to = shown.findIndex(r => r.ix.id === id);
  const from = range && anchor !== null ? shown.findIndex(r => r.ix.id === anchor) : -1;
  const ids = from >= 0 && to >= 0 ? shown.slice(Math.min(from, to), Math.max(from, to) + 1).map(r => r.ix.id) : [id];
  for (const i of ids) on ? picked.add(i) : picked.delete(i);
  anchor = id;
  showPicks();
}

function clearPicks() {
  picked.clear();
  anchor = null;
  showPicks();
}

// The ticks on the rows in place (no redraw: a tick is one class and one box), the header's box,
// the bar.
function showPicks() {
  if (!ui) return;
  let all = true;
  let some = false;
  for (const tr of ui.tbody.querySelectorAll("tr[data-id]")) {
    const on = picked.has(Number(tr.dataset.id));
    tr.classList.toggle("picked", on);
    tr.querySelector("[data-part=pick]").checked = on;
    all &&= on;
    some ||= on;
  }
  const rows = ui.tbody.childElementCount;
  ui.pickAll.disabled = !rows;
  ui.pickAll.checked = rows > 0 && all;
  ui.pickAll.indeterminate = some && !all;
  ui.pickAll.setAttribute("aria-label", rows > 0 && all ? "Clear the ticks on this page" : "Select the indexers on this page");
  ui.bar.show();
  if (picked.size) loadBulk().catch(() => {});
}

// At the window's bottom while rows are ticked (fixed: nothing in the list moves): how many, the
// whole match, the actions; during a run its progress and Stop.
function bulkBar() {
  const label = h("p", {class: "bulk-count", role: "status"});
  const all = h("button", {type: "button", class: "btn link-btn", id: "ix-pick-all"});
  all.addEventListener("click", () => {
    if (run) return;
    for (const r of ui.shown) picked.add(r.ix.id);
    showPicks();
  });
  const PATCH = "PATCH /indexers";
  const ACTIONS = [
    ["enable", "Enable", PATCH], ["disable", "Disable", PATCH], ["test", "Test", "POST /indexers/test"],
    ["priority", "Priority…", PATCH], ["tags", "Tags…", PATCH], ["delete", "Delete…", "DELETE /indexers"],
  ];
  const buttons = ACTIONS.filter(a => has(a[2])).map(([key, text]) => {
    const b = h("button", {type: "button", class: `btn bulk-btn${key === "delete" ? " danger-outline" : ""}`, "data-bulk": key}, text);
    b.addEventListener("click", async () => {
      if (run || !picked.size) return;
      const mod = await loadBulk();
      mod.start(key, [...picked], b);
    });
    return b;
  });
  const clear = h("button", {type: "button", class: "btn icon-btn bulk-clear", "aria-label": "Clear the ticks", title: "Clear (Esc)"}, icon("close"));
  clear.addEventListener("click", () => {
    if (run) run.stop = true;
    else {
      clearPicks();
      ui.filter.focus();
    }
  });
  const el = h("section", {class: "bulk", "aria-label": "Ticked indexers", hidden: true},
    h("div", {class: "bulk-what"}, clear, label), h("div", {class: "bulk-actions"}, buttons), all);
  return {
    el,
    show() {
      el.hidden = picked.size === 0 && !run || !bulkIn;
      if (el.hidden) return;
      const n = ui.shown?.length ?? 0;
      if (run) {
        fill(label, h("span", {class: "spinner", "aria-hidden": "true"}), ` ${run.label} ${count(run.done)} of ${count(run.total)}…`);
      } else {
        // Ticks out of sight (other pages) said, so an action's reach is never a surprise.
        const here = ui.tbody.querySelectorAll("tr.picked").length;
        fill(label, `${count(picked.size)} selected`, picked.size > here
          ? h("span", {class: "muted"}, ` · ${count(picked.size - here)} on other pages`) : null);
      }
      all.hidden = !!run || picked.size >= n;
      fill(all, `Select all ${count(n)}`);
      for (const b of buttons) b.setAttribute("aria-disabled", String(!!run));
      clear.setAttribute("aria-label", run ? "Stop after the ones under way" : "Clear the ticks");
      clear.title = run ? "Stop" : "Clear (Esc)";
      fill(clear, run ? h("span", {class: "bulk-stop"}, "Stop") : icon("close"));
      clear.classList.toggle("icon-btn", !run);
    },
  };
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
  const back = () => h("a", {class: "back-link", href: href({...want, id: null})}, h("span", null, "All indexers"));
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
  const edit = has("PATCH /indexers/{id}") ? h("a", {class: "btn", id: "ix-edit", href: `#/edit/${id}`}) : null;
  test.addEventListener("click", () => { if (!testing.has(id)) runTest(id); });
  // Search this indexer alone (screen 7, G7b).
  const find = has("GET /search") ? h("a", {class: "btn icon-btn", id: "ix-search", href: `#/search?in=${id}`,
    "aria-label": "Search this indexer", title: "Search this indexer"}, icon("search")) : null;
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
  const del = h("button", {type: "button", class: "btn danger-outline", id: "ix-delete"}, h("span", null, "Delete indexer"));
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
        copy.replaceChildren(icon("ok")); // seen, as Search's and Logs' copies show it
      } catch (e) {
        feedInput.focus();
      }
    });
  }
  const feedLabel = h("label", {for: "ix-feed", class: "label"});
  const body = h("div", {class: "detail-body"},
    h("div", {class: "detail-actions"}, toggle, h("div", {class: "detail-buttons"}, find, edit, test)),
    fileNote, status,
    h("div", {class: "prio-field"},
      h("label", {for: "ix-priority", class: "label"}, "Priority"),
      h("div", {class: "prio-row"}, prio, saved, h("span", {id: "ix-priority-hint", class: "muted"}, "1 = the apps' first choice of equal releases, 50 = last.")),
      prioError),
    h("div", {class: "feed"}, feedLabel, h("div", {class: "input-row"}, feedInput, copy)),
    facts, deleteZone);
  return {id, title, body, toggle, test, edit, fileNote, result, status, prio, prioError, saved, facts, feedLabel, deleteZone, del, copy};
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
  fill(p.test, t ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, t ? "Testing…" : "Test"));
  p.test.setAttribute("aria-disabled", String(t));
  if (p.edit) fill(p.edit, h("span", null, file ? "Settings" : "Edit"));
  p.fileNote.hidden = !file;
  p.deleteZone.hidden = file;
  p.prio.readOnly = file;
  p.prio.toggleAttribute("aria-busy", doing === "priority");
  if (doing === "priority") fill(p.saved, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", {class: "visually-hidden"}, "Saving"));
  if (document.activeElement !== p.prio && !p.prio.hasAttribute("aria-invalid")) p.prio.value = String(ix.priority);
  fill(p.result, testLine(ix.id));
  fill(p.status, statusBox(r, p.result));
  askCaptcha(ix);
  fill(p.feedLabel, `${ix.kind === "newznab" ? "Newznab" : "Torznab"} feed for the apps`);
  fill(p.facts, facts(r));
}

// What the last test this page ran found, at the end of the status's first line (moving nothing);
// why it failed is the status's reason, which the test also set.
function testLine(id) {
  const t = tests.get(id);
  if (!t) return null;
  const at = new Date(t.at);
  const [cls, text, more] = t.ok ? ["ok", `Works: ${plural(t.releases, "release")}`, ""]
    : t.refused ? ["danger", "Not enabled: test failed", t.reason]
    : t.captcha ? ["warn", "Captcha waiting", "The site's login asks for a captcha; dredgr cannot log in until it is answered."]
    : ["danger", "Test failed", t.reason || ""];
  // Muted, no dot: the box holds one status.
  return h("span", {class: `test-line ${cls}`, title: [`Tested ${absFmt.format(at)}`, more].filter(Boolean).join(". ")}, text,
    more ? h("span", {class: "visually-hidden"}, `: ${more}`) : null);
}

const none = text => h("span", {class: "muted"}, text);
const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));

// The status in a box of fixed height, so a test, an enable or a poll that changes it moves nothing
// below (CLS 0): its word and how long; why (the cause first: what the user acts on; two lines, the
// whole text as tooltip and for screen readers); since and until when, on one line.
function statusBox(r, result) {
  const ix = r.ix;
  const st = ix.status;
  // A captcha waiting is what the user acts on: its word over dredgr's status (OK until a login fails).
  // Until captcha.js has asked, dredgr's reason decides (as the row's), so the box has its final
  // shape from the first paint: the prompt arriving later moved what is below (CLS, U-52).
  const cap = captchaWaits(r);
  const s = cap ? CAPTCHA : STATUS[r.status];
  const failingNow = r.status === "backoff" || r.status === "failing";
  const reason = st.lastFailureReason || "No reason given.";
  const head = s === CAPTCHA ? "" : r.status === "backoff" ? `${span(Date.parse(st.disabledUntil) - Date.now())} left`
    : r.status === "failing" ? `for ${span(Date.now() - Date.parse(st.failingSince))}` : "";
  const why = cap ? h("div", {class: "reason captcha-prompt"},
      h("button", {type: "button", class: "btn primary", id: "ix-captcha", onclick: () => answer(ix.id)}, "Answer the captcha"),
      h("span", {class: "muted"}, "Needed before dredgr can log in."))
    : failingNow ? h("p", {class: "reason", dir: "auto", title: reason}, reason)
    : !ix.enable ? h("p", {class: "reason quiet"}, "The apps keep it but do not search it.")
    : st.lastFailure ? h("p", {class: "reason quiet", title: reason}, "Last failed ", when(st.lastFailure), ": ", h("bdi", null, reason))
    : h("p", {class: "reason quiet"}, "No failure since dredgr started.");
  const times = r.status === "backoff" ? ["Until ", clock(st.disabledUntil), " · failing since ", clock(st.failingSince)]
    : r.status === "failing" ? ["Since ", clock(st.failingSince), st.lastFailure !== st.failingSince ? [" · last failed ", when(st.lastFailure)] : null]
    : !ix.enable && st.lastFailure ? ["Last failed ", when(st.lastFailure), "."] : null;
  const when_ = h("p", {class: "status-times muted"}, times);
  return h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("div", {class: "status-head"},
      h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label), head ? h("span", {class: "muted status-more"}, ` · ${head}`) : null),
      result),
    why, when_);
}

function verified(ix) {
  if (ix.kind !== "definition" && ix.kind !== "native") return null;
  if (levels === null || levelsRetry && Date.now() >= levelsRetry) readLevels();
  if (levels === null) return h("span", {class: "muted"}, "…");
  const v = levels.get(ix.definition);
  if (!v) return none(levelsRetry ? "Not known now" : "Unknown");
  // The words first; the level on the ladder after them (L3 is the top; a native tracker has none).
  // One line (it comes after the panel is drawn: a second line would move what is below it), cut
  // short only in a narrow panel; the whole as the tooltip.
  return h("span", {class: "clip level", title: words.levelTitle(v)}, words.LEVELS[v.level] || v.level,
    v.level === "prowlarrOnly" ? null : h("span", {class: "muted"}, ` · level ${v.level.slice(1)} of 3`));
}

// Read once, when a detail first needs it (about 0.9 MB; the first read after dredgr starts takes
// seconds): kept for the page's life. A failure shows "Not known now"; a detail drawn a minute
// later asks again.
function readLevels() {
  if (levelsAsked) return;
  if (!has("GET /definitions")) {
    levels = new Map();
    return;
  }
  // levels.js asked for once they come: after the detail's first paint, off the first load.
  levelsAsked = api("definitions").then(list => import("../levels.js").then(m => [list, m])).then(([list, m]) => {
    words = m;
    levels = new Map(list.map(d => [d.id, d.verification]));
    levelsRetry = 0;
  }, () => {
    levels ??= new Map();
    levelsRetry = Date.now() + 60_000;
  }).finally(() => {
    levelsAsked = null;
    const r = ui?.panel && data?.byId.get(ui.panel.id);
    if (r) fill(ui.panel.facts, facts(r));
  });
}

// Its numbers over the last 7 days (GET /stats, G8b), read when its detail shows and again after a
// minute; the line kept from the start (moving nothing when they come), leading to its entries.
const used = new Map(); // id -> {at, s} (s: its IndexerStats, undefined: none, null: not read)
function activity(id) {
  if (!has("GET /stats")) return null;
  const got = used.get(id);
  if (!got || got.at && Date.now() - got.at > 60_000) {
    used.set(id, {...got, at: 0});
    api("stats", {query: {indexerIds: id, since: new Date(Date.now() - 6048e5).toISOString().replace(/\.\d+Z$/, "Z")}})
      .then(st => st.indexers.find(x => x.indexerId === id), () => got?.s ?? null)
      .then(s => {
        used.set(id, {at: Date.now(), s});
        const r = ui?.panel?.id === id && data?.byId.get(id);
        if (r) fill(ui.panel.facts, facts(r));
      });
  }
  if (!got || !("s" in got)) return h("span", {class: "muted"}, "…");
  const s = got.s;
  if (s === null) return none("Not known now");
  const parts = s ? [[s.queries.count, "search", "searches"], [s.rss.count, "RSS sync"], [s.grabs.count, "grab"]].filter(p => p[0]) : [];
  if (!parts.length) return none("Nothing asked");
  const failed = s.queries.failed + s.rss.failed + s.grabs.failed;
  const text = parts.map(p => plural(...p)).join(", ") + (failed ? `; ${count(failed)} failed` : "");
  return h(has("GET /history") ? "a" : "span", {class: "clip", href: has("GET /history") ? `#/history?in=${id}` : null, title: text}, text);
}

function facts(r) {
  const ix = r.ix;
  const limit = (n, what) => n == null ? null : `${count(n)} ${what}`;
  const limits = [limit(ix.queryLimit, "queries"), limit(ix.grabLimit, "grabs")].filter(Boolean);
  return [
    fact("Kind", [KIND[ix.kind] || ix.kind, ix.definition ? [" ", h("span", {class: "mono"}, ix.definition)] : null, ` (${protocol(ix).toLowerCase()})`]),
    fact("Verified", verified(ix)),
    fact("Site", path(ix.baseUrl)),
    fact("Tags", r.tagLabels.length ? h("span", {class: "tags"}, r.tagLabels.map(t => h("span", {class: "tag"}, t))) : none("None")),
    fact("Sync profile", has("GET /apps") ? h("a", {href: `#/apps/profiles/${ix.syncProfileId}`}, data.profiles.get(ix.syncProfileId) ?? `#${ix.syncProfileId}`)
      : data.profiles.get(ix.syncProfileId) ?? `#${ix.syncProfileId}`),
    fact("Limits", limits.length ? `${limits.join(", ")} per ${ix.limitsUnit}` : none("None")),
    fact("Timeout", ix.requestTimeoutSeconds == null ? none("Automatic") : `${count(ix.requestTimeoutSeconds)} s`),
    ix.supportsRedirect ? fact("Downloads", ix.redirect ? "Straight from the site" : "Through dredgr") : null,
    fact("Last 7 days", activity(ix.id)),
    fact("Managed in", ix.source === "file" ? "The config file: change it there" : "dredgr (the API or this page)"),
  ];
}

// ---- the captcha (G4e) ------------------------------------------------------------------------

// A definition failing for a captcha (only dredgr's reason says so: GUI.md, API asks), asked once
// per failure (another indexer's GET is a 400).
const captcha = () => import("../captcha.js");
function askCaptcha(ix) {
  const st = ix.status;
  if (ix.kind !== "definition" || !st.failingSince || asked.get(ix.id) === st.failingSince || !/captcha/i.test(st.lastFailureReason)) return;
  asked.set(ix.id, st.failingSince);
  requestAnimationFrame(() => setTimeout(() => captcha().then(m => m.ask(ix.id)))); // after the data's paint
}

// A captcha waiting, in the row and the detail alike: what captcha.js learnt (null: none waits),
// until it has asked what dredgr's reason says (askCaptcha's test), so neither changes shape when
// the answer comes (U-52: the detail's prompt moved what is below it).
const captchaWaits = r => captchas.has(r.ix.id) ? captchas.get(r.ix.id)
  : r.ix.kind === "definition" && r.status === "failing" && /captcha/i.test(r.ix.status.lastFailureReason)
    && has("POST /indexers/{id}/captcha/answer");

// What captcha.js learnt ("dredgr:captcha"): a captcha waiting is offered only when it can be answered.
function learnt({detail: {id, waiting, test}}) {
  if (waiting !== undefined) captchas.set(id, has("POST /indexers/{id}/captcha/answer") && waiting);
  if (test) {
    tests.set(id, {...test, at: new Date().toISOString()});
    api(`indexers/${id}`).then(put, () => {}); // its status after the test
  }
  redraw();
}

const answer = id => captcha().then(m => m.answerCaptcha({id, name: nameOf(id), captcha: captchas.get(id)?.id ? captchas.get(id) : null, fetch: !captchas.get(id)?.id,
  back: () => ui?.panel?.id === id ? document.getElementById("ix-captcha") || ui.panel.test : null}));

// ---- the actions ------------------------------------------------------------------------------

// dredgr's own words for a failure: the detail (the note's title already says what failed; the
// problem's title is mostly the status's phrase, "Bad Request").
export const describe = e => e.kind === "unreachable" ? "dredgr is not answering."
  : reason(e.problem?.detail) || e.problem?.title || String(e.message || e);
// A refused test's words end in what an API client sends next: the reason alone here (U-46).
const reason = d => d?.replace(/^The indexer's test failed, so it was not saved: ([^]*?)\. Correct it, or send [^]*forceSave[^]*$/, (_, r) => r[0].toUpperCase() + r.slice(1) + ".");
export const nameOf = id => data?.byId.get(id)?.ix.name ?? `Indexer ${id}`;
const redraw = () => { if (ui) draw(); };

// The panel's control for `id` when its detail shows, else the row's menu button: where the focus
// goes back to after a note or a dialog.
function home(id, part) {
  return (ui?.panel?.id === id && ui.panel[part]) || ui?.tbody.querySelector(`tr[data-id="${id}"] [data-part=menu]`) || ui?.filter;
}

/**
 * Changes indexer `id` by `patch` ({enable: false}): shown at once, then sent as a PATCH; rolled
 * back on failure, `failed(e)` then says why. "saved", "failed", "gone" (deleted elsewhere: said in
 * a note unless `quiet`) or "busy".
 */
async function change(id, patch, {what, force = false, failed, quiet = false}) {
  const r = data?.byId.get(id);
  if (!r || busy.has(id)) return r ? "busy" : "gone";
  const before = r.ix;
  busy.set(id, what);
  // Shown at once, except an enable: dredgr tests the site first and may refuse it, so until it
  // answers only the switch and the row say it is under way (nothing moves twice).
  if (what === "enable") redraw();
  else put({...before, ...patch});
  try {
    const saved = await api(`indexers/${id}`, {method: "PATCH", body: patch, query: force ? {forceSave: "true"} : null});
    busy.delete(id);
    put(saved);
    return "saved";
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) {
      gone(id, quiet);
      return "gone";
    }
    put(before);
    if (e.kind !== "unauthorized") failed(e);
    return "failed";
  }
}

// Deleted by someone else meanwhile.
function gone(id, quiet) {
  const name = nameOf(id);
  drop(id);
  picked.delete(id);
  redraw();
  if (!quiet) toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
}

/** Enables or disables indexer `id`: {result} as change() gives it, and the failure if one. */
async function switchOne(id, on, {force = false, quiet = false} = {}) {
  let error = null;
  const result = await change(id, {enable: on}, {what: on ? "enable" : "disable", force, quiet, failed: e => {
    error = e;
    // A refused enable leaves no trace in dredgr (its test ran on a copy): kept beside Test.
    if (on && e.status === 400) tests.set(id, {ok: false, refused: true, reason: describe(e), at: new Date().toISOString()});
  }});
  if (result === "saved") tests.get(id)?.refused && tests.delete(id);
  redraw();
  return {result, error};
}

async function setEnable(id, on, force = false) {
  const name = nameOf(id);
  const {result, error: e} = await switchOne(id, on, {force});
  if (e) toast(`${name} was not ${on ? "enabled" : "disabled"}`, {tone: "danger", detail: describe(e), back: () => home(id, "toggle"),
    // dredgr tests an indexer it enables and refuses it when the test fails (400): saved untested.
    action: on && !force && e.status === 400 ? {label: "Enable anyway", run: () => setEnable(id, true, true)} : null});
  return result === "saved";
}

// ---- for indexers-bulk.js ---------------------------------------------------------------------

/** The indexer `id` as on show, or undefined. */
export const indexerOf = id => data?.byId.get(id)?.ix;
/** How many indexers dredgr has. */
export const allCount = () => data?.rows.length ?? 0;
/** Every tag, by label. */
export const allTags = () => data?.allTags || [];
/** A tag made meanwhile, so its rows name it before the next read. */
export function learnTag(t) {
  if (!data || data.labels.has(t.id)) return;
  data.labels.set(t.id, t.label);
  data.allTags = [...data.allTags, {...t, indexerIds: []}].sort((a, b) => collate(a.label, b.label));
}
/** The bulk action under way ({label, done, total, stop}), or null when it ends: shown in the bar. */
export function setRun(r) {
  run = r;
  ui?.bar.show();
}
export const isRunning = () => run !== null;
/** Rows ticked no more (done with, or deleted). */
export function unpick(ids) {
  for (const id of ids) picked.delete(id);
  showPicks();
}
// The ids `go` of `ids` that a bulk call may take (shown, not `taken`), and [id, "gone" | "busy"]
// for the others.
function split(ids, taken) {
  const go = [];
  const left = [];
  for (const id of ids) {
    if (!data?.byId.has(id)) left.push([id, "gone"]);
    else if (taken.has(id)) left.push([id, "busy"]);
    else go.push(id);
  }
  return {go, left};
}
const problemOf = p => new ApiError("problem", p.status, p);
// Gone elsewhere meanwhile (a bulk call's 404): out of the list, quietly (the run's note counts it).
function forget(id) {
  drop(id);
  picked.delete(id);
  tests.delete(id);
}

/**
 * Changes the indexers `ids` by one change in one call (PATCH /indexers; `body` {enable},
 * {priority} or {tagsAdded, tagsRemoved}): each shown at once as `show(ix)` gives it (none for an
 * enable: dredgr tests first), then as dredgr answers, rolled back where refused. Gives
 * [id, "saved" | "gone" | "busy" | "failed", the ApiError when failed] for each; throws when the
 * call itself fails (the rows rolled back).
 */
export async function changeMany(ids, body, {what, force = false, show = null}) {
  const {go, left} = split(ids, busy);
  if (!go.length) return left;
  const before = new Map(go.map(id => [id, data.byId.get(id).ix]));
  for (const [id, ix] of before) {
    busy.set(id, what);
    if (show) set(show(ix));
  }
  redraw();
  const out = [...left];
  try {
    const answer = await api("indexers", {method: "PATCH", body: {ids: go, ...body}, query: force ? {forceSave: "true"} : null});
    for (const {id, indexer, problem} of answer) {
      if (!before.has(id)) continue;
      busy.delete(id);
      if (indexer) set(indexer);
      else if (problem.status === 404) forget(id);
      else set(before.get(id));
      out.push([id, indexer ? "saved" : problem.status === 404 ? "gone" : "failed", indexer ? null : problemOf(problem)]);
      // A refused enable leaves no trace in dredgr (its test ran on a copy): kept beside Test.
      if (what !== "enable") continue;
      if (indexer) tests.get(id)?.refused && tests.delete(id);
      else if (problem.status === 400) tests.set(id, {ok: false, refused: true, reason: describe(problemOf(problem)), at: new Date().toISOString()});
    }
  } finally {
    for (const [id, ix] of before) if (busy.delete(id)) set(ix); // not answered: as it was
    redraw();
  }
  return out;
}

/**
 * Tests the indexers `ids` in one call (POST /indexers/test): [id, dredgr's TestResult, null] or
 * [id, null, the ApiError] for each tested or refused (one gone is left out of the list); throws
 * when the call itself fails.
 */
export async function testMany(ids) {
  const {go} = split(ids, testing);
  if (!go.length) return [];
  for (const id of go) testing.add(id);
  redraw();
  const out = [];
  try {
    const at = new Date().toISOString();
    for (const {id, test, problem} of await api("indexers/test", {method: "POST", body: {ids: go}})) {
      testing.delete(id);
      if (test) {
        tests.set(id, {...test, at});
        if (test.captcha || test.ok) captchas.set(id, has("POST /indexers/{id}/captcha/answer") && test.captcha);
        out.push([id, test, null]);
      } else if (problem.status === 404) forget(id);
      else out.push([id, null, problemOf(problem)]);
    }
  } finally {
    for (const id of go) testing.delete(id);
    redraw();
  }
  return out;
}

/**
 * Deletes the indexers `ids` in one call (DELETE /indexers): [id, "deleted" | "gone" | "busy" or the
 * ApiError] for each; the rows go from the list. Throws when the call itself fails.
 */
export async function deleteMany(ids) {
  const {go, left} = split(ids, busy);
  if (!go.length) return left;
  for (const id of go) busy.set(id, "delete");
  redraw();
  const out = [...left];
  try {
    for (const {id, problem} of await api("indexers", {method: "DELETE", body: {ids: go}})) {
      busy.delete(id);
      if (!problem || problem.status === 404) forget(id);
      out.push([id, !problem ? "deleted" : problem.status === 404 ? "gone" : problemOf(problem)]);
    }
  } finally {
    for (const id of go) busy.delete(id);
    redraw();
  }
  return out;
}

/** The list read again now (after a bulk action: tags, statuses); false if it could not be. */
export async function reload() {
  try {
    const [indexers, tags, profiles] = await load();
    if (!ui) return false;
    data = prepare(indexers, tags, profiles, data);
    draw();
    return true;
  } catch (e) {
    return false;
  }
}
/** Where the focus goes when what had it went away: the first row's link, or the filter. */
export const restFocus = () => (ui?.tbody.querySelector(".row-link") || ui?.filter)?.focus();

async function savePriority(id, input, error) {
  const ix = data?.byId.get(id)?.ix;
  if (!ix || input.readOnly) return;
  const text = input.value.trim();
  const n = Number(text);
  const bad = !/^\d+$/.test(text) || n < 1 || n > 50 ? "Enter a whole number from 1 to 50."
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
  const ok = "saved" === await change(id, {priority: n}, {what: "priority", force: true, failed: e => {
    input.value = String(data.byId.get(id)?.ix.priority ?? ""); // what dredgr still has; the note says why
    toast(`The priority of ${nameOf(id)} was not changed`, {tone: "danger", detail: describe(e), back: () => input});
  }});
  if (!slot?.isConnected) return;
  fill(slot, ok ? [icon("ok"), h("span", {class: "visually-hidden"}, "Saved")] : null);
  if (ok) setTimeout(() => { if (slot.querySelector(".icon")) fill(slot); }, 3000);
}

/**
 * Tests indexer `id`: {found} (dredgr's TestResult) or {failure} (the call failed), or null when it
 * is gone or a test of it runs. With `reread`, the indexer is read again after it (its status).
 */
async function testOne(id, {reread = true, quiet = false} = {}) {
  if (!data?.byId.has(id) || testing.has(id)) return null;
  testing.add(id);
  redraw();
  let found = null;
  let failure = null;
  try {
    found = await api(`indexers/${id}/test`, {method: "POST"});
    tests.set(id, {...found, at: new Date().toISOString()});
    if (found.captcha || found.ok) learnt({detail: {id, waiting: found.captcha}});
  } catch (e) {
    failure = e;
  }
  let now = null;
  if (found && reread) {
    try { now = await api(`indexers/${id}`); } catch (e) { /* the next poll brings its status */ }
  }
  testing.delete(id);
  if (failure?.status === 404) {
    gone(id, quiet);
    return null;
  }
  if (now) put(now);
  else redraw();
  return {found, failure};
}

async function runTest(id) {
  const name = nameOf(id);
  const t = await testOne(id);
  if (!t) return;
  const {found, failure} = t;
  if (failure) {
    if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure)});
    return;
  }
  if (ui?.panel?.id === id) return; // its detail shows the result
  if (found.ok) toast(`${name} works: ${plural(found.releases, "release")}.`);
  else if (found.captcha) toast(`${name}: the site's login asks for a captcha`, {tone: "warn", detail: "dredgr cannot log in until it is answered.",
    action: captchas.get(id) ? {label: "Answer it", run: () => answer(id)} : null});
  else toast(`${name} failed its test`, {tone: "danger", detail: found.reason || "No reason given."});
}

// Asks first (the question in indexers-bulk.js, with the bulk one's); `back` takes the focus on a no.
const confirmDelete = (id, back) => loadBulk().then(m => m.confirmDelete(id, back, {remove, home, root: ui?.root}),
  () => toast(`${nameOf(id)} was not deleted`, {tone: "danger", detail: "dredgr is not answering."}));

/**
 * Deletes indexer `id`: "deleted", "gone" (deleted elsewhere), "busy", or the failure (an ApiError).
 * The row goes from the data; the caller redraws.
 */
async function deleteOne(id, {quiet = false} = {}) {
  if (!data?.byId.has(id)) return "gone";
  if (busy.has(id)) return "busy";
  busy.set(id, "delete");
  redraw();
  try {
    await api(`indexers/${id}`, {method: "DELETE"});
  } catch (e) {
    busy.delete(id);
    if (e.status === 404) {
      gone(id, quiet);
      return "gone";
    }
    redraw();
    return e;
  }
  busy.delete(id);
  drop(id);
  picked.delete(id);
  tests.delete(id);
  return "deleted";
}

async function remove(id) {
  if (!data?.byId.has(id) || busy.has(id)) return;
  const name = nameOf(id);
  // The focus goes to the row that takes its place (the next, or the one before at the end).
  const shown = ui ? visible().shown : [];
  const at = shown.findIndex(r => r.ix.id === id);
  const next = shown[at + 1] || shown[at - 1];
  const done = await deleteOne(id);
  if (done !== "deleted") {
    if (done instanceof Error && done.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(done), back: () => home(id, "del")});
    return;
  }
  toast(`Deleted ${name}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {...want, id: null};
    history.replaceState(history.state, "", href(want));
  }
  draw();
  (next && ui.tbody.querySelector(`tr[data-id="${next.ix.id}"] .row-link`) || ui.filter).focus();
}

// ---- for the command palette (palette.js through main.js; G2d, U-12) -------------------------------

const BULK_WORDS = {enable: ["Enable", ""], disable: ["Disable", ""], test: ["Test", ""],
  priority: ["Set the priority of", "…"], tags: ["Change the tags of", "…"], delete: ["Delete", "…"]};

/** This screen's actions now: on the indexer whose detail shows, on the ticked ones; then (group
 * "View") the filters, ticking and closing. */
export function commands() {
  if (!ui || !data) return [];
  const out = [];
  const r = want.id !== null ? data.byId.get(want.id) : null;
  if (r && ui.panel?.id === r.ix.id) {
    const ix = r.ix;
    const p = ui.panel;
    const free = ix.source !== "file" && !busy.has(ix.id);
    const on = (label, more) => ({label, target: ix.name, keywords: "indexer", ...more});
    if (captchaWaits(r)) out.push(on("Answer the captcha of", {after: "…", keywords: "login image", run: () => answer(ix.id)}));
    if (has("POST /indexers/{id}/test") && !testing.has(ix.id)) out.push(on("Test", {run: () => runTest(ix.id)}));
    if (has("PATCH /indexers/{id}")) {
      out.push(on(ix.source === "file" ? "Show the settings of" : "Edit", {keywords: "change settings",
        run: () => { location.hash = `#/edit/${ix.id}`; }}));
    }
    if (has("PATCH /indexers/{id}") && free) {
      out.push(on(ix.enable ? "Disable" : "Enable", {run: () => setEnable(ix.id, !ix.enable)}));
      out.push(on("Change the priority of", {run: () => { if (p.prio.isConnected) { p.prio.focus(); p.prio.select(); } }}));
    }
    if (has("GET /search")) out.push(on("Search", {keywords: "find releases", run: () => { location.hash = `#/search?in=${ix.id}`; }}));
    if (p.copy) out.push(on("Copy the feed URL of", {keywords: "torznab newznab api link", run: () => p.copy.click()}));
    if (has("DELETE /indexers/{id}") && free) out.push(on("Delete", {after: "…", danger: true, run: () => confirmDelete(ix.id, p.del)}));
    out.push({label: "Close the details", group: "View", run: () => { location.hash = href({...want, id: null}); }});
  }
  if (picked.size && !run) {
    const n = `${count(picked.size)} selected`;
    for (const b of ui.bar.el.querySelectorAll("[data-bulk]")) {
      const [verb, after] = BULK_WORDS[b.dataset.bulk];
      out.push({label: `${verb} ${n}${after}`, icon: b.dataset.bulk === "delete" ? "trash" : "tick", keywords: "ticked bulk",
        danger: b.dataset.bulk === "delete", run: () => b.click()});
    }
    out.push({label: "Clear the ticks", keywords: "unselect selection", run: () => clearPicks()});
  }
  if (!data.rows.length && has("POST /import")) {
    out.push({label: "Import from Prowlarr…", keywords: "backup first run migrate", run: () => { location.hash = "#/import"; }});
  }
  const shown = ui.shown || [];
  if (shown.length && picked.size < shown.length && !run) {
    out.push({label: shown.length === data.rows.length ? `Select all ${count(shown.length)} indexers` : `Select all ${count(shown.length)} shown`,
      keywords: "tick bulk", group: "View", run: () => { for (const x of shown) picked.add(x.ix.id); showPicks(); }});
  }
  for (const [k, label] of Object.entries(FILTERS)) {
    if (k === want.status) continue;
    out.push({label: k === "all" ? "Show every status" : `Show ${k === "ok" ? "OK" : label.toLowerCase()} indexers only`,
      keywords: "filter status", group: "View", run: () => refine({status: k})});
  }
  if (want.q || want.tag !== null || want.status !== "all") {
    out.push({label: "Clear the filters", keywords: "reset", group: "View", run: () => refine({q: "", status: "all", tag: null})});
  }
  return out;
}

/** Every indexer for the palette to find by name, definition or tag; opening one shows its detail. */
export async function findable(signal) {
  let rows = data?.rows;
  if (!rows || !ui || Date.now() - data.at >= EVERY) {
    const [indexers, tags] = await Promise.all([api("indexers", {signal}), has("GET /tags") ? api("tags", {signal}) : []]);
    rows = prepare(indexers, tags, [], null).rows;
  }
  return rows.toSorted((a, b) => collate(a.ix.name, b.ix.name)).map(r => {
    const s = STATUS[r.status];
    return {label: "", target: r.ix.name, keywords: [r.ix.definition, protocol(r.ix), ...r.tagLabels].filter(Boolean).join(" "),
      icon: s.icon, tone: s.cls, hint: s.label, hintTone: r.status === "ok" ? "" : s.cls, run: () => openIndexer(r.ix.id)};
  });
}

// The detail of `id`, with the filters kept when it is among the rows they show (on its page).
function openIndexer(id) {
  const at = ui && data?.byId.has(id) ? (ui.shown || []).findIndex(r => r.ix.id === id) : -1;
  location.hash = at >= 0 ? href({...want, id, page: Math.floor(at / PAGE) + 1}) : `#/indexers/${id}`;
}
