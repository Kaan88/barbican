//! Text decoding for outgoing checks and model-visible attachment reads.
use mail_parser::{decoders::charsets::Charset, HeaderForm};
use std::borrow::Cow;

pub(super) fn declared_charset(mime: &str) -> Option<String> {
    let header = HeaderForm::ContentType.parse(mime.as_bytes());
    header.value().as_content_type()?.attribute("charset").map(str::to_owned)
}

pub(super) fn decode_text<'a>(bytes: &'a [u8], declared: Option<&str>) -> Result<(Cow<'a, str>, bool), ()> {
    let declared = declared.map(str::trim).filter(|label| !label.is_empty());
    let label = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        Some("utf-16")
    } else if declared.is_some_and(|label| ["utf-16", "utf-16le", "utf-16be"].iter().any(|encoding| label.eq_ignore_ascii_case(encoding))) {
        declared
    } else {
        alternating_utf16(bytes).or(declared)
    };
    let charset = label.map_or(Some(Charset::default()), |label| Charset::from_label(label.as_bytes())).ok_or(())?;
    Ok(charset.decode_checked(bytes))
}

fn alternating_utf16(bytes: &[u8]) -> Option<&'static str> {
    // Require a sustained alignment. Check the beginning and end so a long attachment
    // with a non-ASCII section can still be recognised from its mostly ASCII text.
    if bytes.len() < 8 { return None; }
    let sample_len = (bytes.len() / 2).min(2048) * 2;
    let end = bytes.len() / 2 * 2;
    for sample in [&bytes[..sample_len], &bytes[end - sample_len..end]] {
        let pairs = sample.len() / 2;
        let (mut even, mut odd) = (0, 0);
        for pair in sample.chunks_exact(2) {
            even += usize::from(pair[0] == 0);
            odd += usize::from(pair[1] == 0);
        }
        if even * 3 >= pairs * 2 && odd * 8 <= pairs { return Some("utf-16be"); }
        if odd * 3 >= pairs * 2 && even * 8 <= pairs { return Some("utf-16le"); }
    }
    None
}
