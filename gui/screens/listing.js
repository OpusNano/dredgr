import {h, icon, fill, clock, when, pending} from "../dom.js";
import {api, watch} from "../api.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";
import {ask, showDetail, statusMore} from "./detail.js";

let sheet = null;
export const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../proxies.css", import.meta.url).href, onload: done, onerror: done})));

export const describe = e => e.kind === "unreachable" ? "dredgr is not answering." : e.problem?.detail || e.problem?.title || String(e.message || e);

/** `run()` when one of `lists` changed since `from` (when the data shown was asked for), while the page is visible;
 * while `hold()` is true (the user's own change under way) it waits for it. */
export function poll(signal, lists, run, from, hold) {
  watch(signal, lists, async () => {
    while (hold?.() && !signal.aborted) await new Promise(r => setTimeout(r, 500));
    if (!signal.aborted) await run();
  }, {from});
}

/** A row's whole width follows its link; Escape (no dialog or popover open) runs `close` while `open()`. */
export function rows(tbody, signal, open, close) {
  tbody.addEventListener("click", e => {
    const tr = e.target.closest("tr[data-id]");
    if (!tr || e.target.closest("a, button, input") || getSelection().toString()) return;
    tr.querySelector("a").click();
  });
  const onKey = e => {
    if (e.key !== "Escape" || e.defaultPrevented || !open() || document.querySelector("dialog[open], :popover-open")) return;
    e.preventDefault();
    close();
  };
  document.addEventListener("keydown", onKey);
  signal.addEventListener("abort", () => document.removeEventListener("keydown", onKey));
}


export const sentence = t => t ? t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : ".") : "No reason given.";

/** Tag chips of `ids`, `labels` a map of id to label; `link`: each a link to its tag when the tags screen exists. */
export const tagChips = (ids, labels, link) => ids.map(t => {
  const label = labels.get(t) ?? `#${t}`;
  return link && has("GET /tags") ? h("a", {class: "tag tag-link", href: `#/tags/${t}`}, label) : h("span", {class: "tag"}, label);
});


const BUSY = {test: "Testing…", sync: "Syncing…", delete: "Deleting…"};

/**
 * A list-and-detail screen of the items at `/api/v1/<api>`: a table at `base`, the selected item's details beside it at
 * `base/<id>`, each item tested, edited at `base/edit/<id>` and deleted from there. Items have `id`, `name`, `status`
 * (`failingSince`, `lastFailure`, `lastFailureReason`, `lastCheck`, `lastCheckOk`) and `tags`. The spec:
 * - `noun`, `nouns`: "webhook", "webhooks"; `prefix`: of the element ids ("wh": `wh-detail`, `wh-test`, …);
 * - `lists`: the change topics polled; `hold()`: while true, a poll waits; `load(signal)`: a promise of
 *   `[items, ...more]`; `prepare(...more)`: the fields added to `data` beside `items` (sorted by `order`, default by
 *   id) and `byId`; `route(params)`: the selection for a route of the spec's own, null for the others;
 *   `started(signal, from)`: once the screen shows;
 * - `look`: the class of the screen and of its lead ("px": `px`, `px-lead`); `styled()`: a promise of its style
 *   sheet (default proxies.css);
 * - `frame(node, busy)`: wraps the screen (default: the node itself); `table`: the table's classes; `columns`:
 *   `[label, class]`, the name first; `skeleton`: its row count; `lead()`, `adds()`, `empty()`: the toolbar's text, the
 *   add links, the nodes shown when there are no items; `below()`: a node below the table; `drawn(empty)`: after each
 *   draw of the list; `cells(item, status, key)`: the cells after the name, `status()` the status cell, `key` the
 *   item's status; `nameAfter(key, item)`: nodes after its name;
 * - the status: `statuses` (by key, `{label, icon, cls}`; "backoff" and "failing" say for how long) and
 *   `statusOf(item)` its key, `statusTitle(key, item)` its cell's tooltip; or by default "failing", "failed" (the last test
 *   here), "ok", "unseen" or `idle`, the label of an item that `active(item)` says nothing uses;
 *   `reason(key, item, test)`: the status sentence when it is "ok", "idle" or "unseen"; `used`, `never`: the times
 *   line's words; `live`: the status is announced as it changes; `statusBox(item, panel)`: the detail's status
 *   instead;
 * - `mine(item)`: whether it may be edited and deleted (default yes); `buttons(id)`: named buttons before Test;
 *   `note(item)`: a node above its status; `sections()`: named nodes below its status; `refresh(item, panel)`: fills
 *   them; `facts(item)`: its facts; `forget(id)`: the spec's own state of a deleted item goes;
 * - `worked(name, test)`: the note of a test that passed while its detail is not shown;
 * - `deleteLabel(item)`, `deleteWhat(item)`: the delete button's text and what the delete does, one sentence;
 *   `askInside`: its dialog goes in the screen, not at the end of the page;
 * - `commandsOn(item, on)`: the palette's commands on the shown item before Test, `on(label, more)` making one;
 *   `addCommands()`: the palette's add commands; `find(item)`: an item's palette entry (none without it).
 * The returned screen has `render`, `update`, `commands` and `findable`, and for the spec's own functions `data`,
 * `want`, `ui`, `tests` (an id's last test answer, with `at`), `busy` (by id, "test", "sync" or "delete"), `href(id)`,
 * `nameOf(id)`, `home(id, part)`, `redraw()`, `reload()`, `reread(id)` and `gone(id)`.
 */
export function masterDetail(s) {
  const STATUS = s.statuses || {
    failing: {label: "Failing", icon: "warning", cls: "warn"},
    failed: {label: "Test failed", icon: "error", cls: "danger"},
    ok: {label: "OK", icon: "ok", cls: "ok"},
    idle: {label: s.idle, icon: "off", cls: "off"},
    unseen: {label: "Not checked", icon: "notice", cls: "off"},
  };
  const look = s.look || "px";
  const busy = new Map();
  const tests = new Map();
  let data = null;
  let ui = null;
  let want = {id: null};
  const Noun = s.noun[0].toUpperCase() + s.noun.slice(1);
  const href = id => `${s.base}${id === null ? "" : `/${id}`}`;
  const editHref = id => `${s.base}/edit/${id}`;
  const frame = s.frame || ((node, wait) => { if (wait) node.setAttribute("aria-busy", "true"); return node; });
  const mine = x => s.mine?.(x) ?? true;
  const link = id => ui?.tbody.querySelector(`tr[data-id="${id}"] .row-link`);
  const nameOf = id => data?.byId.get(id)?.name ?? `${Noun} ${id}`;
  const home = (id, part) => (ui?.panel?.id === id && ui.panel[part]) || link(id);
  const redraw = () => { if (ui) draw(); };
  const order = s.order || ((a, b) => a.id - b.id);

  function statusOf(x) {
    if (s.statusOf) return s.statusOf(x);
    if (x.status.failingSince) return "failing";
    const t = tests.get(x.id);
    if (t) return t.ok ? "ok" : "failed";
    if (x.status.lastCheckOk) return "ok";
    return s.active(x) ? "unseen" : "idle";
  }

  function parse(params) {
    const own = s.route?.(params);
    if (own) return own;
    if (params[0] === undefined) return {id: null};
    const id = Number(params[0]);
    return {id: Number.isInteger(id) && id >= 0 && params.length === 1 ? id : NaN};
  }

  function prepare([items, ...more]) {
    const sorted = items.toSorted(order);
    return {items: sorted, byId: new Map(sorted.map(x => [x.id, x])), ...s.prepare(...more), at: Date.now()};
  }

  async function render({el, params, signal}) {
    ui = null;
    want = parse(params);
    const asked = Date.now();
    const [loaded] = await pending(el, Promise.all([s.load(signal), (s.styled || styled)()]), skeleton);
    data = prepare(loaded);
    build(el, signal);
    draw();
    poll(signal, s.lists, () => reload(signal), asked, s.hold);
    s.started?.(signal, asked);
  }

  async function reload(signal) {
    const [items, ...more] = await s.load(signal);
    if (signal?.aborted) return;
    data = prepare([items.map(x => busy.has(x.id) && data.byId.get(x.id) || x), ...more]);
    redraw();
  }

  function update({params}) {
    if (!ui || !data || params[0] === "add" || params[0] === "edit") return false;
    const before = want.id;
    want = parse(params);
    draw(before !== want.id ? before : undefined);
    return true;
  }

  function table(body) {
    return h("table", {class: `table ${s.table}`},
      h("colgroup", null, s.columns.map(c => h("col", {class: c[1]}))),
      h("thead", null, h("tr", null, s.columns.map(([label, cls]) => h("th", {scope: "col", class: cls}, label)))),
      h("tbody", null, body));
  }

  function skeleton() {
    const bars = Array.from({length: s.skeleton}, () => h("tr", null, s.columns.map(c => h("td", {class: c[1]}, h("span", {class: "skeleton-bar"})))));
    return frame(h("div", {class: `ix ${look}`}, h("div", {class: "ix-list"},
      h("div", {class: "toolbar"}, h("p", {class: `muted ${look}-lead`}, h("span", {class: "skeleton-bar"}))), table(bars))), true);
  }

  function build(el, signal) {
    const tbl = table([]);
    const tbody = tbl.querySelector("tbody");
    const none = h("div", {class: "ix-none", hidden: true});
    const detail = h("aside", {class: "ix-detail", id: `${s.prefix}-detail`, "aria-labelledby": `${s.prefix}-detail-title`, hidden: true});
    const root = h("div", {class: `ix ${look}`},
      h("div", {class: "ix-list"}, h("div", {class: "toolbar"}, h("p", {class: `muted ${look}-lead`}, s.lead()), s.adds()), tbl, none,
        s.below?.()),
      detail);
    fill(el, frame(root, false));
    ui = {root, tbody, tbl, none, detail, toolbar: root.querySelector(".toolbar"), panel: null};
    rows(tbody, signal, () => want.id !== null, () => { location.hash = href(null); });
    signal.addEventListener("abort", () => { if (ui?.root === root) ui = null; });
  }

  // `closed`: the id whose detail was open before, when the selection changed.
  function draw(closed) {
    const {tbody, tbl, none, toolbar} = ui;
    const keep = tbody.contains(document.activeElement) ? document.activeElement.closest("tr")?.dataset.id : null;
    fill(tbody, data.items.map(row));
    if (keep) link(keep)?.focus({preventScroll: true});
    const empty = !data.items.length;
    tbl.hidden = toolbar.hidden = empty;
    none.hidden = !empty;
    if (empty) fill(none, s.empty());
    s.drawn?.(empty);
    drawDetail(closed);
  }

  function statusCell(x) {
    const doing = busy.get(x.id);
    if (doing) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, BUSY[doing]));
    const k = statusOf(x);
    const st = STATUS[k];
    return h("span", {class: `status ${st.cls}`}, icon(st.icon), h("span", null, st.label),
      statusMore(k, x.status));
  }

  function row(x) {
    const k = statusOf(x);
    const status = () => h("td", {class: "c-status", "data-status": k,
      title: s.statusTitle ? s.statusTitle(k, x) : x.status.failingSince ? sentence(x.status.lastFailureReason) : null}, statusCell(x));
    return h("tr", {"data-id": String(x.id), class: x.id === want.id ? "selected" : null},
      h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: href(x.id), title: x.name, "aria-current": x.id === want.id ? "true" : null}, x.name),
        s.nameAfter?.(k, x)),
      s.cells(x, status, k));
  }

  function drawDetail(closed) {
    showDetail(ui, {noun: s.noun, nouns: s.nouns, prefix: s.prefix, id: want.id, item: data.byId.get(want.id), closed, away: href(null), panel, refresh});
  }

  function panel(x) {
    const id = x.id;
    const title = h("h2", {id: `${s.prefix}-detail-title`, tabindex: "-1", dir: "auto"});
    const extra = s.buttons?.(id) || {};
    const test = has(`POST /${s.api}/{id}/test`) ? h("button", {type: "button", class: "btn", id: `${s.prefix}-test`}) : null;
    test?.addEventListener("click", () => { if (!busy.has(id)) runTest(id); });
    const edit = mine(x) && has(`PUT /${s.api}/{id}`) ? h("a", {class: "btn", id: `${s.prefix}-edit`, href: editHref(id)}, h("span", null, "Edit")) : null;
    const del = mine(x) && has(`DELETE /${s.api}/{id}`) ? h("button", {type: "button", class: "btn danger-outline", id: `${s.prefix}-delete`}, h("span", null, s.deleteLabel(x))) : null;
    del?.addEventListener("click", () => confirmDelete(id, del));
    const status = h("div");
    const sections = s.sections?.() || {};
    const facts = h("dl", {class: "facts"});
    const body = h("div", {class: "detail-body"},
      test || edit || Object.keys(extra).length ? h("div", {class: "detail-actions"}, h("div", {class: "detail-buttons"}, Object.values(extra), test, edit)) : null,
      s.note?.(x), status, Object.values(sections), facts, del ? h("div", {class: "delete-zone"}, del) : null);
    return {id, title, body, test, edit, del, status, facts, ...extra, ...sections};
  }

  function refresh(x) {
    const p = ui.panel;
    const doing = busy.get(x.id);
    fill(p.title, x.name);
    if (p.test) {
      fill(p.test, doing === "test" ? h("span", {class: "spinner", "aria-hidden": "true"}) : null, h("span", null, doing === "test" ? "Testing…" : "Test"));
      p.test.setAttribute("aria-disabled", String(!!doing));
    }
    p.del?.setAttribute("aria-disabled", String(!!doing));
    fill(p.status, s.statusBox ? s.statusBox(x, p) : statusBox(x));
    s.refresh?.(x, p);
    fill(p.facts, s.facts(x));
  }

  function statusBox(x) {
    const k = statusOf(x), st = STATUS[k], t = tests.get(x.id), at = x.status;
    const reason = k === "failing" ? sentence(at.lastFailureReason) : k === "failed" ? t.reason || "No reason given." : s.reason(k, x, t);
    const failed = at.lastFailure && k !== "failing" ? [" · last failed ", when(at.lastFailure)] : null;
    const times = busy.get(x.id) === "test" ? "Testing…" : t ? ["Tested ", clock(t.at), failed]
      : k === "failing" ? ["Failing since ", clock(at.failingSince), at.lastFailure !== at.failingSince ? [" · last failed ", when(at.lastFailure)] : null]
      : at.lastCheck ? [s.used, when(at.lastCheck), failed] : s.never;
    return h("section", {class: `detail-status tone-${st.cls}`, "aria-label": "Status", "aria-live": s.live ? "polite" : null},
      h("p", {class: `status ${st.cls}`}, icon(st.icon), h("strong", null, st.label)),
      h("p", {class: `reason${k === "failing" || k === "failed" ? "" : " quiet"}`, dir: "auto", title: reason}, reason),
      h("p", {class: "status-times muted"}, times));
  }

  function put(x) {
    if (!data?.byId.has(x.id)) return;
    data.items[data.items.findIndex(y => y.id === x.id)] = x;
    data.byId.set(x.id, x);
  }

  function drop(id) {
    if (!data?.byId.has(id)) return;
    data.items = data.items.filter(x => x.id !== id);
    data.byId.delete(id);
    tests.delete(id);
    s.forget?.(id);
  }

  function gone(id) {
    const name = nameOf(id);
    busy.delete(id);
    drop(id);
    redraw();
    toast(`${name} is gone`, {tone: "warn", detail: "It was deleted elsewhere."});
  }

  async function runTest(id) {
    const name = nameOf(id);
    busy.set(id, "test");
    redraw();
    let found = null, failure = null;
    try {
      found = await api(`${s.api}/${id}/test`, {method: "POST"});
      tests.set(id, {...found, at: new Date().toISOString()});
    } catch (e) { failure = e; }
    if (failure?.status === 404) return gone(id);
    // A test sets or clears the item's failing: it is read again.
    if (found) await reread(id);
    busy.delete(id);
    redraw();
    if (failure) {
      if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure), back: () => home(id, "test")});
    } else if (ui?.panel?.id !== id) {
      toast(found.ok ? s.worked?.(name, found) ?? `${name} works.` : `${name} failed its test`, {tone: found.ok ? "ok" : "danger", detail: found.ok ? "" : found.reason || "No reason given."});
    }
  }

  async function reread(id) {
    try {
      put(await api(`${s.api}/${id}`));
    } catch (e) {
      if (e.status === 404) drop(id);
    }
  }

  async function confirmDelete(id, back) {
    if (busy.has(id)) return;
    const x = data.byId.get(id);
    if (await ask(`${s.prefix}-delete`, ["Delete ", h("bdi", null, x.name), "?"], `${s.deleteWhat(x)} This cannot be undone.`, "Delete",
      s.askInside ? ui?.root : undefined)) return remove(id);
    (back?.isConnected ? back : home(id, "del"))?.focus();
  }

  async function remove(id) {
    if (!data?.byId.has(id) || busy.has(id)) return;
    const name = nameOf(id);
    busy.set(id, "delete");
    redraw();
    try {
      await api(`${s.api}/${id}`, {method: "DELETE"});
    } catch (e) {
      busy.delete(id);
      if (e.status === 404) return gone(id);
      redraw();
      if (e.kind !== "unauthorized") toast(`${name} was not deleted`, {tone: "danger", detail: describe(e), back: () => home(id, "del")});
      return;
    }
    busy.delete(id);
    const at = data.items.findIndex(x => x.id === id);
    drop(id);
    toast(`Deleted ${name}.`);
    if (!ui) return;
    if (want.id === id) {
      want = {id: null};
      history.replaceState(history.state, "", href(null));
    }
    draw();
    const next = data.items[at] || data.items[at - 1];
    (next && link(next.id) || document.getElementById("title"))?.focus();
  }

  function commands() {
    if (!ui || !data) return [];
    const out = [];
    const x = want.id !== null && ui.panel?.id === want.id ? data.byId.get(want.id) : null;
    if (x && !busy.has(x.id)) {
      const on = (label, more) => ({label, target: x.name, keywords: s.noun, ...more});
      if (s.commandsOn) out.push(...s.commandsOn(x, on));
      if (ui.panel.test) out.push(on("Test", {run: () => runTest(x.id)}));
      if (ui.panel.edit) out.push(on("Edit", {keywords: `${s.noun} change`, run: () => { location.hash = editHref(x.id); }}));
      if (ui.panel.del) out.push(on("Delete", {after: "…", danger: true, run: () => confirmDelete(x.id, ui.panel.del)}));
    }
    if (x) out.push({label: "Close the details", group: "View", run: () => { location.hash = href(null); }});
    return [...out, ...s.addCommands()];
  }

  async function findable(signal) {
    if (!s.find) return [];
    const list = data && ui ? data.items : await api(s.api, {signal});
    return list.toSorted(order).map(s.find);
  }

  return {render, update, commands, findable, tests, busy, href, redraw, reread, reload, gone, nameOf, home,
    get data() { return data; }, get want() { return want; }, get ui() { return ui; }};
}
