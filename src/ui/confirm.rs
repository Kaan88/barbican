//! The ordinary confirmation card: Cancel, then the named action on the right.
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::controls::button;
use mdshared_ui::overlay;
use mdshared_ui::theme::Palette;

/// Returns the Cancel and action hit rectangles, in that order.
pub fn draw(p: &mut Painter, pal: &Palette, win: Rect, font: f32, title: &str, body: &str,
    action: &str, hover: Option<bool>, pressed: bool) -> (Rect, Rect) {
    p.fill_a(win, [0, 0, 0], if pal.dark { 0.45 } else { 0.28 });
    let height = 76.0 + 20.0 * body.lines().count() as f32 + overlay::DIALOG_FOOTER;
    let c = overlay::dialog_card(420.0, height, win.w, win.h);
    let card = Rect::new(c.x + win.x, c.y + win.y, c.w, c.h);
    let foot = super::elevation::dialog_card(p, pal, card);
    let width = card.w - 2.0 * overlay::DIALOG_PAD;
    let x = card.x + overlay::DIALOG_PAD;
    p.text(Face::Semibold, 17.0, x, card.y + 34.0, title, pal.text, width);
    for (i, line) in body.lines().enumerate() {
        p.text(Face::Ui, font, x, card.y + 66.0 + 20.0 * i as f32, line, pal.muted, width);
    }
    let y = foot.y + (overlay::DIALOG_FOOTER - 32.0) / 2.0;
    let aw = overlay::dialog_button_w(p, action);
    let ok = Rect::new(foot.right() - overlay::DIALOG_PAD - aw, y, aw, 32.0);
    let cw = overlay::dialog_button_w(p, "Cancel");
    let cancel = Rect::new(ok.x - 8.0 - cw, y, cw, 32.0);
    overlay::draw_dialog_button(p, pal, cancel, "Cancel", false, hover == Some(false), false);
    if action == "Archive" {
        overlay::draw_dialog_button(p, pal, ok, action, true, hover == Some(true), pressed);
    } else {
        button::draw(p, pal, ok, action, button::Kind::Destructive,
            button::Look { hovered: hover == Some(true), pressed, ..Default::default() });
    }
    (cancel, ok)
}
