// Search (docs/GUI.md screen 7; G7a, U-29): each indexer's part on screen the moment dredgr sends
// it: GET /search as server-sent events through fetch (the key as a header, which EventSource cannot
// send). Its `start` event names who is searched, so the status says who is still awaited.
//
// The URL holds the search (#/search?q=term&in=all|torrent|usenet|{id},{id}&type=tv&season=1&cats=5000&limit=100,
// then &find=text&from={id}&cat=5040&sort=-size&page=2 narrowing what came, &rel=3.1 the release open); a URL with `q` (empty:
// the latest releases) searches. G7b (U-31): the options, the narrowing, More (the next releases). The last 5 finished searches are kept for the
// visit: Back shows one without asking the sites again (each query counts against their limits); the
// Search button always asks anew. Leaving, Stop or a new search stops reading one under way (dredgr
// finishes it, as for an app). Nothing moves as parts arrive (CLS 0): the status has fixed lines,
// releases are appended unless a column sorts them, pages of 50 (dredgr's answer is not paged).

import {api, BASE, events} from "../api.js";
import {headers} from "../auth.js";
import {h, icon, fill, when, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";
import {categories, categoryName} from "../categories.js";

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
// The search types (GUI name: words, the API's `type`), each type's fields and its ids (the API's names).
const TYPES = {tv: ["TV", "tvsearch"], movie: ["Movies", "movie"], music: ["Music", "music"], book: ["Books", "book"]};
const FIELDS = {tv: ["season", "episode", "year", "genre"], movie: ["year", "genre"],
  music: ["artist", "album", "label", "track", "year", "genre"], book: ["author", "title", "publisher", "year", "genre"]};
const REFS = {tv: ["tvdbId", "imdbId", "tmdbId", "tvMazeId", "traktId", "rId", "doubanId"], movie: ["imdbId", "tmdbId", "traktId", "doubanId"]};
const WORDS = {season: "Season", episode: "Episode", year: "Year", genre: "Genre", artist: "Artist", album: "Album",
  label: "Record label", track: "Track", author: "Author", title: "Book title", publisher: "Publisher", tvdbId: "TheTVDB",
  imdbId: "IMDb", tmdbId: "TMDb", tvMazeId: "TVmaze", traktId: "Trakt", rId: "TVRage", doubanId: "Douban"};
const fieldsOf = type => [...REFS[type] || [], ...FIELDS[type] || []];
const top = n => n - n % 1000;
// A release name with a break chance after each dot, dash and underscore; a value with no-break spaces.
const breaks = t => t.split(/(?<=[.\-_])/).flatMap((w, i) => i ? [h("wbr"), w] : [w]);
const nb = t => t.replace(/ /g, "\u00a0");
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;

const kept = new Map(); // key -> a finished search, the newest last
let ui = null; // the parts of the screen on show
let want = null; // what the URL asks for
let run = null; // the search on show
let again = false; // the Search button asked: search anew even when the URL names the same search
let indexers = []; // GET /indexers, for the choice
let sheet = null;
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../search.css", import.meta.url).href, onload: done, onerror: done})));

function parse(query) {
  const sort = query.get("sort") || "";
  const scope = query.get("in") || "all";
  const page = Number.parseInt(query.get("page") || "1", 10);
  const type = Object.hasOwn(TYPES, query.get("type")) ? query.get("type") : "";
  const fields = {};
  for (const k of fieldsOf(type)) {
    const v = query.get(k)?.trim();
    if (v) fields[k] = v;
  }
  const num = k => /^\d+$/.test(query.get(k)) ? query.get(k) : "";
  return {
    q: query.has("q") ? query.get("q") : null,
    in: Object.hasOwn(SCOPES, scope) ? scope : /^\d+(,\d+)*$/.test(scope) ? [...new Set(scope.split(","))].sort((a, b) => a - b).join(",") : "all",
    type, fields,
    cats: [...new Set((query.get("cats") || "").split(",").filter(c => /^\d+$/.test(c)).map(Number))].sort((a, b) => a - b),
    limit: Number(num("limit")) || null,
    find: query.get("find") || "", from: num("from"), cat: num("cat"),
    sort: SORTS.has(sort.replace(/^-/, "")) ? sort : "",
    page: page >= 1 ? page : 1,
    rel: /^\d+\.\d+$/.test(query.get("rel")) ? query.get("rel") : "",
  };
}

function href(s) {
  const q = new URLSearchParams();
  if (s.q !== null) q.set("q", s.q);
  if (s.in !== "all") q.set("in", s.in);
  if (s.type) q.set("type", s.type);
  for (const [k, v] of Object.entries(s.fields)) q.set(k, v);
  if (s.cats.length) q.set("cats", s.cats.join(","));
  if (s.limit) q.set("limit", String(s.limit));
  for (const k of ["find", "from", "cat"]) if (s[k]) q.set(k, s[k]);
  if (s.sort) q.set("sort", s.sort);
  if (s.page > 1) q.set("page", String(s.page));
  if (s.rel) q.set("rel", s.rel);
  const qs = q.toString();
  return `#/search${qs ? `?${qs}` : ""}`;
}

const keyOf = s => JSON.stringify([s.q, s.in, s.type, s.fields, s.cats, s.limit]);
const narrowing = s => !!(s.find || s.from || s.cat);

// What GET /search is sent for a search.
function params(s) {
  const p = new URLSearchParams();
  if (s.q) p.set("query", s.q);
  if (s.in !== "all") p.set("indexerIds", IDS[s.in] || s.in);
  if (s.type) p.set("type", TYPES[s.type][1]);
  for (const [k, v] of Object.entries(s.fields)) p.set(k, v);
  if (s.cats.length) p.set("categories", s.cats.join(","));
  if (s.limit) p.set("limit", String(s.limit));
  return p;
}

// ---- the screen

export async function render({el, query, signal}) {
  want = parse(query);
  ui = null;
  again = false;
  let tags;
  [indexers, tags] = await pending(el, Promise.all([api("indexers", {signal}), has("GET /tags") ? api("tags", {signal}) : [], styled()]), skeleton);
  build(el, signal, tags);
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
  else draw(before.page !== want.page);
  again = false;
  return true;
}

// The search the URL names: one kept from this visit, else a new one (none when `q` is absent).
function show() {
  ui.field.value = want.q ?? "";
  ui.pick.set(want.in);
  ui.opts.set(want);
  if (run && !run.end) stop(run, false);
  run = want.q === null ? null : kept.get(keyOf(want)) || begin(want);
  draw(true);
}

// ---- the indexers to search (G-4): every enabled one, a protocol's, or those ticked; a tag ticks its
// enabled indexers. Disabled ones last (named, dredgr says it did not ask them). A menu under its button.
function pickBox(tags, signal) {
  const name = new Map(indexers.map(ix => [String(ix.id), ix.name]));
  const boxes = [];
  const list = h("div", {class: "ip-list", role: "group", "aria-label": "Indexers"});
  const add = (id, words, off) => {
    const b = h("input", {type: "checkbox", class: "pick", value: id});
    boxes.push(b);
    list.append(h("label", {class: off ? "check muted" : "check"}, b, h("span", null, words)));
  };
  for (const ix of [...indexers].sort((a, b) => b.enable - a.enable || collate(a.name, b.name))) add(String(ix.id), ix.enable ? ix.name : `${ix.name} (disabled)`, !ix.enable);
  const holds = t => indexers.filter(ix => ix.enable && ix.tags?.includes(t.id)).map(ix => ix.id).sort((a, b) => a - b).join(",");
  const tagged = tags.map(t => [t.label, holds(t)]).filter(t => t[1]).sort((a, b) => collate(a[0], b[0]));
  const item = (v, words) => h("button", {type: "button", class: "menu-item", "data-in": v}, words);
  const panel = h("div", {class: "menu ip-panel"}, Object.entries(SCOPES).map(([k, v]) => item(k, v)),
    tagged.length ? [h("div", {class: "menu-sep"}), h("p", {class: "menu-note"}, "A tag's enabled indexers"),
      tagged.map(([l, ids]) => item(ids, `${l} · ${ids.split(",").length}`))] : null,
    h("div", {class: "menu-sep"}), list);
  const words = h("span", {class: "ip-words"});
  const sum = h("summary", {id: "search-in", class: "input"}, words, icon("chevron", "chev"));
  const box = h("details", {class: "ip"}, sum, panel);
  let scope = "all"; // with none ticked
  const value = () => boxes.filter(b => b.checked).map(b => b.value).sort((a, b) => a - b).join(",") || scope;
  const label = v => {
    if (SCOPES[v]) return SCOPES[v];
    const ids = v.split(",");
    const tag = ids.length > 1 && tagged.find(t => t[1] === v);
    return tag ? `Tagged ${tag[0]}` : ids.length > 1 ? `${ids.length} indexers` : name.get(v) || `Indexer ${v}`;
  };
  const tell = () => {
    const v = value();
    words.textContent = label(v);
    sum.title = SCOPES[v] ? "" : v.split(",").map(id => name.get(id) || `Indexer ${id}`).join(", ");
    sum.setAttribute("aria-label", `Indexers to search: ${words.textContent}`);
    for (const b of panel.querySelectorAll("[data-in]")) b.setAttribute("aria-pressed", String(b.dataset.in === v));
  };
  const set = v => {
    scope = SCOPES[v] ? v : "all";
    const ids = SCOPES[v] ? [] : v.split(",");
    // An id this page does not know (deleted meanwhile): offered as it is, dredgr says what it makes of it.
    for (const id of ids) if (!name.has(id)) { name.set(id, `Indexer ${id}`); add(id, `Indexer ${id}`, false); }
    for (const b of boxes) b.checked = ids.includes(b.value);
    tell();
  };
  const shut = () => { box.open = false; };
  list.addEventListener("change", () => { scope = "all"; tell(); });
  panel.addEventListener("click", e => {
    const b = e.target.closest("[data-in]");
    if (b) { set(b.dataset.in); shut(); sum.focus(); }
  });
  box.addEventListener("keydown", e => {
    if (e.key === "Escape" && box.open) { e.preventDefault(); shut(); sum.focus(); }
  });
  box.addEventListener("focusout", e => { if (e.relatedTarget && !box.contains(e.relatedTarget)) shut(); });
  document.addEventListener("click", e => { if (!box.contains(e.target)) shut(); }, {signal});
  return {box, set, shut, get value() { return value(); }};
}

// ---- the options: the type and its fields, categories, releases per indexer

const ID_PATTERN = {imdbId: "(tt)?[0-9]+"};
function optionsBox() {
  const type = h("select", {id: "so-type", class: "input select"}, h("option", {value: ""}, "Any"),
    Object.entries(TYPES).map(([k, [w]]) => h("option", {value: k}, w)));
  const fields = h("div", {class: "so-fields"});
  const limit = h("input", {type: "number", id: "so-limit", class: "input", min: "1", step: "1", inputmode: "numeric", placeholder: "The site's"});
  const boxes = [];
  const box = n => {
    const b = h("input", {type: "checkbox", class: "pick", id: `so-c${n}`, value: n});
    boxes.push(b);
    return h("label", {class: "check", for: b.id, title: String(n)}, b, h("span", null, categoryName(n)));
  };
  const all = categories();
  const tops = all.filter(n => n === top(n));
  // A family a row: the category, then its subcategories folded beside it (69 boxes at once fill a
  // screen); open, the ones held. A ticked category takes in its subcategories (dredgr sends the site
  // every one mapped under it): they show ticked and fixed, and are not sent on their own.
  const fams = tops.map(t => h("details", {class: "opt-more so-subs", "data-top": t}, h("summary", null, "Subcategories"),
    h("div", {class: "multi-options"}, all.filter(n => n !== t && top(n) === t).map(box))));
  const imply = () => {
    for (const b of boxes) {
      const on = Number(b.value) !== top(Number(b.value)) && boxes.find(x => x.value === String(top(Number(b.value))))?.checked;
      if (on && !b.disabled) b.dataset.own = String(b.checked);
      else if (!on && b.disabled) b.checked = b.dataset.own === "true";
      b.disabled = !!on;
      if (on) b.checked = true;
    }
  };
  const cats = h("fieldset", {class: "field multi so-cats"}, h("legend", {class: "label"}, "Categories"),
    h("p", {class: "field-hint muted"}, "None ticked: every category; a category takes in its subcategories. Each indexer is sent them as the apps send theirs."),
    tops.map((t, i) => h("div", {class: "so-fam"}, box(t), fams[i])));
  const said = h("span", {class: "muted so-said"});
  const sum = h("summary", null, h("span", {class: "opt-more-title"}, "Options"), said);
  const details = h("details", {class: "opt-more search-opts"}, sum,
    h("div", {class: "so-body"},
      h("div", {class: "so-row"},
        h("div", {class: "field"}, h("label", {class: "label", for: "so-type"}, "Type"), type), fields,
        h("div", {class: "field so-limit"}, h("label", {class: "label", for: "so-limit"}, "Releases per indexer"), limit)),
      cats));
  let vals = {};
  const read = () => {
    for (const el of fields.querySelectorAll("[data-k]")) vals[el.dataset.k] = el.value.trim();
    const ref = fields.querySelector("#so-ref");
    if (ref) for (const k of REFS[type.value]) if (k !== ref.value) delete vals[k];
  };
  // The type's fields; an id is one of the type's, chosen beside its value.
  const draw = () => {
    const t = type.value;
    const one = k => h("div", {class: "field"}, h("label", {class: "label", for: `so-${k}`}, WORDS[k]),
      h("input", {id: `so-${k}`, class: "input", "data-k": k, value: vals[k] || "", autocomplete: "off", spellcheck: "false"}));
    const refs = REFS[t] || [];
    let ref = null;
    if (refs.length) {
      const on = refs.find(k => vals[k]) || refs[0];
      const kind = h("select", {id: "so-ref", class: "input select", "aria-label": "Which ID"}, refs.map(k => h("option", {value: k}, WORDS[k])));
      kind.value = on;
      const v = h("input", {id: "so-ref-v", class: "input", "data-k": on, value: vals[on] || "", autocomplete: "off", spellcheck: "false",
        pattern: ID_PATTERN[on] || "[0-9]+", inputmode: on === "imdbId" ? "text" : "numeric", "aria-labelledby": "so-ref-l so-ref"});
      kind.addEventListener("change", () => {
        delete vals[v.dataset.k];
        v.dataset.k = kind.value;
        v.pattern = ID_PATTERN[kind.value] || "[0-9]+";
        v.inputMode = kind.value === "imdbId" ? "text" : "numeric";
      });
      ref = h("div", {class: "field so-ref"}, h("label", {class: "label", id: "so-ref-l", for: "so-ref-v"}, "ID"), h("div", {class: "input-row"}, kind, v));
    }
    fill(fields, ref, (FIELDS[t] || []).map(one));
  };
  type.addEventListener("change", () => { read(); draw(); });
  const get = () => {
    read();
    const t = type.value;
    const f = {};
    for (const k of fieldsOf(t)) if (vals[k]) f[k] = vals[k];
    return {type: t, fields: f, cats: boxes.filter(b => b.checked && !b.disabled).map(b => Number(b.value)).sort((a, b) => a - b), limit: Number(limit.value) > 0 ? Math.floor(Number(limit.value)) : null};
  };
  // What is set, in the summary: nothing set hides unseen when it is closed.
  const tell = () => {
    const o = get();
    const words = [o.type ? TYPES[o.type][0] : "", ...Object.entries(o.fields).map(([k, v]) => `${WORDS[k]} ${v}`),
      o.cats.length ? o.cats.map(categoryName).join(", ") : "", o.limit ? `${count(o.limit)} per indexer` : ""].filter(Boolean);
    said.textContent = words.length ? ` · ${words.join(" · ")}` : " · any type, all categories";
    sum.title = `Options${said.textContent}`; // cut short on a phone (U-45)
  };
  // The start's hint follows the options (an empty term searches by them); cheap with no search on show.
  const told = () => { imply(); tell(); if (ui && !run) soon(); };
  details.addEventListener("input", told);
  details.addEventListener("change", told);
  return {box: details, get, set(s) {
    vals = {...s.fields};
    type.value = s.type;
    draw();
    for (const b of boxes) [b.disabled, b.checked] = [false, s.cats.includes(Number(b.value))];
    for (const f of fams) f.open = s.cats.some(n => n !== top(n) && top(n) === Number(f.dataset.top));
    limit.value = s.limit || "";
    if (s.type || s.cats.length || s.limit) details.open = true;
    imply();
    tell();
  }};
}

function build(el, signal, tags) {
  const field = h("input", {type: "search", id: "search-q", class: "input", name: "q", placeholder: "Search term",
    "aria-label": "Search term", "aria-keyshortcuts": "/", autocomplete: "off", spellcheck: "false", enterkeyhint: "search"});
  const pick = pickBox(tags, signal);
  const go = h("button", {type: "submit", class: "btn primary", id: "search-go"}, h("span", null, "Search"));
  const opts = optionsBox();
  const form = h("form", {class: "search-form", role: "search"},
    h("div", {class: "filter-box search-box"}, field, h("kbd", {class: "key-hint", "aria-hidden": "true"}, "/")), pick.box, go, opts.box);
  form.addEventListener("submit", e => {
    e.preventDefault();
    pick.shut();
    const next = {...want, q: field.value.trim(), in: pick.value, ...opts.get(), page: 1, find: "", from: "", cat: "", rel: ""};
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
  const moreBtn = h("button", {type: "button", class: "btn", id: "search-more"});
  moreBtn.addEventListener("click", () => askMore(run));
  const moreRow = h("p", {class: "rel-more", hidden: true}, moreBtn, h("span", {class: "muted"}, "Uses one more query from each one's limit."));
  const tools = narrowBox();
  const detail = h("aside", {class: "ix-detail", id: "rel-detail", "aria-labelledby": "rel-detail-title", hidden: true});
  const wrap = h("div", {class: "ix rel-wrap"}, h("div", {class: "rel-list"}, tools.el, table, none, h("div", {class: "rel-foot"}, pager, moreRow)), detail);
  const root = h("div", {class: "search"}, form, status, said, parts, wrap);
  if (!indexers.length) {
    // Nothing to search: one sentence and the way to add one.
    fill(root, h("div", {class: "search-none"}, h("h2", null, "No indexers to search yet"),
      h("p", {class: "muted"}, "Searches go to your indexers; add one first."),
      has("POST /indexers") ? h("p", {class: "empty-actions"}, h("a", {class: "btn primary", href: "#/add"}, h("span", null, "Add indexer"))) : null));
  }
  el.replaceChildren(root);
  ui = {root, wrap, detail, field, pick, opts, tools, moreBtn, moreRow, line, more, stopBtn, partsBtn, parts, said, heads, tbody, table, none, pager, drawn: null, empty: !indexers.length};

  // A copy button (a row's, the detail's); a row's whole width opens its detail (its title is the link).
  wrap.addEventListener("click", async e => {
    const b = e.target.closest("[data-part=copy]");
    const tr = e.target.closest("tbody tr");
    if (!b) {
      if (tr && !e.target.closest("a, button") && !getSelection().toString()) tr.querySelector(".rel-title").click();
      return;
    }
    try {
      await navigator.clipboard.writeText(b.dataset.link);
      b.title = "Copied";
      b.setAttribute("aria-label", "Copied");
      b.replaceChildren(icon("ok"), b.dataset.words ? h("span", null, "Copied") : "");
    } catch (err) { /* refused: the download link itself can still be copied from its menu */ }
  });
  const onKey = e => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || document.querySelector("dialog[open], :popover-open")) return;
    const t = e.target;
    const typing = t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
    if (e.key === "/" && !typing) {
      e.preventDefault();
      field.focus();
      field.select();
    } else if (e.key === "Escape" && want.rel && !(typing && t.value)) {
      e.preventDefault();
      location.hash = href({...want, rel: ""});
    }
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => document.removeEventListener("keydown", onKey));
  // Typing is what the screen is for, where a keyboard is likely (a touch screen would open its own).
  if (!want.q && matchMedia("(hover: hover) and (pointer: fine)").matches) {
    setTimeout(() => { if (ui?.field === field && !signal.aborted) field.focus(); }, 0);
  }
}

// ---- a search

function begin(s) {
  const r = {key: keyOf(s), s, q: s.q, in: s.in, at: Date.now(), ms: 0, round: 1, waiting: new Map(), parts: [], rows: [],
    byId: new Map(), refs: new Map(), cats: new Map(), end: null, problem: null, abort: null};
  r.total = r.asked = 0;
  ask(r, params(s));
  return r;
}

// A round: one request (More names each indexer's own offset).
function ask(r, p) {
  Object.assign(r, {abort: new AbortController(), started: performance.now(), end: null, problem: null});
  stream(r, p);
}

// Each indexer that may have more, as dredgr says (U-31): its last part's nextOffset. One request asks
// each from its own offset.
const further = r => r.parts.filter(p => p.status === "ok" && p.nextOffset != null);
function askMore(r) {
  const these = r?.end === "done" ? further(r) : [];
  if (!these.length) return;
  r.waiting = new Map(these.map(p => [p.id, p.name]));
  r.asked = these.length;
  r.round++;
  // The page where the next releases start, when they come last.
  if (!want.sort) {
    want = {...want, page: Math.floor(narrowed(r).length / PAGE) + 1};
    history.replaceState(history.state, "", href(want));
  }
  say(`Asking ${plural(r.asked, "indexer")} for more.`);
  const p = params(r.s);
  p.set("indexerIds", these.map(x => x.id).join(","));
  p.set("offset", these.map(x => `${x.id}:${x.nextOffset}`).join(","));
  ask(r, p);
  draw();
}

const tell = name => events.dispatchEvent(new CustomEvent(name));

async function stream(r, p) {
  const url = new URL(`search?${p}`, BASE);
  const {signal} = r.abort;
  let res;
  try {
    res = await fetch(url, {headers: {Accept: "text/event-stream", ...headers()}, signal, cache: "no-store"});
  } catch (e) {
    if (signal.aborted) return;
    tell("unreachable");
    return ended(r, "cut", {title: "dredgr is not answering", detail: "The search could not be sent."});
  }
  tell("reachable");
  if (!res.ok) {
    let p = null;
    try { p = await res.json(); } catch (e) { /* the status says it */ }
    if (res.status === 401) return tell("unauthorized");
    return ended(r, "refused", {title: p?.title || `HTTP ${res.status}`, detail: p?.detail || ""});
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
        if (name === "start") started(r, JSON.parse(data.join("\n")));
        else if (name === "indexer") take(r, JSON.parse(data.join("\n")));
        else if (name === "end") return ended(r);
      }
    }
  } catch (e) {
    if (signal.aborted) return;
    if (e.name === "SyntaxError") return ended(r, "cut", {title: "Unreadable answer", detail: "A part of dredgr's answer is not valid JSON."});
  }
  if (signal.aborted) return;
  tell("unreachable");
  ended(r, "cut", {title: "The connection to dredgr was cut", detail: "Not every indexer's part came."});
}

// The round's request over, how it ended.
function ended(r, bad = null, problem = null) {
  finish(r, bad || "done", problem);
}

// Who dredgr searches, before any part: the first round's count; a later round's are those askMore named.
function started(r, {indexers: these}) {
  for (const ix of these) r.waiting.set(ix.id, ix.name);
  if (r.round > 1) return;
  r.total = r.asked = these.length;
  r.named = true;
  if (these.length && r === run) {
    say(`Searching ${plural(r.total, "indexer")}.`);
    soon();
  }
}

// One indexer's part: its releases appended in the indexer's order, with what sorting needs.
// A later round's part joins the indexer's earlier one (its releases added, its outcome the latest).
function take(r, part) {
  r.waiting.delete(part.id);
  const old = r.byId.get(part.id);
  const now = old ? {...part, releases: [...old.releases, ...part.releases]} : part;
  if (old) r.parts[r.parts.indexOf(old)] = now;
  else r.parts.push(now);
  r.byId.set(part.id, now);
  let k = old ? old.releases.length : 0;
  for (const rel of part.releases) {
    // Standard categories and their families, for narrowing (a site's own, above 100000, are not named).
    const cats = new Set(rel.categories.filter(c => c < 100000).flatMap(c => [c, top(c)]));
    for (const c of cats) r.cats.set(c, (r.cats.get(c) || 0) + 1);
    const age = Date.parse(rel.publishDate);
    // Text keys lower-cased once and compared by code point: a collator over 6,000 titles took 88 ms
    // to the next paint at 4x CPU (budget 100, U-29), this a third of it.
    const x = {rel, part, n: r.rows.length, ref: `${part.id}.${++k}`, title: rel.title.toLowerCase(), indexer: part.name.toLowerCase(), size: rel.size,
      age: Number.isNaN(age) ? null : -age,
      peers: rel.seeders, grabs: rel.grabs, cats};
    r.rows.push(x);
    r.refs.set(x.ref, x);
  }
  if (r === run) soon();
}

function finish(r, end, problem = null) {
  // None to search: every one switched off (or none of the protocol).
  if (end === "done" && r.round === 1 && !r.total && !/^\d/.test(r.in)) end = "nothing";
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

// As History and Stats write a time taken (U-45).
const secs = ms => ms < 1000 ? `${count(Math.round(ms))} ms` : ms < 10_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`;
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
  const again = r.round > 1; // asking for more
  const answered = again ? r.asked - r.waiting.size : r.parts.length;
  const found = plural(r.rows.length, "release");
  if (r.end === "nothing") return [`No ${r.in === "all" ? "" : r.in + " "}indexer is enabled.`, ["Enable one on the Indexers screen to search it."]];
  if (r.end === "refused" || r.end === "cut" && !answered) return [r.problem.title, [r.problem.detail]];
  // In the order of the indexers' list below: a line that reads the same however the answers came.
  const by = f => r.parts.filter(f).sort(ranked).map(p => p.name);
  const failed = names("Failed", by(p => p.status === "failed" || p.status === "timedOut"));
  const skipped = names("Not asked", by(p => OUTCOME[p.status]?.[3]));
  const late = [...r.waiting.values()];
  const of = `${count(answered)} of ${plural(again ? r.asked : r.total, "indexer")} answered · ${found}`;
  if (!r.end && !again && !r.named) return ["Searching…", [""]];
  if (!r.end) return [`${again ? "Asking" : "Searching"} ${plural(again ? r.asked : r.total, "indexer")}${again ? " for more" : ""}… ${count(answered)} answered · ${found}`,
    joined([names("Waiting for", late), failed, skipped])];
  if (r.end === "stopped") return [`Stopped after ${secs(r.ms)}: ${of}`, joined([names("Not waited for", late), failed, skipped])];
  if (r.end === "cut") return [`${r.problem.title}: ${of}`, failed || skipped ? joined([failed, skipped]) : [r.problem.detail]];
  const some = r.parts.filter(p => p.releases.length).length;
  return [`${found} from ${count(some)} of ${plural(r.total || answered, "indexer")} in ${secs(r.ms)}`,
    failed || skipped ? joined([failed, skipped]) : [answered ? "Every indexer answered." : ""]];
}
const text = parts => h("span", null, parts).textContent;

function draw(scroll = false) {
  const {line, more, stopBtn, partsBtn, parts, table, none, pager} = ui;
  if (ui.empty) return;
  const r = run;
  const running = r && !r.end;
  ui.root.dataset.end = r ? r.end || "running" : "none"; // for the checks: what the status shows
  ui.root.dataset.round = r ? r.round : 0;
  // Stop goes invisible, keeping its place: the Indexers button beside it does not move (CLS 0).
  stopBtn.classList.toggle("gone", !running);
  stopBtn.disabled = !running;
  partsBtn.hidden = !r || !r.total && !r.parts.length;
  stopBtn.hidden = partsBtn.hidden;
  if (!r) {
    fill(line, h("span", {class: "ss-words quiet"}, "Search every indexer at once."));
    const o = ui.opts.get();
    fill(more, o.type || o.cats.length ? "Leave it empty to search by the options alone." : "Leave it empty for the latest releases.");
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
  const found = r ? narrowed(r) : [];
  const rows = sorted(found);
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
    ui.linked = null;
  }
  // The rows' links keep the rest of the URL; the open one is marked.
  const base = href(want);
  if (ui.linked !== base) {
    ui.linked = base;
    for (const tr of ui.tbody.children) {
      const a = tr.querySelector(".rel-title");
      a.href = href({...want, rel: tr.dataset.rel});
      tr.classList.toggle("selected", tr.dataset.rel === want.rel);
      if (tr.dataset.rel === want.rel) a.setAttribute("aria-current", "true");
      else a.removeAttribute("aria-current");
    }
  }
  drawDetail(r);
  table.hidden = !rows.length;
  ui.tools.el.hidden = !r?.rows.length;
  if (r?.rows.length) ui.tools.refresh(r, found.length);
  const all = r ? r.rows.length : 0;
  none.hidden = !(r && !rows.length && (all || r.end && r.parts.length));
  if (!none.hidden) {
    fill(none, all ? [h("p", null, `None of the ${plural(all, "release")} match the filters.`), clearBtn()]
      : h("p", null, r.q ? ["No releases found for “", h("bdi", null, r.q), "”."] : "No releases found."));
  }
  const next = r?.end === "done" ? further(r).length : 0;
  ui.moreRow.hidden = !next;
  if (next) fill(ui.moreBtn, `More from ${plural(next, "indexer")}`);
  pager.hidden = pages === 1;
  if (pages > 1) {
    const link = (p, text, rel) => p >= 1 && p <= pages
      ? h("a", {class: "btn", href: href({...want, page: p}), rel}, text)
      : h("span", {class: "btn", "aria-disabled": "true"}, text);
    fill(pager, link(page - 1, "Previous", "prev"),
      h("span", {class: "muted"}, `${count(first + 1)}–${count(first + slice.length)} of ${count(rows.length)}`),
      link(page + 1, "Next", "next"));
  }
  if (scroll && want.page > 1) ui.table.scrollIntoView({block: "start"});
}

// The releases the narrowing lets through: every word of the text in the title, the indexer, the category.
function narrowed(r) {
  if (!narrowing(want)) return r.rows;
  const words = want.find.toLowerCase().split(/\s+/).filter(Boolean);
  const from = Number(want.from) || null;
  const cat = want.cat ? Number(want.cat) : null;
  return r.rows.filter(x => (!from || x.part.id === from) && (cat === null || x.cats.has(cat)) && words.every(w => x.title.includes(w)));
}

function sorted(rows) {
  if (!want.sort) return rows;
  const [key, dir] = want.sort.startsWith("-") ? [want.sort.slice(1), -1] : [want.sort, 1];
  const text = key === "title" || key === "indexer";
  // Unknown values (a usenet release's peers) last either way; ties in the order found.
  return [...rows].sort((a, b) => {
    const x = a[key], y = b[key];
    if (x == null || y == null) return (x == null) - (y == null) || a.n - b.n;
    return dir * (text ? (x < y ? -1 : x > y ? 1 : 0) : x - y) || a.n - b.n;
  });
}

// ---- narrowing what came: words, an indexer, a category; the order as a list where the columns hide

const ORDER = {title: ["A to Z", "Z to A"], indexer: ["A to Z", "Z to A"], size: ["smallest first", "largest first"],
  age: ["newest first", "oldest first"], peers: ["fewest first", "most first"], grabs: ["fewest first", "most first"]};
function narrowBox() {
  const find = h("input", {type: "search", id: "search-find", class: "input", placeholder: "Filter releases",
    "aria-label": "Filter the releases", autocomplete: "off", spellcheck: "false"});
  const from = h("select", {id: "search-from", class: "input select", "aria-label": "Releases from"});
  const cat = h("select", {id: "search-cat", class: "input select", "aria-label": "Releases in"});
  const order = h("select", {id: "search-order", class: "input select rel-order", "aria-label": "Order"}, h("option", {value: ""}, "Order: as found"),
    COLUMNS.flatMap(([k, w]) => ORDER[k].map((o, i) => h("option", {value: i ? `-${k}` : k}, `Order: ${w}, ${o}`))));
  const shown = h("span", {class: "muted rel-shown", role: "status"});
  const el = h("div", {class: "rel-tools", hidden: true}, h("div", {class: "filter-box"}, find), from, cat, order, shown);
  const set = change => {
    want = {...want, ...change, page: 1};
    history.replaceState(history.state, "", href(want));
    draw();
  };
  find.addEventListener("input", () => set({find: find.value}));
  from.addEventListener("change", () => set({from: from.value}));
  cat.addEventListener("change", () => set({cat: cat.value}));
  order.addEventListener("change", () => set({sort: order.value}));
  // A list is filled again only when what it offers changed, and not while it is in use.
  const offer = (sel, key, all, list, value) => {
    if (sel.dataset.key === key || document.activeElement === sel) return;
    sel.dataset.key = key;
    fill(sel, h("option", {value: ""}, all), list.map(([v, w]) => h("option", {value: v}, w)));
    sel.value = value;
  };
  return {el, refresh(r, n) {
    if (document.activeElement !== find) find.value = want.find;
    order.value = want.sort;
    const ixs = r.parts.filter(p => p.releases.length).sort((a, b) => collate(a.name, b.name))
      .map(p => [String(p.id), `${p.name} (${count(p.releases.length)})`]);
    if (want.from && !ixs.some(x => x[0] === want.from)) ixs.push([want.from, `Indexer ${want.from} (0)`]);
    offer(from, JSON.stringify([ixs, want.from]), "From all indexers", ixs, want.from);
    const cs = [...r.cats].sort((a, b) => top(a[0]) - top(b[0]) || a[0] - b[0]).map(([c, k]) => [String(c), `${categoryName(c)} (${count(k)})`]);
    if (want.cat && !r.cats.has(Number(want.cat))) cs.push([want.cat, `${categoryName(Number(want.cat))} (0)`]);
    offer(cat, JSON.stringify([cs, want.cat]), "In all categories", cs, want.cat);
    shown.textContent = narrowing(want) ? `${count(n)} of ${plural(r.rows.length, "release")}` : "";
  }};
}
function unnarrow() {
  want = {...want, find: "", from: "", cat: "", page: 1};
  history.replaceState(history.state, "", href(want));
  draw();
  ui.tools.el.querySelector("input").focus();
}
const clearBtn = () => h("button", {type: "button", class: "btn", onclick: unnarrow}, "Clear filters");

// Each indexer's outcome: problems first, then the awaited, then those that answered.
const RANK = {failed: 0, timedOut: 1, backoff: 2, limit: 3, disabled: 4, stopped: 5, waiting: 6, ok: 7};
const ranked = (a, b) => RANK[a.status] - RANK[b.status] || collate(a.name, b.name);
function drawParts(r) {
  const left = r ? [...r.waiting].map(([id, name]) => ({id, name, status: r.end ? "stopped" : "waiting", releases: [], late: true})) : [];
  const all = [...(r?.parts || []), ...left].sort(ranked);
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
    h("td", {class: "c-title"}, h("a", {class: "rel-title row-link", dir: "auto"}), h("span", {class: "rel-meta muted"})),
    h("td", {class: "c-indexer"}, h("bdi")), h("td", {class: "c-size num"}), h("td", {class: "c-age num"}),
    h("td", {class: "c-peers num"}), h("td", {class: "c-grabs num"}), h("td", {class: "c-actions"}));
  const tr = shape.cloneNode(true);
  const [title, ix, size, age, peers, grabs, actions] = tr.children;
  tr.dataset.rel = x.ref;
  title.firstChild.append(...breaks(rel.title)); // a phone wraps it at its dots, not inside a word (U-46)
  title.firstChild.title = rel.title;
  const torrent = part.protocol === "torrent";
  const peerText = !torrent || rel.seeders == null ? "—" : count(rel.seeders);
  const leech = leechers(rel);
  if (torrent && leech != null) peers.title = `${plural(rel.seeders ?? 0, "seeder")}, ${plural(leech, "leecher")}`;
  const ageCell = x.age == null ? "—" : when(rel.publishDate);
  // Each item kept whole: a line breaks between them, never inside "11 seeders".
  title.lastChild.append(h("bdi", null, part.name), ` · ${nb(bytes(rel.size))} · `, x.age == null ? "—" : when(rel.publishDate),
    torrent && rel.seeders != null ? ` · ${nb(plural(rel.seeders, "seeder"))}` : "");
  ix.firstChild.textContent = part.name;
  ix.title = part.name;
  size.textContent = bytes(rel.size);
  age.append(ageCell);
  peers.textContent = peerText;
  grabs.textContent = rel.grabs == null ? "—" : count(rel.grabs);
  actions.append(...grab(rel, false));
  return tr;
}

// Leechers as the site gives them, else its peers less its seeders (a Torznab feed gives those two).
const leechers = rel => rel.leechers ?? (rel.peers != null && rel.seeders != null && rel.peers >= rel.seeders ? rel.peers - rel.seeders : null);

// The file through dredgr (as the apps grab it, named by dredgr), or the magnet link; copying gives what the apps get.
// In a row icons; in the detail with words.
function grab(rel, words) {
  const magnet = web(rel.magnetUrl, ["magnet:"]);
  const file = web(rel.downloadUrl);
  const btn = (tag, p, ic, word, label, main) => h(tag, {class: `btn${words ? main ? " primary" : "" : " icon-btn"}`, title: words ? null : label,
    "aria-label": words ? null : label, ...p}, words ? null : icon(ic), words ? h("span", null, word) : null);
  return [
    magnet ? btn("a", {href: magnet}, "download", "Magnet link", "Open the magnet link", true)
      : file ? btn("a", {href: file, download: true}, "download", "Download", "Download", true) : null,
    file && COPY ? btn("button", {type: "button", "data-part": "copy", "data-link": file, "data-words": words ? "1" : null}, "copy", "Copy link", "Copy the download link") : null,
  ].filter(Boolean);
}

// ---- a release's detail (G7c): every field the API gives, beside the list. The URL names it by
// its indexer's id and its place in that indexer's answer (1 first), the same after Back or a reload.

const DATE = new Intl.DateTimeFormat("en", {dateStyle: "medium", timeStyle: "short"});
const PCT = new Intl.NumberFormat("en", {style: "percent", maximumFractionDigits: 1});
const EXTRA = ["imdbId", "tmdbId", "tvdbId", "tvMazeId", "traktId", "tvRageId", "doubanId",
  "artist", "album", "label", "track", "author", "bookTitle", "publisher", "genre", "year"];
const word = k => WORDS[{tvRageId: "rId", bookTitle: "title"}[k] || k];

function drawDetail(r) {
  const {detail} = ui;
  const x = want.rel && r ? r.refs.get(want.rel) || null : null;
  const state = !want.rel ? "" : x ? "shown" : r && !r.end ? "waiting" : "missing";
  const was = ui.shown || {};
  const inside = detail.contains(document.activeElement); // closed from within: the focus goes back to its row
  ui.root.dataset.detail = ui.wrap.dataset.detail = String(!!want.rel);
  detail.hidden = !want.rel;
  // Its way back keeps the rest of the URL (a sort or filter changed while it is open).
  for (const a of detail.querySelectorAll("[data-part=close]")) a.href = href({...want, rel: ""});
  if (was.rel === want.rel && was.x === x && was.state === state) return;
  ui.shown = {rel: want.rel, x, state};
  if (!want.rel) {
    fill(detail);
    if (inside) (ui.tbody.querySelector(`tr[data-rel="${was.rel}"] .rel-title`) || ui.field).focus();
    return;
  }
  const close = h("a", {class: "btn icon-btn detail-close", "data-part": "close", href: href({...want, rel: ""}), "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", "data-part": "close", href: href({...want, rel: ""})}, h("span", null, "All releases"));
  const head = h("h2", {id: "rel-detail-title", tabindex: "-1", dir: "auto"},
    // A release name breaks after its dots and dashes, not inside a word.
    x ? breaks(x.rel.title) : state === "waiting" ? "Waiting for the release" : "Not found");
  fill(detail, back, h("div", {class: "detail-head"}, head, close), x ? releaseBody(x)
    : h("p", {class: "detail-body muted"}, state === "waiting" ? "It shows when its indexer answers."
      : "This search has no such release: its indexer may have answered differently this time."));
  if (was.rel === want.rel) return; // the same release, arrived: the focus stays where it is
  if (matchMedia("(max-width: 767.98px)").matches) scrollTo({top: 0});
  head.focus({preventScroll: true});
}

function releaseBody({rel, part}) {
  const torrent = part.protocol === "torrent";
  const info = web(rel.infoUrl);
  const poster = web(rel.posterUrl);
  const out = (href, text) => h("a", {href, target: "_blank", rel: "noopener noreferrer"}, text);
  const n = v => v == null ? null : count(v);
  const list = a => a.join(", ") || null;
  // The share of the size the site counts against the account's ratio.
  const factor = (v, free) => v == null ? null : v === 1 ? "Counts in full" : v === 0 ? (free ? "Free (freeleech)" : "Not counted") : `Counts ${PCT.format(v)}`;
  const std = rel.categories.filter(c => c < 100000), own = rel.categories.filter(c => c >= 100000);
  const facts = [
    ["Indexer", h("a", {href: `#/indexers/${part.id}`}, h("bdi", null, part.name))],
    ["Published", Number.isNaN(Date.parse(rel.publishDate)) ? null : [DATE.format(new Date(rel.publishDate)), " · ", when(rel.publishDate)]],
    ["Size", rel.size == null || rel.size < 0 ? null : `${bytes(rel.size)} (${plural(rel.size, "byte")})`],
    // 0 files is what dredgr writes when the site gives no count (a release has at least one).
    ["Files", rel.files ? n(rel.files) : null], ["Grabs", n(rel.grabs)],
    ["Seeders", torrent ? n(rel.seeders) : null], ["Leechers", torrent ? n(leechers(rel)) : null],
    ["Categories", rel.categories.length ? [...std.map(c => `${categoryName(c)} (${c})`), own.length ? `The site's own: ${own.join(", ")}` : ""]
      .filter(Boolean).flatMap((t, i) => i ? [h("br"), t] : [t]) : null],
    ["Flags", rel.indexerFlags.length ? h("span", {class: "tags"}, rel.indexerFlags.map(f => h("span", {class: "tag"}, f))) : null],
    ["Download", factor(rel.downloadVolumeFactor, true)], ["Upload", factor(rel.uploadVolumeFactor)],
    ["Ratio", rel.minimumRatio == null ? null : `at least ${rel.minimumRatio}`],
    ["Seed time", rel.minimumSeedTime == null ? null : `at least ${span(rel.minimumSeedTime)}`],
    ["Languages", list(rel.languages)], ["Subtitles", list(rel.subtitles)],
    ...EXTRA.map(k => [word(k), rel[k] == null || rel[k] === "" ? null : k === "imdbId" ? `tt${String(rel[k]).padStart(7, "0")}` : String(rel[k])]),
    ["Info hash", rel.infoHash ? h("span", {class: "mono"}, rel.infoHash) : null],
    ["Feed id", rel.guid ? h("span", {class: "mono"}, rel.guid) : null],
    ["Poster", poster ? out(poster, "Open the image") : null],
  ];
  return h("div", {class: "detail-body"},
    h("div", {class: "detail-buttons rel-acts"}, grab(rel, true), info ? h("a", {class: "btn", href: info, target: "_blank", rel: "noopener noreferrer"}, h("span", null, "Site page")) : null),
    h("dl", {class: "facts"}, facts.filter(f => f[1] != null).map(([k, v]) => h("div", {class: "fact"}, h("dt", null, k), h("dd", null, v)))),
    rel.description ? h("p", {class: "rel-desc", dir: "auto"}, rel.description) : null);
}

function skeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "search", "aria-busy": "true"},
    h("div", {class: "search-form"}, h("div", {class: "filter-box search-box skeleton-box"}), h("div", {class: "skeleton-box scope-skeleton"}), h("div", {class: "so-skeleton"})),
    h("div", {class: "search-status"}, h("div", {class: "ss-text"}, h("p", {class: "ss-line"}, bar()), h("p", {class: "ss-more"}))));
}

// The palette: stop a search under way, start a new one, ask for more, clear the narrowing.
export function commands() {
  const out = [{label: "New search", keywords: "find release query", run: () => { ui?.field.focus(); ui?.field.select(); }}];
  if (run && !run.end) out.unshift({label: "Stop the search", keywords: "cancel abort", run: () => ui?.stopBtn.click()});
  if (run?.end === "done" && further(run).length) out.push({label: "More results", keywords: "next offset", run: () => askMore(run)});
  if (want?.rel) out.push({label: "Close the release details", keywords: "back", group: "View", run: () => { location.hash = href({...want, rel: ""}); }});
  if (run?.rows.length && narrowing(want)) out.push({label: "Clear the release filters", keywords: "reset narrow", group: "View", run: unnarrow});
  return out;
}

