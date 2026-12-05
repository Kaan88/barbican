//! Numeric MSI ProductVersion for a release tag.
#[path = "../src/release_manifest.rs"]
mod release_manifest;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [command, tag] = args.as_slice() else { usage() };
    if command != "msi-version" { usage(); }
    match release_manifest::msi_version(tag) {
        Ok(version) => println!("{version}"),
        Err(e) => { eprintln!("{e}"); std::process::exit(1); }
    }
}

fn usage() -> ! {
    eprintln!("usage: release_manifest msi-version <tag>");
    std::process::exit(2);
}
