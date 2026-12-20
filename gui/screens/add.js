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
export const fold = s => String(s).normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

let presets = null;
let catalogue = null;
const reads = {};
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

// Null when there is none of that kind and id.
export function readDefinition(kind, id) {
  if (catalogue || !has("GET /definitions/{id}")) return read().then(cat => cat.byKey.get(`${kind}/${id}`) || null);
  return api(`definitions/${encodeURIComponent(id)}?kind=${encodeURIComponent(kind)}`).then(d => d.kind === kind ? defItem(d) : null,
    e => { if (e.status === 404) return null; throw e; });
}

let shown = null;

export async function render({el, params, query, signal}) {
  shown = null;
  const mod = await (params.length ? import("./indexer-form.js") : import("./picker.js"));
  shown = mod;
  return params.length ? mod.addForm({el, params, signal}) : mod.picker(el, query, signal);
}

export const update = ctx => shown?.update?.(ctx) ?? false;
export const commands = () => shown?.commands?.() ?? [];
export const leave = () => shown?.leave?.() ?? null;
