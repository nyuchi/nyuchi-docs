//! Configuration from environment variables and bindings, validated once at
//! startup. A missing or malformed required value fails fast: the Worker
//! serves a 503 on every route except `/health` until it is fixed.

use std::fmt;

/// Default `TOP_K` is not defaulted: every required value must be present.
const MAX_TOP_K: u32 = 100;

/// Validated runtime configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Default number of AI Search results (`TOP_K`).
    pub top_k: u32,
    /// Origins allowed by CORS (`ALLOWED_ORIGINS`, comma separated).
    pub allowed_origins: Vec<String>,
    /// WorkOS AuthKit issuer origin (`WORKOS_ISSUER`), normalised. `None` means
    /// every caller is anonymous (public docs only).
    pub workos_issuer: Option<String>,
    /// Required token audience (`MCP_AUDIENCE`). `None` skips the audience check.
    pub audience: Option<String>,
    /// Public URL of the MCP endpoint (`MCP_RESOURCE`) for protected-resource metadata.
    pub resource: Option<String>,
    /// GitHub token used by `raise_issue` (`GITHUB_TOKEN`).
    pub github_token: Option<String>,
    /// Shared key sent on internal page fetches (`INTERNAL_FETCH_KEY`).
    pub internal_fetch_key: Option<String>,
    /// Whether the two write tools are served (`ENABLE_WRITE_TOOLS`, default off).
    pub write_tools: bool,
}

/// One problem found while validating configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    /// Variable or binding name.
    pub name: &'static str,
    /// What is wrong, never including a value.
    pub problem: String,
}

impl fmt::Display for ConfigIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.problem)
    }
}

/// Parse a bare host or https origin into an https origin, dropping any path,
/// query or fragment. `http:`, other schemes, embedded credentials and anything
/// unparseable are rejected. This mirrors the TypeScript `normaliseIssuer`.
pub fn normalise_issuer(raw: &str) -> Option<String> {
    let value = crate::jsutil::js_trim(raw);
    if value.is_empty() {
        return None;
    }
    let has_scheme = value.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let candidate = if has_scheme {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let url = url::Url::parse(&candidate).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.host_str()?;
    Some(url.origin().ascii_serialization())
}

impl Config {
    /// Build and validate configuration from a variable lookup. `has_ai_binding`
    /// and `has_kv_binding` report whether the `NYUCHI_DOCS` and `FEEDBACK`
    /// bindings exist.
    pub fn from_vars(
        get: impl Fn(&str) -> Option<String>,
        has_ai_binding: bool,
        has_kv_binding: bool,
    ) -> Result<Self, Vec<ConfigIssue>> {
        let mut issues = Vec::new();
        let mut bad = |name: &'static str, problem: &str| {
            issues.push(ConfigIssue {
                name,
                problem: problem.to_owned(),
            });
        };
        let nonblank = |name: &str| get(name).filter(|v| !crate::jsutil::js_trim(v).is_empty());

        if !has_ai_binding {
            bad("NYUCHI_DOCS", "AI Search binding is missing");
        }

        let top_k = match nonblank("TOP_K") {
            None => {
                bad("TOP_K", "required, an integer from 1 to 100");
                0
            }
            Some(v) => match crate::jsutil::js_trim(&v).parse::<u32>() {
                Ok(n) if (1..=MAX_TOP_K).contains(&n) => n,
                _ => {
                    bad("TOP_K", "must be an integer from 1 to 100");
                    0
                }
            },
        };

        let allowed_origins: Vec<String> = nonblank("ALLOWED_ORIGINS")
            .map(|v| {
                v.split(',')
                    .map(|s| crate::jsutil::js_trim(s).to_owned())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if allowed_origins.is_empty() {
            bad(
                "ALLOWED_ORIGINS",
                "required, a comma separated list of origins",
            );
        }

        let workos_issuer = match nonblank("WORKOS_ISSUER") {
            None => None,
            Some(v) => {
                let n = normalise_issuer(&v);
                if n.is_none() {
                    bad("WORKOS_ISSUER", "must be an https origin or a bare host");
                }
                n
            }
        };

        let resource = match nonblank("MCP_RESOURCE") {
            None => None,
            Some(v) => {
                let t = crate::jsutil::js_trim(&v);
                match url::Url::parse(t) {
                    Ok(u) if u.scheme() == "https" && u.fragment().is_none() => Some(t.to_owned()),
                    _ => {
                        bad("MCP_RESOURCE", "must be an https URL without a fragment");
                        None
                    }
                }
            }
        };

        let write_tools = match nonblank("ENABLE_WRITE_TOOLS")
            .as_deref()
            .map(crate::jsutil::js_trim)
        {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => {
                bad("ENABLE_WRITE_TOOLS", "must be \"true\" or \"false\"");
                false
            }
        };
        if write_tools && !has_kv_binding {
            bad(
                "FEEDBACK",
                "KV binding is required when ENABLE_WRITE_TOOLS is true",
            );
        }

        if issues.is_empty() {
            Ok(Self {
                top_k,
                allowed_origins,
                workos_issuer,
                audience: nonblank("MCP_AUDIENCE").map(|v| crate::jsutil::js_trim(&v).to_owned()),
                resource,
                github_token: nonblank("GITHUB_TOKEN"),
                internal_fetch_key: nonblank("INTERNAL_FETCH_KEY"),
                write_tools,
            })
        } else {
            Err(issues)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // tests assert with unwrap by design
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| m.get(k).cloned()
    }

    const BASE: &[(&str, &str)] = &[
        ("TOP_K", "5"),
        ("ALLOWED_ORIGINS", "https://docs.nyuchi.com"),
    ];

    #[test]
    fn minimal_config_is_valid_and_read_only() {
        let c = Config::from_vars(vars(BASE), true, false).unwrap();
        assert_eq!(c.top_k, 5);
        assert!(!c.write_tools);
        assert_eq!(c.workos_issuer, None);
    }

    #[test]
    fn missing_required_values_fail_fast_with_every_problem() {
        let issues = Config::from_vars(vars(&[]), false, false).unwrap_err();
        let names: Vec<_> = issues.iter().map(|i| i.name).collect();
        assert_eq!(names, ["NYUCHI_DOCS", "TOP_K", "ALLOWED_ORIGINS"]);
    }

    #[test]
    fn rejects_bad_values_without_echoing_them() {
        let mut p = BASE.to_vec();
        p.push(("WORKOS_ISSUER", "http://insecure.example"));
        p.push(("ENABLE_WRITE_TOOLS", "yes"));
        let issues = Config::from_vars(vars(&p), true, true).unwrap_err();
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|i| !i.problem.contains("insecure")));
    }

    #[test]
    fn write_tools_need_the_kv_binding() {
        let mut p = BASE.to_vec();
        p.push(("ENABLE_WRITE_TOOLS", "true"));
        assert_eq!(
            Config::from_vars(vars(&p), true, false).unwrap_err()[0].name,
            "FEEDBACK"
        );
        assert!(Config::from_vars(vars(&p), true, true).unwrap().write_tools);
    }

    #[test]
    fn top_k_bounds() {
        for bad in ["0", "101", "x", "-1", "2.5"] {
            let p = [("TOP_K", bad), ("ALLOWED_ORIGINS", "https://a.test")];
            assert!(Config::from_vars(vars(&p), true, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn issuer_normalisation_matches_the_typescript_worker() {
        assert_eq!(
            normalise_issuer("AUTH.example.test/some/path?x=1").as_deref(),
            Some("https://auth.example.test")
        );
        assert_eq!(
            normalise_issuer("https://accounts.mukoko.com").as_deref(),
            Some("https://accounts.mukoko.com")
        );
        assert_eq!(normalise_issuer("http://x.test"), None);
        assert_eq!(normalise_issuer("https://u:p@x.test"), None);
        assert_eq!(normalise_issuer("  "), None);
        assert_eq!(normalise_issuer("ftp://x.test"), None);
    }
}
