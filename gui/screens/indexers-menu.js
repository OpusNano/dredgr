// An indexer row's menu (docs/GUI.md screen 2, G2a), read with its first opening (off the list's
// first load): one popover for every row, put beside the button that opened it. Each row's button
// names it as its popovertarget, so a press on a button does not close it first (light dismiss
// spares its invokers); the click is handled by indexers.js: open, toggle, or move to its row.

import {h, fill} from "../dom.js";
import {has} from "../openapi.js";
import {list as L} from "./indexers.js";

export function rowMenu() {
  const el = h("div", {class: "menu", id: "ix-menu", role: "menu", popover: "auto", "aria-label": "Indexer actions"});
  let id = null; // the indexer it is open for
  const button = () => L.ui?.tbody.querySelector(`tr[data-id="${id}"] [data-part=menu]`);
  const items = () => [...el.querySelectorAll("[role=menuitem]")];
  const close = () => { if (el.matches(":popover-open")) el.hidePopover(); };
  const onScroll = () => close(); // it would stay where the button was
  el.addEventListener("toggle", e => {
    if (e.newState === "open") return;
    const b = button();
    b?.setAttribute("aria-expanded", "false");
    removeEventListener("scroll", onScroll, true);
    removeEventListener("resize", onScroll);
    // Closed with Escape, a click elsewhere or an action: focus back on its button, unless the
    // action took it somewhere (a dialog) or the click went to another control.
    const a = document.activeElement;
    if (!a || a === document.body || el.contains(a)) b?.focus({preventScroll: true});
  });
  el.addEventListener("keydown", e => {
    const all = items();
    const at = all.indexOf(document.activeElement);
    const to = {ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1}[e.key];
    if (to !== undefined) {
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    } else if (e.key === "Tab") {
      e.preventDefault();
      close();
    }
  });
  function item(label, run, off, why, cls) {
    const b = h("button", {type: "button", role: "menuitem", tabindex: "-1", class: `menu-item${cls ? " " + cls : ""}`,
      "aria-disabled": off ? "true" : null, title: off && why ? why : null}, label);
    b.addEventListener("click", () => {
      if (off) return;
      const back = button();
      close();
      run(back);
    });
    return b;
  }
  return {
    el,
    open(anchor, which) {
      const r = L.data.byId.get(which);
      if (!r) return;
      const was = el.matches(":popover-open") ? id : null;
      if (was === which) return close(); // its own button again
      button()?.setAttribute("aria-expanded", "false");
      id = which;
      const ix = r.ix;
      const file = ix.source === "file";
      const why = file ? "Listed in the config file: change it there." : L.busy.has(which) ? "A change is being saved." : "";
      fill(el,
        // Reads, the state's change, the delete: each after a line.
        has("PATCH /indexers/{id}") ? item(file ? "Settings" : "Edit", () => { location.hash = `#/edit/${which}`; }) : null,
        item(L.testing.has(which) ? "Testing…" : "Test", () => L.runTest(which), L.testing.has(which), "A test runs."),
        has("GET /search") ? item("Search", () => { location.hash = `#/search?in=${which}`; }) : null,
        h("div", {role: "separator", class: "menu-sep"}),
        item(ix.enable ? "Disable" : "Enable", () => L.setEnable(which, !ix.enable), !!why, why),
        h("div", {role: "separator", class: "menu-sep"}),
        item("Delete…", back => L.confirmDelete(which, back), !!why, why, "danger"),
        file ? h("p", {class: "menu-note"}, "Listed in the config file: change it there.") : null);
      if (was === null) el.showPopover();
      anchor.setAttribute("aria-expanded", "true");
      // Below the button, its right edges level; above it when the window's end is too near.
      const b = anchor.getBoundingClientRect();
      const m = el.getBoundingClientRect();
      const top = b.bottom + 4 + m.height > innerHeight - 8 ? Math.max(8, b.top - 4 - m.height) : b.bottom + 4;
      el.style.top = `${Math.round(top)}px`;
      el.style.left = `${Math.round(Math.max(8, Math.min(b.right - m.width, innerWidth - 8 - m.width)))}px`;
      addEventListener("scroll", onScroll, {capture: true, passive: true});
      addEventListener("resize", onScroll, {passive: true});
      items()[0].focus();
    },
    get id() { return el.matches(":popover-open") ? id : null; },
  };
}
