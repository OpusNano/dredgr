// Tags (GUI.md screen 9, U-38): every tag (GET /tags) with what holds it, the detail beside the list
// (#/tags/{id}): what the tag binds there, by name and linked, a rename, and a delete, which dredgr
// refuses while anything holds the tag (the button says so first). A tag is added from the toolbar
// (POST /tags answers the tag already of that label, which is then shown). Read again when it
// changed (live.js). Styles: proxies.css.

import {api} from "../api.js";
import {h, icon, fill, count, plural, pending} from "../dom.js";
import {has} from "../openapi.js";
import {toast, mount} from "../toast.js";
import {field, say, input} from "../form.js";
import {poll, rows, ask, describe, styled} from "./listing.js";

export const title = "Tags";

const LABEL = /^[a-z0-9-]+$/;
const SHOWN = 10; // indexers named in a detail; the rest through Indexers' filter
let data = null; // {tags (by label), byId, names: {ix, app, proxy, hook} (id -> name), at}
let ui = null;
let want = null; // {id}
let busy = null; // the id being renamed or deleted

// [member, column, one, many, names key, link]
const HOLDERS = [["indexerIds", "Indexers", "indexer", "indexers", "ix", id => `#/indexers/${id}`],
  ["appIds", "Apps", "app", "apps", "app", id => `#/apps/${id}`],
  ["proxyIds", "Proxies", "proxy", "proxies", "proxy", id => `#/proxies/${id}`],
  ["webhookIds", "Webhooks", "webhook", "webhooks", "hook", null]];
const held = t => HOLDERS.reduce((n, [m]) => n + t[m].length, 0);
// What a tag links (G-1): an indexer and an app, proxy or webhook holding it; else why it links nothing.
const unlinked = t => !t.indexerIds.length ? held(t) ? "No indexer has it: an app with tags gets only the indexers sharing one." : null
  : held(t) > t.indexerIds.length ? null : "No app, proxy or webhook has it: it changes nothing for its indexers.";
const href = id => `#/tags${id === null ? "" : `/${id}`}`;
const cols = () => HOLDERS.filter(([m]) => m !== "webhookIds" || data.tags.some(t => t[m].length));

const named = (list, signal) => list.then(l => new Map(l.map(x => [x.id, x.name])), e => {
  if (e.name === "AbortError" || e.kind === "unauthorized") throw e;
  return new Map(); // ids shown
});
const load = signal => Promise.all([api("tags", {signal}),
  ...[["GET /indexers", "indexers"], ["GET /apps", "apps"], ["GET /proxies", "proxies"], ["GET /webhooks", "webhooks"]]
    .map(([op, path]) => has(op) ? named(api(path, {signal}), signal) : new Map())]);

function prepare([tags, ix, app, proxy, hook]) {
  const sorted = tags.toSorted((a, b) => a.label.localeCompare(b.label));
  return {tags: sorted, byId: new Map(sorted.map(t => [t.id, t])), names: {ix, app, proxy, hook}, at: Date.now()};
}

function parse(params) {
  if (params[0] === undefined) return {id: null};
  const id = Number(params[0]);
  return {id: Number.isInteger(id) && id >= 0 && params.length === 1 ? id : NaN};
}

export async function render({el, params, signal}) {
  ui = null;
  mount();
  want = parse(params);
  const asked = Date.now();
  const [got] = await pending(el, Promise.all([load(signal), styled()]), skeleton);
  data = prepare(got);
  build(el, signal);
  draw();
  poll(signal, ["tags", "indexers", "apps", "proxies", "webhooks"], async () => {
    const next = await load(signal);
    if (signal.aborted || !ui) return;
    data = prepare(next);
    draw();
  }, asked, () => busy !== null);
}

export function update({params}) {
  if (!ui || !data) return false;
  const before = want.id;
  want = parse(params);
  draw(before !== want.id ? before : undefined);
  return true;
}

function table(body, columns) {
  return h("table", {class: "table tags-table"},
    h("colgroup", null, h("col", {class: "c-name"}), columns.map(() => h("col", {class: "c-held"}))),
    h("thead", null, h("tr", null, h("th", {scope: "col", class: "c-name"}, "Tag"),
      columns.map(c => h("th", {scope: "col", class: "c-held num"}, c[1])))),
    h("tbody", null, body));
}

function skeleton() {
  const four = HOLDERS.slice(0, 3);
  return h("div", {class: "ix tg", "aria-busy": "true"}, h("div", {class: "ix-list"},
    h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, h("span", {class: "skeleton-bar"}))),
    table(Array.from({length: 4}, () => h("tr", null, [0, ...four].map(() => h("td", null, h("span", {class: "skeleton-bar"}))))), four)));
}

function build(el, signal) {
  const adder = has("POST /tags") ? addForm() : null;
  const list = h("div", {class: "tg-table"});
  const none = h("div", {class: "ix-none", hidden: true});
  const detail = h("aside", {class: "ix-detail", id: "tag-detail", "aria-labelledby": "tag-detail-title", hidden: true});
  const root = h("div", {class: "ix tg"},
    h("div", {class: "ix-list"},
      h("div", {class: "toolbar"},
        h("p", {class: "muted px-lead"}, "A tag links indexers to the apps and proxies with the same tag."),
        adder?.form),
      list, none),
    detail);
  el.replaceChildren(root);
  ui = {root, list, none, detail, adder, panel: null, tbody: null};
  rows(list, signal, () => want.id !== null, () => { location.hash = href(null); });
  signal.addEventListener("abort", () => { if (ui?.root === root) ui = null; });
}

// The toolbar's field: a label typed, Add tag. dredgr answers the tag of that label if there is one.
function addForm() {
  const fld = field("tag-new", "New tag", input("tag-new", {maxlength: 64, placeholder: "New tag", "aria-label": "New tag"}), null);
  const button = h("button", {type: "submit", class: "btn primary", id: "tag-add"}, "Add tag");
  const form = h("form", {class: "tg-add", novalidate: true}, h("div", {class: "input-row"}, fld.control, button), fld.err);
  let adding = false;
  form.addEventListener("submit", async e => {
    e.preventDefault();
    if (adding) return;
    const v = fld.control.value.trim().toLowerCase();
    const why = labelProblem(v);
    say(fld, why);
    if (why) return fld.control.focus();
    const had = data.tags.find(t => t.label === v);
    adding = true;
    button.setAttribute("aria-disabled", "true");
    fill(button, "Adding…");
    try {
      const t = had || await api("tags", {method: "POST", body: {label: v}});
      const there = !!had || data.byId.has(t.id);
      fld.control.value = "";
      if (!there) data = prepare([[...data.tags, t], data.names.ix, data.names.app, data.names.proxy, data.names.hook]);
      toast(there ? `The tag “${t.label}” exists already.` : `Added the tag “${t.label}”.`, {tone: there ? "notice" : "ok"});
      location.hash = href(t.id);
      if (want.id === t.id) draw();
    } catch (e2) {
      if (e2.kind !== "unauthorized") say(fld, describe(e2));
      fld.control.focus();
    } finally {
      adding = false;
      button.removeAttribute("aria-disabled");
      fill(button, "Add tag");
    }
  });
  fld.control.addEventListener("input", () => { if (fld.control.getAttribute("aria-invalid") === "true") say(fld, labelProblem(fld.control.value.trim().toLowerCase())); });
  return {form, fld};
}

function labelProblem(v) {
  if (!v) return "Type the tag's label.";
  if (LABEL.test(v)) return null;
  const dashed = v.replace(/\s+/g, "-");
  return LABEL.test(dashed) ? `A tag has no spaces: ${dashed}, for one.` : "A tag takes letters, digits and “-” only.";
}

const redraw = () => { if (ui) draw(); };

function draw(closed) {
  const {list, none} = ui;
  const keep = list.contains(document.activeElement) ? document.activeElement.closest("tr")?.dataset.id : null;
  const columns = cols();
  const tbl = table(data.tags.map(t => row(t, columns)), columns);
  fill(list, tbl);
  ui.tbody = tbl.tBodies[0];
  if (keep) list.querySelector(`tr[data-id="${keep}"] .row-link`)?.focus({preventScroll: true});
  const empty = data.tags.length === 0;
  list.hidden = empty;
  ui.root.querySelector(".px-lead").hidden = empty; // the empty block says it
  none.hidden = !empty;
  if (empty) {
    fill(none, h("h2", null, "No tags yet"),
      h("p", {class: "muted"}, "A tag links indexers to the apps and proxies with the same tag. Add one above, or while adding an indexer, an app or a proxy."));
  }
  drawDetail(closed);
}

function row(t, columns) {
  return h("tr", {"data-id": String(t.id), class: t.id === want.id ? "selected" : null},
    h("td", {class: "c-name"}, h("a", {class: "row-link", href: href(t.id), "aria-current": t.id === want.id ? "true" : null}, t.label),
      unlinked(t) ? h("span", {class: "muted tg-flag", title: unlinked(t)}, "Links nothing") : null),
    columns.map(([m]) => h("td", {class: "c-held num"}, t[m].length ? count(t[m].length) : h("span", {class: "muted"}, "0"))));
}

// ---- the detail ---------------------------------------------------------------------------------

function drawDetail(closed) {
  const {detail, root} = ui;
  const open = want.id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    ui.panel = null;
    if (closed !== undefined) (ui.list.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.list.querySelector(".row-link"))?.focus();
    return;
  }
  const t = data.byId.get(want.id);
  const close = h("a", {class: "btn icon-btn detail-close", href: href(null), "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", href: href(null)}, h("span", null, "All tags"));
  if (!t) {
    ui.panel = null;
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: "tag-detail-title", tabindex: "-1"}, "Not found"), close),
      h("p", {class: "detail-body"}, `No tag has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== t.id) {
      ui.panel = panel(t);
      fill(detail, back, h("div", {class: "detail-head"}, ui.panel.title, close), ui.panel.body);
    }
    refresh(t);
  }
  if (closed !== undefined) detail.querySelector("h2").focus({preventScroll: true});
}

function panel(t) {
  const id = t.id;
  const title = h("h2", {id: "tag-detail-title", tabindex: "-1"});
  const rename = has("PUT /tags/{id}") ? renameForm(id) : null;
  const holders = h("div", {class: "tg-holders"});
  const del = has("DELETE /tags/{id}") ? h("button", {type: "button", class: "btn danger-outline", id: "tag-delete"}, h("span", null, "Delete tag")) : null;
  const delNote = h("p", {class: "muted", id: "tag-delete-note"});
  del?.addEventListener("click", () => confirmDelete(id));
  const body = h("div", {class: "detail-body"}, rename?.form, holders,
    del ? h("div", {class: "delete-zone tg-delete"}, del, delNote) : null);
  return {id, title, body, rename, holders, del, delNote};
}

function renameForm(id) {
  const control = input("tag-label", {maxlength: 64});
  const button = h("button", {type: "submit", class: "btn", id: "tag-rename"}, "Rename");
  const fld = field("tag-label", "Label", control, "Letters, digits and “-”. Renamed, it stays on everything that has it.", h("div", {class: "input-row"}, control, button));
  const form = h("form", {class: "tg-rename", novalidate: true}, fld.box);
  form.addEventListener("submit", async e => {
    e.preventDefault();
    const t = data.byId.get(id);
    const v = fld.control.value.trim().toLowerCase();
    if (!t || busy !== null || v === t.label) return say(fld, null);
    const why = labelProblem(v);
    say(fld, why);
    if (why) return fld.control.focus();
    busy = id;
    button.setAttribute("aria-disabled", "true");
    fill(button, "Renaming…");
    let saved = null;
    try {
      saved = await api(`tags/${id}`, {method: "PUT", body: {label: v}});
      data.byId.set(id, saved);
      data.tags = data.tags.map(x => x.id === id ? saved : x).toSorted((a, b) => a.label.localeCompare(b.label));
      toast(`Renamed ${t.label} to ${saved.label}.`);
    } catch (e2) {
      if (e2.status === 404) {
        refetch(id);
        toast(`${t.label} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
      } else if (e2.kind !== "unauthorized") say(fld, e2.status === 409 ? `Another tag is called ${v}.` : describe(e2));
    } finally {
      busy = null;
      button.removeAttribute("aria-disabled");
      fill(button, "Rename");
    }
    if (saved && ui) {
      draw();
      fld.control.focus();
    }
  });
  return {form, fld};
}

// The tag read again after an answer saying it changed or went meanwhile.
async function refetch(id) {
  try {
    const t = await api(`tags/${id}`);
    data.byId.set(id, t);
    data.tags = data.tags.map(x => x.id === id ? t : x);
    return t;
  } catch (e) {
    if (e.status === 404) {
      data.tags = data.tags.filter(x => x.id !== id);
      data.byId.delete(id);
      redraw();
    }
    return null;
  }
}

// What the tag binds where it is held, in a sentence each.
const MEANS = {
  indexerIds: "Apps with this tag get them; proxies with it carry them.",
  appIds: "Each gets only the indexers sharing one of its tags.",
  proxyIds: "Each carries the indexers with this tag, unless one listed before it does.",
  webhookIds: "Each is sent only the grabs of indexers with this tag.",
};

function refresh(t) {
  const x = ui.panel;
  fill(x.title, t.label);
  // The field follows the label only when the label changed: a label being typed stays.
  if (x.rename && x.label !== t.label) x.rename.fld.control.value = t.label;
  x.label = t.label;
  fill(x.holders, unlinked(t) ? h("p", null, h("strong", null, "Links nothing. "), unlinked(t)) : null, HOLDERS.map(([m, col, one, many, key, link]) => {
    const ids = t[m];
    if (!ids.length && m === "webhookIds") return null;
    const name = id => data.names[key].get(id) ?? `${one[0].toUpperCase()}${one.slice(1)} ${id}`;
    const shown = ids.toSorted((a, b) => name(a).localeCompare(name(b))).slice(0, m === "indexerIds" ? SHOWN : ids.length);
    return h("section", {class: "tg-part", "aria-label": col},
      h("h3", null, col, h("span", {class: "muted"}, ` · ${count(ids.length)}`)),
      ids.length ? [h("p", {class: "muted"}, MEANS[m]),
        h("ul", {class: "tg-names"}, shown.map(id => h("li", null, link ? h("a", {href: link(id), dir: "auto"}, name(id)) : h("bdi", null, name(id))))),
        ids.length > shown.length ? h("p", null, h("a", {href: `#/indexers?tag=${t.id}`}, `All ${plural(ids.length, "indexer")} in Indexers`)) : null]
        : h("p", {class: "muted"}, `No ${many}.`));
  }));
  if (x.del) {
    const n = held(t);
    x.del.setAttribute("aria-disabled", String(n > 0 || busy === t.id));
    x.del.setAttribute("aria-describedby", "tag-delete-note");
    fill(x.delNote, n ? `Used by ${HOLDERS.filter(([m]) => t[m].length).map(([m, , one, many]) => plural(t[m].length, one, many)).join(", ")}: take it off them first.`
      : "Nothing uses it.");
  }
}

async function confirmDelete(id) {
  const t = data.byId.get(id);
  if (!t || busy !== null || held(t)) return;
  if (!await ask("tag-delete", ["Delete the tag ", h("bdi", null, t.label), "?"], "Nothing uses it; it can be added again later under a new id.")) return ui?.panel?.del?.focus();
  busy = id;
  redraw();
  try {
    await api(`tags/${id}`, {method: "DELETE"});
  } catch (e) {
    busy = null;
    redraw();
    if (e.status === 404) {
      await refetch(id);
      return toast(`${t.label} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
    }
    // 409: something took the tag meanwhile; dredgr names it.
    if (e.kind !== "unauthorized") toast(`${t.label} was not deleted`, {tone: "danger", detail: describe(e), back: () => ui?.panel?.del});
    if (e.status === 409) await refetch(id).then(redraw);
    return;
  }
  busy = null;
  const at = data.tags.findIndex(x => x.id === id);
  data.tags = data.tags.filter(x => x.id !== id);
  data.byId.delete(id);
  toast(`Deleted the tag ${t.label}.`);
  if (!ui) return;
  if (want.id === id) {
    want = {id: null};
    history.replaceState(history.state, "", href(null));
  }
  draw();
  const next = data.tags[at] || data.tags[at - 1];
  (next && ui.list.querySelector(`tr[data-id="${next.id}"] .row-link`) || document.getElementById("title"))?.focus();
}

// ---- for the command palette --------------------------------------------------------------------

/** This screen's actions now: on the tag whose detail shows, adding one. */
export function commands() {
  if (!ui || !data) return [];
  const out = [];
  const t = want.id !== null && ui.panel?.id === want.id ? data.byId.get(want.id) : null;
  if (t && busy === null) {
    if (ui.panel.rename) out.push({label: "Rename", target: t.label, after: "…", keywords: "tag label", run: () => ui.panel.rename.fld.control.focus()});
    if (ui.panel.del && !held(t)) out.push({label: "Delete", target: t.label, after: "…", keywords: "tag", danger: true, run: () => confirmDelete(t.id)});
  }
  if (t) out.push({label: "Close the details", group: "View", run: () => { location.hash = href(null); }});
  if (ui.adder) out.push({label: "Add tag…", keywords: "new label", run: () => ui.adder.fld.control.focus()});
  return out;
}

/** Every tag for the palette to find by label; opening one shows its detail. */
export async function findable(signal) {
  const tags = data && ui ? data.tags : await api("tags", {signal});
  return tags.map(t => ({label: "", target: t.label, keywords: "tag", hint: held(t) ? plural(held(t), "holder") : "Unused",
    run: () => { location.hash = href(t.id); }}));
}
