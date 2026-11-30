# Claim-query regression measurement — v1 release hardening

**Date:** 2026-11-29. **Branch:** `hardening/2026-11-29`. **Companion doc:** `PERFORMANCE.md` (read-only; unchanged).

**Constraints honoured:** no `cargo`, no edits under `src/`, no writes to any pre-existing database, only this file written in the repo. All data was created in a disposable database `codasaurus_perf_20261129_7f3a9c` on `127.0.0.1:55432`, which was dropped after measurement.

## 1. How the measurement was set up

1. Created the disposable DB and applied **all 44 files** in `migrations/*.sql` in filename order with `psql -1 -v ON_ERROR_STOP=1 -f` (one transaction per file, matching SQLx). **0 failures.** Migration `0034` requires a transaction (`LOCK TABLE`), which is why the first non-transactional attempt failed and was discarded with the database.
2. Verified exact schema parity with the live `codasaurus` DB: `review_jobs` has the same 19 columns and the same 8 indexes (including `idx_review_jobs_ready` with predicate `status IN ('pending','failed')`).
3. At each scale: `TRUNCATE ... CASCADE`, seed 500 `repos` rows to satisfy `review_jobs_organization_repository_fkey`, bulk-insert `review_jobs` with `generate_series`, then `ANALYZE review_jobs`.
4. Ran `EXPLAIN (ANALYZE, BUFFERS, FORMAT TEXT)` on the **verbatim** `claim_batch` SQL from `src/bot/queue.rs:244-271`, with `$1=00000000-0000-0000-0000-000000000001`, `$2=600`, `$3=1`, `$4='reviews'`. Each run was wrapped in `BEGIN; ... ROLLBACK;` so the `UPDATE` actually executes (real timing and buffers) but the data stays identical for all 5 runs at a scale.
5. Mean of **5 runs** per scale × variant is the primary number. A second confirmation batch of **10 runs** at 100k and 500k was added because sub-millisecond runs are noisy; it is reported separately.

The four variants:

| Label | Query | Index |
|---|---|---|
| `current` | verbatim `claim_batch` | shipped 8 indexes only |
| `a` / rewrite | two `LIMIT 1 FOR UPDATE SKIP LOCKED` CTEs (`status IN ('pending','failed')` / reclaimable `running`) joined by `UNION ALL` then re-ordered | shipped 8 indexes only |
| `b` / new index | verbatim `claim_batch` | + `idx_review_jobs_claim_ready` (DDL §5) |
| `c` / both | rewrite from `a` | + `idx_review_jobs_claim_ready` |

## 2. Data distribution (exact)

Deterministic by `i % 1000` over `generate_series(1, N)`; verified at N=500000 with `GROUP BY status, lease state`:

| `i % 1000` | status | lease | `run_at` | rows at 500k | share |
|---|---|---|---|---|---|
| 0–939 | `done` | `NULL` | past | 470,000 | 94.0 % |
| 940–959 | `pending` | `NULL` | `NOW() - ((i%3600)+1)s` → eligible now | 10,000 | 2.0 % |
| 960–979 | `failed` | `NULL` | `NOW() - ((i%3600)+1)s` → eligible now | 10,000 | 2.0 % |
| 980–998 | `running` | `NOW() + 600s` (future, **not** reclaimable) | future | 9,500 | 1.9 % |
| 999 | `running` | `NOW() - 10s` (expired, reclaimable) | future | 500 | 0.1 % |

Other columns: `queue_name='reviews'` and `priority=100` for every row; `max_attempts=5`; `attempts=1` for `running`, else 0; `repo='acme/repo-'||i%500`; `repository_id=(i%500)+1` (500 matching `repos` rows); fixed organization UUID. All pending/failed rows are immediately claimable, so eligible density is 4 % at every scale.

## 3. Results

Mean execution time in ms, **5 runs** per cell (the required primary measurement):

| scale | `current` | `a` rewrite | `b` new index | `c` both |
|---:|---:|---:|---:|---:|
| 1k | 0.452 | 0.732 | 0.650 | 0.923 |
| 10k | 0.581 | 0.695 | 0.886 | 1.066 |
| 100k | 2.829 | 1.566 | **0.432** | 8.539 |
| 500k | 14.008 | 3.104 | **0.216** | 7.400 |

Confirmation batch, 10 runs (same data and query):

| scale | `current` | `a` rewrite | `b` new index | `c` both |
|---:|---:|---:|---:|---:|
| 100k | 3.892 | 2.020 | **0.556** | 3.512 |
| 500k | 16.288 | 3.274 | **0.286** | 8.515 |

Combined 15-run means at the two large scales: 100k → current 3.538, rewrite 1.869, new index 0.515, both 5.188; 500k → current 15.528, rewrite 3.217, new index 0.263, both 8.143. The ranking `new index < rewrite < both < current` is stable across both batches; only sub-millisecond cells and the one 26 ms outlier in `c`@100k are noisy.

### Plan shape, cardinality and buffers (first run of the primary batch)

Per-node `Buffers: shared hit/read` summed over the plan (excluding `Planning:`).

| scale | variant | plan node(s) on `review_jobs` | est → actual rows (main scan) | shared hit / read | mean ms |
|---:|---|---|---|---:|---:|
| 1k | current | `BitmapOr` of `idx_review_jobs_pending_created`, `idx_review_jobs_ready`, `idx_review_jobs_running_updated` → `Bitmap Heap Scan` → `Sort` | 58 → 41 | 213 / 0 | 0.452 |
| 1k | rewrite | `Index Scan idx_review_jobs_ready` + `Index Scan idx_review_jobs_running_updated` | 39 → 1, 20 → 1 | 268 / 0 | 0.732 |
| 1k | new index | `Index Scan idx_review_jobs_claim_ready` | 58 → 1 | 62 / 6 | 0.650 |
| 1k | both | `Index Scan idx_review_jobs_ready` + `Index Scan idx_review_jobs_claim_ready` | 39 → 1, 58 → 1 | 288 / 0 | 0.923 |
| 10k | current | same `BitmapOr` → `Bitmap Heap Scan` | 574 → 410 | 400 / 0 | 0.581 |
| 10k | rewrite | `idx_review_jobs_ready` + `Bitmap Heap Scan` via `idx_review_jobs_running_updated` | 390 → 1, 196 → 10 | 412 / 0 | 0.695 |
| 10k | new index | `Index Scan idx_review_jobs_claim_ready` | 574 → 1 | 63 / 12 | 0.886 |
| 10k | both | `idx_review_jobs_ready` + `idx_review_jobs_claim_ready` | 390 → 1, 196 → 1 | 1134 / 22 | 1.066 |
| 100k | current | `BitmapOr` → `Bitmap Heap Scan` (`Heap Blocks: exact=246`, 1900 rows removed by filter) → `Sort` (385 kB) | 5701 → 4100 | 2309 / 0 | 2.829 |
| 100k | rewrite | `idx_review_jobs_ready` + `Bitmap Heap Scan` via `idx_review_jobs_running_updated` | 3898 → 1, 1915 → 100 | 2051 / 0 | 1.566 |
| 100k | new index | `Index Scan idx_review_jobs_claim_ready`, `Index Cond: queue_name='reviews'` | 5701 → 1 | 65 / 12 | 0.432 |
| 100k | both | `idx_review_jobs_ready` + `idx_review_jobs_claim_ready` (running branch: **4627 rows removed by filter**) | 3898 → 1, 1915 → 1 | 51175 / 297 | 8.539 |
| 500k | current | `BitmapOr` → `Bitmap Heap Scan` → `Sort` | 28261 → 20500 | 9895 / 706 | 14.008 |
| 500k | rewrite | `idx_review_jobs_ready` + `Bitmap Heap Scan` via `idx_review_jobs_running_updated` | 19059 → 1, 9752 → 500 | 9105 / 0 | 3.104 |
| 500k | new index | `Index Scan idx_review_jobs_claim_ready` | 28261 → 1 | 71 / 18 | 0.216 |
| 500k | both | `idx_review_jobs_ready` + `idx_review_jobs_claim_ready` (running branch scans 9752 entries) | 19059 → 1, 9752 → 1 | 255198 / 1529 | 7.400 |

**No `Seq Scan` occurred at any scale once `ANALYZE` had run.** This corrects the premise inherited from `PERFORMANCE.md`: that observation was made on a 1-row table with a cost-only `EXPLAIN`. With realistic statistics the planner expands the `OR` into a `BitmapOr` of three existing partial indexes, so `idx_review_jobs_ready` *is* used (as a bitmap index scan). The structural gap is still real — the 4 % eligible rows are materialised into a bitmap, heap-fetched and fully sorted before `LIMIT 1`, which is what scales linearly.

The new index wins because its columns `(queue_name, priority, run_at, id)` satisfy the `ORDER BY` directly: the scan starts at the lowest `run_at` and stops after one tuple. The rewrite helps because each `LIMIT 1` branch can short-circuit, but it still has to evaluate the running branch. **Combining them is counterproductive**: with the new index present, the running branch picks an ordered `idx_review_jobs_claim_ready` scan and walks thousands of index entries to find the rare expired lease (4,627 rows removed by filter and ~4,660 buffer hits in the running branch at 100k; 255k total shared hits at 500k).

## 4. Verdict and crossover

**Verdict: NEW INDEX (`b`).** Keep the query verbatim; add one index (§5). Do not apply the `UNION ALL` rewrite on its own when the index exists — `both` is 15–30× slower than `b` at 500k.

- The current query **does not reach ~50 ms at any tested scale**: 14.0–16.3 ms mean at 500k.
- Linear extrapolation of the combined 15-run current-query means (3.538 ms @100k, 15.528 ms @500k; ~0.00003 ms/row) puts the 50 ms crossover at **~1.65 M rows**; the first 5-run batch alone gives ~1.79 M. This is an extrapolation, not a measurement — it assumes the same 4 % eligible density and cache behaviour.
- So the current query is not a latency emergency at any plausible v1 queue depth, but at 500k it is already ~60× slower than the indexed plan for a near-zero write cost. `KEEP CURRENT` is defensible below ~100k (absolute cost ≈3 ms); above that the index pays for itself.

## 5. Exact DDL if the change is made

```sql
CREATE INDEX IF NOT EXISTS idx_review_jobs_claim_ready
    ON review_jobs (queue_name, priority, run_at, id)
 WHERE status IN ('pending', 'failed', 'running');
```

Rationale: the predicate must include `running` so the planner can satisfy the whole three-status `OR` with one ordered scan; `run_at <= NOW()` cannot go in a partial-index predicate (`NOW()` is not immutable) and is handled as a filter on the indexed `run_at` column. Note this index is a near-superset of the existing `idx_review_jobs_ready` (same columns, narrower predicate). **Not measured:** replacing/widening `idx_review_jobs_ready` instead of adding a ninth index would avoid the duplication and should yield the same plan, but that variant was outside the requested experiment, so the recommendation is the measured `CREATE INDEX` above.

No query change is recommended; the `a` SQL is not reproduced here.

## 6. Write cost of the proposed index

Two tables created with `CREATE TABLE ... (LIKE review_jobs INCLUDING ALL)` — i.e. the same 8 shipped indexes and constraints — one with the candidate index added, one without. The same 10k-row generator was inserted into each after `TRUNCATE`, alternating order, **15 runs each**:

| table | mean ms | median ms | min / max ms |
|---|---:|---:|---:|
| without candidate index | 69.901 | 64.203 | 55.835 / 91.796 |
| with candidate index | 69.665 | 63.508 | 55.056 / 107.443 |

**Delta: −0.236 ms mean (−0.3 %), i.e. no measurable wall-time cost**; run-to-run noise is ±20 ms. The index does add work per row — roughly +1,050 `shared hit` buffers per 10k inserts (101,074 → 102,124) and +6 `dirtied`/`written` — but it is dwarfed by the cost of the 8 existing indexes and WAL. The one-time `CREATE INDEX` build time was not separately timed.

## 7. Limits of this measurement

- All rows had `queue_name='reviews'` and `priority=100`; a mixed workload or non-constant priority would change eligible density and sort behaviour.
- Fresh `ANALYZE` at every scale, warm shared buffers, single connection, no concurrent claims. Contention under `FOR UPDATE SKIP LOCKED` was not measured.
- 0.1 % expired leases is an assumption; the `both` variant's poor showing is specifically caused by rare reclaimable rows combined with the new index's `run_at` ordering. A different expired-lease rate would change that number.
- `EXPLAIN ANALYZE` timings include the `UPDATE` and its WAL work but exclude the enclosing `ROLLBACK`.
- No code was changed; this is a measurement only. The disposable database was dropped.
