//! The message body's own right-click menu (v29-bodymenu). WebView2's default menu is off in the
//! reader's page (`webview::lock_down`: it offered Save page as, Print and the like on untrusted
//! mail), so the app draws its own: the window's menu (`Shell.menu`, its shadow and fade), opened
//! at the pointer with what was clicked.
//!
//! The page side is [`JS`], added to the page shell after `mailview::SHELL_JS`. The shell calls
//! `__bb.menuAttach(doc)` for every message document it shows (`fix`); a trusted `contextmenu`
//! event in it is cancelled and reported as `ctx:{json}` through the shell's own IPC channel
//! (`window.ipc`, which only the shell realm has: a message's own scripts never run, the frame's
//! CSP admits only our hashed scripts). Everything in that report comes from the message, so it
//! is untrusted: [`parse`] caps every length, keeps web links to http/https, mail links to
//! `mailto:` that `crate::mailto` reads, pictures to `data:image/...;base64` of a raster type or
//! an http/https address, and drops anything else. Nothing in it is ever run: links go through
//! the click path (`WebEvent::Link`, `webview::link_action`, links off in a reported message),
//! text goes to the clipboard, a search or a quote.
//!
//! The pieces that are not the window's: the hit ([`Hit`]), the menu's rows ([`entries`]), the
//! commands ([`BodyCmd`]), which page asked ([`BodyPage`]), and the picture bytes.
use serde_json::Value;

/// The longest selection taken (characters): more is cut there.
pub const MAX_SEL: usize = 1_000_000;
/// The longest link or picture address kept.
pub const MAX_URL: usize = 4096;
/// The longest link text kept.
pub const MAX_LINK_TEXT: usize = 1000;
/// The longest inline picture (`data:` URL, characters).
pub const MAX_DATA_IMG: usize = 8 * 1024 * 1024;
/// The longest report read at all (bytes): the selection, the picture and some room.
pub const MAX_REPORT: usize = MAX_SEL * 4 + MAX_DATA_IMG + 64 * 1024;
/// The largest picture fetched or decoded (bytes).
pub const MAX_IMG_BYTES: usize = 20 * 1024 * 1024;

/// The page side: attached to each message document by the shell (`fix` calls `menuAttach`).
/// Reads go through prototype members saved before any message exists (as in the shell: a
/// message can name its elements to shadow members). `menuKey` (Shift+F10, from the app),
/// `ctxAt` and `selectText` (the automation channel) and `selectAll` are called by the app only.
pub const JS: &str = r#"(function(){
var B=window.__bb;if(!B)return;
var DP=Document.prototype,EP=Element.prototype,NP=Node.prototype,EvP=Event.prototype,MP=MouseEvent.prototype,SP=Selection.prototype,RP=Range.prototype;
function g(o,n){var d=Object.getOwnPropertyDescriptor(o,n);return d&&d.get}
var closest=EP.closest,gSel=DP.getSelection,selStr=SP.toString,rangeAt=SP.getRangeAt,gCount=g(SP,'rangeCount'),gColl=g(SP,'isCollapsed'),
selAll=SP.selectAllChildren,addRange=SP.addRange,remAll=SP.removeAllRanges,rBCR=RP.getBoundingClientRect,gCAC=g(RP,'commonAncestorContainer'),setStart=RP.setStart,setEnd=RP.setEnd,
mkRange=DP.createRange,eBCR=EP.getBoundingClientRect,gBody=g(DP,'body'),gActive=g(DP,'activeElement'),efp=DP.elementFromPoint,
mkWalk=DP.createTreeWalker,wNext=TreeWalker.prototype.nextNode,gData=g(CharacterData.prototype,'data'),
gType=g(NP,'nodeType'),gPar=g(NP,'parentElement'),gOwner=g(NP,'ownerDocument'),gTag=g(EP,'tagName'),
gAHref=g(HTMLAnchorElement.prototype,'href'),gArHref=g(HTMLAreaElement.prototype,'href'),
gISrc=g(HTMLImageElement.prototype,'currentSrc'),gINW=g(HTMLImageElement.prototype,'naturalWidth'),gIDone=g(HTMLImageElement.prototype,'complete'),
gText=g(HTMLElement.prototype,'innerText'),gTC=g(NP,'textContent'),gCD=g(HTMLIFrameElement.prototype,'contentDocument'),
gTrusted=g(EvP,'isTrusted'),gTarget=g(EvP,'target'),prevent=EvP.preventDefault,gX=g(MP,'clientX'),gY=g(MP,'clientY'),gBtn=g(MP,'button'),
addL=EventTarget.prototype.addEventListener,stringify=JSON.stringify,now=Date.now,
MAXSEL=1000000,MAXURL=4096,MAXTXT=1000,MAXIMG=8388608,lastR=0;
function post(m){try{window.ipc.postMessage(m)}catch(e){}}
function cut(s,n){s=typeof s==='string'?s:'';return s.length>n?s.slice(0,n):s}
function el(n){try{return !n?null:gType.call(n)===1?n:gPar.call(n)}catch(e){return null}}
// the frame on screen and its document (a report from another frame is not sent)
function doc(){var c=B.cur&&B.cur();if(!c)return null;try{return [c,gCD.call(c)]}catch(e){return null}}
function selText(d){try{var s=gSel.call(d);return !s||gColl.call(s)?'':selStr.call(s)}catch(e){return ''}}
// where a menu asked for from the keyboard opens: under the selection, else under the focused element
function anchor(d){try{var s=gSel.call(d);if(s&&!gColl.call(s)&&gCount.call(s)>0){var r=rBCR.call(rangeAt.call(s,0));return [r.left,r.bottom]}
var a=gActive.call(d);if(a&&a!==gBody.call(d)){var q=eBCR.call(a);return [q.left+4,q.bottom]}}catch(e){}return [16,16]}
function hit(d,t,x,y,k){var cd=doc();if(!cd||cd[1]!==d)return;
var o={s:cd[0]._s||0,x:x,y:y,k:k?1:0,sel:'',tr:0,href:'',lt:'',img:'',ok:0,q:0},e0=el(t),v=selText(d);
if(v.length>MAXSEL){v=v.slice(0,MAXSEL);o.tr=1}o.sel=v;
if(e0){try{var a=closest.call(e0,'a[href],area[href]');if(a){var h=gTag.call(a)==='AREA'?gArHref.call(a):gAHref.call(a);
if(typeof h==='string'&&h.length<=MAXURL)o.href=h;var lt='';try{lt=gText.call(a)}catch(e){lt=gTC.call(a)}o.lt=cut(lt,MAXTXT)}}catch(e){}
try{var im=closest.call(e0,'img');if(im){var src=gISrc.call(im);if(typeof src==='string'&&src.length<=MAXIMG)o.img=src;o.ok=gIDone.call(im)&&gINW.call(im)>0?1:0}}catch(e){}
try{o.q=closest.call(e0,'blockquote,details,.gmail_quote')?1:0}catch(e){}}
post('ctx:'+stringify(o))}
// a right button that just went down or up: the menu is the pointer's (else the keyboard's: the Menu key)
function md(e){try{if(gTrusted.call(e)&&gBtn.call(e)===2)lastR=now()}catch(x){}}
function cm(e){try{if(!gTrusted.call(e))return;prevent.call(e);var t=gTarget.call(e),d=gOwner.call(t)||t,kb=now()-lastR>1500,
p=kb?anchor(d):[gX.call(e),gY.call(e)];hit(d,t,p[0],p[1],kb)}catch(x){}}
B.menuAttach=function(d){try{addL.call(d,'mousedown',md,true);addL.call(d,'mouseup',md,true);addL.call(d,'contextmenu',cm,true)}catch(e){}};
// from the keyboard the target is the selection's (a link or quote it is in), else the focused element
B.menuKey=function(){var cd=doc();if(!cd)return;var d=cd[1];try{var a=gActive.call(d)||gBody.call(d),s=gSel.call(d);
if(s&&!gColl.call(s)&&gCount.call(s)>0)a=gCAC.call(rangeAt.call(s,0));var p=anchor(d);hit(d,a,p[0],p[1],true)}catch(e){}};
B.ctxAt=function(x,y){var cd=doc();if(!cd)return;try{var t=efp.call(cd[1],x,y);if(t)hit(cd[1],t,x,y,false)}catch(e){}};
B.selectAll=function(){var cd=doc();if(!cd)return;try{selAll.call(gSel.call(cd[1]),gBody.call(cd[1]))}catch(e){}};
B.selectText=function(s){var cd=doc();if(!cd)return false;var d=cd[1];try{var w=mkWalk.call(d,gBody.call(d),4),n;
while((n=wNext.call(w))){var i=gData.call(n).indexOf(s);if(i>=0){var r=mkRange.call(d);setStart.call(r,n,i);setEnd.call(r,n,i+s.length);
var sl=gSel.call(d);remAll.call(sl);addRange.call(sl,r);return true}}}catch(e){}return false};
})();"#;

/// Which page a report came from: the reader's page, or (the conversation view's per-message
/// pages, v29-thread) the card of message `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyPage {
    Reader,
    Card(String),
}

/// A web link or a mail link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// http or https.
    Web(String),
    /// `mailto:`, with the first address it writes to.
    Mail { url: String, address: String },
}

/// Where a picture's bytes are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImgSrc {
    /// Inline (`data:image/png;base64,...`, the reader's `cid:` pictures): its type and base64.
    Data { mime: String, b64: String },
    /// An http or https address (loaded only when the message's remote content is).
    Remote(String),
}

/// A picture under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Img {
    pub src: ImgSrc,
    /// The page has it (loaded with a size): a blocked remote picture has not.
    pub loaded: bool,
}

/// What was right-clicked, as validated from the page's report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    /// The page's show number (a report of a page no longer on screen is dropped).
    pub seq: u64,
    /// The point in the page (CSS px from its top left).
    pub x: f32,
    pub y: f32,
    /// Asked for from the keyboard (Shift+F10, the Menu key): at the selection, not the pointer.
    pub keyboard: bool,
    pub selection: String,
    /// The selection was cut at [`MAX_SEL`].
    pub cut: bool,
    pub link: Option<Link>,
    pub link_text: String,
    pub image: Option<Img>,
    /// In a quoted block (the history of a reply).
    pub quoted: bool,
}

impl Hit {
    /// A hit in the native text body (a plain-text message the reader draws itself).
    pub fn text(selection: &str, keyboard: bool) -> Hit {
        Hit { selection: take_chars(selection, MAX_SEL), cut: selection.chars().count() > MAX_SEL, keyboard, ..Hit::default() }
    }

    /// Whether anything is selected (not only white space).
    pub fn has_selection(&self) -> bool { !self.selection.trim().is_empty() }
}

fn take_chars(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) { Some((i, _)) => s[..i].to_string(), None => s.to_string() }
}

/// Text from the page with the control characters (but tabs and line breaks) taken out.
fn clean_text(s: &str, max: usize) -> String {
    take_chars(s, max).chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r')).collect()
}

fn ci_prefix<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    (s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)).then(|| &s[p.len()..])
}

/// A web link the menu may offer: http or https with a host, no white space or control
/// characters, at most [`MAX_URL`] long. Anything else (javascript:, data:, file:, ms-...) is None.
pub fn web_link(u: &str) -> Option<String> {
    let u = u.trim();
    if u.is_empty() || u.len() > MAX_URL || u.chars().any(|c| c.is_control() || c.is_whitespace()) { return None; }
    let rest = ci_prefix(u, "https://").or_else(|| ci_prefix(u, "http://"))?;
    if rest.is_empty() || rest.starts_with(['/', '?', '#', '@']) { return None; }
    Some(u.to_string())
}

/// A mail link: `mailto:` that `crate::mailto` reads, with a plausible first address.
pub fn mail_link(u: &str) -> Option<Link> {
    let u = u.trim();
    if u.len() > MAX_URL || u.chars().any(|c| c.is_control()) { return None; }
    ci_prefix(u, "mailto:")?;
    let m = crate::mailto::parse(u)?;
    let address = m.to.first()?.trim().to_string();
    let ok = address.len() <= 320 && address.contains('@') && !address.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\"'()[],;:\\".contains(c));
    ok.then(|| Link::Mail { url: u.to_string(), address })
}

/// The raster types a picture may be copied or saved as (no SVG: it can carry script), and the
/// file extension for each.
pub fn image_ext(mime: &str) -> Option<&'static str> {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        _ => None,
    }
}

/// A picture's address as the menu may use it: an inline raster `data:` picture in base64, or an
/// http/https address.
pub fn image_src(s: &str) -> Option<ImgSrc> {
    let s = s.trim();
    if let Some(rest) = ci_prefix(s, "data:") {
        if s.len() > MAX_DATA_IMG { return None; }
        let (meta, data) = rest.split_once(',')?;
        let meta = meta.to_ascii_lowercase();
        let mime = meta.strip_suffix(";base64")?;
        image_ext(mime)?;
        if data.is_empty() || !data.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')) { return None; }
        return Some(ImgSrc::Data { mime: mime.to_string(), b64: data.to_string() });
    }
    web_link(s).map(ImgSrc::Remote)
}

/// Reads the page's report (`ctx:` + JSON). None: not a report (too long, not an object, no show
/// number). Every value is checked: what fails its check is left out, never passed on.
pub fn parse(json: &str) -> Option<Hit> {
    if json.len() > MAX_REPORT { return None; }
    let v: Value = serde_json::from_str(json).ok()?;
    let o = v.as_object()?;
    let seq = o.get("s")?.as_u64()?;
    let num = |k: &str| o.get(k).and_then(Value::as_f64).filter(|f| f.is_finite()).unwrap_or(0.0).clamp(0.0, 100_000.0) as f32;
    let flag = |k: &str| o.get(k).is_some_and(|f| f.as_i64() == Some(1) || f.as_bool() == Some(true));
    let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("");
    let sel = text("sel");
    let href = text("href");
    let link = web_link(href).map(Link::Web).or_else(|| mail_link(href));
    let link_text = if link.is_some() { clean_text(text("lt"), MAX_LINK_TEXT).split_whitespace().collect::<Vec<_>>().join(" ") } else { String::new() };
    let image = image_src(text("img")).map(|src| Img { src, loaded: flag("ok") });
    Some(Hit {
        seq,
        x: num("x"),
        y: num("y"),
        keyboard: flag("k"),
        selection: clean_text(sel, MAX_SEL),
        cut: flag("tr") || sel.chars().count() > MAX_SEL,
        link,
        link_text,
        image,
        quoted: flag("q"),
    })
}

/// A short form for a label: white space collapsed, at most `n` characters, an ellipsis when cut.
pub fn short(s: &str, n: usize) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= n { t } else { format!("{}\u{2026}", t.chars().take(n.saturating_sub(1)).collect::<String>().trim_end()) }
}

/// The search for a selection: one quoted phrase (the search's own quoting), its quotes taken
/// out, at most 100 characters. None for an empty selection.
pub fn search_query(sel: &str) -> Option<String> {
    let t: String = sel.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| *c != '"').take(100).collect();
    let t = t.trim();
    (!t.is_empty()).then(|| format!("\"{t}\""))
}

/// What a row of the menu does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyCmd {
    Copy,
    ReplyQuote,
    Search,
    SelectAll,
    OpenLink,
    CopyLink,
    CopyLinkText,
    ComposeTo,
    CopyAddress,
    AddContact,
    CopyImage,
    SaveImage,
    CopyImageAddress,
    Reply,
    ReplyAll,
    Forward,
}

impl BodyCmd {
    /// After this the keyboard goes back to the body (it stays where the user was); the others
    /// lead somewhere else (the browser, the composer, the search, Contacts).
    pub fn stays(&self) -> bool {
        matches!(self, BodyCmd::Copy | BodyCmd::SelectAll | BodyCmd::CopyLink | BodyCmd::CopyLinkText | BodyCmd::CopyAddress
            | BodyCmd::CopyImage | BodyCmd::SaveImage | BodyCmd::CopyImageAddress)
    }
}

/// What the rows depend on beyond the hit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    /// The message's remote content loads (a remote picture's bytes may be fetched).
    pub remote_allowed: bool,
    /// There is a message to answer.
    pub can_answer: bool,
}

/// One row of the menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub cmd: BodyCmd,
    /// With its access key (`&`); text from the message is escaped (`&&`).
    pub label: String,
    pub icon: &'static str,
    pub hint: &'static str,
    pub sep: bool,
    pub enabled: bool,
}

fn row(cmd: BodyCmd, label: impl Into<String>, icon: &'static str, hint: &'static str) -> Entry {
    Entry { cmd, label: label.into(), icon, hint, sep: false, enabled: true }
}

/// Whether a picture's bytes can be had: inline always; a remote one only when the message's
/// remote content loads and the page has it (a blocked picture is never fetched).
pub fn image_ready(img: &Img, remote_allowed: bool) -> bool {
    match img.src { ImgSrc::Data { .. } => true, ImgSrc::Remote(_) => remote_allowed && img.loaded }
}

/// The menu for a hit: the link's rows, the picture's, the selection's; with none of them,
/// Select all and the answers (Bulwark has no print or source view in this app yet, so neither
/// is offered).
pub fn entries(hit: &Hit, ctx: Ctx) -> Vec<Entry> {
    use crate::ui::icons;
    use mdshared_ui::glyph;
    let esc = mdshared_ui::menu::escape_access;
    let mut groups: Vec<Vec<Entry>> = Vec::new();
    match &hit.link {
        Some(Link::Web(_)) => {
            let mut g = vec![row(BodyCmd::OpenLink, "&Open link", glyph::OPEN_WITH, ""), row(BodyCmd::CopyLink, "Copy link a&ddress", glyph::LINK, "")];
            if !hit.link_text.trim().is_empty() { g.push(row(BodyCmd::CopyLinkText, "Copy link te&xt", glyph::COPY, "")); }
            groups.push(g);
        }
        Some(Link::Mail { address, .. }) => groups.push(vec![
            row(BodyCmd::ComposeTo, format!("&Compose to {}", esc(&short(address, 40))), icons::EDIT, ""),
            row(BodyCmd::CopyAddress, "Copy a&ddress", glyph::COPY, ""),
            row(BodyCmd::AddContact, "Add to co&ntacts", icons::USER, ""),
        ]),
        None => {}
    }
    if let Some(img) = &hit.image {
        let ready = image_ready(img, ctx.remote_allowed);
        let mut g = vec![
            Entry { enabled: ready, ..row(BodyCmd::CopyImage, "Cop&y image", glyph::IMAGE, "") },
            Entry { enabled: ready, ..row(BodyCmd::SaveImage, "Sa&ve image as\u{2026}", glyph::SAVE_AS, "") },
        ];
        if matches!(img.src, ImgSrc::Remote(_)) { g.push(row(BodyCmd::CopyImageAddress, "Copy image addr&ess", glyph::LINK, "")); }
        groups.push(g);
    }
    if hit.has_selection() {
        let mut g = vec![row(BodyCmd::Copy, "&Copy", glyph::COPY, "Ctrl+C")];
        if ctx.can_answer { g.push(row(BodyCmd::ReplyQuote, "Reply &quoting selection", icons::REPLY, "")); }
        if search_query(&hit.selection).is_some() {
            g.push(row(BodyCmd::Search, format!("&Search mail for \u{201c}{}\u{201d}", esc(&short(&hit.selection, 24))), icons::SEARCH, ""));
        }
        g.push(row(BodyCmd::SelectAll, "Select a&ll", glyph::SELECT_ALL, "Ctrl+A"));
        groups.push(g);
    }
    if groups.is_empty() {
        let mut g = vec![row(BodyCmd::SelectAll, "Select a&ll", glyph::SELECT_ALL, "Ctrl+A")];
        if ctx.can_answer {
            g.push(Entry { sep: true, ..row(BodyCmd::Reply, "&Reply", icons::REPLY, "R") });
            g.push(row(BodyCmd::ReplyAll, "Reply &all", icons::REPLY_ALL, "Shift+R"));
            g.push(row(BodyCmd::Forward, "&Forward", icons::FWD, "F"));
        }
        groups.push(g);
    }
    let mut out = Vec::new();
    for (i, mut g) in groups.into_iter().enumerate() {
        if i > 0 { if let Some(first) = g.first_mut() { first.sep = true; } }
        out.append(&mut g);
    }
    // a selection over a link: the access keys of the two groups must not meet (Copy / Compose)
    if out.iter().filter(|e| e.label.contains("&C")).count() > 1 {
        for e in out.iter_mut().filter(|e| e.cmd == BodyCmd::Copy) { e.label = "C&opy".into(); }
    }
    out
}

/// A save name for a picture: the address's last part when it is a plain file name with the
/// right extension, else `image.EXT`.
pub fn image_name(src: &ImgSrc, ext: &str) -> String {
    if let ImgSrc::Remote(u) = src {
        let path = u.split(['?', '#']).next().unwrap_or("");
        let last = path.rsplit('/').next().unwrap_or("");
        let ok = !last.is_empty() && last.len() <= 80 && last.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && !last.starts_with('.') && last.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext) || (ext == "jpg" && e.eq_ignore_ascii_case("jpeg")));
        if ok { return last.to_string(); }
    }
    format!("image.{ext}")
}

/// An inline picture's bytes and extension.
pub fn data_bytes(mime: &str, b64: &str) -> Result<(Vec<u8>, &'static str), String> {
    use base64::Engine;
    let ext = image_ext(mime).ok_or("not a picture type the app saves")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_IMG_BYTES { return Err("the picture is too large".into()); }
    Ok((bytes, ext))
}

/// A remote picture's bytes (the message's remote content loads: the page already has it),
/// on a worker: http/https only, at most [`MAX_IMG_BYTES`], a raster type.
pub fn fetch_image(url: &str) -> Result<(Vec<u8>, &'static str), String> {
    use std::io::Read;
    let url = web_link(url).ok_or("not a web address")?;
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("mdmail")
        .build().map_err(|e| e.to_string())?;
    let resp = client.get(&url).send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() { return Err(format!("the server answered {}", resp.status())); }
    if !matches!(resp.url().scheme(), "http" | "https") { return Err("redirected off the web".into()); }
    if resp.content_length().is_some_and(|n| n as usize > MAX_IMG_BYTES) { return Err("the picture is too large".into()); }
    let mime = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_string();
    let mut bytes = Vec::new();
    resp.take(MAX_IMG_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_IMG_BYTES { return Err("the picture is too large".into()); }
    let ext = image_ext(&mime).or_else(|| sniff_ext(&bytes)).ok_or("not a picture")?;
    Ok((bytes, ext))
}

/// The raster type of some bytes by their signature.
pub fn sniff_ext(b: &[u8]) -> Option<&'static str> {
    match image::guess_format(b).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Bmp => Some("bmp"),
        _ => None,
    }
}

/// Decodes picture bytes to RGBA for the clipboard, within limits (a small file that claims a
/// huge size is refused before it is allocated).
pub fn decode_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(12_000);
    lim.max_image_height = Some(12_000);
    lim.max_alloc = Some(256 * 1024 * 1024);
    r.limits(lim);
    let img = r.decode().map_err(|e| e.to_string())?.to_rgba8();
    Ok((img.width(), img.height(), img.into_raw()))
}

/// Text to the clipboard (Unicode, any length).
pub fn copy_text(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).is_ok()
}

/// A picture to the clipboard.
pub fn copy_image(w: u32, h: u32, rgba: Vec<u8>) -> Result<(), String> {
    let mut c = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    c.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(rgba) }).map_err(|e| e.to_string())
}

/// The menu's state in the window.
#[derive(Default)]
pub struct BodyUi {
    /// The menu on screen is the body's, for this page and hit.
    pub open: Option<(BodyPage, Hit)>,
    /// The page had the keyboard when the menu opened: it gets it back when the menu goes.
    pub refocus: bool,
    /// The menu is the native text body's (a plain-text message the reader draws).
    pub native: bool,
    /// What the last command did (the automation probe).
    pub last: String,
    /// The last hit reported (the probe), and the rows it got.
    pub seen: Option<Hit>,
    pub rows: Vec<(String, bool)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep(extra: &str) -> String { format!("{{\"s\":3,\"x\":40,\"y\":50,\"k\":0,\"sel\":\"\",\"tr\":0,\"lt\":\"\",\"ok\":0,\"q\":0{extra}}}") }
    fn cmds(h: &Hit, ctx: Ctx) -> Vec<BodyCmd> { entries(h, ctx).into_iter().map(|e| e.cmd).collect() }
    const ALL: Ctx = Ctx { remote_allowed: false, can_answer: true };

    #[test]
    fn a_report_is_validated_value_by_value() {
        let h = parse(&rep(",\"href\":\"https://example.com/a?b=1\",\"lt\":\"Read  it\\nonline\"")).unwrap();
        assert_eq!(h.seq, 3);
        assert_eq!((h.x, h.y), (40.0, 50.0));
        assert_eq!(h.link, Some(Link::Web("https://example.com/a?b=1".into())));
        assert_eq!(h.link_text, "Read it online");
        // schemes outside the allowlist are no link at all
        for bad in ["javascript:alert(1)", "JAVASCRIPT:x", "data:text/html,hi", "file:///C:/x", "ms-settings:", "vbscript:x", "http://", "https:///x", "about:blank", "blob:https://x/1", " java\tscript:x"] {
            let h = parse(&rep(&format!(",\"href\":{}", serde_json::Value::from(bad)))).unwrap();
            assert_eq!(h.link, None, "{bad}");
            assert!(h.link_text.is_empty());
        }
        // white space or control characters inside an address: refused
        assert_eq!(web_link("https://exa mple.com"), None);
        assert_eq!(web_link("https://example.com/\u{0}x"), None);
        assert_eq!(web_link(&format!("https://example.com/{}", "a".repeat(MAX_URL))), None);
        // not a report
        for bad in ["", "[]", "{}", "{\"s\":-1}", "{\"s\":\"3\"}", "nonsense"] { assert!(parse(bad).is_none(), "{bad}"); }
        // numbers are clamped, never NaN or huge
        let h = parse("{\"s\":1,\"x\":-5,\"y\":1e300}").unwrap();
        assert_eq!((h.x, h.y), (0.0, 100_000.0));
    }

    #[test]
    fn mail_links_need_an_address() {
        let h = parse(&rep(",\"href\":\"mailto:editor@news.example.net?subject=Feedback\"")).unwrap();
        assert_eq!(h.link, Some(Link::Mail { url: "mailto:editor@news.example.net?subject=Feedback".into(), address: "editor@news.example.net".into() }));
        assert_eq!(mail_link("mailto:"), None);
        assert_eq!(mail_link("mailto:?subject=x"), None);
        assert_eq!(mail_link("mailto:not-an-address"), None);
        assert_eq!(mail_link("mailto:a<b>@x.y"), None);
    }

    #[test]
    fn pictures_are_raster_data_or_web_addresses() {
        assert_eq!(image_src("data:image/png;base64,iVBORw0KGgo="), Some(ImgSrc::Data { mime: "image/png".into(), b64: "iVBORw0KGgo=".into() }));
        assert_eq!(image_src("https://x.example/a.png"), Some(ImgSrc::Remote("https://x.example/a.png".into())));
        for bad in ["data:image/svg+xml;base64,PHN2Zz4=", "data:image/png,rawbytes", "data:text/html;base64,PGI+", "data:image/png;base64,<script>", "cid:x@y", "file:///C:/a.png", "javascript:1", "blob:https://x/1"] {
            assert_eq!(image_src(bad), None, "{bad}");
        }
        let big = format!("data:image/png;base64,{}", "A".repeat(MAX_DATA_IMG));
        assert_eq!(image_src(&big), None);
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/hero.png?w=1".into()), "png"), "hero.png");
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/..\\evil.png".into()), "png"), "image.png");
        assert_eq!(image_name(&ImgSrc::Remote("https://x.example/p/a.exe".into()), "png"), "image.png");
        assert_eq!(image_name(&ImgSrc::Data { mime: "image/jpeg".into(), b64: String::new() }, "jpg"), "image.jpg");
        assert!(data_bytes("image/svg+xml", "PHN2Zz4=").is_err());
    }

    #[test]
    fn the_selection_is_capped_and_cleaned() {
        let long = "é".repeat(MAX_SEL + 10);
        let h = parse(&rep(&format!(",\"sel\":{}", serde_json::Value::from(long.as_str())))).unwrap();
        assert_eq!(h.selection.chars().count(), MAX_SEL);
        assert!(h.cut);
        let h = parse(&rep(",\"sel\":\"a\\u0000b\\u001bc\\nd\"")).unwrap();
        assert_eq!(h.selection, "abc\nd");
        assert_eq!(search_query("  say \"hi\"\n there "), Some("\"say hi there\"".into()));
        assert_eq!(search_query(" \n "), None);
        assert_eq!(short("one two three four", 9), "one two\u{2026}");
        assert_eq!(short("a  b", 9), "a b");
    }

    #[test]
    fn the_menu_follows_what_was_clicked() {
        // nothing special: select all and the answers
        let none = parse(&rep("")).unwrap();
        assert_eq!(cmds(&none, ALL), [BodyCmd::SelectAll, BodyCmd::Reply, BodyCmd::ReplyAll, BodyCmd::Forward]);
        assert_eq!(cmds(&none, Ctx { can_answer: false, ..ALL }), [BodyCmd::SelectAll]);
        // a selection
        let sel = parse(&rep(",\"sel\":\"the lake house\"")).unwrap();
        let e = entries(&sel, ALL);
        assert_eq!(e.iter().map(|e| e.cmd.clone()).collect::<Vec<_>>(), [BodyCmd::Copy, BodyCmd::ReplyQuote, BodyCmd::Search, BodyCmd::SelectAll]);
        assert_eq!(e[2].label, "&Search mail for \u{201c}the lake house\u{201d}");
        // a web link, a mail link
        let web = parse(&rep(",\"href\":\"https://example.com\",\"lt\":\"Example\"")).unwrap();
        assert_eq!(cmds(&web, ALL), [BodyCmd::OpenLink, BodyCmd::CopyLink, BodyCmd::CopyLinkText]);
        let mail = parse(&rep(",\"href\":\"mailto:a@b.example\"")).unwrap();
        assert_eq!(cmds(&mail, ALL), [BodyCmd::ComposeTo, BodyCmd::CopyAddress, BodyCmd::AddContact]);
        // a picture: inline ones can be copied and saved; a blocked remote one cannot be had
        let inline = parse(&rep(",\"img\":\"data:image/png;base64,iVBORw0KGgo=\",\"ok\":1")).unwrap();
        assert_eq!(cmds(&inline, ALL), [BodyCmd::CopyImage, BodyCmd::SaveImage]);
        assert!(entries(&inline, ALL).iter().all(|e| e.enabled));
        let remote = parse(&rep(",\"img\":\"https://x.example/a.png\",\"ok\":0")).unwrap();
        let e = entries(&remote, ALL);
        assert_eq!(e.iter().map(|e| (e.cmd.clone(), e.enabled)).collect::<Vec<_>>(),
            [(BodyCmd::CopyImage, false), (BodyCmd::SaveImage, false), (BodyCmd::CopyImageAddress, true)]);
        // loaded but the message's remote content is off (it cannot be: still not fetched)
        let loaded = parse(&rep(",\"img\":\"https://x.example/a.png\",\"ok\":1")).unwrap();
        assert!(!entries(&loaded, ALL)[0].enabled);
        assert!(entries(&loaded, Ctx { remote_allowed: true, ..ALL })[0].enabled);
        // a linked picture with a selection: link, picture, selection, each group after a rule
        let all = parse(&rep(",\"href\":\"https://example.com\",\"img\":\"https://x.example/a.png\",\"sel\":\"word\"")).unwrap();
        let e = entries(&all, ALL);
        assert_eq!(e.iter().filter(|e| e.sep).map(|e| e.cmd.clone()).collect::<Vec<_>>(), [BodyCmd::CopyImage, BodyCmd::Copy]);
        // text from the message cannot make an access key
        let amp = parse(&rep(",\"sel\":\"R&D\"")).unwrap();
        assert!(entries(&amp, ALL)[2].label.contains("R&&D"));
    }

    #[test]
    fn only_the_copies_keep_the_keyboard_in_the_body() {
        assert!(BodyCmd::Copy.stays() && BodyCmd::SelectAll.stays() && BodyCmd::CopyLink.stays());
        assert!(!BodyCmd::OpenLink.stays() && !BodyCmd::ReplyQuote.stays() && !BodyCmd::Search.stays() && !BodyCmd::ComposeTo.stays());
    }

    /// Every saved prototype the script calls (`name.call(`) is defined in it (as the shell's own
    /// test): a missing one would be a ReferenceError its try/catch swallows.
    #[test]
    fn the_script_defines_every_prototype_it_calls() {
        let js = JS;
        let b = js.as_bytes();
        let mut missing = Vec::new();
        let mut i = 0;
        while let Some(p) = js[i..].find(".call(") {
            let end = i + p;
            let mut start = end;
            while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') { start -= 1; }
            let name = &js[start..end];
            let member = start > 0 && b[start - 1] == b'.';
            if !name.is_empty() && !member {
                let defined = [format!("var {name}="), format!(",{name}="), format!("\n{name}="), format!("\r\n{name}="), format!("function {name}(")].iter().any(|d| js.contains(d.as_str()));
                if !defined { missing.push(name.to_string()); }
            }
            i = end + 6;
        }
        assert!(missing.is_empty(), "{missing:?}");
        // only trusted events, reported through the shell's channel; nothing read off a message object directly
        assert!(js.contains("if(!gTrusted.call(e))return;prevent.call(e)"));
        for bad in ["d.body", "d.getSelection", "a.href", "im.src", "e.target", "eval(", "Function(", "innerHTML"] { assert!(!js.contains(bad), "{bad}"); }
    }
}
