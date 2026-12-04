// Sends the live-safe subset of cases.json to two MCP endpoints and diffs the
// responses: the TypeScript Worker (reference) against the Rust Worker.
//
//   node live-diff.mjs <reference-base-url> <candidate-base-url>
//
// Live-safe means: the default scenario, no bearer token (none can be minted
// against the real issuer), no write tool (that would write to the production KV
// namespace or GitHub) and no `ask` (an LLM answer is not deterministic). The
// read tools hit the same AI Search index and the same site, so search and
// read_page responses are comparable byte for byte.
import { readFileSync } from "node:fs";

const [refBase, candBase] = process.argv.slice(2);
if (!refBase || !candBase) {
  console.error("usage: node live-diff.mjs <reference-base-url> <candidate-base-url>");
  process.exit(2);
}
const cases = JSON.parse(readFileSync(new URL("cases.json", import.meta.url), "utf8"));
const WRITES = /submit_feedback|raise_issue/;
const ASK = /ask_docs|nyuchi_docs_ask/;
const KEEP = /^(content-type|allow|access-control-.*)$/i; // `vary` is left out: the edge appends accept-encoding to it

const live = cases.filter(
  (c) =>
    c.scenario === "docs" && !c.request.bearer && !WRITES.test(c.request.body ?? "") && !ASK.test(c.request.body ?? ""),
);

async function send(base, c) {
  const body = (c.request.body ?? "").replace("@@PAD300000@@", "x".repeat(300000));
  const hasBody = !["GET", "HEAD"].includes(c.request.method) && c.request.body !== undefined;
  const res = await fetch(base + c.request.path, {
    method: c.request.method,
    headers: c.request.headers,
    body: hasBody ? body : undefined,
  });
  const text = await res.text();
  const headers = {};
  res.headers.forEach((v, k) => {
    if (KEEP.test(k)) headers[k] = v;
  });
  let json;
  try {
    json = JSON.parse(text);
  } catch {
    /* plain text */
  }
  return { status: res.status, headers, json, text: json === undefined ? text : undefined };
}

const strip = (r, name) => {
  const o = structuredClone(r);
  if (name === "GET health" && o.json) {
    delete o.json.ts;
    delete o.json.version;
  }
  return o;
};

let bad = 0;
for (const c of live) {
  const [a, b] = await Promise.all([send(refBase, c), send(candBase, c)]);
  const sa = JSON.stringify(strip(a, c.name));
  const sb = JSON.stringify(strip(b, c.name));
  if (sa !== sb) {
    bad++;
    console.log(`DIFF ${c.name}\n  ref  ${sa.slice(0, 400)}\n  cand ${sb.slice(0, 400)}`);
  }
}
console.log(`${live.length} live-safe cases compared, ${bad} differ`);
process.exit(bad ? 1 : 0);
