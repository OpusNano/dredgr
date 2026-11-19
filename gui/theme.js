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
// own module, as main.js's SCREENS ("" is the home screen, Indexers).
{
  const route = location.hash.replace(/^#\/?/, "").split(/[/?]/)[0];
  const mod = {"": "indexers", indexers: "indexers", import: "import", system: "system"}[route];
  if (mod) {
    const l = document.createElement("link");
    l.rel = "modulepreload";
    l.href = `screens/${mod}.js`;
    document.head.append(l);
  }
}
