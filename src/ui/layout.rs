//! Where everything in the window goes, from its size, the `Metrics` and the two splitters
//! (sidebar | content, list | reader), and the sizes kept between runs. Pure: the window code
//! asks for a `Frame` in every event and every frame, and nothing here keeps a layout.
//!
//! Kept between runs, in `shell.json` in the profile's config folder (this computer only: not a
//! synced setting, not exported): the window's place (`mdshared_ui::window_state`'s settings
//! line) and each splitter's (`Splitter::to_setting`, the sidebar's folded state included).
use super::metrics::Metrics;
use mdshared_ui::chrome;
use mdshared_ui::gfx::Rect;
use mdshared_ui::splitter::{Axis, Hold, Side, Splitter};
use serde_json::{json, Value};

/// What `shell.json` holds. A field that is missing or unreadable is the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub window: Option<String>,
    pub sidebar: Option<String>,
    pub list: Option<String>,
}

impl Saved {
    pub fn parse(text: &str) -> Saved {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        // a value longer than any real line is not believed
        let line = |k: &str| v[k].as_str().filter(|s| !s.is_empty() && s.len() < 8192).map(String::from);
        Saved { window: line("window"), sidebar: line("sidebar"), list: line("list") }
    }

    pub fn to_json(&self) -> String {
        let mut v = json!({"version": 1});
        for (k, x) in [("window", &self.window), ("sidebar", &self.sidebar), ("list", &self.list)] {
            if let Some(x) = x { v[k] = json!(x); }
        }
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }
}

fn path() -> std::path::PathBuf { crate::config_dir().join("shell.json") }

pub fn load() -> Saved {
    std::fs::read_to_string(path()).map(|t| Saved::parse(&t)).unwrap_or_default()
}

pub fn save(s: &Saved) {
    let p = path();
    if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
    let _ = write_atomic(&p, s.to_json().as_bytes());
}

/// Writes `bytes` to a file beside `p` and renames it over `p`, so a crash or a full disk in the
/// middle never leaves half a file where the sizes were.
fn write_atomic(p: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, p).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

/// The two splitters as made at first, before a saved line is applied: the sidebar holds its
/// width, closes when dragged far into its least size and folds to the icon strip; the list
/// holds its width.
pub fn splitters(m: &Metrics) -> (Splitter, Splitter) {
    let side = Splitter::new(Hold::A(m.sidebar_w))
        .min(m.sidebar_min, m.list_min)
        .snaps(Side::A)
        .collapses_to(Side::A, m.strip_w);
    let list = Splitter::new(Hold::A(m.list_w)).min(m.list_min, m.reader_min);
    (side, list)
}

/// The places of the window's parts, logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub title: Rect,
    /// The title row's search field; None when the window is too narrow for one.
    pub search: Option<Rect>,
    pub rail: Rect,
    /// The sidebar (the strip when folded), its splitter handle, and what is right of it.
    pub side: Rect,
    pub side_grip: Rect,
    pub content: Rect,
    pub list: Rect,
    pub list_grip: Rect,
    pub reader: Rect,
}

/// The border above the content, in px (the line is drawn by the window).
pub const CONTENT_TOP: f32 = 1.0;

/// The area right of the rail and under the title row: what the sidebar splitter cuts.
pub fn body(w: f32, h: f32, m: &Metrics) -> Rect {
    Rect::new(m.rail_w, m.title_h, (w - m.rail_w).max(0.0), (h - m.title_h).max(0.0))
}

pub fn frame(w: f32, h: f32, m: &Metrics, side: &Splitter, list: &Splitter) -> Frame {
    let body = body(w, h, m);
    let (side_r, side_grip, content) = side.rects(body, Axis::Horizontal);
    // the content has a 1 px border on top (kit `.content`): its panes start under it
    let content = Rect::new(content.x, content.y + CONTENT_TOP, content.w, (content.h - CONTENT_TOP).max(0.0));
    let (list_r, list_grip, reader) = list.rects(content, Axis::Horizontal);
    Frame {
        title: Rect::new(0.0, 0.0, w, m.title_h),
        search: search_rect(w, m, search_anchor(m, side, content.x)),
        rail: Rect::new(0.0, m.title_h, m.rail_w, (h - m.title_h).max(0.0)),
        side: side_r,
        side_grip,
        content,
        list: list_r,
        list_grip,
        reader,
    }
}

/// Where the search field lines up: the content's left edge, except that folding a sidebar of
/// the default width or wider leaves the field where the default sidebar puts it (294: the
/// mockups' shell-sidebar-folded). Folding a narrower one lets it follow the content.
pub fn search_anchor(m: &Metrics, side: &Splitter, content_x: f32) -> f32 {
    let open_w = match side.hold() { Hold::A(w) => w, _ => m.sidebar_w };
    if side.collapsed().is_some() && open_w >= m.sidebar_w { m.rail_w + m.sidebar_w } else { content_x }
}

/// The title row's search field: over the content (the mockups line it up with the list), after
/// the app mark, and short of the caption buttons by at least `chrome::DRAG_MIN` of empty row so
/// the row can still be dragged, double-clicked and snapped. None when that leaves less than the
/// least width.
pub fn search_rect(w: f32, m: &Metrics, content_x: f32) -> Option<Rect> {
    let left = (content_x + m.search_gap).max(m.mark_w);
    let right = caption(w, 2).x - chrome::DRAG_MIN;
    let width = (right - left).min(m.search_w);
    (width >= m.search_min).then(|| Rect::new(left, ((m.title_h - m.search_h) / 2.0).round(), width.floor(), m.search_h))
}

/// Caption button `n` from the right: 0 close, 1 maximize, 2 minimize.
pub fn caption(w: f32, n: usize) -> Rect { chrome::win_button_rect(w, n) }

/// The rail's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RailItem { Mail, Calendar, Contacts, Files, Notifications, Settings, Account }

impl RailItem {
    pub const TOP: [RailItem; 4] = [RailItem::Mail, RailItem::Calendar, RailItem::Contacts, RailItem::Files];
    pub const FOOT: [RailItem; 3] = [RailItem::Notifications, RailItem::Settings, RailItem::Account];

    pub fn label(self) -> &'static str {
        match self {
            RailItem::Mail => "Mail",
            RailItem::Calendar => "Calendar",
            RailItem::Contacts => "Contacts",
            RailItem::Files => "Files",
            RailItem::Notifications => "Notifications",
            RailItem::Settings => "Settings",
            RailItem::Account => "Accounts",
        }
    }

    pub fn icon(self) -> &'static str {
        use super::icons as i;
        match self {
            RailItem::Mail => i::MAIL,
            RailItem::Calendar => i::CALENDAR,
            RailItem::Contacts => i::CONTACTS,
            RailItem::Files => i::FOLDER,
            RailItem::Notifications => i::BELL,
            RailItem::Settings => i::GEAR,
            RailItem::Account => i::USER,
        }
    }

    /// A view the rail switches to (the others open something over it).
    pub fn is_view(self) -> bool { RailItem::TOP.contains(&self) }
}

/// The rail's buttons and where each is: the views from the top, the rest from the foot.
pub fn rail_items(rail: Rect, m: &Metrics) -> Vec<(RailItem, Rect)> {
    let x = rail.x + ((rail.w - m.rail_btn) / 2.0).round();
    let mut out: Vec<(RailItem, Rect)> = RailItem::TOP.iter().enumerate()
        .map(|(i, &it)| (it, Rect::new(x, rail.y + 6.0 + i as f32 * m.rail_pitch, m.rail_btn, m.rail_btn))).collect();
    let n = RailItem::FOOT.len() as f32;
    out.extend(RailItem::FOOT.iter().enumerate()
        .map(|(i, &it)| (it, Rect::new(x, rail.bottom() - 10.0 - (n - i as f32) * m.rail_pitch + (m.rail_pitch - m.rail_btn), m.rail_btn, m.rail_btn))));
    out
}

/// The open sidebar's parts, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideParts {
    /// The account head (avatar, name, address, chevron): opens the account switcher. Zero
    /// height when the head is off (the default: accounts switch from the rail's avatar).
    pub head: Rect,
    pub compose: Rect,
    /// The folder tree's rows.
    pub tree: Rect,
    /// The fold button, on its own row above the storage meter.
    pub fold: Rect,
    /// The storage meter at the foot (text row, then the 4 px bar at its bottom), when shown.
    pub meter: Option<Rect>,
}

/// The storage meter's height: 10 above, the 12 px caption row (16), 6, the 4 px bar, 10 below
/// (the mockups' sidebar foot).
pub const METER_H: f32 = 46.0;

/// The meter's bar inside the meter rect: 4 tall, radius 2, 10 above the sidebar's foot.
pub fn meter_bar(meter: Rect) -> Rect { Rect::new(meter.x, meter.bottom() - 14.0, meter.w, 4.0) }

pub fn side_parts(side: Rect, m: &Metrics, head_on: bool, meter_on: bool) -> SideParts {
    let pad = m.side_pad;
    let inner_w = (side.w - 2.0 * pad).max(0.0);
    let head = if head_on { Rect::new(side.x + pad, side.y + 2.0, inner_w, m.head_h) } else { Rect::new(side.x + pad, side.y, inner_w, 0.0) };
    // the head 2 under the title row (its 32 px avatar at y 50); Compose 6 under the title row
    // with the head off (y 46), 4 under the head with it on (y 94)
    let compose_y = if head_on { head.bottom() + 4.0 } else { side.y + 6.0 };
    let compose = Rect::new(side.x + pad, compose_y, (inner_w * 0.5).clamp(96.0, 140.0).min(inner_w), m.compose_h);
    let tree_y = compose.bottom() + 10.0;
    let meter = meter_on.then(|| Rect::new(side.x + 10.0, side.bottom() - METER_H, (side.w - 20.0).max(0.0), METER_H));
    let foot_y = meter.map(|r| r.y).unwrap_or(side.bottom()) - m.foot_h;
    let tree = Rect::new(side.x + pad, tree_y, inner_w, (foot_y - tree_y).max(0.0));
    let fold = Rect::new(side.x + pad, foot_y + ((m.foot_h - m.strip_btn) / 2.0).round(), m.strip_btn, m.strip_btn);
    SideParts { head, compose, tree, fold, meter }
}

/// The folded strip's parts: Compose at the top, the folder buttons, the unfold button at the foot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripParts {
    pub compose: Rect,
    pub items: Rect,
    pub unfold: Rect,
}

pub fn strip_parts(strip: Rect, m: &Metrics) -> StripParts {
    let x = strip.x + ((strip.w - m.strip_btn) / 2.0).round();
    let compose = Rect::new(x, strip.y + 6.0, m.strip_btn, m.strip_btn);
    let unfold = Rect::new(x, strip.bottom() - m.foot_h + ((m.foot_h - m.strip_btn) / 2.0).round(), m.strip_btn, m.strip_btn);
    let items_y = compose.bottom() + 10.0;
    let items = Rect::new(strip.x, items_y, strip.w, (unfold.y - 6.0 - items_y).max(0.0));
    StripParts { compose, items, unfold }
}

/// The strip's button number `i` (it may lie past the area's foot: then it is not shown).
pub fn strip_item(items: Rect, m: &Metrics, i: usize) -> Rect {
    let x = items.x + ((items.w - m.strip_btn) / 2.0).round();
    Rect::new(x, items.y + i as f32 * m.strip_pitch, m.strip_btn, m.strip_btn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics::DEFAULT;

    #[test]
    fn the_parts_tile_the_window() {
        let (side, list) = splitters(&M);
        let f = frame(1280.0, 800.0, &M, &side, &list);
        assert_eq!(f.rail.w, M.rail_w);
        assert_eq!(f.side.x, M.rail_w);
        assert_eq!(f.side.w, M.sidebar_w);
        assert_eq!(f.list.x, f.side.right());
        assert_eq!(f.list.w, M.list_w);
        assert_eq!(f.reader.right(), 1280.0);
        assert_eq!(f.reader.bottom(), 800.0);
        assert_eq!(f.side.y, M.title_h);
    }

    #[test]
    fn folded_the_sidebar_is_the_strip() {
        let (mut side, list) = splitters(&M);
        side.toggle_collapse(Side::A);
        let f = frame(1280.0, 800.0, &M, &side, &list);
        assert_eq!(f.side.w, M.strip_w);
        assert_eq!(f.list.x, M.rail_w + M.strip_w);
        // the saved line keeps the open width and the fold
        let line = side.to_setting();
        assert_eq!(line, format!("a:{};a", M.sidebar_w as i64));
        let (mut again, _) = splitters(&M);
        again.apply_setting(&line);
        assert_eq!(again.collapsed(), Some(Side::A));
    }

    #[test]
    fn the_search_field_leaves_the_row_draggable() {
        for w in [700.0, 900.0, 1280.0, 2560.0] {
            let (side, list) = splitters(&M);
            let f = frame(w, 800.0, &M, &side, &list);
            let Some(s) = f.search else { continue };
            assert!(caption(w, 2).x - s.right() >= chrome::DRAG_MIN, "{w}");
            assert!(s.w <= M.search_w && s.w >= M.search_min);
            assert!(s.x >= M.mark_w, "never over the app mark");
        }
        // too narrow for a usable field: none
        assert_eq!(search_rect(500.0, &M, 400.0), None);
        // at the usual width it lines up with the list
        assert_eq!(search_rect(1280.0, &M, 284.0).map(|r| r.x), Some(294.0));
        // folding a sidebar of the first width keeps the field at 294; a narrower one lets it follow
        let (mut side, _) = splitters(&M);
        assert_eq!(search_anchor(&M, &side, M.rail_w + M.sidebar_w), 284.0);
        side.toggle_collapse(Side::A);
        assert_eq!(search_anchor(&M, &side, M.rail_w + M.strip_w), 284.0);
        let (mut narrow, _) = splitters(&M);
        narrow.set_position(180.0, 1228.0);
        narrow.toggle_collapse(Side::A);
        assert_eq!(search_anchor(&M, &narrow, M.rail_w + M.strip_w), M.rail_w + M.strip_w);
    }

    #[test]
    fn the_rail_has_views_on_top_and_the_rest_at_the_foot() {
        let rail = Rect::new(0.0, 40.0, 52.0, 760.0);
        let items = rail_items(rail, &M);
        assert_eq!(items.len(), 7);
        assert_eq!(items[0].0, RailItem::Mail);
        let account = items.iter().find(|i| i.0 == RailItem::Account).unwrap().1;
        // 10 above the foot, as the mockups' rail (padding-bottom 10)
        assert_eq!(account.bottom(), rail.bottom() - 10.0);
        for w in items.windows(2) { assert!(w[1].1.y > w[0].1.y, "no two overlap"); }
        assert!(RailItem::Calendar.is_view() && !RailItem::Settings.is_view());
    }

    #[test]
    fn sidebar_parts_stack_without_overlap() {
        let side = Rect::new(52.0, 40.0, 232.0, 760.0);
        for (head, meter) in [(false, false), (true, false), (false, true), (true, true)] {
            let p = side_parts(side, &M, head, meter);
            assert!(p.head.bottom() <= p.compose.y && p.compose.bottom() <= p.tree.y && p.tree.bottom() <= p.fold.y);
            assert!(p.fold.bottom() <= p.meter.map(|r| r.y).unwrap_or(side.bottom()));
        }
        // the mockups: Compose at 46 with the head off, 94 with it on; the bar at 786 in an 800 window
        assert_eq!(side_parts(side, &M, false, true).compose.y, 46.0);
        assert_eq!(side_parts(side, &M, true, true).compose.y, 94.0);
        assert_eq!(meter_bar(side_parts(side, &M, false, true).meter.unwrap()).y, 786.0);
        let s = strip_parts(Rect::new(52.0, 40.0, 48.0, 760.0), &M);
        assert!(s.compose.bottom() < s.items.y && s.items.bottom() < s.unfold.y);
        assert_eq!(strip_item(s.items, &M, 1).y - strip_item(s.items, &M, 0).y, M.strip_pitch);
    }

    #[test]
    fn saved_sizes_round_trip_and_bad_ones_are_dropped() {
        let s = Saved { window: Some("w".into()), sidebar: Some("a:240;a".into()), list: None };
        assert_eq!(Saved::parse(&s.to_json()), s);
        assert_eq!(Saved::parse("not json"), Saved::default());
        assert_eq!(Saved::parse(r#"{"sidebar": 5, "list": ""}"#), Saved::default());
    }

    #[test]
    fn sizes_are_written_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("barbican-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("layout.json");
        std::fs::write(&p, "old").unwrap();
        write_atomic(&p, b"{\"new\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"new\":1}");
        assert!(!p.with_extension("json.tmp").exists(), "nothing left beside it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
