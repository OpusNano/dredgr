// Indexers (docs/GUI.md screen 2; G2a, U-8): every indexer and how it is doing, the daily page.
// GET /indexers holds everything the list and the detail show; /tags and /syncprofiles give names
// to the ids. The API has no paging, so the list is paged here (500 indexers are about 330 KB of
// JSON): never more than a page in the DOM. 50 rows: a sort over 500 indexers redrawing 100 rows
// took 88 to 104 ms to the next paint at 4x CPU (budget 100), 50 rows 56 ms (U-8).
//
// The URL holds the state: #/indexers/{id}?q=text&status=failing&tag=3&sort=-priority&page=2.
// Typing, the status, the tag and the sort replace the URL (no history entry each); a page and a
// selection are links (Back goes back). Either way update() redraws from the data already read.

import {api} from "../api.js";
import {h, icon, fill, when, clock, count, plural, pending, path} from "../dom.js";
import {has} from "../openapi.js";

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
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

let data = null; // {rows, byId, tags: [{id, label}], profiles: Map}
let ui = null; // the parts of the screen on show
let want = null; // the state the URL asks for

// ---- the data ----------------------------------------------------------------------------------

function statusOf(ix, now) {
  if (!ix.enable) return "disabled";
  const until = ix.status.disabledUntil ? Date.parse(ix.status.disabledUntil) : 0;
  if (until > now) return "backoff";
  return ix.status.failingSince ? "failing" : "ok";
}

function prepare(indexers, tags, profiles) {
  const now = Date.now();
  const labels = new Map(tags.map(t => [t.id, t.label]));
  const rows = indexers.map(ix => {
    const tagLabels = ix.tags.map(t => labels.get(t) ?? `#${t}`);
    return {
      ix, tagLabels, status: statusOf(ix, now),
      text: [ix.name, ix.definition || "", protocol(ix), ...tagLabels].join("\n").toLocaleLowerCase(),
    };
  });
  return {
    rows, byId: new Map(rows.map(r => [r.ix.id, r])),
    tags: tags.filter(t => t.indexerIds.length).sort((a, b) => collate(a.label, b.label)),
    profiles: new Map(profiles.map(p => [p.id, p.name])),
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

export async function render({el, params, query, signal}) {
  want = parse(params, query);
  ui = null;
  const opt = (op, path) => has(op) ? api(path, {signal}) : Promise.resolve([]);
  const [indexers, tags, profiles] = await pending(el,
    Promise.all([api("indexers", {signal}), opt("GET /tags", "tags"), opt("GET /syncprofiles", "syncprofiles")]),
    () => skeleton());
  data = prepare(indexers, tags, profiles);
  build(el, signal);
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

// The skeleton: the toolbar and a table of the final layout, without data (no shift when it comes).
function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "ix", "aria-busy": "true"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"}, h("div", {class: "filter-box skeleton-box"}), h("div", {class: "segmented skeleton-box seg-skeleton"})),
      table(Array.from({length: 8}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[2]}, bar())))), null)));
}

function table(body, heads) {
  return h("table", {class: "table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[2]}))),
    h("thead", null, h("tr", null, heads || COLUMNS.map(c => h("th", {scope: "col", class: c[2]}, c[1])))),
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
  el.replaceChildren(root);
  ui = {root, filter, statusButtons, tagSelect, heads, tbody, countLine, pager, none, detail};

  // A row's whole width selects it (its name is the link, for the keyboard and for new tabs).
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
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
  fill(tbody, slice.map(row));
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
      "aria-current": selected ? "true" : null}, ix.name)),
    h("td", {class: "c-status"}, statusCell(r)),
    h("td", {class: "c-kind"}, protocol(ix)),
    h("td", {class: "c-priority num"}, count(ix.priority)),
    h("td", {class: "c-tags"}, r.tagLabels.length ? r.tagLabels.map(t => h("span", {class: "tag"}, t)) : null),
    h("td", {class: "c-failure", title: st.lastFailureReason || null}, st.lastFailure
      ? [when(st.lastFailure), h("span", {class: "muted"}, " · ", h("bdi", null, st.lastFailureReason || ""))] : h("span", {class: "muted"}, "—")));
}

// ---- the detail panel: how it is doing, its feed, what it is (its settings: screen 4's form) ----

function drawDetail(closed) {
  const selectionChanged = closed !== undefined;
  const {detail, root} = ui;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    // Focus back on the row it came from (or the first, when that row is not on this page).
    if (selectionChanged) (ui.tbody.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.tbody.querySelector(".row-link"))?.focus();
    return;
  }
  const r = data.byId.get(want.id);
  const close = h("a", {class: "btn icon-btn detail-close", href: href({...want, id: null}), "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", href: href({...want, id: null})}, icon("back"), h("span", null, "All indexers"));
  if (!r) {
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: "ix-detail-title", tabindex: "-1"}, "Not found"), close),
      h("p", {class: "detail-body"}, `No indexer has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: "ix-detail-title", tabindex: "-1", dir: "auto"}, r.ix.name), close),
      detailBody(r));
  }
  if (selectionChanged) detail.querySelector("h2").focus({preventScroll: true});
}

const none = text => h("span", {class: "muted"}, text);
const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));

function detailBody(r) {
  const ix = r.ix;
  const st = ix.status;
  const s = STATUS[r.status];
  // The status, then why (the cause first: it is what the user acts on), then since and until when.
  const failingNow = r.status === "backoff" || r.status === "failing";
  const reason = st.lastFailureReason || "No reason given.";
  const lines = [];
  if (failingNow) lines.push(h("p", {class: "reason", dir: "auto"}, reason));
  if (r.status === "backoff") lines.push(h("p", null, "Paused until ", clock(st.disabledUntil), " (", when(st.disabledUntil), "): the apps are told to wait."));
  if (failingNow) {
    lines.push(h("p", null, `Failing for ${span(Date.now() - Date.parse(st.failingSince))}, since `, clock(st.failingSince), "."));
    if (st.lastFailure !== st.failingSince) lines.push(h("p", {class: "muted"}, "Last failed ", when(st.lastFailure), "."));
  }
  if (!ix.enable) lines.push(h("p", null, "The apps keep it but do not search it."));
  if (!failingNow) lines.push(st.lastFailure
    ? h("p", {class: "muted"}, "Last failed ", when(st.lastFailure), ": ", h("bdi", null, reason))
    : h("p", {class: "muted"}, "No failure since dredgr started."));
  const statusBox = h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label)), lines);

  const feed = new URL(`${ix.id}/api`, document.baseURI).href;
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
  const limit = (n, what) => n == null ? null : `${count(n)} ${what}`;
  const limits = [limit(ix.queryLimit, "queries"), limit(ix.grabLimit, "grabs")].filter(Boolean);
  const facts = [
    fact("Kind", [KIND[ix.kind] || ix.kind, ix.definition ? [" ", h("span", {class: "mono"}, ix.definition)] : null, ` (${protocol(ix).toLowerCase()})`]),
    fact("Site", path(ix.baseUrl)),
    fact("Priority", [count(ix.priority), h("span", {class: "muted"}, " (1 is the apps' first choice)")]),
    fact("Tags", r.tagLabels.length ? h("span", {class: "tags"}, r.tagLabels.map(t => h("span", {class: "tag"}, t))) : none("None")),
    fact("Sync profile", data.profiles.get(ix.syncProfileId) ?? `#${ix.syncProfileId}`),
    fact("Limits", limits.length ? `${limits.join(", ")} per ${ix.limitsUnit}` : none("None")),
    fact("Timeout", ix.requestTimeoutSeconds == null ? none("Automatic") : `${count(ix.requestTimeoutSeconds)} s`),
    ix.supportsRedirect ? fact("Downloads", ix.redirect ? "Straight from the site" : "Through dredgr") : null,
    fact("Added", ix.source === "file" ? "In the config file: change it there" : "Through the API"),
  ];
  return h("div", {class: "detail-body"},
    statusBox,
    h("div", {class: "feed"}, h("label", {for: "ix-feed", class: "label"}, `${ix.kind === "newznab" ? "Newznab" : "Torznab"} feed for the apps`),
      h("div", {class: "input-row"}, feedInput, copy)),
    h("dl", {class: "facts"}, facts));
}
