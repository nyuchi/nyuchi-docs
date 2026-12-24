/**
 * Worker configuration for @cloudflare/vite-plugin 2 and the `cf` CLI.
 *
 * Plugin 2 no longer reads wrangler.toml; this file replaces it. Every value
 * below is carried over unchanged from the old wrangler.toml.
 */
import { bindings, defineConfig } from "cf/config";

export default defineConfig({
  accountId: "125a2dfbc21f76a25c980609609e8218",
  worker: {
    name: "shamwari-docs-ai",
    entrypoint: "src/worker.ts",
    compatibilityDate: "2026-03-27",
    compatibilityFlags: ["nodejs_compat"],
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
      // One AI Search instance binding per docs corpus. The instances do the
      // crawl, chunk, embed, retrieve and generate; this Worker is a thin proxy
      // that adds CORS, per-corpus routing and the SSE wire shape the docs site
      // consumes. bundu-docs is gated on docs.bundu.org publishing a sitemap:
      // add BUNDU_DOCS: bindings.aiSearch({ name: "bundu-docs" }) once the
      // bundu-docs AI Search instance exists.
      NYUCHI_DOCS: bindings.aiSearch({ name: "nyuchi-docs" }),
    },
  },
});
