// System: what runs, and since when (GET /system/status). The shell's first screen (G0f); the
// health and status overview (screen 6) grows from it.

import {api} from "../api.js";
import {h, when, count, pending, path} from "../dom.js";

export const title = "System";

const ROWS = ["Version", "Started", "Platform", "Indexers", "App syncs", "URL base", "Data directory"];

// The same panel with data or, as the skeleton, without (same size: no shift when the data comes).
function view(values) {
  return h("section", {class: "panel", "aria-labelledby": "system-status", "aria-busy": values ? null : "true"},
    h("h2", {id: "system-status", class: "panel-title"}, "Status"),
    h("dl", {class: "facts"}, ROWS.map((label, i) => h("div", {class: "fact"},
      h("dt", null, label), h("dd", null, values ? values[i] : h("span", {class: "skeleton-bar"}))))));
}

export async function render({el, signal}) {
  const s = await pending(el, api("system/status", {signal}), () => view(null));
  const none = text => h("span", {class: "muted"}, text);
  el.replaceChildren(view([
    s.version,
    when(s.startTime),
    `${s.os}, ${s.arch}`,
    count(s.indexers),
    s.appSyncsPending ? "Queued or running" : none("None waiting"),
    s.urlBase ? h("span", {class: "mono"}, s.urlBase) : none("None"),
    path(s.dataDirectory),
  ]));
}
