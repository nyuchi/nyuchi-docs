//! The five docs tools: names, input validation and execution.
//!
//! Validation messages reproduce the zod messages the MCP SDK returned in the
//! TypeScript Worker, so clients see the same text.

use crate::auth::{path_is_internal, Caller};
use crate::config::Config;
use crate::docs::{
    clip_page, html_to_text, is_internal_path, normalise_citations, resolve_docs_url, Citation,
    DOCS_ORIGIN,
};
use crate::jsutil::{js_trim, received_type, slice_utf16};
use crate::platform::{Caches, HttpRequest, Platform};
use serde_json::{json, Map, Value};
use url::Url;

const MAX_WRITE_CHARS: usize = 8_000;
const USER_AGENT: &str = "nyuchi-docs-mcp/1.0";
const KINDS: [&str; 5] = ["correction", "confusing", "missing", "praise", "other"];

/// The static tool list, in registration order (prefixed names, then aliases).
const TOOLS_JSON: &str = include_str!("../assets/tools.json");

/// Which of the five tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// `search_docs`
    Search,
    /// `ask_docs`
    Ask,
    /// `read_page`
    ReadPage,
    /// `submit_feedback`
    Feedback,
    /// `raise_issue`
    RaiseIssue,
}

impl Tool {
    const ALL: [Self; 5] = [
        Self::Search,
        Self::Ask,
        Self::ReadPage,
        Self::Feedback,
        Self::RaiseIssue,
    ];

    fn alias(self) -> &'static str {
        match self {
            Self::Search => "search_docs",
            Self::Ask => "ask_docs",
            Self::ReadPage => "read_page",
            Self::Feedback => "submit_feedback",
            Self::RaiseIssue => "raise_issue",
        }
    }

    fn prefixed(self) -> &'static str {
        match self {
            Self::Search => "nyuchi_docs_search",
            Self::Ask => "nyuchi_docs_ask",
            Self::ReadPage => "nyuchi_docs_read_page",
            Self::Feedback => "nyuchi_docs_submit_feedback",
            Self::RaiseIssue => "nyuchi_docs_raise_issue",
        }
    }

    /// Whether the tool changes state (served only when write tools are enabled).
    pub fn writes(self) -> bool {
        matches!(self, Self::Feedback | Self::RaiseIssue)
    }

    /// Resolve a registered name (prefixed or alias) to a tool and the name used.
    pub fn lookup(name: &str, write_tools: bool) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| (t.prefixed() == name || t.alias() == name) && (write_tools || !t.writes()))
    }
}

/// The `tools` array for `tools/list`.
pub fn tools_list(write_tools: bool) -> Vec<Value> {
    let all: Vec<Value> = serde_json::from_str(TOOLS_JSON).unwrap_or_default();
    all.into_iter()
        .filter(|t| {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("");
            Tool::lookup(name, write_tools).is_some()
        })
        .collect()
}

/// The text and error flag of a tool result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    /// Result text.
    pub text: String,
    /// Whether this is an error result.
    pub is_error: bool,
}

fn ok(text: String) -> ToolResult {
    ToolResult {
        text,
        is_error: false,
    }
}

fn err(text: impl Into<String>) -> ToolResult {
    ToolResult {
        text: text.into(),
        is_error: true,
    }
}

enum Kind {
    Str { max: usize },
    Enum,
    TopK,
}

struct Field {
    name: &'static str,
    kind: Kind,
    required: bool,
}

fn schema(tool: Tool) -> Vec<Field> {
    let f = |name, kind, required| Field {
        name,
        kind,
        required,
    };
    match tool {
        Tool::Search => vec![
            f("query", Kind::Str { max: 1000 }, true),
            f("top_k", Kind::TopK, false),
        ],
        Tool::Ask => vec![f("question", Kind::Str { max: 2000 }, true)],
        Tool::ReadPage => vec![f("path", Kind::Str { max: 2000 }, true)],
        Tool::Feedback => vec![
            f(
                "message",
                Kind::Str {
                    max: MAX_WRITE_CHARS,
                },
                true,
            ),
            f("page", Kind::Str { max: 2000 }, false),
            f("kind", Kind::Enum, false),
            f("contact", Kind::Str { max: 320 }, false),
        ],
        Tool::RaiseIssue => vec![
            f("title", Kind::Str { max: 256 }, true),
            f(
                "body",
                Kind::Str {
                    max: MAX_WRITE_CHARS,
                },
                true,
            ),
            f("page", Kind::Str { max: 2000 }, false),
        ],
    }
}

/// Validate tool arguments. On failure returns the issue text, `path: message`
/// joined with `, `, in schema order.
fn validate(tool: Tool, args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut issues = Vec::new();
    let mut out = Map::new();
    for field in schema(tool) {
        let value = args.get(field.name);
        let Some(v) = value else {
            if field.required {
                let want = if matches!(field.kind, Kind::TopK) {
                    "number"
                } else {
                    "string"
                };
                issues.push(format!(
                    "{}: Invalid input: expected {want}, received undefined",
                    field.name
                ));
            }
            continue;
        };
        match &field.kind {
            Kind::Str { max } => match v.as_str() {
                None => issues.push(format!(
                    "{}: Invalid input: expected string, received {}",
                    field.name,
                    received_type(Some(v))
                )),
                Some(s) if s.chars().count() > *max => issues.push(format!(
                    "{}: Too big: expected string to have <={max} characters",
                    field.name
                )),
                Some(_) => {
                    out.insert(field.name.to_owned(), v.clone());
                }
            },
            Kind::Enum => match v.as_str().filter(|s| KINDS.contains(s)) {
                Some(_) => {
                    out.insert(field.name.to_owned(), v.clone());
                }
                None => issues.push(format!(
                    "{}: Invalid option: expected one of {}",
                    field.name,
                    KINDS
                        .iter()
                        .map(|k| format!("\"{k}\""))
                        .collect::<Vec<_>>()
                        .join("|")
                )),
            },
            Kind::TopK => match v.as_f64() {
                None => issues.push(format!(
                    "{}: Invalid input: expected number, received {}",
                    field.name,
                    received_type(Some(v))
                )),
                Some(n) => {
                    // Clamped into 1 to 10, as the tool always did, rather than refused.
                    let clamped = n.floor().clamp(1.0, 10.0);
                    out.insert(field.name.to_owned(), json!(clamped));
                }
            },
        }
    }
    if issues.is_empty() {
        Ok(out)
    } else {
        Err(issues.join(", "))
    }
}

fn s<'a>(args: &'a Map<String, Value>, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).map_or("", js_trim)
}

fn format_hits(hits: &[Citation]) -> String {
    hits.iter()
        .map(|h| {
            let snippet = h
                .snippet
                .as_deref()
                .map(|x| format!("\n   {x}"))
                .unwrap_or_default();
            format!("{}. {}\n   {}{}", h.index, h.title, h.url, snippet)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Belt and braces: AI Search is built from the public site, so an internal page
/// should never appear; this drops any that does for callers who are not verified.
async fn filter_citations<P: Platform>(
    p: &P,
    caches: &Caches,
    citations: Vec<Citation>,
    caller: &Caller,
) -> Vec<Citation> {
    if caller.authorized() {
        return citations;
    }
    let paths = crate::auth::internal_paths(p, caches).await;
    if paths.is_empty() {
        return citations;
    }
    let Ok(base) = Url::parse(DOCS_ORIGIN) else {
        return citations;
    };
    citations
        .into_iter()
        .filter(|c| match base.join(&c.url) {
            Ok(u) => !is_internal_path(&paths, u.path()),
            Err(_) => true,
        })
        .collect()
}

struct Ctx<'a, P: Platform> {
    p: &'a P,
    caches: &'a Caches,
    cfg: &'a Config,
    caller: &'a Caller,
}

async fn search<P: Platform>(
    c: &Ctx<'_, P>,
    args: &Map<String, Value>,
) -> Result<ToolResult, String> {
    let query = s(args, "query");
    if query.is_empty() {
        return Ok(err("search_docs: query is required"));
    }
    let top_k = args.get("top_k").and_then(Value::as_f64).map_or_else(
        || f64::from(c.cfg.top_k).clamp(1.0, 10.0),
        |n| n.clamp(1.0, 10.0),
    );
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to 1..=10 above
    let top_k = top_k as u32;
    let chunks = c.p.ai_search(query, top_k).await?;
    let hits = filter_citations(c.p, c.caches, normalise_citations(&chunks), c.caller).await;
    if hits.is_empty() {
        return Ok(ok(format!("No documentation matches for \"{query}\".")));
    }
    Ok(ok(format_hits(&hits)))
}

async fn ask<P: Platform>(c: &Ctx<'_, P>, args: &Map<String, Value>) -> Result<ToolResult, String> {
    let question = s(args, "question");
    if question.is_empty() {
        return Ok(err("ask_docs: question is required"));
    }
    let (search_res, chat_res) = futures_util::future::join(
        c.p.ai_search(question, c.cfg.top_k),
        c.p.ai_chat(question, c.cfg.top_k),
    )
    .await;
    let chunks = search_res?;
    let chat = chat_res?;
    let answer = chat
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let sources = filter_citations(c.p, c.caches, normalise_citations(&chunks), c.caller)
        .await
        .iter()
        .map(|h| format!("[{}] {} \u{2014} {}", h.index, h.title, h.url))
        .collect::<Vec<_>>()
        .join("\n");
    if answer.is_empty() {
        return Ok(err(
            "The docs assistant returned no answer for that question.",
        ));
    }
    Ok(ok(if sources.is_empty() {
        answer
    } else {
        format!("{answer}\n\nSources:\n{sources}")
    }))
}

async fn read_page<P: Platform>(
    c: &Ctx<'_, P>,
    args: &Map<String, Value>,
) -> Result<ToolResult, String> {
    let raw = s(args, "path");
    if raw.is_empty() {
        return Ok(err("read_page: path is required"));
    }
    let Some(url) = resolve_docs_url(raw) else {
        return Ok(err(format!(
            "read_page: only {DOCS_ORIGIN} pages can be read"
        )));
    };
    let internal = path_is_internal(c.p, c.caches, url.path()).await;
    if internal && !c.caller.authorized() {
        return Ok(err(format!(
            "read_page: {} is internal-only. Provide a valid Authorization: Bearer <WorkOS token> to read it.",
            url.path()
        )));
    }
    let mut headers = vec![("user-agent".to_owned(), USER_AGENT.to_owned())];
    if internal && c.caller.authorized() {
        if let Some(key) = &c.cfg.internal_fetch_key {
            headers.push(("x-internal-fetch-key".to_owned(), key.clone()));
        }
    }
    let res =
        c.p.fetch(HttpRequest {
            method: "GET".to_owned(),
            url: url.to_string(),
            headers,
            body: None,
        })
        .await?;
    if !res.ok() {
        return Ok(err(format!(
            "read_page: {} responded {}",
            url.path(),
            res.status
        )));
    }
    let text = clip_page(&html_to_text(&res.body));
    Ok(ok(format!("# {}\n\n{}", url.path(), text)))
}

fn feedback_key(p: &impl Platform, prefix: &str) -> String {
    format!("{prefix}:{}:{}", p.now_iso(), p.random_id8())
}

async fn submit_feedback<P: Platform>(
    c: &Ctx<'_, P>,
    args: &Map<String, Value>,
) -> Result<ToolResult, String> {
    let message = slice_utf16(s(args, "message"), MAX_WRITE_CHARS);
    if message.is_empty() {
        return Ok(err("submit_feedback: message is required"));
    }
    if !c.p.has_kv() {
        return Ok(err("Feedback store is not configured on this deployment."));
    }
    let key = feedback_key(c.p, "feedback");
    let mut record = Map::new();
    record.insert("message".to_owned(), json!(message));
    let page = s(args, "page");
    if !page.is_empty() {
        record.insert("page".to_owned(), json!(page));
    }
    let kind = s(args, "kind");
    record.insert(
        "kind".to_owned(),
        json!(if kind.is_empty() { "other" } else { kind }),
    );
    let contact = s(args, "contact");
    if !contact.is_empty() {
        record.insert("contact".to_owned(), json!(contact));
    }
    record.insert("receivedAt".to_owned(), json!(c.p.now_iso()));
    record.insert("via".to_owned(), json!("mcp"));
    c.p.kv_put(&key, &Value::Object(record).to_string()).await?;
    Ok(ok(format!(
        "Feedback recorded for the docs team (ref {key}). Thank you."
    )))
}

async fn raise_issue<P: Platform>(
    c: &Ctx<'_, P>,
    args: &Map<String, Value>,
) -> Result<ToolResult, String> {
    let title = slice_utf16(s(args, "title"), 256);
    let body = slice_utf16(s(args, "body"), MAX_WRITE_CHARS);
    if title.is_empty() || body.is_empty() {
        return Ok(err("raise_issue: title and body are required"));
    }
    let page = s(args, "page");
    let page_line = if page.is_empty() {
        String::new()
    } else {
        format!("\n\n**Page:** {page}")
    };
    let full_body =
        format!("{body}{page_line}\n\n---\n_Raised via the docs.nyuchi.com/mcp endpoint._");

    if let Some(token) = &c.cfg.github_token {
        let res = c
            .p
            .fetch(HttpRequest {
                method: "POST".to_owned(),
                url: "https://api.github.com/repos/nyuchi/nyuchi-docs/issues".to_owned(),
                headers: vec![
                    ("authorization".to_owned(), format!("Bearer {token}")),
                    ("accept".to_owned(), "application/vnd.github+json".to_owned()),
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("user-agent".to_owned(), USER_AGENT.to_owned()),
                ],
                body: Some(
                    json!({"title": title, "body": full_body, "labels": ["docs-feedback", "via-mcp"]}).to_string(),
                ),
            })
            .await?;
        if res.ok() {
            let issue: Value = serde_json::from_str(&res.body).map_err(|e| e.to_string())?;
            let number = issue
                .get("number")
                .map_or_else(|| "undefined".to_owned(), crate::jsutil::js_string);
            let url = issue
                .get("html_url")
                .map_or_else(|| "undefined".to_owned(), crate::jsutil::js_string);
            return Ok(ok(format!("Issue #{number} created: {url}")));
        }
        // Fall through to the KV queue so the report is not lost.
    }

    if !c.p.has_kv() {
        return Ok(err("Issue queue is not configured on this deployment."));
    }
    let key = feedback_key(c.p, "issue");
    let record =
        json!({"title": title, "body": full_body, "receivedAt": c.p.now_iso(), "via": "mcp"});
    c.p.kv_put(&key, &record.to_string()).await?;
    Ok(ok(format!("Issue queued for the docs team (ref {key}).")))
}

/// Validate and run a tool. Returns the zod-style validation text as an error
/// result, and converts a runtime failure to `name: message`.
pub async fn call_tool<P: Platform>(
    p: &P,
    caches: &Caches,
    cfg: &Config,
    caller: &Caller,
    tool: Tool,
    registered_name: &str,
    arguments: &Map<String, Value>,
) -> ToolResult {
    let args = match validate(tool, arguments) {
        Ok(a) => a,
        Err(issues) => {
            return err(format!(
                "Input validation error: Invalid arguments for tool {registered_name}: {issues}"
            ));
        }
    };
    let c = Ctx {
        p,
        caches,
        cfg,
        caller,
    };
    let result = match tool {
        Tool::Search => search(&c, &args).await,
        Tool::Ask => ask(&c, &args).await,
        Tool::ReadPage => read_page(&c, &args).await,
        Tool::Feedback => submit_feedback(&c, &args).await,
        Tool::RaiseIssue => raise_issue(&c, &args).await,
    };
    result.unwrap_or_else(|msg| err(format!("{}: {msg}", tool.prefixed())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // tests assert with unwrap by design
mod tests {
    use super::*;

    fn obj(v: &Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn lookup_resolves_both_names_and_hides_writes_by_default() {
        assert_eq!(
            Tool::lookup("nyuchi_docs_search", false),
            Some(Tool::Search)
        );
        assert_eq!(Tool::lookup("search_docs", false), Some(Tool::Search));
        assert_eq!(Tool::lookup("submit_feedback", false), None);
        assert_eq!(Tool::lookup("submit_feedback", true), Some(Tool::Feedback));
        assert_eq!(Tool::lookup("nope", true), None);
    }

    #[test]
    fn tool_list_is_read_only_unless_writes_are_enabled() {
        let names = |w| -> Vec<String> {
            tools_list(w)
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            names(false),
            [
                "nyuchi_docs_search",
                "nyuchi_docs_ask",
                "nyuchi_docs_read_page",
                "search_docs",
                "ask_docs",
                "read_page"
            ]
        );
        assert_eq!(names(true).len(), 10);
        for t in tools_list(false) {
            assert_eq!(t["annotations"]["readOnlyHint"], json!(true));
        }
    }

    #[test]
    fn validation_messages_match_zod() {
        let e = validate(Tool::Search, &obj(&json!({"query": 5, "top_k": "x"}))).unwrap_err();
        assert_eq!(e, "query: Invalid input: expected string, received number, top_k: Invalid input: expected number, received string");
        let e = validate(Tool::Ask, &obj(&json!({"question": "q".repeat(2001)}))).unwrap_err();
        assert_eq!(
            e,
            "question: Too big: expected string to have <=2000 characters"
        );
        let e = validate(
            Tool::Feedback,
            &obj(&json!({"message": "m", "kind": "rant"})),
        )
        .unwrap_err();
        assert!(e.starts_with("kind: Invalid option: expected one of \"correction\"|"));
        assert_eq!(
            validate(Tool::Search, &obj(&json!({}))).unwrap_err(),
            "query: Invalid input: expected string, received undefined"
        );
    }

    #[test]
    fn length_limits_count_code_points_and_top_k_is_clamped() {
        assert!(validate(
            Tool::Search,
            &obj(&json!({"query": "\u{1F600}".repeat(501)}))
        )
        .is_ok());
        for (input, want) in [
            (json!(0), 1.0),
            (json!(2.7), 2.0),
            (json!(-5), 1.0),
            (json!(1e9), 10.0),
            (json!(7), 7.0),
        ] {
            let v = validate(Tool::Search, &obj(&json!({"query": "q", "top_k": input}))).unwrap();
            assert_eq!(v["top_k"].as_f64(), Some(want));
        }
    }

    #[test]
    fn unknown_arguments_are_dropped() {
        let v = validate(Tool::Search, &obj(&json!({"query": "q", "other": 1}))).unwrap();
        assert!(v.get("other").is_none());
    }
}
