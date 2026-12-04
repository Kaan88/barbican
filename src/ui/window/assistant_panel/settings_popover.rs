//! The Assistant gear's quick settings and its focus scope.
use super::*;
use mdshared_ui::{
    flyout::{self, Flyout, popover::{Dismiss, Outcome, Popover}},
    submenu::RootAlign,
};

const WIDTH: f32 = 342.0;
const PADDING: f32 = 13.0;
const ROW: f32 = 33.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Setting { Provider, Effort, FullSettings }

pub(super) struct SettingsPopover {
    pop: Popover,
    rows: Vec<(Setting, Rect)>,
    pressed: Option<Setting>,
}

impl SettingsPopover {
    fn new(anchor: Rect) -> Self {
        let flyout = Flyout::new(anchor, (WIDTH, 0.0)).align(RootAlign::Right).gap(5.0).padding(PADDING);
        Self { pop: Popover::new(flyout), rows: Vec::new(), pressed: None }
    }

    pub(super) fn is_open(&self) -> bool { self.pop.is_open() }

    pub(super) fn close(&mut self) {
        self.pop.close();
        self.pressed = None;
    }

    pub(super) fn draw(&mut self, p: &mut Painter, pal: &Palette, panel: Rect, anchor: Rect,
        provider: Option<&config::Provider>, effort: &str, pointer: (f32, f32), focused: Option<Fid>)
    {
        if !self.pop.is_open() { return; }
        let effort_label = view::EFFORT.iter().find(|(id, _)| *id == effort).map_or("Auto", |(_, label)| *label);
        let mut controls = Vec::new();
        if let Some(provider) = provider {
            controls.push((Setting::Provider, format!("Service: {}", view::provider_label(provider))));
            if view::effort_applies(provider) { controls.push((Setting::Effort, format!("Effort: {effort_label}"))); }
        }
        controls.push((Setting::FullSettings, "Open AI settings".into()));
        let flyout = self.pop.flyout_mut();
        flyout.set_anchor(anchor);
        flyout.set_content_size(((panel.w - 2.0 * (PADDING + 8.0)).clamp(0.0, WIDTH), 26.0 + controls.len() as f32 * ROW));
        let card = flyout.place_in(panel.inset(4.0));
        crate::ui::elevation::mid(p, card, 8.0, pal.dark);
        p.frame(card, 8.0, pal.popup, pal.popup_line);
        let x = card.x + PADDING;
        let w = (card.w - 2.0 * PADDING).max(0.0);
        p.text(Face::Semibold, 14.0, x, card.y + PADDING + 7.0, "Assistant settings", pal.text, w);
        self.rows.clear();
        for (i, (setting, label)) in controls.into_iter().enumerate() {
            let r = Rect::new(x, card.y + PADDING + 26.0 + i as f32 * ROW, w, 28.0);
            self.rows.push((setting, r));
            let full = setting == Setting::FullSettings;
            button::draw(p, pal, r, &label, if full { button::Kind::Primary } else { button::Kind::Secondary },
                button::Look { hovered: r.contains(pointer.0, pointer.1), pressed: self.pressed == Some(setting),
                    ..Default::default() });
            if !full { p.icon(super::view::CHEVRON, 11.0, r.right() - 11.0, r.cy(), pal.muted); }
            if focused == Some(Fid::AssistantSetting(setting)) { focus::draw_ring(p, pal, r, 6.0); }
        }
    }

    fn at(&self, x: f32, y: f32) -> Option<Setting> {
        self.rows.iter().find(|(_, r)| r.contains(x, y)).map(|(setting, _)| *setting)
    }
}

impl Shell {
    pub(in crate::ui::window) fn ai_settings_popover_open(&self) -> bool {
        self.ai.view.settings_popover.as_ref().is_some_and(SettingsPopover::is_open)
    }

    pub(in crate::ui::window) fn ai_settings_stops(&self) -> Vec<Setting> {
        if !self.ai_settings_popover_open() { return Vec::new(); }
        let mut stops = Vec::with_capacity(3);
        if let Some(provider) = self.ai.provider() {
            stops.push(Setting::Provider);
            if view::effort_applies(&provider) { stops.push(Setting::Effort); }
        }
        stops.push(Setting::FullSettings);
        stops
    }

    pub(super) fn ai_open_settings_popover(&mut self, cx: &mut Cx<'_, Msg>) {
        let Some(anchor) = self.ai.view.rect(Hit::Settings) else { return };
        if self.ai_settings_popover_open() { return; }
        self.ai.view.menu = None;
        self.ai.view.focus = Some(Hit::Settings);
        crate::ui::textin::cancel_area(cx, &mut self.ai.prompt);
        self.ai.view.settings_popover = Some(SettingsPopover::new(anchor));
        flyout::open_scope_returning(&mut self.focus, Fid::AssistantSettingsCard, Fid::Assistant, None);
        self.declare_focus(&self.frame(cx));
        self.popup_opened(cx);
    }

    pub(in crate::ui::window) fn ai_close_settings_popover(&mut self) {
        if let Some(popup) = self.ai.view.settings_popover.as_mut() {
            if popup.pop.is_open() || self.focus.scope() == Some(Fid::AssistantSettingsCard) {
                popup.close();
                self.ai.view.menu = None;
                if self.ai.view.is_presented() { self.ai.view.focus = Some(Hit::Settings); }
            }
        }
        flyout::close_scope(&mut self.focus, Fid::AssistantSettingsCard);
    }

    pub(super) fn ai_open_full_settings(&mut self, cx: &mut Cx<'_, Msg>) {
        self.ai_hide(cx);
        self.go_view(cx, RailItem::Settings);
        if let Some(page) = self.settings_page.as_mut() { page.open_id("ai"); }
    }

    fn ai_activate_setting(&mut self, cx: &mut Cx<'_, Msg>, setting: Setting) {
        if setting == Setting::FullSettings {
            self.ai_open_full_settings(cx);
            return;
        }
        let Some(r) = self.ai.view.settings_popover.as_ref().and_then(|s| s.rows.iter()
            .find(|(control, _)| *control == setting).map(|(_, rect)| *rect)) else { return };
        let hit = if setting == Setting::Provider { Hit::Provider } else { Hit::Effort };
        self.ai_open_menu_at(cx, hit, r);
        self.ai.view.focus = Some(Hit::Settings);
    }

    pub(in crate::ui::window) fn ai_settings_popover_event(&mut self, cx: &mut Cx<'_, Msg>, event: &Event) -> bool {
        let Some(popup) = self.ai.view.settings_popover.as_mut() else { return false };
        let inner_open = self.ai.view.menu.is_some() || self.ai.prompt.menu_open() || self.ai.prompt.preedit().is_some();
        match popup.pop.on_event(cx, event, inner_open) {
            Outcome::Closed { why, pass_on, .. } => {
                self.ai_close_settings_popover();
                return !pass_on && !matches!(why, Dismiss::FocusLost | Dismiss::ChildFocus);
            }
            Outcome::Swallowed => return true,
            _ => {}
        }
        if !popup.pop.is_open() { return false; }
        if let Event::Key(k) = event {
            if k.name == Some(KeyName::F(6)) {
                self.ai_close_settings_popover();
                if !k.repeat { self.focus_next_pane(cx, k.mods.shift); }
                return true;
            }
            if matches!(k.name, Some(KeyName::Char('y' | 'Y'))) && k.mods.ctrl && k.mods.shift && !k.mods.alt {
                self.ai_close_settings_popover();
                if !k.repeat { self.ai_toggle(cx); }
                return true;
            }
        }
        if self.ai.view.menu.is_some() { return self.ai_menu_event(cx, event); }
        let control = match *event {
            Event::Key(ref k) => {
                self.focus.key_used();
                if !k.repeat && k.name == Some(KeyName::Tab) && !k.mods.ctrl && !k.mods.alt {
                    self.focus.tab(k.mods.shift);
                    None
                } else if !k.repeat && k.name.as_ref().is_some_and(|name| button::key(name, k.mods)) {
                    match self.focus.focused() { Some(Fid::AssistantSetting(setting)) => Some(setting), _ => None }
                } else { None }
            }
            Event::Press { x, y, button: Button::Left, .. } => {
                self.focus.pointer_used();
                popup.pressed = popup.at(x, y);
                if let Some(setting) = popup.pressed { self.focus.focus(Fid::AssistantSetting(setting)); }
                None
            }
            Event::Release { x, y, button: Button::Left } => popup.pressed.take().filter(|&setting| popup.at(x, y) == Some(setting)),
            Event::PressLost { .. } => {
                popup.pressed = None;
                self.ai_redraw(cx);
                return false;
            }
            Event::Press { .. } | Event::Release { .. } | Event::PointerMove { .. } |
            Event::Wheel { .. } | Event::Text(_) | Event::Preedit(_) => None,
            _ => return false,
        };
        if let Some(control) = control { self.ai_activate_setting(cx, control); }
        self.ai_redraw(cx);
        true
    }
}
