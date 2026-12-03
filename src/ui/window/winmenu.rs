//! The window's one open menu: a plain menu, or a cascade whose rows open submenus at their
//! side (toolkit `submenu::Cascade`, rich rows at every level: K-e, #183). The message menu's
//! Tag row and a tag's Colour row open their lists beside them this way, where the menu used to
//! be swapped for a second one in the same place.
//!
//! Reading the menu (`Deref`) gives the menu that has the keys: the plain menu, or the
//! cascade's innermost open level (the tag rows while the Tag submenu has them), so the tag
//! flyout's number keys and a multi-check row that keeps the menu open (`menu_keep`) work on
//! the rows shown. [`WinMenu::root`] is the first level.

use super::reading::Pick;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::keys::KeyName;
use mdshared_ui::menu::{Look, Menu};
use mdshared_ui::popup::PointerOutcome;
use mdshared_ui::submenu::{Cascade, MarkedNode, Outcome};
use mdshared_ui::theme::Palette;
use std::ops::{Deref, DerefMut};
use std::time::Instant;

/// The host timer of a cascade's hover delay (a submenu opens or closes when the pointer rests).
pub(super) const TIMER: &str = "mdmail.menu.cascade";

pub(super) enum WinMenu {
    Flat(Menu<Pick>),
    /// A cascade; for one opened at a point, what it was made of until its first draw (see
    /// [`Refit`]).
    Tree(Box<Cascade<Pick>>, Option<Box<Refit>>),
}

/// A cascade opened at a point is placed by the toolkit around that point: where it does not fit
/// below, it opens wholly above. The window's menus have always slid up just enough to fit,
/// their top at the point otherwise (the mockups' context menu): on its first draw, a cascade
/// that would open above is made again at the point that slides it up so.
pub(super) struct Refit {
    nodes: Vec<MarkedNode<Pick>>,
    at: (f32, f32),
    min_width: f32,
    high_contrast: bool,
}

/// What a key did to the open menu.
pub(super) enum KeyOut {
    /// A row was chosen; true when it keeps the menu open (a multi-check row).
    Chose(Pick, bool),
    /// Escape or Tab: the menu closes.
    Close,
    /// Taken (a move, a submenu opened or closed).
    Taken,
}

impl From<Menu<Pick>> for WinMenu {
    fn from(m: Menu<Pick>) -> WinMenu { WinMenu::Flat(m) }
}

impl WinMenu {
    /// A cascade of `nodes` at the point `at` (a right click's place), its root at least
    /// `min_width` wide, with access keys, in high contrast or not.
    pub fn tree(nodes: Vec<MarkedNode<Pick>>, at: (f32, f32), min_width: f32, high_contrast: bool) -> WinMenu {
        let refit = Refit { nodes: nodes.clone(), at, min_width, high_contrast };
        match WinMenu::tree_around(nodes, Rect::new(at.0, at.1, 0.0, 0.0), min_width, high_contrast) {
            WinMenu::Tree(c, _) => WinMenu::Tree(c, Some(Box::new(refit))),
            m => m,
        }
    }

    /// [`tree`](Self::tree) hanging from `anchor` (a button), kept on screen.
    pub fn tree_around(nodes: Vec<MarkedNode<Pick>>, anchor: Rect, min_width: f32, high_contrast: bool) -> WinMenu {
        // Escape and Left act on what is open, not on a change the pointer still waits to make
        let mut c = Cascade::new_marked(nodes, anchor).access_keys(true).keys_cancel_wait(true);
        if let Some(root) = c.menu_mut(0) {
            let taken = std::mem::replace(root, Menu::new(Vec::new(), 0.0, 0.0, false));
            *root = taken.min_width(min_width);
            root.set_high_contrast(high_contrast);
        }
        WinMenu::Tree(Box::new(c), None)
    }

    /// The first level: the menu that was opened.
    pub fn root(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(0).expect("a cascade has its root"),
        }
    }

    /// Every open level's rectangle together (a menu and its submenu).
    pub fn bounds(&self) -> Rect {
        match self {
            WinMenu::Flat(m) => m.rect(),
            WinMenu::Tree(c, _) => (0..c.depth()).filter_map(|k| c.menu(k)).map(|m| m.rect()).reduce(union).unwrap_or_default(),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        match self {
            WinMenu::Flat(m) => m.contains(x, y),
            WinMenu::Tree(c, _) => c.contains(x, y),
        }
    }

    /// The pointer moved (at `now`, for a cascade's hover delay).
    pub fn route_pointer(&mut self, x: f32, y: f32, now: Instant) -> PointerOutcome {
        match self {
            WinMenu::Flat(m) => m.route_pointer(x, y),
            WinMenu::Tree(c, _) => c.route_pointer(x, y, now),
        }
    }

    pub fn route_wheel(&mut self, x: f32, y: f32, dy: f32) -> PointerOutcome {
        match self {
            WinMenu::Flat(m) => m.route_wheel(x, y, dy),
            WinMenu::Tree(c, _) => c.route_wheel(x, y, dy),
        }
    }

    /// The left button came up at `x`, `y` inside the menu: the row chosen there (and whether
    /// it keeps the menu open), or nothing (a row that opens a submenu opens it).
    pub fn release(&mut self, x: f32, y: f32) -> Option<(Pick, bool)> {
        match self {
            WinMenu::Flat(m) => { m.pointer(x, y); m.activate() }
            WinMenu::Tree(c, _) => match c.click(x, y) {
                Outcome::Chosen(p) => Some((p, c.keeps_open())),
                _ => None,
            },
        }
    }

    /// A key (not a tag digit, which the window gives the tag rows first).
    pub fn key(&mut self, name: &KeyName) -> KeyOut {
        match self {
            WinMenu::Flat(m) => match name {
                KeyName::Down => { m.step(true); KeyOut::Taken }
                KeyName::Up => { m.step(false); KeyOut::Taken }
                KeyName::Escape | KeyName::Tab => KeyOut::Close,
                KeyName::Enter | KeyName::Space => match m.activate() { Some((p, keep)) => KeyOut::Chose(p, keep), None => KeyOut::Taken },
                KeyName::Char(ch) => match m.access_key(*ch) { Some(p) => KeyOut::Chose(p, false), None => KeyOut::Taken },
                _ => KeyOut::Taken,
            },
            WinMenu::Tree(c, _) => {
                if *name == KeyName::Tab { return KeyOut::Close; }
                // a key chooses the row that is lit: a change the pointer asked for and that still
                // waits (resting in the aim triangle, crossing a row) is dropped first, so Enter
                // never picks a row the pointer only passed over (Escape and Left do this
                // themselves: `keys_cancel_wait`)
                if matches!(name, KeyName::Enter | KeyName::Space | KeyName::Char(_)) { c.cancel_wait(); }
                match c.key(name) {
                    Outcome::Chosen(p) => KeyOut::Chose(p, c.keeps_open()),
                    Outcome::Close => KeyOut::Close,
                    _ => KeyOut::Taken,
                }
            }
        }
    }

    /// Runs `f` on every open level, the root first: to bring rows up to date (the tag ticks).
    pub fn each_level(&mut self, mut f: impl FnMut(&mut Menu<Pick>)) {
        match self {
            WinMenu::Flat(m) => f(m),
            WinMenu::Tree(c, _) => {
                for k in 0..c.depth() { if let Some(m) = c.menu_mut(k) { f(m); } }
            }
        }
    }

    /// The innermost open level, to read.
    pub fn deepest(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(c.depth().saturating_sub(1)).expect("a cascade has its root"),
        }
    }

    /// The innermost open level (the tags while the Tag submenu is open, by the keys or by
    /// the pointer resting on Tag): where the tag flyout's number keys act.
    pub fn deepest_mut(&mut self) -> &mut Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => {
                let k = c.depth().saturating_sub(1);
                c.menu_mut(k).expect("a cascade has its root")
            }
        }
    }

    /// How many menus are open (a submenu makes two).
    pub fn depth_open(&self) -> usize {
        match self { WinMenu::Flat(_) => 1, WinMenu::Tree(c, _) => c.depth() }
    }

    /// When a cascade's waiting change is due (`TIMER`).
    pub fn deadline(&self) -> Option<Instant> {
        match self { WinMenu::Flat(_) => None, WinMenu::Tree(c, _) => c.deadline() }
    }

    /// The hover delay ran out: the submenu opens or closes. True: draw again.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self { WinMenu::Flat(_) => false, WinMenu::Tree(c, _) => c.tick(now) }
    }

    /// Every open level in `look` (the window's menu look and shadow), in high contrast or not,
    /// placed inside `area` and drawn.
    pub fn draw(&mut self, p: &mut Painter, pal: &Palette, area: Rect, look: Look, high_contrast: bool) {
        self.place(p, area, look, high_contrast);
        match self {
            WinMenu::Flat(m) => m.draw_in(p, pal, area),
            WinMenu::Tree(c, _) => c.draw_in(p, pal, area),
        }
    }

    /// Every open level in `look`, placed inside `area` as [`Self::draw`] places it, without
    /// drawing: [`Self::bounds`] is then where the menu is drawn. The window's motion reads the
    /// bounds before the frame draws (the fade-in of a menu that just opened is of its own
    /// rectangle; unplaced, it was an empty one at the window's corner and the menu came in at
    /// once, v32-flicker).
    pub fn place(&mut self, p: &mut Painter, area: Rect, look: Look, high_contrast: bool) {
        match self {
            WinMenu::Flat(m) => { m.set_look(look); m.place_in(p, area); }
            WinMenu::Tree(c, refit) => {
                if let Some(r) = refit.take() {
                    c.place_in(p, area);
                    let root = c.menu(0).map(|m| m.rect()).unwrap_or_default();
                    if root.y < r.at.1 - 0.5 && root.h > 0.0 {
                        // half a pixel more room than it needs, so it fits below the new point
                        // whatever the float sum gives
                        let y = (area.bottom() - 4.0 - root.h - 0.5).max(area.y + 4.0).min(r.at.1);
                        if let WinMenu::Tree(mut again, _) = WinMenu::tree_around(r.nodes, Rect::new(r.at.0, y, 0.0, 0.0), r.min_width, r.high_contrast) {
                            // the root's rows as the caller left them (a separator it added)
                            let rows = c.menu(0).map(|m| m.items.clone());
                            if let (Some(rows), Some(m)) = (rows, again.menu_mut(0)) { if rows.len() == m.items.len() { m.items = rows; } }
                            *c = again;
                        }
                    }
                }
                for k in 0..c.depth() {
                    if let Some(m) = c.menu_mut(k) { m.set_look(look); m.set_high_contrast(high_contrast); }
                }
                c.place_in(p, area);
            }
        }
    }

    /// The automation's `menu-pick LABEL` on a cascade: the row of an open level whose label
    /// starts with `label` (access marks and case left out), the innermost first. A row that
    /// opens a submenu is rested on until it opens (`None`, and the submenu is open); any other
    /// row is the choice.
    /// `None`: no open row has that label; `Some(None)`: a submenu opened; `Some(Some(id))`: the
    /// row to choose.
    pub fn pick_label(&mut self, label: &str, now: Instant) -> Option<Option<Pick>> {
        let WinMenu::Tree(c, _) = self else { return None };
        let want = label.trim().to_lowercase();
        let found = (0..c.depth()).rev().find_map(|k| {
            let m = c.menu(k)?;
            m.items.iter().position(|it| it.label.replace('&', "").to_lowercase().starts_with(&want)).map(|i| (m.row_rect(i), m.items[i].id.clone()))
        });
        let (r, id) = found?;
        let depth = c.depth();
        c.pointer(r.cx(), r.cy(), now);
        c.tick(now + std::time::Duration::from_secs(5));
        Some(if c.depth() > depth { None } else { Some(id) })
    }
}

impl Deref for WinMenu {
    type Target = Menu<Pick>;
    /// The menu that has the keys (see the module).
    fn deref(&self) -> &Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => c.menu(c.focus()).or_else(|| c.menu(0)).expect("a cascade has its root"),
        }
    }
}

impl DerefMut for WinMenu {
    fn deref_mut(&mut self) -> &mut Menu<Pick> {
        match self {
            WinMenu::Flat(m) => m,
            WinMenu::Tree(c, _) => {
                let k = if c.menu(c.focus()).is_some() { c.focus() } else { 0 };
                c.menu_mut(k).expect("a cascade has its root")
            }
        }
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::window::reading::Cmd;
    use mdshared_ui::menu::Item;

    fn tag(t: &str) -> Pick { Pick::Do(Cmd::Mail(format!("tag:{t}"))) }

    /// The message menu's shape: a plain row, then Tag opening its multi-check rows beside it.
    /// Down, Down, Right opens the tags; Enter on one keeps the menu open (and flips its mark);
    /// Escape closes the submenu, then the menu.
    #[test]
    fn a_tag_row_opens_beside_and_a_tick_keeps_the_menu_open() {
        let nodes = vec![
            MarkedNode::new(Item::new(Pick::Do(Cmd::Move), "&Move to")),
            MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "&Tag"), vec![
                MarkedNode::new(Item::new(tag("work"), "Work").multi_check(false)),
                MarkedNode::new(Item::new(Pick::Do(Cmd::ManageTags), "Manage tags")),
            ]),
        ];
        let mut m = WinMenu::tree(nodes, (10.0, 10.0), 200.0, false);
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        m.draw(&mut p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
        assert_eq!(m.depth_open(), 1);
        assert_eq!(m.root().items.len(), 2);
        for k in [KeyName::Down, KeyName::Down, KeyName::Right] { assert!(matches!(m.key(&k), KeyOut::Taken)); }
        m.draw(&mut p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
        assert_eq!(m.depth_open(), 2, "Right opens the tags beside the Tag row");
        // the rows with the keys are the tags (the number keys and menu_keep read them)
        assert_eq!(m.items.len(), 2);
        assert!(m.bounds().w > m.root().rect().w, "the bounds take both menus");
        // Right lit the first tag
        match m.key(&KeyName::Enter) {
            KeyOut::Chose(p, keep) => { assert_eq!(p, tag("work")); assert!(keep, "a tick row keeps the menu open"); }
            _ => panic!("Enter chose nothing"),
        }
        assert!(matches!(m.key(&KeyName::Escape), KeyOut::Taken));
        assert_eq!(m.depth_open(), 1);
        assert!(matches!(m.key(&KeyName::Escape), KeyOut::Close));
        // Tab closes it, as the window's plain menus
        assert!(matches!(m.key(&KeyName::Tab), KeyOut::Close));
    }

    /// With the tags open, the pointer crossing a row of the menu below them asks for a change
    /// that waits (the hover delay). Enter then picks the lit tag, never the row the pointer
    /// crossed (Delete here), and Escape closes only the tags.
    #[test]
    fn a_waiting_pointer_change_never_picks_the_row_for_a_key() {
        let build = || {
            let nodes = vec![
                MarkedNode::submenu(Item::new(Pick::Do(Cmd::Tag), "&Tag"), vec![
                    MarkedNode::new(Item::new(tag("work"), "Work").multi_check(false)),
                ]),
                MarkedNode::new(Item::new(Pick::Do(Cmd::Mail("delete".into())), "&Delete").danger()),
            ];
            WinMenu::tree(nodes, (10.0, 10.0), 200.0, false)
        };
        let mut bmp = mdshared_text::Bitmap::new(800, 600);
        let mut gfx = mdshared_ui::gfx::Gfx::new();
        let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let open = |m: &mut WinMenu, p: &mut Painter| {
            m.draw(p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
            for k in [KeyName::Down, KeyName::Right] { m.key(&k); }
            m.draw(p, &mdshared_ui::theme::DARK, area, Look::ROUNDED, false);
            assert_eq!(m.depth_open(), 2);
            // the pointer onto Delete, in the root: a change that waits
            let r = m.root().row_rect(1);
            let now = Instant::now();
            let _ = m.route_pointer(r.cx(), r.cy(), now);
            assert!(m.deadline().is_some(), "the change waits for the delay");
        };
        let mut m = build();
        open(&mut m, &mut p);
        match m.key(&KeyName::Enter) {
            KeyOut::Chose(id, keep) => { assert_eq!(id, tag("work"), "the lit tag, not Delete"); assert!(keep); }
            _ => panic!("Enter chose nothing"),
        }
        let mut m = build();
        open(&mut m, &mut p);
        assert!(matches!(m.key(&KeyName::Escape), KeyOut::Taken), "Escape closes the tags, not the menu");
        assert_eq!(m.depth_open(), 1);
    }
}

