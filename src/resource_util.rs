//! Pure helpers for Skill static resource paths and text/binary classification.

pub fn sandbox_path(resource_prefix: &str, skill_id: &str, name: &str) -> String {
    format!(
        "{}/{}/{}",
        resource_prefix.trim_matches('/'),
        skill_id,
        name
    )
}

pub fn guest_path(
    resource_prefix: &str,
    guest_home_dir: &str,
    skill_id: &str,
    name: &str,
) -> String {
    format!(
        "{}/{}",
        guest_home_dir,
        sandbox_path(resource_prefix, skill_id, name)
    )
}

pub fn classify(name: &str, bytes: &[u8]) -> (String, String) {
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let text_ext = matches!(
        extension.as_str(),
        "md" | "txt"
            | "css"
            | "js"
            | "mjs"
            | "py"
            | "json"
            | "yaml"
            | "yml"
            | "csv"
            | "html"
            | "htm"
            | "xml"
            | "sql"
            | "sh"
    );
    if text_ext && std::str::from_utf8(bytes).is_ok() {
        let mime = match extension.as_str() {
            "css" => "text/css",
            "js" | "mjs" => "text/javascript",
            "json" => "application/json",
            "html" | "htm" => "text/html",
            "csv" => "text/csv",
            "xml" => "application/xml",
            "py" => "text/x-python",
            "sh" => "text/x-shellscript",
            _ => "text/plain",
        };
        (mime.into(), "utf8".into())
    } else {
        ("application/octet-stream".into(), "base64".into())
    }
}
