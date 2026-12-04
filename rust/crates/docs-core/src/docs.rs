//! Documentation helpers: AI Search citations, frontmatter, HTML to text and
//! the docs-origin URL rules. Behaviour matches the TypeScript Worker.

use crate::jsutil::{js_string, js_trim, slice_utf16, utf16_len};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;
use url::Url;

/// The one origin `read_page` may fetch from.
pub const DOCS_ORIGIN: &str = "https://docs.nyuchi.com";
/// Longest page text returned by `read_page`, in UTF-16 units.
pub const MAX_PAGE_CHARS: usize = 24_000;

/// A normalised AI Search hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    /// 1-based position.
    pub index: usize,
    /// Page URL.
    pub url: String,
    /// Page title.
    pub title: String,
    /// Snippet of the page body, at most 240 UTF-16 units.
    pub snippet: Option<String>,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    #[allow(clippy::unwrap_used)] // every pattern is a literal that is known to compile
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

/// Frontmatter key/value pairs (lower-cased keys) and the body after the block.
pub fn split_frontmatter(text: &str) -> (Vec<(String, String)>, String) {
    let Some(rest) = text.strip_prefix("---\n") else {
        return (Vec::new(), text.to_owned());
    };
    // `^---\n([\s\S]*?)\n---\n?([\s\S]*)$`: the first "\n---" ends the block.
    let Some(end) = rest.find("\n---") else {
        return (Vec::new(), text.to_owned());
    };
    let block = &rest[..end];
    let after = &rest[end + 4..];
    let body = after.strip_prefix('\n').unwrap_or(after);
    let mut meta: Vec<(String, String)> = Vec::new();
    for line in block.split('\n') {
        let key_len = line
            .find(|c: char| !(c.is_ascii_alphabetic() || c == '_' || c == '-'))
            .unwrap_or(line.len());
        if key_len == 0 {
            continue;
        }
        let Some(after_colon) = line[key_len..].strip_prefix(':') else {
            continue;
        };
        if after_colon.contains(['\r', '\u{2028}', '\u{2029}']) {
            continue; // `.` does not cross these line terminators in JavaScript
        }
        let key = line[..key_len].to_lowercase();
        let value = js_trim(after_colon).to_owned();
        match meta.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => meta.push((key, value)),
        }
    }
    (meta, js_trim(body).to_owned())
}

fn attr<'a>(attrs: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    attrs.and_then(|a| a.get(key)).filter(|v| !v.is_null())
}

/// Turn AI Search chunks into citations.
pub fn normalise_citations(chunks: &[Value]) -> Vec<Citation> {
    chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let item = c.get("item");
            let key = item.and_then(|i| i.get("key")).filter(|v| !v.is_null());
            let attrs = item
                .and_then(|i| i.get("attributes"))
                .filter(|v| v.is_object());
            let text = c.get("text").and_then(Value::as_str).unwrap_or("");
            let (meta, body) = split_frontmatter(text);
            let meta_title = meta.iter().find(|(k, _)| k == "title").map(|(_, v)| v);
            let url = attr(attrs, "url")
                .or_else(|| attr(attrs, "source_url"))
                .or(key)
                .map(js_string)
                .unwrap_or_default();
            let title = attr(attrs, "title")
                .or_else(|| attr(attrs, "page_title"))
                .map(js_string)
                .or_else(|| meta_title.cloned())
                .or_else(|| key.map(js_string))
                .unwrap_or_default();
            let snippet = if body.is_empty() {
                None
            } else {
                Some(slice_utf16(&body, 240).to_owned())
            };
            Citation {
                index: i + 1,
                url,
                title,
                snippet,
            }
        })
        .collect()
}

/// Crude, dependency-free HTML to text: keep `<main>`, drop script, style, svg
/// and nav, unwrap tags, decode five entities, collapse whitespace.
pub fn html_to_text(html: &str) -> String {
    static MAIN: OnceLock<Regex> = OnceLock::new();
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static STYLE: OnceLock<Regex> = OnceLock::new();
    static SVG: OnceLock<Regex> = OnceLock::new();
    static NAV: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static NL_WS: OnceLock<Regex> = OnceLock::new();
    static NL3: OnceLock<Regex> = OnceLock::new();

    let main = re(&MAIN, r"(?is)<main[\s>].*?</main>")
        .find(html)
        .map_or(html, |m| m.as_str());
    let s = re(&SCRIPT, r"(?is)<script.*?</script>").replace_all(main, " ");
    let s = re(&STYLE, r"(?is)<style.*?</style>").replace_all(&s, " ");
    let s = re(&SVG, r"(?is)<svg.*?</svg>").replace_all(&s, " ");
    let s = re(&NAV, r"(?is)<nav.*?</nav>").replace_all(&s, " ");
    let s = re(&BLOCK, r"(?i)<(h[1-6]|p|li|tr|pre|br)[^>]*>").replace_all(&s, "\n");
    let s = re(&TAG, r"<[^>]+>").replace_all(&s, " ");
    let s = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let s = re(&SPACES, r"[ \t]+").replace_all(&s, " ");
    let s = re(&NL_WS, r"\n\s+").replace_all(&s, "\n");
    let s = re(&NL3, r"\n{3,}").replace_all(&s, "\n\n");
    js_trim(&s).to_owned()
}

/// Clip page text to [`MAX_PAGE_CHARS`] UTF-16 units, marking the cut.
pub fn clip_page(text: &str) -> String {
    if utf16_len(text) > MAX_PAGE_CHARS {
        format!("{}\n\n[truncated]", slice_utf16(text, MAX_PAGE_CHARS))
    } else {
        text.to_owned()
    }
}

/// Resolve a path or URL against the docs origin; `None` if it leaves the origin.
pub fn resolve_docs_url(path_or_url: &str) -> Option<Url> {
    let base = Url::parse(DOCS_ORIGIN).ok()?;
    let url = if path_or_url.starts_with("http") {
        Url::parse(path_or_url).ok()?
    } else if path_or_url.starts_with('/') {
        base.join(path_or_url).ok()?
    } else {
        base.join(&format!("/{path_or_url}")).ok()?
    };
    (url.origin().ascii_serialization() == DOCS_ORIGIN).then_some(url)
}

/// Whether `pathname` falls under any internal-only prefix.
pub fn is_internal_path(paths: &[String], pathname: &str) -> bool {
    let normalised = if pathname.ends_with('/') {
        pathname.to_owned()
    } else {
        format!("{pathname}/")
    };
    paths
        .iter()
        .any(|p| normalised == *p || normalised.starts_with(p.as_str()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // tests assert with unwrap by design
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frontmatter_is_split_and_trimmed() {
        let (meta, body) = split_frontmatter("---\nTitle: Hello \nowner:kweli\n---\n\nBody text\n");
        assert_eq!(
            meta,
            [
                ("title".to_owned(), "Hello".to_owned()),
                ("owner".to_owned(), "kweli".to_owned())
            ]
        );
        assert_eq!(body, "Body text");
        let (meta, body) = split_frontmatter("no frontmatter");
        assert_eq!(meta.len(), 0);
        assert_eq!(body, "no frontmatter");
        let (meta, _) = split_frontmatter("---\nunterminated: yes\n");
        assert_eq!(meta.len(), 0);
    }

    #[test]
    fn citations_prefer_attributes_then_frontmatter_then_key() {
        let chunks = vec![
            json!({"text": "---\ntitle: FM\n---\nbody", "item": {"key": "k", "attributes": {"source_url": "https://x/y", "page_title": "PT"}}}),
            json!({"text": "---\ntitle: FM\n---\n", "item": {"key": "k"}}),
            json!({"id": "bare"}),
        ];
        let c = normalise_citations(&chunks);
        assert_eq!(
            (
                c[0].url.as_str(),
                c[0].title.as_str(),
                c[0].snippet.as_deref()
            ),
            ("https://x/y", "PT", Some("body"))
        );
        assert_eq!(
            (
                c[1].url.as_str(),
                c[1].title.as_str(),
                c[1].snippet.as_deref()
            ),
            ("k", "FM", None)
        );
        assert_eq!((c[2].url.as_str(), c[2].title.as_str()), ("", ""));
    }

    #[test]
    fn html_becomes_text() {
        let t = html_to_text("<nav>x</nav><main><h1>T</h1><p>a &amp; b</p><script>no()</script></main><footer>f</footer>");
        assert_eq!(t, "T \na & b");
        assert_eq!(html_to_text("plain <b>text</b>"), "plain text");
    }

    #[test]
    fn page_text_is_clipped_with_a_marker() {
        assert_eq!(clip_page("short"), "short");
        let long = "a".repeat(MAX_PAGE_CHARS + 5);
        assert!(clip_page(&long).ends_with("\n\n[truncated]"));
    }

    #[test]
    fn urls_stay_on_the_docs_origin() {
        assert_eq!(
            resolve_docs_url("kweli/a/").unwrap().as_str(),
            "https://docs.nyuchi.com/kweli/a/"
        );
        assert!(resolve_docs_url("https://docs.nyuchi.com/x").is_some());
        for bad in [
            "https://example.com/x",
            "https://docs.nyuchi.com.evil.test/x",
            "http://docs.nyuchi.com/x",
            "//evil.test/x",
            "httpfoo",
        ] {
            assert!(resolve_docs_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn internal_prefixes_match_with_or_without_trailing_slash() {
        let paths = vec!["/internal/".to_owned()];
        assert!(is_internal_path(&paths, "/internal"));
        assert!(is_internal_path(&paths, "/internal/x/y"));
        assert!(!is_internal_path(&paths, "/internals/"));
    }
}
