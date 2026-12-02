//! Mail and file preview document construction, content sanitization and navigation policy.
use std::sync::atomic::{AtomicBool, Ordering};

/// A file's page colour (files_view::doc_page draws files on white).
pub const FILE_BG: &str = "#ffffff";

/// The shell's script: show(seq, html, bg, sandbox) loads a hidden frame and reports
/// `ready:seq` once it is laid out and its images have their sizes (or 350 ms after it was laid
/// out, whichever comes first, so nothing reflows once it shows); reveal(seq, fade) swaps it in
/// (with `fade`, a 120 ms fade over the old one, which goes once the new one is opaque) and drops
/// the old one; cancel(seq) drops a pending frame; dim(on) fades the frame on screen while the
/// next loads.
/// conv(on): the page is in a conversation (v29-thread): as tall as itself, it shows no vertical
/// scrollbar, passes the wheel on (`wheel:dy`) and is scrolled by at(y) to the part on screen.
///
/// A page under the dark conversion (dark_mail.rs) is ready once that pass ran.
///
/// Links: every link and form of a message is retargeted to a new window before it is shown.
/// A click must not load anything into the message frame: on Windows wry hooks only WebView2's
/// top-level `NavigationStarting` (frame loads go to `FrameNavigationStarting`, which wry does
/// not hook), so a plain link or `target=_self` would replace the message with the remote page;
/// on WebKitGTK and WKWebView wry's navigation handler does see frame navigations (it would hand
/// a web URL to the browser and cancel the load), but `target=_top/_parent` reaches the view's
/// own top-level navigation on every platform. New windows open in the browser or the composer.
const SHELL_JS: &str = r#"(function(){
var cur=null,nxt=null,kept=null,seq=0,arrows=false,going=[],conv=false,atY=0;
function post(m){try{window.ipc.postMessage(m)}catch(e){}}
// the view owns the OS keyboard focus once it was clicked: pass the app's shortcuts back to the native side
function kd(e){try{if(e.defaultPrevented||e.isComposing)return;var t=e.target,n=t&&t.tagName;
if(t&&(t.isContentEditable||n==='INPUT'||n==='TEXTAREA'||n==='SELECT'))return;
var k=e.key,c=e.ctrlKey||e.metaKey,a=e.altKey,fw=false;
if(e.repeat&&(k==='Delete'||k==='Enter'||k===' ')){e.preventDefault();return}
if(c&&!a){fw=['k','e','f','m'].indexOf(k.toLowerCase())>=0}
else if(!a){fw=k.length===1&&k!==' '||k==='Escape'||k==='Delete'||k==='F5'||k==='F9'||arrows&&(k==='ArrowLeft'||k==='ArrowRight')}
// in a conversation the page does not scroll itself: its scroll keys go to the reader, unless a
// scrolling area inside the message can still move that way
if(!fw&&conv&&!c&&!a&&SK.indexOf(k)>=0&&!inner(t,(k==='ArrowUp'||k==='PageUp'||k==='Home'||k===' '&&e.shiftKey)?-1:1))fw=true;
if(!fw)return;e.preventDefault();post('key:'+(c?'c':'')+(e.shiftKey?'s':'')+(a?'a':'')+(e.repeat?'r':'')+'|'+(k.length===1&&c?k.toLowerCase():k))}catch(x){}}
document.addEventListener('keydown',kd,true);
// in a conversation the reader scrolls: a vertical wheel over the page goes to it
var SK=['ArrowUp','ArrowDown','PageUp','PageDown','Home','End',' '];
// an element of the message that scrolls (overflow auto or scroll) and can still move by `dy`:
// the wheel or key is its own then (read through saved getters: a message can name its fields)
function inner(t,dy){try{for(var el=t;el&&gNT.call(el)===1;el=gPE.call(el)){var tn=gTN.call(el);if(tn==='HTML'||tn==='BODY')return false;
var oy=gCS(el).overflowY;if((oy==='auto'||oy==='scroll')&&gSH.call(el)>gCH.call(el)+1){var st=gST.call(el);if(dy<0?st>0:st+gCH.call(el)<gSH.call(el)-1)return true}}}catch(x){}return false}
function wh(e){try{if(!conv||Math.abs(e.deltaY)<=Math.abs(e.deltaX)||inner(e.target,e.deltaY))return;e.preventDefault();
var k=e.deltaMode===1?40:e.deltaMode===2?400:1;post('wheel:'+Math.round(e.deltaY*k))}catch(x){}}
document.addEventListener('wheel',wh,{passive:false,capture:true});
// A message can name its own elements (<img name="URL">, <form><input name="setAttribute">):
// named access beats the built-in members of `document` and of forms, so nothing here reads a
// member of a message's document or element directly. Everything goes through the prototypes
// (saved before any message exists), and the "handlers attached" mark lives in a WeakSet.
// (mailview::sanitize_mail_html also drops the names that could shadow, as a second layer.)
var DP=Document.prototype,EP=Element.prototype,ET=EventTarget.prototype;
function dget(n){return Object.getOwnPropertyDescriptor(DP,n).get}
var gURL=dget('URL'),gBody=dget('body'),gDE=dget('documentElement'),gView=dget('defaultView'),gReady=dget('readyState'),
qsa=DP.querySelectorAll,addL=ET.addEventListener,setAttr=EP.setAttribute,
gCls=Object.getOwnPropertyDescriptor(EP,'classList').get,cHas=DOMTokenList.prototype.contains,seen=new WeakSet(),
gImgDone=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'complete').get;
// the message's images have what they need to lay out (loaded, failed or blocked): the page will
// not reflow under the reader once it shows (a few hundred at most are looked at)
function imgsDone(d){try{var im=qsa.call(d,'img');for(var i=0;i<im.length&&i<300;i++){if(!gImgDone.call(im[i]))return false}return true}catch(e){return true}}
function fix(d,f){try{var a=qsa.call(d,'a,area,form');for(var i=0;i<a.length;i++){try{setAttr.call(a[i],'target','_blank')}catch(e){}}}catch(e){}
try{if(!seen.has(d)){seen.add(d);var t=0,p=function(){if(t)return;t=1;requestAnimationFrame(function(){t=0;post('dirty')})};
addL.call(d,'keydown',kd,true);addL.call(d,'wheel',wh,{passive:false,capture:true});addL.call(d,'scroll',p,true);addL.call(d,'load',p,true);addL.call(d,'selectionchange',p);addL.call(gView.call(d),'resize',p);
// the body's own right-click menu (ui/body_menu.rs JS)
 var at=window.__bb&&window.__bb.menuAttach;if(at)at(d);
 readerTools(d,f)}}catch(e){}}
 function readerTools(d,f){
 // Mail cannot run its own script. Only these app-created buttons can post clipboard text.
 var style=mkEl.call(d,'style');
 style.textContent='::highlight(mdmail-search){background:#f3cb82;color:#20160d}';
 addC.call(gDE.call(d),style);
 var terms=f._terms;
 if(terms.length)try{
 var esc=function(s){return s.replace(/[.*+?^${}()|[\]\\]/g,'\\$&')};
 var re=new RegExp(terms.slice().sort(function(a,b){return b.length-a.length}).map(esc).join('|'),'giu');
 var w=gView.call(d),walker=DP.createTreeWalker.call(d,gBody.call(d),NodeFilter.SHOW_TEXT),r=new w.Highlight(),n,count=0;
 while(r.size<1000&&count++<5000&&(n=walker.nextNode())){
 var parent=gPE.call(n),tag=gTN.call(parent);
 if(tag==='STYLE'||tag==='SCRIPT'||tag==='TEXTAREA'||tag==='TITLE')continue;
 re.lastIndex=0;
 var piece=n.nodeValue,m;
 while(r.size<1000&&(m=re.exec(piece))){var range=DP.createRange.call(d);range.setStart(n,m.index);range.setEnd(n,re.lastIndex);r.add(range)}
 }
 w.CSS.highlights.set('mdmail-search',r);
 }catch(e){}
 var blocks=qsa.call(d,'pre');
 for(var i=0;i<blocks.length&&i<80;i++){
 var pre=blocks[i],code=EP.querySelector.call(pre,'code');if(!code)continue;
 var button=mkEl.call(d,'button');button.type='button';button.textContent='Copy code';
 button.style.cssText='float:right;position:sticky;right:0;top:0;font:12px system-ui;cursor:pointer;padding:4px 8px;margin:0 0 4px 8px';
 (function(b,c){addL.call(b,'click',function(e){
 e.preventDefault();e.stopPropagation();if(!e.isTrusted||cur!==f)return;
 var text=c.textContent;if(text&&text.length<=131072)post('code:'+JSON.stringify([f._s,text]));
 })})(button,code);
 Node.prototype.insertBefore.call(pre,button,pre.firstChild);
 }
 }
function laidOut(d){try{return gURL.call(d)==='about:srcdoc'&&gReady.call(d)!=='loading'&&!!gBody.call(d)&&!cHas.call(gCls.call(gDE.call(d)),'mdmail-dark-pending')}catch(e){return false}}
// the page's height, for the reader to size the body's slot to (webview.rs page_height): the
// bottom of a 1px sentinel put after everything in the body (cleared past floats; the last block's bottom
// margin stays above it instead of collapsing through the body), plus the body's own bottom edge
// and anything positioned that reaches lower. Everything is read through the saved prototypes and
// the shell's own getComputedStyle. Posted once before `revealed`, then whenever the body changes
// size or its view does (and once more half a second after the last change); a height that comes back within 400 ms (a scrollbar that comes and
// goes, or a cycle of them) settles on the largest of them.
var gCS=window.getComputedStyle,mkEl=DP.createElement,addC=Node.prototype.appendChild,gBCR=EP.getBoundingClientRect,
gST=Object.getOwnPropertyDescriptor(EP,'scrollTop').get,sST=Object.getOwnPropertyDescriptor(EP,'scrollTop').set,
gSW=Object.getOwnPropertyDescriptor(EP,'scrollWidth').get,gCW=Object.getOwnPropertyDescriptor(EP,'clientWidth').get,
gCH=Object.getOwnPropertyDescriptor(EP,'clientHeight').get,gSH=Object.getOwnPropertyDescriptor(EP,'scrollHeight').get,
gPE=Object.getOwnPropertyDescriptor(Node.prototype,'parentElement').get,gNT=Object.getOwnPropertyDescriptor(Node.prototype,'nodeType').get,
gTN=Object.getOwnPropertyDescriptor(EP,'tagName').get;
function height(f,asked,content){try{var d=f.contentDocument,b=gBody.call(d),top=gST.call(gDE.call(d))||0;
if(!f._sent){var x=mkEl.call(d,'div');x.style.cssText='clear:both;display:block;height:1px;margin:0;padding:0;border:0;visibility:hidden';addC.call(b,x);f._sent=x}
var cs=gCS(b),h=gBCR.call(f._sent).bottom+top+(parseFloat(cs.paddingBottom)||0)+(parseFloat(cs.borderBottomWidth)||0)+(parseFloat(cs.marginBottom)||0);
var pos=qsa.call(d,'body *');for(var i=0;i<pos.length&&i<4000;i++){var p=gCS(pos[i]).position;if(p==='absolute'||p==='fixed'){var r=gBCR.call(pos[i]);if(r.height>0)h=Math.max(h,r.bottom+top)}}
// a page wider than its view also carries the horizontal scrollbar under it
var de=gDE.call(d);if(gSW.call(de)>gCW.call(de)+1)h+=Math.max(0,gCH.call(f)-gCH.call(de));
// and whatever still overflows the view it has now is room it needs, over the height asked for
// (the slot is placed on whole device pixels and can come out a pixel short of it)
var over=content?0:gSH.call(de)-gCH.call(de);if(over>0)h=Math.max(h,Math.max(asked,gCH.call(f))+over);
return Math.ceil(h)}catch(e){return 0}}
// wider than the view (a fixed-width newsletter): the reader gives it its full width
function wide(f){try{var e=gDE.call(f.contentDocument);return gSW.call(e)>gCW.call(e)+1?1:0}catch(e){return 0}}
function watch(f,s){var last=-1,hist=[],timer=0,bad={};
// half a second after the last change the page is measured once more by its content alone: a
// smaller height the clamp kept out is taken then, unless that same height already overflowed
function settle(){timer=0;if(seq!==s||cur!==f)return;var h=height(f,0,true);if(h>0&&h<last&&!bad[h]){var was=last;last=h;
hist=[{h:h,t:Date.now(),from:was}];post('resize:'+s+':'+h+':'+wide(f))}}
function m(first){if(seq!==s||cur!==f)return;var h=height(f,last,conv),now=Date.now(),rep=false,top=h;for(var i=0;i<hist.length;i++){if(now-hist[i].t<400){if(hist[i].h===h&&hist[i].h!==last)rep=true;top=Math.max(top,hist[i].h)}}if(rep)h=top;if(timer)clearTimeout(timer);timer=setTimeout(settle,500);if(h===last)return;
// a settled height that grew again overflowed: not tried again
if(hist.length===1&&hist[0].from&&h>last)bad[last]=1;
hist.push({h:h,t:now});if(hist.length>4)hist.shift();last=h;post((first?'height:':'resize:')+s+':'+h+':'+wide(f))}
m(true);try{new ResizeObserver(function(){m(false)}).observe(gBody.call(f.contentDocument))}catch(e){}
// the view itself resized (the slot took the new height or width): what overflows it now counts
// (in a conversation the view is cut to what shows, every scroll: that is no new height)
try{addL.call(gView.call(f.contentDocument),'resize',function(){if(!conv)requestAnimationFrame(function(){m(false)})})}catch(e){}}
// a conversation's page has no vertical scrollbar of its own (the reader scrolls it) and stands where at() put it
function ov(f){try{var e=gDE.call(f.contentDocument);if(conv){e.style.setProperty('overflow-y','hidden','important');f.contentWindow.scrollTo(0,atY)}else e.style.removeProperty('overflow-y')}catch(x){}}
window.__bb={
 show:function(s,html,bg,sb,terms){seq=s;if(nxt){nxt.remove();nxt=null}
var f=document.createElement('iframe');if(sb!==null)f.setAttribute('sandbox',sb);f.setAttribute('title','Message');
f.style.cssText='position:absolute;left:0;top:0;width:100%;height:100%;border:0;margin:0;visibility:hidden;background:'+bg;
 f._bg=bg;f._s=s;f._terms=terms||[];nxt=f;var done=false,t0=0;
function ready(){if(done||seq!==s)return;done=true;post('ready:'+s)}
 addL.call(f,'load',function(){try{fix(f.contentDocument,f)}catch(e){}ready()});f.srcdoc=html;document.body.appendChild(f);
(function poll(){if(done||seq!==s)return;var d=null;try{d=f.contentDocument}catch(e){}
 if(d&&laidOut(d)){fix(d,f);if(!t0)t0=Date.now();if(imgsDone(d)||Date.now()-t0>350){requestAnimationFrame(ready);return}}
requestAnimationFrame(poll)})();},
reveal:function(s,fade){if(s!==seq||!nxt)return;var f=nxt;nxt=null;document.documentElement.style.background=f._bg;
if(f._keep&&cur){try{sST.call(gDE.call(f.contentDocument),gST.call(gDE.call(cur.contentDocument)))}catch(e){}}
var old=cur;cur=f;ov(f);
if(fade){f.style.opacity='0';f.style.transition='opacity 120ms cubic-bezier(0,0,0,1)';f.style.visibility='visible';
var mine=old?[old]:[];if(old)going.push(old);requestAnimationFrame(function(){requestAnimationFrame(function(){f.style.opacity='1'})});
// each reveal removes only the frame it faded over: a quicker next reveal still has its own
// (now fading) frame underneath until its own fade is done, so nothing flashes
setTimeout(function(){for(var i=0;i<mine.length;i++){var g=mine[i],k=going.indexOf(g);if(k>=0)going.splice(k,1);if(g!==cur&&g!==nxt)g.remove()}},180)}
else{f.style.visibility='visible';if(old)old.remove()}
watch(f,s);requestAnimationFrame(function(){post('revealed:'+s)})},
conv:function(on){conv=!!on;if(!conv)atY=0;if(cur)ov(cur)},
at:function(y){atY=y;if(!cur||!conv)return;try{cur.contentWindow.scrollTo(0,y)}catch(e){}},
keep:function(){if(nxt)nxt._keep=1},
// the frame on screen (its show number is `_s`): the body menu's script reads it
cur:function(){return cur},
cancel:function(s){seq=s;if(nxt){nxt.remove();nxt=null}},
dim:function(on){if(cur)cur.style.opacity=on?'0.4':''},
// the Files preview: Left / Right go back to the app (previous / next file), scroll keys sent from it
arrows:function(on){arrows=!!on},
scroll:function(k){if(!cur)return;try{var w=cur.contentWindow,h=Math.max(40,w.innerHeight-40);
if(k==='Home')w.scrollTo(0,0);else if(k==='End')w.scrollTo(0,1e9);else w.scrollBy(0,k==='Up'?-40:k==='Down'?40:k==='PageUp'?-h:h)}catch(e){}},
blank:function(bg){seq++;if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];document.documentElement.style.background=bg},
clear:function(bg){if(kept){kept.remove();kept=null}this.blank(bg)},
// the Files preview takes the view: the reader's page is kept aside, hidden (its scroll
// position too), and put back when the preview closes
park:function(){if(nxt){nxt.remove();nxt=null}if(kept){kept.remove();kept=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];if(cur){cur.style.visibility='hidden';kept=cur;cur=null}},
unpark:function(s,bg){seq=s;if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}
if(kept){cur=kept;kept=null;cur.style.visibility='visible';bg=cur._bg}document.documentElement.style.background=bg;
requestAnimationFrame(function(){post('revealed:'+s)})}
};post('shell')})();"#;

/// The light page colour (tokens.css --page, light): under a mail shown light.
pub const LIGHT_PAGE: &str = "#fbfbfb";

thread_local! { static LIGHT_PAGE_NOW: std::cell::RefCell<String> = std::cell::RefCell::new(LIGHT_PAGE.into()); }

thread_local! { static CONV_BG: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) }; }

/// In a conversation (v29-thread) a message's page sits in a card: a page that takes the reader's
/// colour takes the card's fill instead (`Some`), so no darker box shows inside the card. True
/// when it changed.
pub fn set_conv_bg(hex: Option<String>) -> bool { CONV_BG.with(|c| { let ch = *c.borrow() != hex; if ch { *c.borrow_mut() = hex; } ch }) }

fn conv_bg() -> Option<String> { CONV_BG.with(|c| c.borrow().clone()) }

/// The page colour of the light theme in use (Light, Warm and Cool differ); true when it changed.
pub fn set_light_page(hex: &str) -> bool { LIGHT_PAGE_NOW.with(|p| { let ch = *p.borrow() != hex; if ch { *p.borrow_mut() = hex.to_string(); } ch }) }

/// The light page colour now: under a mail shown light.
pub fn light_page() -> String {
    // (a light mail in the dark app keeps the light page: the card's fill is dark then)
    if !crate::DARK.with(|d| d.get()) { if let Some(c) = conv_bg() { return c; } }
    LIGHT_PAGE_NOW.with(|p| p.borrow().clone())
}

/// The reader's background in the current theme: the page colour (`pal.page`, tokens.css --page),
/// so a mail's body sits on the same colour as the reader's header around it.
pub fn reader_bg() -> String {
    if crate::DARK.with(|d| d.get()) { conv_bg().unwrap_or_else(|| "#202020".into()) } else { light_page() }
}

/// Chromium (WebView2) resolves the host names of a page's links ahead of a click unless the page
/// turns it off; the shell and every message or file page do (main.rs csp_with).
pub const NO_DNS_PREFETCH: &str = "<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">";

pub fn shell_html() -> String {
    // the shell's own policy is the most a message may get; each message frame narrows it with
    // its own (images blocked unless allowed, only our accessibility script by its hash)
    let bg = reader_bg();
    format!(
        "<!doctype html><html style=\"background:{bg}\"><head><meta charset=utf-8>{NO_DNS_PREFETCH}\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' *; font-src * data:; img-src * data:; script-src 'unsafe-inline'; base-uri 'none'; frame-src 'self' about:; object-src 'none'; form-action 'none'\">\
<style>html,body{{margin:0;padding:0;height:100%;overflow:hidden}}</style></head><body><script>{SHELL_JS}</script><script>{}</script></body></html>",
        crate::ui::body_menu::JS
    )
}

/// The frame's sandbox: same origin (so the shell can tell when it is laid out), popups for
/// links (they open in the browser); scripts only for our own script. No modals: nothing in a
/// message may open a dialog (alert, confirm, print).
///
/// Decision (P0, C# D-071 asks for no `allow-scripts` ever): kept as is. A frame gets
/// `allow-scripts` only when our dark-mode or accessibility script runs in it, and then the
/// frame's CSP admits exactly that script by its sha256 (`script-src 'sha256-..'`), so a
/// message's own scripts, inline handlers and `javascript:` links still do not run. The C#
/// alternative (the shell runs the effect against the frame's document) was not taken because
/// it cannot be done safely without a real window to check it in:
///   * the shell's CSP forbids eval, so the script would have to be sent as a function literal
///     in `evaluate_script` and called with the frame's document, and the accessibility script
///     (src/a11y.rs `mail_script`, which this change may not touch) calls the bare global
///     `addEventListener('DOMContentLoaded', ..)`, so it needs a shim;
///   * the timing changes (a frame's own script runs at DOMContentLoaded after its blocking
///     stylesheets; the shell would poll), which can flash light mail or compute colours before
///     remote CSS applied, and the dark pass is the one thing that must not misfire;
///   * it moves message-DOM walking into the shell's privileged realm (it holds `window.ipc`).
/// What makes the current setup safe: the CSP hash (mail cannot add a script, and a mail
/// `<meta http-equiv=CSP>` can only narrow it), `sanitize_mail_html` (no `<base>`, no meta
/// refresh, no shadowing names, so even our script's `document.X` reads are the real ones),
/// and `base-uri 'none'`. Revisit when the shell-side variant can be tried in a live window.
fn sandbox(script: bool) -> &'static str {
    if script {
        "allow-same-origin allow-popups allow-popups-to-escape-sandbox allow-scripts"
    } else {
        "allow-same-origin allow-popups allow-popups-to-escape-sandbox"
    }
}

/// The open message was reported as phishing: no link in it leads anywhere (set when it renders).
static LINKS_OFF: AtomicBool = AtomicBool::new(false);

/// Tests that read the switch take this (it is process-wide).
#[cfg(test)]
pub static LINKS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A message reported as phishing is about to render (or not): its links are off from now on.
pub fn set_links_off(on: bool) { LINKS_OFF.store(on, Ordering::Relaxed); }

/// Whether the message on screen has its links turned off.
pub fn links_off() -> bool { LINKS_OFF.load(Ordering::Relaxed) }

#[derive(Debug, PartialEq)]
pub(crate) enum Nav { Allow, Browser, Cancel }

/// What to do with a top-level navigation of the mail view.
pub(crate) fn nav_decision(url: &str, locked: bool) -> Nav {
    let u = url.trim();
    let l = u.to_ascii_lowercase();
    // web links go to the browser (and the view stays), mailto: and files never load here
    if l.starts_with("http://") || l.starts_with("https://") { return Nav::Browser; }
    if crate::mailto::parse(u).is_some() || l.starts_with("file:") { return Nav::Cancel; }
    if !locked { return if l.starts_with("http") { Nav::Browser } else { Nav::Allow }; }
    // the message frames (srcdoc) and blank frames; the shell's own data: page loaded before
    // the lock, so after it nothing else may load here
    if l == "about:srcdoc" || l == "about:blank" { Nav::Allow } else { Nav::Cancel }
}

fn file_sandbox() -> &'static str { sandbox(false) }

/// A message frame's sandbox (the reader's WebView, src/ui/webview.rs).
pub(crate) fn mail_sandbox(script: bool) -> &'static str { sandbox(script) }

/// A key the email view caught and posts (`flags|key`), to replay in the native window so the
/// app's shortcuts work with the view focused: the modifiers (c, s, a) and the key. Anything
/// else the page sends is dropped (None).
pub fn parse_key(spec: &str) -> Option<(Vec<crate::ui_types::input::Modifier>, crate::ui_types::input::Key)> {
    use crate::ui_types::input::{Key, Modifier};
    let (flags, key) = spec.split_once('|')?;
    let key = match key {
        "Escape" => Key::Escape,
        "Delete" => Key::Delete,
        "F5" => Key::F5,
        "F9" => Key::F9,
        // only sent while the Files preview shows a file (previous / next file)
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        k if k.chars().count() == 1 => Key::Text(k.to_string()),
        _ => return None,
    };
    let mut mods = vec![];
    if flags.contains('c') { mods.push(Modifier::Control); }
    if flags.contains('s') { mods.push(Modifier::Shift); }
    if flags.contains('a') { mods.push(Modifier::Alt); }
    Some((mods, key))
}

// ---- message HTML sanitising (the parts the frame's CSP and sandbox cannot do) ----

/// Tags `document` exposes by name (HTML "named access on Document"): a message with
/// `<img name="URL">` makes `document.URL` that element, `name="body"` makes `document.body`
/// it, `name="querySelectorAll"` replaces the method, and so on, for every member of
/// Document.prototype / Node / EventTarget (the shell and the dark script use URL, body,
/// documentElement, defaultView, readyState, head, createElement, querySelectorAll,
/// addEventListener, getComputedStyle). Rather than chase a list of names (a value can be
/// written with character references), `name` goes from all of these, and `id` from the ones
/// that are exposed by id as well (`object`). An `img` is exposed by id only together with a
/// name, which is gone, so ordinary `id`s on images (CSS hooks in newsletters) survive.
/// `image` is here too: the HTML parser rewrites that tag to `img`, so the literal `<image>`
/// must lose its `name` as well. A `<form>` does not appear here: its start tag is removed.
const NAMED_ACCESS_TAGS: &[&str] = &["img", "image", "embed", "object", "iframe", "applet", "frame"];
const NAMED_ACCESS_ID_TAGS: &[&str] = &["object", "applet"];

fn is_html_ws(b: u8) -> bool { matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c) }

/// Remove from a message's HTML what would let it escape its frame's rules:
///  * `<base>` (it would move every relative URL; the frame's CSP also says `base-uri 'none'`),
///  * `<meta http-equiv=..>` of any kind (`refresh` redirects the frame; `set-cookie` and the
///    rest have no business in a message),
///  * `<form>` start tags: a form's controls are exposed on the form by name, so
///    `<form><input name=closest>` makes `form.closest` (and `name=style` makes `form.style`)
///    that control, which breaks the `el.closest('svg')` / `el.style` walks of the dark and
///    accessibility scripts. Without the form its controls are associated with nothing and
///    cannot shadow; the controls themselves stay, as does the inert `</form>`,
///  * `name` (and `id`) attributes that shadow `document` members (see `NAMED_ACCESS_TAGS`).
/// Every `<letter` in the text is looked at as a possible tag start, wherever it sits (inside a
/// comment, a quoted value, a textarea): over-removing from inert text is harmless, but a
/// scanner that disagreed with the browser about where a tag starts could be fooled. The
/// removals repeat until nothing changes, so deleting one tag cannot join the pieces around
/// it into a new one (`<me<base>ta http-equiv=refresh>`). Input made to cost too much
/// to scan is not rendered as HTML at all.
#[cfg(test)]
pub fn sanitize_mail_html(html: &str) -> String { sanitize_mail_html_opts(html, false) }

/// `sanitize_mail_html`, and with `links_off` (a message reported as phishing, `$phishing`) every
/// `<a>` and `<area>` also loses its address (`href`, `xlink:href`, and with them `target`,
/// `rel`, `ping`, `download`), so it cannot be clicked, opened in a new window or reached with
/// Tab; the page's style draws it as plain text that says it is off (Bulwark lib/phishing-links.ts).
pub fn sanitize_mail_html_opts(html: &str, links_off: bool) -> String {
    let mut cur = std::borrow::Cow::Borrowed(html);
    // each change makes the text shorter, so this ends; the cap only bounds the work
    for _ in 0..64 {
        match sanitize_pass(&cur, links_off) {
            Ok(None) => return cur.into_owned(),
            Ok(Some(next)) => cur = std::borrow::Cow::Owned(next),
            Err(()) => return format!("<pre>{}</pre>", crate::esc(html)),
        }
    }
    format!("<pre>{}</pre>", crate::esc(html))
}

/// One pass: `Ok(None)` when nothing needs removing, `Err` when the work budget ran out.
const LINK_OFF_ATTRS: &str = "title=\"Link disabled: this message was reported as phishing\" aria-disabled=\"true\" ";

/// A `rel=...` attribute (as written) says exactly "stylesheet": quotes, case and surrounding
/// spaces aside, nothing else (a character reference or another token makes it something else).
fn link_rel_is_stylesheet(attr: &str) -> bool {
    let Some((_, v)) = attr.split_once('=') else { return false };
    let v = v.trim_matches(|c: char| c.is_ascii() && is_html_ws(c as u8));
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
        .unwrap_or(v);
    v.trim_matches(|c: char| c.is_ascii() && is_html_ws(c as u8)).eq_ignore_ascii_case("stylesheet")
}

fn sanitize_pass(s: &str, links_off: bool) -> Result<Option<String>, ()> {
    let b = s.as_bytes();
    let mut budget: usize = b.len().saturating_mul(24).saturating_add(1 << 20);
    let mut dels: Vec<(usize, usize)> = Vec::new();
    // text that takes the place of the attribute deleted at that start (a turned-off link says so)
    let mut rep: std::collections::HashMap<usize, &'static str> = std::collections::HashMap::new();
    let mut i = 0;
    while i < b.len() {
        let Some(off) = b[i..].iter().position(|&c| c == b'<') else { break };
        i += off;
        if !b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) { i += 1; continue; }
        // tag name
        let mut j = i + 1;
        while j < b.len() && !is_html_ws(b[j]) && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = s[i + 1..j].to_ascii_lowercase();
        // attributes: (lowercase name, start, end including its value)
        let mut attrs: Vec<(String, usize, usize)> = Vec::new();
        let mut p = j;
        let end = loop {
            while p < b.len() && (is_html_ws(b[p]) || b[p] == b'/') { p += 1; }
            if p >= b.len() { break b.len(); }
            if b[p] == b'>' { break p + 1; }
            let start = p;
            p += 1; // a leading '=' belongs to the name
            while p < b.len() && !is_html_ws(b[p]) && b[p] != b'/' && b[p] != b'>' && b[p] != b'=' { p += 1; }
            let aname = s.get(start..p).unwrap_or("").to_ascii_lowercase();
            let mut q = p;
            while q < b.len() && is_html_ws(b[q]) { q += 1; }
            if q < b.len() && b[q] == b'=' {
                q += 1;
                while q < b.len() && is_html_ws(b[q]) { q += 1; }
                if q < b.len() && (b[q] == b'"' || b[q] == b'\'') {
                    let quote = b[q];
                    q += 1;
                    while q < b.len() && b[q] != quote { q += 1; }
                    if q < b.len() { q += 1; }
                } else {
                    while q < b.len() && !is_html_ws(b[q]) && b[q] != b'>' { q += 1; }
                }
                p = q;
            }
            attrs.push((aname, start, p));
        };
        budget = budget.checked_sub(end - i).ok_or(())?;
        let has = |n: &str| attrs.iter().any(|a| a.0 == n);
        // a form's controls shadow its members by name (`form.closest`, `form.style`); both of
        // our in-frame scripts call those on every element. With the form gone its controls are
        // associated with nothing, so their names cannot shadow.
        // a <link> other than a stylesheet only warms up connections to the sender's hosts
        // (dns-prefetch, preconnect, prefetch, preload, prerender, modulepreload): DNS and TCP
        // reach the network even where the CSP blocks the fetch, so it goes. A stylesheet stays
        // (the CSP decides whether a remote one loads).
        let link_kept = || attrs.iter().find(|a| a.0 == "rel").is_some_and(|a| link_rel_is_stylesheet(&s[a.1..a.2]));
        // declarative shadow DOM (`<template shadowrootmode>`) would give a message a shadow tree whose
        // links the reader's own script never retargets: the template tag goes (its content becomes
        // ordinary content) and so does any shadowroot attribute
        for (n, a, e) in &attrs { if n.starts_with("shadowroot") { dels.push((*a, *e)); } }
        if name == "template" || name == "base" || name == "form" || (name == "meta" && has("http-equiv")) || (name == "link" && !link_kept()) {
            dels.push((i, end));
        } else if links_off && (name == "a" || name == "area") {
            let dead = |n: &str| matches!(n, "href" | "xlink:href" | "target" | "rel" | "ping" | "download" | "tabindex");
            let first = attrs.iter().find(|a| dead(&a.0)).map(|a| a.1);
            for (n, a, e) in &attrs {
                // an earlier title would win over ours: it goes too
                if dead(n) || (first.is_some() && matches!(n.as_str(), "title" | "aria-disabled")) { dels.push((*a, *e)); }
            }
            // Bulwark phishing-links.ts: the link stays as text, says it is off and is marked disabled
            if let Some(a) = first { rep.insert(a, LINK_OFF_ATTRS); }
        } else if NAMED_ACCESS_TAGS.contains(&name.as_str()) {
            let id_too = NAMED_ACCESS_ID_TAGS.contains(&name.as_str());
            for (n, a, e) in &attrs {
                if n == "name" || (id_too && n == "id") { dels.push((*a, *e)); }
            }
        }
        // the next candidate may sit inside this tag's quoted values
        i += 1;
    }
    if dels.is_empty() { return Ok(None); }
    dels.sort_unstable();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (a0, e) in dels {
        if e <= at { continue; }
        let a = a0.max(at);
        if !s.is_char_boundary(a) || !s.is_char_boundary(e) { continue; }
        out.push_str(&s[at..a]);
        if let Some(r) = rep.get(&a0) { out.push_str(r); }
        at = e;
    }
    out.push_str(&s[at..]);
    Ok(if out.len() == s.len() { None } else { Some(out) })
}

#[cfg(test)]
mod tests {
    use super::{nav_decision, parse_key, sanitize_mail_html as san, Nav};

    /// Every saved prototype the shell calls (`name.call(`) is defined in it: a missing one is a
    /// ReferenceError its try/catch would swallow, and the feature behind it silently never runs.
    /// In a conversation the page passes the wheel and its scroll keys to the reader, except
    /// where a scrolling area inside the message can still move (`inner`).
    #[test]
    fn a_conversation_page_leaves_inner_scrolling_areas_alone() {
        let js = super::SHELL_JS;
        assert!(js.contains("Math.abs(e.deltaX)||inner(e.target,e.deltaY))return;e.preventDefault()"));
        assert!(js.contains("SK.indexOf(k)>=0&&!inner(t,"));
        for g in ["gPE=", "gNT=", "gTN="] { assert!(js.contains(g), "{g}"); }
    }

    #[test]
    fn the_shell_defines_every_prototype_it_calls() {
        let js = super::SHELL_JS;
        let b = js.as_bytes();
        let mut missing = Vec::new();
        let mut i = 0;
        while let Some(p) = js[i..].find(".call(") {
            let end = i + p;
            let mut start = end;
            while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') { start -= 1; }
            let name = &js[start..end];
            // a member (`x.y.call`) is not a saved name
            let member = start > 0 && b[start - 1] == b'.';
            if !name.is_empty() && !member {
                let defined = [format!("var {name}="), format!(",{name}="), format!("\n{name}="), format!("function {name}(")].iter().any(|d| js.contains(d.as_str()));
                if !defined { missing.push(name.to_string()); }
            }
            i = end + 6;
        }
        missing.dedup();
        assert!(missing.is_empty(), "the shell calls undefined names: {missing:?}");
    }
    use crate::ui_types::input::{Key, Modifier};

    #[test]
    fn left_and_right_come_back_from_a_file() {
        assert_eq!(parse_key("|ArrowLeft"), Some((vec![], Key::LeftArrow)));
        assert_eq!(parse_key("|ArrowRight"), Some((vec![], Key::RightArrow)));
        assert_eq!(parse_key("|ArrowUp"), None);
    }

    #[test]
    fn forwarded_keys_parse() {
        let t = |s: &str| Key::Text(s.into());
        assert_eq!(parse_key("c|k"), Some((vec![Modifier::Control], t("k"))));
        assert_eq!(parse_key("s|?"), Some((vec![Modifier::Shift], t("?"))));
        assert_eq!(parse_key("cs|m"), Some((vec![Modifier::Control, Modifier::Shift], t("m"))));
        assert_eq!(parse_key("|j"), Some((vec![], t("j"))));
        assert_eq!(parse_key("|Escape").map(|k| k.1), Some(Key::Escape));
        assert_eq!(parse_key("|Delete").map(|k| k.1), Some(Key::Delete));
        // anything else the page sends is dropped
        assert_eq!(parse_key("|Enter"), None);
        assert_eq!(parse_key("nokey"), None);
        assert_eq!(parse_key("|"), None);
    }

    #[test]
    fn a_files_preview_frame_never_runs_scripts() {
        // the Files preview's frame: the reader's sandbox without our script, whatever the file
        let sb = super::file_sandbox();
        assert!(!sb.contains("allow-scripts"), "{sb}");
        assert!(!sb.contains("allow-modals") && !sb.contains("allow-top-navigation") && !sb.contains("allow-forms"), "{sb}");
        assert_eq!(sb, super::sandbox(false));
        // and the view's own navigations follow the reader's rules
        assert_eq!(nav_decision("https://example.com/x", true), Nav::Browser);
        assert_eq!(nav_decision("file:///C:/x.html", true), Nav::Cancel);
        assert_eq!(nav_decision("data:text/html,x", true), Nav::Cancel);
    }

    #[test]
    fn link_warmups_are_removed_and_stylesheets_stay() {
        for h in [
            "<link rel=\"dns-prefetch\" href=\"//track.example\">",
            "<LINK REL=preconnect href=https://track.example>",
            "<link href='https://track.example/x' rel='prefetch'>",
            "<link rel=\"preload\" as=\"image\" href=\"https://track.example/p.gif\">",
            "<link rel=prerender href=https://track.example/>",
            "<link rel=\"modulepreload\" href=\"https://track.example/m.js\">",
            "<link rel=\"stylesheet preconnect\" href=\"https://track.example/\">",
            "<link rel=\"dns&#45;prefetch\" href=\"//track.example\">",
            "<link rel = \" DNS-Prefetch \" href=//track.example>",
            "<link href=//track.example>",
            "<link/rel=preconnect/href=//track.example>",
        ] {
            let o = san(&format!("a{h}b"));
            assert_eq!(o, "ab", "{h}");
        }
        for h in ["<link rel=\"stylesheet\" href=\"https://e.example/s.css\">", "<link REL='StyleSheet' href=s.css>", "<link rel = \" stylesheet \" href=s.css>"] {
            assert_eq!(san(h), h);
        }
        assert!(!super::link_rel_is_stylesheet("rel"));
        assert!(!super::link_rel_is_stylesheet("rel=\"stylesheet\"x"));
    }

    #[test]
    fn plain_mail_is_left_alone() {
        let h = "<p id=\"a\">Hi <img src=\"x.png\" id=\"logo\" alt=\"n\"> <a href=\"https://e.x/?a=1&b=2\">go</a><meta name=\"color-scheme\" content=\"dark\"></p>";
        assert_eq!(san(h), h);
    }

    #[test]
    fn base_is_removed() {
        for h in ["<base href=\"http://evil/\">", "<BASE HREF=http://evil/>", "<base/href='//evil/'>", "<base\n target=_top href=x>"] {
            let o = san(&format!("a{h}b<img src=\"x.png\">"));
            assert!(!o.to_ascii_lowercase().contains("<base"), "{o}");
            assert!(o.starts_with('a') && o.contains("<img src=\"x.png\">"), "{o}");
        }
    }

    #[test]
    fn shadow_roots_and_templates_are_removed() {
        for h in ["<template shadowrootmode=\"open\"><a href=\"http://e.x/\">x</a></template>", "<TEMPLATE ShadowRoot=open><a href=x>x</a></TEMPLATE>", "<div shadowrootmode=open>"] {
            let o = san(&format!("a{h}b")).to_ascii_lowercase();
            assert!(!o.contains("<template") && !o.contains("shadowroot"), "{o}");
        }
        assert!(san("<template shadowrootmode=open><a href=x>t</a></template>").contains("<a href=x>t</a>"), "the content stays as plain content");
    }

    #[test]
    fn meta_refresh_is_removed() {
        for h in [
            "<meta http-equiv=\"refresh\" content=\"0;url=http://evil/\">",
            "<META HTTP-EQUIV=ReFresh CONTENT='0; URL=//evil'>",
            "<meta content=\"0;url=x\" http-equiv = refresh>",
            "<meta/http-equiv=refresh content=0>",
            "<meta http-equiv=\"re&#102;resh\" content=0>",
            "<meta http-equiv=set-cookie content=\"a=b\">",
            "<noscript><meta http-equiv=refresh content=0></noscript>",
        ] {
            let o = san(&format!("x{h}y"));
            assert!(!o.to_ascii_lowercase().contains("http-equiv") && !o.to_ascii_lowercase().contains("<meta"), "{h} -> {o}");
        }
        // metas that cannot redirect stay
        assert!(san("<meta name=\"color-scheme\" content=\"light dark\">").contains("color-scheme"));
    }

    #[test]
    fn removal_cannot_build_a_new_tag() {
        let o = san("<me<base>ta http-equiv=refresh content=0>");
        assert!(!o.contains("http-equiv"), "{o}");
        let o = san("<b<meta http-equiv=x>ase href=//evil/>");
        assert!(!o.to_ascii_lowercase().contains("<base"), "{o}");
    }

    #[test]
    fn tag_start_is_found_where_a_naive_scanner_would_skip_it() {
        // a comment, a textarea or a quoted value that the browser ends earlier than a scanner thinks
        for h in [
            "<!-- <a title=\"--> <meta http-equiv=refresh content=0> \"> -->",
            "<textarea><a title=\"</textarea><meta http-equiv=refresh content=0>\">",
            "<svg><style><meta http-equiv=refresh content=0></style></svg>",
            "<style></style><meta http-equiv=refresh content=0>",
        ] {
            assert!(!san(h).contains("http-equiv"), "{h}");
        }
        let o = san("<textarea><a title=\"</textarea><img name=URL>\">");
        assert!(!o.contains("name=URL"), "{o}");
    }

    #[test]
    fn shadowing_names_are_removed() {
        for n in ["URL", "body", "querySelectorAll", "addEventListener", "__bbd", "documentElement", "defaultView", "readyState", "head", "createElement", "UR&#76;"] {
            for q in ["\"", "'", ""] {
                let o = san(&format!("<img src=\"x.png\" name={q}{n}{q} alt=\"a\">"));
                assert!(!o.contains("name"), "{n}: {o}");
                assert!(o.contains("src=\"x.png\"") && o.contains("alt=\"a\""), "{o}");
            }
        }
        let o = san("<img id=\"body\" name=\"body\" src=x><form name=\"URL\"><input name=\"setAttribute\"></form><object id=\"URL\" name=x></object><embed name=y><iframe name=z></iframe>");
        assert!(!o.contains("name=\"body\"") && !o.contains("name=\"URL\"") && !o.contains("id=\"URL\"") && !o.contains("name=y") && !o.contains("name=z"), "{o}");
        // a plain image id (no name) is not exposed on document and stays; so do names on other tags
        assert!(san("<img id=logo src=x>").contains("id=logo"));
        assert!(san("<a name=top></a>").contains("name=top"));
    }

    #[test]
    fn image_alias_is_sanitized_like_img() {
        // the HTML parser rewrites <image> to <img>, so the name must be stripped from the
        // literal tag or the element it builds shadows document members
        for h in ["<IMAGE NAME=body>", "<image name=\"URL\" src=x>", "<image/src=x name=querySelectorAll>"] {
            let o = san(h);
            assert!(!o.to_ascii_lowercase().contains("name"), "{h} -> {o}");
            assert!(o.to_ascii_lowercase().contains("<image"), "{o}");
        }
        // without a name the alias is left alone
        assert_eq!(san("<image src=x>"), "<image src=x>");
    }

    #[test]
    fn forms_are_removed_so_control_names_cannot_shadow() {
        // a control named closest or style shadows form.closest / form.style, which the dark
        // and accessibility scripts call on every element
        for h in [
            "<form><input name=closest></form>",
            "<FORM ACTION=\"https://e.x/\"><input name=\"style\"></FORM>",
            "<form/><input name=closest>",
        ] {
            let o = san(h);
            assert!(!o.to_ascii_lowercase().contains("<form"), "{h} -> {o}");
            assert!(o.to_ascii_lowercase().contains("<input"), "{o}");
        }
        // the controls and the inert closing tag stay; dropping the form is what disarms the names
        let o = san("<form><input name=closest><button name=style>x</button></form>");
        assert_eq!(o, "<input name=closest><button name=style>x</button></form>");
        assert!(san("<p>formatted</p>").contains("formatted"));
    }

    #[test]
    fn hostile_input_is_bounded_and_falls_back_to_text() {
        let big = "<b ".repeat(400_000);
        let t = std::time::Instant::now();
        let o = san(&big);
        assert!(t.elapsed() < std::time::Duration::from_secs(20));
        assert!(o.starts_with("<pre>") || o == big, "unexpected rewrite");
        let quoted = "<a x=\"".repeat(200_000);
        let o = san(&quoted);
        assert!(o.starts_with("<pre>") || o == quoted);
    }

    #[test]
    fn navigation_is_filtered() {
        // before the shell reported in: its own load passes whatever form the platform reports
        assert_eq!(nav_decision("data:text/html;charset=utf-8,<p>", false), Nav::Allow);
        assert_eq!(nav_decision("https://example.org/", false), Nav::Browser);
        // after: only the message frames (srcdoc) and blank frames
        for u in ["about:srcdoc", "about:blank"] {
            assert_eq!(nav_decision(u, true), Nav::Allow, "{u}");
        }
        for u in ["javascript:alert(1)", "data:text/plain,x", "data:text/html;charset=utf-8;base64,AAAA", "blob:https://x/y", "ftp://x/", "about:config", "ms-appx://x", "view-source:x", "mailto:a@b.c", "FILE:///c:/x", "chrome://x", "wry://localhost/x"] {
            assert_eq!(nav_decision(u, true), Nav::Cancel, "{u}");
        }
        // links still reach the browser, as before
        assert_eq!(nav_decision("https://example.org/a", true), Nav::Browser);
        assert_eq!(nav_decision("HTTP://example.org/a", true), Nav::Browser);
    }

    /// A reveal fades over the frame before it and removes only that one when its own fade is done:
    /// a quicker next reveal keeps its frame underneath (no flash of the page's background).
    #[test]
    fn each_reveal_removes_only_the_frame_it_faded_over() {
        let js = super::SHELL_JS;
        let reveal = &js[js.find("reveal:function").unwrap()..js.find("keep:function").unwrap()];
        assert!(reveal.contains("var mine=old?[old]:[]"), "{reveal}");
        assert!(reveal.contains("for(var i=0;i<mine.length;i++)"));
        assert!(!reveal.contains("going=[]"), "the timer must not drop frames of a later reveal");
        // images: ready waits for their sizes, at most 350 ms after the page is laid out
        assert!(js.contains("imgsDone(d)||Date.now()-t0>350"));
    }

    #[test]
    fn shell_and_policy_are_hardened() {
        assert!(super::shell_html().contains("base-uri 'none'"));
        assert!(super::shell_html().contains("<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">"));
        // the shell reads message documents through saved prototype members only
        let js = super::SHELL_JS;
        for bad in ["d.URL", "d.body", "d.querySelectorAll", "d.__bbd", "d.defaultView", "d.documentElement", "d.readyState", "a[i].setAttribute"] {
            assert!(!js.contains(bad), "{bad}");
        }
        assert!(js.contains("Document.prototype") && js.contains("new WeakSet()"));
    }

    // ---- links turned off in a message reported as phishing (G-049)

    fn off(h: &str) -> String { super::sanitize_mail_html_opts(h, true) }
    fn no_address(h: &str) -> bool {
        let l = off(h).to_ascii_lowercase();
        !l.contains("href") && !l.contains("http") && !l.contains("evil.example")
    }

    #[test]
    fn a_reported_message_has_no_link_left() {
        // the link text stays; the address does not
        let o = off("<p>Hi <a href=\"https://evil.example/login\" target=\"_blank\" rel=\"x\">your bank</a></p>");
        assert!(o.contains("your bank") && !o.contains("evil.example") && !o.contains("href") && !o.contains("target"), "{o}");
        for h in [
            "<a href=https://evil.example/x>t</a>",
            "<a href='https://evil.example/x'>t</a>",
            "<A HREF=\"https://evil.example/x\">t</A>",
            "<a\nhref\n=\n\"https://evil.example/x\">t</a>",
            "<a/href=\"https://evil.example/x\">t</a>",
            "<a class=x href=\"https://evil.example/x\" id=y>t</a>",
            "<a href=\"mailto:evil@evil.example\">t</a>",
            "<a href=\"javascript:alert(1)\">t</a>",
            "<map name=m><area href=\"https://evil.example/x\" shape=rect coords=\"0,0,9,9\"></map>",
            "<svg><a xlink:href=\"https://evil.example/x\"><text>t</text></a><a href=\"https://evil.example/y\">u</a></svg>",
            "<a href=\"https://evil.example/x\" ping=\"https://evil.example/p\" download=\"f\">t</a>",
            "<!-- <a href=https://evil.example/x> --><a href=https://evil.example/y>t</a>",
            "<textarea><a href=https://evil.example/x></textarea>",
            "<a href=\"https://evil.example/1\">1</a><a href=\"https://evil.example/2\">2</a><a href=\"https://evil.example/3\">3</a>",
        ] {
            assert!(no_address(h), "{h} -> {}", off(h));
        }
        // a start tag split by a tag that is removed does not join into a link
        assert!(no_address("<a hr<base>ef=\"https://evil.example/x\">t</a>"), "{}", off("<a hr<base>ef=\"https://evil.example/x\">t</a>"));
        // a turned-off link says so, once, and does not keep an earlier title
        let o = off("<a title=\"x\" href=\"https://evil.example/x\" aria-disabled=\"false\">t</a>");
        assert_eq!(o.matches("title=").count(), 1, "{o}");
        assert!(o.contains("aria-disabled=\"true\"") && !o.contains("title=\"x\"") && !o.contains("aria-disabled=\"false\""), "{o}");
        assert_eq!(off(&o), o, "turning links off again changes nothing");
        // the rest of the page is left alone
        let o = off("<p id=\"a\">Hi <img src=\"x.png\" alt=\"n\"> <b>bold</b></p>");
        assert!(o.contains("<img src=\"x.png\"") && o.contains("<b>bold</b>"), "{o}");
        // the safety passes still run
        assert!(!off("<base href=\"http://evil/\"><a href=x>t</a>").to_ascii_lowercase().contains("<base"));
    }

    #[test]
    fn links_are_kept_in_a_message_that_was_not_reported() {
        let h = "<a href=\"https://e.x/?a=1&b=2\">go</a>";
        assert_eq!(san(h), h);
        assert_eq!(super::sanitize_mail_html_opts(h, false), h);
    }

    #[test]
    fn the_flag_follows_the_message_on_screen() {
        let _g = super::LINKS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        super::set_links_off(true);
        assert!(super::links_off());
        super::set_links_off(false);
        assert!(!super::links_off());
    }
}
