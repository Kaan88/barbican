//! Test windows stay in the background (the owner's rule): in automation mode
//! (`MDMAIL_AUTOMATION=1`) the window never takes the keyboard or comes to the front.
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

#[cfg(windows)]
pub(super) use win::guard;

#[cfg(windows)]
mod win {
    use windows::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            CallNextHookEx, HCBT_ACTIVATE, HCBT_SETFOCUS, HHOOK, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_CBT,
        },
    };

    pub(in crate::ui) struct Guard(HHOOK);

    /// Reject native activation and focus requests on the automation UI thread, including
    /// requests from WebView2. The host's non-activating show and placement still apply.
    pub(in crate::ui) fn guard() -> std::io::Result<Option<Guard>> {
        if !super::wanted() { return Ok(None); }
        // SAFETY: the callback has the required ABI. The hook is limited to this thread in
        // this process, so it needs no DLL and does not intercept other apps' windows.
        let hook = unsafe { SetWindowsHookExW(WH_CBT, Some(keep_background), None, GetCurrentThreadId()) }
            .map_err(std::io::Error::other)?;
        Ok(Some(Guard(hook)))
    }

    unsafe extern "system" fn keep_background(code: i32, window: WPARAM, data: LPARAM) -> LRESULT {
        if code == HCBT_ACTIVATE as i32 || code == HCBT_SETFOCUS as i32 && window.0 != 0 {
            return LRESULT(1);
        }
        // SAFETY: forward the arguments unchanged. CallNextHookEx ignores its first argument.
        unsafe { CallNextHookEx(None, code, window, data) }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: this is the hook installed by guard, released once after the UI exits.
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }
}
