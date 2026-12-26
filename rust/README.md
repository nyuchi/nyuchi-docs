# Rust port of the docs Workers

Rust (workers-rs) port of `nyuchi-docs-mcp-worker`, the MCP server at `docs.nyuchi.com/mcp`.
It has served that address since 2026-12-04. The TypeScript Worker stays deployed as the fallback.

| Path                | What                                                                                                                                                                              |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/docs-core`  | Platform-independent core: MCP protocol (2025 handshake and 2026-07-28 envelope), tools, JWT verification, config, CORS, routing. Tested natively.                                |
| `crates/webcrypto`  | RS256 verification through the runtime's WebCrypto, tested in Node against jose-signed tokens.                                                                                    |
| `crates/mcp-worker` | workers-rs adapter: AI Search, KV, fetch, WebCrypto RS256, logging. Worker name `nyuchi-docs-mcp-rs`.                                                                             |
| `parity/`           | The parity contract: `cases.json` (229 requests), `scenarios.json` (mocked environments), `golden.json` (what the TypeScript Worker answered), the recorder, and `live-diff.mjs`. |
| `scripts/deploy.sh` | Build, deploy and question the Worker (see below).                                                                                                                                |
| `scripts/route.sh`  | One-command route flip and rollback.                                                                                                                                              |

## Checks

```sh
cargo fmt --all --check
cargo clippy -p docs-core --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -p nyuchi-docs-mcp-worker -- -D warnings
cargo test -p docs-core                                  # includes the parity replay
cargo test --target wasm32-unknown-unknown -p docs-webcrypto   # WebCrypto RS256 path, run in Node (needs wasm-bindgen-test-runner)
cargo deny check && cargo audit
```

## Parity

`tests/parity.rs` replays every case against the Rust core with the same mocked
AI Search, KV, fetch and JWKS, and requires the same status, headers, JSON body
and side effects as the recorded TypeScript output. Seven cases differ on purpose
and are asserted as such: a bearer token that is presented and fails verification
now gets a 401 with `WWW-Authenticate` (RFC 6750 / MCP authorization) instead of
silently falling back to anonymous access.

Re-record after changing `cases.mjs`:

```sh
ln -sfn ../../nyuchi-docs-mcp-worker/node_modules parity/node_modules   # once; git-ignored
node parity/cases.mjs
cd ../nyuchi-docs-mcp-worker && pnpm exec vitest run --config ../rust/parity/vitest.config.ts
```

Compare two live endpoints (read-only cases only):

```sh
node parity/live-diff.mjs https://docs.nyuchi.com https://nyuchi-docs-mcp-rs.nyuchi.workers.dev
```

## Configuration

Required, checked once at startup (a failure answers 503 on every route except `/health`
and logs which names are wrong, never the values): `TOP_K`, `ALLOWED_ORIGINS`, the
`NYUCHI_DOCS` AI Search binding. Optional: `WORKOS_ISSUER`, `MCP_AUDIENCE`, `MCP_RESOURCE`,
`INTERNAL_FETCH_KEY`, `GITHUB_TOKEN`, `ENABLE_WRITE_TOOLS` (default `false`; the two write
tools are absent unless `true`, which also needs the `FEEDBACK` KV binding).

## Endpoints

`/mcp` (POST), `/health` (liveness), `/ready` (config and bindings), protected-resource
metadata at `/.well-known/oauth-protected-resource`, `/.well-known/oauth-protected-resource/mcp`
and `/mcp/.well-known/oauth-protected-resource` (404 until `WORKOS_ISSUER` is set).

## Deploy and rollback

A merge to `main` that changes `rust/` is deployed by Cloudflare Workers Builds, which runs
`scripts/deploy.sh live`. Other branches run `scripts/deploy.sh preview`, which uploads a version
without touching the live server. Both then check `/health` for the commit that was built and ask the
server a question, so a server that doesn't answer fails the build.

Move the route to the fallback and back with `scripts/route.sh rollback` and `scripts/route.sh flip`.
