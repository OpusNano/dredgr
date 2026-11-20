// The health indicator in every screen's header (docs/GUI.md screen 1, "global health banner";
// U-7): what GET /health/checks finds, as a count coloured, iconed and worded by its worst level;
// pressed, the issues themselves in a popover under it (over the screen, which does not move; Esc
// or a click elsewhere closes it). It sits in a box of fixed size at the header's end, so its
// answer moves nothing (CLS 0). While dredgr does not answer it says "Offline" on every screen.
// Read again every 30 s while the tab is visible, and at once when it becomes visible again (no
// event stream yet: Known gaps). The Health screen (screens/system.js) reads them through read() and
// draws them with issueList(), so the screen and the indicator always agree.

import {api} from "./api.js";
import {h, icon, fill, plural} from "./dom.js";

const EVERY = 30_000;
const LEVELS = {error: "Error", warning: "Warning", notice: "Notice"};
const ORDER = ["error", "warning", "notice"];

let live = null; // the indicator on show
let readAt = 0; // when read() last asked

// Where an issue's subjects are seen: one indexer or app, the failing indexers, the apps. Several
// indexers for another check have no list of their own (the message names them).
function show(issue) {
  const ix = issue.indexers || [], apps = issue.apps || [];
  const to = ix.length === 1 ? `#/indexers/${ix[0]}` : ix.length ? /^indexersFailing/.test(issue.check) && "#/indexers?status=failing"
    : apps.length === 1 ? `#/apps/${apps[0]}` : apps.length && "#/apps";
  const one = ix.length + apps.length === 1;
  return to ? [" ", h("a", {href: to, class: "issue-link"}, ix.length ? one ? "Show the indexer" : "Show the failing indexers"
    : one ? "Show the app" : "Show the apps")] : null;
}

/** The issues as a list, worst first as dredgr sends them, or the one line saying there are none. */
export function issueList(issues) {
  return issues.length ? h("ul", {class: "issues"}, issues.map(i => h("li", {class: "issue " + i.level},
    icon(i.level), h("span", {class: "level"}, LEVELS[i.level] || i.level), h("span", {class: "message"}, i.message, show(i)))))
    : h("p", {class: "issues-none ok"}, icon("ok"), "The health checks find nothing wrong.");
}

/** GET /health/checks, shown by the indicator too. */
export async function read(signal) {
  readAt = Date.now();
  const issues = await api("health/checks", {signal});
  live?.set(issues);
  return issues;
}

export function healthIndicator() {
  const button = h("button", {type: "button", class: "health", id: "health-button", popovertarget: "health-panel",
    hidden: true});
  const panel = h("section", {id: "health-panel", class: "health-panel", popover: "auto", "aria-labelledby": "health-title"});
  const slot = h("div", {class: "health-slot"}, button);
  let issues = null;
  let offline = false;
  let timer = 0;
  let stopped = false;

  const title = text => h("h2", {id: "health-title", class: "health-title"}, text);

  function render() {
    if (offline) {
      button.hidden = false;
      button.className = "health error";
      fill(button, icon("error"), h("span", null, "Offline"));
      button.setAttribute("aria-label", "Health: Offline (dredgr is not answering)");
      fill(panel, title("Health"), h("p", {class: "issues-none danger"}, icon("error"),
        "dredgr is not answering, so its health is unknown."));
      return;
    }
    if (issues === null) {
      button.hidden = true;
      return;
    }
    const worst = ORDER.find(l => issues.some(i => i.level === l));
    button.hidden = false;
    button.className = "health " + (worst || "ok");
    if (!worst) {
      fill(button, icon("ok"), h("span", null, "No issues"));
      button.setAttribute("aria-label", "Health: no issues");
      fill(panel, title("Health"), issueList(issues));
      return;
    }
    const n = ORDER.map(l => [l, issues.filter(i => i.level === l).length]).filter(([, c]) => c);
    fill(button, icon(worst), h("span", null, plural(issues.length, "issue")));
    button.setAttribute("aria-label", `Health: ${plural(issues.length, "issue")} (${n.map(([l, c]) => plural(c, l)).join(", ")})`);
    fill(panel, title(`Health: ${plural(issues.length, "issue")}`), issueList(issues));
  }

  // `auto` (the timer's, the shell's after a screen): not when a read began in the last 5 s (the
  // Health screen's, which feeds the indicator: one read every 30 s, not two).
  async function poll(auto) {
    clearTimeout(timer);
    if (stopped) return;
    if (document.visibilityState === "visible" && !(auto === true && Date.now() - readAt < 5000)) {
      try {
        return void await read(); // set() schedules the next
      } catch (e) {
        // unreachable and unauthorized are the shell's to show; a problem leaves the last answer
      }
    }
    if (!stopped) timer = setTimeout(poll, EVERY, true);
  }

  const onVisible = () => { if (document.visibilityState === "visible") poll(); };
  document.addEventListener("visibilitychange", onVisible);
  const me = live = {
    slot, panel, poll,
    set(x) {
      issues = x;
      render();
      clearTimeout(timer);
      if (!stopped) timer = setTimeout(poll, EVERY, true);
    },
    /** dredgr not answering (true) or answering again (false). */
    offline(on) {
      offline = on;
      render();
    },
    stop() {
      if (live === me) live = null;
      stopped = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    },
  };
  return me;
}
