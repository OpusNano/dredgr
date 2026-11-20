// Why an indexer's form was not saved (screens/indexer-form.js), when dredgr answered: a tag not
// made, a name taken, a failed test (then "Save without testing", or a captcha's way on). Read at
// the form's first change, not with the form: 0.8 KB off the edit screen's first load (U-47).
// dredgr not answering is said by the form itself (this file may not be readable then).

import {h, icon, fill} from "../dom.js";
import {has} from "../openapi.js";
import {say} from "../form.js";

export function show({e, problem, submit, name, ix, body, on, force, save}) {
  if (e.tag) {
    fill(problem, icon("error"), h("div", null,
      h("p", {class: "problem-head"}, `Not saved: the tag “${e.tag}” was not made`),
      h("p", {class: "problem-detail", dir: "auto"}, e.problem?.detail || e.message)));
    submit.focus();
  } else if (e.status === 409 && (!ix || body.name.toLowerCase() !== ix.name.toLowerCase())) {
    say(name, e.problem?.detail || "Another indexer has this name.");
    name.control.focus();
  } else {
    const tested = on && !force && e.status === 400;
    // Which 400 met a captcha only its text tells (GUI.md, API asks): then saved untested and
    // the captcha answered at once. Any other: "Save without testing".
    const captcha = tested && body.kind === "definition" && /captcha/i.test(e.problem?.detail || "")
      && has("POST /indexers/{id}/captcha") && has("POST /indexers/{id}/captcha/answer");
    const anyway = tested ? h("button", {type: "button", class: captcha ? "btn primary" : "btn", id: "add-anyway"}, captcha ? "Save, then answer the captcha" : "Save without testing") : null;
    anyway?.addEventListener("click", () => save(true, captcha));
    const failed = tested && /not saved: ([^]*?)\. Correct it, or send/.exec(e.problem?.detail); // the reason, not the API's advice
    // A captcha is no fault: the way on, in the warning's colours, the one primary button (U-47).
    problem.classList.toggle("warn", captcha);
    submit.classList.toggle("primary", !captcha);
    fill(problem, icon(captcha ? "warning" : "error"), h("div", null,
      h("p", {class: "problem-head"}, e.status === 404 && ix ? "Not saved: the indexer is gone"
        : captcha ? "Not saved: the site's login shows a captcha"
        : failed ? "Not saved: the site's test failed" : tested ? "Not saved: the site's test or a value failed" : "Not saved"),
      // dredgr's words for a captcha tell an API client what to call: the button says it here.
      captcha ? null : h("p", {class: "problem-detail", dir: "auto"}, e.status === 404 && ix ? "It was deleted after this page read it."
        : failed ? `${failed[1][0].toUpperCase()}${failed[1].slice(1)}.` : e.problem?.detail || e.message),
      anyway ? h("p", {class: "muted"}, captcha ? "dredgr saves it untested, then shows the site's image; what you type there logs it in."
        : "Saved without a test it goes to the apps as it is; its searches then show whether the site works.") : null,
      anyway ? h("p", {class: "problem-ways"}, anyway) : null));
    (anyway || submit).focus();
  }
}
