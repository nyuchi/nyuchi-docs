//! Top-level routing: `/health`, `/ready`, protected-resource metadata, `/mcp`.

use crate::auth::{authenticate, Caller};
use crate::config::{Config, ConfigIssue};
use crate::cors::cors_headers;
use crate::mcp::{handle_mcp, McpCtx, McpRequest, Resp};
use crate::platform::{Caches, Level, Platform};
use serde_json::{json, Value};

/// The inbound request as the core sees it.
pub struct AppRequest {
    /// HTTP method, upper case.
    pub method: String,
    /// Origin of the request URL, e.g. `https://docs.nyuchi.com`.
    pub origin: String,
    /// Path without the query string.
    pub path: String,
    /// Header names (lower case) and values.
    pub headers: Vec<(String, String)>,
    /// Body text.
    pub body: String,
}

impl AppRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Outcome of the one-time startup check.
pub type Startup = Result<Config, Vec<ConfigIssue>>;

fn problem(status: u16, title: &str, detail: &str) -> Resp {
    let body = json!({"type": "about:blank", "title": title, "status": status, "detail": detail});
    Resp {
        status,
        headers: vec![(
            "content-type".to_owned(),
            "application/problem+json".to_owned(),
        )],
        body: Some(body.to_string()),
    }
}

fn resource_url(cfg: Option<&Config>, req: &AppRequest) -> String {
    cfg.and_then(|c| c.resource.clone())
        .unwrap_or_else(|| format!("{}/mcp", req.origin))
}

fn metadata_url(cfg: Option<&Config>, req: &AppRequest) -> String {
    format!(
        "{}/.well-known/oauth-protected-resource",
        resource_url(cfg, req)
    )
}

fn challenge(cfg: &Config, req: &AppRequest) -> Resp {
    let www = format!(
        "Bearer error=\"invalid_token\", error_description=\"The access token is invalid or expired\", resource_metadata=\"{}\"",
        metadata_url(Some(cfg), req)
    );
    Resp::json(401, &json!({"error": "invalid_token", "error_description": "The access token is invalid or expired"}))
        .with_header("www-authenticate", &www)
        .with_header("access-control-expose-headers", "www-authenticate")
}

fn protected_resource(cfg: &Config, req: &AppRequest) -> Resp {
    let Some(issuer) = &cfg.workos_issuer else {
        return Resp {
            status: 404,
            headers: text_headers(),
            body: Some("Not found".to_owned()),
        };
    };
    Resp::json(
        200,
        &json!({
            "resource": resource_url(Some(cfg), req),
            "authorization_servers": [issuer],
            "bearer_methods_supported": ["header"],
            "resource_name": "Nyuchi Docs MCP",
        }),
    )
}

fn text_headers() -> Vec<(String, String)> {
    vec![(
        "content-type".to_owned(),
        "text/plain;charset=UTF-8".to_owned(),
    )]
}

fn is_prm_path(path: &str) -> bool {
    matches!(
        path,
        "/.well-known/oauth-protected-resource"
            | "/.well-known/oauth-protected-resource/mcp"
            | "/mcp/.well-known/oauth-protected-resource"
    )
}

fn ready(cfg: &Config, p: &impl Platform) -> Resp {
    Resp::json(
        200,
        &json!({
            "ok": true,
            "checks": {
                "config": "ok",
                "ai_search": "bound",
                "feedback": if p.has_kv() { "bound" } else { "disabled" },
                "auth": if cfg.workos_issuer.is_some() { "enabled" } else { "anonymous-only" },
                "write_tools": if cfg.write_tools { "enabled" } else { "disabled" },
            },
        }),
    )
}

/// Handle one request. `startup` is the result of validating configuration
/// once per isolate; when it failed every route except `/health` answers 503.
pub async fn handle<P: Platform>(
    p: &P,
    caches: &Caches,
    startup: &Startup,
    version: &str,
    req: &AppRequest,
) -> Resp {
    let started = p.now_ms();
    let cfg = startup.as_ref().ok();
    let allowed: &[String] = cfg.map_or(&[], |c| c.allowed_origins.as_slice());
    let cors = cors_headers(allowed, req.header("origin"));

    let mut caller_label = "anonymous";
    let mut resp = route(p, caches, startup, version, req, &mut caller_label).await;
    if req.method == "OPTIONS" {
        resp = Resp {
            status: 204,
            headers: Vec::new(),
            body: None,
        };
    }
    for (name, value) in cors {
        resp = resp.with_header(&name, &value);
    }
    p.log(
        if resp.status >= 500 {
            Level::Error
        } else {
            Level::Info
        },
        "request",
        json!({
            "method": req.method,
            "path": req.path,
            "status": resp.status,
            "ms": (p.now_ms() - started).round(),
            "caller": caller_label,
            "version": version,
        }),
    );
    resp
}

async fn route<P: Platform>(
    p: &P,
    caches: &Caches,
    startup: &Startup,
    version: &str,
    req: &AppRequest,
    caller_label: &mut &'static str,
) -> Resp {
    if req.method == "OPTIONS" {
        return Resp {
            status: 204,
            headers: Vec::new(),
            body: None,
        };
    }
    if req.method == "GET" && req.path == "/health" {
        return Resp::json(
            200,
            &json!({"ok": true, "ts": p.now_ms(), "version": version}),
        );
    }
    let cfg = match startup {
        Ok(cfg) => cfg,
        Err(issues) => {
            let names: Vec<Value> = issues.iter().map(|i| json!(i.to_string())).collect();
            p.log(
                Level::Error,
                "startup.invalid_config",
                json!({"issues": names}),
            );
            return problem(
                503,
                "Service misconfigured",
                "The service is not configured correctly. See the Worker logs.",
            );
        }
    };
    if req.method == "GET" && req.path == "/ready" {
        return ready(cfg, p);
    }
    if req.method == "GET" && is_prm_path(&req.path) {
        return protected_resource(cfg, req);
    }
    if req.path == "/mcp" || req.path == "/mcp/" {
        let caller = authenticate(p, caches, cfg, req.header("authorization")).await;
        *caller_label = match caller {
            Caller::Anonymous => "anonymous",
            Caller::Verified { .. } => "verified",
            Caller::Rejected => "rejected",
        };
        if caller == Caller::Rejected {
            return challenge(cfg, req);
        }
        let ctx = McpCtx {
            p,
            caches,
            cfg,
            caller: &caller,
        };
        let mreq = McpRequest {
            method: &req.method,
            headers: &req.headers,
            body: &req.body,
        };
        return handle_mcp(&ctx, &mreq).await;
    }
    Resp {
        status: 404,
        headers: text_headers(),
        body: Some("Not found".to_owned()),
    }
}
