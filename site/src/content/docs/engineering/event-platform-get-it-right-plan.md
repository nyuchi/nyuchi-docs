---
title: "Event platform: get it right"
description: "What exists, what is superseded, what is half built and what must be built to make Redpanda, Doris and the Rust projectors the working core of the Mukoko event platform. Gaps, decisions, ordered build plan, acceptance tests and risks."
sidebar:
  label: Event platform plan
---

**Status: plan, 2026-12-04. Nothing in this plan has been run, deployed or deleted.** Owner decisions of 2026-12-04: Redpanda and Doris stay in the plan and nothing of the event platform is deleted; `nyuchi-projectors` moves off Fly to Coolify (`gondor`) or Proxmox; there is only one Rust data MCP. Earlier owner decisions still stand: MongoDB Atlas is not retired (the primary moves to a self-hosted MongoDB Community on Proxmox with Atlas kept as a smaller edge database), Redpanda is the system of record for events, Doris is search, analytics and open data.

Read: `nyuchi/data-infra` `docs/event-platform.md`, `redpanda/`, `doris/`, `projectors/`, `schemas/events/`, `docs/runbooks/`, issues #22, #55, #58, #76, #123, #126; the Rust data-processing inventory (`bundu-labs/bundu-standards` PR 180); `fly apps list` on 2026-12-04. Anything not read or observed is marked **unverified**. In particular no data store was queried, so what the live Redpanda and Doris contain is not known (the Nyuchi Data MCP was unreachable for the inventory).

## 1. What exists, and what is real

State of the Fly organisation on 2026-12-04 (`fly apps list`):

| App                   | Fly status      | Notes                                                                                                                 |
| --------------------- | --------------- | --------------------------------------------------------------------------------------------------------------------- |
| `nyuchi-redpanda`     | deployed        | Last deploy 2026-10-07. Cluster size (3 brokers, or the one-broker "Lean A") is **unverified**.                       |
| `nyuchi-doris`        | deployed        | Last deploy 2026-10-07. 1 FE and 1 BE, replication 1. Its README (2026-10-29) says every table is empty.              |
| `nyuchi-projectors`   | pending         | Created empty, never deployed. No machines.                                                                           |
| `nyuchi-ledger`       | pending         | Never deployed; the ledger is moving to Proxmox.                                                                      |
| `nyuchi-api`          | deployed        | Publishes events (`nyuchi_events`, Python). Whether anything is published in production is **unverified**.            |
| Cassandra, JanusGraph | not in the list | The docs say "created, not yet" and the apps do not exist. Everything that writes to them is dead code until they do. |

| Piece                                               | State                        | Evidence                                                                                                                                                 |
| --------------------------------------------------- | ---------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Event envelope and 29 payload schemas (Avro)        | **written, tested**          | `schemas/events/`, vendored byte for byte with the API's copy, pinned by sha256; BACKWARD compatibility; `register.sh`                                   |
| Topic catalogue (16 event topics, DLQs, feeds)      | **written, tested**          | `redpanda/topics.yaml`, `apply-topics.sh`; 6 partitions, RF 3, 30-day retention, compacted state topics                                                  |
| Redpanda image and SASL/SCRAM ACL scheme            | **deployed**                 | `redpanda/`, issue #35 settled; reconcile of stale ACLs open (#50)                                                                                       |
| Doris image, workload groups, tables, Routine Load  | **deployed, empty**          | `doris/`; Routine Load SQL for 11 tables; issue #76 (gate-test Routine Load fails on the JSON `payload` column) still open                               |
| Projectors (Python 3.12, 5.1k lines, 44 test files) | **built, never deployed**    | archiver, gate_test, gate_graph, doris_feed, news_article_by_id (off), news_graph (off), hold_releaser (stub, disabled); replay; Doris rebuild; lag gate |
| Event publisher in the API                          | **built**                    | `nyuchi_events`, idempotent Avro producer; `POST /internal/news/events`                                                                                  |
| Mongo to Doris bridge for news                      | **written**, issue #123 open | `scripts/news/bridge.py`, `backfill.py`, `parity.py`: a batch loader, not a stream                                                                       |
| Postgres ledger outbox to Redpanda (Debezium relay) | **written**, not deployed    | `ledger/`, moving to Proxmox                                                                                                                             |

### Superseded (do not extend; the owner's rule is nothing of the event platform is deleted)

| Item                                     | Why superseded                                                                                                      | What "not deleted" means here                                                                                                   |
| ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `analytics/doris` (`mukoko-doris`)       | All-in-one Doris; replaced by `nyuchi-doris` (`doris/`). README says Superseded; the app is not in `fly apps list`. | Keep in the repository. Mark the directory with a `SUPERSEDED.md`. Removal is a separate owner decision, not part of this plan. |
| `analytics/redpanda` (`mukoko-redpanda`) | Single-broker, never held a message; replaced by `redpanda/`.                                                       | Same.                                                                                                                           |
| `analytics/flink`                        | Not in the plan; the app was destroyed on 2026-11-28 at the owner's word.                                           | Same. No Flink on the critical path.                                                                                            |
| Python projectors as a long-term home    | Rust is the default for data processing (owner, 2026-12-04).                                                        | Keep working until the Rust projectors replace them; they are also the executable specification and the golden-file generator.  |
| `projectors/fly.toml`                    | Fly is no longer the target for projectors.                                                                         | Replaced by Coolify deploy config at milestone M2; deleted with a PR that links the last commit that held it.                   |

### Half built (the gaps are in section 3)

Cassandra and JanusGraph (no apps, so three projectors and the whole read-model side cannot run); the hold releaser; the news projectors (off by default); the replay path against a live Redpanda; backups for Doris (the nightly backup line, `DORIS_BACKUP_AT`, is commented out in `doris/fly.toml`); monitoring (the monitoring app was destroyed on 2026-11-28 and its Proxmox replacement is not built); the Mongo to Redpanda path (none exists; see 3.1); a Redpanda read user for the data MCP ("the Redpanda MCP user is not configured", issue #123).

## 2. The target, in one paragraph

Every change in the estate becomes a past-tense event in Redpanda: from the Nyuchi API for actions it validates, from a Mongo change-stream reader for documents whose record stays in Mongo, and from the ledger outbox for money. Redpanda holds 30 days; the R2 archive (Parquet, by topic and date) holds all of it forever and is the real safety net. Rust projectors, running on Coolify, read the log and build the views: the archive, the Doris feed topics that Routine Load turns into search and analytics tables, and later the Cassandra and graph read models. Delivery is at least once everywhere; correctness comes from deterministic event ids and idempotent sinks, so the effect is once. The single Rust data MCP is the read interface: lag, topics, registry subjects, dead letters and Doris queries, all read-only.

```text
 Nyuchi API  ──events──┐
 Mongo (primary, Proxmox; Atlas edge) ── change-stream reader (Rust) ─┤
 Ledger outbox (Debezium relay) ────────────────────────────────────┤
                                                                     ▼
                                             Redpanda (Fly, jnb)  30 days, RF 3
                                               │  registry (Avro, BACKWARD)
                     ┌─────────────────────────┼──────────────────────────────┐
                     ▼                         ▼                              ▼
         projectors: archiver        projectors: doris-feed          (later) cassandra, graph
            R2 Parquet, forever       JSON feed topics, transactional   read models
                     │                         │
                     ▼                         ▼
                 replay source          Doris Routine Load (read_committed)
                                               │
                                               ▼
                          Doris: search, analytics, open data (Fly, jnb)
                                               ▲
                  single Rust data MCP (data:read): Redpanda + Doris read tools
```

## 3. The gaps, and what to build

### 3.1 The Mongo to Redpanda to Doris data flow

**Today there is no automatic path from Mongo to Redpanda.** Events enter Redpanda only if a writer calls the API's event endpoint. The ingestion pipeline and the Fundi agents write Mongo directly, so news, places and entities do not flow. Issue #123 bridges news with a batch script into one Doris table, which is the right stopgap and the wrong destination.

Two designs, not exclusive:

- **A. Event-first.** Every writer goes through the Nyuchi API (`POST /internal/news/events` and siblings), which validates, computes derived fields (visibility, URL, H3 cell) and publishes. This is the stated design and the cleanest. It requires the ingestion pipeline and the Fundi runtime to stop writing Mongo directly, which the Rust ports are already planned to do.
- **B. Change-stream reader.** A small Rust service tails MongoDB change streams for the collections whose record stays in Mongo, derives the event type (`<domain>.<entity>.published|updated|removed`) and produces the envelope. It is the bridge for everything not yet routed through A, and it lets Doris fill without waiting for every writer to move.

**Recommendation:** build A as the rule and B as a bounded bridge for named collections (news first), with the **same deterministic event id** in both, so the two can overlap safely. The existing runbook already derives the id from event type, article id and `occurred_at` (the article's `updatedAt`). B must produce byte-identical ids, which is the test that proves "no conflict when A takes over". Resume tokens live in a compacted Redpanda topic (or in the Proxmox Postgres) so the reader restarts without loss; a reader outage longer than the Mongo oplog window triggers a documented backfill (`scripts/news/backfill.py` is the pattern, in Rust).

Flow for news, end to end: `news.articles` change, reader produces `news.article.updated` (envelope plus payload, schema id from the registry), `doris_feed` projector decodes once and writes a JSON row to `doris.news_article_search` in a Kafka transaction with its source offsets, Routine Load (`read_committed`) loads the row into a UNIQUE KEY table whose sequence column is `occurred_at`, so an old state never overwrites a newer one.

### 3.2 Exactly once and idempotency

Honest position: Kafka-compatible delivery is at least once; nothing here is truly exactly once end to end. The platform gets the **effect** of once from four rules, each of which needs an automated test:

1. **Deterministic `event_id`** (UUIDv7 minted once by the writer, or derived from type, subject and `occurred_at` for bridge writers). A duplicate is the same id.
2. **Idempotent producers** (enable.idempotence, acks all) and **transactional feed writes** for the Doris feed topics (batch rows and source offsets commit together, issue #48). Consumers of feed topics read `read_committed`.
3. **Idempotent sinks.** R2 object names are `part-<partition>-<first>-<last>`, so a retried batch overwrites itself; Doris search tables are UNIQUE KEY on `subject_id` with `occurred_at` as sequence; Cassandra writes use `USING TIMESTAMP` of the event time; projectors record applied `event_id`s.
4. **Poison data is quarantined, not lost.** Undecodable records go to `dead-letter/` in R2 and `<topic>.dlq`, are counted, and are replayed after the schema is registered.

Known weak points to close: duplicate-key tables (the vectors table) can double rows if a feed batch is retried outside a transaction (handled by #48, needs a live test); a Debezium relay restart can re-emit outbox rows (consumers must dedupe on `event_id`, which the money topics' projectors must prove); Doris 4.1.3 cannot put an ANN index on a unique-key table (4.1.4 can; open question in the Doris README).

### 3.3 The Rust projectors

Source of truth for behaviour: the Python projectors and their 44 test files. Layout (from the inventory's top item, refined):

| Crate                 | Role                                                                                                                                    |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `projectors-core`     | Pure: topic catalogue, partition and object layout, envelope decode (Confluent wire format), row mapping, idempotency keys. No I/O.     |
| `projectors-kafka`    | `rdkafka` consumer groups, transactional producer, rebalance and commit discipline.                                                     |
| `archiver`            | Batches by size (64 MB), age (5 minutes) and date change; writes Parquet with `arrow` and `parquet`; `aws-sdk-s3` to R2; DLQ raw bytes. |
| `replay`              | Reads R2 objects in offset order, merges dead letters, stops on gaps unless `--allow-gaps`, emits to stdout, a topic, or a projector.   |
| `doris-feed`          | Decodes, maps to JSON rows from `doris_feeds.yaml`, writes feed topics transactionally; `doris rebuild` for swaps.                      |
| `read-models` (later) | Cassandra and graph projectors, behind a feature flag, only once those stores exist.                                                    |
| `projectors` (bin)    | One binary: `run --workers a,b`, `replay`, `doris rebuild`, `gate`; `/metrics` on 9091; graceful shutdown that flushes and commits.     |

Where it lives: the inventory proposes `data-infra/projectors-rs` or a new repository. Recommendation: **`data-infra/projectors-rs`** while the Python version still defines the contract in the same repository (shared schemas, topic file, doris feed mapping, golden files); extract only if it outgrows the repo. Owner decides (section 7).

Parity method: golden fixtures generated by the Python archiver and doris_feed for a fixed event set (including dead letters, a gap, overlapping objects, a null `actor_id`, a looser writer schema). The Rust output must match logically row for row, and Parquet metadata must carry the same `nyuchi.archive.range=contiguous` marker. Replay and feed behaviour are tested against a real Redpanda in CI (a service container), not only fakes.

### 3.4 Where the projectors run: Coolify on `gondor` (recommended)

Recommendation: **Coolify on `gondor`**, deployed from git (a Dockerfile in the repository, no Fly files), two replicas, secrets in Coolify's environment store (not 1Password, per the standing rule), health check on `/metrics`.

Why Coolify, not a Proxmox LXC or VM:

- **Stateless.** Offsets live in Kafka, outputs in R2, Doris and Redpanda. Nothing on local disk needs backing up. That is the profile Coolify handles well and a dedicated VM wastes.
- **Pattern already in use.** `bundu-standards` and `bundu-vocab` already run on `gondor` from a root Dockerfile with a health route. Same deploy, logs, restart policy.
- **Cheap to move.** If `gondor` proves too small or too shared, the same container image moves to an LXC with a systemd unit in an hour. A Proxmox VM first would be the slow decision to reverse.
- **Sizing.** Rust uses far less than the Python process (which asked for `shared-cpu-2x`, 2 GB for four worker threads). Start at 1 vCPU and 1 GB per replica with an 8 to 16 GB head-room alarm on the archiver, whose memory is bounded by the batch size times the partitions it owns. Revisit after a week of real load.
- **Failure domain.** Two replicas on one VM survive a container crash, not a host failure. Because consumers resume from committed offsets and Redpanda keeps 30 days, a host outage costs lag, not data. If that is not acceptable for the archiver, run the second replica as an LXC on the Proxmox host (different VM, same host) or on a second Coolify server. Decision for the owner.

**Networking is the real work.** Redpanda and Doris are reachable only on Fly's private network (`*.internal`, IPv6 6PN, SASL_PLAINTEXT on 9092, registry on 8081, Doris MySQL on 9030). `gondor` (Apps VLAN 20) is not on it. Options:

| Option                                                                                        | Verdict                                                                                                                                                                    |
| --------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Fly WireGuard peer on `gondor`** (a persistent `fly wireguard` peer, DNS to Fly's resolver) | **Recommended now.** Encrypted, no public listener on Redpanda, no change to the brokers. Needs a long-lived peer on a Linux host (not the Mac mini) and a restart policy. |
| Public Redpanda listener on Fly with TLS and SCRAM                                            | Works, widens the attack surface and needs per-broker public addressing and advertised listeners. Only if WireGuard proves flaky.                                          |
| Move Redpanda and Doris to Proxmox too                                                        | The long-term shape if Fly is being left, but it is a large migration of the system of record. Not on the critical path; revisit after M6 as its own decision.             |
| Keep projectors on Fly                                                                        | Rejected by the owner.                                                                                                                                                     |

What the projectors need from the network is small: Redpanda Kafka and registry, and R2 over the internet. They do not need Doris (the Doris feed goes through Redpanda; only the lag gate probes Doris) or Cassandra until those exist.

**Removing the Fly app definition.** `projectors/fly.toml` and the Fly-only notes go in one pull request at M2, after Coolify serves traffic: delete `projectors/fly.toml`; replace the Dockerfile's Fly-specific comments; update `projectors/README.md`, `docs/event-platform.md`, `docs/runbooks/phase1-resources.md` and `scripts/provision/phase1.sh` (the `nyuchi-projectors` rows); add `projectors/COOLIFY.md` with the settings; link the last commit that held `fly.toml` in the pull request. The empty Fly app `nyuchi-projectors` (status pending, no machines) is destroyed by the owner (`fly apps destroy nyuchi-projectors`, an owner action, not done by an agent).

### 3.5 Redpanda and Doris: where they run, size, security

- **Where.** Both stay on Fly `jnb` for now (owner direction; ledger, identity and monitoring are the ones moving). Moving them is an option, not a plan (section 7). Fly volumes are single-attached and do not move across hosts, so a host failure of a broker waits for Fly to reschedule it.
- **Redpanda sizing.** Three `shared-cpu-2x` 4 GB brokers, 20 GB volumes, about $108 a month, RF 3 (cluster refuses RF 3 on fewer than three brokers). One broker ("Lean A", about $36) means no replication: acceptable only if the R2 archive is already running, because the archive is then the only copy beyond the volume. **Verify which is deployed first** (M0).
- **Doris sizing.** FE `shared-cpu-2x` 4 GB, BE `shared-cpu-4x` 8 GB with a 50 GB volume, about $110 a month, replication 1. The README's own sizing: about 1.33 GB of HNSW for 250,000 articles, growing with the corpus. Before Phase 3 (news at scale) move to three BEs and three copies. A single BE with one copy means a lost volume is a rebuild from R2, so the archive and replay drill (below) must be real before any data of value goes in.
- **Security.** Kafka: SASL/SCRAM-SHA-256 with ACLs, one user per service with least privilege (`nyuchi_api`, `nyuchi_projectors`, a new `mcp_ro` read-only user, `ledger_relay`, `doris`). Registry: HTTP Basic. Admin API: superuser only, never from outside. **Plaintext SASL is acceptable only on the private network and over WireGuard**; any public or cross-network listener must be TLS. Doris: separate users (`analytics_ro`, `gateway_ro`, `loader`, admin), FE and BE private. R2 tokens one per bucket, object read and write on that bucket only. Passwords rotate on a schedule with the retire-and-replace process already in `phase1.sh`. No secret in repositories, no 1Password dependency in the runtime path (owner rule).
- **Personal data.** Events can carry actor ids and `entity.person` payloads, and the archive keeps everything forever. This conflicts with the Ubuntu principle that personal data stays on the user's device unless handled deliberately. Decide before `entity.person` topics are fed: either keep them off the log, or encrypt personal fields per subject and delete the key to forget (crypto-shredding). See section 7.
- **Retention.** Redpanda 30 days; compacted state topics keep the latest event per subject within that window only (open question 3 in the event-platform doc: a quiet subject's latest state then lives only in R2 and the views). DLQ 90 days. Feed topics 7 days. R2 archive forever; add bucket versioning or object lock so a bad deploy cannot overwrite history. Doris holds latest state, not history.

### 3.6 Schemas, contracts and versioning

Already good: one envelope, `<domain>.<entity>.<past tense verb>` types, per-topic envelope subject plus per-type payload subject, BACKWARD compatibility, `register.sh` that fails on an incompatible change, a model with a stale-generation check, and a vendored copy pinned by sha256. Gaps:

- **Registration must gate the API deploy**, not follow it: CI runs `register.sh` in compatibility-check mode against the live registry (read-only) on every schema pull request, and the API deploy depends on registration.
- **Rust types are generated, not hand-written**, from the `.avsc` files (a build step with a committed output and a check that fails if stale), so producer, consumer and registry cannot drift. Same pattern as the model's generated artefacts.
- **Contract tests across languages.** One golden set of encoded envelopes, produced by the Python publisher, decoded by Rust, and the reverse. Pins the Confluent wire format (magic byte, schema id) and the `payload_schema_id` handling.
- **Versioning rules written down:** payload changes are optional fields with defaults; a breaking change is a new event type (`.published.v2` is not allowed by the naming rule, so a new verb or entity); `version` in the envelope is the payload schema version; deprecations name a removal date and the consumers that must move.
- **Doris DDL follows the model** (generated, with the drift check), and the feed mapping `doris_feeds.yaml` is validated against both the model and the table DDL in CI.
- **The 16 topic catalogue is an API.** Adding a partition re-keys subjects and breaks per-subject order; so partitions are fixed at creation. A change request template for new topics (owner, schema, retention, consumers, personal-data review) belongs in the repository.

### 3.7 Observability

The monitoring app was destroyed on 2026-11-28 and its Proxmox replacement does not exist yet, so right now nothing watches Redpanda or Doris (**unverified**: Fly's managed Prometheus may still scrape the `[metrics]` endpoints). Minimum set, to exist before any feed is turned on:

- consumer group lag per topic and group, from Redpanda's metrics and from the data MCP;
- archiver: oldest unflushed event age, objects written, dead letters (`projectors_archiver_dead_letters_total`), R2 error rate;
- feed: transactions committed and aborted, Routine Load job state and lag (`SHOW ROUTINE LOAD`), rows per table, **freshness** (newest `occurred_at` per Doris table);
- Redpanda: under-replicated partitions, disk used per volume, request errors, leader elections;
- Doris: BE memory against `mem_limit`, tablet counts, compaction score, failed queries, backup age;
- the Phase 1 gate (`gate_lag.py`) as a scheduled synthetic check: one event in, all sinks within seconds.

Alerts on outcomes first (data fresh, archive caught up, replay verified), causes second. The single Rust data MCP exposes the same facts to people.

### 3.8 Backups and recovery

- **The R2 archive is the backup of the log.** Redpanda RF 3 is availability, not a backup. Verify with a **restore drill** every quarter: delete a scratch topic, replay from R2 into it, compare counts and checksums; rebuild a Doris table into `<table>_rebuild` and swap.
- **Doris:** enable the nightly `BACKUP` to R2 (`DORIS_BACKUP_AT`, currently commented out) and test a restore into a scratch cluster. The replay path is the second line.
- **Redpanda volumes:** no snapshot needed if the archive is current; keep the topic catalogue and ACLs as code so a cluster rebuild is a script.
- **The archive itself:** versioned bucket, a lifecycle rule that never expires, a second copy of the manifest, and a periodic integrity scan (gap detection is already in replay; run it on a schedule and alert on any `ReplayGapError`).
- **Recovery objectives to agree:** archive freshness (RPO), time to rebuild one Doris table from R2 (RTO), time to rebuild the whole of Doris. Measure them in the drill, then write them down.

## 4. Ordered build plan with milestones

Each milestone is a small number of pull requests, has an exit test, and does not require the next. Owner steps (creating Fly or Coolify resources, setting secrets, destroying apps) are marked and are never done by an agent.

| M   | Milestone                                | Work                                                                                                                                                                                                                                                                                 | Exit test                                                                                                                                                |
| --- | ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| M0  | **Know the truth**                       | Through the data MCP and `fly status` (read only): Redpanda broker count and RF, topics present, messages per topic, registry subjects, Doris tables and row counts, Routine Load jobs. Add the `mcp_ro` Redpanda user (owner step).                                                 | A one-page current-state table replaces every "unverified" in this plan.                                                                                 |
| M1  | **Observability first**                  | Scrape Redpanda and Doris metrics from the Proxmox monitoring stack (or Fly managed Prometheus as interim); lag, freshness and disk alerts; the gate as a scheduled check. No feed yet.                                                                                              | A drill alert fires: stop a consumer, lag alert in under 5 minutes; a Doris freshness alert fires on an empty table.                                     |
| M2  | **Projectors off Fly, archive on**       | Deploy the **Python** projectors to Coolify as a time-boxed bridge with only `archiver` and `gate_test` enabled; WireGuard from `gondor` to Fly; remove `projectors/fly.toml` and Fly-only docs (3.4). Owner: Coolify app, secrets, R2 bucket, `fly apps destroy nyuchi-projectors`. | Phase 1 gate (partial): one `platform.gate_test` event lands in R2 within seconds; replay lists it; restart of the container resumes without duplicates. |
| M3  | **Doris fills, news first**              | Fix issue #76 (JSON `payload` column in Routine Load); enable `doris_feed`; turn on Routine Load for `news.article_search`; run the #123 bridge to backfill. Enable the Doris nightly backup.                                                                                        | Row counts match `news.articles` public count within the freshness window; parity run (50 queries) per #58; second bridge run changes nothing.           |
| M4  | **Rust projectors, archiver and replay** | Build `projectors-core`, `projectors-kafka`, `archiver`, `replay` in Rust against golden files from the Python archiver; run in shadow to a scratch R2 prefix, then switch the Coolify app image; keep the Python image for rollback.                                                | Golden parity passes; a week of shadow with zero logical diffs; replay a day and rebuild a scratch topic identically.                                    |
| M5  | **Rust doris-feed and `doris rebuild`**  | Port the transactional feed and rebuild-and-swap; retire the Python projectors from Coolify.                                                                                                                                                                                         | Failure injection (kill mid-batch, abort transaction) yields no duplicate and no missing row in Doris; rebuild equals live table.                        |
| M6  | **Mongo change-stream reader (bounded)** | The Rust reader for named collections (news first), deterministic ids identical to the API's, resume token store, backfill command. Collections whose writers have moved to the API leave the reader.                                                                                | Same article through reader and through the API yields one event id and one Doris row; outage longer than the oplog window recovers by backfill.         |
| M7  | **Data MCP read interface**              | Redpanda and Doris tools in the single Rust data MCP, `data:read` only, personal fields masked: topics, lag, registry subjects, DLQ counts, sample messages (masked), Doris select-only, Routine Load state, freshness.                                                              | Every tool has a contract test with masking checks; no tool can produce, commit offsets, delete a topic or write Doris.                                  |
| M8  | **Remaining domains**                    | Places and entities on H3 cells (#59), events (#57), the other Routine Load tables, then Cassandra and graph read models **only if the owner still wants them** (section 7). Scale Doris to three BEs before news is the live search.                                                | Per vertical: parity test against the Atlas-backed endpoint; the vertical's gate in its runbook passes.                                                  |

Not on this list on purpose: removing any superseded directory, destroying any store, switching any reader off Mongo. Those need the owner's explicit decision per item.

## 5. Acceptance tests

- **T1 Gate.** One event written by the API reaches the R2 archive, every enabled sink and Doris within seconds; a replay rebuilds a scratch table.
- **T2 Exactly-once effect.** Replay the same day twice, kill the feed mid-transaction, restart a consumer after a crash between write and commit: every sink ends with the same rows and counts as a clean run.
- **T3 Idempotent ids.** The change-stream reader and the API, given the same document state, produce the same `event_id`; Doris holds one row.
- **T4 Ordering.** Events for one `subject_id` are applied in order; an older `occurred_at` never overwrites a newer one.
- **T5 Schema safety.** An incompatible Avro change fails CI before it can be registered; a Rust build fails if generated types are stale; Python-encoded events decode in Rust and the reverse.
- **T6 Dead letters.** A malformed record is archived raw, counted, does not block its partition; after the schema is registered, replay recovers it.
- **T7 Gaps.** Delete an archive object: replay refuses to continue (`ReplayGapError`) unless `--allow-gaps`; the scheduled integrity scan alerts.
- **T8 Recovery drill.** Restore one Doris table from R2 into a scratch table within the agreed RTO and compare with the live table; restore Doris from its R2 backup into a scratch cluster.
- **T9 Security.** No listener is reachable from the public internet; each service user can only do what its ACL says (negative tests: `nyuchi_projectors` cannot read other users' topics' ACLs, `mcp_ro` cannot produce or delete); no secret in the repository (scanner in CI).
- **T10 Observability.** Every alert in 3.7 fires in a drill and links to its runbook; freshness is visible per table.
- **T11 Rollback.** Switching the Coolify image back to the previous tag resumes from committed offsets without loss; the Python image still passes its tests.
- **T12 Capacity.** At twice the expected peak (events per second set from M0 numbers), lag stays below the alert threshold and the archiver's memory stays within its bound.

## 6. Risks

| Risk                                                                                           | Effect                                          | Mitigation                                                                                                          |
| ---------------------------------------------------------------------------------------------- | ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Current Redpanda and Doris state unknown (one broker or three; contents)                       | Plan built on wrong numbers                     | M0 first                                                                                                            |
| WireGuard link between `gondor` and Fly is a single path over a home uplink                    | Consumers stall during an outage (lag, no loss) | 30-day retention covers outages; lag alerts; move Redpanda to the same side if it recurs                            |
| Archive not running while Redpanda holds the only copy (30-day clock)                          | Permanent data loss for older events            | M2 before any event of value is produced; alert on archive freshness                                                |
| Doris single BE, one copy                                                                      | A volume failure loses the search tables        | Replay rebuild proven in T8; nightly backup enabled at M3; three BEs before news is live                            |
| Two sources for one fact (API events and change-stream events)                                 | Doubled or reordered rows                       | Deterministic ids, sequence column, T3 and T4                                                                       |
| Personal data forever in an immutable archive                                                  | Privacy and legal exposure                      | Decision in section 7 before any person topic is fed                                                                |
| A Rust rewrite drifts from the Python behaviour that has 44 test files of edge cases           | Silent data loss in replay or archive           | Golden files, shadow run, keep the Python image until a week of clean diffs                                         |
| Cassandra and JanusGraph do not exist; docs, projectors and the API's read clients assume them | Dead code, false confidence                     | Keep the workers off; decide in section 7 whether they are still wanted; do not build them speculatively            |
| Mongo moving to Proxmox changes the change-stream source                                       | Reader needs a replica set and oplog sizing     | Plan the reader against a replica set from the start; confirm the Proxmox Mongo design includes it                  |
| Debezium relay for the ledger restarts and re-emits                                            | Duplicate money events                          | Consumers dedupe on `event_id`; pay projectors tested for duplicate delivery before the ledger goes live            |
| Scope: one plan covering six stores                                                            | Nothing finishes                                | M2 and M3 deliver the owner's stated goal ("Doris needs to start working"); everything after is separately approved |
| Over-reliance on Fly for the system of record while other services leave                       | Two operational worlds                          | Revisit placement after M6 with real load and cost numbers                                                          |

## 7. Decisions the owner must make

1. **Interim Python or wait for Rust.** Deploy the existing Python projectors to Coolify now (recommended, time-boxed, only archiver and doris_feed) so the archive and Doris start working, or hold everything for the Rust build? The first gets data safe weeks earlier; the second avoids running Python in production at all.
2. **Projectors host.** Coolify on `gondor` (recommended) or a Proxmox LXC or VM; and whether two replicas must survive host failure (then a second host).
3. **Network to Fly.** WireGuard peer from `gondor` (recommended), a public TLS Redpanda listener, or move Redpanda (and then Doris) to Proxmox as a separate programme.
4. **Mongo to Redpanda.** Approve the bounded change-stream reader for news (and which collections after), alongside the API-first rule.
5. **Cassandra and JanusGraph.** Still wanted? The apps do not exist, three projectors and the API's read clients assume them. Options: build them as planned, defer them explicitly, or drop the read-model and graph projectors from scope. "Cassandra for later on" (owner, 2026-10-28) suggests defer; confirm.
6. **Personal data on the log.** Keep person topics off Redpanda, or build per-subject encryption with key deletion, before any `entity.person` event is produced; and the retention rule for the forever archive.
7. **Sizing and spend.** Redpanda: confirm three brokers (about $108 a month) versus one; Doris: three BEs before news is live; approve the amounts.
8. **Where the projectors' code lives.** `data-infra/projectors-rs` (recommended) or a new repository.
9. **Doris retire list.** Confirm the superseded directories (`analytics/doris`, `analytics/redpanda`, `analytics/flink`) stay in the repository, marked superseded, until the owner says otherwise.
10. **Monitoring home.** The Proxmox monitoring stack is the observability target for M1; confirm that, and that it may scrape Fly over the WireGuard link.
11. **Recovery objectives.** Agree RPO and RTO for the archive and for Doris once the T8 drill gives real numbers.
