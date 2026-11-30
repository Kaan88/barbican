//! The sign-in screen (the mockups' shell-sign-in; the old app's form): email, the server (found
//! from the email's domain when left empty, as JMAP's `/.well-known/jmap` discovery does),
//! password with a show button, an optional code from an authenticator app, "Remember me",
//! Sign in, and single sign-on in the browser. The model here holds the fields and decides what
//! a press asks for (`Attempt`); the window runs the attempt on a worker through the real
//! transport (`app::sign_in_form` / `app::sign_in_sso`), or the demo's made-up one, and hands
//! the answer back with `landed`. Nothing here talks to a server, so tests run it with a fake.
//!
//! Not built: "Sign in with an access token" (the old app had no token sign-in; the mockup's
//! link waits for one).
use super::icons;
use super::metrics::Metrics;
use mdshared_ui::controls::checkbox::{self, State};
use mdshared_ui::controls::field::FramedField;
use mdshared_ui::controls::ChoiceLook;
use mdshared_ui::gfx::{Face, Painter, Rect};
use mdshared_ui::textfield::FieldInput;
use mdshared_ui::theme::Palette;

/// The form's fields, in Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field { Email, Server, Password, Code }

impl Field {
    pub const ALL: [Field; 4] = [Field::Email, Field::Server, Field::Password, Field::Code];
}

/// The other things on the form that take a press or the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part { Field(Field), ShowPassword, Remember, SignIn, Sso, CodeLink, Cancel, Retry }

/// What a press of Sign in (or single sign-on) asks the transport for.
#[derive(Clone, PartialEq, Eq)]
pub enum Attempt {
    /// `discover`: the server was not typed but taken from the email's domain, so it is probed
    /// (without credentials) before the password goes anywhere.
    Form { server: String, user: String, pass: String, totp: String, remember: bool, discover: bool },
    Sso { server: String, user: String, remember: bool },
}

// the password and the code are not printed
impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Attempt::Form { server, user, remember, discover, .. } => f.debug_struct("Form")
                .field("server", server).field("user", user).field("pass", &"<hidden>").field("totp", &"<hidden>")
                .field("remember", remember).field("discover", discover).finish(),
            Attempt::Sso { server, user, remember } => f.debug_struct("Sso").field("server", server).field("user", user).field("remember", remember).finish(),
        }
    }
}

/// Sign-in goes over https; plain http only to this computer (a test server).
pub fn check_secure(server: &str) -> Result<(), String> {
    const NO: &str = "Sign in over https: an address starting with http:// is only allowed for localhost.";
    let s = server.trim().to_ascii_lowercase();
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    // a scheme anywhere but in front (`http:host`, `http:/host`, `ftp://host`) is not an address
    if rest.contains("://") || rest.contains("http:") || rest.contains("https:") { return Err(NO.into()); }
    // what the connection will use: the same text the client normalizes, parsed
    let url = reqwest::Url::parse(&crate::jmap::normalize_base(server)).map_err(|_| "That server address is not valid.".to_string())?;
    if crate::jmap::secure_or_loopback(&url) { Ok(()) } else { Err(NO.into()) }
}

pub struct SignIn {
    pub fields: [(FramedField, FieldInput); 4],
    pub show_password: bool,
    pub show_code: bool,
    pub remember: bool,
    pub busy: bool,
    /// The number of the attempt that is running (or ran last): an answer lands only for it.
    pub attempt: u64,
    /// The busy attempt is single sign-on in the browser (Cancel is offered).
    pub sso_busy: bool,
    /// The host the email's domain was probed to (no credentials sent), shown in the server line.
    pub resolved: Option<String>,
    /// The saved sign-in could not be tried for lack of a network: "Try again" is offered.
    pub retry: bool,
    /// The line under the title: what went wrong, or "Continue in your browser…".
    pub status: String,
    pub error: bool,
    /// Where the parts were drawn last (hits).
    parts: Vec<(Part, Rect)>,
}

impl Default for SignIn {
    fn default() -> SignIn { SignIn::new("", "") }
}

/// The server a sign-in goes to: the one typed, else the email's domain (discovery).
pub fn server_for(server: &str, email: &str) -> Option<String> {
    let s = server.trim();
    if !s.is_empty() { return Some(s.to_string()); }
    let domain = email.trim().rsplit_once('@').map(|(_, d)| d.trim())
        .filter(|d| d.contains('.') && !d.contains(|c: char| c.is_whitespace() || matches!(c, ':' | '/' | '\\' | '@' | '?' | '#')))?;
    Some(domain.to_ascii_lowercase())
}

impl SignIn {
    /// A form with the last server and user filled in (`login.txt`, as the old form had).
    pub fn new(server: &str, user: &str) -> SignIn {
        let mk = |ph: &str| (FramedField::new().with_placeholder(ph), FieldInput::new());
        let mut fields = [mk("you@example.com"), mk("Found from your email"), mk("Password"), mk("6-digit code")];
        fields[0].0.field_mut().set_text(user);
        fields[1].0.field_mut().set_text(server);
        fields[2].0.field_mut().set_secret(true);
        SignIn { fields, show_password: false, show_code: false, remember: true, busy: false, attempt: 0, sso_busy: false, resolved: None, retry: false, status: String::new(), error: false, parts: Vec::new() }
    }

    pub fn text(&self, f: Field) -> &str { self.fields[f as usize].0.text() }

    pub fn set_text(&mut self, f: Field, t: &str) { self.fields[f as usize].0.field_mut().set_text(t); }

    /// The fields shown (the code only after "I have a code from my authenticator app").
    pub fn shown(&self) -> Vec<Field> {
        Field::ALL.into_iter().filter(|f| *f != Field::Code || self.show_code).collect()
    }

    pub fn toggle_password(&mut self) {
        self.show_password = !self.show_password;
        self.fields[Field::Password as usize].0.field_mut().set_secret(!self.show_password);
    }

    fn fail(&mut self, msg: &str) -> Result<Attempt, String> {
        self.status = msg.into();
        self.error = true;
        Err(msg.into())
    }

    /// Sign in pressed (or Enter in a field): the attempt, or why not (shown on the form).
    pub fn submit(&mut self) -> Result<Attempt, String> {
        if self.busy { return Err("A sign-in is already running.".into()); }
        let user = self.text(Field::Email).trim().to_string();
        if user.is_empty() { return self.fail("Enter your email address."); }
        let typed = !self.text(Field::Server).trim().is_empty();
        let Some(server) = server_for(self.text(Field::Server), &user) else {
            return self.fail("Enter your server's address: it could not be found from your email.");
        };
        if let Err(e) = check_secure(&server) { return self.fail(&e); }
        let pass = self.text(Field::Password).to_string();
        if pass.is_empty() { return self.fail("Enter your password."); }
        let totp = if self.show_code { self.text(Field::Code).trim().to_string() } else { String::new() };
        self.busy = true;
        self.attempt += 1;
        self.error = false;
        self.status = "Signing in\u{2026}".into();
        Ok(Attempt::Form { server, user, pass, totp, remember: self.remember, discover: !typed })
    }

    /// Single sign-on pressed: the attempt, or why not.
    pub fn sso(&mut self) -> Result<Attempt, String> {
        if self.busy { return Err("A sign-in is already running.".into()); }
        let user = self.text(Field::Email).trim().to_string();
        let Some(server) = server_for(self.text(Field::Server), &user) else {
            return self.fail("Enter your server address first.");
        };
        if let Err(e) = check_secure(&server) { return self.fail(&e); }
        self.busy = true;
        self.attempt += 1;
        self.sso_busy = true;
        self.error = false;
        self.status = "Continue in your browser\u{2026}".into();
        Ok(Attempt::Sso { server, user, remember: self.remember })
    }

    /// The attempt's answer. A failure shows its message and keeps what was typed, but a code
    /// from an authenticator app is single-use and is emptied.
    pub fn landed(&mut self, res: Result<(), String>) {
        self.busy = false;
        self.sso_busy = false;
        if res.is_ok() { self.retry = false; }
        match res {
            Ok(()) => { self.status.clear(); self.error = false; self.set_text(Field::Password, ""); }
            Err(e) => { self.status = e; self.error = true; }
        }
        self.set_text(Field::Code, "");
    }

    /// Cancel pressed while single sign-on waits in the browser.
    pub fn cancel(&mut self) {
        if self.sso_busy {
            // the cancelled attempt's answer, whenever it comes, is nobody's
            self.attempt += 1;
            self.landed(Err("Sign-in cancelled.".into()));
        }
    }

    /// The answer of attempt `id`: shown (true) only while it is the current attempt, so a late
    /// answer of a cancelled one can neither show nor leave a newer attempt waiting.
    pub fn landed_for(&mut self, id: u64, res: Result<(), String>) -> bool {
        if id != self.attempt { return false; }
        self.landed(res);
        true
    }

    /// `resolved`, for attempt `id` only.
    pub fn resolved_for(&mut self, id: u64, host: &str) -> bool {
        if id != self.attempt { return false; }
        self.resolved(host);
        true
    }

    /// The email's domain answered at `host` (probed without credentials): the form shows it, and
    /// the sign-in goes there.
    pub fn resolved(&mut self, host: &str) {
        self.resolved = Some(host.to_string());
        self.set_text(Field::Server, host);
    }

    /// The email changed: a server filled in by the probe is not the new address's.
    pub fn email_edited(&mut self) {
        if let Some(h) = self.resolved.take() {
            if self.text(Field::Server) == h { self.set_text(Field::Server, ""); }
        }
    }

    /// The line under the email: where the sign-in will go, and whether it is known.
    pub fn server_hint(&self) -> (String, bool) {
        let typed = self.text(Field::Server).trim();
        match (server_for(typed, self.text(Field::Email)), typed.is_empty()) {
            (Some(s), true) => (format!("Will try {s} (no password sent yet)"), true),
            (Some(s), false) if self.resolved.as_deref() == Some(typed) => (format!("Found {s} from your email domain"), true),
            (Some(_), false) => ("Server: as typed below".to_string(), true),
            (None, _) => ("The server is found from your email domain.".to_string(), false),
        }
    }

    pub fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        // the show button lies over the password field: it comes first
        self.parts.iter().find(|(_, r)| r.contains(x, y)).map(|(p, _)| *p)
    }

    pub fn rect(&self, part: Part) -> Option<Rect> { self.parts.iter().find(|(p, _)| *p == part).map(|(_, r)| *r) }
}

/// The card's size, and where it goes in `area`.
pub fn card(area: Rect, shown_code: bool) -> Rect {
    let h = if shown_code { 610.0 } else { 548.0 };
    let w = 400.0f32.min(area.w - 32.0).max(260.0);
    Rect::new((area.cx() - w / 2.0).round(), (area.cy() - h / 2.0).round().max(area.y + 12.0), w, h)
}

/// How the form is drawn just now.
pub struct Look<'a> {
    pub focus: Option<Part>,
    pub ring: bool,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    pub caret_on: bool,
    pub high_contrast: bool,
    pub demo_hint: Option<&'a str>,
}

/// Draws the form in `area` (the window under the title row) and lays out its parts.
pub fn draw(p: &mut Painter, pal: &Palette, m: &Metrics, area: Rect, f: &mut SignIn, look: &Look<'_>, anim: &mut mdshared_ui::anim::Animator, blink: Option<std::time::Duration>) {
    use mdshared_ui::controls::{button, field};
    p.fill(area, pal.title);
    let c = card(area, f.show_code);
    p.shadow(c, 8.0, pal.dark);
    p.frame(c, 8.0, pal.popup, pal.popup_line);
    let x = c.x + 32.0;
    let w = c.w - 64.0;
    let mut y = c.y + 30.0;
    f.parts.clear();
    p.icon(icons::MAIL, 20.0, x + 10.0, y + 12.0, pal.accent);
    p.text(Face::Semibold, 15.0, x + 30.0, y + 12.0, "Barbican", pal.text, w - 30.0);
    y += 40.0;
    p.text(Face::Semibold, 22.0, x, y + 12.0, "Sign in", pal.text, w);
    y += 30.0;
    let (line, ink) = if f.status.is_empty() {
        ("Use your mail account. Barbican talks to it over JMAP.".to_string(), pal.muted)
    } else if f.error { (f.status.clone(), pal.danger) } else { (f.status.clone(), pal.muted) };
    let used = p.paragraph(Face::Ui, m.text, x, y, w, &line, ink);
    y += used.max(18.0);
    if f.retry && !f.busy {
        let lw = p.measure(Face::Ui, m.text_small, "Try again");
        let lr = Rect::new(x - 2.0, y + 2.0, lw + 8.0, 20.0);
        p.text(Face::Ui, m.text_small, lr.x + 4.0, lr.cy(), "Try again", if look.hover == Some(Part::Retry) { pal.text } else { pal.accent }, lr.w);
        if look.focus == Some(Part::Retry) && look.ring { mdshared_ui::focus::draw_ring(p, pal, lr, 4.0); }
        f.parts.push((Part::Retry, lr));
        y += 24.0;
    }
    y += 14.0;
    let fh = 32.0;
    let focused = |part: Part| look.focus == Some(part);
    let labels = [(Field::Email, "Email"), (Field::Server, "Server"), (Field::Password, "Password"), (Field::Code, "Code from your authenticator app")];
    for (fld, label) in labels {
        if fld == Field::Code && !f.show_code { continue; }
        p.text(Face::Ui, m.text_small, x, y + 7.0, label, pal.muted, w);
        y += 18.0;
        let r = Rect::new(x, y, w, fh);
        let lk = field::Look { focused: focused(Part::Field(fld)), high_contrast: look.high_contrast, disabled: f.busy, ..field::Look::default() };
        let caret = f.fields[fld as usize].0.field_mut().blink_caret(anim, ("signin", fld as usize), blink, look.caret_on && lk.focused);
        super::fieldstyle::draw(p, pal, r, &mut f.fields[fld as usize].0, lk, look.ring, caret);
        f.parts.push((Part::Field(fld), r));
        if fld == Field::Password {
            let eye = Rect::new(r.right() - 30.0, r.y + 4.0, 24.0, r.h - 8.0);
            if look.hover == Some(Part::ShowPassword) { p.rbox(eye, 4.0, pal.hover); }
            p.icon(if f.show_password { icons::EYE_OFF } else { icons::EYE }, 14.0, eye.cx(), eye.cy(), pal.muted);
            if focused(Part::ShowPassword) && look.ring { mdshared_ui::focus::draw_ring(p, pal, eye, 4.0); }
            f.parts.insert(0, (Part::ShowPassword, eye));
        }
        y += fh;
        if fld == Field::Email {
            // where the sign-in will go
            let (hint, known) = f.server_hint();
            p.icon(icons::CHECK, 12.0, x + 6.0, y + 13.0, if known && f.resolved.is_some() { pal.accent } else { pal.faint });
            p.text(Face::Ui, m.text_small, x + 18.0, y + 13.0, &hint, pal.muted, w - 18.0);
            y += 24.0;
        } else {
            y += 12.0;
        }
    }
    // remember me
    let rr = Rect::new(x - 4.0, y, w + 4.0, 28.0);
    let rr = checkbox::rect(p, rr, "Remember me");
    let cl = ChoiceLook { hovered: look.hover == Some(Part::Remember), pressed: look.pressed == Some(Part::Remember), focused: focused(Part::Remember) && look.ring, disabled: f.busy, high_contrast: look.high_contrast };
    checkbox::draw(p, pal, rr, "Remember me", if f.remember { State::Checked } else { State::Unchecked }, cl);
    f.parts.push((Part::Remember, rr));
    y += 40.0;
    // Sign in
    let b = Rect::new(x, y, w, 36.0);
    let bl = |part: Part| button::Look {
        hovered: look.hover == Some(part), pressed: look.pressed == Some(part), focused: focused(part) && look.ring,
        disabled: f.busy, high_contrast: look.high_contrast, ..button::Look::default()
    };
    button::draw(p, pal, b, if f.busy { "Signing in\u{2026}" } else { "Sign in" }, button::Kind::Primary, button::Look { default: true, ..bl(Part::SignIn) });
    f.parts.push((Part::SignIn, b));
    y += 50.0;
    // or
    let mid = y + 6.0;
    p.fill(Rect::new(x, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.fill(Rect::new(x + w / 2.0 + 18.0, mid, w / 2.0 - 18.0, 1.0), pal.line);
    p.text_center(Face::Ui, m.text_small, Rect::new(x, mid - 9.0, w, 18.0), "or", pal.muted);
    y += 22.0;
    let s = Rect::new(x, y, w, 32.0);
    if f.sso_busy {
        // the browser has the sign-in: Cancel gives the form back
        button::draw(p, pal, s, "Cancel", button::Kind::Secondary, button::Look { disabled: false, ..bl(Part::Cancel) });
        f.parts.push((Part::Cancel, s));
    } else {
        button::draw(p, pal, s, "Sign in with single sign-on", button::Kind::Secondary, bl(Part::Sso));
        f.parts.push((Part::Sso, s));
    }
    y += 46.0;
    let link = if f.show_code { "Sign in without a code" } else { "I have a code from my authenticator app" };
    let lw = p.measure(Face::Ui, m.text_small, link);
    let lr = Rect::new(c.cx() - lw / 2.0 - 4.0, y, lw + 8.0, 20.0);
    p.text_center(Face::Ui, m.text_small, lr, link, if look.hover == Some(Part::CodeLink) { pal.text } else { pal.accent });
    if focused(Part::CodeLink) && look.ring { mdshared_ui::focus::draw_ring(p, pal, lr, 4.0); }
    f.parts.push((Part::CodeLink, lr));
    if let Some(hint) = look.demo_hint {
        p.text_center(Face::Ui, m.text_small, Rect::new(c.x, c.bottom() + 10.0, c.w, 18.0), hint, pal.faint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A transport that answers without a server: the password "right" signs in.
    fn fake(a: &Attempt) -> Result<(), String> {
        match a {
            Attempt::Form { pass, .. } if pass == "right" => Ok(()),
            Attempt::Form { .. } => Err("Wrong username, password or 2FA code".into()),
            Attempt::Sso { server, .. } if server.ends_with("example.com") => Ok(()),
            Attempt::Sso { .. } => Err("The server has no single sign-on.".into()),
        }
    }

    #[test]
    fn the_server_is_found_from_the_email() {
        assert_eq!(server_for("", "robin@Example.COM"), Some("example.com".into()));
        assert_eq!(server_for(" mail.example.org ", "robin@example.com"), Some("mail.example.org".into()), "a typed server wins");
        assert_eq!(server_for("", "robin"), None);
        assert_eq!(server_for("", "robin@localhost"), None);
    }

    #[test]
    fn the_form_asks_for_what_it_needs_and_takes_the_answer() {
        let mut f = SignIn::new("", "");
        assert!(f.submit().is_err());
        assert!(f.error && f.status.contains("email"));
        f.set_text(Field::Email, "robin@example.com");
        assert_eq!(f.submit().unwrap_err(), "Enter your password.");
        f.set_text(Field::Password, "wrong");
        let a = f.submit().unwrap();
        assert!(f.busy);
        assert!(f.submit().is_err(), "one sign-in at a time");
        assert_eq!(a, Attempt::Form { server: "example.com".into(), user: "robin@example.com".into(), pass: "wrong".into(), totp: String::new(), remember: true, discover: true });
        f.landed(fake(&a));
        assert!(!f.busy && f.error);
        assert_eq!(f.status, "Wrong username, password or 2FA code");
        assert_eq!(f.text(Field::Password), "wrong", "what was typed stays for another try");
        // with a code: it goes along, and is emptied after the try (single-use)
        f.show_code = true;
        f.set_text(Field::Code, " 123456 ");
        f.set_text(Field::Password, "right");
        f.remember = false;
        let a = f.submit().unwrap();
        assert!(matches!(&a, Attempt::Form { totp, remember: false, .. } if totp == "123456"));
        f.landed(fake(&a));
        assert!(!f.error && f.status.is_empty());
        assert_eq!(f.text(Field::Code), "");
        assert_eq!(f.text(Field::Password), "", "a password is not kept after it worked");
    }

    #[test]
    fn a_typed_server_is_not_probed_and_the_probe_result_shows() {
        let mut f = SignIn::new("", "robin@example.com");
        assert!(f.server_hint().0.starts_with("Will try example.com"));
        f.set_text(Field::Password, "x");
        assert!(matches!(f.submit().unwrap(), Attempt::Form { discover: true, .. }));
        f.landed(Err("x".into()));
        f.resolved("example.com");
        assert_eq!(f.text(Field::Server), "example.com");
        assert!(f.server_hint().0.starts_with("Found example.com"));
        f.email_edited();
        assert_eq!(f.text(Field::Server), "", "a probed server does not stay for another address");
        f.set_text(Field::Server, "mail.example.org");
        assert!(matches!(f.submit().unwrap(), Attempt::Form { discover: false, .. }));
    }

    #[test]
    fn only_https_or_loopback() {
        assert!(check_secure("example.com").is_ok());
        assert!(check_secure("https://mail.example.com").is_ok());
        assert!(check_secure("http://localhost:8080").is_ok());
        assert!(check_secure("http://127.0.0.1:8080/x").is_ok());
        assert!(check_secure("http://[::1]:8080").is_ok());
        assert!(check_secure("http://mail.example.com").is_err());
        assert!(check_secure("HTTP://localhost.evil.com").is_err());
        assert!(check_secure("http://localhost@evil.com").is_err());
        assert!(check_secure("ftp://localhost").is_err());
        assert!(check_secure("http:mail.example.com").is_err());
        assert!(check_secure("http:/mail.example.com").is_err());
        assert!(check_secure("https:/mail.example.com").is_err());
        assert!(check_secure("https://http:evil.com").is_err());
        assert!(check_secure("HtTp://mail.example.com").is_err());
        assert_eq!(server_for("", "robin@http:evil.com"), None);
        assert_eq!(server_for("", "robin@evil.com/x"), None);
        let mut g = SignIn::new("", "robin@http:evil.com");
        g.set_text(Field::Password, "x");
        assert!(g.submit().is_err() && !g.busy);
        let mut f = SignIn::new("http://mail.example.com", "robin@example.com");
        f.set_text(Field::Password, "x");
        assert!(f.submit().is_err() && f.error && !f.busy);
        assert!(f.sso().is_err() && !f.busy);
    }

    #[test]
    fn the_password_is_not_in_the_debug_text() {
        let a = Attempt::Form { server: "s".into(), user: "u".into(), pass: "hunter2".into(), totp: "123456".into(), remember: true, discover: false };
        let t = format!("{a:?}");
        assert!(!t.contains("hunter2") && !t.contains("123456"));
    }

    #[test]
    fn single_sign_on_can_be_cancelled() {
        let mut f = SignIn::new("sso.example.com", "");
        f.sso().unwrap();
        assert!(f.busy && f.sso_busy);
        f.cancel();
        assert!(!f.busy && !f.sso_busy && f.error);
        assert_eq!(f.status, "Sign-in cancelled.");
        // a password sign-in has no cancel
        f.set_text(Field::Email, "a@example.com");
        f.set_text(Field::Password, "x");
        f.submit().unwrap();
        f.cancel();
        assert!(f.busy);
    }

    #[test]
    fn a_cancelled_attempt_cannot_leave_the_next_one_waiting() {
        let mut f = SignIn::new("sso.example.com", "robin@example.com");
        f.sso().unwrap();
        let sso = f.attempt;
        f.cancel();
        assert!(!f.busy);
        f.set_text(Field::Server, "");
        f.set_text(Field::Password, "right");
        let a = f.submit().unwrap();
        let pw = f.attempt;
        assert_ne!(sso, pw);
        // the cancelled one's answer arrives late: it shows nothing and changes nothing
        assert!(!f.landed_for(sso, Err("Signed out meanwhile.".into())));
        assert!(f.busy && !f.error);
        assert!(!f.resolved_for(sso, "other.example"));
        assert_eq!(f.text(Field::Server), "");
        // the current one's answer always lands, whatever the session generation did meanwhile
        assert!(f.landed_for(pw, fake(&a)));
        assert!(!f.busy && !f.error);
    }

    #[test]
    fn single_sign_on_needs_a_server() {
        let mut f = SignIn::new("", "");
        assert!(f.sso().is_err());
        f.set_text(Field::Server, "sso.example.com");
        let a = f.sso().unwrap();
        assert_eq!(a, Attempt::Sso { server: "sso.example.com".into(), user: String::new(), remember: true });
        assert!(f.status.contains("browser"));
        f.landed(fake(&a));
        assert!(!f.busy && !f.error);
    }

    #[test]
    fn the_password_shows_on_request_and_the_code_field_on_the_link() {
        let mut f = SignIn::new("mail.example.org", "robin@example.org");
        assert_eq!(f.text(Field::Server), "mail.example.org");
        assert!(f.fields[Field::Password as usize].0.field().is_secret());
        f.toggle_password();
        assert!(!f.fields[Field::Password as usize].0.field().is_secret());
        assert_eq!(f.shown(), vec![Field::Email, Field::Server, Field::Password]);
        f.show_code = true;
        assert_eq!(f.shown().len(), 4);
    }
}
