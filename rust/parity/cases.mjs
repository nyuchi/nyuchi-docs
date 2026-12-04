// Generates cases.json: the request matrix replayed against the TypeScript
// Worker (recorded to golden.json) and the Rust Worker (compared to it).
import { writeFileSync } from "node:fs";

const J = { "content-type": "application/json" };
const ACC = { ...J, accept: "application/json, text/event-stream" };
const MODERN = (method) => ({
  ...ACC,
  "mcp-protocol-version": "2026-07-28",
  "mcp-method": method,
});
const META = {
  "io.modelcontextprotocol/protocolVersion": "2026-07-28",
  "io.modelcontextprotocol/clientCapabilities": {},
};
const rpc = (body, headers = J, extra = {}) => ({
  method: "POST",
  path: "/mcp",
  headers,
  body: typeof body === "string" ? body : JSON.stringify(body),
  ...extra,
});
const call = (name, args, id = 1, extra = {}) =>
  rpc({ jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } }, J, extra);
const cases = [];
const add = (name, request, scenario = "docs") => cases.push({ name, scenario, request });

// ---- legacy era: handshake
for (const v of ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05", "2019-01-01"]) {
  add(`initialize ${v}`, rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: v, capabilities: {}, clientInfo: { name: "t", version: "0" } } }));
}
add("initialize 2024-10-07", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2024-10-07", capabilities: {}, clientInfo: { name: "t", version: "0" } } }));
add("initialize 2025-03-27", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-03-27", capabilities: {}, clientInfo: { name: "t", version: "0" } } }));
add("initialize protocolVersion number", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: 5, capabilities: {}, clientInfo: { name: "t", version: "0" } } }));
add("initialize clientInfo fields", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: 1 } } }));
add("legacy id null", rpc({ jsonrpc: "2.0", id: null, method: "ping" }));
add("legacy extra field", rpc({ jsonrpc: "2.0", id: 1, method: "ping", foo: 1 }));
add("legacy notification with id", rpc({ jsonrpc: "2.0", id: 1, method: "notifications/initialized" }));
add("legacy params meta no claim", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list", params: { _meta: { progressToken: 1 } } }));
add("legacy meta not object", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list", params: { _meta: 5 } }));
add("legacy tools call name number", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: 5 } }));
add("legacy tools call arguments string", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "search_docs", arguments: "x" } }));
add("legacy tools call params string", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: "x" }));
add("initialize string id", rpc({ jsonrpc: "2.0", id: "abc", method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: "t", version: "0" } } }));
add("initialize missing params", rpc({ jsonrpc: "2.0", id: 1, method: "initialize" }));
add("initialize missing clientInfo", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {} } }));
add("notification initialized", rpc({ jsonrpc: "2.0", method: "notifications/initialized" }));
add("notification cancelled", rpc({ jsonrpc: "2.0", method: "notifications/cancelled", params: { requestId: 1 } }));
add("ping", rpc({ jsonrpc: "2.0", id: 9, method: "ping" }));
add("tools list", rpc({ jsonrpc: "2.0", id: 2, method: "tools/list" }));
add("tools list with params", rpc({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }));
add("resources list", rpc({ jsonrpc: "2.0", id: 6, method: "resources/list" }));
add("prompts list", rpc({ jsonrpc: "2.0", id: 6, method: "prompts/list" }));
add("unknown method", rpc({ jsonrpc: "2.0", id: 6, method: "nope/nothing" }));
add("logging setLevel", rpc({ jsonrpc: "2.0", id: 6, method: "logging/setLevel", params: { level: "info" } }));
add("completion", rpc({ jsonrpc: "2.0", id: 6, method: "completion/complete", params: {} }));

// ---- legacy era: transport edges
add("invalid json", rpc("{not json"));
add("empty body", rpc(""));
add("json null", rpc("null"));
add("json number", rpc("42"));
add("json string", rpc('"hi"'));
add("batch", rpc([{ jsonrpc: "2.0", id: 1, method: "ping" }, { jsonrpc: "2.0", id: 2, method: "tools/list" }]));
add("empty batch", rpc("[]"));
add("wrong jsonrpc version", rpc({ jsonrpc: "1.0", id: 1, method: "ping" }));
add("missing jsonrpc", rpc({ id: 1, method: "ping" }));
add("method not string", rpc({ jsonrpc: "2.0", id: 1, method: 5 }));
add("response message", rpc({ jsonrpc: "2.0", id: 1, result: {} }));
add("no content type", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, {}));
add("wrong content type", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { "content-type": "text/plain" }));
add("accept json only", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...J, accept: "application/json" }));
add("accept sse only", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...J, accept: "text/event-stream" }));
add("accept any", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...J, accept: "*/*" }));
add("protocol version header old", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...ACC, "mcp-protocol-version": "2025-06-18" }));
add("protocol version header bad", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...ACC, "mcp-protocol-version": "1999-01-01" }));
add("session id header", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list" }, { ...ACC, "mcp-session-id": "abc" }));
add("trailing slash", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, J, { path: "/mcp/" }));
add("oversize body", rpc(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "ping", params: { pad: "@@PAD300000@@" } })));
add("GET mcp", { method: "GET", path: "/mcp", headers: {} });
add("DELETE mcp", { method: "DELETE", path: "/mcp", headers: {} });
add("PUT mcp", { method: "PUT", path: "/mcp", headers: J, body: "{}" });
add("OPTIONS mcp", { method: "OPTIONS", path: "/mcp", headers: { origin: "https://docs.nyuchi.com" } });
add("OPTIONS other", { method: "OPTIONS", path: "/anything", headers: {} });
add("GET health", { method: "GET", path: "/health", headers: {} });
add("POST health", { method: "POST", path: "/health", headers: {}, body: "" });
add("GET root", { method: "GET", path: "/", headers: {} });
add("GET unknown", { method: "GET", path: "/nope", headers: { origin: "https://docs.nyuchi.com" } });

// ---- CORS
for (const [n, o] of [["allowed", "https://docs.nyuchi.com"], ["second", "https://docs.bundu.org"], ["vercel", "https://my-app-1.vercel.app"], ["localhost", "http://localhost:4321"], ["loopback", "http://127.0.0.1"], ["https localhost", "https://localhost:4321"], ["evil", "https://evil.example"], ["vercel sub", "https://a.b.vercel.app"]]) {
  add(`cors ${n}`, rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, { ...J, origin: o }));
}

// ---- tools: validation
const T = ["search_docs", "nyuchi_docs_search"];
add("call unknown tool", call("nope", {}));
add("call no params", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call" }));
add("call no name", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { arguments: {} } }));
add("call no arguments", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "search_docs" } }));
add("call arguments null", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "search_docs", arguments: null } }));
add("call arguments array", call("search_docs", []));
for (const name of T) {
  add(`${name} query missing`, call(name, {}));
  add(`${name} query empty`, call(name, { query: "" }));
  add(`${name} query blank`, call(name, { query: "   " }));
  add(`${name} query number`, call(name, { query: 5 }));
  add(`${name} query too long`, call(name, { query: "q".repeat(1001) }));
  add(`${name} query 1000`, call(name, { query: "q".repeat(1000) }));
  add(`${name} hits`, call(name, { query: "verification tiers" }));
  add(`${name} hits empty`, call(name, { query: "verification tiers" }), "empty");
}
for (const k of [0, 1, 3, 7, 10, 11, 100, 2.7, -5, "3", null, "x", 1e9]) {
  add(`search top_k ${JSON.stringify(k)}`, call("search_docs", { query: "kweli", top_k: k }));
}
add("search two bad fields", call("search_docs", { query: 5, top_k: "x" }));
add("search query bool", call("search_docs", { query: true }));
add("search query null", call("search_docs", { query: null }));
add("search query array", call("search_docs", { query: ["a"] }));
add("search query object", call("search_docs", { query: { a: 1 } }));
add("search query unicode", call("search_docs", { query: "caf\u00e9 \ud83d\ude00 " + "q".repeat(990) }));
add("search query unicode long", call("search_docs", { query: "\ud83d\ude00".repeat(501) }));
add("feedback three bad", call("submit_feedback", { message: 1, kind: "rant", contact: ["x"], page: 3 }), "write");
add("issue all bad", call("raise_issue", { title: 1, body: null, page: {} }), "write");
add("search extra args", call("search_docs", { query: "kweli", other: 1 }));
add("search internal hits anon", call("search_docs", { query: "internal" }), "docs-internal");
add("search internal hits authed", call("search_docs", { query: "internal" }, 1, { bearer: "valid" }), "docs-internal");
add("search internal paths unavailable", call("search_docs", { query: "internal" }), "docs-nopaths");
add("search throws", call("search_docs", { query: "x" }), "search-throws");
add("ask missing", call("ask_docs", {}));
add("ask too long", call("ask_docs", { question: "q".repeat(2001) }));
add("ask answer", call("nyuchi_docs_ask", { question: "How does verification work?" }));
add("ask alias", call("ask_docs", { question: "How does verification work?" }));
add("ask no answer", call("ask_docs", { question: "How?" }), "nochat");
add("ask internal anon", call("ask_docs", { question: "internal" }), "docs-internal");
add("ask internal authed", call("ask_docs", { question: "internal" }, 1, { bearer: "valid" }), "docs-internal");
add("ask throws", call("ask_docs", { question: "x" }), "search-throws");

// ---- read_page
for (const name of ["read_page", "nyuchi_docs_read_page"]) {
  add(`${name} missing`, call(name, {}));
  add(`${name} path`, call(name, { path: "/kweli/verification/" }));
  add(`${name} no leading slash`, call(name, { path: "kweli/verification/" }));
  add(`${name} full url`, call(name, { path: "https://docs.nyuchi.com/kweli/verification/" }));
}
add("read_page other origin", call("read_page", { path: "https://example.com/x" }));
add("read_page lookalike origin", call("read_page", { path: "https://docs.nyuchi.com.evil.test/x" }));
add("read_page http scheme", call("read_page", { path: "http://docs.nyuchi.com/x" }));
add("read_page protocol-relative", call("read_page", { path: "//evil.test/x" }));
add("read_page httpfoo", call("read_page", { path: "httpfoo" }));
add("read_page 404", call("read_page", { path: "/missing/" }));
add("read_page long", call("read_page", { path: "/long/" }));
add("read_page too long path", call("read_page", { path: "/" + "p".repeat(2001) }));
add("read_page internal anon", call("read_page", { path: "/internal/playbook/" }));
add("read_page internal anon no slash", call("read_page", { path: "/internal/playbook" }));
add("read_page internal authed", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }));
add("read_page internal authed with key", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }), "docs-key");
add("read_page internal expired token", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "expired" }));
add("read_page internal wrong issuer", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "wrong-issuer" }));
add("read_page internal bad signature", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "bad-signature" }));
add("read_page internal garbage token", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "garbage" }));
add("read_page internal unsigned alg none", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "alg-none" }));
add("read_page internal no issuer configured", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }), "no-issuer");
add("read_page internal issuer http", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }), "issuer-http");
add("read_page internal issuer with path", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }), "issuer-path");
add("read_page internal lowercase bearer", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid", scheme: "bearer" }));
add("read_page internal basic scheme", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid", scheme: "Basic" }));
add("read_page jwks down", call("read_page", { path: "/internal/playbook/" }, 1, { bearer: "valid" }), "jwks-down");
add("read_page fetch throws", call("read_page", { path: "/boom/" }));
add("public with valid token", call("search_docs", { query: "x" }, 1, { bearer: "valid" }));
add("public with bad token", call("search_docs", { query: "x" }, 1, { bearer: "garbage" }));
add("ping with bad token", rpc({ jsonrpc: "2.0", id: 1, method: "ping" }, J, { bearer: "garbage" }));

// ---- writes
add("feedback ok", call("submit_feedback", { message: "Missing wallet phase", kind: "missing", page: "/kweli/", contact: "a@b.c" }), "write");
add("feedback prefixed", call("nyuchi_docs_submit_feedback", { message: "Hi" }), "write");
add("feedback default kind", call("submit_feedback", { message: "Hi" }), "write");
add("feedback bad kind", call("submit_feedback", { message: "Hi", kind: "rant" }), "write");
add("feedback empty", call("submit_feedback", { message: "" }), "write");
add("feedback too long", call("submit_feedback", { message: "m".repeat(8001) }), "write");
add("feedback max", call("submit_feedback", { message: "m".repeat(8000) }), "write");
add("feedback contact too long", call("submit_feedback", { message: "x", contact: "c".repeat(321) }), "write");
add("feedback no store", call("submit_feedback", { message: "Hi" }), "no-store");
add("feedback store throws", call("submit_feedback", { message: "Hi" }), "store-throws");
add("feedback trims", call("submit_feedback", { message: "  padded  ", page: "  /p/  " }), "write");
add("issue queued", call("raise_issue", { title: "Broken", body: "404", page: "/p/" }), "write");
add("issue queued prefixed", call("nyuchi_docs_raise_issue", { title: "Broken", body: "404" }), "write");
add("issue missing body", call("raise_issue", { title: "Broken" }), "write");
add("issue empty title", call("raise_issue", { title: "", body: "x" }), "write");
add("issue title too long", call("raise_issue", { title: "t".repeat(257), body: "x" }), "write");
add("issue github ok", call("raise_issue", { title: "Broken", body: "404", page: "/p/" }), "github");
add("issue github fail falls back", call("raise_issue", { title: "Broken", body: "404" }), "github-fail");
add("issue github fail no store", call("raise_issue", { title: "Broken", body: "404" }), "github-fail-nostore");
add("issue github throws", call("raise_issue", { title: "Broken", body: "404" }), "github-throws");
add("issue no store", call("raise_issue", { title: "Broken", body: "404" }), "no-store");

// ---- modern era (2026-07-28)
const mod = (method, params, id = 1, headers) =>
  rpc({ jsonrpc: "2.0", id, method, params: { _meta: META, ...params } }, headers ?? { ...MODERN(method), ...(method === "tools/call" ? { "mcp-name": params.name } : {}) });
add("modern discover", mod("server/discover", {}));
add("modern discover no method header", mod("server/discover", {}, 1, { ...ACC, "mcp-protocol-version": "2026-07-28" }));
add("modern discover no accept", mod("server/discover", {}, 1, { ...J, "mcp-protocol-version": "2026-07-28", "mcp-method": "server/discover" }));
add("modern tools list", mod("tools/list", {}));
add("modern ping", mod("ping", {}));
add("modern call search", mod("tools/call", { name: "search_docs", arguments: { query: "verification tiers" } }));
add("modern call search prefixed", mod("tools/call", { name: "nyuchi_docs_search", arguments: { query: "verification tiers" } }));
add("modern call invalid", mod("tools/call", { name: "search_docs", arguments: {} }));
add("modern call name mismatch", mod("tools/call", { name: "search_docs", arguments: { query: "x" } }, 1, { ...MODERN("tools/call"), "mcp-name": "ask_docs" }));
add("modern call feedback", mod("tools/call", { name: "submit_feedback", arguments: { message: "hi" } }), "write");
add("modern call ask", mod("tools/call", { name: "ask_docs", arguments: { question: "q" } }));
add("modern call read_page", mod("tools/call", { name: "read_page", arguments: { path: "/kweli/verification/" } }));
add("modern call authed internal", rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { _meta: META, name: "read_page", arguments: { path: "/internal/playbook/" } } }, { ...MODERN("tools/call"), "mcp-name": "read_page" }, { bearer: "valid" }));
add("modern call unknown tool", mod("tools/call", { name: "nope", arguments: {} }));
add("modern call read_page internal anon", mod("tools/call", { name: "read_page", arguments: { path: "/internal/x/" } }));
add("modern unknown method", mod("nope/nothing", {}));
add("modern method header mismatch", mod("tools/list", {}, 1, MODERN("ping")));
add("modern meta only no header", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list", params: { _meta: META } }, ACC));
add("modern header only no meta", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list" }, MODERN("tools/list")));
add("modern bad protocol version", mod("tools/list", {}, 1, { ...MODERN("tools/list"), "mcp-protocol-version": "2026-01-01" }));
add("modern notification", rpc({ jsonrpc: "2.0", method: "notifications/initialized", params: { _meta: META } }, MODERN("notifications/initialized")));
add("modern initialize", mod("initialize", { protocolVersion: "2026-07-28", capabilities: {}, clientInfo: { name: "t", version: "0" } }));
add("modern resources list", mod("resources/list", {}));
add("modern invalid json", rpc("{nope", MODERN("tools/list")));
const mrpc = (meta, method = "tools/list", extra = {}, headers) => rpc({ jsonrpc: "2.0", id: 1, method, params: { _meta: meta, ...extra } }, headers ?? MODERN(method));
add("modern no client capabilities", mrpc({ "io.modelcontextprotocol/protocolVersion": "2026-07-28" }));
add("modern client capabilities string", mrpc({ "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": "x" }));
add("modern protocol version number", mrpc({ "io.modelcontextprotocol/protocolVersion": 5, "io.modelcontextprotocol/clientCapabilities": {} }));
add("modern future version", mrpc({ "io.modelcontextprotocol/protocolVersion": "2027-01-01", "io.modelcontextprotocol/clientCapabilities": {} }, "tools/list", {}, { ...MODERN("tools/list"), "mcp-protocol-version": "2027-01-01" }));
add("modern meta not object", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list", params: { _meta: "x" } }, MODERN("tools/list")));
add("modern call no arguments", mod("tools/call", { name: "search_docs" }));
add("modern call no name", mrpc(META, "tools/call", {}, MODERN("tools/call")));
add("modern call name number", mrpc(META, "tools/call", { name: 5 }, MODERN("tools/call")));
add("modern call base64 name", mod("tools/call", { name: "search_docs", arguments: { query: "x" } }, 1, { ...MODERN("tools/call"), "mcp-name": "=?base64?" + Buffer.from("search_docs").toString("base64") + "?=" }));
add("modern call bad base64 name", mod("tools/call", { name: "search_docs", arguments: { query: "x" } }, 1, { ...MODERN("tools/call"), "mcp-name": "=?base64?!!!?=" }));
add("modern id null", rpc({ jsonrpc: "2.0", id: null, method: "tools/list", params: { _meta: META } }, MODERN("tools/list")));
add("modern string id", rpc({ jsonrpc: "2.0", id: "r-1", method: "tools/list", params: { _meta: META } }, MODERN("tools/list")));
add("legacy initialize with modern header", rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: "t", version: "0" } } }, { ...ACC, "mcp-protocol-version": "2026-07-28" }));
add("legacy notification with modern header", rpc({ jsonrpc: "2.0", method: "notifications/initialized" }, { ...ACC, "mcp-protocol-version": "2026-07-28", "mcp-method": "notifications/initialized" }));
add("legacy response posted with modern header", rpc({ jsonrpc: "2.0", id: 1, result: {} }, { ...ACC, "mcp-protocol-version": "2026-07-28" }));
add("array of notification", rpc([{ jsonrpc: "2.0", method: "notifications/initialized" }]));
add("batch with initialize", rpc([{ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {}, clientInfo: { name: "t", version: "0" } } }, { jsonrpc: "2.0", id: 2, method: "ping" }]));
add("batch invalid element", rpc([{ jsonrpc: "2.0", id: 1, method: "ping" }, 5]));
add("request id object", rpc({ jsonrpc: "2.0", id: {}, method: "ping" }));
add("request id float", rpc({ jsonrpc: "2.0", id: 1.5, method: "ping" }));
add("error response posted", rpc({ jsonrpc: "2.0", id: 1, error: { code: 1, message: "x" } }));
add("params array", rpc({ jsonrpc: "2.0", id: 1, method: "tools/list", params: [] }));
add("modern batch", rpc([{ jsonrpc: "2.0", id: 1, method: "ping", params: { _meta: META } }], MODERN("ping")));
add("modern GET", { method: "GET", path: "/mcp", headers: MODERN("tools/list") });

writeFileSync(new URL("./cases.json", import.meta.url), JSON.stringify(cases, null, 1) + "\n");
console.log(cases.length, "cases");
