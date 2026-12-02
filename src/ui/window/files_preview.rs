//! Files' dark preview surface and its account-scoped thumbnail and preview workers.

use super::*;
use crate::files_view::{self as model, Kind, Shown};
use crate::ui::webview::{MailWeb, Place, WebEvent};
use mdshared_ui::controls::button;
use mdshared_ui::gfx::Wrap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control { Close, Previous, Next, Download, Details, Fit, ZoomIn, ZoomOut, Rotate, Image(usize) }

pub(super) struct FilePreview {
    key: String,
    name: String,
    sub: String,
    order: Vec<String>,
    seq: u64,
    shown: Option<Shown>,
    slot: Rect,
    use_web: bool,
    scroll: f32,
    scroll_limit: f32,
    zoom: f32,
    details: bool,
    hits: Vec<(Control, Rect)>,
    pressed: Option<Control>,
}

impl FilePreview {
    fn at(&self, x: f32, y: f32) -> Option<Control> {
        self.hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn neighbour(&self, next: bool) -> Option<String> {
        let (prev, following) = model::neighbours(&self.order, &self.key);
        if next { following } else { prev }
    }

    fn image(&self) -> bool { matches!(self.shown, Some(Shown::Image(_))) }

    fn wheel(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, self.scroll_limit);
    }

    fn draw(&mut self, p: &mut Painter, f: &Frame, pointer: (f32, f32), page: &mut Page) {
        self.hits.clear();
        let pal = &mdshared_ui::theme::DARK;
        let r = Rect::new(f.rail.x, f.content.y, f.content.right() - f.rail.x, f.content.h);
        let head = Rect::new(r.x, r.y, r.w, 56.0);
        let stage = Rect::new(r.x, head.bottom(), r.w, (r.h - head.h).max(1.0));
        p.fill(r, [14, 15, 16]);
        p.fill(head, [22, 23, 25]);
        p.fill(Rect::new(head.x, head.bottom() - 1.0, head.w, 1.0), pal.line);
        self.button(p, Control::Close, Rect::new(r.x + 10.0, r.y + 12.0, 32.0, 32.0), "Close", icons::CROSS, pointer);
        let pos = self.order.iter().position(|key| key == &self.key).map_or(1, |i| i + 1);
        let position = format!("{pos} of {} · {}", self.order.len(), self.sub);
        p.text(Face::Semibold, 14.0, r.x + 52.0, r.y + 20.0, &self.name, pal.text, (r.w - 380.0).max(60.0));
        p.text(Face::Ui, 11.5, r.x + 52.0, r.y + 39.0, &position, pal.muted, (r.w - 380.0).max(60.0));
        let mut right = r.right() - 12.0;
        let fit = format!("{}%", (self.zoom * 100.0).round() as u32);
        for (id, label, icon, w) in [
            (Control::Details, "Details", icons::INFO, 32.0),
            (Control::Download, "Download", icons::DOWNLOAD, 32.0),
            (Control::Rotate, "Rotate", icons::RELOAD, 32.0),
            (Control::ZoomIn, "Zoom in", icons::PLUS, 32.0),
            (Control::Fit, fit.as_str(), "", 58.0),
            (Control::ZoomOut, "Zoom out", "M3 8h10", 32.0),
        ] {
            if !self.image() && !matches!(id, Control::Details | Control::Download) { continue; }
            right -= w;
            self.button(p, id, Rect::new(right, head.y + 12.0, w, 32.0), label, icon, pointer);
            right -= 6.0;
        }
        let strip_h = if self.image() && self.order.len() > 1 { 88.0 } else { 0.0 };
        let details = if self.details { stage.w.min(280.0) } else { 0.0 };
        let body = Rect::new(stage.x + 64.0, stage.y + 20.0, (stage.w - details - 128.0).max(1.0), (stage.h - strip_h - 40.0).max(1.0));
        self.slot = body;
        match &self.shown {
            Some(Shown::Image(image)) => files_page::draw_raster(p, image, body, self.zoom),
            Some(Shown::Text(text, cut)) => {
                let note = if *cut { model::CUT_NOTE } else if text.is_empty() { "This file is empty." } else { "" };
                self.scroll_limit = Self::draw_text(p, body, text, note, &mut self.scroll);
            }
            Some(Shown::Error(err)) => p.text_center(Face::Ui, 14.0, body, err, pal.text),
            Some(Shown::Pdf(_) | Shown::Doc { .. }) if self.use_web => p.fill(body, [255, 255, 255]),
            Some(Shown::Doc { body: html, head, .. }) => {
                let text = model::doc_text(html, head.as_ref());
                self.scroll_limit = Self::draw_text(p, body, &text, "WebView2 could not display this document.", &mut self.scroll);
            }
            Some(Shown::Pdf(_)) => p.text_center(Face::Ui, 14.0, body, "WebView2 could not display this PDF. Download it to open it.", pal.text),
            None => p.text_center(Face::Ui, 14.0, body, "Loading preview…", pal.muted),
        }
        let y = body.cy() - 20.0;
        if self.neighbour(false).is_some() {
            self.button(p, Control::Previous, Rect::new(stage.x + 12.0, y, 40.0, 40.0), "Previous", icons::CHEV_LEFT, pointer);
        }
        if self.neighbour(true).is_some() {
            self.button(p, Control::Next, Rect::new(stage.right() - details - 52.0, y, 40.0, 40.0), "Next", icons::CHEV_RIGHT, pointer);
        }
        if details > 0.0 {
            let area = Rect::new(stage.right() - details, stage.y, details, stage.h);
            p.fill(area, pal.pane);
            p.text(Face::Semibold, 15.0, area.x + 16.0, area.y + 28.0, "Details", pal.text, area.w - 32.0);
            p.text(Face::Ui, 13.0, area.x + 16.0, area.y + 64.0, &self.name, pal.text, area.w - 32.0);
            p.text(Face::Ui, 12.0, area.x + 16.0, area.y + 88.0, &self.sub, pal.muted, area.w - 32.0);
            if let Some(n) = files::node(&self.key) {
                let path = model::details(&self.key, &n, None);
                p.text(Face::Ui, 12.0, area.x + 16.0, area.y + 112.0, &path.path, pal.muted, area.w - 32.0);
            }
        }
        if strip_h > 0.0 {
            let mid = pos.saturating_sub(1);
            let count = ((stage.w - details - 24.0) / 78.0).clamp(1.0, 7.0) as usize;
            let start = mid.saturating_sub(count / 2).min(self.order.len().saturating_sub(count));
            let end = (start + count).min(self.order.len());
            let x = stage.x + (stage.w - details - (end - start) as f32 * 78.0) / 2.0;
            for i in start..end {
                let tile = Rect::new(x + (i - start) as f32 * 78.0, stage.bottom() - 73.0, 70.0, 56.0);
                let same = self.order[i] == self.key;
                p.frame(tile, 5.0, pal.pane, if same { pal.accent } else { pal.line });
                let image = files::node(&self.order[i]).and_then(|n| model::thumb_key(&n)).and_then(|key| page.thumbs.get(&key)).flatten();
                if let Some(image) = image {
                    files_page::draw_raster(p, &image, tile.inset(2.0), 1.0);
                } else { p.icon(icons::IMAGE, 20.0, tile.cx(), tile.cy(), pal.muted); }
                self.hits.push((Control::Image(i), tile));
            }
        }
    }

    fn draw_text(p: &mut Painter, area: Rect, text: &str, note: &str, scroll: &mut f32) -> f32 {
        let pal = &mdshared_ui::theme::DARK;
        let col = area.inset(16.0);
        let view_h = (col.h - if note.is_empty() { 0.0 } else { 26.0 }).max(0.0);
        let clip = p.clip(Rect::new(col.x, col.y, col.w, view_h));
        let height = p.paragraph_height_wrapped(Face::Ui, 14.0, col.w, text, Wrap::Anywhere);
        let limit = (height - view_h).max(0.0);
        *scroll = scroll.min(limit);
        p.paragraph_wrapped(Face::Ui, 14.0, col.x, col.y - *scroll, col.w, text, pal.text, Wrap::Anywhere);
        p.restore(clip);
        if !note.is_empty() { p.text(Face::Ui, 12.0, col.x, col.bottom() - 8.0, note, pal.muted, col.w); }
        limit
    }

    fn button(&mut self, p: &mut Painter, id: Control, r: Rect, label: &str, icon: &str, pointer: (f32, f32)) {
        let pal = &mdshared_ui::theme::DARK;
        let look = button::Look { hovered: r.contains(pointer.0, pointer.1), pressed: self.pressed == Some(id), ..Default::default() };
        button::draw_with_icon(p, pal, r, (!icon.is_empty()).then_some(icon), if icon.is_empty() { label } else { "" }, button::Kind::Subtle, look);
        self.hits.push((id, r));
    }
}

impl Shell {
    pub(super) fn files_preview(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        let Some(node) = files::node(key) else { return };
        let name = node["name"].as_str().unwrap_or("File").to_string();
        let mime = files::mime(&node);
        let size = node["size"].as_u64().unwrap_or(0);
        let kind = model::preview_start(&name, &mime, size);
        let order = self.files.preview.as_ref().map(|p| p.order.clone()).unwrap_or_else(|| {
            self.files.page.as_ref().into_iter().flat_map(|p| &p.rows).filter(|row| {
                if row.folder { return false; }
                files::node(&row.id).is_some_and(|n| {
                    if matches!(kind, Ok(Kind::Image)) {
                        matches!(model::preview_start(&row.name, &files::mime(&n), n["size"].as_u64().unwrap_or(0)), Ok(Kind::Image))
                    } else { model::opens_in_app(&n) }
                })
            }).map(|row| row.id.clone()).collect()
        });
        self.files_close_preview(cx);
        files::note_recent(key);
        self.files.preview_seq = self.files.preview_seq.wrapping_add(1);
        let seq = self.files.preview_seq;
        let sub = model::preview_sub(&name, &mime, size);
        self.files.preview = Some(FilePreview {
            key: key.into(), name, sub, order, seq, shown: None, slot: Rect::default(), use_web: false,
            scroll: 0.0, scroll_limit: 0.0, zoom: 1.0, details: false, hits: vec![], pressed: None,
        });
        let kind = match kind {
            Ok(kind) => kind,
            Err(e) => { self.files_preview_landed(cx, seq, Shown::Error(e.into())); return; }
        };
        let Some(blob) = node["blobId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned) else {
            self.files_preview_landed(cx, seq, Shown::Error("This file has no download data.".into()));
            return;
        };
        if let Session::Live { client, .. } = &self.session {
            let c = client.clone();
            let account = files::acc_of(&node);
            std::thread::spawn(move || {
                let shown = model::load_preview(&c, &account, &blob, &mime, kind);
                post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_preview_landed(cx, seq, shown); } });
            });
        } else {
            let bytes = demo_file_bytes(&blob, node["name"].as_str().unwrap_or(""));
            let shown = model::preview_bytes(&bytes, &mime, kind);
            self.files_preview_landed(cx, seq, shown);
        }
        cx.request_redraw_all();
    }

    fn files_preview_landed(&mut self, cx: &mut Cx<'_, Msg>, seq: u64, mut shown: Shown) {
        let Some(preview) = self.files.preview.as_mut().filter(|p| p.seq == seq && self.view == RailItem::Files) else { return };
        match &mut shown {
            Shown::Doc { page, .. } => {
                if let Ok(mut web) = MailWeb::create_file(cx, None) {
                    web.set_links_off(true);
                    web.show(page, false, crate::mailview::FILE_BG);
                    self.files.preview_web = Some(web);
                    preview.use_web = true;
                }
            }
            Shown::Pdf(bytes) => {
                if let Ok(web) = MailWeb::create_file(cx, Some(std::mem::take(bytes))) {
                    self.files.preview_web = Some(web);
                    preview.use_web = true;
                }
            }
            _ => {}
        }
        preview.shown = Some(shown);
        cx.request_redraw_all();
    }

    pub(crate) fn files_web_event(&mut self, cx: &mut Cx<'_, Msg>, event: WebEvent) {
        if self.view != RailItem::Files || self.files.preview.is_none() { return; }
        match event {
            WebEvent::Shell => if let Some(web) = self.files.preview_web.as_mut() { web.shell_loaded(); },
            WebEvent::Ready(seq) => if let Some(web) = self.files.preview_web.as_mut() { web.reveal(seq, false); },
            WebEvent::Key { name: KeyName::Escape, repeat: false, .. } => self.files_close_preview(cx),
            WebEvent::PdfFailed => {
                if let Some(web) = self.files.preview_web.take() { web.forget(cx); }
                if let Some(preview) = self.files.preview.as_mut() { preview.use_web = false; }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    pub(super) fn files_close_preview(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(web) = self.files.preview_web.take() { web.forget(cx); }
        if self.files.preview.take().is_some() {
            self.focus.focus(Fid::Files);
            cx.request_redraw_all();
        }
    }

    pub(in crate::ui::window) fn files_before_draw(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.view != RailItem::Files || self.signed_out() {
            self.files_close_preview(cx);
        }
    }

    pub(in crate::ui::window) fn files_place_preview(&mut self, cx: &mut Cx<'_, Msg>) {
        if let (Some(web), Some(preview)) = (&self.files.preview_web, &self.files.preview) {
            web.place(cx, preview.slot, if preview.use_web { Place::Shown } else { Place::Hidden });
        }
        self.files_next_thumb(cx);
    }

    fn files_next_thumb(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.view != RailItem::Files || self.files.thumb_work.is_some() { return; }
        let prefs = model::settings();
        if !prefs.show_thumbnails { return; }
        let Some(page) = self.files.page.as_mut() else { return };
        let ids = page.visible_images();
        let ids = self.files.preview.as_ref().filter(|p| p.image()).map_or(ids.as_slice(), |p| p.order.as_slice());
        let Some((cache_key, node)) = ids.iter().filter_map(|id| {
            let node = files::node(id)?;
            let cache_key = model::thumb_key(&node)?;
            (!page.thumbs.contains(&cache_key) && model::node_can_thumb(&node, &prefs)).then_some((cache_key, node))
        }).next() else { return };
        let name = node["name"].as_str().unwrap_or("").to_string();
        let blob = node["blobId"].as_str().unwrap_or("").to_string();
        let mime = files::mime(&node);
        let account = files::acc_of(&node);
        if let Session::Live { client, .. } = &self.session {
            self.files.thumb_work = Some(cache_key.clone());
            let c = client.clone();
            std::thread::spawn(move || {
                let image = model::fetch_thumb(&c, &account, &blob, &name, &mime).ok();
                post::hop(move |sh, cx| {
                    if !sh.is_live(&c) || sh.files.thumb_work.as_deref() != Some(&cache_key) { return; }
                    sh.files.thumb_work = None;
                    if let Some(page) = sh.files.page.as_mut() {
                        let bytes = image.as_ref().map_or(0, model::raster_bytes);
                        page.thumbs.insert(cache_key, image, bytes);
                    }
                    cx.request_redraw_all();
                });
            });
        } else {
            let image = model::thumbnail(&name, &mime, &demo_file_bytes(&blob, &name));
            let bytes = image.as_ref().map_or(0, model::raster_bytes);
            page.thumbs.insert(cache_key, image, bytes);
            cx.request_redraw_all();
        }
    }

    pub(super) fn draw_files_preview(&mut self, p: &mut Painter, f: &Frame) {
        if let (Some(preview), Some(page)) = (self.files.preview.as_mut(), self.files.page.as_mut()) {
            preview.draw(p, f, self.pointer, page);
        }
    }

    pub(super) fn files_preview_command(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> String {
        match name {
            "close" => self.files_close_preview(cx),
            "next" => self.files_preview_control(cx, Control::Next),
            "prev" => self.files_preview_control(cx, Control::Previous),
            "state" => return self.files.preview.as_ref().map(|p| json!({
                "key": p.key, "name": p.name, "web": p.use_web,
                "kind": match p.shown { None => "loading", Some(Shown::Image(_)) => "image", Some(Shown::Text(..)) => "text",
                    Some(Shown::Doc { .. }) => "document", Some(Shown::Pdf(_)) => "pdf", Some(Shown::Error(_)) => "error" }
            }).to_string()).unwrap_or_else(|| "closed".into()),
            _ => return "error preview command".into(),
        }
        "ok".into()
    }

    pub(super) fn files_preview_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(preview) = self.files.preview.as_mut() else { return false };
        let action = match event {
            Event::Press { x, y, button: Button::Left, .. } => { preview.pressed = preview.at(*x, *y); None }
            Event::Release { x, y, button: Button::Left } => preview.pressed.take().filter(|at| Some(*at) == preview.at(*x, *y)),
            Event::PressLost { .. } => { preview.pressed = None; None }
            Event::Wheel { dy, .. } => { preview.wheel(-dy); None }
            Event::Key(k) if !k.repeat => match k.name {
                Some(KeyName::Escape) => Some(Control::Close),
                Some(KeyName::Left) => Some(Control::Previous),
                Some(KeyName::Right) => Some(Control::Next),
                Some(KeyName::Up) => { preview.wheel(-42.0); None }
                Some(KeyName::Down) => { preview.wheel(42.0); None }
                Some(KeyName::PageUp) => { preview.wheel(-preview.slot.h * 0.8); None }
                Some(KeyName::PageDown) => { preview.wheel(preview.slot.h * 0.8); None }
                Some(KeyName::Char('+')) => Some(Control::ZoomIn),
                Some(KeyName::Char('-')) => Some(Control::ZoomOut),
                _ => None,
            },
            Event::PointerMove { .. } => { cx.set_cursor(Cursor::Default); None }
            Event::Press { .. } | Event::Release { .. } | Event::Key(_) | Event::Text(_) => None,
            _ => return false,
        };
        if let Some(action) = action { self.files_preview_control(cx, action); }
        cx.request_redraw_all();
        true
    }

    fn files_preview_control(&mut self, cx: &mut Cx<'_, Msg>, action: Control) {
        let Some(preview) = self.files.preview.as_mut() else { return };
        match action {
            Control::Close => self.files_close_preview(cx),
            Control::Previous | Control::Next | Control::Image(_) => {
                let next = if let Control::Image(i) = action { preview.order.get(i).cloned() } else { preview.neighbour(action == Control::Next) };
                if let Some(id) = next.filter(|id| id != &preview.key) { self.files_preview(cx, &id); }
            }
            Control::Download => {
                if self.files.page.as_ref().is_some_and(|p| p.busy.is_some()) { return; }
                let key = preview.key.clone();
                self.files_download(cx, &key);
            }
            Control::Details => preview.details = !preview.details,
            Control::ZoomIn if preview.image() => preview.zoom = (preview.zoom * 1.25).min(8.0),
            Control::ZoomOut if preview.image() => preview.zoom = (preview.zoom / 1.25).max(0.25),
            Control::Fit => preview.zoom = 1.0,
            Control::Rotate => if let Some(Shown::Image(image)) = preview.shown.as_mut() {
                *image = Arc::new(image::imageops::rotate90(image.as_ref()));
            },
            _ => {}
        }
    }
}
