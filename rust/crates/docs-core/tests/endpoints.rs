//! Endpoint behaviour beyond parity: startup fail-fast, health and readiness,
//! OAuth protected-resource metadata, the 401 challenge, audience checks and the
//! read-only default.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test harness: a failed unwrap is the failure report

mod support;

use docs_core::app::{handle, AppRequest, Startup};
use docs_core::config::Config;
use docs_core::mcp::Resp;
use docs_core::platform::Caches;
use serde_json::{json, Value};
use support::{config, load, merge, Mock, JWK};

fn setup() -> (Mock, Value) {
    let golden = load("golden.json");
    JWK.with(|j| *j.borrow_mut() = golden["jwk"].clone());
    let spec = load("scenarios.json");
    (Mock::new(merge(&spec["defaults"], &json!({}))), golden)
}

fn req(method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> AppRequest {
    AppRequest {
        method: method.to_owned(),
        origin: "https://docs.example.test".to_owned(),
        path: path.to_owned(),
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        body: body.to_owned(),
    }
}

fn rpc(method: &str, params: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
}

fn call(mock: &Mock, caches: &Caches, startup: &Startup, r: &AppRequest) -> Resp {
    futures_executor::block_on(handle(mock, caches, startup, "9.9.9", r))
}

fn header<'a>(r: &'a Resp, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn body(r: &Resp) -> Value {
    serde_json::from_str(r.body.as_deref().unwrap_or("null")).unwrap()
}

fn cfg(mock: &Mock) -> Config {
    config(&mock.sc)
}

fn mcp_post(token: Option<&str>, payload: &str) -> AppRequest {
    let auth = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![("content-type", "application/json")];
    if let Some(a) = &auth {
        headers.push(("authorization", a));
    }
    req("POST", "/mcp", &headers, payload)
}

#[test]
fn invalid_config_answers_503_except_health_and_never_leaks_values() {
    let (mock, _) = setup();
    let startup: Startup = Config::from_vars(|_| None, false, false);
    assert!(startup.is_err());
    let caches = Caches::default();

    let health = call(&mock, &caches, &startup, &req("GET", "/health", &[], ""));
    assert_eq!(health.status, 200);
    assert_eq!(body(&health)["version"], "9.9.9");

    for (m, path) in [
        ("GET", "/ready"),
        ("POST", "/mcp"),
        ("GET", "/.well-known/oauth-protected-resource"),
    ] {
        let r = call(&mock, &caches, &startup, &req(m, path, &[], "{}"));
        assert_eq!(r.status, 503, "{path}");
        assert_eq!(header(&r, "content-type"), Some("application/problem+json"));
        let b = body(&r);
        assert_eq!(b["status"], 503);
        assert!(
            !b.to_string().contains("TOP_K"),
            "problem body must not list internals"
        );
    }
}

#[test]
fn ready_reports_the_checks() {
    let (mock, _) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let r = call(
        &mock,
        &Caches::default(),
        &startup,
        &req("GET", "/ready", &[], ""),
    );
    assert_eq!(r.status, 200);
    let b = body(&r);
    assert_eq!(b["checks"]["config"], "ok");
    assert_eq!(b["checks"]["auth"], "enabled");
    assert_eq!(b["checks"]["write_tools"], "enabled");
}

#[test]
fn protected_resource_metadata_names_the_issuer_and_the_resource() {
    let (mock, _) = setup();
    let startup: Startup = Ok(cfg(&mock));
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/mcp/.well-known/oauth-protected-resource",
    ] {
        let r = call(
            &mock,
            &Caches::default(),
            &startup,
            &req("GET", path, &[], ""),
        );
        assert_eq!(r.status, 200, "{path}");
        let b = body(&r);
        assert_eq!(b["resource"], "https://docs.example.test/mcp");
        assert_eq!(
            b["authorization_servers"],
            json!(["https://auth.example.test"])
        );
        assert_eq!(b["bearer_methods_supported"], json!(["header"]));
    }
    let mut c = cfg(&mock);
    c.resource = Some("https://docs.nyuchi.com/mcp".to_owned());
    let r = call(
        &mock,
        &Caches::default(),
        &Ok(c),
        &req("GET", "/.well-known/oauth-protected-resource", &[], ""),
    );
    assert_eq!(body(&r)["resource"], "https://docs.nyuchi.com/mcp");
}

#[test]
fn protected_resource_metadata_is_absent_without_an_issuer() {
    let (mock, _) = setup();
    let mut c = cfg(&mock);
    c.workos_issuer = None;
    let r = call(
        &mock,
        &Caches::default(),
        &Ok(c),
        &req("GET", "/.well-known/oauth-protected-resource", &[], ""),
    );
    assert_eq!(r.status, 404);
}

#[test]
fn a_rejected_token_gets_the_rfc_6750_challenge_pointing_at_the_metadata() {
    let (mock, _) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let r = call(
        &mock,
        &Caches::default(),
        &startup,
        &mcp_post(Some("not-a-jwt"), &rpc("ping", &json!({}))),
    );
    assert_eq!(r.status, 401);
    let www = header(&r, "www-authenticate").unwrap();
    assert!(www.starts_with("Bearer error=\"invalid_token\""), "{www}");
    assert!(www.contains(
        "resource_metadata=\"https://docs.example.test/mcp/.well-known/oauth-protected-resource\""
    ));
    assert_eq!(
        header(&r, "access-control-expose-headers"),
        Some("www-authenticate")
    );
    assert_eq!(body(&r)["error"], "invalid_token");
}

#[test]
fn anonymous_callers_are_not_challenged_and_get_public_docs() {
    let (mock, _) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let r = call(
        &mock,
        &Caches::default(),
        &startup,
        &mcp_post(None, &rpc("ping", &json!({}))),
    );
    assert_eq!(r.status, 200);
    assert_eq!(header(&r, "www-authenticate"), None);
}

#[test]
fn without_an_issuer_a_bearer_header_is_ignored_not_challenged() {
    let (mock, golden) = setup();
    let mut c = cfg(&mock);
    c.workos_issuer = None;
    let token = golden["tokens"]["valid"].as_str().unwrap();
    let r = call(
        &mock,
        &Caches::default(),
        &Ok(c),
        &mcp_post(Some(token), &rpc("ping", &json!({}))),
    );
    assert_eq!(r.status, 200);
    assert!(
        mock.fetches.borrow().is_empty(),
        "no JWKS fetch when no issuer is configured"
    );
}

#[test]
fn token_audience_is_enforced_when_configured() {
    let (mock, golden) = setup();
    let mut c = cfg(&mock);
    c.audience = Some("https://docs.nyuchi.com/mcp".to_owned());
    let startup: Startup = Ok(c);
    let status = |name: &str| {
        let token = golden["tokens"][name].as_str().unwrap();
        call(
            &mock,
            &Caches::default(),
            &startup,
            &mcp_post(Some(token), &rpc("ping", &json!({}))),
        )
        .status
    };
    assert_eq!(status("aud-match"), 200);
    assert_eq!(
        status("aud-other"),
        401,
        "token minted for another audience"
    );
    assert_eq!(status("valid"), 401, "token with no aud claim");
}

#[test]
fn a_token_that_is_not_yet_valid_is_rejected() {
    let (mock, golden) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let token = golden["tokens"]["not-yet"].as_str().unwrap();
    let r = call(
        &mock,
        &Caches::default(),
        &startup,
        &mcp_post(Some(token), &rpc("ping", &json!({}))),
    );
    assert_eq!(r.status, 401);
}

#[test]
fn jwks_are_cached_across_requests() {
    let (mock, golden) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let caches = Caches::default();
    let token = golden["tokens"]["valid"].as_str().unwrap();
    for _ in 0..3 {
        assert_eq!(
            call(
                &mock,
                &caches,
                &startup,
                &mcp_post(Some(token), &rpc("ping", &json!({})))
            )
            .status,
            200
        );
    }
    let jwks_fetches = mock
        .fetches
        .borrow()
        .iter()
        .filter(|f| f["url"].as_str().unwrap().ends_with("/oauth2/jwks"))
        .count();
    assert_eq!(jwks_fetches, 1);
}

#[test]
fn an_unreachable_jwks_does_not_lock_out_public_docs() {
    let (mut mock, golden) = setup();
    mock.sc["jwks"] = json!("down");
    let startup: Startup = Ok(cfg(&mock));
    let token = golden["tokens"]["valid"].as_str().unwrap();
    let r = call(
        &mock,
        &Caches::default(),
        &startup,
        &mcp_post(Some(token), &rpc("tools/list", &json!({}))),
    );
    assert_eq!(
        r.status, 200,
        "an outage at the issuer is not the caller's fault"
    );
}

#[test]
fn write_tools_are_off_by_default_and_vanish_from_the_contract() {
    let (mock, _) = setup();
    let mut c = cfg(&mock);
    c.write_tools = false;
    let startup: Startup = Ok(c);
    let caches = Caches::default();

    let list = call(
        &mock,
        &caches,
        &startup,
        &mcp_post(None, &rpc("tools/list", &json!({}))),
    );
    let names: Vec<String> = body(&list)["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 6);
    assert!(names
        .iter()
        .all(|n| !n.contains("feedback") && !n.contains("issue")));
    assert!(body(&list)["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["annotations"]["readOnlyHint"] == true));

    let write = call(
        &mock,
        &caches,
        &startup,
        &mcp_post(
            None,
            &rpc(
                "tools/call",
                &json!({"name": "submit_feedback", "arguments": {"message": "x"}}),
            ),
        ),
    );
    assert_eq!(body(&write)["error"]["code"], -32602);
    assert!(mock.puts.borrow().is_empty(), "nothing was written");
}

#[test]
fn preflight_and_unknown_routes() {
    let (mock, _) = setup();
    let startup: Startup = Ok(cfg(&mock));
    let caches = Caches::default();
    let pre = call(
        &mock,
        &caches,
        &startup,
        &req(
            "OPTIONS",
            "/mcp",
            &[("origin", "https://docs.nyuchi.com")],
            "",
        ),
    );
    assert_eq!(pre.status, 204);
    assert_eq!(
        header(&pre, "access-control-allow-origin"),
        Some("https://docs.nyuchi.com")
    );
    assert_eq!(
        call(&mock, &caches, &startup, &req("GET", "/nope", &[], "")).status,
        404
    );
    assert_eq!(
        call(&mock, &caches, &startup, &req("GET", "/mcp", &[], "")).status,
        405
    );
}
