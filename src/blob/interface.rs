use std::path::Path;

use async_trait::async_trait;

use crate::error::{AppError, Result};

/// Content-addressed storage for Skill static resources.
///
/// Keys are sha256 hex strings. The trait is deliberately storage-agnostic so
/// an S3-compatible backend can be added without touching callers.
#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<()>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Fetch one blob subject to a byte limit. Implementations should inspect
    /// metadata before downloading/allocating the entire object and verify the
    /// returned length. The compatibility fallback checks after `get`; storage
    /// backends should override it to enforce the bound before allocation.
    async fn get_limited(&self, key: &str, max_bytes: usize) -> Result<Option<Vec<u8>>> {
        let Some(bytes) = self.get(key).await? else {
            return Ok(None);
        };
        if bytes.len() > max_bytes {
            return Err(AppError::BadRequest(format!(
                "resource exceeds the {max_bytes} byte limit"
            )));
        }
        Ok(Some(bytes))
    }
    async fn delete(&self, key: &str) -> Result<()>;
}

/// Validates a resource name from an uploaded package or an MCP request.
/// Names are relative POSIX-like paths without traversal or absolute prefixes.
pub fn validate_resource_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 1024 {
        return Err(AppError::BadRequest(
            "resource name must be 1-1024 characters".into(),
        ));
    }
    if Path::new(name).is_absolute() || name.contains('\\') {
        return Err(AppError::BadRequest(
            "resource name must be a relative POSIX path".into(),
        ));
    }
    if name
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(AppError::BadRequest(
            "resource name contains an unsafe path component".into(),
        ));
    }
    Ok(())
}

/// Validates one OS-compatible file name (Unicode allowed) for session uploads
/// and downloads. Path separators, control characters, Windows-invalid
/// characters, trailing dots/spaces and reserved device names are rejected.
pub fn validate_filename(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 255 {
        return Err(AppError::BadRequest("file name must be 1-255 bytes".into()));
    }
    if name == "." || name == ".." {
        return Err(AppError::BadRequest("invalid file name".into()));
    }
    if name.chars().any(|ch| {
        ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(AppError::BadRequest(
            "file name contains an invalid character".into(),
        ));
    }
    if name.starts_with(' ') || name.ends_with(' ') || name.ends_with('.') {
        return Err(AppError::BadRequest(
            "file name must not start/end with space or end with dot".into(),
        ));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err(AppError::BadRequest(
            "file name is a reserved device name".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{validate_filename, validate_resource_name};

    #[test]
    fn validates_resource_names() {
        assert!(validate_resource_name("assets/report.css").is_ok());
        assert!(validate_resource_name("a/b/c.txt").is_ok());
        assert!(validate_resource_name("assets/中文.css").is_ok());
        assert!(validate_resource_name("/etc/passwd").is_err());
        assert!(validate_resource_name("../secret").is_err());
        assert!(validate_resource_name("a//b").is_err());
        assert!(validate_resource_name("a\\b").is_err());
    }

    #[test]
    fn unicode_filenames_are_allowed() {
        assert!(validate_filename("演示文稿.pptx").is_ok());
    }

    #[test]
    fn unsafe_filenames_are_rejected() {
        for name in [
            "../x", "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", " ", "a ",
            " a", "a.", ".", "..", "CON.pptx", "nul", "a\0b",
        ] {
            assert!(validate_filename(name).is_err(), "name={name}");
        }
    }
}
