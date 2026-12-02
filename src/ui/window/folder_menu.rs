//! The sidebar's right-click menus and what they open, and mail dragged onto the sidebar.
//!
//! * A folder's menu: Mark all as read, New subfolder, Rename, Move to, Empty (Trash and Spam,
//!   asked first) and Delete folder (asked first; its messages are not destroyed: those only in
//!   it go to Trash, `jmap::Client::delete_folder_tree`). System folders (Inbox, Sent, Drafts,
//!   Trash, Spam, Archive) are not renamed, moved or deleted. The Folders heading has New folder.
//! * A tag's menu: Rename, Colour (a second menu with the palette) and Delete tag (asked first;
//!   Bulwark removeKeyword: the messages keep their keyword).
//! * Rename and New subfolder name the row in place with the toolkit's `rename::Rename` (a new
//!   folder stands as an empty row under its parent, `FolderTree::add_pending`); Move to opens
//!   the Move picker over the folders the folder may go to.
//! * Mail dragged from the list (the row, or the whole selection when the press was on one of
//!   its rows) onto a folder moves it, onto a tag tags it (`crate::dnd::mail_drop_*`), through
//!   the same path as any action, so the undo toast follows. The target row lights up, a small
//!   card with the count follows the pointer, Escape cancels. The drag is the toolkit's
//!   `dnd::Drag` model.
use super::*;
use super::winmenu::WinMenu;
use mdshared_ui::submenu::MarkedNode;
use crate::dnd::{self as mdnd, MailDrop};
use crate::ui::actions;
use crate::ui::folder_tree::{self, Section};
use folder_tree::PENDING;
use mdshared_ui::dnd::{self, Drag, Release, Step};
use mdshared_ui::gfx::Gfx;
use mdshared_ui::rename::{self, Outcome, Place, Rename, Select};

/// A choice of a sidebar menu.
#[derive(Clone, Debug, PartialEq)]
pub enum FCmd {
    MarkRead(String),
    /// A new folder under this one (None: at the top level).
    NewFolder(Option<String>),
    Rename(String),
    Move(String),
    Empty(String),
    Delete(String),
    TagRename(String),
    TagColours(String),
    TagColour(String, String),
    TagDelete(String),
}

/// What the confirm dialog asks about.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Empty(String), Delete(String), TagDelete(String),
    Contact(String), Group(String),
    File(String),
    Draft(u64),
    Recovered(Vec<String>),
    SettingsDelete { key: String, title: String, body: &'static str, epoch: u64 },
    SettingsReset,
    Mail { ids: Vec<String>, action: String, generation: u64, card: bool },
    /// Turning Trash or Junk retention on for one account (its `state_key`, shown as `label`):
    /// deleting for good from then on. Asked only after the user's own act (the days set in
    /// Settings, the folder note's "Turn on"); Cancel is the default (`default_choice`).
    Retention { account: String, label: String, role: String, days: i64 },
}

impl Ask {
    fn default_choice(&self) -> crate::ui::confirm::Choice {
        use crate::ui::confirm::Choice::{Action, Cancel};
        match self { Self::File(_) | Self::Mail { .. } => Action, _ => Cancel }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskHit { Yes, No }

/// What a rename field names.
#[derive(Clone, Debug, PartialEq)]
pub enum Naming { Folder(String), NewFolder, Tag(String) }

/// The sidebar menus' state in the window.
#[derive(Default)]
pub struct FolderUi {
    pub ask: Option<Ask>,
    /// When the question came up: a careful one takes no input for [`ASK_SETTLE`] after.
    ask_at: Option<std::time::Instant>,
    ask_focus: crate::ui::confirm::Choice,
    ask_hover: Option<AskHit>,
    ask_hits: Vec<(AskHit, Rect)>,
    pub rename: Option<(Naming, Rename)>,
    gfx: Gfx,
    /// The mail being dragged (list ids) and the sidebar row under it.
    pub drag: Drag<Vec<String>, MailDrop>,
    /// A press on a row of a selection of several: the click it is, held until the release
    /// (a drag takes the whole selection).
    deferred: Option<usize>,
    /// The folder the Move picker moves (None: the picker moves messages).
    pub moving_folder: Option<String>,
    /// The id of the next folder the demo makes.
    demo_next: u32,
}

/// How long a question that turns on deleting for good takes no input after it comes up (a
/// press or key meant for what was there before must not answer it).
pub const ASK_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether input to the question `a`, up since `at`, is still held back (`ASK_SETTLE`, only
/// for retention).
pub fn settling(a: &Ask, since: Option<std::time::Duration>) -> bool {
    matches!(a, Ask::Retention { .. }) && since.is_some_and(|d| d < ASK_SETTLE)
}

impl Shell {
    // ---------------- menus ----------------

    /// The right-click menu of tree row `i` at `at`.
    pub(super) fn tree_menu(&mut self, cx: &mut Cx<'_, Msg>, i: usize, at: (f32, f32)) {
        let Some(row) = self.tree.outline.visible().get(i).cloned() else { return };
        let f = |c: FCmd| Pick::Folder(c);
        let items: Vec<MarkedItem<Pick>> = match &row.id {
            Key::Section(Section::Folders) => vec![Item::new(f(FCmd::NewFolder(None)), "&New folder\u{2026}").icon(icons::PLUS).into()],
            Key::Section(_) => vec![Item::new(Pick::Do(reading::Cmd::ManageTags), "&Manage tags").icon(icons::EDIT).into()],
            Key::Folder(id) if id == PENDING || mail::is_virtual_folder(id) => return,
            Key::Folder(id) => {
                let role = mail::mailbox_role(id);
                let system = !role.is_empty();
                let (total, unread) = mail::mailboxes().iter().find(|m| m["id"] == id.as_str())
                    .map(|m| (m["totalEmails"].as_i64().unwrap_or(0), m["unreadEmails"].as_i64().unwrap_or(0))).unwrap_or((0, 0));
                let mut v: Vec<MarkedItem<Pick>> = vec![
                    Item::new(f(FCmd::MarkRead(id.clone())), "Mark all as &read").icon(icons::UNREAD).enabled(unread > 0).into(),
                    Item::new(f(FCmd::NewFolder(Some(id.clone()))), "&New subfolder\u{2026}").icon(icons::PLUS).sep().into(),
                ];
                if !system {
                    v.push(Item::new(f(FCmd::Rename(id.clone())), "Rena&me").icon(icons::EDIT).hint("F2").into());
                    v.push(Item::new(f(FCmd::Move(id.clone())), "M&ove to\u{2026}").icon(icons::MOVE_TO).into());
                }
                if role == "trash" || role == "junk" {
                    let label = if role == "trash" { "&Empty Trash\u{2026}" } else { "&Empty Spam\u{2026}" };
                    v.push(Item::new(f(FCmd::Empty(id.clone())), label).icon(icons::DELETE).sep().enabled(total > 0).danger());
                }
                // a tree that holds a system folder is not deleted (`jmap::delete_folder_tree` refuses too)
                let holds_system = crate::folders::subtree_has_role(&mail::mailboxes(), id);
                if !system { v.push(Item::new(f(FCmd::Delete(id.clone())), "&Delete folder\u{2026}").icon(icons::DELETE).sep().enabled(!holds_system).danger()); }
                v
            }
            // a tag: Rename, Colour (its colours open beside it: a cascade) and Delete tag
            Key::Tag(id) => {
                let nodes = vec![
                    MarkedNode::new(Item::new(f(FCmd::TagRename(id.clone())), "Rena&me").icon(icons::EDIT).hint("F2")),
                    MarkedNode::submenu(Item::new(f(FCmd::TagColours(id.clone())), "&Colour").icon(icons::PALETTE), self.tag_colour_rows(id).into_iter().map(MarkedNode::new).collect()),
                    MarkedNode::new(Item::new(f(FCmd::TagDelete(id.clone())), "&Delete tag\u{2026}").icon(icons::DELETE).sep().danger()),
                ];
                self.rx.menu_for.clear();
                self.menu = Some(WinMenu::tree(nodes, at, 220.0, cx.high_contrast()));
                self.rx.last = format!("tree menu {:?}", row.id);
                return cx.request_redraw_all();
            }
        };
        let mut m = Menu::new_marked(items, at.0, at.1, false).access_keys(true).min_width(220.0);
        m.set_high_contrast(cx.high_contrast());
        self.rx.menu_for.clear();
        self.menu = Some(m.into());
        self.rx.last = format!("tree menu {:?}", row.id);
        cx.request_redraw_all();
    }

    /// The tag's colours, each with its dot (the toolkit's `Lead::Dot`), the current one marked:
    /// the Colour submenu of a tag's menu.
    fn tag_colour_rows(&self, id: &str) -> Vec<MarkedItem<Pick>> {
        let now = crate::tags::defs().into_iter().find(|t| t.id == id).map(|t| t.color).unwrap_or_default();
        crate::tags::PALETTE.iter().map(|c| {
            let mut name = c.to_string();
            if let Some(f) = name.get_mut(0..1) { f.make_ascii_uppercase(); }
            Item::new(Pick::Folder(FCmd::TagColour(id.to_string(), c.to_string())), name).radio(now == *c)
                .inline_lead(mdshared_ui::menu::Lead::Dot(crate::tags::dot_rgb(c)), crate::tags::DOT_PX)
        }).collect()
    }

    /// The tag's colours as a menu of their own: a Colour row chosen without its submenu open
    /// (Enter on it opens the submenu; this is the automation's way and a fallback).
    fn tag_colours(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let items = self.tag_colour_rows(id);
        let at = self.pointer;
        let mut m = Menu::new_marked(items, at.0, at.1, false).min_width(200.0);
        m.set_high_contrast(cx.high_contrast());
        self.menu = Some(m.into());
        cx.request_redraw_all();
    }

    /// A sidebar menu's choice.
    pub(super) fn folder_cmd(&mut self, cx: &mut Cx<'_, Msg>, c: FCmd) {
        self.rx.last = format!("folder {c:?}");
        match c {
            FCmd::MarkRead(id) => self.folder_mark_read(cx, &id),
            FCmd::NewFolder(parent) => {
                if let Some(i) = self.tree.add_pending(parent.as_deref()) {
                    self.reveal_tree_row(cx, i);
                    self.fm.rename = Some((Naming::NewFolder, undoable(Rename::new("", Select::All))));
                }
            }
            FCmd::Rename(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                self.start_rename(cx, Key::Folder(id.clone()), Naming::Folder(id), &name);
            }
            FCmd::TagRename(id) => {
                let name = self.tree.label(&Key::Tag(id.clone()));
                self.start_rename(cx, Key::Tag(id.clone()), Naming::Tag(id), &name);
            }
            FCmd::Move(id) => self.open_folder_picker(cx, &id),
            FCmd::TagColours(id) => self.tag_colours(cx, &id),
            FCmd::TagColour(id, colour) => {
                let mut defs = crate::tags::defs();
                crate::tags::set_color(&mut defs, &id, &colour);
                crate::tags::save(&defs);
                self.folders_changed(cx);
            }
            FCmd::Empty(id) => self.ask_open(Ask::Empty(id)),
            FCmd::Delete(id) if crate::folders::subtree_has_role(&mail::mailboxes(), &id) => self.status = "That folder holds a system folder and is not deleted.".into(),
            FCmd::Delete(id) => self.ask_open(Ask::Delete(id)),
            FCmd::TagDelete(id) => self.ask_open(Ask::TagDelete(id)),
        }
        cx.request_redraw_all();
    }

    fn reveal_tree_row(&mut self, cx: &mut Cx<'_, Msg>, i: usize) {
        let area = self.side_parts(self.frame(cx).side).tree;
        let top = i as f32 * self.m.row_pitch;
        if top < self.tree_scroll { self.tree_scroll = top; }
        if top + self.m.row_pitch > self.tree_scroll + area.h { self.tree_scroll = top + self.m.row_pitch - area.h; }
    }

    fn start_rename(&mut self, cx: &mut Cx<'_, Msg>, key: Key, what: Naming, name: &str) {
        self.tree.outline.reveal(&key);
        if let Some(i) = self.tree.outline.visible().iter().position(|r| r.id == key) { self.reveal_tree_row(cx, i); }
        self.fm.rename = Some((what, undoable(Rename::new(name, Select::All))));
    }

    /// The row a rename field is over, and where its field goes: the part of the row the name is
    /// drawn in, so the name does not move when the field opens.
    fn rename_place(&self, cx: &Cx<'_, Msg>) -> Option<Place> {
        let (what, _) = self.fm.rename.as_ref()?;
        let i = match what {
            Naming::NewFolder => self.tree.pending_row()?,
            Naming::Folder(id) => self.tree.outline.visible().iter().position(|r| r.id == Key::Folder(id.clone()))?,
            Naming::Tag(id) => self.tree.outline.visible().iter().position(|r| r.id == Key::Tag(id.clone()))?,
        };
        let area = self.side_parts(self.frame(cx).side).tree;
        let (b, text_x) = self.tree_label_at(area, i)?;
        let frame = Rect::new(text_x - rename::PAD, b.y + 3.0, (b.right() - 6.0 - text_x + rename::PAD).max(40.0), b.h - 6.0);
        Some(Place::new(frame, area, cx.scale()))
    }

    /// A tree row's box and where its name starts (as `draw_side` draws them).
    pub(super) fn tree_label_at(&self, area: Rect, i: usize) -> Option<(Rect, f32)> {
        let row = self.tree.outline.visible().get(i)?;
        let r = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
        let b = row_box(r, &self.m);
        let icon_cx = if top_system(row) || matches!(row.id, Key::Tag(_)) { b.x + 18.0 } else { b.x + 40.0 + (row.depth.max(1) - 1) as f32 * self.m.indent };
        Some((b, icon_cx + 18.0))
    }

    /// The name a rename field committed.
    fn commit_rename(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some((what, field)) = self.fm.rename.as_mut() else { return };
        let name = field.name().trim().to_string();
        let what = what.clone();
        if name.is_empty() { field.refuse("Give it a name."); return; }
        match what {
            Naming::Tag(id) => {
                let mut defs = crate::tags::defs();
                if let Err(e) = crate::tags::rename(&mut defs, &id, &name) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                crate::tags::save(&defs);
                self.status = format!("Tag renamed to {name}");
            }
            Naming::Folder(id) => {
                let parent = mail::mailboxes().iter().find(|m| m["id"] == id.as_str()).and_then(|m| m["parentId"].as_str().map(String::from));
                if let Some(e) = name_taken(parent.as_deref(), &name, Some(&id)) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id.as_str()) { m["name"] = json!(name); } });
                let (id2, name2) = (id.clone(), name.clone());
                self.folder_write(move |c| c.rename_mailbox(&id2, &name2), format!("Folder renamed to {name}"));
            }
            Naming::NewFolder => {
                let parent = self.tree.pending_parent().flatten();
                if let Some(e) = name_taken(parent.as_deref(), &name, None) { if let Some((_, f)) = self.fm.rename.as_mut() { f.refuse(e); } return; }
                self.tree.drop_pending();
                let done = format!("Folder {name} created");
                if matches!(self.session, Session::Live { .. }) {
                    self.create_folder_live(name, parent, done);
                } else {
                    // the demo: a folder of its own, in memory
                    self.fm.demo_next += 1;
                    let id = format!("demo-new-{}", self.fm.demo_next);
                    mail::patch_mailboxes(|l| l.push(json!({"id": id, "name": name, "parentId": parent, "role": null, "totalEmails": 0, "unreadEmails": 0, "sortOrder": 50, "isSubscribed": true})));
                    self.status = done;
                }
            }
        }
        self.end_rename(cx);
    }

    fn end_rename(&mut self, cx: &mut Cx<'_, Msg>) {
        if matches!(self.fm.rename, Some((Naming::NewFolder, _))) { self.tree.drop_pending(); }
        self.fm.rename = None;
        cx.set_ime_focus(None);
        self.folders_changed(cx);
        cx.request_redraw_all();
    }

    /// A folder write in the account's lane: the folders are read again after it (the local
    /// change stays meanwhile); a failure says so, and the read puts the server's back.
    fn folder_write(&mut self, run: impl FnOnce(&jmap::Client) -> Result<(), String> + Send + 'static, done: String) {
        let Session::Live { client, .. } = &self.session else { self.status = done; return };
        let c = client.clone();
        crate::writeq::other(crate::writeq::global(), client, run, move |res| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                sh.status = match res { Ok(()) => done, Err(e) => format!("Could not change the folder: {e}") };
                crate::ctxmenu::folders_changed(&c.username);
                sh.reload_folders_from(true);
                sh.sync_list();
                cx.request_redraw_all();
            });
        });
    }

    /// A new folder on the server: it shows in the tree as soon as the server gives its id (from
    /// the Mailbox/set answer), then the folders are read again for the server's own values.
    fn create_folder_live(&mut self, name: String, parent: Option<String>, done: String) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        let (n2, p2) = (name.clone(), parent.clone());
        crate::writeq::other(crate::writeq::global(), client, move |c: &jmap::Client| c.create_mailbox(&n2, p2.as_deref()), move |res: Result<String, String>| {
            post::hop(move |sh, cx| {
                if !sh.is_live(&c) { return; }
                match res {
                    Ok(id) => {
                        mail::patch_mailboxes(|l| if !l.iter().any(|m| m["id"] == id.as_str()) {
                            l.push(json!({"id": id, "name": name, "parentId": parent, "role": null, "totalEmails": 0, "unreadEmails": 0, "sortOrder": 0, "isSubscribed": true, "myRights": {"mayReadItems": true, "mayAddItems": true, "mayRemoveItems": true, "mayRename": true, "mayDelete": true, "mayCreateChild": true}}));
                        });
                        sh.folders_changed(cx);
                        sh.status = done;
                    }
                    Err(e) => sh.status = format!("Could not create the folder: {e}"),
                }
                crate::ctxmenu::folders_changed(&c.username);
                sh.reload_folders_from(true);
                cx.request_redraw_all();
            });
        });
    }

    /// Mark all as read: the list's rows at once when it shows that folder, the count, then the server.
    fn folder_mark_read(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        if self.open.as_deref() == Some(id) {
            let ids = mail::list_ids();
            mail::patch_local(&ids, |m| m["keywords"]["$seen"] = json!(true));
            self.mlist.rebuild(mail::list_rows());
        }
        mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id) { m["unreadEmails"] = json!(0); } });
        self.folders_changed(cx);
        let name = self.tree.label(&Key::Folder(id.to_string()));
        let id2 = id.to_string();
        self.folder_write(move |c| c.mark_folders_read(&[id2]).and_then(|(_, bad)| if bad.is_empty() { Ok(()) } else { Err(bad.join("; ")) }), format!("{name} marked as read"));
    }

    // ---------------- Move to ----------------

    /// The Move picker over the folders `id` may go to: not itself or its subfolders, not where
    /// it is (its parent's other children stay), and "Top level" unless it is there.
    fn open_folder_picker(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        let list = mail::mailboxes();
        let gone: HashSet<String> = crate::folders::subtree(&list, id).into_iter().collect();
        let parent = list.iter().find(|m| m["id"] == id).and_then(|m| m["parentId"].as_str()).unwrap_or("").to_string();
        let mut rows: Vec<(String, String, i32, &'static str)> = Vec::new();
        if !parent.is_empty() { rows.push((TOP.to_string(), "Top level".to_string(), 0, icons::FOLDER)); }
        rows.extend(mail::folder_rows().iter().filter(|f| !gone.contains(&f.id) && !mail::is_virtual_folder(&f.id))
            .map(|f| (f.id.clone(), f.name.clone(), f.depth, folder_icon(&f.icon))));
        self.rx.hover_pick = None;
        self.rx.picker = Some(actions::Picker::new(&rows, &parent, vec![]));
        self.fm.moving_folder = Some(id.to_string());
        cx.request_redraw_all();
    }

    /// The picker's choice for a folder: it moves there (`TOP`: to the top level).
    pub(super) fn move_folder(&mut self, cx: &mut Cx<'_, Msg>, id: &str, to: &str) {
        let target = if to == TOP { "" } else { to };
        if !crate::folders::can_move_folder(&mail::mailboxes(), id, target) { self.status = "The folder cannot go there.".into(); return; }
        let name = self.tree.label(&Key::Folder(id.to_string()));
        let parent = (!target.is_empty()).then(|| target.to_string());
        mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id) { m["parentId"] = json!(parent); } });
        self.folders_changed(cx);
        // the folder shows where it went: its new parent opens
        if let Some(p) = &parent { self.tree.outline.reveal(&Key::Folder(p.clone())); self.tree.outline.expand(&Key::Folder(p.clone())); }
        let where_ = if target.is_empty() { "the top level".to_string() } else { self.tree.label(&Key::Folder(target.to_string())) };
        let id2 = id.to_string();
        self.folder_write(move |c| c.move_mailbox(&id2, parent.as_deref()), format!("{name} moved to {where_}"));
    }

    // ---------------- the confirm dialog ----------------

    pub(super) fn ask_open(&mut self, a: Ask) {
        self.fm.ask_focus = a.default_choice();
        self.fm.ask = Some(a);
        self.fm.ask_at = Some(std::time::Instant::now());
        self.fm.ask_hover = None;
        self.fm.ask_hits.clear();
    }

    /// The dialog's words: title, text, the button.
    fn ask_words(&self, a: &Ask) -> (String, String, &'static str) {
        let folder = |id: &str| self.tree.label(&Key::Folder(id.to_string()));
        match a {
            Ask::Empty(id) => {
                let n = mail::mailboxes().iter().find(|m| m["id"] == id.as_str()).and_then(|m| m["totalEmails"].as_i64()).unwrap_or(0);
                let what = if n == 1 { "The message in it is".to_string() } else { format!("The {n} messages in it are") };
                (format!("Empty {}?", folder(id)), format!("{what} deleted for good.\nThis cannot be undone."), "Delete for good")
            }
            Ask::Delete(id) => {
                let kids = crate::folders::has_children(&mail::mailboxes(), id);
                let text = if kids { "Its subfolders go too.\nMessages only in them move to Trash." } else { "Messages only in it move to Trash." };
                (format!("Delete the folder \u{201c}{}\u{201d}?", folder(id)), text.into(), "Delete")
            }
            Ask::TagDelete(id) => (format!("Delete the tag \u{201c}{}\u{201d}?", self.tree.label(&Key::Tag(id.clone()))), "It leaves the list of tags. Messages are not changed.".into(), "Delete"),
            Ask::Contact(id) => {
                let name = crate::contacts::card(id).map(|c| crate::contacts::display_name(&c)).unwrap_or_default();
                (format!("Delete contact “{name}”?"), "This removes the contact from its address book.".into(), "Delete")
            }
            Ask::Group(id) => (format!("Delete group “{}”?", crate::contacts::group_name(id)), "The contacts in the group are kept.".into(), "Delete"),
            Ask::File(id) => {
                let name = crate::files::node(id).and_then(|n| n["name"].as_str().map(str::to_owned)).unwrap_or_default();
                (format!("Move “{name}” to Trash?"), "You can restore it from Trash.".into(), "Move to Trash")
            }
            Ask::Draft(_) => ("Discard this draft?".into(), "The message and its unsent changes will be discarded.".into(), "Discard"),
            Ask::Recovered(ids) => (
                if ids.len() == 1 { "Discard the recovered draft?".into() } else { format!("Discard {} recovered drafts?", ids.len()) },
                "Unsaved changes will be lost for good.".into(), "Discard",
            ),
            Ask::SettingsDelete { title, body, .. } => (title.clone(), (*body).into(), "Delete"),
            Ask::SettingsReset => ("Reset all settings?".into(),
                "Every setting returns to its default.\nSettings sync turns back on and sends the defaults\nto your other devices.".into(), "Reset"),
            Ask::Mail { ids, action, .. } => {
                let what = if ids.len() == 1 { "this message".into() } else { format!("{} messages", ids.len()) };
                if action == "archive" {
                    (format!("Archive {what}?"), "You can find archived messages in Archive.".into(), "Archive")
                } else {
                    (format!("Move {what} to Trash?"), "You can restore messages from Trash.".into(), "Delete")
                }
            }
            Ask::Retention { label, role, days, .. } => { let (q, x) = crate::retention::question(role, *days, label); (q, x, "Turn on") }
        }
    }

    /// The dialog's answer.
    pub(super) fn ask_answer(&mut self, cx: &mut Cx<'_, Msg>, yes: bool) {
        let Some(a) = self.fm.ask.take() else { return };
        // retention: yes is kept; no keeps nothing (nothing is deleted, the note offers it again)
        if let Ask::Retention { account, role, days, .. } = a { return self.retention_answer(cx, &account, &role, days, yes); }
        if !yes { return cx.request_redraw_all(); }
        match a {
            Ask::Empty(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                if self.open.as_deref() == Some(id.as_str()) {
                    mail::remove_local(&mail::list_ids());
                    self.mlist.rebuild(mail::list_rows());
                    self.close_reader(cx);
                }
                mail::patch_mailboxes(|l| { if let Some(m) = l.iter_mut().find(|m| m["id"] == id.as_str()) { m["totalEmails"] = json!(0); m["unreadEmails"] = json!(0); } });
                self.folders_changed(cx);
                self.folder_write(move |c| c.empty_mailbox(&id).map(|_| ()), format!("{name} emptied"));
            }
            Ask::Delete(id) => {
                let name = self.tree.label(&Key::Folder(id.clone()));
                let list = mail::mailboxes();
                let gone: HashSet<String> = crate::folders::subtree(&list, &id).into_iter().collect();
                mail::patch_mailboxes(|l| l.retain(|m| m["id"].as_str().is_none_or(|i| !gone.contains(i))));
                // the list showed it: the Inbox instead
                if self.open.as_deref().is_some_and(|o| gone.contains(o)) {
                    if let Some(inbox) = mail::role_id("inbox") { self.open_folder(cx, &inbox); }
                }
                self.folders_changed(cx);
                self.folder_write(move |c| c.delete_folder_tree(&list, &id).map(|_| ()), format!("Folder {name} deleted"));
            }
            Ask::Retention { .. } => {}
            Ask::TagDelete(id) => {
                let mut defs = crate::tags::defs();
                match crate::tags::remove(&mut defs, &id) {
                    Ok(()) => { crate::tags::save(&defs); self.status = "Tag deleted".into(); self.folders_changed(cx); }
                    Err(e) => self.status = e,
                }
            }
            Ask::Contact(id) => self.contacts_delete(cx, id),
            Ask::Group(id) => self.contacts_delete_group(cx, id),
            Ask::File(id) => self.files_delete(cx, &id, false),
            Ask::Draft(gen) if gen == crate::autosave::gen() => self.compose_discard(cx),
            Ask::Recovered(ids) => self.recovery_discard(cx, &ids),
            Ask::SettingsDelete { key, epoch, .. } => self.settings_delete(cx, &key, epoch),
            Ask::SettingsReset => self.settings_reset(cx),
            Ask::Mail { ids, action, generation, card } => {
                let ids = (generation == mail::list_generation())
                    .then(|| reading::still_here(&ids, |id| if card { self.card_is_here(id) } else { mail::email(id).is_some() })).flatten();
                match ids {
                    Some(ids) if card => self.card_act_with_confirm(cx, ids, &action, true),
                    Some(ids) => self.act_with_confirm(cx, ids, &action, true),
                    None => self.status = "The list changed. Check the selection and try again.".into(),
                }
            }
            Ask::Draft(_) => {}
        }
        cx.request_redraw_all();
    }

    fn draw_folder_ask(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        self.fm.ask_hits.clear();
        let Some(a) = self.fm.ask.clone() else { return };
        let (title, text, yes) = self.ask_words(&a);
        let (w, h) = cx.size();
        let (cancel, ok) = crate::ui::confirm::draw(p, &self.col.pal, Rect::new(0.0, 0.0, w, h),
            self.m.text, &title, &text, yes, self.fm.ask_hover.map(|h| h == AskHit::Yes), false, self.fm.ask_focus);
        self.fm.ask_hits = vec![(AskHit::Yes, ok), (AskHit::No, cancel)];
    }

    // ---------------- events ----------------

    /// The sidebar menus' turn at an event, before the window's own handling: the confirm dialog
    /// (modal), the rename field (it has the keyboard), a mail drag. True: taken.
    pub(super) fn folder_ui_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if let Some(a) = self.fm.ask.clone() {
            let hit = |s: &Self, x: f32, y: f32| s.fm.ask_hits.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h);
            // a question that turns on deleting for good takes nothing for a moment after it shows
            if settling(&a, self.fm.ask_at.map(|t| t.elapsed())) && matches!(event, Event::Press { .. } | Event::Key(_) | Event::Release { .. } | Event::Text(_)) {
                return true;
            }
            match event {
                Event::PointerMove { x, y } => {
                    let h = hit(self, *x, *y);
                    if h != self.fm.ask_hover { self.fm.ask_hover = h; cx.request_redraw_all(); }
                }
                Event::Press { x, y, button: Button::Left, clicks: 1 } => match hit(self, *x, *y) {
                    Some(AskHit::Yes) => self.ask_answer(cx, true),
                    Some(AskHit::No) => self.ask_answer(cx, false),
                    None => {}
                },
                Event::Key(k) => match k.name.as_ref().and_then(|name| self.fm.ask_focus.on_key(name, k.repeat)) {
                    Some(crate::ui::confirm::Key::Move(choice)) => self.fm.ask_focus = choice,
                    Some(crate::ui::confirm::Key::Answer(choice)) => self.ask_answer(cx, choice == crate::ui::confirm::Choice::Action),
                    _ => {}
                },
                Event::Press { .. } | Event::Release { .. } | Event::Text(_) | Event::Wheel { .. } => {}
                _ => return false,
            }
            cx.request_redraw_all();
            return true;
        }
        if self.fm.rename.is_some() {
            let Some(place) = self.rename_place(cx) else {
                // its row went (the folder was deleted meanwhile): nothing to name
                self.end_rename(cx);
                return false;
            };
            let Some((_, field)) = self.fm.rename.as_mut() else { return false };
            let out = field.event(cx, &mut self.fm.gfx, place, event);
            if let Event::PointerMove { x, y } = event {
                if let Some(c) = field.cursor_at(place, (*x, *y)) { cx.set_cursor(c); }
            }
            match out {
                Outcome::Commit => self.commit_rename(cx),
                Outcome::Cancel => self.end_rename(cx),
                _ => {}
            }
            // a press outside ended it and still does what it does there
            let went_on = self.fm.rename.is_none() && matches!(event, Event::Press { .. });
            if out.taken() && !went_on { cx.request_redraw_all(); return true; }
        }
        self.drag_event(cx, event)
    }

    /// The rename field's timer (edge scroll, its menu). True: it was its.
    pub(super) fn folder_ui_timer(&mut self, cx: &mut Cx<'_, Msg>, name: &str) -> bool {
        let Some(place) = self.rename_place(cx) else { return false };
        let Some((_, field)) = self.fm.rename.as_mut() else { return false };
        let out = field.timer_fired(cx, &mut self.fm.gfx, place, name);
        if out.redraw() { cx.request_redraw_all(); }
        out.taken()
    }

    /// F2 on the tree's selected folder or tag: rename it. True: taken.
    pub(super) fn tree_f2(&mut self, cx: &mut Cx<'_, Msg>) -> bool {
        match self.tree.outline.selected().cloned() {
            Some(Key::Folder(id)) if mail::mailbox_role(&id).is_empty() && !mail::is_virtual_folder(&id) => { self.folder_cmd(cx, FCmd::Rename(id)); true }
            Some(Key::Tag(id)) => { self.folder_cmd(cx, FCmd::TagRename(id)); true }
            _ => false,
        }
    }

    // ---------------- dragging mail ----------------

    /// A plain press on list row `r`: a drag may start from it. True when the click waits for
    /// the release (the row is one of a selection of several, which a drag takes whole).
    pub(super) fn drag_press(&mut self, x: f32, y: f32, r: usize, mods: Mods, row: Rect) -> bool {
        self.fm.deferred = None;
        if mods.ctrl || mods.shift || self.composer.is_some() { return false; }
        let many = self.mlist.selected_count() > 1 && self.mlist.sel.contains(r) && !self.mlist.tick_armed(r);
        let ids: Vec<String> = if many { self.targets(true) } else { self.mlist.rows.get(r).map(|m| vec![m.id.clone()]).unwrap_or_default() };
        if ids.is_empty() { return false; }
        self.fm.drag.press(x, y, ids, row);
        if many { self.fm.deferred = Some(r); }
        many
    }

    /// The sidebar row under the pointer as a drop target.
    fn drop_target_at(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<MailDrop> {
        if !self.has_folders() || self.view != RailItem::Mail { return None; }
        let side = self.frame(cx).side;
        let key = if self.folded() {
            // the folded strip: its buttons are the same folders and tags
            let s = layout::strip_parts(side, &self.m);
            let strip = self.tree.strip();
            let i = (0..strip.len()).find(|i| { let r = self.strip_rect(s.items, *i); r.contains(x, y) && r.bottom() <= s.items.bottom() })?;
            strip.get(i)?.clone()
        } else {
            let area = self.side_parts(side).tree;
            if !area.contains(x, y) { return None; }
            let i = self.tree.outline.row_at(area, self.m.row_pitch, self.tree_scroll, x, y)?;
            self.tree.outline.visible().get(i)?.id.clone()
        };
        let open = self.open.clone().unwrap_or_default();
        match &key {
            Key::Folder(f) => mdnd::mail_drop_target(Some(f), None, &open, |f| f == PENDING || mail::is_virtual_folder(f)),
            Key::Tag(t) => mdnd::mail_drop_target(None, Some(t), &open, |_| false),
            Key::Section(_) => None,
        }
    }

    /// A drag's events: moves while held, the release, Escape and a lost press. True: taken.
    fn drag_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        if !self.fm.drag.is_pressed() { return false; }
        match event {
            Event::PointerMove { x, y } => {
                let step = self.fm.drag.move_to(*x, *y);
                if step == Step::Nothing { return false; }
                if step == Step::Started { self.rx.last = format!("drag {}", self.fm.drag.source().map(|s| s.len()).unwrap_or(0)); }
                let t = self.drop_target_at(cx, *x, *y);
                self.fm.drag.set_target(t);
                // the rows under the pointer do not light up as hovered while mail is carried
                let old = self.hover.take();
                self.redraw_targets(cx, old, None);
                cx.set_cursor(Cursor::Default);
                cx.request_redraw_all();
                true
            }
            Event::Release { .. } => {
                let was = self.fm.drag.is_dragging();
                match self.fm.drag.release() {
                    Release::Click(_) => {
                        if let Some(r) = self.fm.deferred.take() { self.mlist.click(r, Mods::default()); self.selection_changed(cx); }
                    }
                    Release::Drop { source, target } => { self.fm.deferred = None; self.drop_mail(cx, source, target); }
                    Release::Cancel(_) | Release::Nothing => { self.fm.deferred = None; }
                }
                cx.request_redraw_all();
                was
            }
            Event::Key(k) if k.name == Some(KeyName::Escape) && self.fm.drag.is_dragging() => {
                self.fm.drag.cancel();
                self.fm.deferred = None;
                self.rx.last = "drag cancelled".into();
                cx.request_redraw_all();
                true
            }
            Event::PressLost { .. } => { self.fm.drag.cancel(); self.fm.deferred = None; cx.request_redraw_all(); false }
            _ => false,
        }
    }

    /// Mail dropped on a sidebar row: moved or tagged as the menus do (the undo toast follows).
    fn drop_mail(&mut self, cx: &mut Cx<'_, Msg>, ids: Vec<String>, target: MailDrop) {
        let msgs: Vec<Value> = ids.iter().filter_map(|i| mail::email(i)).collect();
        match mdnd::mail_drop_action(&target, &msgs) {
            Some((action, ids)) => self.act(cx, ids, &action),
            None => {
                if let MailDrop::Folder(f) = &target { self.status = format!("Already in {}", self.tree.label(&Key::Folder(f.clone()))); }
            }
        }
    }

    /// Whether tree row `key` is the drop target now, and how lit (its fade).
    pub(super) fn drop_lit(&self, key: &Key) -> bool {
        match (self.fm.drag.target(), key) {
            (Some(MailDrop::Folder(f)), Key::Folder(k)) => f == k,
            (Some(MailDrop::Tag(t)), Key::Tag(k)) => t == k,
            _ => false,
        }
    }

    /// The card that follows the pointer while mail is carried: the subject of one message, or
    /// how many, with the count in an accent badge. The toolkit places it (`Drag::card_image`:
    /// right of and below the pointer, flipped to the left or above it at the window's edges)
    /// inside `window` less room for its shadow and badge.
    fn draw_drag_ghost(&mut self, p: &mut Painter, window: Rect) {
        if !self.fm.drag.is_dragging() { return; }
        let ids = self.fm.drag.source().cloned().unwrap_or_default();
        let n = ids.len();
        let pal = self.col.pal;
        let m = self.m;
        let text = if n == 1 {
            mail::email(&ids[0]).and_then(|e| e["subject"].as_str().map(String::from)).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "1 message".into())
        } else { format!("{n} messages") };
        let tw = p.measure(Face::Ui, m.text, &text).min(240.0);
        let Some(img) = self.fm.drag.card_image(16.0 + 16.0 + 8.0 + tw + 14.0, 32.0, window.inset(12.0)) else { return };
        let card = img.rect;
        let image = dnd::Image { rect: card.inset(-24.0), opacity: img.opacity };
        let under = dnd::begin_image(p, &image);
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, 8.0, pal.popup, pal.popup_line);
        p.icon(icons::MAIL, m.icon, card.x + 16.0, card.cy(), pal.muted);
        p.text(Face::Ui, m.text, card.x + 32.0, card.cy(), &text, pal.text, tw);
        if n > 1 {
            let label = n.to_string();
            let bw = (p.measure(Face::Semibold, m.text_small, &label) + 10.0).max(18.0);
            let badge = Rect::new(card.right() - bw / 2.0 - 2.0, card.y - 9.0 + 2.0, bw, 18.0);
            p.rbox(badge, 9.0, pal.accent);
            p.text_center(Face::Semibold, m.text_small, badge, &label, pal.on_accent);
        }
        dnd::end_image(p, &under, &image);
    }

    // ---------------- drawing ----------------

    /// Over the tree: the rename field (and its reason and menu).
    pub(super) fn draw_folder_rename(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter) {
        let Some(place) = self.rename_place(cx) else { return };
        let pal = self.col.pal;
        let (w, h) = cx.size();
        let Some((_, field)) = self.fm.rename.as_mut() else { return };
        let sel = field.field().has_selection() && field.field().preedit().is_none();
        let on = !sel && crate::ui::caret::on(true, crate::ui::caret::clip(place.frame(), place.view()));
        let caret = rename::draw(p, &pal, place, field, on);
        rename::draw_reason(p, &pal, place, field, Rect::new(0.0, 0.0, w, h));
        let caret = if field.menu_open() { None } else { caret };
        field.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h));
        cx.set_ime_focus(caret);
    }

    /// Over everything but the menus: the drag card and the confirm dialog.
    pub(super) fn draw_folder_ui(&mut self, cx: &Cx<'_, Msg>, p: &mut Painter) {
        let (w, h) = cx.size();
        self.draw_drag_ghost(p, Rect::new(0.0, 0.0, w, h));
        self.draw_folder_ask(cx, p);
    }

    // ---------------- automation ----------------

    /// `tree` (the rows with their rects), `list-rows` (the list's), `fask yes|no`, `drag-state`.
    pub(super) fn folder_command(&mut self, cx: &mut Cx<'_, Msg>, cmd: &str, rest: &str) -> String {
        match cmd {
            "tree" => {
                let area = self.side_parts(self.frame(cx).side).tree;
                let rows: Vec<Value> = self.tree.outline.visible().iter().enumerate().filter_map(|(i, r)| {
                    let rect = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
                    Some(json!({"i": i, "key": format!("{:?}", r.id), "label": self.tree.label(&r.id), "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h}))
                }).collect();
                Value::Array(rows).to_string()
            }
            "list-rows" => {
                let f = self.frame(cx);
                let body = self.list_body(&f);
                let rows: Vec<Value> = self.mlist.visible_rows().into_iter().filter_map(|r| {
                    let rect = self.mlist.row_rect(body, r)?;
                    Some(json!({"r": r, "id": self.mlist.rows.get(r).map(|m| m.id.clone()), "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h}))
                }).collect();
                Value::Array(rows).to_string()
            }
            "fask" => match (rest, self.fm.ask.is_some()) {
                (_, false) => "no question".into(),
                ("yes", true) => { self.ask_answer(cx, true); format!("ok {}", self.status) }
                (_, true) => { self.ask_answer(cx, false); "ok".into() }
            },
            _ => json!({"dragging": self.fm.drag.is_dragging(), "target": format!("{:?}", self.fm.drag.target()), "renaming": self.fm.rename.as_ref().map(|r| r.1.name().to_string()), "ask": format!("{:?}", self.fm.ask),
                "ask_focus": self.fm.ask.as_ref().map(|_| format!("{:?}", self.fm.ask_focus))}).to_string(),
        }
    }
}

/// The Move picker's row for the top level.
pub(super) const TOP: &str = "\u{1}top";

/// Why a folder name is refused: another folder under the same parent has it (any case).
fn name_taken(parent: Option<&str>, name: &str, except: Option<&str>) -> Option<String> {
    let taken = mail::mailboxes().iter().any(|m| m["parentId"].as_str() == parent && m["id"].as_str() != except
        && m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    taken.then(|| "A folder with that name is already there.".to_string())
}

/// A rename field with undo and redo in it (Ctrl+Z, Ctrl+Y: toolkit K-undo).
fn undoable(mut r: Rename) -> Rename { r.field_mut().set_undo(true); r }

#[cfg(test)]
mod careful_tests {
    use super::*;
    use crate::ui::confirm::{Choice, Key};

    #[test]
    fn turning_retention_on_is_hard_to_answer_yes_by_accident() {
        let a = Ask::Retention { account: "k".into(), label: "ann@example.com".into(), role: "trash".into(), days: 30 };
        // Cancel is the default: Enter (and Escape) answer Cancel; a repeat answers nothing
        assert_eq!(a.default_choice(), Choice::Cancel);
        assert!(matches!(Choice::Cancel.on_key(&KeyName::Enter, false), Some(Key::Answer(Choice::Cancel))));
        assert!(matches!(Choice::Cancel.on_key(&KeyName::Escape, false), Some(Key::Answer(Choice::Cancel))));
        assert!(Choice::Cancel.on_key(&KeyName::Enter, true).is_none());
        // input waits for it to settle; other questions do not
        assert!(settling(&a, Some(std::time::Duration::from_millis(100))));
        assert!(!settling(&a, Some(ASK_SETTLE)));
        assert!(!settling(&Ask::Empty("t".into()), Some(std::time::Duration::from_millis(100))));
    }
}
