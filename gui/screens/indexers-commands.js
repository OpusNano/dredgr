// Indexers' actions for the command palette (docs/GUI.md screen 2, G2d, U-12), read when the
// palette opens (off the list's first load): on the indexer whose detail shows, on the ticked ones;
// then (group "View") the filters, ticking and closing. The list's state: indexers.js's `list`.

import {count} from "../dom.js";
import {has} from "../openapi.js";
import {list as L} from "./indexers.js";

const BULK_WORDS = {enable: ["Enable", ""], disable: ["Disable", ""], test: ["Test", ""],
  priority: ["Set the priority of", "…"], tags: ["Change the tags of", "…"], delete: ["Delete", "…"]};

/** This screen's actions now: on the indexer whose detail shows, on the ticked ones; then (group
 * "View") the filters, ticking and closing. */
export function commands() {
  if (!L.ui || !L.data) return [];
  const out = [];
  const r = L.want.id !== null ? L.data.byId.get(L.want.id) : null;
  if (r && L.ui.panel?.id === r.ix.id) {
    const ix = r.ix;
    const p = L.ui.panel;
    const free = ix.source !== "file" && !L.busy.has(ix.id);
    const on = (label, more) => ({label, target: ix.name, keywords: "indexer", ...more});
    if (L.captchaWaits(r)) out.push(on("Answer the captcha of", {after: "…", keywords: "login image", run: () => L.answer(ix.id)}));
    if (has("POST /indexers/{id}/test") && !L.testing.has(ix.id)) out.push(on("Test", {run: () => L.runTest(ix.id)}));
    if (has("PATCH /indexers/{id}")) {
      out.push(on(ix.source === "file" ? "Show the settings of" : "Edit", {keywords: "change settings",
        run: () => { location.hash = `#/edit/${ix.id}`; }}));
    }
    if (has("PATCH /indexers/{id}") && free) {
      out.push(on(ix.enable ? "Disable" : "Enable", {run: () => L.setEnable(ix.id, !ix.enable)}));
      out.push(on("Change the priority of", {run: () => { if (p.prio.isConnected) { p.prio.focus(); p.prio.select(); } }}));
    }
    if (has("GET /search")) out.push(on("Search", {keywords: "find releases", run: () => { location.hash = `#/search?in=${ix.id}`; }}));
    if (p.copy) out.push(on("Copy the feed URL of", {keywords: "torznab newznab api link", run: () => p.copy.click()}));
    if (has("DELETE /indexers/{id}") && free) out.push(on("Delete", {after: "…", danger: true, run: () => L.confirmDelete(ix.id, p.del)}));
    out.push({label: "Close the details", group: "View", run: () => { location.hash = L.href({...L.want, id: null}); }});
  }
  if (L.picked.size && !L.run) {
    const n = `${count(L.picked.size)} selected`;
    for (const b of L.ui.bar?.el.querySelectorAll("[data-bulk]") || []) {
      const [verb, after] = BULK_WORDS[b.dataset.bulk];
      out.push({label: `${verb} ${n}${after}`, icon: b.dataset.bulk === "delete" ? "trash" : "tick", keywords: "ticked bulk",
        danger: b.dataset.bulk === "delete", run: () => b.click()});
    }
    out.push({label: "Clear the ticks", keywords: "unselect selection", run: () => L.clearPicks()});
  }
  if (!L.data.rows.length && has("POST /import")) {
    out.push({label: "Import from Prowlarr…", keywords: "backup first run migrate", run: () => { location.hash = "#/import"; }});
  }
  const shown = L.ui.shown || [];
  if (shown.length && L.picked.size < shown.length && !L.run) {
    out.push({label: shown.length === L.data.rows.length ? `Select all ${count(shown.length)} indexers` : `Select all ${count(shown.length)} shown`,
      keywords: "tick bulk", group: "View", run: () => { for (const x of shown) L.picked.add(x.ix.id); L.showPicks(); }});
  }
  for (const [k, label] of Object.entries(L.FILTERS)) {
    if (k === L.want.status) continue;
    out.push({label: k === "all" ? "Show every status" : k === "unused" ? "Show indexers not used yet only" : `Show ${k === "ok" ? "OK" : label.toLowerCase()} indexers only`,
      keywords: "filter status", group: "View", run: () => L.refine({status: k})});
  }
  if (L.want.q || L.want.tag !== null || L.want.status !== "all") {
    out.push({label: "Clear the filters", keywords: "reset", group: "View", run: () => L.refine({q: "", status: "all", tag: null})});
  }
  return out;
}

