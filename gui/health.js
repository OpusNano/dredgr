// The health indicator in every screen's header (docs/GUI.md screen 1, "global health banner";
// U-7): what GET /health/checks finds, as a count coloured, iconed and worded by its worst level;
// pressed, the issues themselves in a popover under it (over the screen, which does not move; Esc
// or a click elsewhere closes it); on Health, the page's own list instead. It sits in a box of fixed size at the header's end, so its
// answer moves nothing (CLS 0). While dredgr does not answer it says "Offline" on every screen.
// Read again when dredgr says the checks may find something else (live.js), once the tab shows.
// The Health screen uses read() and issueList() too.

import {api, watch} from "./api.js";
import {h, icon, fill, plural} from "./dom.js";

const LEVELS = {error: "Error", warning: "Warning", notice: "Notice"};
const ORDER = ["error", "warning", "notice"];

let live = null; // the indicator on show
let readAt = 0;

// Where an issue's subjects are seen (several indexers not failing: no list; the message names them).
function show(issue) {
  const set = {definitionsRefused: ["/definitions", "the files"], restartPending: ["", "the settings"]}[issue.check];
  if (set) return [" ", h("a", {href: `#/settings${set[0]}`, class: "issue-link"}, `Show ${set[1]}`)];
  const ix = issue.indexers || [], apps = issue.apps || [], px = issue.proxies || [], wh = issue.webhooks || [];
  const [ids, route, one, many] = ix.length ? [ix, "indexers", "the indexer", /^indexersFailing/.test(issue.check) && "the failing indexers"]
    : apps.length ? [apps, "apps", "the app", "the apps"] : wh.length ? [wh, "settings/webhooks", "the webhook", "the webhooks"]
    : [px, "proxies", "the proxy", "the proxies"];
  const to = ids.length === 1 ? `#/${route}/${ids[0]}` : ids.length && many ? `#/${route}${ix.length ? "?status=failing" : ""}` : null;
  return to ? [" ", h("a", {href: to, class: "issue-link"}, `Show ${ids.length === 1 ? one : many}`)] : null;
}

export function issueList(issues) {
  return issues.length ? h("ul", {class: "issues"}, issues.map(i => h("li", {class: "issue " + i.level},
    icon(i.level), h("span", {class: "level"}, LEVELS[i.level] || i.level), h("span", {class: "message"}, i.message, show(i)))))
    : h("p", {class: "issues-none ok"}, icon("ok"), "The health checks find nothing wrong.");
}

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
  // On Health the issues are on the page: pressed, it leads there instead of covering them (U-51).
  button.addEventListener("click", e => {
    const card = document.getElementById("sys-issues");
    if (!card || offline) return;
    e.preventDefault();
    card.scrollIntoView({block: "nearest"});
    card.focus({preventScroll: true});
  });
  let issues = null;
  let offline = false;
  let stopped = false;
  const end = new AbortController();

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
      button.title = "";
      fill(panel, title("Health"), issueList(issues));
      return;
    }
    const n = ORDER.map(l => [l, issues.filter(i => i.level === l).length]).filter(([, c]) => c);
    const said = plural(issues.length, worst === "notice" ? "notice" : "issue");
    fill(button, icon(worst), h("span", null, said));
    button.setAttribute("aria-label", `Health: ${said} (${n.map(([l, c]) => plural(c, l)).join(", ")})`);
    // What it counts: dredgr's health checks (one for all the failing indexers), not indexers (U-47).
    button.title = `dredgr's health checks: ${said}. Press for the list.`;
    fill(panel, title(`Health: ${said}`), issueList(issues));
  }

  // `auto` (the shell's first read): none when one began < 5 s ago (Health's own, at its start).
  async function poll(auto) {
    if (stopped || document.visibilityState !== "visible" || (auto === true && Date.now() - readAt < 5000)) return;
    try {
      await read();
    } catch (e) {
      // unreachable and unauthorized are the shell's to show; a problem leaves the last answer
    }
  }

  let watching = false; // read again when they changed, from the shell's first read on (after the screen's data)
  const me = live = {
    slot, panel, poll,
    set(x) {
      issues = x;
      render();
      // On Health the page reads them, and sets this too.
      if (!watching) watch(end.signal, ["health"], () => document.getElementById("sys-issues") || poll(), {from: readAt});
      watching = true;
    },
    /** dredgr not answering (true) or answering again (false). */
    offline(on) {
      offline = on;
      render();
    },
    stop() {
      if (live === me) live = null;
      stopped = true;
      end.abort();
    },
  };
  return me;
}
