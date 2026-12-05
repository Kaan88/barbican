use super::*;
use mdshared_app::update::sha256_hex;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::Duration;

const CASE: &str = "MDMAIL_TEST_HUB_UPDATE_CASE";
const VERSION_OFFERED: &str = "99.0.0";
const SETUP: &str = "mdmail-Setup-99.0.0.exe";
const PAYLOAD: &[u8] = b"mdmail test package, plain text";

fn manifest(version: &str, hash: &str, size: u64) -> String {
    let name = format!("mdmail-Setup-{version}.exe");
    format!("hub: 1\napp: mdmail\nversion: {version}\ndate: 2026-12-05\nnotes: Test release.\n\
        notes.file: release-notes-{version}.md\nwindows-x86_64.kind: setup\nwindows-x86_64.exe: mdmail.exe\n\
        windows-x86_64.uninstall: {{ACE04D99-4564-4E70-9A43-FE47A6A0E3B5}}_is1\n\
        windows-x86_64.wait: mdmail.exe, barbican.exe\nwindows-x86_64.setup: {name}\n\
        windows-x86_64.setup.url: {}/download/v{version}/{name}\n\
        windows-x86_64.setup.sha256: {hash}\nwindows-x86_64.setup.size: {size}\n\
        windows-x86_64.setup.silent: /VERYSILENT /SUPPRESSMSGBOXES /NORESTART\nwindows-x86_64.setup.scope: user\n", hub::RELEASES)
}

#[test]
fn unexpected_repositories_urls_and_malformed_fields_are_rejected() {
    let body = manifest(VERSION_OFFERED, &sha256_hex(PAYLOAD), PAYLOAD.len() as u64);
    assert!(hub::parse(body.as_bytes()).is_ok());
    for (from, to) in [
        ("app: mdmail", "app: other"),
        ("https://github.com/Kaan88/mdmail", "https://github.com/Kaan88/other"),
        ("https://github.com/", "http://github.com/"),
        ("/download/v99.0.0/", "/download/v98.0.0/"),
        ("exe\nwindows-x86_64.setup.sha256", "exe?download=1\nwindows-x86_64.setup.sha256"),
        ("version: 99.0.0", "version: 99.0.0\nversion: 99.0.0"),
        ("notes: Test release.", "typo: Test release."),
        ("windows-x86_64.setup.size: 31", "windows-x86_64.setup.size: 999999999999"),
    ] {
        let altered = if from.starts_with("windows-x86_64.setup.size:") {
            body.replace(&format!("windows-x86_64.setup.size: {}", PAYLOAD.len()), to)
        } else { body.replace(from, to) };
        assert_ne!(altered, body, "{from}");
        assert!(hub::parse(altered.as_bytes()).is_err(), "{to}");
    }
    assert!(hub::parse(manifest(VERSION_OFFERED, &sha256_hex(PAYLOAD), 0).as_bytes()).is_err());
}

#[test]
fn stages_and_reconciles_a_hub_release() {
    run_cases("stages_and_reconciles_a_hub_release",
        &["wrong-url", "cap", "hash", "size", "valid", "superseded", "beta", "deferred-hash"]);
}

#[test]
fn approved_install_paths_verify_off_thread_without_network() {
    run_cases("approved_install_paths_verify_off_thread_without_network", &["restart", "startup", "tampered"]);
}

fn run_cases(test: &str, cases: &[&str]) {
    if let Ok(case) = std::env::var(CASE) {
        check_and_assert(&case);
        return;
    }
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let root = Scratch(std::env::temp_dir().join(format!("mdmail-hub-update-{}-{test}", std::process::id())));
    let test_name = format!("updater::loopback_test::{test}");
    for &case in cases {
        let dir = root.0.join(case);
        let feed = dir.join("feed");
        std::fs::create_dir_all(&feed).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hash = if case == "hash" { "0".repeat(64) } else { sha256_hex(PAYLOAD) };
        let version = if case == "beta" { "99.0.0-beta.1" } else { VERSION_OFFERED };
        let mut body = manifest(version, &hash, PAYLOAD.len() as u64 + u64::from(case == "size"));
        if case == "wrong-url" { body = body.replace("https://github.com/Kaan88/mdmail", "https://github.com/Kaan88/other"); }
        if case == "cap" { body.push_str(&"x".repeat(hub::FETCH_CAP as usize)); }
        std::fs::write(feed.join("hub.txt"), body).unwrap();
        std::fs::write(feed.join(SETUP), PAYLOAD).unwrap();
        let requests = if matches!(case, "wrong-url" | "cap" | "beta") { 1 } else { 2 };
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let name = line.split_whitespace().nth(1).unwrap().strip_prefix('/').unwrap().to_owned();
                assert!(matches!(name.as_str(), "hub.txt" | SETUP));
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                }
                let bytes = std::fs::read(feed.join(name)).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                // For an over-cap response the client can close after reading the headers.
                let _ = stream.write_all(&bytes);
            }
            listener
        });
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture"])
            .env(CASE, case)
            .env("MDMAIL_AUTOMATION", "1")
            .env("MDMAIL_PROFILE", format!("hub-test-{}", std::process::id()))
            .env("MDMAIL_UPDATE_FEED_OVERRIDE", format!("{base}/hub.txt"))
            .env("MDMAIL_UPDATE_KIND", "inno")
            .env("MDMAIL_UPDATES_DIR", dir.join("updates"))
            .env("NO_PROXY", "127.0.0.1")
            .output().unwrap();
        assert!(output.status.success(), "{case}: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "child test did not run");
        let listener = server.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "{case}: unexpected network request");
    }
}

fn check_and_assert(case: &str) {
    assert!(!enabled(), "the test profile must never install");
    let previous = match case {
        "superseded" => Some(stage("98.0.0", PAYLOAD, true)),
        "deferred-hash" => {
            let p = stage(VERSION_OFFERED, &vec![b'x'; PAYLOAD.len()], false);
            on_start();
            assert_eq!(Pending::load(), Some(p.clone()));
            Some(p)
        }
        _ => None,
    };
    run_check();
    if case == "beta" {
        assert_eq!(state().status, Status::UpToDate);
        assert!(Pending::load().is_none());
        assert!(!offer_file().exists());
        return;
    }
    if matches!(case, "wrong-url" | "cap" | "hash" | "size") {
        let expected = match case {
            "wrong-url" => "unexpected installer URL",
            "cap" => "download limit",
            _ => "does not match",
        };
        assert!(matches!(state().status, Status::Error(e) if e.contains(expected)));
        assert!(Pending::load().is_none());
        let folder = updates_dir().join(VERSION_OFFERED);
        assert!(!folder.join(SETUP).exists());
        assert!(!folder.join(SETUP).with_extension("part").exists());
        return;
    }
    assert_eq!(state().status, Status::Ready);
    let mut pending = Pending::load().unwrap();
    let package = PathBuf::from(&pending.path);
    assert_eq!(std::fs::read(&package).unwrap(), PAYLOAD);
    assert_eq!(pending.sha256, sha256_hex(PAYLOAD));
    assert_eq!(pending.version, VERSION_OFFERED);
    assert_eq!(pending.channel, CHANNEL);
    assert!(!pending.approved);
    assert!(matches_cached_offer(&pending));
    if let Some(previous) = previous {
        if previous.path != pending.path { assert!(!Path::new(&previous.path).exists()); }
    }

    if matches!(case, "restart" | "startup" | "tampered") {
        pending.approved = case != "restart";
        pending.save().unwrap();
        let tampered = case == "tampered";
        if tampered { std::fs::write(&package, vec![b'x'; PAYLOAD.len()]).unwrap(); }
        let caller = std::thread::current().id();
        let (done, result) = std::sync::mpsc::channel();
        prepare_install(case == "restart",
            move |p| {
                assert_ne!(std::thread::current().id(), caller);
                assert!(!tampered, "changed installer reached Setup");
                assert_eq!(p.version, VERSION_OFFERED);
                assert_eq!(std::fs::read(p.path).unwrap(), PAYLOAD);
                Ok(())
            },
            move |r| done.send(r).unwrap(),
        ).unwrap();
        assert_eq!(result.recv_timeout(Duration::from_secs(5)).unwrap().is_err(), tampered);
        if tampered { assert!(Pending::load().is_none()); }
    }
}

fn stage(version: &str, bytes: &[u8], approved: bool) -> Pending {
    let path = updates_dir().join(version).join(format!("mdmail-Setup-{version}.exe"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let pending = Pending {
        version: version.into(), channel: CHANNEL.into(), path: path.display().to_string(),
        sha256: sha256_hex(PAYLOAD), kind: "Inno".into(), approved,
    };
    pending.save().unwrap();
    pending
}
