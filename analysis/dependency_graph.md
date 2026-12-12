# Dependency Graph & Build Order — RBD-less Inventory Implementation

Derived from `analysis/requirements_inventory.md` (IDs there are authoritative). Nodes = features/modules/entities/integrations; edges = "must exist & be verified before". Build proceeds in **iterations**; each iteration designs → implements → self-verifies (unit + integration tests, real output) one node or tightly coupled group before advancing.

## 1. Node inventory

| Node | Name | Covers (requirement IDs) | Layer |
|------|------|--------------------------|-------|
| N0 | **Repo repair & workspace consolidation** | GAP-19: add offer-core/order-core/offer-service/order-service to workspace + `[workspace.dependencies]`; fix offer-core (sqlx dep, private fn), order-core (phantom Expired/Failed variants, re-exports, deps); offer-service axum-0.8 migration, seat_holds SQL vs migration 0001, error-code convention → lowercase snake_case; order-service lib/main/store/handlers skeleton; replace `split(';')` migration runner (corrupts 0002 plpgsql); fix rules-engine evaluator (self-compare conditions, TimeWindow, schema-shape vs serde-shape), `Rule::new` panic; fix product/rules PG stores (lifecycle column, dynamic-SQL binds); unify ports (8080 inv / 8081 product / 8082 rules / 8083 offer / 8084 order); tracing + RUST_LOG everywhere; health endpoints (GAP-17) | all Rust |
| N1 | **DB schema alignment & seed loader** | CON-07 (partitioning decision), CON-09 (audit approach), migration for products.lifecycle vs is_active; ancillary capacity-cap records (GAP-08); attribute inheritance storage (GAP-09); compatibility rules (GAP-10); seed loader consuming `fixtures/seed-network.json` (FR-HLD-01/06, AC-22); sqlx-cli migration workflow (D10) | DB |
| N2 | **Flight management** | FR-FLT-01..06, FR-HLD-02/13/14, AC-21/22: flights CRUD service + endpoints, equipment swap w/ invariant re-validation, schedule-change → recalculation + affected-order hook, closure/cleanup policy (GAP-03/04/05 decisions applied) | backend |
| N3 | **Inventory service hardening** | FR-INV-06 (attribute-aware availability), FR-INV-08/BR-05 (OD-constrained availability hook), FR-INV-12/BR-15 (ancillary count inventory), FR-HLD-05/06/EC-02 (hold TTL: Redis vs PG per CON-03), background hold-expiry sweeper, FR-INV-09 recalc events hook | backend |
| N4 | **O&D control layer** | FR-OD-01..05/08, AC-14: od_pairs + od_allocations services/endpoints, limit enforcement in availability & booking paths, nesting rules, effective dates, RM governance UI hooks | backend |
| N5 | **Rules engine correctness** | FR-RUL-02/05/06/07, EC-08, AC-11/12: fix evaluator + JSON-schema/serde shape unification, real preview/impact analysis (flights + O&D pairs), conflict-resolution semantics (GAP-11 decision) | backend |
| N6 | **Offer service (rebuild)** | FR-OFR-01..13, AC-13: compiles, pricing via pricing-domain rules (N5), ancillary bundling w/ count caps (N3), multi-leg O&D w/ allocation limits (N4), validity window (GAP-02), personalization score policy (CON-08), accept → real hold creation | backend |
| N7 | **Order service (build)** | FR-ORD-01..10, FR-HLD-07/14, EC-14/16, AC-07/08/09: orders + passengers + itinerary legs, hold confirm on conversion, mock payment two-step (CON-04), ticketing, servicing (change/cancel/refund/add-ancillary/involuntary), atomic multi-leg servicing (BR-06), canonical order-state machine (CON-02) | backend |
| N8 | **Event bus & realtime** | FR-EVT-01..10/12, FR-API-03, FR-INV-09, AC-25/29: NATS integration (or MVP-appropriate substitute per decision), outbox pattern, publishers in inv/offer/order services, NATS-over-WS endpoint for frontend, dead-letter handling | infra+backend |
| N9 | **AuthN/AuthZ** | FR-AUT-01..08, FR-SEC-04 (partial), AC-23/24: OAuth2+JWT (15-min + refresh rotation), user store, RBAC roles (CON-01 mapping applied), route guards contract for frontend, 401/403 semantics | backend |
| N10 | **API gateway** | FR-API-01/02, CON-10 decision: minimal Axum gateway (routing to services, auth enforcement, rate limiting, single /v1 base URL) — or documented direct-connect alternative | backend |
| N11 | **RM, forecasts & AI guardrail loop** | FR-RM-01..05/10/11, FR-GRD-03/05..11, FR-ML-01..04, FR-INV-12, AC-15..20/27/28: Python FastAPI AI/ML service (baseline CPU models: bookings, load factor + CIs, OD forecasts), forecast endpoints, recommendation emission, guardrail applier inside Inventory Service (all six controls), approval queue, rollback, circuit breaker, O&D limit recommendations (GAP-15 scope fix) | backend+python |
| N12 | **Frontend (Leptos WASM SPA)** | FR-FE-01..06, FR-PRT-13, FR-INV-11, FR-RUL-10, FR-OFR-12, FR-ORD-10, FR-RM-09, FR-AUT-04..08, FR-HLD-02, NFR-08: shell + login + /inventory/availability + /products + /rules + /offers/create + /orders + /revenue-management + /flights; signals/context state, reqwest client, WS live updates, toasts/skeletons/empty states, role-filtered UI | frontend |
| N13 | **Observability & NFR verification** | NFR-01/02/03/06/07, FR-OBS: OpenTelemetry tracing, Prometheus metrics, structured JSON logs + correlation IDs, health/readiness on all services, latency budget checks at pilot load | cross-cutting |
| N14 | **ONE Order CI validation** | FR-ORD-02, AC-26, D14: ONE Order semantic schema file + CI validation job over order/offer fixtures | CI |
| N15 | **Playwright E2E suite** | AC-01..29 executable as E2E where UI/API-visible; happy + boundary + error + edge paths (EC-01..22 MVP subset); real-output reporting | test |

### Phase-2 nodes (specified, not in MVP build order per D23 — pending scope confirmation Q2)

| Node | Name | Covers |
|------|------|--------|
| P1 | Agent Service (Python FastAPI) + chat APIs + SSE | FR-AGT-01..08/10, BR-17, EC-23 |
| P2 | LLM registry/config/admin + validation suite | FR-AGT-09/11/12, BR-18, EC-24/25 |
| P3 | /assistant + /admin/llm screens; contextual deep links | FR-AGT-08 (UI) |
| P4 | Overbooking w/ new guardrail semantics; network-flow optimizer; schedule import; NDC; multi-currency; offer personalization models | FR-RM-06, FR-OD-07, FR-HLD-03, FR-RM-08 |

## 2. Dependency edges

```
N0 → N1 → N2 → N3 → N4 → N5 → N6 → N7        (core backend spine)
N0 → N13 (tracing/health baseline lands early, evolves throughout)
N3 → N8 (events published from inventory; WS needs events)
N6 → N8, N7 → N8 (offer/order events)
N4 → N6 (offers consume O&D limits), N4 → N7 (servicing atomicity)
N5 → N6 (pricing rules), N5 → N3 (inventory rules in availability)
N9 → N10 (gateway enforces auth), N10 → N12 (frontend targets gateway)
N2,N3,N4,N5,N6,N7,N8,N9,N10,N11 → N12 (all screens need their APIs)
N11 → N3 (guardrail applier lives in Inventory Service), N11 → N4 (O&D recommendations)
N7 → N14 (order/offer schema stable), N14 → N15
N12 → N15 (E2E needs UI + running stack)
P1..P3 → depend on N9/N10/N11 (JWT pass-through, guardrail paths) — Phase 2 only
```

## 3. Derived build order (topological, iteration-per-node)

| Iter | Node | Self-verification gate |
|------|------|------------------------|
| 0 | N0 repo repair | `cargo build --workspace` + `cargo test --workspace` green; single error-code convention; health endpoints respond |
| 1 | N1 DB + seed | migrations apply cleanly via sqlx-cli; seed loader reproduces deterministic network (AC-22); partitioning/audit decisions implemented |
| 2 | N2 flights | CRUD + equipment-swap + schedule-change tests incl. invariant re-validation (AC-21) |
| 3 | N3 inventory hardening | attribute-aware availability, ancillary caps, hold TTL + sweeper (AC-03/06, EC-01..04/21/22) |
| 4 | N5 rules correctness | schema/serde unified, real preview, evaluator regression tests (AC-11/12, EC-08) |
| 5 | N4 O&D | allocation enforcement tests (AC-14), atomic multi-leg (AC-05, EC-05) |
| 6 | N6 offers | rule-driven pricing, accept→hold, multi-leg (AC-13, EC-13) |
| 7 | N7 orders | conversion confirms hold, mock payment, servicing, atomic multi-leg (AC-07/08/09, EC-14/16) |
| 8 | N8 events/WS | all 10 MVP events emitted w/ §8.4 payloads; WS live update (AC-25/29) |
| 9 | N9+N10 auth+gateway | JWT/RBAC tests per role (AC-23/24, EC-17) |
| 10 | N11 RM/AI/guardrails | six guardrail controls each with pass/fail tests (AC-15..20/27/28, EC-09..12) |
| 11 | N12 frontend | component/route smoke + manual pass; all §4.6 MVP screens reachable per role |
| 12 | N13+N14 | latency budgets measured at pilot load; ONE Order CI validation green (AC-26, NFR-01/02/07) |
| 13 | N15 Playwright E2E | full AC matrix executed against running stack; real output report |

Loops: after each iteration, run the full test suite (no regression), update the traceability matrix, and re-check this graph for newly discovered edges (e.g., if N3 reveals an O&D need earlier, pull N4 forward within reason — but the spine above respects all hard dependencies).

## 4. Critical path

N0 → N1 → N3 → N6 → N7 → N12 → N15 (repair → inventory → offers → orders → frontend → E2E). N4/N5/N8/N9/N10/N11 slot in as dependencies of that path require them.

<!-- END OF GRAPH -->