# Feature Status Report — AI Native Airline Inventory (RBD-less)

**Date:** 2026-12-10, updated 2026-12-11 after iterations N1–N3e · **Sources:** `prd/airline_rbd_less_inventory_prd.md` (v2.0), `.kilo/plans/1796742758153-prd-refinement-rbd-less-inventory.md`, `analysis/requirements_inventory.md`, `analysis/decision_log.md` (Q1–Q27, DD-01…DD-10)

---

## 0. Verification status — read this first

**Nothing in this report is runtime-verified.** As of this writing:

| Check | Result (real, observed) |
|---|---|
| `./run.sh verify` (cargo build + test) | **Never run** — no `analysis/build_output.txt` or `analysis/test_output.txt` exists |
| Backend on host ports 8080–8084 | **Not running** — Playwright `http://localhost:8080/healthz` → `net::ERR_CONNECTION_REFUSED` (re-confirmed 2026-12-10) |
| Binaries on disk | **Stale** — `target/debug/inventory-service` dated Dec 9 22:00, predates all iteration-0 fixes |
| Frontend | **Does not exist** — the Leptos SPA is iteration N12; there is no `frontend/`, `web/`, or `ui/` directory in the repo |
| Playwright E2E | **Blocked** — cannot verify a frontend that doesn't exist yet, against a backend that isn't running, with code that has never compiled in this workspace |

**Update 2026-12-11:** iterations N1–N3e have been implemented since the first version of this report — migration 0006 + deterministic seed loader (N1), flights CRUD + equipment swap (N2), Q26=A matcher flip + typed attribute values end-to-end, Redis-backed holds + confirm/release (N3a–c), ancillary count caps (N3d, Q27=A), and attribute inheritance + compatibility in product-service (N3e, DD-03). Every status flip below is at the "code written, unit/conformance tests exist, **zero runtime evidence**" level — `./run.sh verify` has still never been run, so nothing below is compile-verified either.

Status legend used below:

- **Impl\*** — implemented in workspace code (memory and/or Postgres store), unit tests exist in code, **zero runtime evidence** yet
- **Partial** — some layers exist; specific gaps named per row
- **Gap** — not started (or explicitly owned by a later iteration in the build graph)
- **Boundary** — out of MVP scope by PRD/decision; nothing to build (recorded so nothing is silently dropped)

"Owner" = the iteration in `analysis/dependency_graph.md` that completes the row.

---

## 1. Scoreboard by feature group

| Group | FRs | Impl\* | Partial | Gap | Boundary | Owner iteration(s) |
|---|---|---|---|---|---|---|
| 1. Product Catalog (FR-PRT) | 13 | 6 | 5 | 1 | 1 | N12 (backend complete: N1–N3e) |
| 2. Inventory / Model C (FR-INV) | 12 | 7 | 4 | 1 | 0 | N4, N5, N6, N12 |
| 3. Rules Engine (FR-RUL) | 10 | 3 | 1 | 4 | 1 (2 rows) | N5, N12 |
| 4. O&D Control (FR-OD) | 9 | 0 | 3 | 5 | 1 | N4 (allocation API slice complete: job-10) |
| 5. Holds & Lifecycle (FR-HLD) | 14 | 8 | 3 | 2 | 1 | N7, N8, N12 |
| 6. Offers (FR-OFR) | 12 | 2 | 4 | 5 | 0 | N6, N12 |
| 7. Orders (FR-ORD) | 10 | 2 | 2 | 6 | 0 | N7, N12 |
| 8. RM & Forecasting (FR-RM) | 12 | 0 | 1 | 9 | 1 (+2 ambiguous) | N11 |
| 9. Guardrails (FR-GRD) | 11 | 2 | 6 | 3 | 0 | N11 |
| 10. Flights (FR-FLT) | 6 | 3 | 2 | 1 | 0 | N8, N12 (backend complete: N1–N2) |
| 11. Auth/RBAC/Shell (FR-AUT) | 8 | 0 | 0 | 8 | 0 | N9, N10, N12 |
| 12. Gateway & Platform (FR-API) | 7 | 0 | 1 | 4 | 2 | N9, N8 |
| 13. Events (FR-EVT) | 3 | 0 | 0 | 3 | 0 | N8, N1 |
| 14. AI/ML (FR-ML) | 6 | 0 | 0 | 6 | 0 | N11 |
| 15. Agent Platform (FR-AGT) | 12 | 0 | 1 | 11 | 0 | Phase 2 (P1–P4) |
| 16. Frontend (FR-FE) | 6 | 0 | 0 | 6 | 0 | N12 |
| 17. Security (FR-SEC) | 5 | 0 | 0 | 4 | 1 | N9, N13, P3 |
| 18. NFRs | 15 | 0 | 3 | 10 | 2 | N13, N14, Q-decisions |

---

## 2. Product Catalog (FR-PRT) — PRD §3.1, §4.6.2

Iteration-0 change: **migration 0005 landed** (`products.lifecycle` TEXT with draft/active/deprecated/retired, backfilled from `is_active`, column dropped) — this fixes the runtime-fatal mismatch where product-service code wrote `lifecycle` against a boolean `is_active` column (Q19). `openapi.yaml` Product schema updated to match. `postgres.rs` fully rewritten (explicit column lists, fixed-slot list filters, 23505→typed errors, `sqlx::migrate!`). N1 change: migration 0006 seeded reference data (7 attribute definitions a01–a07, 4 fares f101–f104, 5 ancillaries b001–b005, 2 compatibility anchors). N3e change: `attribute_overrides` + `attribute_compatibility` service logic landed (DD-03) — see FR-PRT-09/10.

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-PRT-01 | Fare brands + attribute definitions | MVP | Partial | category enum (Fare/Ancillary/Bundle/Service) exists; 4 fares seeded (f101–f104) carrying `fare_type` attribute values; explicit brand-hierarchy modeling still open | N12 |
| FR-PRT-02 | Ancillary product catalog | MVP | Impl\* | 5 ancillaries seeded (b001–b005 with capacity caps 40/60/80/20/100 per Q27=A); ancillary CRUD via product API | — |
| FR-PRT-03 | Count-based ancillary capacity records | MVP | Impl\* | `ancillary_cap` record_type (migration 0006, DD-02) + N3d implementation: per flight × cabin × product caps, eager opening (seed + API-created flights), consume/restore, never in seat ledgers; 15-case conformance; **unverified** | — |
| FR-PRT-04 | Seat categories only (no seat maps) | MVP | Boundary | correctly excluded (D4); P2+ with DCS | — |
| FR-PRT-05 | Bundles with pricing rules | MVP | Partial | Bundle category exists; bundle composition rules not modeled | N6 |
| FR-PRT-06 | Products reference pricing rules | MVP | Partial | rules-service exists; no product→rule linkage | N6 |
| FR-PRT-07 | Lifecycle draft→…→retire + versioning + audit | MVP | Partial | 4 stored states + transition matrix + optimistic version consistent (migration 0005 + rewritten store); `audit_log` + row-change triggers landed in 0006 (Q9) — audit service `GET /v1/audit` is N8; **workflow gates (review/approve/publish) missing** | N8, N11 |
| FR-PRT-08 | Attribute-based modeling | MVP | Impl\* | attributes table + CRUD + 7 seeded attribute definitions (a01–a07, migration 0006) | — |
| FR-PRT-09 | Attribute inheritance (network←route←flight) | MVP | Impl\* | N3e: `attribute_overrides` CRUD + `/v1/attribute-overrides/resolve` (flight ← route ← network merge, explicit scope refs, per-attribute provenance for the FR-PRT-13 display); memory + PG stores; conformance + router tests; **unverified** | N12 (display UI) |
| FR-PRT-10 | Attribute compatibility rules | MVP | Impl\* | N3e: `attribute_compatibility` CRUD + `/v1/attribute-compatibility/check` (open-world matrix, AND over matching rules, native typed-value matching per Q26=A); offer assembly consumes it in N6; **unverified** | N6 (consumption) |
| FR-PRT-11 | Dynamic attributes from customer context | MVP | Gap | Customer entity landed N1 (Q15); calculation logic later | N6 |
| FR-PRT-12 | Catalog API /v1/products CRUD | MVP | Impl\* | product-service complete (memory + PG); DD-07 errors; **unverified** | — |
| FR-PRT-13 | Catalog screen | MVP | Gap | no frontend; backend provenance endpoint ready (N3e resolve) | N12 |

## 3. Inventory Control — Model C (FR-INV) — PRD §3.2

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-INV-01 | Physical capacity per leg, no RBD buckets | MVP | Impl\* | inventory-core + migration 0001; 17+ core tests in code | — |
| FR-INV-02 | Attribute buckets + cabin overflow pool | MVP | Impl\* | RecordType Bucket/Pool; one pool per cabin enforced | — |
| FR-INV-03 | Pool is independent record | MVP | Impl\* | own blocked/hold counters | — |
| FR-INV-04 | Σ buckets + pool ≤ cabin_total on every write | MVP | Impl\* | core logic + DB CHECK + optimistic locking in PG store | — |
| FR-INV-05 | Zero RBD codes anywhere | MVP | Impl\* | satisfied (D11) | — |
| FR-INV-06 | Availability evaluates attribute rules | MVP | Partial | matcher flipped to PRD D5 direction (Q26=A, N3a/b: demand ⊆ bucket, most-specific-first, pool last); typed attribute values end-to-end (N3b); availability queries still take no per-leg attribute demand (holds do); **no rule evaluation** | N5 |
| FR-INV-07 | Hierarchical fallback matching | MVP | Impl\* | `CabinLedger::matched_records` + tests | — |
| FR-INV-08 | O&D-aware availability (min across legs) | MVP | Partial | min-across-legs implemented; `od_constrained_available` always None — OD_Allocation not applied | N4 |
| FR-INV-09 | Real-time recalculation | MVP | Partial | compute-on-read satisfies it; no event publication | N8 |
| FR-INV-10 | POST /v1/inventory/availability | MVP | Impl\* | memory + PG stores | — |
| FR-INV-11 | Inventory screen (grid, holds, WS) | MVP | Gap | no frontend; no WS layer | N12, N8 |
| FR-INV-12 | Ancillary count records consumed on sale | MVP | Partial | N3d: consume/restore + list API implemented and conformance-tested (Q27=A); **sale-side consumption wired into offer accept / order flow is N6/N7** | N6, N7 |

## 4. Rules Engine (FR-RUL) — PRD §3.2.3

Iteration-0 change: `list_rules` fixed-slot SQL (old dynamic `$n` bound only limit/offset — filters were dead); `guard_action_domains` prevents `Rule::new`'s `assert_eq!` from panicking a worker (returns 422 `schema_validation_failed`); `effective_to` no longer silently cleared on partial update.

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-RUL-01 | One engine, inventory + pricing domains | MVP | Impl\* | RuleDomain enum; single rules-service | — |
| FR-RUL-02 | Typed evaluator over JSONB rules | MVP | Partial | **evaluator has bugs**: Cabin/OdPair/Segment/Channel conditions self-compare (always true); TimeWindow mismatch; `matches_scope` stub | N5 (TODO markers in code) |
| FR-RUL-03 | Condition vocabulary | MVP | Impl\* | all PRD fields + AttributeCombination | — |
| FR-RUL-04 | Action vocabulary | MVP | Impl\* | open/close/modify_allocation/set_capacity_cap; pricing actions | — |
| FR-RUL-05 | Priority + conflict resolution | MVP | Impl\* | priority-desc first-match-wins per Q18; save-time conflict detection **still to build** | N5 |
| FR-RUL-06 | JSON-Schema validation on save | MVP | Partial | **nested-vs-flat shape mismatch vs serde tagged repr — validator can reject well-formed rules** (TODO(N5) in both stores) | N5 |
| FR-RUL-07 | Rule preview / impact analysis | MVP | Gap | stub: empty affected_flights/od_pairs, zeroed impact estimate | N4, N5 |
| FR-RUL-08 | Custom DSL | P2+ | Boundary | — | — |
| FR-RUL-09 | Rules API /v1/rules CRUD + validate | MVP | Impl\* | complete incl. validate endpoint; PG store repaired this iteration | — |
| FR-RUL-10 | Rules screen | MVP | Gap | no frontend | N12 |

## 5. O&D Control Layer (FR-OD) — PRD §3.2.4

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-OD-01 | OD_Pair / OD_Allocation model | MVP | Partial\* | tables in migration 0003; allocation management API + constrained availability implemented (job-10 slice); nesting semantics not enforced, no pair CRUD | N4 |
| FR-OD-02 | O&D availability = min constrained across legs | MVP | Partial\* | per-leg `od_constrained_available` = min(sellable, in-effect limit) implemented; `itinerary_available` remains min of unconstrained legs (full ADR formula deferred) | N4 |
| FR-OD-03 | Connecting booking decrements all legs atomically | MVP | Partial | atomic multi-leg sell/hold implemented + tested in core; not exercised via order flow | N6, N7 |
| FR-OD-04 | Servicing adjusts all legs atomically | MVP | Gap | order servicing missing | N7 |
| FR-OD-05 | RM limits editor (UI + API, effective dates) | MVP | Gap | — | N4, N12 |
| FR-OD-06 | AI limit recommendations under guardrails | MVP | Gap | no AI service (Q: one autonomy model per D19/DD-01) | N11 |
| FR-OD-07 | Network-flow optimizer | P2+ | Boundary | — | — |
| FR-OD-08 | /v1/od/allocations API | MVP | Impl\* | GET/POST /v1/od/allocations + GET/PUT /{id} implemented on both backends (optimistic locking, duplicate-window 409); RM UI + AI recommendations still open | N4 |
| FR-OD-09 | Approval-only tightening = config change | MVP | Impl\* | design constraint honored: guardrail scope model to gain `od_pair` (DD-01) in migration 0006 | N1 |

## 6. Inventory Lifecycle & Seat Holds (FR-HLD) — PRD §3.2.5

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-HLD-01 | Deterministic seed fixtures | MVP | Impl\* | N1: loader wired — inventory-service `connect()` loads `fixtures/seed-network.json` deterministically (UUIDv5 ids, 2880 flights / 18720 records / 16 O&D pairs, Σ-invariants unit-tested, batched inserts in one tx); `run.sh seed` asserts the fixture flight (176 Y seats); legacy demo flights kept for continuity; **unverified** | — |
| FR-HLD-02 | Flight CRUD UI | MVP | Gap | — | N2, N12 |
| FR-HLD-03 | External schedule import (ERPSpec/OAG) | P2+ | Boundary | — | — |
| FR-HLD-04 | Opening window 330–365 days | MVP | Impl\* | advisory metadata per DD-05; MVP seeds all scheduled flights | — |
| FR-HLD-05 | Holds: 20-min TTL, auto-release | MVP | Impl\* | create/expire/confirm/release in core + API; TTL default 20 (Q13); Redis TTL key wired (N3c, Q5): PG row is the durable record, Redis mirror best-effort with native TTL, startup sweeper reconciles stragglers; unknown hold → 404 `hold_not_found` | — |
| FR-HLD-06 | Redis-backed holds + PG durable record | MVP | Impl\* | N3c: `HoldCache` mirrors active holds into Redis (REDIS_URL); degrades gracefully to PG-only when Redis unreachable — cache ops never fail a request, PG stays authoritative; **unverified** | — |
| FR-HLD-07 | hold→confirm→ticket transitions | MVP | Partial | N3c: confirm promotes hold→confirmed (sellable availability unchanged), release returns seats; **ticket transition needs order flow** | N7 |
| FR-HLD-08 | Continuous recalculation | MVP | Impl\* | compute-on-read | — |
| FR-HLD-09 | Flight closure (departure + buffer) | MVP | Partial | Q16 decided: 6h buffer, close-out; code missing | N8 |
| FR-HLD-10 | Post-flight reconciliation | MVP | Partial | Q16 decided (per-flight×cabin reconciliation record); table + code in migration 0006 / N8 | N1, N8 |
| FR-HLD-11 | No overbooking; floor invariant | MVP | Impl\* | oversell → 409 `conflict`; tested | — |
| FR-HLD-12 | /v1/holds API | MVP | Impl\* | GET/POST/create, GET/{id}, list w/ status filter | — |
| FR-HLD-13 | Equipment swap re-derives capacities | MVP | Impl\* | N2: shared planner (PUT + swap) — pool resize / cabin open / cabin removal, BR-01 invariant re-derived, infeasible swaps rejected 422 with violations and no partial writes; wizard UI is N12 | — |
| FR-HLD-14 | Schedule change → recalc + notify orders | MVP | Gap | Q17 decided (flight.schedule.changed event, Notification Service); code missing | N8 |

## 7. Offer Management (FR-OFR) — PRD §3.3

State note: offer-service now compiles-level-complete as a skeleton (routes: `/v1/offers` GET/POST, `/v1/offers/{id}`, `/price`, `/accept`; DD-07 errors; health routes) — the survey's "non-compiling stub" is stale. Pricing/hold internals are the known gap (TODO(N6)).

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-OFR-01 | Real-time offer assembly incl. O&D limits | MVP | Partial | assembly skeleton exists; no O&D limit consumption | N4, N6 |
| FR-OFR-02 | Dynamic bundling from customer context | MVP | Gap | needs Customer (N1) + catalog linkage | N6 |
| FR-OFR-03 | AI personalization score | MVP (baseline) | Partial | `ai_personalization_score` field exists; Q8 decided baseline deterministic scorer — model lives in N11 | N11 |
| FR-OFR-04 | Validity window | MVP | Impl\* | `validity_expires_at`; 20-min default per Q13 | — |
| FR-OFR-05 | Rule-based pricing | MVP | Gap | **`price_offer` performs no rule evaluation; components priced 0.0** | N6 (+N5 evaluator) |
| FR-OFR-06 | Ancillary pricing rules | MVP | Gap | — | N6 |
| FR-OFR-07 | Tax & fee calculation | MVP | Gap | Q14 decided (seeded deterministic schedule, itemized lines); `taxes_fees` in migration 0006 | N1, N6 |
| FR-OFR-08 | Single base currency USD | MVP | Impl\* | Q12 decided; currency columns retained | — |
| FR-OFR-09 | Offer lifecycle states | MVP | Impl\* | Draft/Active/Accepted/Expired/Revoked in offer-core; expiry sweeper missing | N8 |
| FR-OFR-10 | Accept → hold → convert | MVP | Partial | **accept inserts schema-valid `seat_holds` rows only — does not call inventory-service for a real hold, does not write `seat_hold_legs`** (TODO(N6)) | N6 |
| FR-OFR-11 | Offers API | MVP | Impl\* | all contract routes wired; unverified | — |
| FR-OFR-12 | 5-step offer construction screen | MVP | Gap | no frontend | N12 |

## 8. Order Management (FR-ORD) — PRD §3.4

State note: order-service now has full route surface (`/v1/orders` GET/POST, `/v1/orders/{id}` GET/PUT, `/v1/payments/mock/authorize` POST) with handlers + store — the survey's "only api.rs" is stale.

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-ORD-01 | Convert accepted offer → order, confirm hold | MVP | Partial | create_order exists; hold-confirm linkage to inventory-service not wired end-to-end | N6, N7 |
| FR-ORD-02 | ONE Order semantic record + CI validation | MVP | Partial | orders table exists; no OrderItem/OrderOffer decomposition; DD-10 CI schema validation not built | N7, N14 |
| FR-ORD-03 | Passengers, mock payment, ticketing | MVP | Partial | passengers table + types + mock authorize endpoint exist; ticketing transition unverified | N7 |
| FR-ORD-04 | EMD-style ancillary line items | MVP | Gap | not modeled (EMD issuance itself is a stated boundary) | N7 |
| FR-ORD-05 | Servicing: changes/cancel/refund/partial/involuntary | MVP | Partial | request/response types exist in api.rs; handler depth partial | N7 |
| FR-ORD-06 | Connecting servicing adjusts all legs | MVP | Gap | — | N7 (+N4) |
| FR-ORD-07 | Canonical order state union | MVP | Partial | Q11 12-variant union: `orders.status` CHECK extended with `expired`/`failed` in migration 0006 (N1); **order-core/API enum alignment lands with N7** | N7 |
| FR-ORD-08 | Two-step hold→confirm + mock payment | MVP | Impl\* | MockPaymentGateway trait (always succeeds) + authorize endpoint labeled non-production | — |
| FR-ORD-09 | Orders API | MVP | Impl\* | all contract routes wired; unverified | — |
| FR-ORD-10 | Orders screen | MVP | Gap | no frontend | N12 |

## 9. Revenue Management & Forecasting (FR-RM) — PRD §3.5

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-RM-01 | Forecasts per flight/cabin/day + OD_Forecast | MVP | Gap | tables in migrations; no rm/forecast service (port 8085), no producer | N11 |
| FR-RM-02 | Forecast features | MVP | Gap | no Python service | N11 |
| FR-RM-03 | 365-day horizon, daily, CIs | MVP | Gap | — | N11 |
| FR-RM-04 | Dynamic availability optimization | MVP | Gap | — | N11 |
| FR-RM-05 | AI allocation recommendations, Level 2 | MVP | Gap | `ai_recommendations` table exists; no apply path | N11 |
| FR-RM-06 | ML overbooking | P2 | Boundary | structurally impossible in MVP (D13) | — |
| FR-RM-07 | A/B testing framework | ambiguous | Gap | **not in §10.1 MVP list; no entity anywhere — needs a scope decision before N11** | decision → N11 |
| FR-RM-08 | Fare filing / competitor / interline sync | ambiguous | Gap | §10.4 = future roadmap; §8.1 no external integrations in MVP — **treat as P2+/boundary pending confirmation** | decision |
| FR-RM-09 | RM screen | MVP | Gap | no frontend, no approve/reject/rollback endpoints | N11, N12 |
| FR-RM-10 | RM APIs (forecasts, recommendations, guardrails, allocations) | MVP | Partial | guardrails GET/PUT implemented in inventory-service; everything else missing | N11, N4 |
| FR-RM-11 | TimescaleDB for RM store | MVP | Impl\* | Q6: run.sh now uses `timescale/timescaledb:latest-pg16`; hypertable conversion lands with N11 | N11 |
| FR-RM-12 | MLOps pipeline | MVP/P3 | Gap | — | N11/P3 |

## 10. Guardrails & AI Autonomy (FR-GRD) — PRD §3.6

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-GRD-01 | Level 2 autonomy + human override | MVP | Partial | config storage + GET/PUT exist; no AI writer to govern | N11 |
| FR-GRD-02 | Single-writer rule | MVP | Impl\* | structurally satisfied (Inventory Service sole writer); must hold as N11 lands | — |
| FR-GRD-03 | Control 1: capacity cap | MVP | Partial | `capacity_cap_pct` + defaults (15%); no enforcement | N11 |
| FR-GRD-04 | Control 2: floor invariant | MVP | Impl\* | implemented + tested | — |
| FR-GRD-05 | Control 3: rate limit | MVP | Partial | `rate_limit_minutes` (30); no enforcement | N11 |
| FR-GRD-06 | Control 4: manual lock | MVP | Partial | lock fields in schema; no enforcement/lock API | N11 |
| FR-GRD-07 | Control 5: audit + rollback | MVP | Partial | before/after + rolled_back in schema; rollback endpoint missing | N11, N1 (audit_log) |
| FR-GRD-08 | Control 6: circuit breaker | MVP | Partial | threshold in schema (6/hr); no enforcement/alerting | N11 |
| FR-GRD-09 | Approval queue escalation | MVP | Gap | approve/reject endpoints missing | N11 |
| FR-GRD-10 | Per-scope config + events on AI change | MVP | Partial | scope model (network/flight/cabin/bucket) implemented; events missing | N8, N11 |
| FR-GRD-11 | Same guardrails govern O&D limits | MVP | Partial | Q: DD-01 — `od_pair` scope added in migration 0006 | N1, N4 |

## 11. Flights (FR-FLT) — PRD §4.6.9

| ID | Feature (short) | Phase | Status | Detail / remaining work | Owner |
|---|---|---|---|---|---|
| FR-FLT-01 | Flight entity | MVP | Impl\* | flights table (0001); N2: world-state now carries flight metadata (number, aircraft, schedule, status, cabin totals) per flight | — |
| FR-FLT-02 | /v1/flights CRUD + equipment-swap API | MVP | Impl\* | N2: `GET|POST /v1/flights`, `GET|PUT /v1/flights/{id}`, `POST /v1/flights/{id}/equipment-swap`; DD-07 errors (date/time parse failures → 400 `invalid_request`); router-tested; contract aligned (`arrival_time`/`total_seats` required); **unverified** | — |
| FR-FLT-03 | Flight list/filter screen | MVP | Gap | no frontend; list API supports date/status/origin/destination filters + cursor pagination | N12 |
| FR-FLT-04 | Equipment swap wizard | MVP | Partial | N2: swap API + planner complete (applied / rejected-with-violations 422, pool resize, cabin open/remove); **wizard UI is N12** | N12 |
| FR-FLT-05 | Schedule change → recalc + notify | MVP | Partial | N2: `flight.schedule.changed` outbox rows written transactionally on schedule change/swap; **NATS publisher + notification consumption is N8** | N8 |
| FR-FLT-06 | Seed fixture loader | MVP | Impl\* | N1: loader wired + asserted by `run.sh seed` (see FR-HLD-01) | — |

## 12. Auth, RBAC & Shell (FR-AUT) — PRD §4.5–4.7, §9.1.1

All eight rows are **Gap** — no auth service, no gateway, no login, no role guards. Six canonical roles decided (Q4: admin, revenue_manager, product_manager, inventory_controller, analyst, api_client). Owner: N9 (auth), N10 (gateway), N12 (shell/screens). AC-23/AC-24 unverifiable until then.

## 13. API Gateway & Platform (FR-API) — PRD §4.1–4.4

| ID | Feature (short) | Phase | Status | Detail | Owner |
|---|---|---|---|---|---|
| FR-API-01 | Gateway service (8090) | MVP | Gap | Q3 decided: minimal Axum gateway — routing, JWT+RBAC, rate limit, CORS, health aggregation | N9, N10 |
| FR-API-02 | REST OpenAPI /v1 conventions | MVP | Partial | `contracts/openapi.yaml` v2.0.0 covers MVP+P2 paths; cursor pagination in product/rules services; Product schema fixed this iteration; rate limiting missing; stale spots tracked for N13 | N13 |
| FR-API-03 | WebSocket for inventory events | MVP | Gap | NATS container now in run.sh; no WS endpoint, no publisher | N8 |
| FR-API-04 | Notification Service | MVP | Gap | Q17 decided (event-driven, mock transports, port 8087); nothing built | N8 |
| FR-API-05 | Audit Service + triggers | MVP | Gap | Q9 decided (PG triggers → audit_log + RBAC GET /v1/audit); migration 0006 | N1, N8 |
| FR-API-06 | No mesh at MVP; mTLS via gateway | MVP | Boundary | — | — |
| FR-API-07 | GraphQL | P2+ | Boundary | — | — |

## 14. Events (FR-EVT) — PRD §8.4

FR-EVT-01..10 (MVP NATS subjects + payloads): **Gap** — no bus integration, no publisher/subscriber, no outbox. FR-EVT-12 (outbox, DLQ, idempotency): **Gap** — outbox table lands migration 0006 (N1), plumbing N8. FR-EVT-11 (agent events): Boundary P2. Owner: N8.

## 15. AI/ML Service (FR-ML) — PRD §6

All six rows **Gap**: no Python code in repo. Q8 baseline personalization scorer decided for MVP offers; Q10 weather/events out of MVP (deterministic fixture slot); CPU inference only (D18). Owner: N11. FR-ML-05 full personalization (LTR/bandits): P2 per §10.2 — CON-09 resolved by Q8.

## 16. Agent & Chat Platform (FR-AGT) — Phase 2

FR-AGT-06 persistence: **Partial** (ChatSession/ChatMessage/ToolCallLog tables exist in migration 0004, unpartitioned). All other 11 rows **Gap (P2)**, owned by Phase-2 iterations P1–P4. Nothing dropped — sequence recorded in the dependency graph.

## 17. Frontend (FR-FE) — PRD §4.5–4.7

All six rows **Gap — no frontend code exists at all.** Leptos WASM SPA (signals, CSR, Tailwind, file-system routing), 8 MVP screens + shell, reqwest API client, WS live updates, error/loading UX. This is iteration **N12**; until it lands, Playwright can only exercise backend JSON APIs directly (no UI to drive). Owner: N12.

## 18. Security (FR-SEC) — PRD §9.1

| ID | Status | Note | Owner |
|---|---|---|---|
| FR-SEC-01 encryption at rest/in transit | Gap (deployment) | local dev HTTP; TLS termination is a deployment concern | N13/P3 |
| FR-SEC-02 field-level PII encryption | Gap | `passengers.document_number` plaintext | N7/N13 |
| FR-SEC-03 card tokenization | Boundary | mock gateway stores no card data (D8); revisit P3 | — |
| FR-SEC-04 API security (rate limit, keys, CORS) | Gap | lands with gateway | N9, N10 |
| FR-SEC-05 compliance (GDPR/PCI/ONE Order CI/NDC/SOC2) | Gap | ONE Order CI = DD-10 (N14); GDPR mechanisms unspecified in PRD — flagged | N14 |

## 19. NFRs — PRD §7, §9

| ID | Status | Note |
|---|---|---|
| NFR-01 availability p99 <100ms | Unmeasured | load test is N14 (Q20 generator) |
| NFR-02 offer/order/ML budgets | Gap | services incomplete |
| NFR-03 propagation <10ms | Impl\* (by design) | compute-on-read; event consumers untested |
| NFR-04 pilot-peak load profile | Gap | seed fixture is sample-scale; Q20 synthetic scale-out lands N14 |
| NFR-05 availability targets | Design goal | not verifiable single-region MVP |
| NFR-06 health/liveness on all services | Impl\* | **improved this iteration**: /health /healthz /readyz now on all five services (was: none working); circuit breakers Gap |
| NFR-07 observability | Partial | **improved this iteration**: tracing + EnvFilter + graceful shutdown on all five services (DD-09); metrics/OTel/correlation IDs Gap → N13 |
| NFR-08 frontend NFRs | Gap | no frontend |
| NFR-09 stateless horizontal scaling | Impl\* | services stateless behind PG — consistent |
| NFR-10 caching (L1/L2 Redis) | Partial | Redis now in use: hold TTL cache (N3c, Q5 — best-effort mirror, PG authoritative); L2 availability cache still N8/N10 |
| NFR-11 partitioning | Boundary (Q7=B) | deferred to Phase 2+; ADR recorded in decision log — **user-approved deviation, not a dropped requirement** |
| NFR-12 fault tolerance (DLQ, idempotency) | Gap | N8/N1 |
| NFR-13 DR/backups | Gap | single-region MVP; noted |
| NFR-14 sagas/outbox/eventual consistency | Gap | outbox migration 0006 (N1); plumbing N8 |
| NFR-15 Docker/K8s deployment | Partial | run.sh full-stack Docker now (PG/Redis/NATS + 5 services); no K8s manifests |

---

## 20. Playwright verification plan — what's blocked and on what

The standing instruction is to verify with real Playwright runs against a live app and report real output. That is **not possible yet**, for three concrete reasons (all observed, not assumed):

1. **Frontend**: doesn't exist until N12 — there is nothing to render, click, or screenshot. (FR-FE rows above.)
2. **Backend**: not running on the host. `http://localhost:8080/healthz` → `ERR_CONNECTION_REFUSED`; the only binary on disk predates the iteration-0 repairs.
3. **Build gate**: `./run.sh verify` has never been run, so the iteration-0 code has never compiled or executed. Per Q1=A, the build/test run happens on your Mac; I then read `analysis/build_output.txt` / `analysis/test_output.txt` and fix whatever the compiler/tests report — real output, not expected results.

**To unblock (Q1=A loop), run on your Mac:**

```bash
cd "/Users/anilsharma/IT_Projects/AI Native Airline Inventory"
./run.sh verify     # cargo build + test -> analysis/*.txt  (I read the logs and fix errors)
./run.sh start      # TimescaleDB + Redis + NATS + services on 8080–8084
```

Once services are up, I can immediately drive Playwright against the live backend APIs (no UI required): health probes on all five services, availability/hold lifecycle (create → expiry → confirm, oversell 409, multi-leg atomicity), flights CRUD + equipment swap (N2), product CRUD + lifecycle/version conflicts (AC-10), attribute inheritance resolve + compatibility check (N3e, FR-PRT-09/10), ancillary cap list/consume/restore (N3d, FR-PRT-03), rules validate/preview (AC-11/12), offer price/accept (documents the TODO(N6) real-hold gap as a failing test), order create/mock-pay/ticket (AC-07/08), and the edge cases EC-01…EC-22 that have code behind them. Full UI E2E (screens, role guards, WS live updates) begins at N12/N8.

**Known-deferred items are tracked, not dropped:** TODO(N5) rules evaluator/schema, TODO(N6) offer real holds + pricing + compatibility consumption, sale-side ancillary consumption N6/N7, ticket transition N7, outbox publisher + notifications N8, gateway N9/N10, frontend N12. (Migration 0006 + seed loader — formerly TODO(N1) — landed; see FR-HLD-01/FR-FLT-06.)

<!-- END OF FEATURE STATUS REPORT -->