# Plan: Refine PRD v1.0 → v2.0 (RBD-less Inventory + Product Catalog)

**Target file:** `prd/airline_rbd_less_inventory_prd.md`
**Goal:** Apply 23 user-confirmed decisions (D1–D23) to remove ambiguities/contradictions so a PI agent can implement without re-asking design questions.
**Mode note:** This plan is documentation-only; it edits the PRD markdown. No source code exists yet.

---

## 1. Decision Log (confirmed by user 2026-12-08)

| # | Topic | Decision |
|---|-------|----------|
| D1 | Inventory model | **Model C — Hybrid**: per-leg, per-cabin attribute-segmented buckets + shared cabin-level overflow pool |
| D2a | Overflow pool | **Independent inventory record** (own `blocked_seats`/`hold_seats`); invariant `Σ buckets + pool ≤ cabin_total` enforced on every write |
| D2b | Allocation control | **AI-driven from MVP** (not static config) |
| D3 | AI autonomy | **Level 2** — AI auto-applies within guardrails; human override/lock always available |
| D4 | Ancillary inventory | **Count-based only** in MVP (seat categories, capped bags/meals). Seat maps / specific seat assignment → Phase 2+ with DCS |
| D5 | Product→bucket matching | **Hierarchical fallback**: most-specific attribute combo → least-specific → cabin overflow pool |
| D6 | Pricing model | **Rule-based pricing**: base price + rule adjustments (time-to-departure, advance purchase, demand signals). Reuses inventory rule engine |
| D7 | Rule engine format | **Structured JSON** (JSONB `conditions`/`actions`) evaluated by a typed Rust evaluator over a fixed condition/action vocabulary; JSON Schema validation on save; preview/impact analysis. Custom DSL is Phase 2+ only if needed |
| D8 | Booking flow | **Two-step hold → confirm**: offer acceptance creates seat hold with TTL (~20 min, Redis-backed, auto-release); order starts `created`; **mock payment endpoint** (clearly non-production) transitions to `ticketed`/`paid`; real gateway slots in later behind same interface |
| D9 | Schedule bootstrap | **Deterministic seed fixtures (JSON)** covering sample single-hub network + **Flight Management CRUD UI** (create/edit flights, equipment swap, schedule change). External schedule import (ERPSpec/OAG) → Phase 2+ |
| D10 | ORM / DB access | **SQLx** (async, compile-time-checked SQL, JSONB via `serde_json::Value`); migrations via `sqlx-cli` |
| D11 | Virtual RBD mapping layer | **Dropped permanently.** All mentions removed. Glossary keeps RBD/RBD-less definitions for context only. Any future GDS distribution requires a separate design at that time |
| D12 | MVP scale | **Pilot-sized acceptance**: ~50–100 aircraft, ~500–1,000 daily flights, single hub, single airline entity, single base currency. Enterprise targets (500+ aircraft, 10k daily flights, 10k req/s) become **Phase 2+ architecture goals**; architecture must not preclude them |
| D13 | Guardrails | **Bounded autonomy with hard floors** (see §3 below for the 6 controls) |
| D14 | ONE Order compliance | **Schema-aligned internal model + APIs**: ONE Order semantic structure (Order→OrderItem, OrderOffer, offer validity, EMD-style ancillary lines, servicing as order modifications), validated against ONE Order semantic schema in CI. **No certification claims at MVP.** Success metric rewritten accordingly |
| D15 | AI/ML service language | **Python FastAPI separate service** (per §4.2/6.1). Header corrected to "Rust core services + Python AI/ML service + Rust/Leptos frontend". Boundary rule: **Python never writes inventory directly** — it emits allocation recommendations that the Inventory Service applies through the guardrail layer |
| D16 | Itinerary scope | **Full O&D (origin-destination) inventory in MVP** — user explicitly accepted this is **no longer a 6-month effort** (12+ months). Multi-leg connecting itineraries are in MVP scope |
| D17 | O&D architecture | **Leg capacity = physical truth + O&D control layer**: per-leg Model C inventory (D1/D2/D5) stays as physical truth; an O&D control layer defines per-pair allocation limits and nesting rules. O&D availability = min of constrained availability across all legs; booking decrements all legs **atomically**. Future network optimizer feeds limits into the control layer (no rework) |
| D18 | Remaining infra defaults | NATS confirmed (closes §13 Q4); **no service mesh at MVP** (§13 Q5); **single PostgreSQL cluster**, partitioned by flight date, sharding deferred (§13 Q7); **ML hosting deferred** — CPU inference in Python service, no GPU commitment for MVP (§13 Q3); §13 Q1/Q6 already answered by §4.5.1 (Leptos, CSR/SPA) |
| D19 | O&D limit governance | **Manual RM-set + AI recommendations under the same guardrails**: RM creates/edits `OD_Allocation` limits and nesting rules via UI (with effective dates); AI recommends limit adjustments from O&D demand forecasts; recommendations auto-apply within the same six guardrail controls (D13). One autonomy model for buckets + O&D; tightening O&D to approval-only later is a config change, not a redesign |
| D20 | AI Native agent boundary | **Ops copilot: read tools + guarded write tools.** LLM agent (distinct from Python ML forecasting service) embedded in internal web app for RM/Product Manager/Inventory Controller/Analyst. Read: anything RBAC-scoped (availability, forecasts, catalog, orders, rule explanations). Write: only through existing controlled paths — draft products/pricing rules, propose O&D limits/AI recommendations, prepare servicing actions landing in D13 approval/rollback flows. **Never a second writer to inventory** (D15 single-writer preserved). Every tool call audited (user, prompt, args, result) |
| D21 | LLM config/validation capability | **Provider/model registry + connection validation + per-use-case routing + validation suite.** Admin area (RBAC `admin`-gated) with: provider registry (OpenAI-compatible, Anthropic, Azure OpenAI, Bedrock, on-prem vLLM/Ollama; base URL, server-side credential reference, capability flags); per-model connectivity test + latency probe; **golden-prompt validation suite** (asserts tool-call correctness, JSON-schema compliance, safety checks; pass/fail history per model version); per-use-case routing (`chat_agent`, `explanations`, `draft_generation`, `forecast_narrative`) with parameters + fallback chains. **API keys never reach the frontend** — server-side secret store only; UI shows masked references. Agent resolves its model at runtime through this registry |
| D22 | Chat backend architecture | **New dedicated Python "Agent Service" (FastAPI)**, peer to the AI/ML Service (latency isolation from batch ML). Agent calls core Rust services **through the API Gateway using the acting user's JWT** — RBAC/guardrails enforce exactly as if the user clicked the UI; single-writer rule (D15) holds structurally. Defaults: **SSE** for token streaming (NATS-over-WS stays for inventory events); persistence in PostgreSQL (`ChatSession`, `ChatMessage`, `ToolCallLog`) + Redis for in-flight streaming state; every tool call audited via Audit Service (user, session, prompt hash, tool, args, result, latency); **agent never exceeds caller's role** (analyst → read-only tools automatically) |
| D23 | Chat/LLM phasing | **Phase 2 — first item of Phase 2.** PRD fully specs the AI Native chat + LLM config platform now (Tasks 19–24), but MVP build sequencing is unaffected: MVP's risk budget stays on the inventory transformation (O&D, guardrails, holds). If pilot demos later demand an LLM story, the previously-discussed minimal read-only slice is a strict subset of the Phase 2 build |

**Consequence of D13 floor invariant:** intentional **overbooking is structurally impossible in MVP** → overbooking moves to Phase 2 with its own guardrail semantics (PRD §3.5.2 "overbooking controls" must be re-scoped).

---

## 2. Ordered Edit Tasks for the PRD

### Task 1 — Header block (lines ~1–12)
- Tech Stack → `Rust core services (Gateway, Product, Inventory, Offer, Order, RM, Notification, Audit) + Python AI/ML service (FastAPI) + Rust/Leptos frontend (WASM SPA) + Tailwind CSS`
- MVP Timeline → `12+ months, phased (full O&D inventory in MVP scope per decision log)`
- Add line: `Decision Log: Appendix 14.4 (v2.0 refinement, 2026-12-08)`
- Version → 2.0, Status → `Refined Draft`

### Task 2 — §1.2 Strategic Goals
- "100% ONE Order message compatibility" → "100% of order/offer records validate against the ONE Order semantic schema in CI (no external certification at MVP)"
- Keep "zero RBD lookups"; add "zero RBD codes stored anywhere in the system (virtual RBD mapping dropped — see 14.4 D11)"

### Task 3 — §2.2 Use Cases
- UC1 Dynamic Availability: mention O&D-aware availability (min across legs of an itinerary)
- UC7 Disruption Recovery: multi-leg rebooking consumes/releases capacity across all affected legs atomically via O&D control layer

### Task 4 — §3.1 Product Catalog
- Add: ancillaries carry **capacity caps** tracked as count-based inventory records (bags/meals/lounge per flight/cabin); seat *categories* only — no seat maps in MVP (Phase 2+ with DCS)
- Add: products reference **pricing rules** (D6); catalog = products + attributes + pricing rules + bundle composition rules

### Task 5 — §3.2 Inventory Control (major rewrite)
- **3.2.1**: Delete "Virtual RBD mapping layer" sentence entirely. Specify Model C: per-leg/per-cabin attribute buckets + one independent overflow pool record per cabin; invariant `Σ buckets + pool ≤ cabin_total` enforced on every write (SQLx transaction + optimistic locking)
- **New 3.2.x "O&D Control Layer"**: leg capacity is physical truth; O&D allocation limits + nesting rules per origin-destination pair; O&D availability = min of constrained availability across itinerary legs; atomic multi-leg decrement; network-flow optimizer (Phase 2+) feeds limits, never bypasses controls
- **3.2.2**: Add hierarchical matching order (D5): exact attribute combo → progressively less specific → cabin pool
- **3.2.3**: Rule engine = structured JSON over fixed vocabulary (D7): condition fields (time window, advance purchase, DOW, cabin, O&D pair, segment, channel), operators, actions (open/close/modify allocation, set price modifier); JSON Schema validation on save; rule preview ("show affected flights/O&D pairs"); same engine domain-serves inventory **and pricing** rules
- **3.2.4 Lifecycle**: add hold lifecycle — Redis-backed seat holds with TTL (~20 min), auto-release on expiry, hold→confirm→ticket transitions; schedule comes from seed fixtures + Flight Management UI (D9); add "no overbooking in MVP" boundary statement

### Task 6 — New §3.6 "Guardrails & AI Autonomy Subsystem" (D3/D13/D15)
- AI/ML (Python) emits allocation **recommendations** only; Inventory Service (Rust) is the sole writer of inventory state
- Six guardrail controls, all enforced in Inventory Service before apply:
  1. Capacity cap — max % of cabin capacity per adjustment; full bucket/cabin closure requires human approval
  2. Floor invariant — `available ≥ confirmed + active holds` (oversell structurally impossible)
  3. Rate limit — max one auto-adjustment per flight per N minutes
  4. Manual lock — human can freeze flight/bucket/cabin; AI skips locked items
  5. Audit + rollback — before/after state logged; one-click revert
  6. Circuit breaker — anomaly threshold → auto-pause AI + alert
- Anything beyond caps escalates to Revenue Manager approval queue (UI in §4.6.6)

### Task 7 — §3.3 Offer Management
- Pricing: base price from catalog + pricing-rule adjustments (D6); taxes/fees; single base currency in MVP (multi-currency Phase 2+)
- Offers can span **multi-leg itineraries (O&D)**; offer construction consumes O&D control-layer limits
- Hold step: accepted offer → seat hold (TTL) → order conversion (D8)

### Task 8 — §3.4 Order Management
- Order states: `created (hold active) → payment_authorized (mock) → ticketed → ...`; add mock payment boundary note (interface preserved for real gateway, Phase 3)
- EMD-style ancillary line items per ONE Order semantics (D14); no actual EMD issuance without ticketing partner — state this boundary
- Servicing on connecting itineraries must adjust all legs atomically

### Task 9 — §3.5 Revenue Management
- Forecasts keyed per leg/cabin **and** per O&D pair (D17)
- AI allocation recommendations active from MVP at Level 2 autonomy, bounded by §3.6 guardrails
- "Overbooking controls with ML-predicted no-show rates" → moved to Phase 2 (out of MVP)

### Task 10 — §4.2/§4.4/§4.3 Architecture tables
- §4.2: Inventory Service row += "O&D control layer, hold manager, guardrail enforcement, sole inventory writer"; AI/ML row already Python — add "recommendations only, no direct inventory writes"
- §4.4: ORM row → `SQLx (compile-time checked, sqlx-cli migrations)`; confirm NATS; API protocol row: drop gRPC/service-mesh claims for MVP → `REST (OpenAPI 3.0) + internal gRPC optional; no service mesh at MVP`
- §4.3: keep hybrid topology as **target architecture**; MVP deploys pilot-scale (single region); Debezium CDC → Phase 2+

### Task 11 — §4.6 Screens
- New screen: **Flight Management** (`/flights`) — schedule CRUD, equipment swap, schedule change events (D9)
- §4.6.6 RM screen: add guardrail controls — approval queue for beyond-cap moves, manual locks, AI-change audit list with one-click rollback
- §4.6.1 Availability: add O&D view (itinerary availability = min across legs) and hold indicator column
- §4.6.4 Offer: multi-leg itinerary selection step; price recalculation reflects pricing rules

### Task 12 — §5 Data Model
- §5.2.4 Inventory: add `record_type` enum (`bucket` | `pool`); document invariant; holds reference inventory record
- **New entities**:
  - `OD_Pair` (origin, destination, via legs) + `OD_Allocation` (per pair × cabin × leg: limit, nesting rule, effective dates)
  - `Seat_Hold` (id, flight_id(s), cabin, attribute/bucket ref, seats, expires_at, status: active/confirmed/expired/released)
  - **Unified `Rule` entity with a `domain` discriminator (`inventory` | `pricing`)** — one engine, one rule-builder UI, one audit trail (locked; follows from D6/D7 reusing the same evaluator)
  - `Guardrail_Config` (per cabin/flight/network: capacity cap %, rate limit, lock state)
  - `AI_Recommendation` (id, scope, proposed allocation, before/after state, status: pending/auto-applied/approved/rejected/rolled-back)
- §5.2.7 Order: statuses updated per Task 8; `payment_status` driven by mock gateway in MVP
- §5.2.9 Forecast: keep leg/cabin `Forecast` as-is; add separate **`OD_Forecast`** entity (origin, destination, departure_date, cabin, predicted_pax, confidence bounds, model_version) — locked: O&D demand has different aggregation semantics than per-leg demand, so it gets its own table rather than overloading `Forecast` with nullable keys
- §5.3: SQLx + PostgreSQL 16 confirmed; partitioning by flight date; invariant checks in transactions
- §5.4 Relationships: OD_Pair spans legs; holds belong to inventory records; orders reference itineraries (1..n legs)

### Task 13 — §7 NFRs
- §7.1: API throughput 10,000 req/s → Phase 2+ goal; MVP load-test target sized to pilot network (state: "MVP acceptance load profile = pilot network peak; enterprise 10k req/s is an architecture goal, verified by design review not MVP load test")
- §7.2: rewrite per D12 (pilot acceptance numbers + enterprise as architecture goals)
- Inventory 99.999% target: keep as design target but note MVP pilot deployment is single-region

### Task 14 — §8 Integrations
- Remove GDS from any MVP implication; mark integration table rows with phase (MVP: none external except mock payment; Phase 2: NDC, loyalty; Phase 3: DCS, real payments, GDS-if-ever)
- Add **Mock Payment Service** row (MVP, internal, interface-stable for future gateway)
- §8.3: add endpoints: `/v1/flights`, `/v1/holds`, `/v1/od/allocations`, `/v1/inventory/guardrails`, `/v1/ai/recommendations/{id}/approve|reject|rollback`
- §8.4 events: add `inventory.hold.created` / `inventory.hold.expired` / `inventory.hold.confirmed`, `ai.recommendation.applied`

### Task 15 — §10 Scope & Phasing (restructure)
- MVP (now **12+ months**, full O&D): everything from Tasks 4–14 incl. O&D control layer, guardrails, holds+mock payment, seed+flight UI, rule engine (inventory+pricing)
- **Build sequencing inside MVP** (not scope reduction — O&D is in MVP): Phase A leg inventory/catalog/rules/orders-on-single-leg → Phase B O&D control layer + connecting offers + O&D forecasts → Phase C AI allocation at Level 2 + guardrail UI hardening
- Move out of MVP: overbooking, GraphQL, multi-currency, seat maps, GDS/DCS/real payments, service mesh, CDC/edge sync, **AI Native chat + LLM config platform (D23 — first item of Phase 2, fully specified by Tasks 19–24 but not built in MVP)**
- Phase 2 list updated: **first item = Agent Service + `/assistant` + `/admin/llm` (D20–D22)**; then network-flow optimizer feeding O&D limits, schedule import, overbooking with new guardrail semantics

### Task 16 — §11 KPIs / §12 Risks
- §11: revenue uplift stays Phase 2 target; add guardrail KPIs (AI auto-apply rate, rollback count, escalation volume)
- §12: add risks — "O&D complexity in MVP (accepted; mitigated by build sequencing + atomic decrement tests + floor invariant)", "AI guardrail bypass bugs (mitigated: single-writer rule, invariant in DB constraints + transactional checks)", "timeline expansion from full O&D (accepted by stakeholder)"

### Task 17 — §13 Open Questions → resolve all 8
Replace section with "Resolved Decisions" table mapping each original question to its answer (Leptos/CSR per 4.5.1; SQLx; ML hosting deferred/CPU; NATS; no service mesh at MVP; WASM SPA; single PostgreSQL cluster; virtual RBD dropped permanently). Keep a short "Remaining future decisions" list (GDS approach if ever pursued, network optimizer vendor/build, multi-currency).

### Task 18 — §14 Appendix
- Glossary additions: O&D, seat hold/TTL, guardrail, allocation limit, nesting rule, mock payment boundary
- **New §14.4 Decision Log**: the D1–D23 decision table from this plan, dated 2026-12-08, so the PRD is self-contained for the PI agent

### Task 19 — New §3.7 "AI Native Agent & Chat" (D20/D22)
- Agent = LLM ops copilot, **distinct from the Python ML forecasting/allocation service** (D15): interactive chat, tool-calling, explanations, draft generation
- Capability matrix by role (maps to D20): read tools (availability+why, forecasts, catalog, orders, rule/O&D-limit explanations) for all internal roles; guarded write tools (draft product/pricing rules, propose O&D limits & AI recommendations, prepare servicing actions into D13 approval/rollback flows) for `revenue_manager`/`product_manager`; `analyst` read-only
- Hard rules: agent is never a second inventory writer (all mutations via existing service APIs + guardrails); agent never exceeds caller's RBAC; every tool call audited
- Model resolution at runtime via D21 registry (`chat_agent` use case, fallback chains)
- UX contract: SSE token streaming; tool-call transparency panel (tool name, args, result per step); sessions persist and survive reload

### Task 20 — New screens in §4.6
- **`/admin/llm`** (RBAC `admin`): provider registry (base URL, masked credential reference, capability flags), model validation (connectivity test, latency probe, golden-prompt suite with pass/fail history per model version), per-use-case routing table (`chat_agent`, `explanations`, `draft_generation`, `forecast_narrative`) with parameters + fallback chain editor
- **`/assistant`**: chat UI — session list, streaming responses, tool-call transparency panel, stop/regenerate; **contextual deep links** ("Ask Assistant") from availability, RM, orders, and catalog screens that carry page context (flight_id, order_id, rule_id) into the first prompt
- Security note on both screens: keys never in frontend; credential fields are secret-store references only

### Task 21 — §4.2/§4.3/§4.4 architecture tables
- §4.2 service table: add **Agent Service** row (Python FastAPI; PostgreSQL + Redis; SSE via gateway; deployed **core**, same zone as API Gateway to minimize tool-call latency)
- §4.3: Agent Service + LLM registry in core; outbound calls to external LLM providers traverse the WAF/egress path (or on-prem vLLM for data-residency-sensitive deployments — note as deployment option)
- §4.4 tech stack: add LLM client layer (provider-abstracted, via registry), SSE streaming row

### Task 22 — §5 data model additions (D21/D22)
- `LlmProvider` (id, name, type, base_url, credential_ref, capability flags, is_active)
- `LlmModel` (id, provider_id, model_name, context_window, supports_tool_calling, supports_streaming, validation_status)
- `ModelRouting` (use_case → provider/model, parameters, fallback_chain, effective dates)
- `ValidationRun` (model_id, suite_version, per-prompt results, pass/fail, timestamp) — golden-prompt suite history
- `ChatSession` (id, user_id, title, created_at, last_message_at), `ChatMessage` (session_id, role, content, tool_calls JSONB, token counts), `ToolCallLog` (session/message refs, user_id, tool, args_hash, result_summary, latency, status)
- Relationships + §5.3 notes (chat tables not partitioned; ToolCallLog append-only)

### Task 23 — §8 APIs & events additions
- Endpoints: `POST /v1/agent/chat` (SSE stream), `GET /v1/agent/sessions`, `GET/DELETE /v1/agent/sessions/{id}`, `GET/POST /v1/admin/llm/providers`, `.../models`, `.../routing`, `POST /v1/admin/llm/validation/runs`, `GET /v1/admin/llm/validation/runs`
- Events (NATS): `agent.tool.invoked`, `agent.tool.blocked` (RBAC/guardrail rejection), `llm.model.validation.failed`, `llm.provider.degraded`
- API Gateway: SSE passthrough config; per-user chat rate limits; tool-call allowlist enforced gateway-side

### Task 24 — §9 security, §11 KPIs, §12 risks, §14.1 glossary
- §9: LLM credentials in KMS/secret store with rotation; **prompt-injection defenses** (tool allowlist, JSON-schema arg validation, no LLM-generated SQL, write tools only through guardrail paths); **PII minimization in prompts** (passenger documents/tokens masked before reaching any LLM, especially external providers); data-residency note (external provider vs on-prem vLLM); audit retention for ToolCallLog
- §11 KPIs: agent tool-call success rate, golden-prompt validation pass rate, chat task completion (user-rated), latency p95 of streamed first token
- §12 risks: hallucinated operational advice (mitigate: agent must cite system-of-record data via tool results; writes never auto-apply outside guardrails), provider outage (fallback chains + on-prem option), prompt injection (defenses above), cost runaway (per-user rate limits at MVP; token/cost tracking Phase 3)
- §14.1 glossary: AI Native agent, tool call, SSE, golden-prompt validation suite, model routing, fallback chain

---

## 3. Validation Checklist (run after edits)

1. `rg -i "virtual rbd|yew|6-12 months|10,000 req/s" prd/airline_rbd_less_inventory_prd.md` → only allowed hits: glossary RBD definitions, §12 parallel-run risk if intentionally kept, Phase 2+ goal statements clearly labeled
2. Cross-consistency: header timeline ↔ §7.2 ↔ §10 ↔ §11 all say pilot-scale MVP + 12+ months + full O&D
3. Every §4.6 screen traces to an API endpoint in §8.3 and entities in §5
4. Invariant `Σ buckets + pool ≤ cabin_total` and floor `available ≥ confirmed + holds` appear in §3.2, §3.6, and §5.3
5. Python-service boundary ("recommendations only, no direct writes") appears in §3.6, §4.2, §6.1
6. Decision log (§14.4) matches this plan's decision table exactly (D1–D23, including final phasing decision)
7. Agent/chat consistency: single-writer rule + RBAC-scoping + audit appear in §3.7, §4.6 screens, §8 endpoints/events, and §9 security; no place implies the agent writes inventory directly or sees secrets
8. Read-through test: could a PI agent implement Inventory Service, Offer Service, Guardrails, and the Agent Service without inventing any undone design? Fix any gap found.

## 4. Next Steps (advise to user after PRD v2.0)

1. Switch to an implementation-capable agent to apply these PRD edits (plan mode cannot modify non-plan files)
2. Generate OpenAPI 3.0 contracts for the §8.3 endpoints as the next artifact before code (PI agent input)
3. Create ADRs (or rely on §14.4) for D1/D17 inventory+O&D architecture — the two highest-risk decisions
4. Define the seed fixture network (single hub, ~20 routes) so Phase A development is demoable end-to-end
5. PI agent should build in MVP sequencing: Phase A (leg inventory) → Phase B (O&D) → Phase C (AI+guardrails)

## 5. Risks to the PRD refinement itself

- D16/D17 (full O&D in MVP) is the dominant timeline risk; mitigations (build sequencing, single-writer rule, DB-enforced invariants) are now explicit in the PRD, but the PI agent should re-flag timeline if Phase B slips
- Resolved during refinement: unified `Rule` entity with `domain` discriminator (inventory | pricing) locked in Task 12 — one engine, one UI, one audit trail
- No open design decisions remain; all 23 decisions (D1–D23) are user-confirmed. The only future-decision items are explicitly deferred in the PRD: GDS approach (if ever pursued), network-optimizer build-vs-buy, multi-currency, token/cost tracking (Phase 3)