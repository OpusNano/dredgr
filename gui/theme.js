// Runs before the first paint (a classic script in <head>): applies the theme setting, so a pinned
// light or dark never flashes the system's. "system" (or nothing) leaves prefers-color-scheme in
// charge (tokens.css). The setting itself is changed by the shell (main.js).
try {
  const t = localStorage.getItem("dredgr.theme");
  if (t === "light" || t === "dark") document.documentElement.dataset.theme = t;
} catch (e) { /* storage refused: the system's theme */ }

// The screen the URL names, fetched beside main.js and its imports instead of after them (139 to
// 154 ms to data on screen instead of 186 to 230, U-9). Only that one: a static preload of
// Indexers cost every other page 20 KB of its first-load budget (U-13). The routes with their
// own module, as main.js's SCREENS ("" is the home screen, Indexers); with it the modules they
// import (levels.js, form.js and the rest: found by them only after they arrive, a round trip later).
{
  const route = location.hash.replace(/^#\/?/, "").split(/[/?]/)[0];
  const mod = {"": "indexers", indexers: "indexers", import: "import", add: "add", edit: "edit", apps: "apps", system: "system", search: "search", history: "history", stats: "stats",
    proxies: "proxies", tags: "tags", settings: "settings", logs: "logs"}[route];
  const files = mod ? [`screens/${mod}.js`] : [];
  // Add's picker (#/add alone) and its forms (#/add/{kind}...) are modules of their own (U-20); the
  // edit screen is the forms' too. A form imports the shared form parts and the options (G4c, U-19).
  const form = mod === "edit" || mod === "add" && /^#\/?add\/./.test(location.hash);
  if (mod === "add") files.push(...form ? ["screens/indexer-form.js"] : ["screens/picker.js", "picker.css"]);
  if (mod === "edit") files.push("screens/indexer-form.js", "screens/add.js");
  if (form) files.push("form.js", "screens/options.js", "input.js");
  if (mod === "add" || mod === "edit") files.push("levels.js");
  if (mod === "indexers") files.push("input.js");
  // The notes: Indexers and Import show them from the start; a form reads them once used (U-20).
  if (mod === "indexers" || mod === "import" || mod === "apps") files.push("toast.js");
  if (mod === "apps") files.push("categories.js", "apps.css");
  if (mod === "import") files.push("import.css");
  if (mod === "system" || mod === "logs") files.push("system.css");
  if (mod === "search") files.push("search.css");
  if (mod === "history") files.push("history.css", "categories.js");
  if (mod === "stats") files.push("history.css");
  // Proxies and Tags (U-38) share their CSS and list parts; the proxy form its parts.
  if (mod === "proxies" || mod === "tags") files.push("proxies.css", "toast.js", "screens/listing.js", mod === "tags" ? "form.js" : []);
  if (mod === "proxies" && /^#\/?proxies\/(add|edit)/.test(location.hash)) files.push("screens/proxy-form.js", "form.js", "input.js");
  // Settings (U-39): the tab's module, its form parts.
  if (mod === "settings") {
    const t = (/^#\/?settings\/(\w+)\/?(\w*)/.exec(location.hash) || [])[1];
    files.push("settings.css", t === "webhooks" ? /\/(add|edit)/.test(location.hash) ? [] : "screens/webhooks.js" : ["screens/settings-form.js", "form.js",
      t === "definitions" || t === "backup" ? `screens/${t}.js` : "screens/settings-general.js"]);
  }
  // The app form (#/apps/add..., #/apps/edit/...; G5b) and the parts it imports.
  if (mod === "apps") files.push(/^#\/?apps\/(add|edit)/.test(location.hash) ? ["screens/app-form.js", "form.js", "input.js"] : "screens/apps-list.js");
  for (const f of files.flat(2)) {
    const l = document.createElement("link");
    l.rel = f.endsWith(".css") ? "preload" : "modulepreload";
    if (f.endsWith(".css")) l.as = "style";
    l.href = new URL(f, document.currentScript.src).href; // beside this script (D-345)
    document.head.append(l);
  }
}
