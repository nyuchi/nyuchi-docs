//! Replays the recorded TypeScript Worker traffic (`rust/parity/golden.json`)
//! against the Rust core and requires the same status, headers, body and side
//! effects (outbound fetches, KV writes, AI Search calls).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // test harness: a failed unwrap is the failure report

mod support;

use docs_core::app::{handle, AppRequest};
use docs_core::platform::Caches;
use serde_json::{json, Map, Value};
use support::{config, kept, load, merge, norm, Mock, JWK};

/// Cases where the Rust Worker deliberately differs from the TypeScript one:
/// a bearer token that was presented and failed verification now gets the
/// RFC 6750 / MCP 401 challenge instead of silent anonymous access.
const CHALLENGED: &[&str] = &[
    "public with bad token",
    "ping with bad token",
    "read_page internal expired token",
    "read_page internal wrong issuer",
    "read_page internal bad signature",
    "read_page internal garbage token",
    "read_page internal unsigned alg none",
];

#[test]
fn replays_every_recorded_case() {
    let golden = load("golden.json");
    let cases = load("cases.json");
    let spec = load("scenarios.json");
    JWK.with(|j| *j.borrow_mut() = golden["jwk"].clone());
    let tokens = golden["tokens"].as_object().unwrap();
    let results = golden["results"].as_array().unwrap();
    assert_eq!(
        results.len(),
        cases.as_array().unwrap().len(),
        "golden.json is stale: re-record it"
    );

    let mut failures = Vec::new();
    for (case, want) in cases.as_array().unwrap().iter().zip(results) {
        let name = case["name"].as_str().unwrap();
        assert_eq!(want["name"], case["name"]);
        let sc = merge(
            &spec["defaults"],
            &spec["scenarios"][case["scenario"].as_str().unwrap()],
        );
        let mock = Mock::new(sc.clone());
        let r = &case["request"];
        let mut headers: Vec<(String, String)> = r["headers"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap().to_owned()))
            .collect();
        if let Some(b) = r["bearer"].as_str() {
            let scheme = r["scheme"].as_str().unwrap_or("Bearer");
            headers.push((
                "authorization".into(),
                format!("{scheme} {}", tokens[b].as_str().unwrap()),
            ));
        }
        let body = r["body"]
            .as_str()
            .unwrap_or("")
            .replace("@@PAD300000@@", &"x".repeat(300_000));
        let req = AppRequest {
            method: r["method"].as_str().unwrap().to_owned(),
            origin: "https://worker.test".to_owned(),
            path: r["path"].as_str().unwrap().to_owned(),
            headers,
            body,
        };
        let startup = Ok(config(&sc));
        let caches = Caches::default();
        let got = futures_executor::block_on(handle(&mock, &caches, &startup, "test", &req));

        let mut problems = Vec::new();
        if CHALLENGED.contains(&name) {
            if got.status != 401 {
                problems.push(format!("expected the 401 challenge, got {}", got.status));
            }
            let www = got
                .headers
                .iter()
                .find(|(k, _)| k == "www-authenticate")
                .map_or("", |(_, v)| v.as_str());
            if !www.contains("error=\"invalid_token\"") || !www.contains("resource_metadata=\"https://worker.test/mcp/.well-known/oauth-protected-resource\"") {
                problems.push(format!("bad challenge header: {www}"));
            }
            if !problems.is_empty() {
                failures.push(format!("{name}: {}", problems.join("; ")));
            }
            continue;
        }

        if u64::from(got.status) != want["status"].as_u64().unwrap() {
            problems.push(format!("status {} != {}", got.status, want["status"]));
        }
        let mut got_headers = Map::new();
        for (k, v) in &got.headers {
            if kept(k) {
                got_headers.insert(k.clone(), json!(v));
            }
        }
        if Value::Object(got_headers.clone()) != want["headers"] {
            problems.push(format!(
                "headers {} != {}",
                Value::Object(got_headers),
                want["headers"]
            ));
        }
        let got_body = got.body.clone().unwrap_or_default();
        let got_body = norm(&got_body);
        if want.get("json").is_some() {
            match serde_json::from_str::<Value>(&got_body) {
                Ok(mut v) => {
                    let mut w = want["json"].clone();
                    if name == "GET health" {
                        for x in [&mut v, &mut w] {
                            x.as_object_mut().unwrap().remove("ts");
                            x.as_object_mut().unwrap().remove("version");
                        }
                    }
                    if v != w {
                        problems.push(format!("body\n  got  {v}\n  want {w}"));
                    }
                }
                Err(_) => problems.push(format!("body is not JSON: {got_body}")),
            }
        } else if got_body != want["body"].as_str().unwrap_or("") {
            problems.push(format!("body {got_body:?} != {:?}", want["body"]));
        }
        let effects = &want["effects"];
        // jose sent its own User-Agent on the JWKS fetch; that header is not part of the contract.
        let strip_jwks_ua = |v: &Value| {
            let mut v = v.clone();
            for f in v.as_array_mut().unwrap() {
                if f["url"].as_str().unwrap().ends_with("/oauth2/jwks") {
                    f.as_object_mut().unwrap().remove("ua");
                }
            }
            v
        };
        let fetches = strip_jwks_ua(&Value::Array(mock.fetches.borrow().clone()));
        let want_fetches = strip_jwks_ua(&effects["fetches"]);
        if fetches != want_fetches {
            problems.push(format!("fetches\n  got  {fetches}\n  want {want_fetches}"));
        }
        let puts = Value::Array(mock.puts.borrow().clone());
        if puts != effects["puts"] {
            problems.push(format!(
                "kv puts\n  got  {puts}\n  want {}",
                effects["puts"]
            ));
        }
        let searches = Value::Array(mock.searches.borrow().clone());
        if searches != effects["searchCalls"] {
            problems.push(format!(
                "search calls\n  got  {searches}\n  want {}",
                effects["searchCalls"]
            ));
        }
        if !problems.is_empty() {
            failures.push(format!("{name}: {}", problems.join("\n  ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        results.len(),
        failures.join("\n\n")
    );
}
