# Performance Baseline — v1 Release Hardening

**Scope:** read-only measurement of the running local stack in `/Users/lohit/Developer/codasaurus` on branch `hardening/2026-11-29`. Observed HEAD at measurement time: `1d74f70` (`git rev-parse --short HEAD`), with uncommitted changes owned by another session (`codasaurus-frontend`, `tests/full_backend.rs`, untracked `docs/release-v1/`).
**Constraints honoured:** no `cargo`, no edits under `src/`, no writes to Postgres (only `SELECT`/`SHOW`/`EXPLAIN` — **no `ANALYZE`**), no app restart/rebuild. Only this file was written in the repo.
**Timestamps:** endpoint latency `2026-11-29T16:37:19Z` onward; DB/container measurements `~2026-11-29T16:38Z–16:41Z`.
**Headline:** the instance is effectively idle/empty. There is **no measured bottleneck**. One plan is flagged `INCONCLUSIVE` because the queue has 1 row; it is the first thing to re-measure under load, not a proven problem.

---

## Environment (raw output)

```
$ docker ps --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}'
NAMES                     STATUS                 PORTS
codasaurus-codasaurus-1   Up 3 hours (healthy)   0.0.0.0:3000->3000/tcp, [::]:3000->3000/tcp
codasaurus-redis-1        Up 3 hours (healthy)   127.0.0.1:6379->6379/tcp
codasaurus-test-redis     Up 3 hours             127.0.0.1:16379->6379/tcp
codasaurus-litellm-1      Up 3 hours (healthy)   4000/tcp
codasaurus-postgres-1     Up 3 hours (healthy)   127.0.0.1:55432->5432/tcp
```

```
$ docker compose port codasaurus 3000
0.0.0.0:3000
```

```
PostgreSQL 19.0 (Debian 19.0-1.pgdg13+1) on aarch64-unknown-linux-gnu, compiled by gcc (Debian 14.2.0-19) 14.2.0, 64-bit
```

App latency URL base: **`http://127.0.0.1:3000`** (host-published port 3000). Local `psql` to `127.0.0.1:55432` failed password auth, so all DB measurement used `docker compose exec -T postgres psql -U codasaurus -d codasaurus`.

---

## 1. Endpoint latency — 200 sequential requests each

Endpoints (exact URLs):
- `http://127.0.0.1:3000/health`
- `http://127.0.0.1:3000/health/ready`
- `http://127.0.0.1:3000/api/openapi.json` — the OpenAPI route (`src/api/openapi.rs:110`). `/api/docs` itself returns HTTP 303 (redirect to `/api/docs/`), so the JSON route was measured instead.
- `http://127.0.0.1:3000/api/setup/status` — unauthenticated `/api/*` route (public router, `src/api/mod.rs:65-70`; HTTP 200 confirmed).

`curl -w '%{time_total}'`, sequential, seconds → milliseconds. Percentiles are linear-interpolated over 200 sorted samples.

```
endpoint            n    p50_ms    p95_ms    p99_ms    max_ms   mean_ms
health            200     1.991     3.308     4.402    16.706     2.098
ready             200     2.109     3.268     4.010     6.732     2.155
openapi           200     1.860     2.981     3.813     6.348     1.981
setup_status      200     2.038     3.399     6.612    13.382     2.150
```

All 800 requests returned the expected status (200). `/health` and `/health/ready` both perform a DB ping and a 3-key config read (`src/serve.rs:474-507`), so ~2 ms is a real DB-touching path, not a pure liveness stub. Max outliers (16.7 ms, 13.4 ms) are single requests; no sustained tail was measured.

---

## 2. Database — schema size and hot tables (raw output)

```
=== row counts (exact) ===
       table_name       | rows
------------------------+-------
 review_jobs            |    1
 webhook_deliveries     |    2
 reviews                |    0
 review_comments        |    2
 repo_symbol_embeddings |    0
 repos                  |    1
 findings               |    0
(7 rows)
```

Zero is a valid result: `reviews`, `findings` and `repo_symbol_embeddings` are genuinely empty in this instance. There is no load to derive throughput or contention from.

```
=== sizes and index counts ===
       table_name       |    heap    | indexes |  total  | total_bytes | index_count
------------------------+------------+---------+---------+-------------+-------------
 findings               | 8192 bytes | 40 kB   | 48 kB   |       49152 |           5
 repo_symbol_embeddings | 8192 bytes | 1624 kB | 1632 kB |     1671167 |           3
 repos                  | 16 kB      | 96 kB   | 112 kB  |      114688 |           6
 review_comments        | 16 kB      | 16 kB   | 32 kB   |       32768 |           1
 review_jobs            | 24 kB      | 128 kB  | 152 kB  |      155648 |           8
 reviews                | 16 kB      | 112 kB  | 128 kB  |      131072 |           7
 webhook_deliveries     | 16 kB      | 32 kB   | 48 kB   |       49152 |           2
```

`repo_symbol_embeddings` has 1.6 MB of index on 8 kB of heap with 0 rows: the `ivfflat ... WITH (lists='100')` index (`idx_repo_symbol_embeddings_ivfflat`) has fixed structural overhead. This is the largest single index footprint in the database, but no query against it was observed (`idx_scan = 0` on all three indexes).

---

## 3. Query plans — `EXPLAIN (COSTS, BUFFERS, FORMAT TEXT)`, **not** `ANALYZE`

Bind values used in lieu of sqlx parameters: `$1 = 00000000-0000-0000-0000-000000000001`, `$2 = 600`, `$3 = 1`, `$4 = 'reviews'`; enqueue `$9 = 00000000-0000-4000-8000-000000000001`, `$7 = 'delivery-1'`, `$8 = 456`, `$4 = 123`. `EXPLAIN` without `ANALYZE` does not execute the statements; no rows were inserted or updated.

### Q1 — claim batch (`src/bot/queue.rs:244-271`)

```
                                                                                                                                QUERY PLAN
---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------
 Update on review_jobs  (cost=18.93..27.04 rows=1 width=141)
   CTE picked
     ->  Limit  (cost=18.77..18.78 rows=1 width=26)
           ->  LockRows  (cost=18.77..18.78 rows=1 width=26)
                 ->  Sort  (cost=18.77..18.77 rows=1 width=26)
                       Sort Key: review_jobs_1.priority, review_jobs_1.run_at, review_jobs_1.id
                       ->  Seq Scan on review_jobs review_jobs_1  (cost=0.00..18.75 rows=1 width=26)
                             Filter: ((queue_name = 'reviews'::text) AND (((status = 'pending'::text) AND (run_at <= now())) OR ((status = 'failed'::text) AND (run_at <= now())) OR ((status = 'running'::text) AND ((leased_until IS NULL) OR (leased_until < now())))))
   ->  Nested Loop  (cost=0.14..8.26 rows=1 width=141)
         ->  CTE Scan on picked  (cost=0.00..0.02 rows=1 width=44)
         ->  Index Scan using review_jobs_pkey on review_jobs  (cost=0.14..8.16 rows=1 width=50)
               Index Cond: (id = picked.id)
 Planning:
   Buffers: shared hit=386
(14 rows)
```

**Verdict: INCONCLUSIVE.** There *is* a sequential scan, but `review_jobs` holds exactly 1 row (24 kB heap), and the estimate (`rows=1`) matches reality — not wildly off and not a large table. The structural gap is real: the predicate is an `OR` across `pending`/`failed`/`running`, so the partial `idx_review_jobs_ready` (`WHERE status IN ('pending','failed')`) cannot satisfy it; `pg_stat_user_indexes` shows that index at `idx_scan = 0` over ~3 h uptime. At 1 row the seq scan is the cheapest plan, so this is a conditional `NEEDS-INDEX`, not a measured bottleneck.

### Q2 — enqueue CTE / `persist_job` (`src/bot/queue.rs:157-200`)

```
                                                        QUERY PLAN
--------------------------------------------------------------------------------------------------------------------------
 Result  (cost=9.37..9.38 rows=1 width=9)
   CTE active_installation
     ->  LockRows  (cost=0.15..8.18 rows=1 width=30)
           ->  Index Scan using github_installations_pkey on github_installations  (cost=0.15..8.17 rows=1 width=30)
                 Index Cond: (id = 123)
                 Filter: ((organization_id = '00000000-0000-4000-8000-000000000001'::uuid) AND (status = 'active'::text))
   CTE eligible
     ->  LockRows  (cost=0.00..1.06 rows=1 width=78)
           ->  Nested Loop  (cost=0.00..1.05 rows=1 width=78)
                 Join Filter: ((i.id = r.installation_id) AND (i.organization_id = r.organization_id))
                 ->  Seq Scan on repos r  (cost=0.00..1.01 rows=1 width=38)
                       Filter: (active AND (full_name = 'acme/widget'::text) AND (github_id = 456))
                 ->  CTE Scan on active_installation i  (cost=0.00..0.02 rows=1 width=72)
   CTE receipt
     ->  Insert on webhook_deliveries  (cost=0.00..0.02 rows=1 width=56)
           Conflict Resolution: NOTHING
           Conflict Arbiter Indexes: webhook_deliveries_pkey
           ->  CTE Scan on eligible  (cost=0.00..0.02 rows=1 width=56)
   CTE queued
     ->  Insert on review_jobs  (cost=0.04..0.06 rows=1 width=298)
           Conflict Resolution: UPDATE
           Conflict Arbiter Indexes: idx_review_jobs_repo_pr_sha
           InitPlan expr_1
             ->  CTE Scan on eligible eligible_1  (cost=0.00..0.02 rows=1 width=8)
           InitPlan exists_1
             ->  CTE Scan on receipt  (cost=0.00..0.02 rows=1 width=0)
           ->  Result  (cost=0.00..0.02 rows=1 width=298)
                 One-Time Filter: (InitPlan exists_1).col1
   InitPlan expr_2
     ->  CTE Scan on queued  (cost=0.00..0.02 rows=1 width=8)
   InitPlan exists_2
     ->  CTE Scan on eligible eligible_2  (cost=0.00..0.02 rows=1 width=0)
 Planning:
   Buffers: shared hit=197
(34 rows)
```

**Verdict: GOOD.** Installation lookup uses `github_installations_pkey`; both `ON CONFLICT` arms use their arbiter indexes (`webhook_deliveries_pkey`, `idx_review_jobs_repo_pr_sha`). The `repos` seq scan is a 1-row table. No missing index or bad estimate. Concurrency/idempotency under simultaneous deliveries was **not** measured (no load generated).

### Q3 — review lookup by id (`src/db/reviews.rs:152-155`)

```
                                               QUERY PLAN
-------------------------------------------------------------------------------------------------------------------
 Nested Loop  (cost=0.14..9.19 rows=1 width=352)
   Join Filter: (r.repo_id = repo.id)
   ->  Index Scan using reviews_organization_and_id_key on reviews r  (cost=0.14..8.16 rows=1 width=320)
         Index Cond: ((organization_id = '00000000-0000-4000-8000-000000000001'::uuid) AND (id = 1))
   ->  Seq Scan on repos repo  (cost=0.00..1.01 rows=1 width=56)
         Filter: (organization_id = '00000000-0000-4000-8000-000000000001'::uuid)
 Planning:
   Buffers: shared hit=377
(8 rows)
```

**Verdict: GOOD.** The tenant-scoped unique index on `(organization_id, id)` is used exactly as intended. The `repos` seq scan is on 1 row; at scale the join can use `repos_pkey` on `repo.id`, so no index addition is warranted from this measurement.

### Q4 — comment-slot lookup (`src/state.rs:61`)

```
                                                             QUERY PLAN
-------------------------------------------------------------------------------------------------------------------------------------
 Index Scan using review_comments_pkey on review_comments  (cost=0.15..8.17 rows=1 width=8)
   Index Cond: ((organization_id = '00000000-0000-4000-8000-000000000001'::uuid) AND (repo_pr = 'acme/widget/42:walkthrough'::text))
 Planning:
   Buffers: shared hit=27
(4 rows)
```

**Verdict: GOOD.** Composite primary key `(organization_id, repo_pr)` serves this exact predicate.

**Summary: 0 confirmed bad plans; 1 INCONCLUSIVE (Q1) with a named conditional index gap; 3 GOOD.** No plan had estimated rows wildly off from the measured cardinality, and no sequential scan hit a large table.

---

## 4. Index inventory vs queries (raw output)

```
=== indexes on review_jobs ===
 idx_review_jobs_dead             | CREATE INDEX idx_review_jobs_dead ON public.review_jobs USING btree (queue_name, status, updated_at) WHERE (status = 'dead'::text)
 idx_review_jobs_finished_updated | CREATE INDEX idx_review_jobs_finished_updated ON public.review_jobs USING btree (updated_at) WHERE (status = ANY (ARRAY['done'::text, 'failed'::text, 'superseded'::text]))
 idx_review_jobs_pending_created  | CREATE INDEX idx_review_jobs_pending_created ON public.review_jobs USING btree (created_at) WHERE (status = 'pending'::text)
 idx_review_jobs_ready            | CREATE INDEX idx_review_jobs_ready ON public.review_jobs USING btree (queue_name, priority, run_at, id) WHERE (status = ANY (ARRAY['pending'::text, 'failed'::text]))
 idx_review_jobs_repo_pr_sha      | CREATE UNIQUE INDEX idx_review_jobs_repo_pr_sha ON public.review_jobs USING btree (organization_id, COALESCE(('id:'::text || (repository_id)::text), ('name:'::text || repo)), pr_number, head_sha)
 idx_review_jobs_repository_id    | CREATE INDEX idx_review_jobs_repository_id ON public.review_jobs USING btree (repository_id) WHERE (repository_id IS NOT NULL)
 idx_review_jobs_running_updated  | CREATE INDEX idx_review_jobs_running_updated ON public.review_jobs USING btree (updated_at) WHERE (status = 'running'::text)
 review_jobs_pkey                 | CREATE UNIQUE INDEX review_jobs_pkey ON public.review_jobs USING btree (id)

=== indexes on review_comments ===
 review_comments_pkey | CREATE UNIQUE INDEX review_comments_pkey ON public.review_comments USING btree (organization_id, repo_pr)
```

Usage counters (since DB start; no stats reset recorded):

```
        table_name       |                           index_name                            | idx_scan | idx_tup_read | idx_tup_fetch
 repo_symbol_embeddings | idx_repo_symbol_embeddings_ivfflat                              |        0 |            0 |             0
 repo_symbol_embeddings | repo_symbol_embeddings_organization_id_repo_full_name_file__key |        0 |            0 |             0
 repo_symbol_embeddings | repo_symbol_embeddings_pkey                                     |        0 |            0 |             0
 review_comments        | review_comments_pkey                                            |       10 |            3 |             2
 review_jobs            | idx_review_jobs_dead                                            |        1 |            3 |             1
 review_jobs            | idx_review_jobs_finished_updated                                |      659 |            0 |             0
 review_jobs            | idx_review_jobs_pending_created                                 |        1 |            9 |             0
 review_jobs            | idx_review_jobs_ready                                           |        0 |            0 |             0
 review_jobs            | idx_review_jobs_repo_pr_sha                                     |       13 |           14 |             8
 review_jobs            | idx_review_jobs_repository_id                                   |        4 |            8 |             3
 review_jobs            | idx_review_jobs_running_updated                                 |       21 |           33 |            15
 review_jobs            | review_jobs_pkey                                                |       24 |           50 |            25
 reviews                | idx_reviews_created                                             |       27 |            0 |             0
 reviews                | idx_reviews_repo_created                                        |        0 |            0 |             0
 reviews                | idx_reviews_repo_pr_sha                                         |        2 |            1 |             0
 reviews                | idx_reviews_repo_status_created                                 |        5 |            6 |             4
 reviews                | idx_reviews_status_created                                      |        0 |            0 |             0
 reviews                | reviews_organization_and_id_key                                 |       13 |            7 |             3
 reviews                | reviews_pkey                                                    |        2 |            2 |             2
 webhook_deliveries     | idx_webhook_received_at                                         |      857 |            0 |             0
 webhook_deliveries     | webhook_deliveries_pkey                                         |        7 |            3 |             3
```

Mapping:

| Index | Query it serves |
|---|---|
| `review_jobs_pkey` | claim UPDATE join `id = picked.id` (Q1 plan); `SELECT ... FROM review_jobs WHERE id = $1` (`src/bot/queue.rs:638,648,783`); `replay_dead_job` (`:512`) |
| `idx_review_jobs_repo_pr_sha` | enqueue `ON CONFLICT` arbiter (Q2 plan); dedup on `(org, repo identity, pr, sha)` |
| `idx_review_jobs_ready` | **intended** for `claim_batch` ordering, but cannot serve the 3-status `OR`; `idx_scan = 0` |
| `idx_review_jobs_dead` | dead-job predicates; 1 historic scan |
| `idx_review_jobs_repository_id` | repository-scoped job cleanup/lookups; 4 historic scans |
| `idx_review_jobs_pending_created`, `idx_review_jobs_running_updated`, `idx_review_jobs_finished_updated` | status-scoped `updated_at`/`created_at` housekeeping; no current source query in `src/**` filters those predicates with that ordering, so these are retained legacy/maintenance indexes (historic scans are nonzero for two of them) |
| `review_comments_pkey` | comment-slot lookup (Q4 plan), tenant-scoped `(organization_id, repo_pr)` |
| `reviews_organization_and_id_key` | review-by-id (Q3 plan) |
| `idx_repo_symbol_embeddings_ivfflat` | semantic search — **0 scans**; no embedding queries ran during this measurement |

**Index no query can use / never used in the measured window:** `idx_review_jobs_ready` (0 scans despite being the dedicated claim index) and all three `repo_symbol_embeddings` indexes (0 scans, 0 rows). The legacy `idx_review_jobs_*_created/updated` indexes have no matching predicate in current source (`grep -rn 'review_jobs' src/ --include='*.rs'`), but historic scans show they were used earlier in this container's life; they are not proven dead.

---

## 5. Connection pool (raw output)

```
=== pg_stat_activity by state ===
 state  | count
--------+-------
 active |     1
 idle   |    14
        |     7
(3 rows)

=== pg_stat_activity total ===
 total_connections
-------------------
                22
```

```
SHOW max_connections;  ->  100
SHOW shared_buffers;   ->  128MB
```

22 of 100 connections used (14 idle app-side connections, 1 active measurement query, 7 background/null state). No pool exhaustion or connection wait was observed.

---

## 6. Container footprint (raw output)

```
$ docker stats --no-stream --format 'table {{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.MemPerc}}\t{{.NetIO}}\t{{.BlockIO}}' codasaurus-codasaurus-1 codasaurus-postgres-1
NAME                      CPU %     MEM USAGE / LIMIT   MEM %     NET I/O           BLOCK I/O
codasaurus-codasaurus-1   1.87%     9.945MiB / 1GiB     0.97%     8MB / 17.4MB      2.38GB / 0B
codasaurus-postgres-1     0.42%     191MiB / 5.852GiB   3.19%     34.5MB / 25.4MB   2.79GB / 564MB
```

**Idle baseline:** app ≈1.87 % CPU (lifetime average over ~3 h, not an instantaneous sample), ~9.9 MiB RSS of a 1 GiB limit; Postgres ≈0.42 % CPU, 191 MiB of 5.85 GiB. These are idle figures with only the 800 latency requests applied; they are not a load benchmark.

---

## 7. Queue health (raw output)

```
=== review_jobs by status ===
 status | count
--------+-------
 dead   |     1
(1 row)

=== oldest pending job ===
 id | status | created_at | run_at | age | run_at_age
----+--------+------------+--------+-----+------------
(0 rows)

=== dead-letter count ===
 dead_letter_count
-------------------
                 1

=== queue_name distribution / lease state ===
 queue_name | status | count
------------+--------+-------
 reviews    | dead   |     1
```

The single `review_jobs` row is dead-lettered; there are **zero** pending/running/failed jobs, so "oldest pending age" is not measurable. The queue is not doing work in this instance.

---

## Baseline table

| Metric | Value | How measured | Timestamp (UTC) |
|---|---|---|---|
| `/health` p50 / p95 / p99 / max | 1.991 / 3.308 / 4.402 / 16.706 ms | 200 sequential `curl -w '%{time_total}'` to `http://127.0.0.1:3000/health`, linear-interpolated percentiles | 2026-11-29T16:37:19Z |
| `/health/ready` p50 / p95 / p99 / max | 2.109 / 3.268 / 4.010 / 6.732 ms | same, `/health/ready` | 2026-11-29T16:37:19Z |
| `/api/openapi.json` p50 / p95 / p99 / max | 1.860 / 2.981 / 3.813 / 6.348 ms | same, `/api/openapi.json` | 2026-11-29T16:37:19Z |
| `/api/setup/status` p50 / p95 / p99 / max | 2.038 / 3.399 / 6.612 / 13.382 ms | same, unauthenticated `/api/setup/status` | 2026-11-29T16:37:19Z |
| `review_jobs` rows | 1 (all `dead`) | `SELECT count(*)` / `GROUP BY status` via `docker compose exec postgres psql` | ~2026-11-29T16:39Z |
| `webhook_deliveries` rows | 2 | exact `count(*)` | ~2026-11-29T16:39Z |
| `reviews` / `review_comments` rows | 0 / 2 | exact `count(*)` | ~2026-11-29T16:39Z |
| `repo_symbol_embeddings` rows | 0 | exact `count(*)` | ~2026-11-29T16:39Z |
| `review_jobs` total size | 152 kB (24 kB heap, 128 kB indexes, 8 indexes) | `pg_total_relation_size` / `pg_relation_size` / `pg_indexes_size` | ~2026-11-29T16:39Z |
| `repo_symbol_embeddings` total size | 1632 kB (8 kB heap, 1624 kB indexes) | same; largest index footprint, 0 rows | ~2026-11-29T16:39Z |
| Plans with confirmed bad shape | 0 (1 INCONCLUSIVE, 3 GOOD) | `EXPLAIN (COSTS, BUFFERS, FORMAT TEXT)`, no `ANALYZE` | ~2026-11-29T16:40Z |
| `pg_stat_activity` | 22 total: 1 active, 14 idle, 7 null-state | `SELECT state, count(*) FROM pg_stat_activity GROUP BY state` | ~2026-11-29T16:38Z |
| `max_connections` / `shared_buffers` | 100 / 128MB | `SHOW` | ~2026-11-29T16:38Z |
| App CPU / MEM (idle) | 1.87 % / 9.945 MiB of 1 GiB | `docker stats --no-stream` (lifetime average) | ~2026-11-29T16:39Z |
| Postgres CPU / MEM (idle) | 0.42 % / 191 MiB of 5.852 GiB | `docker stats --no-stream` (lifetime average) | ~2026-11-29T16:39Z |
| Oldest pending job age | not measurable (0 pending) | `SELECT ... WHERE status='pending' ORDER BY created_at LIMIT 5` → 0 rows | ~2026-11-29T16:39Z |

---

## What to optimize first — ranked by measured evidence

1. **Re-measure `claim_batch` with realistic `review_jobs` volume, then fix its index gap if the seq scan persists.** Measured evidence: Q1 is the only plan that scans `review_jobs` sequentially, despite 8 indexes; the dedicated `idx_review_jobs_ready` has `idx_scan = 0` over ~3 h uptime because the `pending`/`failed`/`running` `OR` makes its partial predicate unusable (`WHERE status IN ('pending','failed')`). Fix options once load exists: an index covering all three branches including `leased_until`, or splitting the running-lease reclaim into its own indexed query. **Not a measured bottleneck today** — the table has 1 row and the plan's `rows=1` estimate is correct, so the current seq scan is appropriate. Do not implement this on the strength of this baseline alone.
2. **Verify whether `repo_symbol_embeddings`'s 1.6 MB `ivfflat` index is intentional.** Measured: 1624 kB of index on an 8 kB heap, 0 rows, 0 index scans. If semantic indexing is disabled in this deployment it is pure footprint; if it is a prepared feature, leave it. No query performance is at stake here — only disk/memory footprint.
3. **Nothing else.** Q2/Q3/Q4 are index-supported, latency p99 is under 7 ms on all four endpoints, and the pool is at 22/100 connections. Adding indexes or changing queries from this idle baseline would be speculation.

**What could not be measured on this idle/empty instance:** throughput/saturation, concurrent enqueue contention or `ON CONFLICT` races, claim latency with a populated queue, oldest-pending age (0 pending), dead-letter rate over time, semantic/vector retrieval, LLM review path, and any p99 under load. "No data yet" is the honest finding for all of these.

---

## Reproducibility — exact commands

```bash
# Environment
docker ps --format 'table {{.Names}}\t{{.Status}}\t{{.Ports}}'
docker compose port codasaurus 3000
docker compose exec -T postgres psql -U codasaurus -d codasaurus -tAc 'SELECT version();'

# Latency: 200 sequential requests per endpoint, seconds -> ms via curl
BASE=http://127.0.0.1:3000
CURL=/usr/bin/curl
TMP=/private/var/folders/g9/0vx7hgvx6j14dnsbyk32dy2w0000gn/T/opencode/latency
mkdir -p "$TMP"
for spec in "health:/health" "ready:/health/ready" "openapi:/api/openapi.json" "setup_status:/api/setup/status"; do
  name=${spec%%:*}; path=${spec#*:}
  : > "$TMP/$name.txt"
  i=0
  while [ $i -lt 200 ]; do
    "$CURL" -s -o /dev/null -w '%{time_total}\n' "$BASE$path" >> "$TMP/$name.txt"
    i=$((i+1))
  done
done
python3 - "$TMP" <<'PY'
import sys, os
tmp = sys.argv[1]
def pct(v,p):
    k=(len(v)-1)*p; f=int(k); c=min(f+1,len(v)-1)
    return v[f]+(v[c]-v[f])*(k-f)
for name in ['health','ready','openapi','setup_status']:
    vals=sorted(float(x) for x in open(os.path.join(tmp,name+'.txt')) if x.strip())
    print(name, len(vals), *(round(pct(vals,p)*1000,3) for p in (.5,.95,.99)), round(vals[-1]*1000,3), round(sum(vals)/len(vals)*1000,3))
PY

# DB: counts, sizes, indexes, activity, queue health (SELECT/SHOW only)
docker compose exec -T postgres psql -U codasaurus -d codasaurus -P pager=off -f - <<'SQL'
SELECT 'review_jobs' AS t, count(*) FROM review_jobs
UNION ALL SELECT 'webhook_deliveries', count(*) FROM webhook_deliveries
UNION ALL SELECT 'reviews', count(*) FROM reviews
UNION ALL SELECT 'review_comments', count(*) FROM review_comments
UNION ALL SELECT 'repo_symbol_embeddings', count(*) FROM repo_symbol_embeddings;
SELECT c.relname, pg_size_pretty(pg_table_size(c.oid)), pg_size_pretty(pg_indexes_size(c.oid)),
       pg_size_pretty(pg_total_relation_size(c.oid)), pg_total_relation_size(c.oid),
       (SELECT count(*) FROM pg_index i WHERE i.indrelid=c.oid)
FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
WHERE n.nspname='public' AND c.relname IN ('review_jobs','review_comments','reviews','webhook_deliveries','repo_symbol_embeddings')
ORDER BY c.relname;
SELECT tablename, indexname, indexdef FROM pg_indexes WHERE schemaname='public' AND tablename IN ('review_jobs','review_comments');
SELECT relname, indexrelname, idx_scan, idx_tup_read, idx_tup_fetch FROM pg_stat_user_indexes
WHERE relname IN ('review_jobs','review_comments','reviews','webhook_deliveries','repo_symbol_embeddings') ORDER BY relname, indexrelname;
SELECT state, count(*) FROM pg_stat_activity GROUP BY state ORDER BY state;
SHOW max_connections; SHOW shared_buffers;
SELECT status, count(*) FROM review_jobs GROUP BY status ORDER BY status;
SELECT id, created_at, now()-created_at AS age FROM review_jobs WHERE status='pending' ORDER BY created_at LIMIT 5;
SELECT count(*) AS dead_letter_count FROM review_jobs WHERE status='dead';
SQL

# EXPLAIN only (no ANALYZE, no writes) — Q1 exact; Q2-Q4 use the SQL quoted verbatim in section 3
docker compose exec -T postgres psql -U codasaurus -d codasaurus -P pager=off -f - <<'SQL'
EXPLAIN (COSTS, BUFFERS, FORMAT TEXT)
WITH picked AS (
   SELECT id, status = 'running' AS reclaimed, attempts >= max_attempts AS exhausted
     FROM review_jobs
    WHERE queue_name = 'reviews'
      AND ((status = 'pending' AND run_at <= NOW())
        OR (status = 'failed' AND run_at <= NOW())
        OR (status = 'running' AND (leased_until IS NULL OR leased_until < NOW())))
    ORDER BY priority ASC, run_at ASC, id ASC
    FOR UPDATE SKIP LOCKED
    LIMIT 1
 )
 UPDATE review_jobs SET
   status = CASE WHEN picked.exhausted THEN 'dead' ELSE 'running' END,
   attempts = review_jobs.attempts + CASE WHEN picked.exhausted THEN 0 ELSE 1 END,
   lease_id = CASE WHEN picked.exhausted THEN NULL ELSE '00000000-0000-0000-0000-000000000001'::uuid END,
   leased_until = CASE WHEN picked.exhausted THEN NULL
                       ELSE NOW() + (600::bigint * INTERVAL '1 second') END,
   last_error = CASE
       WHEN picked.exhausted AND picked.reclaimed THEN 'lease expired on final attempt'
       WHEN picked.exhausted THEN COALESCE(review_jobs.last_error, 'attempt limit reached')
       ELSE review_jobs.last_error
   END,
   updated_at = NOW()
 FROM picked
 WHERE review_jobs.id = picked.id
 RETURNING review_jobs.id, repo, repository_id, pr_number, head_sha, installation_id, action,
           attempts, priority, max_attempts, lease_id::text, picked.reclaimed, review_jobs.organization_id::text;
SQL

# Container footprint
docker stats --no-stream --format 'table {{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.MemPerc}}\t{{.NetIO}}\t{{.BlockIO}}' codasaurus-codasaurus-1 codasaurus-postgres-1
```
