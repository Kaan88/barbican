//! Popups own the pointer: the one place that answers whether an open popup (the window's menu,
//! a field's edit menu, a dialog) takes a pointer event, so that nothing under it lights up,
//! is pressed or scrolls.
//!
//! The window's menu itself answers through the toolkit's `Menu::route_pointer` and
//! `route_wheel` (`mdshared_ui::popup`); this adds what the toolkit's routing does not cover:
//! dialogs, the fields' edit menus and a menu not placed yet.

use mdshared_ui::gfx::Rect;
use mdshared_ui::host::Event;

/// Where the content takes the pointer to be while a popup has it: nowhere.
pub const AWAY: (f32, f32) = (-1.0, -1.0);

/// The point a pointer event is for. The toolkit's wheel event uses the last move.
pub fn event_point(event: &Event, pointer: (f32, f32)) -> Option<(f32, f32)> {
    match *event {
        Event::Press { x, y, .. } | Event::Release { x, y, .. } | Event::PointerMove { x, y } => Some((x, y)),
        Event::Wheel { .. } => Some(pointer),
        _ => None,
    }
}

/// The popups that are open.
#[derive(Clone, Copy, Debug, Default)]
pub struct Popups {
    /// A dialog (the folder picker, the composer placeholder, "Open anyway?"): the whole window
    /// is its.
    pub modal: bool,
    /// A text field's edit menu: it takes every pointer event (`FieldInput`).
    pub field_menu: bool,
    /// The window's menu (account, context, More, reply, tag): its rectangle, empty until the
    /// first frame places it.
    pub menu: Option<Rect>,
}

impl Popups {
    pub fn any(&self) -> bool { self.modal || self.field_menu || self.menu.is_some() }

    /// Whether the pointer at `x`, `y` is a popup's. A menu not placed yet may come up
    /// anywhere, so it has the pointer everywhere until then.
    pub fn over(&self, x: f32, y: f32) -> bool {
        self.modal || self.field_menu || self.menu.is_some_and(|r| r == Rect::default() || r.contains(x, y))
    }

    /// Whether the event stops at the popup. A move does where the popup is; a press, a release
    /// and the wheel do while one is open (a press outside a menu only closes it).
    pub fn owns(&self, event: &Event) -> bool {
        match event {
            Event::PointerMove { x, y } => self.over(*x, *y),
            Event::Press { .. } | Event::Release { .. } | Event::Wheel { .. } => self.any(),
            _ => false,
        }
    }
}

/// Notices a popup opening, whatever opened it (a press, a key, a worker's answer).
#[derive(Debug, Default)]
pub struct Watch {
    open: bool,
}

impl Watch {
    /// After an event: true when a popup has just opened and the hover under it must go.
    pub fn opened(&mut self, popups: &Popups) -> bool {
        let was = std::mem::replace(&mut self.open, popups.any());
        self.open && !was
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Popups { Popups { menu: Some(Rect::new(100.0, 100.0, 220.0, 300.0)), ..Default::default() } }

    fn moved(x: f32, y: f32) -> Event { Event::PointerMove { x, y } }

    /// The window's rule: a move a popup does not own sets the list's hover row.
    fn hover_after(popups: &Popups, hover: Option<usize>, e: &Event, row: usize) -> Option<usize> {
        if popups.owns(e) { hover } else { Some(row) }
    }

    #[test]
    fn a_move_over_a_popup_leaves_the_list_hover_alone() {
        let inside = moved(150.0, 200.0);
        assert_eq!(hover_after(&menu(), None, &inside, 3), None);
        assert_eq!(hover_after(&menu(), Some(1), &inside, 3), Some(1));
        // beside the menu the list still follows; with nothing open it always does
        assert_eq!(hover_after(&menu(), None, &moved(50.0, 200.0), 3), Some(3));
        assert_eq!(hover_after(&Popups::default(), None, &inside, 3), Some(3));
    }

    #[test]
    fn dialogs_field_menus_and_unplaced_menus_own_the_whole_window() {
        for p in [
            Popups { modal: true, ..Default::default() },
            Popups { field_menu: true, ..Default::default() },
            Popups { menu: Some(Rect::default()), ..Default::default() },
        ] {
            assert!(p.owns(&moved(5.0, 5.0)), "{p:?}");
        }
    }

    #[test]
    fn presses_and_the_wheel_stop_at_an_open_popup() {
        use mdshared_ui::host::Button;
        let press = Event::Press { x: 5.0, y: 5.0, button: Button::Right, clicks: 1 };
        let release = Event::Release { x: 5.0, y: 5.0, button: Button::Left };
        for e in [press, release] {
            assert!(menu().owns(&e));
            assert!(!Popups::default().owns(&e));
        }
        // the rest is not the pointer's
        assert!(!menu().owns(&Event::PointerLeave));
    }

    #[test]
    fn a_menu_opening_clears_the_hover_once() {
        let mut watch = Watch::default();
        let mut hover = Some(2);
        let mut after = |p: &Popups, hover: &mut Option<usize>| if watch.opened(p) { *hover = None; };
        after(&Popups::default(), &mut hover);
        assert_eq!(hover, Some(2));
        after(&menu(), &mut hover);
        assert_eq!(hover, None);
        // still open: a row hovered beside the menu stays lit
        hover = Some(5);
        after(&menu(), &mut hover);
        assert_eq!(hover, Some(5));
        // closed and opened again
        after(&Popups::default(), &mut hover);
        after(&menu(), &mut hover);
        assert_eq!(hover, None);
    }
}
