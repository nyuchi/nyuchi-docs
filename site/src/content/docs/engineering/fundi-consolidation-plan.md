---
title: "Fundi consolidation plan"
description: "One Rust fundi runtime with thin adapters and domain skill packs, replacing five TypeScript copies spread over five repositories. Inventory, target design, migration steps, risks and acceptance tests."
sidebar:
  label: Fundi consolidation
---

**Status: plan, 2026-12-04. Nothing in this plan has been run, deployed or deleted.** Owner decisions of 2026-12-04: keep the Fundi agents and write a plan to get it done; the data MCPs become one Rust service (another agent is building it); Rust is the default for anything that processes data.

Source: the Rust data-processing inventory (`bundu-labs/bundu-standards`, `standards/rust-data-processing/INVENTORY.md`, row R4 and "Top 5") and a read of the five repositories at their default branch on 2026-12-04. Facts below are from the code and READMEs; anything not read is marked **unverified**.

## The finding that shapes the plan

The inventory calls these "five copies of the fundi agent". Reading them, they are **three different agents and two duplicate implementations of one of them**, all called Fundi:

| Fundi                          | Job                                                                                                                 | Where it lives                                                                      |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| **Places fundi** (ingestion)   | Seeds `places.places` and linked `entity.entities` at verification tier 0 from OSM and other sources.               | `kweli/workers/fundi-ingestion` (live) and `kweli-mcp` (the same code, split, dark) |
| **News fundi** (enrichment)    | Classifies, tags, summarises and embeds every article in `news.articles`; hands news organisations to places fundi. | `mukoko-ingestion-pipeline/enrichment-agent` (live)                                 |
| **Platform fundi** (self-heal) | The Mzizi issue desk and self-healing agent: security scan, chaos run, a11y audit, issue fixing, over A2A.          | `agent-tools/fundi` (live, `fundi.nyuchi.dev`)                                      |

And a fourth meaning that is not an agent at all: the `fundi` commands of the Mzizi CLI (`mz fundi explore | plan | chat`), which the Mzizi docs describe as a different thing from the agent behind the console.

`mongodb-mcp`: its README on `main` no longer mentions fundi and the repository holds no fundi source. The places-fundi code moved from `mongodb-mcp` to `kweli` earlier (the kweli README says "It moved here from `nyuchi/mongodb-mcp`"). So there is **no fourth copy to port out of `mongodb-mcp`**. The owner's instruction to treat `mongodb-mcp`'s fundi code as a module for the shared crate is satisfied by taking the kweli copy as the source. What `mongodb-mcp` still has is a Mongo management MCP, which belongs to the single Rust data MCP, not to fundi.

"Consolidate to one" therefore cannot mean one binary doing one job. It means **one Rust runtime that owns everything the agents have in common, with the domain logic as skill packs that plug into it**, and one implementation per agent instead of two for places fundi.

## 1. Inventory of each copy

### 1.1 `mukoko-dev/kweli` `workers/fundi-ingestion` (places fundi, live)

| Item            | Detail                                                                                                                                                                                                                                           |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| What it does    | Region to Overpass tiles, OSM features, dedupe, classify place vs entity, Plus Code (local), what3words (write-time, best effort), Wikidata, hierarchy via Nominatim, description via Workers AI with a hedge guard, idempotent upsert to Mongo. |
| Language        | TypeScript on Cloudflare Workers, Agents SDK (`FundiMcp`, `FundiAgent` Durable Objects), about 4.4k lines plus 52 test files.                                                                                                                    |
| Contract in     | `POST /tasks` (queue `fundi-ingestion-tasks`), MCP at `/mcp` (`seed_region`, `seed_admin_bulk`, others), hourly cron sweep.                                                                                                                      |
| Contract out    | MongoDB `places.places` and `entity.entities`; D1 ledger `fundi-ingestion-ledger` (task status, dedup, AI budget); KV `DEDUP_KV`, `OAUTH_KV`.                                                                                                    |
| Auth            | WorkOS M2M `client_credentials` (two apps: internal MCP app for `/mcp`, fundi agents app for `/tasks`), optional static `FUNDI_API_TOKEN`. Fails closed.                                                                                         |
| Callers         | `mukoko-dev/kweli` Next.js app (`lib/services/fundi.service.ts`, one circuit breaker, admin sync); ops via MCP; `fundi-enrichment-agent` over a service binding (`/api/enrich/org` hands organisations to it).                                   |
| Runs            | Cloudflare Worker `fundi-ingestion` at `fundi-ingestion.nyuchi.dev`; health 200 per the inventory.                                                                                                                                               |
| Known weak spot | Writes to Mongo directly with `MONGODB_URI`, which the kweli-mcp MIGRATION.md says must stop (decision 6: only the Nyuchi API touches databases). 2 high Dependabot alerts on the repository (inventory).                                        |

### 1.2 `mukoko-dev/kweli-mcp` (places fundi, split into four Workers, never live)

| Item         | Detail                                                                                                                                                                                                                                                                                                                                                                                                                  |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| What it does | The same pipeline as 1.1, split: `apps/mcp` (Kweli MCP), `apps/bulk-place-agent`, `apps/single-place-agent`, `apps/verification-review-agent` (a stub that never writes a tier). Shared packages: `mongo`, `shared`, `skills` (1.2k lines, the same nine skills), `telemetry`, `workos-m2m`.                                                                                                                            |
| Language     | TypeScript, Turborepo, about 8k non-test lines, 26 test files.                                                                                                                                                                                                                                                                                                                                                          |
| Status       | README: "None of these Workers is live". Domains `fundi-bulk.nyuchi.dev`, `fundi-place.nyuchi.dev`, `kweli-review.nyuchi.dev` have no DNS. Bulk and single agents are deployed privately on `*.workers.dev` as a queue producer only.                                                                                                                                                                                   |
| Hazard       | It binds the **same D1 database and KV ids** as 1.1, so both cannot run at once; the cutover is blocked on WorkOS secrets (MIGRATION.md).                                                                                                                                                                                                                                                                               |
| Design notes | MIGRATION.md records owner decisions of 2026-10-10 that bind this plan: agents are separate from MCP servers; agents authenticate with WorkOS agent identity acting as an employee; Fundi is a shared service with a stable address and request contract; no direct database access above the Nyuchi API; work arrives over a task board (`tasks.nyuchi.dev`, D1) with claim and lease, and Redpanda carries the facts. |

### 1.3 `mukoko-dev/mukoko-ingestion-pipeline` `enrichment-agent` (news fundi, live)

| Item         | Detail                                                                                                                                                                                                                                                                                |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| What it does | Keeps `news.articles` enriched: topics, tags, interest categories, keywords, entities, quality, sentiment, summary, BGE-M3 embedding. Self-scheduled drain every 5 minutes (`this.schedule`), cron only as keepalive, daily ledger prune. Hard write surface: enrichment fields only. |
| Language     | TypeScript on a Worker plus Agents SDK Durable Object (`FundiNewsAgent`), about 5.1k lines in `src` (index.ts 1,968, agent.ts 1,164), tests alongside.                                                                                                                                |
| Contract in  | HTTP `POST /api/enrich` (`{articleIds, source}`, bearer `ENRICHMENT_API_TOKEN`), `/api/enrich/backlog`, `/api/enrich/org`, `/health`.                                                                                                                                                 |
| Contract out | Mongo `news.articles` (enrichment fields), D1 `fundi-news-ledger`, Workers AI via the `fundi` gateway (prompt-injection guard only), service binding to `fundi-ingestion` for organisations.                                                                                          |
| Caller       | `fly-worker` (Python, Fly app `mukoko-news-api`) after each ingestion batch: `notify_enrichment_worker`, 60 s timeout, `FUNDI_ENRICHMENT_URL` and `FUNDI_ENRICHMENT_TOKEN`.                                                                                                           |
| Runs         | `fundi-enrichment-agent.nyuchi.workers.dev`, answers 200.                                                                                                                                                                                                                             |

### 1.4 `mzizi-dev/agent-tools` `fundi` (platform fundi, live)

| Item         | Detail                                                                                                                                                                                                                                                                                      |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| What it does | The deployed self-healing and issue agent. Two tiers in one Worker: tester (paid UCP subscription, $1 a month or $10 a year) and admin (`fundi:admin` scope). A2A skills `security-scan`, `chaos-run`, `a11y-audit`, `heal-issue`. Never auto-merges; every action logged append-only.      |
| Language     | TypeScript Worker, `FundiAgent` Durable Object, about 3.6k lines, 17 test files. Part of a 19k-line repository with `mzizi-mcp` (10k), `bushtrade-mcp` (2.7k) and Supabase edge functions.                                                                                                  |
| Contract in  | A2A (`/.well-known/agent-card.json`, `message/send`), `/admin/*` behind a WorkOS M2M token plus `X-Fundi-User-Token`, queue consumer `fundi-signals`, GitHub webhook, cron every 5 minutes. A2A runs behind the agent card are partly design: tasks can come back "accepted, not executed". |
| Contract out | D1 `mzizi-platform` (platform logs, issue lifecycle), GitHub issues; UCP entitlement.                                                                                                                                                                                                       |
| Callers      | `mzizi-mcp` `mzizi_fundi` tool (`fundi-client.ts`, `fundi-a2a.ts`) over the `FundiInternal` service binding, and from the Mzizi CLI through that MCP.                                                                                                                                       |
| Runs         | `fundi.nyuchi.dev` custom domain.                                                                                                                                                                                                                                                           |
| Hazard       | Its `OAUTH_KV` namespace id is the same id kweli's `fundi-ingestion` binds. Two unrelated agents sharing one KV namespace is a collision risk even though it has been harmless so far (**unverified**: key prefixes).                                                                       |

### 1.5 `nyuchi/mongodb-mcp`

No fundi source on `main`. See "The finding" above. The only remaining overlap is the WorkOS M2M and AuthKit scaffolding (`authkit-handler.ts`, `workers-oauth-utils.ts`, `authorize-request.ts`) that every one of these Workers copied. That scaffolding disappears with the single Rust data MCP and with WorkOS agent identity in the runtime.

## 2. Drift between the copies

| Concern                 | `kweli` fundi-ingestion                                                | `kweli-mcp` apps                                  | `enrichment-agent`                              | `agent-tools` fundi                       |
| ----------------------- | ---------------------------------------------------------------------- | ------------------------------------------------- | ----------------------------------------------- | ----------------------------------------- |
| Agent runtime           | Agents SDK DO per task                                                 | Agents SDK DO per task                            | Agents SDK singleton DO, self-scheduled         | Agents SDK DO, A2A task DO                |
| Auth in                 | M2M, two WorkOS apps                                                   | M2M now, WorkOS agent id planned                  | bearer `ENRICHMENT_API_TOKEN`                   | M2M plus user token, no interactive login |
| Task store              | D1 ledger plus queue                                                   | the same D1 ledger plus queue                     | D1 ledger (log only)                            | D1 `mzizi-platform`                       |
| AI access               | Workers AI via `fundi` gateway, daily budget (`FUNDI_AI_DAILY_BUDGET`) | same, same table                                  | `fundi` gateway, own spend guards (`budget.ts`) | none found                                |
| Database access         | Mongo direct (`MONGODB_URI`)                                           | Mongo package, no URI set                         | Mongo direct                                    | none                                      |
| MCP surface             | in-process `FundiMcp`                                                  | split to `apps/mcp`                               | none                                            | none (reached through `mzizi-mcp`)        |
| Own copy of scaffolding | `m2m-auth`, `ai-budget`, `ledger`, `tracing`, `authkit-domain`         | repackaged as `workos-m2m`, `telemetry`, `shared` | own `budget.ts`, `cadence.ts`, ledger           | own `m2m-auth`, `store`, `queue`          |

Three drift items matter beyond duplication:

1. **Two AI budget implementations over one table** (`ai-budget.ts` in kweli and in kweli-mcp, plus `budget.ts` in enrichment). One daily budget per gateway is the intent; today it is three counters.
2. **Auth models diverge.** The owner's decision of 2026-10-10 is WorkOS agent identity acting as an employee. Only kweli-mcp's documents it, and it is not implemented.
3. **Shared D1, KV and queue ids** between kweli and kweli-mcp (hard conflict) and between kweli and agent-tools (KV, collision risk).

## 3. Target design: one Rust fundi runtime, thin adapters, skill packs

Rust is the default for data processing; Node is a build tool, never a service runtime. Cloudflare Agents SDK Durable Objects have no Rust equivalent, so the things the Agents SDK gave for free (durable per-task state, retries with backoff, self-scheduling) move into explicit, testable components backed by a store the Rust service owns.

### 3.1 Crates

New repository `nyuchi/fundi` (workspace; a Mzizi-style `core`, `origin`, `edge` layout is a reasonable fit but is the owner's call, see decisions). Names are LOTR-style only where they name a deployed service.

| Crate                 | Pure or I/O | Responsibility                                                                                                                                                                 | Replaces                                                                         |
| --------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------- |
| `fundi-contract`      | pure        | The task envelope, task states, skill descriptor, result and error types, and the JSON Schema and OpenAPI generated from them. The single source of the HTTP contract.         | every `types.ts`, the enrichment request shapes, the A2A card                    |
| `fundi-core`          | pure        | Skill trait and registry, the agent loop (plan, run skill, record, retry or give up), retry and backoff policy, idempotency keys, budget accounting, scope checks. No network. | `agent.ts`, `agent-do.ts`, `cadence.ts`, `ai-budget.ts`, `budget.ts`, `scope.ts` |
| `fundi-store`         | I/O         | Task board and ledger (claim, lease, renew, complete, fail, dead-letter) over Postgres. One implementation, two uses: the queue and the audit log.                             | D1 ledgers, `fundi-tasks` queues, `store.ts`, `queue.ts`                         |
| `fundi-auth`          | I/O         | WorkOS agent identity (JWT bearer exchange) and token verification against the JWKS; permission checks (`fundi:admin`, `fundi:tester`).                                        | `m2m-auth.ts`, `workos-agent-auth.ts`, `authkit-*`, `workos-m2m`                 |
| `fundi-ai`            | I/O         | One client for the `fundi` AI gateway, one daily budget, one prompt-guard hook, metadata without content.                                                                      | the three AI paths                                                               |
| `fundi-skills-places` | I/O         | The nine place skills (tile, overpass, plus code, what3words, wikidata, hierarchy, description with hedge guard, classify, write). Writes through the Nyuchi API, not Mongo.   | `kweli` skills, `kweli-mcp/packages/skills`                                      |
| `fundi-skills-news`   | I/O         | Enrichment skills: classify (topics, tags, interests), keywords and entities, quality and sentiment, summary, embedding. Enforces the write-surface whitelist.                 | `enrichment-agent`                                                               |
| `fundi-skills-heal`   | I/O         | security-scan, chaos-run, a11y-audit, heal-issue, GitHub issue lifecycle, entitlement check.                                                                                   | `agent-tools/fundi`                                                              |
| `fundi-edge-http`     | binary      | The one HTTP service: `POST /tasks`, `GET /tasks/{id}`, `POST /api/enrich` (compat), `/health`, `/metrics`, A2A (`/.well-known/agent-card.json`, `message/send`).              | every Worker's `index.ts` routes                                                 |
| `fundi-edge-mcp`      | adapter     | The MCP surface (`seed_region` and the rest), a thin tool-to-task mapping. Official Rust MCP SDK only, no handwritten protocol, per the owner's rule.                          | `FundiMcp`, `apps/mcp` tool half                                                 |
| `fundi-worker`        | binary      | The claim loop: claims tasks from the board, runs the skill, heartbeats the lease. Horizontally scalable.                                                                      | the DO per task, the cron sweep                                                  |

The skill packs are separate crates so a pack can ship, version and fail independently, and so the news pack (which touches only news fields) cannot be handed the place write path.

### 3.2 Thin adapters

An adapter holds no domain logic and no state. It translates one caller's shape into the shared task envelope and back:

| Adapter                                 | Stays where                                     | Becomes                                                                                                                                              |
| --------------------------------------- | ----------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kweli` admin sync                      | kweli (Next.js)                                 | a generated client of `fundi-contract` (`POST /tasks`), no hand-written request types                                                                |
| `fly-worker` `notify_enrichment_worker` | mukoko-ingestion-pipeline, until that is ported | the same call into `POST /api/enrich` on the new service (kept as a compatibility route), then the news-core crate calls `fundi-contract` in process |
| `mzizi-mcp` `mzizi_fundi`               | agent-tools                                     | A2A client against the new service; agent card unchanged                                                                                             |
| Kweli MCP                               | single Rust data MCP / Kweli MCP                | writes go through the Nyuchi API which publishes `fundi.request.recorded`; the worker claims from the board (kweli-mcp decision 7 and 8)             |
| Mzizi CLI `mz fundi plan`               | Mzizi toolchain                                 | stays a CLI; see 3.4                                                                                                                                 |

### 3.3 One contract

Defined once in `fundi-contract`, versioned, with the OpenAPI document and JSON Schema generated and committed in the repository, and golden request and response fixtures. The contract carries:

- the task envelope: `taskId`, `skillPack`, `intent`, `input`, `priority`, `idempotencyKey`, `requestedBy`, `correlationId`, `schemaVersion`;
- the task states: `queued`, `claimed`, `running`, `succeeded`, `failed`, `dead_lettered`, `cancelled`, with the lease fields;
- the result envelope and error codes (out of scope, budget exhausted, upstream outage, validation, unauthorised);
- the A2A mapping (skill id to skill pack and intent);
- the compatibility routes of today (`POST /tasks` as kweli takes it, `POST /api/enrich` as `fly-worker` sends it). They are frozen in contract tests so no caller has to change when Fundi moves (decision 4 of 2026-10-10).

### 3.4 The Mzizi fundi planner relation

The Mzizi CLI `fundi` commands (`explore`, `plan`, `chat`) are a **client**: they help a developer set Mzizi up in their own project. They are not the self-healing agent and are not a copy. The relation to keep straight:

- `mz fundi plan` produces a plan. The platform fundi (`fundi-skills-heal`) executes work. The planner may _submit_ a task through the single contract (for example, `heal-issue` for an issue it found) but never links against the agent's code.
- The N9 "fundi rung" of the Mzizi helix is the architectural slot the platform fundi fills. The consolidation must leave the rung, the agent card and the `mzizi_fundi` tool name stable. Update the Mzizi docs page "Two things called fundi" only when the service moves, not before.
- If the owner wants one name for the runtime and a clearer name for the places and news agents, that is a naming decision, not an engineering one (decisions below).

### 3.5 Where it runs, and the store

The runtime is a Rust service, not a Worker. Candidates, consistent with the owner's current direction (ledger, identity and monitoring to Proxmox; projectors to Coolify or Proxmox; the event platform stays on Fly):

- **Recommended: Coolify on `gondor`** for `fundi-edge-http`, `fundi-edge-mcp` and `fundi-worker` (stateless containers, scale the worker by replica count), with the task board in **Postgres** (the new Proxmox Postgres that is replacing the Fly ledger, in its own `fundi` schema, or a small dedicated instance). Public reach through the existing tunnel and `aragorn`, under a LOTR-style name on `nyuchiservers.com` for the internal surface and a `*.nyuchi.dev` hostname kept for the contract address (`fundi.nyuchi.dev`, `fundi-ingestion.nyuchi.dev` as redirects or aliases).
- Alternative: Fly app next to `nyuchi-servers-api`. Rejected as the default because the owner is moving off Fly for new workloads.
- The tasks board at `tasks.nyuchi.dev` (kweli-mcp decision 8) becomes a view over `fundi-store`, not a second system. Redpanda stays the log of facts (`fundi.request.recorded`, `fundi.task.completed`), emitted through the Nyuchi API as the event standard requires.

## 4. Migration steps (small, shippable, one per pull request)

Order: contract first, the Worker stays live until the Rust service has proved parity on recorded traffic, then callers move one at a time. Nothing is deleted until its replacement has served real traffic for a week and the owner agrees.

| Step | What ships                                                                                                                                                                                                                                                                              | Repo                      | Owner (role)                    | Exit test                                                                                                                                                           |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------- | ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0    | **Fix the silent enrichment failure** (section 5), in the existing Python `fly-worker` and the existing Worker. No Rust needed; ships first.                                                                                                                                            | mukoko-ingestion-pipeline | pipeline maintainer             | boot fails fast without the URL; health reports it; alert fires in a drill (section 5)                                                                              |
| 1    | Create `nyuchi/fundi` with `fundi-contract` only: types, OpenAPI, JSON Schema, golden fixtures captured from today's `POST /tasks` and `POST /api/enrich`.                                                                                                                              | new                       | platform engineer               | fixtures round-trip; schema diff check in CI; reviewed by the owners of the four existing copies                                                                    |
| 2    | Contract conformance tests run against the **live TypeScript Workers** (staging-less: against a scratch Mongo database and a test queue). Proves the contract describes reality.                                                                                                        | new, plus the four repos  | platform engineer               | all four copies pass the same suite, or the differences are written down and decided                                                                                |
| 3    | `fundi-core` and `fundi-store` (Postgres): agent loop, retry, lease, idempotency, one budget. Pure core tested with a fake store and fake clock.                                                                                                                                        | `nyuchi/fundi`            | platform engineer               | property tests for lease expiry and idempotent re-delivery; no network in unit tests                                                                                |
| 4    | `fundi-auth`: WorkOS agent identity and permission checks. Contract tests for 401, 403, fail-closed 503.                                                                                                                                                                                | `nyuchi/fundi`            | identity engineer               | invalid, expired, wrong-audience and missing tokens all rejected; employee permission read from token                                                               |
| 5    | **Places pack**, ported from `kweli/workers/fundi-ingestion` (the live copy), using `kweli-mcp`'s `packages/skills` only to diff. Writes through the Nyuchi API (`places`, `entity`).                                                                                                   | `nyuchi/fundi`            | places engineer                 | the existing 52 test files' cases re-expressed as Rust fixtures; Harare `point_radius` example matches `expected-output.md`; out-of-scope tasks fail at once        |
| 6    | Run the places pack **in shadow**: same tasks, scratch writes, diff against the Worker's output for a week.                                                                                                                                                                             | `nyuchi/fundi`, kweli     | places engineer                 | zero unexplained diffs on records; budget and dedup parity                                                                                                          |
| 7    | Cut `kweli` over: its client points at the new service by configuration. Worker kept deployed, queue consumer paused, not deleted. Retire the `kweli-mcp` agent apps (they never served traffic) by folding their useful parts (WorkOS identity plan, verification stub) into the pack. | kweli, kweli-mcp          | places engineer, owner approves | kweli admin sync passes end to end; rollback is flipping the setting back                                                                                           |
| 8    | **News pack**, from `enrichment-agent`. Keep `POST /api/enrich` identical. Write-surface whitelist enforced in the type system (a `EnrichmentPatch` type with only the allowed fields).                                                                                                 | `nyuchi/fundi`            | news engineer                   | `write-surface.test.ts`, `vocabulary.test.ts`, `categories.test.ts`, `cadence.test.ts` cases ported; drain keeps ahead of ingestion in a replay of one recorded day |
| 9    | Cut `fly-worker` to the new URL (a config change, covered by the step 0 guard). The Rust news ingestion port (inventory item 3) later calls the crate in process.                                                                                                                       | mukoko-ingestion-pipeline | news engineer                   | enrichment lag metric flat for a week                                                                                                                               |
| 10   | **Heal pack**, from `agent-tools/fundi`: A2A, entitlement, GitHub lifecycle. Last, because it is the only copy with paying users and an external contract (`mzizi_fundi`).                                                                                                              | `nyuchi/fundi`            | platform engineer               | A2A agent card byte-compatible; `mzizi-mcp` fundi tests pass unchanged against the new service                                                                      |
| 11   | MCP adapter on the official Rust MCP SDK, tools mapped to tasks.                                                                                                                                                                                                                        | `nyuchi/fundi`            | platform engineer               | every existing `seed_region`-style tool has a contract test                                                                                                         |
| 12   | Remove the TypeScript copies, one repository per pull request, after the owner's go-ahead for each. Each pull request links the last commit that held the code.                                                                                                                         | the four repos            | owner decides                   | nothing references the removed paths; the contract suite still green                                                                                                |

Per-repository outcome: `kweli` keeps the Next.js app and a generated client, `workers/fundi-ingestion` removed at step 12. `kweli-mcp` stops existing as a fundi host; the Kweli MCP half joins whatever the owner decides for MCPs. `mukoko-ingestion-pipeline` loses `enrichment-agent` at step 12 (the `fly-worker` and `image-worker` have their own port plans). `agent-tools` loses `fundi/` and keeps `mzizi-mcp`, `bushtrade-mcp`, edge functions. `mongodb-mcp` has nothing to remove for fundi.

## 5. Fix for the silent enrichment failure

**What is true today.** `fly-worker` sends article ids to `fundi-enrichment-agent` after each ingestion batch. `notify_enrichment_worker` returns immediately if `FUNDI_ENRICHMENT_URL` is empty. The code already logs one loud warning per process, and `fly.toml` pins the URL in `[env]` so production has it. That is better than the original bug, but it is still a **silent failure by design**: a staging or restored deploy, a changed config, or a lost warning line leaves ingestion green and enrichment off, and the only evidence is a log line nobody is watching. A missing or mismatched token fails differently (the agent answers 401, logged with throttling) with the same effect: articles stay un-enriched while every health check passes.

**The fix, in four layers. Ship layer 1 and 2 first (step 0), they are small.**

1. **Fail closed at start-up.** In `config.py`, when `ENVIRONMENT=production`, refuse to start if `FUNDI_ENRICHMENT_URL` or `FUNDI_ENRICHMENT_TOKEN` is empty, unless `ENRICHMENT_DISABLED=true` is set explicitly. Disabling becomes a deliberate, visible act, not a default. In non-production the notifier stays off and says so at startup.
2. **Make the state visible in `/health`.** The fly-worker health response gains `enrichment: { configured, last_success_at, last_status, consecutive_failures, unenriched_backlog }`. `configured:false` or `consecutive_failures` above a threshold turns the check amber (HTTP 200 with a field) and red past a second threshold, so Fly's existing health check and the heartbeat watchdog see it. The enrichment agent's own `/health` already reports `auth: configured | unconfigured`; the fly-worker should read it once per hour and report a mismatch.
3. **Alert on the outcome, not the config.** The thing that matters is "articles are not being enriched". Emit a metric `news_unenriched_articles_oldest_age_seconds` (oldest `aiProcessed:false` article older than N minutes) from the enrichment agent or the pipeline, and alert at, say, 30 minutes. This catches every cause, including causes nobody thought of.
4. **Contract test.** A test in each repository that pins the contract: request shape (`{articleIds, source}`), the `Authorization: Bearer` header, the `/api/enrich` path, the status mapping (200 with tallies, 401 bad token, 5xx transient) and the empty-config behaviour (production start refused). Once the contract lives in `fundi-contract` (step 1), both sides generate from the same fixtures, so the notifier and the agent can not drift apart.

Acceptance for the fix is in section 7, test A.

## 6. Risks

| Risk                                                                                                             | Likelihood | Effect                                                 | Mitigation                                                                                                                 |
| ---------------------------------------------------------------------------------------------------------------- | ---------- | ------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| Rewriting three agents hides behaviour that only the Worker's quirks enforce (hedge guard, scope, write surface) | high       | wrong or harmful data written                          | port the guard tests first; shadow run with diffs; whitelist types for the news pack; no Mongo write until diffs are clean |
| Loss of Agents SDK durability (per-task DO state, `schedule`)                                                    | medium     | tasks lost or run twice                                | lease and idempotency in `fundi-store`, property tests, dead-letter table with a replay command                            |
| Two places-fundi copies (kweli, kweli-mcp) share D1 and KV ids                                                   | certain    | one corrupts the other if both run                     | never deploy kweli-mcp's consumers; step 7 retires them; do not touch the shared ids before then                           |
| Platform fundi has paying users and a public A2A contract                                                        | medium     | revenue or trust loss                                  | port last; byte-compatible agent card; run old and new side by side behind the existing hostname with a flip               |
| WorkOS agent identity is documented but unbuilt                                                                  | medium     | auth step blocks the rest                              | step 4 gate; interim: the existing M2M model verified by `fundi-auth`, one app, not two                                    |
| Mongo direct access conflicts with "only the Nyuchi API touches databases"                                       | high       | the Rust service needs endpoints that do not exist yet | list the needed Nyuchi API operations in step 1; they share the Mongo access path decision in the inventory (risk list)    |
| Cloudflare Workers AI and the `fundi` gateway are reachable only over HTTPS from outside Cloudflare              | low        | latency, cost, credential handling                     | `fundi-ai` uses the gateway's HTTP endpoint with a gateway token held as a secret by the host, one daily budget            |
| Postgres becomes the single place for queue and audit                                                            | medium     | availability coupling                                  | the board lives on the HA Postgres being planned for the ledger; the worker keeps retrying with backoff on outage          |
| Scope creep: one crate trying to be three products                                                               | medium     | never finishes                                         | contract first, one pack per step, exit tests per step, no step ships without its predecessor's tests                      |
| Dependabot alerts on kweli (2 high) and secrets scattered over four repositories                                 | medium     | exposure while migrating                               | fix the alerts in the TypeScript copy only if they are exploitable on the live Worker; otherwise let the port retire them  |

## 7. Acceptance tests

- **A. Silent failure fixed.** (1) Start `fly-worker` with `ENVIRONMENT=production` and `FUNDI_ENRICHMENT_URL` unset: it refuses to start with a clear message. (2) With `ENRICHMENT_DISABLED=true`: it starts and `/health` shows `enrichment.configured=false`. (3) With a wrong token: `/health` shows `last_status=401`, `consecutive_failures` rising, and the alert for the oldest un-enriched article fires inside its threshold in a drill. (4) The contract test fails if the path, header or body shape changes on either side.
- **B. Contract parity.** The same recorded request and response fixtures pass against the TypeScript Worker and the Rust service for `POST /tasks`, `GET /tasks/{id}`, `POST /api/enrich`, the A2A agent card and `message/send`.
- **C. Places pack.** On the Harare point-radius example, the Rust pack produces the same set of places and linked entities (ids stable under replay, tier 0, `geo` present, `plusCode` computed, `what3words` optional) as the Worker; a re-run writes nothing new; an out-of-scope region fails at once without retries; the hedge guard rejects the same descriptions.
- **D. News pack.** For a recorded day of articles, the pack writes only whitelisted enrichment fields, at least one topic and one tag per article, and the enrichment backlog stays ahead of ingestion; changing a non-whitelisted field in a test fails to compile or is rejected.
- **E. Heal pack.** The agent card is byte-compatible; the four A2A skills are accepted with the right scopes; a missing scope returns 403 at submit; no action auto-merges; every action is in the append-only log.
- **F. Durability.** Kill the worker mid-task: the lease expires, another worker claims the task, the result is written once. Deliver the same task twice: one effect.
- **G. Budget.** One daily AI budget is enforced across all packs; exhausting it stops model calls, not the whole agent, and is visible in `/metrics`.
- **H. Auth.** Missing, expired, wrong-audience and wrong-issuer tokens are rejected; an employee without `fundi:admin` cannot use admin routes; unconfigured auth returns 503, not open access.
- **I. Removal.** For each removed copy: a search of every repository in the organisations finds no remaining reference to the removed path, the contract suite is green, and the pull request records the last commit that held the code.

## 8. Timeline

Estimates are for one engineer working steadily, in calendar weeks, and assume nothing else competes for the same person. They are planning figures, not commitments.

| Week     | Steps  | Visible result                                                           |
| -------- | ------ | ------------------------------------------------------------------------ |
| 1        | 0, 1   | Enrichment can no longer fail silently; the contract exists in one place |
| 2        | 2      | The contract is proven against the live Workers; differences listed      |
| 3 to 4   | 3, 4   | Runtime core, store, auth with tests, nothing deployed                   |
| 5 to 7   | 5, 6   | Places pack in shadow, diffs clean                                       |
| 8        | 7      | Kweli on the new service; `kweli-mcp` agent apps retired                 |
| 9 to 10  | 8, 9   | News enrichment on Rust; `fly-worker` pointed at it                      |
| 11 to 12 | 10, 11 | Platform fundi and MCP adapter                                           |
| 13       | 12     | TypeScript copies removed, with the owner's go-ahead per repository      |

## 9. Decisions the owner must make

1. **Runtime host:** Coolify on `gondor` (recommended) or a Proxmox LXC or VM, and whether the task board shares the planned Proxmox Postgres or has its own instance.
2. **Repository and layout:** a new `nyuchi/fundi` workspace (recommended) or a home inside `nyuchi-servers-api`, and whether it follows the core, origin, edge layout.
3. **Naming:** keep "Fundi" for all three agents, or give the places and news agents their own names under the Fundi family. Affects the contract hostnames and the Mzizi docs page.
4. **Auth:** confirm WorkOS agent identity as the one model (and that the interim is the existing M2M, collapsed to one app).
5. **Database access:** confirm the Rust fundi writes through the Nyuchi API only, and approve the Nyuchi API operations that requires, or allow direct Mongo access for an interim period.
6. **Order:** confirm the order (places, news, platform) or put the paying agent first.
7. **Kweli MCP:** the Kweli MCP half of `kweli-mcp` is not fundi. Where does it go, and is its place under "one Rust data MCP" or a separate Kweli MCP?
8. **Cut-over and removal:** the go-ahead for each removal at step 12, and when the shared D1, KV and queue ids may be freed.
