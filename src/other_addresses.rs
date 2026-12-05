//! Addresses that count as the user for matching. Sending identities come from JMAP.
use serde_json::{json, Map, Value};

pub const KEY: &str = "myOtherAddresses";
const MAX_ADDRESSES: usize = 20;

fn plain_address(input: &str) -> Option<String> {
    let address = input.trim();
    let (local, _) = address.split_once('@')?;
    if local.starts_with('.') || local.ends_with('.') || local.contains("..")
        || !crate::identities::is_valid_email(address) { return None; }
    Some(address.to_lowercase())
}

/// The wire and backup format is one login's list. Empty lists clear its entry.
pub fn checked(value: &Value) -> Option<Value> {
    if value.is_null() { return Some(Value::Null); }
    let entries = value.as_array()?;
    if entries.len() > MAX_ADDRESSES { return None; }
    let mut list = Vec::new();
    for v in entries {
        let address = plain_address(v.as_str()?)?;
        if !list.contains(&address) { list.push(address); }
    }
    Some(if list.is_empty() { Value::Null } else { json!(list) })
}

/// Normalize each synced entry independently. One malformed address cannot hide the others.
pub(crate) fn checked_synced(value: &Value) -> Option<Value> {
    if value.is_null() { return Some(Value::Null); }
    let mut list = Vec::new();
    for address in value.as_array()?.iter().filter_map(|v| plain_address(v.as_str()?)) {
        if !list.contains(&address) { list.push(address); }
    }
    Some(if list.is_empty() { Value::Null } else { json!(list) })
}

pub fn from_prefs(prefs: &Map<String, Value>, login: &str) -> Vec<String> {
    crate::settings::login_list(prefs.get(KEY), login).and_then(checked_synced)
        .and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

pub(crate) fn login_for_message<'a>(row: &'a str, active: &'a str) -> &'a str {
    crate::unified::parse_row(row).map(|(login, _, _)| login).unwrap_or(active)
}

pub fn for_login(login: &str) -> Vec<String> {
    if login.is_empty() { return Vec::new(); }
    from_prefs(&crate::settings::snapshot(), login)
}

pub fn edit(login: &str, input: &str, add: bool) -> Result<(), String> {
    if login.is_empty() { return Err("Sign in to manage your other addresses.".into()); }
    let address = plain_address(input).ok_or("Enter a plain email address, such as you@example.com.")?;
    crate::settings::with_live(|s| {
        let mut list = from_prefs(&s.prefs, login);
        if add {
            if list.contains(&address) { return Err("That address is already in the list.".into()); }
            if list.len() >= MAX_ADDRESSES { return Err(format!("You can save up to {MAX_ADDRESSES} other addresses.")); }
            list.push(address);
        } else {
            list.retain(|entry| entry != &address);
        }
        let value = if list.is_empty() { Value::Null } else { json!(list) };
        if crate::settings::store_login_list(&mut s.prefs, KEY, login, value) { s.save(); }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_list_accepts_only_plain_addresses_and_deduplicates() {
        assert_eq!(checked(&json!([" Me@Example.COM ", "me@example.com", "a+b@example.org"])),
            Some(json!(["me@example.com", "a+b@example.org"])));
        for bad in ["Name <me@example.com>", "a@example.com,b@example.com", "a..b@example.com", "bad@-example.com", "a\nb@example.com"] {
            assert!(checked(&json!([bad])).is_none(), "{bad:?}");
        }
        assert_eq!(checked(&json!([])), Some(Value::Null));
        assert!(checked(&json!({"other-login": ["a@example.com"]})).is_none());
    }
}
