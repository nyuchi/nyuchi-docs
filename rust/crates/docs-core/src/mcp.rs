//! The MCP endpoint: JSON-RPC 2.0 over Streamable HTTP in JSON mode, serving
//! both protocol eras the TypeScript SDK served: the 2025 `initialize`
//! handshake (stateless) and the 2026-07-28 per-request envelope.

use crate::auth::Caller;
use crate::config::Config;
use crate::jsutil::{js_truthy, received_type};
use crate::platform::{Caches, Platform};
use crate::tools::{call_tool, tools_list, Tool};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Map, Value};

const LEGACY_VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
const LATEST_LEGACY: &str = "2025-11-25";
const MODERN_VERSION: &str = "2026-07-28";
const PV_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_BATCH: usize = 100;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str =
    "Read and search the Nyuchi engineering + product documentation at docs.nyuchi.com, \
and send feedback or raise issues about it. Prefer nyuchi_docs_search to locate pages, \
nyuchi_docs_read_page for full page text, nyuchi_docs_ask for synthesized answers with \
citations. Use nyuchi_docs_submit_feedback for corrections/comments and \
nyuchi_docs_raise_issue for actionable problems. The unprefixed names (search_docs, \u{2026}) \
are deprecated aliases.";

fn server_info() -> Value {
    json!({"name": "nyuchi-docs", "title": "Nyuchi Docs", "version": "2.0.0"})
}

fn instructions(write_tools: bool) -> String {
    if write_tools {
        INSTRUCTIONS.to_owned()
    } else {
        "Read and search the Nyuchi engineering + product documentation at docs.nyuchi.com. \
Prefer nyuchi_docs_search to locate pages, nyuchi_docs_read_page for full page text, \
nyuchi_docs_ask for synthesized answers with citations. The unprefixed names (search_docs, \u{2026}) \
are deprecated aliases. This server is read-only."
            .to_owned()
    }
}

/// An HTTP response produced by the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resp {
    /// Status code.
    pub status: u16,
    /// Header name and value pairs (names lower case).
    pub headers: Vec<(String, String)>,
    /// Body, if any.
    pub body: Option<String>,
}

impl Resp {
    /// A JSON response.
    pub fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Some(value.to_string()),
        }
    }

    /// A 202 with no body.
    pub fn accepted() -> Self {
        Self {
            status: 202,
            headers: Vec::new(),
            body: None,
        }
    }

    /// Add or replace a header.
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.retain(|(n, _)| n != name);
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// The parts of the inbound request the MCP engine reads.
pub struct McpRequest<'a> {
    /// HTTP method, upper case.
    pub method: &'a str,
    /// Lower-case header names.
    pub headers: &'a [(String, String)],
    /// Body text.
    pub body: &'a str,
}

impl McpRequest<'_> {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Everything a tool call needs.
pub struct McpCtx<'a, P: Platform> {
    /// Runtime services.
    pub p: &'a P,
    /// Per-isolate caches.
    pub caches: &'a Caches,
    /// Validated configuration.
    pub cfg: &'a Config,
    /// Who is calling.
    pub caller: &'a Caller,
}

// ---- JSON-RPC shapes ------------------------------------------------------

fn error_resp(status: u16, code: i64, message: &str, data: Option<Value>, id: &Value) -> Resp {
    let mut error = json!({"code": code, "message": message});
    if let (Some(d), Some(o)) = (data, error.as_object_mut()) {
        o.insert("data".to_owned(), d);
    }
    Resp::json(status, &json!({"jsonrpc": "2.0", "error": error, "id": id}))
}

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"result": result, "jsonrpc": "2.0", "id": id})
}

fn is_request_id(v: &Value) -> bool {
    v.is_string()
        || v.as_f64()
            .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
}

fn only_keys(o: &Map<String, Value>, allowed: &[&str]) -> bool {
    o.keys().all(|k| allowed.contains(&k.as_str()))
}

fn params_ok(o: &Map<String, Value>) -> bool {
    match o.get("params") {
        None => true,
        Some(Value::Object(p)) => p.get("_meta").is_none_or(Value::is_object),
        Some(_) => false,
    }
}

fn base_ok(o: &Map<String, Value>) -> bool {
    o.get("jsonrpc").and_then(Value::as_str) == Some("2.0") && params_ok(o)
}

fn is_request(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        base_ok(o)
            && only_keys(o, &["jsonrpc", "id", "method", "params"])
            && o.get("method").is_some_and(Value::is_string)
            && o.get("id").is_some_and(is_request_id)
    })
}

fn is_notification(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        base_ok(o)
            && only_keys(o, &["jsonrpc", "method", "params"])
            && o.get("method").is_some_and(Value::is_string)
    })
}

fn is_result_response(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        o.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && only_keys(o, &["jsonrpc", "id", "result"])
            && o.get("id").is_some_and(is_request_id)
            && o.get("result").is_some_and(Value::is_object)
    })
}

fn is_error_response(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        o.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && only_keys(o, &["jsonrpc", "id", "error"])
            && o.get("id").is_none_or(is_request_id)
            && o.get("error").and_then(Value::as_object).is_some_and(|e| {
                e.get("code")
                    .and_then(Value::as_f64)
                    .is_some_and(|c| c.fract() == 0.0)
                    && e.get("message").is_some_and(Value::is_string)
            })
    })
}

fn is_message(v: &Value) -> bool {
    is_request(v) || is_notification(v) || is_result_response(v) || is_error_response(v)
}

fn echoable_id(body: &Value) -> Value {
    match body.get("id") {
        Some(id) if body.is_object() && is_request_id(id) => id.clone(),
        _ => Value::Null,
    }
}

fn json_content_type(header: Option<&str>) -> bool {
    header.is_some_and(|h| {
        h.split(';')
            .next()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
    })
}

/// One zod `invalid_type` issue, in the order and shape zod prints it.
fn invalid_type(expected: &str, path: &[&str], received: &str) -> Value {
    json!({
        "expected": expected,
        "code": "invalid_type",
        "path": path,
        "message": format!("Invalid input: expected {expected}, received {received}"),
    })
}

fn issues_text(issues: &[Value]) -> String {
    serde_json::to_string_pretty(issues).unwrap_or_default()
}

// ---- method handlers (shared by both eras) -------------------------------

fn params_object<'a>(
    request: &'a Value,
    issues: &mut Vec<Value>,
) -> Option<&'a Map<String, Value>> {
    match request.get("params") {
        Some(Value::Object(o)) => Some(o),
        other => {
            issues.push(invalid_type("object", &["params"], received_type(other)));
            None
        }
    }
}

fn initialize_issues(request: &Value) -> Vec<Value> {
    let mut issues = Vec::new();
    let Some(p) = params_object(request, &mut issues) else {
        return issues;
    };
    let field = |k: &str| p.get(k);
    if !field("protocolVersion").is_some_and(Value::is_string) {
        issues.push(invalid_type(
            "string",
            &["params", "protocolVersion"],
            received_type(field("protocolVersion")),
        ));
    }
    if !field("capabilities").is_some_and(Value::is_object) {
        issues.push(invalid_type(
            "object",
            &["params", "capabilities"],
            received_type(field("capabilities")),
        ));
    }
    match field("clientInfo") {
        Some(Value::Object(ci)) => {
            for k in ["name", "version"] {
                if !ci.get(k).is_some_and(Value::is_string) {
                    issues.push(invalid_type(
                        "string",
                        &["params", "clientInfo", k],
                        received_type(ci.get(k)),
                    ));
                }
            }
        }
        other => issues.push(invalid_type(
            "object",
            &["params", "clientInfo"],
            received_type(other),
        )),
    }
    issues
}

fn legacy_initialize(request: &Value, id: &Value, write_tools: bool) -> Value {
    let issues = initialize_issues(request);
    if !issues.is_empty() {
        return rpc_error(id, -32603, &issues_text(&issues));
    }
    let requested = request
        .pointer("/params/protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = if LEGACY_VERSIONS.contains(&requested) {
        requested
    } else {
        LATEST_LEGACY
    };
    rpc_result(
        id,
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": server_info(),
            "instructions": instructions(write_tools),
        }),
    )
}

/// Parsed `tools/call` parameters, or the JSON-RPC error to answer with.
fn parse_call(request: &Value, id: &Value) -> Result<(String, Map<String, Value>), Value> {
    let mut issues = Vec::new();
    let params = params_object(request, &mut issues);
    let mut name = None;
    let mut arguments = Map::new();
    if let Some(p) = params {
        match p.get("name") {
            Some(Value::String(s)) => name = Some(s.clone()),
            other => issues.push(invalid_type(
                "string",
                &["params", "name"],
                received_type(other),
            )),
        }
        match p.get("arguments") {
            None => {}
            Some(Value::Object(a)) => arguments = a.clone(),
            Some(other) => issues.push(invalid_type(
                "record",
                &["params", "arguments"],
                received_type(Some(other)),
            )),
        }
    }
    match (issues.is_empty(), name) {
        (true, Some(n)) => Ok((n, arguments)),
        _ => Err(rpc_error(
            id,
            -32602,
            &format!("Invalid tools/call request: {}", issues_text(&issues)),
        )),
    }
}

/// Run `tools/call`. Returns the result object, or a JSON-RPC error value.
async fn run_call<P: Platform>(
    ctx: &McpCtx<'_, P>,
    request: &Value,
    id: &Value,
) -> Result<Value, Value> {
    let (name, arguments) = parse_call(request, id)?;
    let Some(tool) = Tool::lookup(&name, ctx.cfg.write_tools) else {
        return Err(rpc_error(id, -32602, &format!("Tool {name} not found")));
    };
    let r = call_tool(
        ctx.p, ctx.caches, ctx.cfg, ctx.caller, tool, &name, &arguments,
    )
    .await;
    let mut result = Map::new();
    result.insert(
        "content".to_owned(),
        json!([{"type": "text", "text": r.text}]),
    );
    if r.is_error {
        result.insert("isError".to_owned(), json!(true));
    }
    Ok(Value::Object(result))
}

// ---- legacy era -----------------------------------------------------------

async fn legacy_request<P: Platform>(ctx: &McpCtx<'_, P>, request: &Value) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    match request.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => legacy_initialize(request, &id, ctx.cfg.write_tools),
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => rpc_result(&id, json!({"tools": tools_list(ctx.cfg.write_tools)})),
        "tools/call" => match run_call(ctx, request, &id).await {
            Ok(result) => rpc_result(&id, result),
            Err(e) => e,
        },
        _ => rpc_error(&id, -32601, "Method not found"),
    }
}

async fn serve_legacy<P: Platform>(ctx: &McpCtx<'_, P>, req: &McpRequest<'_>) -> Resp {
    if !json_content_type(req.header("content-type")) {
        return error_resp(
            415,
            -32000,
            "Unsupported Media Type: Content-Type must be application/json",
            None,
            &Value::Null,
        );
    }
    if req.body.len() > MAX_BODY {
        return error_resp(
            413,
            -32000,
            &format!("Payload Too Large: Request body must not exceed {MAX_BODY} bytes"),
            None,
            &Value::Null,
        );
    }
    let Ok(raw) = serde_json::from_str::<Value>(req.body) else {
        return error_resp(400, -32700, "Parse error: Invalid JSON", None, &Value::Null);
    };
    let is_batch = raw.is_array();
    let messages: Vec<Value> = match raw {
        Value::Array(items) => {
            if items.len() > MAX_BATCH {
                return error_resp(
                    400,
                    -32600,
                    &format!("Invalid Request: Batch must not exceed {MAX_BATCH} messages"),
                    None,
                    &Value::Null,
                );
            }
            items
        }
        single => vec![single],
    };
    if !messages.iter().all(is_message) {
        return error_resp(
            400,
            -32700,
            "Parse error: Invalid JSON-RPC message",
            None,
            &Value::Null,
        );
    }
    let inits = messages
        .iter()
        .filter(|m| is_request(m) && m.get("method").and_then(Value::as_str) == Some("initialize"))
        .count();
    if inits > 0 && messages.len() > 1 {
        return error_resp(
            400,
            -32600,
            "Invalid Request: Only one initialization request is allowed",
            None,
            &Value::Null,
        );
    }
    let mut responses = Vec::new();
    for m in messages.iter().filter(|m| is_request(m)) {
        responses.push(legacy_request(ctx, m).await);
    }
    if responses.is_empty() {
        return Resp::accepted();
    }
    if is_batch {
        Resp::json(200, &Value::Array(responses))
    } else {
        Resp::json(200, &responses.remove(0))
    }
}

// ---- modern era -----------------------------------------------------------

struct Rejection {
    status: u16,
    code: i64,
    message: String,
    data: Option<Value>,
}

fn reject(status: u16, code: i64, message: &str, data: Option<Value>) -> Rejection {
    Rejection {
        status,
        code,
        message: message.to_owned(),
        data,
    }
}

fn mismatch(header: &str, body: &str) -> Rejection {
    reject(
        400,
        HEADER_MISMATCH,
        &format!("Bad Request: the request headers and body disagree: {body}"),
        Some(json!({"mismatch": {"header": header, "body": body}})),
    )
}

fn meta_of(params: Option<&Value>) -> Option<&Map<String, Value>> {
    params?.get("_meta")?.as_object()
}

fn has_claim(params: Option<&Value>) -> bool {
    meta_of(params).is_some_and(|m| m.contains_key(PV_KEY))
}

fn claim_version(params: Option<&Value>) -> Option<&str> {
    meta_of(params)?.get(PV_KEY)?.as_str()
}

fn is_modern(version: &str) -> bool {
    version >= MODERN_VERSION
}

/// Issues in the per-request envelope: missing required keys first, then type errors.
fn envelope_issues(meta: &Map<String, Value>) -> Vec<(&'static str, String)> {
    let mut issues = Vec::new();
    for key in [PV_KEY, CAPS_KEY] {
        if !meta.contains_key(key) {
            issues.push((key, "missing".to_owned()));
        }
    }
    if let Some(v) = meta.get(PV_KEY) {
        if !v.is_string() {
            issues.push((
                PV_KEY,
                format!(
                    "Invalid input: expected string, received {}",
                    received_type(Some(v))
                ),
            ));
        }
    }
    if let Some(v) = meta.get(CAPS_KEY) {
        if !v.is_object() {
            issues.push((
                CAPS_KEY,
                format!(
                    "Invalid input: expected object, received {}",
                    received_type(Some(v))
                ),
            ));
        }
    }
    issues
}

fn envelope_rejection(key: &str, problem: &str) -> Rejection {
    reject(
        400,
        -32602,
        &format!("Invalid _meta envelope for protocol revision {MODERN_VERSION}: {key}: {problem}"),
        Some(json!({"envelope": {"key": key, "problem": problem}})),
    )
}

fn carries_valid_claim(params: Option<&Value>) -> bool {
    has_claim(params)
        && claim_version(params).is_some_and(is_modern)
        && meta_of(params).is_some_and(|m| envelope_issues(m).is_empty())
}

enum Route<'a> {
    Reject(Rejection),
    Modern {
        request: bool,
        message: &'a Value,
        revision: Option<String>,
    },
    Legacy {
        reason: &'static str,
        requested: Option<String>,
    },
}

fn ows(v: &str) -> &str {
    v.trim_matches(|c| c == ' ' || c == '\t')
}

fn classify<'a>(req: &McpRequest<'_>, body: &'a Value) -> Route<'a> {
    let header_version = req.header("mcp-protocol-version").map(ows);
    let method_header = req.header("mcp-method").map(ows);
    let header_modern = header_version.is_some_and(is_modern);

    if let Some(items) = body.as_array() {
        if items.is_empty() {
            return Route::Reject(reject(
                400,
                -32600,
                "Bad Request: empty JSON-RPC batch",
                None,
            ));
        }
        for item in items {
            if has_claim(item.get("params")) {
                return Route::Reject(reject(
                    400,
                    -32600,
                    "Bad Request: JSON-RPC batches may not contain requests for protocol revision 2026-07-28 or later",
                    None,
                ));
            }
            if !is_message(item) {
                return Route::Reject(reject(
                    400,
                    -32600,
                    "Bad Request: JSON-RPC batch contains an invalid message",
                    None,
                ));
            }
        }
        return Route::Legacy {
            reason: "batch",
            requested: None,
        };
    }
    if is_result_response(body) || is_error_response(body) {
        return Route::Legacy {
            reason: "response",
            requested: None,
        };
    }
    let params = body.get("params");
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    if is_request(body) {
        if method == "initialize" && !carries_valid_claim(params) {
            if header_modern {
                return Route::Reject(mismatch(
                    header_version.unwrap_or(""),
                    "an initialize request (legacy handshake) was sent with a modern MCP-Protocol-Version header",
                ));
            }
            let requested = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            return Route::Legacy {
                reason: "initialize",
                requested,
            };
        }
        if has_claim(params) {
            if let Some((key, problem)) =
                meta_of(params).and_then(|m| envelope_issues(m).into_iter().next())
            {
                return Route::Reject(envelope_rejection(key, &problem));
            }
            let claimed = claim_version(params);
            if let (Some(h), Some(c)) = (header_version, claimed) {
                if h != c {
                    return Route::Reject(mismatch(
                        h,
                        &format!("the body envelope names protocol version {c} but the MCP-Protocol-Version header names {h}"),
                    ));
                }
            }
            if let Some(mh) = method_header {
                if mh != method {
                    return Route::Reject(mismatch(
                        mh,
                        &format!(
                            "the body names method {method} but the Mcp-Method header names {mh}"
                        ),
                    ));
                }
            }
            return Route::Modern {
                request: true,
                message: body,
                revision: claimed.map(str::to_owned),
            };
        }
        if header_modern {
            let missing: Vec<String> = match meta_of(params) {
                None => vec!["_meta".to_owned()],
                Some(m) => {
                    let miss: Vec<String> = envelope_issues(m)
                        .into_iter()
                        .filter(|(_, p)| p == "missing")
                        .map(|(k, _)| k.to_owned())
                        .collect();
                    if miss.is_empty() {
                        vec![PV_KEY.to_owned()]
                    } else {
                        miss
                    }
                }
            };
            return Route::Reject(reject(
                400,
                -32602,
                &format!(
                    "Invalid params: the MCP-Protocol-Version header names protocol revision {}, but the request is missing the required per-request envelope key(s): {}",
                    header_version.unwrap_or(""),
                    missing.join(", ")
                ),
                Some(json!({"envelope": {"missing": missing}})),
            ));
        }
        return Route::Legacy {
            reason: "no-claim",
            requested: header_version.map(str::to_owned),
        };
    }
    if is_notification(body) {
        if has_claim(params) {
            let Some(claimed) = claim_version(params) else {
                let issue = meta_of(params)
                    .and_then(|m| envelope_issues(m).into_iter().find(|(k, _)| *k == PV_KEY))
                    .unwrap_or((PV_KEY, "expected a protocol version string".to_owned()));
                return Route::Reject(envelope_rejection(issue.0, &issue.1));
            };
            if let Some(h) = header_version {
                if h != claimed {
                    return Route::Reject(mismatch(
                        h,
                        &format!("the notification envelope names protocol version {claimed} but the MCP-Protocol-Version header names {h}"),
                    ));
                }
            }
            if is_modern(claimed) {
                if let Some(mh) = method_header {
                    if mh != method {
                        return Route::Reject(mismatch(
                            mh,
                            &format!("the notification body names method {method} but the Mcp-Method header names {mh}"),
                        ));
                    }
                }
            }
            return Route::Modern {
                request: false,
                message: body,
                revision: Some(claimed.to_owned()),
            };
        }
        if header_modern {
            if let Some(mh) = method_header {
                if mh != method {
                    return Route::Reject(mismatch(
                        mh,
                        &format!("the notification body names method {method} but the Mcp-Method header names {mh}"),
                    ));
                }
            }
            return Route::Modern {
                request: false,
                message: body,
                revision: header_version.map(str::to_owned),
            };
        }
        return Route::Legacy {
            reason: "notification",
            requested: header_version.map(str::to_owned),
        };
    }
    Route::Reject(reject(
        400,
        -32600,
        "Bad Request: the request body is not a valid JSON-RPC message",
        None,
    ))
}

/// Decode an `Mcp-Name` header value, which may be a `=?base64?...?=` sentinel.
fn decode_name(value: &str) -> Option<String> {
    match value
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    {
        None => Some(value.to_owned()),
        Some(b64) => String::from_utf8(STANDARD.decode(b64).ok()?).ok(),
    }
}

fn name_source(method: &str) -> Option<&'static str> {
    match method {
        "tools/call" | "prompts/get" => Some("name"),
        "resources/read" => Some("uri"),
        "tasks/get" | "tasks/update" | "tasks/cancel" => Some("taskId"),
        _ => None,
    }
}

fn validate_standard_headers(
    req: &McpRequest<'_>,
    message: &Value,
    revision: Option<&str>,
) -> Option<Rejection> {
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    if req.header("mcp-protocol-version").is_none() {
        let body = match revision {
            Some(c) => format!("the body envelope names protocol version {c} but the required MCP-Protocol-Version header is absent"),
            None => "the body carries a modern per-request envelope but the required MCP-Protocol-Version header is absent".to_owned(),
        };
        return Some(mismatch("(missing)", &body));
    }
    if req.header("mcp-method").is_none() {
        return Some(mismatch(
            "(missing)",
            &format!("the body names method {method} but the required Mcp-Method header is absent"),
        ));
    }
    let field = name_source(method)?;
    let body_value = message
        .get("params")
        .and_then(|p| p.get(field))
        .and_then(Value::as_str);
    let Some(header) = req.header("mcp-name").map(ows) else {
        return body_value.map(|v| {
            mismatch("(missing)", &format!("the body carries params.{field}=\"{v}\" but the required Mcp-Name header is absent"))
        });
    };
    let Some(decoded) = decode_name(header) else {
        return Some(mismatch(
            header,
            "the Mcp-Name header carries an invalid Base64 sentinel value",
        ));
    };
    match body_value {
        Some(v) if v != decoded => Some(mismatch(
            header,
            &format!("the body carries params.{field}=\"{v}\" but the Mcp-Name header names \"{decoded}\""),
        )),
        _ => None,
    }
}

fn modern_meta() -> Value {
    json!({SERVER_INFO_KEY: server_info()})
}

async fn serve_modern<P: Platform>(
    ctx: &McpCtx<'_, P>,
    req: &McpRequest<'_>,
    message: &Value,
    is_request_message: bool,
    revision: Option<&str>,
) -> Resp {
    let echo = echoable_id(message);
    if revision != Some(MODERN_VERSION) {
        let requested = revision.unwrap_or("unknown");
        return error_resp(
            400,
            UNSUPPORTED_VERSION,
            &format!("Unsupported protocol version: {requested}"),
            Some(json!({"supported": [MODERN_VERSION], "requested": requested})),
            &echo,
        );
    }
    if is_request_message {
        if let Some(r) = validate_standard_headers(req, message, revision) {
            return error_resp(r.status, r.code, &r.message, r.data, &echo);
        }
    } else {
        return Resp::accepted();
    }
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    match message.get("method").and_then(Value::as_str).unwrap_or("") {
        "server/discover" => Resp::json(
            200,
            &rpc_result(
                &id,
                json!({
                    "supportedVersions": [MODERN_VERSION],
                    "capabilities": {"tools": {"listChanged": true}},
                    "instructions": instructions(ctx.cfg.write_tools),
                    "resultType": "complete",
                    "ttlMs": 0,
                    "cacheScope": "private",
                    "_meta": modern_meta(),
                }),
            ),
        ),
        "tools/list" => Resp::json(
            200,
            &rpc_result(
                &id,
                json!({
                    "tools": tools_list(ctx.cfg.write_tools),
                    "resultType": "complete",
                    "ttlMs": 0,
                    "cacheScope": "private",
                    "_meta": modern_meta(),
                }),
            ),
        ),
        "tools/call" => match run_call(ctx, message, &id).await {
            Ok(Value::Object(mut result)) => {
                result.insert("resultType".to_owned(), json!("complete"));
                result.insert("_meta".to_owned(), modern_meta());
                Resp::json(200, &rpc_result(&id, Value::Object(result)))
            }
            Ok(other) => Resp::json(200, &rpc_result(&id, other)),
            Err(e) => Resp::json(200, &e),
        },
        _ => Resp::json(404, &rpc_error(&id, -32601, "Method not found")),
    }
}

async fn serve_modern_entry<P: Platform>(ctx: &McpCtx<'_, P>, req: &McpRequest<'_>) -> Resp {
    if !json_content_type(req.header("content-type")) {
        return error_resp(
            415,
            -32000,
            "Unsupported Media Type: Content-Type must be application/json",
            None,
            &Value::Null,
        );
    }
    if req.body.len() > MAX_BODY {
        return error_resp(
            413,
            -32000,
            &format!("Payload Too Large: Request body must not exceed {MAX_BODY} bytes"),
            None,
            &Value::Null,
        );
    }
    let Ok(body) = serde_json::from_str::<Value>(req.body) else {
        return error_resp(
            400,
            -32700,
            "Parse error: the request body is not valid JSON",
            None,
            &Value::Null,
        );
    };
    match classify(req, &body) {
        Route::Reject(r) => error_resp(r.status, r.code, &r.message, r.data, &echoable_id(&body)),
        Route::Modern {
            request,
            message,
            revision,
        } => serve_modern(ctx, req, message, request, revision.as_deref()).await,
        Route::Legacy { reason, requested } => match reason {
            "notification" => Resp::accepted(),
            "batch" => error_resp(
                400,
                -32600,
                "Bad Request: JSON-RPC batches are not supported by this endpoint",
                None,
                &Value::Null,
            ),
            "response" => error_resp(
                400,
                -32600,
                "Bad Request: JSON-RPC responses cannot be posted to this endpoint",
                None,
                &Value::Null,
            ),
            _ => {
                let id = echoable_id(&body);
                match requested {
                    None => error_resp(
                        400,
                        UNSUPPORTED_VERSION,
                        "Unsupported protocol version: the request did not name a protocol version",
                        Some(json!({"supported": [MODERN_VERSION]})),
                        &id,
                    ),
                    Some(v) => error_resp(
                        400,
                        UNSUPPORTED_VERSION,
                        &format!("Unsupported protocol version: {v}"),
                        Some(json!({"supported": [MODERN_VERSION], "requested": v})),
                        &id,
                    ),
                }
            }
        },
    }
}

/// Route a request to the era that served it in the TypeScript Worker: a
/// protocol-version header goes to the modern handler; otherwise a body that
/// parses and carries no `_meta` protocol-version claim is a 2025-era request.
fn is_legacy_era(req: &McpRequest<'_>) -> bool {
    if req
        .header("mcp-protocol-version")
        .is_some_and(|v| !v.is_empty())
    {
        return false;
    }
    match serde_json::from_str::<Value>(req.body) {
        Err(_) => false,
        Ok(body) => !body
            .get("params")
            .and_then(|p| p.get("_meta"))
            .and_then(|m| m.get(PV_KEY))
            .is_some_and(js_truthy),
    }
}

/// Handle a request to the MCP endpoint.
pub async fn handle_mcp<P: Platform>(ctx: &McpCtx<'_, P>, req: &McpRequest<'_>) -> Resp {
    if req.method != "POST" {
        return Resp::json(
            405,
            &json!({"error": "POST JSON-RPC 2.0 messages to this endpoint"}),
        )
        .with_header("allow", "POST,OPTIONS");
    }
    if is_legacy_era(req) {
        serve_legacy(ctx, req).await
    } else {
        serve_modern_entry(ctx, req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_type_ignores_parameters_and_case() {
        assert!(json_content_type(Some("application/json")));
        assert!(json_content_type(Some("Application/JSON; charset=utf-8")));
        assert!(!json_content_type(Some("text/plain")));
        assert!(!json_content_type(None));
    }

    #[test]
    fn request_shapes_are_strict_like_the_sdk() {
        let ok = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        assert!(is_request(&ok));
        assert!(!is_request(
            &json!({"jsonrpc": "2.0", "id": null, "method": "ping"})
        ));
        assert!(!is_request(
            &json!({"jsonrpc": "2.0", "id": 1.5, "method": "ping"})
        ));
        assert!(!is_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "extra": 1})
        ));
        assert!(!is_request(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ping", "params": []})
        ));
        assert!(is_notification(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        ));
    }

    #[test]
    fn names_decode_from_the_base64_sentinel() {
        assert_eq!(decode_name("search_docs").as_deref(), Some("search_docs"));
        assert_eq!(
            decode_name("=?base64?c2VhcmNoX2RvY3M=?=").as_deref(),
            Some("search_docs")
        );
        assert_eq!(decode_name("=?base64?!!!?="), None);
    }

    #[test]
    fn modern_versions_order_by_date() {
        assert!(is_modern("2026-07-28"));
        assert!(is_modern("2027-01-01"));
        assert!(!is_modern("2025-11-25"));
    }
}
