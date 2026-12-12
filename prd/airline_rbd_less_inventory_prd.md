# Product Requirements Document
## AI-Native Airline Product Management & Stockkeeper System with RBD-less Inventory Management

**Document Version:** 2.0  
**Date:** 2026-12-08  
**Status:** Refined Draft  
**Product:** Airline RBD-less Inventory System  
**Tech Stack:** Rust core services (Gateway, Product, Inventory, Offer, Order, RM, Notification, Audit) + Python AI/ML service (FastAPI) + Rust/Leptos frontend (WASM SPA) + Tailwind CSS  
**Airline Type:** Full-Service Network Carrier  
**Standards:** IATA ONE Order + Offer/Order  
**MVP Timeline:** 12+ months, phased (full O&D inventory in MVP scope per decision log)  
**Decision Log:** Appendix 14.4 (v2.0 refinement, 2026-12-08)  
**Deployment:** Hybrid (Core On-Prem, Edge in Cloud) — MVP deploys pilot-scale, single region (§4.3)

---

## 1. Product Vision and Goals

### 1.1 Vision

To be the first AI-native airline retailing platform that replaces traditional RBD-based inventory control with a pure attribute-based, real-time inventory management system. This system will enable full-service network carriers to sell any combination of products (flights, ancillaries, bundles) dynamically, without being constrained by legacy booking class structures, while maximizing revenue through AI-driven demand forecasting, dynamic availability, and personalized offer construction.

### 1.2 Strategic Goals

| Goal | Description | Success Metric |
|------|-------------|----------------|
| Eliminate RBD constraints | Remove traditional booking class limitations from inventory control | 100% attribute-based inventory; zero RBD lookups in new code path; zero RBD codes stored anywhere in the system (virtual RBD mapping dropped — see §14.4 D11) |
| Real-time availability | Sub-100ms inventory availability checks across all channels | p99 latency < 100ms for availability queries |
| AI-driven revenue optimization | ML models automatically adjust availability, pricing, and offers | 3-5% revenue uplift vs. traditional RM systems |
| IATA ONE Order compliance | Full alignment with modern retailing standards | 100% of order/offer records validate against the ONE Order semantic schema in CI (no external certification at MVP) |
| Greenfield deployment | No legacy PSS dependency; clean integration architecture | Zero integration with legacy reservation systems required |

### 1.3 Business Outcomes

- **Faster time-to-market** for new products and fare brands (days vs. months)
- **Higher revenue per available seat mile (RASM)** through dynamic availability and personalized pricing
- **Lower operational cost** by eliminating complex RBD mapping and maintenance
- **Improved customer experience** through relevant, dynamically constructed offers
- **Reduced distribution complexity** via standards-based APIs (NDC, ONE Order)

---

## 2. Target Users and Key Use Cases

### 2.1 Primary Users

| User Persona | Role | Key Responsibilities |
|-------------|------|---------------------|
| Revenue Manager | Optimizes revenue across network | Sets demand forecasts, monitors load factors, adjusts inventory controls |
| Inventory Controller | Manages seat availability per flight | Reviews availability, manages seat holds and manual locks, manages inventory rules (§3.6 guardrails) |
| Product Manager (Airline) | Defines product catalog | Creates fare brands, ancillaries, bundles; sets product attributes |
| Commercial Analyst | Analyzes performance | Builds reports, identifies trends, recommends pricing actions |
| Airline IT / System Admin | Operates the platform | Deploys services, monitors health, manages integrations |
| Distribution Channel Partner | Consumes inventory via API | Travel agencies, OTAs, airline website/mobile app (GDS distribution deferred — §14.4 D11) |

### 2.2 Key Use Cases

1. **Dynamic Availability Check** — A customer searches for a flight; the system returns real-time availability based on attribute-based rules, not RBD buckets. For multi-leg itineraries, availability is O&D-aware: the minimum constrained availability across all legs of the itinerary (§3.2.4).

2. **Offer Construction** — The system dynamically builds an offer combining flight + seat + bag + meal based on customer context, loyalty status, and purchase history.

3. **AI-Driven Inventory Adjustment** — ML models detect demand patterns and automatically adjust availability curves for upcoming flights; adjustments auto-apply at Level 2 autonomy within the §3.6 guardrail controls.

4. **Product Catalog Management** — A product manager creates a new "Premium Economy + Lounge Access" bundle and defines its attribute rules across the network.

5. **Order Management** — After booking, the system converts an offer to an order (via a seat-hold step, §3.2.5), manages servicing (changes, cancellations), and maintains ONE Order semantic compliance (CI schema validation, §14.4 D14).

6. **Revenue Management Automation** — The system recommends or autonomously executes pricing and availability adjustments (within §3.6 guardrails) based on competitor pricing, demand signals, and historical performance.

7. **Disruption Recovery** — During irregular operations, the system re-books affected passengers, re-optimizes inventory, and generates recovery offers. For connecting itineraries, rebooking consumes/releases capacity across all affected legs atomically via the O&D control layer (§3.2.4).

---

## 3. Core Features and Workflows

### 3.1 Product Catalog Management

**3.1.1 Product Definition**
- Create and manage fare brands (Economy, Premium Economy, Business, First) with attribute definitions
- Define ancillary products (checked bags, seat selection, meals, lounge access, Wi-Fi)
- Ancillaries carry **capacity caps** tracked as count-based inventory records (bags/meals/lounge availability per flight × cabin); seat selection offers seat **categories** only — seat maps and specific seat assignment are Phase 2+ with DCS integration (§14.4 D4)
- Create product bundles with pricing rules and availability constraints
- Products reference **pricing rules** (§3.2.3 rule engine, `domain=pricing`); the catalog is products + attributes + pricing rules + bundle composition rules (§14.4 D6/D7)
- Manage product lifecycle (draft, active, deprecated, retired)
- Version-controlled product catalog with audit trail

**3.1.2 Attribute-Based Product Modeling**
- Each product defined by attributes: cabin, fare type, refundability, changeability, baggage allowance, seat selection, priority boarding, lounge access, etc.
- Attribute inheritance (network-level defaults overridden by route-level, then flight-level)
- Attribute compatibility rules (which ancillaries can be combined with which fare brands)
- Dynamic attribute calculation based on customer context (loyalty tier, corporate contract, channel)

**3.1.3 Catalog Workflow**
```
Draft Product → Review → Approve → Publish → Activate → Deprecate → Retire
     ↑                                              ↓
   ←────────────── Version Control ─────────────────┘
```

### 3.2 Inventory Control (RBD-less)

**3.2.1 Capacity-Based Inventory — Model C Hybrid (§14.4 D1/D2)**
- Physical capacity per flight leg (seats by cabin)
- No booking class buckets; inventory tracked as raw seat counts per attribute combination
- **Hybrid model**: per-leg, per-cabin **attribute buckets** (one inventory record per attribute combination) + one shared **cabin-level overflow pool** per cabin
- The overflow pool is an **independent inventory record** with its own `blocked_seats`/`hold_seats` counters — not a derived view
- **Invariant (enforced on every write):** `Σ attribute buckets + pool ≤ cabin_total` — validated inside a SQLx transaction with optimistic locking (§5.3)
- Any legacy distribution compatibility layer (virtual RBD mapping) is **dropped permanently** (§14.4 D11); any future GDS distribution requires a separate design at that time

**3.2.2 Attribute-Based Availability + Hierarchical Matching (§14.4 D5)**
- Availability determined by evaluating attribute rules against remaining capacity
- Example: "Business class flexible fare available if: remaining Business seats > 5 AND day-of-week in [Mon-Fri] AND departure > 7 days out"
- Product → inventory matching follows **hierarchical fallback**: most-specific attribute combination first → progressively less-specific combinations → cabin overflow pool as last resort
- **O&D-aware availability**: for a multi-leg itinerary, availability = **minimum of constrained availability across all legs** (O&D control layer, §3.2.4)
- Real-time recalculation on every inventory change (booking, hold creation/expiry/confirmation, cancellation, schedule change)

**3.2.3 Inventory & Pricing Rules Engine — Structured JSON (§14.4 D6/D7)**
- One rule engine serves **both inventory and pricing** domains; rules are stored as structured JSON (JSONB `conditions`/`actions`) over a **fixed condition/action vocabulary**, evaluated by a typed Rust evaluator
- Condition fields: time window, advance purchase, day-of-week, cabin, O&D pair, segment, channel, customer segment (loyalty tier, corporate)
- Actions: open/close/modify allocation (inventory domain); set price modifier (pricing domain — base price + rule adjustments for time-to-departure, advance purchase, demand signals)
- Rule priority and conflict resolution
- **JSON Schema validation on save** — rules referencing unknown vocabulary are rejected
- Rule preview / impact analysis: "show affected flights / O&D pairs" before activation
- Custom DSL is Phase 2+ only if the fixed vocabulary proves insufficient

**3.2.4 O&D Control Layer (§14.4 D16/D17/D19)**
- **Leg capacity = physical truth**: per-leg Model C inventory (§3.2.1) remains the source of physical truth
- The **O&D control layer** defines per-origin-destination-pair allocation limits and nesting rules (`OD_Pair` / `OD_Allocation`, §5.2.10–5.2.11)
- O&D availability = min of constrained availability across itinerary legs; booking a connecting itinerary **decrements all legs atomically** (single SQLx transaction)
- Servicing changes (rebooking, date change, cancellation) adjust all legs of the itinerary atomically
- Governance: RM creates/edits limits and nesting rules via UI with effective dates; AI recommends limit adjustments from O&D demand forecasts and they auto-apply within the same §3.6 guardrail controls; tightening O&D to approval-only later is a configuration change, not a redesign
- Future network-flow optimizer (Phase 2+) feeds limits into the control layer; it never bypasses controls

**3.2.5 Inventory Lifecycle & Seat Holds (§14.4 D8/D9)**
- Schedule bootstrap: deterministic seed fixtures (JSON) covering the sample single-hub network + **Flight Management CRUD UI** (create/edit flights, equipment swap, schedule change); external schedule import (ERPSpec/OAG) → Phase 2+
- Flight creation (schedule load or fixture)
- Inventory opening (typically 330-365 days before departure)
- **Seat holds**: offer acceptance creates a Redis-backed hold with TTL (~20 minutes), auto-released on expiry; hold → confirm → ticket transitions (§3.3.3, §3.4, §5.2.12)
- Continuous availability recalculation
- Flight closure (departure + buffer)
- Post-flight reconciliation
- **No overbooking in MVP**: the floor invariant (`available ≥ confirmed + active holds`, §3.6) makes intentional oversell structurally impossible

### 3.3 Offer Management

**3.3.1 Offer Construction**
- Real-time offer assembly based on customer request (shopping request), including **multi-leg itineraries (O&D)**; offer construction consumes O&D control-layer limits (§3.2.4)
- Dynamic bundling of flight + ancillaries based on customer context
- Offer personalization using AI models (which products to show, in what order, at what price)
- Offer validity window (time-limited pricing)

**3.3.2 Offer Pricing**
- Base price from product catalog + **rule-based adjustments** (time-to-departure, advance purchase, demand signals) via the same rule engine as inventory (`domain=pricing`, §3.2.3, §14.4 D6)
- Ancillary pricing rules (bundled vs. à la carte)
- Tax and fee calculation
- Single base currency in MVP (multi-currency is Phase 2+)

**3.3.3 Offer Lifecycle**
```
Shopping Request → Offer Construction → Offer Pricing → Offer Presentation → Offer Acceptance → Seat Hold (TTL) → Order Conversion
        ↑                                                               ↓
   ←─────────────── Offer Expiration / Revocation ──────────────────────┘
```
- **Hold step (§14.4 D8):** an accepted offer creates a seat hold (Redis TTL ~20 min); order conversion confirms the hold, expiry auto-releases it

### 3.4 Order Management

**3.4.1 Order Creation**
- Convert accepted offer to order (confirming the underlying seat hold, §3.2.5)
- ONE Order semantic order record (Order→OrderItem, OrderOffer, offer validity; validated against the ONE Order semantic schema in CI — no certification claim at MVP, §14.4 D14)
- Passenger details, payment (mock gateway in MVP), ticketing
- EMD-style ancillary line items per ONE Order semantics; no actual EMD issuance without a ticketing partner — stated boundary (§14.4 D14)

**3.4.2 Order Servicing**
- Changes (rebooking, date change, cabin upgrade)
- Cancellations and refunds
- Partial changes (add ancillary to existing order)
- Involuntary changes (schedule change, equipment swap)
- Servicing on connecting itineraries must adjust all legs atomically via the O&D control layer (§3.2.4)

**3.4.3 Order States**
```
Created (hold active) → Payment Authorized (mock) → Ticketed → Checked-in → Boarded → Flown → Closed
     ↓                       ↓                        ↓
  Cancelled          Expired / Failed          Changed / Refunded / Voided
```
- **Two-step hold → confirm flow (§14.4 D8):** the order starts `created` while the seat hold is active; the **mock payment endpoint** (clearly non-production) transitions the order to `payment_authorized`/`ticketed`; a real payment gateway slots in later behind the same interface (Phase 3)

### 3.5 Revenue Management

**3.5.1 Demand Forecasting**
- ML models predict demand per flight, date, cabin, and attribute combination, **and per O&D pair** (`OD_Forecast`, §5.2.15 — O&D demand has different aggregation semantics than per-leg demand)
- Features: historical bookings, search volume, competitor pricing, events, seasonality, day-of-week
- Forecast horizon: 365 days, updated daily
- Confidence intervals for uncertainty quantification

**3.5.2 Dynamic Availability Optimization**
- AI models adjust availability curves based on demand forecasts
- Automatically open/close attribute combinations
- AI allocation recommendations (buckets **and** O&D limits) active from MVP at **Level 2 autonomy** — auto-apply within the §3.6 guardrail controls, human override/lock always available (§14.4 D2/D3/D19)
- Overbooking controls with ML-predicted no-show rates → **Phase 2** (structurally impossible in MVP due to the floor invariant, §3.6, §14.4 D13)
- A/B testing framework for inventory strategies

**3.5.3 Revenue Management Automation**
- Automated fare filing recommendations
- Competitor price response (track and respond to competitor fares)
- Interline and codeshare inventory synchronization
- Revenue leakage detection (booking pattern anomalies)

### 3.6 Guardrails & AI Autonomy Subsystem (§14.4 D3/D13/D15)

**Autonomy model:** Level 2 — AI auto-applies changes within guardrails; human override and manual lock always available.

**Single-writer rule (D15):** The AI/ML service (Python FastAPI) emits allocation **recommendations only** — it never writes inventory state directly. The Inventory Service (Rust) is the **sole writer** of inventory state; it applies recommendations only after every change passes all six guardrail controls below.

**Six guardrail controls (all enforced in the Inventory Service before apply):**

| # | Control | Behavior |
|---|---------|----------|
| 1 | Capacity cap | Max % of cabin capacity per adjustment; full bucket/cabin closure requires human approval |
| 2 | Floor invariant | `available ≥ confirmed + active holds` — oversell is structurally impossible in MVP |
| 3 | Rate limit | Max one auto-adjustment per flight per N minutes (configurable) |
| 4 | Manual lock | Human can freeze a flight/bucket/cabin; AI skips locked items |
| 5 | Audit + rollback | Before/after state logged for every change; one-click revert |
| 6 | Circuit breaker | Anomaly threshold breach → auto-pause AI adjustments + alert |

- Anything beyond caps escalates to the Revenue Manager approval queue (§4.6.6)
- Guardrail configuration per cabin/flight/network (`Guardrail_Config`, §5.2.13); every AI-driven change is recorded as an `AI_Recommendation` (§5.2.14) and emits events (§8.4)
- The same guardrails govern O&D allocation-limit changes (§3.2.4) — one autonomy model for buckets + O&D

### 3.7 AI Native Agent & Chat (Phase 2 — first item; fully specified now, §14.4 D20/D22/D23)

> **Phasing (D23):** the agent/chat platform is the **first item of Phase 2**. MVP build sequencing is unaffected — the MVP risk budget stays on the inventory transformation (O&D, guardrails, holds). This section specifies the capability completely so Phase 2 needs no re-design; a minimal read-only slice is a strict subset of it.

**3.7.1 What the Agent Is (and Is Not)**
- An **LLM-based ops copilot** embedded in the internal web app for RM / Product Manager / Inventory Controller / Analyst: interactive chat, tool-calling, explanations, draft generation
- **Distinct from the Python ML forecasting/allocation service** (§6.1): the ML service does batch inference and emits recommendations; the agent does interactive tool use
- Backend: **dedicated Python Agent Service (FastAPI)**, peer to the AI/ML service (latency isolation from batch ML), deployed core next to the API Gateway (§4.2)

**3.7.2 Capability Matrix by Role (D20)**
- Read tools (all internal roles, RBAC-scoped): availability + why-explanations, forecasts, catalog, orders, rule/O&D-limit explanations
- Guarded write tools (`revenue_manager` / `product_manager` only): draft products/pricing rules, propose O&D limits and AI recommendations, prepare servicing actions — all landing in the §3.6 approval/rollback flows, never applied directly
- `analyst`: read-only tools automatically
- **Hard rules:** the agent is never a second inventory writer (all mutations go through existing service APIs + guardrails — the single-writer rule is preserved structurally); the agent never exceeds the caller's RBAC; every tool call is audited (user, session, prompt hash, tool, args, result, latency)

**3.7.3 Architecture & Boundaries (D22)**
- The agent calls core Rust services **through the API Gateway using the acting user's JWT** — RBAC/guardrails enforce exactly as if the user clicked the UI
- Token streaming via **SSE**; NATS-over-WS remains for inventory events
- Persistence: PostgreSQL (`ChatSession`, `ChatMessage`, `ToolCallLog`, §5.2.20–5.2.22) + Redis for in-flight streaming state
- Model resolution at runtime via the LLM registry (D21, §5.2.16–5.2.19): `chat_agent` use case with parameters + fallback chains; **API keys never reach the frontend** — server-side secret store only, UI shows masked references

**3.7.4 UX Contract**
- Chat UI at `/assistant` (§4.6.10): session list, streaming responses, tool-call transparency panel (tool name, args, result per step), stop/regenerate
- Sessions persist and survive reload
- Contextual deep links ("Ask Assistant") from availability, RM, orders, and catalog screens carry page context (`flight_id`, `order_id`, `rule_id`) into the first prompt

---

## 4. System Architecture

### 4.1 High-Level Architecture

```
┌─────────────────────────────────────────────────────────────────────┐
│                      CLIENT / CHANNEL LAYER                          │
├─────────────────┬─────────────────┬─────────────────┬───────────────┤
│  Airline Website│  Mobile App     │  NDC API        │  ONE Order API│
│  (Rust + TW)    │  (Rust + TW)    │  (REST/GraphQL) │  (REST/JSON)  │
└─────────────────┴─────────────────┴─────────────────┴───────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────────────┐
│                    API GATEWAY (Rust - Axum/Actix)                  │
│  AuthN/AuthZ, Rate Limiting, Request Routing, Protocol Translation  │
└─────────────────────────────────────────────────────────────────────┘
                              │
        ┌─────────────────────┼─────────────────────┐
        ▼                     ▼                     ▼
┌──────────────┐  ┌──────────────┐  ┌──────────────┐
│  Offer Svc   │  │ Inventory Svc│  │ Product Svc  │
│  (Rust)      │  │   (Rust)     │  │   (Rust)     │
└──────────────┘  └──────────────┘  └──────────────┘
        │                     │                     │
        ▼                     ▼                     ▼
┌──────────────┐  ┌──────────────┐  ┌──────────────┐
│  Order Svc   │  │  RM Svc      │  │ AI/ML Svc    │
│  (Rust)      │  │   (Rust)     │  │   (Python)   │
└──────────────┘  └──────────────┘  └──────────────┘
        │                     │                     │
        └─────────────────────┼─────────────────────┘
                              ▼
┌─────────────────────────────────────────────────────────────────────┐
│                    DATA LAYER                                        │
│  • PostgreSQL (Primary)  • Redis (Cache/Sessions)                    │
│  • TimescaleDB (Time-series forecasts)  • NATS (Event bus)           │
│  • Object Storage (Documents, logs)                                 │
└─────────────────────────────────────────────────────────────────────┘
```

### 4.2 Service Decomposition

| Service | Responsibility | Tech | Data Store |
|---------|---------------|------|------------|
| API Gateway | Request routing, auth, rate limiting, SSE passthrough, tool-call allowlist | Rust (Axum) | Redis |
| Product Service | Catalog CRUD, attribute management, capacity-cap definitions | Rust (Actix) | PostgreSQL |
| Inventory Service | Availability checks, seat allocation, **O&D control layer, hold manager, guardrail enforcement, sole inventory writer** (§3.2, §3.6) | Rust (Actix) | PostgreSQL + Redis |
| Offer Service | Offer construction, rule-based pricing | Rust (Actix) | PostgreSQL |
| Order Service | Order lifecycle, servicing, mock-payment integration | Rust (Actix) | PostgreSQL |
| RM Service | Demand forecasting, availability optimization, approval queue | Rust (Actix) | TimescaleDB |
| AI/ML Service | ML model inference, personalization — **recommendations only, no direct inventory writes** (§3.6) | Python (FastAPI) | PostgreSQL + S3 |
| Agent Service (**Phase 2**, §3.7) | AI Native chat agent, tool orchestration, SSE streaming; deployed core, same zone as API Gateway to minimize tool-call latency | Python (FastAPI) | PostgreSQL + Redis |
| Notification Service | Email, SMS, push notifications | Rust (Actix) | PostgreSQL |
| Audit Service | Audit logging, compliance (incl. agent `ToolCallLog` retention) | Rust (Actix) | PostgreSQL + Object Storage |

### 4.3 Deployment Architecture (Hybrid)

> **Deployment note:** the hybrid topology below is the **target architecture**; the MVP deploys pilot-scale in a **single region** (§14.4 D12/D18). The architecture must not preclude the enterprise target.

**Core (On-Premises):**
- Product Service, Inventory Service, Order Service, RM Service
- Agent Service + LLM registry (Phase 2, §3.7)
- Primary databases (PostgreSQL, TimescaleDB)
- Event bus (NATS)
- Low-latency inventory checks (< 10ms local)

**Edge (Cloud):**
- API Gateway, Offer Service (caching layer), AI/ML Service
- CDN for static assets
- Web application firewall
- Global load balancing
- Outbound calls to external LLM providers traverse the WAF/egress path; on-prem vLLM/Ollama is the deployment option for data-residency-sensitive installations (§14.4 D21)

**Data Synchronization (Phase 2+):**
- Change data capture (Debezium) from on-prem to cloud → Phase 2+ (MVP: single region, single PostgreSQL cluster)
- Read replicas in cloud for distribution APIs → Phase 2+
- Asynchronous replication with conflict resolution → Phase 2+

### 4.4 Technology Stack

| Layer | Technology | Rationale |
|-------|-----------|-----------|
| Backend Language | Rust | Memory safety, performance, concurrency |
| Backend Framework | Actix-web / Axum | High-performance async web framework |
| Frontend Language | Rust (Leptos) | Type-safe frontend, WASM compilation; CSR/SPA per §4.5.1 (Yew not used) |
| Styling | Tailwind CSS | Utility-first CSS, rapid UI development |
| Frontend Build | wasm-pack / trunk | Rust to WASM compilation |
| ORM / DB Access | SQLx | Async, compile-time-checked SQL, JSONB via `serde_json::Value`; migrations via `sqlx-cli` (§14.4 D10) |
| Primary DB | PostgreSQL 16 | ACID compliance, JSONB for flexible attributes; single cluster partitioned by flight date (§14.4 D18) |
| Time-series DB | TimescaleDB | Forecast data, metrics |
| Cache | Redis 7 | Session cache, availability cache, seat-hold TTL (§3.2.5) |
| Event Bus | NATS | Lightweight, high-throughput messaging (confirmed, §14.4 D18) |
| ML Framework | PyTorch / scikit-learn | Demand forecasting, personalization (CPU inference in MVP; GPU deferred, §14.4 D18) |
| LLM Client Layer | Provider-abstracted client via LLM registry (§3.7, §5.2.16–5.2.19) | Agent resolves models at runtime; keys never in frontend (Phase 2) |
| Streaming | SSE (agent chat) + WebSocket/NATS-over-WS (inventory events) | Token streaming for chat; live seat updates |
| Container | Docker + Kubernetes | Orchestration, scaling |
| API Protocol | REST (OpenAPI 3.0) + internal gRPC optional; **no service mesh at MVP** (§14.4 D18) | Multiple consumer types; GraphQL deferred to Phase 2+ |
| Standards | IATA ONE Order, NDC 21.3+ | Airline retailing compliance (ONE Order: semantic schema validation in CI at MVP, §14.4 D14) |

---

### 4.5 Frontend Architecture & Stack Decisions

**4.5.1 Framework & Rendering**
- Framework: **Leptos** (Rust, signals-based reactivity, CSR/SPA)
- Rendering model: **Client-side rendering (SPA)** — no server-side rendering, optimized for dashboard-style internal tools with frequent real-time updates
- Build: `wasm-pack` / `trunk`, compiling Rust to WASM
- Styling: **Tailwind CSS** (utility-first)
- Routing: **File-system routing** (Leptos auto-generates routes from `routes/` folder)
- State management: **Leptos signals + Context** (`RwSignal`/`ReadSignal` for reactive state, Context providers for shared state like session, inventory, flight context)
- API client: **reqwest + custom fetch wrapper** (auth headers, JSON serialization, error normalization, retry on transient failure)
- Real-time updates: **WebSockets (NATS over WS)** — frontend subscribes to `inventory.seat.allocated` / `inventory.seat.released` events and updates seat counts live without refresh

**4.5.2 Authentication & Access Control**
- Login page (username/password or OAuth provider)
- JWT stored in memory/localStorage, sent as `Authorization: Bearer` header on API requests
- Role-based route guards redirect users based on RBAC role (`admin`, `revenue_manager`, `product_manager`, `analyst`, `api_client`)
- Role-based UI: hide/show menu items and actions by role

**4.5.3 Error Handling & Loading States**
- Toast notifications for API errors (e.g., "Failed to load inventory")
- Skeleton loaders while fetching data
- Empty-state illustrations when no data exists (e.g., "No orders found")
- Retry button on failed requests
- 401/403 responses trigger redirect to login or access-denied page

---

### 4.6 Frontend Screens & User Flows

**4.6.1 Dynamic Availability Check** — *User: Inventory Controller*
- Route: `/inventory/availability`
- Purpose: Check seat availability for a flight, view remaining seats by cabin × attribute combination, watch live changes
- Key features:
  - Flight/date selector dropdown
  - Attribute grid: rows = cabins (Y, C, F), columns = attribute combos (e.g., "Flexible", "Restricted", "Refundable"); overflow pool shown as a distinct column per cabin
  - Each cell shows available / total seats, color-coded by availability level (green = ample, amber = low, red = closed)
  - **Hold indicator column**: active seat holds per cell (count + expiry countdown)
  - **O&D view**: itinerary availability = min across legs (O&D control layer); multi-leg input via the same availability endpoint
  - WebSocket subscription pushes live updates when seats are allocated or released
  - Filter by attribute combination, cabin, or availability status
- API: `POST /v1/inventory/availability`, `GET /v1/holds`, WebSocket `inventory.seat.allocated` / `inventory.seat.released`

**4.6.2 Product Catalog Management** — *User: Product Manager (Airline)*
- Route: `/products`
- Purpose: Create and manage fare brands, ancillaries, and bundles
- Key features:
  - Catalog table: code, name, category (fare/ancillary/bundle/service), base price, currency, active status
  - Click row → detail editor form: attributes (cabin, fare type, refundability, changeability, baggage allowance, seat selection, priority boarding, lounge access), lifecycle state (draft/active/deprecated/retired), version history
  - Create/edit/delete via modal or dedicated page
  - Attribute inheritance display (network-level → route-level → flight-level overrides)
- API: `GET/POST /v1/products`, `GET/PUT/DELETE /v1/products/{id}`

**4.6.3 Rules Engine (Inventory + Pricing)** — *User: Revenue Manager / Product Manager*
- Route: `/rules`
- Purpose: Define declarative rules in **both domains** — inventory (open/close attribute combinations, modify allocations) and pricing (price modifiers) — through one rule-builder UI, one engine, one audit trail (§3.2.3, §14.4 D6/D7)
- Key features:
  - Domain selector (`inventory` | `pricing`)
  - Rule builder form: scope (flight/route/network/O&D pair/customer segment), priority, conditions (time window, advance purchase, day-of-week, cabin, O&D pair, segment, channel), actions (open/close/modify allocation; set price modifier)
  - JSON Schema validation feedback on save (unknown vocabulary rejected with field-level errors)
  - Rule preview / impact analysis: "show affected flights / O&D pairs" before activation
  - Existing rule list with toggle active/inactive; rule priority and conflict resolution display; effective date range picker
- API: `GET/POST /v1/rules?domain=inventory|pricing`, `GET/PUT/DELETE /v1/rules/{id}`

**4.6.4 Offer Construction** — *User: Distribution Channel Partner / Commercial Analyst*
- Route: `/offers/create`
- Purpose: Build an offer combining flight(s) + seat + bag + meal based on customer context, including multi-leg itineraries
- Key features (step-by-step flow):
  1. Flight selection: single flight or **multi-leg itinerary (O&D)**; cabin per leg
  2. Ancillary bundling: add checked bags, seat categories, meals, lounge access, Wi-Fi (count-based caps enforced)
  3. Offer preview: dynamic price recalculation as items are added — reflects **pricing rules** (§3.2.3); AI personalization score for recommended bundles
  4. Review before conversion to order
  5. Offer acceptance → **seat hold created (TTL ~20 min)** → order conversion confirms the hold (§14.4 D8)
- API: `POST /v1/offers`, `GET /v1/offers/{id}`, `POST /v1/holds`, `POST /v1/orders`

**4.6.5 Order Management & Servicing** — *User: Airline IT / System Admin*
- Route: `/orders`
- Purpose: View orders and handle changes, cancellations, refunds, partial changes
- Key features:
  - Searchable order list (by order ID, passenger name, flight, date)
  - Order detail: passengers, ticket number, payment status, order state (created (hold active) / payment_authorized (mock) / ticketed / checked-in / boarded / flown / cancelled / refunded), itinerary legs for connecting orders
  - Servicing action buttons: change (rebooking, date change, cabin upgrade), cancel, refund, add ancillary — each opens a modal or sub-page; connecting-itinerary servicing adjusts all legs atomically (§3.4.2)
  - Mock payment action (clearly labeled non-production) transitions `created → payment_authorized → ticketed`; real gateway slots in behind the same interface (Phase 3)
- API: `GET/POST /v1/orders`, `GET/PUT /v1/orders/{id}`, `POST /v1/payments/mock/authorize`

**4.6.6 Revenue Management & Demand Forecasting** — *User: Revenue Manager*
- Route: `/revenue-management`
- Purpose: Monitor load factors, demand forecasts, AI-recommended availability adjustments
- Key features:
  - Network overview: all flights with predicted load factor, actual bookings vs. forecast (leg + O&D pair views), AI-recommended availability adjustments
  - Flight drill-down: per-day forecast curves, confidence intervals, accept/reject AI recommendations
  - **Guardrail controls (§3.6):** approval queue for beyond-cap AI moves, manual locks (flight/bucket/cabin), AI-change audit list with one-click rollback
  - **O&D allocation limits:** create/edit `OD_Allocation` limits and nesting rules per pair with effective dates; AI-recommended limit adjustments shown alongside (§3.2.4, D19)
  - Forecast accuracy indicators (MAPE)
- API: `GET /v1/forecasts`, `GET /v1/od-forecasts`, `GET /v1/ai/recommendations`, `POST /v1/ai/recommendations/{id}/approve|reject|rollback`, `GET/PUT /v1/inventory/guardrails`, `GET/POST /v1/od/allocations`

**4.6.7 Login & Session** — *User: All authenticated users*
- Route: `/login`
- Purpose: Authenticate users and establish session
- Key features: username/password or OAuth login, role-based redirect after login, session expiry handling

**4.6.8 Shell / Layout** — *User: All authenticated users*
- Purpose: Consistent application shell across all screens
- Key features: global navigation sidebar (role-filtered), user profile switcher, notification toast area, logout action

**4.6.9 Flight Management** — *User: Inventory Controller / Admin* (MVP, §14.4 D9)
- Route: `/flights`
- Purpose: Schedule CRUD — create/edit flights, equipment swap, schedule change events
- Key features:
  - Flight list with filters (date, route, status); create/edit form (flight number, schedule, aircraft type, seat counts by cabin)
  - Equipment swap wizard: re-derive cabin capacities and re-validate the inventory invariant (`Σ buckets + pool ≤ cabin_total`, §3.2.1)
  - Schedule change events trigger inventory recalculation and notify affected orders (involuntary servicing, §3.4.2)
  - Seed fixture loader (deterministic JSON network) for demo/test environments
- API: `GET/POST /v1/flights`, `GET/PUT /v1/flights/{id}`, `POST /v1/flights/{id}/equipment-swap`

**4.6.10 AI Native Assistant** — *User: RM / Product Manager / Inventory Controller / Analyst* (Phase 2, §14.4 D20/D22/D23)
- Route: `/assistant`
- Purpose: LLM ops copilot chat — availability/forecast/catalog/order Q&A with tool calls, explanations, draft generation (§3.7)
- Key features:
  - Session list + persistent chat history (survives reload)
  - SSE token streaming with stop/regenerate
  - Tool-call transparency panel: tool name, args, result per step
  - Contextual deep links ("Ask Assistant") from availability, RM, orders, and catalog screens carry page context (`flight_id`, `order_id`, `rule_id`) into the first prompt
  - Write actions surface as drafts/proposals routed through §3.6 approval flows — never applied directly by the agent
- Security note: API keys never in frontend; the agent acts with the caller's JWT and never exceeds the caller's RBAC
- API: `POST /v1/agent/chat` (SSE), `GET /v1/agent/sessions`, `GET/DELETE /v1/agent/sessions/{id}`

**4.6.11 LLM Configuration** — *User: Admin* (Phase 2, §14.4 D21)
- Route: `/admin/llm` (RBAC `admin`)
- Purpose: Provider/model registry, validation, and per-use-case routing for all LLM features
- Key features:
  - Provider registry: OpenAI-compatible, Anthropic, Azure OpenAI, Bedrock, on-prem vLLM/Ollama — base URL, **masked credential reference** (server-side secret store only), capability flags
  - Per-model connectivity test + latency probe
  - Golden-prompt validation suite: asserts tool-call correctness, JSON-schema compliance, safety checks; pass/fail history per model version
  - Per-use-case routing table (`chat_agent`, `explanations`, `draft_generation`, `forecast_narrative`) with parameters + fallback chain editor
- Security note: credential fields are secret-store references only; keys never reach the frontend
- API: `GET/POST /v1/admin/llm/providers`, `GET/POST /v1/admin/llm/models`, `GET/POST /v1/admin/llm/routing`, `POST /v1/admin/llm/validation/runs`, `GET /v1/admin/llm/validation/runs`

---

### 4.7 Frontend Non-Functional Requirements

| Requirement | Target |
|-------------|--------|
| Initial page load (WASM + assets) | < 3 seconds on 4G |
| Availability grid render | < 100ms after data received |
| WebSocket reconnection | < 5 seconds on disconnect |
| API error recovery | Toast + retry within 2 seconds |
| Role-based UI switching | Immediate on role change |
| Responsive | Desktop-first, usable on tablet |

---

## 5. Data Model and Entities

### 5.1 Core Entities

```
┌─────────────┐      ┌─────────────┐      ┌─────────────┐
│   Product   │      │   Attribute │      │    Rule     │
└─────────────┘      └─────────────┘      └─────────────┘
         │                   │                   │
         │                   │                   │
         ▼                   ▼                   ▼
┌─────────────┐      ┌─────────────┐      ┌─────────────┐
│    Flight   │      │    Seat     │      │(inv/pricing)│
│   (Leg)     │      │  Attribute  │      │   domain    │
└─────────────┘      └─────────────┘      └─────────────┘
         │                   │                   │
         ▼                   ▼                   ▼
┌─────────────┐      ┌─────────────┐      ┌─────────────┐
│    Offer    │      │    Order    │      │  Passenger  │
└─────────────┘      └─────────────┘      └─────────────┘
         │                   │                   │
         ▼                   ▼                   ▼
┌─────────────┐      ┌─────────────┐      ┌─────────────┐
│   Forecast  │      │    Event    │      │  AuditLog   │
└─────────────┘      └─────────────┘      └─────────────┘
```

**v2.0 additions — O&D control layer & guardrails:**

```
┌─────────────┐      ┌───────────────┐      ┌─────────────┐
│   OD_Pair   │─────▶│ OD_Allocation │      │  Seat_Hold  │
└─────────────┘      └───────────────┘      └─────────────┘
┌─────────────────┐  ┌──────────────────┐  ┌───────────────┐
│Guardrail_Config │  │ AI_Recommendation│  │  OD_Forecast  │
└─────────────────┘  └──────────────────┘  └───────────────┘
```

**Phase 2 (LLM/Chat platform, §3.7):** `LlmProvider`, `LlmModel`, `ModelRouting`, `ValidationRun`, `ChatSession`, `ChatMessage`, `ToolCallLog` (§5.2.16–5.2.22)

### 5.2 Entity Definitions

#### 5.2.1 Product
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| code | String | Product code (e.g., "ECON-FLEX", "BAG-23KG") |
| name | String | Display name |
| category | Enum | fare, ancillary, bundle, service |
| description | String | Product description |
| attributes | JSONB | Flexible attribute map |
| base_price | Decimal | Base price in currency |
| currency | String | ISO 4217 currency code |
| is_active | Boolean | Active status |
| version | Integer | Optimistic locking version |
| created_at | Timestamp | Creation timestamp |
| updated_at | Timestamp | Last update |
| created_by | UUID | User who created |

#### 5.2.2 Attribute
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| name | String | Attribute name (e.g., "refundable", "baggage_allowance") |
| data_type | Enum | string, integer, decimal, boolean, enum |
| allowed_values | JSONB | Valid values for enum types |
| is_inventory_relevant | Boolean | Whether attribute affects inventory |

#### 5.2.3 Flight (Leg)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| flight_number | String | Airline flight number |
| departure_date | Date | Scheduled departure date |
| departure_airport | String | IATA airport code |
| arrival_airport | String | IATA airport code |
| departure_time | Time | Scheduled departure time |
| arrival_time | Time | Scheduled arrival time |
| aircraft_type | String | Aircraft type code |
| total_seats | JSONB | Seat count by cabin (e.g., {"Y": 180, "C": 20, "F": 4}) |
| status | Enum | scheduled, active, completed, cancelled |
| created_at | Timestamp | |
| updated_at | Timestamp | |

#### 5.2.4 Inventory (RBD-less)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| flight_id | UUID | Reference to flight |
| cabin | String | Cabin class (Y, C, F, etc.) |
| record_type | Enum | `bucket` \| `pool` — attribute bucket or cabin overflow pool (§3.2.1); the pool is an independent record with its own counters |
| attribute_combination | JSONB | Attribute key-value pairs (null for `pool` records) |
| total_capacity | Integer | Total seats for this combination |
| available_seats | Integer | Currently available seats |
| hold_seats | Integer | Seats on hold (temporary) |
| blocked_seats | Integer | Blocked seats (crew, etc.) |
| last_updated | Timestamp | Last inventory change |
| version | Integer | Optimistic locking |

**Invariant:** `Σ buckets + pool ≤ cabin_total` per flight × cabin, enforced on every write in a SQLx transaction with optimistic locking (§3.2.1, §5.3). Seat holds reference the inventory records they decrement (§5.2.12).

#### 5.2.5 Rule (Unified — inventory & pricing)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| domain | Enum | `inventory` \| `pricing` — one engine, one rule-builder UI, one audit trail (§14.4 D6/D7) |
| name | String | Rule name |
| priority | Integer | Rule evaluation priority |
| conditions | JSONB | Structured conditions over the fixed vocabulary (time window, advance purchase, DOW, cabin, O&D pair, segment, channel); JSON Schema-validated on save (§3.2.3) |
| actions | JSONB | Structured actions (open/close/modify allocation; set price modifier) |
| scope | Enum | flight, route, network, O&D pair, customer_segment |
| effective_from | Timestamp | Rule start date |
| effective_to | Timestamp | Rule end date |
| is_active | Boolean | Rule active status |

#### 5.2.6 Offer
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| offer_id | String | IATA ONE Order offer ID |
| customer_id | UUID | Customer reference |
| shopping_session_id | UUID | Session reference |
| total_price | Decimal | Total offer price |
| currency | String | ISO 4217 |
| components | JSONB | Offer components (flight, ancillaries, etc.) |
| validity_expires_at | Timestamp | Offer expiration |
| status | Enum | draft, active, accepted, expired, revoked |
| created_at | Timestamp | |
| ai_personalization_score | Float | AI relevance score (0-1) |

#### 5.2.7 Order
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| order_id | String | IATA ONE Order order ID |
| offer_id | UUID | Reference to source offer |
| hold_id | UUID | Reference to originating seat hold (§5.2.12) |
| itinerary_legs | JSONB | Ordered legs of the itinerary (1..n) with per-leg cabin/attribute references |
| customer_id | UUID | Customer reference |
| total_amount | Decimal | Total order amount |
| currency | String | ISO 4217 |
| status | Enum | created (hold active), payment_authorized, ticketed, checked-in, boarded, flown, cancelled, refunded |
| payment_status | Enum | pending, authorized, paid, failed, refunded — driven by the mock payment gateway in MVP (interface-stable for a real gateway, Phase 3) |
| ticket_number | String | Airline ticket number |
| created_at | Timestamp | |
| updated_at | Timestamp | |

#### 5.2.8 Passenger
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| order_id | UUID | Reference to order |
| first_name | String | Passenger first name |
| last_name | String | Passenger last name |
| date_of_birth | Date | Date of birth |
| document_type | Enum | passport, national_id, etc. |
| document_number | String | Document number |
| nationality | String | ISO 3166 country code |
| loyalty_number | String | Frequent flyer number |
| loyalty_tier | String | Loyalty tier level |

#### 5.2.9 Forecast
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| flight_id | UUID | Reference to flight |
| forecast_date | Date | Date being forecast |
| cabin | String | Cabin class |
| predicted_bookings | Integer | Predicted booking count |
| predicted_load_factor | Float | Predicted load factor (0-1) |
| confidence_lower | Float | Lower confidence bound |
| confidence_upper | Float | Upper confidence bound |
| model_version | String | ML model version |
| created_at | Timestamp | |
| updated_at | Timestamp | |

#### 5.2.10 OD_Pair
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| origin | String | IATA origin code |
| destination | String | IATA destination code |
| via_legs | JSONB | Ordered leg pattern defining the pair (e.g., `["AAA-BBB","BBB-CCC"]`) |
| is_active | Boolean | Pair under active O&D control |

#### 5.2.11 OD_Allocation
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| od_pair_id | UUID | Reference to OD_Pair |
| leg_id | UUID | Constrained leg within the pair |
| cabin | String | Cabin class |
| allocation_limit | Integer | Max seats sellable for this pair × leg × cabin |
| nesting_rule | JSONB | Nesting constraints vs. other pairs sharing the leg |
| effective_from | Timestamp | Limit start date |
| effective_to | Timestamp | Limit end date |
| updated_by | UUID | RM user or AI recommendation reference |
| version | Integer | Optimistic locking |

#### 5.2.12 Seat_Hold
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| flight_ids | JSONB | Legs held (1..n for connecting itineraries) |
| cabin | String | Cabin class |
| inventory_record_ref | JSONB | Bucket/pool records decremented (per leg) |
| seats | Integer | Seats held |
| expires_at | Timestamp | TTL deadline (~20 min from creation) |
| status | Enum | active, confirmed, expired, released |
| created_by_order | UUID | Order that converted the hold (null until confirm) |

Redis-backed with TTL for auto-release; the PostgreSQL row is the durable record of transitions (§3.2.5, §14.4 D8).

#### 5.2.13 Guardrail_Config
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| scope_type | Enum | network, flight, cabin, bucket |
| scope_ref | UUID | Target of the config (null for network scope) |
| capacity_cap_pct | Integer | Max % of cabin capacity per AI adjustment |
| rate_limit_minutes | Integer | Min minutes between auto-adjustments |
| lock_state | Enum | unlocked, locked |
| locked_by | UUID | User who applied the lock |
| circuit_breaker_threshold | JSONB | Anomaly threshold config |

#### 5.2.14 AI_Recommendation
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| scope | JSONB | Flight/bucket/cabin/O&D pair affected |
| proposed_change | JSONB | Proposed allocation/limit change |
| before_state | JSONB | State snapshot before apply |
| after_state | JSONB | State snapshot after apply |
| status | Enum | pending, auto_applied, approved, rejected, rolled_back |
| guardrail_checks | JSONB | Per-control pass/fail record (§3.6) |
| model_version | String | ML model that produced it |
| created_at | Timestamp | |

#### 5.2.15 OD_Forecast
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| origin | String | IATA origin code |
| destination | String | IATA destination code |
| departure_date | Date | Date being forecast |
| cabin | String | Cabin class |
| predicted_pax | Integer | Predicted passengers on the pair |
| confidence_lower | Float | Lower confidence bound |
| confidence_upper | Float | Upper confidence bound |
| model_version | String | ML model version |

Separate from leg-level `Forecast` (§5.2.9): O&D demand has different aggregation semantics than per-leg demand, so it gets its own table rather than overloading `Forecast` with nullable keys.

#### 5.2.16 LlmProvider (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| name | String | Provider name |
| type | Enum | openai_compatible, anthropic, azure_openai, bedrock, vllm, ollama |
| base_url | String | Provider endpoint |
| credential_ref | String | Server-side secret-store reference (masked in UI; keys never reach the frontend) |
| capability_flags | JSONB | Tool calling, streaming, etc. |
| is_active | Boolean | Provider enabled |

#### 5.2.17 LlmModel (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| provider_id | UUID | Reference to LlmProvider |
| model_name | String | Provider model identifier |
| context_window | Integer | Token context window |
| supports_tool_calling | Boolean | Tool-calling capability |
| supports_streaming | Boolean | Streaming capability |
| validation_status | Enum | unvalidated, passing, failing (from golden-prompt suite) |

#### 5.2.18 ModelRouting (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| use_case | Enum | chat_agent, explanations, draft_generation, forecast_narrative |
| provider_id | UUID | Primary provider |
| model_id | UUID | Primary model |
| parameters | JSONB | Temperature, max tokens, etc. |
| fallback_chain | JSONB | Ordered fallback provider/model list |
| effective_from | Timestamp | |
| effective_to | Timestamp | |

#### 5.2.19 ValidationRun (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| model_id | UUID | Reference to LlmModel |
| suite_version | String | Golden-prompt suite version |
| results | JSONB | Per-prompt results (tool-call correctness, JSON-schema compliance, safety) |
| passed | Boolean | Overall pass/fail |
| timestamp | Timestamp | Run time |

#### 5.2.20 ChatSession (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| user_id | UUID | Acting user (defines the agent's RBAC scope) |
| title | String | Session title |
| created_at | Timestamp | |
| last_message_at | Timestamp | |

#### 5.2.21 ChatMessage (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| session_id | UUID | Reference to ChatSession |
| role | Enum | user, assistant, tool |
| content | Text | Message content |
| tool_calls | JSONB | Tool calls attached to this message |
| token_counts | JSONB | Prompt/completion token usage |
| created_at | Timestamp | |

#### 5.2.22 ToolCallLog (Phase 2)
| Field | Type | Description |
|-------|------|-------------|
| id | UUID | Primary key |
| session_id | UUID | Reference to ChatSession |
| message_id | UUID | Reference to ChatMessage |
| user_id | UUID | Acting user |
| tool | String | Tool name |
| args_hash | String | Hash of tool arguments (PII-minimized) |
| result_summary | String | Truncated result summary |
| latency_ms | Integer | Tool execution latency |
| status | Enum | success, rbac_blocked, guardrail_blocked, error |

Append-only audit table; every agent tool call is recorded (§14.4 D20/D22).

### 5.3 Database Schema Design (Rust + SQLx)

Key design decisions:
- **SQLx** confirmed as the ORM/DB layer — async, compile-time-checked SQL, JSONB via `serde_json::Value`; migrations via `sqlx-cli` (§14.4 D10)
- **UUID primary keys** across all tables for distributed ID generation
- **JSONB columns** for flexible attribute storage (PostgreSQL)
- **Optimistic locking** with version columns on all mutable entities
- **Soft deletes** with `deleted_at` timestamps
- **Audit triggers** on all core tables
- **Single PostgreSQL cluster**, partitioned by flight date for inventory and booking tables; sharding deferred (§14.4 D18)
- **Invariant checks inside transactions**: `Σ buckets + pool ≤ cabin_total` (§3.2.1) and floor `available ≥ confirmed + active holds` (§3.6) are validated transactionally on every inventory write
- Chat tables (§5.2.20–5.2.22) are **not partitioned**; `ToolCallLog` is append-only

### 5.4 Data Relationships

- One Flight has many Inventory records (per cabin × attribute combination bucket + one pool record per cabin)
- One Product has many ProductAttribute mappings
- One Offer has many OfferComponent entries
- One Order has many Passenger entries
- One Order references one Offer (source) and one Seat_Hold (converted); an Order references an itinerary of 1..n legs — connecting itineraries decrement/adjust all legs atomically
- One OD_Pair spans multiple legs; OD_Allocation constrains one pair × leg × cabin
- Seat_Hold references the inventory records (bucket/pool) it decrements
- One Flight has many Forecast entries (per date × cabin); OD_Forecast is keyed per origin × destination × date × cabin
- AI_Recommendation references the scope it affects and its Guardrail_Config; Guardrail_Config scopes to network/flight/cabin/bucket

---

## 6. AI Capabilities and Automation Opportunities

### 6.1 AI/ML Service Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    AI/ML SERVICE (Python + FastAPI)               │
├─────────────────┬─────────────────┬─────────────────┬───────────┤
│ Demand Forecast │ Offer Personal  │ Revenue Mgmt    │ Model Ops │
│   Models        │  ization Models │   Automation    │ (MLOps)   │
└─────────────────┴─────────────────┴─────────────────┴───────────┘
        │                   │                   │             │
        ▼                   ▼                   ▼             ▼
┌──────────────┐  ┌──────────────┐  ┌──────────────┐ ┌──────────┐
│   PyTorch    │  │ Transformers │  │   XGBoost    │ │   MLflow │
│   / scikit   │  │   (ranking)  │  │   (classification) │ │  (tracking)│
└──────────────┘  └──────────────┘  └──────────────┘ └──────────┘
```

**Boundary rule (§14.4 D15):** The AI/ML service **never writes inventory directly**. It emits allocation recommendations (`AI_Recommendation`, §5.2.14) that the Inventory Service applies through the §3.6 guardrail layer. MVP runs CPU inference only; GPU/ML hosting decisions are deferred (§14.4 D18). The interactive AI Native agent (§3.7) is a **separate** Phase 2 service, not part of this batch-ML pipeline.

### 6.2 Demand Forecasting

**Models:**
- Gradient Boosted Trees (XGBoost/LightGBM) for booking predictions
- LSTM/Transformer for time-series demand patterns
- Prophet-style additive models for seasonality

**Features:**
- Historical booking curves (picks up by days-before-departure)
- Search volume and conversion rates
- Competitor fare data
- Events calendar (holidays, conferences, sports)
- Day-of-week, month, season
- Route characteristics (distance, hub vs. spoke)
- Aircraft type and seat configuration

**Outputs:**
- Predicted bookings per flight per cabin per day
- Predicted load factor with confidence intervals
- O&D pair demand forecasts (`OD_Forecast`, §5.2.15)
- Recommended availability adjustments and O&D allocation-limit recommendations (§3.2.4, §3.6) — recommendations only, applied by the Inventory Service

**Update Frequency:**
- Daily batch retraining
- Hourly inference for active booking window
- Real-time feature updates from booking events

### 6.3 Offer Optimization & Personalization

**Models:**
- Learning-to-rank for product ordering in offers
- Collaborative filtering for ancillary recommendations
- Contextual bandits for price testing
- Propensity models for purchase likelihood

**Personalization Dimensions:**
- Customer loyalty tier and status
- Historical purchase behavior
- Route and cabin preferences
- Booking channel (web, mobile, agency)
- Time of day, day of week
- Device type

**Outputs:**
- Personalized product ranking
- Dynamic bundle construction
- Personalized pricing (within revenue management guardrails)
- Next-best-offer recommendations

### 6.4 Revenue Management Automation

**Capabilities:**
- Automated availability curve adjustment based on forecasts
- Attribute combination open/close recommendations
- Overbooking optimization based on predicted no-shows → **Phase 2** (out of MVP; the floor invariant makes oversell structurally impossible, §3.6)
- Competitor price tracking and response automation
- Interline inventory synchronization

**Human-in-the-loop (Level 2 autonomy, §14.4 D3/D13):**
- AI recommendations auto-apply within the §3.6 guardrails; beyond-cap moves escalate to the RM approval queue (§4.6.6)
- Manual locks and one-click rollback always available
- A/B testing framework for strategy validation

### 6.5 MLOps Pipeline

```
Data Collection → Feature Engineering → Model Training → Validation → Deployment → Monitoring → Retraining
      │                                              │                    │
      └──────────────────────────────────────────────┴────────────────────┘
                              Feedback Loop (production performance)
```

**Model Registry:** MLflow for model versioning and staging  
**Feature Store:** Redis-based feature store for real-time inference  
**Monitoring:** Data drift detection, model performance tracking, alerting  
**Retraining:** Automated retraining on performance degradation thresholds

---

## 7. Non-Functional Requirements

### 7.1 Performance

| Requirement | Target | Measurement |
|-------------|--------|-------------|
| Availability check latency | p99 < 100ms | Per flight/date query |
| Offer construction latency | p99 < 200ms | Per shopping request |
| Order creation latency | p99 < 500ms | Per order |
| API throughput | MVP: pilot-network peak load profile (load test at pilot scale); enterprise 10,000 req/s is a Phase 2+ architecture goal, verified by design review not MVP load test (§14.4 D12) | Gateway metrics |
| Inventory update propagation | < 10ms | From booking to availability |
| ML inference latency | p99 < 50ms | Per forecast/personalization |

### 7.2 Scalability

**MVP acceptance scale (pilot, §14.4 D12):**
- ~50–100 aircraft fleet
- ~500–1,000 daily flights
- Single hub, single airline entity, single base currency
- MVP acceptance load profile = pilot network peak (load-tested at that scale)

**Phase 2+ architecture goals (design must not preclude; verified by design review, not MVP load test):**
- 500+ aircraft fleet, 10,000+ daily flights, 1M+ annual passengers
- 10,000 req/s API throughput
- Horizontal scaling of stateless services
- Database read replicas for distribution APIs
- Auto-scaling based on CPU/memory/request metrics

### 7.3 Reliability

| Requirement | Target |
|-------------|--------|
| System availability | 99.99% (four nines) |
| Inventory service availability | 99.999% (five nines) |
| Data durability | 99.999999999% (eleven nines) |
| RTO (Recovery Time Objective) | < 30 minutes |
| RPO (Recovery Point Objective) | < 5 minutes |
| Mean Time to Recovery | < 15 minutes |

Note: the 99.999% inventory target is a **design goal**; the MVP pilot deployment is single-region (§14.4 D12/D18). Multi-region active-active is Phase 3+.

### 7.4 Availability

- Multi-zone deployment within region
- Active-active edge deployment for distribution APIs
- Circuit breakers for downstream service calls
- Graceful degradation (cache fallbacks for inventory)
- Health checks and liveness probes on all services

### 7.5 Observability

- Distributed tracing (OpenTelemetry)
- Metrics (Prometheus + Grafana)
- Structured logging (JSON, correlation IDs)
- Alerting (PagerDuty integration)
- SLO/SLI tracking and dashboards

---

## 8. Integrations and APIs

### 8.1 External Integrations

MVP has **no external integrations** except the internal Mock Payment Service. All rows are phase-marked:

| Integration | Protocol | Purpose | Direction | Phase |
|-------------|----------|---------|-----------|-------|
| Mock Payment Service | REST/JSON | Stand-in for payment processing (interface-stable for a future real gateway; clearly non-production, §14.4 D8) | Outbound | **MVP** |
| Weather Service | REST/JSON | Disruption forecasting | Inbound | MVP (optional) |
| Events API | REST/JSON | Local events for demand | Inbound | MVP (optional) |
| IATA ONE Order | REST/JSON | Order/offer semantic model — internal schema validation in CI, no external certification at MVP (§14.4 D14) | Internal | MVP |
| NDC API | REST/JSON | Travel agency distribution | Bidirectional | Phase 2 |
| Loyalty Program | REST/JSON | Frequent flyer integration | Bidirectional | Phase 2+ |
| Accounting/ERP | REST/SFTP | Revenue accounting | Outbound | Phase 2+ |
| DCS (Departure Control) | REST/JSON | Check-in, boarding, seat maps | Bidirectional | Phase 3 |
| Payment Gateway (real) | REST/JSON | Payment processing (behind the mock interface) | Outbound | Phase 3 |
| GDS (Amadeus/Sabre/TravelSky) | EDIFACT/XML | Legacy distribution — only if ever pursued; requires a separate design at that time (no RBD mapping pre-built, §14.4 D11) | Read/Write | Phase 3+ (conditional) |

### 8.2 API Design

**REST API (OpenAPI 3.0):**
- Base URL: `https://api.airline.com/v1`
- Authentication: OAuth 2.0 + JWT
- Rate limiting: Per API key, per minute; per-user chat rate limits for the agent (Phase 2)
- Pagination: Cursor-based
- Versioning: URL path versioning (`/v1/`)
- Streaming: SSE for agent chat responses (§3.7, Phase 2); WebSocket (NATS over WS) for real-time inventory events

**GraphQL API:** Phase 2+ evaluation — not in MVP (REST-first)

**gRPC (Internal Service-to-Service, optional):**
- High-performance inter-service communication
- Protocol Buffers for serialization
- **No service mesh at MVP** (§14.4 D18) — observability/security via API Gateway + mTLS

**API Gateway (Phase 2 additions):** SSE passthrough configuration; tool-call allowlist enforced gateway-side (§3.7)

### 8.3 Key API Endpoints

**MVP endpoints:**

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/v1/products` | GET/POST | Product catalog management |
| `/v1/products/{id}` | GET/PUT/DELETE | Product CRUD |
| `/v1/flights` | GET/POST | Flight schedule management (§14.4 D9) |
| `/v1/flights/{id}` | GET/PUT | Flight CRUD; `POST /v1/flights/{id}/equipment-swap` for equipment changes |
| `/v1/inventory/availability` | POST | Check availability (RBD-less; single-leg or multi-leg O&D input) |
| `/v1/inventory/guardrails` | GET/PUT | Guardrail configuration (§3.6) |
| `/v1/rules?domain=inventory\|pricing` | GET/POST | Unified rule management (inventory + pricing, §3.2.3) |
| `/v1/rules/{id}` | GET/PUT/DELETE | Rule CRUD (domain-scoped) |
| `/v1/od/allocations` | GET/POST | O&D allocation limits & nesting rules (§3.2.4) |
| `/v1/od/allocations/{id}` | GET/PUT | Allocation limit CRUD |
| `/v1/holds` | GET/POST | Seat holds (created on offer acceptance; TTL auto-release) |
| `/v1/holds/{id}` | GET | Hold status |
| `/v1/offers` | POST | Create offer (single-leg or multi-leg) |
| `/v1/offers/{id}` | GET/PUT | Offer management |
| `/v1/orders` | POST | Create order (confirms hold) |
| `/v1/orders/{id}` | GET/PUT | Order servicing |
| `/v1/payments/mock/authorize` | POST | Mock payment (clearly non-production; interface-stable, §14.4 D8) |
| `/v1/forecasts` | GET | Leg/cabin demand forecasts |
| `/v1/od-forecasts` | GET | O&D pair demand forecasts |
| `/v1/ai/recommendations` | GET | AI recommendations (emitted by the AI/ML service; pending + applied) |
| `/v1/ai/recommendations/{id}/approve` | POST | Approve an escalated recommendation |
| `/v1/ai/recommendations/{id}/reject` | POST | Reject a recommendation |
| `/v1/ai/recommendations/{id}/rollback` | POST | One-click revert (guardrail control 5, §3.6) |

**Phase 2 endpoints (specified now, built later — §14.4 D23):**

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/v1/agent/chat` | POST (SSE stream) | Agent chat with tool calls (§3.7) |
| `/v1/agent/sessions` | GET | Chat session list |
| `/v1/agent/sessions/{id}` | GET/DELETE | Session detail / delete |
| `/v1/admin/llm/providers` | GET/POST | LLM provider registry (RBAC `admin`) |
| `/v1/admin/llm/models` | GET/POST | Model registry + validation status |
| `/v1/admin/llm/routing` | GET/POST | Per-use-case routing + fallback chains |
| `/v1/admin/llm/validation/runs` | GET/POST | Golden-prompt validation suite runs |

### 8.4 Event Schema (NATS)

**MVP events:**

| Subject | Payload | Description |
|---------|---------|-------------|
| `inventory.seat.allocated` | {flight_id, cabin, seats, timestamp} | Seat booked |
| `inventory.seat.released` | {flight_id, cabin, seats, timestamp} | Seat cancelled |
| `inventory.hold.created` | {hold_id, flight_ids, cabin, seats, expires_at, timestamp} | Seat hold created on offer acceptance |
| `inventory.hold.expired` | {hold_id, timestamp} | Hold TTL expired, seats auto-released |
| `inventory.hold.confirmed` | {hold_id, order_id, timestamp} | Hold converted to order |
| `offer.created` | {offer_id, customer_id, total, timestamp} | Offer generated |
| `order.created` | {order_id, offer_id, customer_id, timestamp} | Order placed |
| `order.ticketed` | {order_id, ticket_number, timestamp} | Ticket issued |
| `forecast.updated` | {flight_id, date, cabin, prediction, timestamp} | New forecast |
| `ai.recommendation.applied` | {recommendation_id, scope, guardrail_checks, timestamp} | Recommendation auto-applied within guardrails |

**Phase 2 events (Agent/LLM platform, §14.4 D20–D22):**

| Subject | Payload | Description |
|---------|---------|-------------|
| `agent.tool.invoked` | {session_id, user_id, tool, latency_ms, status, timestamp} | Agent tool call executed |
| `agent.tool.blocked` | {session_id, user_id, tool, reason, timestamp} | Tool call rejected (RBAC/guardrail) |
| `llm.model.validation.failed` | {model_id, suite_version, failed_checks, timestamp} | Golden-prompt suite failure |
| `llm.provider.degraded` | {provider_id, error_class, timestamp} | Provider outage/latency degradation |

---

## 9. Security, Scalability, and Reliability Considerations

### 9.1 Security

#### 9.1.1 Authentication & Authorization
- OAuth 2.0 with PKCE for public clients
- Client credentials flow for service-to-service
- JWT access tokens with short expiry (15 min)
- Refresh tokens with rotation
- Role-Based Access Control (RBAC):
  - `admin` - Full system access
  - `revenue_manager` - Inventory and RM operations
  - `product_manager` - Catalog management
  - `analyst` - Read-only access
  - `api_client` - Limited API access

#### 9.1.2 Data Protection
- Encryption at rest (AES-256)
- Encryption in transit (TLS 1.3)
- Field-level encryption for PII (passport numbers, payment data)
- Tokenization for credit card data (PCI DSS compliance)
- Key management via HSM or cloud KMS

#### 9.1.3 API Security
- Rate limiting and throttling
- API key management with rotation
- Request signing for sensitive operations
- IP allowlisting for admin APIs
- CORS configuration

#### 9.1.4 Compliance
- GDPR (data subject rights, right to be forgotten)
- PCI DSS (payment data handling)
- IATA ONE Order **semantic alignment** (schema validation in CI; no certification claim at MVP, §14.4 D14)
- NDC 21.3+ compliance (Phase 2 distribution)
- SOC 2 Type II (target)

#### 9.1.5 LLM & Agent Security (Phase 2 platform, §14.4 D20–D22)
- LLM credentials stored in KMS/secret store with rotation; UI shows masked references only — **keys never reach the frontend**
- **Prompt-injection defenses:** tool allowlist enforced gateway-side; JSON-schema validation of all tool arguments; no LLM-generated SQL; write tools only through guardrail paths (§3.6)
- **PII minimization in prompts:** passenger documents/tokens masked before reaching any LLM, especially external providers
- Data residency: external provider vs. on-prem vLLM/Ollama is a deployment choice (§4.3)
- `ToolCallLog` retention follows the audit retention policy (Audit Service)

### 9.2 Scalability

#### 9.2.1 Horizontal Scaling
- Stateless services behind load balancer
- Container orchestration (Kubernetes)
- Pod auto-scaling (HPA based on CPU/memory/custom metrics)
- Database read replicas
- Connection pooling (PgBouncer)

#### 9.2.2 Caching Strategy
- L1: Application-level cache (Rust dashmap/lru)
- L2: Redis distributed cache
- Cache invalidation via event bus
- CDN for static frontend assets

#### 9.2.3 Database Scaling
- Read replicas for distribution queries
- Connection pooling
- Query optimization and indexing
- Partitioning by date for high-volume tables
- Archive old data to object storage

### 9.3 Reliability

#### 9.3.1 Fault Tolerance
- Circuit breakers (Rust `circuitbreaker` crate)
- Bulkheads (thread pools per dependency)
- Retry with exponential backoff
- Dead letter queues for failed events
- Idempotent API operations

#### 9.3.2 Disaster Recovery
- Daily database backups (point-in-time recovery)
- Cross-region replication for core databases
- Automated failover for primary databases
- Runbooks for common failure scenarios
- Regular chaos engineering exercises

#### 9.3.3 Data Consistency
- Sagas for distributed transactions across services
- Eventual consistency with compensating transactions
- Outbox pattern for reliable event publishing
- Idempotency keys for API requests

---

## 10. MVP Scope vs Future Roadmap

> **Timeline (§14.4 D16):** MVP is **12+ months** — full O&D inventory is explicitly in MVP scope; stakeholders accepted the expanded timeline.

### 10.1 MVP Scope (12+ months, phased)

**In Scope:**
- Product catalog management (CRUD + attributes + count-based ancillary capacity caps + pricing rules)
- RBD-less inventory control — **Model C hybrid**: attribute buckets + cabin overflow pool (§3.2.1)
- **O&D control layer**: allocation limits, nesting rules, atomic multi-leg decrement, O&D forecasts (§3.2.4)
- **Guardrails & AI autonomy subsystem**: six controls, Level 2 autonomy, approval queue, rollback (§3.6)
- **Two-step hold → confirm booking flow** with Redis TTL holds + **mock payment endpoint** (§3.2.5, §14.4 D8)
- Unified rule engine — inventory + pricing domains, structured JSON (§3.2.3)
- Schedule bootstrap: seed fixtures + **Flight Management CRUD UI** (§14.4 D9)
- Offer construction including multi-leg itineraries; order creation and servicing
- ONE Order **semantic** alignment (Order→OrderItem, EMD-style lines; CI schema validation, no certification claim)
- Demand forecasting (baseline ML) including O&D pair forecasts; AI allocation recommendations at Level 2
- REST API layer (OpenAPI 3.0); Rust core services + Python AI/ML service + Leptos WASM SPA + Tailwind
- PostgreSQL (single cluster, partitioned by flight date) + Redis + NATS; SQLx
- Basic observability (metrics, logging, tracing); Authentication (OAuth 2.0 + JWT); RBAC

**Build sequencing inside MVP** (not scope reduction — O&D is in MVP):
- **Phase A:** leg inventory (Model C) + catalog + rules engine + orders on single-leg itineraries
- **Phase B:** O&D control layer + connecting offers + O&D forecasts
- **Phase C:** AI allocation at Level 2 + guardrail UI hardening

**Out of Scope (MVP):**
- Overbooking (floor invariant makes it structurally impossible; Phase 2 with its own guardrail semantics)
- **AI Native chat agent + LLM config platform** (§14.4 D23 — first item of Phase 2; fully specified in §3.7, §4.6.10–4.6.11, §5.2.16–5.2.22, §8, §9 but not built in MVP)
- Seat maps / specific seat assignment (Phase 2+ with DCS)
- GraphQL API, multi-currency, service mesh, CDC/edge sync, multi-region deployment
- GDS / DCS / real payment gateway / loyalty integrations
- External schedule import (ERPSpec/OAG)

### 10.2 Phase 2

- **First item: AI Native Agent Service + `/assistant` + `/admin/llm`** (§14.4 D20–D23; spec complete in this document)
- Network-flow optimizer feeding O&D control-layer limits (never bypassing controls)
- External schedule import (ERPSpec/OAG)
- Overbooking with its own guardrail semantics
- Offer optimization with AI personalization (learning-to-rank, contextual bandits)
- NDC API integration; GraphQL API evaluation
- Multi-currency; advanced reporting and analytics

### 10.3 Phase 3

- Real payment gateway (behind the mock interface), DCS integration (check-in, boarding, seat maps), loyalty program integration
- GDS integration only if ever pursued (separate design; no RBD mapping pre-built)
- Multi-region active-active deployment; CDC/edge sync (Debezium)
- Mobile native apps; advanced disruption recovery workflows; MLOps automated retraining
- LLM token/cost tracking

### 10.4 Future Roadmap (beyond Phase 3)

- Interline and codeshare inventory synchronization
- Dynamic pricing (real-time price optimization)
- Group booking management; corporate contract management
- Advanced ancillary merchandising; carbon offset integration
- Customer-facing conversational booking interface
- Blockchain-based ticketing (optional)

---

## 11. Success Metrics & KPIs

| KPI | MVP Target | Phase 2 Target | Measurement |
|-----|-----------|----------------|-------------|
| Inventory check latency (p99) | < 100ms | < 50ms | APM monitoring |
| Offer construction latency (p99) | < 200ms | < 100ms | APM monitoring |
| System availability | 99.9% | 99.99% | Uptime monitoring |
| Revenue uplift (vs. legacy) | - | 2-3% | Financial reporting |
| Time to launch new product | < 1 day | < 4 hours | Product team tracking |
| Forecast accuracy (MAPE) | < 15% | < 10% | ML model evaluation |
| API error rate | < 0.1% | < 0.05% | Gateway metrics |
| AI auto-apply rate (within guardrails) | > 80% of recommendations | > 90% | Recommendation audit trail |
| AI rollback count | < 2% of applied changes | < 1% | Rollback log |
| Escalation volume (beyond-cap moves) | tracked, trending down | — | Approval queue metrics |
| Customer NPS | - | +5 points | Customer surveys |

**Phase 2 agent/LLM KPIs (tracked once the platform ships, §14.4 D23):** agent tool-call success rate; golden-prompt validation pass rate; chat task completion (user-rated); latency p95 of streamed first token.

---

## 12. Risks & Mitigations

| Risk | Likelihood | Impact | Mitigation |
|------|-----------|--------|------------|
| RBD-less adoption resistance from traditional RM teams | High | Medium | Training, phased rollout, parallel run with legacy |
| ML forecast accuracy in early stages | High | Medium | Level 2 autonomy bounded by §3.6 guardrails, conservative confidence intervals, rollback |
| O&D complexity in MVP (full O&D in scope) | High | High | Accepted by stakeholder; mitigated by build sequencing (Phases A–C), atomic-decrement tests, DB-enforced invariants (§3.2, §5.3) |
| AI guardrail bypass bugs | Medium | High | Single-writer rule (D15); invariants in DB constraints + transactional checks; circuit breaker + one-click rollback (§3.6) |
| Timeline expansion from full O&D in MVP | High | Medium | Accepted by stakeholder (12+ months, D16); phase gates A/B/C; re-flag timeline if Phase B slips |
| Integration complexity with distribution partners | Medium | High | API-first design, sandbox testing, partner certification |
| Performance under peak load (holiday travel) | Medium | High | Load testing at pilot scale, auto-scaling, circuit breakers, graceful degradation |
| Data migration from legacy PSS (if applicable) | Low | High | Greenfield approach avoids migration; parallel run if needed |
| Regulatory compliance (GDPR, PCI DSS) | Medium | High | Security by design, regular audits, legal review |
| Hallucinated operational advice from the agent (Phase 2) | Medium | High | Agent must cite system-of-record data via tool results; writes never auto-apply outside guardrails (§3.7) |
| LLM provider outage (Phase 2) | Medium | Medium | Fallback chains + on-prem vLLM/Ollama option (§4.3, §5.2.18) |
| Prompt injection via agent inputs (Phase 2) | Medium | High | Tool allowlist, JSON-schema arg validation, no LLM-generated SQL, PII minimization (§9.1.5) |
| LLM cost runaway (Phase 2) | Medium | Medium | Per-user rate limits at MVP+; token/cost tracking Phase 3 |

---

## 13. Resolved Decisions (v1.0 open questions — all resolved 2026-12-08)

| # | Original Question | Resolution |
|---|-------------------|------------|
| 1 | Frontend framework (Yew vs. Leptos vs. Dioxus)? | **Leptos** (CSR/SPA) — §4.5.1; Yew not used |
| 2 | ORM choice (SQLx vs. Diesel vs. SeaORM)? | **SQLx** (compile-time-checked SQL; `sqlx-cli` migrations) — §14.4 D10 |
| 3 | ML model hosting (on-prem GPUs vs. cloud)? | **Deferred** — CPU inference in the Python service for MVP; no GPU commitment — §14.4 D18 |
| 4 | Event bus (NATS vs. Kafka vs. Redis Streams)? | **NATS** confirmed — §14.4 D18 |
| 5 | Service mesh (Istio vs. Linkerd vs. none)? | **None at MVP** — gateway + mTLS; mesh is a future option — §14.4 D18 |
| 6 | Frontend deployment (WASM vs. SSR)? | **WASM SPA** (Leptos CSR) — §4.5.1 |
| 7 | Database (single cluster vs. sharded)? | **Single PostgreSQL cluster**, partitioned by flight date; sharding deferred — §14.4 D18 |
| 8 | Legacy compatibility: RBD mapping layer for GDS partners? | **Dropped permanently** — glossary keeps RBD definitions for context only; any future GDS distribution requires a separate design — §14.4 D11 |

Full decision log (D1–D23): §14.4.

**Remaining future decisions (explicitly deferred):**
- GDS approach if ever pursued (Phase 3+ conditional)
- Network-flow optimizer: build vs. buy (Phase 2)
- Multi-currency support (Phase 2)
- LLM token/cost tracking (Phase 3)

---

## 14. Appendix

### 14.1 Glossary

| Term | Definition |
|------|------------|
| RBD | Booking Class / Reservation Booking Designator - traditional inventory bucket (definition kept for context only; this system stores no RBD codes) |
| RBD-less | Inventory management without booking class constraints |
| O&D (Origin & Destination) | A city-pair itinerary; O&D availability = min constrained availability across the itinerary's legs |
| Overflow Pool | Cabin-level shared inventory record absorbing demand beyond attribute buckets (§3.2.1) |
| Seat Hold | Temporary reservation of seats with TTL (~20 min, Redis-backed); auto-released on expiry (§3.2.5) |
| Guardrail | Bounded-autonomy control enforced by the Inventory Service before any AI-driven change (§3.6) |
| Allocation Limit | Max seats sellable for an O&D pair × leg × cabin (`OD_Allocation`) |
| Nesting Rule | Constraint controlling how O&D pairs share capacity on common legs |
| Mock Payment Boundary | Non-production payment endpoint with a stable interface for future real gateways (§14.4 D8) |
| AI Native Agent | LLM-based ops copilot using tool calls against system-of-record APIs; never a second inventory writer (§3.7) |
| Tool Call | A structured API invocation made by the agent on behalf of the acting user; always audited |
| SSE (Server-Sent Events) | One-way streaming protocol used for agent chat token streaming |
| Golden-Prompt Validation Suite | Fixed prompt set asserting tool-call correctness, JSON-schema compliance, and safety per model version (§14.4 D21) |
| Model Routing | Per-use-case mapping of LLM calls to provider/model with parameters and fallback chains (§14.4 D21) |
| Fallback Chain | Ordered list of backup provider/model configurations when the primary fails validation or health checks |
| Offer | A proposed set of products and prices presented to a customer |
| Order | A accepted offer converted to a binding purchase |
| ONE Order | IATA standard for modern airline order management |
| NDC | IATA New Distribution Capability standard for API-based distribution |
| Ancillary | Optional product/service sold alongside base fare (bag, seat, meal) |
| Bundle | Combination of products sold as a package |
| Attribute | Product characteristic used for inventory and pricing rules |
| RASM | Revenue per Available Seat Mile |
| DCS | Departure Control System |

### 14.2 Reference Standards

- IATA ONE Order Implementation Guide
- IATA NDC 21.3+ Schema
- IATA Recommended Practice 1730 (Billing)
- GDPR Regulation (EU) 2016/679
- PCI DSS v4.0

### 14.3 Stakeholder Map

| Stakeholder | Role | Interest | Influence |
|-------------|------|----------|-----------|
| Airline CCO | Chief Commercial Officer | Revenue, competitiveness | High |
| Revenue Management | RM Team | Inventory control, forecasting | High |
| Product Management | Product Team | Catalog, features | High |
| Airline IT | IT Team | Integration, operations | High |
| Distribution Partners | Agencies, OTAs, GDS | API access, compliance | Medium |
| Passengers | Customers | Price, experience | Medium |
| Regulators | Aviation authorities | Compliance, safety | Low |

### 14.4 Decision Log (v2.0 refinement, confirmed 2026-12-08)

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
| D13 | Guardrails | **Bounded autonomy with hard floors** — six controls: capacity cap, floor invariant (`available ≥ confirmed + holds`), rate limit, manual lock, audit + rollback, circuit breaker (§3.6). Consequence: intentional overbooking is structurally impossible in MVP → overbooking moves to Phase 2 with its own guardrail semantics |
| D14 | ONE Order compliance | **Schema-aligned internal model + APIs**: ONE Order semantic structure (Order→OrderItem, OrderOffer, offer validity, EMD-style ancillary lines, servicing as order modifications), validated against ONE Order semantic schema in CI. **No certification claims at MVP.** Success metric rewritten accordingly |
| D15 | AI/ML service language | **Python FastAPI separate service** (§4.2/§6.1). Header corrected to "Rust core services + Python AI/ML service + Rust/Leptos frontend". Boundary rule: **Python never writes inventory directly** — it emits allocation recommendations that the Inventory Service applies through the guardrail layer |
| D16 | Itinerary scope | **Full O&D (origin-destination) inventory in MVP** — stakeholders explicitly accepted this is **no longer a 6-month effort** (12+ months). Multi-leg connecting itineraries are in MVP scope |
| D17 | O&D architecture | **Leg capacity = physical truth + O&D control layer**: per-leg Model C inventory (D1/D2/D5) stays as physical truth; an O&D control layer defines per-pair allocation limits and nesting rules. O&D availability = min of constrained availability across all legs; booking decrements all legs **atomically**. Future network optimizer feeds limits into the control layer (no rework) |
| D18 | Remaining infra defaults | NATS confirmed; **no service mesh at MVP**; **single PostgreSQL cluster**, partitioned by flight date, sharding deferred; **ML hosting deferred** — CPU inference in Python service, no GPU commitment for MVP; frontend per §4.5.1 (Leptos, CSR/SPA) |
| D19 | O&D limit governance | **Manual RM-set + AI recommendations under the same guardrails**: RM creates/edits `OD_Allocation` limits and nesting rules via UI (with effective dates); AI recommends limit adjustments from O&D demand forecasts; recommendations auto-apply within the same six guardrail controls (D13). One autonomy model for buckets + O&D; tightening O&D to approval-only later is a config change, not a redesign |
| D20 | AI Native agent boundary | **Ops copilot: read tools + guarded write tools.** LLM agent (distinct from Python ML forecasting service) embedded in internal web app for RM/Product Manager/Inventory Controller/Analyst. Read: anything RBAC-scoped (availability, forecasts, catalog, orders, rule explanations). Write: only through existing controlled paths — draft products/pricing rules, propose O&D limits/AI recommendations, prepare servicing actions landing in D13 approval/rollback flows. **Never a second writer to inventory** (D15 single-writer preserved). Every tool call audited (user, prompt, args, result) |
| D21 | LLM config/validation capability | **Provider/model registry + connection validation + per-use-case routing + validation suite.** Admin area (RBAC `admin`-gated): provider registry (OpenAI-compatible, Anthropic, Azure OpenAI, Bedrock, on-prem vLLM/Ollama; base URL, server-side credential reference, capability flags); per-model connectivity test + latency probe; **golden-prompt validation suite** (asserts tool-call correctness, JSON-schema compliance, safety checks; pass/fail history per model version); per-use-case routing (`chat_agent`, `explanations`, `draft_generation`, `forecast_narrative`) with parameters + fallback chains. **API keys never reach the frontend** — server-side secret store only; UI shows masked references. Agent resolves its model at runtime through this registry |
| D22 | Chat backend architecture | **New dedicated Python "Agent Service" (FastAPI)**, peer to the AI/ML Service (latency isolation from batch ML). Agent calls core Rust services **through the API Gateway using the acting user's JWT** — RBAC/guardrails enforce exactly as if the user clicked the UI; single-writer rule (D15) holds structurally. Defaults: **SSE** for token streaming (NATS-over-WS stays for inventory events); persistence in PostgreSQL (`ChatSession`, `ChatMessage`, `ToolCallLog`) + Redis for in-flight streaming state; every tool call audited via Audit Service (user, session, prompt hash, tool, args, result, latency); **agent never exceeds caller's role** (analyst → read-only tools automatically) |
| D23 | Chat/LLM phasing | **Phase 2 — first item of Phase 2.** This PRD fully specs the AI Native chat + LLM config platform now, but MVP build sequencing is unaffected: MVP's risk budget stays on the inventory transformation (O&D, guardrails, holds). If pilot demos later demand an LLM story, the previously-discussed minimal read-only slice is a strict subset of the Phase 2 build |

---

**Document End**

*Prepared for: AI Native Airline Inventory Project*  
*Version: 2.0 (Refined Draft — decisions D1–D23 applied, see §14.4)*  
*Next review: 2026-12-14*