// Where an indexer goes (G-1, D-451): GET /sync/targets (by indexer id, the apps a sync gives an
// entry that searches) with the apps' names, for the indexer's detail and its edit form. Loaded
// when one of them first shows; read again when older than the caller's data, or than a minute.

import {api} from "./api.js";
import {h} from "./dom.js";

let got = null, at = 0, asking = null;
const muted = t => h("span", {class: "muted"}, t);

/** Where `ix` goes as dredgr has it now, as a fact's value; `since`: when the caller read its
 * data; `redo()` when a newer answer is there. */
export function sendsTo(ix, since, redo) {
  if (!at || at < since || Date.now() - at > 60_000) {
    asking ||= Promise.all([api("sync/targets"), api("apps")])
      .then(([t, a]) => { got = {t, apps: new Map(a.filter(x => x.syncLevel !== "disabled").map(x => [x.id, x.name]))}; }, () => { got = null; })
      .finally(() => { at = Date.now(); asking = null; });
    asking.then(redo);
  }
  if (!at) return muted("…");
  if (!got) return muted("Not known now");
  const ids = got.t[ix.id];
  return !ix.enable ? muted("No app while it is disabled")
    : !got.apps.size ? muted("No app: none syncs")
    : !ids ? muted("Not known until its site's caps are read")
    : !ids.length ? muted("No app: the apps' tags or sync categories leave it out")
    : ids.map((a, i) => [i ? ", " : "", h("a", {href: `#/apps/${a}`, dir: "auto"}, got.apps.get(a) ?? `App ${a}`)]);
}
