import {api} from "../api.js";
import {h, fill, plural, pending} from "../dom.js";
import {field, say, input, optional, tagPicker, wholeProblem, whole, missing} from "../form.js";
import {KIND_MEANS, endpoint} from "./proxy-fields.js";
import {title, skeleton, soft, readTags, nameField, addressProblem, recordForm} from "./record-form.js";

export {leave} from "../form.js";

/** `params` as proxies.js got them: ["add"], ["add", "flaresolverr"] or ["edit", id]. */
export async function render({el, params: [what, arg, more], signal}) {
  const editing = what === "edit";
  title(editing ? "Edit proxy" : arg === "flaresolverr" ? "Add FlareSolverr" : "Add proxy");
  const [proxies, tags, ixs] = await pending(el, Promise.all([api("proxies", {signal}), readTags(signal), soft(signal, "GET /indexers", "indexers")]), skeleton);
  const p = editing ? proxies.find(x => String(x.id) === arg) : null;
  const bad = more !== undefined || (editing ? !p : arg !== undefined && arg !== "flaresolverr");
  if (bad || p?.source === "file") {
    missing(el, bad ? editing ? `No proxy has the id ${arg}; it may have been deleted.` : "There is no such kind of proxy."
      : "This proxy is listed in dredgr's config file: change it there, then restart dredgr.", p ? `#/proxies/${p.id}` : "#/proxies", p ? "Back to the proxy" : "Go to Indexer proxies");
    return;
  }
  if (p) title(p.kind === "flaresolverr" ? "Edit FlareSolverr" : "Edit proxy");
  build(el, signal, proxies, tags, ixs, p, p ? p.kind === "flaresolverr" : arg === "flaresolverr");
}

// PUT /proxies/{id}'s body as the proxy is, tags ascending to compare.
const up = l => l.toSorted((a, b) => a - b);
const inputOf = p => p.kind === "flaresolverr" ? {name: p.name, kind: p.kind, url: p.url, timeoutSeconds: p.timeoutSeconds, tags: up(p.tags)}
  : {name: p.name, kind: p.kind, host: p.host, port: p.port, username: p.username, tags: up(p.tags)};

function build(el, signal, proxies, tags, ixs, p, fs) {
  const [name, named] = nameField("px", "proxy", proxies, p, fs ? "FlareSolverr" : "Proxy", true);
  const ep = fs ? null : endpoint("px", p, true);
  const url = fs ? field("px-url", "URL", input("px-url", {type: "url", inputmode: "url", class: "input mono", required: true,
    value: p ? p.url : "http://localhost:8191/"}), "Where dredgr reaches FlareSolverr's API.") : null;
  const timeout = fs ? field("px-timeout", optional("Timeout"), input("px-timeout", {class: "input px-port", inputmode: "numeric",
    value: p && p.timeoutSeconds !== 60 ? p.timeoutSeconds : "", placeholder: "60"}), "Seconds it may take to solve a challenge, 1 to 600. Empty: 60.") : null;
  const tagPart = tags ? tagPicker("px", tags, p ? p.tags : [], `It carries the indexers that share one of these tags.`) : null;
  const binds = tagPart && ixs ? h("p", {class: "muted px-binds", "aria-live": "polite"}) : null;

  const showBinds = () => {
    const ids = tagPart.ids();
    const hit = ids.length ? ixs.filter(i => i.tags.some(t => ids.includes(t))) : [];
    const before = new Set(proxies.filter(x => (x.kind === "flaresolverr") === fs && (!p || x.id < p.id)).flatMap(x => x.indexerIds));
    const first = hit.filter(i => !before.has(i.id));
    const rest = hit.filter(i => before.has(i.id));
    const names = l => l.slice(0, 5).map(i => i.name).join(", ") + (l.length > 5 ? ` and ${l.length - 5} more` : "");
    fill(binds, !ids.length ? "With no tag ticked it carries no indexer."
      : !hit.length ? "No indexer has these tags yet."
      : [first.length ? `It would carry ${plural(first.length, "indexer")}: ${names(first)}.` : "It would carry none of the indexers with these tags.",
        rest.length ? ` ${names(rest)} ${rest.length === 1 ? "goes" : "go"} through one listed before it.` : ""]);
  };
  if (binds) {
    showBinds();
    tagPart.box.addEventListener("change", showBinds);
  }

  recordForm(el, signal, {
    p: "px", noun: "proxy", path: "proxies", record: p, list: "#/proxies", back: ["#/proxies", "All proxies"], head: fs ? "FlareSolverr" : "Proxy",
    facts: fs ? KIND_MEANS.flaresolverr : "Carries the requests of the indexers sharing its tags to their sites: searches, logins, grabs.",
    fields: [name.box, fs ? [url.box, timeout.box] : [ep.kinds, ep.where, ep.user.box, ep.pass.box], tagPart ? [tagPart.box, binds] : null],
    checks: [[name, named],
      ...fs ? [[url, () => addressProblem(url.control.value.trim(), "Enter the FlareSolverr's address, as http://localhost:8191/.")], [timeout, () => wholeProblem(timeout.control.value, 1, 600)]]
        : ep.checks],
    tags: tagPart, inputOf, focus: p ? name : fs ? url : ep.host,
    idle: () => "Save tests it first.", // the API tests saved proxies only
    testing: "dredgr is testing it on the indexers it would carry.",
    failedNote: "Without the test, its indexers will show whether it works.",
    saved: x => x.indexerIds.length ? `It carries ${plural(x.indexerIds.length, "indexer")} from their next request.` : "It carries no indexer.",
    body: () => ({name: name.control.value.trim(), ...fs ? {kind: "flaresolverr", url: url.control.value.trim(), timeoutSeconds: whole(timeout.control.value) ?? 60} : ep.input()}),
  });
  ep?.kinds.addEventListener("change", () => { if (ep.pass.control.getAttribute("aria-invalid") === "true") say(ep.pass, ep.passCheck()); });
}
