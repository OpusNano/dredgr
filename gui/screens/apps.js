import {stylesheet} from "../dom.js";

export const title = "Apps";
export const KIND = {sonarr: "Sonarr", radarr: "Radarr", lidarr: "Lidarr", whisparr: "Whisparr", readarr: "Readarr", mylar: "Mylar", lazylibrarian: "LazyLibrarian"};
export const kindList = word => { const n = Object.values(KIND); return `${n.slice(0, -1).join(", ")} ${word} ${n.at(-1)}`; };
export const LEVEL = {fullSync: "Full sync", addOnly: "Add and remove", disabled: "Off"};
export const LEVEL_MEANS = {
  fullSync: "dredgr adds and removes the app's indexers and keeps their settings as dredgr has them.",
  addOnly: "dredgr adds and removes the app's indexers; their settings are left as the app has them.",
  disabled: "dredgr writes nothing into the app.",
};
export const SEARCHES = [["enableRss", "RSS"], ["enableAutomaticSearch", "Automatic search"], ["enableInteractiveSearch", "Interactive search"]];

export const styled = () => stylesheet(new URL("../apps.css", import.meta.url).href);

const list = () => import("./apps-list.js");
let shown = null;

const isForm = params => params[0] === "add" || params[0] === "edit";

export async function render(ctx) {
  shown = null;
  const [m] = await Promise.all([isForm(ctx.params) ? import("./app-form.js") : list(), styled()]);
  shown = m;
  return m.render(ctx);
}

export const update = ctx => !isForm(ctx.params) && shown?.update?.(ctx) || false;
export const commands = () => shown?.commands?.() ?? [];
export const leave = () => shown?.leave?.() ?? null;
export const findable = signal => list().then(m => m.findable(signal));
