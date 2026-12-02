//! The window's side of the Files view (Bulwark files-app) and of the composer's "Attach from
//! Files" picker (Bulwark file-picker-dialog): loading the file storage (`files::fetch_nodes`,
//! FileNode/query + FileNode/get of every account with `urn:ietf:params:jmap:filenode`), the
//! quota line (`Client::files_quota`), the workers for upload (streamed from disk), download
//! (streamed to disk), new folder, rename, move, delete and restore, the demo's files, and the
//! `files` automation command. The page itself is `ui::files_page`.

use super::*;
use crate::files;
use crate::ui::files_page::{self, Act, Page};

const CAP: &str = "urn:ietf:params:jmap:filenode";

/// The Files view's and the picker's state.
#[derive(Default)]
pub(super) struct FilesUi {
    pub page: Option<Page>,
    /// The composer's "Attach from Files" picker, drawn over the composer.
    pub picker: Option<Page>,
    loaded: bool,
    loading: bool,
    /// The server has no file storage: the view says so.
    no_storage: bool,
    error: Option<String>,
    quota: Option<String>,
    /// The drive's (used, total) for the sidebar's meter.
    quota_raw: Option<(u64, u64)>,
    separate_quota: bool,
    /// A reload was asked for while one ran.
    again: bool,
    search_file: Option<(String, String)>,
}

impl Shell {
    /// Another session or account: nothing of the last one's files is kept.
    pub(super) fn files_reset(&mut self) {
        files::reset();
        let view = self.files.page.is_some();
        self.files = FilesUi::default();
        if view { self.files.page = Some(Page::new(false)); }
    }

    /// The rail's Files.
    pub(super) fn open_files(&mut self) {
        self.leave_settings();
        self.view = RailItem::Files;
        self.search.clear();
        self.status.clear();
        if self.files.page.is_none() { self.files.page = Some(Page::new(false)); }
        if let Some(p) = self.files.page.as_mut() { p.query.clear(); }
        self.files_load(!crate::livesync::push_supported(crate::livesync::View::Files));
        self.focus.focus(Fid::Files);
    }

    pub(super) fn open_global_file(&mut self, id: String, place: String) {
        self.open_files();
        self.files.search_file = Some((id, place));
        self.select_global_file();
    }

    fn select_global_file(&mut self) {
        if !self.files.loaded || self.view != RailItem::Files { return; }
        let Some((id, place)) = self.files.search_file.take() else { return };
        if let Some(page) = self.files.page.as_mut() {
            page.open(&place);
            if id != place {
                page.sel = page.rows.iter().position(|row| row.id == id);
                page.details = page.sel.is_some();
            }
        }
    }

    /// The composer's "From Files".
    pub(super) fn open_file_picker(&mut self, cx: &mut Cx<'_, Msg>) {
        if !matches!(self.session, Session::Live { .. } | Session::Demo { .. }) { return cx.request_redraw_all(); }
        self.status.clear();
        self.files.picker = Some(Page::new(true));
        self.files_load(false);
        if self.files.no_storage {
            self.files.picker = None;
            if let Some(k) = self.composer.as_mut() { k.note = "This server has no file storage.".into(); k.note_error = true; }
        } else {
            self.focus.focus(Fid::Files);
        }
        cx.request_redraw_all();
    }

    /// Refresh a loaded tree (also used by search), or queue one refresh behind its first read.
    pub(super) fn files_pushed(&mut self) {
        if self.files.loaded || self.files.loading || self.view == RailItem::Files || self.files.picker.is_some() {
            self.files_load(true);
        }
    }

    /// Reads the file storage (once, or `again`), then shows it.
    pub(super) fn files_load(&mut self, again: bool) {
        match &self.session {
            // the demo's artificial delay (`MDMAIL_DEMO_LATENCY_MS`): the files come after it, as a server's would
            Session::Demo { account } if !self.files.loaded && !super::preload::demo_latency().is_zero() => {
                if !self.files.loading {
                    self.files.loading = true;
                    let (account, lat) = (*account, super::preload::demo_latency());
                    std::thread::spawn(move || {
                        std::thread::sleep(lat);
                        post::hop(move |sh, cx| {
                            sh.files.loading = false;
                            match demo::files(account) {
                                Some(nodes) => {
                                    files::install(nodes, &format!("demo{account}"));
                                    sh.files.loaded = true;
                                    sh.files.quota = files_page::quota_line(demo::files_quota(account));
                                    sh.files.quota_raw = demo::files_quota(account);
                                }
                                None => sh.files.no_storage = true,
                            }
                            sh.files_refresh();
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            Session::Demo { account } => {
                match demo::files(*account) {
                    Some(nodes) => {
                        if !self.files.loaded { files::install(nodes, &format!("demo{account}")); }
                        self.files.loaded = true;
                        self.files.quota = files_page::quota_line(demo::files_quota(*account));
                        self.files.quota_raw = demo::files_quota(*account);
                    }
                    None => self.files.no_storage = true,
                }
            }
            Session::Live { client, .. } => {
                if !client.has(CAP) { self.files.no_storage = true; }
                // a reload asked while one runs: read again once it lands (it may predate the change)
                else if self.files.loading { if again { self.files.again = true; } }
                else if again || !self.files.loaded {
                    self.files.loading = true;
                    let c = client.clone();
                    std::thread::spawn(move || {
                        let res = files::fetch_nodes(&c);
                        let quota = c.files_quota().ok().flatten();
                        post::hop(move |sh, cx| {
                            if !sh.is_live(&c) { return; }
                            sh.files.loading = false;
                            match res {
                                Ok(l) => { files::store(l); sh.files.loaded = true; sh.files.error = None; }
                                Err(e) => sh.files.error = Some(e),
                            }
                            sh.files.quota_raw = quota.map(|(amount, _)| amount);
                            sh.files.separate_quota = quota.is_some_and(|(_, separate)| separate);
                            sh.files.quota = quota.and_then(|(amount, separate)| {
                                let line = files_page::quota_line(Some(amount))?;
                                Some(if separate { format!("Files storage: {line}") } else { line })
                            });
                            sh.files_refresh();
                            if std::mem::take(&mut sh.files.again) { sh.files_load(true); }
                            cx.request_redraw_all();
                        });
                    });
                }
            }
            _ => {}
        }
        self.files_refresh();
    }

    /// The pages read the nodes held in memory again.
    fn files_refresh(&mut self) {
        let note = if self.files.no_storage {
            Some("This server has no file storage. Files needs a server with JMAP file storage (FileNode), such as Stalwart with it turned on.".to_string())
        } else if let Some(e) = &self.files.error.clone().filter(|_| !self.files.loaded) {
            Some(format!("Could not load the files: {e}"))
        } else { None };
        // not loaded and nothing to say: the table shows its skeleton, not words
        let loading = note.is_none() && !self.files.loaded;
        let quota = self.files.quota.clone();
        let raw = self.files.quota_raw;
        for p in [self.files.page.as_mut(), self.files.picker.as_mut()].into_iter().flatten() {
            p.note = note.clone();
            p.loading = loading;
            p.quota = quota.clone();
            p.meter = raw;
            p.separate_quota = self.files.separate_quota;
            p.refresh();
        }
        self.select_global_file();
    }

    /// A change went through (or failed): the status, then the storage read again (the demo's
    /// nodes are already changed).
    fn files_done(&mut self, cx: &mut Cx<'_, Msg>, said: String) {
        if let Some(p) = self.files.page.as_mut() { p.busy = None; }
        self.status = said;
        if matches!(self.session, Session::Live { .. }) { self.files_load(true); } else { self.files_refresh(); }
        cx.request_redraw_all();
    }

    /// Runs a FileNode/set (account, arguments) off the UI thread, or on the demo's nodes.
    fn files_set(&mut self, cx: &mut Cx<'_, Msg>, plan: Option<(String, Value)>, ok: String) {
        let Some((acc, args)) = plan else { return self.files_done(cx, "That item is no longer there.".into()) };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = files::node_set(&c, &acc, args);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, res.map(|_| ok).unwrap_or_else(|e| format!("Failed: {e}"))); } });
                });
            }
            _ => { demo_set(&args); self.files_done(cx, ok); }
        }
    }

    fn files_act(&mut self, cx: &mut Cx<'_, Msg>, a: Act) {
        let name_of = |k: &str| files::node(k).and_then(|n| n["name"].as_str().map(String::from)).unwrap_or_default();
        match a {
            Act::None | Act::Unused => return,
            Act::Redraw => {}
            Act::Menu(anchor, entries) => return self.files_menu(cx, anchor, entries),
            Act::Say(s) => self.status = s,
            Act::Refresh => { self.status.clear(); self.files_load(true); }
            Act::Upload => self.files_upload(cx),
            Act::Download(k) => self.files_download(cx, &k),
            Act::Open(k) => {
                let Some(n) = files::node(&k) else { return };
                // the name as it is written to disk (bidi marks and bad characters gone), so
                // the check sees the type Windows will see
                let name = crate::attachments::safe_file_name(&name_of(&k));
                let (acc, blob, mime) = (files::acc_of(&n), n["blobId"].as_str().unwrap_or("").to_string(), files::mime(&n));
                match &self.session {
                    // a type Windows runs is never opened from here: saved only
                    _ if crate::platform::risky_attachment(&name) => self.status = format!("{name} could run code: download it instead."),
                    Session::Live { client, .. } => {
                        files::note_recent(&k);
                        self.status = format!("Opening {name}\u{2026}");
                        let c = client.clone();
                        std::thread::spawn(move || {
                            let res = open_copy(&name, |out| c.download_to(&acc, &blob, &name, &mime, out).map(|_| ()));
                            post::hop(move |sh, cx| {
                                if !sh.is_live(&c) { return; }
                                match res {
                                    Ok(p) => { crate::oauth::open_browser(&p.to_string_lossy()); sh.status.clear(); }
                                    Err(e) => sh.status = format!("Could not open {name}: {e}"),
                                }
                                cx.request_redraw_all();
                            });
                        });
                    }
                    _ => {
                        let res = open_copy(&name, |out| out.write_all(&demo::blob_bytes(&blob, &name)).map_err(|e| e.to_string()));
                        self.status = match res { Ok(_) => format!("Demo: {name} was written to the temp folder; it is not opened."), Err(e) => format!("Could not open {name}: {e}") };
                    }
                }
            }
            Act::NewFolder(name) => {
                let cwd = self.files.page.as_ref().map(|p| p.cwd.clone()).unwrap_or_default();
                match files::new_folder_plan(&cwd, &name) {
                    Err(e) => self.status = e,
                    Ok((draft, acc, parent, name)) => {
                        let node = if draft { json!({"@type": "Directory", "parentId": parent, "name": name}) } else { json!({"parentId": parent, "name": name}) };
                        let ok = format!("Made the folder {name}");
                        self.files_set(cx, Some((acc, json!({"create": {"n": node}, "onExists": "rename"}))), ok);
                    }
                }
            }
            Act::Rename(k, name) => {
                let plan = files::node(&k).map(|n| (files::acc_of(&n), json!({"update": {files::raw_id(&n): {"name": name}}})));
                self.files_set(cx, plan, format!("Renamed to {name}"));
            }
            Act::Move(k, dest) => {
                let to = if dest.is_empty() { "My files".to_string() } else { name_of(&dest) };
                let what = name_of(&k);
                self.files_set(cx, files::move_plan(&k, &dest), format!("Moved {what} to {to}"));
            }
            Act::Restore(k) => { let what = name_of(&k); self.files_set(cx, files::restore_plan(&k), format!("Restored {what}")); }
            Act::Delete(k) if files::deletes_permanently(&k) => self.files_delete(cx, &k, true),
            Act::Delete(k) => self.ask_open(super::folder_menu::Ask::File(k)),
            Act::Attach(keys) => self.files_attach(cx, keys),
            Act::Cancel => { self.files.picker = None; self.focus.focus(Fid::Comp(super::super::composer::Part::Body)); }
        }
        cx.request_redraw_all();
    }

    pub(super) fn files_delete(&mut self, cx: &mut Cx<'_, Msg>, k: &str, permanent: bool) {
        let name = files::node(k).and_then(|n| n["name"].as_str().map(String::from)).unwrap_or_default();
        let gone = files::deletes_permanently(k);
        if permanent != gone { return self.files_done(cx, "The item changed. Review it and try again.".into()); }
        let ok = if gone { format!("Deleted {name} for good") } else { format!("Moved {name} to Trash") };
        match &self.session {
            Session::Live { client, .. } => {
                let Some(op) = files::delete_op(k) else { return };
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = files::delete(&c, &op);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, res.map(|_| ok).unwrap_or_else(|e| format!("Could not delete {name}: {e}"))); } });
                });
            }
            _ => {
                let Some(n) = files::node(k) else { return };
                let id = files::raw_id(&n);
                if gone { demo_set(&json!({"destroy": [id]})); } else {
                    let trash = files::with_nodes(|ns| ns.iter().find(|x| x["name"] == files::TRASH_NAME && x["parentId"].is_null()).map(files::raw_id));
                    let trash = trash.unwrap_or_else(|| { demo_set(&json!({"create": {"t": {"@type": "Directory", "parentId": null, "name": files::TRASH_NAME}}})); "demo-new-t".into() });
                    demo_set(&json!({"update": {id: {"parentId": trash}}}));
                }
                self.files_done(cx, ok);
            }
        }
    }

    /// Upload: files from the picker, each streamed from disk into the folder on screen (a name
    /// taken already gets a number, Bulwark's "keep both").
    fn files_upload(&mut self, cx: &mut Cx<'_, Msg>) {
        let cwd = self.files.page.as_ref().map(|p| p.cwd.clone()).unwrap_or_default();
        if let Err(e) = crate::files_x::no_trash(&cwd) { self.status = e; return; }
        let Some(picked) = crate::automation::pick_files().filter(|f| !f.is_empty()) else { return };
        let n = picked.len();
        match &self.session {
            Session::Live { client, .. } => {
                let job = crate::files_x::Job::Files(picked);
                let choices = std::collections::HashMap::new();
                let t = match crate::files_x::upload_target(&job, &cwd, &choices) { Ok(t) => t, Err(e) => { self.status = e; return; } };
                if let Some(p) = self.files.page.as_mut() { p.busy = Some(if n == 1 { "Uploading 1 file\u{2026}".into() } else { format!("Uploading {n} files\u{2026}") }); }
                let c = client.clone();
                std::thread::spawn(move || {
                    let said = crate::files_x::run_upload(&c, &t, job, &choices);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, said); } });
                });
            }
            _ => {
                let (_, parent) = files::target(&cwd);
                let mut create = serde_json::Map::new();
                let mut used = crate::files_x::taken_names(&files::children(&cwd));
                for (i, f) in picked.iter().enumerate() {
                    let name = f.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                    // a name taken already gets a number, as the server path does
                    let name = crate::files_x::numbered_name(&name, &used);
                    used.insert(name.clone());
                    let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                    create.insert(format!("u{i}"), json!({"@type": "File", "parentId": parent, "name": name, "blobId": "demo-upload", "size": size, "mediaType": crate::compose::mime_for(&name)}));
                }
                demo_set(&json!({"create": create}));
                self.files_done(cx, if n == 1 { "Uploaded 1 file".into() } else { format!("Uploaded {n} files") });
            }
        }
    }

    /// Download: saved where the user says, streamed into a part file beside it and moved into
    /// place once whole; marked as from the internet.
    fn files_download(&mut self, cx: &mut Cx<'_, Msg>, k: &str) {
        let Some(n) = files::node(k) else { return };
        let name = crate::sanitize_name(n["name"].as_str().unwrap_or("file"));
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let exts: Vec<&str> = if ext.is_empty() { vec![] } else { vec![ext.as_str()] };
        let Some(path) = crate::automation::save_file(&name, "File", &exts) else { self.status = "Download cancelled".into(); return };
        let blob = n["blobId"].as_str().unwrap_or("").to_string();
        let (acc, mime) = (files::acc_of(&n), files::mime(&n));
        files::note_recent(k);
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                if let Some(p) = self.files.page.as_mut() { p.busy = Some(format!("Downloading {name}\u{2026}")); }
                std::thread::spawn(move || {
                    let res = save_blob(&c, &acc, &blob, &name, &mime, &path);
                    post::hop(move |sh, cx| { if sh.is_live(&c) { sh.files_done(cx, res.map(|_| format!("Saved {}", path.display())).unwrap_or_else(|e| format!("Could not save {name}: {e}"))); } });
                });
            }
            _ => {
                let res = crate::platform::save_from_internet(&path, &demo::blob_bytes(&blob, &name));
                self.status = match res { Ok(()) => format!("Saved {}", path.display()), Err(e) => format!("Could not save {name}: {e}") };
                if let Some(p) = self.files.page.as_mut() { p.busy = None; }
            }
        }
        cx.request_redraw_all();
    }

    /// The picker's Attach: each file's blob goes on the message as it is (no download, no
    /// upload); a file of another account (shared with the user) is copied into the mail
    /// account first (Blob/copy, RFC 8620 §6.3), as Bulwark copies a part of another login.
    fn files_attach(&mut self, cx: &mut Cx<'_, Msg>, keys: Vec<String>) {
        self.files.picker = None;
        self.focus.focus(Fid::Comp(super::super::composer::Part::Body));
        let picked: Vec<Value> = keys.iter().filter_map(|k| files::node(k)).filter(|n| !files::is_dir(n) && n["blobId"].is_string()).collect();
        if picked.is_empty() { return; }
        let att = |n: &Value, blob: String| crate::jmap::Attachment {
            blob_id: blob,
            name: n["name"].as_str().unwrap_or("file").to_string(),
            mime: files::mime(n),
            size: n["size"].as_u64().unwrap_or(0) as usize,
        };
        match &self.session {
            Session::Live { client, .. } => {
                let c = client.clone();
                let gen = crate::autosave::gen();
                if let Some(k) = self.composer.as_mut() { k.note = "Attaching\u{2026}".into(); k.note_error = false; }
                self.dock.upload_started(gen);
                std::thread::spawn(move || {
                    let mut atts = vec![];
                    let mut err = None;
                    for n in &picked {
                        let blob = n["blobId"].as_str().unwrap_or("").to_string();
                        let from = files::acc_of(n);
                        let res = match crate::reader::blob_copy_request(&from, &c.account, &blob) {
                            None => Ok(blob.clone()),
                            Some(req) => c.call(req).and_then(|r| crate::reader::copied_blob(&Value::from(r), &blob)),
                        };
                        match res { Ok(b) => atts.push(att(n, b)), Err(e) => { err = Some(format!("{}: {e}", n["name"].as_str().unwrap_or(""))); break; } }
                    }
                    post::hop(move |sh, cx| {
                        // into the composer it was picked for, open or parked (`window/dock.rs`)
                        if !sh.is_live(&c) { return; }
                        sh.attachments_landed(cx, gen, atts, err);
                    });
                });
            }
            _ => crate::compose::add_attachments(picked.iter().map(|n| att(n, n["blobId"].as_str().unwrap_or("demo").to_string())).collect()),
        }
        cx.request_redraw_all();
    }

    /// The picker's rect, over the composer.
    fn picker_rect(&self, f: &Frame) -> Rect {
        let c = f.content;
        let w = (c.w - 48.0).clamp(0.0, 760.0);
        let h = (c.h - 48.0).clamp(0.0, 560.0);
        Rect::new((c.cx() - w / 2.0).round(), (c.cy() - h / 2.0).round(), w, h)
    }

    /// The Files view's and the picker's events; false for what is not theirs.
    pub(super) fn files_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        // the picker goes with the composer it was opened for
        if self.composer.is_none() { self.files.picker = None; }
        let f = self.frame(cx);
        let (area, picker) = if self.files.picker.is_some() && self.view == RailItem::Mail && self.composer.is_some() {
            (self.picker_rect(&f), true)
        } else if self.view == RailItem::Files && self.files.page.is_some() {
            // the sidebar is the page's too (folded, the strip's unfold button stays the shell's)
            let side = if self.folded() { f.content } else { f.side };
            (Rect::new(side.x, f.content.y, f.content.right() - side.x, f.content.h), false)
        } else { return false };
        let folded = self.folded();
        let keys_here = picker || self.focus.focused() == Some(Fid::Files);
        let side_keys = !picker && self.focus.focused() == Some(Fid::FilesSide);
        let page = if picker { self.files.picker.as_mut().unwrap() } else { self.files.page.as_mut().unwrap() };
        // the name field's edit menu, drag and Shift+F10 (`ui::textin`)
        if crate::ui::textin::before(cx, page, keys_here, event) { cx.request_redraw_all(); return true; }
        let act = match *event {
            Event::PointerMove { x, y } => {
                if page.pointer_move(x, y) { cx.request_redraw_all(); }
                // the picker is modal over the content
                let mine = area.contains(x, y) || (picker && f.content.contains(x, y));
                if mine { cx.set_cursor(crate::ui::textin::cursor(page, x, y).unwrap_or(Cursor::Default)); }
                return mine;
            }
            Event::Press { x, y, button: Button::Left, clicks } if area.contains(x, y) => {
                self.status.clear();
                // a press in the sidebar gives it the keyboard (it is a stop of its own)
                let to_side = !picker && !folded && f.side.contains(x, y);
                self.focus.focus(if to_side { Fid::FilesSide } else { Fid::Files });
                self.focus.pointer_used();
                // a press on the name being typed puts its caret there
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                let a = page.press(x, y, clicks.min(3) as u8);
                crate::ui::textin::after_press(cx, page, at, true, event);
                a
            }
            // a right press on the name: its edit menu
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) && crate::ui::textin::Fields::text_at(&*page, x, y).is_some() => {
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                let at = crate::ui::textin::Fields::text_at(&*page, x, y);
                crate::ui::textin::after_press(cx, page, at, true, event);
                Act::Redraw
            }
            // a press beside the picker closes it (as Bulwark's dialog backdrop)
            Event::Press { x, y, .. } if picker && f.content.contains(x, y) && !area.contains(x, y) => Act::Cancel,
            Event::Press { x, y, button: Button::Right, .. } if area.contains(x, y) && !picker => {
                self.focus.focus(Fid::Files);
                self.focus.pointer_used();
                page.context(x, y)
            }
            Event::Press { x, y, .. } if area.contains(x, y) => return true,
            Event::Release { x, y, button: Button::Left } => {
                let a = page.release(x, y);
                if a == Act::None && !area.contains(x, y) { return false; }
                a
            }
            Event::Wheel { dy, .. } if area.contains(self.pointer.0, self.pointer.1) => {
                if page.wheel(-dy) { cx.request_redraw_all(); }
                return true;
            }
            Event::Key(ref k) if side_keys => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                page.side_key(&name, k.mods)
            }
            Event::Key(ref k) if keys_here => {
                let Some(name) = k.name.clone() else { return false };
                if matches!(name, KeyName::F(6)) { return false; }
                if name == KeyName::Delete && k.repeat && page.confirm.is_some() { return true; }
                if name == KeyName::Escape && !self.status.is_empty() && !picker {
                    page.confirm = None;
                    self.status.clear();
                    cx.request_redraw_all();
                    return true;
                }
                page.key(&name, k.mods, k.text.as_deref())
            }
            Event::Text(ref t) if keys_here => {
                let Some(c) = t.chars().next() else { return true };
                page.key(&KeyName::Char(c), Mods::default(), Some(t))
            }
            _ => return false,
        };
        if act == Act::Unused { return picker; }
        self.files_act(cx, act);
        true
    }

    /// A menu of the page's tools (the details' More, the sort button, a right click).
    fn files_menu(&mut self, cx: &mut Cx<'_, Msg>, anchor: Rect, entries: Vec<files_page::MenuEntry>) {
        if entries.is_empty() { return; }
        let items: Vec<MarkedItem<Pick>> = entries.into_iter().map(|e| {
            let mut it = Item::new(Pick::File(e.tool), e.label).checked(e.checked);
            if e.sep { it = it.sep(); }
            if e.danger { it.danger() } else { it.into() }
        }).collect();
        let mut m = Menu::new_marked(items, anchor.x, anchor.bottom(), false).min_width(200.0);
        if anchor.w > 0.0 { m = m.around(anchor); }
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// A tool chosen in a menu of the page's.
    pub(super) fn files_tool(&mut self, cx: &mut Cx<'_, Msg>, t: files_page::Tool) {
        let act = match self.files.page.as_mut() { Some(p) => p.tool(t), None => return };
        self.files_act(cx, act);
        cx.request_redraw_all();
    }

    /// The Files view in the content area.
    pub(super) fn draw_files(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        let pal = self.col.pal;
        let m = self.m;
        let on = focused && self.focus.is_focused(Fid::Files);
        // another account or session since the last load (its files were dropped)
        if !self.files.loaded && !self.files.loading && !self.files.no_storage && self.files.error.is_none() { self.files_load(false); }
        let side = if self.folded() { Rect::default() } else { f.side };
        if let Some(page) = self.files.page.as_mut() { page.side_on = focused && self.focus.is_focused(Fid::FilesSide); page.draw(p, &pal, side, f.content, &m, on); }
        self.draw_files_status(p, f);
    }

    /// The picker over the composer.
    pub(super) fn draw_files_picker(&mut self, p: &mut Painter, f: &Frame, focused: bool) {
        let pal = self.col.pal;
        let m = self.m;
        let r = self.picker_rect(f);
        p.fill_a(f.content, [0, 0, 0], 0.35);
        crate::ui::elevation::high(p, r, 10.0, pal.dark);
        let clip = p.clip(r);
        if let Some(page) = self.files.picker.as_mut() { page.draw_pick(p, &pal, r, m.text, m.text_small, focused); }
        p.restore(clip);
        p.frame(Rect::new(r.x, r.y, r.w, 1.0), 0.0, pal.line, pal.line);
    }

    fn draw_files_status(&mut self, p: &mut Painter, f: &Frame) {
        if self.status.is_empty() { return; }
        let pal = self.col.pal;
        let m = self.m;
        let w = (p.measure(Face::Ui, m.text_small, &self.status) + 28.0).min(f.content.w - 24.0);
        let r = Rect::new((f.content.cx() - w / 2.0).round(), f.content.bottom() - 74.0, w, 30.0);
        crate::ui::elevation::low(p, r, 6.0, pal.dark);
        p.frame(r, 6.0, pal.popup, pal.line);
        p.text_center(Face::Ui, m.text_small, r, &self.status, pal.text);
    }

    /// `files open|state|rows|cd KEY|up|select N|tool NAME|name TEXT|enter|target N|pick N|picker`
    /// for the automation channel (the picker's commands act on the picker while it is open).
    pub(super) fn files_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let (sub, arg) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        if self.signed_out() { return "error signed out".into(); }
        if sub == "open" || (self.view != RailItem::Files && self.files.picker.is_none()) {
            if sub != "open" { return "error the Files view is not open (files open)".into(); }
            self.open_files();
            cx.request_redraw_all();
        }
        let picker = self.files.picker.is_some() && self.view == RailItem::Mail;
        let page = if picker { self.files.picker.as_mut() } else { self.files.page.as_mut() };
        let Some(page) = page else { return "error no page".into() };
        let act = match sub {
            "open" | "state" => {
                return json!({"picker": picker, "cwd": page.cwd, "crumbs": page.crumbs.iter().map(|c| c.1.clone()).collect::<Vec<_>>(),
                    "rows": page.rows.len(), "sel": page.sel, "picked": page.picked, "note": page.note, "quota": page.quota, "busy": page.busy,
                    "editing": page.edit.as_ref().map(|e| e.field.text().to_string()), "moving": page.moving.as_ref().map(|m| m.1.iter().map(|t| t.1.trim().to_string()).collect::<Vec<_>>()),
                    "tools": page.tools().iter().map(|t| t.label()).collect::<Vec<_>>(), "status": self.status}).to_string();
            }
            "rows" => return page.rows.iter().enumerate().map(|(i, r)| format!("{i} {} {} {} {}", if r.folder { "dir" } else { "file" }, r.id, if r.size.is_empty() { "-" } else { &r.size }, r.name)).collect::<Vec<_>>().join(" | "),
            "cd" => { page.open(arg); Act::Redraw }
            "view" => { page.grid = arg == "grid"; Act::Redraw }
            "details" => { page.details = arg != "off"; Act::Redraw }
            "up" => page.up(),
            "select" => { match arg.parse::<usize>().ok().filter(|i| *i < page.rows.len()) { Some(i) => { page.sel = Some(i); Act::Redraw } None => return "error no such row".into() } }
            "activate" => match page.sel { Some(i) => page.activate(i), None => return "error nothing selected".into() },
            "tool" => match files_page::Tool::parse(arg) { Some(t) => page.tool(t), None => return "error no such tool".into() },
            "name" => match page.edit.as_mut() { Some(e) => { e.field.field_mut().set_text(arg); Act::Redraw } None => return "error no name is being typed".into() },
            "enter" => page.commit_edit(),
            "target" => {
                let Some((k, t)) = page.moving.take() else { return "error not moving".into() };
                match arg.parse::<usize>().ok().and_then(|i| t.get(i)) { Some((d, _)) => Act::Move(k, d.clone()), None => return "error no such folder".into() }
            }
            "pick" => match arg.parse::<usize>() { Ok(i) => { page.toggle_pick(i); Act::Redraw } Err(_) => return "usage: files pick N".into() },
            // the press of a drawn tool (after a frame), as the pointer would
            "press" => {
                let Some(t) = files_page::Tool::parse(arg) else { return "error no such tool".into() };
                let Some(r) = page.rect_of(files_page::Hit::Tool(t)) else { return "error not drawn".into() };
                page.press(r.cx(), r.cy(), 1);
                page.release(r.cx(), r.cy())
            }
            _ => return "usage: files open|view grid|list|details on|off|state|rows|cd KEY|up|select N|activate|tool NAME|press NAME|name TEXT|enter|target N|pick N".into(),
        };
        self.files_act(cx, act);
        cx.request_redraw_all();
        format!("ok {}", self.status)
    }
}

/// Saves a blob at `path`, streamed into a part file beside it and moved over it once whole
/// (a failure never leaves half a file, nor destroys the file chosen to be replaced).
fn save_blob(c: &jmap::Client, acc: &str, blob: &str, name: &str, mime: &str, path: &std::path::Path) -> Result<(), String> {
    let (part, file) = crate::files_x::create_part(path).map_err(|e| e.to_string())?;
    // the part file goes on any way out but the rename (an error, a panic)
    let mut guard = crate::files_x::PartGuard { part, keep: false };
    let mut out = std::io::BufWriter::new(file);
    c.download_to(acc, blob, name, mime, &mut out)
        .and_then(|_| out.into_inner().map_err(|e| e.to_string()))
        .and_then(|f| f.sync_all().map_err(|e| e.to_string()))
        .and_then(|_| std::fs::rename(&guard.part, path).map_err(|e| e.to_string()))?;
    guard.keep = true;
    let _ = crate::platform::mark_from_internet(path);
    Ok(())
}

/// A file to open: written by `fill` into its own new folder under the mail temp folder (no
/// other copy is overwritten), streamed, and marked as from the internet. A file that could
/// run code and cannot be marked is not kept (as `open_att_confirmed`).
fn open_copy(name: &str, fill: impl FnOnce(&mut dyn std::io::Write) -> Result<(), String>) -> Result<std::path::PathBuf, String> {
    let dir = crate::platform::fresh_open_dir().map_err(|e| e.to_string())?;
    let path = dir.join(name);
    let res = (|| {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
        let mut out = std::io::BufWriter::new(file);
        fill(&mut out)?;
        out.into_inner().map_err(|e| e.to_string())?;
        if let Err(e) = crate::platform::mark_from_internet(&path) {
            if crate::platform::risky_attachment(name) { return Err(format!("the file could not be marked as downloaded: {e}")); }
        }
        Ok(())
    })();
    match res { Ok(()) => Ok(path), Err(e) => { let _ = std::fs::remove_dir_all(&dir); Err(e) } }
}

/// The demo: a FileNode/set's arguments applied to the nodes held in memory (what the server
/// would do): `create` (ids "demo-new-<creation id>"), `update` (merged), `destroy` (with
/// everything below).
fn demo_set(args: &Value) {
    files::edit_nodes(|nodes, acc| {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if let Some(c) = args["create"].as_object() {
            for (cid, n) in c {
                let mut n = n.clone();
                n["id"] = json!(format!("demo-new-{cid}"));
                if n["@type"] == "File" && n["blobId"].is_string() { n["blobId"] = json!(format!("demo-new-{cid}")); }
                n["modified"] = json!(now);
                let id = n["id"].as_str().unwrap_or("").to_string();
                // a creation id met again (the demo makes "n" each time): the next free one
                let mut k = 2;
                let mut fresh = id.clone();
                while nodes.iter().any(|x| files::raw_id(x) == fresh) { fresh = format!("{id}-{k}"); k += 1; }
                n["id"] = json!(fresh);
                nodes.push(files::prepared(n, acc));
            }
        }
        if let Some(u) = args["update"].as_object() {
            for (id, patch) in u {
                let Some(n) = nodes.iter_mut().find(|n| files::raw_id(n) == *id) else { continue };
                for (k, v) in patch.as_object().into_iter().flatten() { n[k] = v.clone(); }
                n["modified"] = json!(now);
            }
        }
        if let Some(d) = args["destroy"].as_array() {
            let mut gone: std::collections::HashSet<String> = d.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            loop {
                let before = gone.len();
                for n in nodes.iter() { if n["parentId"].as_str().is_some_and(|p| gone.contains(p)) { gone.insert(files::raw_id(n)); } }
                if gone.len() == before { break; }
            }
            nodes.retain(|n| !gone.contains(&files::raw_id(n)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_applies_a_set_as_the_server_would() {
        files::install(demo::files(0).unwrap(), "demo0");
        demo_set(&json!({"create": {"n": {"@type": "Directory", "parentId": null, "name": "New"}}}));
        demo_set(&json!({"create": {"n": {"@type": "Directory", "parentId": null, "name": "Newer"}}}));
        assert!(files::node("demo-new-n").is_some() && files::node("demo-new-n-2").is_some());
        demo_set(&json!({"update": {"ff-3": {"name": "todo.txt", "parentId": "demo-new-n"}}}));
        assert_eq!(files::node("ff-3").unwrap()["name"], "todo.txt");
        demo_set(&json!({"destroy": ["demo-new-n"]}));
        assert!(files::node("ff-3").is_none(), "what was inside goes with the folder");
    }

    #[test]
    fn the_demo_accounts_have_files_an_empty_drive_and_no_storage() {
        assert!(demo::files(0).is_some_and(|f| f.len() > 5));
        assert_eq!(demo::files(1), Some(vec![]));
        assert_eq!(demo::files(2), None);
        assert!(demo::files_quota(0).is_some() && demo::files_quota(2).is_none());
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    #[test]
    fn each_open_gets_its_own_marked_copy() {
        let a = open_copy("same.txt", |o| o.write_all(b"one").map_err(|e| e.to_string())).unwrap();
        let b = open_copy("same.txt", |o| o.write_all(b"two").map_err(|e| e.to_string())).unwrap();
        assert_ne!(a, b, "a copy open already is never overwritten");
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        // a failed fill leaves nothing behind
        let dir_count = |p: &std::path::Path| std::fs::read_dir(p.parent().unwrap().parent().unwrap()).unwrap().count();
        let before = dir_count(&a);
        assert!(open_copy("bad.txt", |_| Err("x".into())).is_err());
        assert_eq!(dir_count(&a), before);
        let _ = std::fs::remove_dir_all(a.parent().unwrap());
        let _ = std::fs::remove_dir_all(b.parent().unwrap());
    }
}
