//! Best-effort redaction helpers shared by execution and file reads.

pub fn redact(text: &str, sensitive: &[String]) -> String {
    let mut values: Vec<&str> = sensitive
        .iter()
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut redacted = text.to_string();
    for value in values {
        redacted = redacted.replace(value, "[REDACTED]");
    }
    redacted
}

/// Byte-level counterpart of [`redact`], used for files returned as base64
/// where decoding to UTF-8 would corrupt arbitrary binary content.
pub fn redact_bytes(data: &[u8], sensitive: &[String]) -> Vec<u8> {
    let mut values: Vec<&[u8]> = sensitive
        .iter()
        .map(String::as_bytes)
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut redacted = Vec::with_capacity(data.len());
    let mut offset = 0;
    while offset < data.len() {
        if let Some(value) = values
            .iter()
            .find(|value| data[offset..].starts_with(value))
        {
            redacted.extend_from_slice(b"[REDACTED]");
            offset += value.len();
        } else {
            redacted.push(data[offset]);
            offset += 1;
        }
    }
    redacted
}
