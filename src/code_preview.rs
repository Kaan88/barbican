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
//! - a tab: `→` up to the next measured stop of [`TAB`] cells;
//! - spaces at the end of a line: `·` each;
//! - a blank run [`BLANK_RUN`] columns wide or wider: labelled runs in order, `‹40 spaces›‹tab›`;
//! - [`BLANK_LINES`] or more identical empty, all-space or all-tab lines: one row identifying
//!   the whitespace and its count, with the line range in the gutter;
//! - zero-width characters, direction controls, the soft hyphen, the no-break space and every
//!   other space that is not U+0020, control characters (Cc) other than the tab and the line
//!   break, the other format characters (Cf), variation selectors, fillers that draw nothing
//!   (Hangul fillers, the Braille blank), line and paragraph separators and private-use
//!   characters: `‹U+202E›`, counted in the dialog's warning (direction controls apart: they
//!   change how the text reads where it is pasted);
//! - unattached combining marks, long stacks and marks that can compose or reorder under NFC:
//!   `‹+U+0301›` (with counts for consecutive identical marks);
//! - visible non-ASCII bases: the original grapheme on a tinted background. ASCII bases with
//!   combining marks keep a plain background and get an underline. Both have optional code point
//!   labels. ASCII resemblance only changes the summary;
//! - right-to-left letters are drawn one by one, in the order they are copied (no reordering);
//! - a line break at the very end (pasted into a terminal it runs the line): `↵`, and said.
//!
//! Refused: an empty block, a NUL character (Windows' clipboard text ends at the first NUL, so
//! what is pasted would not be what was shown) and more than [`MAX_CHARS`] Unicode scalar values.

use icu_normalizer::{properties::CanonicalCompositionBorrowed, ComposingNormalizerBorrowed};
use icu_properties::{props::{DefaultIgnorableCodePoint, GeneralCategory, GeneralCategoryGroup, NoncharacterCodePoint}, CodePointMapData, CodePointSetData};
use unicode_segmentation::UnicodeSegmentation;

/// Tab stops in the preview, in columns.
pub const TAB: usize = 4;
/// Blank runs at least this many columns wide are labelled by their runs of identical characters.
pub const BLANK_RUN: usize = 32;
/// At least this many blank lines in a row show as one row.
pub const BLANK_LINES: usize = 8;
/// The longest text previewed (Unicode scalar values; the page posts no more).
pub const MAX_CHARS: usize = 131_072;
/// More combining marks than this on one character show as code point labels.
pub const MAX_COMBINING: usize = 2;
/// A plain text segment is cut every so many characters (each is drawn on its own).
const CHUNK: usize = 128;

/// How a segment is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The text itself.
    Text,
    /// A tinted grapheme with a non-ASCII base.
    Unicode,
    /// An underlined grapheme with an ASCII base and non-ASCII marks.
    AsciiWithMarks,
    /// A mark for white space (a tab, a space at a line end, a long blank run, the final line break).
    Space,
    /// A tab arrow, ending at the next measured tab stop.
    Tab,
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

impl Seg {
    pub fn code_points(&self) -> String {
        use std::fmt::Write;
        let mut points = String::new();
        for c in self.text.chars().filter(|c| !c.is_ascii()) {
            let _ = write!(points, " \u{2039}U+{:04X}\u{203a}", c as u32);
        }
        points
    }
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
    /// Non-ASCII scalar values, including those with an existing invisible or whitespace mark.
    pub non_ascii: usize,
    /// Characters shown as `‹U+…›`.
    pub hidden: usize,
    /// Of those, direction controls.
    pub bidi: usize,
    pub lookalikes: bool,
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
        if self.non_ascii > 0 {
            let unit = if self.non_ascii == 1 { "character" } else { "characters" };
            s.push_str(&format!(", contains {} non-ASCII {unit}", group(self.non_ascii)));
            if self.lookalikes { s.push_str(" (some look like ASCII letters or punctuation)"); }
        }
        if self.newline_end { s.push_str(", ends with a line break (\u{21b5}: pasted into a terminal, the last line runs)"); }
        s
    }

    /// The warning about marked characters, if any.
    pub fn warning(&self) -> Option<String> {
        if self.hidden == 0 { return None; }
        let n = if self.hidden == 1 { "1 invisible or special character is".to_string() } else { format!("{} invisible or special characters are", group(self.hidden)) };
        let mut s = format!("{n} marked by code point. They are copied too.");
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
        || (!c.is_ascii() && (CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
            || CodePointSetData::new::<NoncharacterCodePoint>().contains(c)
            || matches!(CodePointMapData::<GeneralCategory>::new().get(c),
                GeneralCategory::SpaceSeparator | GeneralCategory::LineSeparator | GeneralCategory::ParagraphSeparator
                | GeneralCategory::Format | GeneralCategory::PrivateUse)
            || c == '\u{2800}' || (0x13430..=0x1343f).contains(&u)))
}

fn combining(c: char) -> bool {
    !c.is_ascii() && GeneralCategoryGroup::Mark.contains(CodePointMapData::<GeneralCategory>::new().get(c))
}

fn looks_like_ascii(c: char) -> bool {
    if c.is_ascii() { return false; }
    if matches!(c, '\u{00ad}' | '\u{02bc}' | '\u{2010}'..='\u{2015}' | '\u{2018}' | '\u{2019}'
        | '\u{201c}' | '\u{201d}' | '\u{2024}' | '\u{2025}' | '\u{2212}' | '\u{ff01}'..='\u{ff5e}') { return true; }
    let mut utf8 = [0; 4];
    let mut skeleton = unicode_security::skeleton(c.encode_utf8(&mut utf8)).peekable();
    skeleton.peek().is_some() && skeleton.all(|part| part.is_ascii_graphic())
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

fn folded_lines(lines: &[&str]) -> Option<(usize, String)> {
    let line = lines[0];
    let what = match line.as_bytes().first() {
        None => "blank lines".into(),
        Some(b' ') if line.bytes().all(|b| b == b' ') => format!("lines of spaces, {} each", line.len()),
        Some(b'\t') if line.bytes().all(|b| b == b'\t') => format!("lines with tabs, {} each", line.len()),
        _ => return None,
    };
    let count = lines.iter().take_while(|&&next| next == line).count();
    (count >= BLANK_LINES).then(|| (count, format!("\u{2039}{count} {what}\u{203a}")))
}

/// Builds the preview of `text` (what a Copy code button posted). Err: why there is nothing to copy.
pub fn preview(text: String) -> Result<Preview, String> {
    if text.is_empty() { return Err("This code block is empty.".into()); }
    let chars = text.chars().count();
    if chars > MAX_CHARS { return Err(too_long()); }
    if text.contains('\0') {
        return Err("Not copied: this code has a NUL character, and the clipboard would cut the text there. Select it and copy it yourself.".into());
    }
    let non_ascii = text.chars().filter(|c| !c.is_ascii()).count();
    let lookalikes = non_ascii > 0 && text.chars().any(looks_like_ascii);
    let newline_end = text.ends_with('\n');
    let body = if newline_end { &text[..text.len() - 1] } else { text.as_str() };
    let lines: Vec<&str> = body.split('\n').collect();
    let (mut rows, mut hidden, mut bidi) = (Vec::new(), 0usize, 0usize);
    let mut i = 0;
    while i < lines.len() {
        // a long stretch of blank lines: one row
        if let Some((count, mark)) = folded_lines(&lines[i..]) {
            let width = mark.chars().count();
            rows.push(Row { first: i + 1, last: i + count, cols: width, segs: vec![Seg { col: 0, width, text: mark, look: Look::Space }] });
            i += count;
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
    Ok(Preview { lines: lines.len(), chars, non_ascii, hidden, bidi, lookalikes, newline_end, cols, rows, text })
}

/// Why a block too long for the preview is not copied.
pub fn too_long() -> String {
    format!("Not copied: this code is longer than {} Unicode code points, too long to preview. Select it and copy it yourself.", group(MAX_CHARS))
}

fn push_mark(segs: &mut Vec<Seg>, col: &mut usize, text: String, look: Look) {
    let width = text.chars().count();
    segs.push(Seg { col: *col, width, text, look });
    *col += width;
}

fn ambiguous_marks(base: char, marks: &[char]) -> bool {
    let compose = CanonicalCompositionBorrowed::new();
    let sequence: String = std::iter::once(base).chain(marks.iter().copied()).collect();
    !ComposingNormalizerBorrowed::new_nfc().is_normalized(&sequence)
        || marks.iter().any(|&mark| compose.compose(base, mark).is_some())
}

fn mark_combining(segs: &mut Vec<Seg>, col: &mut usize, marks: &[char]) {
    for run in marks.chunk_by(|a, b| a == b) {
        let u = run[0] as u32;
        let text = if run.len() == 1 { format!("\u{2039}+U+{u:04X}\u{203a}") }
            else { format!("\u{2039}{} \u{d7} +U+{u:04X}\u{203a}", run.len()) };
        push_mark(segs, col, text, Look::Hidden);
    }
}

/// One line's segments, its width in columns, and its hidden characters (direction controls among them).
fn row(line: &str) -> (Vec<Seg>, usize, usize, usize) {
    let v: Vec<char> = line.chars().collect();
    let mut graphemes = (!line.is_ascii()).then(|| line.graphemes(true));
    let mut cluster_end = 0;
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
            let mut w = 0;
            for &k in &v[i..j] {
                w += if k == '\t' { TAB - (col + w) % TAB } else { 1 };
            }
            if w >= BLANK_RUN && j - i >= 2 {
                for run in v[i..j].chunk_by(|a, b| a == b) {
                    let unit = if run[0] == ' ' { "space" } else { "tab" };
                    let text = if run.len() == 1 { format!("\u{2039}{unit}\u{203a}") }
                        else { format!("\u{2039}{} {unit}s\u{203a}", run.len()) };
                    push_mark(&mut segs, &mut col, text, Look::Space);
                }
                open = false;
            } else {
                for (k, &ch) in v[i..j].iter().enumerate() {
                    if ch == '\t' {
                        let tw = TAB - col % TAB;
                        segs.push(Seg { col, width: tw, text: "\u{2192}".into(), look: Look::Tab });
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
        if invisible(c) {
            hidden += 1;
            if crate::attachments::is_bidi_control(c) { bidi += 1; }
            push_mark(&mut segs, &mut col, label(c), Look::Hidden);
            open = false;
        } else if combining(c) {
            // An unattached mark, or a stack too tall to keep in the line box.
            let mut j = i + 1;
            while j < v.len() && combining(v[j]) && !invisible(v[j]) { j += 1; }
            hidden += j - i;
            mark_combining(&mut segs, &mut col, &v[i..j]);
            open = false;
            i = j;
            continue;
        } else {
            if let Some(graphemes) = &mut graphemes {
                while cluster_end <= i { cluster_end += graphemes.next().unwrap().chars().count(); }
            } else {
                cluster_end = i + 1;
            }
            let mut j = i + 1 + v[i + 1..cluster_end].iter().take_while(|&&ch| !invisible(ch)).count();
            if v[i + 1..j].chunk_by(|&a, &b| combining(a) == combining(b))
                .any(|run| combining(run[0]) && run.len() > MAX_COMBINING) { j = i + 1; }
            if c.is_ascii() && j == i + 1 {
                push_text(&mut segs, &mut open, &mut col, c);
            } else {
                // Keep a visible grapheme together for shaping, while isolating it from ASCII
                // text and from bidi reordering around it. Marks for invisibles still split it.
                let text: String = v[i..j].iter().collect();
                let width = if rtl(c) { 1 } else { cells(c) };
                let ambiguous = !ComposingNormalizerBorrowed::new_nfc().is_normalized(&text)
                    || (j > i + 1 && v[i + 1..j].iter().copied().all(combining) && ambiguous_marks(c, &v[i + 1..j]));
                let look = if c.is_ascii() { Look::AsciiWithMarks } else { Look::Unicode };
                segs.push(Seg { col, width, text, look });
                col += width;
                if ambiguous && j > i + 1 {
                    hidden += j - i - 1;
                    mark_combining(&mut segs, &mut col, &v[i + 1..j]);
                } else if ambiguous {
                    hidden += 1;
                    push_mark(&mut segs, &mut col, label(c), Look::Hidden);
                }
                open = false;
            }
            i = j;
            continue;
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
        assert_eq!(shown("a\tb\n  x  \n"), ["a\u{2192}b", "  x\u{b7}\u{b7}\u{21b5}"]);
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
        assert_eq!(shown(&format!("{}\ty", " ".repeat(32))), ["\u{2039}32 spaces\u{203a}\u{2039}tab\u{203a}y"]);
        assert_eq!(shown(&format!("\t{}y", " ".repeat(32))), ["\u{2039}tab\u{203a}\u{2039}32 spaces\u{203a}y"]);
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
    fn blank_line_folds_preserve_the_character_and_count_on_every_line() {
        let p = preview(format!("x\n{}{}{}{}{}y", "\n".repeat(8), " \n".repeat(8),
            "  \n".repeat(8), "\t\n".repeat(8), " \t\n\t \n".repeat(4))).unwrap();
        assert_eq!(p.rows.len(), 14);
        assert_eq!(p.rows[1..5].iter().map(row_text).collect::<Vec<_>>(), [
            "\u{2039}8 blank lines\u{203a}", "\u{2039}8 lines of spaces, 1 each\u{203a}",
            "\u{2039}8 lines of spaces, 2 each\u{203a}", "\u{2039}8 lines with tabs, 1 each\u{203a}",
        ]);
        assert_eq!(row_text(&p.rows[5]), "\u{b7}\u{2192}");
        assert_eq!(row_text(&p.rows[6]), "\u{2192}\u{b7}");
    }

    fn assert_invisible_run(codes: impl IntoIterator<Item = u32>) {
        for u in codes {
            let c = char::from_u32(u).unwrap();
            let text = format!("a\u{035c}{c}\u{035c}z");
            let p = preview(text.clone()).unwrap();
            assert_eq!(p.text, text);
            assert!(p.rows[0].segs.iter().any(|s| s.look == Look::Hidden && s.text == label(c)), "U+{u:04X}");
        }
    }

    #[test]
    fn grapheme_joiner_is_marked_inside_a_combining_run() { assert_invisible_run([0x034f]); }

    #[test]
    fn variation_selectors_are_marked() {
        assert_invisible_run((0x180b..=0x180f).chain(0xfe00..=0xfe0f).chain(0xe0100..=0xe01ef));
    }

    #[test]
    fn join_controls_and_invisible_operators_are_marked() {
        assert_invisible_run((0x200c..=0x200d).chain(0x2060..=0x2064));
    }

    #[test]
    fn hangul_fillers_are_marked() { assert_invisible_run([0x115f, 0x1160, 0x3164, 0xffa0]); }

    #[test]
    fn noncharacters_are_marked() { assert_invisible_run([0xfdd0, 0xffff, 0xffffe, 0x10ffff]); }

    #[test]
    fn ascii_lookalike_punctuation_and_fullwidth_forms_are_marked() {
        let codes = (0x2010..=0x2015).chain(0xff01..=0xff5e)
            .chain([0x2212, 0xad, 0x2018, 0x2019, 0x201c, 0x201d, 0x2024, 0x2025, 0x2bc]);
        for u in codes {
            let c = char::from_u32(u).unwrap();
            let text = format!("a{c}b");
            let p = preview(text.clone()).unwrap();
            assert_eq!(p.text, text);
            let glyph = &p.rows[0].segs[1];
            if c == '\u{00ad}' {
                assert_eq!((glyph.look, glyph.text.clone()), (Look::Hidden, label(c)));
            } else {
                assert_eq!((glyph.look, glyph.text.as_str()), (Look::Unicode, c.encode_utf8(&mut [0; 4]) as &str));
            }
            assert!(p.summary().contains("some look like ASCII letters or punctuation"));
        }
    }

    #[test]
    fn ascii_operator_skeletons_trigger_the_lookalike_summary() {
        for c in ['\u{02c3}', '\u{2215}', '\u{ff5c}', '\u{0589}', '\u{037e}'] {
            let text = format!("x {c} y");
            let p = preview(text.clone()).unwrap();
            assert_eq!(p.text, text);
            assert!(p.lookalikes, "U+{:04X}", c as u32);
            assert!(p.summary().contains("some look like ASCII letters or punctuation"));
        }
        assert!(!preview("x > / | : ; y".into()).unwrap().lookalikes);
    }

    #[test]
    fn combining_marks_preserve_the_base_scalars_preview_styles() {
        let text = ".\\l\u{0304}\u{0196}\u{0304}.ps1\n.\\\u{0196}\u{0304}l\u{0304}.ps1";
        let p = preview(text.into()).unwrap();
        assert_eq!(p.text, text);
        assert_eq!(p.non_ascii, 6);
        for (r, line) in p.rows.iter().zip(text.lines()) { assert_eq!(row_text(r), line); }
        let first = &p.rows[0].segs;
        let second = &p.rows[1].segs;
        assert_eq!((first[1].look, first[2].look), (Look::AsciiWithMarks, Look::Unicode));
        assert_eq!((second[1].look, second[2].look), (Look::Unicode, Look::AsciiWithMarks));
        assert_eq!(first[1].code_points(), " ‹U+0304›");
        assert_eq!(first[2].code_points(), " ‹U+0196› ‹U+0304›");
    }

    #[test]
    fn cyrillic_and_greek_letters_are_marked_within_a_latin_token() {
        let text = "g\u{0435}t \u{0430}\u{043e}_value \u{03bf}pt tea\u{03b1}m";
        let p = preview(text.into()).unwrap();
        assert_eq!(p.text, text);
        assert_eq!(row_text(&p.rows[0]), text);
        assert_eq!(p.rows[0].segs.iter().filter(|s| s.look == Look::Unicode).count(), 5);
        assert!(p.lookalikes);
        let separated = "café = \u{0430}\u{043e} + \u{03b1}\u{03bf} + ascii";
        assert_eq!(shown(separated), [separated]);
        assert!(preview(separated.into()).unwrap().warning().is_none());
    }

    #[test]
    fn latin_iota_in_a_path_keeps_its_glyph_and_gets_the_ascii_warning() {
        let path = ".\\\u{0196}ist.ps1";
        let p = preview(path.into()).unwrap();
        assert_eq!(p.text, path);
        assert_eq!(row_text(&p.rows[0]), path);
        let seg = &p.rows[0].segs[1];
        assert_eq!((seg.look, seg.text.as_str()), (Look::Unicode, "\u{0196}"));
        assert_eq!(seg.code_points(), " ‹U+0196›");
        assert!(p.summary().contains("contains 1 non-ASCII character (some look like ASCII letters"));
    }

    #[test]
    fn greek_only_filename_stem_is_tinted_and_gets_the_ascii_warning() {
        let name = "\u{03a1}\u{0391}\u{03a5}.ps1";
        let p = preview(name.into()).unwrap();
        assert_eq!(p.text, name);
        assert_eq!(row_text(&p.rows[0]), name);
        let segs = &p.rows[0].segs;
        assert!(segs[..3].iter().all(|s| s.look == Look::Unicode));
        assert_eq!(segs[3].look, Look::Text);
        assert!(p.summary().contains("contains 3 non-ASCII characters (some look like ASCII letters"));
    }

    #[test]
    fn turkish_comments_remain_readable() {
        let comment = "// Türkçe: görüş, şüphe";
        let p = preview(comment.into()).unwrap();
        assert_eq!(p.text, comment);
        assert_eq!(row_text(&p.rows[0]), comment);
        assert_eq!(p.rows[0].segs.iter().filter(|s| s.look == Look::Unicode).count(), 7);
        assert!(p.summary().contains("contains 7 non-ASCII characters"));
        assert!(!p.lookalikes);
    }

    #[test]
    fn cjk_comments_keep_each_wide_glyph() {
        let comment = "// 输出中文";
        let p = preview(comment.into()).unwrap();
        assert_eq!(p.text, comment);
        assert_eq!(row_text(&p.rows[0]), comment);
        assert!(p.rows[0].segs[1..].iter().all(|s| s.look == Look::Unicode && s.width == 2));
        assert!(p.summary().contains("contains 4 non-ASCII characters"));
        assert!(!p.lookalikes);
    }

    #[test]
    fn canonically_equivalent_spellings_have_distinct_visible_marks() {
        assert_eq!(shown("\u{e9}\ne\u{301}"), ["\u{e9}", "e\u{301}\u{2039}+U+0301\u{203a}"]);
        assert_eq!(shown("e\u{305}\u{301}"), ["e\u{305}\u{301}\u{2039}+U+0305\u{203a}\u{2039}+U+0301\u{203a}"]);
        assert_eq!(shown("x\u{0315}\u{0300}"), ["x\u{0315}\u{0300}\u{2039}+U+0315\u{203a}\u{2039}+U+0300\u{203a}"]);
        assert_eq!(shown("\u{0301}\nx\u{0301}"), ["\u{2039}+U+0301\u{203a}", "x\u{0301}"]);
        assert_eq!(shown("\u{1100}\u{1161}\n\u{ac00}"), ["\u{1100}\u{1161}\u{2039}+U+1161\u{203a}", "\u{ac00}"]);
        assert_eq!(shown("\u{212b}\n\u{c5}"), ["\u{212b}\u{2039}U+212B\u{203a}", "\u{c5}"]);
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
        assert_eq!(segs.len(), 4, "plain text is chunked up to the tinted glyph");
        assert_eq!(segs[1].col, CHUNK);
        assert_eq!(p.rows[0].cols, 203, "a wide character takes two columns");
        assert_eq!(p.cols, 203);
    }

    #[test]
    fn stacked_combining_marks_fold_and_plane_14_is_marked() {
        let p = preview(format!("x{}y", "\u{305}".repeat(120))).unwrap();
        assert_eq!(row_text(&p.rows[0]), "x\u{2039}120 \u{d7} +U+0305\u{203a}y");
        assert_eq!(p.hidden, 120);
        assert_eq!(p.text.chars().filter(|c| *c == '\u{305}').count(), 120, "copied as they came");
        assert_eq!(shown("x\u{305}\u{305}\u{306}"), ["x\u{2039}2 \u{d7} +U+0305\u{203a}\u{2039}+U+0306\u{203a}"]);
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

    #[test]
    fn the_limit_counts_unicode_scalars_including_supplementary_characters() {
        let text = "\u{1f680}".repeat(MAX_CHARS);
        assert_eq!(preview(text.clone()).unwrap().chars, MAX_CHARS);
        assert!(preview(text + "a").unwrap_err().contains("131,072"));
    }
}
