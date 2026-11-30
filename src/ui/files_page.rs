//! The Files view (Bulwark files-app, file-browser, files-header) and the "Attach from Files"
//! picker (Bulwark file-picker-dialog): one page that draws a folder of the JMAP file storage
//! (`crate::files`, FileNode) in a rect. The window's side (workers, the server, the demo) is
//! `window/files_view.rs`; this module only draws, hit-tests and turns presses and keys into
//! [`Act`]s.
//!
//! Browse mode: the breadcrumb, a toolbar (Upload, New folder, Download, Rename, Move, Delete,
//! Trash / Restore, Refresh), the rows (name, size, modified), a quota line at the foot. Pick
//! mode: the same folders, files get a check box, and the toolbar is Attach (n) and Cancel; it
//! keeps its own folder, so the Files view's place is left alone (Bulwark).
//!
//! Public share links wait for the plugin system: [`public_link_available`] is the hook, and
//! the "Get public link" tool appears (and [`Act::PublicLink`] is sent) only when it says yes.

use super::icons;
use crate::files::{self, FileRow};
use mdshared_ui::controls::button;
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::theme::Palette;

const HEAD_H: f32 = 44.0;
const TOOL_H: f32 = 40.0;
const EDIT_H: f32 = 44.0;
const COLS_H: f32 = 26.0;
const ROW_H: f32 = 32.0;
const FOOT_H: f32 = 30.0;
const PAD: f32 = 16.0;

/// Whether a "Get public link" item is offered. Public links wait for the plugin system: a
/// plugin that can make them answers here (and the window handles [`Act::PublicLink`]).
pub fn public_link_available() -> bool { false }

/// A toolbar button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool { Upload, NewFolder, Download, Rename, Move, Delete, Trash, Restore, PublicLink, Refresh, Attach, Cancel }

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Upload => "Upload",
            Tool::NewFolder => "New folder",
            Tool::Download => "Download",
            Tool::Rename => "Rename",
            Tool::Move => "Move",
            Tool::Delete => "Delete",
            Tool::Trash => "Trash",
            Tool::Restore => "Restore",
            Tool::PublicLink => "Get public link",
            Tool::Refresh => "Refresh",
            Tool::Attach => "Attach",
            Tool::Cancel => "Cancel",
        }
    }
    pub fn parse(s: &str) -> Option<Tool> {
        [Tool::Upload, Tool::NewFolder, Tool::Download, Tool::Rename, Tool::Move, Tool::Delete, Tool::Trash, Tool::Restore, Tool::PublicLink, Tool::Refresh, Tool::Attach, Tool::Cancel]
            .into_iter().find(|t| t.label().eq_ignore_ascii_case(s) || format!("{t:?}").eq_ignore_ascii_case(s))
    }
}

/// What a press or a key asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Redraw,
    /// A key the page does not use.
    Unused,
    /// Pick files on disk and upload them into the folder on screen.
    Upload,
    /// Save a file where the user says.
    Download(String),
    /// Open a file in its program (a double click).
    Open(String),
    /// Make a folder of this name in the folder on screen.
    NewFolder(String),
    /// Rename node (key) to the name.
    Rename(String, String),
    /// Move node (key) into folder (key, "" = My files).
    Move(String, String),
    Delete(String),
    Restore(String),
    Refresh,
    PublicLink(String),
    /// Pick mode: attach these files (keys).
    Attach(Vec<String>),
    /// Pick mode: closed without a pick.
    Cancel,
    /// A line for the status.
    Say(String),
}

/// A name being typed: a new folder, or a rename of a node.
#[derive(Clone)]
pub struct Edit {
    pub rename: Option<String>,
    pub field: FramedField,
}

/// What the pointer can hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit { Tool(Tool), Crumb(usize), Row(usize), Check(usize), Target(usize), EditOk, EditCancel, Field }

pub struct Page {
    /// The picker (Attach from Files) rather than the Files view.
    pub pick: bool,
    /// The folder on screen (a key, "" = My files, or `files::TRASH_LOC`).
    pub cwd: String,
    pub rows: Vec<FileRow>,
    pub crumbs: Vec<(String, String)>,
    pub sel: Option<usize>,
    /// Pick mode: the files ticked (keys), across folders.
    pub picked: Vec<String>,
    pub edit: Option<Edit>,
    /// Moving a node: (its key, the folders it can go to as (key, label)).
    pub moving: Option<(String, Vec<(String, String)>)>,
    /// Shown instead of the rows: no file storage, loading, a failed load.
    pub note: Option<String>,
    /// The quota line, when the server reports one.
    pub quota: Option<String>,
    /// A running job ("Uploading…").
    pub busy: Option<String>,
    pub hover: Option<Hit>,
    scroll: f32,
    hits: Vec<(Hit, Rect)>,
    list_area: Rect,
    /// The pressed hit, acted on at the release over it (buttons).
    pressed: Option<Hit>,
    /// A delete for good asked about once (the key): the next Delete on it goes through.
    pub confirm: Option<String>,
    /// The keyboard's row in the Move list.
    pub move_at: usize,
}

impl Page {
    pub fn new(pick: bool) -> Page {
        Page { pick, cwd: String::new(), rows: vec![], crumbs: vec![], sel: None, picked: vec![], edit: None, moving: None,
            note: None, quota: None, busy: None, hover: None, scroll: 0.0, hits: vec![], list_area: Rect::default(), pressed: None, confirm: None, move_at: 0 }
    }

    /// Reads the folder on screen again from the nodes held in memory. A folder that went away
    /// falls back to My files.
    pub fn refresh(&mut self) {
        self.confirm = None;
        if !self.cwd.is_empty() && self.cwd != files::TRASH_LOC && files::node(&self.cwd).is_none_or(|n| !files::is_dir(&n)) { self.cwd.clear(); }
        if self.pick && self.cwd == files::TRASH_LOC { self.cwd.clear(); }
        let keep = self.sel.and_then(|i| self.rows.get(i)).map(|r| r.id.clone());
        let fs = crate::files_view::settings();
        let before = files::cwd();
        files::set_cwd(&self.cwd);
        let (rows, ..) = files::listing(&fs, (fs.sort_key, fs.sort_dir), "");
        self.crumbs = files::crumbs();
        // the other page's folder is left as it was
        files::set_cwd(&before);
        self.rows = rows;
        self.sel = keep.and_then(|k| self.rows.iter().position(|r| r.id == k));
        if self.pick { self.picked.retain(|k| files::node(k).is_some()); }
        if let Some((k, _)) = &self.moving { if files::node(k).is_none() { self.moving = None; } }
    }

    pub fn open(&mut self, key: &str) {
        self.cwd = key.to_string();
        self.sel = None;
        self.confirm = None;
        self.scroll = 0.0;
        self.edit = None;
        self.moving = None;
        self.refresh();
    }

    pub fn in_trash(&self) -> bool { self.cwd == files::TRASH_LOC }

    fn selected(&self) -> Option<&FileRow> { self.sel.and_then(|i| self.rows.get(i)) }

    /// The toolbar for the state the page is in.
    pub fn tools(&self) -> Vec<Tool> {
        if self.pick { return vec![Tool::Attach, Tool::Cancel]; }
        // nothing to act on: no file storage, a load running or failed
        if self.note.is_some() { return vec![Tool::Refresh]; }
        let sel = self.selected();
        let file = sel.is_some_and(|r| !r.folder);
        let mut v = vec![];
        if self.in_trash() {
            if sel.is_some() { v.extend([Tool::Restore, Tool::Delete]); }
        } else {
            v.extend([Tool::Upload, Tool::NewFolder]);
            if file { v.push(Tool::Download); }
            if sel.is_some() { v.extend([Tool::Rename, Tool::Move, Tool::Delete]); }
            if sel.is_some() && public_link_available() { v.push(Tool::PublicLink); }
        }
        v.extend([Tool::Trash, Tool::Refresh]);
        v
    }

    /// Runs a toolbar button.
    pub fn tool(&mut self, t: Tool) -> Act {
        let sel = self.selected().map(|r| (r.id.clone(), r.name.clone(), r.folder));
        if self.busy.is_some() && !matches!(t, Tool::Cancel | Tool::Trash | Tool::Refresh) {
            return Act::Say("Wait for the running job to finish.".into());
        }
        match (t, sel) {
            (Tool::Upload, _) if !self.in_trash() => Act::Upload,
            (Tool::NewFolder, _) if !self.in_trash() => { self.start_edit(None, ""); Act::Redraw }
            (Tool::Download, Some((k, _, false))) => Act::Download(k),
            (Tool::Rename, Some((k, name, _))) => { self.start_edit(Some(k), &name); Act::Redraw }
            (Tool::Move, Some((k, _, _))) => {
                let targets = files::move_targets(&k);
                if targets.is_empty() { return Act::Say("There is no other folder to move it to.".into()); }
                self.edit = None;
                self.moving = Some((k, targets));
                self.move_at = 0;
                self.scroll = 0.0;
                Act::Redraw
            }
            // gone for good (in the trash, a shared drive): asked first, the same press again confirms
            (Tool::Delete, Some((k, name, _))) if files::deletes_permanently(&k) && self.confirm.as_deref() != Some(k.as_str()) => {
                self.confirm = Some(k);
                Act::Say(format!("Delete \u{201c}{name}\u{201d} for good? Press Delete again to confirm."))
            }
            (Tool::Delete, Some((k, _, _))) => { self.confirm = None; Act::Delete(k) }
            (Tool::Restore, Some((k, _, _))) => Act::Restore(k),
            (Tool::PublicLink, Some((k, _, _))) if public_link_available() => Act::PublicLink(k),
            (Tool::Trash, _) => { if self.in_trash() { self.open("") } else { self.open(files::TRASH_LOC) } Act::Redraw }
            (Tool::Refresh, _) => Act::Refresh,
            (Tool::Attach, _) if self.picked.is_empty() => Act::Say("Tick the files to attach.".into()),
            (Tool::Attach, _) => Act::Attach(self.picked.clone()),
            (Tool::Cancel, _) if self.moving.is_some() => { self.moving = None; Act::Redraw }
            (Tool::Cancel, _) => Act::Cancel,
            _ => Act::None,
        }
    }

    fn start_edit(&mut self, rename: Option<String>, text: &str) {
        let mut field = FramedField::new().with_placeholder(if rename.is_some() { "New name" } else { "Folder name" });
        field.field_mut().set_text(text);
        field.field_mut().select_all();
        self.moving = None;
        self.edit = Some(Edit { rename, field });
    }

    /// Enter on the name: what it asks for (an empty name does nothing).
    pub fn commit_edit(&mut self) -> Act {
        let Some(e) = self.edit.as_ref() else { return Act::None };
        let name = e.field.text().trim().to_string();
        if name.is_empty() { return Act::Say("Type a name first.".into()); }
        let e = self.edit.take().unwrap();
        match e.rename {
            Some(k) if files::node(&k).is_some_and(|n| n["name"].as_str() == Some(name.as_str())) => Act::Redraw,
            Some(k) => Act::Rename(k, name),
            None => Act::NewFolder(name),
        }
    }

    /// Pick mode: tick or untick a file.
    pub fn toggle_pick(&mut self, i: usize) {
        let Some(r) = self.rows.get(i) else { return };
        if r.folder { return; }
        match self.picked.iter().position(|k| *k == r.id) { Some(at) => { self.picked.remove(at); } None => self.picked.push(r.id.clone()) }
    }

    /// Opens or acts on row `i` (Enter, a double click).
    pub fn activate(&mut self, i: usize) -> Act {
        let Some(r) = self.rows.get(i).cloned() else { return Act::None };
        if r.folder && !self.in_trash() { self.open(&r.id); return Act::Redraw; }
        if self.pick { self.toggle_pick(i); return Act::Redraw; }
        if r.folder || self.in_trash() { return Act::None; }
        Act::Open(r.id)
    }

    /// Up one folder (Backspace, Alt+Up).
    pub fn up(&mut self) -> Act {
        if self.cwd.is_empty() { return Act::None; }
        let parent = if self.in_trash() { String::new() } else { files::parent_of(&self.cwd).unwrap_or_default() };
        self.open(&parent);
        Act::Redraw
    }

    // ---------------- pointer ----------------

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    pub fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let h = self.hit(x, y);
        let changed = h != self.hover;
        self.hover = h;
        changed
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) -> Act {
        let h = self.hit(x, y);
        self.pressed = h;
        match h {
            Some(Hit::Row(i)) => {
                if self.sel != Some(i) { self.confirm = None; }
                self.sel = Some(i);
                if clicks >= 2 { return self.activate(i); }
                if self.pick && self.rows.get(i).is_some_and(|r| !r.folder) { self.toggle_pick(i); }
                Act::Redraw
            }
            Some(Hit::Check(i)) => { self.sel = Some(i); self.toggle_pick(i); Act::Redraw }
            Some(Hit::Field) => {
                if let Some(e) = self.edit.as_mut() { e.field.field_mut().select_all(); }
                Act::Redraw
            }
            Some(_) => Act::Redraw,
            None => Act::None,
        }
    }

    pub fn release(&mut self, x: f32, y: f32) -> Act {
        let Some(p) = self.pressed.take() else { return Act::None };
        if self.hit(x, y) != Some(p) { return Act::Redraw; }
        match p {
            Hit::Tool(t) => self.tool(t),
            Hit::Crumb(i) => { let k = self.crumbs.get(i).map(|c| c.0.clone()).unwrap_or_default(); self.open(&k); Act::Redraw }
            Hit::Target(i) => {
                let Some((k, targets)) = self.moving.take() else { return Act::None };
                match targets.get(i) { Some((dest, _)) => Act::Move(k, dest.clone()), None => Act::Redraw }
            }
            Hit::EditOk => self.commit_edit(),
            Hit::EditCancel => { self.edit = None; Act::Redraw }
            _ => Act::None,
        }
    }

    pub fn wheel(&mut self, dy: f32) -> bool {
        let n = self.moving.as_ref().map(|m| m.1.len()).unwrap_or(self.rows.len());
        let max = (n as f32 * ROW_H - self.list_area.h).max(0.0);
        let s = (self.scroll + dy).clamp(0.0, max);
        let changed = s != self.scroll;
        self.scroll = s;
        changed
    }

    fn reveal(&mut self) {
        let Some(i) = self.sel else { return };
        let top = i as f32 * ROW_H;
        if top < self.scroll { self.scroll = top; }
        let h = self.list_area.h.max(ROW_H);
        if top + ROW_H > self.scroll + h { self.scroll = top + ROW_H - h; }
    }

    // ---------------- keys ----------------

    pub fn key(&mut self, name: &KeyName, mods: Mods, typed: Option<&str>) -> Act {
        // a delete for good is confirmed only by the very next key
        if *name != KeyName::Delete { self.confirm = None; }
        if let Some(e) = self.edit.as_mut() {
            match name {
                KeyName::Enter => return self.commit_edit(),
                KeyName::Escape => { self.edit = None; return Act::Redraw; }
                _ => return match e.field.key(name, mods, typed, true, false) { field::Outcome::Unused => Act::None, _ => Act::Redraw },
            }
        }
        // the Move list has the keys while it is open (the rows under it are hidden)
        if let Some((k, targets)) = self.moving.as_ref() {
            let n = targets.len();
            return match name {
                KeyName::Escape => { self.moving = None; Act::Redraw }
                KeyName::Down if n > 0 => { self.move_at = (self.move_at + 1).min(n - 1); scroll_to(&mut self.scroll, self.list_area.h, self.move_at); Act::Redraw }
                KeyName::Up => { self.move_at = self.move_at.saturating_sub(1); scroll_to(&mut self.scroll, self.list_area.h, self.move_at); Act::Redraw }
                KeyName::Enter => match targets.get(self.move_at) { Some((d, _)) => { let a = Act::Move(k.clone(), d.clone()); self.moving = None; a } None => Act::None },
                _ => Act::None,
            };
        }
        if mods.ctrl || mods.alt && *name != KeyName::Up { return Act::Unused; }
        let n = self.rows.len();
        match name {
            KeyName::Down if n > 0 => { self.sel = Some(self.sel.map(|i| (i + 1).min(n - 1)).unwrap_or(0)); self.reveal(); Act::Redraw }
            KeyName::Up if mods.alt => self.up(),
            KeyName::Up if n > 0 => { self.sel = Some(self.sel.map(|i| i.saturating_sub(1)).unwrap_or(0)); self.reveal(); Act::Redraw }
            KeyName::Home if n > 0 => { self.sel = Some(0); self.reveal(); Act::Redraw }
            KeyName::End if n > 0 => { self.sel = Some(n - 1); self.reveal(); Act::Redraw }
            KeyName::Enter => self.sel.map(|i| self.activate(i)).unwrap_or(Act::None),
            KeyName::Space if self.pick => { if let Some(i) = self.sel { self.toggle_pick(i); } Act::Redraw }
            KeyName::Backspace => self.up(),
            KeyName::F(2) if !self.pick && !self.in_trash() => self.tool(Tool::Rename),
            KeyName::Delete if !self.pick => self.tool(Tool::Delete),
            KeyName::F(5) => Act::Refresh,
            KeyName::Escape if self.pick => Act::Cancel,
            _ => Act::Unused,
        }
    }

    // ---------------- drawing ----------------

    /// Draws the page in `r`. `focused`: the keyboard is on it (the edit's caret).
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, r: Rect, text: f32, small: f32, focused: bool) {
        self.hits.clear();
        p.fill(r, pal.page);
        let inner = Rect::new(r.x + PAD, r.y, (r.w - 2.0 * PAD).max(0.0), r.h);
        // the head: the title in the picker, the breadcrumb
        let head = Rect::new(inner.x, inner.y, inner.w, HEAD_H);
        let mut x = head.x;
        if self.pick {
            let t = "Attach from Files";
            p.text(Face::Semibold, text + 2.0, x, head.cy(), t, pal.text, head.w);
            x += p.measure(Face::Semibold, text + 2.0, t) + 16.0;
        }
        let last = self.crumbs.len().saturating_sub(1);
        for (i, (_, name)) in self.crumbs.iter().enumerate() {
            let face = if i == last { Face::Semibold } else { Face::Ui };
            let w = p.measure(face, text, name).min((head.right() - x).max(0.0));
            let cr = Rect::new(x - 4.0, head.cy() - 13.0, w + 8.0, 26.0);
            if i != last {
                if self.hover == Some(Hit::Crumb(i)) { p.rbox(cr, 4.0, pal.hover); }
                self.hits.push((Hit::Crumb(i), cr));
            }
            p.text(face, text, x, head.cy(), name, if i == last { pal.text } else { pal.muted }, w);
            x += w + 6.0;
            if i != last {
                p.icon(icons::CHEV_RIGHT, 10.0, x + 4.0, head.cy(), pal.faint);
                x += 14.0;
            }
        }
        // the toolbar
        let bar = Rect::new(inner.x, head.bottom(), inner.w, TOOL_H);
        let mut bx = bar.x;
        let tools = if self.moving.is_some() { vec![Tool::Cancel] } else { self.tools() };
        for t in tools {
            let label = match t { Tool::Attach if !self.picked.is_empty() => format!("Attach ({})", self.picked.len()), Tool::Trash if self.in_trash() => "Back to My files".into(), _ => t.label().to_string() };
            let kind = match t { Tool::Attach => button::Kind::Primary, Tool::Delete => button::Kind::Secondary, _ => button::Kind::Secondary };
            let w = button::width(p, &label, kind);
            if bx + w > bar.right() { break; }
            let br = Rect::new(bx, bar.cy() - 15.0, w, 30.0);
            let look = button::Look { hovered: self.hover == Some(Hit::Tool(t)), pressed: self.pressed == Some(Hit::Tool(t)), disabled: self.busy.is_some() && !matches!(t, Tool::Cancel | Tool::Trash | Tool::Refresh), ..Default::default() };
            button::draw(p, pal, br, &label, kind, look);
            self.hits.push((Hit::Tool(t), br));
            bx += w + 8.0;
        }
        let mut y = bar.bottom();
        // the name being typed
        if let Some(e) = self.edit.as_mut() {
            let row = Rect::new(inner.x, y, inner.w, EDIT_H);
            let label = if e.rename.is_some() { "Rename to" } else { "New folder" };
            p.text(Face::Ui, small, row.x, row.cy(), label, pal.muted, 90.0);
            let ok_w = button::width(p, "OK", button::Kind::Primary);
            let cancel_w = button::width(p, "Cancel", button::Kind::Secondary);
            let fr = Rect::new(row.x + 96.0, row.cy() - 15.0, (row.w - 96.0 - ok_w - cancel_w - 24.0).clamp(60.0, 420.0), 30.0);
            field::draw(p, pal, fr, &mut e.field, field::Look { focused, ..Default::default() }, focused);
            self.hits.push((Hit::Field, fr));
            let okr = Rect::new(fr.right() + 8.0, fr.y, ok_w, 30.0);
            button::draw(p, pal, okr, "OK", button::Kind::Primary, button::Look { hovered: self.hover == Some(Hit::EditOk), ..Default::default() });
            self.hits.push((Hit::EditOk, okr));
            let cr = Rect::new(okr.right() + 8.0, fr.y, cancel_w, 30.0);
            button::draw(p, pal, cr, "Cancel", button::Kind::Secondary, button::Look { hovered: self.hover == Some(Hit::EditCancel), ..Default::default() });
            self.hits.push((Hit::EditCancel, cr));
            y = row.bottom();
        }
        let foot = Rect::new(inner.x, r.bottom() - FOOT_H, inner.w, FOOT_H);
        p.fill(Rect::new(r.x, y, r.w, 1.0), pal.line);
        if let Some(n) = &self.note {
            p.text_center(Face::Ui, text, Rect::new(inner.x, y, inner.w, (foot.y - y).max(0.0)), n, pal.muted);
            self.list_area = Rect::default();
        } else if let Some((k, targets)) = &self.moving {
            let name = files::node(k).and_then(|n| n["name"].as_str().map(String::from)).unwrap_or_default();
            let hr = Rect::new(inner.x, y, inner.w, COLS_H);
            p.text(Face::Semibold, small, hr.x, hr.cy(), &format!("Move \u{201c}{name}\u{201d} to:"), pal.muted, hr.w);
            let area = Rect::new(inner.x, hr.bottom(), inner.w, (foot.y - hr.bottom()).max(0.0));
            self.list_area = area;
            let clip = p.clip(area);
            for (i, (_, label)) in targets.iter().enumerate() {
                let rr = Rect::new(area.x, area.y + i as f32 * ROW_H - self.scroll, area.w, ROW_H);
                if rr.bottom() < area.y || rr.y > area.bottom() { continue; }
                if self.move_at == i { p.rbox(rr, 4.0, pal.selection); } else if self.hover == Some(Hit::Target(i)) { p.rbox(rr, 4.0, pal.hover); }
                let indent = label.len() - label.trim_start().len();
                let lx = rr.x + 10.0 + indent as f32 * 4.0;
                p.icon(icons::FOLDER, 14.0, lx + 7.0, rr.cy(), pal.folder);
                p.text(Face::Ui, text, lx + 22.0, rr.cy(), label.trim_start(), pal.text, rr.right() - lx - 30.0);
                self.hits.push((Hit::Target(i), rr));
            }
            p.restore(clip);
        } else {
            // the column heads
            let cols = Rect::new(inner.x, y, inner.w, COLS_H);
            let (size_w, date_w) = (90.0, 170.0);
            let name_x = cols.x + if self.pick { 64.0 } else { 36.0 };
            let date_x = cols.right() - date_w;
            let size_x = date_x - size_w - 12.0;
            p.text(Face::Semibold, small, name_x, cols.cy(), "Name", pal.muted, size_x - name_x);
            p.text_right(Face::Semibold, small, size_x + size_w, cols.cy(), "Size", pal.muted);
            p.text(Face::Semibold, small, date_x + 12.0, cols.cy(), "Modified", pal.muted, date_w);
            let area = Rect::new(inner.x, cols.bottom(), inner.w, (foot.y - cols.bottom()).max(0.0));
            self.list_area = area;
            if self.rows.is_empty() {
                let empty = if self.in_trash() { "The trash is empty." } else if self.pick { "No files here." } else { "This folder is empty. Upload files or make a folder." };
                p.text_center(Face::Ui, text, Rect::new(area.x, area.y, area.w, area.h.min(120.0)), empty, pal.muted);
            }
            let clip = p.clip(area);
            for (i, row) in self.rows.iter().enumerate() {
                let rr = Rect::new(area.x, area.y + i as f32 * ROW_H - self.scroll, area.w, ROW_H);
                if rr.bottom() < area.y || rr.y > area.bottom() { continue; }
                let picked = self.pick && self.picked.contains(&row.id);
                if self.sel == Some(i) { p.rbox(rr, 4.0, pal.selection); } else if self.hover == Some(Hit::Row(i)) || self.hover == Some(Hit::Check(i)) { p.rbox(rr, 4.0, pal.hover); }
                let mut ix = rr.x + 10.0;
                if self.pick {
                    let cb = Rect::new(ix, rr.cy() - 8.0, 16.0, 16.0);
                    if !row.folder {
                        if picked { p.rbox(cb, 3.0, pal.accent); p.icon(icons::CHECK, 12.0, cb.cx(), cb.cy(), pal.on_accent); } else { p.frame(cb, 3.0, pal.field, pal.muted); }
                        self.hits.push((Hit::Row(i), rr));
                        self.hits.push((Hit::Check(i), cb.inset(-4.0)));
                    } else {
                        self.hits.push((Hit::Row(i), rr));
                    }
                    ix += 28.0;
                } else {
                    self.hits.push((Hit::Row(i), rr));
                }
                let (icon, tint) = if row.folder { (icons::FOLDER, pal.folder) } else { (file_icon(&row.name), pal.muted) };
                p.icon(icon, 15.0, ix + 8.0, rr.cy(), tint);
                let tc = if row.cut { pal.faint } else { pal.text };
                p.text(Face::Ui, text, name_x, rr.cy(), &row.name, tc, size_x - name_x - 8.0);
                p.text_right(Face::Ui, small, size_x + size_w, rr.cy(), &row.size, pal.muted);
                p.text(Face::Ui, small, date_x + 12.0, rr.cy(), &row.modified, pal.muted, date_w - 12.0);
                if row.folder && self.pick { p.icon(icons::CHEV_RIGHT, 10.0, rr.right() - 14.0, rr.cy(), pal.faint); }
            }
            p.restore(clip);
        }
        // the foot: the job, the count and the quota
        p.fill(Rect::new(r.x, foot.y, r.w, 1.0), pal.line);
        let left = match (&self.busy, self.pick) {
            (Some(b), _) => b.clone(),
            (None, true) => match self.picked.len() { 0 => "No files ticked".into(), 1 => "1 file ticked".into(), n => format!("{n} files ticked") },
            (None, false) => match self.rows.len() { 1 => "1 item".into(), n => format!("{n} items") },
        };
        p.text(Face::Ui, small, foot.x, foot.cy(), &left, pal.muted, foot.w / 2.0);
        if let Some(q) = &self.quota { p.text_right(Face::Ui, small, foot.right(), foot.cy(), q, pal.muted); }
    }

    /// The rect of a hit as last drawn (automation).
    pub fn rect_of(&self, h: Hit) -> Option<Rect> { self.hits.iter().find(|x| x.0 == h).map(|x| x.1) }
}

/// The type icon of a file, by its name (Bulwark file-icons, reduced to the icons the app has).
pub fn file_icon(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default().as_str() {
        "pdf" => icons::PDF,
        "xls" | "xlsx" | "csv" | "ods" => icons::SHEET,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "heic" => icons::IMAGE,
        "zip" | "7z" | "rar" | "tar" | "gz" => icons::ZIP,
        _ => icons::DOC,
    }
}

/// The quota line (Bulwark storage line): "1.2 GB of 5 GB used", or what is used when there is
/// no limit. None: the server reports none.
pub fn quota_line(q: Option<(u64, u64)>) -> Option<String> {
    let (used, total) = q?;
    let u = crate::quota::format_file_size(used);
    Some(if total == 0 { format!("{u} used") } else {
        let pct = ((used as f64 / total as f64) * 100.0).round().min(100.0) as u32;
        format!("{u} of {} used ({pct}%)", crate::quota::format_file_size(total))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn load() {
        let nodes = vec![
            json!({"id": "d1", "parentId": null, "name": "Documents", "@type": "Directory"}),
            json!({"id": "f1", "parentId": "d1", "name": "Plan.pdf", "@type": "File", "blobId": "b1", "size": 2048, "mediaType": "application/pdf"}),
            json!({"id": "f2", "parentId": null, "name": "notes.txt", "@type": "File", "blobId": "b2", "size": 10, "mediaType": "text/plain"}),
        ];
        files::install(nodes, "A");
    }

    #[test]
    fn browses_into_a_folder_and_back() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert_eq!(p.rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Documents", "notes.txt"]);
        assert_eq!(p.activate(0), Act::Redraw);
        assert_eq!(p.cwd, "d1");
        assert_eq!(p.rows[0].name, "Plan.pdf");
        assert_eq!(p.crumbs.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["My files", "Documents"]);
        assert_eq!(p.activate(0), Act::Open("f1".into()));
        p.up();
        assert_eq!(p.cwd, "");
    }

    #[test]
    fn the_toolbar_follows_the_selection() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert!(!p.tools().contains(&Tool::Download));
        p.sel = Some(1);
        assert!(p.tools().contains(&Tool::Download) && p.tools().contains(&Tool::Move));
        assert!(!p.tools().contains(&Tool::PublicLink), "public links wait for the plugin system");
        assert_eq!(p.tool(Tool::Download), Act::Download("f2".into()));
        assert_eq!(p.tool(Tool::Delete), Act::Delete("f2".into()));
    }

    #[test]
    fn a_new_folder_and_a_rename_are_typed_then_sent() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        assert_eq!(p.tool(Tool::NewFolder), Act::Redraw);
        assert!(matches!(p.commit_edit(), Act::Say(_)), "no empty name");
        p.edit.as_mut().unwrap().field.field_mut().set_text(" Photos ");
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::NewFolder("Photos".into()));
        p.sel = Some(1);
        p.tool(Tool::Rename);
        assert_eq!(p.edit.as_ref().unwrap().field.text(), "notes.txt");
        // the same name changes nothing
        assert_eq!(p.commit_edit(), Act::Redraw);
        p.tool(Tool::Rename);
        p.edit.as_mut().unwrap().field.field_mut().set_text("todo.txt");
        assert_eq!(p.commit_edit(), Act::Rename("f2".into(), "todo.txt".into()));
    }

    #[test]
    fn move_lists_the_other_folders() {
        load();
        let mut p = Page::new(false);
        p.refresh();
        p.sel = Some(1);
        p.tool(Tool::Move);
        let (k, targets) = p.moving.clone().unwrap();
        assert_eq!(k, "f2");
        assert_eq!(targets.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["d1"]);
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Redraw);
        assert!(p.moving.is_none());
        // the keys go to the list, not the rows under it
        p.tool(Tool::Move);
        assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::None);
        assert_eq!(p.key(&KeyName::Down, Mods::default(), None), Act::Redraw);
        assert_eq!(p.key(&KeyName::Enter, Mods::default(), None), Act::Move("f2".into(), "d1".into()));
        // a target that went away is no move
        assert!(files::move_plan("f2", "gone").is_none());
    }

    #[test]
    fn a_delete_for_good_is_asked_first_and_f2_is_off_in_the_trash() {
        let nodes = vec![
            json!({"id": "t", "parentId": null, "name": files::TRASH_NAME, "@type": "Directory"}),
            json!({"id": "x", "parentId": "t", "name": "old.txt", "@type": "File", "blobId": "b", "size": 1}),
            json!({"id": "y", "parentId": null, "name": "keep.txt", "@type": "File", "blobId": "c", "size": 1}),
        ];
        files::install(nodes, "A");
        let mut p = Page::new(false);
        p.refresh();
        p.sel = Some(0);
        assert_eq!(p.tool(Tool::Delete), Act::Delete("y".into()), "to the trash: no question");
        p.open(files::TRASH_LOC);
        p.sel = Some(0);
        assert!(matches!(p.key(&KeyName::Delete, Mods::default(), None), Act::Say(_)));
        assert_eq!(p.key(&KeyName::Delete, Mods::default(), None), Act::Delete("x".into()));
        assert_eq!(p.key(&KeyName::F(2), Mods::default(), None), Act::Unused);
        assert!(p.edit.is_none());
    }

    #[test]
    fn the_picker_ticks_files_only_and_keeps_the_views_folder() {
        load();
        files::set_cwd("d1");
        let mut p = Page::new(true);
        p.refresh();
        assert_eq!(files::cwd(), "d1", "the Files view's folder is left alone");
        assert_eq!(p.tool(Tool::Attach), Act::Say("Tick the files to attach.".into()));
        p.toggle_pick(0);
        assert!(p.picked.is_empty(), "a folder is not ticked");
        p.toggle_pick(1);
        p.activate(0);
        p.toggle_pick(0);
        assert_eq!(p.tool(Tool::Attach), Act::Attach(vec!["f2".into(), "f1".into()]));
        assert_eq!(p.key(&KeyName::Escape, Mods::default(), None), Act::Cancel);
        assert_eq!(p.tools(), [Tool::Attach, Tool::Cancel]);
    }

    #[test]
    fn the_quota_line() {
        assert_eq!(quota_line(None), None);
        assert!(quota_line(Some((5, 0))).unwrap().ends_with(" used"));
        assert!(quota_line(Some((1, 4))).unwrap().ends_with("(25%)"));
    }

    #[test]
    fn tools_parse_by_label_or_name() {
        assert_eq!(Tool::parse("new folder"), Some(Tool::NewFolder));
        assert_eq!(Tool::parse("NewFolder"), Some(Tool::NewFolder));
        assert_eq!(Tool::parse("x"), None);
    }
}

/// Scrolls a list of `ROW_H` rows, `view` high, so row `i` shows.
fn scroll_to(scroll: &mut f32, view: f32, i: usize) {
    let top = i as f32 * ROW_H;
    if top < *scroll { *scroll = top; }
    let h = view.max(ROW_H);
    if top + ROW_H > *scroll + h { *scroll = top + ROW_H - h; }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_confirm_goes_with_any_other_key_or_a_refresh_and_move_keys_scroll() {
        files::install(vec![
            json!({"id": "t", "parentId": null, "name": files::TRASH_NAME, "@type": "Directory"}),
            json!({"id": "x", "parentId": "t", "name": "a.txt", "@type": "File", "blobId": "b", "size": 1}),
            json!({"id": "z", "parentId": "t", "name": "b.txt", "@type": "File", "blobId": "c", "size": 1}),
        ], "A");
        let mut p = Page::new(false);
        p.open(files::TRASH_LOC);
        p.sel = Some(0);
        let del = |p: &mut Page| p.key(&KeyName::Delete, Mods::default(), None);
        assert!(matches!(del(&mut p), Act::Say(_)));
        p.key(&KeyName::Down, Mods::default(), None);
        p.key(&KeyName::Up, Mods::default(), None);
        assert!(matches!(del(&mut p), Act::Say(_)), "asked again after moving");
        p.refresh();
        assert!(matches!(del(&mut p), Act::Say(_)), "asked again after a refresh");
        assert_eq!(del(&mut p), Act::Delete("x".into()));
        let mut s = 0.0;
        scroll_to(&mut s, 64.0, 5);
        assert_eq!(s, 6.0 * ROW_H - 64.0);
        scroll_to(&mut s, 64.0, 0);
        assert_eq!(s, 0.0);
    }
}
