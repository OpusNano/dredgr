import {api} from "../api.js";
import {h, icon, fill, count, plural, path} from "../dom.js";
import {has} from "../openapi.js";
import {mount} from "../toast.js";
import {styled, masterDetail, tagChips} from "./listing.js";
import {fact, quiet} from "./detail.js";

export const title = "Indexer proxies";
export const KIND = {http: "HTTP", socks4: "SOCKS4", socks5: "SOCKS5", flaresolverr: "FlareSolverr"};
export const KIND_MEANS = {
  http: "Plain sites' requests go to it whole; HTTPS sites through a tunnel (CONNECT).",
  socks4: "dredgr looks up the sites' addresses (IPv4 only).",
  socks5: "The proxy looks up the sites' addresses.",
  flaresolverr: "Solves the bot checks (Cloudflare's, DDoS-Guard's) that stop an indexer's request; the indexer reaches its site as it would without it.",
};

const solver = p => p.kind === "flaresolverr";
const carried = p => [...new Set([...p.indexerIds, ...p.namedIndexerIds])];
const address = p => solver(p) ? p.url : `${p.host.includes(":") ? `[${p.host}]` : p.host}:${p.port}`;
const ixName = id => screen.data.ixs.get(id)?.name ?? `Indexer ${id}`;
const ixLinks = ids => ids.map((id, n) => [n ? ", " : null, h("a", {href: `#/indexers/${id}`, dir: "auto"}, ixName(id))]);
const flat = t => (t || "").trim().replace(/\.$/, "").toLowerCase();
const tagged = p => [...screen.data.ixs.values()].filter(i => i.tags?.some(t => p.tags.includes(t)));
const addLinks = () => has("POST /proxies") ? [h("a", {class: "btn", href: "#/proxies/add/flaresolverr", id: "px-add-fs"}, "Add FlareSolverr"),
  h("a", {class: "btn primary", href: "#/proxies/add", id: "px-add"}, "Add proxy")] : [];

function site(s, said) {
  return h("li", {class: "px-site"},
    h("p", {class: `status ${s.ok ? "ok" : "danger"}`}, icon(s.ok ? "ok" : "error"), h("span", {class: "mono"}, s.site)),
    h("p", {class: "muted"}, s.indexerIds.map(ixName).join(", ")),
    s.detail && flat(s.detail) !== said ? h("p", {class: "px-site-detail", dir: "auto"}, s.detail) : null);
}

function idle(p) {
  if (!p.tags.length) return "It has no tags: it would carry the indexers sharing one.";
  if (!tagged(p).length) return "No indexer has its tags.";
  return `The indexers with its tags go through ${solver(p) ? "a FlareSolverr" : "a proxy"} listed above it.`;
}

function facts(p) {
  const fs = solver(p);
  const other = tagged(p).filter(i => !p.indexerIds.includes(i.id))
    .map(i => [i, screen.data.items.find(q => solver(q) === fs && q.indexerIds.includes(i.id))]).filter(([, q]) => q);
  return [
    fact("Kind", [KIND[p.kind] || p.kind, h("span", {class: "muted"}, `: ${KIND_MEANS[p.kind] || ""}`)]),
    fact(fs ? "URL" : "Address", fs ? path(address(p)) : h("span", {class: "mono"}, address(p))),
    fs ? fact("Timeout", `${count(p.timeoutSeconds)} s to solve a challenge`)
      : fact("Sign-in", p.username ? [h("span", {class: "mono"}, p.username), h("span", {class: "muted"}, p.passwordSet ? " · password set" : " · no password")]
        : p.passwordSet ? "A password, no user name" : quiet("None")),
    fact("Tags", p.tags.length ? h("span", {class: "tags"}, tagChips(p.tags, screen.data.labels, true)) : quiet("None: it carries nothing")),
    fact("Carries", p.indexerIds.length ? ixLinks(p.indexerIds) : quiet("No indexer")),
    p.namedIndexerIds.length ? fact("Named in file", ixLinks(p.namedIndexerIds)) : null,
    other.length ? fact("Tagged, routed elsewhere", other.map(([i, q], n) => [n ? ", " : null, h("a", {href: `#/indexers/${i.id}`, dir: "auto"}, i.name),
      h("span", {class: "muted"}, " through "), h("a", {href: screen.href(q.id), dir: "auto"}, q.name)])) : null,
  ];
}

function deleteWhat(p) {
  const n = carried(p).length;
  const one = n === 1;
  const they = one ? "The indexer it carries" : `The ${plural(n, "indexer")} it carries`;
  return !n ? "It carries no indexer now." : solver(p)
    ? `${they} ${one ? "is" : "are"} no longer helped past bot checks, unless another FlareSolverr shares a tag with ${one ? "it" : "them"}.`
    : `${they} ${one ? "reaches its site" : "reach their sites"} through the next proxy sharing a tag with ${one ? "it" : "them"}, or straight, from ${one ? "its" : "their"} next request.`;
}

const screen = masterDetail({
  noun: "proxy", nouns: "proxies", api: "proxies", base: "#/proxies", prefix: "px",
  // "health": a proxy starting or stopping to fail is a health change.
  lists: ["proxies", "tags", "indexers", "health"],
  load: signal => Promise.all([api("proxies", {signal}), has("GET /tags") ? api("tags", {signal}) : [],
    has("GET /indexers") ? api("indexers", {signal}) : []]),
  prepare: (tags, ixs) => ({labels: new Map(tags.map(t => [t.id, t.label])), ixs: new Map(ixs.map(i => [i.id, i]))}),
  table: "px-table", skeleton: 3,
  columns: [["Name", "c-name"], ["Kind", "c-kind"], ["Address", "c-addr"], ["Status", "c-status"], ["Indexers", "c-carries num"], ["Tags", "c-tags"]],
  lead: () => ["Each indexer goes through the first proxy and the first FlareSolverr here sharing a tag with it",
    has("GET /settings") ? [", else the ", h("a", {href: "#/settings/proxy"}, "global proxy"), " if one is set."] : "."],
  adds: addLinks,
  empty: () => [h("h2", null, "No proxies yet"),
    h("p", {class: "muted"}, "Add a proxy for the indexers that need one, or a FlareSolverr for sites behind a bot check."),
    h("div", {class: "px-adds"}, addLinks().reverse())],
  cells: (p, status) => {
    const ids = carried(p);
    return [h("td", {class: "c-kind"}, KIND[p.kind] || p.kind),
      h("td", {class: "c-addr mono", title: address(p)}, address(p)),
      status(),
      h("td", {class: "c-carries num", title: ids.map(ixName).join(", ") || null}, ids.length ? count(ids.length) : quiet("0")),
      h("td", {class: "c-tags"}, p.tags.length ? tagChips(p.tags, screen.data.labels) : quiet("No tags"))];
  },
  idle: "Carries nothing", active: p => carried(p).length,
  reason: (k, p, t) => k === "ok" ? solver(p) ? "The FlareSolverr answered." : !t ? "dredgr's last connection through it worked."
    : t.sites.length ? "Each site it carries was reached through it." : "The proxy itself was reached; it carries no enabled indexer."
    : k === "idle" ? idle(p) : "dredgr has not used or tested it since it started. Test checks it now.",
  used: "Last used ", never: "Not used or tested since dredgr started",
  mine: p => p.source === "api",
  note: p => p.source === "api" ? null : h("p", {class: "muted"}, "Listed in dredgr's config file: change or remove it there, then restart dredgr."),
  sections: () => ({sites: h("section", {class: "px-sites", "aria-label": "Sites tried", "aria-live": "polite"})}),
  refresh: (p, x) => {
    const t = screen.tests.get(p.id);
    x.sites.hidden = !t?.sites.length;
    const said = flat(x.status.querySelector(".reason")?.textContent);
    if (t?.sites.length) fill(x.sites, h("h3", null, "Sites tried"), h("ul", null, t.sites.map(s => site(s, said))));
  },
  facts,
  deleteLabel: p => solver(p) ? "Delete FlareSolverr" : "Delete proxy",
  deleteWhat,
  addCommands: () => has("POST /proxies") ? [{label: "Add proxy…", keywords: "new http socks", run: () => { location.hash = "#/proxies/add"; }},
    {label: "Add FlareSolverr…", keywords: "new proxy cloudflare bot check captcha", run: () => { location.hash = "#/proxies/add/flaresolverr"; }}] : [],
  find: p => ({label: "", target: p.name, keywords: `proxy ${KIND[p.kind] || p.kind}`, hint: KIND[p.kind] || p.kind,
    run: () => { location.hash = screen.href(p.id); }}),
});

let form = null;

export async function render(ctx) {
  form = null;
  if (ctx.params[0] === "add" || ctx.params[0] === "edit") {
    const [m] = await Promise.all([import("./proxy-form.js"), styled()]);
    form = m;
    return m.render(ctx);
  }
  mount();
  return screen.render(ctx);
}

export const update = ctx => screen.update(ctx);
export const leave = () => form?.leave?.() ?? null;
export const commands = () => form ? [] : screen.commands();
export const findable = screen.findable;
