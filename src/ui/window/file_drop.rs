//! Route drops from the OS using window-client logical pixels.
use super::*;
use crate::ui::files_page::Page;
use std::path::Path;

const GUIDE: &str = "Drop files on a message you're writing, or in Files.";

#[derive(Debug, PartialEq)]
enum Destination {
    Composer,
    Parked(u64),
    NewMessage,
    Folder(String),
    Calendar,
    Contacts,
    Guide,
}

fn destination(
    view: RailItem,
    at: Option<(f32, f32)>,
    composer: Option<Rect>,
    parked: impl Iterator<Item = (u64, Rect)>,
    files: Option<&Page>,
) -> Destination {
    if composer.is_some_and(|r| at.is_none_or(|(x, y)| r.contains(x, y))) {
        return Destination::Composer;
    }
    if let Some((x, y)) = at {
        if let Some((id, _)) = parked.filter(|(_, r)| r.contains(x, y)).last() {
            return Destination::Parked(id);
        }
    }
    if view == RailItem::Files {
        return files.map_or(Destination::Guide, |page| {
            let folder = at.and_then(|(x, y)| page.upload_folder_at(x, y)).unwrap_or_else(|| page.cwd.clone());
            Destination::Folder(folder)
        });
    }
    if at.is_none() { return Destination::NewMessage; }
    match view {
        RailItem::Mail if composer.is_none() => Destination::NewMessage,
        RailItem::Calendar => Destination::Calendar,
        RailItem::Contacts => Destination::Contacts,
        _ => Destination::Guide,
    }
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case(ext))
}

fn import_paths(paths: Vec<PathBuf>, ext: &str) -> (Vec<PathBuf>, bool) {
    let total = paths.len();
    let matches: Vec<_> = paths.into_iter().filter(|path| has_extension(path, ext)).collect();
    let other = matches.len() != total;
    (matches, other)
}

impl Shell {
    pub(super) fn file_drop_ready(&self) -> bool {
        matches!(self.session, Session::Live { .. } | Session::Demo { .. })
            && !self.signed_out() && !self.account_transition_active() && !self.editor_write_pending()
            && !self.comp.quitting && !self.popups().any() && !self.composer_modal() && !self.cal_modal()
            && self.files.picker.is_none() && !self.files_has_preview()
    }

    pub(in crate::ui) fn file_hover(&mut self, cx: &mut Cx<'_, Msg>, over: bool) {
        if self.file_drop_hover != over {
            self.file_drop_hover = over;
            cx.request_redraw_all();
        }
    }

    pub(in crate::ui) fn files_dropped(&mut self, cx: &mut Cx<'_, Msg>, at: Option<(f32, f32)>, paths: Vec<PathBuf>) {
        self.file_hover(cx, false);
        if paths.is_empty() || !self.file_drop_ready() { return; }
        let frame = self.frame(cx);
        let composer = self.composer.as_ref().filter(|_| self.view == RailItem::Mail).map(|_| self.comp_area(&frame));
        let parked = self.parked_drop_hits().filter(|_| self.dock_shown());
        let target = destination(self.view, at, composer, parked, self.files.page.as_ref());
        let (mut paths, rejected) = regular_paths(paths);
        if !rejected.is_empty() {
            self.status = rejected;
            cx.request_redraw_all();
            if paths.is_empty() { return; }
            self.sync_toasts(cx);
        }
        if let Some(ext) = match target {
            Destination::Calendar => Some("ics"),
            Destination::Contacts => Some("vcf"),
            _ => None,
        } {
            let other;
            (paths, other) = import_paths(paths, ext);
            if other {
                self.status = GUIDE.into();
                if paths.is_empty() { return cx.request_redraw_all(); }
                self.sync_toasts(cx);
            }
        }
        match target {
            Destination::Composer => self.compose_attach_paths(cx, None, paths),
            Destination::Parked(id) => self.compose_attach_paths(cx, Some(id), paths),
            Destination::NewMessage => {
                self.compose_new(cx, "", "", "", "", "");
                self.compose_attach_paths(cx, None, paths);
            }
            Destination::Folder(cwd) => self.files_upload_paths(cx, cwd, paths),
            Destination::Calendar => {
                if paths.len() > 1 {
                    self.status = "Calendar reviews one file at a time.".into();
                    self.sync_toasts(cx);
                }
                if let Some(path) = paths.into_iter().next() { self.cal_import_path(path); }
            }
            Destination::Contacts => {
                if self.contacts.page.as_ref().is_some_and(|p| matches!(p.mode, crate::ui::contacts_page::Mode::View) && p.name_edit.is_none()) {
                    self.contacts_import_paths(&paths);
                } else { self.status = "Finish what you're doing in Contacts before importing.".into(); }
            }
            Destination::Guide => self.status = GUIDE.into(),
        }
        cx.request_redraw_all();
    }

    /// Inject the payload of a host drop for private-desktop probes.
    pub(super) fn file_drop_command(&mut self, cx: &mut Cx<'_, Msg>, rest: &str) -> String {
        let Some((first, rest)) = rest.split_once(' ') else { return "usage: drop-files X Y PATH|PATH or drop-files default PATH".into() };
        let (at, paths) = if first == "default" { (None, rest) } else {
            let Some((y, paths)) = rest.split_once(' ') else { return "error missing drop coordinates or files".into() };
            let (Ok(x), Ok(y)) = (first.parse::<f32>(), y.parse::<f32>()) else { return "error invalid drop coordinates".into() };
            (Some((x, y)), paths)
        };
        self.files_dropped(cx, at, paths.split('|').filter(|p| !p.is_empty()).map(PathBuf::from).collect());
        "ok".into()
    }
}

fn regular_paths(paths: Vec<PathBuf>) -> (Vec<PathBuf>, String) {
    let mut notes = Vec::new();
    let files = paths.into_iter().filter(|path| {
        let Err(e) = crate::local_file::metadata(path) else { return true };
        let note = if e.kind() == std::io::ErrorKind::InvalidInput { e.to_string() }
            else { "Could not read a dropped file.".into() };
        if !notes.contains(&note) { notes.push(note); }
        false
    }).collect();
    (files, notes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_geometry_routes_mail_drops_to_the_composer_or_parked_chip() {
        let reply = Rect::new(665.0, 40.0, 615.0, 720.0);
        let chip = Rect::new(297.0, 766.0, 160.0, 28.0);
        let route = |at, composer| destination(RailItem::Mail, at, composer, [(42, chip)].into_iter(), None);
        assert_eq!(route(Some((745.0, 420.0)), Some(reply)), Destination::Composer);
        assert_eq!(route(None, Some(reply)), Destination::Composer);
        assert_eq!(route(Some((315.0, 776.0)), Some(reply)), Destination::Parked(42));
        assert_eq!(route(Some((315.0, 100.0)), Some(reply)), Destination::Guide);
        assert_eq!(route(Some((745.0, 420.0)), None), Destination::NewMessage);
        assert_eq!(route(None, None), Destination::NewMessage);
    }

    #[test]
    fn positioned_view_imports_and_positionless_view_defaults() {
        let point = Some((600.0, 330.0));
        let route = |view, at| destination(view, at, None, std::iter::empty(), None);
        assert_eq!(route(RailItem::Calendar, point), Destination::Calendar);
        assert_eq!(route(RailItem::Contacts, point), Destination::Contacts);
        assert_eq!(route(RailItem::Calendar, None), Destination::NewMessage);
        assert_eq!(route(RailItem::Contacts, None), Destination::NewMessage);
        let mut page = Page::new(false);
        page.cwd = "current-folder".into();
        for at in [point, None] {
            assert_eq!(destination(RailItem::Files, at, None, std::iter::empty(), Some(&page)),
                Destination::Folder("current-folder".into()));
        }
    }

    #[test]
    fn batches_keep_regular_paths_and_import_only_the_matching_extension() {
        let calendar = PathBuf::from("docs/mockups/assets/team-offsite.ics");
        let (kept, note) = regular_paths(vec!["docs/mockups/assets".into(), calendar.clone()]);
        assert_eq!(kept, vec![calendar]);
        assert_eq!(note, crate::local_file::FOLDER);
        let paths = || ["a.VCF", "b.IcS", "c.ics.txt", "d.vcf"].into_iter().map(PathBuf::from).collect();
        assert_eq!(import_paths(paths(), "ics"), (vec![PathBuf::from("b.IcS")], true));
        assert_eq!(import_paths(paths(), "vcf"), (vec![PathBuf::from("a.VCF"), PathBuf::from("d.vcf")], true));
    }
}
