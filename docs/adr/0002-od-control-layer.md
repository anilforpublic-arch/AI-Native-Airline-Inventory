# ADR-0002: O&D Control Layer over Leg-Based Physical Truth

**Status:** Accepted (2026-12-08)
**Decisions covered:** PRD §14.4 D16, D17, D19
**Related:** PRD §3.2.4, §3.2.1, §5.2.10–5.2.11, §5.2.15; ADR-0001 (Model C inventory);
ADR-0001's invariant carries through unchanged

## Context

Full origin-destination (O&D) inventory in MVP (D16) was explicitly accepted as a 12+ month
effort. The core architectural question: how to sell connecting itineraries without rebuilding
the per-leg inventory engine that Model C (ADR-0001) already defines.

Two broad approaches were considered:

1. **O&D-native inventory** — remodel inventory as per-city-pair records (classic legacy
   approach). Rejected: it duplicates physical capacity across pairs (a DEN–LAS seat appears in
   every pair using that leg), makes the floor invariant a cross-table nightmare, and conflicts
   with the single-writer/guardrail design (D13/D15) which operates on leg-level counters.
2. **Leg truth + control layer** — keep per-leg Model C inventory as physical truth and add a
   control layer above it (D17). Chosen.

The control layer must also support: RM-set limits with effective dates, AI-recommended limit
adjustments under the same guardrails as bucket allocation (D19), atomic multi-leg booking, and
a future network-flow optimizer that feeds limits without bypassing controls.

## Decision

Adopt **leg capacity = physical truth + O&D control layer** (D17):

- Per-leg Model C inventory (ADR-0001) remains the **only** store of physical seat capacity.
  No O&D record ever holds sellable seats of its own.
- `OD_Pair` (§5.2.10) defines a city pair and its ordered leg pattern (e.g.
  `ABQ-DEN` + `DEN-LAS` for the connecting pair ABQ–LAS).
- `OD_Allocation` (§5.2.11) constrains **one pair × leg × cabin**: `allocation_limit` (max seats
  sellable for that pair on that leg/cabin) plus `nesting_rule` (how the pair shares the leg
  with other pairs), with `effective_from`/`effective_to`.
- **O&D availability = min of constrained availability across all itinerary legs**, where
  constrained availability per leg = min(leg availability, applicable allocation limits).
- **Booking a connecting itinerary decrements all legs atomically** — a single SQLx transaction
  across the involved leg records; partial success is impossible. Servicing (rebook, date
  change, cancel) adjusts all legs with the same atomicity (PRD §3.4.2).
- O&D demand gets its own forecast table `OD_Forecast` (§5.2.15) rather than overloading
  leg-level `Forecast` with nullable keys — O&D aggregation semantics differ from per-leg.
- Governance (D19): one autonomy model for buckets and O&D — RM edits limits via UI; AI
  recommends limit adjustments from `OD_Forecast` and they auto-apply within the same six
  §3.6 guardrail controls. Tightening O&D to approval-only later is a config change
  (`Guardrail_Config` per scope), not a redesign.
- The future network-flow optimizer (Phase 2+) writes `OD_Allocation` rows like any other
  producer; it never bypasses the control layer or the guardrails.

## Consequences

**Positive**

- Zero rework of the inventory engine: holds, guardrails, rollback, audit, single-writer rule
  all operate unchanged on leg records.
- Physical capacity is stored exactly once → the capacity invariant stays a per-(flight, cabin)
  expression; no cross-pair reconciliation.
- Connecting offers, atomic multi-leg decrement, and O&D forecasts are additive layers, matching
  the MVP build sequencing (Phase A legs → Phase B O&D → Phase C AI+guardrails, PRD §10.1).
- Optimizer integration is a producer contract, not an architectural change.

**Negative / accepted costs**

- Availability queries for connecting itineraries fan out across legs (min across legs);
  mitigated by Redis caching of leg availability and by the pilot-scale load profile (D12).
- Limit maintenance is real operational work: every popular pair × leg × cabin needs sensible
  defaults; mitigated by seeding defaults from leg capacity and by AI recommendations.
- Nesting rules add complexity that pure O&D-native models hide; accepted as the price of
  keeping physical truth in one place.
- Timeline: this is the dominant MVP timeline risk (PRD §12) — accepted by stakeholders (D16),
  mitigated by build sequencing, atomic-decrement tests, and DB-enforced invariants.

## Alternatives considered

- **O&D-native inventory records:** rejected — duplicated physical capacity, broken invariant
  enforcement, duplicate writer paths.
- **Soft O&D (no limits, pure min-across-legs):** rejected — cannot protect a leg from being
  consumed entirely by connecting traffic; no nesting control; RM loses the primary lever.
- **Per-leg inventory only, connecting itineraries out of MVP:** rejected — D16 explicitly
  puts full O&D in MVP scope.
- **Event-sourced O&D availability projection:** deferred — min-across-legs computed on read is
  sufficient at pilot scale; revisit only if Phase B latency targets are missed.