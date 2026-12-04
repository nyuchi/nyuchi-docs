// Records the TypeScript Worker's behaviour for every case in cases.json into
// golden.json. Run with: pnpm --dir ../../nyuchi-docs-mcp-worker exec vitest run --config ../rust/parity/vitest.config.ts
import { describe, it, vi } from "vitest";
import { readFileSync, writeFileSync } from "node:fs";
import { exportJWK, generateKeyPair, SignJWT } from "jose";

const here = new URL(".", import.meta.url);
const cases = JSON.parse(readFileSync(new URL("cases.json", here), "utf8"));
const spec = JSON.parse(readFileSync(new URL("scenarios.json", here), "utf8"));
const ISS = "https://auth.example.test";

const KEEP = /^(content-type|allow|access-control-.*|vary|mcp-.*)$/i;
const norm = (s: string) =>
  s.replace(/(feedback|issue):\d{4}-\d\d-\d\dT[\d:.]+Z:[0-9a-f]{8}/g, "$1:<TS>:<ID>")
    .replace(/"receivedAt":"[^"]+"/g, '"receivedAt":"<TS>"');

describe("record golden", () => {
  it("records", async () => {
    const good = await generateKeyPair("RS256", { extractable: true });
    const other = await generateKeyPair("RS256", { extractable: true });
    const jwk = { ...(await exportJWK(good.publicKey)), kid: "k1", alg: "RS256", use: "sig" };
    const sign = (key: CryptoKey, claims: Record<string, unknown>, iss: string, exp: number) =>
      new SignJWT(claims).setProtectedHeader({ alg: "RS256", kid: "k1" }).setIssuer(iss).setSubject("user_01").setExpirationTime(exp).sign(key);
    const FAR = 4102444800;
    const tokens: Record<string, string> = {
      valid: await sign(good.privateKey, {}, ISS, FAR),
      expired: await sign(good.privateKey, {}, ISS, 1000000000),
      "wrong-issuer": await sign(good.privateKey, {}, "https://other.example.test", FAR),
      "bad-signature": await sign(other.privateKey, {}, ISS, FAR),
      garbage: "not-a-jwt",
      "not-yet": await new SignJWT({}).setProtectedHeader({ alg: "RS256", kid: "k1" }).setIssuer(ISS).setSubject("user_01").setNotBefore(FAR).setExpirationTime(FAR + 1000).sign(good.privateKey),
      "aud-match": await sign(good.privateKey, { aud: ["https://other.example", "https://docs.nyuchi.com/mcp"] }, ISS, FAR),
      "aud-other": await sign(good.privateKey, { aud: "https://other.example" }, ISS, FAR),
      "alg-none":
        Buffer.from('{"alg":"none"}').toString("base64url") + "." +
        Buffer.from(JSON.stringify({ iss: ISS, sub: "x", exp: FAR })).toString("base64url") + ".",
    };

    const out: unknown[] = [];
    for (const c of cases) {
      const sc = { ...spec.defaults, ...(spec.scenarios[c.scenario] ?? (() => { throw new Error(c.scenario); })()) };
      vi.resetModules();
      const fetches: unknown[] = [];
      const puts: unknown[] = [];
      vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
        const h = new Headers(init?.headers);
        fetches.push({ url, method: init?.method ?? "GET", internalKey: h.get("x-internal-fetch-key") ?? undefined, hasAuth: h.has("authorization") || undefined, ua: h.get("user-agent") ?? undefined, body: init?.body ? norm(String(init.body)) : undefined });
        const u = new URL(url);
        if (u.origin === ISS && u.pathname === "/oauth2/jwks") {
          if (sc.jwks === "down") return new Response("no", { status: 503 });
          return Response.json({ keys: [jwk] });
        }
        if (u.origin === "https://api.github.com") {
          if (sc.github === "throws") throw new Error("network down");
          return Response.json(sc.github.body, { status: sc.github.status });
        }
        if (u.origin === "https://docs.nyuchi.com") {
          if (u.pathname === "/internal-paths.json") {
            if (sc.internalPaths === "unavailable") return new Response("x", { status: 500 });
            return Response.json({ internalPaths: sc.internalPaths });
          }
          const p = sc.pages[u.pathname];
          if (!p) return new Response("missing", { status: 404 });
          if (p.status === "throws") throw new Error("socket closed");
          let html = p.html;
          if (u.pathname === "/long/") html = html.replace("PLACEHOLDER_LONG", "word ".repeat(6000));
          return new Response(html, { status: p.status, headers: { "content-type": "text/html" } });
        }
        return new Response("unmocked", { status: 599 });
      });
      const search = vi.fn(async () => {
        if (sc.chunks === "throws") throw new Error("ai search down");
        return { chunks: sc.chunks };
      });
      const env: Record<string, unknown> = {
        NYUCHI_DOCS: { search, chatCompletions: vi.fn(async () => sc.chat) },
        TOP_K: sc.topK,
        ALLOWED_ORIGINS: sc.allowedOrigins,
      };
      if (sc.issuer) env.WORKOS_ISSUER = sc.issuer;
      if (sc.githubToken) env.GITHUB_TOKEN = "ghp_fake";
      if (sc.internalFetchKey) env.INTERNAL_FETCH_KEY = "ifk_fake";
      if (sc.feedback !== "absent")
        env.FEEDBACK = { put: async (key: string, value: string) => { if (sc.feedback === "throws") throw new Error("kv down"); puts.push({ key: norm(key), value: norm(value) }); } };

      const headers = new Headers(c.request.headers);
      if (c.request.bearer) headers.set("authorization", `${c.request.scheme ?? "Bearer"} ${tokens[c.request.bearer]}`);
      const rawBody = typeof c.request.body === "string" ? c.request.body.replace("@@PAD300000@@", "x".repeat(300000)) : c.request.body;
      const hasBody = !["GET", "HEAD"].includes(c.request.method) && c.request.body !== undefined;
      const req = new Request(`https://worker.test${c.request.path}`, { method: c.request.method, headers, body: hasBody ? rawBody : undefined });
      const { default: worker } = await import("../../nyuchi-docs-mcp-worker/src/worker.ts");
      let res: Response;
      try {
        res = await (worker as { fetch: (r: Request, e: unknown) => Promise<Response> }).fetch(req, env);
      } catch (e) {
        out.push({ name: c.name, thrown: String(e) });
        continue;
      }
      const text = norm(await res.text());
      const hdrs: Record<string, string> = {};
      res.headers.forEach((v, k) => { if (KEEP.test(k)) hdrs[k] = v; });
      let json: unknown;
      try { json = JSON.parse(text); } catch { /* not json */ }
      out.push({ name: c.name, status: res.status, headers: hdrs, body: json === undefined ? text : undefined, json, effects: { fetches: fetches.filter((f: any) => !f.url.endsWith("/oauth2/jwks") || true), puts, searchCalls: search.mock.calls.map((a: any) => a[0]) } });
      vi.unstubAllGlobals();
    }
    writeFileSync(new URL("golden.json", here), JSON.stringify({ issuer: ISS, jwk, tokens, results: out }, null, 1) + "\n");
  }, 600000);
});
