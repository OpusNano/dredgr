// The options every kind of indexer shares (docs/GUI.md G4c, U-19), as one part of a form: the Add
// forms build it empty, the edit form (G4d) filled from the indexer. Loaded by the forms only (the
// picker does not need it), beside their reads.
//
// Shown: priority, tags (chosen, or made on the spot: made by POST /tags when the form is saved),
// the sync profile (when there is a choice), then under "More options" the query and grab limits
// with their window, the request timeout, redirect (Generic Torznab only: Newznab always redirects,
// a definition's or native's grabs always go through dredgr: `supportsRedirect`), the torrent
// options (not for Newznab) and the VIP expiry. Each is checked in place against IndexerInput's
// range; `body()` gives only what differs from dredgr's default (a new indexer: what is left out
// takes it), `body(true)` every value (PUT replaces the whole indexer).

import {api} from "../api.js";
import {h, fill, count} from "../dom.js";
import {has} from "../openapi.js";
import {field, say, input, optional, wholeProblem, whole} from "../form.js";

const MAX = 2147483647;
const LABEL = /^[a-z0-9-]+$/;
const DEFAULTS = {priority: 25, tags: [], syncProfileId: 1, requestTimeoutSeconds: null, queryLimit: null, grabLimit: null,
  limitsUnit: "day", redirect: false, vipExpiration: null,
  torrent: {minimumSeeders: null, seedRatio: null, seedTimeMinutes: null, packSeedTimeMinutes: null, preferMagnetUrl: false}};

/** The words for a sync profile's searches and seeders, as its select's hint says them. */
function profileWords(p, usenet) {
  const on = [p.enableRss && "RSS", p.enableAutomaticSearch && "automatic search", p.enableInteractiveSearch && "interactive search"]
    .filter(Boolean);
  const what = on.length ? `Serves the apps' ${on.length > 1 ? on.slice(0, -1).join(", ") + " and " + on.at(-1) : on[0]}` : "Serves none of the apps' searches";
  return usenet ? `${what}.` : `${what}; a release needs ${count(p.minimumSeeders)} ${p.minimumSeeders === 1 ? "seeder" : "seeders"} unless set below.`;
}

const check = (id, label, attrs) => {
  const box = h("input", {type: "checkbox", id, class: "pick", "aria-describedby": `${id}-hint`, ...attrs});
  return {box, el: h("div", {class: "check-field"}, h("label", {class: "check", for: id}, box, h("span", null, label)))};
};

/**
 * The options' part of a form for an indexer of `kind`. `tags` and `profiles` are /tags and
 * /syncprofiles (null when not read: that choice is not offered); `ix` the indexer to edit, or none
 * for a new one. Returns {box, checks, prepare, body}: `checks` as the form's ([field, why]), `prepare()`
 * makes the new tags (before the save; throws the API's error), `body(all)` the options to send.
 */
export function options({kind, tags, profiles, ix = null}) {
  const usenet = kind === "newznab";
  const now = ix ? {...ix, torrent: ix.torrent || DEFAULTS.torrent} : DEFAULTS;
  const checks = [];
  const number = (id, label, value, hint, min, max, short = true) => {
    const fld = field(id, label, input(id, {inputmode: "numeric", class: short ? "input short" : "input", value: value ?? ""}), hint);
    checks.push([fld, () => wholeProblem(fld.control.value, min, max)]);
    return fld;
  };

  // Priority: always a value (25 unless changed).
  const prio = number("opt-priority", "Priority", now.priority, "1 to 50; of equal releases the apps prefer the lower number. Usually 25.", 1, 50);
  checks.find(c => c[0] === prio)[1] = () => prio.control.value.trim() ? wholeProblem(prio.control.value, 1, 50) : "Enter a priority from 1 to 50.";

  // Tags: one box per tag; a new one typed is added to the list ticked, made when the form is saved.
  const picks = []; // {id (null: to make), label, box}
  const list = h("div", {class: "tag-picks"});
  const pick = (id, label, on) => {
    const box = h("input", {type: "checkbox", class: "pick", id: `opt-tag-${picks.length}`, checked: on});
    list.append(h("label", {class: "tag-pick", for: box.id}, box, h("span", null, label)));
    picks.push({id, label, box});
    return box;
  };
  // The tag typed in the field: ticked in the list (added to it when new). False when it is no tag.
  let tagNew = null;
  const tagProblem = () => {
    const v = tagNew.control.value.trim();
    if (!v || LABEL.test(v.toLowerCase())) return null;
    const dashed = v.toLowerCase().replace(/\s+/g, "-");
    return LABEL.test(dashed) ? `A tag has no spaces: ${dashed}, for one.` : "A tag takes letters, digits and “-” only.";
  };
  const take = () => {
    const label = tagNew.control.value.trim().toLowerCase();
    if (!label || tagProblem()) return false;
    const have = picks.find(p => p.label === label);
    (have ? have.box : pick(null, label, true)).checked = true;
    tagNew.control.value = "";
    return true;
  };
  let tagBox = null;
  if (tags) {
    const held = new Set(now.tags);
    for (const t of tags) pick(t.id, t.label, held.has(t.id));
    let adder = null;
    if (has("POST /tags")) {
      tagNew = field("opt-tag-new", "New tag", input("opt-tag-new", {maxlength: 64, "aria-label": "New tag", placeholder: "New tag"}), null);
      const button = h("button", {type: "button", class: "btn"}, "Add");
      const add = () => {
        say(tagNew, tagProblem());
        take();
        tagNew.control.focus();
      };
      button.addEventListener("click", add);
      tagNew.control.addEventListener("keydown", e => {
        if (e.key !== "Enter") return;
        e.preventDefault(); // not the form's submit
        add();
      });
      adder = h("div", {class: "input-row tag-new"}, tagNew.control, button);
      checks.push([tagNew, tagProblem]);
    }
    tagBox = h("fieldset", {class: "field multi", "aria-describedby": "opt-tags-hint"},
      h("legend", {class: "label"}, optional("Tags")),
      h("p", {class: "field-hint muted", id: "opt-tags-hint"},
        "Apps with tags use only the indexers sharing one. A proxy serves the indexers sharing its tag."),
      tags.length ? null : h("p", {class: "muted"}, "No tags yet."), list, adder, tagNew?.err);
  }

  // The sync profile, when there is a choice (one profile: every indexer has it).
  const profileOf = id => profiles?.find(p => p.id === id) || profiles?.find(p => p.id === 1);
  let profile = null;
  if (profiles && profiles.length > 1) {
    const sel = h("select", {id: "opt-profile", class: "input select"},
      profiles.map(p => h("option", {value: p.id, selected: p.id === now.syncProfileId}, p.name)));
    profile = field("opt-profile", "Sync profile", sel, profileWords(profileOf(now.syncProfileId) || profiles[0], usenet));
    sel.addEventListener("change", () => {
      fill(profile.box.querySelector(".field-hint"), profileWords(profileOf(Number(sel.value)), usenet));
      if (seeders) fill(seeders.box.querySelector(".field-hint"), seederWords());
    });
  }
  const profileNow = () => profileOf(profile ? Number(profile.control.value) : now.syncProfileId);

  // More options. Inside a group the labels go without "(optional)": the group's hint says what
  // empty means, and a label on two lines would put its field out of line with its neighbours'.
  const query = number("opt-query", "Queries at most", now.queryLimit, null, 1, MAX);
  const grab = number("opt-grab", "Grabs at most", now.grabLimit, null, 1, MAX);
  const unit = h("select", {id: "opt-unit", class: "input select short", "aria-describedby": "opt-limits-hint"},
    h("option", {value: "day", selected: now.limitsUnit !== "hour"}, "Day"), h("option", {value: "hour", selected: now.limitsUnit === "hour"}, "Hour"));
  const limits = h("fieldset", {class: "field multi opt-group", "aria-describedby": "opt-limits-hint"},
    h("legend", {class: "label"}, "Limits"),
    h("p", {class: "field-hint muted", id: "opt-limits-hint"},
      "Past a limit dredgr tells the apps to wait, without asking the site, until the window frees up. Empty: no limit."),
    h("div", {class: "opt-grid"}, query.box, grab.box,
      h("div", {class: "field"}, h("label", {class: "label", for: "opt-unit"}, "Counted over the last"), unit)));

  const timeout = number("opt-timeout", optional("Request timeout, seconds"), now.requestTimeoutSeconds,
    "A fixed limit on each request to the site, 1 to 86,400. Empty: dredgr learns it from the site's answers.", 1, 86400);

  const redirect = kind === "torznab" ? check("opt-redirect", "Send grabs straight to the site", {checked: now.redirect}) : null;
  redirect?.el.append(h("p", {class: "field-hint muted", id: "opt-redirect-hint"},
    "The app fetches the file from the site's own link instead of through dredgr."));

  let seeders = null, ratio = null, seedTime = null, packTime = null, magnet = null, seeding = null;
  const seederWords = () => {
    const p = profileNow();
    const n = p ? ` (${count(p.minimumSeeders)})` : "";
    return `The apps leave releases with fewer seeders. Empty: the sync profile's${n}.`;
  };
  if (!usenet) {
    const t = now.torrent;
    seeders = number("opt-seeders", optional("Minimum seeders"), t.minimumSeeders, seederWords(), 0, MAX);
    ratio = field("opt-ratio", "Ratio", input("opt-ratio", {inputmode: "decimal", class: "input short", value: t.seedRatio ?? ""}), null);
    checks.push([ratio, () => {
      const v = ratio.control.value.trim();
      if (!v || /^(\d+\.?\d*|\.\d+)$/.test(v) && Number(v) > 0) return null;
      return /^\d*,\d+$/.test(v) ? `Use a dot: ${v.replace(",", ".")}.` : "Enter a ratio above 0, such as 1 or 1.5.";
    }]);
    seedTime = number("opt-seedtime", "Time, minutes", t.seedTimeMinutes, null, 1, MAX);
    packTime = number("opt-packtime", "Season packs, minutes", t.packSeedTimeMinutes, null, 1, MAX);
    magnet = check("opt-magnet", "Prefer magnet links", {checked: t.preferMagnetUrl});
    magnet.el.append(h("p", {class: "field-hint muted", id: "opt-magnet-hint"}, "A release's link is its magnet link when it has one."));
    seeding = h("fieldset", {class: "field multi opt-group", "aria-describedby": "opt-seeding-hint"},
      h("legend", {class: "label"}, "Seeding"),
      h("p", {class: "field-hint muted", id: "opt-seeding-hint"},
        "Told to the apps, which pass the ratio and times on to the download client (empty: the client's own)."),
      h("div", {class: "opt-grid"}, ratio.box, seedTime.box, packTime.box));
  }

  const vip = field("opt-vip", optional("VIP expires"), input("opt-vip", {type: "date", class: "input short", value: now.vipExpiration || ""}),
    "When your VIP status at the site ends; dredgr's health warns 7 days before.");
  checks.push([vip, () => vip.control.validity.badInput ? "Enter a whole date." : null]);

  const more = h("details", {class: "opt-more"},
    h("summary", null, h("span", {class: "opt-more-title"}, "More options"),
      h("span", {class: "muted"}, " ", ["Limits", "timeout", redirect && "grabs", !usenet && "seeders, seeding, magnet links", "VIP"]
        .filter(Boolean).join(", "))),
    h("div", {class: "opt-more-body"}, limits, timeout.box, redirect?.el, seeders?.box, seeding, magnet?.el, vip.box));

  const box = h("section", {class: "add-settings add-options", "aria-labelledby": "opt-title"},
    h("h3", {id: "opt-title"}, "Options"), prio.box, tagBox, profile?.box, more);

  const values = () => {
    const pq = whole(query.control.value), pg = whole(grab.control.value);
    const out = {
      priority: whole(prio.control.value),
      // Ascending, as dredgr holds them; not read (no /tags): the indexer's own, unchanged.
      tags: tags ? picks.filter(p => p.box.checked && p.id !== null).map(p => p.id).sort((a, b) => a - b) : [...now.tags],
      syncProfileId: profile ? Number(profile.control.value) : now.syncProfileId,
      requestTimeoutSeconds: whole(timeout.control.value),
      queryLimit: pq, grabLimit: pg, limitsUnit: unit.value,
      redirect: redirect ? redirect.box.checked : now.redirect,
      vipExpiration: vip.control.value || null,
    };
    out.torrent = usenet ? null : {
      minimumSeeders: whole(seeders.control.value),
      seedRatio: ratio.control.value.trim() ? Number(ratio.control.value.trim()) : null,
      seedTimeMinutes: whole(seedTime.control.value), packSeedTimeMinutes: whole(packTime.control.value),
      preferMagnetUrl: magnet.box.checked,
    };
    return out;
  };
  // A value set under "More options" opens it (an indexer being edited shows what it has).
  const v0 = values();
  if (v0.queryLimit !== null || v0.grabLimit !== null || v0.requestTimeoutSeconds !== null || v0.vipExpiration || v0.redirect && redirect
    || v0.torrent && Object.entries(v0.torrent).some(([k, x]) => x !== DEFAULTS.torrent[k])) more.open = true;

  return {
    box, checks,
    /** Makes the tags typed but not yet made (and the one still in the field). */
    async prepare() {
      if (tagNew) take();
      for (const p of picks.filter(x => x.id === null && x.box.checked)) {
        try {
          p.id = (await api("tags", {method: "POST", body: {label: p.label}})).id;
        } catch (e) {
          e.tag = p.label;
          throw e;
        }
      }
    },
    /** The options to send: every one (`all`), or only those that differ from dredgr's default. */
    body(all = false) {
      const v = values();
      if (all) return v;
      const out = {};
      if (v.priority !== DEFAULTS.priority) out.priority = v.priority;
      if (v.tags.length) out.tags = v.tags;
      if (profile && v.syncProfileId !== DEFAULTS.syncProfileId) out.syncProfileId = v.syncProfileId;
      if (v.requestTimeoutSeconds !== null) out.requestTimeoutSeconds = v.requestTimeoutSeconds;
      if (v.queryLimit !== null) out.queryLimit = v.queryLimit;
      if (v.grabLimit !== null) out.grabLimit = v.grabLimit;
      if ((v.queryLimit !== null || v.grabLimit !== null) && v.limitsUnit !== DEFAULTS.limitsUnit) out.limitsUnit = v.limitsUnit;
      if (redirect && v.redirect) out.redirect = true;
      if (v.vipExpiration) out.vipExpiration = v.vipExpiration;
      if (v.torrent) {
        const t = Object.fromEntries(Object.entries(v.torrent).filter(([k, x]) => x !== DEFAULTS.torrent[k]));
        if (Object.keys(t).length) out.torrent = t;
      }
      return out;
    },
  };
}
