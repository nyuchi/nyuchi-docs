// Holds every page to the API's own document (src/data/nyuchi-api.jsonl, which
// scripts/sync-api-reference.mjs takes from GET /openapi.json): the endpoint
// tables are the generated ones, a route a page names exists, and an example
// request sends fields the route takes. The daily `api-drift` workflow holds
// the data to the live API.
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
// @ts-expect-error a plain script, without types
import { DATA, fill, PAGES, parse } from "../scripts/sync-api-reference.mjs";

interface Route {
  method: string;
  path: string;
  query: string[];
  body: string[] | null;
}
const routes: Route[] = parse(readFileSync(DATA, "utf8"));
const docs = resolve(PAGES, "..");
const pages = readdirSync(docs, { recursive: true, encoding: "utf8" })
  .filter((name) => name.endsWith(".mdx"))
  .map((name) => ({ name, text: readFileSync(join(docs, name), "utf8") }));
const apiPages = pages.filter(({ name }) => name.startsWith("api/"));

// Staff routes, which the data leaves out on purpose.
const LEFT_OUT = /^\/v1\/(admin|couch|dashboard|pipeline)\b/;

/** The routes a written path can mean. A `{parameter}` stands for any segment, and a fixed segment wins. */
function served(path: string): Route[] {
  const asked = path.replace(/\/$/, "").split("/");
  const found = routes.filter((route) => {
    const have = route.path.replace(/\/$/, "").split("/");
    return (
      have.length === asked.length &&
      have.every((part, i) => part === asked[i] || part.startsWith("{"))
    );
  });
  const exact = found.filter((r) => !/\{/.test(r.path) || r.path === path);
  return exact.length ? exact : found;
}

/** Each `curl` in a page: its method, path, query fields and JSON body. */
function* examples(text: string) {
  for (const [, code] of text.matchAll(/```bash\n([\s\S]*?)```/g)) {
    for (const command of code.replace(/\\\n/g, " ").split(/^\s*(?=curl )/m)) {
      const url = command.match(/https:\/\/api\.nyuchi\.com(\/v1\/[^\s"']*)/);
      if (!command.startsWith("curl") || !url) continue;
      const [path, query = ""] = url[1].split("?");
      const json = command.match(/-d '(\{[\s\S]*?\})'/)?.[1];
      const form = [...command.matchAll(/-d (\w+)=/g)].map((m) => m[1]);
      const sends = json ? Object.keys(JSON.parse(json)) : form;
      const method =
        command.match(/-X (\w+)/)?.[1] ?? (sends.length ? "POST" : "GET");
      yield {
        method,
        path,
        query: [...new URLSearchParams(query).keys()],
        sends,
      };
    }
  }
}

describe("API pages", () => {
  it("have the generated tables", () => {
    const stale = apiPages.filter(({ text }) => {
      const squash = (s: string) => s.replace(/[ -]{2,}/g, " ");
      return squash(fill(text, routes)) !== squash(text);
    });
    expect(
      stale.map((p) => p.name),
      "run `pnpm --filter site sync:api-reference`",
    ).toEqual([]);
  });

  it("list every namespace, in the overview and in one table", () => {
    const namespaces = new Set(routes.map((r) => r.path.split("/")[2]));
    const overview = apiPages.find((p) => p.name === "api/overview.mdx")!.text;
    const all = apiPages.map((p) => p.text).join("\n");
    for (const namespace of namespaces) {
      expect(overview).toContain(`\`/v1/${namespace}\``);
      expect(
        all.split(`{/* endpoints /v1/${namespace} */}`).length - 1,
        namespace,
      ).toBe(1);
    }
  });
});

describe("every page", () => {
  it("names only routes the API serves", () => {
    const wrong: string[] = [];
    // Another host's or prefix's `/v1/` (mzizi.dev/api/v1) isn't ours to check.
    const named = /(?<before>[\w.:/-]*)(?<path>\/v1\/[\w\-/{}]+)/g;
    for (const { name, text } of pages) {
      for (const { groups } of text.matchAll(named)) {
        const { before, path } = groups as { before: string; path: string };
        if (before && !before.endsWith("api.nyuchi.com")) continue;
        if (LEFT_OUT.test(path)) continue;
        const namespace = routes.some((r) =>
          r.path.startsWith(`${path.replace(/\/$/, "")}/`),
        );
        if (!namespace && served(path).length === 0)
          wrong.push(`${name}: ${path}`);
      }
    }
    expect(wrong).toEqual([]);
  });

  it("shows only requests that fit the route", () => {
    const wrong: string[] = [];
    let seen = 0;
    for (const { name, text } of pages) {
      for (const { method, path, query, sends } of examples(text)) {
        if (LEFT_OUT.test(path)) continue;
        seen += 1;
        const route = served(path).find((r) => r.method === method);
        const at = `${name}: ${method} ${path}`;
        if (!route) {
          wrong.push(`${at} is not a route`);
          continue;
        }
        const check = (given: string[], takes: string[], what: string) => {
          const known = takes.map((f) => f.replace("*", ""));
          const missing = takes
            .filter((f) => f.endsWith("*") && !given.includes(f.slice(0, -1)))
            .map((f) => f.slice(0, -1));
          const unknown = given.filter((f) => !known.includes(f));
          if (missing.length) wrong.push(`${at} needs ${what} ${missing}`);
          if (unknown.length) wrong.push(`${at} takes no ${what} ${unknown}`);
        };
        check(query, route.query, "query");
        check(sends, route.body ?? [], "body");
      }
    }
    expect(seen).toBeGreaterThan(20);
    expect(wrong).toEqual([]);
  });
});
