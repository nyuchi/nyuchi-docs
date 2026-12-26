#!/usr/bin/env bash
# Build the Rust docs MCP Worker, ship it, then ask it a real question.
#
#   scripts/deploy.sh live      # deploy to docs.nyuchi.com/mcp (Workers Builds, main)
#   scripts/deploy.sh preview   # upload a version off the live server (other branches)
#
# Cloudflare Workers Builds runs this for `nyuchi-docs-mcp-rs`, with the root
# directory `rust/crates/mcp-worker` and the watch path `rust/*`. It needs the
# build's own CLOUDFLARE_API_TOKEN and nothing else.
set -euo pipefail

MODE="${1:-}"
WRANGLER="wrangler@4.173.1"
cd "$(dirname "$0")/../crates/mcp-worker"

case "$MODE" in
  live | preview) ;;
  *) echo "usage: $0 live|preview" >&2; exit 2 ;;
esac

# The build image has no Rust toolchain.
export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi
rustup toolchain install stable --profile minimal --target wasm32-unknown-unknown
command -v worker-build >/dev/null || cargo install --locked worker-build --version 0.9.0

# /health answers with this, so the live server names the commit it runs.
crate="$(sed -n 's/^version = "\(.*\)"$/\1/p' ../../Cargo.toml | head -n 1)"
# Not WORKERS_CI_COMMIT_SHA: a build started by hand puts a branch name in it.
commit="$(git rev-parse HEAD)"
export NYUCHI_BUILD_VERSION="${crate}+${commit:0:7}"

log="$(mktemp)"
if [ "$MODE" = live ]; then
  npx --yes "$WRANGLER" deploy 2>&1 | tee "$log"
  health="https://nyuchi-docs-mcp-rs.nyuchi.workers.dev/health"
  mcp="https://docs.nyuchi.com/mcp"
else
  npx --yes "$WRANGLER" versions upload 2>&1 | tee "$log"
  base="$(grep -oE 'https://[a-z0-9-]+\.nyuchi\.workers\.dev' "$log" | head -n 1 || true)"
  [ -n "$base" ] || { echo "no preview address in Wrangler's output" >&2; exit 1; }
  health="$base/health"
  mcp="$base/mcp"
fi

# The new version can take a few seconds to reach every location.
for attempt in $(seq 1 12); do
  running="$(curl -fsS -m 20 "$health" || true)"
  if [[ "$running" == *"\"version\":\"${NYUCHI_BUILD_VERSION}\""* ]]; then break; fi
  [ "$attempt" -lt 12 ] || { echo "$health does not run $NYUCHI_BUILD_VERSION: $running" >&2; exit 1; }
  sleep 5
done
echo "running: $running"

answer="$(curl -fsS -m 60 "$mcp" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nyuchi_docs_search","arguments":{"query":"Which release puts a site live, a patch, a minor or a major?"}}}')"
echo "asked $mcp, which answered:"
echo "$answer" | head -c 4000
echo
if [[ "$answer" != *"https://docs.nyuchi.com/"* ]]; then
  echo "the docs MCP server found no page for a question the docs answer" >&2
  exit 1
fi
