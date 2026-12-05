//! AccessKit nodes and action routing for the assistant panel.
use super::*;
use mdshared_ui::a11y::accesskit::{Node, NodeId};
use std::rc::Rc;

pub(super) struct Stamp {
    revision: u64,
    announcement: u64,
    focus: Option<Hit>,
    disabled: bool,
    location: (Rect, Rect, f32, f64),
    controls: Vec<(Hit, Rect)>,
    prompt: String,
}

pub(super) struct Nodes {
    entries: Vec<(NodeId, Node)>,
    text_entries: Vec<(NodeId, Rc<Node>, Rect)>,
    region: NodeId,
    focus: Option<NodeId>,
}

impl Nodes {
    fn add_to(&self, tree: &mut mdshared_ui::a11y::Tree, #[cfg(test)] clones: &mut usize) -> (NodeId, Option<NodeId>) {
        for (id, node) in &self.entries { tree.add(*id, node.clone()); }
        for (id, template, rect) in &self.text_entries {
            // Tree::end requires every reachable child in every frame. Keep the shared
            // template until this boundary so the value is only copied once per frame.
            let mut node = template.as_ref().clone();
            #[cfg(test)]
            { *clones += usize::from(node.value().is_some()); }
            node.set_bounds(mdshared_ui::a11y::bounds(*rect));
            tree.add(*id, node);
        }
        (self.region, self.focus)
    }
}

fn approval_node(label: &str, author: &str, rect: Rect) -> mdshared_ui::a11y::accesskit::Node {
    use mdshared_ui::a11y::{self, accesskit::Action};
    let mut node = a11y::button(label, author, rect, false);
    node.remove_action(Action::Click);
    node
}

impl Panel {
    pub(super) fn accessibility_dirty(&mut self, panel: Option<Rect>, scale: f32, focused: bool, disabled: bool) -> bool {
        let view = &mut self.view;
        let Some(panel) = panel else {
            view.a11y_nodes = None;
            return view.a11y_stamp.take().is_some();
        };
        let revision = self.log.accessibility_revision;
        let announcement = self.announcement_id;
        let focus = view.focus.filter(|_| focused);
        let location = (panel, view.body, scale, self.log.feed.scroll());
        let prompt = self.prompt.text();
        if view.a11y_stamp.as_ref().is_some_and(|old| old.revision == revision && old.announcement == announcement
            && old.focus == focus && old.disabled == disabled && old.location == location
            && old.controls == view.hit_rects && old.prompt == prompt)
        {
            return false;
        }
        view.a11y_stamp = Some(Stamp { revision, announcement, focus, disabled, location,
            controls: view.hit_rects.clone(), prompt: prompt.into() });
        view.a11y_nodes = None;
        true
    }

    pub(super) fn accessible_card_focus(&mut self, hit: Hit, invoke: bool) -> bool {
        if !card_action(hit) || !self.prompt.text().is_empty() || self.prompt.preedit().is_some() { return false; }
        let approval = matches!(hit, Hit::Approve(_) | Hit::Skip(_));
        let Some(row) = hit.feed_row() else { return false; };
        let Some(entry) = self.log.rows.get(row) else { return false; };
        if approval && !matches!(&entry.row, Row::Approval { card, .. } if card.reply.is_some()) { return false; }
        self.view.pressed = None;
        self.view.card_painted.remove(&hit);
        self.view.card_samples.retain(|(control, ..)| *control != hit);
        self.view.focus = Some(hit);
        self.view.accessible_card_focus = Some(hit);
        let control = entry.page.as_ref().and_then(|page| page.shown().iter().find(|item|
            matches!(item.shape, render::Shape::Control { hit: control, .. } if control == hit)));
        if let Some(control) = control {
            let top = self.log.feed.top(row) + f64::from(control.rect.y);
            let bottom = top + f64::from(control.rect.h);
            let scroll = self.log.feed.scroll();
            let view = f64::from(self.log.feed.view());
            if top < scroll || bottom > scroll + view {
                let target = if top < scroll { top - 4.0 } else { bottom + 4.0 - view };
                self.log.scroll_for_focus(|feed| { feed.scroll_to(target); });
            }
        } else if !self.view.control_visible(hit) {
            if approval { self.log.reveal_approval(row); }
            else { self.log.scroll_for_focus(|feed| { feed.reveal(row); }); }
        }
        if invoke && approval {
            self.announce(if matches!(hit, Hit::Approve(_)) { "Press Enter to approve" } else { "Press Enter to skip" });
        }
        true
    }

    pub(super) fn return_card_typing_to_prompt(&mut self, event: &Event) {
        let Some(hit) = self.view.accessible_card_focus else { return; };
        if self.view.focus != Some(hit) {
            self.view.accessible_card_focus = None;
            return;
        }
        let typing = matches!(event, Event::Text(text) if !text.is_empty())
            || matches!(event, Event::Preedit(Some(_)))
            || matches!(event, Event::Key(key) if !key.mods.ctrl && !key.mods.alt && key.text.as_ref().is_some_and(|text| !text.is_empty())
                && !matches!(key.name, Some(KeyName::Enter | KeyName::Tab)));
        if typing {
            self.view.accessible_card_focus = None;
            self.view.card_painted.remove(&hit);
            self.view.card_samples.retain(|(control, ..)| *control != hit);
            self.view.pressed = None;
            self.view.focus = Some(Hit::Prompt);
        }
    }

    pub(super) fn accessibility_tree(&mut self, panel: Rect, scale: f32, focused: bool, disabled: bool, tree: &mut mdshared_ui::a11y::Tree)
        -> (NodeId, Option<NodeId>) {
        self.accessibility_dirty(Some(panel), scale, focused, disabled);
        if self.view.a11y_nodes.is_none() {
            self.view.a11y_nodes = Some(self.build_accessibility_nodes(panel, focused, disabled));
        }
        self.view.a11y_nodes.as_ref().unwrap().add_to(tree, #[cfg(test)] &mut self.view.a11y_text_clones)
    }

    fn build_accessibility_nodes(&mut self, panel: Rect, focused: bool, disabled: bool) -> Nodes {
        use mdshared_ui::a11y::{self, accesskit::{Action, Role}};
        let view = &mut self.view;
        #[cfg(test)]
        { view.a11y_builds += 1; }
        #[cfg(test)]
        let text_node_builds = &mut view.a11y_text_builds;
        view.accessible.clear();
        let mut entries = Vec::new();
        let mut text_entries = Vec::new();
        let mut actual_focus = None;
        let mut add = |author: &str, node, hit, row| {
            let id = a11y::id(author);
            entries.push((id, node));
            if let Some(hit) = hit {
                view.accessible.insert(id, (hit, row));
                if focused && view.focus == Some(hit) { actual_focus = Some(id); }
            }
            id
        };
        let mut children = Vec::new();
        for (hit, label) in [
            (Hit::Provider, "AI service and model"), (Hit::Effort, "Effort"),
            (Hit::Reset, "New chat"), (Hit::Settings, "Assistant settings"), (Hit::Close, "Close assistant"),
            (Hit::ConfirmClose, "Close panel and deny the pending action"),
        ] {
            let Some(rect) = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)) else { continue; };
            let author = format!("assistant.{hit:?}");
            children.push(add(&author, a11y::button(label, &author, rect, disabled), Some(hit), None));
        }
        let mut rows = Vec::new();
        let mut message = 0;
        for (index, entry) in self.log.rows.iter().enumerate() {
            let author = format!("assistant.row.{}", entry.id);
            let rect = self.log.feed.rect(view.body, index);
            let visible = intersection(view.body, rect);
            let mut content = Vec::new();
            let label = match &entry.row {
                Row::User { .. } | Row::Answer { .. } => {
                    message += 1;
                    let (speaker, fallback) = match &entry.row {
                        Row::User { text, .. } => ("You", text.as_str()),
                        _ => ("Assistant", ""),
                    };
                    let semantics = entry.page.as_ref().map(|page| page.semantics(&self.log.redactor));
                    let text = semantics.map_or(fallback, |semantics| semantics.text.as_str());
                    let text_author = format!("{author}.text");
                    let make_node = || {
                        #[cfg(test)]
                        { *text_node_builds.entry(entry.id).or_default() += 1; }
                        Rc::new(a11y::text(text, &text_author, Rect::default()))
                    };
                    let uncached = std::cell::OnceCell::new();
                    let cached = semantics.map_or(&uncached, |row| &row.accessibility_text);
                    let id = a11y::id(&text_author);
                    text_entries.push((id, Rc::clone(cached.get_or_init(make_node)), visible));
                    content.push(id);
                    if let Some(semantics) = semantics {
                        for (piece, id, name) in &semantics.links {
                            let (piece, id) = (*piece, *id);
                            let hit = Hit::Link(index, piece, id);
                            let link_author = format!("{author}.link.{piece}.{id}");
                            let rect = view.hit_rects.iter().find_map(|(h, rect)| (*h == hit).then_some(*rect));
                            let mut link = a11y::link(name, &link_author, rect.unwrap_or_default(), disabled || rect.is_none());
                            link.remove_action(Action::Click);
                            content.push(add(&link_author, link, Some(hit), Some(entry.id)));
                        }
                    }
                    format!("{speaker}, message {message}")
                }
                Row::Approval { card, .. } => {
                    for (suffix, details) in [("payload", card.details.as_deref()), ("urls", card.html_links.as_deref())] {
                        if let Some(details) = details {
                            let key = format!("{author}.{suffix}");
                            content.push(add(&key, a11y::text(details, &key, visible), None, None));
                        }
                    }
                    if card.reply.is_some() {
                        let label = if card.confirm_label.is_empty() { "Approve" } else { &card.confirm_label };
                        for (kind, hit, name) in [("approve", Hit::Approve(index), label), ("skip", Hit::Skip(index), "Skip")] {
                            let key = format!("{author}.{kind}");
                            let rect = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)).unwrap_or(visible);
                            let mut node = approval_node(name, &key, rect);
                            if disabled { node.set_disabled(); }
                            content.push(add(&key, node, Some(hit), Some(entry.id)));
                        }
                    }
                    card.description.clone()
                }
                Row::Error(error) => {
                    let key = format!("{author}.text");
                    let text = self.log.safe_text(&visible_text(error));
                    content.push(add(&key, a11y::text(&text, &key, visible), None, None));
                    "Assistant error".into()
                }
                _ => String::new(),
            };
            if let Some(page) = &entry.page {
                for item in page.shown() {
                    let render::Shape::Control { hit, label, enabled, .. } = &item.shape else { continue; };
                    if matches!(hit, Hit::Approve(_) | Hit::Skip(_)) { continue; }
                    let at = view.hit_rects.iter().find_map(|(h, r)| (h == hit).then_some(*r));
                    let author = format!("{author}.{hit:?}");
                    let mut node = a11y::button(label, &author, at.unwrap_or(visible), disabled || !enabled);
                    if card_action(*hit) { node.remove_action(Action::Click); }
                    content.push(add(&author, node, Some(*hit), Some(entry.id)));
                }
            }
            if !label.is_empty() || !content.is_empty() {
                rows.push(add(&author, a11y::group(&label, &author, visible, content), None, None));
            }
        }
        let mut transcript = a11y::group("Transcript", "assistant.transcript", view.body, rows);
        if !disabled { transcript.add_action(Action::Focus); }
        children.push(add("assistant.transcript", transcript, Some(Hit::Transcript), None));
        if let Some(rect) = view.hit_rects.iter().find_map(|(hit, rect)| (*hit == Hit::ClearSelection).then_some(*rect)) {
            let author = "assistant.ClearSelection";
            children.push(add(author, a11y::button("Clear highlighted passage", author, rect, disabled), Some(Hit::ClearSelection), None));
        }
        if let Some(area) = view.input {
            let prompt = a11y::text_area("Message to assistant", "assistant.prompt", area.rect, self.prompt.text(), disabled);
            children.push(add("assistant.prompt", prompt, Some(Hit::Prompt), None));
        }
        for (hit, name) in [(Hit::Actions, "Actions"), (Hit::Send, "Send"), (Hit::Stop, "Stop"),
            (Hit::OpenAiSettings, "Open AI settings")] {
            let Some(rect) = view.hit_rects.iter().find_map(|(h, r)| (*h == hit).then_some(*r)) else { continue; };
            let author = format!("assistant.{hit:?}");
            children.push(add(&author, a11y::button(name, &author, rect, disabled), Some(hit), None));
        }
        for (id, text) in &self.announcements {
            let author = format!("assistant.announcement.{id}");
            children.push(add(&author, a11y::live_text(text, &author, Rect::default()), None, None));
        }
        let mut node = a11y::group("Assistant conversation", "assistant.panel", panel, children);
        node.set_role(Role::Region);
        let region = add("assistant.panel", node, None, None);
        Nodes { entries, text_entries, region, focus: actual_focus }
    }
}

impl Shell {
    fn ai_accessibility_disabled(&self) -> bool {
        self.modal_open() || self.cal_modal() || self.menu.is_some()
            || self.ai.view.menu.is_some() || self.ai_settings_popover_open() || self.ai.prompt.menu_open()
    }

    pub(in crate::ui::window) fn ai_sync_accessibility(&mut self, cx: &mut Cx<'_, Msg>, frame: &Frame) {
        let panel = self.ai_panel_visible(frame).then_some(frame.assistant);
        let focused = self.ai_has_keyboard();
        let disabled = self.ai_accessibility_disabled();
        if self.ai.accessibility_dirty(panel, cx.scale(), focused, disabled) { cx.accessibility_changed(); }
    }

    pub(in crate::ui::window) fn ai_accessibility(&mut self, cx: &Cx<'_, Msg>, tree: &mut mdshared_ui::a11y::Tree)
        -> Option<(mdshared_ui::a11y::accesskit::NodeId, Option<mdshared_ui::a11y::accesskit::NodeId>)>
    {
        let frame = self.frame(cx);
        if !self.ai_panel_visible(&frame) { self.ai.view.accessible.clear(); return None; }
        let disabled = self.ai_accessibility_disabled();
        Some(self.ai.accessibility_tree(frame.assistant, cx.scale(), self.ai_has_keyboard(), disabled, tree))
    }

    pub(in crate::ui::window) fn ai_access_action(&mut self, cx: &mut Cx<'_, Msg>, req: &mdshared_ui::a11y::accesskit::ActionRequest) -> bool {
        use mdshared_ui::a11y::accesskit::{Action, ActionData};
        let Some(&(hit, row_id)) = self.ai.view.accessible.get(&req.target_node) else { return false; };
        if !self.ai_input_visible(cx) || self.modal_open() || self.cal_modal() || self.menu.is_some()
            || self.ai.view.menu.is_some() || self.ai_settings_popover_open() || self.ai.prompt.menu_open()
            || !cx.accessibility_accepts(req.target_node)
        {
            return true;
        }
        if let Some((index, id)) = hit.feed_row().zip(row_id) {
            if self.ai.log.rows.get(index).is_none_or(|entry| entry.id != id) { return true; }
        }
        if card_action(hit) && matches!(req.action, Action::Click | Action::Focus) {
            if self.ai.accessible_card_focus(hit, req.action == Action::Click) {
                self.ai_focus_pane(cx);
                self.ai.view.focus = Some(hit);
                self.ai.view.reveal_pending = false;
                self.focus.key_used();
                self.ai_redraw(cx);
            }
            return true;
        }
        match req.action {
            Action::Focus => {
                if let Some(row) = hit.feed_row() {
                    let next = self.ai.log.feed.rect(self.ai.view.body, row);
                    if intersection(self.ai.view.body, next).h == 0.0 {
                        self.ai.log.scroll_for_focus(|feed| { feed.reveal(row); });
                    }
                }
                self.ai_focus_pane(cx);
                self.focus.key_used();
                self.ai.view.focus = Some(hit);
                if hit == Hit::Transcript { self.ai_enter_transcript(); }
            }
            Action::Click if !card_action(hit) && !matches!(hit, Hit::Link(..)) && self.ai.view.control_visible(hit) => {
                self.ai_click(cx, hit);
            }
            Action::SetValue if hit == Hit::Prompt => {
                if let Some(ActionData::Value(value)) = &req.data { self.ai.prompt.set_text(value); }
            }
            _ => {}
        }
        self.ai_redraw(cx);
        true
    }
}
