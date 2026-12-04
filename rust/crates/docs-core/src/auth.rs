//! Bearer token verification for WorkOS AuthKit tokens.
//!
//! Checks signature (RS256 against the issuer's JWKS), exact issuer, expiry and
//! not-before, plus an audience when `MCP_AUDIENCE` is configured. Without a
//! configured issuer every caller is anonymous and sees public docs only.

use crate::config::Config;
use crate::docs::{is_internal_path, DOCS_ORIGIN};
use crate::platform::{Caches, HttpRequest, Level, Platform};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};

const PATHS_TTL_MS: f64 = 5.0 * 60.0 * 1000.0;
const JWKS_TTL_MS: f64 = 10.0 * 60.0 * 1000.0;
const JWKS_COOLDOWN_MS: f64 = 30.0 * 1000.0;

/// Who is calling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// No usable credential: public docs only.
    Anonymous,
    /// A verified token.
    Verified {
        /// The `sub` claim, when present.
        subject: Option<String>,
    },
    /// A bearer token was presented and failed verification.
    Rejected,
}

impl Caller {
    /// Whether internal content may be shown.
    pub fn authorized(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }
}

/// Extract the token from `Authorization: Bearer <token>` (scheme is case-insensitive).
pub fn bearer_token(header: &str) -> Option<&str> {
    let (scheme, rest) = header.split_once(|c: char| c.is_whitespace())?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = rest.trim_start();
    (!token.is_empty()).then_some(token)
}

fn b64_json(part: &str) -> Option<Value> {
    let bytes = URL_SAFE_NO_PAD.decode(part).ok()?;
    serde_json::from_slice(&bytes).ok().filter(Value::is_object)
}

async fn load_jwks<P: Platform>(
    p: &P,
    caches: &Caches,
    issuer: &str,
    force: bool,
) -> Result<Vec<Value>, String> {
    let now = p.now_ms();
    if !force {
        if let Some((iss, keys, at)) = caches.jwks.borrow().as_ref() {
            if iss == issuer && now - at < JWKS_TTL_MS {
                return Ok(keys.clone());
            }
        }
    }
    let res = p
        .fetch(HttpRequest {
            method: "GET".to_owned(),
            url: format!("{issuer}/oauth2/jwks"),
            headers: vec![("accept".to_owned(), "application/json".to_owned())],
            body: None,
        })
        .await?;
    if !res.ok() {
        return Err(format!("jwks responded {}", res.status));
    }
    let doc: Value = serde_json::from_str(&res.body).map_err(|_| "jwks is not JSON".to_owned())?;
    let keys = doc
        .get("keys")
        .and_then(Value::as_array)
        .cloned()
        .ok_or("jwks has no keys")?;
    *caches.jwks.borrow_mut() = Some((issuer.to_owned(), keys.clone(), now));
    Ok(keys)
}

fn select_key<'a>(keys: &'a [Value], kid: Option<&str>) -> Option<&'a Value> {
    let mut matching = keys.iter().filter(|k| {
        k.get("kty").and_then(Value::as_str) == Some("RSA")
            && k.get("use")
                .and_then(Value::as_str)
                .is_none_or(|u| u == "sig")
            && k.get("alg")
                .and_then(Value::as_str)
                .is_none_or(|a| a == "RS256")
            && kid.is_none_or(|want| k.get("kid").and_then(Value::as_str) == Some(want))
    });
    let first = matching.next()?;
    // Several candidates and no key id to choose between them is ambiguous.
    if matching.next().is_some() && kid.is_none() {
        return None;
    }
    Some(first)
}

fn audience_ok(claims: &Value, want: &str) -> bool {
    match claims.get("aud") {
        Some(Value::String(a)) => a == want,
        Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(want)),
        _ => false,
    }
}

/// Why a token failed, for logs only (never sent to the caller).
#[derive(Debug, PartialEq, Eq)]
enum Fail {
    Malformed,
    Algorithm,
    NoKey,
    Signature,
    Issuer,
    Expired,
    NotYetValid,
    Audience,
    JwksUnavailable,
}

async fn verify_token<P: Platform>(
    p: &P,
    caches: &Caches,
    cfg: &Config,
    issuer: &str,
    token: &str,
) -> Result<Option<String>, Fail> {
    let mut parts = token.split('.');
    let (Some(h), Some(c), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Fail::Malformed);
    };
    let header = b64_json(h).ok_or(Fail::Malformed)?;
    let claims = b64_json(c).ok_or(Fail::Malformed)?;
    let signature = URL_SAFE_NO_PAD.decode(s).map_err(|_| Fail::Malformed)?;
    if header.get("alg").and_then(Value::as_str) != Some("RS256") {
        return Err(Fail::Algorithm);
    }
    let kid = header.get("kid").and_then(Value::as_str);

    let mut keys = load_jwks(p, caches, issuer, false)
        .await
        .map_err(|_| Fail::JwksUnavailable)?;
    if select_key(&keys, kid).is_none() {
        let now = p.now_ms();
        let cooled = now - *caches.jwks_refetch_at.borrow() >= JWKS_COOLDOWN_MS;
        if cooled {
            *caches.jwks_refetch_at.borrow_mut() = now;
            keys = load_jwks(p, caches, issuer, true)
                .await
                .map_err(|_| Fail::JwksUnavailable)?;
        }
    }
    let key = select_key(&keys, kid).ok_or(Fail::NoKey)?;
    let signing_input = format!("{h}.{c}");
    match p
        .verify_rs256(key, signing_input.as_bytes(), &signature)
        .await
    {
        Ok(true) => {}
        _ => return Err(Fail::Signature),
    }

    if claims.get("iss").and_then(Value::as_str) != Some(issuer) {
        return Err(Fail::Issuer);
    }
    let now_s = (p.now_ms() / 1000.0).floor();
    match claims.get("exp") {
        None => {}
        Some(v) => match v.as_f64() {
            Some(exp) if exp > now_s => {}
            _ => return Err(Fail::Expired),
        },
    }
    if let Some(v) = claims.get("nbf") {
        match v.as_f64() {
            Some(nbf) if nbf <= now_s => {}
            _ => return Err(Fail::NotYetValid),
        }
    }
    if let Some(want) = &cfg.audience {
        if !audience_ok(&claims, want) {
            return Err(Fail::Audience);
        }
    }
    Ok(claims.get("sub").and_then(Value::as_str).map(str::to_owned))
}

/// Identify the caller from the `Authorization` header.
pub async fn authenticate<P: Platform>(
    p: &P,
    caches: &Caches,
    cfg: &Config,
    authorization: Option<&str>,
) -> Caller {
    let Some(issuer) = cfg.workos_issuer.as_deref() else {
        return Caller::Anonymous;
    };
    let Some(token) = authorization.and_then(bearer_token) else {
        return Caller::Anonymous;
    };
    match verify_token(p, caches, cfg, issuer, token).await {
        Ok(subject) => Caller::Verified { subject },
        Err(Fail::JwksUnavailable) => {
            p.log(Level::Warn, "auth.jwks_unavailable", json!({}));
            Caller::Anonymous
        }
        Err(reason) => {
            p.log(
                Level::Info,
                "auth.rejected",
                json!({ "reason": format!("{reason:?}") }),
            );
            Caller::Rejected
        }
    }
}

/// The internal-only path prefixes, cached for five minutes. Empty when the
/// manifest cannot be read (the TypeScript Worker behaved the same).
pub async fn internal_paths<P: Platform>(p: &P, caches: &Caches) -> Vec<String> {
    let now = p.now_ms();
    if let Some((paths, at)) = caches.internal_paths.borrow().as_ref() {
        if now - at < PATHS_TTL_MS {
            return paths.clone();
        }
    }
    let stale = || {
        caches
            .internal_paths
            .borrow()
            .as_ref()
            .map(|(paths, _)| paths.clone())
            .unwrap_or_default()
    };
    let Ok(res) = p
        .fetch(HttpRequest {
            method: "GET".to_owned(),
            url: format!("{DOCS_ORIGIN}/internal-paths.json"),
            headers: Vec::new(),
            body: None,
        })
        .await
    else {
        return stale();
    };
    if !res.ok() {
        return stale();
    }
    let Ok(doc) = serde_json::from_str::<Value>(&res.body) else {
        return stale();
    };
    let paths: Vec<String> = doc
        .get("internalPaths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    *caches.internal_paths.borrow_mut() = Some((paths.clone(), now));
    paths
}

/// Whether a request path is internal-only, per the manifest.
pub async fn path_is_internal<P: Platform>(p: &P, caches: &Caches, pathname: &str) -> bool {
    is_internal_path(&internal_paths(p, caches).await, pathname)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_scheme_is_case_insensitive_and_needs_a_token() {
        assert_eq!(bearer_token("Bearer abc"), Some("abc"));
        assert_eq!(bearer_token("bearer   abc def"), Some("abc def"));
        assert_eq!(bearer_token("Basic abc"), None);
        assert_eq!(bearer_token("Bearer"), None);
        assert_eq!(bearer_token("Bearer   "), None);
    }

    #[test]
    fn key_selection_requires_an_unambiguous_rsa_signing_key() {
        let keys = vec![
            json!({"kty": "RSA", "kid": "a", "use": "sig"}),
            json!({"kty": "RSA", "kid": "b", "alg": "RS512"}),
            json!({"kty": "EC", "kid": "c"}),
        ];
        assert!(select_key(&keys, Some("a")).is_some());
        assert!(select_key(&keys, Some("b")).is_none(), "key alg mismatch");
        assert!(select_key(&keys, Some("c")).is_none(), "not RSA");
        assert!(select_key(&keys, None).is_some(), "exactly one usable key");
        let two = vec![
            json!({"kty": "RSA", "kid": "a"}),
            json!({"kty": "RSA", "kid": "b"}),
        ];
        assert!(select_key(&two, None).is_none(), "ambiguous without kid");
    }

    #[test]
    fn audience_accepts_string_or_array() {
        assert!(audience_ok(&json!({"aud": "x"}), "x"));
        assert!(audience_ok(&json!({"aud": ["y", "x"]}), "x"));
        assert!(!audience_ok(&json!({"aud": "y"}), "x"));
        assert!(!audience_ok(&json!({}), "x"));
    }
}
