//! Legacy draft markings. Preserve them across draft recovery, save and send retries.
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

    pub fn write(self, email: &mut Value) {
        email["header:SIO-Label:asText"] = serde_json::json!(format!(
            "marking=\"{}\"; fgcolor=#000000; bgcolor={}", self.name().to_ascii_uppercase(), self.colour()
        ));
        if let Some(sensitivity) = self.sensitivity() {
            email["header:Sensitivity:asText"] = serde_json::json!(sensitivity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classification_preserves_the_composers_subject_verbatim() {
        for subject in [
            "Re: [Confidential] Fwd: [Strictly confidential] Budget",
            "Re: [Project] [Confidential] Budget",
            "Re[2]: AW: 回复： [Confidential] Budget",
            "Re: [CONFIDENTIAL]: [Internal] Budget",
            "[Public] Budget",
            "  A subject with no tag  ",
        ] {
            for label in Label::ALL {
                let mut email = json!({"subject": subject});
                label.write(&mut email);
                assert_eq!(email["subject"], subject);
            }
        }
    }

    #[test]
    fn classification_headers_round_trip_without_changing_the_subject() {
        for label in Label::ALL {
            let subject = "Re: [Confidential] Budget";
            let mut email = json!({"subject": subject});
            label.write(&mut email);
            assert_eq!(email["subject"], subject);
            let reopened = json!({"headers": [{"name": "SIO-Label", "value": email["header:SIO-Label:asText"]}]});
            assert_eq!(Label::from_draft(&reopened), Some(label));
            assert_eq!(email["header:Sensitivity:asText"].as_str(), label.sensitivity());
        }
    }
}
