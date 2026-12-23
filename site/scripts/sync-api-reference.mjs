// The API pages' endpoint tables, written from the live document the API
// publishes (GET /openapi.json on api.nyuchi.com), which its own tests hold to
// the code. Nobody types a table, so it can't describe a route that moved.
//
//   node scripts/sync-api-reference.mjs           refresh the data and the tables
//   node scripts/sync-api-reference.mjs --check   exit 1 when the live API has moved on
//   node scripts/sync-api-reference.mjs --file X  read the document from a file
//
// It keeps the part the pages need in src/data/nyuchi-api.jsonl, one route
// per line, and rewrites every block between these two comments in the API pages:
//
//   {/* endpoints /v1/news */}  …  {/* end endpoints */}
//
// Without --check it is best-effort, like sync-auth-md.mjs: when the API can't
// be reached at build time, the committed data and tables stay as they are.
// tests/api-docs.test.ts holds the pages to the data offline.

import { readFile, readdir, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const SITE = join(dirname(fileURLToPath(import.meta.url)), "..");
export const DATA = join(SITE, "src/data/nyuchi-api.jsonl");
export const PAGES = join(SITE, "src/content/docs/api");
const SOURCE =
  process.env.OPENAPI_SOURCE_URL ?? "https://api.nyuchi.com/openapi.json";
const TIMEOUT_MS = 15_000;

// Staff tooling and internal plumbing: in the published document, not in a guide for callers.
const NOT_FOR_CALLERS = [
  "/v1/admin",
  "/v1/couch",
  "/v1/dashboard",
  "/v1/pay/connectors",
  "/v1/pipeline",
];
const METHODS = ["get", "post", "put", "patch", "delete"];

const SCHEMES = {
  platformJWT: "Person",
  machineToken: "Key",
  apiKeyPair: "Key",
  authkitToken: "WorkOS token",
  agentToken: "Agent",
  deviceToken: "Device",
};

function signIn(security) {
  const ways = new Set(
    security.flatMap((way) => Object.keys(way)).map((s) => SCHEMES[s] ?? s),
  );
  if (ways.size === 0) return "None";
  return security.some((way) => Object.keys(way).length === 0)
    ? "Optional"
    : [...ways].join(" or ");
}

/** The first sentence of the first paragraph, as Markdown. */
function firstSentence(operation) {
  const paragraph = (operation.description ?? "").trim().split(/\n\s*\n/)[0];
  const text = paragraph
    .replace(/\s+/g, " ")
    .replaceAll("``", "`")
    .replace(/(?<![*\w])\*(\w[^*`]*)\*(?!\*)/g, "_$1_"); // as the formatter writes it
  const end = text.search(/(?<!e\.g|i\.e|\bvs)[.:](?= |$)/);
  const sentence = end < 0 ? text : text.slice(0, end);
  if (sentence) return `${sentence}.`;
  const summary = operation.summary ?? "";
  return summary ? `${summary[0]}${summary.slice(1).toLowerCase()}.` : "";
}

function fieldsOf(schema, document, seen = new Set()) {
  if (!schema) return [];
  if (schema.$ref) {
    if (seen.has(schema.$ref)) return [];
    const name = schema.$ref.split("/").at(-1);
    return fieldsOf(
      document.components.schemas[name],
      document,
      new Set([...seen, schema.$ref]),
    );
  }
  const parts = [
    ...(schema.allOf ?? []),
    ...(schema.anyOf ?? []),
    ...(schema.oneOf ?? []),
  ];
  const fields = parts.flatMap((part) => fieldsOf(part, document, seen));
  const required = new Set(schema.required ?? []);
  for (const name of Object.keys(schema.properties ?? {})) {
    fields.push(required.has(name) ? `${name}*` : name);
  }
  return [...new Set(fields)];
}

/** One entry per route a caller can use: what it takes and what it does. `*` marks a required field. */
export function reduce(document) {
  const routes = [];
  for (const [path, item] of Object.entries(document.paths)) {
    if (!path.startsWith("/v1/")) continue;
    if (NOT_FOR_CALLERS.some((n) => path === n || path.startsWith(`${n}/`)))
      continue;
    for (const method of METHODS) {
      const operation = item[method];
      if (!operation) continue;
      const parameters = [
        ...(item.parameters ?? []),
        ...(operation.parameters ?? []),
      ];
      const body = operation.requestBody;
      const schema = body && Object.values(body.content ?? {})[0]?.schema;
      routes.push({
        method: method.toUpperCase(),
        path,
        signIn: signIn(operation.security ?? document.security ?? []),
        does: firstSentence(operation),
        query: parameters
          .filter((p) => p.in === "query")
          .map((p) => (p.required ? `${p.name}*` : p.name)),
        body: body ? fieldsOf(schema, document) : null,
      });
    }
  }
  return routes.sort(
    (a, b) => a.path.localeCompare(b.path) || a.method.localeCompare(b.method),
  );
}

export const render = (routes) =>
  routes.map((route) => `${JSON.stringify(route)}\n`).join("");
export const parse = (data) =>
  data
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));

const SHOWN = 8;
function names(fields) {
  const inOrder = [
    ...fields
      .filter((f) => f.endsWith("*"))
      .map((f) => `**\`${f.slice(0, -1)}\`**`),
    ...fields.filter((f) => !f.endsWith("*")).map((f) => `\`${f}\``),
  ];
  const more = inOrder.length - SHOWN;
  return (
    inOrder.slice(0, SHOWN).join(", ") + (more > 0 ? ` and ${more} more` : "")
  );
}

/** `{`, `<` and `|` mean something in an MDX table, except inside code. */
const inTable = (text) =>
  text
    .split(/(`[^`]*`)/)
    .map((part) =>
      part.startsWith("`") ? part : part.replace(/[{}<]/g, "\\$&"),
    )
    .join("")
    .replaceAll("|", "\\|");

export function table(routes, prefix) {
  const rows = routes
    .filter((r) => r.path === prefix || r.path.startsWith(`${prefix}/`))
    .map((r) => {
      const takes = [
        r.query.length ? `Query: ${names(r.query)}` : "",
        r.body?.length ? `Body: ${names(r.body)}` : "",
      ].filter(Boolean);
      return [
        `\`${r.method}\``,
        `\`${r.path}\``,
        r.signIn,
        inTable(r.does),
        takes.join(". "),
      ];
    });
  if (rows.length === 0)
    throw new Error(`the API serves nothing under ${prefix}`);
  const lines = [
    ["Method", "Path", "Sign-in", "What it does", "Takes"],
    ...rows,
  ];
  const widths = lines[0].map((_, i) =>
    Math.max(...lines.map((line) => line[i].length)),
  );
  const line = (cells) =>
    `| ${cells.map((c, i) => c.padEnd(widths[i])).join(" | ")} |`;
  return [
    line(lines[0]),
    line(widths.map((w) => "-".repeat(w))),
    ...rows.map(line),
  ].join("\n");
}

const BLOCK =
  /\{\/\* endpoints (\S+) \*\/\}[\s\S]*?\{\/\* end endpoints \*\/\}/g;

export function fill(page, routes) {
  return page.replace(
    BLOCK,
    (_, prefix) =>
      `{/* endpoints ${prefix} */}\n\n${table(routes, prefix)}\n\n{/* end endpoints */}`,
  );
}

async function document(file) {
  if (file) return JSON.parse(await readFile(file, "utf8"));
  const response = await fetch(SOURCE, {
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  if (!response.ok)
    throw new Error(`${response.status} ${response.statusText}`);
  return response.json();
}

async function main(args) {
  const check = args.includes("--check");
  const file = args.includes("--file")
    ? args[args.indexOf("--file") + 1]
    : undefined;
  let routes;
  try {
    routes = reduce(await document(file));
    if (routes.length < 100)
      throw new Error(`only ${routes.length} routes in it`);
  } catch (err) {
    console.warn(
      `sync-api-reference: could not read ${file ?? SOURCE} (${err.message})`,
    );
    if (check) process.exitCode = 1;
    else console.warn("sync-api-reference: keeping the committed tables.");
    return;
  }
  const committed = await readFile(DATA, "utf8").catch(() => "");
  if (check) {
    const lines = (text) => new Set(text.split("\n"));
    const [was, now] = [lines(committed), lines(render(routes))];
    const moved = [
      ...[...was].filter((l) => !now.has(l)).map((l) => `- ${l}`),
      ...[...now].filter((l) => !was.has(l)).map((l) => `+ ${l}`),
    ];
    if (moved.length === 0)
      return console.log("sync-api-reference: the docs match the API.");
    console.error(
      `The API has moved on. Run \`pnpm --filter site sync:api-reference\` and commit.\n${moved.join("\n")}`,
    );
    process.exitCode = 1;
    return;
  }
  await writeFile(DATA, render(routes));
  for (const name of (await readdir(PAGES)).filter((n) => n.endsWith(".mdx"))) {
    const page = await readFile(join(PAGES, name), "utf8");
    const filled = fill(page, routes);
    if (filled !== page) await writeFile(join(PAGES, name), filled);
  }
  console.log(
    `sync-api-reference: ${routes.length} routes from ${file ?? SOURCE}`,
  );
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  await main(process.argv.slice(2));
}
