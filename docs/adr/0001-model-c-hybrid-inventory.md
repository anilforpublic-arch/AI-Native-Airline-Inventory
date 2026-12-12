# ADR-0001: Model C — Hybrid Attribute-Bucket + Overflow-Pool Inventory

**Status:** Accepted (2026-12-08)
**Decisions covered:** PRD §14.4 D1, D2a, D2b, D5
**Related:** PRD §3.2.1, §3.2.2, §5.2.4, §5.3; ADR-0002 (O&D control layer)

## Context

The system replaces RBD-based inventory with attribute-based control (PRD §1.1). Two candidate
shapes dominated the design discussion:

1. **Pure buckets** — one inventory record per attribute combination. Clean and precise, but
   sparse: most combinations sell zero seats on most flights, and every new fare/attribute
   combination requires new records. Demand that does not fit any configured combination has
   nowhere to go except "unlimited", which breaks the floor invariant.
2. **Pure pool** — one cabin-level record per flight, attributes evaluated only at sell time.
   Simple, but loses per-combination control: RM cannot cap or open/close a specific attribute
   combination independently, and AI allocation recommendations have no granular target.

The airline also requires AI-driven allocation from MVP (D2b) and count-based ancillary
inventory with capacity caps (D4), which need per-record counters that can be decremented
transactionally.

## Decision

Adopt **Model C — Hybrid** (D1):

- Per-leg, per-cabin **attribute buckets**: one `Inventory` record (`record_type = bucket`) per
  configured attribute combination, each with `total_capacity`, `available_seats`,
  `hold_seats`, `blocked_seats` (PRD §5.2.4).
- One shared **cabin-level overflow pool** per cabin per leg: an `Inventory` record with
  `record_type = pool` and `attribute_combination = null`.
- The pool is an **independent inventory record** with its own counters (D2a) — not a derived
  view of "everything not in a bucket".
- **Invariant, enforced on every write:** `Σ attribute buckets + pool ≤ cabin_total`, checked
  inside a SQLx transaction with optimistic locking (PRD §3.2.1, §5.3).
- Product → inventory matching uses **hierarchical fallback** (D5): most-specific attribute
  combination → progressively less-specific combinations → cabin overflow pool last.
- Floor invariant `available ≥ confirmed + active holds` holds across buckets + pool, making
  oversell structurally impossible in MVP (PRD §3.6, D13).
- AI allocation operates on buckets and the pool from MVP (D2b), always through the §3.6
  guardrail layer; the Inventory Service (Rust) is the sole writer (D15).

## Consequences

**Positive**

- Granular control (open/close/cap per combination) without abandoning simplicity: unconfigured
  or overflow demand lands in the pool instead of becoming unbounded.
- Every sellable unit is a row with counters → holds, guardrails, rollback, and audit all work
  on the same primitive.
- Invariant is a single SQL-checked expression per (flight, cabin); enforceable as a DB
  constraint plus transactional check.
- Ancillary capacity caps (D4) reuse the same record shape (`record_type = bucket` scoped to
  ancillary attributes).

**Negative / accepted costs**

- Two record kinds per cabin instead of one; readers must know the bucket→pool fallback order.
- Bucket sizing is an operational concern: RM must decide initial allocations per combination
  (mitigated by AI recommendations under guardrails, D2b).
- Equipment swaps must re-validate the invariant across all records of a cabin (mitigated by
  the swap wizard failing closed with 422 — PRD §4.6.9, `contracts/openapi.yaml`).

## Alternatives considered

- **Pure buckets (Model A):** rejected — unbounded overflow problem; combinatorial record
  explosion; no safe default when no bucket matches.
- **Pure pool (Model B):** rejected — no per-combination control; AI allocation has no target;
  cannot express "close the refundable combo, keep selling restricted".
- **Buckets with derived pool (pool = cabin_total − Σ buckets):** rejected (D2a) — a derived
  pool cannot hold blocked/hold counters independently, so holds on overflow demand would have
  to fake a bucket, breaking the invariant's clean enforcement.
- **Virtual RBD mapping layer on top:** dropped permanently (D11) — no consumer requires it in
  MVP; any future GDS distribution gets its own design.