/**
 * Worker configuration for @cloudflare/vite-plugin 2 and the `cf` CLI.
 *
 * Plugin 2 no longer reads wrangler.toml; this file replaces it.
 *
 * This Worker is the fallback for `nyuchi-docs-mcp-rs` (rust/), which has served
 * docs.nyuchi.com/mcp* since 2026-12-04. No route is declared here on purpose:
 * two Workers can't hold one route, so declaring it fails every deploy. To send
 * the route back here, run `rust/scripts/route.sh rollback`.
 *
 * Secrets are not declared here on purpose: WORKOS_ISSUER (required),
 * INTERNAL_FETCH_KEY and GITHUB_TOKEN stay as Worker secrets set with
 * `cf workers secrets` / the dashboard, and `cf deploy` keeps secrets that are
 * not declared in this file. WORKOS_ISSUER must be set per environment; until
 * it is, no bearer token verifies and internal content stays hidden (fail
 * closed) while public docs still answer.
 */
import { bindings, defineConfig } from "cf/config";

export default defineConfig({
  accountId: "125a2dfbc21f76a25c980609609e8218",
  worker: {
    name: "nyuchi-docs-mcp",
    entrypoint: "src/worker.ts",
    compatibilityDate: "2026-03-27",
    compatibilityFlags: ["nodejs_compat"],
    // Reachable at nyuchi-docs-mcp.nyuchi.workers.dev/mcp.
    workersDev: true,
    previewUrls: true,
    observability: {
      enabled: true,
      // Addresses can carry sign-in codes, so records keep none of their query.
      redactQueryString: true,
      traces: { enabled: true, headSamplingRate: 0.1 },
      issues: { enabled: true },
    },
    env: {
      TOP_K: bindings.text("5"),
      ALLOWED_ORIGINS: bindings.text(
        "https://docs.nyuchi.com,https://docs.bundu.org",
      ),
      // Same AI Search instance the Ask-AI tab uses.
      NYUCHI_DOCS: bindings.aiSearch({ name: "nyuchi-docs" }),
      // MCP write tools: submit_feedback + queued raise_issue land here.
      FEEDBACK: bindings.kv({ id: "9c5af0b28d5c4706840c492b2e3f47e8" }),
    },
  },
});
