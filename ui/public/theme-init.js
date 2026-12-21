try {
  var pref = window.localStorage.getItem("aethermaps.theme");
  if (pref === "light" || pref === "dark") {
    document.documentElement.setAttribute("data-theme", pref);
    document.documentElement.style.colorScheme = pref;
  }
} catch {
  // Ignore storage access errors (private browsing, sandboxed contexts).
}
