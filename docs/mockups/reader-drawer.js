(() => {
  const open = new URLSearchParams(location.search).get("assistant") === "open";
  let toolbar = document.querySelector(".reader > .cmdbar");
  if (!toolbar) {
    toolbar = document.createElement("div");
    toolbar.className = "cmdbar assistant-empty";
    document.querySelector(".content > .pane.fill").prepend(toolbar);
  }
  toolbar.classList.toggle("assistant-wide", open);
  const button = document.createElement("button");
  button.type = "button";
  button.className = "btn subtle icon assistant-drawer";
  button.classList.toggle("on", open);
  button.title = "Assistant (Ctrl+Shift+Y)";
  button.setAttribute("aria-label", "Assistant panel");
  button.setAttribute("aria-keyshortcuts", "Control+Shift+Y");
  button.setAttribute("aria-pressed", String(open));
  button.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2 2.5h12a.5 .5 0 0 1 .5 .5v10a.5 .5 0 0 1-.5 .5H2a.5 .5 0 0 1-.5-.5V3a.5 .5 0 0 1 .5-.5zM10.5 2.5v11"/></svg>';
  toolbar.append(button);
})();
