// A sync profile's dialog (docs/GUI.md screen 5, G5c), over the Apps list at #/apps/profiles/{id|new}:
// its name, the apps' searches it serves, the minimum seeders; who holds it; delete (asked in place;
// not offered for the default or while indexers hold it: named, linked). A change re-syncs the apps.

import {api} from "../api.js";
import {h, icon, fill, plural} from "../dom.js";
import {has} from "../openapi.js";
import {field, say, input, wholeProblem, whole, focusBad} from "../form.js";
import {toast} from "../toast.js";
import {SEARCHES} from "./apps.js";

const HINT = {
  enableRss: "The apps' RSS sync reads new releases from these indexers.",
  enableAutomaticSearch: "The apps search these indexers on their own, for missing items and upgrades.",
  enableInteractiveSearch: "The apps search these indexers when you search by hand.",
};

/**
 * Opens the dialog for `p` (null: a new one; undefined: no profile has `id`); `names` the indexers'
 * (read first: names arriving later would move the dialog), or null; `done(changed, id)` when closed.
 */
export function profileDialog({p, id, names, done}) {
  const fresh = p === null;
  let changed = false, savedId = id;
  const title = h("h2", {id: "profile-title", dir: "auto"}, fresh ? "Add sync profile" : p ? "Edit sync profile" : "Sync profile not found");
  const form = h("form", {method: "dialog", novalidate: true});
  const dialog = h("dialog", {class: "dialog profile-dialog", "aria-labelledby": "profile-title"}, form);
  const close = () => dialog.close();
  dialog.addEventListener("close", () => {
    dialog.remove();
    done(changed, savedId);
  });
  document.body.append(dialog);
  if (p === undefined) {
    fill(form, title, h("p", null, `No sync profile has the id ${Number.isNaN(id) ? "given" : id}; it may have been deleted.`),
      h("div", {class: "dialog-actions"}, h("button", {type: "submit", class: "btn", value: "close"}, "Close")));
    return dialog.showModal();
  }
  const now = p || {name: "", enableRss: true, enableAutomaticSearch: true, enableInteractiveSearch: true, minimumSeeders: 1, indexerIds: []};
  const name = field("profile-name", "Name", input("profile-name", {value: now.name, required: true, dir: "auto"}), null);
  const boxes = SEARCHES.map(([k, label]) => {
    const box = h("input", {type: "checkbox", class: "pick", id: `profile-${k}`, checked: now[k], "aria-describedby": `profile-${k}-hint`});
    return [k, box, h("div", {class: "check-field"}, h("label", {class: "check", for: box.id}, box, h("span", null, label)),
      h("p", {class: "field-hint muted", id: `profile-${k}-hint`}, HINT[k]))];
  });
  const seeders = field("profile-seeders", "Minimum seeders", input("profile-seeders", {inputmode: "numeric", class: "input short", value: now.minimumSeeders}),
    "The apps skip torrents with fewer seeders, unless the indexer sets its own minimum.");
  const problem = h("div", {class: "import-problem", role: "alert"});
  // Save the one submit button: Enter in a field saves.
  const save = h("button", {type: "submit", class: "btn primary", value: "save"}, "Save");
  const cancel = h("button", {type: "button", class: "btn"}, "Cancel");
  cancel.addEventListener("click", close);
  const held = p?.indexerIds.length ? h("p", {class: "muted", id: "profile-held"}, "Held by ", names
    ? p.indexerIds.flatMap((i, n) => [n ? ", " : "", h("a", {href: `#/indexers/${i}`, dir: "auto"}, names.get(i) ?? `Indexer ${i}`)])
    : plural(p.indexerIds.length, "indexer"), p.id === 1 ? "." : ". To delete it, give them another sync profile first.") : null;
  const del = p && p.id !== 1 && !held && has("DELETE /syncprofiles/{id}") ? h("button", {type: "button", class: "btn danger-outline", id: "profile-delete"},
    h("span", null, "Delete profile")) : null;
  const actions = h("div", {class: "dialog-actions"}, del, cancel, save);
  fill(form, title, name.box,
    h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Searches it serves"), boxes.map(b => b[2])),
    seeders.box, held, problem, actions);

  const checks = [[name, () => name.control.value.trim() ? null : "Give it a name."],
    [seeders, () => seeders.control.value.trim() ? wholeProblem(seeders.control.value, 0, 4294967295) : "Enter a number, 0 or more."]];
  const fail = (head, text) => fill(problem, icon("error"), h("div", null, h("p", {class: "problem-head"}, head),
    h("p", {class: "problem-detail", dir: "auto"}, text)));
  const why = e => e.kind === "unreachable" ? "dredgr is not answering; try again once it is back." : e.problem?.detail || e.message;
  for (const [f, w] of checks) f.control.addEventListener("input", () => { if (f.control.getAttribute("aria-invalid") === "true") say(f, w()); });

  form.addEventListener("submit", async e => {
    e.preventDefault();
    fill(problem);
    let bad = null;
    for (const [f, why] of checks) {
      const w = why();
      say(f, w);
      bad ||= w && f;
    }
    if (bad) return focusBad(bad.control);
    const body = {name: name.control.value.trim(), minimumSeeders: whole(seeders.control.value),
      ...Object.fromEntries(boxes.map(([k, box]) => [k, box.checked]))};
    if (p && Object.entries(body).every(([k, v]) => p[k] === v)) return close();
    save.setAttribute("aria-disabled", "true");
    fill(save, "Saving…"); // as every form's save says it
    try {
      const out = await api(fresh ? "syncprofiles" : `syncprofiles/${p.id}`, {method: fresh ? "POST" : "PUT", body});
      changed = true;
      savedId = out.id;
      toast(`${fresh ? "Added" : "Saved"} ${out.name}.`, {detail: fresh ? "" : "dredgr writes the change into the apps now."});
      close();
    } catch (err) {
      if (err.kind === "unauthorized") return close();
      if (err.status === 409) {
        say(name, err.problem?.detail || "Another sync profile has this name.");
        name.control.focus();
      } else fail("Not saved", why(err));
    } finally {
      save.removeAttribute("aria-disabled");
      fill(save, "Save");
    }
  });

  // Delete: asked in place of the buttons; refused while indexers hold it (dredgr's 409 names them).
  del?.addEventListener("click", () => {
    const no = h("button", {type: "button", class: "btn"}, "Cancel");
    const yes = h("button", {type: "button", class: "btn danger-btn", id: "profile-delete-yes"}, "Delete");
    const ask = h("div", {class: "dialog-actions profile-ask"}, h("p", {class: "muted"}, "Delete ", h("bdi", null, p.name), "? This cannot be undone."), no, yes);
    actions.replaceWith(ask);
    no.addEventListener("click", () => { ask.replaceWith(actions); del.focus(); });
    no.focus();
    yes.addEventListener("click", async () => {
      try {
        await api(`syncprofiles/${p.id}`, {method: "DELETE"});
        changed = true;
        toast(`Deleted ${p.name}.`);
        close();
      } catch (err) {
        if (err.kind === "unauthorized") return close();
        ask.replaceWith(actions);
        fail("Not deleted", why(err));
        del.focus();
      }
    });
  });
  dialog.showModal();
}
