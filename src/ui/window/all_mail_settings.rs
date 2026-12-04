use super::*;
use crate::shared_mail as shared;

impl Shell {
    pub(super) fn all_mail_setting(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        shared::change(key);
        if let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == "account") { page.load(); }
        self.folders_changed(cx);
        if self.open.as_deref() == Some(shared::ALL_MAIL) { self.reload_list(); }
    }
}
