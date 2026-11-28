// The command palette (docs/GUI.md, design direction "Keyboard"; G2d, U-12): Ctrl-K or Cmd-K, or
// the "Go to" button, opens one field over the page that finds a screen, an indexer or an action and
// runs it with Enter. Loaded at its first opening (first load stays as it was).
//
// What it offers comes from the shell each time it opens (main.js, `open(ctx)`):
//   ctx.groups  [{name, items}]: the screen's own actions first, then the screens, then general
//               ones (theme, the key); shown without typing
//   ctx.finds   [{name, load(signal) -> items}]: what only shows once something is typed (indexers;
//               read when the palette opens, so they are there by the first keystroke)
// An item: {label, target?, after?, keywords?, icon?, tone?, hint?, hintTone?, danger?, run()}; `target` (a
// name from a tracker) is shown isolated (<bdi>), the words around it stay in their order.
//
// ARIA: the field is a combobox owning a listbox (options in groups); the active option follows
// aria-activedescendant, so the focus stays in the field while arrows move.

import {h, icon, fill, count} from "./dom.js";

// Its styles (palette.css) before the module is ready: the first opening shows it styled.
await new Promise(done => document.head.append(h("link", {rel: "stylesheet", href: new URL("palette.css", import.meta.url).href,
  onload: done, onerror: done})));

const PER_FIND = 20; // a find's matches shown at most (the best first): the list stays short
let ui = null;
let ctx = null;
let lists = []; // [{name, items, find}] for this opening
let active = 0; // index into `shown`
let shown = []; // the items in the list, in order
let abort = null;
let more = []; // what a capped find left out, said at the foot (always in view)

const fold = s => String(s).normalize("NFKD").replace(/\p{M}/gu, "").toLocaleLowerCase();
const text = it => [it.label, it.target, it.after].filter(Boolean).join(it.target ? " " : "");

// How well `tokens` (folded, at least one) match the item: 0 is no match. Each token must be in the
// label (best at its start, then at a word's start) or in the keywords; one token may also match as
// letters in order ("ptp" finds PassThePopcorn).
function score(tokens, it) {
  it.folded ??= fold(text(it));
  it.all ??= it.folded + "\n" + fold(it.keywords || "");
  let s = 0;
  for (const t of tokens) {
    const i = it.folded.indexOf(t);
    if (i === 0) s += 4;
    else if (i > 0 && /[\s\-_.:/(]/.test(it.folded[i - 1])) s += 3;
    else if (t.length === 1) return 0; // one letter only at a word's start: "a" is not every name with an a (U-46)
    else if (i > 0) s += 2;
    else if (it.all.includes(t)) s += 1;
    else if (tokens.length === 1 && inOrder(t, it.folded)) s += 0.5;
    else return 0;
  }
  return s + (it.folded === tokens.join(" ") ? 4 : 0);
}

function inOrder(t, s) {
  let at = 0;
  for (const c of t) {
    at = s.indexOf(c, at) + 1;
    if (!at) return false;
  }
  return true;
}

function build() {
  const input = h("input", {type: "text", class: "palette-input", role: "combobox", "aria-expanded": "true",
    "aria-controls": "palette-list", "aria-autocomplete": "list", "aria-label": "Go to a screen or an indexer, or run an action",
    placeholder: "Go to a screen or indexer, or run an action…", autocomplete: "off", spellcheck: "false"});
  const list = h("div", {class: "palette-list", id: "palette-list", role: "listbox", "aria-label": "Results"});
  const empty = h("p", {class: "palette-empty muted", role: "status"});
  const foot = h("p", {class: "palette-foot muted"});
  const close = h("button", {type: "button", class: "btn quiet palette-close"}, "Cancel");
  close.addEventListener("click", () => ui.dialog.close());
  const dialog = h("dialog", {class: "palette", "aria-label": "Go to or do"},
    h("div", {class: "palette-field"}, input, close), list, empty, foot);
  input.addEventListener("input", draw);
  input.addEventListener("keydown", e => {
    const step = {ArrowDown: 1, ArrowUp: -1, PageDown: 5, PageUp: -5}[e.key];
    if (step && shown.length) {
      e.preventDefault();
      const to = active + step;
      setActive(Math.abs(step) > 1 ? Math.max(0, Math.min(shown.length - 1, to)) : (to + shown.length) % shown.length);
    } else if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      if (shown[active]) choose(shown[active]);
    }
  });
  // The pointer picks the option under it only when it moves (a list scrolled under a still pointer
  // keeps the keyboard's choice).
  list.addEventListener("pointermove", e => {
    const o = e.target.closest("[role=option]");
    if (o && Number(o.dataset.i) !== active) setActive(Number(o.dataset.i), false);
  });
  list.addEventListener("click", e => {
    const o = e.target.closest("[role=option]");
    if (o) choose(shown[Number(o.dataset.i)]);
  });
  // A press on the backdrop (the dialog itself, outside its box) closes it.
  dialog.addEventListener("click", e => { if (e.target === dialog) dialog.close(); });
  dialog.addEventListener("close", () => {
    abort?.abort();
    abort = null;
    // Focus back where it was (an action run after this may move it on); browsers that restore it
    // themselves on close (Chromium) do the same.
    if (ui.back?.isConnected) ui.back.focus({preventScroll: true});
  });
  document.body.append(dialog);
  return {dialog, input, list, empty, foot, back: null};
}

/** Opens the palette with what the shell offers now (closes it when it is open: Ctrl-K again). */
export function toggle(offer) {
  ui ||= build();
  if (!ui.dialog.isConnected) document.body.append(ui.dialog); // the frame was rebuilt
  if (ui.dialog.open) return ui.dialog.close();
  ctx = offer;
  ui.back = document.activeElement;
  abort = new AbortController();
  lists = [...ctx.groups.map(g => ({name: g.name, items: g.items, find: false})),
    ...ctx.finds.map(f => ({name: f.name, items: null, find: true}))];
  for (const [i, f] of ctx.finds.entries()) {
    const l = lists[ctx.groups.length + i];
    f.load(abort.signal).then(items => {
      l.items = items;
      if (ui.dialog.open && ui.input.value.trim()) draw();
      else hint();
    }, e => {
      if (e.name !== "AbortError") l.failed = true;
      hint();
    });
  }
  ui.input.value = "";
  draw();
  ui.dialog.showModal();
  ui.input.focus();
}

export const isOpen = () => !!ui?.dialog.open;

function choose(it) {
  ui.dialog.close();
  it.run();
}

function draw() {
  const q = ui.input.value.trim();
  const tokens = q ? fold(q).split(/\s+/) : [];
  const groups = [];
  for (const l of lists) {
    if (!tokens.length) {
      if (!l.find && l.items.length) groups.push({name: l.name, items: l.items, best: 0});
      continue;
    }
    if (!l.items) continue;
    const found = [];
    for (const it of l.items) {
      const s = score(tokens, it);
      if (s) found.push([s, it]);
    }
    if (!found.length) continue;
    found.sort((a, b) => b[0] - a[0]);
    const items = found.slice(0, l.find ? PER_FIND : Infinity).map(f => f[1]);
    groups.push({name: l.name, items, best: found[0][0], more: found.length - items.length});
  }
  // While typing, the group with the best match first (an indexer's name before an action's word).
  if (tokens.length) groups.sort((a, b) => b.best - a.best);
  shown = [];
  const kids = groups.map((g, gi) => {
    const head = h("div", {class: "palette-group-name", id: `palette-g${gi}`, role: "presentation"}, g.name);
    return h("div", {role: "group", "aria-labelledby": `palette-g${gi}`}, head, g.items.map(it => option(it)));
  });
  more = groups.filter(g => g.more).map(g => `${count(g.items.length)} of ${count(g.items.length + g.more)} ${g.name.toLowerCase()} shown: type more of the name.`);
  fill(ui.list, kids);
  ui.list.hidden = !shown.length;
  fill(ui.empty, q && !shown.length ? ["Nothing matches “", h("bdi", null, q), "”."] : "");
  ui.empty.hidden = !(q && !shown.length);
  hint();
  setActive(0);
}

function option(it) {
  const i = shown.push(it) - 1;
  return h("div", {class: `palette-item${it.danger ? " danger" : ""}`, role: "option", id: `palette-o${i}`, "data-i": i, "aria-selected": "false"},
    it.icon ? icon(it.icon, `palette-icon${it.tone ? " " + it.tone : ""}`) : null,
    h("span", {class: "palette-label"}, it.label, it.target ? [it.label ? " " : null, h("bdi", null, it.target)] : null, it.after || null),
    it.hint ? h("span", {class: `palette-hint${(it.hintTone ?? it.tone) ? " " + (it.hintTone ?? it.tone) : ""}`}, it.hint) : null);
}

function setActive(i, scroll = true) {
  const old = ui.list.querySelector("[aria-selected=true]");
  old?.setAttribute("aria-selected", "false");
  active = shown.length ? i : 0;
  const o = shown.length ? ui.list.querySelector(`#palette-o${active}`) : null;
  if (o) {
    o.setAttribute("aria-selected", "true");
    ui.input.setAttribute("aria-activedescendant", o.id);
    if (scroll) o.scrollIntoView({block: "nearest"});
  } else ui.input.removeAttribute("aria-activedescendant");
}

// The line at the foot: what typing finds, and the keys.
function hint() {
  const finds = lists.filter(l => l.find);
  const what = finds.map(l => l.failed ? `${l.name} could not be read` : l.items ? `${count(l.items.length)} ${l.name.toLowerCase()}` : null).filter(Boolean);
  const typed = ui.input.value.trim();
  fill(ui.foot, typed ? (more.length ? h("span", {class: "palette-more"}, more.join(" ")) : null)
    : what.length ? h("span", null, `Type to find one of ${what.join(", ")}.`) : null,
    !shown.length ? null : h("span", {class: "palette-keys", "aria-hidden": "true"}, h("kbd", null, "↑"), h("kbd", null, "↓"), " to move ",
      h("kbd", null, "Enter"), " to go ", h("kbd", null, "Esc"), " to close"));
}
