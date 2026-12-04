//! Email tags (Bulwark settings-store emailKeywords, lib/keyword-nesting.ts): the user's own
//! tags, stored with the settings as Bulwark's `emailKeywords` ({id, label, color}) and on the
//! messages as the JMAP keyword `$label:<id>` (RFC 8621 §4.1.1). With `nestedTags` ("Show tags
//! as a tree", Settings > Folders) a "/" in an id makes a tree (`work/clients` sits under
//! `work`), drawn as one in the sidebar.
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct TagDef { pub id: String, pub label: String, pub color: String }

/// Separates parent from child inside a tag id.
pub const SEPARATOR: char = '/';
/// The longest keyword Stalwart keeps (bytes), so the id gets what is left after `$label:`.
pub const MAX_KEYWORD: usize = 128;
const PREFIX: &str = "$label:";

/// The seven colour tags a new account starts with (Bulwark DEFAULT_KEYWORDS).
pub fn defaults() -> Vec<TagDef> {
    // the mockup demo (`MDMAIL_DEMO=mockups`): the tags the mockups show
    if crate::ui::demo::mockups() {
        return crate::ui::demo_mock::TAGS.iter().map(|(id, l, c)| TagDef { id: (*id).into(), label: (*l).into(), color: (*c).into() }).collect();
    }
    [("red", "Red"), ("orange", "Orange"), ("yellow", "Yellow"), ("green", "Green"), ("blue", "Blue"), ("purple", "Purple"), ("pink", "Pink")]
        .iter().map(|(id, l)| TagDef { id: (*id).into(), label: (*l).into(), color: (*id).into() }).collect()
}

/// Tag definitions from stored settings (the defaults until the user changes them).
pub fn parse(v: Option<&Value>) -> Vec<TagDef> {
    let Some(a) = v.and_then(|v| v.as_array()) else { return defaults() };
    a.iter().filter_map(|t| {
        let id = t["id"].as_str()?.trim().to_string();
        valid_id(&id).then(|| TagDef {
            label: t["label"].as_str().filter(|l| !l.trim().is_empty()).unwrap_or(&id).to_string(),
            color: t["color"].as_str().unwrap_or("gray").to_string(),
            id,
        })
    }).collect()
}

/// The tag definitions as last saved (read from the cached settings without copying them).
pub const KEY: &str = "emailKeywords";

pub fn value_for<'a>(value: Option<&'a Value>, login: &str) -> Option<&'a Value> {
    crate::settings::login_list(value, login)
}

pub fn defs_for(login: &str) -> Vec<TagDef> {
    parse(value_for(crate::settings::snapshot().get(KEY), login))
}

pub fn defs() -> Vec<TagDef> { defs_for(&crate::mail::view_login()) }

pub fn store(prefs: &mut serde_json::Map<String, Value>, login: &str, tags: Value) -> bool {
    crate::settings::store_login_list(prefs, KEY, login, tags)
}

pub fn to_value(defs: &[TagDef]) -> Value {
    Value::Array(defs.iter().map(|d| json!({"id": d.id, "label": d.label, "color": d.color})).collect())
}

pub fn save(defs: &[TagDef]) {
    let login = crate::mail::view_login();
    crate::settings::with_live(|s| {
        if store(&mut s.prefs, &login, to_value(defs)) { s.save(); }
    });
}

pub fn nested() -> bool { crate::settings::snapshot().get("nestedTags").and_then(|v| v.as_bool()).unwrap_or(false) }

/// RFC 8621 keyword syntax for the whole `$label:<id>`, within Stalwart's length.
pub fn valid_id(id: &str) -> bool {
    let kw = format!("{PREFIX}{id}");
    !id.is_empty() && kw.len() <= MAX_KEYWORD && kw.bytes().all(|b| (0x21..=0x7e).contains(&b) && !b"(){]%*\"\\".contains(&b))
}

/// One level of an id from a name: lowercase, anything outside [a-z0-9_-] folded to one dash
/// (a "/" typed in a name is part of the name, not a level) (Bulwark normalizeKeywordLevel).
pub fn normalize_level(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' { c } else { '-' };
        if c == '-' && out.ends_with('-') { continue; }
        out.push(c);
    }
    out.trim_matches('-').to_string()
}

/// `tag-` and a 32-bit FNV-1a hash of the name in base 36 (Bulwark generatedKeywordLevel), for a
/// name with no usable slug (Работа) or one already taken.
pub fn generated_level(name: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    // JavaScript hashes UTF-16 code units
    for u in name.trim().to_lowercase().encode_utf16() { h = (h ^ u as u32).wrapping_mul(0x01000193); }
    let mut n = h as u64;
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut s = vec![];
    loop { s.push(digits[(n % 36) as usize]); n /= 36; if n == 0 { break; } }
    s.reverse();
    format!("tag-{}", String::from_utf8(s).unwrap_or_default())
}

pub fn parent_of(id: &str) -> Option<&str> { id.rfind(SEPARATOR).map(|i| &id[..i]) }

pub fn is_descendant(id: &str, ancestor: &str) -> bool { id.starts_with(&format!("{ancestor}{SEPARATOR}")) }

/// The id a new tag called `name` gets under `parent` (Bulwark chooseKeywordId for a new tag):
/// its slug when free, else a generated level, numbered when even that is taken.
pub fn choose_id(parent: Option<&str>, name: &str, taken: &[String]) -> String {
    if name.trim().is_empty() { return String::new(); }
    let taken: HashSet<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    let join = |part: &str| match parent { Some(p) if !p.is_empty() => format!("{p}{SEPARATOR}{part}"), _ => part.to_string() };
    let slug = normalize_level(name);
    if !slug.is_empty() && !taken.contains(&join(&slug)) { return join(&slug); }
    let level = generated_level(name);
    let mut id = join(&level);
    let mut n = 2;
    while taken.contains(&id) { id = join(&format!("{level}-{n}")); n += 1; }
    id
}

/// Whether a tag directly under `parent` already has this name (Bulwark isKeywordNameTaken).
pub fn name_taken(defs: &[TagDef], parent: Option<&str>, name: &str, except: Option<&str>) -> bool {
    let want = name.trim().to_lowercase();
    !want.is_empty() && defs.iter().any(|d| Some(d.id.as_str()) != except && parent_of(&d.id) == parent && d.label.trim().to_lowercase() == want)
}

/// A row of the sidebar's tag list: a tag, or (with nesting) the level a missing parent stands
/// for. `path` is its id, `def` the tag it is (`None` for a group), `label` what the row says and
/// `kids` whether tags sit under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub path: String, pub def: Option<TagDef>, pub label: String, pub depth: i32, pub kids: bool }

/// The tags in sidebar order. Without nesting each is its own root. With it, the tree the ids
/// describe, keeping the user's order within a level: a tag sits under its parent tag when that
/// is defined, and under a group row otherwise, so a missing level shows as the heading it is
/// rather than by repeating the path in the name (Bulwark buildKeywordTree names such a root in
/// full; here it is a row of its own, and not a tag). Whether a level is open is the tree's own
/// state (`ui::folder_tree`), so every row is here.
pub fn rows(defs: &[TagDef], nested: bool) -> Vec<Row> {
    if !nested {
        return defs.iter().map(|d| Row { path: d.id.clone(), def: Some(d.clone()), label: d.label.clone(), depth: 0, kids: false }).collect();
    }
    struct Node { path: String, def: Option<TagDef>, kids: Vec<Node> }
    fn place(level: &mut Vec<Node>, levels: &[&str], prefix: &str, def: &TagDef) {
        let head = levels[0];
        let path = if prefix.is_empty() { head.to_string() } else { format!("{prefix}{SEPARATOR}{head}") };
        let at = match level.iter().position(|n| n.path == path) {
            Some(i) => i,
            None => { level.push(Node { path: path.clone(), def: None, kids: vec![] }); level.len() - 1 }
        };
        if levels.len() == 1 { level[at].def = Some(def.clone()); }
        else { place(&mut level[at].kids, &levels[1..], &path, def); }
    }
    let mut roots: Vec<Node> = vec![];
    for d in defs {
        let levels: Vec<&str> = d.id.split(SEPARATOR).collect();
        if !levels.is_empty() { place(&mut roots, &levels, "", d); }
    }
    fn flat(n: &Node, depth: i32, out: &mut Vec<Row>) {
        let label = match &n.def {
            Some(d) => d.label.clone(),
            // a level with no tag of its own: its name is the id's, as Bulwark spells it
            None => n.path.rsplit(SEPARATOR).next().unwrap_or(&n.path).to_string(),
        };
        out.push(Row { path: n.path.clone(), def: n.def.clone(), label, depth, kids: !n.kids.is_empty() });
        for k in &n.kids { flat(k, depth + 1, out); }
    }
    let mut out = vec![];
    for r in &roots { flat(r, 0, &mut out); }
    out
}

/// The side of a tag's colour dot in a menu's icon column (`menu::Lead::Dot`).
pub const DOT_PX: f32 = 9.0;

/// A tag colour's dot in a menu: [`color_rgb`] through the colour-blind setting, as bytes.
pub fn dot_rgb(name: &str) -> [u8; 3] {
    let c = color_rgb(name);
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Tag palette (Bulwark KEYWORD_PALETTE, Tailwind shades: -light 300, base 500, -dark 700) or a
/// custom "#rrggbb".
pub fn color_rgb(name: &str) -> u32 {
    if let Some(hex) = name.strip_prefix('#') { if hex.len() == 6 { if let Ok(v) = u32::from_str_radix(hex, 16) { return v; } } }
    let (hue, shade) = match name.rsplit_once('-') { Some((h, "light")) => (h, 0), Some((h, "dark")) => (h, 2), _ => (name, 1) };
    let s: [u32; 3] = match hue {
        "red" => [0xfca5a5, 0xef4444, 0xb91c1c], "orange" => [0xfdba74, 0xf97316, 0xc2410c], "amber" => [0xfcd34d, 0xf59e0b, 0xb45309],
        "yellow" => [0xfde047, 0xeab308, 0xa16207], "lime" => [0xbef264, 0x84cc16, 0x4d7c0f], "green" => [0x86efac, 0x22c55e, 0x15803d],
        "teal" => [0x5eead4, 0x14b8a6, 0x0f766e], "cyan" => [0x67e8f9, 0x06b6d4, 0x0e7490], "blue" => [0x93c5fd, 0x3b82f6, 0x1d4ed8],
        "indigo" => [0xa5b4fc, 0x6366f1, 0x4338ca], "purple" => [0xd8b4fe, 0xa855f7, 0x7e22ce], "pink" => [0xf9a8d4, 0xec4899, 0xbe185d],
        _ => [0xd1d5db, 0x6b7280, 0x374151],
    };
    s[shade]
}

/// The base palette offered in the colour menu.
pub const PALETTE: [&str; 13] = ["red", "orange", "amber", "yellow", "lime", "green", "teal", "cyan", "blue", "indigo", "purple", "pink", "gray"];

/// Add a tag (under `parent` when nesting); returns the new id or why not.
pub fn add(defs: &mut Vec<TagDef>, parent: Option<&str>, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() { return Err("Give the tag a name.".into()); }
    if name_taken(defs, parent, name, None) { return Err("A tag with that name is already there.".into()); }
    let taken: Vec<String> = defs.iter().map(|d| d.id.clone()).collect();
    let id = choose_id(parent, name, &taken);
    if !valid_id(&id) { return Err("That name nests too deep for a tag.".into()); }
    // a child goes after its parent's last descendant, a root at the end
    let color = parent.and_then(|p| defs.iter().find(|d| d.id == p)).map(|d| d.color.clone()).unwrap_or_else(|| "blue".into());
    let at = parent.and_then(|p| defs.iter().rposition(|d| d.id == p || is_descendant(&d.id, p))).map(|i| i + 1).unwrap_or(defs.len());
    defs.insert(at, TagDef { id: id.clone(), label: name.to_string(), color });
    Ok(id)
}

/// Rename a tag's label (its id, and so the messages' keyword, stays).
pub fn rename(defs: &mut [TagDef], id: &str, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() { return Err("Give the tag a name.".into()); }
    if name_taken(defs, parent_of(id), name, Some(id)) { return Err("A tag with that name is already there.".into()); }
    let d = defs.iter_mut().find(|d| d.id == id).ok_or("That tag is gone.")?;
    d.label = name.to_string();
    Ok(())
}

/// Remove a tag definition (Bulwark removeKeyword: messages keep their keyword). A tag with
/// tags under it stays until those are gone.
pub fn remove(defs: &mut Vec<TagDef>, id: &str) -> Result<(), String> {
    if defs.iter().any(|d| is_descendant(&d.id, id)) { return Err("Delete the tags inside it first.".into()); }
    let before = defs.len();
    defs.retain(|d| d.id != id);
    if defs.len() == before { Err("That tag is gone.".into()) } else { Ok(()) }
}

pub fn set_color(defs: &mut [TagDef], id: &str, color: &str) {
    if let Some(d) = defs.iter_mut().find(|d| d.id == id) { d.color = color.to_string(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str) -> TagDef { TagDef { id: id.into(), label: id.rsplit('/').next().unwrap().into(), color: "blue".into() } }

    #[test]
    fn ids_follow_bulwark() {
        assert_eq!(normalize_level("  Work Stuff!! "), "work-stuff");
        assert_eq!(normalize_level("a/b"), "a-b");
        assert_eq!(normalize_level("Работа"), "");
        assert_eq!(choose_id(None, "Work", &[]), "work");
        assert_eq!(choose_id(Some("work"), "Clients", &[]), "work/clients");
        // taken slug or none: the generated level, then numbered
        let g = choose_id(None, "Работа", &[]);
        assert!(g.starts_with("tag-") && g.len() > 4, "{g}");
        assert_eq!(choose_id(None, "Work", &["WORK".into()]), generated_level("Work"));
        assert_eq!(choose_id(None, "Work", &["work".into(), generated_level("Work")]), format!("{}-2", generated_level("Work")));
        assert!(valid_id("work/clients") && !valid_id("a b") && !valid_id("a*b") && !valid_id(&"x".repeat(130)));
    }

    #[test]
    fn fnv_matches_javascript() {
        // FNV-1a 32 of "a" is 0xe40c292c = 3826002220, base 36 "1r9wi7g"
        assert_eq!(generated_level("A"), "tag-1r9wi7g");
    }

    #[test]
    fn tree_rows() {
        let defs = vec![d("work"), d("home"), d("work/clients"), d("work/clients/acme"), d("lost/child")];
        // off: every tag is its own root, in the user's order
        let flat = rows(&defs, false);
        assert_eq!(flat.iter().map(|r| (r.path.as_str(), r.depth)).collect::<Vec<_>>(),
            vec![("work", 0), ("home", 0), ("work/clients", 0), ("work/clients/acme", 0), ("lost/child", 0)]);
        assert!(flat.iter().all(|r| !r.kids && r.def.is_some()));
        // on: the tree the ids describe, each tag under its parent, a missing parent a group
        let t = rows(&defs, true);
        let order: Vec<(&str, i32, bool)> = t.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect();
        assert_eq!(order, vec![
            ("work", 0, true), ("work/clients", 1, true), ("work/clients/acme", 2, true),
            ("home", 0, true),
            ("lost", 0, false), ("lost/child", 1, true),
        ]);
        assert_eq!(t.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["work", "clients", "acme", "home", "lost", "child"]);
        // a level with tags under it says so; a leaf does not
        assert_eq!(t.iter().map(|r| r.kids).collect::<Vec<_>>(), [true, true, false, false, true, false]);
        // a group that is itself nested: every missing level shows
        let deep = vec![d("a/b/c")];
        let deep = rows(&deep, true);
        assert_eq!(deep.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect::<Vec<_>>(),
            vec![("a", 0, false), ("a/b", 1, false), ("a/b/c", 2, true)]);
        // a parent defined after its child stays where the child needed it, named by its own label
        let late = vec![d("work/clients"), d("work")];
        let late = rows(&late, true);
        assert_eq!(late.iter().map(|r| (r.path.as_str(), r.depth, r.def.is_some())).collect::<Vec<_>>(),
            vec![("work", 0, true), ("work/clients", 1, true)]);
        assert_eq!(late[0].label, "work");
        // no tags: no rows
        assert!(rows(&[], true).is_empty());
    }

    #[test]
    fn manage_tags() {
        let mut defs = vec![d("work"), d("home")];
        assert_eq!(add(&mut defs, Some("work"), "Clients").unwrap(), "work/clients");
        assert_eq!(defs.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["work", "work/clients", "home"]);
        assert!(add(&mut defs, Some("work"), "clients").is_err());
        assert!(add(&mut defs, None, " ").is_err());
        assert!(remove(&mut defs, "work").is_err());
        rename(&mut defs, "work/clients", "Customers").unwrap();
        assert_eq!(defs[1].label, "Customers");
        assert_eq!(defs[1].id, "work/clients");
        remove(&mut defs, "work/clients").unwrap();
        remove(&mut defs, "work").unwrap();
        assert_eq!(defs.len(), 1);
        set_color(&mut defs, "home", "teal");
        assert_eq!(defs[0].color, "teal");
    }

    #[test]
    fn stored_tags_and_colours() {
        assert_eq!(parse(None), defaults());
        let v = json!([{"id": "work", "label": "Work", "color": "green-dark"}, {"id": "bad id"}, {"id": "x"}]);
        let p = parse(Some(&v));
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].label, "x");
        assert_eq!(parse(Some(&to_value(&p))), p);
        assert_eq!(color_rgb("red"), 0xef4444);
        assert_eq!(color_rgb("green-dark"), 0x15803d);
        assert_eq!(color_rgb("#123abc"), 0x123abc);
        assert_eq!(color_rgb("nope"), 0x6b7280);
    }
}
