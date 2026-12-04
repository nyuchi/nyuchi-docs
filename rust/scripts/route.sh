#!/usr/bin/env bash
# Point the docs MCP route at the Rust Worker, or back at the TypeScript Worker.
#
#   CLOUDFLARE_API_TOKEN=... scripts/route.sh flip       # docs.nyuchi.com/mcp* -> nyuchi-docs-mcp-rs
#   CLOUDFLARE_API_TOKEN=... scripts/route.sh rollback   # docs.nyuchi.com/mcp* -> nyuchi-docs-mcp
#
# One API call each, effective immediately, no DNS change. The token needs
# Workers Routes: Edit on the nyuchi.com zone. Nothing is deleted either way.
set -euo pipefail

ZONE_ID="049bd85976a3767c9bfa4aaee38fc937" # nyuchi.com
ROUTE_ID="3a45631f257d4cb8bd66f53b62e1d959" # docs.nyuchi.com/mcp*
PATTERN="docs.nyuchi.com/mcp*"

case "${1:-}" in
  flip) SCRIPT="nyuchi-docs-mcp-rs" ;;
  rollback) SCRIPT="nyuchi-docs-mcp" ;;
  *) echo "usage: $0 flip|rollback" >&2; exit 2 ;;
esac
: "${CLOUDFLARE_API_TOKEN:?set CLOUDFLARE_API_TOKEN}"

curl --fail-with-body -sS -X PUT \
  "https://api.cloudflare.com/client/v4/zones/${ZONE_ID}/workers/routes/${ROUTE_ID}" \
  -H "Authorization: Bearer ${CLOUDFLARE_API_TOKEN}" \
  -H "Content-Type: application/json" \
  --data "{\"pattern\":\"${PATTERN}\",\"script\":\"${SCRIPT}\"}"
echo
echo "route ${PATTERN} -> ${SCRIPT}"
