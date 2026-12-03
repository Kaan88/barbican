//! The composer's spelling snapshot. Only the worker talks to the dictionary.
use mdshared_ui::{gfx::{Painter, Rect, Rgb}, textarea::{Area, TextArea}};
use std::{ops::Range, sync::{Arc, Condvar, Mutex, OnceLock}};

pub const TIMER: &str = "mdmail.compose.spelling";
pub const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(180);

type Revision = (u64, u64);

#[derive(Default, Clone)]
pub struct Checked {
    pub text: Arc<str>,
    pub issues: Arc<[Range<usize>]>,
    pub revision: Revision,
}

#[derive(Default)]
pub struct Spelling {
    pub wanted: Checked,
    pub checked: Checked,
    body_revision: u64,
    wanted_body: Option<u64>,
    views: std::collections::VecDeque<(View, Vec<Mark>)>,
    last_band: Range<usize>,
}

pub(super) type Scrollbars = (Option<(Rect, Rect)>, Option<(Rect, Rect)>);

#[derive(PartialEq)]
struct View {
    area: Rect,
    size: f32,
    scale: f32,
    bars: Scrollbars,
}

struct Mark {
    issue: usize,
    rect: Rect,
    underline: Rect,
    path: Vec<(f32, f32)>,
}

type Job = Box<dyn FnOnce() + Send>;
type Queue = (Mutex<Option<Job>>, Condvar);

/// At most one waiting check. New input replaces a queued check from the same window.
pub fn submit(job: impl FnOnce() + Send + 'static) {
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let queue: Arc<Queue> = Arc::default();
        let worker = queue.clone();
        std::thread::spawn(move || loop {
            let mut slot = worker.0.lock().unwrap_or_else(|e| e.into_inner());
            while slot.is_none() { slot = worker.1.wait(slot).unwrap_or_else(|e| e.into_inner()); }
            let job = slot.take().unwrap();
            drop(slot);
            job();
        });
        queue
    });
    *queue.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(job));
    queue.1.notify_one();
}

impl Spelling {
    pub fn want(&mut self) -> bool {
        let revision = crate::rte::spell::revision();
        if self.wanted_body == Some(self.body_revision) && self.wanted.revision == revision { return false; }
        self.wanted_body = Some(self.body_revision);
        self.wanted = Checked { revision, ..Checked::default() };
        self.invalidate();
        true
    }

    pub fn snapshot(&mut self, text: &str) -> Checked {
        self.wanted.text = Arc::from(text);
        self.wanted.clone()
    }

    pub fn accept(&mut self, result: Checked) -> bool {
        if !self.matches(&result) { return false; }
        self.checked = result;
        self.invalidate();
        true
    }

    pub fn matches(&self, result: &Checked) -> bool {
        self.wanted_body == Some(self.body_revision) && self.wanted.revision == result.revision
            && Arc::ptr_eq(&self.wanted.text, &result.text)
    }

    pub fn rearm(&mut self) { self.wanted_body = None; }

    pub fn body_changed(&mut self) { self.body_revision = self.body_revision.wrapping_add(1); }

    fn invalidate(&mut self) { self.views.clear(); }

    pub fn pending(&self) -> bool { !self.matches(&self.checked) }

    pub fn issues(&self) -> &[Range<usize>] {
        if self.matches(&self.checked) { &self.checked.issues } else { &[] }
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Range<usize>> {
        let hit = self.views.front()?.1.iter().find(|m| m.rect.contains(x, y))?;
        self.issues().get(hit.issue).cloned()
    }

    pub fn draw(&mut self, p: &mut Painter, body: &mut TextArea, area: Area, bars: Scrollbars, ink: Rgb) {
        if body.preedit().is_some() || self.issues().is_empty() { return; }
        let view = View { area: area.rect, size: area.size, scale: p.scale, bars };
        let existing = self.views.iter().position(|(key, _)| *key == view);
        match existing {
            Some(0) => {}
            Some(i) => {
                if let Some(view) = self.views.remove(i) { self.views.push_front(view); }
            }
            None => {
                let mut marks = Vec::new();
                let issues = self.checked.issues.as_ref();
                let band = visible_issues(p, body, area, issues, &self.last_band);
                for i in band.clone() { collect_word(p, body, area, i, issues[i].clone(), &mut marks); }
                self.last_band = band;
                self.views.push_front((view, marks));
                self.views.truncate(4);
            }
        }
        let clip = p.clip(area.rect);
        for mark in &self.views[0].1 {
            let (left, top, right, bottom) = p.dev_rect(mark.underline);
            if left < clip.2 && top < clip.3 && right > clip.0 && bottom > clip.1 {
                p.polygon(&mark.path, ink);
            }
        }
        p.restore(clip);
    }
}

/// Use one word's geometry to classify its line, even in a long wrapped paragraph.
/// The toolkit returns no geometry at all for a completely offscreen paragraph.
/// In that case test the remaining portion of the search for visible text.
fn visible_issues(p: &mut Painter, body: &mut TextArea, area: Area, issues: &[Range<usize>], previous: &Range<usize>) -> Range<usize> {
    visible_issue_band(issues, previous, area.rect, |range| body.range_rects(p.gfx, area, range))
}

fn visible_issue_band(issues: &[Range<usize>], previous: &Range<usize>, view: Rect, mut rects: impl FnMut(Range<usize>) -> Vec<Rect>) -> Range<usize> {
    let top = view.y;
    let bottom = view.bottom();
    let intersects = |r: &Rect| r.bottom() > top && r.y < bottom;
    let start = partition_near(issues.len(), previous.start, |i, rest| {
        let rs = rects(issues[i].clone());
        if rs.is_empty() {
            !rects(issues[rest.start].start..issues[i].end).iter().any(intersects)
        } else { rs.iter().all(|r| r.bottom() <= top) }
    });
    let end = partition_near(issues.len(), previous.end, |i, rest| {
        let rs = rects(issues[i].clone());
        if rs.is_empty() {
            rects(issues[i].start..issues[rest.end - 1].end).iter().any(intersects)
        } else { rs.iter().any(|r| r.y < bottom) }
    });
    start..end
}

/// An edit usually leaves either edge in the same place. Confirm each old
/// edge before probing farther, since the toolkit reshapes a paragraph for
/// each range request.
fn partition_near(len: usize, previous: usize, mut before_edge: impl FnMut(usize, Range<usize>) -> bool) -> usize {
    let hint = previous.min(len);
    let mut start = 0;
    let mut end = len;
    if hint > 0 && !before_edge(hint - 1, start..end) {
        end = hint - 1;
    } else if hint < len && before_edge(hint, start..end) {
        start = hint + 1;
    } else {
        return hint;
    }
    while start < end {
        let middle = start + (end - start) / 2;
        if before_edge(middle, start..end) { start = middle + 1; } else { end = middle; }
    }
    start
}

fn collect_word(p: &mut Painter, body: &mut TextArea, area: Area, issue: usize, range: Range<usize>, out: &mut Vec<Mark>) {
    for rect in body.range_rects(p.gfx, area, range) {
        if rect.bottom() <= area.rect.y || rect.y >= area.rect.bottom() { continue; }
        let px = p.px();
        let left = rect.x.max(area.rect.x);
        let right = rect.right().min(area.rect.right());
        if right <= left { continue; }
        let text_height = (area.size * 1.33).min(rect.h);
        let y = ((rect.y + (rect.h + text_height) / 2.0) / px).round() * px;
        let steps = ((right - left) / (2.0 * px)).ceil().max(1.0) as usize;
        let point = |i: usize| (left + (right - left) * i as f32 / steps as f32, y + (i % 2) as f32 * 1.5 * px);
        let mut path: Vec<_> = (0..=steps).map(point).collect();
        path.extend((0..=steps).rev().map(|i| { let (x, y) = point(i); (x, y + 1.6 * px) }));
        let underline = Rect::new(left, y, right - left, 3.2 * px);
        out.push(Mark { issue, rect, underline, path });
    }
}

const CONTEXT: usize = 256;
const CHUNK: usize = 2048;

/// Use whitespace near the edit, and a paragraph edge if it is closer. Very long
/// paragraphs are rechecked only locally. Previous ranges outside that region survive.
fn context_start(text: &str, at: usize) -> usize {
    let floor = text.floor_char_boundary(at.saturating_sub(CONTEXT));
    let head = &text[floor..at];
    if let Some(i) = head.rfind('\n') { return floor + i + 1; }
    if floor == 0 { return 0; }
    head.find(char::is_whitespace).map(|i| floor + i)
        .or_else(|| text[..floor].rfind(char::is_whitespace)).unwrap_or(0)
}

fn context_end(text: &str, at: usize) -> usize {
    let ceiling = text.ceil_char_boundary((at + CONTEXT).min(text.len()));
    let tail = &text[at..ceiling];
    if let Some(i) = tail.find('\n') { return at + i; }
    if ceiling == text.len() { return ceiling; }
    tail.rfind(char::is_whitespace).map(|i| at + i)
        .or_else(|| text[ceiling..].find(char::is_whitespace).map(|i| ceiling + i)).unwrap_or(text.len())
}

fn check_region(text: &str, check: &mut impl FnMut(&str) -> Vec<(usize, usize)>) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut offset = 0;
    for line in text.split('\n') {
        let mut rest = line;
        let mut start = offset;
        while !rest.is_empty() {
            let cut = if rest.len() <= CHUNK { rest.len() } else {
                let limit = rest.floor_char_boundary(CHUNK);
                rest[..limit].rfind(char::is_whitespace).filter(|i| *i > 0).unwrap_or_else(|| {
                    rest[limit..].find(char::is_whitespace).map_or(rest.len(), |i| limit + i)
                })
            };
            if cut <= CHUNK {
                result.extend(check(&rest[..cut]).into_iter().map(|(a,b)| start + a..start + b));
            }
            let next = rest[cut..].trim_start_matches(char::is_whitespace);
            start += rest.len() - next.len();
            rest = next;
        }
        offset += line.len() + 1;
    }
    result
}

fn update(before: &Checked, next: &mut Checked, mut check: impl FnMut(&str) -> Vec<(usize, usize)>) {
    let text = next.text.as_ref();
    if before.revision != next.revision || before.text.is_empty() {
        next.issues = check_region(text, &mut check).into();
        return;
    }
    if before.text == next.text {
        next.issues = before.issues.clone();
        return;
    }
    let (start, old_end, new_end) = crate::rte::quote::edit_region(&before.text, text);
    let from = context_start(text, start);
    let to = context_end(text, new_end);
    let old_to = old_end + (to - new_end);
    let left = before.issues.partition_point(|r| r.end <= from);
    let right = before.issues.partition_point(|r| r.start < old_to);
    let mut issues = before.issues[..left].to_vec();
    issues.extend(check_region(&text[from..to], &mut check).into_iter().map(|r| from + r.start..from + r.end));
    issues.extend(before.issues[right..].iter().map(|r| {
        (r.start - old_to + to)..(r.end - old_to + to)
    }));
    next.issues = issues.into();
}

pub fn check(before: &Checked, mut next: Checked) -> Checked {
    if crate::settings::bool_pref("spellCheck", true) { update(before, &mut next, crate::rte::spell::misspelled); }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_edges_are_found_with_any_previous_position() {
        for hint in 0..=10 {
            for edge in 0..=9 {
                assert_eq!(partition_near(9, hint, |i, search| { assert!(search.contains(&i)); i < edge }), edge);
            }
        }
    }

    #[test]
    fn a_view_inside_one_wrapped_paragraph_skips_entire_offscreen_paragraphs() {
        let issues: Vec<_> = (0..10).map(|i| (i * 5)..(i * 5 + 4)).collect();
        let viewport = Rect::new(0.0, 40.0, 200.0, 25.0);
        // The toolkit reports geometry for lines of the intersecting paragraph,
        // including its offscreen lines, and none for the paragraphs before and after.
        for hint in [0..1, 3..4, 8..10] {
            let band = visible_issue_band(&issues, &hint, viewport, |range| {
                (2..8).filter(|i| range.start < issues[*i].end && issues[*i].start < range.end)
                    .map(|i| Rect::new(0.0, i as f32 * 10.0, 20.0, 10.0)).collect()
            });
            assert_eq!(band, 4..7);
        }
    }

    #[test]
    fn a_long_paragraph_edit_rechecks_only_surrounding_words() {
        let original = "mispelled correctly ".repeat(6_000);
        let mut old = Checked { text: Arc::from(original.as_str()), ..Default::default() };
        let checker = |s: &str| s.match_indices("mispelled").map(|(i, word)| (i, i + word.len())).collect();
        update(&Checked::default(), &mut old, checker);
        let at = 3_000 * "mispelled correctly ".len();
        let mut changed = original.clone();
        changed.replace_range(at..at + "mispelled".len(), "misspelled");
        let mut new = Checked { text: Arc::from(changed.as_str()), ..Default::default() };
        let mut checked = 0;
        update(&old, &mut new, |s| { checked += s.len(); checker(s) });
        assert!(checked < 600, "checked {checked} bytes of a long paragraph");
        assert_eq!(new.issues.len(), 5_999);
        assert!(new.issues.iter().all(|r| &new.text[r.clone()] == "mispelled"));
    }
}
