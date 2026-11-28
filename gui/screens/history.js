// History (docs/GUI.md screen 8; G8a, U-35): what the indexers were asked, newest first: every
// search, RSS sync and grab that counted against a site's limits (GET /history), who asked, what
// came of it, how long it took; for a search that found nothing, the site's last answer (a true
// "nothing found" told from a login page). Styles: history.css.
//
// The server pages it (`before`: the `next` of the page before; 50 a page): the URL holds the
// filters the API takes (indexer, event, outcome) and the page, #/history/{entryId}?in=3&event=rss
// &ok=no&before=812. No total and no way to the newer page is given: "Newer" is known only for a
// page reached through Older this visit (else "Newest"). No sort: a page is a slice of time.
// The first page is read again every 30 s while the tab shows (no event stream: Known gaps).
// Stats (stats.js, G8b) is the other view of it: the tabs above both.

import {api} from "../api.js";
import {h, icon, fill, when, clock, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";
import {categoryName} from "../categories.js";

export const title = "History";

const PAGE = 50;
const EVERY = 30_000;
const EVENTS = {"": "All", query: "Searches", rss: "RSS", grab: "Grabs"};
const EVENT = {query: "Search", rss: "RSS sync", grab: "Grab"};
const OUTCOMES = {"": "Any outcome", yes: "Worked", no: "Failed"};
const KINDS = {search: "Search", tvsearch: "TV search", movie: "Movie search", music: "Music search", book: "Book search"};
const UPSTREAM = {asked: "Contacted", shared: "Shared: an identical search under way or just done answered both",
  none: "Not asked: answered by dredgr (a page the site does not have, a magnet or redirect handed out)"};
// The feed parameters shown in words; any other is shown under its own name.
const WORDS = {imdbid: "IMDb", tvdbid: "TVDB", tmdbid: "TMDB", tvmazeid: "TVmaze", rid: "TVRage", traktid: "Trakt",
  doubanid: "Douban", artist: "Artist", album: "Album", label: "Label", track: "Track", year: "Year", genre: "Genre",
  author: "Author", title: "Title", publisher: "Publisher", offset: "From", limit: "Limit"};
const QUIET = new Set(["t", "q", "cat", "season", "ep", "apikey", "extended"]);

let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../history.css", import.meta.url).href, onload: done, onerror: done})));

let ui = null; // the parts of the screen on show
let want = null; // what the URL asks for
let names = new Map(); // indexer id -> name (GET /indexers)
let page = null; // {key, entries, next} on show
let reading = null; // the page read under way: {key, abort}
const newer = new Map(); // "filters|before" -> the `before` of the page that gave it as `next` ("": the first)
const single = new Map(); // entry id -> an entry read alone (a link to one not on the page)

function parse(params, query) {
  const id = params[0];
  const num = k => /^\d+$/.test(query.get(k) || "") ? query.get(k) : "";
  return {
    id: id === undefined ? null : /^\d+$/.test(id) ? Number(id) : NaN,
    in: num("in"),
    event: Object.hasOwn(EVENTS, query.get("event")) ? query.get("event") : "",
    ok: Object.hasOwn(OUTCOMES, query.get("ok")) ? query.get("ok") : "",
    before: num("before"),
  };
}

function href(s) {
  const q = new URLSearchParams();
  for (const k of ["in", "event", "ok", "before"]) if (s[k]) q.set(k, s[k]);
  const qs = q.toString();
  return `#/history${s.id === null ? "" : `/${s.id}`}${qs ? `?${qs}` : ""}`;
}

const filters = s => `${s.in}|${s.event}|${s.ok}`;
const keyOf = s => `${filters(s)}|${s.before}`;
const filtered = s => !!(s.in || s.event || s.ok);

function read(s, signal) {
  return api("history", {signal, query: {indexerIds: s.in, events: s.event, successful: s.ok && String(s.ok === "yes"),
    before: s.before, limit: PAGE}});
}

// ---- the screen ----------------------------------------------------------------------------------

export async function render({el, params, query, signal}) {
  want = parse(params, query);
  ui = null;
  page = null;
  const ixs = has("GET /indexers") ? api("indexers", {signal}) : Promise.resolve([]);
  const [[list, first]] = await pending(el, Promise.all([Promise.all([ixs, read(want, signal)]), styled()]), skeleton);
  names = new Map(list.map(ix => [ix.id, ix.name]));
  page = {key: keyOf(want), ...first};
  if (first.next !== null) newer.set(`${filters(want)}|${first.next}`, want.before);
  build(el, signal);
  draw();
  poll(signal);
}

export function update({params, query}) {
  if (!ui) return false;
  const was = want;
  want = parse(params, query);
  if (keyOf(want) !== page.key) load();
  draw(was.id !== want.id ? was.id : undefined);
  return true;
}

// Reads the page the URL names; the rows on show stay (marked busy) until it comes: nothing jumps.
async function load(quiet = false) {
  const key = keyOf(want);
  if (reading?.key === key) return;
  reading?.abort.abort();
  const abort = new AbortController();
  const stop = () => abort.abort();
  ui.signal.addEventListener("abort", stop);
  reading = {key, abort};
  if (!quiet) ui.table.setAttribute("aria-busy", "true");
  const s = want;
  try {
    const got = await read(s, abort.signal);
    if (got.next !== null) newer.set(`${filters(s)}|${got.next}`, s.before);
    page = {key, ...got, error: null};
  } catch (e) {
    if (e.name === "AbortError") return;
    if (quiet) return; // a poll: the shell says when dredgr does not answer; the rows stay
    page = {key, entries: [], next: null, error: e};
  } finally {
    ui?.signal.removeEventListener("abort", stop);
    if (reading?.abort === abort) reading = null;
  }
  if (!ui || keyOf(want) !== key) return;
  ui.table.removeAttribute("aria-busy");
  draw();
}

function poll(signal) {
  let timer = 0, at = Date.now();
  const run = () => {
    clearTimeout(timer);
    if (document.visibilityState === "visible" && !want.before && !page.error) {
      at = Date.now();
      page = {...page, key: ""}; // read again even though the URL is the same
      load(true);
    }
    timer = setTimeout(run, EVERY);
  };
  timer = setTimeout(run, EVERY);
  const onVisible = () => { if (document.visibilityState === "visible" && Date.now() - at >= EVERY) run(); };
  document.addEventListener("visibilitychange", onVisible);
  signal.addEventListener("abort", () => {
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", onVisible);
  });
}

const COLUMNS = [["When", "c-when"], ["Indexer", "c-indexer"], ["Event", "c-event"], ["Request", "c-request"],
  ["Outcome", "c-outcome"], ["Time", "c-time"]];

function table(body) {
  return h("table", {class: "table hist-table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[1]}))),
    h("thead", null, h("tr", null, COLUMNS.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
    h("tbody", null, body));
}

// The two views of the history (also in stats.js).
const views = () => has("GET /stats") ? h("nav", {class: "view-tabs", "aria-label": "History views"},
  h("a", {href: "#/history", "aria-current": "page"}, "Entries"), h("a", {href: "#/stats"}, "Stats")) : null;

function segments(label, words, key) {
  const buttons = Object.entries(words).map(([k, text]) => {
    const b = h("button", {type: "button", class: "segment", "data-value": k}, text);
    b.addEventListener("click", () => refine({[key]: k}));
    return b;
  });
  return {buttons, el: h("div", {class: "segmented", role: "group", "aria-label": label}, buttons)};
}

// A filter changed: the URL replaced (no history entry each), the newest page of the new filters.
function refine(change) {
  want = {...want, before: "", ...change};
  history.replaceState(history.state, "", href(want));
  load();
  draw();
}

function build(el, signal) {
  const indexer = h("select", {id: "hist-indexer", class: "input select", "aria-label": "Indexer"},
    h("option", {value: ""}, "All indexers"),
    [...names].sort((a, b) => a[1].localeCompare(b[1], "en")).map(([id, name]) => h("option", {value: String(id)}, name)));
  indexer.addEventListener("change", () => refine({in: indexer.value}));
  const events = segments("Event", EVENTS, "event");
  const outcomes = segments("Outcome", OUTCOMES, "ok");
  const tbody = h("tbody");
  const tbl = table([]);
  tbl.querySelector("tbody").replaceWith(tbody);
  const none = h("div", {class: "ix-none", hidden: true});
  const pager = h("nav", {class: "pager", "aria-label": "Pages"});
  const detail = h("aside", {class: "ix-detail", id: "hist-detail", "aria-labelledby": "hist-detail-title", hidden: true});
  const root = h("div", {class: "ix hist"},
    h("div", {class: "hist-list"}, views(),
      h("div", {class: "toolbar"}, names.size ? indexer : null, events.el, outcomes.el),
      tbl, none, pager),
    detail);
  el.replaceChildren(root);
  ui = {root, indexer, events: events.buttons, outcomes: outcomes.buttons, table: tbl, tbody, none, pager, detail, signal, shown: null};

  // A row's whole width opens it (its request is the link, for the keyboard and new tabs).
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    if (!tr || e.target.closest("a, button") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.key !== "Escape" || want.id === null || e.defaultPrevented || document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    location.hash = href({...want, id: null});
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => {
    document.removeEventListener("keydown", onKey);
    reading?.abort.abort();
    reading = null;
    if (ui?.root === root) ui = null;
  });
}

function draw(closed) {
  const {indexer, events, outcomes, tbody, none, pager} = ui;
  if (indexer.value !== want.in) indexer.value = names.has(Number(want.in)) ? want.in : "";
  for (const b of events) b.setAttribute("aria-pressed", String(b.dataset.value === want.event));
  for (const b of outcomes) b.setAttribute("aria-pressed", String(b.dataset.value === want.ok));
  // The page on show is the one asked for, or the last one while it comes.
  const entries = page.entries;
  const f = document.activeElement;
  const keep = tbody.contains(f) ? f.closest("tr")?.dataset.id : null;
  fill(tbody, entries.map(row));
  if (keep) tbody.querySelector(`tr[data-id="${keep}"] a`)?.focus({preventScroll: true});
  // Only the page asked for says "none": while another comes, an empty old one (the filters just
  // cleared) is not "nothing asked yet" (that hid the toolbar and lost the focus put there).
  const current = page.key === keyOf(want);
  const empty = current && !entries.length && !page.error && !filtered(want) && !want.before;
  ui.root.querySelector(".toolbar").hidden = empty;
  ui.table.hidden = !entries.length;
  none.hidden = !!entries.length;
  if (page.error) {
    const retry = h("button", {type: "button", class: "btn"}, h("span", null, "Try again"));
    retry.addEventListener("click", () => { page = {...page, key: ""}; load(); });
    fill(none, h("h2", null, "History could not be loaded"), h("p", {dir: "auto"}, page.error.kind === "unreachable" ? "dredgr is not answering." : page.error.message), retry);
  } else if (empty) {
    fill(none, h("h2", null, "Nothing asked yet"),
      h("p", {class: "muted"}, "Searches, RSS syncs and grabs sent to your indexers appear here."),
      has("GET /search") ? h("p", {class: "empty-actions"}, h("a", {class: "btn primary", href: "#/search"}, h("span", null, "Search"))) : null);
  } else if (!entries.length && current) {
    const clear = h("button", {type: "button", class: "btn"}, "Clear filters");
    clear.addEventListener("click", () => { refine({in: "", event: "", ok: ""}); ui.events[0].focus(); });
    fill(none, want.before ? [h("h2", null, "No older entries"), h("a", {class: "btn", href: href({...want, before: "", id: null})}, "Newest entries")]
      : [h("h2", null, "No entry matches these filters"), clear]);
  }
  const back = newer.get(keyOf(want));
  const link = (s, text, rel) => s === null ? h("span", {class: "btn", "aria-disabled": "true"}, text)
    : h("a", {class: "btn", href: href({...want, id: null, before: s}), rel}, text);
  pager.hidden = !want.before && page.next === null;
  // "Newer" without a known page before this one goes to the newest (U-35: no way back is given).
  fill(pager, link(!want.before ? null : back ?? "", "Newer", back === undefined ? null : "prev"),
    link(page.next === null ? null : String(page.next), "Older", "next"), // the buttons first: the times' width moves neither
    h("span", {class: "muted"}, entries.length ? [clock(entries[0].at), " – ", clock(entries.at(-1).at)] : ""));
  drawDetail(closed);
}

// ---- a row ----------------------------------------------------------------------------------------

const nameOf = id => names.get(id) ?? `Indexer ${id}`;

function ms(n) {
  return n < 1000 ? `${count(n)} ms` : n < 10_000 ? `${(n / 1000).toFixed(1)} s` : n < 120_000 ? `${Math.round(n / 1000)} s` : `${Math.round(n / 60_000)} min`;
}

// What was asked, in words: the terms (or the release's title for a grab) and what narrowed them.
function request(e) {
  if (e.event === "grab") return [e.query || null, []];
  const p = new URLSearchParams(e.query);
  const more = [];
  const s = p.get("season"), ep = p.get("ep");
  if (s || ep) more.push(s && ep && /^\d+$/.test(s) && /^\d+$/.test(ep) ? `S${s.padStart(2, "0")}E${ep.padStart(2, "0")}` : [s && `Season ${s}`, ep && `Episode ${ep}`].filter(Boolean).join(" "));
  for (const [k, v] of p) if (!QUIET.has(k) && v) more.push(`${WORDS[k] || k} ${k === "imdbid" && /^\d+$/.test(v) ? `tt${v.padStart(7, "0")}` : v}`);
  const cats = (p.get("cat") || "").split(",").filter(Boolean);
  if (cats.length) more.push(cats.slice(0, 2).map(c => categoryName(Number(c))).join(", ") + (cats.length > 2 ? ` +${cats.length - 2}` : ""));
  return [p.get("q") || null, more];
}

function outcome(e) {
  if (!e.successful) return ["danger", "error", "Failed", e.error || (e.status ? `HTTP ${e.status}` : "")];
  if (e.event === "grab") return ["ok", "ok", "Release sent", ""];
  return e.results ? ["ok", "ok", plural(e.results, "release"), ""] : ["off", "notice", "Nothing found", ""];
}

function row(e) {
  const [terms, more] = request(e);
  const [cls, ic, word, why] = outcome(e);
  const main = terms ? h("bdi", null, e.event === "grab" ? terms : `“${terms}”`)
    : h("span", {class: "muted"}, e.event === "rss" ? "Latest releases" : e.event === "grab" ? "No title given" : "No terms");
  const selected = e.id === want.id;
  return h("tr", {"data-id": String(e.id), class: selected ? "selected" : null},
    h("td", {class: "c-when"}, clock(e.at)),
    h("td", {class: "c-indexer", title: nameOf(e.indexerId)}, h("bdi", null, nameOf(e.indexerId))),
    h("td", {class: "c-event"}, EVENT[e.event] || e.event),
    h("td", {class: "c-request"},
      h("a", {class: "row-link", href: href({...want, id: e.id}), "aria-current": selected ? "true" : null, title: terms || null}, main,
        more.length ? h("span", {class: "muted"}, ` · ${more.join(" · ")}`) : null),
      h("span", {class: "hist-meta muted"}, h("span", null, clock(e.at)), " · ", h("bdi", null, nameOf(e.indexerId)), " · ",
        h("span", null, EVENT[e.event] || e.event), " · ", h("span", null, ms(e.elapsedMs))),
      why ? h("span", {class: "hist-why muted", dir: "auto"}, why) : null),
    h("td", {class: "c-outcome", title: why || null}, h("span", {class: `status ${cls}`}, icon(ic), h("span", null, word),
      why ? h("span", {class: "muted status-why"}, ` · ${why}`) : null)),
    h("td", {class: "c-time num"}, ms(e.elapsedMs)));
}

// ---- an entry's detail, beside the list (a phone: alone) --------------------------------------------

function drawDetail(closed) {
  const {detail, root} = ui;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  const e = open ? page.entries.find(x => x.id === want.id) || single.get(want.id) : null;
  const state = !open ? "" : e ? "shown" : Number.isNaN(want.id) ? "missing" : single.has(want.id) ? "missing" : "reading";
  const was = ui.shown || {};
  if (was.id === want.id && was.e === e && was.state === state) return;
  ui.shown = {id: want.id, e, state};
  if (!open) {
    fill(detail);
    if (closed !== undefined) (ui.tbody.querySelector(`tr[data-id="${closed}"] a`) || ui.tbody.querySelector("a"))?.focus();
    return;
  }
  if (state === "reading") readOne(want.id);
  const to = href({...want, id: null});
  const head = h("h2", {id: "hist-detail-title", tabindex: "-1"}, e ? EVENT[e.event] || e.event : state === "reading" ? "Reading…" : "Not found");
  fill(detail, h("a", {class: "back-link", href: to}, h("span", null, "All entries")),
    h("div", {class: "detail-head"}, head, h("a", {class: "btn icon-btn detail-close", href: to, "aria-label": "Close the details"}, icon("close"))),
    e ? body(e) : state === "missing" ? h("p", {class: "detail-body"}, "No entry has this id: it may be older than the history keeps, or its indexer deleted.") : null);
  if (was.id === want.id) return; // the same entry, arrived: the focus stays where it is
  if (matchMedia("(max-width: 767.98px)").matches) scrollTo({top: 0});
  head.focus({preventScroll: true});
}

// A link to an entry not on the page: read alone (the entries older than the next id, one).
async function readOne(id) {
  try {
    const got = await api("history", {signal: ui.signal, query: {before: id + 1, limit: 1}});
    single.set(id, got.entries[0]?.id === id ? got.entries[0] : null);
  } catch (e) {
    if (e.name === "AbortError") return;
    single.set(id, null);
  }
  if (ui && want.id === id) drawDetail();
}

function body(e) {
  const p = new URLSearchParams(e.event === "grab" ? "" : e.query);
  const [cls, ic, word, why] = outcome(e);
  const fact = (k, v) => v == null || v === "" ? null : h("div", {class: "fact"}, h("dt", null, k), h("dd", null, v));
  const [terms, more] = request(e);
  const via = e.route === "search" ? "dredgr's Search" : "the indexer's feed";
  const fix = !e.successful && has("GET /indexers") ? h("a", {class: "btn", href: `#/indexers/${e.indexerId}`}, h("span", null, "Open the indexer")) : null;
  const again = has("GET /search") && e.event !== "grab" && p.get("q")
    ? h("a", {class: "btn", href: `#/search?${new URLSearchParams({q: p.get("q"), in: String(e.indexerId)})}`}, h("span", null, "Search again")) : null;
  const a = e.answer;
  return h("div", {class: "detail-body"},
    h("div", {class: `detail-status${cls === "danger" ? " tone-danger" : ""}`},
      h("span", {class: `status ${cls}`}, icon(ic), h("span", null, word)),
      why ? h("p", {class: "reason", dir: "auto"}, why) : null),
    h("div", {class: "detail-buttons hist-acts"}, fix, again,
      h("a", {class: "btn", href: href({in: String(e.indexerId), event: "", ok: "", before: "", id: null})}, h("span", null, "This indexer's entries"))),
    h("dl", {class: "facts"},
      fact("When", [clock(e.at), " · ", when(e.at)]),
      fact("Indexer", has("GET /indexers") ? h("a", {href: `#/indexers/${e.indexerId}`}, h("bdi", null, nameOf(e.indexerId))) : nameOf(e.indexerId)),
      fact("Asked by", e.source ? [h("bdi", null, e.source), ` through ${via}`] : e.route === "search" ? "You, in dredgr's Search"
        : "A client that gave no name, through the indexer's feed"),
      e.event === "grab" ? fact("Release", terms && h("bdi", null, terms.split(/(?<=[._])/).flatMap((w, i) => i ? [h("wbr"), w] : [w])))
        : [fact("Kind", KINDS[p.get("t")] || p.get("t")), fact("Terms", terms && h("bdi", null, terms)), fact("Narrowed by", more.join(" · "))],
      fact("Results", e.results == null ? null : count(e.results)),
      fact("Time", ms(e.elapsedMs)),
      fact("Site", UPSTREAM[e.upstream] || e.upstream),
      fact("HTTP status", e.status == null ? null : String(e.status)),
      e.event === "grab" ? null : fact("Sent as", h("span", {class: "mono"}, e.query))),
    a && h("section", {class: "hist-answer", "aria-labelledby": "hist-answer-title"},
      h("h3", {id: "hist-answer-title"}, "The site's answer"),
      h("p", {class: "muted"}, `HTTP ${a.status}${a.contentType ? `, ${a.contentType}` : ""}, ${plural(a.bytes, "byte")}. `,
        "A results page without releases is a true “nothing found”; a login or error page means the indexer needs attention."),
      h("pre", {class: "hist-excerpt", tabindex: "0", "aria-label": "The answer's start"}, a.excerpt)));
}

function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "ix hist", "aria-busy": "true"},
    h("div", {class: "hist-list"}, views(),
      h("div", {class: "toolbar"}, h("div", {class: "skeleton-box hist-skel-select"}), h("div", {class: "segmented skeleton-box hist-skel-seg"})),
      table(Array.from({length: 8}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[1]}, bar())))))));
}

// The palette: the failures alone, every entry again, the newest page, closing the detail.
export function commands() {
  if (!ui) return [];
  const out = [];
  if (has("GET /stats")) out.push({label: "History stats", keywords: "statistics numbers counts failures times", group: "View", run: () => { location.hash = "#/stats"; }});
  if (want.ok !== "no") out.push({label: "Show failures only", keywords: "failed errors history", group: "View", run: () => refine({ok: "no"})});
  if (filtered(want)) out.push({label: "Clear the history filters", keywords: "reset all entries", group: "View", run: () => refine({in: "", event: "", ok: ""})});
  if (want.before) out.push({label: "Newest entries", keywords: "first page latest", group: "View", run: () => { location.hash = href({...want, before: "", id: null}); }});
  if (want.id !== null) out.push({label: "Close the details", keywords: "back", group: "View", run: () => { location.hash = href({...want, id: null}); }});
  return out;
}
