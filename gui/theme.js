// A classic script in <head>, so it runs before the first paint: a pinned light or dark theme never
// flashes the system's.
try {
  const t = localStorage.getItem("dredgr.theme");
  if (t === "light" || t === "dark") document.documentElement.dataset.theme = t;
} catch (e) { /* storage refused: the system's theme */ }

{
  const route = location.hash.replace(/^#\/?/, "").split(/[/?]/)[0];
  const mod = {"": "indexers", indexers: "indexers", import: "import", add: "add", edit: "edit", apps: "apps", system: "system", search: "search", history: "history", stats: "stats",
    proxies: "proxies", tags: "tags", settings: "settings", logs: "logs"}[route];
  const files = mod ? [`screens/${mod}.js`] : [];
  const form = mod === "edit" || mod === "add" && /^#\/?add\/./.test(location.hash);
  if (mod === "add") files.push(...form ? ["screens/indexer-form.js"] : ["screens/picker.js", "picker.css"]);
  if (mod === "edit") files.push("screens/indexer-form.js", "screens/add.js");
  if (form) files.push("form.js", "screens/options.js", "input.js");
  if (mod === "add" || mod === "edit") files.push("levels.js");
  if (mod === "indexers" || mod === "import" || mod === "apps") files.push("toast.js", mod === "indexers" ? "screens/detail.js" : []);
  if (mod === "apps") files.push("categories.js", "apps.css");
  if (mod === "import") files.push("import.css");
  if (mod === "system" || mod === "logs") files.push("system.css");
  if (mod === "search") files.push("search.css");
  if (mod === "history") files.push("history.css", "categories.js");
  if (mod === "stats") files.push("history.css");
  if (mod === "proxies" || mod === "tags") files.push("proxies.css", "toast.js", "screens/listing.js", "screens/detail.js", mod === "tags" ? "form.js" : []);
  if (mod === "proxies" && /^#\/?proxies\/(add|edit)/.test(location.hash)) files.push("screens/proxy-form.js", "form.js", "input.js");
  if (mod === "settings") {
    const t = (/^#\/?settings\/([\w-]+)/.exec(location.hash) || [])[1];
    files.push("settings.css", t === "webhooks" ? /\/(add|edit)/.test(location.hash) ? [] : "screens/webhooks.js" : ["screens/settings-form.js", "form.js",
      t === "definitions" || t === "backup" ? `screens/${t}.js` : t === "sign-in" ? "screens/settings-auth.js" : "screens/settings-general.js"]);
  }
  if (mod === "apps") files.push(/^#\/?apps\/(add|edit)/.test(location.hash) ? ["screens/app-form.js", "form.js", "input.js"] : ["screens/apps-list.js", "screens/listing.js", "screens/detail.js"]);
  for (const f of files.flat(2)) {
    const l = document.createElement("link");
    l.rel = f.endsWith(".css") ? "preload" : "modulepreload";
    if (f.endsWith(".css")) l.as = "style";
    l.href = new URL(f, document.currentScript.src).href;
    document.head.append(l);
  }
}

/** GET /auth asked here, as the page starts (with the kept key, as auth.js sends it): main.js reads
 * this answer instead of asking once every module has loaded, a round trip later. */
try {
  const key = (localStorage.getItem("dredgr.apiKey") || "").trim();
  window.dredgrAuth = fetch(new URL("dredgr/v1/auth", document.baseURI),
    {headers: {Accept: "application/json", ...(key ? {"X-Api-Key": key} : {})}, cache: "no-store"});
} catch (e) { /* storage refused: main.js asks itself */ }
