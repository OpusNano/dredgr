// The form of an indexer (docs/GUI.md screen 4), for a new one (#/add/{kind}[/{id}], screens/add.js)
// and to change one (#/edit/{id}, screens/edit.js; G4d, U-20): Generic sites and presets (G4a,
// U-16), definitions and native trackers from the settings schema (G4b, U-18), the options every
// kind shares (screens/options.js, G4c, U-19).
//
// A new one: Save sends POST /indexers; only what differs from dredgr's default is sent. Editing:
// the form filled from GET /indexers/{id}; secrets show as set (empty keeps them, typed replaces
// them, "Remove" empties one that may be empty); Save sends PUT /indexers/{id} with the indexer as
// it is (input.js) and the form's values over it, and only when something changed. dredgr tests an
// enabled indexer first and refuses it when the test fails; which 400 is a failed test and which a
// bad value only the text tells (GUI.md, API asks), so after a 400 to an enabled indexer "Save
// without testing" is offered (forceSave). A 409 is the name (or, editing, what its detail says).
// An indexer the config file lists is shown read only, with where it is changed. Leaving a form
// with changes asks first (`leave()`, main.js).

import {api} from "../api.js";
import {h, icon, fill, count, pending} from "../dom.js";
import {has} from "../openapi.js";
import {LEVELS, levelTitle} from "../levels.js";
import {field, say, input, optional, secretInput} from "../form.js";
import {inputOf, same} from "../input.js";
import {options} from "./options.js";
import {GENERIC, PRIVACY, collate, langName, readPresets, readDefinition, nav} from "./add.js";

let shown = null; // the form on show: {dirty(), name()}
// The notes (toast.js): not needed to show a form, so read once its use begins (a change, a press on
// Save), its region in the page by then (screen readers hear a region's first note only so).
let notes = null;
const ready = () => notes ||= import("../toast.js").then(m => { m.mount(); return m; });
const toast = (...a) => ready().then(m => m.toast(...a));

// ---- the routes ----------------------------------------------------------------------------------

/** #/add/{kind}[/{id}]: the form for a new indexer of what the picker offered. */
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

/** #/edit/{id}: the form filled from the indexer; its definition read too (its settings' schema). */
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
  // A definition dredgr no longer has: its settings cannot be shown, and are sent back as they are.
  const gone = {kind: ix.kind, id: ix.definition, name: ix.definition || ix.name, description: null, links: [ix.baseUrl],
    settings: [], privacy: null, language: null, verification: null};
  return definitionForm(el, names, shared, it || {def: gone, protocol: "torrent", privacy: null, language: null, missing: true}, signal, ix);
}

/** Leaving with changes not saved: a promise of whether to leave (asked), or null (nothing to lose). */
export function leave() {
  if (!shown?.dirty()) return null;
  const name = shown.name();
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "leave-title", "aria-describedby": "leave-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "leave-title"}, "Discard changes?"),
      h("p", {id: "leave-what", class: "muted"}, name ? ["Your changes to ", h("bdi", null, name), " are not saved yet."]
        : "What you entered is not saved yet."),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "stay", class: "btn", autofocus: true}, "Keep editing"),
        h("button", {type: "submit", value: "leave", class: "btn danger-btn"}, "Discard"))));
  document.body.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "leave");
  }));
}

// ---- the parts ----------------------------------------------------------------------------------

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

// What every form needs besides its own data: the indexers' names (a taken one is refused in
// place), /tags and /syncprofiles for the options. A read that fails is quiet: the names are then
// checked by dredgr (409), the tags or profiles not offered.
async function readNames(el, signal, also) {
  const quiet = (op, path, f) => has(op) ? api(path, {signal}).then(f,
    e => { if (e.name === "AbortError" || e.kind === "unauthorized") throw e; return null; }) : Promise.resolve(null);
  const names = quiet("GET /indexers", "indexers", list => new Set(list.map(ix => ix.name.toLowerCase())));
  const tags = quiet("GET /tags", "tags", list => list.toSorted((a, b) => collate(a.label, b.label)));
  const profiles = quiet("GET /syncprofiles", "syncprofiles", list => list.toSorted((a, b) => a.id - b.id));
  const [n, extra, t, p] = await pending(el, Promise.all([names, also, tags, profiles]), formSkeleton);
  return [n || new Set(), extra, {tags: t, profiles: p}];
}

// A name no indexer has: the site's own, or with a number after it when the user has one of it.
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
    : "Set, and never shown: leave it empty to keep it, or type a new one."].filter(Boolean).join(" ");
  const row = s.row || (set && removable ? h("div", {class: "input-row"}, c) : null);
  // Beside the label, whether it is set (an empty field alone would look unset).
  const state = set ? h("span", {class: "tag secret-state"}, "Set") : null;
  const fld = field(id, set ? [label, " ", state] : label, c, set ? words() : hint, row);
  if (set && removable) {
    // Its value says whether it is pressed: the form's "changed" sees it (page()).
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

// ---- the Generic form (G4a): a site that answers the Torznab or Newznab API itself, or a preset of one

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
    input("add-params", {class: "input mono", value: g?.additionalParameters || ""}), "Added to every search URL as written, such as &extended=1. Usually empty.");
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
      if (ix && generic.apiKey === null) delete generic.apiKey; // kept: as the indexer has it (input.js)
      return {name: name[0].control.value.trim(), kind, baseUrl: url.control.value.trim(), generic, ...opts.body(!!ix)};
    },
  });
}

// ---- a definition's or a native tracker's form (G4b) -----------------------------------------------
// The address from its links (or one's own), then its settings in the definition's order, each by
// its type. New: a setting left at the definition's default is not sent (the indexer then keeps
// following the definition's default). Editing: the indexer's settings sent back in their order,
// changed ones with their new value, secrets not typed as null (kept); a setting it did not have is
// added when it now differs from the default.

function definitionForm(el, names, shared, it, signal, ix = null) {
  const def = it.def;
  const native = def.kind === "native";
  const name = nameField(names, ix ? ix.name : freeName(names, def.name));
  const checks = [name];
  const fields = [name[0].box];
  const had = new Map((ix?.settings || []).map(x => [x.name, x])); // the indexer's, by name

  // The address: one of the definition's links, or another one; a native without links (Torrent
  // RSS Feed) takes a feed's whole address, its query included.
  let address;
  if (!def.links.length) {
    const url = field("add-url", "Feed address", input("add-url", {type: "url", class: "input mono", required: true, value: ix?.baseUrl || "",
      placeholder: "https://site.example/rss?passkey=…", inputmode: "url"}), "The feed's whole address, with its query (a passkey, the categories).");
    fields.push(url.box);
    checks.push([url, () => urlProblem(url.control.value.trim(), {query: true, user: "the login goes under Settings"})]);
    address = () => url.control.value.trim();
  } else {
    const own = ix && !def.links.includes(ix.baseUrl); // editing one at an address the definition does not list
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

  // The settings. Each value setting gives `form()`, the value the form holds (null: a secret kept
  // or left unset), and its default (a setting the indexer did not have is sent only when it differs).
  const values = [];
  const shown = [];
  def.settings.forEach((s, i) => {
    const id = `add-set-${i}`;
    const label = s.label || s.name;
    const dflt = s.default;
    const was = had.get(s.name);
    // What the form starts with: the indexer's value, or the default (a secret's is never shown).
    const start = was && !was.secret ? was.value : dflt;
    // A value the indexer holds as a secret (it should not, for these types): sent only when changed.
    const kept = v => was?.secret && v === (dflt ?? "") ? null : v;
    if (s.type.startsWith("info")) {
      const [title, words] = INFO[s.type] && !s.default ? INFO[s.type] : [s.label, infoText(s.default)];
      if (!words) return;
      shown.push(h("div", {class: "setting-info"}, icon("notice"), h("div", null,
        title ? h("p", {class: "setting-info-title", dir: "auto"}, title) : null,
        h("p", {class: "info-text", dir: "auto"}, words))));
      return;
    }
    if (s.type === "checkbox") {
      const box = h("input", {type: "checkbox", id, class: "pick", checked: start === "true", "aria-describedby": s.help ? `${id}-hint` : null});
      // A label of a sentence or more (the definition's) reads better in the body's weight.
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
        // The same choice as it started: its text as it was (the order the indexer had it in).
        return kept(v.length === on.size && v.every(x => on.has(x)) ? [...on].join(",") : v.join(","));
      }});
      return;
    }
    if (s.type === "select") {
      const sel = h("select", {id, class: "input select", required: start === null || null},
        start === null ? h("option", {value: ""}, "Choose one") : null,
        s.options.map(o => h("option", {value: o.value, selected: o.value === start}, o.label)));
      const fld = field(id, label, sel, s.help || (dflt === null ? "The definition chooses none for you." : null));
      shown.push(fld.box);
      if (start === null) checks.push([fld, () => sel.value ? null : `Choose a ${label.toLowerCase()}: the site needs one.`]);
      values.push({s, dflt: dflt ?? "", form: () => kept(sel.value)});
      return;
    }
    // text, password, number (a decimal number as text) and any type this GUI does not know: text.
    // Hidden as typed: a password, and a definition's credential its type calls text (an API key,
    // a cookie, a passkey: dredgr keeps every such text secret, but a user name need not be hidden).
    const password = s.type === "password" || s.secret && /key$|cookie|pass|token$|^pin$|^pid$/i.test(s.name);
    const number = s.type === "number";
    const words = native && !s.required ? optional(label) : label;
    let read, control, fld, secret = null;
    if (was ? was.secret : s.secret && ix) { // editing a secret: never shown, kept unless typed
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
        : h("p", {class: "muted"}, "The definition does not mark which of these are needed; a private site needs your login or key."),
      shown));
  }
  if (it.missing) {
    fields.push(h("div", {class: "setting-info"}, icon("notice"), h("div", null,
      h("p", {class: "setting-info-title"}, "Settings"),
      h("p", null, `dredgr has no definition “${def.id}” now, so its settings cannot be shown here; saving keeps them as they are.`))));
  }

  // New: what differs from the default. Editing: the indexer's own list first, in its order.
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

  const opts = options({kind: def.kind, tags: shared.tags, profiles: shared.profiles, ix});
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
    // A site with a login: its first field (the name is filled already); a public one: the name.
    focus: el => (!ix && def.privacy !== "public" && el.querySelector(".add-settings input:not([type=checkbox])")) || name[0].control,
    body: () => ({name: name[0].control.value.trim(), kind: def.kind, definition: def.id, baseUrl: address(), settings: settingsOf(),
      ...opts.body(!!ix)}),
    prepare: opts.prepare,
  });
}

// ---- the frame ----------------------------------------------------------------------------------
// Shared: the fields given, Enabled, Save and Cancel, and the save itself. Save is dredgr's test then
// the save; a 400 to an enabled one offers "Save without testing" (forceSave); a 409 is the name.

function page(el, signal, {ix, head: top, fields, checks, focus, body: bodyOf, prepare = null}) {
  const [name] = checks[0];
  const file = ix?.source === "file";
  const away = ix ? `#/indexers/${ix.id}` : "#/indexers";
  const enable = h("input", {type: "checkbox", id: "add-enable", class: "pick", checked: ix ? ix.enable : true, "aria-describedby": "add-enable-hint"});
  const submit = h("button", {type: "submit", class: "btn primary", id: "add-save"}, "Save");
  const status = h("p", {class: "add-status muted", role: "status"});
  // Below the buttons: an answer arriving seconds after the click moves nothing above it.
  const problem = h("div", {class: "import-problem", role: "alert", id: "add-problem"});
  // An indexer the config file lists: every field as it is, nothing to save.
  const note = file ? h("div", {class: "setting-info", id: "add-file"}, icon("notice"), h("div", null,
    h("p", {class: "setting-info-title"}, "Listed in the config file"),
    h("p", null, "This indexer comes from dredgr's config file: change it there. dredgr reads the file at each start."))) : null;
  const f = h("form", {class: "add-fields", novalidate: true, "aria-labelledby": "add-title"},
    h("fieldset", {class: "add-all", disabled: file || null},
      fields,
      h("div", {class: "check-field"}, h("label", {class: "check", for: "add-enable"}, enable, h("span", null, "Enabled")),
        h("p", {class: "field-hint muted", id: "add-enable-hint"}, ix ? "The apps search it while it is enabled. dredgr tests the site when a change is saved."
          : "The apps search it once saved. dredgr tests the site first."))),
    h("div", {class: "form-actions"}, file ? null : submit, h("a", {class: "btn", href: away}, file ? "Back" : "Cancel"), status),
    problem);
  // Read only: everything in view, "More options" too.
  if (file) for (const d of f.querySelectorAll("details")) d.open = true;
  fill(el, h("div", {class: "add-form"},
    ix ? h("a", {class: "back-link always", href: away}, icon("back"), h("span", null, "Back to the indexer"))
      : h("a", {class: "back-link always", href: nav.back}, icon("back"), h("span", null, "Choose another")),
    top, note, f));

  // Changes not saved: the form's values against what it started with (leaving asks, main.js).
  const snap = () => JSON.stringify([...f.elements].map(c => c.type === "checkbox" ? c.checked : c.value ?? ""));
  const start = snap();
  let done = false; // saved (or leaving after a save): nothing to ask
  let saving = false;
  const mine = {dirty: () => !file && !done && !saving && snap() !== start, name: () => ix?.name};
  shown = mine;
  const unload = e => { if (mine.dirty()) e.preventDefault(); };
  addEventListener("beforeunload", unload);
  signal.addEventListener("abort", () => {
    removeEventListener("beforeunload", unload);
    if (shown === mine) shown = null;
  });

  // A field is checked when left, and again as it is corrected once it showed a problem. Left by a
  // press on something else in the form, its message waits until that press's click has landed (a
  // message appearing between press and release moves what is below from under the pointer); left
  // for Save or Cancel, none (Save checks everything itself). Safari does not focus a button it
  // clicks: the press itself says it.
  let pressing = null; // what the pointer is pressing in the form: "leave" (Save, Cancel, back), "other"
  const later = [];
  for (const type of ["input", "change", "submit"]) f.addEventListener(type, ready, {once: true});
  el.querySelector(".add-form").addEventListener("pointerdown", e => {
    ready();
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

  // Done: the indexer's detail, with a note (left meanwhile: the note leads there).
  const finish = (saved, words, quiet = false) => {
    done = true;
    if (signal.aborted) {
      toast(words, {action: {label: "Show it", run: () => { location.hash = `#/indexers/${saved.id}`; }}});
      return;
    }
    if (!quiet) toast(words);
    location.hash = `#/indexers/${saved.id}`;
  };
  const save = async (force, captcha = false) => {
    if (saving || file) return;
    let bad = null;
    for (const [fld, check] of checks) {
      const why = check();
      say(fld, why);
      if (why && !bad) bad = fld;
    }
    fill(problem);
    problem.classList.remove("warn");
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
      body = ix ? {...inputOf(ix), ...bodyOf(), enable: on} : {...bodyOf(), enable: on};
      // Only a real change is saved (a save tests the site and syncs the apps).
      if (ix && !force && same(body, inputOf(ix))) return finish(ix, `Nothing changed in ${ix.name}.`);
      const saved = await api(ix ? `indexers/${ix.id}` : "indexers", {method: ix ? "PUT" : "POST", body, query: force ? {forceSave: "true"} : null});
      const verb = ix ? "Saved" : "Added";
      // Refused for a captcha: saved untested, now the site's image (captcha.js) over the detail, the
      // dialog saying what was saved (a note would wait under it).
      const now = captcha && !signal.aborted;
      finish(saved, on && force ? `${verb} ${saved.name} without testing it.` : `${verb} ${saved.name}.`, now);
      if (now) import("../captcha.js").then(m => m.answerCaptcha({id: saved.id, name: saved.name, fetch: true, saved: verb,
        back: () => document.getElementById("ix-captcha") || document.getElementById("ix-test")}));
    } catch (e) {
      if (e.name === "AbortError" || e.kind === "unauthorized") return;
      if (signal.aborted) { // left meanwhile: a note says it
        toast(ix ? `The changes to ${ix.name} were not saved.` : `${body.name} was not added.`, {tone: "danger",
          detail: e.kind === "unreachable" ? "dredgr did not answer." : e.problem?.detail || e.message});
        return;
      }
      if (e.tag) {
        fill(problem, icon("error"), h("div", null,
          h("p", {class: "problem-head"}, `Not saved: the tag “${e.tag}” was not made`),
          h("p", {class: "problem-detail", dir: "auto"}, e.kind === "unreachable" ? "dredgr is not answering. Try again once it is back."
            : e.problem?.detail || e.message)));
        submit.focus();
      } else if (e.status === 409 && (!ix || body.name.toLowerCase() !== ix.name.toLowerCase())) {
        say(name, e.problem?.detail || "Another indexer has this name.");
        name.control.focus();
      } else {
        const tested = on && !force && e.status === 400;
        // Which 400 met a captcha only its text tells (GUI.md, API asks): then saved untested and
        // the captcha answered at once. Any other: "Save without testing".
        const captcha = tested && body.kind === "definition" && /captcha/i.test(e.problem?.detail || "")
          && has("POST /indexers/{id}/captcha") && has("POST /indexers/{id}/captcha/answer");
        const anyway = tested ? h("button", {type: "button", class: captcha ? "btn primary" : "btn", id: "add-anyway"}, captcha ? "Save, then answer the captcha" : "Save without testing") : null;
        anyway?.addEventListener("click", () => save(true, captcha));
        // A captcha is no fault: the way on, in the warning's colours.
        problem.classList.toggle("warn", captcha);
        fill(problem, icon(captcha ? "warning" : "error"), h("div", null,
          h("p", {class: "problem-head"}, e.kind === "unreachable" ? "dredgr is not answering"
            : e.status === 404 && ix ? "Not saved: the indexer is gone"
            : captcha ? "Not saved: the site's login shows a captcha"
            : tested ? "Not saved: the site's test or a value failed" : "Not saved"),
          // dredgr's words for a captcha tell an API client what to call: the button says it here.
          captcha ? null : h("p", {class: "problem-detail", dir: "auto"}, e.kind === "unreachable" ? "Nothing was saved. Try again once it is back."
            : e.status === 404 && ix ? "It was deleted after this page read it." : e.problem?.detail || e.message),
          anyway ? h("p", {class: "muted"}, captcha ? "dredgr saves it untested, then shows the site's image: what you type logs it in and tests it."
            : "Saved without a test it goes to the apps as it is; its searches then show whether the site works.") : null,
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
    if (!file) setTimeout(() => { if (!signal.aborted) (typeof focus === "function" ? focus(el) : focus).focus(); }, 0);
  }
}
