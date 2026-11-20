// Apps (GUI.md screen 5; G5a to G5c, U-22 to U-24): routes to the list and an app's detail with the
// sync profiles (apps-list.js; #/apps/{id}, #/apps/profiles/{id|new}) or the app form (app-form.js;
// #/apps/add[/{kind}], #/apps/edit/{id}), each loaded with its route. Styles: apps.css.

import {h} from "../dom.js";

export const title = "Apps";
export const KIND = {sonarr: "Sonarr", radarr: "Radarr", lidarr: "Lidarr", whisparr: "Whisparr"};
export const LEVEL = {fullSync: "Full sync", addOnly: "Add and remove", disabled: "Off"};
export const LEVEL_MEANS = {
  fullSync: "dredgr adds and removes the app's indexers and keeps their settings as dredgr has them.",
  addOnly: "dredgr adds and removes the app's indexers; their settings are left as the app has them.",
  disabled: "dredgr writes nothing into the app.",
};
export const SEARCHES = [["enableRss", "RSS"], ["enableAutomaticSearch", "Automatic search"], ["enableInteractiveSearch", "Interactive search"]];

let sheet = null;
export const styled = () => sheet ||= new Promise(done => document.head.append(h("link", {rel: "stylesheet",
  href: new URL("../apps.css", import.meta.url).href, onload: done, onerror: done})));

const list = () => import("./apps-list.js");
let shown = null; // the module on show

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
