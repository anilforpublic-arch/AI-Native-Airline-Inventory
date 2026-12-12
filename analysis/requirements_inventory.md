# Requirements Inventory — Airline RBD-less Inventory System (PRD v2.0 + Refinement Plan)

**Sources:**
- `prd/airline_rbd_less_inventory_prd.md` (v2.0, 2026-12-08) — cited as **PRD §x.y**
- `.kilo/plans/1796742758153-prd-refinement-rbd-less-inventory.md` — cited as **Plan (D#/Task#)**

**Method:** Every feature, acceptance criterion, business rule, edge case, and NFR stated in either document was extracted, given a stable ID, and cross-checked between the two documents and against the current repository state. Contradictions and gaps are registered in §8 (CON-nn / GAP-nn). Nothing is marked optional; Phase-2 items are inventoried with their phase tag because the PRD fully specifies them.

**Legend:** MVP = in MVP scope · P2 = Phase 2 · P2+ = Phase 2 or later · P3 = Phase 3. "Repo" column reflects the codebase survey of 2026-12-10.

---

## 1. Product Catalog (FR-PRT)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-PRT-01 | Create/manage fare brands (Economy, Premium Economy, Business, First) with attribute definitions | PRD §3.1.1 | MVP | product-core: category enum has Fare/Ancillary/Bundle/Service but no explicit fare-brand hierarchy (Econ/PreEcon/Bus/First) — partial |
| FR-PRT-02 | Define ancillary products (checked bags, seat selection, meals, lounge access, Wi-Fi) | PRD §3.1.1 | MVP | category Ancillary exists; no seeded ancillary catalog — partial |
| FR-PRT-03 | Ancillaries carry capacity caps tracked as count-based inventory records (bags/meals/lounge per flight × cabin) | PRD §3.1.1, §14.4 D4 | MVP | capacity_cap column on products exists; **no count-based inventory records for ancillaries in inventory-core/migrations** — gap |
| FR-PRT-04 | Seat selection offers seat **categories** only; seat maps/specific assignment out (P2+ with DCS) | PRD §3.1.1, D4 | MVP | n/a (boundary) |
| FR-PRT-05 | Product bundles with pricing rules and availability constraints | PRD §3.1.1 | MVP | Bundle category exists; bundle composition rules not modeled — partial |
| FR-PRT-06 | Products reference pricing rules (domain=pricing); catalog = products + attributes + pricing rules + bundle composition rules | PRD §3.1.1, D6/D7 | MVP | rules-service exists; no product→rule linkage — partial |
| FR-PRT-07 | Product lifecycle: draft → review → approve → publish → activate → deprecate → retire, with version control + audit trail | PRD §3.1.1, §3.1.3 | MVP | product-core has Draft/Active/Deprecated/Retired (no review/approve/publish states); **migration 0002 has `is_active` but code writes `lifecycle` column → runtime-fatal**; no version-history table, no audit trail — partial/broken |
| FR-PRT-08 | Attribute-based product modeling: cabin, fare type, refundability, changeability, baggage allowance, seat selection, priority boarding, lounge access | PRD §3.1.2 | MVP | attributes table + product-core Attribute exist; attribute seed set undefined — partial |
| FR-PRT-09 | Attribute inheritance: network-level defaults ← route-level ← flight-level overrides | PRD §3.1.2 | MVP | **not implemented anywhere** — gap |
| FR-PRT-10 | Attribute compatibility rules (which ancillaries combine with which fare brands) | PRD §3.1.2 | MVP | **not implemented** — gap |
| FR-PRT-11 | Dynamic attribute calculation from customer context (loyalty tier, corporate contract, channel) | PRD §3.1.2 | MVP | not implemented; no customer/loyalty entities in MVP — gap (see GAP-14) |
| FR-PRT-12 | Catalog API: GET/POST /v1/products, GET/PUT/DELETE /v1/products/{id} | PRD §4.6.2, §8.3 | MVP | implemented in product-service (plus undocumented /v1/attributes) |
| FR-PRT-13 | Catalog screen: table (code, name, category, base price, currency, active), detail editor, lifecycle state, version history, inheritance display | PRD §4.6.2 | MVP | **no frontend exists** — gap |

## 2. Inventory Control — Model C Hybrid (FR-INV)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-INV-01 | Physical capacity per flight leg (seats by cabin); no booking-class buckets; raw seat counts per attribute combination | PRD §3.2.1, D1 | MVP | inventory-core + migration 0001 implemented |
| FR-INV-02 | Per-leg, per-cabin attribute buckets + one shared cabin-level overflow pool | PRD §3.2.1, D1 | MVP | implemented (RecordType Bucket/Pool, one pool per cabin enforced) |
| FR-INV-03 | Overflow pool is an independent record with own blocked_seats/hold_seats (not derived) | PRD §3.2.1, D2a | MVP | implemented |
| FR-INV-04 | Invariant `Σ buckets + pool ≤ cabin_total` enforced on **every write** inside SQLx transaction + optimistic locking | PRD §3.2.1, §5.3, D2a | MVP | core logic + DB CHECK constraint implemented; optimistic locking in postgres write_back implemented |
| FR-INV-05 | Zero RBD codes stored anywhere; virtual RBD mapping dropped permanently | PRD §1.2, D11 | MVP | satisfied (no RBD anywhere) |
| FR-INV-06 | Availability = attribute rules evaluated against remaining capacity (e.g., "Business flex available if remaining > 5 AND DOW in [Mon–Fri] AND dep > 7 days") | PRD §3.2.2 | MVP | availability endpoint exists but **ignores per-leg attributes (dropped in handler) and evaluates no rules** — partial/broken |
| FR-INV-07 | Hierarchical fallback matching: most-specific attribute combo → progressively less specific → cabin pool last | PRD §3.2.2, D5 | MVP | implemented in CabinLedger::matched_records + 17 core tests |
| FR-INV-08 | O&D-aware availability = min of constrained availability across itinerary legs | PRD §3.2.2, §3.2.4, D17 | MVP | itinerary_available (min across legs) implemented; **OD_Allocation constraint not applied — od_constrained_available always None** — partial |
| FR-INV-09 | Real-time recalculation on every inventory change (booking, hold create/expiry/confirm, cancellation, schedule change) | PRD §3.2.2 | MVP | per-query computation makes recalc trivially true; **no event publication (NATS) anywhere** — partial |
| FR-INV-10 | Availability API: POST /v1/inventory/availability (single-leg and multi-leg) | PRD §4.6.1, §8.3 | MVP | implemented (memory + postgres) |
| FR-INV-11 | Inventory screen: flight/date selector, cabin×attribute grid with overflow pool column, available/total per cell color-coded, hold indicator column (count + expiry countdown), O&D view, WebSocket live updates, filters | PRD §4.6.1 | MVP | **no frontend; no WebSocket layer** — gap |
| FR-INV-12 | Ancillary count-based inventory records per flight × cabin consumed when ancillaries are sold | PRD §3.1.1, §4.6.4 (step 2) | MVP | **not implemented** — gap (ties to FR-PRT-03) |

## 3. Rules Engine — Unified Inventory + Pricing (FR-RUL)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-RUL-01 | One rule engine serves both inventory and pricing domains | PRD §3.2.3, D6/D7 | MVP | RuleDomain enum implemented; single rules-service |
| FR-RUL-02 | Rules stored as structured JSON (JSONB conditions/actions) over a fixed condition/action vocabulary, evaluated by typed Rust evaluator | PRD §3.2.3, D7 | MVP | rules-engine implemented **but evaluator has bugs**: Cabin/OdPair/Segment/Channel conditions self-compare (always true); TimeWindow type mismatch; serde shape vs JSON-schema shape mismatch — broken |
| FR-RUL-03 | Condition fields: time window, advance purchase, day-of-week, cabin, O&D pair, segment, channel, customer segment (loyalty tier, corporate) | PRD §3.2.3, §5.2.5 | MVP | vocabulary implemented (plus AttributeCombination) |
| FR-RUL-04 | Actions: open/close/modify allocation (inventory); set price modifier (pricing — base price + adjustments for time-to-departure, advance purchase, demand signals) | PRD §3.2.3, D6 | MVP | implemented (open/close/modify_allocation/set_capacity_cap; set_price_modifier/set_base_price/apply_discount/apply_surcharge) |
| FR-RUL-05 | Rule priority and conflict resolution | PRD §3.2.3 | MVP | priority-desc evaluation implemented; conflict resolution semantics unspecified (see GAP-11) |
| FR-RUL-06 | JSON Schema validation on save; rules referencing unknown vocabulary rejected (field-level errors) | PRD §3.2.3, §4.6.3 | MVP | schema.rs + /v1/rules/validate exist but **schema shape ≠ serializer shape → validation and persistence disagree** — broken |
| FR-RUL-07 | Rule preview / impact analysis: "show affected flights / O&D pairs" before activation | PRD §3.2.3, §4.6.3 | MVP | **stub** (empty result, hardcoded cabins, analyze_od_impact empty) — broken |
| FR-RUL-08 | Custom DSL only Phase 2+ if fixed vocabulary insufficient | PRD §3.2.3 | P2+ | boundary |
| FR-RUL-09 | Rules API: GET/POST /v1/rules?domain=, GET/PUT/DELETE /v1/rules/{id} | PRD §4.6.3, §8.3 | MVP | implemented (domain query required); list has dynamic-SQL bind bug in postgres store |
| FR-RUL-10 | Rules screen: domain selector, rule-builder form (scope, priority, conditions, actions), schema-validation feedback, preview/impact, rule list with active toggle, priority/conflict display, effective date range picker | PRD §4.6.3 | MVP | **no frontend** — gap |

## 4. O&D Control Layer (FR-OD)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-OD-01 | Leg capacity = physical truth; O&D layer defines per-pair allocation limits + nesting rules (OD_Pair / OD_Allocation) | PRD §3.2.4, D17 | MVP | tables in migration 0003; allocation API implemented (job-10); nesting-rule semantics stored verbatim, not enforced — partial |
| FR-OD-02 | O&D availability = min of constrained availability across itinerary legs | PRD §3.2.4 | MVP | per-leg `od_constrained_available` = min(sellable, in-effect limit) implemented; `itinerary_available` stays min of unconstrained legs (full ADR formula deferred) — partial |
| FR-OD-03 | Booking a connecting itinerary decrements **all legs atomically** (single SQLx transaction) | PRD §3.2.4, §3.4.2 | MVP | atomic multi-leg sell/hold implemented + tested in core; not yet exercised end-to-end through order flow (order-service missing) — partial |
| FR-OD-04 | Servicing changes (rebooking, date change, cancellation) adjust all legs atomically | PRD §3.2.4, §3.4.2 | MVP | not implemented (order-service missing) — gap |
| FR-OD-05 | RM creates/edits limits + nesting rules via UI with effective dates | PRD §3.2.4, D19 | MVP | no endpoints/UI — gap |
| FR-OD-06 | AI recommends limit adjustments; auto-apply within same §3.6 guardrails | PRD §3.2.4, D19 | MVP | no AI service, no recommendation apply path — gap |
| FR-OD-07 | Future network-flow optimizer feeds limits into control layer; never bypasses controls | PRD §3.2.4 | P2+ | boundary |
| FR-OD-08 | O&D allocation API: GET/POST /v1/od/allocations, GET/PUT /v1/od/allocations/{id} | PRD §8.3 | MVP | implemented in inventory-service on both backends (job-10): list/filter/pagination, create/get, version-checked update; RM UI (FR-OD-05) and AI recommendations (FR-OD-06) remain open — partial |
| FR-OD-09 | Tightening O&D to approval-only later = configuration change, not redesign | PRD §3.2.4, D19 | MVP (design constraint) | guardrail scope model must support it — noted |

## 5. Inventory Lifecycle & Seat Holds (FR-HLD)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-HLD-01 | Schedule bootstrap: deterministic seed fixtures (JSON) covering sample single-hub network | PRD §3.2.5, D9 | MVP | fixtures/seed-network.json exists (Aurora Air, hub DEN, 20 routes, 32 legs/day, OD pairs, allocations, bootstrap percentages) but **no code consumes it; inventory-service hardcodes a 2-flight demo** — broken link |
| FR-HLD-02 | Flight Management CRUD UI: create/edit flights, equipment swap, schedule change | PRD §3.2.5, §4.6.9, D9 | MVP | **no flights endpoints, no UI** — gap |
| FR-HLD-03 | External schedule import (ERPSpec/OAG) → Phase 2+ | PRD §3.2.5 | P2+ | boundary |
| FR-HLD-04 | Inventory opening typically 330–365 days before departure | PRD §3.2.5 | MVP | no mechanism defined (see GAP-12) |
| FR-HLD-05 | Seat holds: offer acceptance creates hold with TTL ~20 min, auto-released on expiry | PRD §3.2.5, D8 | MVP | hold create/expire/confirm/release implemented in core + inventory-service (PG-backed; TTL default 20 min) |
| FR-HLD-06 | Holds are Redis-backed with TTL; PostgreSQL row = durable record of transitions | PRD §3.2.5, §5.2.12, D8 | MVP | **Redis not used anywhere**; holds live only in PG (expiry via explicit expire_due sweep) — contradiction CON-05 |
| FR-HLD-07 | hold → confirm → ticket transitions | PRD §3.2.5, §3.3.3, §3.4 | MVP | confirm/release implemented; ticket transition needs order-service — partial |
| FR-HLD-08 | Continuous availability recalculation | PRD §3.2.5 | MVP | computed per query — satisfied by design |
| FR-HLD-09 | Flight closure (departure + buffer) | PRD §3.2.5 | MVP | **buffer value unspecified** (GAP-12); no closure logic |
| FR-HLD-10 | Post-flight reconciliation | PRD §3.2.5 | MVP | **no logic, no spec of what reconciliation entails** (GAP-12) |
| FR-HLD-11 | No overbooking in MVP; floor invariant makes oversell structurally impossible | PRD §3.2.5, §3.6, D13 | MVP | floor invariant implemented + tested (oversell → InsufficientAvailability/409) |
| FR-HLD-12 | Holds API: GET/POST /v1/holds, GET /v1/holds/{id} | PRD §8.3 | MVP | implemented |
| FR-HLD-13 | Equipment swap re-derives cabin capacities and re-validates invariant | PRD §4.6.9 | MVP | not implemented — gap |
| FR-HLD-14 | Schedule change triggers inventory recalculation + notifies affected orders (involuntary servicing) | PRD §4.6.9, §3.4.2 | MVP | notification mechanism unspecified (GAP-13); not implemented — gap |

## 6. Offer Management (FR-OFR)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-OFR-01 | Real-time offer assembly from shopping request, incl. multi-leg O&D itineraries; consumes O&D control-layer limits | PRD §3.3.1, §3.2.4 | MVP | offer-service exists but **non-compiling stub; no O&D limit consumption** — gap |
| FR-OFR-02 | Dynamic bundling of flight + ancillaries based on customer context | PRD §3.3.1 | MVP | not implemented — gap |
| FR-OFR-03 | Offer personalization via AI models (which products, order, price) | PRD §3.3.1, §6.3 | MVP (baseline) / P2 (full) | ai_personalization_score field exists; no model — partial; **scope ambiguity GAP-15** |
| FR-OFR-04 | Offer validity window (time-limited pricing) | PRD §3.3.1 | MVP | validity_expires_at exists; **default window length unspecified** (GAP-12) |
| FR-OFR-05 | Pricing: base price from catalog + rule-based adjustments (time-to-departure, advance purchase, demand signals) via pricing-domain rules | PRD §3.3.2, D6 | MVP | offer-service price_offer **performs no rule evaluation; components priced 0.0** — broken |
| FR-OFR-06 | Ancillary pricing rules (bundled vs à la carte) | PRD §3.3.2 | MVP | not implemented — gap |
| FR-OFR-07 | Tax and fee calculation | PRD §3.3.2 | MVP | **not implemented, no tax model in data model** (GAP-16) |
| FR-OFR-08 | Single base currency in MVP (multi-currency P2+) | PRD §3.3.2, D12 | MVP | currency column exists; **base currency value unspecified** (GAP-12) |
| FR-OFR-09 | Offer lifecycle: Shopping → Construction → Pricing → Presentation → Acceptance → Seat Hold (TTL) → Order Conversion; expiration/revocation | PRD §3.3.3 | MVP | OfferStatus Draft/Active/Accepted/Expired/Revoked in offer-core (non-compiling); accept path fabricates hold without touching inventory — broken |
| FR-OFR-10 | Offer acceptance creates seat hold (Redis TTL ~20 min); order conversion confirms hold, expiry auto-releases | PRD §3.3.3, D8 | MVP | see FR-HLD-05/06 — partial |
| FR-OFR-11 | Offers API: POST /v1/offers, GET/PUT /v1/offers/{id} (+ implemented extras /price, /accept) | PRD §4.6.4, §8.3 | MVP | in contract; service non-compiling — gap |
| FR-OFR-12 | Offer construction screen: 5-step flow (flight/multi-leg selection → ancillary bundling with count caps → live price preview reflecting pricing rules + AI personalization score → review → accept → hold → convert) | PRD §4.6.4 | MVP | **no frontend** — gap |

## 7. Order Management (FR-ORD)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-ORD-01 | Convert accepted offer to order, confirming the underlying seat hold | PRD §3.4.1, D8 | MVP | **order-service has only api.rs (types); no store/handlers/main** — gap |
| FR-ORD-02 | ONE Order semantic order record (Order→OrderItem, OrderOffer, offer validity); CI schema validation; no certification claim | PRD §3.4.1, §1.2, D14 | MVP | orders table exists but no OrderItem/OrderOffer decomposition table; **no CI schema validation pipeline** — partial/gap |
| FR-ORD-03 | Passenger details, payment (mock gateway), ticketing | PRD §3.4.1 | MVP | passengers table + Passenger type exist; ticket_number column exists; no flow — gap |
| FR-ORD-04 | EMD-style ancillary line items per ONE Order semantics; no actual EMD issuance without ticketing partner (stated boundary) | PRD §3.4.1, D14 | MVP | not modeled — gap |
| FR-ORD-05 | Servicing: changes (rebooking, date change, cabin upgrade), cancellations + refunds, partial changes (add ancillary), involuntary changes (schedule change, equipment swap) | PRD §3.4.2 | MVP | api.rs has request/response types for all of these; nothing implemented — gap |
| FR-ORD-06 | Connecting-itinerary servicing adjusts all legs atomically via O&D layer | PRD §3.4.2, §3.2.4 | MVP | not implemented — gap |
| FR-ORD-07 | Order states: Created (hold active) → Payment Authorized (mock) → Ticketed → Checked-in → Boarded → Flown → Closed; branches: Cancelled, Expired/Failed, Changed/Refunded/Voided | PRD §3.4.3 | MVP | order-core enum mismatches its own transition matrix (references non-existent Expired/Failed); **PRD §5.2.7 enum omits Closed/Voided shown in §3.4.3** — CON-03 |
| FR-ORD-08 | Two-step hold → confirm flow; mock payment endpoint (clearly non-production) transitions created → payment_authorized → ticketed; real gateway later behind same interface (P3) | PRD §3.4.3, D8 | MVP | MockPaymentGateway trait exists in order-core (always succeeds); no endpoint — partial |
| FR-ORD-09 | Orders API: GET/POST /v1/orders, GET/PUT /v1/orders/{id}, POST /v1/payments/mock/authorize | PRD §4.6.5, §8.3 | MVP | in contract; not implemented — gap |
| FR-ORD-10 | Orders screen: searchable list (order ID, passenger name, flight, date), detail (passengers, ticket, payment status, state, itinerary legs), servicing action buttons (modals), mock payment action clearly labeled non-production | PRD §4.6.5 | MVP | **no frontend** — gap |

## 8. Revenue Management & Forecasting (FR-RM)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-RM-01 | Demand forecasting per flight, date, cabin, attribute combination **and per O&D pair** (OD_Forecast separate from leg Forecast) | PRD §3.5.1, §5.2.9, §5.2.15, D17 | MVP | both tables in migrations (forecasts 0002, od_forecasts 0003); **no service, no producer** — gap |
| FR-RM-02 | Forecast features: historical bookings, search volume, competitor pricing, events, seasonality, day-of-week | PRD §3.5.1, §6.2 | MVP (baseline ML) | no Python service exists — gap |
| FR-RM-03 | Forecast horizon 365 days, updated daily; confidence intervals | PRD §3.5.1 | MVP | no mechanism — gap |
| FR-RM-04 | Dynamic availability optimization: AI adjusts availability curves, auto open/close attribute combinations | PRD §3.5.2 | MVP (Level 2, bounded) | no AI service — gap |
| FR-RM-05 | AI allocation recommendations (buckets **and** O&D limits) active from MVP at Level 2 autonomy; auto-apply within guardrails; human override/lock always available | PRD §3.5.2, §3.6, D2b/D3/D19 | MVP | ai_recommendations table exists; no apply path — gap |
| FR-RM-06 | Overbooking controls with ML no-show rates → Phase 2 (structurally impossible in MVP) | PRD §3.5.2, D13 | P2 | boundary — correctly excluded |
| FR-RM-07 | A/B testing framework for inventory strategies | PRD §3.5.2, §6.4 | **ambiguous** | no entity/endpoint anywhere; §10.1 doesn't list it in MVP scope — GAP-17 (needs decision) |
| FR-RM-08 | Automated fare filing recommendations; competitor price response; interline/codeshare sync; revenue leakage detection | PRD §3.5.3 | **ambiguous** | §10.4 puts interline in future roadmap; no external integrations in MVP (§8.1) — CON-08 (phase unmarked in §3.5.3) |
| FR-RM-09 | RM screen: network overview (load factor, bookings vs forecast, leg + O&D views, AI recommendations), flight drill-down (forecast curves, CIs, accept/reject), guardrail controls (approval queue, manual locks, AI-change audit + one-click rollback), O&D allocation limits editor, MAPE indicators | PRD §4.6.6 | MVP | **no frontend, no endpoints for approve/reject/rollback** — gap |
| FR-RM-10 | APIs: GET /v1/forecasts, GET /v1/od-forecasts, GET /v1/ai/recommendations, POST /v1/ai/recommendations/{id}/approve\|reject\|rollback, GET/PUT /v1/inventory/guardrails, GET/POST /v1/od/allocations | PRD §4.6.6, §8.3 | MVP | guardrails GET/PUT implemented; all others missing — gap |
| FR-RM-11 | RM Service data store = TimescaleDB | PRD §4.2, §4.4 | MVP | forecasts live in the main PostgreSQL cluster (migration 0002), no TimescaleDB anywhere — CON-06 |
| FR-RM-12 | MLOps: MLflow registry, Redis feature store, drift detection, automated retraining | PRD §6.5 | MVP (§10.1 "baseline ML") / P3 (automated retraining) | nothing exists; §10.3 puts automated retraining in P3 — partial ambiguity noted |

## 9. Guardrails & AI Autonomy (FR-GRD)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-GRD-01 | Autonomy Level 2: AI auto-applies within guardrails; human override + manual lock always available | PRD §3.6, D3 | MVP | guardrail_configs table + GET/PUT endpoint exist; no AI writer — partial |
| FR-GRD-02 | Single-writer rule: AI/ML (Python) emits recommendations only; Inventory Service (Rust) is sole inventory writer | PRD §3.6, §6.1, D15 | MVP | structurally satisfied (no Python service); must be preserved by all future code |
| FR-GRD-03 | Control 1 — Capacity cap: max % of cabin capacity per adjustment; full bucket/cabin closure requires human approval | PRD §3.6 | MVP | capacity_cap_pct in config + defaults (15%); **no enforcement logic** (no applier) — partial |
| FR-GRD-04 | Control 2 — Floor invariant: available ≥ confirmed + active holds | PRD §3.6 | MVP | implemented + tested (check_floor, oversell 409) |
| FR-GRD-05 | Control 3 — Rate limit: max one auto-adjustment per flight per N minutes (configurable) | PRD §3.6 | MVP | rate_limit_minutes in config (default 30); no enforcement logic — partial |
| FR-GRD-06 | Control 4 — Manual lock: human freezes flight/bucket/cabin; AI skips locked items | PRD §3.6 | MVP | lock_state/locked_by in schema; no enforcement logic, no lock UI/API beyond guardrails GET/PUT — partial |
| FR-GRD-07 | Control 5 — Audit + rollback: before/after state logged for every change; one-click revert | PRD §3.6 | MVP | before_state/after_state + rolled_back status in ai_recommendations; rollback endpoint missing — partial |
| FR-GRD-08 | Control 6 — Circuit breaker: anomaly threshold breach → auto-pause AI + alert | PRD §3.6 | MVP | circuit_breaker_threshold JSONB in schema (default 6/hr); no enforcement, no alerting — partial |
| FR-GRD-09 | Beyond-cap moves escalate to RM approval queue (§4.6.6) | PRD §3.6 | MVP | approve/reject endpoints missing — gap |
| FR-GRD-10 | Guardrail config per cabin/flight/network (Guardrail_Config); every AI change recorded as AI_Recommendation + emits events (§8.4) | PRD §3.6 | MVP | scope model implemented (network/flight/cabin/bucket); event emission missing (no NATS) — partial |
| FR-GRD-11 | Same guardrails govern O&D allocation-limit changes (one autonomy model) | PRD §3.2.4, D19 | MVP | guardrail scope enum lacks an od_pair/allocation scope — GAP-18 (needs decision) |

## 10. Flights (FR-FLT)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-FLT-01 | Flight entity: number, dates/times, airports, aircraft type, total_seats by cabin (JSONB), status | PRD §5.2.3 | MVP | flights table (0001) implemented; core model partial (no status field in world state) — partial |
| FR-FLT-02 | Flights API: GET/POST /v1/flights, GET/PUT /v1/flights/{id}, POST /v1/flights/{id}/equipment-swap | PRD §4.6.9, §8.3 | MVP | in OpenAPI contract; **not implemented** — gap |
| FR-FLT-03 | Flight list with filters (date, route, status); create/edit form | PRD §4.6.9 | MVP | no frontend — gap |
| FR-FLT-04 | Equipment swap wizard: re-derive cabin capacities, re-validate invariant | PRD §4.6.9 | MVP | not implemented — gap |
| FR-FLT-05 | Schedule change events → inventory recalculation + affected-order notification | PRD §4.6.9 | MVP | not implemented; notification mechanism unspecified (GAP-13) — gap |
| FR-FLT-06 | Seed fixture loader (deterministic JSON network) for demo/test environments | PRD §4.6.9, D9 | MVP | fixture file exists; loader not wired to seed-network.json — broken link |

## 11. Authentication, RBAC & Shell (FR-AUT)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-AUT-01 | OAuth 2.0 + JWT; PKCE for public clients; client credentials for service-to-service | PRD §8.2, §9.1.1 | MVP | **nothing implemented; no auth service/gateway** — gap |
| FR-AUT-02 | JWT access tokens 15-min expiry; refresh tokens with rotation | PRD §9.1.1 | MVP | gap |
| FR-AUT-03 | RBAC roles: admin, revenue_manager, product_manager, analyst, api_client | PRD §9.1.1, §4.5.2 | MVP | gap — **persona→role mapping ambiguous (GAP-01)** |
| FR-AUT-04 | Login screen /login (username/password or OAuth), role-based redirect, session expiry handling | PRD §4.6.7 | MVP | gap |
| FR-AUT-05 | Role-based route guards; role-filtered sidebar; hide/show actions by role; immediate role switching | PRD §4.5.2, §4.6.8, §4.7 | MVP | gap |
| FR-AUT-06 | App shell: global nav sidebar, user profile switcher, notification toast area, logout | PRD §4.6.8 | MVP | gap |
| FR-AUT-07 | JWT stored in memory/localStorage, sent as Authorization: Bearer | PRD §4.5.2 | MVP | gap |
| FR-AUT-08 | 401/403 → redirect to login / access-denied page | PRD §4.5.3 | MVP | gap |

## 12. API Gateway & Platform Services (FR-API)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-API-01 | API Gateway service (Rust/Axum): authN/authZ, rate limiting, routing, protocol translation, SSE passthrough (P2), tool-call allowlist (P2), Redis | PRD §4.1, §4.2, §8.2 | MVP | **does not exist**; services run standalone on ports 8080–8082 — gap |
| FR-API-02 | REST OpenAPI 3.0, base /v1, OAuth2+JWT, per-API-key rate limiting, cursor pagination, URL versioning | PRD §8.2 | MVP | contracts/openapi.yaml exists (v2.0.0) with all MVP+P2 paths; pagination cursor-based in product-service; rate limiting missing — partial |
| FR-API-03 | WebSocket (NATS over WS) for real-time inventory events (inventory.seat.allocated/released) | PRD §4.5.1, §8.2, §4.6.1 | MVP | **no WS endpoint, no NATS** — gap |
| FR-API-04 | Notification Service (email/SMS/push) | PRD §4.2 | MVP (listed) | no code, no endpoints, no events; trigger scenarios unspecified (GAP-13) — gap |
| FR-API-05 | Audit Service: audit logging, compliance | PRD §4.2, §5.3 | MVP | no code; "audit triggers on all core tables" (§5.3) absent from migrations — gap |
| FR-API-06 | Internal gRPC optional; no service mesh at MVP; mTLS via gateway | PRD §4.4, §8.2, D18 | MVP | boundary — nothing to do at MVP beyond not adding mesh |
| FR-API-07 | GraphQL deferred to P2+ | PRD §8.2 | P2+ | boundary |

## 13. Events (FR-EVT)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-EVT-01..10 | MVP NATS events: inventory.seat.allocated, inventory.seat.released, inventory.hold.created/expired/confirmed, offer.created, order.created, order.ticketed, forecast.updated, ai.recommendation.applied — with specified payloads | PRD §8.4 | MVP | **no event bus, no publisher, no subscriber** — gap |
| FR-EVT-11 | P2 agent/LLM events: agent.tool.invoked/blocked, llm.model.validation.failed, llm.provider.degraded | PRD §8.4 | P2 | boundary |
| FR-EVT-12 | Outbox pattern for reliable event publishing; dead letter queues; idempotent APIs | PRD §9.3.1, §9.3.3 | MVP | gap |

## 14. AI/ML Service (FR-ML)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-ML-01 | Python FastAPI service, peer to Rust services; recommendations only, never writes inventory | PRD §4.2, §6.1, D15 | MVP | **no Python code in repo** — gap |
| FR-ML-02 | Models: GBT (XGBoost/LightGBM) bookings, LSTM/Transformer time-series, Prophet-style seasonality | PRD §6.2 | MVP (baseline) | gap; CPU inference only (D18) |
| FR-ML-03 | Outputs: predicted bookings per flight/cabin/day, load factor + CIs, OD_Forecast, availability + O&D limit recommendations | PRD §6.2 | MVP | gap |
| FR-ML-04 | Update frequency: daily batch retraining, hourly inference for active window, real-time feature updates from booking events | PRD §6.2 | MVP | gap |
| FR-ML-05 | Offer personalization: learning-to-rank, collaborative filtering, contextual bandits, propensity | PRD §6.3 | P2 (§10.2 lists "offer optimization with AI personalization") | **CON-09**: §3.3.1/§4.6.4 imply AI personalization score in MVP offers; §10.2 defers personalization to P2 |
| FR-ML-06 | MLOps pipeline + MLflow + Redis feature store + drift monitoring | PRD §6.5 | MVP/P3 split unclear | GAP-19 |

## 15. AI Native Agent & Chat Platform (FR-AGT) — Phase 2, fully specified now

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-AGT-01 | Dedicated Python Agent Service (FastAPI), peer to AI/ML service, deployed core next to API Gateway | PRD §3.7.1, §4.2, D22 | P2 | tables exist (0004); no service — gap (P2) |
| FR-AGT-02 | Capability matrix: read tools (RBAC-scoped) for all internal roles; guarded write tools (revenue_manager/product_manager only) landing in approval/rollback flows; analyst read-only | PRD §3.7.2, D20 | P2 | gap (P2) |
| FR-AGT-03 | Hard rules: never a second inventory writer; never exceeds caller's RBAC; every tool call audited (user, session, prompt hash, tool, args, result, latency) | PRD §3.7.2, D20/D22 | P2 | gap (P2) |
| FR-AGT-04 | Agent calls core services through API Gateway using acting user's JWT | PRD §3.7.3, D22 | P2 | depends on FR-API-01 — gap (P2) |
| FR-AGT-05 | SSE token streaming; NATS-over-WS retained for inventory events | PRD §3.7.3 | P2 | gap (P2) |
| FR-AGT-06 | Persistence: ChatSession/ChatMessage/ToolCallLog (PG) + Redis in-flight streaming state | PRD §3.7.3, §5.2.20–22 | P2 | tables in 0004 (not partitioned; ToolCallLog append-only) — partial (P2) |
| FR-AGT-07 | Model resolution at runtime via LLM registry; API keys never reach frontend | PRD §3.7.3, D21 | P2 | gap (P2) |
| FR-AGT-08 | /assistant UX: session list, streaming, tool-call transparency panel, stop/regenerate, sessions survive reload, contextual deep links carrying flight_id/order_id/rule_id | PRD §3.7.4, §4.6.10 | P2 | gap (P2) |
| FR-AGT-09 | /admin/llm (RBAC admin): provider registry (openai_compatible, anthropic, azure_openai, bedrock, vllm, ollama) with masked credential refs, capability flags; connectivity test + latency probe; golden-prompt validation suite with pass/fail history; per-use-case routing (chat_agent, explanations, draft_generation, forecast_narrative) with params + fallback chains | PRD §4.6.11, D21 | P2 | tables in 0004; no service/UI — gap (P2) |
| FR-AGT-10 | Agent APIs: POST /v1/agent/chat (SSE), GET /v1/agent/sessions, GET/DELETE /v1/agent/sessions/{id}; admin LLM APIs | PRD §8.3 | P2 | in OpenAPI contract; not implemented — gap (P2) |
| FR-AGT-11 | LLM security: KMS/secret store + rotation, prompt-injection defenses (tool allowlist gateway-side, JSON-schema arg validation, no LLM-generated SQL, writes only via guardrail paths), PII minimization in prompts, data-residency choice, ToolCallLog retention per audit policy | PRD §9.1.5 | P2 | gap (P2) |
| FR-AGT-12 | Agent KPIs: tool-call success rate, golden-prompt pass rate, task completion, first-token p95 latency | PRD §11 | P2 | gap (P2) |

## 16. Frontend (FR-FE) — general

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-FE-01 | Leptos (Rust, signals), CSR/SPA, wasm-pack/trunk, Tailwind CSS, file-system routing from routes/ | PRD §4.4, §4.5.1, D18 | MVP | **no frontend code exists at all** — gap |
| FR-FE-02 | State: Leptos signals + Context (RwSignal/ReadSignal; session, inventory, flight context) | PRD §4.5.1 | MVP | gap |
| FR-FE-03 | API client: reqwest + wrapper (auth headers, JSON, error normalization, retry on transient failure) | PRD §4.5.1 | MVP | gap |
| FR-FE-04 | Real-time: WS subscribe to inventory.seat.allocated/released, live seat count updates without refresh | PRD §4.5.1 | MVP | gap (no WS backend either) |
| FR-FE-05 | Error/loading UX: toasts, skeleton loaders, empty states, retry button | PRD §4.5.3 | MVP | gap |
| FR-FE-06 | Screens: /inventory/availability, /products, /rules, /offers/create, /orders, /revenue-management, /login, shell, /flights (MVP); /assistant, /admin/llm (P2) | PRD §4.6 | MVP/P2 | gap |

## 17. Security (FR-SEC)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| FR-SEC-01 | Encryption at rest (AES-256), in transit (TLS 1.3) | PRD §9.1.2 | MVP | not configured (local dev HTTP); deployment concern — noted |
| FR-SEC-02 | Field-level encryption for PII (passport numbers, payment data) | PRD §9.1.2 | MVP | passengers.document_number stored plaintext — gap |
| FR-SEC-03 | Tokenization for card data (PCI DSS); key mgmt via HSM/KMS | PRD §9.1.2 | MVP (mock payments) | mock gateway stores no card data — satisfied by boundary; note for P3 |
| FR-SEC-04 | API security: rate limiting/throttling, API key mgmt + rotation, request signing for sensitive ops, IP allowlisting for admin APIs, CORS | PRD §9.1.3 | MVP | gap (no gateway) |
| FR-SEC-05 | Compliance: GDPR (DSR, right to be forgotten), PCI DSS, ONE Order semantic alignment (CI), NDC 21.3+ (P2), SOC 2 Type II (target) | PRD §9.1.4 | MVP (partial) | gap: no GDPR mechanisms, no CI validation |

## 18. Scalability / Reliability / Observability (NFR)

| ID | Requirement | Source | Phase | Repo status |
|----|-------------|--------|-------|-------------|
| NFR-01 | Availability check p99 < 100ms | PRD §1.2, §7.1, §11 | MVP | unmeasured; PG round-trip per query + FOR UPDATE locks risk this — verify in load test |
| NFR-02 | Offer construction p99 < 200ms; order creation p99 < 500ms; ML inference p99 < 50ms | PRD §7.1 | MVP | gap (services incomplete) |
| NFR-03 | Inventory update propagation < 10ms (booking → availability) | PRD §7.1 | MVP | trivially satisfied by compute-on-read; event-driven consumers untested |
| NFR-04 | MVP load profile = pilot network peak (~50–100 aircraft, ~500–1,000 daily flights, single hub/entity/currency); load-tested at that scale; 10k req/s = P2+ design goal (design review, not MVP test) | PRD §7.2, D12 | MVP | seed fixture is far smaller (1 airline, 11 airports, 32 legs/day) — consistent with "sample network"; load test missing |
| NFR-05 | Availability: system 99.99% / inventory 99.999% (design goal; MVP single-region) / durability 11 nines / RTO < 30 min / RPO < 5 min / MTTR < 15 min | PRD §7.3 | MVP design goals | not verifiable in MVP single-region; noted in PRD |
| NFR-06 | Multi-zone, active-active edge (P2+), circuit breakers, graceful degradation (cache fallbacks), health checks + liveness probes on all services | PRD §7.4 | MVP (partial) | no health endpoints except offer-service /health (non-compiling); no circuit breakers — gap |
| NFR-07 | Observability: OpenTelemetry tracing, Prometheus+Grafana metrics, structured JSON logging with correlation IDs, PagerDuty alerting, SLO/SLI dashboards | PRD §7.5, §10.1 ("basic observability") | MVP | **eprintln! only** (offer-service uses tracing_subscriber); no metrics/tracing/correlation IDs — gap |
| NFR-08 | Frontend NFRs: initial load < 3s on 4G; availability grid render < 100ms; WS reconnect < 5s; error toast+retry < 2s; immediate role switching; desktop-first, tablet-usable | PRD §4.7 | MVP | gap (no frontend) |
| NFR-09 | Horizontal scaling: stateless services, K8s, HPA, read replicas, PgBouncer | PRD §9.2.1 | P2+ (design must not preclude) | services are stateless behind PG — consistent |
| NFR-10 | Caching: L1 app-level (dashmap/lru), L2 Redis, invalidation via event bus, CDN for static assets | PRD §9.2.2 | MVP | no Redis, no cache layer — gap (Redis also needed for holds per CON-05) |
| NFR-11 | DB: connection pooling, query optimization/indexing, partitioning by flight date for high-volume tables, archive to object storage | PRD §9.2.3, §5.3, D18 | MVP | **migrations do not partition** flights/inventory/booking tables by date — CON-07/gap |
| NFR-12 | Fault tolerance: circuit breakers, bulkheads, retry+backoff, DLQ, idempotent APIs, idempotency keys | PRD §9.3.1, §9.3.3 | MVP | gap |
| NFR-13 | DR: daily backups + PITR, cross-region replication (P2+ per D12 single-region MVP), automated failover, runbooks, chaos exercises | PRD §9.3.2 | MVP (partial) | gap |
| NFR-14 | Consistency: sagas for distributed transactions, eventual consistency + compensating transactions, outbox pattern | PRD §9.3.3 | MVP | single-cluster MVP limits scope; outbox missing — gap |
| NFR-15 | Deployment: Docker + Kubernetes; hybrid topology is target; MVP single-region pilot; WAF/egress for external LLM calls (P2) | PRD §4.3, D12/D18 | MVP | run.sh uses Docker for PG only; no K8s manifests — noted |

## 19. Business Rules & Invariants (BR) — consolidated

| ID | Rule | Source |
|----|------|--------|
| BR-01 | `Σ attribute buckets + pool ≤ cabin_total` per flight × cabin, enforced on every write in a SQLx transaction with optimistic locking | PRD §3.2.1, §5.2.4, §5.3, D2a |
| BR-02 | Floor invariant: `available ≥ confirmed + active holds` — oversell structurally impossible in MVP | PRD §3.2.5, §3.6, D13 |
| BR-03 | Exactly one pool record per flight × cabin; pool ⇔ NULL attribute_combination (DB CHECK) | PRD §3.2.1; migration 0001 |
| BR-04 | Hierarchical matching order: most-specific attribute combo → less specific → pool (tie-break by id per code) | PRD §3.2.2, D5 |
| BR-05 | O&D availability = min(constrained availability across all itinerary legs) | PRD §3.2.2, §3.2.4, D17 |
| BR-06 | Multi-leg booking/servicing decrements/adjusts all legs atomically in one transaction (all-or-nothing) | PRD §3.2.4, §3.4.2 |
| BR-07 | Seat hold TTL ~20 min; expiry auto-releases seats; hold states active→confirmed/expired/released; confirm requires Active | PRD §3.2.5, §5.2.12, D8 |
| BR-08 | Order flow: created (hold active) → payment_authorized (mock) → ticketed → checked-in → boarded → flown → closed; branches cancelled/refunded/voided (and §3.4.3 shows Expired/Failed) | PRD §3.4.3, §5.2.7 |
| BR-09 | Offer states: draft → active → accepted → expired/revoked | PRD §5.2.6 |
| BR-10 | Rules: fixed condition/action vocabulary; unknown vocabulary rejected by JSON Schema on save; priority-desc evaluation; effective-date window | PRD §3.2.3, D7 |
| BR-11 | Single-writer rule: only Inventory Service writes inventory state; AI/ML/agent emit recommendations only | PRD §3.6, §6.1, D15/D20/D22 |
| BR-12 | Six guardrail controls all enforced in Inventory Service before any AI-driven apply (capacity cap, floor, rate limit, manual lock, audit+rollback, circuit breaker) | PRD §3.6, D13 |
| BR-13 | Beyond-cap moves escalate to RM approval queue; never auto-applied | PRD §3.6 |
| BR-14 | Product lifecycle transitions (draft→active→deprecated→retired matrix); Fare products forbid capacity_cap; Ancillary/Service require it | PRD §3.1.1; product-core |
| BR-15 | Ancillary capacity: count-based caps per flight × cabin (bags/meals/lounge); seat categories only | PRD §3.1.1, D4 |
| BR-16 | Optimistic locking (version column) on all mutable entities; soft deletes with deleted_at | PRD §5.3 |
| BR-17 | Agent never exceeds caller's RBAC; analyst gets read-only tools automatically | PRD §3.7.2, D20/D22 (P2) |
| BR-18 | LLM API keys never reach the frontend; credential fields are secret-store references only | PRD §3.7.3, §9.1.5, D21 (P2) |
| BR-19 | One autonomy model for buckets + O&D limits; O&D approval-only tightening is a config change | PRD §3.2.4, D19 |
| BR-20 | No RBD codes stored anywhere in the system | PRD §1.2, D11 |

## 20. Edge Cases (EC) — consolidated (explicit + implied)

| ID | Edge case | Source | Handling required |
|----|-----------|--------|-------------------|
| EC-01 | Oversell attempt (demand > sellable) → rejected, state unchanged (409) | PRD §3.6 floor; tested in core | implemented (core + api tests) |
| EC-02 | Hold expiry mid-flight (TTL passes) → seats auto-released, hold marked expired | PRD §3.2.5, D8 | core implemented; needs background sweeper for production |
| EC-03 | Confirm/release of a non-active hold → HoldNotActive error | PRD §5.2.12 | implemented |
| EC-04 | Concurrent writers on same inventory record → optimistic-lock version conflict | PRD §3.2.1, §5.3 | implemented in PG store (WHERE version=$n) |
| EC-05 | Multi-leg sell where any leg lacks capacity → entire booking fails (atomic) | PRD §3.2.4 | implemented in core (tested) |
| EC-06 | Stale plan (world changed between plan and commit) → commit rejected | code behavior | implemented + tested |
| EC-07 | Attribute combination with no matching bucket → fall through hierarchy to pool; unrestricted demand draws only from pool | PRD §3.2.2, D5 | implemented + tested |
| EC-08 | Rule referencing unknown vocabulary field → save rejected with field-level errors | PRD §3.2.3 | schema validator exists; shape mismatch bug |
| EC-09 | AI adjustment exceeding capacity cap → escalation to approval queue, not applied | PRD §3.6 | missing (no applier) |
| EC-10 | AI adjustment on locked flight/bucket/cabin → skipped | PRD §3.6 | missing |
| EC-11 | Anomaly threshold breach → AI paused + alert (circuit breaker) | PRD §3.6 | missing |
| EC-12 | Rollback of an auto-applied recommendation restores before_state | PRD §3.6 | missing |
| EC-13 | Offer expiration after validity window → status expired, hold (if any) released | PRD §3.3.3 | missing |
| EC-14 | Order conversion after hold expiry → must fail cleanly | PRD §3.4.1, D8 | missing |
| EC-15 | Equipment swap that would violate invariant → rejected with re-validation | PRD §4.6.9 | missing |
| EC-16 | Schedule change on booked flights → involuntary servicing of affected orders | PRD §3.4.2, §4.6.9 | missing |
| EC-17 | 401/403 → login/access-denied redirect; session expiry handling | PRD §4.5.2–4.5.3 | missing |
| EC-18 | WebSocket disconnect → reconnect < 5s, resync state | PRD §4.7 | missing |
| EC-19 | API transient failure → retry; error toast within 2s | PRD §4.5.3, §4.7 | missing |
| EC-20 | Pagination bounds (limit ≤ 200, cursor semantics) | PRD §8.2; product-service | implemented in product-service only |
| EC-21 | Unknown flight/cabin in availability query → 404/400 with typed codes | implemented | implemented (flight_not_found, unknown_cabin) |
| EC-22 | TTL=0 hold → immediate expiry | store conformance test | implemented + tested |
| EC-23 | Agent tool call exceeding RBAC → rbac_blocked, audited | PRD §5.2.22, D22 | P2 |
| EC-24 | LLM provider outage → fallback chain, then on-prem option | PRD §5.2.18, §12 | P2 |
| EC-25 | Prompt injection attempt → tool allowlist + schema validation blocks; no LLM-generated SQL | PRD §9.1.5 | P2 |

## 21. Acceptance Criteria (AC) — testable statements derived from the documents

Each AC below is traceable to its source and must be covered by an automated test (unit, integration, or Playwright E2E) before "done".

| ID | Acceptance criterion | Source |
|----|----------------------|--------|
| AC-01 | Creating inventory seeds whose buckets exceed cabin_total is rejected | §3.2.1, D2a |
| AC-02 | Selling more seats than sellable returns 409 and leaves all records unchanged | §3.6, BR-02 |
| AC-03 | Availability query for a flight returns per-cabin bucket rows + pool row with available/total/blocked/holds | §4.6.1, §5.2.4 |
| AC-04 | Multi-leg availability query returns min across legs | §3.2.4, D17 |
| AC-05 | A connecting booking decrements every leg in one transaction; failure on any leg rolls back all | §3.2.4 |
| AC-06 | Offer acceptance creates a hold with ~20-min TTL visible via GET /v1/holds; expiry releases seats and emits inventory.hold.expired | §3.2.5, §8.4, D8 |
| AC-07 | Order creation confirms the hold (hold status confirmed, linked order id) and emits inventory.hold.confirmed + order.created | §3.4.1, §8.4 |
| AC-08 | Mock payment authorize transitions order created → payment_authorized → ticketed with ticket number; endpoint clearly labeled non-production | §3.4.3, §4.6.5, D8 |
| AC-09 | Cancellation releases seats (inventory.seat.released) and moves order to cancelled/refunded per state | §3.4.2–3.4.3 |
| AC-10 | Product CRUD enforces code uniqueness, category/capacity-cap rules, lifecycle transitions, optimistic version conflicts (409) | §3.1, §5.2.1 |
| AC-11 | Rule save with unknown condition/action vocabulary is rejected 422 with field-level errors | §3.2.3, D7 |
| AC-12 | Rule preview returns affected flights/O&D pairs (non-empty for a scoped rule) | §3.2.3, §4.6.3 |
| AC-13 | Pricing rules change offer total (base + modifier) deterministically | §3.3.2, D6 |
| AC-14 | O&D allocation limit blocks a booking beyond the limit even when leg capacity remains | §3.2.4, D17 |
| AC-15 | AI recommendation within guardrails auto-applies with before/after snapshot + ai.recommendation.applied event | §3.6, §8.4 |
| AC-16 | AI recommendation beyond capacity cap lands in approval queue as pending, not applied | §3.6 |
| AC-17 | Manual lock prevents AI application; unlock restores | §3.6 |
| AC-18 | Rollback restores before_state exactly and records rolled_back | §3.6, control 5 |
| AC-19 | Rate limit prevents two auto-adjustments for same flight within N minutes | §3.6, control 3 |
| AC-20 | Circuit breaker pauses AI adjustments after threshold breaches | §3.6, control 6 |
| AC-21 | Flight CRUD + equipment swap re-derive capacities and re-validate BR-01; schedule change recalculates inventory | §4.6.9 |
| AC-22 | Seed fixture loader produces the deterministic Aurora Air network (ids stable across loads) | D9, §4.6.9 |
| AC-23 | RBAC: each role can only reach its permitted endpoints/screens; analyst read-only; 401/403 behave per §4.5.3 | §9.1.1, §4.5.2 |
| AC-24 | Login issues JWT (15-min expiry) with refresh rotation; guarded routes redirect appropriately | §9.1.1, §4.6.7 |
| AC-25 | Live WS updates: a seat allocation by client A is visible to client B's grid within the reconnect/propagation budgets | §4.5.1, §4.6.1, NFR-03 |
| AC-26 | ONE Order semantic validation of order/offer records passes in CI | §1.2, D14 |
| AC-27 | Forecast endpoints return leg + O&D forecasts with confidence intervals for seeded network | §3.5.1, §8.3 |
| AC-28 | Guardrail config GET/PUT round-trips per scope (network/flight/cabin/bucket) | §5.2.13 |
| AC-29 | All MVP NATS events fire with the §8.4 payload shapes | §8.4 |
| AC-30 | (P2) Agent chat streams via SSE, tool calls audited in ToolCallLog, write tools land in approval flows, RBAC enforced with caller's JWT | §3.7 |

## 22. Contradictions & Gaps Register

### Contradictions between/within the documents

| ID | Contradiction | Detail | Resolution needed |
|----|---------------|--------|-------------------|
| CON-01 | Persona vs RBAC role mapping | §2.1 lists Inventory Controller, Airline IT/System Admin, Commercial Analyst personas; §9.1.1 roles are admin/revenue_manager/product_manager/analyst/api_client. No "inventory_controller" role exists, yet §3.6/§4.6.1/§4.6.9 assign guardrail + flight management to Inventory Controller | Decide mapping (recommend: inventory_controller → revenue_manager permissions, or add role) |
| CON-02 | Order state enums disagree | §3.4.3 diagram includes Closed, Voided, Expired, Failed; §5.2.7 status enum omits Closed/Voided and has no Expired/Failed; order-core code references Expired/Failed variants that don't exist in its own enum | Fix enum + transition matrix to one canonical set |
| CON-03 | Hold storage: Redis vs PostgreSQL | §3.2.5/§5.2.12/D8 say holds are Redis-backed with TTL, PG as durable record; implementation (and single-cluster MVP) uses PG only with an expiry sweep; no Redis in repo at all | Decide: introduce Redis (also needed for NFR-10 caching) or amend to PG-backed TTL |
| CON-04 | Mock payment transition target | Plan D8: mock payment "transitions to ticketed/paid"; PRD §3.4.3: created → payment_authorized → ticketed (two steps) | Minor: implement two-step (payment_authorized then ticketed) per PRD |
| CON-05 | RM service datastore | §4.2/§4.4: RM Service uses TimescaleDB; migrations put forecasts/od_forecasts in the main PostgreSQL cluster; no TimescaleDB container anywhere | Decide: PG hypertable-free tables for MVP (recommend) vs adding TimescaleDB |
| CON-06 | Interline/codeshare + competitor pricing + revenue leakage | §3.5.3 lists them unphased; §8.1 says no external integrations in MVP; §10.4 puts interline in future roadmap | Treat §3.5.3 items as P2+/out unless user says otherwise |
| CON-07 | DB partitioning | §5.3/D18: single cluster "partitioned by flight date"; migration 0001 creates plain tables (no PARTITION BY) | Decide: add declarative partitioning now vs defer (affects PK design) |
| CON-08 | Offer personalization in MVP | §3.3.1/§4.6.4 step 3 show AI personalization score in MVP offer construction; §10.2 defers "offer optimization with AI personalization" to Phase 2; ai_personalization_score column exists | Decide: MVP emits score=0/null placeholder vs simple heuristic vs defer UI element |
| CON-09 | Audit trail requirements | §3.1.1 "version-controlled catalog with audit trail", §5.3 "audit triggers on all core tables", §4.2 Audit Service — none exist in migrations/code; no audit tables | Decide minimal MVP audit approach (PG triggers vs app-level audit_log table) |
| CON-10 | API Gateway in MVP | §4.1/§4.2 put Gateway (auth, rate limiting, routing) in front of all services at MVP; repo runs 3+ standalone services on separate ports with no auth | Decide: build minimal gateway (auth + routing) for MVP or let frontend call services directly (conflicts with §8.2 single base URL) |
| CON-11 | Weather/Events APIs "MVP (optional)" | §8.1 marks them MVP-optional; nothing else references them; user instruction forbids dropping requirements silently | Ask: in or out of this build |

### Gaps (requirements stated but under-specified or missing entirely)

| ID | Gap | Detail |
|----|-----|--------|
| GAP-01 | Base currency value unspecified | D12 says "single base currency" but never names it (USD? EUR?) |
| GAP-02 | Offer validity window length unspecified | §3.3.1 "time-limited pricing" — no default TTL |
| GAP-03 | Flight closure buffer unspecified | §3.2.5 "departure + buffer" — no value |
| GAP-04 | Inventory opening window mechanism unspecified | 330–365 days stated; no rule for what happens before opening |
| GAP-05 | Post-flight reconciliation undefined | §3.2.5 lists it; no semantics given |
| GAP-06 | Notification mechanism for involuntary servicing undefined | §4.6.9 "notify affected orders"; Notification Service has no API/event spec |
| GAP-07 | Tax & fee model undefined | §3.3.2 requires calculation; no entities, rates, or rules specified |
| GAP-08 | Ancillary capacity-cap inventory mechanics undefined | §3.1.1 says count-based records per flight×cabin; no entity/endpoint/attribute design given |
| GAP-09 | Attribute inheritance (network→route→flight) storage undefined | §3.1.2 requires it; no tables/semantics |
| GAP-10 | Attribute compatibility rules undefined | §3.1.2 requires them; no model |
| GAP-11 | Rule conflict resolution semantics undefined | §3.2.3 says "conflict resolution" exists; only priority ordering is implementable from text |
| GAP-12 | A/B testing framework scope | §3.5.2 lists it; absent from §10.1 MVP scope list and from data model |
| GAP-13 | Customer/loyalty entities | §3.1.2/§6.3 use loyalty tier, purchase history, corporate contract; no Customer entity exists in §5.2 |
| GAP-14 | ONE Order CI validation artifact | D14 requires schema validation in CI; no schema file or pipeline defined |
| GAP-15 | Guardrail scope for O&D | FR-GRD-11/D19: one autonomy model for O&D limits, but Guardrail_Config scope enum (network/flight/cabin/bucket) has no od_pair/allocation scope |
| GAP-16 | WebSocket endpoint & NATS topology | Events + WS required for MVP screens; no endpoint path, no broker deployment defined |
| GAP-17 | Health/readiness endpoints | §7.4 requires health checks + liveness probes on all services; only a stray /health in non-compiling offer-service |
| GAP-18 | Seed network vs pilot scale | Fixtures cover 11 airports/32 legs/day; NFR-04 pilot scale is 500–1,000 daily flights — acceptable as "sample network" but load-test target definition needed |
| GAP-19 | Repo/environment mismatch | Existing repo has non-compiling offer-core/order-core/offer-service/order-service (missing workspace deps, axum 0.8 API drift, SQL/migration mismatches), rules-engine evaluator bugs, product/rules PG store bugs, split(';') migration runner that would corrupt 0002's plpgsql body, unused seed fixture, port 8081 collision | All must be repaired as part of the build graph |

## 23. Current Repo State Snapshot (2026-12-10)

- **Working (workspace members, tested):** inventory-core (17 tests), product-core, rules-engine (thin tests), inventory-service (8 tests, memory+PG), product-service, rules-service.
- **Present but non-compiling:** offer-core, order-core, offer-service (axum 0.8 drift, SQL mismatches, UPPER_SNAKE error codes), order-service (api.rs only). None are workspace members; root Cargo.toml lacks their deps.
- **Migrations 0001–0004** cover every PRD entity including Phase-2 LLM/chat tables; 0003 (O&D) and 0004 (LLM/chat) have no consuming code.
- **contracts/openapi.yaml** defines all MVP + P2 paths; many unimplemented; some implemented routes missing from spec.
- **fixtures/seed-network.json** complete but unconsumed.
- **run.sh** starts Docker PG16 (port 5433) + inventory-service only.
- **No frontend, no Python services, no NATS, no Redis, no auth, no gateway, no tests for product/rules/offer/order.**

<!-- END OF INVENTORY -->