// Add an indexer (docs/GUI.md screen 4; G4a, U-16): the picker over everything an indexer can be
// made of, then the form for the one chosen. Not in the navigation: Indexers' toolbar, its empty
// state and the palette lead here.
//
// #/add?q=text&protocol=usenet&privacy=private&lang=de-DE&page=2 is the picker: Generic Torznab
// and Generic Newznab, the presets (GET /presets) and the definitions with dredgr's native trackers
// (GET /definitions, about 0.9 MB: read when the picker first opens, kept for the page's life; the
// first read after dredgr starts takes seconds). Typing and the filters replace the URL (no history
// entry each), a page is a link. A choice opens #/add/{kind}[/{id}]: kind torznab or newznab (a
// Generic site), preset/{id}, definition/{id}, native/{id}.
//
// The forms (Generic sites and presets, G4a; definitions and natives, G4b, U-18): Save sends
// POST /indexers. dredgr tests an enabled indexer first and refuses it when the test fails; which
// 400 is a failed test and which a bad value only the text tells (GUI.md, API asks), so after a
// 400 to an enabled indexer "Save without testing" is offered (forceSave). A 409 is the name.

import {api} from "../api.js";
import {h, icon, fill, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {LEVELS, levelTitle} from "../levels.js";
import {field, say, input, optional, secretInput} from "../form.js";

export const title = "Add indexer";

const PAGE = 50;
const PROTOCOLS = {all: "All", torrent: "Torrent", usenet: "Usenet"};
const PRIVACY = {public: "Public", semiPrivate: "Semi-private", private: "Private"};
const GENERIC = [
  {kind: "torznab", id: "", name: "Generic Torznab", protocol: "torrent", also: "torznab torrent jackett",
    description: "Any torrent site or service that answers the Torznab API itself."},
  {kind: "newznab", id: "", name: "Generic Newznab", protocol: "usenet", also: "newznab usenet nzb",
    description: "Any Usenet indexer that answers the Newznab API itself."},
];
const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;
let langNames = null;
const langName = tag => {
  try {
    langNames ||= new Intl.DisplayNames(["en"], {type: "language"});
    return langNames.of(tag) || tag;
  } catch (e) { return tag; }
};
// Letters without their accents, in lower case: "Señor" is found by "senor".
const fold = s => String(s).normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

// Kept for the page's life once read; a read under way is shared, a failed one tried again next time.
let presets = null; // the presets' items, once read (GET /presets: small, all a preset's form needs)
let catalogue = null; // {items, byKey, langs}: everything, once /definitions is read too
const reads = {};
let ui = null; // the picker's parts while it shows
let want = null; // the picker's state the URL asks for
let back = "#/add"; // the picker's last URL, for the form's way back

const once = (name, f) => reads[name] ||= f().finally(() => { delete reads[name]; });

function item(it) {
  it.key = it.id ? `${it.kind}/${it.id}` : it.kind;
  it.name_ = fold(it.name);
  it.text = `${it.name_}\n${fold(it.id)}\n${fold(it.description)}\n${it.also || ""}`;
  return it;
}

function readPresets() {
  if (presets) return Promise.resolve(presets);
  return once("presets", () => (has("GET /presets") ? api("presets") : Promise.resolve([])).then(list => {
    presets = list.map(p => item({kind: "preset", id: p.id, name: p.name, protocol: p.kind === "newznab" ? "usenet" : "torrent",
      description: p.description, privacy: p.privacy, language: p.language, verification: null, preset: p}));
    return presets;
  }));
}

// Definitions are torrent sites: the API says torrent options are for `definition` and `torznab`
// indexers, and natives are torrent trackers (IndexerKind).
const defItem = d => item({kind: d.kind, id: d.id, name: d.name, protocol: "torrent", description: d.description,
  privacy: d.privacy, language: d.language, verification: d.verification, def: d});

function read() {
  if (catalogue) return Promise.resolve(catalogue);
  return once("all", () => Promise.all([has("GET /definitions") ? api("definitions") : [], readPresets()]).then(([defs, pre]) => {
    const items = [
      ...GENERIC.map(g => item({...g, privacy: null, language: null, verification: null, generic: true})),
      ...pre,
      ...defs.map(defItem),
    ];
    const langs = [...new Set(items.map(i => i.language).filter(Boolean))]
      .map(l => [l, langName(l)]).sort((a, b) => collate(a[1], b[1]));
    catalogue = {items, byKey: new Map(items.map(i => [i.key, i])), langs};
    return catalogue;
  }));
}

// One definition for its form: from the catalogue when read, else alone (a few KB, not 0.9 MB).
// Null when there is none of that kind and id.
function readDefinition(kind, id) {
  if (catalogue || !has("GET /definitions/{id}")) return read().then(cat => cat.byKey.get(`${kind}/${id}`) || null);
  return api(`definitions/${encodeURIComponent(id)}`).then(d => d.kind === kind ? defItem(d) : null,
    e => { if (e.status === 404) return null; throw e; });
}

const hrefOf = it => `#/add/${it.kind}${it.id ? "/" + encodeURIComponent(it.id) : ""}`;

// ---- the URL ---------------------------------------------------------------------------------------

function parse(query) {
  const page = Number.parseInt(query.get("page") || "1", 10);
  return {
    q: query.get("q") || "",
    protocol: Object.hasOwn(PROTOCOLS, query.get("protocol")) ? query.get("protocol") : "all",
    privacy: Object.hasOwn(PRIVACY, query.get("privacy")) ? query.get("privacy") : "",
    lang: query.get("lang") || "",
    page: page >= 1 ? page : 1,
  };
}

function href(s) {
  const q = new URLSearchParams();
  if (s.q) q.set("q", s.q);
  if (s.protocol !== "all") q.set("protocol", s.protocol);
  if (s.privacy) q.set("privacy", s.privacy);
  if (s.lang) q.set("lang", s.lang);
  if (s.page > 1) q.set("page", s.page);
  const qs = q.toString();
  return `#/add${qs ? "?" + qs : ""}`;
}

// Typing and the filters replace the URL and start at page 1.
function refine(change) {
  want = {...want, ...change, page: 1};
  history.replaceState(history.state, "", href(want));
  back = href(want);
  draw();
}

export async function render({el, params, query, signal}) {
  ui = null;
  if (!params.length) return picker(el, query, signal);
  const [kind, id, more] = params;
  if ((kind === "torznab" || kind === "newznab") && id === undefined) {
    const [names, , shared] = await readNames(el, signal);
    return genericForm(el, names, shared, {kind}, signal);
  }
  if (kind === "preset" && id !== undefined && more === undefined) {
    const [names, list, shared] = await readNames(el, signal, readPresets());
    const it = list.find(p => p.id === id);
    if (it) return genericForm(el, names, shared, {kind: it.preset.kind, preset: it}, signal);
  }
  if ((kind === "definition" || kind === "native") && id !== undefined && more === undefined) {
    const [names, it, shared] = await readNames(el, signal, readDefinition(kind, id));
    if (it) return definitionForm(el, names, shared, it, signal);
  }
  fill(el, h("div", {class: "state"}, h("p", null, "There is nothing of that name to add an indexer from."),
    h("a", {class: "btn primary", href: back}, "Choose what to add")));
}

export function update({params, query}) {
  if (params.length || !ui) return false;
  want = parse(query);
  back = href(want);
  ui.filter.value !== want.q && (ui.filter.value = want.q);
  draw();
  return true;
}

/** The palette's actions here. */
export function commands() {
  if (!ui) return [];
  const out = [];
  if (want.q || want.protocol !== "all" || want.privacy || want.lang) {
    out.push({label: "Clear the filters", icon: "filter", keywords: "reset", group: "View",
      run: () => { ui.filter.value = ""; refine({q: "", protocol: "all", privacy: "", lang: ""}); }});
  }
  for (const [k, label] of Object.entries(PROTOCOLS)) {
    if (k !== want.protocol) out.push({label: k === "all" ? "Show every protocol" : `Show ${label} only`, icon: "filter",
      keywords: "filter protocol", group: "View", run: () => refine({protocol: k})});
  }
  return out;
}

// ---- the picker ------------------------------------------------------------------------------------

async function picker(el, query, signal) {
  want = parse(query);
  back = href(want);
  // The indexers already made, to mark what is in use; not needed to choose, so a failure is quiet.
  const made = api("indexers", {signal}).catch(e => {
    if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
    return [];
  });
  const [cat, indexers] = await pending(el, Promise.all([read(), made]), pickerSkeleton);
  const uses = new Map();
  for (const ix of indexers) {
    const key = ix.kind === "definition" || ix.kind === "native" ? `${ix.kind}/${ix.definition}`
      : cat.items.find(i => i.preset && i.preset.kind === ix.kind && sameSite(i.preset.baseUrl, ix.baseUrl))?.key;
    if (key) uses.set(key, (uses.get(key) || 0) + 1);
  }
  build(el, cat, uses, signal);
  draw();
  // Typing is what the picker is for: the field takes the focus where a keyboard is likely (a
  // touch screen would open its keyboard over the list). After the shell's own focus on the title.
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) {
    setTimeout(() => { if (ui?.el === el && !signal.aborted) ui.filter.focus(); }, 0);
  }
}

const sameSite = (a, b) => {
  try { return new URL(a).host.toLowerCase() === new URL(b).host.toLowerCase(); } catch (e) { return false; }
};

const COLUMNS = [ // header, class (widths and the container queries that hide some: app.css)
  ["Name", "c-name"], ["Protocol", "c-proto"], ["Privacy", "c-privacy"], ["Language", "c-lang"],
  ["Verified", "c-level"], ["Description", "c-desc"],
];

function table(body) {
  return h("table", {class: "table pick-table"},
    h("colgroup", null, COLUMNS.map(c => h("col", {class: c[1]}))),
    h("thead", null, h("tr", null, COLUMNS.map(c => h("th", {scope: "col", class: c[1]}, c[0])))),
    h("tbody", null, body));
}

// The toolbar and a table of the final layout, without data; the first read after dredgr starts
// takes seconds, which the count's place says.
function pickerSkeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "add-pick", "aria-busy": "true"},
    h("div", {class: "toolbar"}, h("div", {class: "filter-box skeleton-box"}), h("div", {class: "segmented skeleton-box seg-skeleton"}),
      h("p", {class: "ix-count muted", role: "status"}, "Reading the definitions…")),
    table(Array.from({length: 8}, () => h("tr", null, COLUMNS.map(c => h("td", {class: c[1]}, bar()))))));
}

function build(el, cat, uses, signal) {
  const filter = h("input", {type: "search", id: "add-filter", class: "input", placeholder: "Find a site or a kind",
    "aria-label": "Find a site or a kind", "aria-keyshortcuts": "/", autocomplete: "off", spellcheck: "false", value: want.q,
    "aria-controls": "add-rows"});
  let typed = false;
  filter.addEventListener("input", () => {
    if (typed) return;
    typed = true;
    requestAnimationFrame(() => setTimeout(() => {
      typed = false;
      if (ui?.filter === filter) refine({q: filter.value.trim()});
    }, 0));
  });
  // Enter takes the first match, the arrow down the list.
  filter.addEventListener("keydown", e => {
    if (e.key === "Enter") {
      const first = ui.tbody.querySelector(".row-link");
      if (first) {
        e.preventDefault();
        first.click();
      }
    } else if (e.key === "ArrowDown") {
      const first = ui.tbody.querySelector(".row-link");
      if (first) {
        e.preventDefault();
        first.focus();
      }
    }
  });
  const protoButtons = Object.entries(PROTOCOLS).map(([k, label]) => {
    const b = h("button", {type: "button", class: "segment", "data-protocol": k}, label);
    b.addEventListener("click", () => refine({protocol: k}));
    return b;
  });
  const privacy = h("select", {id: "add-privacy", class: "input select", "aria-label": "Privacy"},
    h("option", {value: ""}, "Any privacy"), Object.entries(PRIVACY).map(([k, label]) => h("option", {value: k}, label)));
  privacy.addEventListener("change", () => refine({privacy: privacy.value}));
  const lang = h("select", {id: "add-lang", class: "input select", "aria-label": "Language"},
    h("option", {value: ""}, "Any language"), cat.langs.map(([l, name]) => h("option", {value: l}, name)));
  lang.addEventListener("change", () => refine({lang: lang.value}));
  const tbody = h("tbody", {id: "add-rows"});
  const tbl = table([]);
  tbl.querySelector("tbody").replaceWith(tbody);
  const countLine = h("p", {class: "ix-count muted", "aria-live": "polite"});
  const none = h("div", {class: "ix-none", hidden: true});
  const pager = h("nav", {class: "pager", "aria-label": "Pages"});
  const root = h("div", {class: "add-pick"},
    h("div", {class: "toolbar"},
      h("div", {class: "filter-box"}, filter, h("kbd", {class: "key-hint", "aria-hidden": "true"}, "/")),
      h("div", {class: "segmented", role: "group", "aria-label": "Protocol"}, protoButtons),
      privacy, lang, countLine),
    tbl, none, pager);
  fill(el, root);
  ui = {el, root, cat, uses, filter, protoButtons, privacy, lang, tbody, tbl, countLine, none, pager};

  // A row's whole width chooses it (its name is the link, for the keyboard and for new tabs).
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr");
    if (!tr || e.target.closest("a") || getSelection().toString()) return;
    tr.querySelector("a")?.click();
  });
  // Up and down move between the rows' links; up from the first goes back to the field.
  tbody.addEventListener("keydown", e => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" || !e.target.matches(".row-link")) return;
    e.preventDefault();
    const links = [...tbody.querySelectorAll(".row-link")];
    const at = links.indexOf(e.target) + (e.key === "ArrowDown" ? 1 : -1);
    (at < 0 ? filter : links[Math.min(at, links.length - 1)]).focus();
  });
  const onKey = e => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.key !== "/") return;
    const t = e.target;
    if (t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
    if (document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    filter.focus();
    filter.select();
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => {
    document.removeEventListener("keydown", onKey);
    if (ui?.root === root) ui = null;
  });
}

// Every query word must be found (in the name, the id or the description); the best matches first:
// the name starting with the query, then holding it, then holding every word, then the rest.
function matches() {
  const q = fold(want.q.trim());
  const words = q.split(/\s+/).filter(Boolean);
  const rank = it => it.name_.startsWith(q) ? 0 : it.name_.includes(q) ? 1 : words.every(w => it.name_.includes(w)) ? 2 : 3;
  const out = [];
  for (const it of ui.cat.items) {
    if (want.protocol !== "all" && it.protocol !== want.protocol) continue;
    // A Generic site can be any site: it stays whatever privacy or language is asked.
    if (!it.generic && want.privacy && it.privacy !== want.privacy) continue;
    if (!it.generic && want.lang && it.language !== want.lang) continue;
    if (words.length && !words.every(w => it.text.includes(w))) continue;
    // A Generic site found by its protocol's words ("nzb") comes after names starting with the query,
    // before the rest: it is what a site of any name needs.
    out.push(words.length ? {it, r: it.generic ? Math.min(rank(it), 0.5) : rank(it)} : {it, r: it.generic ? 0 : 1});
  }
  return out.sort((a, b) => a.r - b.r || collate(a.it.name, b.it.name)).map(x => x.it);
}

function draw() {
  if (!ui) return;
  const {tbody, countLine, none, pager, cat} = ui;
  for (const b of ui.protoButtons) b.setAttribute("aria-pressed", String(b.dataset.protocol === want.protocol));
  ui.privacy.value = want.privacy;
  ui.lang.value = ui.lang.querySelector(`option[value="${CSS.escape(want.lang)}"]`) ? want.lang : "";
  const shown = matches();
  const pages = Math.max(1, Math.ceil(shown.length / PAGE));
  const page = Math.min(want.page, pages);
  const first = (page - 1) * PAGE;
  const slice = shown.slice(first, first + PAGE);
  const filtered = want.q || want.protocol !== "all" || want.privacy || want.lang;
  fill(countLine, filtered ? `${count(shown.length)} of ${count(cat.items.length)}` : `${count(cat.items.length)} to choose from`);
  fill(tbody, slice.map(row));
  ui.tbl.hidden = !slice.length;
  none.hidden = slice.length !== 0;
  if (!slice.length) {
    const clear = h("button", {type: "button", class: "btn"}, "Clear filters");
    clear.addEventListener("click", () => {
      ui.filter.value = "";
      refine({q: "", protocol: "all", privacy: "", lang: ""});
      ui.filter.focus();
    });
    fill(none, h("p", null, want.q ? ["Nothing matches “", h("bdi", null, want.q), "”",
      want.protocol !== "all" || want.privacy || want.lang ? " with these filters." : "."] : "Nothing matches these filters."),
    h("p", {class: "muted"}, "A site that answers the Torznab or Newznab API itself can be added as ",
      h("a", {href: "#/add/torznab"}, "Generic Torznab"), " or ", h("a", {href: "#/add/newznab"}, "Generic Newznab"), "."),
    clear);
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
}

const none = text => h("span", {class: "muted"}, text);

function row(it) {
  const used = ui.uses.get(it.key) || 0;
  const v = it.verification;
  return h("tr", {"data-key": it.key},
    h("td", {class: "c-name"}, h("a", {class: "row-link", href: hrefOf(it), title: it.name}, h("bdi", null, it.name)),
      used ? h("span", {class: "tag used", title: `You have ${plural(used, "indexer")} of it`}, used === 1 ? "Added" : `${used} added`) : null),
    h("td", {class: "c-proto"}, it.protocol === "usenet" ? "Usenet" : "Torrent"),
    h("td", {class: "c-privacy"}, it.privacy ? PRIVACY[it.privacy] || it.privacy : none("Any")),
    h("td", {class: "c-lang"}, it.language ? h("span", {title: it.language}, langName(it.language)) : none("Any")),
    h("td", {class: "c-level"}, v ? h("span", {title: levelTitle(v)}, LEVELS[v.level] || v.level)
      : none("The site's own API")),
    h("td", {class: "c-desc muted", title: it.description, dir: "auto"}, it.description));
}

// ---- the form -----------------------------------------------------------------------------------

function formSkeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "add-form", "aria-busy": "true"}, h("p", {class: "muted", role: "status"}, "Reading the definitions…"),
    Array.from({length: 4}, () => h("div", {class: "field"}, bar(), h("div", {class: "input skeleton-box"}))));
}

function facts(it) {
  return [it.protocol === "usenet" ? "Usenet" : "Torrent", it.privacy && PRIVACY[it.privacy], it.language && langName(it.language)]
    .filter(Boolean).join(" · ");
}

// The facts line: each fact whole on a line (a narrow screen breaks between them, not inside).
function head(name, description, line, lineTitle) {
  return h("div", {class: "add-head"},
    h("h2", {id: "add-title", dir: "auto"}, name),
    description ? h("p", {class: "muted", dir: "auto"}, description) : null,
    line ? h("p", {class: "add-facts", title: lineTitle}, line.split(" · ").map((f, i) => [i ? " · " : null, h("span", null, f)])) : null);
}

/** Why a site's address will be refused, or null (IndexerInput's baseUrl: http(s), no user, query or fragment). */
export function urlProblem(text, {query = false, user = "the API key goes below"} = {}) {
  if (!text) return "Enter the site's address.";
  let u;
  try { u = new URL(text); } catch (e) { return "Enter a whole address, starting with http:// or https://."; }
  if (u.protocol !== "http:" && u.protocol !== "https:") return "The address must start with http:// or https://.";
  if (/\s/.test(text)) return "Leave spaces out of the address.";
  if (u.username || u.password) return `Leave the user name out of the address; ${user}.`;
  if (!query && (u.search || text.includes("?"))) return "Leave the query (from ?) out; parameters go under Additional parameters.";
  if (u.hash || text.includes("#")) return "Leave the part from # out.";
  return null;
}

// The words of a definition's text to show (its `info` settings): it may hold HTML, which is never
// parsed. Tags are dropped, a line break or a list item starts a new line, a link keeps its words
// and shows its address after them; character references are read. Shown as text (pre-line).
const ENTITIES = {amp: "&", lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: " "};
export function infoText(html) {
  const plain = s => s.replace(/<[^>]*>/g, "");
  return String(html || "")
    .replace(/\s+/g, " ")
    .replace(/<a\b[^>]*?\bhref\s*=\s*(["'])(.*?)\1[^>]*>(.*?)<\/a\s*>/gi, (m, q, url, words) => {
      const w = plain(words).trim();
      return /^https?:\/\//i.test(url) && w !== url ? `${w} (${url})` : w || url;
    })
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<li\b[^>]*>/gi, "\n• ")
    .replace(/<\/?(p|div|ul|ol|li|h[1-6]|table|tr)\b[^>]*>/gi, "\n")
    .replace(/<[^>]*>/g, "")
    .replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (m, e) => {
      if (e[0] !== "#") return ENTITIES[e.toLowerCase()] ?? m;
      const n = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
      return n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : m;
    })
    .split("\n").map(l => l.replace(/[  ]+/g, " ").trim()).filter(Boolean).join("\n");
}

// The text of dredgr's own `info` variants, which the definition only names.
const INFO = {
  info_cookie: ["How to get the cookie", "Log in to the site in your browser and open its developer tools (F12). In the Network tab, choose a request to the site and copy the whole value of its Cookie request header. A cookie stops working when you log out of the site or it runs out; copy it again then."],
  info_useragent: ["How to get the user agent", "The site ties the cookie to the browser it was made in: dredgr must send that browser's User-Agent. In the same developer tools, copy the value of the User-Agent request header."],
  info_flaresolverr: ["Bot protection", "This site may check its visitors with Cloudflare's or DDoS-Guard's bot protection. If its test fails for that, add a FlareSolverr as a proxy and give it and this indexer the same tag."],
  info_category_8000: ["Categories", "The site does not say what its releases are: dredgr files every one of them under Other (8000)."],
};

// What every form needs besides its own data: the indexers' names (a taken one is refused in
// place), /tags and /syncprofiles for the options, and the options' module (screens/options.js,
// fetched beside the reads: the picker never needs it). A read that fails is quiet: the names are
// then checked by dredgr (409), the tags or profiles not offered.
async function readNames(el, signal, also) {
  const quiet = (op, path, f) => has(op) ? api(path, {signal}).then(f,
    e => { if (e.name === "AbortError" || e.kind === "unauthorized") throw e; return null; }) : Promise.resolve(null);
  const names = quiet("GET /indexers", "indexers", list => new Set(list.map(ix => ix.name.toLowerCase())));
  const tags = quiet("GET /tags", "tags", list => list.toSorted((a, b) => collate(a.label, b.label)));
  const profiles = quiet("GET /syncprofiles", "syncprofiles", list => list.toSorted((a, b) => a.id - b.id));
  const [n, extra, t, p, mod] = await pending(el, Promise.all([names, also, tags, profiles, import("./options.js")]), formSkeleton);
  return [n || new Set(), extra, {tags: t, profiles: p, options: mod.options}];
}

// A name no indexer has: the site's own, or with a number after it when the user has one of it.
function freeName(names, name) {
  if (!name) return "";
  let n = 1, v = name;
  while (names.has(v.toLowerCase())) v = `${name} (${++n})`;
  return v;
}

function nameField(names, value) {
  value = freeName(names, value);
  const fld = field("add-name", "Name", input("add-name", {value, required: true, dir: "auto"}), "What the apps and dredgr call it.");
  return [fld, () => {
    const v = fld.control.value.trim();
    return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another indexer is called “${v}”.` : null;
  }];
}

// The Generic form (G4a): a site that answers the Torznab or Newznab API itself, or a preset of one.
function genericForm(el, names, shared, {kind, preset: it = null}, signal) {
  const preset = it?.preset || null;
  const usenet = kind === "newznab";
  const generic = GENERIC.find(g => g.kind === kind);
  const name = nameField(names, preset ? preset.name : "");
  const url = field("add-url", "Site address", input("add-url", {type: "url", class: "input mono", value: preset ? preset.baseUrl : "",
    required: true, placeholder: "https://indexer.example", inputmode: "url"}),
  preset ? "The preset's address; change it only if the site moved." : "Where the site's API answers, without its path.");
  const path = field("add-path", "API path", input("add-path", {class: "input mono", value: preset ? preset.apiPath : "/api"}),
    "Comes after the address; /api for most sites.");
  const secret = secretInput("add-key", "key", {required: preset?.apiKeyRequired || null});
  const key = field("add-key", preset?.apiKeyRequired ? "API key" : optional("API key"), secret.control,
    "From your account's page at the site. dredgr keeps it and never shows it again.", secret.row);
  const params = field("add-params", optional("Additional parameters"),
    input("add-params", {class: "input mono"}), "Added to every search URL as written, such as &extended=1. Usually empty.");
  const opts = shared.options({kind, tags: shared.tags, profiles: shared.profiles});
  page(el, signal, {
    head: head(it ? it.name : generic.name, it ? it.description : generic.description,
      [facts(it || generic), preset ? `Preset of ${usenet ? "Generic Newznab" : "Generic Torznab"}` : null].filter(Boolean).join(" · ")),
    fields: [name[0].box, url.box, path.box, key.box, params.box, opts.box],
    checks: [
      name,
      [url, () => urlProblem(url.control.value.trim())],
      [path, () => /^\//.test(path.control.value.trim()) || !path.control.value.trim() ? null : "Start the path with /."],
      [key, () => preset?.apiKeyRequired && !secret.control.value.trim() ? `${preset.name} needs your API key.` : null],
      ...opts.checks,
    ],
    prepare: opts.prepare,
    focus: preset ? secret.control : name[0].control,
    body: () => ({
      name: name[0].control.value.trim(), kind, baseUrl: url.control.value.trim(),
      generic: {apiPath: path.control.value.trim() || "/api", apiKey: secret.control.value.trim() || null,
        additionalParameters: params.control.value.trim() || null},
      ...opts.body(),
    }),
  });
}

// A definition's or a native tracker's form (G4b): the address from its links (or one's own), then
// its settings in the definition's order, each by its type. A setting left at the definition's
// default is not sent: the indexer then keeps following the definition's default.
function definitionForm(el, names, shared, it, signal) {
  const def = it.def;
  const native = def.kind === "native";
  const name = nameField(names, def.name);
  const checks = [name];
  const fields = [name[0].box];

  // The address: one of the definition's links, or another one; a native without links (Torrent
  // RSS Feed) takes a feed's whole address, its query included.
  let address;
  if (!def.links.length) {
    const url = field("add-url", "Feed address", input("add-url", {type: "url", class: "input mono", required: true,
      placeholder: "https://site.example/rss?passkey=…", inputmode: "url"}), "The feed's whole address, with its query (a passkey, the categories).");
    fields.push(url.box);
    checks.push([url, () => urlProblem(url.control.value.trim(), {query: true, user: "the login goes under Settings"})]);
    address = () => url.control.value.trim();
  } else {
    const site = h("select", {id: "add-site", class: "input select mono", "aria-describedby": "add-site-hint"},
      def.links.map(l => h("option", {value: l}, l)), h("option", {value: ""}, "Another address…"));
    const url = field("add-url", "Another address", input("add-url", {type: "url", class: "input mono", required: true,
      placeholder: "https://site.example", inputmode: "url"}), "A mirror the definition does not list, or the site's new address.");
    url.box.hidden = true;
    site.addEventListener("change", () => {
      url.box.hidden = site.value !== "";
      if (site.value === "") url.control.focus();
      else say(url, null);
    });
    fields.push(h("div", {class: "field"}, h("label", {class: "label", for: "add-site"}, "Site address"), site,
      h("p", {class: "field-hint muted", id: "add-site-hint"}, def.links.length > 1
        ? `The usual address first; ${count(def.links.length - 1)} more the site answers at.` : "The site's address, or another one it answers at.")),
    url.box);
    checks.push([url, () => site.value === "" ? urlProblem(url.control.value.trim(), {user: "the login goes under Settings"}) : null]);
    address = () => site.value || url.control.value.trim();
  }

  // The settings. Each value setting gives `value()`: its text to send, or undefined to leave it out.
  const values = [];
  const shown = [];
  def.settings.forEach((s, i) => {
    const id = `add-set-${i}`;
    const label = s.label || s.name;
    const dflt = s.default;
    if (s.type.startsWith("info")) {
      const [title, words] = INFO[s.type] && !s.default ? INFO[s.type] : [s.label, infoText(s.default)];
      if (!words) return;
      shown.push(h("div", {class: "setting-info"}, icon("notice"), h("div", null,
        title ? h("p", {class: "setting-info-title", dir: "auto"}, title) : null,
        h("p", {class: "info-text", dir: "auto"}, words))));
      return;
    }
    if (s.type === "checkbox") {
      const box = h("input", {type: "checkbox", id, class: "pick", checked: dflt === "true", "aria-describedby": s.help ? `${id}-hint` : null});
      // A label of a sentence or more (the definition's) reads better in the body's weight.
      shown.push(h("div", {class: "check-field"}, h("label", {class: label.length > 60 ? "check long" : "check", for: id}, box, h("span", {dir: "auto"}, label)),
        s.help ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, s.help) : null));
      values.push({s, value: () => {
        const v = String(box.checked);
        return v === (dflt === "true" ? "true" : "false") ? undefined : v;
      }});
      return;
    }
    if (s.type === "multi-select") {
      const on = new Set((dflt || "").split(",").filter(Boolean));
      const boxes = s.options.map((o, j) => h("input", {type: "checkbox", id: `${id}-${j}`, class: "pick", value: o.value, checked: on.has(o.value)}));
      const set = h("fieldset", {class: "field multi", "aria-describedby": s.help ? `${id}-hint` : null},
        h("legend", {class: "label", dir: "auto"}, label),
        s.help ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, s.help) : null,
        h("div", {class: "multi-options"}, s.options.map((o, j) => h("label", {class: "check", for: `${id}-${j}`}, boxes[j],
          h("span", {dir: "auto"}, o.label)))));
      shown.push(set);
      values.push({s, value: () => {
        const v = boxes.filter(b => b.checked).map(b => b.value).join(",");
        return v === [...on].join(",") ? undefined : v;
      }});
      return;
    }
    if (s.type === "select") {
      const sel = h("select", {id, class: "input select", required: dflt === null || null},
        dflt === null ? h("option", {value: ""}, "Choose one") : null,
        s.options.map(o => h("option", {value: o.value, selected: o.value === dflt}, o.label)));
      const fld = field(id, label, sel, s.help || (dflt === null ? "The definition chooses none for you." : null));
      shown.push(fld.box);
      if (dflt === null) checks.push([fld, () => sel.value ? null : `Choose a ${label.toLowerCase()}: the site needs one.`]);
      values.push({s, value: () => sel.value === (dflt ?? "") ? undefined : sel.value});
      return;
    }
    // text, password, number (a decimal number as text) and any type this GUI does not know: text.
    // Hidden as typed: a password, and a definition's credential its type calls text (an API key,
    // a cookie, a passkey: dredgr keeps every such text secret, but a user name need not be hidden).
    const password = s.type === "password" || s.secret && /key$|cookie|pass|token$|^pin$|^pid$/i.test(s.name);
    const number = s.type === "number";
    const secret = password ? secretInput(id, label.toLowerCase()) : null;
    const control = secret ? secret.control
      : input(id, {value: dflt || "", inputmode: number ? "decimal" : null, class: number ? "input short" : "input", dir: number ? null : "auto"});
    const words = native && !s.required ? optional(label) : label;
    const fld = field(id, words, control, s.help, secret?.row);
    shown.push(fld.box);
    const read = () => password ? control.value : control.value.trim();
    checks.push([fld, () => {
      const v = read();
      if (s.required && !v.trim()) return `Enter your ${label.toLowerCase()}: ${def.name} needs it.`;
      if (number && v && !/^[+-]?(\d+\.?\d*|\.\d+)$/.test(v)) return "Enter a number, such as 50 or 1.5.";
      return null;
    }]);
    values.push({s, value: () => read() === (dflt || "") ? undefined : read()});
  });
  if (shown.length) {
    fields.push(h("section", {class: "add-settings", "aria-labelledby": "add-settings-title"},
      h("h3", {id: "add-settings-title"}, "Settings"),
      native || def.privacy === "public" ? null
        : h("p", {class: "muted"}, "The definition does not mark which of these are needed; a private site needs your login or key."),
      shown));
  }

  const opts = shared.options({kind: def.kind, tags: shared.tags, profiles: shared.profiles});
  fields.push(opts.box);
  checks.push(...opts.checks);
  const v = def.verification;
  page(el, signal, {
    head: head(def.name, def.description, [facts(it), native ? "Built into dredgr" : null, v ? LEVELS[v.level] || v.level : null]
      .filter(Boolean).join(" · "), v ? levelTitle(v) : null),
    fields,
    checks,
    // A site with a login: its first field (the name is filled already); a public one: the name.
    focus: el => (def.privacy !== "public" && el.querySelector(".add-settings input:not([type=checkbox])")) || name[0].control,
    body: () => {
      const settings = values.map(x => ({name: x.s.name, value: x.value()})).filter(x => x.value !== undefined);
      return {name: name[0].control.value.trim(), kind: def.kind, definition: def.id, baseUrl: address(), settings, ...opts.body()};
    },
    prepare: opts.prepare,
  });
}

// The form's frame, shared: the fields given, Enabled, Save and Cancel, and the save itself. Save is
// dredgr's test then the save; a 400 to an enabled one offers "Save without testing" (forceSave);
// a 409 is the name.
function page(el, signal, {head: top, fields, checks, focus, body: bodyOf, prepare = null}) {
  const [name] = checks[0];
  const enable = h("input", {type: "checkbox", id: "add-enable", class: "pick", checked: true, "aria-describedby": "add-enable-hint"});
  const submit = h("button", {type: "submit", class: "btn primary", id: "add-save"}, "Save");
  const status = h("p", {class: "add-status muted", role: "status"});
  // Below the buttons: an answer arriving seconds after the click moves nothing above it.
  const problem = h("div", {class: "import-problem", role: "alert", id: "add-problem"});
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    fields,
    h("div", {class: "check-field"}, h("label", {class: "check", for: "add-enable"}, enable, h("span", null, "Enabled")),
      h("p", {class: "field-hint muted", id: "add-enable-hint"}, "The apps search it once saved. dredgr tests the site first.")),
    h("div", {class: "form-actions"}, submit, h("a", {class: "btn", href: "#/indexers"}, "Cancel"), status),
    problem);
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: back}, icon("back"), h("span", null, "Choose another")), top, f));

  // A field is checked when left, and again as it is corrected once it showed a problem. Left by a
  // press on something else in the form, its message waits until that press's click has landed (a
  // message appearing between press and release moves what is below from under the pointer); left
  // for Save or Cancel, none (Save checks everything itself). Safari does not focus a button it
  // clicks: the press itself says it.
  let pressing = null; // what the pointer is pressing in the form: "leave" (Save, Cancel, back), "other"
  const later = [];
  el.querySelector(".add-form").addEventListener("pointerdown", e => {
    pressing = e.target.closest(".form-actions, .back-link") ? "leave" : "other";
    addEventListener("pointerup", () => setTimeout(() => {
      pressing = null;
      for (const f of later.splice(0)) f();
    }, 0), {once: true});
  });
  for (const [fld, check] of checks) {
    const event = fld.control.tagName === "SELECT" ? "change" : "input";
    fld.control.addEventListener("blur", e => {
      if (pressing === "leave" || e.relatedTarget?.closest?.(".form-actions, .back-link") || !fld.control.value.trim()) return;
      const run = () => { if (fld.control.isConnected) say(fld, check()); };
      if (pressing) later.push(run);
      else run();
    });
    fld.control.addEventListener(event, () => { if (fld.control.getAttribute("aria-invalid") === "true") say(fld, check()); });
  }

  let saving = false;
  const save = async force => {
    if (saving) return;
    let bad = null;
    for (const [fld, check] of checks) {
      const why = check();
      say(fld, why);
      if (why && !bad) bad = fld;
    }
    fill(problem);
    if (bad) {
      const closed = bad.control.closest("details:not([open])");
      if (closed) closed.open = true;
      bad.control.focus();
      return;
    }
    const on = enable.checked;
    let body = {name: name.control.value.trim()};
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, on && !force ? "Testing…" : "Saving…");
    fill(status, on && !force ? "dredgr is testing the site; a slow site takes a while." : "");
    try {
      await prepare?.(); // the new tags, made first: the indexer names them by id
      body = {...bodyOf(), enable: on};
      const ix = await api("indexers", {method: "POST", body, query: force ? {forceSave: "true"} : null});
      if (signal.aborted) {
        toast(`Added ${ix.name}.`, {action: {label: "Show it", run: () => { location.hash = `#/indexers/${ix.id}`; }}});
        return;
      }
      toast(on && force ? `Added ${ix.name} without testing it.` : `Added ${ix.name}.`);
      location.hash = `#/indexers/${ix.id}`;
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      if (signal.aborted) { // left meanwhile: a note says it
        toast(`${body.name} was not added.`, {tone: "danger", detail: e.kind === "unreachable" ? "dredgr did not answer." : e.problem?.detail || e.message});
        return;
      }
      if (e.tag) {
        fill(problem, icon("error"), h("div", null,
          h("p", {class: "problem-head"}, `Not saved: the tag “${e.tag}” was not made`),
          h("p", {class: "problem-detail", dir: "auto"}, e.kind === "unreachable" ? "dredgr is not answering. Try again once it is back."
            : e.problem?.detail || e.message)));
        submit.focus();
      } else if (e.status === 409) {
        say(name, e.problem?.detail || "Another indexer has this name.");
        name.control.focus();
      } else {
        const tested = on && !force && e.status === 400;
        const anyway = tested ? h("button", {type: "button", class: "btn"}, "Save without testing") : null;
        anyway?.addEventListener("click", () => save(true));
        fill(problem, icon("error"), h("div", null,
          h("p", {class: "problem-head"}, e.kind === "unreachable" ? "dredgr is not answering"
            : tested ? "Not saved: the site's test or a value failed" : "Not saved"),
          h("p", {class: "problem-detail", dir: "auto"}, e.kind === "unreachable" ? "Nothing was saved. Try again once it is back."
            : e.problem?.detail || e.message),
          anyway ? h("p", {class: "muted"}, "Saved without a test it goes to the apps as it is; its searches then show whether the site works.") : null,
          anyway ? h("p", {class: "problem-ways"}, anyway) : null));
        (anyway || submit).focus();
      }
    } finally {
      saving = false;
      if (submit.isConnected) {
        submit.removeAttribute("aria-disabled");
        fill(submit, "Save");
        fill(status);
      }
    }
  };
  f.addEventListener("submit", e => {
    e.preventDefault();
    save(false);
  });
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) {
    setTimeout(() => { if (!signal.aborted) (typeof focus === "function" ? focus(el) : focus).focus(); }, 0);
  }
}
