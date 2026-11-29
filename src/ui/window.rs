//! The shell window: the toolkit host's `App`. It keeps the view state (the session, the
//! accounts, the folder tree, the splitters, the focus), turns the host's events into changes of
//! it, and draws it. Work that blocks (a restore, a folder or list load) runs on a worker and
//! comes back through `post::hop`; the window never waits.
//!
//! U4a: the message list and the reader are labelled empty panes (U4b fills them), the sign-in
//! screen is a placeholder that shows the restore's status line, and the account switcher's
//! "Add account", "Manage accounts", "Unified inbox" and "Sign out" only say so.
use super::folder_tree::{FolderTree, Key};
use super::layout::{self, Frame, RailItem};
use super::metrics::{dark_from, Colours, Metrics};
use super::timers::{refresh_for, Change, Timer, Timers};
use super::{background, demo, icons, post, shot, Msg};
use crate::{app, jmap, mail, settings};
use mdshared_app::backdrop::Backdrop;
use mdshared_ui::chrome::{self, WinButton};
use mdshared_ui::controls::display::{self, Avatar};
use mdshared_ui::controls::field::{self, FramedField};
use mdshared_ui::cursor::Cursor;
use mdshared_ui::focus::{self, Focus};
use mdshared_ui::gfx::{mix, Face, Painter, Rect, Rgb};
use mdshared_ui::host::{App, Button, Cx, Event, KeyPress};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::menu::{self, Item, MarkedItem, Menu};
use mdshared_ui::outline;
use mdshared_ui::overlay::Bubble;
use mdshared_ui::splitter::{self, Axis, Side, Splitter};
use mdshared_ui::textfield::{FieldInput, FieldOutcome};
use mdshared_ui::{glyph, pane, platform, window_state};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

/// What has the keyboard: the panes F6 moves between (`G*`) and the stops inside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fid {
    GTitle, GRail, GSide, GList, GReader,
    Search, Rail(RailItem), Head, Compose, Tree, Fold, List, Reader,
}

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Title,
    Caption(WinButton),
    Search,
    Rail(RailItem),
    Head,
    Compose,
    /// A row of the folder tree, by its index in `outline.visible()`.
    TreeRow(usize),
    Fold,
    /// A button of the folded strip, by its index in `FolderTree::strip`.
    Strip(usize),
    SideGrip,
    ListGrip,
}

/// The account switcher's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acct { Switch(usize), Add, Manage, Unified, SignOut }

/// The session the window shows.
enum Session {
    /// The demo data source, on this account.
    Demo { account: usize },
    /// A remembered session is being restored.
    Restoring,
    Live { client: Arc<jmap::Client>, user: String },
    /// No session: the sign-in placeholder, with the restore's status line.
    SignIn(String),
}

/// An account in the switcher.
#[derive(Clone, Debug, PartialEq)]
struct Account {
    name: String,
    email: String,
    unread: i64,
}

pub struct Shell {
    m: Metrics,
    col: Colours,
    /// The "theme" setting as read at start (or set by the automation channel).
    theme: String,
    system_dark: Option<bool>,
    demo: bool,
    /// Automation mode: the window never takes focus or comes to the front (`background`).
    background: bool,
    session: Session,
    accounts: Vec<Account>,
    active: usize,
    shared: crate::Shared,
    tree: FolderTree,
    tree_scroll: f32,
    /// The folder whose list is loaded.
    open: Option<String>,
    view: RailItem,
    side: Splitter,
    list: Splitter,
    saved: layout::Saved,
    search: FramedField,
    search_input: FieldInput,
    over_clear: bool,
    ime: bool,
    focus: Focus<Fid>,
    hover: Option<Target>,
    pressed: Option<Target>,
    /// Where the pointer was last (the wheel scrolls what is under it).
    pointer: (f32, f32),
    menu: Option<Menu<Acct>>,
    timers: Timers,
    push_types: HashSet<String>,
    blink: Option<Duration>,
    shots: Vec<(PathBuf, Sender<String>)>,
    status: String,
}

impl Shell {
    pub fn new(demo: bool) -> Shell {
        let m = Metrics::DEFAULT;
        let theme = settings::str_pref("theme", "dark");
        let system_dark = crate::platform::system_dark();
        let (mut side, mut list) = layout::splitters(&m);
        let saved = layout::load();
        if let Some(s) = &saved.sidebar { side.apply_setting(s); }
        if let Some(s) = &saved.list { list.apply_setting(s); }
        Shell {
            m,
            col: Colours::new(dark_from(&theme, system_dark)),
            theme,
            system_dark,
            demo,
            background: background::wanted(),
            session: Session::Restoring,
            accounts: Vec::new(),
            active: 0,
            shared: Arc::new(std::sync::Mutex::new(None)),
            tree: FolderTree::new(),
            tree_scroll: 0.0,
            open: None,
            view: RailItem::Mail,
            side,
            list,
            saved,
            search: FramedField::new().with_icon(icons::SEARCH).with_placeholder("Search mail"),
            search_input: FieldInput::new(),
            over_clear: false,
            ime: false,
            focus: Focus::new(),
            hover: None,
            pressed: None,
            pointer: (0.0, 0.0),
            menu: None,
            timers: Timers::new(),
            push_types: HashSet::new(),
            blink: None,
            shots: Vec::new(),
            status: String::new(),
        }
    }

    pub fn dark(&self) -> bool { self.col.pal.dark }

    fn frame(&self, cx: &Cx<'_, Msg>) -> Frame {
        let (w, h) = cx.size();
        layout::frame(w, h, &self.m, &self.side, &self.list)
    }

    fn folded(&self) -> bool { self.side.collapsed() == Some(Side::A) }

    // ---------------- the session: demo and real ----------------

    fn start_demo(&mut self, cx: &mut Cx<'_, Msg>) {
        self.accounts = demo::accounts().into_iter().enumerate()
            .map(|(i, a)| Account { name: a.name, email: a.email, unread: demo::inbox_unread(i) }).collect();
        self.switch_demo(cx, 0);
    }

    fn switch_demo(&mut self, cx: &mut Cx<'_, Msg>, account: usize) {
        let Some(a) = demo::accounts().into_iter().nth(account) else { return };
        self.session = Session::Demo { account };
        self.active = account;
        mail::forget_list();
        mail::install_mailboxes(&a.id, &a.scope, demo::mailboxes(account));
        self.tree.clear();
        self.open = None;
        self.tree_scroll = 0.0;
        self.folders_changed(cx);
        self.open_folder(cx, &demo::inbox(account));
    }

    /// Start-up without the demo: restore the remembered session on a worker, then show its
    /// folders; without one, the sign-in placeholder.
    fn start_real(&mut self) {
        self.session = Session::Restoring;
        let st = self.shared.clone();
        std::thread::spawn(move || {
            let (v, source) = match app::startup() {
                app::Startup::Restore(v, source) => (v, source),
                app::Startup::Unreadable(msg) => { post::hop(move |sh, cx| sh.sign_in_needed(cx, msg)); return; }
                app::Startup::Form => { post::hop(|sh, cx| sh.sign_in_needed(cx, String::new())); return; }
            };
            let gen = app::session_gen();
            let Some((res, v)) = app::restore_connect(v, false, Some(source), gen) else { return };
            let c = match res {
                Ok(c) => c,
                Err((msg, _)) => { post::hop(move |sh, cx| sh.sign_in_needed(cx, msg)); return; }
            };
            let server = v["server"].as_str().unwrap_or("").to_string();
            let user = v["user"].as_str().unwrap_or("").to_string();
            let (remember, origin) = app::restored_remember(&v);
            let Some(session) = app::begin_session(&st, c, &server, &user, remember, origin, gen) else { return };
            let load = mail::fetch_mailboxes(&session.client, None);
            let names = app::account_names();
            post::hop(move |sh, cx| sh.session_up(cx, session, load, names));
        });
    }

    fn sign_in_needed(&mut self, cx: &mut Cx<'_, Msg>, status: String) {
        self.session = Session::SignIn(status);
        self.accounts.clear();
        self.tree.clear();
        self.open = None;
        cx.request_redraw_all();
    }

    /// A restored session is up (UI thread): its folders, the accounts, live updates.
    fn session_up(&mut self, cx: &mut Cx<'_, Msg>, s: app::Session, load: Result<mail::MailboxLoad, String>, names: Vec<String>) {
        let client = s.client.clone();
        self.accounts = names.iter().map(|n| Account { name: n.clone(), email: n.clone(), unread: 0 }).collect();
        self.active = names.iter().position(|n| *n == s.user).unwrap_or_else(|| {
            self.accounts.insert(0, Account { name: s.user.clone(), email: s.name.clone(), unread: 0 });
            0
        });
        self.session = Session::Live { client: client.clone(), user: s.user.clone() };
        match load {
            Ok(load) => {
                if let Some(inbox) = mail::mailboxes_loaded(&client, load) {
                    self.folders_changed(cx);
                    if let Some(id) = inbox { self.open_folder(cx, &id); }
                }
            }
            Err(e) => self.status = format!("Could not load the folders: {e}"),
        }
        app::watch_push(client, |types| { post::post(Msg::Push(types)); }, || {
            post::hop(|sh, cx| sh.sign_in_needed(cx, "The server turned the saved sign-in down; sign in again.".into()));
        });
        cx.request_redraw_all();
    }

    /// The folders were (re)loaded: the tree, the counts, the title.
    fn folders_changed(&mut self, cx: &mut Cx<'_, Msg>) {
        let rows = mail::folder_rows();
        let tags = mail::tag_rows();
        self.tree.sync(&rows, &tags, |f| f.id.starts_with("__") || !mail::mailbox_role(&f.id).is_empty());
        let inbox = rows.iter().find(|f| mail::mailbox_role(&f.id) == "inbox").map(|f| f.unread as i64).unwrap_or(0);
        if let Some(a) = self.accounts.get_mut(self.active) { a.unread = inbox; }
        // a folder that went away handed the selection to another: show that one's list
        if self.open.is_some() { self.follow_selection(cx); }
        cx.set_title(&mail::window_title());
        cx.request_redraw_all();
    }

    /// The tree moved the selection by itself (folding hid it, its folder went away): the list
    /// follows.
    fn follow_selection(&mut self, cx: &mut Cx<'_, Msg>) {
        if let Some(id) = self.tree.selected_folder().map(String::from) {
            if self.open.as_deref() != Some(id.as_str()) { self.open_folder(cx, &id); }
        }
    }

    /// Opens a folder: selects it in the tree and loads its first page into the list state.
    fn open_folder(&mut self, cx: &mut Cx<'_, Msg>, id: &str) {
        self.tree.select_folder(id);
        self.open = Some(id.to_string());
        self.reveal_selection(cx);
        let load = mail::start_list(crate::folder_filter_for(Some(id.to_string()), None));
        match &self.session {
            Session::Demo { account } => {
                let now = chrono::Utc::now().timestamp();
                mail::list_landed_local(load.generation, demo::page(*account, id, 0, load.page, now));
            }
            Session::Live { client, .. } => {
                let c = client.clone();
                std::thread::spawn(move || {
                    let res = mail::fetch_list(&c, load.filter.clone(), load.page, &[], load.unread_first);
                    post::hop(move |_, cx| { mail::list_loaded(&c, load.generation, res); cx.request_redraw_all(); });
                });
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// Reload the folders after a push (live session).
    fn reload_folders(&mut self) {
        let Session::Live { client, .. } = &self.session else { return };
        let c = client.clone();
        let since = mail::mailboxes_since(&c, false);
        std::thread::spawn(move || {
            let Ok(load) = mail::fetch_mailboxes(&c, since) else { return };
            post::hop(move |sh, cx| {
                if mail::mailboxes_loaded(&c, load).is_some() { sh.folders_changed(cx); }
            });
        });
    }

    fn push_fired(&mut self, cx: &mut Cx<'_, Msg>) {
        let types = std::mem::take(&mut self.push_types);
        let r = refresh_for(types.iter().map(|s| s.as_str()));
        if r.folders { self.reload_folders(); }
        if r.new_mail {
            if let Session::Live { client, .. } = &self.session { app::check_new_mail(client.clone()); }
        }
        if r.list {
            if let Some(id) = self.tree.selected_folder().map(String::from) {
                // U4b keeps the list in step with `Email/queryChanges`; until then a reload
                if matches!(self.session, Session::Live { .. }) { self.open_folder(cx, &id); }
            }
        }
    }

    // ---------------- layout state ----------------

    fn save_layout(&mut self, cx: &Cx<'_, Msg>) {
        self.saved.sidebar = Some(self.side.to_setting());
        self.saved.list = Some(self.list.to_setting());
        if let Some(w) = window_state::capture(cx.window()) { self.saved.window = Some(w.to_setting()); }
        layout::save(&self.saved);
    }

    fn restore_window(&self, cx: &mut Cx<'_, Msg>) {
        let Some(state) = self.saved.window.as_deref().and_then(window_state::WindowState::from_setting) else { return };
        let monitors = window_state::monitors(cx.window());
        if let Some(pl) = window_state::restore(&state, &monitors) {
            mdshared_ui::place::set(cx.window(), pl.rect);
            // maximizing shows the window activated (`ShowWindow`): not for a background window
            if pl.maximized && !self.background { cx.window().set_maximized(true); }
        }
    }

    fn set_theme(&mut self, cx: &mut Cx<'_, Msg>) {
        let dark = dark_from(&self.theme, self.system_dark);
        if dark != self.col.pal.dark {
            self.col = Colours::new(dark);
            crate::set_dark(dark);
            cx.set_dark(dark);
            cx.set_backdrop(Backdrop::Mica, &self.col.pal);
            cx.request_redraw_all();
        }
    }

    fn toggle_fold(&mut self, cx: &mut Cx<'_, Msg>) {
        self.side.toggle_collapse(Side::A);
        self.timers.arm(Timer::SaveLayout, cx.now());
        self.hover = None;
        cx.request_redraw_all();
    }

    // ---------------- hits ----------------

    fn target(&self, cx: &Cx<'_, Msg>, x: f32, y: f32) -> Option<Target> {
        let (w, _) = cx.size();
        let f = self.frame(cx);
        for (n, b) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
            if layout::caption(w, n).contains(x, y) { return Some(Target::Caption(b)); }
        }
        // the search field's hit comes before the title row's, which takes the rest of the row
        if f.search.is_some_and(|r| r.contains(x, y)) { return Some(Target::Search); }
        if f.title.contains(x, y) { return Some(Target::Title); }
        if self.side.hit(layout::body(w, cx.size().1, &self.m), Axis::Horizontal, x, y) { return Some(Target::SideGrip); }
        if self.list.hit(f.content, Axis::Horizontal, x, y) { return Some(Target::ListGrip); }
        if f.rail.contains(x, y) {
            return layout::rail_items(f.rail, &self.m).into_iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| Target::Rail(i));
        }
        if f.side.contains(x, y) && self.has_folders() {
            if self.folded() {
                let s = layout::strip_parts(f.side, &self.m);
                if s.compose.contains(x, y) { return Some(Target::Compose); }
                if s.unfold.contains(x, y) { return Some(Target::Fold); }
                return (0..self.tree.strip().len()).map(|i| (i, layout::strip_item(s.items, &self.m, i)))
                    .find(|(_, r)| r.contains(x, y) && r.bottom() <= s.items.bottom()).map(|(i, _)| Target::Strip(i));
            }
            let s = layout::side_parts(f.side, &self.m);
            if s.head.contains(x, y) { return Some(Target::Head); }
            if s.compose.contains(x, y) { return Some(Target::Compose); }
            if s.fold.contains(x, y) { return Some(Target::Fold); }
            return self.tree.outline.row_at(s.tree, self.m.row_pitch, self.tree_scroll, x, y).map(Target::TreeRow);
        }
        None
    }

    fn has_folders(&self) -> bool { matches!(self.session, Session::Demo { .. } | Session::Live { .. }) }

    /// Scrolls the tree so the selected row shows.
    fn reveal_selection(&mut self, cx: &Cx<'_, Msg>) {
        let Some(i) = self.tree.outline.selected_index() else { return };
        let area = layout::side_parts(self.frame(cx).side, &self.m).tree;
        let rows = self.tree.outline.rows(self.m.row_pitch, area.h, self.tree_scroll);
        self.tree_scroll = rows.reveal(i);
    }

    fn scroll_tree(&mut self, dy: f32, view: f32) {
        let max = (self.tree.outline.visible().len() as f32 * self.m.row_pitch - view).max(0.0);
        self.tree_scroll = (self.tree_scroll - dy).clamp(0.0, max);
    }

    // ---------------- actions ----------------

    fn activate(&mut self, cx: &mut Cx<'_, Msg>, t: Target) {
        match t {
            Target::Caption(WinButton::Close) => { self.save_layout(cx); cx.exit(); }
            // both go through `ShowWindow`, which activates: a background window keeps its size
            Target::Caption(WinButton::Max | WinButton::Min) if self.background => {
                self.status = "maximize/minimize skipped (background window)".into();
            }
            Target::Caption(WinButton::Max) => cx.toggle_maximize(),
            Target::Caption(WinButton::Min) => cx.minimize(),
            Target::Rail(RailItem::Account) => {
                let r = layout::rail_items(self.frame(cx).rail, &self.m).into_iter().find(|(i, _)| *i == RailItem::Account).map(|(_, r)| r);
                if let Some(r) = r { self.open_menu(r); }
            }
            Target::Rail(i) if i.is_view() => { self.view = i; self.status.clear(); }
            Target::Rail(i) => self.status = format!("{} is not built yet (U8).", i.label()),
            Target::Head => { let r = layout::side_parts(self.frame(cx).side, &self.m).head; self.open_menu(r); }
            Target::Compose => self.status = "The composer is not built yet (U6).".into(),
            Target::Fold => self.toggle_fold(cx),
            Target::Strip(i) => {
                if let Some(Key::Folder(id)) = self.tree.strip().get(i).cloned() { self.open_folder(cx, &id); }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// A press on tree row `i`: a section or the chevron folds, a folder opens.
    fn press_row(&mut self, cx: &mut Cx<'_, Msg>, i: usize, x: f32, clicks: u32) {
        let Some(row) = self.tree.outline.visible().get(i).cloned() else { return };
        let area = layout::side_parts(self.frame(cx).side, &self.m).tree;
        let chev = Rect::new(area.x + 4.0 + row.depth as f32 * self.m.indent, 0.0, 18.0, 1.0);
        let on_chev = row.has_children && x >= chev.x && x < chev.right();
        match &row.id {
            Key::Section(_) => { self.tree.outline.toggle(&row.id); }
            _ if on_chev || (clicks == 2 && row.has_children) => { self.tree.outline.toggle(&row.id); }
            Key::Folder(id) => { let id = id.clone(); self.open_folder(cx, &id); }
            Key::Tag(_) => { self.tree.outline.select(&row.id); }
        }
        self.follow_selection(cx);
        self.focus.focus(Fid::Tree);
        self.focus.pointer_used();
        cx.request_redraw_all();
    }

    fn open_menu(&mut self, anchor: Rect) {
        let mut items: Vec<MarkedItem<Acct>> = self.accounts.iter().enumerate().map(|(i, a)| {
            let label = if a.email != a.name { format!("{}  ({})", a.name, a.email) } else { a.name.clone() };
            let hint = if a.unread > 0 { a.unread.to_string() } else { String::new() };
            Item::new(Acct::Switch(i), menu::escape_access(&label)).hint(hint).radio(i == self.active)
        }).collect();
        items.push(Item::new(Acct::Add, "Add account").icon(icons::PLUS).sep().into());
        items.push(Item::new(Acct::Manage, "Manage accounts").icon(icons::GEAR).into());
        items.push(Item::new(Acct::Unified, "Unified inbox").checked(crate::unified::enabled()).into());
        if let Some(a) = self.accounts.get(self.active) {
            items.push(Item::new(Acct::SignOut, menu::escape_access(&format!("Sign out of {}", a.email))).icon(icons::SIGN_OUT).sep().into());
        }
        let mut m = Menu::new_marked(items, anchor.x, anchor.bottom(), false).around(anchor).min_width(260.0);
        m.set_high_contrast(false);
        self.menu = Some(m);
    }

    fn menu_chose(&mut self, cx: &mut Cx<'_, Msg>, a: Acct) {
        self.menu = None;
        match a {
            Acct::Switch(i) if i == self.active => {}
            Acct::Switch(i) => match self.session {
                Session::Demo { .. } => self.switch_demo(cx, i),
                _ => self.status = "Switching to another saved account comes with the sign-in screen (U4b).".into(),
            },
            Acct::Add | Acct::Manage => self.status = "Accounts are managed on the sign-in screen and in Settings (not built yet).".into(),
            Acct::Unified => self.status = "The unified inbox is turned on in Settings (not built yet).".into(),
            Acct::SignOut => self.status = "Sign out comes with the sign-in screen (U4b).".into(),
        }
        cx.request_redraw_all();
    }

    /// Keys for the open account menu.
    fn menu_key(&mut self, cx: &mut Cx<'_, Msg>, k: &KeyPress) {
        let Some(m) = self.menu.as_mut() else { return };
        match &k.name {
            Some(KeyName::Down) => m.step(true),
            Some(KeyName::Up) => m.step(false),
            Some(KeyName::Escape) | Some(KeyName::Tab) => self.menu = None,
            Some(KeyName::Enter) | Some(KeyName::Space) => {
                if let Some(a) = m.chosen() { self.menu_chose(cx, a); }
            }
            Some(KeyName::Char(c)) => {
                if let Some(a) = m.access_key(*c) { self.menu_chose(cx, a); }
            }
            _ => {}
        }
        cx.request_redraw_all();
    }

    /// Keys that no field took.
    fn key(&mut self, cx: &mut Cx<'_, Msg>, k: KeyPress) {
        if self.menu.is_some() { return self.menu_key(cx, &k); }
        let Some(name) = k.name.clone() else { return };
        let focused = self.focus.focused();
        let plain = k.mods == Mods::default();
        match name {
            KeyName::F(6) => { self.focus.key_used(); self.focus.next_group(k.mods.shift); }
            KeyName::Tab if !k.mods.ctrl => { self.focus.key_used(); self.focus.tab(k.mods.shift); }
            // Bulwark's "/" puts the keyboard in the search field
            KeyName::Char('/') if plain && focused != Some(Fid::Search) => { self.focus.focus(Fid::Search); self.focus.key_used(); }
            KeyName::Escape if focused == Some(Fid::Search) => { self.focus.focus(Fid::Tree); }
            KeyName::Escape => self.status.clear(),
            _ => match focused {
                Some(Fid::Tree) if !self.folded() => self.tree_key(cx, &name),
                Some(Fid::Tree) => self.strip_key(cx, &name),
                Some(Fid::Rail(it)) => match name {
                    KeyName::Enter | KeyName::Space => self.activate(cx, Target::Rail(it)),
                    KeyName::Down | KeyName::Up => {
                        let all: Vec<RailItem> = RailItem::TOP.iter().chain(RailItem::FOOT.iter()).copied().collect();
                        let i = all.iter().position(|x| *x == it).unwrap_or(0);
                        let j = if name == KeyName::Down { (i + 1) % all.len() } else { (i + all.len() - 1) % all.len() };
                        self.focus.focus(Fid::Rail(all[j]));
                    }
                    _ => {}
                },
                Some(Fid::Head) if matches!(name, KeyName::Enter | KeyName::Space | KeyName::Down) => self.activate(cx, Target::Head),
                Some(Fid::Compose) if matches!(name, KeyName::Enter | KeyName::Space) => self.activate(cx, Target::Compose),
                Some(Fid::Fold) if matches!(name, KeyName::Enter | KeyName::Space) => self.toggle_fold(cx),
                _ => {}
            },
        }
        cx.request_redraw_all();
    }

    fn tree_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName) {
        let area = layout::side_parts(self.frame(cx).side, &self.m).tree;
        let page = self.tree.outline.rows(self.m.row_pitch, area.h, self.tree_scroll).page();
        let key = match name {
            KeyName::Up => outline::Key::Up,
            KeyName::Down => outline::Key::Down,
            KeyName::Home => outline::Key::Home,
            KeyName::End => outline::Key::End,
            KeyName::PageUp => outline::Key::PageUp,
            KeyName::PageDown => outline::Key::PageDown,
            KeyName::Left => outline::Key::Left,
            KeyName::Right => outline::Key::Right,
            KeyName::Char('*') => outline::Key::ExpandAll,
            KeyName::Enter | KeyName::Space => {
                match self.tree.outline.selected().cloned() {
                    Some(Key::Folder(id)) => self.open_folder(cx, &id),
                    Some(k @ Key::Section(_)) => { self.tree.outline.toggle(&k); }
                    _ => {}
                }
                return;
            }
            _ => return,
        };
        let before = self.tree.outline.selected().cloned();
        if self.tree.outline.key(key, page) {
            self.reveal_selection(cx);
            // moving the selection opens the folder, as Bulwark's sidebar does on a click
            if self.tree.outline.selected() != before.as_ref() {
                if let Some(id) = self.tree.selected_folder().map(String::from) { self.open_folder(cx, &id); }
            }
        }
    }

    fn strip_key(&mut self, cx: &mut Cx<'_, Msg>, name: &KeyName) {
        let strip = self.tree.strip();
        let at = self.tree.outline.selected().and_then(|s| strip.iter().position(|k| k == s));
        let to = match (name, at) {
            (KeyName::Down, Some(i)) => (i + 1).min(strip.len().saturating_sub(1)),
            (KeyName::Up, Some(i)) => i.saturating_sub(1),
            (KeyName::Down | KeyName::Home, None) | (KeyName::Home, _) => 0,
            (KeyName::End, _) => strip.len().saturating_sub(1),
            _ => return,
        };
        if let Some(Key::Folder(id)) = strip.get(to).cloned() { self.open_folder(cx, &id); }
    }

    /// The search field's first refusal of an event; true when it took it.
    fn search_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(r) = self.frame(cx).search else { return false };
        let focused = self.focus.is_focused(Fid::Search);
        let outcome = self.search.on_event(cx, &mut self.search_input, r, focused, event);
        match outcome {
            FieldOutcome::Focus => {
                self.focus.focus(Fid::Search);
                self.focus.pointer_used();
                self.menu = None;
                cx.request_redraw_all();
            }
            FieldOutcome::Edited => { self.timers.arm(Timer::Search, cx.now()); }
            _ => {}
        }
        outcome.taken()
    }

    /// After every event: the host hears of the timers, the input method follows the search
    /// field's focus.
    fn after(&mut self, cx: &mut Cx<'_, Msg>) {
        if self.background { background::keep(cx.window(), false); }
        for c in self.timers.take_changes() {
            match c {
                Change::Set(t, at) => cx.timer_at(t.name(), at),
                Change::Cancel(t) => { cx.cancel_timer(t.name()); }
            }
        }
        let want = self.focus.is_focused(Fid::Search) && cx.focused();
        if want != self.ime {
            self.ime = want;
            let caret = self.frame(cx).search.map(|r| self.search.text_rect(r));
            cx.set_ime_focus(if want { caret } else { None });
        }
    }

    // ---------------- automation ----------------

    /// A line of the automation channel. None: answered later (a screenshot, after the frame).
    fn automation(&mut self, cx: &mut Cx<'_, Msg>, line: &str, reply: &Sender<String>) -> Option<String> {
        let (cmd, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        let num = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok());
        let mut args = rest.split_whitespace();
        Some(match cmd {
            "screenshot" if !rest.is_empty() => {
                self.shots.push((PathBuf::from(rest), reply.clone()));
                cx.request_redraw_all();
                return None;
            }
            "screenshot" => "usage: screenshot PATH".into(),
            "shell" => self.describe(cx).to_string(),
            "fold" => {
                let want = match rest { "on" => true, "off" => false, _ => !self.folded() };
                if want != self.folded() { self.toggle_fold(cx); }
                format!("folded {}", self.folded())
            }
            "theme" if ["light", "dark", "system"].contains(&rest) => {
                self.theme = rest.into();
                self.system_dark = crate::platform::system_dark();
                self.set_theme(cx);
                format!("dark {}", self.dark())
            }
            "theme" => "usage: theme light|dark|system".into(),
            "hover" | "click" => match (num(args.next()), num(args.next())) {
                (Some(x), Some(y)) => {
                    self.event(cx, Event::PointerMove { x, y });
                    if cmd == "click" {
                        self.event(cx, Event::Press { x, y, button: Button::Left, clicks: 1 });
                        self.event(cx, Event::Release { x, y, button: Button::Left });
                    }
                    "ok".into()
                }
                _ => format!("usage: {cmd} X Y"),
            },
            "key" => match mdshared_ui::keys::parse(rest) {
                Some(chord) => {
                    let text = match &chord.key { KeyName::Char(c) => Some(c.to_string()), _ => None };
                    self.event(cx, Event::Key(KeyPress { name: Some(chord.key), mods: chord.mods, text, repeat: false }));
                    "ok".into()
                }
                None => format!("unknown key {rest}"),
            },
            "type" => { self.event(cx, Event::Text(rest.to_string())); "ok".into() }
            "resize" => match (num(args.next()), num(args.next())) {
                (Some(w), Some(h)) => {
                    let _ = cx.window().request_inner_size(winit::dpi::LogicalSize::new(w as f64, h as f64));
                    "ok".into()
                }
                _ => "usage: resize W H".into(),
            },
            "folder" if self.tree.folder(rest).is_some() => { self.open_folder(cx, rest); "ok".into() }
            "folder" => format!("no folder {rest}"),
            "account" => match rest.parse::<usize>() {
                Ok(i) if i < self.accounts.len() => { self.menu_chose(cx, Acct::Switch(i)); "ok".into() }
                _ => "usage: account N".into(),
            },
            "menu" => {
                let r = if self.folded() {
                    layout::rail_items(self.frame(cx).rail, &self.m).into_iter().find(|(i, _)| *i == RailItem::Account).map(|(_, r)| r).unwrap_or_default()
                } else {
                    layout::side_parts(self.frame(cx).side, &self.m).head
                };
                self.open_menu(r);
                cx.request_redraw_all();
                "ok".into()
            }
            _ => crate::automation::command(line),
        })
    }

    /// The window's state for the automation channel's `shell`.
    fn describe(&self, cx: &Cx<'_, Msg>) -> Value {
        let (w, h) = cx.size();
        let (total, loaded) = mail::list_counts();
        json!({
            "demo": self.demo,
            "background": self.background,
            "focused": cx.focused(),
            "session": match &self.session {
                Session::Demo { .. } => "demo", Session::Restoring => "restoring", Session::Live { .. } => "live", Session::SignIn(_) => "sign-in",
            },
            "status": match &self.session { Session::SignIn(s) if self.status.is_empty() => s.clone(), _ => self.status.clone() },
            "size": [w, h],
            "scale": cx.scale(),
            "dark": self.dark(),
            "theme": self.theme,
            "folded": self.folded(),
            "sidebar": self.side.to_setting(),
            "list": self.list.to_setting(),
            "view": self.view.label(),
            "accounts": self.accounts.iter().map(|a| json!({"name": a.name, "email": a.email, "unread": a.unread})).collect::<Vec<_>>(),
            "active": self.active,
            "folder": self.tree.selected_folder(),
            "rows": self.tree.outline.visible().len(),
            "strip": self.tree.strip().len(),
            "list_total": total,
            "list_loaded": loaded,
            "search": self.search.text(),
            "focus": self.focus.focused().map(|f| format!("{f:?}")),
            "menu": self.menu.is_some(),
            "timers": super::timers::Timer::ALL.iter().filter(|t| self.timers.is_armed(**t)).map(|t| t.name()).collect::<Vec<_>>(),
        })
    }

    // ---------------- drawing ----------------

    fn declare_focus(&mut self, has_search: bool) {
        let folded = self.folded();
        let has_folders = self.has_folders();
        let f = &mut self.focus;
        f.begin_frame();
        if has_search { f.add_in_group(Fid::GTitle, Fid::Search); }
        for it in RailItem::TOP.iter().chain(RailItem::FOOT.iter()) { f.add_in_group(Fid::GRail, Fid::Rail(*it)); }
        if has_folders {
            if !folded { f.add_in_group(Fid::GSide, Fid::Head); }
            f.add_in_group(Fid::GSide, Fid::Compose);
            f.add_in_group(Fid::GSide, Fid::Tree);
            f.add_in_group(Fid::GSide, Fid::Fold);
        }
        f.add_in_group(Fid::GList, Fid::List);
        f.add_in_group(Fid::GReader, Fid::Reader);
        f.end_frame();
    }

    /// Where the focus ring of `id` goes.
    fn focus_rect(&self, cx: &Cx<'_, Msg>, id: Fid) -> Option<Rect> {
        let f = self.frame(cx);
        match id {
            Fid::Rail(i) => layout::rail_items(f.rail, &self.m).into_iter().find(|(x, _)| *x == i).map(|(_, r)| r),
            Fid::Head => Some(layout::side_parts(f.side, &self.m).head),
            Fid::Compose if self.folded() => Some(layout::strip_parts(f.side, &self.m).compose),
            Fid::Compose => Some(layout::side_parts(f.side, &self.m).compose),
            Fid::Fold if self.folded() => Some(layout::strip_parts(f.side, &self.m).unfold),
            Fid::Fold => Some(layout::side_parts(f.side, &self.m).fold),
            Fid::Tree if self.folded() => {
                let s = layout::strip_parts(f.side, &self.m);
                let i = self.tree.outline.selected().and_then(|k| self.tree.strip().iter().position(|x| x == k))?;
                Some(layout::strip_item(s.items, &self.m, i))
            }
            Fid::Tree => {
                let area = layout::side_parts(f.side, &self.m).tree;
                let i = self.tree.outline.selected_index()?;
                let r = self.tree.outline.rect(area, self.m.row_pitch, self.tree_scroll, i)?;
                Some(row_box(r, &self.m))
            }
            Fid::List => Some(f.list.inset(4.0)),
            Fid::Reader => Some(f.reader.inset(4.0)),
            _ => None,
        }
    }

    fn draw_title(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.title, pal.title);
        cx.frost(p, f.title);
        p.icon(icons::MAIL, m.mark_icon, 24.0, f.title.cy(), pal.accent);
        p.text(Face::Semibold, m.mark_text, 38.0, f.title.cy(), "Barbican", pal.text, m.mark_w - 44.0);
        if let Some(r) = f.search {
            let look = field::Look {
                focused: self.focus.is_focused(Fid::Search) && cx.focused(),
                hovered_clear: self.over_clear,
                pressed_clear: self.search.clear_held(),
                high_contrast: cx.high_contrast(),
                ..field::Look::default()
            };
            field::draw_blinking(p, &pal, cx.anim(), "search", self.blink, r, &mut self.search, look);
            if look.focused { cx.animating(r); }
            // the "/" that puts the keyboard here, while the field is empty and not in use
            if self.search.text().is_empty() && !look.focused {
                let k = Rect::new(r.right() - 30.0, r.y + 6.0, 20.0, r.h - 12.0);
                p.frame(k, 4.0, pal.bar, pal.line);
                p.text_center(Face::Ui, m.text_small, k, "/", pal.muted);
            }
        }
        let (w, _) = cx.size();
        for (n, b) in [(0, WinButton::Close), (1, WinButton::Max), (2, WinButton::Min)] {
            let t = Some(Target::Caption(b));
            chrome::draw_win_button(p, &pal, b, layout::caption(w, n), cx.maximized(), self.hover == t, self.pressed == t);
        }
        // snap layouts over the maximize button, less the resize band at the top
        let mut max = layout::caption(w, 1);
        if !cx.maximized() { max.y += mdshared_ui::window::EDGE; max.h -= mdshared_ui::window::EDGE; }
        cx.set_maximize_button(Some(max));
    }

    fn button_fill(&self, p: &mut Painter, r: Rect, t: Target, on: bool) {
        let pal = self.col.pal;
        if on {
            p.rbox(r, self.m.radius, pal.on);
        } else if self.hover == Some(t) {
            p.rbox(r, self.m.radius, if self.pressed == Some(t) { pal.press } else { pal.hover });
        }
    }

    /// A count pill at the top right of a square button.
    fn small_badge(&self, p: &mut Painter, btn: Rect, n: i64, strong: bool) {
        if n <= 0 { return; }
        let text = if n > 999 { "999+".to_string() } else { n.to_string() };
        let w = (p.measure(Face::Semibold, 10.0, &text) + 8.0).max(self.m.badge_h);
        let r = Rect::new(btn.right() - w + 4.0, btn.y - 3.0, w, self.m.badge_h);
        let pal = self.col.pal;
        if strong {
            p.rbox(r, r.h / 2.0, pal.accent);
            p.text_center(Face::Semibold, 10.0, r, &text, pal.on_accent);
        } else {
            p.text_center(Face::Semibold, 10.0, r, &text, pal.muted);
        }
    }

    fn avatar(&self, p: &mut Painter, r: Rect, name: &str) {
        let mut pal = self.col.pal;
        pal.accent = self.col.tile(name);
        pal.on_accent = [255, 255, 255];
        let ini = initials(name);
        display::draw_avatar(p, &pal, r, Avatar::Initials(&ini));
    }

    fn draw_rail(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.rail, pal.title);
        cx.frost(p, f.rail);
        let inbox_unread = self.accounts.get(self.active).map(|a| a.unread).unwrap_or(0);
        for (it, r) in layout::rail_items(f.rail, &m) {
            let t = Target::Rail(it);
            if it == RailItem::Account {
                self.button_fill(p, r, t, false);
                let name = self.accounts.get(self.active).map(|a| a.name.clone()).unwrap_or_default();
                let a = Rect::new(r.cx() - m.rail_avatar / 2.0, r.cy() - m.rail_avatar / 2.0, m.rail_avatar, m.rail_avatar);
                if name.is_empty() { p.icon(it.icon(), m.rail_icon, r.cx(), r.cy(), pal.text); } else { self.avatar(p, a, &name); }
                continue;
            }
            let on = it == self.view && it.is_view();
            self.button_fill(p, r, t, on);
            if on {
                p.rbox(Rect::new(f.rail.x + 3.0, r.y + m.mark_bar_inset, m.mark_bar_w, r.h - 2.0 * m.mark_bar_inset), 1.5, pal.accent);
            }
            p.icon(it.icon(), m.rail_icon, r.cx(), r.cy(), pal.text);
            if it == RailItem::Mail { self.small_badge(p, r, inbox_unread, true); }
        }
    }

    fn draw_sidebar(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.side, pal.title);
        cx.frost(p, f.side);
        if !self.has_folders() { return; }
        if self.folded() { return self.draw_strip(cx, p, f); }
        let s = layout::side_parts(f.side, &m);
        // the account head
        self.button_fill(p, s.head, Target::Head, self.menu.is_some());
        if let Some(a) = self.accounts.get(self.active).cloned() {
            let av = Rect::new(s.head.x + 8.0, s.head.cy() - m.head_avatar / 2.0, m.head_avatar, m.head_avatar);
            self.avatar(p, av, &a.name);
            let tx = av.right() + 10.0;
            let tw = s.head.right() - 28.0 - tx;
            p.text(Face::Semibold, m.text, tx, s.head.cy() - 8.0, &a.name, pal.text, tw);
            p.text(Face::Ui, m.text_small, tx, s.head.cy() + 9.0, &a.email, pal.muted, tw);
            p.icon(glyph::DOWN, 12.0, s.head.right() - 14.0, s.head.cy(), pal.muted);
        }
        self.draw_compose(p, s.compose, false);
        // the tree
        let area = s.tree;
        let clip = p.clip(area);
        let rows = self.tree.outline.rows(m.row_pitch, area.h, self.tree_scroll);
        let visible: Vec<_> = self.tree.outline.visible().to_vec();
        for i in rows.visible() {
            let Some(row) = visible.get(i) else { continue };
            let Some(r) = self.tree.outline.rect(area, m.row_pitch, self.tree_scroll, i) else { continue };
            let b = row_box(r, &m);
            let selected = self.tree.outline.selected() == Some(&row.id);
            let hot = self.hover == Some(Target::TreeRow(i));
            if !matches!(row.id, Key::Section(_)) {
                pane::draw_row_fill(p, &pal, b, hot, hot && self.pressed == Some(Target::TreeRow(i)), selected);
            }
            let x = b.x + 4.0 + row.depth as f32 * m.indent;
            let chev_cx = x + 8.0;
            let id = format!("tree:{:?}", row.id);
            if row.has_children {
                glyph::draw_disclosure_animated(p, cx.anim(), id.as_str(), chev_cx, b.cy(), m.chevron, row.expanded, pal.muted);
            }
            let icon_cx = x + 26.0;
            let text_x = icon_cx + 14.0;
            match &row.id {
                Key::Section(sec) => {
                    p.text(Face::Semibold, m.text_small, x + 20.0, b.cy(), sec.label(), pal.muted, b.right() - x - 24.0);
                }
                Key::Tag(t) => {
                    let c = self.tree.tag(t).map(|t| rgb_of(t.color)).unwrap_or(pal.muted);
                    p.rbox(Rect::new(icon_cx - 4.0, b.cy() - 4.0, 8.0, 8.0), 4.0, c);
                    p.text(Face::Ui, m.text, text_x, b.cy(), &self.tree.label(&row.id), pal.text, b.right() - text_x - 6.0);
                }
                Key::Folder(fid) => {
                    let folder = self.tree.folder(fid).cloned().unwrap_or_default();
                    p.icon(folder_icon(&folder.icon), m.icon, icon_cx, b.cy(), if folder.muted { pal.faint } else { pal.text });
                    let unread = self.tree.unread(&row.id);
                    let count = if !row.expanded && row.has_children && unread > folder.unread as i64 { unread.to_string() } else { folder.count.clone() };
                    let cw = if count.is_empty() { 0.0 } else { p.measure(Face::Semibold, m.text_small, &count) + 8.0 };
                    let face = if unread > 0 { Face::Semibold } else { Face::Ui };
                    p.text(face, m.text, text_x, b.cy(), &folder.name, if folder.muted { pal.muted } else { pal.text }, b.right() - text_x - cw - 4.0);
                    if !count.is_empty() {
                        let (face, c) = if unread > 0 { (Face::Semibold, pal.accent) } else { (Face::Ui, pal.muted) };
                        p.text_right(face, m.text_small, b.right() - 8.0, b.cy(), &count, c);
                    }
                }
            }
        }
        p.restore(clip);
        // a thin bar while the tree is longer than its area (a wide one under the pointer)
        if let Some((track, thumb)) = rows.thumb(Rect::new(area.right() + 1.0, area.y, 6.0, area.h)) {
            mdshared_ui::scroll::draw_scrollbar(p, &pal, track, thumb, area.contains(self.pointer.0, self.pointer.1));
        }
        // the fold button at the foot
        self.button_fill(p, s.fold, Target::Fold, false);
        p.icon(icons::CHEV_DOUBLE, m.icon, s.fold.cx(), s.fold.cy(), pal.muted);
    }

    fn draw_compose(&self, p: &mut Painter, r: Rect, icon_only: bool) {
        let pal = self.col.pal;
        let fill = if self.hover == Some(Target::Compose) { mix(pal.accent, pal.popup, 0.12) } else { pal.accent };
        p.rbox(r, self.m.radius, fill);
        if icon_only {
            p.icon(icons::EDIT, self.m.icon, r.cx(), r.cy(), pal.on_accent);
        } else {
            p.icon(icons::EDIT, self.m.icon, r.x + 20.0, r.cy(), pal.on_accent);
            p.text(Face::Semibold, self.m.text, r.x + 36.0, r.cy(), "Compose", pal.on_accent, r.w - 40.0);
        }
    }

    fn draw_strip(&mut self, _cx: &mut Cx<'_, Msg>, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        let s = layout::strip_parts(f.side, &m);
        self.draw_compose(p, s.compose, true);
        let strip = self.tree.strip();
        let clip = p.clip(s.items);
        for (i, k) in strip.iter().enumerate() {
            let r = layout::strip_item(s.items, &m, i);
            if r.y > s.items.bottom() { break; }
            let selected = self.tree.outline.selected() == Some(k);
            self.button_fill(p, r, Target::Strip(i), selected);
            if selected {
                p.rbox(Rect::new(f.side.x + 2.0, r.y + m.mark_bar_inset, m.mark_bar_w, r.h - 2.0 * m.mark_bar_inset), 1.5, pal.accent);
            }
            match k {
                Key::Tag(t) => {
                    let c = self.tree.tag(t).map(|t| rgb_of(t.color)).unwrap_or(pal.muted);
                    p.rbox(Rect::new(r.cx() - 4.0, r.cy() - 4.0, 8.0, 8.0), 4.0, c);
                }
                Key::Folder(id) => {
                    let folder = self.tree.folder(id).cloned().unwrap_or_default();
                    p.icon(folder_icon(&folder.icon), m.icon, r.cx(), r.cy(), pal.text);
                    let inbox = mail::mailbox_role(id) == "inbox";
                    self.small_badge(p, r, self.tree.unread(k), inbox);
                }
                Key::Section(_) => {}
            }
        }
        p.restore(clip);
        self.button_fill(p, s.unfold, Target::Fold, false);
        p.icon_rotated(icons::CHEV_DOUBLE, m.icon, s.unfold.cx(), s.unfold.cy(), 180.0, pal.muted);
    }

    /// The folded strip's tooltip: the folder's name and count, beside the button.
    fn draw_strip_tip(&self, p: &mut Painter, f: &Frame, w: f32, h: f32) {
        let Some(Target::Strip(i)) = self.hover else { return };
        let Some(k) = self.tree.strip().get(i).cloned() else { return };
        let s = layout::strip_parts(f.side, &self.m);
        let r = layout::strip_item(s.items, &self.m, i);
        let n = self.tree.unread(&k);
        let text = if n > 0 { format!("{} \u{b7} {n}", self.tree.label(&k)) } else { self.tree.label(&k) };
        let mut tip = Bubble::tip(p, &text, r, w, h);
        tip.rect.x = r.right() + 6.0;
        tip.rect.y = (r.cy() - tip.rect.h / 2.0).round();
        tip.draw(p, &self.col.pal);
    }

    fn draw_content(&mut self, p: &mut Painter, f: &Frame) {
        let pal = self.col.pal;
        let m = self.m;
        p.fill(f.content, pal.page);
        let centre = |p: &mut Painter, r: Rect, lines: &[(&str, Face, Rgb)]| {
            let mut y = r.cy() - (lines.len() as f32 - 1.0) * 11.0;
            for (t, face, c) in lines {
                p.text_center(*face, m.text, Rect::new(r.x + 12.0, y - 10.0, (r.w - 24.0).max(0.0), 20.0), t, *c);
                y += 22.0;
            }
        };
        match &self.session {
            Session::Restoring => return centre(p, f.content, &[("Signing in\u{2026}", Face::Ui, pal.muted)]),
            Session::SignIn(status) => {
                let status = if status.is_empty() { "No saved sign-in." } else { status.as_str() };
                return centre(p, f.content, &[
                    ("Sign in", Face::Semibold, pal.text),
                    (status, Face::Ui, pal.muted),
                    ("The sign-in screen is a placeholder in this preview (U4a).", Face::Ui, pal.faint),
                ]);
            }
            _ => {}
        }
        if self.view != RailItem::Mail {
            let title = format!("{} \u{2014} not built yet", self.view.label());
            return centre(p, f.content, &[(&title, Face::Semibold, pal.muted)]);
        }
        // the list pane: its head with the folder's name, the rest empty until U4b
        let head = Rect::new(f.list.x, f.list.y, f.list.w, m.pane_head);
        let name = self.tree.selected_folder().and_then(|id| self.tree.folder(id)).map(|x| x.name.clone()).unwrap_or_default();
        p.text(Face::Semibold, m.text_title, head.x + 14.0, head.cy(), &name, pal.text, head.w - 28.0);
        let (total, loaded) = mail::list_counts();
        let counts = if mail::list_loading() { "Loading\u{2026}".to_string() } else { format!("{} messages, the first {} loaded", fmt_count(total), fmt_count(loaded)) };
        let body = Rect::new(f.list.x, head.bottom(), f.list.w, (f.list.h - m.pane_head).max(0.0));
        centre(p, body, &[("Message list (U4b)", Face::Semibold, pal.muted), (&counts, Face::Ui, pal.faint)]);
        let status = if self.status.is_empty() { "Nothing open" } else { self.status.as_str() };
        centre(p, f.reader, &[("Reader (U4b)", Face::Semibold, pal.muted), (status, Face::Ui, pal.faint)]);
        let hot = matches!(self.hover, Some(Target::ListGrip)) || self.list.dragging();
        splitter::draw(p, &pal, self.list.rects(f.content, Axis::Horizontal), Axis::Horizontal, hot);
    }
}

/// An avatar's letters: the first letters of the first two words ("Robin Ashgrove" -> "RA"),
/// else `app::initials` (two letters of one word, "?" for none).
fn initials(name: &str) -> String {
    let words: Vec<char> = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).collect();
    if words.len() == 2 { words.iter().flat_map(|c| c.to_uppercase()).collect() } else { app::initials(name) }
}

/// The drawn row inside a row's pitch.
fn row_box(r: Rect, m: &Metrics) -> Rect {
    Rect::new(r.x, r.y + ((m.row_pitch - m.row_h) / 2.0).floor(), r.w, m.row_h)
}

fn rgb_of(c: crate::ui_types::Color) -> Rgb { [c.red(), c.green(), c.blue()] }

fn fmt_count(n: usize) -> String { mdshared_app::fmt::count(n as u64) }

/// The line icon for a folder row's icon (`mail::Folder::icon`, the old Segoe glyph codes).
fn folder_icon(code: &str) -> &'static str {
    match code {
        "\u{E715}" => icons::INBOX,
        "\u{E70B}" => icons::DRAFT,
        "\u{E724}" => icons::SENT,
        "\u{E7B8}" => icons::ARCHIVE,
        "\u{E8F8}" => icons::SPAM,
        "\u{E74D}" => icons::DELETE,
        "\u{E787}" => icons::CLOCK,
        _ => icons::FOLDER,
    }
}

impl App for Shell {
    type Message = Msg;

    fn start(&mut self, cx: &mut Cx<'_, Msg>) {
        post::attach(cx.proxy());
        // before the host shows the window (after `start`): shown, it must not be activated
        if self.background { background::keep(cx.window(), true); }
        cx.set_backdrop(Backdrop::Mica, &self.col.pal);
        crate::set_dark(self.dark());
        self.blink = platform::caret_blink_time();
        self.restore_window(cx);
        crate::msgload::SHARED.with(|s| *s.borrow_mut() = Some(self.shared.clone()));
        if crate::automation::enabled() { crate::automation::listen(); }
        if self.demo { self.start_demo(cx); } else { self.start_real(); }
        self.after(cx);
    }

    fn event(&mut self, cx: &mut Cx<'_, Msg>, event: Event) {
        if self.menu.is_none() && self.search_event(cx, &event) {
            self.after(cx);
            return;
        }
        let (w, h) = cx.size();
        let f = self.frame(cx);
        let body = layout::body(w, h, &self.m);
        match event {
            Event::PointerMove { x, y } => {
                self.pointer = (x, y);
                if self.side.dragging() {
                    if self.side.drag(body, Axis::Horizontal, x, y) { cx.request_redraw_all(); }
                } else if self.list.dragging() {
                    if self.list.drag(f.content, Axis::Horizontal, x, y) { cx.request_redraw_all(); }
                }
                if let Some(m) = self.menu.as_mut() {
                    if m.pointer(x, y) { cx.request_redraw_all(); }
                }
                let t = self.target(cx, x, y);
                if t != self.hover { self.hover = t; cx.request_redraw_all(); }
                let over_clear = f.search.and_then(|r| self.search.clear_rect(r)).is_some_and(|c| c.contains(x, y));
                if over_clear != self.over_clear { self.over_clear = over_clear; cx.request_redraw_all(); }
                let grip = self.side.dragging() || self.list.dragging() || matches!(t, Some(Target::SideGrip | Target::ListGrip));
                cx.set_cursor(if grip { Cursor::ResizeEw } else if t == Some(Target::Search) && !over_clear || self.search_input.is_dragging() { Cursor::Text } else { Cursor::Default });
            }
            Event::PointerLeave => { self.hover = None; cx.request_redraw_all(); }
            Event::Press { x, y, button: Button::Left, clicks } => {
                if let Some(m) = &self.menu {
                    if !m.contains(x, y) { self.menu = None; cx.request_redraw_all(); }
                    self.after(cx);
                    return;
                }
                let t = self.target(cx, x, y);
                self.hover = t;
                // a press anywhere but the search field takes the keyboard from it
                if self.focus.is_focused(Fid::Search) && t != Some(Target::Search) { self.focus.blur(); }
                self.focus.pointer_used();
                match t {
                    // maximizes (`ShowWindow`, activating): not in a background window
                    Some(Target::Title) if clicks == 2 && self.background => {}
                    Some(Target::Title) if clicks == 2 => cx.title_double_click(),
                    Some(Target::Title) => cx.drag_window(),
                    Some(Target::SideGrip) if clicks == 2 => { self.side.reset(); self.timers.arm(Timer::SaveLayout, cx.now()); }
                    Some(Target::SideGrip) => { self.side.press(body, Axis::Horizontal, x, y); }
                    Some(Target::ListGrip) if clicks == 2 => { self.list.reset(); self.timers.arm(Timer::SaveLayout, cx.now()); }
                    Some(Target::ListGrip) => { self.list.press(f.content, Axis::Horizontal, x, y); }
                    Some(Target::TreeRow(i)) => self.press_row(cx, i, x, clicks),
                    Some(Target::Strip(_)) => { self.focus.focus(Fid::Tree); self.pressed = t; }
                    Some(t) => {
                        if let Target::Rail(i) = t { self.focus.focus(Fid::Rail(i)); }
                        self.pressed = Some(t);
                    }
                    None => {
                        if f.list.contains(x, y) { self.focus.focus(Fid::List); }
                        else if f.reader.contains(x, y) { self.focus.focus(Fid::Reader); }
                    }
                }
                cx.request_redraw_all();
            }
            Event::Release { x, y, button: Button::Left } => {
                if let Some(m) = &self.menu {
                    if m.contains(x, y) {
                        let mut m2 = self.menu.take();
                        if let Some(m) = m2.as_mut() {
                            m.pointer(x, y);
                            match m.chosen() { Some(a) => self.menu_chose(cx, a), None => self.menu = m2 }
                        }
                    }
                    self.after(cx);
                    return;
                }
                if self.side.release() | self.list.release() {
                    self.timers.arm(Timer::SaveLayout, cx.now());
                    cx.request_redraw_all();
                }
                if let Some(t) = self.pressed.take() {
                    if self.target(cx, x, y) == Some(t) { self.activate(cx, t); }
                    cx.request_redraw_all();
                }
            }
            Event::Wheel { dy, .. } => {
                if let Some(m) = self.menu.as_mut() {
                    if m.scroll_by(-dy) { cx.request_redraw_all(); }
                } else if self.has_folders() && !self.folded() {
                    let tree = layout::side_parts(f.side, &self.m).tree;
                    if tree.contains(self.pointer.0, self.pointer.1) {
                        self.scroll_tree(dy, tree.h);
                        cx.request_redraw_all();
                    }
                }
            }
            Event::Key(k) => self.key(cx, k),
            Event::PressLost { .. } => {
                self.search_input.cancel();
                self.side.release();
                self.list.release();
                self.pressed = None;
                cx.request_redraw_all();
            }
            Event::Focus(_) | Event::Scale(_) => cx.request_redraw_all(),
            Event::Resize { .. } => { self.timers.arm(Timer::SaveLayout, cx.now()); }
            Event::Theme { dark } => {
                self.system_dark = Some(dark);
                self.set_theme(cx);
            }
            Event::CloseRequested => { self.save_layout(cx); cx.exit(); }
            _ => {}
        }
        self.after(cx);
    }

    fn timer_fired(&mut self, cx: &mut Cx<'_, Msg>, name: &str) {
        if let Some(r) = self.frame(cx).search {
            if self.search.on_timer(cx, &mut self.search_input, r, name).taken() { return self.after(cx); }
        }
        match self.timers.fired(name, cx.now()) {
            Some(Timer::Push) => self.push_fired(cx),
            Some(Timer::SaveLayout) => self.save_layout(cx),
            // U4b runs the search; U6+ the others
            Some(_) | None => {}
        }
        self.after(cx);
    }

    fn message(&mut self, cx: &mut Cx<'_, Msg>, m: Msg) {
        match m {
            Msg::Automation(line, reply) => {
                if let Some(answer) = self.automation(cx, &line, &reply) { let _ = reply.send(answer); }
            }
            Msg::Run(f) => f(self, cx),
            Msg::Push(types) => {
                self.push_types.extend(types);
                self.timers.arm(Timer::Push, cx.now());
            }
            Msg::Quit => { self.save_layout(cx); cx.exit(); }
        }
        self.after(cx);
    }

    fn raw(&mut self, cx: &mut Cx<'_, Msg>, event: &winit::event::WindowEvent) {
        // the host reduces no move: the window's place is saved after one
        if matches!(event, winit::event::WindowEvent::Moved(_)) {
            self.timers.arm(Timer::SaveLayout, cx.now());
            self.after(cx);
        }
    }

    fn draw(&mut self, cx: &mut Cx<'_, Msg>, p: &mut Painter, damage: Rect) {
        let (w, h) = cx.size();
        let f = self.frame(cx);
        self.declare_focus(f.search.is_some());
        let pal = self.col.pal;
        p.fill(damage, pal.page);
        self.draw_title(cx, p, &f);
        self.draw_rail(cx, p, &f);
        self.draw_sidebar(cx, p, &f);
        let hot = matches!(self.hover, Some(Target::SideGrip)) || self.side.dragging();
        splitter::draw(p, &pal, self.side.rects(layout::body(w, h, &self.m), Axis::Horizontal), Axis::Horizontal, hot);
        self.draw_content(p, &f);
        // the keyboard's place, when the keyboard was used last
        if let Some(id) = self.focus.focused().filter(|id| *id != Fid::Search && self.focus.ring_visible(*id)) {
            if let Some(r) = self.focus_rect(cx, id) { focus::draw_ring(p, &pal, r, self.m.radius); }
        }
        if self.folded() { self.draw_strip_tip(p, &f, w, h); }
        if let Some(m) = self.menu.as_mut() { m.draw_in(p, &pal, Rect::new(0.0, 0.0, w, h)); }
        self.search_input.draw_menu(p, &pal, Rect::new(0.0, 0.0, w, h));
        // the automation channel's screenshots: a frame that drew the whole window
        if !self.shots.is_empty() {
            if damage.x <= 0.5 && damage.y <= 0.5 && damage.w >= w - 0.5 && damage.h >= h - 0.5 {
                let (bw, bh) = (p.bmp.width, p.bmp.height);
                for (path, reply) in std::mem::take(&mut self.shots) {
                    let answer = match shot::write_png(&path, bw, bh, &p.bmp.pixels) {
                        Ok(()) => format!("ok {} {bw}x{bh}", path.display()),
                        Err(e) => format!("error {e}"),
                    };
                    let _ = reply.send(answer);
                }
            } else {
                cx.request_redraw_all();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn avatar_letters_are_word_initials() {
        assert_eq!(super::initials("Robin Ashgrove"), "RA");
        assert_eq!(super::initials("support@example.org"), "SU");
        assert_eq!(super::initials("Robin (work)"), "RW");
        assert_eq!(super::initials(""), "?");
    }
}
