use super::*;
use crate::shared_mail::{self as shared, Account};

#[derive(Default)]
pub(super) struct SharedMailView {
    loading: bool,
    /// A second request waits behind the current one; true asks for a fresh Session.
    again: Option<bool>,
}

impl Shell {
    pub(super) fn shared_reset(&mut self) {
        shared::clear();
        self.shared_mail = SharedMailView::default();
    }

    pub(super) fn shared_install_demo(&mut self, login: &str, account: usize) {
        if !demo::mockups() || !settings::bool_pref("demo.sharedMail", false) { return; }
        let folder = |id: &str, name: &str, role: &str, count: u64| json!({
            "id": id, "name": name, "role": role, "totalEmails": count, "unreadEmails": count.min(2),
        });
        shared::install(format!("demo{account}"), login.to_string(), vec![
            Account { id: "studio".into(), name: "Studio".into(), error: None, boxes: vec![
                folder("inbox", "Inbox", "inbox", 4), folder("briefs", "Briefs", "", 2), folder("drafts", "Drafts", "drafts", 0),
            ] },
            Account { id: "travel".into(), name: "Travel desk".into(), error: None, boxes: vec![folder("inbox", "Inbox", "inbox", 1)] },
        ]);
    }

    pub(super) fn shared_refresh(&mut self, rediscover: bool) {
        let Session::Live { client } = &self.session else { return };
        if self.shared_mail.loading {
            self.shared_mail.again = Some(rediscover || self.shared_mail.again.unwrap_or(false));
            return;
        }
        self.shared_mail.loading = true;
        let (client, login) = (client.clone(), client.login_key().to_owned());
        std::thread::spawn(move || {
            let result = shared::fetch(&client, rediscover);
            post::hop(move |sh, cx| {
                if !sh.is_live(&client) { return; }
                sh.shared_mail.loading = false;
                if let Ok(accounts) = result {
                    let changed = shared::install(client.state_key(), login, accounts);
                    sh.folders_changed(cx);
                    if changed {
                        if let Some(page) = sh.settings_page.as_mut().filter(|p| p.tab_id() == "appearance") { page.load(); }
                    }
                }
                if let Some(again) = sh.shared_mail.again.take() { sh.shared_refresh(again); }
            });
        });
    }

    pub(super) fn shared_setting(&mut self, cx: &mut Cx<'_, Msg>, key: &str) {
        shared::change(key);
        if let Some(page) = self.settings_page.as_mut().filter(|p| p.tab_id() == "appearance") { page.load(); }
        self.folders_changed(cx);
        if self.open.as_deref() == Some(shared::ALL_MAIL) { self.reload_list(); }
    }

    pub(super) fn shared_has_open(&self) -> bool {
        self.open.as_deref().is_some_and(shared::is_shared)
    }
}
