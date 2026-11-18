// Runs before the first paint (a classic script in <head>): applies the theme setting, so a pinned
// light or dark never flashes the system's. "system" (or nothing) leaves prefers-color-scheme in
// charge (tokens.css). The setting itself is changed by the shell (main.js).
try {
  const t = localStorage.getItem("dredgr.theme");
  if (t === "light" || t === "dark") document.documentElement.dataset.theme = t;
} catch (e) { /* storage refused: the system's theme */ }
