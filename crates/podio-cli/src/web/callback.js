"use strict";
// The session cookie is SameSite=Strict, so it isn't sent on GitHub's redirect here. Going on to the
// page from this origin sends it.
(() => {
  let base = "";
  try {
    sessionStorage.setItem("podio.github", location.search);
    base = sessionStorage.getItem("podio.github.base") || "";
  } catch (_) {}
  location.replace(/^\/[\w-][\w./-]*$/.test(base) ? base : "/");
})();
