//! The reply/forward original while the composer's body is one plain text area.
//!
//! Bulwark (components/email/reply-quote-collapse.ts) folds the attribution line and the quoted
//! original of a reply behind a "•••" pill under the user's text; the pill opens it in place,
//! editable, and folds it again, and the folded part is still part of the message. A forward is
//! not folded there. This module is that, for a text area: `QuoteView` takes the quote out of the
//! text (folded) or leaves it in the text as `> ` lines (open), follows the user's edits so it
//! knows where the quote is, and builds the document that is sent: the original's own HTML while
//! the quote text is as it was, HTML derived from the edited lines (nested `>` as nested
//! blockquotes) when it was changed.
use super::html;
use super::model::{Block, Doc, Kind};

/// What the quote was made of: its lead paragraphs (the "On ..., X wrote:" line; a forward's
/// separator and header), the original as HTML and as text, and whether it is a reply's.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub lead: Vec<String>,
    pub html: String,
    pub text: String,
    pub cite: bool,
}

/// The quote of a composer, and where it sits in the text area's text.
#[derive(Clone, Debug)]
pub struct QuoteView {
    pub origin: Origin,
    pub open: bool,
    /// Where the quote starts in the text (open) or would go back in (folded).
    at: usize,
    /// Where the open quote ends (`at` while folded).
    end: usize,
    /// The folded section's text, as it was folded (edits and all).
    hidden: String,
    /// The text area's text when the offsets were last made right.
    last: String,
}

/// The text of a reply's attribution: "On <date>, <who> wrote:".
fn is_attribution(t: &str) -> bool {
    let t = t.trim();
    t.starts_with("On ") && t.ends_with("wrote:") && !t.contains('\n')
}

/// Text of `blocks` as `to_text` writes it, without losing the empty lines at the end.
fn blocks_text(blocks: &[Block]) -> String {
    if blocks.is_empty() { return String::new(); }
    let trail = blocks.iter().rev().take_while(|b| b.kind == Kind::Para && b.is_empty()).count();
    if trail == blocks.len() { return "\n".repeat(blocks.len() - 1); }
    html::to_text(&Doc { blocks: blocks.to_vec() }) + &"\n".repeat(trail)
}

/// The quote's lines as they stand in the text: `> ` per line for a reply, as they are for a
/// forward.
fn render(o: &Origin) -> String {
    if o.cite {
        let lines: Vec<String> = o.text.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect();
        if lines.is_empty() { ">".to_string() } else { lines.join("\n") }
    } else {
        o.text.clone()
    }
}

/// The section as it is before any edit: a line break, the lead, the quote.
fn expected(o: &Origin) -> String {
    let mut s = String::from("\n");
    for l in &o.lead { s.push_str(l); s.push('\n'); }
    s.push_str(&render(o));
    s
}

/// One level of `>` off a quote line.
fn strip_level(l: &str) -> &str {
    let r = l.strip_prefix('>').unwrap_or(l);
    r.strip_prefix(' ').unwrap_or(r)
}

/// HTML for quote lines whose own level is off: plain lines as divs, lines still marked `>` as a
/// nested blockquote (so "> > x" keeps its nesting).
pub fn quote_html(lines: &[String]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with('>') {
            let mut j = i;
            while j < lines.len() && lines[j].starts_with('>') { j += 1; }
            let inner: Vec<String> = lines[i..j].iter().map(|l| strip_level(l).to_string()).collect();
            out.push_str(&format!("<blockquote type=\"cite\" style=\"{}\">{}</blockquote>", html::QUOTE_STYLE, quote_html(&inner)));
            i = j;
        } else {
            let l = &lines[i];
            out.push_str(&format!("<div>{}</div>", if l.is_empty() { "<br>".to_string() } else { html::esc(l) }));
            i += 1;
        }
    }
    out
}

/// The part of `old` that changed: where it starts and where it ends in `old` and in `new`.
fn edit_region(old: &str, new: &str) -> (usize, usize, usize) {
    let p = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>();
    let (o, n) = (&old[p..], &new[p..]);
    let s = o.chars().rev().zip(n.chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>();
    (p, old.len() - s, new.len() - s)
}

/// A boundary after the text changed in `[p, oe)` (old) which became `[p, ne)` (new). The start of
/// the quote stays with the text after it when something is typed right at it, the end with the
/// text before it.
fn shift(b: usize, (p, oe, ne): (usize, usize, usize), start: bool) -> usize {
    if start {
        if b < p { b } else if b >= oe { b + ne - oe } else { p }
    } else if b <= p { b } else if b >= oe { b + ne - oe } else { ne }
}

fn floor(t: &str, mut i: usize) -> usize {
    i = i.min(t.len());
    while !t.is_char_boundary(i) { i -= 1; }
    i
}

impl QuoteView {
    /// Takes the quote out of `doc`: the text for the text area (the quote folded away when
    /// the document has it folded) and the quote's view, if the document has one.
    pub fn lift(doc: &Doc) -> (String, Option<QuoteView>) {
        let blocks = &doc.blocks;
        let Some(qi) = blocks.iter().position(|b| matches!(b.kind, Kind::Quoted { .. })) else {
            return (html::to_text(doc), None);
        };
        let Kind::Quoted { html: qhtml, text: qtext, open, cite } = blocks[qi].kind.clone() else { unreachable!() };
        let para = |i: usize| blocks[i].kind == Kind::Para;
        let mut ls = qi;
        if cite {
            if qi > 0 && para(qi - 1) && is_attribution(&blocks[qi - 1].text()) { ls = qi - 1; }
        } else if qi > 0 && para(qi - 1) && blocks[qi - 1].text().starts_with("From:") {
            ls = qi - 1;
            if qi > 1 && para(qi - 2) && blocks[qi - 2].text().starts_with("----------") { ls = qi - 2; }
        }
        let origin = Origin { lead: blocks[ls..qi].iter().map(|b| b.text()).collect(), html: qhtml, text: qtext, cite };
        let a = blocks_text(&blocks[..ls]);
        let mut tail = &blocks[qi + 1..];
        while tail.last().is_some_and(|b| b.kind == Kind::Para && b.is_empty()) { tail = &tail[..tail.len() - 1]; }
        let tail_text = if tail.iter().all(|b| b.kind == Kind::Para && b.is_empty()) { String::new() } else { format!("\n{}", blocks_text(tail)) };
        let open = open || !cite;
        let section = expected(&origin);
        let (text, end, hidden) = if open {
            (format!("{a}{section}{tail_text}"), a.len() + section.len(), String::new())
        } else {
            (format!("{a}{tail_text}"), a.len(), section)
        };
        let q = QuoteView { origin, open, at: a.len(), end, hidden, last: text.clone() };
        (text, Some(q))
    }

    /// Whether the reply's quote can be folded behind the pill (a forward's is not).
    pub fn foldable(&self) -> bool { self.origin.cite }

    /// Brings the offsets up to date with `text`, the text area's text now.
    pub fn track(&mut self, text: &str) {
        if text == self.last { return; }
        let r = edit_region(&self.last, text);
        self.at = floor(text, shift(self.at, r, true));
        self.end = if self.open { floor(text, shift(self.end, r, false)).max(self.at) } else { self.at };
        self.last = text.to_string();
    }

    /// The text before the section, the section, the text after it.
    fn parts<'a>(&'a self, text: &'a str) -> (&'a str, &'a str, &'a str) {
        let at = floor(text, self.at);
        if !self.open { return (&text[..at], &self.hidden, &text[at..]); }
        let mut end = floor(text, self.end).max(at);
        // what follows the quote starts on a line of its own: text typed onto the quote's last line is its
        if end < text.len() && !text[end..].starts_with('\n') {
            end = text[end..].find('\n').map_or(text.len(), |i| end + i);
        }
        (&text[..at], &text[at..end], &text[end..])
    }

    /// Whether an open quote still has quote lines (a reply whose lines were all deleted is plain
    /// text from then on).
    pub fn alive(&self, text: &str) -> bool {
        if !self.origin.cite || !self.open { return true; }
        self.parts(text).1.lines().any(|l| l.starts_with('>'))
    }

    /// Folds the open quote away (`text` is the text area's text now): the new text for the
    /// text area and where a caret at `caret` goes.
    pub fn fold(&mut self, text: &str, caret: usize) -> (String, usize) {
        self.track(text);
        if !self.open || !self.origin.cite { return (text.to_string(), caret); }
        let (a, s, b) = self.parts(text);
        let new = format!("{a}{b}");
        let (at, caret) = (a.len(), caret.min(a.len()));
        self.hidden = s.to_string();
        self.at = at;
        self.end = at;
        self.open = false;
        self.last = new.clone();
        (new, caret)
    }

    /// Puts the folded quote back into the text, where it was folded from.
    pub fn unfold(&mut self, text: &str, caret: usize) -> (String, usize) {
        self.track(text);
        if self.open || !self.origin.cite { return (text.to_string(), caret); }
        let at = floor(text, self.at);
        let new = format!("{}{}{}", &text[..at], self.hidden, &text[at..]);
        self.end = at + self.hidden.len();
        self.hidden.clear();
        self.at = at;
        self.open = true;
        self.last = new.clone();
        (new, caret)
    }

    /// The document that goes out for `text`, the text area's text now.
    pub fn doc(&self, text: &str) -> Doc {
        let mut v = self.clone();
        v.track(text);
        let (a, s, b) = v.parts(text);
        let mut blocks = Doc::from_text(a).blocks;
        blocks.extend(v.section_blocks(s));
        if !b.is_empty() { blocks.extend(Doc::from_text(b.strip_prefix('\n').unwrap_or(b)).blocks); }
        let mut d = Doc { blocks };
        d.fix();
        d
    }

    fn section_blocks(&self, s: &str) -> Vec<Block> {
        let o = &self.origin;
        let body = s.strip_prefix('\n').unwrap_or(s);
        if !o.cite {
            if s != expected(o) { return Doc::from_text(body).blocks; }
            let mut v: Vec<Block> = o.lead.iter().map(|l| Block::para(l)).collect();
            v.push(Block::new(Kind::Quoted { html: o.html.clone(), text: o.text.clone(), open: true, cite: false }));
            return v;
        }
        let lines: Vec<&str> = body.split('\n').collect();
        let Some(i) = lines.iter().position(|l| l.starts_with('>')) else { return Doc::from_text(body).blocks };
        let j = lines[i..].iter().position(|l| !l.starts_with('>')).map_or(lines.len(), |n| i + n);
        let mut v: Vec<Block> = lines[..i].iter().map(|l| Block::para(l)).collect();
        let q: Vec<String> = lines[i..j].iter().map(|l| strip_level(l).to_string()).collect();
        let qtext = q.join("\n");
        let (qhtml, qtext) = if qtext.trim_end() == o.text.trim_end() || (qtext.trim().is_empty() && o.text.trim().is_empty()) {
            (o.html.clone(), o.text.clone())
        } else {
            (quote_html(&q), qtext)
        };
        v.push(Block::new(Kind::Quoted { html: qhtml, text: qtext, open: self.open, cite: true }));
        if j < lines.len() { v.extend(Doc::from_text(&lines[j..].join("\n")).blocks); }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_doc(open: bool) -> Doc {
        let mut d = Doc { blocks: vec![Block::para(""), Block::para("On Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:"),
            Block::new(Kind::Quoted { html: "<p>Lunch at one?</p><blockquote>older</blockquote>".into(), text: "Lunch at one?\n> older".into(), open, cite: true })] };
        d.fix();
        d
    }

    #[test]
    fn a_folded_reply_leaves_only_the_users_text() {
        let (t, q) = QuoteView::lift(&reply_doc(false));
        assert_eq!(t, "");
        let q = q.unwrap();
        assert!(!q.open && q.foldable());
        let text = html::to_text(&q.doc("Sure.")) ;
        assert_eq!(text, "Sure.\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> Lunch at one?\n> > older");
        let h = html::export(&q.doc("Sure."));
        assert!(h.contains("<p>Lunch at one?</p><blockquote>older</blockquote>"), "{h}");
        assert!(h.contains("<blockquote type=\"cite\""));
    }

    #[test]
    fn open_shows_the_lines_and_unedited_keeps_the_original_html() {
        let (t, q) = QuoteView::lift(&reply_doc(true));
        assert_eq!(t, "\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> Lunch at one?\n> > older");
        let q = q.unwrap();
        let h = html::export(&q.doc(&t));
        assert!(h.contains("<p>Lunch at one?</p><blockquote>older</blockquote>"));
    }

    #[test]
    fn open_edit_collapse_again() {
        let (t, mut q) = QuoteView::lift(&reply_doc(false));
        let mut q = q.take().unwrap();
        let (t, caret) = q.unfold(&t, 0);
        assert!(q.open && t.contains("> Lunch at one?"));
        // the user types above the quote and trims a line of it
        let t = t.replacen('\n', "Hi\n", 1);
        q.track(&t);
        let t = t.replace("> Lunch at one?\n", "");
        q.track(&t);
        let d = q.doc(&t);
        let h = html::export(&d);
        assert!(!h.contains("Lunch at one?"), "{h}");
        assert!(h.contains("older"), "{h}");
        assert!(h.contains("<blockquote type=\"cite\""));
        assert_eq!(html::to_text(&d), "Hi\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> > older");
        // folded again: the edit stays
        let (t2, _) = q.fold(&t, caret);
        assert_eq!(t2, "Hi");
        assert!(!q.open);
        assert_eq!(html::to_text(&q.doc("Hi!")), "Hi!\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:\n> > older");
    }

    #[test]
    fn deleting_every_quote_line_ends_the_quote() {
        let (_, q) = QuoteView::lift(&reply_doc(true));
        let q = q.unwrap();
        assert!(!q.alive("\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:"));
        let d = q.doc("thanks\nOn Mon 2 Mar 2026, 09:00, Ada <ada@example.org> wrote:");
        assert!(!d.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. })));
    }

    #[test]
    fn nested_lines_make_nested_blockquotes() {
        let h = quote_html(&["a".into(), "> b".into(), "> > c".into(), "d".into()]);
        assert!(h.starts_with("<div>a</div><blockquote"));
        assert_eq!(h.matches("<blockquote").count(), 2);
        assert!(h.ends_with("<div>d</div>"));
    }

    #[test]
    fn tracking_follows_edits_above_and_below() {
        let (t, q) = QuoteView::lift(&reply_doc(false));
        let mut q = q.unwrap();
        // typing where the quote goes back in stays before it
        let t = format!("{t}Hello");
        q.track(&t);
        let (open, _) = q.unfold(&t, 5);
        assert!(open.starts_with("Hello\nOn Mon"), "{open}");
    }

    #[test]
    fn a_signature_below_the_quote_stays_below() {
        let mut d = reply_doc(false);
        d.blocks.insert(d.blocks.len() - 1, Block::para(""));
        d.blocks.insert(d.blocks.len() - 1, Block::para("-- "));
        d.blocks.insert(d.blocks.len() - 1, Block::para("Robin"));
        let (t, q) = QuoteView::lift(&d);
        assert_eq!(t, "\n\n-- \nRobin");
        let q = q.unwrap();
        let out = html::to_text(&q.doc("Yes\n\n-- \nRobin"));
        assert!(out.starts_with("Yes\nOn Mon"), "{out}");
        assert!(out.ends_with("> > older\n\n-- \nRobin"), "{out}");
    }

    #[test]
    fn a_forward_stays_open_and_unedited_keeps_its_html() {
        let mut d = Doc { blocks: vec![Block::para(""), Block::para("---------- Forwarded message ----------"), Block::para("From: A\nDate: d\nSubject: s"),
            Block::new(Kind::Quoted { html: "<p>orig <b>x</b></p>".into(), text: "orig x".into(), open: true, cite: false })] };
        d.fix();
        let (t, q) = QuoteView::lift(&d);
        let q = q.unwrap();
        assert!(q.open && !q.foldable());
        assert_eq!(t, "\n---------- Forwarded message ----------\nFrom: A\nDate: d\nSubject: s\norig x");
        assert!(html::export(&q.doc(&t)).contains("<p>orig <b>x</b></p>"));
        let edited = t.replace("orig x", "orig y");
        let out = q.doc(&edited);
        assert!(!out.blocks.iter().any(|b| matches!(b.kind, Kind::Quoted { .. })));
        assert!(html::to_text(&out).contains("orig y"));
    }
}
