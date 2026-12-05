use super::*;
use crate::release_manifest::{self as release, ReleaseAsset, TEST_SIGNING_SEED};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

const CASE: &str = "MDMAIL_TEST_SIGNED_UPDATE_CASE";
const TEST_NAME: &str = "updater::loopback_test::signed_update_stages_without_running_setup";
const VERSION_OFFERED: &str = "99.0.0";
const SETUP: &str = "mdmail-Setup-99.0.0.exe";
const PAYLOAD: &[u8] = b"mdmail test package, plain text";

#[test]
fn signed_update_stages_without_running_setup() {
    // Only the child inherits the automation overrides, so parallel tests keep their own environment.
    if let Ok(case) = std::env::var(CASE) {
        check_and_assert(&case);
        return;
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let root = Scratch(std::env::temp_dir().join(format!("mdmail-signed-update-{}", std::process::id())));
    let public_key = release::public_key(TEST_SIGNING_SEED).unwrap();
    let digest = format!("{:x}", Sha256::digest(PAYLOAD));

    for case in ["signature", "hash", "size", "valid"] {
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
        let body = release::build(VERSION_OFFERED, "stable", "https://example.org/notes", &[asset]);
        let signed_bytes = if case == "signature" { b"other manifest".as_slice() } else { body.as_bytes() };
        let sig = release::sign(TEST_SIGNING_SEED, signed_bytes).unwrap();
        std::fs::write(feed.join("stable.json"), body).unwrap();
        std::fs::write(feed.join("stable.json.sig"), sig).unwrap();
        std::fs::write(feed.join(SETUP), PAYLOAD).unwrap();

        let requests = if case == "signature" { 2 } else { 3 };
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
        });
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture"])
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
        server.join().unwrap();
    }
}

fn check_and_assert(case: &str) {
    assert!(!enabled(), "the test profile must never install");
    run_check();
    let status = state().status;
    if case != "valid" {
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
    assert!(!pending.approved);
    assert_eq!(start_action(Some(&pending), VERSION, sha256_file), StartAction::Nothing);
    assert!(!on_start());
    assert_eq!(Pending::load(), Some(pending.clone()));

    pending.approved = true;
    pending.save().unwrap();
    let approved = Pending::load().unwrap();
    assert_eq!(approved, pending);
    assert_eq!(start_action(Some(&approved), VERSION, sha256_file), StartAction::Install);

    std::fs::write(&package, b"changed after download").unwrap();
    assert_eq!(start_action(Some(&approved), VERSION, sha256_file), StartAction::Discard);
    assert!(!on_start());
    assert!(Pending::load().is_none());
    assert!(!package.exists());
}
