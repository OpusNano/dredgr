import {h, icon, fill} from "../dom.js";
import {has} from "../openapi.js";
import {testReason} from "../toast.js";
import {say} from "../form.js";

export function show({e, problem, submit, name, ix, body, save}) {
  if (e.tag) {
    fill(problem, icon("error"), h("div", null,
      h("p", {class: "problem-head"}, `Not saved: the tag “${e.tag}” was not made`),
      h("p", {class: "problem-detail", dir: "auto"}, e.problem?.detail || e.message)));
    submit.focus();
  } else if (e.status === 409 && (!ix || body.name.toLowerCase() !== ix.name.toLowerCase())) {
    say(name, e.problem?.detail || "Another indexer has this name.");
    name.control.focus();
  } else {
    // A refused test is the 400 whose problem type says so; any other 400 is a value, shown as
    // dredgr says it.
    const captcha = e.type === "captcha" && has("POST /indexers/{id}/captcha") && has("POST /indexers/{id}/captcha/answer");
    const failed = (e.type === "test-failed" || e.type === "captcha") && testReason(e); // the reason, not the API's advice
    const tested = Boolean(captcha || failed);
    const anyway = tested ? h("button", {type: "button", class: captcha ? "btn primary" : "btn", id: "add-anyway"}, captcha ? "Save, then answer the captcha" : "Save without testing") : null;
    anyway?.addEventListener("click", () => save(true, captcha));
    problem.classList.toggle("warn", captcha);
    submit.classList.toggle("primary", !captcha);
    fill(problem, icon(captcha ? "warning" : "error"), h("div", null,
      h("p", {class: "problem-head"}, e.status === 404 && ix ? "Not saved: the indexer is gone"
        : captcha ? "Not saved: the site's login shows a captcha"
        : failed ? "Not saved: the site's test failed" : "Not saved"),
      // dredgr's words for a captcha tell an API client what to call: the button says it here.
      captcha ? null : h("p", {class: "problem-detail", dir: "auto"}, e.status === 404 && ix ? "It was deleted after this page read it."
        : failed || e.problem?.detail || e.message),
      anyway ? h("p", {class: "muted"}, captcha ? "dredgr saves it untested, then shows the site's image; what you type there logs it in."
        : "Saved without a test it goes to the apps as it is; its searches then show whether the site works.") : null,
      anyway ? h("p", {class: "problem-ways"}, anyway) : null));
    (anyway || submit).focus();
  }
}
