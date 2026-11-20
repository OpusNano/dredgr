// Search (docs/GUI.md screen 7; G7a, U-29): each indexer's part on screen the moment dredgr sends
// it: GET /search as server-sent events through fetch (the key as a header, which EventSource cannot
// send). GET /indexers names who is searched, so the status says who is still awaited.
//
// The URL holds the search (#/search?q=term&in=all|torrent|usenet|{id}&sort=-size&page=2); a URL
// with `q` (empty: the latest releases) searches. The last 5 finished searches are kept for the
// visit: Back shows one without asking the sites again (each query counts against their limits); the
// Search button always asks anew. Leaving, Stop or a new search stops reading one under way (dredgr
// finishes it, as for an app). Nothing moves as parts arrive (CLS 0): the status has fixed lines,
// releases are appended unless a column sorts them, pages of 50 (dredgr's answer is not paged).

import {api, BASE, events} from "../api.js";
import {headers} from "../auth.js";
import {h, icon, fill, when, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";

export const title = "Search";

const PAGE = 50;
const KEEP = 5;
const SCOPES = {all: "All indexers", torrent: "Torrent indexers", usenet: "Usenet indexers"};
const IDS = {torrent: "-2", usenet: "-1"}; // dredgr's names for every enabled indexer of a protocol
// Columns: key, header, class, the direction of a first click (1 ascending, -1 descending).
const COLUMNS = [
  ["title", "Title", "c-title", 1], ["indexer", "Indexer", "c-indexer", 1], ["size", "Size", "c-size num", -1],
  ["age", "Age", "c-age num", 1], ["peers", "Seeders", "c-peers num", -1], ["grabs", "Grabs", "c-grabs num", -1],
];
const SORTS = new Map(COLUMNS.map(c => [c[0], c[3]]));
// What became of an indexer: word, icon, class; `skip` were not asked.
const OUTCOME = {
  waiting: ["Waiting", null, "busy"],
  ok: ["Answered", "ok", "ok"],
  failed: ["Failed", "error", "danger"],
  timedOut: ["No answer in time", "warning", "warn"],
  backoff: ["Not asked: back-off", "off", "off", true],
  limit: ["Not asked: query limit", "off", "off", true],
  disabled: ["Not asked: switched off", "off", "off", true],
  stopped: ["Not waited for", "off", "off"],
};
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

const kept = new Map(); // key -> a finished search, the newest last
let ui = null; // the parts of the screen on show
let want = null; // what the URL asks for
let run = null; // the search on show
let again = false; // the Search button asked: search anew even when the URL names the same search
let indexers = []; // GET /indexers, for the choice and who is awaited
let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../search.css", import.meta.url).href, onload: done, onerror: done})));

function parse(query) {
  const sort = query.get("sort") || "";
  const scope = query.get("in") || "all";
  const page = Number.parseInt(query.get("page") || "1", 10);
  return {
    q: query.has("q") ? query.get("q") : null,
    in: Object.hasOwn(SCOPES, scope) || /^\d+$/.test(scope) ? scope : "all",
    sort: SORTS.has(sort.replace(/^-/, "")) ? sort : "",
    page: page >= 1 ? page : 1,
  };
}

function href(s) {
  const q = new URLSearchParams();
  if (s.q !== null) q.set("q", s.q);
  if (s.in !== "all") q.set("in", s.in);
  if (s.sort) q.set("sort", s.sort);
  if (s.page > 1) q.set("page", String(s.page));
  const qs = q.toString();
  return `#/search${qs ? `?${qs}` : ""}`;
}

const keyOf = s => JSON.stringify([s.q, s.in]);

// ---- the screen

export async function render({el, query, signal}) {
  want = parse(query);
  ui = null;
  again = false;
  [indexers] = await pending(el, Promise.all([api("indexers", {signal}), styled()]), skeleton);
  build(el, signal);
  signal.addEventListener("abort", () => {
    if (run && !run.end) stop(run, false);
    run = null;
  });
  show();
}

export function update({query}) {
  if (!ui) return false;
  const before = want;
  want = parse(query);
  if (again || keyOf(before) !== keyOf(want)) show();
  else draw(true);
  again = false;
  return true;
}

// The search the URL names: one kept from this visit, else a new one (none when `q` is absent).
function show() {
  ui.field.value = want.q ?? "";
  ui.scope.value = scopeOption(want.in);
  if (run && !run.end) stop(run, false);
  run = want.q === null ? null : kept.get(keyOf(want)) || begin(want);
  draw(true);
}

function scopeOption(scope) {
  if ([...ui.scope.options].some(o => o.value === scope)) return scope;
  // An id this page does not know (deleted meanwhile): offered as it is, dredgr says what it makes of it.
  ui.ones.append(h("option", {value: scope}, `Indexer ${scope}`));
  return scope;
}

function build(el, signal) {
  const field = h("input", {type: "search", id: "search-q", class: "input", name: "q", placeholder: "Search term",
    "aria-label": "Search term", "aria-keyshortcuts": "/", autocomplete: "off", spellcheck: "false", enterkeyhint: "search"});
  const ones = h("optgroup", {label: "One indexer"}, [...indexers].sort((a, b) => collate(a.name, b.name))
    .map(ix => h("option", {value: String(ix.id)}, ix.enable ? ix.name : `${ix.name} (disabled)`)));
  const scope = h("select", {id: "search-in", class: "input select", "aria-label": "Indexers to search"},
    Object.entries(SCOPES).map(([k, v]) => h("option", {value: k}, v)), indexers.length ? ones : null);
  const go = h("button", {type: "submit", class: "btn primary", id: "search-go"}, icon("search"), h("span", null, "Search"));
  const form = h("form", {class: "search-form", role: "search"},
    h("div", {class: "filter-box search-box"}, field, h("kbd", {class: "key-hint", "aria-hidden": "true"}, "/")), scope, go);
  form.addEventListener("submit", e => {
    e.preventDefault();
    const next = {...want, q: field.value.trim(), in: scope.value, page: 1};
    kept.delete(keyOf(next)); // the button always asks anew
    if (href(next) === location.hash) {
      want = next;
      show();
    } else {
      again = true;
      location.hash = href(next);
    }
  });

  const line = h("p", {class: "ss-line"});
  const more = h("p", {class: "ss-more muted"});
  const stopBtn = h("button", {type: "button", class: "btn", id: "search-stop"}, "Stop");
  stopBtn.addEventListener("click", () => {
    if (run && !run.end) stop(run, true);
    field.focus();
  });
  const partsBtn = h("button", {type: "button", class: "btn", id: "search-parts-btn", "aria-expanded": "false",
    "aria-controls": "search-parts", hidden: true}, h("span", null, "Indexers"), icon("chevron", "chev"));
  const parts = h("ul", {class: "parts", id: "search-parts", "aria-label": "Each indexer's outcome", hidden: true});
  partsBtn.addEventListener("click", () => {
    const open = partsBtn.getAttribute("aria-expanded") !== "true";
    partsBtn.setAttribute("aria-expanded", String(open));
    parts.hidden = !open;
    draw();
  });
  const status = h("div", {class: "search-status", id: "search-status"},
    h("div", {class: "ss-text"}, line, more), h("div", {class: "ss-buttons"}, stopBtn, partsBtn));
  const said = h("p", {class: "visually-hidden", "aria-live": "polite", id: "search-said"});

  const heads = COLUMNS.map(([key, label, cls]) => {
    const b = h("button", {type: "button", class: "sort"},
      h("span", null, label), icon("sort", "sort-icon"));
    b.addEventListener("click", () => {
      const [k, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), -1] : [want.sort, 1];
      // Its natural order first, then the reverse, then the order found again.
      const first = SORTS.get(key);
      const sort = k !== key ? (first === 1 ? key : `-${key}`) : dir === first ? (first === 1 ? `-${key}` : key) : "";
      want = {...want, sort, page: 1};
      history.replaceState(history.state, "", href(want));
      draw();
    });
    return h("th", {scope: "col", class: cls, "data-key": key}, b);
  });
  const tbody = h("tbody");
  const table = h("table", {class: "table rel-table", hidden: true},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[2].split(" ")[0]})), h("col", {class: "c-actions"})),
    h("thead", null, h("tr", null, heads, h("th", {scope: "col", class: "c-actions"}, h("span", {class: "visually-hidden"}, "Actions")))),
    tbody);
  const none = h("div", {class: "search-none", hidden: true});
  const pager = h("nav", {class: "pager", "aria-label": "Pages", hidden: true});
  const root = h("div", {class: "search"}, form, status, said, parts, h("div", {class: "rel-list"}, table, none, pager));
  if (!indexers.length) {
    // Nothing to search: one sentence and the way to add one.
    fill(root, h("div", {class: "search-none"}, h("h2", null, "No indexers to search yet"),
      h("p", {class: "muted"}, "Searches go to your indexers; add one first."),
      has("POST /indexers") ? h("p", {class: "empty-actions"}, h("a", {class: "btn primary", href: "#/add"}, icon("plus"), h("span", null, "Add indexer"))) : null));
  }
  el.replaceChildren(root);
  ui = {root, field, scope, ones, line, more, stopBtn, partsBtn, parts, said, heads, tbody, table, none, pager, drawn: null, empty: !indexers.length};

  // A row's copy button.
  tbody.addEventListener("click", async e => {
    const b = e.target.closest("[data-part=copy]");
    if (!b) return;
    try {
      await navigator.clipboard.writeText(b.dataset.link);
      b.title = "Copied";
      b.setAttribute("aria-label", "Copied");
      b.replaceChildren(icon("ok"));
    } catch (err) { /* refused: the download link itself can still be copied from its menu */ }
  });
  const onKey = e => {
    if (e.key !== "/" || e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target;
    if (t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
    if (document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    field.focus();
    field.select();
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => document.removeEventListener("keydown", onKey));
  // Typing is what the screen is for, where a keyboard is likely (a touch screen would open its own).
  if (!want.q && matchMedia("(hover: hover) and (pointer: fine)").matches) {
    setTimeout(() => { if (ui?.field === field && !signal.aborted) field.focus(); }, 0);
  }
}

// ---- a search

// Who is searched, as GET /search picks them: every enabled one, of a protocol, or the one named.
function awaited(scope) {
  const usenet = ix => ix.kind === "newznab";
  const these = /^\d+$/.test(scope) ? indexers.filter(ix => String(ix.id) === scope)
    : indexers.filter(ix => ix.enable && (scope === "all" || (scope === "usenet") === usenet(ix)));
  return new Map(these.map(ix => [ix.id, ix.name]));
}

function begin(s) {
  const r = {key: keyOf(s), q: s.q, in: s.in, started: performance.now(), at: Date.now(), ms: 0,
    waiting: awaited(s.in), parts: [], rows: [], end: null, problem: null, abort: new AbortController(), seq: 0};
  r.total = r.waiting.size;
  if (!r.total && !/^\d+$/.test(s.in)) {
    r.end = "nothing";
    return r;
  }
  say(`Searching ${plural(r.total, "indexer")}.`);
  stream(r);
  return r;
}

const tell = name => events.dispatchEvent(new CustomEvent(name));

async function stream(r) {
  const url = new URL("search", BASE);
  if (r.q) url.searchParams.set("query", r.q);
  if (r.in !== "all") url.searchParams.set("indexerIds", IDS[r.in] || r.in);
  let res;
  try {
    res = await fetch(url, {headers: {Accept: "text/event-stream", ...headers()}, signal: r.abort.signal, cache: "no-store", credentials: "omit"});
  } catch (e) {
    if (r.abort.signal.aborted) return;
    tell("unreachable");
    return finish(r, "cut", {title: "dredgr is not answering", detail: "The search could not be sent."});
  }
  tell("reachable");
  if (!res.ok) {
    let p = null;
    try { p = await res.json(); } catch (e) { /* the status says it */ }
    if (res.status === 401) return tell("unauthorized");
    return finish(r, "refused", {title: p?.title || `HTTP ${res.status}`, detail: p?.detail || ""});
  }
  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buf = "";
  try {
    for (;;) {
      const {value, done} = await reader.read();
      if (done) break;
      buf += value;
      for (let at = buf.indexOf("\n\n"); at >= 0; at = buf.indexOf("\n\n")) {
        const block = buf.slice(0, at);
        buf = buf.slice(at + 2);
        let name = "message";
        const data = [];
        for (const line of block.split("\n")) {
          if (line.startsWith("event:")) name = line.slice(6).trim();
          else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
        }
        if (name === "indexer") take(r, JSON.parse(data.join("\n")));
        else if (name === "end") return finish(r, "done");
      }
    }
  } catch (e) {
    if (r.abort.signal.aborted) return;
    if (e.name === "SyntaxError") return finish(r, "cut", {title: "Unreadable answer", detail: "A part of dredgr's answer is not valid JSON."});
  }
  if (r.abort.signal.aborted) return;
  tell("unreachable");
  finish(r, "cut", {title: "The connection to dredgr was cut", detail: "Not every indexer's part came."});
}

// One indexer's part: its releases appended in the indexer's order, with what sorting needs.
function take(r, part) {
  r.waiting.delete(part.id);
  r.parts.push(part);
  for (const rel of part.releases) {
    const age = Date.parse(rel.publishDate);
    // Text keys lower-cased once and compared by code point: a collator over 6,000 titles took 88 ms
    // to the next paint at 4x CPU (budget 100, U-29), this a third of it.
    r.rows.push({rel, part, n: r.rows.length, title: rel.title.toLowerCase(), indexer: part.name.toLowerCase(), size: rel.size,
      age: Number.isNaN(age) ? null : -age,
      peers: rel.seeders, grabs: rel.grabs});
  }
  if (r === run) soon();
}

function finish(r, end, problem = null) {
  r.end = end;
  r.problem = problem;
  r.ms = performance.now() - r.started;
  if (end === "done") {
    kept.delete(r.key);
    kept.set(r.key, r);
    while (kept.size > KEEP) kept.delete(kept.keys().next().value);
  }
  if (r !== run) return;
  const [first, second] = summary(r);
  say(end === "refused" ? `The search was refused: ${problem.detail || problem.title}` : `${first}. ${text(second)}`);
  draw();
}

// Stop: dredgr goes on with the search (an app may share it) and keeps its outcome; this page stops reading.
function stop(r, shown) {
  r.abort.abort();
  r.end = "stopped";
  r.ms = performance.now() - r.started;
  if (shown && r === run) {
    const [first, second] = summary(r);
    say(`${first}. ${text(second)}`);
    draw();
  }
}

function say(text) {
  if (ui) ui.said.textContent = text;
}

// ---- drawing

let frame = 0;
const soon = () => { frame ||= requestAnimationFrame(() => { frame = 0; if (ui) draw(); }); };

const secs = ms => ms < 10_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`;
// "2 h", "12 min", "45 s": how long until an indexer is asked again.
const span = s => s < 60 ? `${s} s` : s < 3600 ? `${Math.round(s / 60)} min` : s < 172800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86400)} d`;

// Names in a line: each isolated (a right-to-left name keeps its digits); past 20 (the tooltip's
// worth), how many more. The line itself shows what fits.
function names(label, list) {
  if (!list.length) return null;
  const shown = list.slice(0, 20).flatMap((n, i) => [i ? ", " : "", h("bdi", null, n)]);
  return [`${label}: `, shown, list.length > 20 ? ` and ${count(list.length - 20)} more` : ""];
}
const joined = parts => parts.filter(Boolean).flatMap((p, i) => i ? [" · ", p] : [p]);

// The status's two lines: what happened, then who failed or was not asked (or is still awaited).
function summary(r) {
  const answered = r.parts.length;
  const found = plural(r.rows.length, "release");
  if (r.end === "nothing") return [`No ${r.in === "all" ? "" : r.in + " "}indexer is enabled.`, ["Enable one on the Indexers screen to search it."]];
  if (r.end === "refused" || r.end === "cut" && !answered) return [r.problem.title, [r.problem.detail]];
  const by = k => r.parts.filter(p => p.status === k).map(p => p.name);
  const failed = names("Failed", [...by("failed"), ...by("timedOut")]);
  const skipped = names("Not asked", r.parts.filter(p => OUTCOME[p.status]?.[3]).map(p => p.name));
  const late = [...r.waiting.values()];
  const of = `${count(answered)} of ${plural(r.total, "indexer")} answered · ${found}`;
  if (!r.end) return [`Searching ${plural(r.total, "indexer")}… ${count(answered)} answered · ${found}`,
    joined([names("Waiting for", late), failed, skipped])];
  if (r.end === "stopped") return [`Stopped after ${secs(r.ms)}: ${of}`, joined([names("Not waited for", late), failed, skipped])];
  if (r.end === "cut") return [`${r.problem.title}: ${of}`, failed || skipped ? joined([failed, skipped]) : [r.problem.detail]];
  const some = r.parts.filter(p => p.releases.length).length;
  return [`${found} from ${count(some)} of ${plural(r.total || answered, "indexer")} in ${secs(r.ms)}`,
    failed || skipped ? joined([failed, skipped]) : [answered ? "Every indexer answered." : ""]];
}
const text = parts => h("span", null, parts).textContent;

function draw(top = false) {
  const {line, more, stopBtn, partsBtn, parts, table, none, pager} = ui;
  if (ui.empty) return;
  const r = run;
  const running = r && !r.end;
  ui.root.dataset.end = r ? r.end || "running" : "none"; // for the checks: what the status shows
  // Stop goes invisible, keeping its place: the Indexers button beside it does not move (CLS 0).
  stopBtn.classList.toggle("gone", !running);
  stopBtn.disabled = !running;
  partsBtn.hidden = !r || !r.total && !r.parts.length;
  stopBtn.hidden = partsBtn.hidden;
  if (!r) {
    fill(line, h("span", {class: "ss-words quiet"}, "Search every indexer at once."));
    fill(more, "Leave it empty for the latest releases.");
    more.title = "";
  } else {
    const [first, second] = summary(r);
    const bad = r.end === "refused" || r.end === "cut" ? "danger" : r.parts.some(p => p.status === "failed" || p.status === "timedOut") ? "warn"
      : r.end === "stopped" || r.end === "nothing" || r.parts.some(p => OUTCOME[p.status]?.[3]) ? "off" : "ok";
    fill(line, running ? h("span", {class: "spinner", "aria-hidden": "true"}) : icon({ok: "ok", warn: "warning", danger: "error", off: "notice"}[bad], `ss-icon ${bad}`),
      h("span", {class: "ss-words"}, first),
      r.end === "done" && Date.now() - r.at > 60_000 ? h("span", {class: "muted ss-when"}, " · searched ", when(new Date(r.at).toISOString())) : null);
    fill(more, second);
    more.title = more.textContent;
  }
  if (!parts.hidden) drawParts(r);

  // The releases: the page asked for, in the order found or sorted.
  const rows = r ? sorted(r) : [];
  const pages = Math.max(1, Math.ceil(rows.length / PAGE));
  const page = Math.min(want.page, pages);
  const first = (page - 1) * PAGE;
  const slice = rows.slice(first, first + PAGE);
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), "descending"] : [want.sort, "ascending"];
  for (const th of ui.heads) {
    const on = th.dataset.key === key;
    if (on) th.setAttribute("aria-sort", dir);
    else th.removeAttribute("aria-sort");
    const arrow = on ? (dir === "ascending" ? "up" : "down") : "sort";
    if (th.dataset.arrow !== arrow) {
      th.querySelector(".sort-icon").replaceWith(icon(arrow, "sort-icon"));
      th.dataset.arrow = arrow;
    }
  }
  // Only when the page's rows changed (a part arriving after a full first page changes nothing on it).
  const drawn = ui.drawn;
  if (!drawn || drawn.length !== slice.length || slice.some((x, i) => drawn[i] !== x)) {
    fill(ui.tbody, slice.map(row));
    ui.drawn = slice;
  }
  table.hidden = !rows.length;
  none.hidden = !(r && r.end && !rows.length && r.parts.length);
  if (!none.hidden) fill(none, h("p", null, r.q ? ["No releases found for “", h("bdi", null, r.q), "”."] : "No releases found."));
  pager.hidden = pages === 1;
  if (pages > 1) {
    const link = (p, text, rel) => p >= 1 && p <= pages
      ? h("a", {class: "btn", href: href({...want, page: p}), rel}, text)
      : h("span", {class: "btn", "aria-disabled": "true"}, text);
    fill(pager, link(page - 1, "Previous", "prev"),
      h("span", {class: "muted"}, `${count(first + 1)}–${count(first + slice.length)} of ${count(rows.length)}`),
      link(page + 1, "Next", "next"));
  }
  if (top && want.page > 1) ui.table.scrollIntoView({block: "start"});
}

function sorted(r) {
  if (!want.sort) return r.rows;
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), -1] : [want.sort, 1];
  const text = key === "title" || key === "indexer";
  // Unknown values (a usenet release's peers) last either way; ties in the order found.
  return [...r.rows].sort((a, b) => {
    const x = a[key], y = b[key];
    if (x == null || y == null) return (x == null) - (y == null) || a.n - b.n;
    return dir * (text ? (x < y ? -1 : x > y ? 1 : 0) : x - y) || a.n - b.n;
  });
}

// Each indexer's outcome: problems first, then the awaited, then those that answered.
function drawParts(r) {
  const RANK = {failed: 0, timedOut: 1, backoff: 2, limit: 3, disabled: 4, stopped: 5, waiting: 6, ok: 7};
  const left = r ? [...r.waiting].map(([id, name]) => ({id, name, status: r.end ? "stopped" : "waiting", releases: [], late: true})) : [];
  const all = [...(r?.parts || []), ...left].sort((a, b) => RANK[a.status] - RANK[b.status] || collate(a.name, b.name));
  fill(ui.parts, all.map(p => {
    const [word, ic, cls] = OUTCOME[p.status] || [p.status, "notice", "off"];
    const detail = p.status === "ok" ? (p.releases.length ? plural(p.releases.length, "release") : "No releases")
      : p.retryAfterSeconds != null && OUTCOME[p.status]?.[3] ? `asked again in ${span(p.retryAfterSeconds)}` : p.message || "";
    return h("li", {class: "part", "data-id": String(p.id), "data-status": p.status},
      h("span", {class: `status ${cls}`}, ic ? icon(ic) : h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, word)),
      h("a", {class: "part-name", href: `#/indexers/${p.id}`, dir: "auto"}, p.name),
      h("span", {class: "part-detail muted", dir: "auto"}, detail),
      h("span", {class: "part-ms muted"}, p.late || OUTCOME[p.status]?.[3] ? "—" : secs(p.elapsedMs)));
  }));
}

// ---- a release's row: a clone of one built once, filled in

const UNITS = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
function bytes(n) {
  if (n == null || n < 0) return "—";
  let i = 0;
  while (n >= 1024 && i < UNITS.length - 1) { n /= 1024; i++; }
  return `${i && n < 100 ? n.toFixed(1) : Math.round(n)} ${UNITS[i]}`;
}
// Only web addresses become links: a site's text could hold any scheme (javascript: among them).
function web(u, schemes = ["http:", "https:"]) {
  try { return u && schemes.includes(new URL(u).protocol) ? u : null; } catch (e) { return null; }
}
const COPY = !!navigator.clipboard && window.isSecureContext;

let shape = null;
function row(x) {
  const {rel, part} = x;
  shape ||= h("tr", null,
    h("td", {class: "c-title"}, h("span", {class: "rel-title", dir: "auto"}), h("span", {class: "rel-meta muted"})),
    h("td", {class: "c-indexer"}, h("bdi")), h("td", {class: "c-size num"}), h("td", {class: "c-age num"}),
    h("td", {class: "c-peers num"}), h("td", {class: "c-grabs num"}), h("td", {class: "c-actions"}));
  const tr = shape.cloneNode(true);
  const [title, ix, size, age, peers, grabs, actions] = tr.children;
  const info = web(rel.infoUrl);
  const name = info ? h("a", {class: "rel-title row-link", dir: "auto", href: info, target: "_blank", rel: "noopener noreferrer"}) : title.firstChild;
  name.textContent = rel.title;
  name.title = rel.title;
  if (info) title.firstChild.replaceWith(name);
  const torrent = part.protocol === "torrent";
  const peerText = !torrent || rel.seeders == null ? "—" : count(rel.seeders);
  if (torrent && rel.leechers != null) peers.title = `${plural(rel.seeders ?? 0, "seeder")}, ${plural(rel.leechers, "leecher")}`;
  const ageCell = x.age == null ? "—" : when(rel.publishDate);
  title.lastChild.append(h("bdi", null, part.name), ` · ${bytes(rel.size)} · `, x.age == null ? "—" : when(rel.publishDate),
    torrent && rel.seeders != null ? ` · ${plural(rel.seeders, "seeder")}` : "");
  ix.firstChild.textContent = part.name;
  ix.title = part.name;
  size.textContent = bytes(rel.size);
  age.append(ageCell);
  peers.textContent = peerText;
  grabs.textContent = rel.grabs == null ? "—" : count(rel.grabs);
  // The file through dredgr (as the apps grab it), or the magnet link; copying gives what the apps get.
  const magnet = web(rel.magnetUrl, ["magnet:"]);
  const file = web(rel.downloadUrl);
  if (magnet) {
    actions.append(h("a", {class: "btn icon-btn", href: magnet, "aria-label": "Open the magnet link", title: "Magnet link"}, icon("download")));
  } else if (file) {
    actions.append(h("a", {class: "btn icon-btn", href: file, download: `${rel.title}.${torrent ? "torrent" : "nzb"}`,
      "aria-label": "Download", title: "Download"}, icon("download")));
  }
  if (file && COPY) {
    actions.append(h("button", {type: "button", class: "btn icon-btn", "data-part": "copy", "data-link": file,
      "aria-label": "Copy the download link", title: "Copy the download link"}, icon("copy")));
  }
  return tr;
}

function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "search", "aria-busy": "true"},
    h("div", {class: "search-form"}, h("div", {class: "filter-box search-box skeleton-box"}), h("div", {class: "skeleton-box scope-skeleton"})),
    h("div", {class: "search-status"}, h("div", {class: "ss-text"}, h("p", {class: "ss-line"}, bar()), h("p", {class: "ss-more"}))));
}

// The palette: stop a search under way, or start a new one.
export function commands() {
  const out = [{label: "New search", icon: "search", keywords: "find release query", run: () => { ui?.field.focus(); ui?.field.select(); }}];
  if (run && !run.end) out.unshift({label: "Stop the search", icon: "close", keywords: "cancel abort", run: () => ui?.stopBtn.click()});
  return out;
}

