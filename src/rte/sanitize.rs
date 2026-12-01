//! An allowlist sanitizer for the HTML of an original that is quoted again (reply, forward) and
//! for a saved draft that is opened again. What goes out under the user's name must not carry
//! what runs or loads: scripts, event handlers, `javascript:` links, remote images (tracking
//! pixels), forms, `<link>`, `<base>`, frames, `url()` in styles.
//!
//! What stays is what a mail client folds an older level by: the quote markers' classes and ids
//! (`gmail_quote`, `gmail_attr`, `moz-cite-prefix`, `yahoo_quoted`, `protonmail_quote`,
//! `divRplyFwdMsg`...), `dir`, `type="cite"`, `cite="mid:..."`, the inline `style` (filtered)
//! and the layout attributes of tables. Remote images are replaced by their alt text, as the
//! readers of Bulwark do until the user allows remote content: nothing is fetched from a quote.

const TAGS: &[&str] = &[
    "a", "abbr", "address", "b", "bdi", "bdo", "big", "blockquote", "br", "caption", "center", "cite", "code", "col", "colgroup", "dd", "del",
    "div", "dl", "dt", "em", "font", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img", "ins", "kbd", "li", "mark", "ol", "p", "pre", "q",
    "s", "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "tt", "u", "ul", "wbr",
];
/// Elements dropped with what they hold.
const DROP_WITH_CONTENT: &[&str] = &["script", "style", "head", "title", "iframe", "frame", "frameset", "object", "embed", "noscript", "template", "svg", "math", "applet", "xml"];
const VOID: &[&str] = &["br", "hr", "img", "col", "wbr"];
/// The comments a draft carries (the composer's own marks); every other comment goes.
const KEEP_COMMENTS: &[&str] = &["<!--bb-open-->", "<!--bb-fwd-->", "<!--/bb-fwd-->"];

fn is_name(c: char) -> bool { c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_' }

fn token_ok(v: &str) -> bool { !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.' | ' ')) }

fn numeric(v: &str) -> bool { let v = v.trim().trim_end_matches('%'); !v.is_empty() && v.len() <= 5 && v.chars().all(|c| c.is_ascii_digit() || c == '.') }

/// A `style` value without what loads or lifts the element out of the flow.
pub fn safe_style(v: &str) -> String {
    let v = decode_basic(v);
    let bad = |d: &str| {
        let l = d.to_ascii_lowercase().replace(char::is_whitespace, "");
        l.contains("url(") || l.contains("expression") || l.contains("@import") || l.contains("javascript") || l.contains("behavior")
            || l.contains("-moz-binding") || l.contains("\\") || l.starts_with("position:fixed") || l.starts_with("position:absolute") || l.starts_with("position:sticky")
    };
    // nothing to drop: the value stays as it was written
    if !v.split(';').any(bad) { return v.trim().to_string(); }
    v.split(';').map(str::trim).filter(|d| !d.is_empty()).filter(|d| {
        let l = d.to_ascii_lowercase().replace(char::is_whitespace, "");
        !(l.contains("url(") || l.contains("expression") || l.contains("@import") || l.contains("javascript") || l.contains("behavior")
            || l.contains("-moz-binding") || l.contains("\\") || l.starts_with("position:fixed") || l.starts_with("position:absolute") || l.starts_with("position:sticky"))
    }).collect::<Vec<_>>().join("; ")
}

/// The few entities a style value can hide a keyword behind.
fn decode_basic(v: &str) -> String { v.replace("&quot;", "\"").replace("&#34;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&") }

/// `v` as the inside of a double-quoted attribute.
fn attr_text(v: &str) -> String { v.replace('"', "&quot;") }

fn safe_url(v: &str, tag: &str) -> bool {
    let l = decode_basic(v).trim().to_ascii_lowercase().replace(['\t', '\n', '\r'], "");
    match tag {
        "a" => l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:") || l.starts_with('#'),
        _ => l.starts_with("cid:") || (l.starts_with("data:image/") && !l.starts_with("data:image/svg")),
    }
}

/// The sanitized form of `h`.
pub fn quoted(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    let mut skip: Option<(String, usize)> = None;
    let mut i = 0;
    while i < h.len() {
        let Some(lt) = h[i..].find('<').map(|p| i + p) else {
            if skip.is_none() { out.push_str(&h[i..]); }
            break;
        };
        if skip.is_none() { out.push_str(&h[i..lt]); }
        let rest = &h[lt..];
        if let Some(c) = KEEP_COMMENTS.iter().find(|c| rest.starts_with(**c)) {
            if skip.is_none() { out.push_str(c); }
            i = lt + c.len();
            continue;
        }
        if rest.starts_with("<!--") {
            i = rest.find("-->").map_or(h.len(), |e| lt + e + 3);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i = rest.find('>').map_or(h.len(), |e| lt + e + 1);
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = lt + if closing { 2 } else { 1 };
        let name: String = h[name_start..].chars().take_while(|c| is_name(*c)).collect();
        if name.is_empty() || !h[name_start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            // "a < b": a lone `<` is text
            if skip.is_none() { out.push_str("&lt;"); }
            i = lt + 1;
            continue;
        }
        // the end of the tag: a `>` outside quotes
        let attrs_start = name_start + name.len();
        let (mut j, mut q) = (attrs_start, None::<char>);
        for (k, c) in h[attrs_start..].char_indices() {
            j = attrs_start + k + c.len_utf8();
            match (q, c) {
                (None, '"') | (None, '\'') => q = Some(c),
                (Some(x), c) if c == x => q = None,
                (None, '>') => break,
                _ => {}
            }
            if k + c.len_utf8() == h[attrs_start..].len() { j = h.len(); }
        }
        let inner_end = if h[..j].ends_with('>') { j - 1 } else { j };
        let attrs = &h[attrs_start..inner_end.max(attrs_start)];
        i = j;
        let name = name.to_ascii_lowercase();
        if let Some((t, depth)) = skip.as_mut() {
            if *t == name {
                if closing { if *depth == 0 { skip = None; } else { *depth -= 1; } } else if !attrs.trim_end().ends_with('/') { *depth += 1; }
            }
            continue;
        }
        if DROP_WITH_CONTENT.contains(&name.as_str()) {
            if !closing && !attrs.trim_end().ends_with('/') { skip = Some((name, 0)); }
            continue;
        }
        if !TAGS.contains(&name.as_str()) { continue; }
        if closing {
            if !VOID.contains(&name.as_str()) { out.push_str(&format!("</{name}>")); }
            continue;
        }
        let kept = attributes(&name, attrs);
        if name == "img" {
            match kept.iter().find(|(k, _)| k == "src") {
                Some(_) => {}
                None => {
                    // a remote or unsafe image: its alt text stands in
                    if let Some((_, alt)) = attributes_raw(attrs).into_iter().find(|(k, _)| k == "alt") { out.push_str(&alt); }
                    continue;
                }
            }
        }
        out.push('<');
        out.push_str(&name);
        for (k, v) in &kept { out.push_str(&format!(" {k}=\"{}\"", attr_text(v))); }
        out.push('>');
    }
    out
}

/// `(name, raw value)` of every attribute in `attrs`.
fn attributes_raw(attrs: &str) -> Vec<(String, String)> {
    let b: Vec<char> = attrs.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_whitespace() || b[i] == '/') { i += 1; }
        let s = i;
        while i < b.len() && !b[i].is_whitespace() && !matches!(b[i], '=' | '/' | '>') { i += 1; }
        if i == s { i += 1; continue; }
        let name: String = b[s..i].iter().collect::<String>().to_ascii_lowercase();
        while i < b.len() && b[i].is_whitespace() { i += 1; }
        let mut value = String::new();
        if i < b.len() && b[i] == '=' {
            i += 1;
            while i < b.len() && b[i].is_whitespace() { i += 1; }
            if i < b.len() && (b[i] == '"' || b[i] == '\'') {
                let q = b[i];
                i += 1;
                let s = i;
                while i < b.len() && b[i] != q { i += 1; }
                value = b[s..i].iter().collect();
                i += 1;
            } else {
                let s = i;
                while i < b.len() && !b[i].is_whitespace() { i += 1; }
                value = b[s..i].iter().collect();
            }
        }
        out.push((name, value));
    }
    out
}

/// The attributes of `tag` that stay, in their order.
fn attributes(tag: &str, attrs: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for (k, v) in attributes_raw(attrs) {
        let keep = match k.as_str() {
            "class" | "id" => token_ok(&v),
            "dir" => matches!(v.to_ascii_lowercase().as_str(), "ltr" | "rtl" | "auto"),
            "lang" => v.len() <= 12 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "type" => (tag == "blockquote" && v == "cite") || (matches!(tag, "ol" | "ul" | "li") && matches!(v.as_str(), "1" | "a" | "A" | "i" | "I" | "disc" | "circle" | "square")),
            "cite" => tag == "blockquote" && v.starts_with("mid:") && !v.contains(['"', '<', '>']),
            "href" => tag == "a" && safe_url(&v, "a"),
            "src" => tag == "img" && safe_url(&v, "img"),
            "alt" | "title" => !v.contains('<'),
            "colspan" | "rowspan" | "border" | "cellpadding" | "cellspacing" | "start" => numeric(&v),
            "width" | "height" => numeric(&v),
            "align" | "valign" => token_ok(&v),
            "bgcolor" | "color" | "face" | "size" => token_ok(&v) || (v.starts_with('#') && v.len() <= 7),
            "style" => {
                let s = safe_style(&v);
                if s.is_empty() { continue; }
                out.push((k, s));
                continue;
            }
            _ => false,
        };
        if keep { out.push((k, v)); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn markers_and_layout_stay() {
        let h = "<div class=\"gmail_quote gmail_quote_container\" dir=\"ltr\"><div dir=\"ltr\" class=\"gmail_attr\">On Mon &lt;a@b.c&gt; wrote:<br></div><blockquote class=\"gmail_quote\" type=\"cite\" cite=\"mid:x@y\" style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex\"><div class=\"moz-cite-prefix\" id=\"divRplyFwdMsg\">x</div><div class=\"yahoo_quoted\" id=\"yahoo_quoted_1\"></div><div class=\"protonmail_quote\"></div><table width=\"100%\" cellpadding=\"0\"><tr><td colspan=\"2\" style=\"color:red\">c</td></tr></table><img src=\"cid:a@b\" alt=\"logo\" width=\"10\"></blockquote></div>";
        assert_eq!(quoted(h), h.replace("<br>", "<br>").replace("<tr>", "<tr>"));
    }

    #[test]
    fn what_runs_or_loads_is_gone() {
        for (bad, gone) in [
            ("<img src=\"cid:a\" onerror=\"x()\">", "onerror"),
            ("<p onclick='x()'>t</p>", "onclick"),
            ("<a href=\"javascript:alert(1)\">c</a>", "javascript"),
            ("<a href=\" JaVa\tScript:alert(1)\">c</a>", "script:"),
            ("<a href=\"data:text/html;base64,AAAA\">c</a>", "data:"),
            ("<a href=\"vbscript:x\">c</a>", "vbscript"),
            ("<iframe src=\"https://t.test\"></iframe>", "iframe"),
            ("<script>bad()</script>", "bad()"),
            ("<style>p{background:url(https://t.test/x)}</style>", "t.test"),
            ("<form action=\"https://t.test\"><input name=x></form>", "form"),
            ("<link rel=stylesheet href=\"https://t.test/a.css\">", "t.test"),
            ("<base href=\"https://t.test/\">", "t.test"),
            ("<img src=\"https://t.test/pixel.gif\" width=1 height=1>", "t.test"),
            ("<img src=\"//t.test/pixel.gif\">", "t.test"),
            ("<img src=\"data:image/svg+xml;base64,AAAA\">", "svg"),
            ("<div style=\"background:url(https://t.test/x.png)\">d</div>", "t.test"),
            ("<div style=\"width:expression(alert(1))\">d</div>", "expression"),
            ("<div style=\"position:fixed;top:0\">d</div>", "position"),
            ("<div style=\"b\\61ckground:u\\72l(x)\">d</div>", "\\"),
            ("<object data=\"x\"></object>", "object"),
            ("<embed src=\"x\">", "embed"),
            ("<svg onload=x()><circle/></svg>", "svg"),
            ("<math><mi>x</mi></math>", "math"),
            ("<!--[if mso]><v:image src=\"https://t.test/x\"><![endif]-->", "t.test"),
            ("<td background=\"https://t.test/x.png\">c</td>", "t.test"),
            ("<body onload=\"x()\"><p>t</p></body>", "onload"),
            ("<p/onclick=x()>t</p>", "onclick"),
        ] {
            let c = quoted(bad);
            assert!(!c.to_lowercase().contains(gone), "{bad} -> {c}");
        }
    }

    #[test]
    fn a_remote_image_is_its_alt_text_and_text_survives() {
        assert_eq!(quoted("<p>a <img src=\"https://t.test/p.gif\" alt=\"Logo\"> b &amp; c < d</p>"), "<p>a Logo b &amp; c &lt; d</p>");
        assert_eq!(quoted("<p>x</p><img src=\"https://t.test/p.gif\">"), "<p>x</p>");
        // a safe data: image and a cid: image stay
        assert!(quoted("<img src=\"data:image/png;base64,QUFB\">").contains("data:image/png;base64,QUFB"));
        assert!(quoted("<a href=\"mailto:a@b.c\">m</a><a href=\"https://x.test/p?a=1&b=2\">h</a>").contains("https://x.test/p?a=1&b=2"));
    }

    #[test]
    fn the_composers_own_marks_stay_other_comments_go() {
        assert_eq!(quoted("<!--bb-open--><!-- x --><p>t</p>"), "<!--bb-open--><p>t</p>");
    }

    #[test]
    fn unknown_tags_keep_their_text() {
        assert_eq!(quoted("<o:p>text</o:p><center>c</center><font face=\"Calibri\" size=\"3\" onclick=x>f</font>"), "text<center>c</center><font face=\"Calibri\" size=\"3\">f</font>");
    }
}
