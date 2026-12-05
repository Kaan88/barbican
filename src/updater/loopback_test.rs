use super::*;
use crate::release_manifest::{self as release, ReleaseAsset, TEST_SIGNING_SEED};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

const CASE: &str = "MDMAIL_TEST_SIGNED_UPDATE_CASE";
const VERSION_OFFERED: &str = "99.0.0";
const SETUP: &str = "mdmail-Setup-99.0.0.exe";
const PAYLOAD: &[u8] = b"mdmail test package, plain text";

#[test]
fn signed_update_stages_without_running_setup() {
    run_cases("signed_update_stages_without_running_setup",
        &["signature", "hash", "size", "valid", "wrong-channel", "withdrawn", "superseded", "deferred-hash"]);
}

#[test]
fn approved_install_paths_do_not_fetch_feed() {
    run_cases("approved_install_paths_do_not_fetch_feed", &["offline-install"]);
}

fn run_cases(test: &str, cases: &[&str]) {
    // Only the child inherits the automation overrides, so parallel tests keep their own environment.
    if let Ok(case) = std::env::var(CASE) {
        check_and_assert(&case);
        return;
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let root = Scratch(std::env::temp_dir().join(format!("mdmail-signed-update-{}-{test}", std::process::id())));
    let public_key = release::public_key(TEST_SIGNING_SEED).unwrap();
    let digest = format!("{:x}", Sha256::digest(PAYLOAD));

    let test_name = format!("updater::loopback_test::{test}");
    for &case in cases {
        let dir = root.0.join(case);
        let feed = dir.join("feed");
        std::fs::create_dir_all(&feed).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asset = ReleaseAsset {
            key: Kind::Inno.asset().into(),
            url: format!("{base}/{SETUP}"),
            sha256: if case == "hash" { "0".repeat(64) } else { digest.clone() },
            size: PAYLOAD.len() as u64 + u64::from(case == "size"),
        };
        let assets = if case == "withdrawn" { &[] } else { std::slice::from_ref(&asset) };
        let body = release::build(VERSION_OFFERED, "stable", "https://example.org/notes", assets);
        let signed_bytes = if case == "signature" { b"other manifest".as_slice() } else { body.as_bytes() };
        let sig = release::sign(TEST_SIGNING_SEED, signed_bytes).unwrap();
        std::fs::write(feed.join("stable.json"), body).unwrap();
        std::fs::write(feed.join("stable.json.sig"), sig).unwrap();
        std::fs::write(feed.join(SETUP), PAYLOAD).unwrap();

        let requests = match case {
            "wrong-channel" => 0,
            "signature" | "withdrawn" => 2,
            _ => 3,
        };
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let name = line.split_whitespace().nth(1).unwrap().strip_prefix('/').unwrap().to_owned();
                assert!(matches!(name.as_str(), "stable.json" | "stable.json.sig" | SETUP));
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                }
                let bytes = std::fs::read(feed.join(name)).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                stream.write_all(&bytes).unwrap();
            }
            listener
        });
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture"])
            .env(CASE, case)
            .env("MDMAIL_AUTOMATION", "1")
            .env("MDMAIL_PROFILE", format!("signed-test-{}", std::process::id()))
            .env("MDMAIL_UPDATE_FEED_OVERRIDE", format!("{base}/{{channel}}.json"))
            .env("MDMAIL_UPDATE_PUBKEY_OVERRIDE", &public_key)
            .env("MDMAIL_UPDATE_KIND", "inno")
            .env("MDMAIL_UPDATES_DIR", dir.join("updates"))
            .env("NO_PROXY", "127.0.0.1")
            .output().unwrap();
        assert!(output.status.success(), "{case}: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "child test did not run");
        // The listener stays open after serving the worker's expected requests. An
        // install path that contacts the feed leaves a connection queued here.
        let listener = server.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "{case}: unexpected request after the background check");
    }
}

fn check_and_assert(case: &str) {
    assert!(!enabled(), "the test profile must never install");
    if case == "wrong-channel" || case == "withdrawn" {
        let (version, channel) = if case == "wrong-channel" { ("99.0.0-beta.1", "beta") } else { ("98.0.0", "stable") };
        if case == "withdrawn" {
            let old = stage(version, channel, PAYLOAD, true);
            run_check(channel);
            assert!(Pending::load().is_none());
            assert!(!Path::new(&old.path).exists());
        }
        // Simulate an old pending record with the worker's newer offer already saved.
        let old = stage(version, channel, PAYLOAD, true);
        assert!(!on_start_with(|_| panic!("ineligible package reached setup")));
        assert!(Pending::load().is_none());
        assert!(!Path::new(&old.path).exists());
        return;
    }

    let previous = match case {
        "superseded" => Some(stage("98.0.0", "stable", PAYLOAD, true)),
        "deferred-hash" => {
            let previous = stage(VERSION_OFFERED, "stable", &vec![b'x'; PAYLOAD.len()], false);
            assert!(!on_start());
            assert_eq!(Pending::load(), Some(previous.clone()), "startup must defer package verification");
            Some(previous)
        }
        _ => None,
    };
    run_check(channel());
    let status = state().status;
    if matches!(case, "signature" | "hash" | "size") {
        let expected = match case {
            "signature" => "The update's signature does not match.",
            "hash" | "size" => "The download does not match the signed manifest.",
            _ => panic!("unknown case {case}"),
        };
        assert_eq!(status, Status::Error(expected.into()));
        assert!(Pending::load().is_none());
        let folder = updates_dir().join(VERSION_OFFERED);
        assert!(!folder.join(SETUP).exists());
        assert!(!folder.join(SETUP).with_extension("part").exists());
        return;
    }
    assert_eq!(status, Status::Ready);
    let mut pending = Pending::load().unwrap();
    let package = PathBuf::from(&pending.path);
    assert_eq!(std::fs::read(&package).unwrap(), PAYLOAD);
    assert_eq!(pending.sha256, format!("{:x}", Sha256::digest(PAYLOAD)));
    assert!(pending_path_ok(&package, &updates_dir(), "Inno"));
    assert_eq!(pending.version, VERSION_OFFERED);
    assert_eq!(pending.channel, "stable");
    assert!(!pending.approved);
    if let Some(previous) = previous {
        assert!(!Path::new(&previous.path).exists());
        return;
    }
    if case == "offline-install" {
        check_offline_install(pending);
        return;
    }
    assert_eq!(install_action(Some(&pending), channel()), StartAction::Nothing);
    assert!(!on_start());
    assert_eq!(Pending::load(), Some(pending.clone()));

    pending.approved = true;
    pending.save().unwrap();
    let approved = Pending::load().unwrap();
    assert_eq!(approved, pending);
    // Preserve the signed size so startup must catch the changed hash before launching.
    std::fs::write(&package, vec![b'x'; PAYLOAD.len()]).unwrap();
    assert!(!on_start());
    assert!(Pending::load().is_none());
    assert!(!package.exists());
}

fn check_offline_install(mut pending: Pending) {
    let check_launch = |p: Pending| {
        assert!(p.approved);
        assert_eq!(p.version, VERSION_OFFERED);
        assert_eq!(std::fs::read(&p.path).unwrap(), PAYLOAD);
        Ok(())
    };
    // Inject only the installer launch, leaving both real entry points' checks intact.
    assert_eq!(install_now_with(check_launch), Ok(()));
    pending.approved = true;
    pending.save().unwrap();
    assert!(on_start_with(check_launch));

    let seen_path = seen_file(channel());
    let mut seen = load_seen(&seen_path).unwrap();
    let mut offer = seen.signed_offer.take().unwrap();
    let mut fields: Value = serde_json::from_str(&offer.body).unwrap();
    offer.body.push(' ');
    seen.signed_offer = Some(offer.clone());
    save_seen(&seen_path, &seen).unwrap();
    assert_eq!(install_action(Some(&pending), channel()), StartAction::Discard);

    fields["expires"] = json!(now_secs() - 1);
    offer.body = fields.to_string();
    offer.signature = release::sign(TEST_SIGNING_SEED, offer.body.as_bytes()).unwrap();
    seen.signed_offer = Some(offer);
    save_seen(&seen_path, &seen).unwrap();
    assert_eq!(install_action(Some(&pending), channel()), StartAction::Discard);
}

fn stage(version: &str, channel: &str, bytes: &[u8], approved: bool) -> Pending {
    let path = updates_dir().join(version).join("staged.exe");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    let pending = Pending {
        version: version.into(), channel: channel.into(), path: path.display().to_string(),
        sha256: format!("{:x}", Sha256::digest(PAYLOAD)), kind: "Inno".into(), approved,
    };
    pending.save().unwrap();
    pending
}
