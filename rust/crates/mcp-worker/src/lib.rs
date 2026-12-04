//! workers-rs adapter for the Nyuchi docs MCP server.
//!
//! Everything platform-specific lives here; the protocol, tools, auth and
//! configuration are in `docs-core` and are tested natively.
#![cfg(target_arch = "wasm32")]

use docs_core::app::{handle, AppRequest, Startup};
use docs_core::config::Config;
use docs_core::mcp::Resp;
use docs_core::platform::{Caches, HttpRequest, HttpResponse, Level, Platform};
use docs_webcrypto::js_message;
use serde_json::{json, Value};
use std::cell::OnceCell;
use std::rc::Rc;
use worker::js_sys::{self, Function, Promise, Reflect};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::{event, Context, Env, Fetch, Headers, Method, Request, RequestInit, Response, Result};

const VERSION: &str = match option_env!("NYUCHI_BUILD_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

thread_local! {
    static STARTUP: OnceCell<Rc<Startup>> = const { OnceCell::new() };
    static CACHES: Rc<Caches> = Rc::new(Caches::default());
}

struct Cf {
    env: Env,
}

fn parse_json(text: &str) -> std::result::Result<JsValue, String> {
    js_sys::JSON::parse(text).map_err(|e| js_message(&e))
}

fn stringify(v: &JsValue) -> std::result::Result<Value, String> {
    let s = js_sys::JSON::stringify(v).map_err(|e| js_message(&e))?;
    let s: String = s.into();
    serde_json::from_str(&s).map_err(|e| e.to_string())
}

impl Cf {
    fn binding(&self, name: &str) -> Option<JsValue> {
        Reflect::get(&self.env, &JsValue::from_str(name))
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
    }

    async fn call(
        &self,
        target: &JsValue,
        method: &str,
        arg: &JsValue,
    ) -> std::result::Result<JsValue, String> {
        let f: Function = Reflect::get(target, &JsValue::from_str(method))
            .map_err(|e| js_message(&e))?
            .dyn_into()
            .map_err(|_| format!("{method} is not a function"))?;
        // `Reflect::apply`, not `Function.prototype.call`: the binding is an RPC stub that would
        // treat a property named `call` as a remote method.
        let out =
            Reflect::apply(&f, target, &js_sys::Array::of1(arg)).map_err(|e| js_message(&e))?;
        // Binding methods return thenables (RPC stubs), not necessarily `Promise` instances.
        JsFuture::from(Promise::resolve(&out))
            .await
            .map_err(|e| js_message(&e))
    }

    async fn ai(&self, method: &str, query: &str, max: u32) -> std::result::Result<Value, String> {
        let ai = self
            .binding("NYUCHI_DOCS")
            .ok_or("AI Search binding is missing")?;
        let opts = json!({
            "messages": [{"role": "user", "content": query}],
            "ai_search_options": {"retrieval": {"max_num_results": max}},
        });
        let arg = parse_json(&opts.to_string())?;
        let out = self.call(&ai, method, &arg).await?;
        stringify(&out)
    }
}

impl Platform for Cf {
    fn now_ms(&self) -> f64 {
        js_sys::Date::now()
    }

    fn now_iso(&self) -> String {
        js_sys::Date::new_0().to_iso_string().into()
    }

    fn random_id8(&self) -> String {
        let uuid = Reflect::get(&js_sys::global(), &JsValue::from_str("crypto"))
            .ok()
            .and_then(|c| {
                let f: Function = Reflect::get(&c, &JsValue::from_str("randomUUID"))
                    .ok()?
                    .dyn_into()
                    .ok()?;
                f.call0(&c).ok()?.as_string()
            })
            .unwrap_or_else(|| "00000000".to_owned());
        uuid.chars().take(8).collect()
    }

    fn log(&self, level: Level, event: &str, fields: Value) {
        let mut line = json!({"level": level.as_str(), "event": event, "service": "nyuchi-docs-mcp-rs", "ts": self.now_iso()});
        if let (Some(o), Some(f)) = (line.as_object_mut(), fields.as_object()) {
            for (k, v) in f {
                o.insert(k.clone(), v.clone());
            }
        }
        match level {
            Level::Info => worker::console_log!("{line}"),
            Level::Warn => worker::console_warn!("{line}"),
            Level::Error => worker::console_error!("{line}"),
        }
    }

    async fn ai_search(
        &self,
        query: &str,
        max_results: u32,
    ) -> std::result::Result<Vec<Value>, String> {
        let out = self.ai("search", query, max_results).await?;
        Ok(out
            .get("chunks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    async fn ai_chat(&self, query: &str, max_results: u32) -> std::result::Result<Value, String> {
        self.ai("chatCompletions", query, max_results).await
    }

    async fn kv_put(&self, key: &str, value: &str) -> std::result::Result<(), String> {
        let kv = self.env.kv("FEEDBACK").map_err(|e| e.to_string())?;
        kv.put(key, value)
            .map_err(|e| e.to_string())?
            .execute()
            .await
            .map_err(|e| e.to_string())
    }

    fn has_kv(&self) -> bool {
        self.binding("FEEDBACK").is_some()
    }

    async fn fetch(&self, req: HttpRequest) -> std::result::Result<HttpResponse, String> {
        let headers = Headers::new();
        for (k, v) in &req.headers {
            headers.set(k, v).map_err(|e| e.to_string())?;
        }
        let mut init = RequestInit::new();
        init.with_method(if req.method == "POST" {
            Method::Post
        } else {
            Method::Get
        })
        .with_headers(headers);
        if let Some(b) = &req.body {
            init.with_body(Some(JsValue::from_str(b)));
        }
        let request = Request::new_with_init(&req.url, &init).map_err(|e| e.to_string())?;
        let mut res = Fetch::Request(request)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let body = res.text().await.map_err(|e| e.to_string())?;
        Ok(HttpResponse {
            status: res.status_code(),
            body,
        })
    }

    async fn verify_rs256(
        &self,
        jwk: &Value,
        signing_input: &[u8],
        signature: &[u8],
    ) -> std::result::Result<bool, String> {
        docs_webcrypto::verify_rs256(jwk, signing_input, signature).await
    }
}

fn startup(env: &Env) -> Rc<Startup> {
    STARTUP.with(|cell| {
        cell.get_or_init(|| {
            let cf = Cf { env: env.clone() };
            let get = |name: &str| env.var(name).ok().map(|v| v.to_string());
            let has_ai = cf.binding("NYUCHI_DOCS").is_some();
            Rc::new(Config::from_vars(get, has_ai, cf.has_kv()))
        })
        .clone()
    })
}

fn to_response(r: Resp) -> Result<Response> {
    let mut res = match r.body {
        Some(b) => Response::ok(b)?,
        None => Response::empty()?,
    }
    .with_status(r.status);
    let headers = res.headers_mut();
    for (k, v) in r.headers {
        headers.set(&k, &v)?;
    }
    Ok(res)
}

#[event(start)]
fn start() {
    // A panic becomes one structured error line instead of a silent trap.
    std::panic::set_hook(Box::new(|info| {
        let line = json!({"level": "error", "event": "panic", "service": "nyuchi-docs-mcp-rs", "message": info.to_string()});
        worker::console_error!("{line}");
    }));
}

#[event(fetch)]
async fn fetch(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let url = req.url()?;
    let method = req.method().to_string();
    let headers: Vec<(String, String)> = req
        .headers()
        .entries()
        .map(|(k, v)| (k.to_lowercase(), v))
        .collect();
    let body = if method == "GET" || method == "HEAD" {
        String::new()
    } else {
        req.text().await.unwrap_or_default()
    };
    let app_req = AppRequest {
        method,
        origin: url.origin().ascii_serialization(),
        path: url.path().to_owned(),
        headers,
        body,
    };
    let cf = Cf { env: env.clone() };
    let startup = startup(&env);
    let caches = CACHES.with(Rc::clone);
    let out = handle(&cf, &caches, &startup, VERSION, &app_req).await;
    to_response(out)
}
