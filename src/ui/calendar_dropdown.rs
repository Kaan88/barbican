//! The calendar forms' dropdown fields. The surrounding form owns the chosen value and layout.
use mdshared_ui::dropdown::{self, Dropdown, FocusAfter, InputOutcome, Look, Outcome};
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::host::{Button, Cx, Event, KeyPress};
use mdshared_ui::keys::{KeyName, Mods};
use mdshared_ui::theme::Palette;

pub(super) struct Drop<K> {
    pub kind: K,
    anchor: Rect,
    widget: Dropdown<usize>,
}

pub(super) enum Route<K> {
    Input(K, InputOutcome<usize>),
    Traverse(K, bool),
}

impl<K> Drop<K> {
    pub fn new(kind: K, anchor: Rect, items: Vec<(String, Option<Rgb>)>, selected: usize) -> Self {
        let (labels, dots): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let widget = Dropdown::new(labels.into_iter().enumerate(), selected).with_dots(dots);
        Self { kind, anchor, widget }
    }

    pub fn reselect(mut self) -> Self {
        self.widget = self.widget.reselect(true);
        self
    }

    pub fn with_placeholder(mut self, text: impl Into<String>) -> Self {
        self.widget = self.widget.with_placeholder(text);
        self
    }

    pub fn is_open(&self) -> bool { self.widget.is_open() }
    pub fn anchor(&self) -> Rect { self.anchor }

    pub fn set_anchor(&mut self, anchor: Rect) {
        self.anchor = anchor;
        self.widget.set_field(anchor);
    }

    /// A Tab dismissal can move focus away from this ephemeral field. Keep its widget
    /// until the toolkit's dismissal latch clears, so the next field cannot take the repeat.
    pub fn observe(active: &mut Option<Self>, dismissed: &mut Option<Self>, event: &Event) {
        if let Some(drop) = active.as_mut().filter(|d| d.widget.has_pending_dismissal()) {
            drop.widget.observe_key_event(event);
        }
        if let Some(drop) = dismissed {
            drop.widget.observe_key_event(event);
            if !drop.widget.has_pending_dismissal() { *dismissed = None; }
        }
    }

    pub fn route<M: 'static>(
        active: &mut Option<Self>, dismissed: &mut Option<Self>, cx: &mut Cx<'_, M>,
        keyed: bool, event: &Event,
    ) -> Option<Route<K>>
    where K: Clone + PartialEq {
        if let (Some(drop), Event::Key(k)) = (dismissed.as_mut(), event) {
            if k.name == Some(KeyName::Tab) {
                let result = drop.widget.key_with_repeat(drop.anchor, &KeyName::Tab, k.mods, k.repeat);
                if result.outcome == Outcome::None {
                    return Some(Route::Input(drop.kind.clone(), InputOutcome::Taken));
                }
            }
        }
        let drop = active.as_mut()?;
        let was_open = drop.is_open();
        let kind = drop.kind.clone();
        let outcome = match event {
            Event::Key(KeyPress { name: Some(name), mods, repeat, .. })
                if was_open || *name == KeyName::Escape && drop.widget.has_pending_dismissal() =>
            {
                let result = drop.widget.key_with_repeat(drop.anchor, name, *mods, *repeat);
                if matches!(result.after, FocusAfter::Next | FocusAfter::Previous) {
                    *dismissed = active.take();
                    cx.request_redraw_all();
                    return Some(Route::Traverse(kind, result.after == FocusAfter::Previous));
                }
                match result.outcome {
                    Outcome::Unused => InputOutcome::Unused,
                    Outcome::None => InputOutcome::Taken,
                    Outcome::Changed(index) => InputOutcome::Chosen(index),
                    _ => InputOutcome::Redraw,
                }
            }
            _ => key_gate(was_open, keyed, event)
                .unwrap_or_else(|| drop.widget.input_event(cx, drop.anchor, keyed, event)),
        };
        if outcome == InputOutcome::Focus && dismissed.as_ref().is_some_and(|d| d.kind == kind) {
            *dismissed = None;
        }
        if finished(was_open, drop.is_open(), keyed, event, &outcome) {
            *active = None;
            cx.request_redraw_all();
        } else if let Some(menu) = drop.widget.menu_mut() {
            menu.set_high_contrast(cx.high_contrast());
        }
        Some(Route::Input(kind, outcome))
    }

    pub fn draw_menu(&mut self, p: &mut Painter, pal: &Palette, area: Rect) {
        if let Some(menu) = self.widget.menu_mut() { menu.set_look(super::elevation::menu_look()); }
        dropdown::draw_dropdown_menu(p, pal, &mut self.widget, area);
    }
}

pub(super) fn tab_key(name: &KeyName, mods: Mods) -> bool {
    *name == KeyName::Tab && !mods.ctrl && !mods.control && !mods.alt
}

fn opens_on(key: &KeyName, mods: Mods) -> bool {
    if mods.ctrl || mods.control || mods.shift { return false; }
    if mods.alt {
        return matches!(key, KeyName::Up | KeyName::Down);
    }
    matches!(key, KeyName::Enter | KeyName::Space | KeyName::F(4))
}

/// None means the toolkit may handle the event. Taken keeps a closed dropdown's editing keys
/// away from previously focused text fields.
fn key_gate(open: bool, keyed: bool, event: &Event) -> Option<InputOutcome<usize>> {
    if open || !keyed { return None; }
    match event {
        Event::Key(k) if k.name.as_ref().is_some_and(|name| opens_on(name, k.mods)) => {
            k.repeat.then_some(InputOutcome::Taken)
        }
        Event::Key(k) if k.mods.ctrl || k.mods.control || k.mods.alt
            || matches!(k.name, Some(KeyName::Escape | KeyName::Tab | KeyName::F(_) | KeyName::Char('?' | '/'))) => Some(InputOutcome::Unused),
        Event::Key(_) | Event::Text(_) | Event::Preedit(_) => Some(InputOutcome::Taken),
        _ => None,
    }
}

fn finished(was_open: bool, open: bool, keyed: bool, event: &Event, out: &InputOutcome<usize>) -> bool {
    // A key can close the menu by committing even when the selection is unchanged.
    if was_open && keyed && matches!(event, Event::Key(_)) {
        return false;
    }
    !open && (was_open
        || keyed && matches!(event, Event::Key(k) if !k.repeat && matches!(k.name, Some(KeyName::Escape | KeyName::F(6))))
        || matches!(event, Event::Release { button: Button::Left, .. }) && *out == InputOutcome::Redraw
        || matches!(event, Event::PressLost { button: Button::Left }))
}

pub(super) fn press_point(event: &Event) -> Option<(f32, f32)> {
    match event {
        Event::Press { x, y, button: Button::Left, .. } => Some((*x, *y)),
        _ => None,
    }
}

/// A press elsewhere leaves a closed field. A press while open goes to the menu.
pub(super) fn leaves<K>(drop: &Drop<K>, event: &Event) -> bool {
    match event {
        Event::Focus(false) => true,
        Event::Press { x, y, .. } => !drop.is_open() && !drop.anchor.contains(*x, *y),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stop<F, K> { Field(F), Dropdown(K) }

pub(super) fn next_stop<T: Copy + PartialEq>(stops: &[T], current: T, back: bool) -> T {
    match (stops.iter().position(|stop| *stop == current), back) {
        (Some(i), true) => stops[(i + stops.len() - 1) % stops.len()],
        (Some(i), false) => stops[(i + 1) % stops.len()],
        (None, true) => stops[stops.len() - 1],
        (None, false) => stops[0],
    }
}

pub(super) fn draw_field(p: &mut Painter, pal: &Palette, r: Rect, label: &str, dot: Option<Rgb>, hovered: bool, focused: bool) {
    let widget = Dropdown::new([((), label)], 0).with_dots([dot]);
    dropdown::draw_dropdown(p, pal, r, &widget, Look { hovered, focused, ..Default::default() });
}

pub(super) fn draw_placeholder(p: &mut Painter, pal: &Palette, r: Rect, text: &str, hovered: bool, focused: bool) {
    let widget = Dropdown::new([((), "")], 0).with_placeholder(text);
    dropdown::draw_dropdown(p, pal, r, &widget, Look { hovered, focused, ..Default::default() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: KeyName, mods: Mods, repeat: bool) -> Event {
        Event::Key(KeyPress { name: Some(name), mods, text: None, repeat })
    }

    #[test]
    fn closed_dropdowns_take_navigation_and_typing_without_giving_them_to_the_toolkit() {
        for name in [KeyName::Up, KeyName::Down, KeyName::Left, KeyName::Right, KeyName::Home,
                     KeyName::End, KeyName::Char('y'), KeyName::Backspace] {
            for repeat in [false, true] {
                let event = key(name.clone(), Mods::default(), repeat);
                assert_eq!(key_gate(false, true, &event), Some(InputOutcome::Taken), "{name:?}");
                assert_eq!(key_gate(true, true, &event), None, "{name:?}");
            }
        }
        assert_eq!(key_gate(false, true, &Event::Text("y".into())), Some(InputOutcome::Taken));
    }

    #[test]
    fn only_fresh_open_keys_reach_a_closed_dropdown() {
        let plain = Mods::default();
        let alt = Mods { alt: true, ..plain };
        for (name, mods) in [(KeyName::Enter, plain), (KeyName::Space, plain),
                             (KeyName::F(4), plain), (KeyName::Up, alt), (KeyName::Down, alt)] {
            assert_eq!(key_gate(false, true, &key(name.clone(), mods, false)), None);
            assert_eq!(key_gate(false, true, &key(name, mods, true)), Some(InputOutcome::Taken));
        }
    }

    #[test]
    fn keyboard_picks_and_first_escape_keep_focus() {
        let enter = key(KeyName::Enter, Mods::default(), false);
        let escape = key(KeyName::Escape, Mods::default(), false);
        let redraw = InputOutcome::Redraw;
        let release = Event::Release { x: 0.0, y: 0.0, button: Button::Left };
        assert!(!finished(true, false, true, &enter, &InputOutcome::Chosen(1)));
        assert!(!finished(true, false, true, &enter, &redraw));
        assert!(finished(true, false, true, &release, &InputOutcome::Chosen(1)));
        assert!(!finished(true, false, true, &escape, &redraw));
        assert_eq!(key_gate(false, true, &key(KeyName::Char('w'), Mods::default(), false)), Some(InputOutcome::Taken));
        assert_eq!(key_gate(false, true, &enter), None, "Enter reaches the dropdown to reopen it");
        assert!(finished(false, false, true, &escape, &redraw));
        let held = key(KeyName::Escape, Mods::default(), true);
        assert!(!finished(false, false, true, &held, &InputOutcome::Taken));
        assert!(!finished(false, true, true, &enter, &redraw));
    }

    #[test]
    fn a_closed_dropdown_passes_form_and_window_shortcuts() {
        let plain = Mods::default();
        let ctrl = Mods { ctrl: true, ..plain };
        let shift = Mods { shift: true, ..plain };
        let alt = Mods { alt: true, ..plain };
        for (name, mods) in [(KeyName::Enter, ctrl), (KeyName::Escape, plain), (KeyName::Tab, plain),
                             (KeyName::Tab, shift), (KeyName::F(6), plain), (KeyName::Char('k'), ctrl),
                             (KeyName::Char('a'), alt), (KeyName::F(5), plain), (KeyName::Char('?'), shift),
                             (KeyName::Char('/'), plain)] {
            assert_eq!(key_gate(false, true, &key(name, mods, false)), Some(InputOutcome::Unused));
        }
    }

    #[test]
    fn tab_leaves_a_closed_field_and_an_abandoned_press_retires_its_focus() {
        let tab = key(KeyName::Tab, Mods::default(), false);
        assert_eq!(key_gate(false, true, &tab), Some(InputOutcome::Unused));
        let release = Event::Release { x: 0.0, y: 0.0, button: Button::Left };
        assert!(finished(false, false, true, &release, &InputOutcome::Redraw));
        assert!(!finished(false, false, true, &release, &InputOutcome::Unused));
    }

    #[test]
    fn tab_order_wraps_in_both_directions_and_handles_a_missing_stop() {
        let stops = [Stop::Field(1), Stop::Dropdown(2), Stop::Field(3)];
        assert!(matches!(next_stop(&stops, Stop::Field(1), false), Stop::Dropdown(2)));
        assert!(matches!(next_stop(&stops, Stop::Dropdown(2), false), Stop::Field(3)));
        assert!(matches!(next_stop(&stops, Stop::Field(3), false), Stop::Field(1)));
        assert!(matches!(next_stop(&stops, Stop::Field(1), true), Stop::Field(3)));
        assert!(matches!(next_stop(&stops, Stop::Field(9), true), Stop::Field(3)));
        assert!(matches!(next_stop(&stops, Stop::Field(9), false), Stop::Field(1)));
    }

    #[test]
    fn tab_closes_an_open_list_without_committing_its_highlight() {
        let rect = Rect::new(10.0, 10.0, 160.0, 28.0);
        for mods in [Mods::default(), Mods { shift: true, ..Mods::default() }] {
            let mut drop = Drop::new((), rect, vec![("One".into(), None), ("Two".into(), None)], 0);
            assert!(drop.widget.open_menu(rect).is_some());
            drop.widget.key(rect, &KeyName::Down, Mods::default());
            assert_eq!(drop.widget.menu().unwrap().hover, Some(1));
            assert!(matches!(drop.widget.key_with_repeat(rect, &KeyName::Tab, mods, false).outcome, dropdown::Outcome::Closed));
            assert_eq!(drop.widget.selected(), Some(0));
            assert!(!drop.is_open());
        }
    }
}
