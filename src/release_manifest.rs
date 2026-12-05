//! Version mapping for the optional Windows MSI build.

/// MSI ProductVersion for a tag. Windows Installer takes only major.minor.build (255.255.65535)
/// and ignores a fourth field when it compares versions, so the pre-release goes into the
/// build number: patch * 1000 + a rank, alpha.N = 100+N, beta.N = 300+N, rc.N = 600+N, other
/// pre-releases 50, the stable release 999. So 1.2.0-beta.1 < 1.2.0-rc.2 < 1.2.0 < 1.2.1-beta.1.
pub fn msi_version(version: &str) -> Result<String, String> {
    let v = version.trim().trim_start_matches('v').split('+').next().unwrap_or("");
    let (core, pre) = match v.split_once('-') { Some((c, p)) => (c, Some(p)), None => (v, None) };
    let n: Vec<u64> = core.split('.').map(|x| x.parse::<u64>().map_err(|_| format!("bad version {version}"))).collect::<Result<_, _>>()?;
    let [major, minor, patch] = n[..] else { return Err(format!("bad version {version}")) };
    if major > 255 || minor > 255 || patch > 64 { return Err(format!("{version} does not fit an MSI version")); }
    let rank = match pre {
        None => 999,
        Some(p) => {
            let mut parts = p.split('.');
            let label = parts.next().unwrap_or("").to_ascii_lowercase();
            let num = parts.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            if num > 199 { return Err(format!("{version}: pre-release number too high for an MSI version")); }
            match label.as_str() { "alpha" => 100 + num, "beta" => 300 + num, "rc" => 600 + num, _ => 50 }
        }
    };
    Ok(format!("{major}.{minor}.{}", patch * 1000 + rank))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msi_versions() {
        let m = |v: &str| msi_version(v).unwrap();
        assert_eq!(m("v1.2.0"), "1.2.999");
        assert_eq!(m("1.2.0-beta.1"), "1.2.301");
        assert_eq!(m("1.2.3-rc.2"), "1.2.3602");
        // numeric order of the build field follows the release order
        let order = ["1.2.0-alpha.1", "1.2.0-beta.1", "1.2.0-beta.12", "1.2.0-rc.1", "1.2.0", "1.2.1-beta.1", "1.2.1"];
        let builds: Vec<u64> = order.iter().map(|v| m(v).rsplit('.').next().unwrap().parse().unwrap()).collect();
        assert!(builds.windows(2).all(|w| w[0] < w[1]), "{builds:?}");
        assert!(builds.iter().all(|b| *b <= 65535));
        assert!(msi_version("256.0.0").is_err());
        assert!(msi_version("1.2").is_err());
        assert!(msi_version("1.2.0-beta.500").is_err());
    }
}
