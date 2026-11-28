// The question before a form's changes are discarded (G4d, U-20). A module of its own since U-43,
// read when a form with changes is left, so the forms' first loads do not carry it.

import {h} from "./dom.js";

/** Leaving a form with changes not saved: a promise of whether to leave, asked. */
export function discard(name) {
  const dialog = h("dialog", {class: "dialog", "aria-labelledby": "leave-title", "aria-describedby": "leave-what"},
    h("form", {method: "dialog"},
      h("h2", {id: "leave-title"}, "Discard changes?"),
      h("p", {id: "leave-what", class: "muted"}, name ? ["Your changes to ", h("bdi", null, name), " are not saved yet."]
        : "What you entered is not saved yet."),
      h("div", {class: "dialog-actions"},
        h("button", {type: "submit", value: "stay", class: "btn", autofocus: true}, "Keep editing"),
        h("button", {type: "submit", value: "leave", class: "btn danger-btn"}, "Discard"))));
  document.body.append(dialog);
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => {
    dialog.remove();
    done(dialog.returnValue === "leave");
  }));
}
