//! Copy code, "Preview, then Copy" (v32-copycode, owner decision 2026-12-03).
//!
//! A message's Copy code button never writes the clipboard. The page posts the code element's
//! whole text (its textContent: hidden runs included, a `<br>` as a line break) and the app shows
//! exactly that text in its own dialog (`ui/code_dialog.rs`), monospace, with what can't be seen
//! made visible. Copy there writes [`Preview::text`], the text as it came, byte for byte: the
//! marks are only drawn. No style of the message is judged any more: what the reader is asked to
//! check is the text itself.
//!
//! What is marked, per item (shown, not stripped; nothing is refused but what the clipboard
//! can't hold or what is too long to post):
//! - a tab: `→` up to the next tab stop of [`TAB`] columns;
//! - spaces at the end of a line: `·` each;
//! - a run of spaces and tabs [`BLANK_RUN`] columns wide or wider (it pushes the rest of a line
//!   out of view): one mark, `‹40 spaces›`;
//! - [`BLANK_LINES`] or more blank lines in a row (they push the rest out of view): one row,
//!   `‹12 blank lines›`, its gutter naming the lines;
//! - zero-width characters, direction controls, the soft hyphen, the no-break space and every
//!   other space that is not U+0020, control characters (Cc) other than the tab and the line
//!   break, the other format characters (Cf), variation selectors, fillers that draw nothing
//!   (Hangul fillers, the Braille blank), line and paragraph separators and private-use
//!   characters: `‹U+202E›`, counted in the dialog's warning (direction controls apart: they
//!   change how the text reads where it is pasted);
//! - more than [`MAX_COMBINING`] combining marks on one character (stacked marks paint over
//!   other lines): the character, then one mark `‹5 combining marks›`, counted as hidden;
//! - right-to-left letters are drawn one by one, in the order they are copied (no reordering);
//! - a line break at the very end (pasted into a terminal it runs the line): `↵`, and said.
//!
//! Refused: an empty block, a NUL character (Windows' clipboard text ends at the first NUL, so
//! what is pasted would not be what was shown) and more than [`MAX_CHARS`] characters.

/// Tab stops in the preview, in columns.
pub const TAB: usize = 4;
/// A run of spaces and tabs at least this many columns wide shows as one mark.
pub const BLANK_RUN: usize = 32;
/// At least this many blank lines in a row show as one row.
pub const BLANK_LINES: usize = 8;
/// The longest text previewed (characters; the page posts no more).
pub const MAX_CHARS: usize = 131_072;
/// More combining marks than this on one character show as one mark.
pub const MAX_COMBINING: usize = 2;
/// A plain text segment is cut every so many characters (each is drawn on its own).
const CHUNK: usize = 128;

/// How a segment is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The text itself.
    Text,
    /// A mark for white space (a tab, a space at a line end, a long blank run, the final line break).
    Space,
    /// A mark for a character that can't be seen (`‹U+200B›`).
    Hidden,
}

/// A piece of a row, at column `col`, `width` columns wide.
#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    pub col: usize,
    pub width: usize,
    pub text: String,
    pub look: Look,
}

/// One row of the preview: line `first` (1-based), or the blank lines `first..=last`.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub first: usize,
    pub last: usize,
    pub segs: Vec<Seg>,
    pub cols: usize,
}

/// What the dialog shows and what Copy writes.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// Exactly what Copy writes.
    pub text: String,
    pub rows: Vec<Row>,
    /// Lines (a final line break does not start another).
    pub lines: usize,
    pub chars: usize,
    /// Characters shown as `‹U+…›`.
    pub hidden: usize,
    /// Of those, direction controls.
    pub bidi: usize,
    /// The text ends with a line break.
    pub newline_end: bool,
    /// The widest row, in columns.
    pub cols: usize,
}

impl Preview {
    /// The line under the title: "12 lines, 340 characters".
    pub fn summary(&self) -> String {
        let lines = if self.lines == 1 { "1 line".to_string() } else { format!("{} lines", group(self.lines)) };
        let chars = if self.chars == 1 { "1 character".to_string() } else { format!("{} characters", group(self.chars)) };
        let mut s = format!("{lines}, {chars}");
        if self.newline_end { s.push_str(", ends with a line break (\u{21b5}: pasted into a terminal, the last line runs)"); }
        s
    }

    /// The warning about marked characters, if any.
    pub fn warning(&self) -> Option<String> {
        if self.hidden == 0 { return None; }
        let n = if self.hidden == 1 { "1 invisible or special character is".to_string() } else { format!("{} invisible or special characters are", group(self.hidden)) };
        let mut s = format!("{n} shown as \u{2039}U+\u{2026}\u{203a}. They are copied too.");
        if self.bidi > 0 { s.push_str(" Direction controls change how the text reads where you paste it."); }
        Some(s)
    }

    /// The toast after Copy.
    pub fn copied(&self) -> String {
        if self.lines == 1 { "Copied 1 line.".into() } else { format!("Copied {} lines.", group(self.lines)) }
    }
}

fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    out
}

/// A character that draws nothing, or nothing that tells what it is: shown as `‹U+XXXX›`.
pub fn invisible(c: char) -> bool {
    let u = c as u32;
    if c == '\t' || c == '\n' { return false; }
    u < 0x20 || (0x7f..=0x9f).contains(&u)
        || matches!(u, 0xa0 | 0xad | 0x34f | 0x61c | 0x6dd | 0x70f | 0x8e2 | 0x115f | 0x1160 | 0x1680 | 0x17b4 | 0x17b5
            | 0x180e | 0x180f | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x2800 | 0x3000 | 0x3164 | 0xfeff | 0xffa0 | 0x110bd | 0x110cd)
        || (0x600..=0x605).contains(&u) || (0x890..=0x891).contains(&u) || (0x180b..=0x180d).contains(&u)
        || (0x2000..=0x200f).contains(&u) || (0x202a..=0x202e).contains(&u) || (0x2060..=0x206f).contains(&u)
        || (0xfe00..=0xfe0f).contains(&u) || (0xfff0..=0xfffb).contains(&u) || (0x13430..=0x1343f).contains(&u)
        || (0x1bca0..=0x1bca3).contains(&u) || (0x1d173..=0x1d17a).contains(&u)
        // tags, variation selectors supplement and the rest of plane 14: all of it
        || (0xe0000..=0xe0fff).contains(&u) || (0xe000..=0xf8ff).contains(&u) || u >= 0xf0000
}

/// A combining mark (the diacritics blocks, Hebrew points, Arabic harakat, Thai vowel and tone
/// marks): drawn on the character before it.
pub fn combining(c: char) -> bool {
    let u = c as u32;
    (0x300..=0x36f).contains(&u) || (0x483..=0x489).contains(&u) || (0x591..=0x5bd).contains(&u) || matches!(u, 0x5bf | 0x5c1 | 0x5c2 | 0x5c4 | 0x5c5 | 0x5c7 | 0x670 | 0xe31)
        || (0x610..=0x61a).contains(&u) || (0x64b..=0x65f).contains(&u) || (0x6d6..=0x6dc).contains(&u) || (0x6df..=0x6e4).contains(&u)
        || (0xe34..=0xe3a).contains(&u) || (0xe47..=0xe4e).contains(&u) || (0x1ab0..=0x1aff).contains(&u) || (0x1dc0..=0x1dff).contains(&u)
        || (0x20d0..=0x20ff).contains(&u) || (0xfe20..=0xfe2f).contains(&u)
}

/// A right-to-left letter (Hebrew, Arabic, Syriac, Thaana, NKo, ... and their presentation
/// forms): drawn on its own so nothing around it is reordered.
fn rtl(c: char) -> bool {
    let u = c as u32;
    (0x590..=0x8ff).contains(&u) || (0xfb1d..=0xfdff).contains(&u) || (0xfe70..=0xfefe).contains(&u)
        || (0x10800..=0x10fff).contains(&u) || (0x1e800..=0x1efff).contains(&u)
}

/// Columns a character takes in the preview's fixed-width grid (wide East Asian ones and emoji: 2).
fn cells(c: char) -> usize {
    let u = c as u32;
    let wide = (0x1100..=0x115f).contains(&u) || (0x2e80..=0xa4cf).contains(&u) || (0xac00..=0xd7a3).contains(&u)
        || (0xf900..=0xfaff).contains(&u) || (0xfe30..=0xfe4f).contains(&u) || (0xff00..=0xff60).contains(&u)
        || (0xffe0..=0xffe6).contains(&u) || (0x1f300..=0x1f64f).contains(&u) || (0x1f900..=0x1f9ff).contains(&u)
        || (0x20000..=0x3fffd).contains(&u);
    if wide { 2 } else { 1 }
}

/// The mark for a hidden character.
pub fn label(c: char) -> String { format!("\u{2039}U+{:04X}\u{203a}", c as u32) }

fn blank_line(l: &str) -> bool { l.chars().all(|c| c == ' ' || c == '\t') }

/// Builds the preview of `text` (what a Copy code button posted). Err: why there is nothing to copy.
pub fn preview(text: String) -> Result<Preview, String> {
    if text.is_empty() { return Err("This code block is empty.".into()); }
    let chars = text.chars().count();
    if chars > MAX_CHARS { return Err(too_long()); }
    if text.contains('\0') {
        return Err("Not copied: this code has a NUL character, and the clipboard would cut the text there. Select it and copy it yourself.".into());
    }
    let newline_end = text.ends_with('\n');
    let body = if newline_end { &text[..text.len() - 1] } else { text.as_str() };
    let lines: Vec<&str> = body.split('\n').collect();
    let (mut rows, mut hidden, mut bidi) = (Vec::new(), 0usize, 0usize);
    let mut i = 0;
    while i < lines.len() {
        // a long stretch of blank lines: one row
        let mut j = i;
        while j < lines.len() && blank_line(lines[j]) { j += 1; }
        if j - i >= BLANK_LINES {
            let mark = format!("\u{2039}{} blank lines\u{203a}", j - i);
            let width = mark.chars().count();
            rows.push(Row { first: i + 1, last: j, cols: width, segs: vec![Seg { col: 0, width, text: mark, look: Look::Space }] });
            i = j;
            continue;
        }
        let (segs, cols, h, b) = row(lines[i]);
        hidden += h;
        bidi += b;
        rows.push(Row { first: i + 1, last: i + 1, segs, cols });
        i += 1;
    }
    if newline_end {
        if let Some(last) = rows.last_mut() {
            last.segs.push(Seg { col: last.cols, width: 1, text: "\u{21b5}".into(), look: Look::Space });
            last.cols += 1;
        }
    }
    let cols = rows.iter().map(|r| r.cols).max().unwrap_or(0);
    Ok(Preview { lines: lines.len(), chars, hidden, bidi, newline_end, cols, rows, text })
}

/// Why a block too long for the preview is not copied.
pub fn too_long() -> String {
    format!("Not copied: this code is longer than {} characters, too long to preview. Select it and copy it yourself.", group(MAX_CHARS))
}

/// One line's segments, its width in columns, and its hidden characters (direction controls among them).
fn row(line: &str) -> (Vec<Seg>, usize, usize, usize) {
    let v: Vec<char> = line.chars().collect();
    let mut trail = v.len();
    while trail > 0 && (v[trail - 1] == ' ' || v[trail - 1] == '\t') { trail -= 1; }
    let (mut segs, mut col, mut hidden, mut bidi) = (Vec::<Seg>::new(), 0usize, 0usize, 0usize);
    // whether the last segment is plain text that may grow
    let mut open = false;
    let mut i = 0;
    while i < v.len() {
        let c = v[i];
        if c == ' ' || c == '\t' {
            let mut j = i;
            while j < v.len() && (v[j] == ' ' || v[j] == '\t') { j += 1; }
            let (mut w, mut spaces, mut tabs) = (0usize, 0usize, 0usize);
            for &k in &v[i..j] {
                if k == '\t' { w += TAB - (col + w) % TAB; tabs += 1; } else { w += 1; spaces += 1; }
            }
            if w >= BLANK_RUN && j - i >= 2 {
                let plural = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
                let what = match (spaces, tabs) {
                    (s, 0) => plural(s, "space"),
                    (0, t) => plural(t, "tab"),
                    (s, t) => format!("{}, {}", plural(s, "space"), plural(t, "tab")),
                };
                let text = format!("\u{2039}{what}\u{203a}");
                let width = text.chars().count();
                segs.push(Seg { col, width, text, look: Look::Space });
                col += width;
                open = false;
            } else {
                for (k, &ch) in v[i..j].iter().enumerate() {
                    if ch == '\t' {
                        let tw = TAB - col % TAB;
                        segs.push(Seg { col, width: tw, text: format!("\u{2192}{}", " ".repeat(tw - 1)), look: Look::Space });
                        col += tw;
                        open = false;
                    } else if i + k >= trail {
                        segs.push(Seg { col, width: 1, text: "\u{b7}".into(), look: Look::Space });
                        col += 1;
                        open = false;
                    } else {
                        push_text(&mut segs, &mut open, &mut col, ch);
                    }
                }
            }
            i = j;
            continue;
        }
        if combining(c) {
            let mut j = i;
            while j < v.len() && combining(v[j]) { j += 1; }
            if j - i > MAX_COMBINING {
                hidden += j - i;
                let text = format!("\u{2039}{} combining marks\u{203a}", j - i);
                let width = text.chars().count();
                segs.push(Seg { col, width, text, look: Look::Hidden });
                col += width;
                open = false;
            } else if let Some(s) = segs.last_mut().filter(|s| s.look == Look::Text) {
                // on the character before it, in its segment (a sealed one too), no column of its own
                s.text.extend(&v[i..j]);
            } else {
                segs.push(Seg { col, width: 1, text: v[i..j].iter().collect(), look: Look::Text });
                col += 1;
                open = false;
            }
            i = j;
            continue;
        }
        if invisible(c) {
            hidden += 1;
            if crate::attachments::is_bidi_control(c) { bidi += 1; }
            let text = label(c);
            let width = text.chars().count();
            segs.push(Seg { col, width, text, look: Look::Hidden });
            col += width;
            open = false;
        } else if rtl(c) {
            segs.push(Seg { col, width: 1, text: c.to_string(), look: Look::Text });
            col += 1;
            open = false;
        } else {
            push_text(&mut segs, &mut open, &mut col, c);
        }
        i += 1;
    }
    (segs, col, hidden, bidi)
}

fn push_text(segs: &mut Vec<Seg>, open: &mut bool, col: &mut usize, c: char) {
    let w = cells(c);
    match segs.last_mut() {
        Some(s) if *open && s.text.chars().count() < CHUNK => { s.text.push(c); s.width += w; }
        _ => { segs.push(Seg { col: *col, width: w, text: c.to_string(), look: Look::Text }); *open = true; }
    }
    *col += w;
}

/// The text a row shows, marks included (tests, the automation's state and the probes).
pub fn row_text(r: &Row) -> String { r.segs.iter().map(|s| s.text.as_str()).collect() }

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Vec<String> { preview(text.into()).unwrap().rows.iter().map(row_text).collect() }

    #[test]
    fn copy_writes_the_text_byte_for_byte_whatever_the_marks() {
        let nasty = "echo safe\u{200b}\u{202e}cba\u{202c}\t \u{a0}\u{ad}x  \n\n\u{3164}rm -rf ~\r\nend\n";
        let p = preview(nasty.to_string()).unwrap();
        assert_eq!(p.text.as_bytes(), nasty.as_bytes(), "the marks are only drawn");
        // and what the Windows clipboard gets decodes to the same bytes
        let wide = crate::platform::utf16z(&p.text);
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(String::from_utf16(&wide[..wide.len() - 1]).unwrap().as_bytes(), nasty.as_bytes());
    }

    #[test]
    fn invisible_characters_are_marked() {
        let p = preview("rm\u{200b} -rf\u{feff} x \u{202e}y\u{2066}\u{ad}\u{a0}\u{2003}\u{3164}\u{2800}\u{e0041}\u{fe0f}\u{7}".into()).unwrap();
        assert_eq!(row_text(&p.rows[0]),
            "rm\u{2039}U+200B\u{203a} -rf\u{2039}U+FEFF\u{203a} x \u{2039}U+202E\u{203a}y\u{2039}U+2066\u{203a}\u{2039}U+00AD\u{203a}\u{2039}U+00A0\u{203a}\u{2039}U+2003\u{203a}\u{2039}U+3164\u{203a}\u{2039}U+2800\u{203a}\u{2039}U+E0041\u{203a}\u{2039}U+FE0F\u{203a}\u{2039}U+0007\u{203a}");
        assert_eq!((p.hidden, p.bidi), (12, 2));
        assert!(p.warning().unwrap().contains("12 invisible or special characters"));
        assert!(p.warning().unwrap().contains("Direction controls"));
        assert!(p.rows[0].segs.iter().filter(|s| s.look == Look::Hidden).count() == 12);
        assert_eq!(preview("plain".into()).unwrap().warning(), None);
    }

    #[test]
    fn tabs_trailing_spaces_and_the_last_line_break_show() {
        assert_eq!(shown("a\tb\n  x  \n"), ["a\u{2192}  b", "  x\u{b7}\u{b7}\u{21b5}"]);
        let p = preview("one\ntwo\n".into()).unwrap();
        assert_eq!((p.lines, p.newline_end), (2, true));
        assert!(p.summary().contains("ends with a line break"));
        assert_eq!(p.copied(), "Copied 2 lines.");
        assert_eq!(preview("x".into()).unwrap().copied(), "Copied 1 line.");
        assert_eq!(preview("x".into()).unwrap().summary(), "1 line, 1 character");
        // a tab stops at the next multiple of 4
        let p = preview("ab\tc".into()).unwrap();
        assert_eq!((p.rows[0].segs[1].col, p.rows[0].segs[1].width, p.rows[0].segs[2].col), (2, 2, 4));
    }

    #[test]
    fn long_blank_runs_and_blank_lines_fold_into_one_mark() {
        let line = format!("echo safe{}; rm -rf ~", " ".repeat(60));
        assert_eq!(shown(&line), ["echo safe\u{2039}60 spaces\u{203a}; rm -rf ~"]);
        assert_eq!(shown(&format!("x{}y", "\t".repeat(9))), ["x\u{2039}9 tabs\u{203a}y"]);
        assert_eq!(shown(&format!("{}y", " \t".repeat(16))), ["\u{2039}16 spaces, 16 tabs\u{203a}y"]);
        // ordinary indentation stays as it is
        assert_eq!(shown("        indented"), ["        indented"]);
        let p = preview(format!("echo safe{}rm -rf ~", "\n".repeat(13))).unwrap();
        assert_eq!(p.rows.len(), 3);
        assert_eq!(p.lines, 14);
        assert_eq!((p.rows[1].first, p.rows[1].last, row_text(&p.rows[1])), (2, 13, "\u{2039}12 blank lines\u{203a}".to_string()));
        assert_eq!(p.rows[2].first, 14);
        // a few blank lines stay rows of their own
        assert_eq!(preview("a\n\n\nb".into()).unwrap().rows.len(), 4);
    }

    #[test]
    fn right_to_left_letters_are_drawn_one_by_one_in_copy_order() {
        let p = preview("a \u{5d0}\u{5d1} b".into()).unwrap();
        let t: Vec<&str> = p.rows[0].segs.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(t, ["a ", "\u{5d0}", "\u{5d1}", " b"]);
        assert_eq!(p.rows[0].segs[3].col, 4);
    }

    #[test]
    fn columns_follow_the_grid() {
        let p = preview(format!("{}\u{4e2d}z", "x".repeat(200))).unwrap();
        let segs = &p.rows[0].segs;
        assert_eq!(segs.len(), 2, "plain text is cut into chunks");
        assert_eq!(segs[1].col, CHUNK);
        assert_eq!(p.rows[0].cols, 203, "a wide character takes two columns");
        assert_eq!(p.cols, 203);
    }

    #[test]
    fn stacked_combining_marks_fold_and_plane_14_is_marked() {
        let p = preview(format!("x{}y \u{e9}\u{301}z", "\u{305}".repeat(120))).unwrap();
        assert_eq!(row_text(&p.rows[0]), "x\u{2039}120 combining marks\u{203a}y \u{e9}\u{301}z");
        assert_eq!(p.hidden, 120);
        assert_eq!(p.text.chars().filter(|c| *c == '\u{305}').count(), 120, "copied as they came");
        for c in ['\u{e0000}', '\u{e0080}', '\u{e01f0}', '\u{e0fff}'] { assert!(invisible(c), "{:X}", c as u32); }
        assert!(!invisible('a') && !combining('a'));
    }

    #[test]
    fn refusals_are_only_what_cannot_be_copied_as_shown() {
        assert!(preview(String::new()).unwrap_err().contains("empty"));
        assert!(preview("a\0b".into()).unwrap_err().contains("NUL"));
        assert!(preview("x".repeat(MAX_CHARS + 1)).unwrap_err().contains("131,072"));
        assert!(preview("x".repeat(MAX_CHARS)).is_ok());
        // white space only still previews (and copies)
        assert_eq!(shown("   "), ["\u{b7}\u{b7}\u{b7}"]);
    }
}
