//! Test windows stay in the background (the owner's rule): in automation mode
//! (`BARBICAN_AUTOMATION=1`) the window never takes the keyboard or comes to the front.
//!
//! The toolkit creates the window hidden and shows it after the first frame with winit's
//! `set_visible`, which activates it (`ShowWindow(SW_SHOW)`: winit's `with_active`, which the
//! host does not let an application set). So before that, from `App::start`, the window is
//! marked `WS_EX_NOACTIVATE` (shown and clicked, it is not activated) and put at the bottom of
//! the z-order. winit rewrites the extended style whenever it changes its own window flags (the
//! show among them), so `keep` is called again after every event and puts the mark back.
//! The shell itself also leaves out what would activate it (maximize, minimize, restore, hide
//! and show: close to tray is only recorded, `window::system`); a background window is never
//! asked to take the focus.
//! Screenshots come from the frame the window drew, not from the screen, so a window behind
//! others still yields its own picture.

/// Whether this run keeps its window in the background: automation mode only.
pub fn wanted() -> bool {
    crate::automation::enabled()
}

/// Marks `window` not to be activated (`first`: also sends it to the bottom of the z-order).
/// Returns whether the mark had to be (re)applied. Nothing off Windows.
#[cfg(windows)]
pub fn keep(window: &winit::window::Window, first: bool) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_BOTTOM, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, WS_EX_NOACTIVATE,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = window.window_handle() else { return false };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return false };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    let flag = WS_EX_NOACTIVATE.0 as isize;
    let mut changed = false;
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if ex & flag == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | flag);
            changed = true;
        }
        // a lost mark means winit showed or restyled the window, which may have raised it:
        // back to the bottom then too, not only at the first call
        if first || changed {
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    changed
}

#[cfg(not(windows))]
pub fn keep(_window: &winit::window::Window, _first: bool) -> bool {
    false
}
