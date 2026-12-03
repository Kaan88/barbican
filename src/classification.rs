//! The composer's optional message markings, based on Bulwark's generic preset.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Label { Public, Internal, Confidential, StrictlyConfidential }

impl Label {
    pub const ALL: [Self; 4] = [Self::Public, Self::Internal, Self::Confidential, Self::StrictlyConfidential];

    pub fn name(self) -> &'static str {
        match self {
            Self::Public => "Public",
            Self::Internal => "Internal",
            Self::Confidential => "Confidential",
            Self::StrictlyConfidential => "Strictly confidential",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(name))
    }

    pub fn from_draft(message: &Value) -> Option<Self> {
        let headers = message["headers"].as_array()?;
        let header = crate::reader::header(headers, "SIO-Label")?;
        let marking = header.split(';').find_map(|part| {
            let (key, value) = part.split_once('=')?;
            key.trim().eq_ignore_ascii_case("marking").then(|| value.trim().trim_matches('"'))
        })?;
        Self::from_name(marking)
    }

    fn colour(self) -> &'static str {
        match self {
            Self::Public => "#16a34a",
            Self::Internal => "#2563eb",
            Self::Confidential => "#d97706",
            Self::StrictlyConfidential => "#dc2626",
        }
    }

    fn sensitivity(self) -> Option<&'static str> {
        matches!(self, Self::Confidential | Self::StrictlyConfidential).then_some("Company-Confidential")
    }

    pub fn write(self, email: &mut Value, subject: &str, draft: bool) {
        email["header:SIO-Label:asText"] = serde_json::json!(format!(
            "marking=\"{}\"; fgcolor=#000000; bgcolor={}", self.name().to_ascii_uppercase(), self.colour()
        ));
        if let Some(sensitivity) = self.sensitivity() {
            email["header:Sensitivity:asText"] = serde_json::json!(sensitivity);
        }
        if !draft { email["subject"] = serde_json::json!(send_subject(subject, Some(self))); }
    }
}

pub fn send_subject(subject: &str, label: Option<Label>) -> String {
    let subject = unprefix(subject);
    match label.filter(|label| label.sensitivity().is_some()) {
        Some(label) if subject.is_empty() => format!("[{}]", label.name()),
        Some(label) => format!("[{}] {subject}", label.name()),
        None => subject,
    }
}

fn unprefix(subject: &str) -> String {
    // Replies and forwards may use another client's language or a reply count.
    static REPLY_OR_FORWARD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:re|aw|antw|sv|yn|yanit|odp|ответ|resp|vá|回复|回覆|답장|res|fwd|fw|wg|tr|vs|enc|rvf|rv|inol|pd|pr|ilt|İlt|пересл|пер|转发|轉寄|전달)(?:\[[0-9]+\]|\*[0-9]*)?\s*[:：]").unwrap()
    });
    let mut rest = subject.trim_start();
    let mut kept = String::new();
    let mut removed = false;
    loop {
        if let Some((label, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if Label::from_name(label.trim_end_matches(':').trim_end()).is_some_and(|l| l.sensitivity().is_some()) {
                removed = true;
                let tail = tail.trim_start();
                rest = tail.strip_prefix(':').unwrap_or(tail).trim_start();
                continue;
            }
        }
        let Some(prefix) = REPLY_OR_FORWARD.find(rest) else { break };
        kept.push_str(prefix.as_str());
        kept.push(' ');
        rest = rest[prefix.end()..].trim_start();
    }
    if !removed { return subject.to_string(); }
    kept.push_str(rest);
    kept.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_outgoing_label_replaces_inherited_prefixes() {
        let subject = "Re: [Confidential] Fwd: [Strictly confidential] Budget";
        for next in [None, Some(Label::Public), Some(Label::Internal)] {
            assert_eq!(send_subject(subject, next), "Re: Fwd: Budget");
        }
        assert_eq!(send_subject(subject, Some(Label::Confidential)), "[Confidential] Re: Fwd: Budget");
        assert_eq!(send_subject("Re: [Project] [Confidential] Budget", None), "Re: [Project] [Confidential] Budget");
        assert_eq!(send_subject("Re[2]: AW: 回复： [Confidential] Budget", None), "Re[2]: AW: 回复： Budget");
        assert_eq!(send_subject("Re: [CONFIDENTIAL]: [Internal] Budget", None), "Re: [Internal] Budget");
        assert_eq!(send_subject("[Public] Budget", None), "[Public] Budget");
    }

    #[test]
    fn markings_round_trip_and_only_send_prefixes_the_subject() {
        for label in Label::ALL {
            let subject = "Re: [Confidential] Budget";
            let mut draft = json!({"subject": subject});
            label.write(&mut draft, subject, true);
            assert_eq!(draft["subject"], subject);
            let reopened = json!({"headers": [{"name": "SIO-Label", "value": draft["header:SIO-Label:asText"]}]});
            assert_eq!(Label::from_draft(&reopened), Some(label));
        }
        let mut sent = json!({});
        Label::StrictlyConfidential.write(&mut sent, "Re: [Confidential] Budget", false);
        assert_eq!(sent["subject"], "[Strictly confidential] Re: Budget");
        assert_eq!(sent["header:Sensitivity:asText"], "Company-Confidential");
    }
}
