//! The seam between the platform-independent core and the Worker runtime.

use serde_json::Value;
use std::cell::RefCell;

/// An outbound HTTP request.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// Method, upper case.
    pub method: String,
    /// Absolute URL.
    pub url: String,
    /// Header name and value pairs.
    pub headers: Vec<(String, String)>,
    /// Optional body.
    pub body: Option<String>,
}

/// An outbound HTTP response.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Body text.
    pub body: String,
}

impl HttpResponse {
    /// Whether the status is 2xx.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Log severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Routine events.
    Info,
    /// Recoverable problems.
    Warn,
    /// Failures.
    Error,
}

impl Level {
    /// Lower-case name used in log lines.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// Runtime services the core needs. Errors are plain messages, as the
/// TypeScript Worker surfaced `err.message`.
// The core is generic over this trait and never boxes it, so futures need not be `Send` (Workers are single threaded).
#[allow(async_fn_in_trait)]
pub trait Platform {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> f64;
    /// Current time as an RFC 3339 string with milliseconds, like `Date#toISOString`.
    fn now_iso(&self) -> String;
    /// Eight lower-case hexadecimal characters of randomness.
    fn random_id8(&self) -> String;
    /// Emit one structured log line.
    fn log(&self, level: Level, event: &str, fields: Value);
    /// Run an AI Search `search` and return its chunks.
    async fn ai_search(&self, query: &str, max_results: u32) -> Result<Vec<Value>, String>;
    /// Run an AI Search `chatCompletions` and return the raw result.
    async fn ai_chat(&self, query: &str, max_results: u32) -> Result<Value, String>;
    /// Store a value in the feedback KV namespace.
    async fn kv_put(&self, key: &str, value: &str) -> Result<(), String>;
    /// Whether the feedback KV namespace is bound.
    fn has_kv(&self) -> bool;
    /// Perform an outbound HTTP request.
    async fn fetch(&self, req: HttpRequest) -> Result<HttpResponse, String>;
    /// Verify an RS256 signature with the public key in `jwk`.
    async fn verify_rs256(
        &self,
        jwk: &Value,
        signing_input: &[u8],
        signature: &[u8],
    ) -> Result<bool, String>;
}

/// Per-isolate caches: the internal-paths manifest and the issuer's JWKS.
#[derive(Default)]
pub struct Caches {
    /// Internal path prefixes and the time they were fetched.
    pub internal_paths: RefCell<Option<(Vec<String>, f64)>>,
    /// JWKS keys, issuer, time fetched.
    pub jwks: RefCell<Option<(String, Vec<Value>, f64)>>,
    /// When the JWKS was last refetched because a key id was unknown.
    pub jwks_refetch_at: RefCell<f64>,
}
