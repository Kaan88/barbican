//! The pointer's editing of the single-line fields a page owns (the calendar editor, the task
//! field and panel, the RSVP note, the Files name, the shortcuts filter): a click puts the caret
//! where it lands, Shift+click extends the selection, a double click selects a word and a triple
//! click everything, a drag selects and scrolls the text past the box's ends, and a right click
//! opens Undo, Redo, Cut, Copy, Paste and Select all (`FieldInput::draw_menu`, with the toolkit's shadow). It is the toolkit's
//! `textfield::FieldInput` beside each field; this module routes a page's events to them.
//!
//! The page keeps its keys (its Enter, Tab, Escape, suggestion lists and digit filters) and decides
//! which field a press focuses: its own press runs first, and then [`after_press`] gives the press
//! to the field it focused, so the caret goes where the pointer is. [`before`] comes before the
//! page's own handling of every event: an open edit menu takes everything, a drag in a field takes
//! the moves, and Shift+F10 opens the menu at the caret. [`timer`] passes on the inputs' timers
//! (each input has a name of its own: [`input`]), [`draw_menus`] draws their menus last.
//!
//! The fields the window routes in full (search, its panel, the composer, sign-in, the contacts
//! page, the settings search) keep their `FramedField::on_event`; they take their inputs from
//! [`input`] too, so no two inputs share a timer (the first input asked would take another's
//! edge scroll).

use std::collections::HashSet;
use std::sync::Mutex;

use mdshared_ui::controls::field::FramedField;
use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::host::{Button, Cx, Event};
use mdshared_ui::keys::KeyName;
use mdshared_ui::textfield::{FieldInput, FieldOutcome, TextField};
use mdshared_ui::theme::Palette;
use mdshared_ui::tokenfield::{self, TokenField};

/// Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y that `f` has nothing to undo or redo for (no history yet, or
/// undo off): not the field's. A one-line field with undo (K-undo) would take it and do nothing,
/// so the window's own Ctrl+Z (a held send) never saw it: such a key goes on past the field.
pub fn idle_undo_key(f: &TextField, name: &KeyName, mods: mdshared_ui::keys::Mods) -> bool {
    if !mods.ctrl || mods.alt { return false; }
    match name {
        KeyName::Char('z') if mods.shift => !f.can_redo(),
        KeyName::Char('z') => !f.can_undo(),
        KeyName::Char('y') if !mods.shift => !f.can_redo(),
        _ => false,
    }
}

/// [`idle_undo_key`] of a host event (a key press).
pub fn idle_undo_event(f: &TextField, event: &Event) -> bool {
    matches!(event, Event::Key(k) if k.name.as_ref().is_some_and(|n| idle_undo_key(f, n, k.mods)))
}

/// The routes of a one-line framed field that leave an idle undo key ([`idle_undo_key`]) to the
/// page and the window: `FramedField::on_event` and `FramedField::key` otherwise.
pub trait UndoPass {
    fn on_event_pass<M: 'static>(&mut self, cx: &mut Cx<'_, M>, input: &mut FieldInput, r: Rect, focused: bool, event: &Event) -> FieldOutcome;
    fn key_pass(&mut self, name: &KeyName, mods: mdshared_ui::keys::Mods, typed: Option<&str>) -> mdshared_ui::controls::field::Outcome;
}

impl UndoPass for FramedField {
    fn on_event_pass<M: 'static>(&mut self, cx: &mut Cx<'_, M>, input: &mut FieldInput, r: Rect, focused: bool, event: &Event) -> FieldOutcome {
        if focused && !input.menu_open() && idle_undo_event(self.field(), event) { return FieldOutcome::Unused; }
        self.on_event(cx, input, r, focused, event)
    }

    fn key_pass(&mut self, name: &KeyName, mods: mdshared_ui::keys::Mods, typed: Option<&str>) -> mdshared_ui::controls::field::Outcome {
        if idle_undo_key(self.field(), name, mods) { return mdshared_ui::controls::field::Outcome::Unused; }
        self.key(name, mods, typed, true, false)
    }
}

/// A field's input: the rounded menu at the menu shadow (`elevation::menu_look`) and a host timer
/// of its own, `name` (see [`timer_name`] for names made at run time).
pub fn input(name: &'static str) -> FieldInput {
    FieldInput::new().undo_rows(true).menu_look(super::elevation::menu_look()).timer_name(name)
}

/// A timer name made at run time (the contacts editor's rows), kept for the life of the process:
/// each distinct name is stored once.
pub fn timer_name(name: &str) -> &'static str {
    static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let set = names.get_or_insert_with(HashSet::new);
    if let Some(n) = set.get(name) { return n; }
    let n: &'static str = Box::leak(name.to_string().into_boxed_str());
    set.insert(n);
    n
}

/// One field as last drawn.
pub enum Field<'a> {
    /// A framed field (its clear button is the frame's).
    Framed(&'a mut FramedField),
    /// A token field (the calendar's guests) and its layout: only presses on its text are the
    /// input's; a token and its remove button stay the page's.
    Token(&'a mut TokenField, tokenfield::Layout),
    /// A bare text field drawn in `text` (the shortcuts filter): the frame is the slot's `r`.
    Bare(&'a mut TextField, mdshared_ui::textfield::FieldHit),
}

/// A field, its input and its frame as last drawn, under the page's name for it.
pub struct Slot<'a, K> {
    pub key: K,
    pub field: Field<'a>,
    pub input: &'a mut FieldInput,
    pub r: Rect,
}

/// The single-line fields of a page.
pub trait Fields {
    type Key: Copy + PartialEq;
    /// The field a press at `x`, `y` lands on now: none while a popup of the page's covers it.
    fn text_at(&self, x: f32, y: f32) -> Option<Self::Key>;
    /// The field that has the page's keyboard.
    fn text_focus(&self) -> Option<Self::Key>;
    /// The fields shown, each with its input and rectangle as last drawn.
    fn text_slots(&mut self) -> Vec<Slot<'_, Self::Key>>;
    /// Field `k`'s text was changed by its input (the menu's Cut or Paste, the clear button).
    fn text_edited(&mut self, k: Self::Key);
    /// One of the fields has its edit menu open (it has the pointer: `popup::Popups::field_menu`).
    fn text_menu_open(&self) -> bool;
}

/// Whether the event is the pointer's or the window's own (what every input hears).
fn pointer_event(event: &Event) -> bool {
    matches!(event, Event::PointerMove { .. } | Event::Release { .. } | Event::Wheel { .. } | Event::Focus(false) | Event::PressLost { .. } | Event::Scale(_))
}

fn shift_f10(event: &Event) -> bool {
    matches!(event, Event::Key(k) if k.name == Some(KeyName::F(10)) && k.mods.shift && !k.mods.ctrl && !k.mods.alt)
}

/// The input of one slot hears `event`.
fn give<M: 'static, K>(cx: &mut Cx<'_, M>, s: &mut Slot<'_, K>, focused: bool, event: &Event) -> FieldOutcome {
    let scale = cx.scale();
    match &mut s.field {
        Field::Framed(f) => f.on_event(cx, s.input, s.r, focused, event),
        Field::Token(tf, lay) => {
            // a press on a token or its remove button is the page's: the input hears it as one elsewhere
            let off_text = match *event {
                Event::Press { x, y, button: Button::Left, .. } => !s.input.menu_open() && lay.hit(tf, s.r, x, y) != tokenfield::Hit::Text,
                _ => false,
            };
            let area = if off_text { tokenfield::Layout::default().input_area(Rect::default(), scale) } else { lay.input_area(s.r, scale) };
            s.input.on_event(cx, tf.field_mut(), area, focused, event)
        }
        Field::Bare(f, hit) => {
            let area = mdshared_ui::textfield::FieldArea::new(s.r, mdshared_ui::textfield::FieldHit { scale, ..*hit });
            s.input.on_event(cx, f, area, focused, event)
        }
    }
}

/// Before the page's own handling of `event`: an open edit menu takes every event, a drag in a
/// field takes the moves, and Shift+F10 opens the focused field's menu. True when the event was
/// a field's and goes no further. A left release is never taken here, so the page still ends
/// its own press. `keyed`: the page has the window's keyboard.
pub fn before<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, keyed: bool, event: &Event) -> bool {
    let focus = page.text_focus();
    let mut edited = None;
    let mut taken = false;
    {
        let mut slots = page.text_slots();
        if let Some(s) = slots.iter_mut().find(|s| s.input.menu_open()) {
            let on = keyed && focus == Some(s.key);
            let o = give(cx, s, on, event);
            if o == FieldOutcome::Edited { edited = Some(s.key); }
            taken = o.taken();
        } else if pointer_event(event) {
            for s in slots.iter_mut() {
                let on = keyed && focus == Some(s.key);
                let o = give(cx, s, on, event);
                if o == FieldOutcome::Edited { edited = Some(s.key); }
                if o.taken() { taken = true; break; }
            }
        } else if keyed && shift_f10(event) {
            if let Some(s) = slots.iter_mut().find(|s| Some(s.key) == focus) {
                taken = give(cx, s, true, event).taken();
            }
        }
    }
    if let Some(k) = edited { page.text_edited(k); }
    if taken { super::caret::restart(); }
    taken && !matches!(event, Event::Release { .. })
}

/// After the page's own press: when it left the keyboard on the field the press landed on
/// (`at`, [`Fields::text_at`] before the press), that field's input places the caret, counts the
/// click or opens its menu (a right press). Every other field hears the press as one elsewhere,
/// which ends its drag and its run of clicks.
pub fn after_press<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, at: Option<F::Key>, keyed: bool, event: &Event) -> FieldOutcome {
    if !matches!(event, Event::Press { .. }) { return FieldOutcome::Unused; }
    let target = at.filter(|k| page.text_focus() == Some(*k));
    let mut out = FieldOutcome::Unused;
    let mut edited = None;
    {
        let mut slots = page.text_slots();
        for s in slots.iter_mut() {
            let mine = Some(s.key) == target;
            if !mine && matches!(event, Event::Press { button: Button::Left | Button::Right, x, y, .. } if s.r.contains(*x, *y)) {
                // a press inside a field the page did not focus (one under a popup): not its
                continue;
            }
            let o = give(cx, s, mine && keyed, event);
            if mine {
                if o == FieldOutcome::Edited { edited = Some(s.key); }
                out = o;
            }
        }
    }
    if let Some(k) = edited { page.text_edited(k); }
    out
}

/// A host timer: true when it was one of the page's inputs'.
pub fn timer<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F, name: &str) -> bool {
    let scale = cx.scale();
    for s in page.text_slots() {
        if s.input.timer() != name { continue; }
        let o = match s.field {
            Field::Framed(f) => f.on_timer(cx, s.input, s.r, name),
            Field::Token(tf, lay) => s.input.on_timer(cx, tf.field_mut(), lay.input_area(s.r, scale), name),
            Field::Bare(f, hit) => s.input.on_timer(cx, f, mdshared_ui::textfield::FieldArea::new(s.r, mdshared_ui::textfield::FieldHit { scale, ..hit }), name),
        };
        if o.taken() { return true; }
    }
    false
}

/// Draws the open edit menus of the page's fields, over everything (after the page and its popups).
pub fn draw_menus<F: Fields + ?Sized>(page: &mut F, p: &mut Painter, pal: &Palette, window: Rect) {
    for s in page.text_slots() { s.input.draw_menu(p, pal, window); }
}

/// The pointer's cursor at `x`, `y`: the I-beam over a field a press would edit and all through a
/// field's drag, the arrow over an open edit menu, `None` elsewhere (the caller's choice).
pub fn cursor<F: Fields + ?Sized>(page: &mut F, x: f32, y: f32) -> Option<mdshared_ui::cursor::Cursor> {
    use mdshared_ui::cursor::Cursor;
    let over = page.text_at(x, y).is_some();
    let slots = page.text_slots();
    if slots.iter().any(|s| s.input.menu_open()) { return Some(Cursor::Default); }
    (over || slots.iter().any(|s| s.input.is_dragging())).then_some(Cursor::Text)
}

/// Ends every drag and closes every menu (the page is left): true when a menu closed.
pub fn cancel_inputs<F: Fields + ?Sized>(page: &mut F) -> bool {
    let mut any = false;
    for s in page.text_slots() { any |= s.input.cancel(); }
    any
}

/// [`cancel_inputs`], and the inputs' host timers are cancelled (a drag's edge scroll, a menu's
/// submenu delay): the page's view is no longer shown.
pub fn cancel<M: 'static, F: Fields + ?Sized>(cx: &mut Cx<'_, M>, page: &mut F) -> bool {
    let mut any = false;
    for s in page.text_slots() {
        any |= s.input.cancel();
        let _ = cx.cancel_timer(s.input.timer());
    }
    any
}

/// A text area's drag and menu end and its timer is cancelled (its view is no longer shown).
pub fn cancel_area<M: 'static>(cx: &mut Cx<'_, M>, ta: &mut mdshared_ui::textarea::TextArea) -> bool {
    let _ = cx.cancel_timer(ta.timer());
    ta.cancel()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every one-line field the app makes undoes and redoes (Ctrl+Z, Ctrl+Y): a `FramedField::new()`
    /// or `TextField::new()` in the sources turns undo on in the same statement (`with_undo()`,
    /// `set_undo(true)`, within its next two lines), unless the line says `// no undo:` with why.
    /// Secret fields record nothing anyway (the toolkit's rule), so they need no exception.
    #[test]
    fn every_one_line_field_has_undo() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out); } else if p.extension().is_some_and(|x| x == "rs") { out.push(p); }
            }
        }
        let mut files = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut missing = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let code = l.split("//").next().unwrap_or("");
                if !(code.contains("FramedField::new()") || code.contains("TextField::new()")) || l.contains("// no undo:") { continue; }
                let near = lines[i..(i + 3).min(lines.len())].join(" ");
                if !(near.contains("with_undo()") || near.contains("set_undo(true)")) {
                    missing.push(format!("{}:{}", f.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap_or(&f).display(), i + 1));
                }
            }
        }
        assert!(missing.is_empty(), "one-line fields without undo: {missing:?}");
    }

    #[test]
    fn a_timer_name_made_at_run_time_is_kept_once() {
        let a = timer_name("mdmail.field.test.1");
        let b = timer_name(&format!("mdmail.field.test.{}", 1));
        assert!(std::ptr::eq(a, b), "the same name is stored once");
        assert_ne!(timer_name("mdmail.field.test.2"), a);
        assert_eq!(input("mdmail.field.test.3").timer(), "mdmail.field.test.3");
    }
}
