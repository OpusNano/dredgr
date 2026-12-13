import {api} from "../api.js";
import {h} from "../dom.js";
import {has} from "../openapi.js";
import {masterDetail, tagChips} from "./listing.js";
import {fact, quiet} from "./detail.js";
import {tabs} from "./settings.js";

const events = w => [w.onHealthIssue && (w.includeHealthWarnings ? "Issues and warnings" : "Issues"),
  w.onHealthRestored && "Restored", w.onGrab && "Grabs"].filter(Boolean).join(", ") || "Nothing";
const addLink = () => has("POST /webhooks") ? h("a", {class: "btn primary", href: "#/settings/webhooks/add", id: "wh-add"}, "Add webhook") : null;

const screen = masterDetail({
  noun: "webhook", nouns: "webhooks", api: "webhooks", base: "#/settings/webhooks", prefix: "wh", lists: ["webhooks", "tags"],
  load: signal => Promise.all([api("webhooks", {signal}), has("GET /tags") ? api("tags", {signal}) : []]),
  prepare: tags => ({labels: new Map(tags.map(t => [t.id, t.label]))}),
  frame: (node, wait) => h("div", {class: "set-page", "aria-busy": wait ? "true" : null}, tabs("webhooks"), node),
  table: "px-table wh-table", skeleton: 2,
  columns: [["Name", "c-name"], ["URL", "c-addr"], ["Events", "c-events"], ["Status", "c-status"]],
  lead: () => "dredgr sends health issues and grabs to each webhook as JSON, in the shape of Prowlarr's webhook.",
  adds: () => [addLink()],
  empty: () => [h("h2", null, "No webhooks yet"),
    h("p", {class: "muted"}, "Add one to hear of dredgr's health issues and grabs in your own service (a chat, a dashboard)."), addLink()],
  cells: (w, status) => [h("td", {class: "c-addr mono", title: w.url}, w.url), h("td", {class: "c-events"}, events(w)), status()],
  idle: "Sent nothing", active: w => w.onHealthIssue || w.onHealthRestored || w.onGrab,
  reason: (k, w, t) => k === "ok" ? t ? "The receiver took the test's event." : "The receiver took the last event sent."
    : k === "idle" ? "It is sent no events: edit it to choose some." : "Nothing sent to it since dredgr started.",
  used: "Last sent ", never: "Nothing sent since dredgr started", live: true,
  facts: w => [
    fact("URL", h("span", {class: "mono set-wrap"}, w.url)),
    fact("Method", h("span", {class: "mono"}, w.method)),
    fact("Events", events(w)),
    fact("Sign-in", w.username ? [h("span", {class: "mono"}, w.username), h("span", {class: "muted"}, " · Basic")] : quiet("None")),
    fact("Tags", w.tags.length ? [h("span", {class: "tags"}, tagChips(w.tags, screen.data.labels, true)), h("span", {class: "muted"}, " · grabs of their indexers only")]
      : quiet("None: every grab"))],
  deleteLabel: () => "Delete webhook",
  deleteWhat: w => `dredgr stops sending it events (${events(w).toLowerCase()}).`,
  addCommands: () => has("POST /webhooks") ? [{label: "Add webhook…", keywords: "new notification", run: () => { location.hash = "#/settings/webhooks/add"; }}] : [],
});

export const {render, update, commands} = screen;
