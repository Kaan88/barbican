//! The message body's menu in the window (v29-bodymenu): a right-click (or Shift+F10, the Menu
//! key) in the message opens the app's own menu at the pointer, with what was under it
//! (`ui/body_menu.rs` builds the rows from the page's validated report).
//!
//! It is the window's menu (`Shell.menu`, `Pick::Body`): the same rows, shadow and fade as the
//! other right-click menus, and the page is parked under it with its still, as under any popup.
//! The menu takes the keyboard while it is up; when it goes without a choice, or after a copy,
//! the page gets it back (if it had it).
//!
//! Pages: [`BodyPage::Reader`] is the reader's page; [`BodyPage::Card`] is for the conversation
//! view's per-message pages (v29-thread), which wire their slot, script and focus here
//! (`body_page_*`, the `Card` arms).
//!
//! Links go the way a click goes (`WebEvent::Link`: `webview::link_action`, nothing while the
//! message's links are off). A remote picture is fetched only when the message's remote content
//! loads (it is on screen already); a blocked one is never fetched.
use super::*;
use crate::ui::actions::Kind;
use crate::ui::body_menu::{self as bm, BodyCmd, BodyPage, Hit, ImgSrc, Link};
use crate::ui::webview::{Place, WebEvent};

/// A link's text as a contact's name: one to four capitalised words of letters (a mail link's
/// text is often "Write to us", which is no name).
fn name_of(text: &str, address: &str) -> String {
    let t = text.trim();
    let words: Vec<&str> = t.split_whitespace().collect();
    let ok = !t.is_empty() && t.len() <= 80 && !t.eq_ignore_ascii_case(address) && (1..=4).contains(&words.len())
        && words.iter().all(|w| w.chars().next().is_some_and(char::is_uppercase) && w.chars().all(|c| c.is_alphabetic() || matches!(c, '.' | '-' | '\'')));
    if ok { words.join(" ") } else { String::new() }
}

impl Shell {
    // ---------------- the page a report came from ----------------

    /// Where the page is on screen (window px); None when it is not shown now.
    fn body_page_slot(&self, page: &BodyPage) -> Option<Rect> {
        match page {
            BodyPage::Reader => {
                let on = self.view == RailItem::Mail && self.reader_shown() && self.reader.html && self.rx.place == Some(Place::Shown);
                if on { self.reader.web_slot() } else { None }
            }
            // v29-thread: the card's page slot
            BodyPage::Card(_) => None,
        }
    }

    /// The report is of the page on screen now (not of one it replaced).
    fn body_page_current(&self, page: &BodyPage, hit: &Hit) -> bool {
        match page {
            BodyPage::Reader => hit.seq != 0 && hit.seq == self.rx.revealed,
            // v29-thread: the card's show number
            BodyPage::Card(_) => false,
        }
    }

    /// The message the page shows.
    fn body_page_msg(&self, page: &BodyPage) -> Option<Value> {
        match page {
            BodyPage::Reader => self.rx.msg.as_ref().map(|m| m.as_ref().clone()),
            BodyPage::Card(id) => mail::email(id),
        }
    }

    /// One of the shell's own calls on the page.
    fn body_page_js(&self, page: &BodyPage, js: &str) {
        match page {
            BodyPage::Reader => if let Some(w) = &self.web { w.script(js); },
            // v29-thread: the card's view
            BodyPage::Card(_) => {}
        }
    }

    /// The keyboard into the page, or out of it to the window.
    fn body_page_focus(&self, page: &BodyPage, into: bool) {
        match page {
            BodyPage::Reader => if let Some(w) = &self.web { w.focus(into); },
            BodyPage::Card(_) => {}
        }
    }

    // ---------------- opening ----------------

    /// A page reported a right-click (or Shift+F10, the Menu key): its menu at the point.
    pub(crate) fn body_hit(&mut self, cx: &mut Cx<'_, Msg>, page: BodyPage, hit: Hit) {
        self.body.seen = Some(hit.clone());
        if self.menu.is_some() || self.modal_open() || self.signed_out() || !self.body_page_current(&page, &hit) { return; }
        let Some(slot) = self.body_page_slot(&page) else { return };
        let at = (slot.x + hit.x.min(slot.w), slot.y + hit.y.min(slot.h));
        let ctx = bm::Ctx { remote_allowed: crate::current_state().is_some_and(|s| s.2), can_answer: self.body_page_msg(&page).is_some() };
        let refocus = self.rx.web_focus;
        self.body_open(cx, page, hit, at, ctx, false, refocus);
    }

    /// The text of a plain-text message (drawn by the reader, not in a page): its menu.
    pub(super) fn body_text_menu(&mut self, cx: &mut Cx<'_, Msg>, at: (f32, f32), keyboard: bool) {
        if self.menu.is_some() { return; }
        let hit = Hit::text(self.reader.body.selected_text(), keyboard);
        self.body.seen = Some(hit.clone());
        let ctx = bm::Ctx { remote_allowed: false, can_answer: self.rx.msg.is_some() };
        self.body_open(cx, BodyPage::Reader, hit, at, ctx, true, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn body_open(&mut self, cx: &mut Cx<'_, Msg>, page: BodyPage, hit: Hit, at: (f32, f32), ctx: bm::Ctx, native: bool, refocus: bool) {
        let rows = bm::entries(&hit, ctx);
        if rows.is_empty() { return; }
        self.body.rows = rows.iter().map(|e| (e.label.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&"), e.enabled)).collect();
        let items: Vec<Item<Pick>> = rows.into_iter().map(|e| {
            let mut it = Item::new(Pick::Body(e.cmd), e.label).icon(e.icon).enabled(e.enabled);
            if !e.hint.is_empty() { it = it.hint(e.hint); }
            if e.sep { it = it.sep(); }
            it
        }).collect();
        let mut m = Menu::new(items, at.0, at.1, false).access_keys(true).min_width(220.0);
        m.set_high_contrast(cx.high_contrast());
        self.rx.menu_for.clear();
        self.menu = Some(m);
        self.body.open = Some((page.clone(), hit));
        self.body.native = native;
        self.body.refocus = refocus;
        // the menu has the keyboard (its arrows, Enter, Escape); the page gets it back after
        if !native && refocus { self.body_page_focus(&page, false); }
        self.focus.focus(Fid::Reader);
        cx.request_redraw_all();
    }

    /// Shift+F10 with the keyboard on the message: its menu at the selection (the page's, or the
    /// text body's caret). True: taken. (The Menu key reaches the page as its own `contextmenu`.)
    pub(super) fn body_menu_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) -> bool {
        let shift_f10 = k.name == Some(KeyName::F(10)) && k.mods.shift && !k.mods.ctrl && !k.mods.alt;
        if !shift_f10 || self.focus.focused() != Some(Fid::Reader) || self.modal_open() { return false; }
        if self.reader.html {
            if self.body_page_slot(&BodyPage::Reader).is_none() { return false; }
            self.body_page_js(&BodyPage::Reader, "window.__bb.menuKey()");
            return true;
        }
        match self.reader.text_caret_point() {
            Some(at) if self.reader_shown() => { self.body_text_menu(cx, at, true); true }
            _ => false,
        }
    }

    /// After every event: the body's menu went without a choice (Escape, a click beside it): the
    /// page gets the keyboard back; another menu took its place: it is forgotten.
    pub(super) fn body_after(&mut self, _cx: &mut Cx<'_, Msg>) {
        if self.body.open.is_none() { return; }
        if self.menu.as_ref().is_some_and(|m| m.items.iter().any(|i| matches!(i.id, Pick::Body(_)))) { return; }
        let Some((page, _)) = self.body.open.take() else { return };
        let refocus = std::mem::take(&mut self.body.refocus) && !std::mem::take(&mut self.body.native);
        if self.menu.is_none() && refocus && self.body_page_slot(&page).is_some() { self.body_page_focus(&page, true); }
    }

    // ---------------- the rows ----------------

    pub(super) fn body_chose(&mut self, cx: &mut Cx<'_, Msg>, c: BodyCmd) {
        let Some((page, hit)) = self.body.open.take() else { return };
        let native = std::mem::take(&mut self.body.native);
        let refocus = std::mem::take(&mut self.body.refocus) && c.stays() && !native;
        let link = hit.link.clone();
        match &c {
            BodyCmd::Copy => {
                let note = if hit.cut { Some(format!("Copied the first {} characters of the selection.", bm::MAX_SEL)) } else { None };
                self.body_copy(&hit.selection, note);
            }
            BodyCmd::ReplyQuote | BodyCmd::Reply | BodyCmd::ReplyAll | BodyCmd::Forward => {
                let Some(m) = self.body_page_msg(&page) else { self.status = "Open a message to answer it.".into(); return cx.request_redraw_all() };
                let kind = match c { BodyCmd::ReplyAll => Kind::ReplyAll, BodyCmd::Forward => Kind::Forward, _ => Kind::Reply };
                if c == BodyCmd::ReplyQuote { crate::compose::quote_only_next(Some(&hit.selection)); }
                self.compose_answer(cx, kind, &m);
                // a reply that could not start (a draft is saving) does not keep the quote for the next
                crate::compose::quote_only_next(None);
                self.body.last = format!("{} {}", kind.label(), if c == BodyCmd::ReplyQuote { "quoting the selection" } else { "" }).trim().to_string();
            }
            BodyCmd::Search => {
                if let Some(q) = bm::search_query(&hit.selection) {
                    self.search.field_mut().set_text(&q);
                    self.run_search(cx, true);
                    self.body.last = format!("search {q}");
                }
            }
            BodyCmd::SelectAll => {
                if native { self.reader.body.select_all(); } else { self.body_page_js(&page, "window.__bb.selectAll()"); }
                self.body.last = "select all".into();
            }
            // the way a click goes: the browser, the composer, or nothing while links are off
            BodyCmd::OpenLink | BodyCmd::ComposeTo => {
                let url = match link { Some(Link::Web(u)) => Some(u), Some(Link::Mail { url, .. }) => Some(url), None => None };
                if let Some(u) = url {
                    self.body.last = format!("link {u}");
                    self.web_event(cx, WebEvent::Link(u));
                }
            }
            BodyCmd::CopyLink => if let Some(Link::Web(u)) = &link { self.body_copy(u, None); },
            BodyCmd::CopyLinkText => self.body_copy(&hit.link_text, None),
            BodyCmd::CopyAddress => if let Some(Link::Mail { address, .. }) = &link { self.body_copy(address, None); },
            BodyCmd::AddContact => if let Some(Link::Mail { address, .. }) = &link {
                let name = name_of(&hit.link_text, address);
                self.open_contacts();
                if let Some(p) = self.contacts.page.as_mut() { p.start_new_for(&name, address); }
                self.body.last = format!("add contact {address} name={name}");
            },
            BodyCmd::CopyImageAddress => if let Some(ImgSrc::Remote(u)) = hit.image.as_ref().map(|i| &i.src) { self.body_copy(u, None); },
            BodyCmd::CopyImage | BodyCmd::SaveImage => self.body_image(&hit, c == BodyCmd::SaveImage),
        }
        if refocus && self.body_page_slot(&page).is_some() { self.body_page_focus(&page, true); }
        cx.request_redraw_all();
    }

    fn body_copy(&mut self, text: &str, note: Option<String>) {
        let ok = bm::copy_text(text);
        self.body.last = if ok { format!("copied {} chars", text.chars().count()) } else { "copy failed".into() };
        self.status = if ok { note.unwrap_or_else(|| "Copied".into()) } else { "Could not copy to the clipboard.".into() };
    }

    /// Copy image, Save image as: an inline picture's bytes, or a remote one fetched on a worker
    /// (only when the message's remote content loads: a blocked picture is never fetched).
    fn body_image(&mut self, hit: &Hit, save: bool) {
        let Some(img) = hit.image.clone() else { return };
        if !bm::image_ready(&img, crate::current_state().is_some_and(|s| s.2)) {
            self.status = "This picture is not loaded: its remote content is blocked.".into();
            self.body.last = "image blocked".into();
            return;
        }
        let guess = match &img.src {
            ImgSrc::Data { mime, .. } => bm::image_ext(mime).unwrap_or("png"),
            ImgSrc::Remote(u) => u.split(['?', '#']).next().and_then(|p| p.rsplit_once('.')).and_then(|(_, e)| bm::image_ext(&format!("image/{}", e.to_ascii_lowercase()))).unwrap_or("png"),
        };
        let path = if save {
            match crate::automation::save_file(&bm::image_name(&img.src, guess), "Image", &[guess]) {
                Some(p) => Some(p),
                None => { self.body.last = "save cancelled".into(); return; }
            }
        } else { None };
        let src = img.src.clone();
        std::thread::spawn(move || {
            let bytes = match &src { ImgSrc::Data { mime, b64 } => bm::data_bytes(mime, b64), ImgSrc::Remote(u) => bm::fetch_image(u) };
            let res = bytes.and_then(|(b, _)| match &path {
                Some(p) => crate::platform::save_from_internet(p, &b).map(|()| format!("Saved {}", p.display())).map_err(|e| e.to_string()),
                None => bm::decode_rgba(&b).and_then(|(w, h, px)| bm::copy_image(w, h, px)).map(|()| "Image copied".to_string()),
            });
            post::hop(move |sh, cx| {
                match res {
                    Ok(said) => { sh.body.last = said.to_lowercase(); sh.status = said; }
                    Err(e) => { sh.body.last = format!("image failed: {e}"); sh.status = format!("Could not {} the picture: {e}", if save { "save" } else { "copy" }); }
                }
                cx.request_redraw_all();
            });
        });
    }

    // ---------------- the automation channel ----------------

    /// `body`: the probe; `body at X Y` (a right-click in the page at a window point), `body select
    /// TEXT`, `body key` (Shift+F10), `body text X Y` (the text body's menu), `body choose LABEL`.
    pub(super) fn body_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (verb, arg) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
        let nums: Vec<f32> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        match verb {
            "" => self.body_probe().to_string(),
            "at" => {
                let [x, y] = nums[..] else { return "usage: body at X Y".into() };
                let Some(slot) = self.body_page_slot(&BodyPage::Reader) else { return "no page on screen".into() };
                self.body_page_js(&BodyPage::Reader, &format!("window.__bb.ctxAt({},{})", x - slot.x, y - slot.y));
                "ok".into()
            }
            "select" if !arg.is_empty() => {
                self.body_page_js(&BodyPage::Reader, &format!("window.__bb.selectText({})", Value::from(arg)));
                "ok".into()
            }
            "key" => {
                let k = KeyPress { name: Some(KeyName::F(10)), mods: Mods { shift: true, ..Mods::default() }, text: None, repeat: false };
                self.focus.focus(Fid::Reader);
                if self.body_menu_key(cx, &k) { "ok".into() } else { "not taken".into() }
            }
            "text" => {
                let [x, y] = nums[..] else { return "usage: body text X Y".into() };
                if !self.reader.on_text(x, y) { return "not on the text body".into(); }
                self.body_text_menu(cx, (x, y), false);
                "ok".into()
            }
            "choose" if !arg.is_empty() => {
                let Some(m) = self.menu.as_ref() else { return "no menu".into() };
                let found = m.items.iter().find(|i| i.label.replace('&', "").starts_with(arg)).map(|i| (i.id.clone(), i.enabled));
                match found {
                    Some((id @ Pick::Body(_), true)) => { self.menu_chose(cx, id); format!("ok {}", self.body.last) }
                    Some((_, false)) => "disabled".into(),
                    _ => format!("no row {arg}"),
                }
            }
            _ => "usage: body [at X Y|select TEXT|key|text X Y|choose LABEL]".into(),
        }
    }

    fn body_probe(&self) -> Value {
        let ours = self.menu.as_ref().is_some_and(|m| m.items.iter().any(|i| matches!(i.id, Pick::Body(_))));
        let hit = self.body.seen.as_ref().map(|h| json!({
            "seq": h.seq, "x": h.x, "y": h.y, "keyboard": h.keyboard, "selection": h.selection.chars().take(200).collect::<String>(),
            "selection_chars": h.selection.chars().count(), "cut": h.cut,
            "link": h.link.as_ref().map(|l| match l { Link::Web(u) => json!({"web": u}), Link::Mail { url, address } => json!({"mail": url, "address": address}) }),
            "link_text": h.link_text, "quoted": h.quoted,
            "image": h.image.as_ref().map(|i| json!({"src": match &i.src { ImgSrc::Data { mime, b64 } => format!("data:{mime} ({} chars)", b64.len()), ImgSrc::Remote(u) => u.clone() }, "loaded": i.loaded})),
        }));
        json!({
            "open": ours,
            "menu_rect": self.menu.as_ref().filter(|_| ours).map(|m| { let r = m.rect(); [r.x, r.y, r.w, r.h] }),
            "rows": self.body.rows.iter().map(|(l, on)| json!({"label": l, "enabled": on})).collect::<Vec<_>>(),
            "hit": hit,
            "native": self.body.native,
            "refocus": self.body.refocus,
            "last": self.body.last,
            "links": self.rx.links,
            "status": self.status,
            "web_focus": self.rx.web_focus,
            "revealed": self.rx.revealed,
            "slot": self.body_page_slot(&BodyPage::Reader).map(|r| [r.x, r.y, r.w, r.h]),
            "focus": self.focus.focused().map(|f| format!("{f:?}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::name_of;

    #[test]
    fn a_link_text_is_a_name_only_when_it_looks_like_one() {
        assert_eq!(name_of("Ada Fernwood", "ada@example.com"), "Ada Fernwood");
        assert_eq!(name_of("Write to the editor", "e@example.net"), "");
        assert_eq!(name_of("e@example.net", "e@example.net"), "");
        assert_eq!(name_of("", "e@example.net"), "");
        assert_eq!(name_of("Click Here Now Please Today", "e@example.net"), "");
        assert_eq!(name_of("Mary-Jane O'Neil", "m@example.net"), "Mary-Jane O'Neil");
    }
}
