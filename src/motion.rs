//! Resolve the motion preference against the system accessibility setting.
pub fn reduce_for(pref: &str, system_animations_off: bool) -> bool {
    match pref { "on" => true, "off" => false, _ => system_animations_off }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_wins_over_system() {
        assert!(reduce_for("on", false));
        assert!(!reduce_for("off", true));
        assert!(reduce_for("system", true));
        assert!(!reduce_for("system", false));
        assert!(!reduce_for("", false));
    }
}
