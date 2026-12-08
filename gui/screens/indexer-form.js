import {api} from "../api.js";
import {h, icon, fill, count, pending, plural} from "../dom.js";
import {has} from "../openapi.js";
import {LEVELS, levelTitle} from "../levels.js";
import {field, say, input, optional, secretInput, ask, checkAsLeft, focusBad} from "../form.js";
import {inputOf, patchOf, same} from "../input.js";
import {options} from "./options.js";
import {GENERIC, PRIVACY, collate, langName, readPresets, readDefinition, nav} from "./add.js";

let shown = null; // the form on show: {dirty(), name()}
// Screen readers announce a live region's notes only once the region is in the page: the notes'
// region is mounted at the form's first change, before any note.
let notes = null;
const ready = () => notes ||= import("../toast.js").then(m => { m.mount(); return m; });
const toast = (...a) => ready().then(m => m.toast(...a));
const problems = () => import("./save-problem.js");

export async function addForm({el, params, signal}) {
  const [kind, id, more] = params;
  shown = null;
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
    h("a", {class: "btn primary", href: nav.back}, "Choose what to add")));
}

export async function editForm({el, id, signal}) {
  shown = null;
  const n = /^\d{1,10}$/.test(id ?? "") ? Number(id) : NaN;
  const pair = Number.isNaN(n) ? Promise.resolve([null, null])
    : api(`indexers/${n}`, {signal}).then(ix => ix.kind === "definition" || ix.kind === "native"
      ? readDefinition(ix.kind, ix.definition).then(it => [ix, it]) : [ix, null],
    e => { if (e.status === 404) return [null, null]; throw e; });
  const [names, [ix, it], shared] = await readNames(el, signal, pair);
  if (!ix) {
    fill(el, h("div", {class: "state"}, h("p", null, `No indexer has the id ${Number.isNaN(n) ? "given" : n}; it may have been deleted.`),
      h("a", {class: "btn primary", href: "#/indexers"}, "Go to Indexers")));
    return;
  }
  names.delete(ix.name.toLowerCase());
  if (ix.kind === "torznab" || ix.kind === "newznab") return genericForm(el, names, shared, {kind: ix.kind, ix}, signal);
  const gone = {kind: ix.kind, id: ix.definition, name: ix.definition || ix.name, description: null, links: [ix.baseUrl],
    settings: [], privacy: null, language: null, verification: null};
  return definitionForm(el, names, shared, it || {def: gone, protocol: "torrent", privacy: null, language: null, missing: true}, signal, ix);
}

/** Leaving with changes not saved: a promise of whether to leave (asked), or null (nothing to lose). */
export function leave() {
  return shown?.dirty() ? ask(shown.name()) : null;
}

function formSkeleton() {
  const bar = () => h("span", {class: "skeleton-bar"});
  return h("div", {class: "add-form", "aria-busy": "true"}, h("p", {class: "muted", role: "status"}, "Reading the definitions…"),
    Array.from({length: 4}, () => h("div", {class: "field"}, bar(), h("div", {class: "input skeleton-box"}))));
}

function facts(it) {
  return [it.protocol === "usenet" ? "Usenet" : "Torrent", it.privacy && PRIVACY[it.privacy], it.language && langName(it.language)]
    .filter(Boolean).join(" · ");
}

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

// A definition's `info` text may hold HTML: it is never parsed, only reduced to its words.
const ENTITIES = {amp: "&", lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: " "};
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
    .split("\n").map(l => l.replace(/[  ]+/g, " ").trim()).filter(Boolean).join("\n");
}

// The text of dredgr's own `info` variants, which the definition only names.
const INFO = {
  info_cookie: ["How to get the cookie", "Log in to the site in your browser and open its developer tools (F12). In the Network tab, choose a request to the site and copy the whole value of its Cookie request header. A cookie stops working when you log out of the site or it runs out; copy it again then."],
  info_useragent: ["How to get the user agent", "The site ties the cookie to the browser it was made in: dredgr must send that browser's User-Agent. In the same developer tools, copy the value of the User-Agent request header."],
  info_flaresolverr: ["Bot protection", "This site may check its visitors with Cloudflare's or DDoS-Guard's bot protection. If its test fails for that, add a FlareSolverr as a proxy and give it and this indexer the same tag."],
  info_category_8000: ["Categories", "The site does not say what its releases are: dredgr files every one of them under Other (8000)."],
};

async function readNames(el, signal, also) {
  const quiet = (op, path, f) => has(op) ? api(path, {signal}).then(f,
    e => { if (e.name === "AbortError" || e.kind === "unauthorized") throw e; return null; }) : Promise.resolve(null);
  const names = quiet("GET /indexers", "indexers", list => new Set(list.map(ix => ix.name.toLowerCase())));
  const tags = quiet("GET /tags", "tags", list => list.toSorted((a, b) => collate(a.label, b.label)));
  const profiles = quiet("GET /syncprofiles", "syncprofiles", list => list.toSorted((a, b) => a.id - b.id));
  const [n, extra, t, p] = await pending(el, Promise.all([names, also, tags, profiles]), formSkeleton);
  return [n || new Set(), extra, {tags: t, profiles: p}];
}

function freeName(names, name) {
  if (!name) return "";
  let n = 1, v = name;
  while (names.has(v.toLowerCase())) v = `${name} (${++n})`;
  return v;
}

function nameField(names, value) {
  const fld = field("add-name", "Name", input("add-name", {value, required: true, dir: "auto"}), "What the apps and dredgr call it.");
  return [fld, () => {
    const v = fld.control.value.trim();
    return !v ? "Give it a name." : names.has(v.toLowerCase()) ? `Another indexer is called “${v}”.` : null;
  }];
}

/**
 * A secret's field (an API key, a password, a cookie). New, or not set: written, hidden, with its
 * show button. Set (editing): left empty it keeps its value, which dredgr never shows; typed, the
 * new one replaces it; "Remove" (where it may be empty) sends it empty. `hidden`: shown as dots.
 * `value()`: what was typed (`raw`: as typed, else trimmed), "" to remove, null to keep or leave unset.
 */
function secretField(id, what, label, hint, {set = false, removable = false, hidden = true, raw = false, attrs = {}} = {}) {
  const s = hidden ? secretInput(id, what, attrs) : {control: input(id, {dir: "auto", ...attrs}), row: null};
  const c = s.control;
  let gone = false;
  const words = () => [hint && !/[.!?:]$/.test(hint) ? `${hint}.` : hint, gone ? "Removed when you save; type a value to set a new one instead."
    : "Leave it empty to keep the saved one."].filter(Boolean).join(" ");
  const row = s.row || (set && removable ? h("div", {class: "input-row"}, c) : null);
  const state = set ? h("span", {class: "tag secret-state"}, "Set") : null;
  const fld = field(id, set ? [label, " ", state] : label, c, set ? words() : hint, row);
  if (set && removable) {
    const remove = h("button", {type: "button", class: "btn", value: "", "aria-describedby": `${id}-hint`}, "Remove");
    const show = () => {
      remove.value = gone ? "remove" : "";
      fill(remove, gone ? "Keep" : "Remove");
      fill(state, gone ? "Removed" : "Set");
      state.classList.toggle("gone", gone);
      fill(fld.box.querySelector(".field-hint"), words());
    };
    remove.addEventListener("click", () => {
      gone = !gone;
      if (gone) c.value = "";
      show();
    });
    c.addEventListener("input", () => {
      if (!gone || !c.value) return;
      gone = false;
      show();
    });
    row.append(remove);
  }
  const read = () => raw ? c.value : c.value.trim();
  return {fld, control: c, typed: read, kept: () => set && !gone,
    value: () => read() ? read() : gone ? "" : null};
}

function genericForm(el, names, shared, {kind, preset: it = null, ix = null}, signal) {
  const preset = it?.preset || null;
  const usenet = kind === "newznab";
  const generic = GENERIC.find(g => g.kind === kind);
  const g = ix?.generic;
  const name = nameField(names, ix ? ix.name : freeName(names, preset ? preset.name : ""));
  const url = field("add-url", "Site address", input("add-url", {type: "url", class: "input mono", value: ix ? ix.baseUrl : preset ? preset.baseUrl : "",
    required: true, placeholder: "https://indexer.example", inputmode: "url"}),
  preset ? "The preset's address; change it only if the site moved." : "Where the site's API answers, without its path.");
  const path = field("add-path", "API path", input("add-path", {class: "input mono", value: g ? g.apiPath : preset ? preset.apiPath : "/api"}),
    "Comes after the address; /api for most sites.");
  const key = secretField("add-key", "key", preset?.apiKeyRequired ? "API key" : optional("API key"),
    g?.apiKeySet ? null : "From your account's page at the site. dredgr keeps it and never shows it again.",
    {set: !!g?.apiKeySet, removable: true, attrs: {required: preset?.apiKeyRequired || null}});
  const params = field("add-params", optional("Additional parameters"),
    input("add-params", {class: "input mono", value: (g ? g.additionalParameters : preset?.additionalParameters) || ""}), "Added to every search URL as written, such as &extended=1. Usually empty.");
  const opts = options({kind, tags: shared.tags, profiles: shared.profiles, ix});
  page(el, signal, {
    ix,
    head: ix ? head(ix.name, null, `${facts(generic)} · ${generic.name}`)
      : head(it ? it.name : generic.name, it ? it.description : generic.description,
        [facts(it || generic), preset ? `Preset of ${usenet ? "Generic Newznab" : "Generic Torznab"}` : null].filter(Boolean).join(" · ")),
    fields: [name[0].box, url.box, path.box, key.fld.box, params.box, opts.box],
    checks: [
      name,
      [url, () => urlProblem(url.control.value.trim())],
      [path, () => /^\//.test(path.control.value.trim()) || !path.control.value.trim() ? null : "Start the path with /."],
      [key.fld, () => preset?.apiKeyRequired && !key.typed() ? `${preset.name} needs your API key.` : null],
      ...opts.checks,
    ],
    prepare: opts.prepare,
    focus: preset ? key.control : name[0].control,
    body: () => {
      const generic = {apiPath: path.control.value.trim() || "/api", apiKey: key.value(),
        additionalParameters: params.control.value.trim() || null};
      if (ix && generic.apiKey === null) delete generic.apiKey; // absent: kept as the indexer has it
      return {name: name[0].control.value.trim(), kind, baseUrl: url.control.value.trim(), generic, ...opts.body(!!ix)};
    },
  });
}

// New: a setting left at the definition's default is not sent, so the indexer keeps following the
// definition's default. Editing: the indexer's settings are sent back in their order, a secret not
// typed as null (kept).

function definitionForm(el, names, shared, it, signal, ix = null) {
  const def = it.def;
  const native = def.kind === "native";
  const name = nameField(names, ix ? ix.name : freeName(names, def.name));
  const checks = [name];
  const fields = [name[0].box];
  const had = new Map((ix?.settings || []).map(x => [x.name, x]));

  // A native without links (Torrent RSS Feed) takes a feed's whole address, its query included.
  let address;
  if (!def.links.length) {
    const url = field("add-url", "Feed address", input("add-url", {type: "url", class: "input mono", required: true, value: ix?.baseUrl || "",
      placeholder: "https://site.example/rss?passkey=…", inputmode: "url"}), "The feed's whole address, with its query (a passkey, the categories).");
    fields.push(url.box);
    checks.push([url, () => urlProblem(url.control.value.trim(), {query: true, user: "the login goes under Settings"})]);
    address = () => url.control.value.trim();
  } else {
    const own = ix && !def.links.includes(ix.baseUrl);
    const site = h("select", {id: "add-site", class: "input select mono", "aria-describedby": "add-site-hint"},
      def.links.map(l => h("option", {value: l, selected: l === ix?.baseUrl}, l)), h("option", {value: "", selected: own}, "Another address…"));
    const url = field("add-url", "Another address", input("add-url", {type: "url", class: "input mono", required: true, value: own ? ix.baseUrl : "",
      placeholder: "https://site.example", inputmode: "url"}), "A mirror the definition does not list, or the site's new address.");
    url.box.hidden = !own;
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

  const values = [];
  const shown = [];
  def.settings.forEach((s, i) => {
    const id = `add-set-${i}`;
    const label = s.label || s.name;
    const dflt = s.default;
    const was = had.get(s.name);
    const start = was && !was.secret ? was.value : dflt;
    const kept = v => was?.secret && v === (dflt ?? "") ? null : v;
    if (s.type.startsWith("info")) {
      const [title, words] = INFO[s.type] && !s.default ? INFO[s.type] : [s.label, infoText(s.default)];
      if (!words) return;
      shown.push(h("div", {class: "setting-info"}, h("div", null,
        title ? h("p", {class: "setting-info-title", dir: "auto"}, title) : null,
        h("p", {class: "info-text", dir: "auto"}, words))));
      return;
    }
    if (s.type === "checkbox") {
      const box = h("input", {type: "checkbox", id, class: "pick", checked: start === "true", "aria-describedby": s.help ? `${id}-hint` : null});
      shown.push(h("div", {class: "check-field"}, h("label", {class: label.length > 60 ? "check long" : "check", for: id}, box, h("span", {dir: "auto"}, label)),
        s.help ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, s.help) : null));
      values.push({s, dflt: dflt === "true" ? "true" : "false", form: () => kept(String(box.checked))});
      return;
    }
    if (s.type === "multi-select") {
      const on = new Set((start || "").split(",").filter(Boolean));
      const boxes = s.options.map((o, j) => h("input", {type: "checkbox", id: `${id}-${j}`, class: "pick", value: o.value, checked: on.has(o.value)}));
      const set = h("fieldset", {class: "field multi", "aria-describedby": s.help ? `${id}-hint` : null},
        h("legend", {class: "label", dir: "auto"}, label),
        s.help ? h("p", {class: "field-hint muted", id: `${id}-hint`, dir: "auto"}, s.help) : null,
        h("div", {class: "multi-options"}, s.options.map((o, j) => h("label", {class: "check", for: `${id}-${j}`}, boxes[j],
          h("span", {dir: "auto"}, o.label)))));
      shown.push(set);
      values.push({s, dflt: (dflt || "").split(",").filter(Boolean).join(","), form: () => {
        const v = boxes.filter(b => b.checked).map(b => b.value);
        return kept(v.length === on.size && v.every(x => on.has(x)) ? [...on].join(",") : v.join(","));
      }});
      return;
    }
    if (s.type === "select") {
      const sel = h("select", {id, class: "input select", required: start === null || null},
        start === null ? h("option", {value: ""}, "Choose one") : null,
        s.options.map(o => h("option", {value: o.value, selected: o.value === start}, o.label)));
      const fld = field(id, label, sel, s.help || (dflt === null ? "No default: choose one." : null));
      shown.push(fld.box);
      if (start === null) checks.push([fld, () => sel.value ? null : `Choose a ${label.toLowerCase()}: the site needs one.`]);
      values.push({s, dflt: dflt ?? "", form: () => kept(sel.value)});
      return;
    }
    // dredgr keeps every credential a definition types as text secret (an API key, a cookie, a
    // passkey): those are hidden as typed, but not a user name.
    const password = s.type === "password" || s.secret && /key$|cookie|pass|token$|^pin$|^pid$/i.test(s.name);
    const number = s.type === "number";
    const words = native && !s.required ? optional(label) : label;
    let read, control, fld, secret = null;
    if (was ? was.secret : s.secret && ix) {
      secret = secretField(id, label.toLowerCase(), words, s.help, {set: was?.set, removable: !s.required, hidden: password, raw: password,
        attrs: number ? {inputmode: "decimal", class: "input short"} : {}});
      ({control, fld} = secret);
      read = secret.typed;
    } else {
      const sec = password ? secretInput(id, label.toLowerCase()) : null;
      control = sec ? sec.control
        : input(id, {value: start || "", inputmode: number ? "decimal" : null, class: number ? "input short" : "input", dir: number ? null : "auto"});
      fld = field(id, words, control, s.help, sec?.row);
      read = () => password ? control.value : control.value.trim();
    }
    shown.push(fld.box);
    checks.push([fld, () => {
      const v = read();
      if (s.required && !v.trim() && !secret?.kept()) return `Enter your ${label.toLowerCase()}: ${def.name} needs it.`;
      if (number && v && !/^[+-]?(\d+\.?\d*|\.\d+)$/.test(v)) return "Enter a number, such as 50 or 1.5.";
      return null;
    }]);
    values.push({s, dflt: dflt || "", form: secret ? secret.value : read});
  });
  if (shown.length) {
    fields.push(h("section", {class: "add-settings", "aria-labelledby": "add-settings-title"},
      h("h3", {id: "add-settings-title"}, "Settings"),
      native || def.privacy === "public" || ix ? null
        : h("p", {class: "muted"}, "Your login for the site goes here: the fields it asks for, such as a user name and password or a cookie."),
      shown));
  }
  if (it.missing) {
    fields.push(h("div", {class: "setting-info"}, h("div", null,
      h("p", {class: "setting-info-title"}, "Settings"),
      h("p", null, `dredgr has no definition “${def.id}” now, so its settings cannot be shown here; saving keeps them as they are.`))));
  }

  const settingsOf = () => {
    if (!ix) {
      return values.map(x => [x, x.form()]).filter(([x, v]) => v !== null && v !== x.dflt).map(([x, value]) => ({name: x.s.name, value}));
    }
    const by = new Map(values.map(x => [x.s.name, x]));
    const out = ix.settings.map(x => ({name: x.name, value: by.has(x.name) ? by.get(x.name).form() : x.secret ? null : x.value}));
    for (const x of values) {
      const v = x.form();
      if (!had.has(x.s.name) && v !== null && v !== x.dflt) out.push({name: x.s.name, value: v});
    }
    return out;
  };

  const opts = options({kind: def.kind, tags: shared.tags, profiles: shared.profiles, ix, offer: def});
  fields.push(opts.box);
  checks.push(...opts.checks);
  const v = def.verification;
  page(el, signal, {
    ix,
    head: head(ix ? ix.name : def.name, ix ? null : def.description,
      [facts(it), ix && !it.missing && def.name !== ix.name ? def.name : null, native ? "Built into dredgr" : null, v ? LEVELS[v.level] || v.level : null]
        .filter(Boolean).join(" · "), v ? levelTitle(v) : null),
    fields,
    checks,
    focus: el => (!ix && def.privacy !== "public" && el.querySelector(".add-settings input:not([type=checkbox])")) || name[0].control,
    body: () => ({name: name[0].control.value.trim(), kind: def.kind, definition: def.id, baseUrl: address(), settings: settingsOf(),
      ...opts.body(!!ix)}),
    prepare: opts.prepare,
  });
}

// dredgr tests an enabled indexer before saving it and answers 400 when the test fails: only the
// text tells a failed test from a bad value, so a 400 to an enabled one offers "Save without
// testing" (forceSave). POST /indexer-test saves nothing; it leaves out the tags still to make (a
// tag not yet made carries no proxy).

function page(el, signal, {ix, head: top, fields, checks, focus, body: bodyOf, prepare = null}) {
  const [name] = checks[0];
  const file = ix?.source === "file";
  const away = ix ? `#/indexers/${ix.id}` : "#/indexers";
  const enable = h("input", {type: "checkbox", id: "add-enable", class: "pick", checked: ix ? ix.enable : true, "aria-describedby": "add-enable-hint"});
  const submit = h("button", {type: "submit", class: "btn primary", id: "add-save"}, "Save");
  const test = !ix && has("POST /indexer-test") ? h("button", {type: "button", class: "btn", id: "add-test"}, "Test") : null;
  const status = h("p", {class: "add-status muted", role: "status"});
  const problem = h("div", {class: "import-problem", role: "alert", id: "add-problem"});
  const note = file ? h("div", {class: "setting-info", id: "add-file"}, h("div", null,
    h("p", {class: "setting-info-title"}, "Listed in the config file"),
    h("p", null, "This indexer comes from dredgr's config file: change it there. dredgr reads the file at each start."))) : null;
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    h("fieldset", {class: "add-all", disabled: file || null},
      fields,
      h("div", {class: "check-field"}, h("label", {class: "check", for: "add-enable"}, enable, h("span", null, "Enabled")),
        h("p", {class: "field-hint muted", id: "add-enable-hint"}, ix ? "The apps search it while it is enabled. dredgr tests the site when a change is saved."
          : "The apps search it once saved. dredgr tests the site first."))),
    h("div", {class: "form-actions"}, file ? null : submit, test, h("a", {class: "btn", href: away}, file ? "Back" : "Cancel"), status),
    problem);
  if (file) for (const d of f.querySelectorAll("details")) d.open = true;
  fill(el, h("div", {class: "add-form"},
    ix ? h("a", {class: "back-link always", href: away}, h("span", null, "Back to the indexer"))
      : h("a", {class: "back-link always", href: nav.back}, h("span", null, "Choose another")),
    top, note, f));

  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" ? c.checked : c.value ?? ""));
  const start = snap();
  let done = false;
  let saving = false;
  let testing = false;
  const mine = {dirty: () => !file && !done && !saving && snap() !== start, name: () => ix?.name};
  shown = mine;
  const unload = e => { if (mine.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === mine) shown = null;
  });

  for (const type of ["input", "change", "submit"]) f.addEventListener(type, () => { ready(); problems(); }, {once: true});
  checkAsLeft(el.querySelector(".add-form"), checks, ready);

  const finish = (saved, words, captcha = false) => {
    done = true;
    if (signal.aborted) {
      toast(words, {action: {label: "Show it", run: () => { location.hash = `#/indexers/${saved.id}`; }}});
      return;
    }
    if (!captcha) toast(words);
    location.hash = `#/indexers/${saved.id}`;
    if (captcha) history.replaceState({...history.state, captcha: saved.id}, "");
  };
  const checked = () => {
    let bad = null;
    for (const [fld, check] of checks) {
      const why = check();
      say(fld, why);
      if (why && !bad) bad = fld;
    }
    fill(problem);
    problem.classList.remove("warn", "ok");
    submit.classList.add("primary");
    return bad;
  };
  const save = async (force, captcha = false) => {
    if (saving || testing || file) return;
    const bad = checked();
    if (bad) return focusBad(bad.control);
    const on = enable.checked;
    let body = {name: name.control.value.trim()};
    saving = true;
    submit.setAttribute("aria-disabled", "true");
    fill(submit, on && !force ? "Testing…" : "Saving…");
    fill(status, on && !force ? "dredgr is testing the site; a slow site takes a while." : "");
    try {
      await prepare?.(); // the new tags, made first: the indexer names them by id
      body = ix ? {...inputOf(ix), ...bodyOf(), enable: on} : {...bodyOf(), enable: on};
      // A save tests the site and syncs the apps: only a real change is sent.
      if (ix && !force && same(body, inputOf(ix))) return finish(ix, `Nothing changed in ${ix.name}.`);
      const saved = await api(ix ? `indexers/${ix.id}` : "indexers", {method: ix ? "PATCH" : "POST", body: ix ? patchOf(inputOf(ix), body) : body, query: force ? {forceSave: "true"} : null});
      const verb = ix ? "Saved" : "Added";
      const now = captcha && !signal.aborted;
      finish(saved, on && force ? `${verb} ${saved.name} without testing it.` : `${verb} ${saved.name}.`, now);
      if (now) import("../captcha.js").then(m => m.answerCaptcha({id: saved.id, name: saved.name, fetch: true, saved: verb,
        back: () => document.getElementById("ix-captcha") || document.getElementById("ix-test")}));
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      if (signal.aborted) {
        toast(ix ? `The changes to ${ix.name} were not saved` : `${body.name} was not added`, {tone: "danger",
          detail: e.kind === "unreachable" ? "dredgr is not answering. Nothing was saved; try again once it is back." : e.problem?.detail || e.message});
        return;
      }
      if (e.kind === "unreachable") {
        fill(problem, icon("error"), h("div", null,
          h("p", {class: "problem-head"}, e.tag ? `Not saved: the tag “${e.tag}” was not made` : "dredgr is not answering"),
          h("p", {class: "problem-detail"}, `${e.tag ? "dredgr is not answering. " : ""}Nothing was saved; try again once it is back.`)));
        submit.focus();
      } else (await problems()).show({e, problem, submit, name, ix, body, save});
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
  test?.addEventListener("click", async () => {
    if (saving || testing) return;
    const bad = checked();
    if (bad) return focusBad(bad.control);
    testing = true;
    for (const b of [test, submit]) b.setAttribute("aria-disabled", "true");
    fill(test, "Testing…");
    fill(status, "dredgr is testing the site; a slow site takes a while.");
    const said = (tone, head, detail) => {
      problem.classList.toggle("ok", tone === "ok");
      fill(problem, icon(tone === "ok" ? "ok" : "error"), h("div", null,
        h("p", {class: "problem-head"}, head), detail ? h("p", {class: "problem-detail", dir: "auto"}, detail) : null));
    };
    try {
      const t = await api("indexer-test", {method: "POST", body: {...bodyOf(), enable: enable.checked}, signal});
      if (t.ok) said("ok", `Works: the site gave ${plural(t.releases, "release")}`, "Nothing is saved yet: Save adds it.");
      else said("danger", "The site's test failed", t.reason);
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized" || signal.aborted) return;
      said("danger", e.kind === "unreachable" ? "dredgr is not answering" : "Not tested",
        e.kind === "unreachable" ? "Try again once it is back." : e.problem?.detail || e.message);
    } finally {
      testing = false;
      if (test.isConnected) {
        for (const b of [test, submit]) b.removeAttribute("aria-disabled");
        fill(test, "Test");
        fill(status);
      }
    }
  });
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) {
    if (!file) setTimeout(() => { if (!signal.aborted) (typeof focus === "function" ? focus(el) : focus).focus(); }, 0);
  }
}
