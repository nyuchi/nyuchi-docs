//! Shared test doubles: a scripted platform driven by `rust/parity/scenarios.json`.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async_trait_impl
)] // shared by several test binaries; a failed unwrap is the failure report; the mock impl has no awaits

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use docs_core::config::{normalise_issuer, Config};
use docs_core::platform::{HttpRequest, HttpResponse, Level, Platform};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

pub const NOW_MS: f64 = 1_796_347_800_000.0;
pub const ISS: &str = "https://auth.example.test";

pub fn parity_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../parity")
}

pub fn load(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(parity_dir().join(name)).unwrap()).unwrap()
}

pub struct Mock {
    pub sc: Value,
    pub fetches: RefCell<Vec<Value>>,
    pub puts: RefCell<Vec<Value>>,
    pub searches: RefCell<Vec<Value>>,
}

impl Mock {
    pub fn new(sc: Value) -> Self {
        Self {
            sc,
            fetches: RefCell::default(),
            puts: RefCell::default(),
            searches: RefCell::default(),
        }
    }
}

pub fn norm(s: &str) -> String {
    let a = Regex::new(r"(feedback|issue):\d{4}-\d\d-\d\dT[\d:.]+Z:[0-9a-f]{8}").unwrap();
    let b = Regex::new(r#""receivedAt":"[^"]+""#).unwrap();
    b.replace_all(&a.replace_all(s, "$1:<TS>:<ID>"), r#""receivedAt":"<TS>""#)
        .into_owned()
}

impl Platform for Mock {
    fn now_ms(&self) -> f64 {
        NOW_MS
    }
    fn now_iso(&self) -> String {
        "2026-12-04T01:30:00.000Z".to_owned()
    }
    fn random_id8(&self) -> String {
        "abcd1234".to_owned()
    }
    fn log(&self, _level: Level, _event: &str, _fields: Value) {}

    async fn ai_search(&self, query: &str, max_results: u32) -> Result<Vec<Value>, String> {
        self.searches.borrow_mut().push(json!({
            "messages": [{"role": "user", "content": query}],
            "ai_search_options": {"retrieval": {"max_num_results": max_results}},
        }));
        match &self.sc["chunks"] {
            Value::String(_) => Err("ai search down".to_owned()),
            Value::Array(a) => Ok(a.clone()),
            _ => Ok(Vec::new()),
        }
    }

    async fn ai_chat(&self, _query: &str, _max: u32) -> Result<Value, String> {
        Ok(self.sc["chat"].clone())
    }

    async fn kv_put(&self, key: &str, value: &str) -> Result<(), String> {
        if self.sc["feedback"] == "throws" {
            return Err("kv down".to_owned());
        }
        self.puts
            .borrow_mut()
            .push(json!({"key": norm(key), "value": norm(value)}));
        Ok(())
    }

    fn has_kv(&self) -> bool {
        self.sc["feedback"] != "absent"
    }

    async fn fetch(&self, req: HttpRequest) -> Result<HttpResponse, String> {
        let h = |n: &str| {
            req.headers
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.clone())
        };
        let mut rec = Map::new();
        rec.insert("url".into(), json!(req.url));
        rec.insert("method".into(), json!(req.method));
        if let Some(k) = h("x-internal-fetch-key") {
            rec.insert("internalKey".into(), json!(k));
        }
        if h("authorization").is_some() {
            rec.insert("hasAuth".into(), json!(true));
        }
        if let Some(ua) = h("user-agent") {
            rec.insert("ua".into(), json!(ua));
        }
        if let Some(b) = &req.body {
            rec.insert("body".into(), json!(norm(b)));
        }
        self.fetches.borrow_mut().push(Value::Object(rec));

        let u = url::Url::parse(&req.url).unwrap();
        let origin = u.origin().ascii_serialization();
        let ok = |status: u16, body: String| Ok(HttpResponse { status, body });
        if origin == ISS && u.path() == "/oauth2/jwks" {
            if self.sc["jwks"] == "down" {
                return ok(503, "no".into());
            }
            return ok(
                200,
                json!({"keys": [JWK.with(|j| j.borrow().clone())]}).to_string(),
            );
        }
        if origin == "https://api.github.com" {
            if self.sc["github"] == "throws" {
                return Err("network down".into());
            }
            return ok(
                u16::try_from(self.sc["github"]["status"].as_u64().unwrap()).unwrap(),
                self.sc["github"]["body"].to_string(),
            );
        }
        if origin == "https://docs.nyuchi.com" {
            if u.path() == "/internal-paths.json" {
                if self.sc["internalPaths"] == "unavailable" {
                    return ok(500, "x".into());
                }
                return ok(
                    200,
                    json!({"internalPaths": self.sc["internalPaths"]}).to_string(),
                );
            }
            let Some(page) = self.sc["pages"].get(u.path()) else {
                return ok(404, "missing".into());
            };
            if page["status"] == "throws" {
                return Err("socket closed".into());
            }
            let mut html = page["html"].as_str().unwrap().to_owned();
            if u.path() == "/long/" {
                html = html.replace("PLACEHOLDER_LONG", &"word ".repeat(6000));
            }
            return ok(
                u16::try_from(page["status"].as_u64().unwrap()).unwrap(),
                html,
            );
        }
        ok(599, "unmocked".into())
    }

    async fn verify_rs256(
        &self,
        jwk: &Value,
        signing_input: &[u8],
        signature: &[u8],
    ) -> Result<bool, String> {
        let n = URL_SAFE_NO_PAD
            .decode(jwk["n"].as_str().ok_or("no n")?)
            .map_err(|e| e.to_string())?;
        let e = URL_SAFE_NO_PAD
            .decode(jwk["e"].as_str().ok_or("no e")?)
            .map_err(|e| e.to_string())?;
        let key = ring::signature::RsaPublicKeyComponents { n: &n, e: &e };
        Ok(key
            .verify(
                &ring::signature::RSA_PKCS1_2048_8192_SHA256,
                signing_input,
                signature,
            )
            .is_ok())
    }
}

thread_local! {
    pub static JWK: RefCell<Value> = const { RefCell::new(Value::Null) };
}

pub fn merge(defaults: &Value, over: &Value) -> Value {
    let mut m = defaults.as_object().unwrap().clone();
    for (k, v) in over.as_object().unwrap() {
        m.insert(k.clone(), v.clone());
    }
    Value::Object(m)
}

pub fn config(sc: &Value) -> Config {
    Config {
        top_k: sc["topK"].as_str().unwrap().parse().unwrap(),
        allowed_origins: sc["allowedOrigins"]
            .as_str()
            .unwrap()
            .split(',')
            .map(str::to_owned)
            .collect(),
        workos_issuer: sc["issuer"].as_str().and_then(normalise_issuer),
        audience: None,
        resource: None,
        github_token: sc["githubToken"]
            .as_bool()
            .unwrap_or(false)
            .then(|| "ghp_fake".to_owned()),
        internal_fetch_key: sc["internalFetchKey"]
            .as_bool()
            .unwrap_or(false)
            .then(|| "ifk_fake".to_owned()),
        write_tools: true,
    }
}

pub fn kept(name: &str) -> bool {
    name == "content-type"
        || name == "allow"
        || name == "vary"
        || name.starts_with("access-control-")
        || name.starts_with("mcp-")
}
