//! The calendar forms' dropdown fields. The surrounding form owns the chosen value and layout.
use mdshared_ui::dropdown::{self, Dropdown, InputOutcome, Look};
use mdshared_ui::gfx::{Painter, Rect, Rgb};
use mdshared_ui::host::{Button, Cx, Event};
use mdshared_ui::keys::KeyName;
use mdshared_ui::theme::Palette;

pub(super) struct Drop<K> {
    pub kind: K,
    anchor: Rect,
    widget: Dropdown<usize>,
}

impl<K> Drop<K> {
    pub fn new(kind: K, anchor: Rect, items: Vec<(String, Option<Rgb>)>, selected: usize) -> Self {
        let (labels, dots): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let widget = Dropdown::new(labels.into_iter().enumerate(), selected).with_dots(dots);
        Self { kind, anchor, widget }
    }

    pub fn is_open(&self) -> bool { self.widget.is_open() }

    pub fn set_anchor(&mut self, anchor: Rect) {
        self.anchor = anchor;
        self.widget.set_field(anchor);
    }

    pub fn event<M: 'static>(&mut self, cx: &mut Cx<'_, M>, keyed: bool, event: &Event) -> InputOutcome<usize> {
        let result = self.widget.input_event(cx, self.anchor, keyed, event);
        if let Some(menu) = self.widget.menu_mut() {
            menu.set_high_contrast(cx.high_contrast());
        }
        result
    }

    pub fn draw_menu(&mut self, p: &mut Painter, pal: &Palette, area: Rect) {
        if let Some(menu) = self.widget.menu_mut() { menu.set_look(super::elevation::menu_look()); }
        dropdown::draw_dropdown_menu(p, pal, &mut self.widget, area);
    }
}

pub(super) fn press_point(event: &Event) -> Option<(f32, f32)> {
    match event {
        Event::Press { x, y, button: Button::Left, .. } => Some((*x, *y)),
        _ => None,
    }
}

/// A different press or Tab when closed leaves the field. A press while open goes to the menu.
pub(super) fn leaves<K>(drop: &Drop<K>, event: &Event) -> bool {
    match event {
        Event::Focus(false) => true,
        Event::Press { x, y, .. } => !drop.is_open() && !drop.anchor.contains(*x, *y),
        Event::Key(k) => !drop.is_open() && k.name == Some(KeyName::Tab),
        _ => false,
    }
}

pub(super) fn draw_field(p: &mut Painter, pal: &Palette, r: Rect, label: &str, dot: Option<Rgb>, hovered: bool, focused: bool) {
    let widget = Dropdown::new([((), label)], 0).with_dots([dot]);
    dropdown::draw_dropdown(p, pal, r, &widget, Look { hovered, focused, ..Default::default() });
}
