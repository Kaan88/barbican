//! Test windows stay in the background (the owner's rule): in automation mode
//! (`BARBICAN_AUTOMATION=1`) the window never takes the keyboard or comes to the front.
//!
//! The toolkit's host does it (`host::Config::background`): the window is made inactive, kept
//! behind the foreground window, and the host's show, hide, maximize, minimize and restore never
//! activate it. What the shell asks of winit itself is still left out in a background window:
//! `focus_window`, the system move loop from a synthetic press, `set_maximized` at start and
//! native focus into the HTML view.
//! Screenshots come from the frame the window drew, not from the screen, so a window behind
//! others still yields its own picture.

/// Whether this run keeps its window in the background: automation mode only.
pub fn wanted() -> bool {
    crate::automation::enabled()
}
