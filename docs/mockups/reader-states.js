// Reader/list variants selected by mockshot's screen name.
const readerState = location.search.slice(1).replace(/-(light|dark)$/, "");
const readerWindow = document.querySelector(".win");
const readerBody = readerWindow.querySelector(".rbody");
const readerRows = readerWindow.querySelectorAll(".mrow");
const readerIcon = (name) => `<i class="ic ic-${name}"></i>`;
const readerButton = (icon, label = "") =>
  `<span class="btn subtle ${label ? "lbl" : "icon"}">${readerIcon(icon)}${label && `<span>${label}</span>`}</span>`;
const readerMenu = (entries, placement) => {
  const menu = document.createElement("div");
  menu.className = "menu";
  menu.style.cssText = placement;
  menu.innerHTML = entries.map(([icon, label]) => icon
    ? `<div class="mi"><span class="lead">${readerIcon(icon)}</span><span>${label}</span></div>`
    : '<div class="msep"></div>').join("");
  readerWindow.append(menu);
};
const readerConfirm = (title, body, action) => {
  readerWindow.insertAdjacentHTML("beforeend", `<div class="backdrop"></div><div style="position:absolute;inset:0;display:grid;place-items:center;z-index:45">
    <div class="dialog" style="width:420px"><div class="dlg-body"><h2 class="dlg-title">${title}</h2>
    <p class="dlg-text">${body}</p></div><div class="dlg-foot">
    <span class="btn std" style="outline:2px solid var(--accent);outline-offset:1px">Cancel</span>
    <span class="btn danger">${action}</span></div></div></div>`);
};
switch (readerState) {
  case "mail-reader-more":
    readerMenu([
      ["move-to", "Move to…"], ["tag", "Tag…"], ["spam", "Report phishing…"], ["pin", "Pin"], [],
      ["doc", "View source"], ["fwd", "Forward as attachment"], ["download", "Save as .eml…"],
      ["folder", "Save to Files…"], [],
      ["filter", "Filter from this message…"], ["spam", "Block sender…"], ["user", "Add sender to contacts"],
      ["download", "Download all attachments"], [], ["copy", "Copy to account…"],
    ], "right:10px;top:85px;min-width:244px");
    break;
  case "mail-reader-source":
    readerBody.innerHTML = `<div class="infobar"><div class="ib-text"><span class="ib-title">Message source</span>
      <span class="ib-msg">The message exactly as the server holds it.</span></div></div>
      <div class="hstack gap8">${readerButton("copy", "Copy source")}${readerButton("download", "Save .eml")}${readerButton("back", "Close")}</div>
      <pre style="font:13px Consolas,monospace;white-space:pre-wrap">From: Ada Fernwood &lt;ada.fernwood@example.com&gt;
Subject: Q3 planning: draft agenda for Thursday

Hi Robin,

Here is the draft agenda for Thursday.</pre>`;
    break;
  case "mail-reader-tnef":
    // Copy code is drawn by the reader over the block's top right (not inside the message)
    readerBody.innerHTML = '<p>Recovered from winmail.dat.</p><pre style="position:relative;font:13px Consolas,monospace">'
      + '<button type="button" style="position:absolute;right:4px;top:3px;height:20px;padding:0 6px;border-radius:4px;font:11px/18px system-ui;background:var(--pane);color:var(--text);border:1px solid var(--line)">Copy code</button>'
      + '<code>cargo test<br>cargo build --release</code></pre>';
    const attachments = readerWindow.querySelector(".att-grid");
    attachments.previousElementSibling.innerHTML = `${readerIcon("clip")}<b>1 attachment</b><span class="muted small">15 B</span>`;
    attachments.innerHTML =
      `<div class="att"><span class="ficon">${readerIcon("doc")}</span><div class="meta"><div class="n">Notes.txt</div><div class="s">15 B</div></div>${readerButton("download")}${readerButton("more")}</div>`;
    break;
  case "mail-reader-files":
    readerMenu([["folder", "My files"], ["folder", "Projects"]], "right:10px;top:85px;min-width:230px");
    break;
  case "mail-reader-rule":
    readerMenu([
      ["move-to", "Always move from sender…"], ["unread", "Always mark as read"],
      ["move-to", "Always move from sender’s domain…"], ["tag", "Always tag with Work"],
      ["tag", "Always tag with Urgent"], ["tag", "Always tag with Receipts"], ["tag", "Always tag with Travel"],
    ], "right:10px;top:85px;min-width:265px");
    break;
  case "mail-reader-phish":
    readerConfirm("Report phishing?", "The message goes to security@example.test and moves to Spam.<br>Undo cannot recall reports already sent.", "Report phishing");
    break;
  case "mail-reader-phish-undo":
    readerRows[1]?.remove();
    readerWindow.insertAdjacentHTML("beforeend", `<div class="toasts" style="left:76%">
      <div class="toast">${readerIcon("shield")}Message reported as phishing <span class="link">Undo</span>${readerIcon("close")}</div></div>`);
    break;
  case "mail-reader-block":
    readerConfirm("Block ada.fernwood@example.com?", "Future messages from this sender will go to Junk.", "Block sender");
    break;
  case "mail-reader-permanent":
    readerConfirm("Delete this message for good?", "This cannot be undone.", "Delete for good");
    break;
  case "mail-reader-forward":
    readerWindow.insertAdjacentHTML("beforeend", `<div style="position:absolute;inset:40px 0 0 285px;background:var(--page);z-index:38;display:flex;flex-direction:column">
      <div style="padding:16px;border-bottom:1px solid var(--line)">${readerIcon("edit")} <b>Forward as attachment</b></div>
      <div style="padding:12px;border-bottom:1px solid var(--line)">From　　Robin Ashgrove &lt;robin@example.com&gt;</div>
      <div style="padding:12px;border-bottom:2px solid var(--accent)">To</div>
      <div style="padding:12px;border-bottom:1px solid var(--line)">Subject　 <b>Fwd: Q3 planning: draft agenda for Thursday</b></div>
      <div style="padding:20px;flex:1;color:var(--muted)">Write your message</div>
      <div style="padding:8px 12px;border-top:1px solid var(--line)">${readerButton("doc", "2026-12-02 10.42.00-Q3 plan…day.eml　1.4 MB")}</div>
      <div style="padding:12px;border-top:1px solid var(--line)"><span class="btn primary">${readerIcon("send")} Send</span></div></div>`);
    break;
  case "mail-reader-contact": {
    const title = [...readerWindow.querySelectorAll(".cmdbar b")].find(b => b.textContent === "Edit contact");
    const form = title.parentElement.nextElementSibling;
    title.textContent = "New contact";
    form.querySelector(".av").textContent = "AF";
    form.querySelector(".link.small").remove();
    const error = form.querySelector(".fhelp.err");
    error.previousElementSibling.remove();
    error.remove();
    for (const [before, after, placeholder] of [
      ["Hana", "Ada Fernwood", false], ["Ito", "Last name", true], ["Example Legal", "Company", true],
      ["Counsel", "Job title", true], ["hana.ito@example.org", "ada.fernwood@example.com", false],
      ["+1 555 0163", "+1 555 0100", true],
    ]) {
      const field = [...form.querySelectorAll(".field > span")].find(span => span.textContent === before);
      field.textContent = after;
      if (placeholder) field.classList.add("ph");
    }
    for (const field of form.querySelectorAll(".dropdown")) {
      if (field.textContent === "Work") field.textContent = "Personal";
    }
    form.querySelector(".chip").remove();
    break;
  }
  case "mail-reader-rows":
    readerRows[0]?.querySelector(".l1")?.insertAdjacentHTML("beforeend", readerButton("more"));
    readerRows[1]?.querySelector(".l1")?.insertAdjacentHTML("beforeend", readerIcon("pin"));
    readerRows[2]?.classList.add("hot");
    readerRows[2]?.insertAdjacentHTML("beforeend", `<span class="hover-acts">${["delete", "star", "unread", "archive"].map(i => readerButton(i)).join("")}</span>`);
    break;
  case "mail-reader-hits":
    for (const element of [readerRows[0]?.querySelector(".subj"), readerRows[0]?.querySelector(".prev"), readerBody]) {
      if (element) element.innerHTML = element.innerHTML.replaceAll("agenda", '<mark style="color:var(--accent);font-weight:700;background:none">agenda</mark>');
    }
    break;
  case "mail-reader-search-all": {
    const field = readerWindow.querySelector(".cpal-field");
    field.innerHTML = `${readerIcon("search")}<span>agenda<span class="caret"></span></span>`;
    const agenda = "Q3 planning: draft agenda for Thursday";
    const result = (icon, title, hint, selected = false) => `<div class="cpal-row${selected ? " on" : ""}">${readerIcon(icon)}<span>${title}</span><span class="hint">${hint}</span></div>`;
    readerWindow.querySelector(".cpal-list").innerHTML = '<div class="cpal-head">Mail</div>'
      + result("mail", agenda, "Inbox", true) + result("mail", agenda, "Sent")
      + result("mail", agenda, "Q3 report") + result("mail", "", "Drafts") + result("mail", "Re: Re: Room booking", "Archive")
      + '<div class="cpal-head">Files</div>' + result("folder", "agenda.docx", "/Projects/Offsite");
    readerWindow.querySelector(".cpal-foot").innerHTML = '<span class="grow"></span><span>Enter to choose · Esc to close</span>';
    break;
  }
}
