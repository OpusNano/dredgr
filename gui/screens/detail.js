import {h, icon, fill, span} from "../dom.js";

/** Asks before a delete: a promise of whether to go on. `title` and `what` are text or nodes; the dialog goes at the
 * end of `into`. */
export function ask(id, title, what, yes = "Delete", into = document.body) {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": `${id}-title`, "aria-describedby": `${id}-what`},
    h("form", {method: "dialog"},
      h("h2", {id: `${id}-title`}, title),
      h("p", {id: `${id}-what`, class: "muted"}, what),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "cancel", class: "btn", autofocus: true}, "Cancel"),
        h("button", {type: "submit", value: "yes", class: "btn danger-btn"}, yes))));
  into.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "yes");
  }));
}

export const fact = (label, value) => value === null ? null : h("div", {class: "fact"}, h("dt", null, label), h("dd", null, value));
export const quiet = text => h("span", {class: "muted"}, text);

const absFmt = new Intl.DateTimeFormat("en", {dateStyle: "medium", timeStyle: "medium"});
/** An ISO time as a date and time to the second, for a tooltip. */
export const abs = iso => absFmt.format(new Date(iso));

const left = st => `${span(Date.parse(st.disabledUntil) - Date.now())} left`;
const lasting = st => `for ${span(Date.now() - Date.parse(st.failingSince))}`;

/** The muted " · 3 min left" of status `k` "backoff" or " · for 3 min" of "failing" after its label, `st` the item's
 * status; null for the others. `tip`: the time it ends or began as its tooltip. */
export function statusMore(k, st, tip) {
  const iso = k === "backoff" ? st.disabledUntil : k === "failing" ? st.failingSince : null;
  return iso ? h("time", {class: "muted status-more", datetime: iso, title: tip ? abs(iso) : null}, ` · ${k === "backoff" ? left(st) : lasting(st)}`) : null;
}

/** The detail's status box: status `k` shown as `s` (`{label, icon, cls}`), `st` the item's status, `result` (the last
 * test's line) beside the label, then `body`. */
export function statusBox(k, s, st, result, ...body) {
  const head = k === "backoff" ? left(st) : k === "failing" ? lasting(st) : "";
  return h("section", {class: `detail-status tone-${s.cls}`, "aria-label": "Status"},
    h("div", {class: "status-head"},
      h("p", {class: `status ${s.cls}`}, icon(s.icon), h("strong", null, s.label), head ? h("span", {class: "muted status-more"}, ` · ${head}`) : null),
      result),
    body);
}

/** The line saying how the last test run on this page went: `t` has `at`; `more`, the reason, goes in its tooltip and
 * for screen readers. */
export const testLine = (t, cls, text, more) => h("span", {class: `test-line ${cls}`, title: [`Tested ${abs(t.at)}`, more].filter(Boolean).join(". ")},
  text, more ? h("span", {class: "visually-hidden"}, `: ${more}`) : null);

/**
 * Shows in `ui.detail` the item `id` (`item`, undefined when there is none), or hides it when `id` is null: a back
 * link and a close button to `away`, the head and body of `panel(item)` (built once per item, kept in `ui.panel`, its
 * `id` the item's), then `refresh(item)`. `closed`: the id whose detail was open before, when the selection changed;
 * the focus then moves to the new detail's title or back to the row.
 */
export function showDetail(ui, {noun, nouns, prefix, id, item, closed, away, panel, refresh}) {
  const {detail, root} = ui;
  const open = id !== null;
  root.dataset.detail = String(open);
  detail.hidden = !open;
  if (!open) {
    ui.panel = null;
    if (closed !== undefined) (ui.tbody.querySelector(`tr[data-id="${closed}"] .row-link`) || ui.tbody.querySelector(".row-link"))?.focus();
    return;
  }
  const close = h("a", {class: "btn icon-btn detail-close", href: away, "aria-label": "Close the details"}, icon("close"));
  const back = h("a", {class: "back-link", href: away}, h("span", null, `All ${nouns}`));
  if (!item) {
    ui.panel = null;
    fill(detail, back, h("div", {class: "detail-head"}, h("h2", {id: `${prefix}-detail-title`, tabindex: "-1"}, "Not found"), close),
      h("p", {class: "detail-body"}, `No ${noun} has the id ${Number.isNaN(id) ? "given" : id}; it may have been deleted.`));
  } else {
    if (ui.panel?.id !== id) {
      ui.panel = panel(item);
      fill(detail, back, h("div", {class: "detail-head"}, ui.panel.title, close), ui.panel.body);
    }
    refresh(item);
  }
  if (closed !== undefined) detail.querySelector("h2").focus({preventScroll: true});
}
