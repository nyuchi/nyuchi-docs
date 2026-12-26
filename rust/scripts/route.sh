#!/usr/bin/env bash
# Point the docs MCP route at the Rust Worker, or back at the TypeScript Worker.
#
#   CLOUDFLARE_API_TOKEN=... scripts/route.sh flip       # docs.nyuchi.com/mcp* -> nyuchi-docs-mcp-rs
#   CLOUDFLARE_API_TOKEN=... scripts/route.sh rollback   # docs.nyuchi.com/mcp* -> nyuchi-docs-mcp
#
# Finds the route by its pattern, because its id changes when it is recreated,
# then changes it in one call: effective immediately, no DNS change. The token needs
# Workers Routes: Edit on the nyuchi.com zone. Nothing is deleted either way.
set -euo pipefail

ZONE_ID="049bd85976a3767c9bfa4aaee38fc937" # nyuchi.com
PATTERN="docs.nyuchi.com/mcp*"

case "${1:-}" in
  flip) SCRIPT="nyuchi-docs-mcp-rs" ;;
  rollback) SCRIPT="nyuchi-docs-mcp" ;;
  *) echo "usage: $0 flip|rollback" >&2; exit 2 ;;
esac
: "${CLOUDFLARE_API_TOKEN:?set CLOUDFLARE_API_TOKEN}"

routes="$(curl --fail-with-body -sS \
  "https://api.cloudflare.com/client/v4/zones/${ZONE_ID}/workers/routes" \
  -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN}")"
ROUTE_ID="$(jq -r --arg p "$PATTERN" '.result[] | select(.pattern == $p) | .id' <<<"$routes")"
: "${ROUTE_ID:?no route has the pattern $PATTERN}"

curl --fail-with-body -sS -X PUT \
  "https://api.cloudflare.com/client/v4/zones/${ZONE_ID}/workers/routes/${ROUTE_ID}" \
  -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN}" \
  -H "Content-Type: application/json" \
  --data "{\"pattern\":\"${PATTERN}\",\"script\":\"${SCRIPT}\"}"
echo
echo "route ${PATTERN} -> ${SCRIPT}"
