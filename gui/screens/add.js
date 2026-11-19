// Add an indexer (docs/GUI.md screen 4; G4a, U-16): the picker over everything an indexer can be
// made of, then the form for the one chosen. Not in the navigation: Indexers' toolbar, its empty
// state and the palette lead here.
//
// #/add?q=text&protocol=usenet&privacy=private&lang=de-DE&page=2 is the picker (screens/picker.js):
// Generic Torznab and Generic Newznab, the presets (GET /presets) and the definitions with dredgr's
// native trackers (GET /definitions, about 0.9 MB: read when the picker first opens, kept for the
// page's life; the first read after dredgr starts takes seconds). A choice opens
// #/add/{kind}[/{id}]: kind torznab or newznab (a Generic site), preset/{id}, definition/{id},
// native/{id}: the forms (screens/indexer-form.js, which the edit screen shares, G4d).
//
// This module routes to the one of the two the URL names (each loads only with it: the forms' first
// load stays under its budget, U-20) and holds what both read: the presets, the catalogue, one
// definition.

import {api} from "../api.js";
import {has} from "../openapi.js";

export const title = "Add indexer";

export const PRIVACY = {public: "Public", semiPrivate: "Semi-private", private: "Private"};
export const GENERIC = [
  {kind: "torznab", id: "", name: "Generic Torznab", protocol: "torrent", also: "torznab torrent jackett",
    description: "Any torrent site or service that answers the Torznab API itself."},
  {kind: "newznab", id: "", name: "Generic Newznab", protocol: "usenet", also: "newznab usenet nzb",
    description: "Any Usenet indexer that answers the Newznab API itself."},
];
export const collate = new Intl.Collator("en", {sensitivity: "base", numeric: true}).compare;
let langNames = null;
export const langName = tag => {
  try {
    langNames ||= new Intl.DisplayNames(["en"], {type: "language"});
    return langNames.of(tag) || tag;
  } catch (e) { return tag; }
};
// Letters without their accents, in lower case: "Señor" is found by "senor".
export const fold = s => String(s).normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

// Kept for the page's life once read; a read under way is shared, a failed one tried again next time.
let presets = null; // the presets' items, once read (GET /presets: small, all a preset's form needs)
let catalogue = null; // {items, byKey, langs}: everything, once /definitions is read too
const reads = {};
/** The picker's last URL, for the form's way back to it. */
export const nav = {back: "#/add"};

const once = (name, f) => reads[name] ||= f().finally(() => { delete reads[name]; });

function item(it) {
  it.key = it.id ? `${it.kind}/${it.id}` : it.kind;
  it.name_ = fold(it.name);
  it.text = `${it.name_}\n${fold(it.id)}\n${fold(it.description)}\n${it.also || ""}`;
  return it;
}

export function readPresets() {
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

export function read() {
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
export function readDefinition(kind, id) {
  if (catalogue || !has("GET /definitions/{id}")) return read().then(cat => cat.byKey.get(`${kind}/${id}`) || null);
  return api(`definitions/${encodeURIComponent(id)}`).then(d => d.kind === kind ? defItem(d) : null,
    e => { if (e.status === 404) return null; throw e; });
}

// ---- the routes ----------------------------------------------------------------------------------

let shown = null; // the module on show: the picker's or the forms'

export async function render({el, params, query, signal}) {
  shown = null;
  const mod = await (params.length ? import("./indexer-form.js") : import("./picker.js"));
  shown = mod;
  return params.length ? mod.addForm({el, params, signal}) : mod.picker(el, query, signal);
}

export const update = ctx => shown?.update?.(ctx) ?? false;
/** The palette's actions here. */
export const commands = () => shown?.commands?.() ?? [];
/** Leaving a form with changes asks first (main.js). */
export const leave = () => shown?.leave?.() ?? null;
