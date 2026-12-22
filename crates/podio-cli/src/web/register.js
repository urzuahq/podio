"use strict";
(() => {
  let to = null;
  try {
    to = JSON.parse(sessionStorage.getItem("podio.github.new"));
    sessionStorage.removeItem("podio.github.new");
  } catch (_) {}
  if (!to || !String(to.action).startsWith("https://github.com/settings/apps/new?")) return location.replace("/");
  const form = document.createElement("form"), manifest = document.createElement("input");
  form.method = "post";
  form.action = to.action;
  manifest.type = "hidden";
  manifest.name = "manifest";
  manifest.value = to.manifest;
  form.append(manifest);
  document.body.append(form);
  form.submit();
})();
