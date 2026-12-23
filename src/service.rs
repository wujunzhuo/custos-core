use std::net::IpAddr;

use axum::http::{HeaderMap, header};

use crate::config::CoreConfig;

/// Generic realm for 401 responses. Error rendering has no access to the
/// request, so it cannot use a customer-specific domain here.
pub const AUTH_REALM: &str = "Bearer realm=\"Skill Service\"";

const FALLBACK_HOST: &str = "127.0.0.1:9070";
const FALLBACK_NAME: &str = "custos";
const FALLBACK_SERVER_PREFIX: &str = "custos";
const MAX_USER_AGENT_BYTES: usize = 512;

/// Client IP recorded with sandbox logs. The nginx terminator overwrites
/// `X-Real-IP` with the TCP peer address, so it cannot be forged by a client;
/// `X-Forwarded-For` is only a fallback, using its rightmost (last trusted)
/// hop. Direct socket addresses are not exposed because nginx always fronts
/// this service.
pub fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| {
                    value
                        .rsplit(',')
                        .find_map(|part| part.trim().parse::<IpAddr>().ok())
                })
        })
        .map(|ip| ip.to_string())
}

/// User-Agent recorded with sandbox logs, bounded and UTF-8 safe.
pub fn user_agent(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())?;
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let mut end = value.len().min(MAX_USER_AGENT_BYTES);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Some(value[..end].to_string())
}

/// URL used in exported bundles. `server.public_url` wins; otherwise the
/// incoming request's Host/proto (including forwarded variants) is used.
pub fn service_url(config: &CoreConfig, headers: &HeaderMap) -> String {
    if let Some(url) = &config.server.public_url {
        return url.trim_end_matches('/').to_string();
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|value| value.to_str().ok())
        .unwrap_or(FALLBACK_HOST);
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("http");
    format!("{scheme}://{host}")
}

/// Host portion of a service URL, without scheme, credentials, port or path.
pub fn public_host(service_url: &str) -> String {
    let rest = service_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(service_url);
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(host) = authority.strip_prefix('[').and_then(|v| v.split_once(']')) {
        return host.0.to_string();
    }
    authority
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(authority)
        .to_string()
}

/// Customer-facing name advertised over HTTP/MCP. Derived from the same URL
/// that generates bundle MCP endpoints, so it follows `public_url` or Host.
pub fn service_name(service_url: &str) -> String {
    let host = public_host(service_url);
    if host.is_empty() {
        FALLBACK_NAME.to_string()
    } else {
        host
    }
}

/// Identifier-safe MCP server prefix derived from a domain. The final DNS
/// label (TLD) is dropped, so `skill.vivgrid.com` yields `skill-vivgrid`.
/// Local hosts and IP addresses keep the internal `custos` prefix.
pub fn server_prefix(service_url: &str) -> String {
    let host = public_host(service_url);
    if host.is_empty()
        || host.parse::<IpAddr>().is_ok()
        || !host.contains('.')
        || host.starts_with('[')
    {
        return FALLBACK_SERVER_PREFIX.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    let slug = slugify(&labels[..labels.len() - 1].join("."), 30);
    if slug.is_empty() {
        FALLBACK_SERVER_PREFIX.to_string()
    } else {
        slug
    }
}

/// Lowercase ASCII identifier: non-alphanumerics become a single dash.
pub fn slugify(raw: &str, max_chars: usize) -> String {
    let mut slug = String::new();
    let mut pending_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(ch.to_ascii_lowercase());
            pending_dash = false;
            if slug.chars().count() >= max_chars {
                break;
            }
        } else {
            pending_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;

    use super::{client_ip, public_host, server_prefix, service_name, user_agent};

    #[test]
    fn derives_name_and_prefix_from_configured_domain() {
        let url = "https://skill.vivgrid.com";
        assert_eq!(public_host(url), "skill.vivgrid.com");
        assert_eq!(service_name(url), "skill.vivgrid.com");
        assert_eq!(server_prefix(url), "skill-vivgrid");
    }

    #[test]
    fn strips_scheme_port_and_forwarded_path() {
        let url = "http://skill.acme.example.com:8443/some/path";
        assert_eq!(public_host(url), "skill.acme.example.com");
        assert_eq!(service_name(url), "skill.acme.example.com");
        assert_eq!(server_prefix(url), "skill-acme-example");
    }

    #[test]
    fn local_and_ip_hosts_use_internal_server_prefix() {
        assert_eq!(server_prefix("http://127.0.0.1:9070"), "custos");
        assert_eq!(server_prefix("http://localhost:9070"), "custos");
    }

    #[test]
    fn client_ip_prefers_real_ip_then_last_forwarded_hop() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", "203.0.113.7".parse().unwrap());
        headers.insert(
            "x-forwarded-for",
            "198.51.100.1, 192.0.2.9".parse().unwrap(),
        );
        assert_eq!(client_ip(&headers).as_deref(), Some("203.0.113.7"));

        headers.remove("x-real-ip");
        assert_eq!(client_ip(&headers).as_deref(), Some("192.0.2.9"));

        headers.insert("x-forwarded-for", "not-an-ip".parse().unwrap());
        assert_eq!(client_ip(&headers), None);
    }

    #[test]
    fn user_agent_is_trimmed_and_bounded() {
        let mut headers = HeaderMap::new();
        assert_eq!(user_agent(&headers), None);
        headers.insert("user-agent", "  custos-test/1.2  ".parse().unwrap());
        assert_eq!(user_agent(&headers).as_deref(), Some("custos-test/1.2"));

        let long = "x".repeat(600);
        headers.insert("user-agent", long.parse().unwrap());
        assert_eq!(user_agent(&headers).unwrap().len(), 512);
    }
}
