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
        if draft { return; }
        if self.sensitivity().is_some() {
            let subject = unprefix(subject);
            email["subject"] = serde_json::json!(if subject.is_empty() {
                format!("[{}]", self.name())
            } else {
                format!("[{}] {subject}", self.name())
            });
        }
    }
}

fn unprefix(subject: &str) -> String {
    let mut rest = subject.trim_start();
    let mut kept = String::new();
    loop {
        if let Some((label, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if Label::from_name(label).is_some() {
                rest = tail.trim_start();
                continue;
            }
        }
        let Some((kind, tail)) = rest.split_once(':') else { break };
        if !["re", "fwd", "fw"].iter().any(|r| kind.eq_ignore_ascii_case(r)) { break; }
        kept.push_str(kind);
        kept.push_str(": ");
        rest = tail.trim_start();
    }
    kept.push_str(rest);
    kept.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
