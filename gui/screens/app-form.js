import {api} from "../api.js";
import {h, fill, pending} from "../dom.js";
import {field, say, input, optional, secretInput, tagPicker, choice, missing} from "../form.js";
import {same} from "../input.js";
import {categoryName, categories} from "../categories.js";
import {KIND, LEVEL, LEVEL_MEANS, kindList} from "./apps.js";
import {title, skeleton, readTags, nameField, addressProblem, recordForm} from "./record-form.js";

export {leave} from "../form.js";

// Each kind: what it manages, where it listens and its usual categories (AppInput's defaults).
const range = (from, to, skip) => categories().filter(n => n >= from && n <= to && n !== skip);
const KINDS = {
  sonarr: {what: "TV series", port: 8989, family: 5000, cats: [5000, 5010, 5020, 5030, 5040, 5045, 5050, 5090], reject: true},
  radarr: {what: "Films", port: 7878, family: 2000, cats: range(2000, 2090), reject: true},
  lidarr: {what: "Music", port: 8686, family: 3000, cats: [3000, 3010, 3030, 3040, 3050, 3060], reject: true},
  whisparr: {what: "Adult films", port: 6969, family: 6000, cats: range(6000, 6090, 6060), reject: true},
  readarr: {what: "Books", port: 8787, family: 7000, cats: [3030, ...range(7000, 7060)], reject: true},
  mylar: {what: "Comics", port: 8090, family: 7000, cats: [7030]},
  lazylibrarian: {what: "Books and audiobooks", port: 5299, family: 7000, cats: [3030, ...range(7000, 7060)]},
};

export async function render({el, params: [what, arg, more], signal}) {
  const editing = what === "edit";
  title(editing ? "Edit app" : "Add app");
  if (!editing && arg === undefined) return choose(el, signal);
  const [apps, tags] = await pending(el, Promise.all([api("apps", {signal}), readTags(signal)]), skeleton);
  const app = editing ? apps.find(a => String(a.id) === arg) : null;
  if (more !== undefined || (editing ? !app : !KINDS[arg])) {
    missing(el, editing ? `No app has the id ${arg}; it may have been deleted.` : `dredgr syncs ${kindList("and")} only.`,
      editing ? "#/apps" : "#/apps/add", editing ? "Go to Apps" : "Choose the app");
    return;
  }
  form(el, signal, apps, tags, app, app ? app.kind : arg);
}

async function choose(el, signal) {
  const apps = await pending(el, api("apps", {signal}), skeleton);
  fill(el, h("div", {class: "add-form"},
    h("a", {class: "back-link always", href: "#/apps"}, h("span", null, "All apps")),
    h("div", {class: "add-head"}, h("h2", {id: "app-kinds"}, "Which app?"),
      h("p", {class: "muted"}, "dredgr writes its indexers into the app and keeps them in step.")),
    h("ul", {class: "kind-list", "aria-labelledby": "app-kinds"}, Object.entries(KINDS).map(([k, d]) => {
      const n = apps.filter(a => a.kind === k).length;
      return h("li", null, h("a", {class: "kind-choice", href: `#/apps/add/${k}`},
        h("span", null, h("strong", null, KIND[k]), h("span", {class: "muted"}, ` · ${d.what}`)),
        n ? h("span", {class: "tag used"}, n === 1 ? "Added" : `${n} added`) : null));
    }))));
  if (matchMedia("(hover: hover) and (pointer: fine)").matches) el.querySelector(".kind-choice")?.focus();
}

function catPicker(id, legend, hint, held, family) {
  const nums = [...new Set([...categories(), ...held])].sort((a, b) => a - b);
  const top = n => n - n % 1000;
  const boxes = [];
  const box = n => {
    const b = h("input", {type: "checkbox", class: "pick", id: `${id}-${n}`, value: n, checked: held.includes(n)});
    boxes.push(b);
    const name = categoryName(n);
    return h("label", {class: "check", for: b.id, title: String(n)}, b, h("span", null, name));
  };
  const group = (t, list, cls) => h("fieldset", {class: `field multi ${cls}`}, h("legend", {class: "label"}, categoryName(t)),
    h("div", {class: "multi-options"}, list.map(box)));
  const tops = [...new Set(nums.map(top))].filter(t => t !== family);
  const err = h("p", {class: "field-error", id: `${id}-error`});
  const ticked = h("span", {class: "muted"});
  const others = h("details", {class: "opt-more", open: held.some(n => top(n) !== family) || null},
    h("summary", null, h("span", {class: "opt-more-title"}, "Other categories"), h("span", {class: "muted"}, ` ${tops.map(categoryName).join(", ")}`), ticked),
    h("div", {class: "opt-more-body"}, tops.map(t => group(t, nums.filter(n => top(n) === t), "cat-group"))));
  const fs = h("fieldset", {class: "field multi", id, "aria-describedby": `${id}-hint ${id}-error`},
    h("legend", {class: "label"}, legend), h("p", {class: "field-hint muted", id: `${id}-hint`}, hint),
    h("div", {class: "multi-options"}, nums.filter(n => top(n) === family).map(box)), others, err);
  const count = () => {
    const n = boxes.filter(b => b.checked && top(Number(b.value)) !== family).length;
    fill(ticked, n ? ` · ${n} ticked` : "");
  };
  count();
  fs.addEventListener("change", count);
  return {box: fs, fld: {err, control: boxes[0]}, ids: () => boxes.filter(b => b.checked).map(b => Number(b.value))};
}

// The app as PUT /apps/{id} takes it, the API key left out (kept); lists ascending to compare.
const up = l => l && l.toSorted((a, b) => a - b);
const inputOf = a => ({name: a.name, kind: a.kind, baseUrl: a.baseUrl, dredgrUrl: a.dredgrUrl, syncLevel: a.syncLevel,
  syncCategories: up(a.syncCategories), animeSyncCategories: up(a.animeSyncCategories),
  animeStandardFormatSearch: a.animeStandardFormatSearch, rejectBlocklistedTorrentHashes: a.rejectBlocklistedTorrentHashes, tags: up(a.tags)});

const BARE = {user: "Leave the user name out of the address.", query: "Leave the part from ? or # out.", hash: "Leave the part from ? or # out."};

function form(el, signal, apps, tags, a, kind) {
  const k = KINDS[kind];
  const app = KIND[kind];
  const [name, named] = nameField("app", "app", apps, a, app, true);
  const url = field("app-url", "App address", input("app-url", {type: "url", inputmode: "url", class: "input mono", required: true,
    value: a ? a.baseUrl : `http://localhost:${k.port}`}), `Where dredgr reaches ${app}, its URL base included.`);
  const s = secretInput("app-key", "API key", a ? {placeholder: "Saved: type to replace it"} : {required: true});
  const key = field("app-key", a ? ["API key ", h("span", {class: "tag secret-state"}, "Set")] : "API key", s.control,
    `In ${app}: Settings, General, Security.${a ? " Leave it empty to keep the saved one." : ""}`, s.row);
  const theirs = [...new Set(apps.map(x => x.dredgrUrl))];
  const back = field("app-dredgr", optional("dredgr address"), input("app-dredgr", {type: "url", inputmode: "url", class: "input mono",
    value: a ? a.dredgrUrl : theirs.length === 1 ? theirs[0] : "", placeholder: "http://localhost:9696"}),
  `How ${app} reaches dredgr: its indexers search there. In another container or on another machine, ${app} needs dredgr's address as it sees it, not localhost.${!a && theirs.length === 1 ? " Filled in as your other apps have it." : ""} Leave it empty for http://localhost and dredgr's port.`);
  const level = a ? a.syncLevel : "fullSync";
  const levels = h("fieldset", {class: "field multi"}, h("legend", {class: "label"}, "Sync"),
    Object.entries(LEVEL).map(([v, label]) => choice({type: "radio", name: "app-level", id: `app-level-${v}`, value: v, checked: v === level}, label, LEVEL_MEANS[v])));
  const tagPart = tags ? tagPicker("app", tags, a ? a.tags : [], `With tags, ${app} gets only the indexers sharing one; without, every indexer.`) : null;
  const cats = catPicker("app-cats", "Categories", `${app} gets the indexers that have one of these${a ? "" : `; ${app}'s usual ones are ticked`}.`,
    a ? a.syncCategories : k.cats, k.family);
  const sonarr = kind === "sonarr";
  const anime = sonarr ? catPicker("app-anime", optional("Anime categories"), "Searched for anime series, as Sonarr's own setting.",
    a ? a.animeSyncCategories : [5070], 5000) : null;
  const check = (id, label, on, hint) => choice({type: "checkbox", id, checked: on}, label, hint);
  const standard = sonarr ? check("app-standard", "Search anime by standard numbering too", a ? a.animeStandardFormatSearch : true,
    "Sonarr then searches anime by season and episode as well as by absolute episode number.") : null;
  const animeNow = () => [anime.ids().map(categoryName).join(", ") || "No categories", standard.querySelector("input").checked ? "standard numbering too" : ""].filter(Boolean).join(" · ");
  const animeSum = sonarr ? h("span", {class: "muted"}) : null;
  const animeBox = sonarr ? h("details", {class: "opt-more", open: !same(a ? up(a.animeSyncCategories) : [5070], [5070]) || a?.animeStandardFormatSearch === false || null},
    h("summary", null, h("span", {class: "opt-more-title"}, "Anime"), animeSum), h("div", {class: "opt-more-body"}, anime.box, standard)) : null;
  if (sonarr) {
    const sum = () => fill(animeSum, ` ${animeNow()}`);
    sum();
    animeBox.addEventListener("change", sum);
  }
  const reject = !k.reject ? null : check("app-reject", "Reject blocklisted torrents when grabbing", a ? a.rejectBlocklistedTorrentHashes : false,
    `${app} checks a grabbed torrent's hash against its blocklist before sending it on; for some sites only this catches a release it blocklisted.`);
  const disabled = () => levels.querySelector("#app-level-disabled:checked") !== null;
  const catsCheck = () => cats.ids().length || anime?.ids().length ? null : `Tick a category: without one ${app} gets no indexer.`;
  const f = recordForm(el, signal, {
    p: "app", noun: "app", path: "apps", record: a, list: "#/apps", back: ["#/apps/add", "Choose another"], head: app,
    facts: `${a && a.name.trim().toLowerCase() !== app.toLowerCase() ? `${app} · ` : ""}${k.what}`,
    fields: [name.box, url.box, key.box, back.box, levels,
      h("section", {class: "add-settings", "aria-labelledby": "app-which"}, h("h3", {id: "app-which"}, "Indexers"),
        h("p", {class: "muted"}, `Which of dredgr's indexers ${app} gets, and how.`),
        tagPart?.box, cats.box, animeBox, reject)],
    checks: [[name, named],
      [url, () => addressProblem(url.control.value.trim(), `Enter ${app}'s address.`, BARE)],
      [key, () => a || s.control.value.trim() ? null : `dredgr needs ${app}'s API key to write into it.`],
      [back, () => addressProblem(back.control.value.trim(), null, BARE)]],
    atSave: [[cats.fld, catsCheck]],
    tags: tagPart, inputOf, focus: a ? name : s,
    // Save is the test (the API tests saved apps only), unless its sync is off.
    tests: () => !disabled(), idle: () => disabled() ? "" : `Save tests ${app} first.`,
    testing: `dredgr is testing ${app} at its address.`, failedHead: `Not saved: ${app}'s test failed`,
    failedNote: "Without the test, its syncs will show whether dredgr reaches it.",
    saved: x => x.syncLevel === "disabled" ? "" : `dredgr is writing its indexers into ${app} now.`,
    body: () => {
      const v = {
        name: name.control.value.trim(), kind, baseUrl: url.control.value.trim(), dredgrUrl: back.control.value.trim() || null,
        syncLevel: f.querySelector("[name=app-level]:checked").value, syncCategories: cats.ids(),
        animeSyncCategories: anime ? anime.ids() : null,
        animeStandardFormatSearch: standard ? standard.querySelector("input").checked : null,
        rejectBlocklistedTorrentHashes: reject ? reject.querySelector("input").checked : !!a?.rejectBlocklistedTorrentHashes,
      };
      if (s.control.value.trim()) v.apiKey = s.control.value.trim();
      return v;
    },
  });
  f.addEventListener("change", e => { if (e.target.closest("#app-cats, #app-anime") && cats.fld.control.getAttribute("aria-invalid") === "true") say(cats.fld, catsCheck()); });
}
