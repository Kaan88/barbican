//! The reader's HTML view (U5, K3): a WebView2 child in the reader pane's slot, made with wry
//! the way the toolkit's `webview_child` example makes it (built hidden as a child, registered
//! with `Cx::register_child_with_bounds`, placed every frame with `Cx::place_child`, parked when
//! its slot scrolls out or a popup covers it, pictured with `Cx::capture_child` for the scrim).
//!
//! The page is the old reader's shell (`mailview::shell_html`): each message is a sandboxed
//! `srcdoc` frame with its own CSP (main.rs `current_page`), shown hidden, revealed once laid out.
//! After the shell loaded, the navigation lock holds: nothing but message frames loads in the
//! view (`mailview::nav_decision`); a link click goes to the window, which applies the click-time
//! policy ([`link_action`]: the browser for web links, the composer for mailto, nothing while the
//! message's links are off).
//!
//! Keys: the page posts the app's single-key shortcuts (`key:flags|key`, [`page_key`]); keys
//! with Ctrl, the F keys and Escape come from the controller's `AcceleratorKeyPressed`
//! ([`accel_key`]) and are kept from the page, so F6 leaves the view and the shortcuts work
//! while it has the keyboard.
//!
//! Everything the view says goes to the window through `post::hop` as a [`WebEvent`]; nothing
//! here opens a browser or touches the reader's state itself.
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use mdshared_ui::gfx::Rect;
use mdshared_ui::keys::{KeyName, Mods};

/// The open page's document height (CSS px) as the shell measured it, and the show it belongs to:
/// the reader sizes the body's slot to it, so a short mail ends where its text ends.
static SHOWN: AtomicU64 = AtomicU64::new(0);
static HEIGHT_OF: AtomicU64 = AtomicU64::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);
/// The show that turned out wider than its view (kept for the show: a wide slot must not narrow
/// again when the page then fits it).
static WIDE_OF: AtomicU64 = AtomicU64::new(0);

/// Whether the page on screen is wider than the body column (it gets the reader's full width).
pub fn page_wide() -> bool { let w = WIDE_OF.load(Ordering::Relaxed); w != 0 && w == SHOWN.load(Ordering::Relaxed) }

/// The page height of the show on screen, once the shell measured it.
pub fn page_height() -> Option<f32> {
    let h = HEIGHT.load(Ordering::Relaxed);
    (h > 0 && HEIGHT_OF.load(Ordering::Relaxed) == SHOWN.load(Ordering::Relaxed)).then_some(h as f32)
}

fn shown(seq: u64) { SHOWN.store(seq, Ordering::Relaxed); }

/// (show on screen, show measured, its height): the automation channel's `reader` probe.
pub fn heights() -> (u64, u64, u32) { (SHOWN.load(Ordering::Relaxed), HEIGHT_OF.load(Ordering::Relaxed), HEIGHT.load(Ordering::Relaxed)) }

/// "s:h:w" from the shell: show `s` measures `h` px, and is wider than its view when `w` is 1.
pub fn parse_measure(spec: &str) -> Option<(u64, f32, bool)> {
    let mut it = spec.split(':');
    let (s, h) = (it.next()?.parse::<u64>().ok()?, it.next()?.parse::<f32>().ok()?);
    let wide = it.next() == Some("1");
    if !h.is_finite() || h < 0.0 { return None; }
    Some((s, h.min(1.0e7), wide))
}

/// The reader's own view measured its show: kept for `page_height` / `page_wide`. Answers the show.
fn measured(spec: &str) -> Option<u64> {
    let (s, h, wide) = parse_measure(spec)?;
    if wide { WIDE_OF.store(s, Ordering::Relaxed); }
    HEIGHT.store(h as u32, Ordering::Relaxed);
    HEIGHT_OF.store(s, Ordering::Relaxed);
    Some(s)
}

/// "wheel:dy" from the shell (a conversation's page passes the wheel on): CSS px down.
pub fn parse_wheel(spec: &str) -> Option<f32> {
    spec.parse::<f32>().ok().filter(|d| d.is_finite()).map(|d| d.clamp(-5000.0, 5000.0))
}

const FILES_TAG: u32 = 1 << 31;
pub fn file_tag(seq: u64) -> u32 { FILES_TAG | (seq as u32 & !FILES_TAG) }

/// What the view tells the window.
#[derive(Clone, Debug, PartialEq)]
pub enum WebEvent {
    PdfFailed(String),
    /// The shell page loaded: the navigation lock holds from now on.
    Shell,
    /// The message frame of show `n` is laid out (reveal it).
    Ready(u64),
    /// Show `n` is on screen.
    Revealed(u64),
    /// A shortcut pressed in the page.
    Key { name: KeyName, mods: Mods, repeat: bool },
    /// A link was clicked (or a navigation was refused and wants the browser).
    Link(String),
    /// The page's own picture (`CapturePreview`), for request `n`: PNG bytes.
    Preview(u64, Result<Vec<u8>, String>),
    /// A right-click (or Shift+F10, the Menu key) in the message: what is under it, validated
    /// (`body_menu::parse`).
    Body(crate::ui::body_menu::Hit),
    /// Text from the app-created Copy code button of show `n`.
    CopyCode(u64, String),
    /// A conversation card's page (`MailWeb::create_card`) measured show `n`: its height (CSS px)
    /// and whether it is wider than its view.
    Height(u64, f32, bool),
    /// The wheel over a page in a conversation, passed on (CSS px down): the conversation scrolls.
    Wheel(f32),
}

/// What a click on a link does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAct {
    /// Opens in the browser.
    Browser(String),
    /// Opens the composer with this mailto: link.
    Compose(String),
    /// Nothing (the message's links are off, or the scheme is not one we follow).
    Refuse,
}

/// The click-time link policy (OLD mailview new-window handler): with the message's links off
/// (reported as phishing) nothing opens; a web link goes to the browser, a mailto: link to the
/// composer, anything else nowhere.
pub fn link_action(url: &str, links_off: bool) -> LinkAct {
    if links_off { return LinkAct::Refuse; }
    let u = url.trim();
    let l = u.to_ascii_lowercase();
    if l.starts_with("http://") || l.starts_with("https://") { return LinkAct::Browser(u.to_string()); }
    if crate::mailto::parse(u).is_some() { return LinkAct::Compose(u.to_string()); }
    LinkAct::Refuse
}

/// A top-level navigation of the view: whether it may load, and the link it hands the window
/// instead (`mailview::nav_decision` under the lock; a refused web link still opens in the
/// browser, unless the links are off).
pub fn navigation(url: &str, locked: bool, links_off: bool) -> (bool, Option<String>) {
    match crate::mailview::nav_decision(url, locked) {
        crate::mailview::Nav::Allow => (true, None),
        crate::mailview::Nav::Browser if links_off => (false, None),
        crate::mailview::Nav::Browser => (false, Some(url.trim().to_string())),
        crate::mailview::Nav::Cancel => (false, None),
    }
}

/// A key the page posted (`flags|key`: c Ctrl, s Shift, a Alt, r repeat).
pub fn page_key(spec: &str) -> Option<WebEvent> {
    let (flags, key) = spec.split_once('|')?;
    let name = match key {
        "Escape" => KeyName::Escape,
        "Delete" => KeyName::Delete,
        "F5" => KeyName::F(5),
        "F9" => KeyName::F(9),
        // a conversation's page passes its scroll keys on (the reader scrolls it)
        "ArrowUp" => KeyName::Up,
        "ArrowDown" => KeyName::Down,
        "PageUp" => KeyName::PageUp,
        "PageDown" => KeyName::PageDown,
        "Home" => KeyName::Home,
        "End" => KeyName::End,
        " " => KeyName::Space,
        k if k.chars().count() == 1 => KeyName::Char(k.chars().next()?),
        _ => return None,
    };
    let mods = Mods { ctrl: flags.contains('c'), shift: flags.contains('s'), alt: flags.contains('a'), ..Mods::default() };
    Some(WebEvent::Key { name, mods, repeat: flags.contains('r') })
}

fn page_code(json: &str) -> Option<WebEvent> {
    if json.len() > 1024 * 1024 { return None; }
    let (seq, text): (u64, String) = serde_json::from_str(json).ok()?;
    (seq > 0 && !text.is_empty() && text.len() <= 512 * 1024).then_some(WebEvent::CopyCode(seq, text))
}

/// A key WebView2 raised as an accelerator (virtual key `vk`, the modifiers held): the window's
/// key when the window takes it (and the page then never sees it). The F keys (F6 leaves the
/// view), Escape, and Ctrl with a letter or digit are taken, except the page's own editing keys
/// (copy, select all, cut, paste, undo, redo: the selection in the message is the page's).
pub fn accel_key(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<(KeyName, Mods)> {
    let mods = Mods { ctrl, shift, alt, ..Mods::default() };
    let name = match vk {
        0x1B => KeyName::Escape,
        0x70..=0x7B => KeyName::F((vk - 0x6F) as u8),
        0x2E if ctrl || shift || alt => KeyName::Delete,
        0x41..=0x5A | 0x30..=0x39 if ctrl && !alt => {
            let c = char::from_u32(vk)?.to_ascii_lowercase();
            if matches!(c, 'c' | 'a' | 'x' | 'v' | 'z' | 'y') { return None; }
            KeyName::Char(c)
        }
        _ => return None,
    };
    Some((name, mods))
}

/// How the view is placed in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place { Shown, Parked, Hidden }

/// Where the view goes: hidden with nothing to show, parked (alive, off the window) when its slot
/// is too small, scrolled out or covered by a popup, else shown.
pub fn placement(slot: Rect, has_page: bool, covered: bool) -> Place {
    if !has_page { return Place::Hidden; }
    if covered || slot.w < 24.0 || slot.h < 24.0 { return Place::Parked; }
    Place::Shown
}

/// Whether a captured picture is all black (`PrintWindow` of a covered or occluded
/// compositor child): then the fallback (`CapturePreview`) is used.
pub fn all_black(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).step_by(7).all(|p| p[0] < 4 && p[1] < 4 && p[2] < 4)
}

/// A frame of the page may only (re)load the message's own `srcdoc` (or start blank); any other
/// frame navigation (a shadow-root link, a form, a redirect) is cancelled.
pub fn frame_navigation_allowed(url: &str) -> bool {
    matches!(url.trim().to_ascii_lowercase().as_str(), "about:srcdoc" | "about:blank")
}

#[cfg(windows)]
pub use imp::MailWeb;

#[cfg(windows)]
mod imp {
    use super::{FILES_TAG, WebEvent};
    use crate::ui::{post, Msg};
    use mdshared_ui::child_window::{CaptureSource, DeviceBounds, Id as ChildId, SetBounds, Visibility};
    use mdshared_ui::gfx::Rect;
    use mdshared_ui::host::Cx;
    use std::cell::Cell;
    use std::num::NonZeroIsize;
    use std::rc::{Rc, Weak};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2AcceleratorKeyPressedEventArgs, ICoreWebView2Controller, ICoreWebView2Settings2, ICoreWebView2_4, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
    };
    use webview2_com::{take_pwstr, AcceleratorKeyPressedEventHandler, CapturePreviewCompletedHandler, DownloadStartingEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler, WebResourceRequestedEventHandler};
    use windows::core::{Interface, PWSTR};
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STREAM_SEEK_SET};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use winit::raw_window_handle::{RawWindowHandle, Win32WindowHandle};
    use wry::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
    use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

    /// What view `tag` said goes to the window: the reader's own view is 0, a conversation card's
    /// page has its own number (`window/thread_web.rs`).
    fn send_from(tag: u32, ev: WebEvent) {
        match tag {
            0 => post::hop(move |sh, cx| sh.web_event(cx, ev)),
            tag if tag & FILES_TAG != 0 => post::hop(move |sh, cx| sh.files_web_event(cx, tag, ev)),
            _ => post::hop(move |sh, cx| sh.card_web_event(cx, tag, ev)),
        };
    }


    /// The host's bounds and visibility, passed on to wry so the WebView2 controller follows its
    /// container (the example's adapter).
    struct WryBounds { webview: Weak<WebView> }

    impl SetBounds for WryBounds {
        fn set_device_bounds(&self, b: DeviceBounds) -> bool {
            self.webview.upgrade().is_some_and(|w| {
                w.set_bounds(wry::Rect { position: PhysicalPosition::new(b.x, b.y).into(), size: PhysicalSize::new(b.width as u32, b.height as u32).into() }).is_ok()
            })
        }

        fn set_visible(&self, shown: bool) {
            if let Some(w) = self.webview.upgrade() { let _ = w.set_visible(shown); }
        }
    }

    pub struct MailWeb {
        view: Rc<WebView>,
        _adapter: Rc<WryBounds>,
        _ctx: WebContext,
        id: ChildId,
        locked: Rc<Cell<bool>>,
        /// What waits for the shell page (a show asked for before it loaded), in order.
        pending: Vec<String>,
        seq: u64,
        previews: u64,
        /// 0 for the reader's own view, else the conversation card's number.
        tag: u32,
        /// A card page's links are off (its message was reported as phishing).
        links_off: Rc<Cell<bool>>,
    }

    /// The page's restrictions: frames stay in their srcdoc, no downloads, no default context menu.
    fn lock_down(view: &WebView) -> windows::core::Result<()> {
        // SAFETY: COM calls on the UI thread that made the view; the handlers are COM objects the view keeps.
        unsafe {
            let core = view.controller().CoreWebView2()?;
            // wry hooks only the top-level navigation: a frame (the message's own) must never leave its srcdoc
            let frames = NavigationStartingEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                if !super::frame_navigation_allowed(&take_pwstr(uri)) { args.SetCancel(true)?; }
                Ok(())
            }));
            let mut t = 0i64;
            core.add_FrameNavigationStarting(&frames, &mut t)?;
            // no downloads from a message, and no default context menu (Save image as, Print, Save page as)
            let c4 = core.cast::<ICoreWebView2_4>()?;
            let dl = DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args { args.SetCancel(true)?; args.SetHandled(true)?; }
                Ok(())
            }));
            let mut t = 0i64;
            c4.add_DownloadStarting(&dl, &mut t)?;
            core.Settings()?.SetAreDefaultContextMenusEnabled(false)?;
            // the page's user agent: a picture the body menu fetches again goes out as the page did
            if let Ok(s2) = core.Settings()?.cast::<ICoreWebView2Settings2>() {
                let mut ua = PWSTR::null();
                if s2.UserAgent(&mut ua).is_ok() { crate::ui::body_menu::set_user_agent(&take_pwstr(ua)); }
            }
        }
        Ok(())
    }

    fn held(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
        // SAFETY: a read of the calling thread's keyboard state.
        (unsafe { GetKeyState(i32::from(vk.0)) } as u16 & 0x8000) != 0
    }

    impl MailWeb {
        /// Makes the view, hidden, as a child of the window, and registers it with the host.
        pub fn create(cx: &mut Cx<'_, Msg>) -> Result<MailWeb, String> { Self::create_with(cx, 0, None) }

        /// A conversation card's page (v29-thread): the same locked-down view, its events tagged
        /// `tag` (never 0) and its height its own (`WebEvent::Height`).
        pub fn create_card(cx: &mut Cx<'_, Msg>, tag: u32) -> Result<MailWeb, String> { Self::create_with(cx, tag.max(1), None) }

        pub fn create_file(cx: &mut Cx<'_, Msg>, seq: u64, pdf: Option<Vec<u8>>) -> Result<MailWeb, String> {
            Self::create_with(cx, super::file_tag(seq), pdf)
        }

        fn create_with(cx: &mut Cx<'_, Msg>, tag: u32, pdf: Option<Vec<u8>>) -> Result<MailWeb, String> {
            let locked = Rc::new(Cell::new(false));
            let links_off = Rc::new(Cell::new(false));
            let card_off = links_off.clone();
            let lock = locked.clone();
            let mut ctx = WebContext::new(Some(crate::platform::webview_dir()));
            const PDF_PATH: &str = "https://mdmail-file.localhost/preview.pdf";
            let pdf = pdf.map(std::sync::Arc::new);
            let is_pdf = pdf.is_some();
            let builder = WebViewBuilder::new_with_web_context(&mut ctx);
            let builder = if let Some(bytes) = pdf {
                builder.with_https_scheme(true)
                    .with_custom_protocol("mdmail-file".into(), move |_, request| {
                        use std::borrow::Cow;
                        use wry::http::Response;
                        if request.uri().path() != "/preview.pdf" || request.method() != wry::http::Method::GET {
                            return Response::builder().status(404).body(Cow::Borrowed(&[] as &[u8])).unwrap();
                        }
                        const POLICY: &str = "default-src 'none'; script-src 'none'; form-action 'none'; base-uri 'none'";
                        Response::builder().status(200)
                            .header("Content-Type", "application/pdf")
                            .header("Content-Disposition", "inline")
                            .header("Content-Length", bytes.len())
                            .header("X-Content-Type-Options", "nosniff")
                            .header("Cache-Control", "no-store")
                            .header("Content-Security-Policy", POLICY)
                            .body(Cow::Owned(bytes.as_ref().clone())).unwrap()
                    })
            } else { builder.with_html(crate::mailview::shell_html()) };
            let view = builder
                .with_visible(false)
                .with_focused(false)
                .with_devtools(false)
                .with_bounds(wry::Rect { position: LogicalPosition::new(-4000.0, -4000.0).into(), size: LogicalSize::new(100.0, 100.0).into() })
                .with_ipc_handler(move |req: wry::http::Request<String>| {
                    let b = req.body().as_str();
                    let ev = if b == "shell" { Some(WebEvent::Shell) }
                        else if let Some(n) = b.strip_prefix("ready:") { n.parse().ok().map(WebEvent::Ready) }
                        else if let Some(n) = b.strip_prefix("revealed:") { n.parse().ok().map(WebEvent::Revealed) }
                        // a card's page keeps its own height
                        else if let (true, Some(m)) = (tag != 0, b.strip_prefix("height:").or_else(|| b.strip_prefix("resize:"))) {
                            super::parse_measure(m).map(|(s, h, w)| WebEvent::Height(s, h, w))
                        }
                        // the first height comes before `revealed`; a later one (images, a resize) redraws
                        else if let Some(m) = b.strip_prefix("height:") { super::measured(m); None }
                        else if let Some(m) = b.strip_prefix("resize:") { super::measured(m).map(WebEvent::Revealed) }
                        else if let Some(k) = b.strip_prefix("key:") { super::page_key(k) }
                        else if let Some(j) = b.strip_prefix("ctx:") { crate::ui::body_menu::parse(j).map(WebEvent::Body) }
                        else if let Some(j) = b.strip_prefix("code:") { super::page_code(j) }
                        else if let Some(d) = b.strip_prefix("wheel:") { super::parse_wheel(d).map(WebEvent::Wheel) }
                        else { None };
                    if let Some(ev) = ev { send_from(tag, ev); }
                })
                .with_navigation_handler(move |url| {
                    // a card's page has its own message's switch (reported as phishing), not the open one's
                    if is_pdf { return url == PDF_PATH || url == "about:blank"; }
                    let off = if tag == 0 { crate::mailview::links_off() } else { card_off.get() };
                    let (allow, link) = super::navigation(&url, lock.get(), off);
                    if let Some(u) = link { send_from(if tag & FILES_TAG != 0 { tag } else { 0 }, WebEvent::Link(u)); }
                    allow
                })
                .with_new_window_req_handler(move |url, _| {
                    // never a window of ours: the window applies the click-time policy
                    if !is_pdf { send_from(if tag & FILES_TAG != 0 { tag } else { 0 }, WebEvent::Link(url)); }
                    NewWindowResponse::Deny
                })
                .build_as_child(cx.window())
                .map_err(|e| e.to_string())?;
            let view = Rc::new(view);
            // the window's shortcuts while the page has the keyboard
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_c: Option<ICoreWebView2Controller>, args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut vk = 0u32;
                // SAFETY: COM calls on the UI thread that made the view, writing two locals.
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut vk)?;
                }
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN { return Ok(()); }
                if let Some((name, mods)) = super::accel_key(vk, held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU)) {
                    let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    // SAFETY: as above.
                    unsafe { args.PhysicalKeyStatus(&mut status)?; args.SetHandled(true)?; }
                    send_from(if tag & FILES_TAG != 0 { tag } else { 0 }, WebEvent::Key { name, mods, repeat: status.WasKeyDown.as_bool() });
                }
                Ok(())
            }));
            let mut token = 0i64;
            // the view is only used locked down: any step that fails refuses it (the text shows)
            let refused = |e: windows::core::Error| format!("the HTML view could not be locked down: {e}");
            // SAFETY: the controller lives as long as the view; the handler is a COM object it keeps.
            unsafe { view.controller().add_AcceleratorKeyPressed(&handler, &mut token) }.map_err(refused)?;
            lock_down(&view).map_err(refused)?;
            if is_pdf {
                // This child serves one PDF from memory. Block external resources even if
                // a PDF contains an action the runtime interprets outside the document CSP.
                // SAFETY: COM calls on the child-owning UI thread.
                unsafe {
                    use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_ERROR_STATUS};
                    use windows::core::{w, BOOL};
                    let core = view.controller().CoreWebView2().map_err(refused)?;
                    use webview2_com::Microsoft::Web::WebView2::Win32::{
                        ICoreWebView2Settings3, ICoreWebView2Settings7, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN,
                        COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT,
                        COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE, COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS,
                    };
                    let settings = core.Settings().map_err(refused)?;
                    settings.SetIsScriptEnabled(false).map_err(refused)?;
                    if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                        settings.SetAreBrowserAcceleratorKeysEnabled(false).map_err(refused)?;
                    }
                    if let Ok(settings) = settings.cast::<ICoreWebView2Settings7>() {
                        settings.SetHiddenPdfToolbarItems(COREWEBVIEW2_PDF_TOOLBAR_ITEMS_PRINT
                            | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_SAVE_AS
                            | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_FULL_SCREEN | COREWEBVIEW2_PDF_TOOLBAR_ITEMS_MORE_SETTINGS).map_err(refused)?;
                    }
                    let environment = view.environment();
                    let resources = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut uri = PWSTR::null();
                        args.Request()?.Uri(&mut uri)?;
                        if take_pwstr(uri) != PDF_PATH {
                            let response = environment.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!("Content-Length: 0"))?;
                            args.SetResponse(&response)?;
                        }
                        Ok(())
                    }));
                    let mut token = 0;
                    for filter in [w!("http://*"), w!("https://*")] {
                        core.AddWebResourceRequestedFilter(filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL).map_err(refused)?;
                    }
                    core.add_WebResourceRequested(&resources, &mut token).map_err(refused)?;
                    let pending = Rc::new(Cell::new(None));
                    let started = pending.clone();
                    let nav = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        if take_pwstr(uri) == PDF_PATH {
                            let mut id = 0;
                            args.NavigationId(&mut id)?;
                            started.set(Some(id));
                        }
                        Ok(())
                    }));
                    core.add_NavigationStarting(&nav, &mut token).map_err(refused)?;
                    let complete = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut ok = BOOL(0);
                            args.IsSuccess(&mut ok)?;
                            let mut id = 0;
                            args.NavigationId(&mut id)?;
                            if pending.get() == Some(id) && !ok.as_bool() {
                                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                                args.WebErrorStatus(&mut status)?;
                                send_from(tag, WebEvent::PdfFailed(format!("PDF navigation failed (WebView2 status {})", status.0)));
                            }
                        }
                        Ok(())
                    }));
                    core.add_NavigationCompleted(&complete, &mut token).map_err(refused)?;
                }
            }
            if is_pdf { view.load_url(PDF_PATH).map_err(|e| e.to_string())?; }
            let adapter = Rc::new(WryBounds { webview: Rc::downgrade(&view) });
            let hwnd = view.hwnd();
            let raw: RawWindowHandle = Win32WindowHandle::new(NonZeroIsize::new(hwnd.0 as isize).ok_or("no container window")?).into();
            let id = cx.register_child_with_bounds(raw, adapter.clone()).map_err(|e| format!("{e:?}"))?;
            Ok(MailWeb { view, _adapter: adapter, _ctx: ctx, id, locked, pending: Vec::new(), seq: 0, previews: 0, tag, links_off })
        }

        fn run(&mut self, js: String) {
            if self.locked.get() { let _ = self.view.evaluate_script(&js); } else {
                // a later show replaces one that waited; the switches keep their order
                if js.starts_with("window.__bb.show(") { self.pending.retain(|p| !p.starts_with("window.__bb.show(")); }
                self.pending.push(js);
            }
        }

        /// The shell page loaded: the lock holds, and what waited goes now.
        pub fn shell_loaded(&mut self) {
            self.locked.set(true);
            for js in std::mem::take(&mut self.pending) { let _ = self.view.evaluate_script(&js); }
        }

        /// In a conversation (v29-thread) the page is as tall as itself: it passes the wheel on and
        /// shows no scrollbar of its own; the reader scrolls it with [`Self::at`].
        pub fn conv(&mut self, on: bool) { self.run(format!("window.__bb.conv({on})")); }

        /// A card page's links are off (its own message was reported as phishing).
        pub fn set_links_off(&self, on: bool) { self.links_off.set(on); }

        /// Whether a card page's links are off.
        pub fn links_off(&self) -> bool { self.links_off.get() }

        /// Scrolls the page to `y` CSS px (the part of a conversation's page the view shows).
        pub fn at(&mut self, y: f32) { self.run(format!("window.__bb.at({})", y.max(0.0).round())); }

        /// Loads a message page (hidden until laid out). Answers its show number.
        pub fn show(&mut self, html: &str, script: bool, bg: &str) -> u64 {
            self.seq += 1;
            let js = format!("window.__bb.show({},{},{},{},{})", self.seq, serde_json::Value::from(html), serde_json::Value::from(bg),
                serde_json::Value::from(crate::mailview::mail_sandbox(script)), serde_json::json!(crate::search_ui::body_terms()));
            self.run(js);
            if self.tag == 0 { super::shown(self.seq); }
            self.seq
        }

        /// Shows the open message again (new colours), at the scroll position it had.
        pub fn reshow(&mut self, html: &str, script: bool, bg: &str) -> u64 {
            self.seq += 1;
            let js = format!("window.__bb.show({},{},{},{},{});window.__bb.keep()", self.seq, serde_json::Value::from(html), serde_json::Value::from(bg),
                serde_json::Value::from(crate::mailview::mail_sandbox(script)), serde_json::json!(crate::search_ui::body_terms()));
            self.run(js);
            if self.tag == 0 { super::shown(self.seq); }
            self.seq
        }

        /// Show `n` is laid out: swap it in (a later show wins); `fade`: it fades in over the
        /// page it replaces (motion on), so no blank frame and no jump sit between the two.
        pub fn reveal(&mut self, n: u64, fade: bool) {
            if n == self.seq { let _ = self.view.evaluate_script(&format!("window.__bb.reveal({n},{fade})")); }
        }

        /// The view shows nothing.
        pub fn blank(&mut self, bg: &str) {
            self.seq += 1;
            if self.tag == 0 { super::shown(self.seq); }
            self.run(format!("window.__bb.blank({})", serde_json::Value::from(bg)));
        }

        /// Scrolls the message (a key of the reader while the native window has the keyboard).
        pub fn scroll(&self, key: &str) {
            let _ = self.view.evaluate_script(&format!("window.__bb.scroll({})", serde_json::Value::from(key)));
        }

        pub fn seq(&self) -> u64 { self.seq }

        /// Runs one of the shell's own calls (`window.__bb...`, built by the app, never from a message).
        pub fn script(&self, js: &str) {
            if self.locked.get() { let _ = self.view.evaluate_script(js); }
        }

        /// Places the view for this frame (draw only).
        pub fn place(&self, cx: &mut Cx<'_, Msg>, slot: Rect, place: super::Place) {
            let vis = match place { super::Place::Shown => Visibility::Shown, super::Place::Parked => Visibility::Parked, super::Place::Hidden => Visibility::Hidden };
            let _ = cx.place_child(self.id, slot, vis);
        }

        /// The page's picture as it is on screen now (before a popup covers it): RGBA, or None
        /// when the host's capture gave nothing usable (then [`Self::preview`]).
        pub fn capture(&self, cx: &Cx<'_, Msg>) -> Option<(u32, u32, Vec<u8>)> {
            let img = cx.capture_child(self.id, CaptureSource::Parent).ok()?;
            if img.width == 0 || img.height == 0 || super::all_black(&img.rgba) { return None; }
            Some((img.width, img.height, img.rgba))
        }

        /// Asks WebView2 for its own picture; it comes back as `WebEvent::Preview(n, png)`.
        pub fn preview(&mut self) -> Result<u64, String> {
            self.previews += 1;
            let (n, tag) = (self.previews, self.tag);
            let wv = self.view.webview();
            // SAFETY: COM calls on the thread that made the view; the stream frees its memory
            // when released, and WebView2 keeps the handler and stream until it answers.
            let stream: IStream = unsafe { CreateStreamOnHGlobal(Default::default(), true) }.map_err(|e| e.to_string())?;
            let read = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |res| {
                let out = res.map_err(|e| e.to_string()).and_then(|()| read_stream(&read).map_err(|e| e.to_string()));
                send_from(tag, WebEvent::Preview(n, out));
                Ok(())
            }));
            unsafe { wv.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler) }.map_err(|e| e.to_string())?;
            Ok(n)
        }

        /// The keyboard into the page (F6, a click), or back to the window.
        pub fn focus(&self, into: bool) {
            let _ = if into { self.view.focus() } else { self.view.focus_parent() };
        }

        pub fn forget(self, cx: &mut Cx<'_, Msg>) { cx.unregister_child(self.id); }
    }

    fn read_stream(stream: &IStream) -> windows::core::Result<Vec<u8>> {
        // SAFETY: COM calls on a live stream; `out` has `len` bytes of room and `read` is written.
        unsafe {
            let mut stat = Default::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let len = stat.cbSize as usize;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut out = vec![0u8; len];
            let mut read = 0u32;
            stream.Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read)).ok()?;
            out.truncate(read as usize);
            Ok(out)
        }
    }
}

/// Elsewhere there is no native child yet (the toolkit registers none on Linux): HTML mail
/// shows its text.
#[cfg(not(windows))]
pub struct MailWeb;

#[cfg(not(windows))]
impl MailWeb {
    pub fn create(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn create_card(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>, _tag: u32) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn create_file(_cx: &mut mdshared_ui::host::Cx<'_, super::Msg>, _seq: u64, _pdf: Option<Vec<u8>>) -> Result<MailWeb, String> { Err("no HTML view on this system yet".into()) }
    pub fn shell_loaded(&mut self) {}
    pub fn conv(&mut self, _on: bool) {}
    pub fn set_links_off(&self, _on: bool) {}
    pub fn links_off(&self) -> bool { false }
    pub fn at(&mut self, _y: f32) {}
    pub fn show(&mut self, _html: &str, _script: bool, _bg: &str) -> u64 { 0 }
    pub fn reshow(&mut self, _html: &str, _script: bool, _bg: &str) -> u64 { 0 }
    pub fn reveal(&mut self, _n: u64, _fade: bool) {}
    pub fn blank(&mut self, _bg: &str) {}
    pub fn scroll(&self, _key: &str) {}
    pub fn seq(&self) -> u64 { 0 }
    pub fn script(&self, _js: &str) {}
    pub fn place(&self, _cx: &mut mdshared_ui::host::Cx<'_, super::Msg>, _slot: Rect, _place: Place) {}
    pub fn capture(&self, _cx: &mdshared_ui::host::Cx<'_, super::Msg>) -> Option<(u32, u32, Vec<u8>)> { None }
    pub fn preview(&mut self) -> Result<u64, String> { Err("no HTML view".into()) }
    pub fn focus(&self, _into: bool) {}
    pub fn forget(self, _cx: &mut mdshared_ui::host::Cx<'_, super::Msg>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_may_only_load_its_srcdoc() {
        assert!(frame_navigation_allowed("about:srcdoc") && frame_navigation_allowed("about:blank"));
        assert!(!frame_navigation_allowed("https://evil.example/") && !frame_navigation_allowed("data:text/html,x") && !frame_navigation_allowed("javascript:1"));
    }

    #[test]
    fn the_link_policy_at_click_time() {
        assert_eq!(link_action("https://example.com/a", false), LinkAct::Browser("https://example.com/a".into()));
        assert_eq!(link_action(" HTTP://example.com ", false), LinkAct::Browser("HTTP://example.com".into()));
        assert_eq!(link_action("mailto:ada@example.com?subject=Hi", false), LinkAct::Compose("mailto:ada@example.com?subject=Hi".into()));
        // links off (reported as phishing): nothing opens, not even mail
        assert_eq!(link_action("https://example.com/a", true), LinkAct::Refuse);
        assert_eq!(link_action("mailto:ada@example.com", true), LinkAct::Refuse);
        for bad in ["javascript:alert(1)", "file:///C:/x", "data:text/html,hi", "ms-settings:", ""] {
            assert_eq!(link_action(bad, false), LinkAct::Refuse, "{bad}");
        }
    }

    #[test]
    fn the_navigation_lock_keeps_the_view_on_the_message() {
        // before the shell loaded its own page may load
        assert_eq!(navigation("data:text/html,shell", false, false), (true, None));
        // locked: only message frames; a web link goes to the browser, the view stays
        assert_eq!(navigation("about:srcdoc", true, false), (true, None));
        assert_eq!(navigation("about:blank", true, false), (true, None));
        assert_eq!(navigation("data:text/html,evil", true, false), (false, None));
        assert_eq!(navigation("https://evil.example/", true, false), (false, Some("https://evil.example/".into())));
        assert_eq!(navigation("https://evil.example/", true, true), (false, None), "links off: not even the browser");
        assert_eq!(navigation("file:///C:/Windows", true, false), (false, None));
        assert_eq!(navigation("mailto:a@b.c", true, false), (false, None));
    }

    #[test]
    fn keys_from_the_page_reach_the_window() {
        let key = |name, mods, repeat| Some(WebEvent::Key { name, mods, repeat });
        assert_eq!(page_key("|r"), key(KeyName::Char('r'), Mods::default(), false));
        assert_eq!(page_key("s|R"), key(KeyName::Char('R'), Mods { shift: true, ..Mods::default() }, false));
        assert_eq!(page_key("|Escape"), key(KeyName::Escape, Mods::default(), false));
        assert_eq!(page_key("|Delete"), key(KeyName::Delete, Mods::default(), false));
        assert_eq!(page_key("r|Delete"), key(KeyName::Delete, Mods::default(), true));
        assert_eq!(page_key("csr|g"), key(KeyName::Char('g'), Mods { ctrl: true, shift: true, ..Mods::default() }, true));
        assert_eq!(page_key("|ArrowLeft"), None);
        assert_eq!(page_key("r|PageDown"), key(KeyName::PageDown, Mods::default(), true));
        assert_eq!(page_key("s| "), key(KeyName::Space, Mods { shift: true, ..Mods::default() }, false));
        assert_eq!(page_key("nonsense"), None);
        // accelerators: F6 leaves the view, Ctrl shortcuts reach the window, editing keys stay
        assert_eq!(accel_key(0x75, false, false, false), Some((KeyName::F(6), Mods::default())));
        assert_eq!(accel_key(0x75, false, true, false), Some((KeyName::F(6), Mods { shift: true, ..Mods::default() })));
        assert_eq!(accel_key(0x1B, false, false, false), Some((KeyName::Escape, Mods::default())));
        assert_eq!(accel_key(0x52, true, true, false), Some((KeyName::Char('r'), Mods { ctrl: true, shift: true, ..Mods::default() })));
        for editing in [0x43, 0x41, 0x58, 0x56, 0x5A, 0x59] { assert_eq!(accel_key(editing, true, false, false), None); }
        assert_eq!(accel_key(0x52, false, false, false), None, "a plain letter is the page's (it posts the shortcut itself)");
    }

    #[test]
    fn the_view_is_parked_when_covered_or_too_small() {
        let slot = Rect::new(10.0, 10.0, 400.0, 300.0);
        assert_eq!(placement(slot, true, false), Place::Shown);
        assert_eq!(placement(slot, true, true), Place::Parked);
        assert_eq!(placement(Rect::new(0.0, 0.0, 400.0, 10.0), true, false), Place::Parked);
        assert_eq!(placement(slot, false, false), Place::Hidden);
        assert!(all_black(&[0, 0, 0, 255, 1, 2, 3, 255]));
        assert!(!all_black(&[200, 0, 0, 255]));
    }
}
