//! Release tool (run by .github/workflows/release.yml):
//!
//!   cargo run --release --example release_manifest -- <version> <dist-dir> <download-base-url> <notes-url>
//!       writes <dist-dir>/<channel>.json and SHA256SUMS for files in the folder.
//!       When signed updates are configured, requires the feed, public key and signing seed,
//!       then writes and verifies each detached signature. Stable releases cover both channels.
//!   cargo run --release --example release_manifest -- msi-version <tag>
//!       prints the MSI ProductVersion for a tag (1.2.0-beta.1 -> 1.2.301, 1.2.0 -> 1.2.999).
//!   cargo run --release --example release_manifest -- keygen
//!       prints a new seed (keep it secret) and its public key (MDMAIL_UPDATE_PUBKEY).
#[path = "../src/release_manifest.rs"]
mod release_manifest;

use release_manifest::*;
use sha2::{Digest, Sha256};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("keygen") {
        use base64::Engine;
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).expect("random");
        let s = base64::engine::general_purpose::STANDARD.encode(seed);
        println!("secret seed (MDMAIL_UPDATE_SIGNING_KEY): {s}");
        println!("public key (MDMAIL_UPDATE_PUBKEY):        {}", public_key(&s).unwrap());
        return;
    }
    if args.first().map(String::as_str) == Some("msi-version") {
        match msi_version(args.get(1).map(String::as_str).unwrap_or("")) {
            Ok(v) => println!("{v}"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1); }
        }
        return;
    }
    if args.len() < 4 { eprintln!("usage: release_manifest <version> <dist-dir> <base-url> <notes-url> | keygen"); std::process::exit(2); }
    let (version, dir, base, notes) = (&args[0], std::path::Path::new(&args[1]), args[2].trim_end_matches('/'), &args[3]);
    let feed = std::env::var("MDMAIL_UPDATE_FEED").unwrap_or_default();
    let pubkey = std::env::var("MDMAIL_UPDATE_PUBKEY").unwrap_or_default();
    let seed = std::env::var("MDMAIL_UPDATE_SIGNING_KEY").unwrap_or_default();
    let signed = checked(release_signing(&feed, &pubkey, &seed));
    let mut files: Vec<_> = std::fs::read_dir(dir).expect("dist dir").flatten().filter(|e| e.path().is_file()).map(|e| e.path()).collect();
    files.sort();
    let mut sums = String::new();
    let mut assets = vec![];
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if name == "SHA256SUMS" || name.ends_with(".json") || name.ends_with(".sig") { continue; }
        let bytes = std::fs::read(p).expect("read");
        let sha = format!("{:x}", Sha256::digest(&bytes));
        sums.push_str(&format!("{sha}  {name}\n"));
        if let Some(key) = asset_key(&name) {
            assets.push(ReleaseAsset { key: key.into(), url: format!("{base}/{name}"), sha256: sha, size: bytes.len() as u64 });
        }
    }
    std::fs::write(dir.join("SHA256SUMS"), &sums).expect("write sums");
    for channel in channels_for(version) {
        let body = build(version, channel, notes, &assets);
        std::fs::write(dir.join(format!("{channel}.json")), &body).expect("write manifest");
        if signed {
            std::fs::write(dir.join(format!("{channel}.json.sig")), checked(sign(&seed, body.as_bytes()))).expect("write sig");
            println!("signed {channel}.json with {} asset(s)", assets.len());
        } else {
            println!("{channel}.json written unsigned because signed updates are not configured");
        }
    }
    if signed {
        checked(verify_release_signatures(version, dir, &pubkey));
        println!("verified all update manifest signatures against MDMAIL_UPDATE_PUBKEY");
    }
}

fn checked<T>(result: Result<T, String>) -> T {
    result.unwrap_or_else(|message| {
        eprintln!("release_manifest: {message}");
        std::process::exit(1);
    })
}
