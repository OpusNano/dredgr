// The Add screen's picker (docs/GUI.md screen 4; G4a, U-16): one list of everything an indexer can
// be made of (screens/add.js reads it), found by name, id or description, filtered by protocol,
// privacy and language, all in the URL; pages of 50. Typing and the filters replace the URL (no
// history entry each), a page is a link; a row opens its form.

import {api} from "../api.js";
import {h, fill, count, plural, pending} from "../dom.js";
import {LEVELS, levelTitle} from "../levels.js";
import {PRIVACY, collate, langName, fold, read, nav} from "./add.js";

const PAGE = 50;
const PROTOCOLS = {all: "All", torrent: "Torrent", usenet: "Usenet"};
let ui = null; // the picker's parts while it shows
let want = null; // the picker's state the URL asks for
let sheet = null; // picker.css, loaded with the picker (U-29: out of every first load)
const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../picker.css", import.meta.url).href, onload: done, onerror: done})));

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
  nav.back = href(want);
  draw();
}

export function update({params, query}) {
  if (params.length || !ui) return false;
  want = parse(query);
  nav.back = href(want);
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

export async function picker(el, query, signal) {
  want = parse(query);
  nav.back = href(want);
  // The indexers already made, to mark what is in use; not needed to choose, so a failure is quiet.
  const made = api("indexers", {signal}).catch(e => {
    if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
    return [];
  });
  const [cat, indexers] = await pending(el, Promise.all([read(), made, styled()]), pickerSkeleton);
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
