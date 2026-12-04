//! CORS headers, identical to the TypeScript Worker.

use regex::Regex;
use std::sync::OnceLock;

fn vercel_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[allow(clippy::unwrap_used)] // the pattern is a literal that is known to compile
    RE.get_or_init(|| Regex::new(r"(?i)^https://[a-z0-9-]+\.vercel\.app$").unwrap())
}

fn localhost_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[allow(clippy::unwrap_used)] // the pattern is a literal that is known to compile
    RE.get_or_init(|| Regex::new(r"^http://(localhost|127\.0\.0\.1)(:[0-9]+)?$").unwrap())
}

/// The CORS response headers for a request `origin`.
pub fn cors_headers(allowed: &[String], origin: Option<&str>) -> Vec<(String, String)> {
    let is_allowed = origin.is_some_and(|o| {
        allowed.iter().any(|a| a == o) || vercel_re().is_match(o) || localhost_re().is_match(o)
    });
    vec![
        (
            "access-control-allow-origin".to_owned(),
            if is_allowed {
                origin.unwrap_or("null").to_owned()
            } else {
                "null".to_owned()
            },
        ),
        (
            "access-control-allow-methods".to_owned(),
            "GET,POST,OPTIONS".to_owned(),
        ),
        (
            "access-control-allow-headers".to_owned(),
            "content-type,authorization,mcp-session-id,mcp-protocol-version".to_owned(),
        ),
        ("access-control-max-age".to_owned(), "86400".to_owned()),
        ("vary".to_owned(), "origin".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow(origin: &str) -> String {
        let allowed = vec!["https://docs.nyuchi.com".to_owned()];
        cors_headers(&allowed, Some(origin))[0].1.clone()
    }

    #[test]
    fn allows_listed_vercel_and_localhost_origins() {
        assert_eq!(allow("https://docs.nyuchi.com"), "https://docs.nyuchi.com");
        assert_eq!(
            allow("https://app-1.vercel.app"),
            "https://app-1.vercel.app"
        );
        assert_eq!(allow("http://localhost:4321"), "http://localhost:4321");
        assert_eq!(allow("http://127.0.0.1"), "http://127.0.0.1");
    }

    #[test]
    fn refuses_everything_else() {
        assert_eq!(allow("https://evil.example"), "null");
        assert_eq!(allow("https://a.b.vercel.app"), "null");
        assert_eq!(allow("https://localhost:4321"), "null");
        assert_eq!(cors_headers(&[], None)[0].1, "null");
    }
}
