import {h, icon, fill, clock, when, span, pending} from "../dom.js";
import {api, watch} from "../api.js";
import {has} from "../openapi.js";
import {toast} from "../toast.js";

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

/** Asks before a delete: a promise of whether to go on. `title` and `what` are text or nodes. */
export function ask(id, title, what, yes = "Delete") {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": `${id}-title`, "aria-describedby": `${id}-what`},
    h("form", {method: "dialog"},
      h("h2", {id: `${id}-title`}, title),
      h("p", {id: `${id}-what`, class: "muted"}, what),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "yes", class: "btn danger-btn"}, yes))));
  document.body.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "yes");
  }));
}

/** The muted " · for 3 min" after a Failing status, `iso` its failingSince. */
export const failingFor = iso => h("time", {class: "muted status-more", datetime: iso}, ` · for ${span(Date.now() - Date.parse(iso))}`);
export const sentence = t => t ? t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? "" : ".") : "No reason given.";

export const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));
export const quiet = text => h("span", {class: "muted"}, text);
/** Tag chips of `ids`, `labels` a map of id to label; `link`: each a link to its tag when the tags screen exists. */
export const tagChips = (ids, labels, link) => ids.map(t => {
  const label = labels.get(t) ?? `#${t}`;
  return link && has("GET /tags") ? h("a", {class: "tag tag-link", href: `#/tags/${t}`}, label) : h("span", {class: "tag"}, label);
});

/**
 * A list-and-detail screen of the items at `/api/v1/<api>`: a table at `base`, the selected item's details beside it at
 * `base/<id>`, each item tested, edited at `base/edit/<id>` and deleted from there. Items have `id`, `name`, `status`
 * (`failingSince`, `lastFailure`, `lastFailureReason`, `lastCheck`, `lastCheckOk`) and `tags`. The spec:
 * - `noun`, `nouns`: "webhook", "webhooks"; `prefix`: of the element ids ("wh": `wh-detail`, `wh-test`, …);
 * - `lists`: the change topics polled; `load(signal)`: a promise of `[items, ...more]`; `prepare(...more)`: the fields
 *   added to `data` beside `items` (sorted by id) and `byId`;
 * - `frame(node, busy)`: wraps the screen (default: the node itself); `table`: the table's classes; `columns`:
 *   `[label, class]`, the name first; `skeleton`: its row count; `lead()`, `adds()`, `empty()`: the toolbar's text, the
 *   add links, the nodes shown when there are no items; `cells(item, status)`: the cells after the name, `status()`
 *   the status cell;
 * - `idle`: the status label of an item that `active(item)` says nothing uses; `reason(kind, item, test)`: the status
 *   sentence when it is "ok", "idle" or "unseen"; `used`, `never`: the times line's words; `live`: the status is
 *   announced as it changes;
 * - `mine(item)`: whether it may be edited and deleted (default yes); `note(item)`: a node above its status;
 *   `sections()`: named nodes below its status; `refresh(item, panel)`: fills them; `facts(item)`: its facts;
 * - `deleteLabel(item)`, `deleteWhat(item)`: the delete button's text and what the delete does, one sentence;
 * - `addCommands()`: the palette's add commands; `find(item)`: an item's palette entry (none without it).
 * The returned screen has `render`, `update`, `commands` and `findable`, and `data`, `tests` (an id's last test
 * answer, with `at`) and `href(id)` for the spec's own functions.
 */
export function masterDetail(s) {
  const STATUS = {
    failing: {label: "Failing", icon: "warning", cls: "warn"},
    failed: {label: "Test failed", icon: "error", cls: "danger"},
    ok: {label: "OK", icon: "ok", cls: "ok"},
    idle: {label: s.idle, icon: "off", cls: "off"},
    unseen: {label: "Not checked", icon: "notice", cls: "off"},
  };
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

  function statusOf(x) {
    if (x.status.failingSince) return "failing";
    const t = tests.get(x.id);
    if (t) return t.ok ? "ok" : "failed";
    if (x.status.lastCheckOk) return "ok";
    return s.active(x) ? "unseen" : "idle";
  }

  function parse(params) {
    if (params[0] === undefined) return {id: null};
    const id = Number(params[0]);
    return {id: Number.isInteger(id) && id >= 0 && params.length === 1 ? id : NaN};
  }

  function prepare([items, ...more]) {
    const sorted = items.toSorted((a, b) => a.id - b.id);
    return {items: sorted, byId: new Map(sorted.map(x => [x.id, x])), ...s.prepare(...more), at: Date.now()};
  }

  async function render({el, params, signal}) {
    ui = null;
    want = parse(params);
    const asked = Date.now();
    const [loaded] = await pending(el, Promise.all([s.load(signal), styled()]), skeleton);
    data = prepare(loaded);
    build(el, signal);
    draw();
    poll(signal, s.lists, async () => {
      const [items, ...more] = await s.load(signal);
      if (signal.aborted || !ui) return;
      data = prepare([items.map(x => busy.has(x.id) && data.byId.get(x.id) || x), ...more]);
      draw();
    }, asked);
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
    return frame(h("div", {class: "ix px"}, h("div", {class: "ix-list"},
      h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, h("span", {class: "skeleton-bar"}))), table(bars))), true);
  }

  function build(el, signal) {
    const tbl = table([]);
    const tbody = tbl.querySelector("tbody");
    const none = h("div", {class: "ix-none", hidden: true});
    const detail = h("aside", {class: "ix-detail", id: `${s.prefix}-detail`, "aria-labelledby": `${s.prefix}-detail-title`, hidden: true});
    const root = h("div", {class: "ix px"},
      h("div", {class: "ix-list"}, h("div", {class: "toolbar"}, h("p", {class: "muted px-lead"}, s.lead()), s.adds()), tbl, none),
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
    drawDetail(closed);
  }

  function statusCell(x) {
    const doing = busy.get(x.id);
    if (doing) return h("span", {class: "status busy"}, h("span", {class: "spinner", "aria-hidden": "true"}), h("span", null, doing === "test" ? "Testing…" : "Deleting…"));
    const k = statusOf(x);
    const st = STATUS[k];
    return h("span", {class: `status ${st.cls}`}, icon(st.icon), h("span", null, st.label), k === "failing" ? failingFor(x.status.failingSince) : null);
  }

  function row(x) {
    const status = () => h("td", {class: "c-status", "data-status": statusOf(x), title: x.status.failingSince ? sentence(x.status.lastFailureReason) : null}, statusCell(x));
    return h("tr", {"data-id": String(x.id), class: x.id === want.id ? "selected" : null},
      h("td", {class: "c-name"}, h("a", {class: "row-link", dir: "auto", href: href(x.id), title: x.name, "aria-current": x.id === want.id ? "true" : null}, x.name)),
      s.cells(x, status));
  }

  function drawDetail(closed) {
    const {detail, root} = ui;
    const open = want.id !== null;
    root.dataset.detail = String(open);
    detail.hidden = !open;
    if (!open) {
      ui.panel = null;
      if (closed !== undefined) (link(closed) || ui.tbody.querySelector(".row-link"))?.focus();
      return;
    }
    const x = data.byId.get(want.id);
    const close = h("a", {class: "btn icon-btn detail-close", href: href(null), "aria-label": "Close the details"}, icon("close"));
    const back = h("a", {class: "back-link", href: href(null)}, h("span", null, `All ${s.nouns}`));
    if (!x) {
      ui.panel = null;
      fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: `${s.prefix}-detail-title`, tabindex: "-1"}, "Not found"), close),
        h("p", {class: "detail-body"}, `No ${s.noun} has the id ${Number.isNaN(want.id) ? "given" : want.id}; it may have been deleted.`));
    } else {
      if (ui.panel?.id !== x.id) {
        ui.panel = panel(x);
        fill(detail, back, h("div", {class: "detail-head"}, ui.panel.title, close), ui.panel.body);
      }
      refresh(x);
    }
    if (closed !== undefined) detail.querySelector("h2").focus({preventScroll: true});
  }

  function panel(x) {
    const id = x.id;
    const title = h("h2", {id: `${s.prefix}-detail-title`, tabindex: "-1", dir: "auto"});
    const test = has(`POST /${s.api}/{id}/test`) ? h("button", {type: "button", class: "btn", id: `${s.prefix}-test`}) : null;
    test?.addEventListener("click", () => { if (!busy.has(id)) runTest(id); });
    const edit = mine(x) && has(`PUT /${s.api}/{id}`) ? h("a", {class: "btn", id: `${s.prefix}-edit`, href: editHref(id)}, h("span", null, "Edit")) : null;
    const del = mine(x) && has(`DELETE /${s.api}/{id}`) ? h("button", {type: "button", class: "btn danger-outline", id: `${s.prefix}-delete`}, h("span", null, s.deleteLabel(x))) : null;
    del?.addEventListener("click", () => confirmDelete(id, del));
    const status = h("div");
    const sections = s.sections?.() || {};
    const facts = h("dl", {class: "facts"});
    const body = h("div", {class: "detail-body"},
      test || edit ? h("div", {class: "detail-actions"}, h("div", {class: "detail-buttons"}, test, edit)) : null,
      s.note?.(x), status, Object.values(sections), facts, del ? h("div", {class: "delete-zone"}, del) : null);
    return {id, title, body, test, edit, del, status, facts, ...sections};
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
    fill(p.status, statusBox(x));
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
    if (found) try { put(await api(`${s.api}/${id}`)); } catch (e) {}
    busy.delete(id);
    redraw();
    if (failure) {
      if (failure.kind !== "unauthorized") toast(`${name} could not be tested`, {tone: "danger", detail: describe(failure), back: () => home(id, "test")});
    } else if (ui?.panel?.id !== id) {
      toast(found.ok ? `${name} works.` : `${name} failed its test`, {tone: found.ok ? "ok" : "danger", detail: found.ok ? "" : found.reason || "No reason given."});
    }
  }

  async function confirmDelete(id, back) {
    if (busy.has(id)) return;
    const x = data.byId.get(id);
    if (await ask(`${s.prefix}-delete`, ["Delete ", h("bdi", null, x.name), "?"], `${s.deleteWhat(x)} This cannot be undone.`)) return remove(id);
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
    return list.map(s.find);
  }

  return {render, update, commands, findable, tests, href, get data() { return data; }};
}
