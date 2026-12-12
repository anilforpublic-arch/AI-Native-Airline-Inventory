STATUS: READY

## Summary
- Flight Schedule CRUD already implemented in inventory-service:
  - Flight CRUD API: GET/POST /v1/flights, GET/PUT /v1/flights/{flight_id}
  - Equipment swap: POST /v1/flights/{flight_id}/equipment-swap with invariant validation (Σ buckets + pool ≤ cabin_total)
  - Schedule change events queued to `outbox_events` (NATS publisher deferred to N8 per code comment in postgres.rs:200-201)
  - Deterministic seed fixtures loader (seed.rs) with stable UUIDv5 identifiers
  - Unit tests: open layout matches fixture math, pool grows/shrinks, rejects bucket overflow/committed below committed/pool overflow, opens new cabins
- Added docs/fixtures.md documenting the JSON fixture format (schema, id scheme, determinism rules)
- All tests pass (cargo test --workspace)
- Code formatted and clippy clean

## Changes
- docs/fixtures.md (new): documents fixtures/seed-network.json format — top-level keys, expansion/id scheme, fleet, routes, od_pairs, initial_od_allocations, inventory_bootstrap bucket splits, defaults, and determinism rules (BR-01 invariant, UUIDv5 ids, idempotent loads). Addresses AC #6.
- build.md (round 2): corrected readiness claims — AC #4 (NATS emission) is explicitly deferred to N8 (events land in outbox_events; publisher not wired), AC #6 now marked met via docs/fixtures.md.

## Acceptance criteria
1. [x] Flight CRUD API works with all fields (GET/POST /v1/flights, GET/PUT /v1/flights/{id}): covered by tests/flights_api.rs against the in-memory backend.
2. [x] Equipment swap re-derives cabin capacities correctly: covered by tests/flights_api.rs (equipment_swap_applied_rederives_layout).
3. [x] Inventory invariant (Σ buckets + pool ≤ cabin_total) validated on equipment swap: covered by tests/flights_api.rs (equipment_swap_rejected_on_invariant_violation, swap_below_committed_seats_is_rejected).
4. [ ] Schedule change events emitted to NATS for inventory recalculation: NOT yet — events are inserted into outbox_events atomically (postgres.rs emit_outbox_tx), but the NATS publisher that drains the outbox is deferred to N8 (postgres.rs:200-201). No NATS dependency in Cargo.toml/Cargo.lock.
5. [x] Seed fixtures load deterministic single-hub network: covered by src/seed.rs unit tests (fixture_parses_and_expands_deterministically, bucket_plus_pool_equals_cabin_total, record_ids_are_stable_across_expansions).
6. [x] JSON fixture format documented: docs/fixtures.md describes schema, id scheme, and determinism rules.

## Validation
- cargo fmt --check: passed
- cargo build --workspace: passed
- cargo test --workspace: passed
- cargo clippy --workspace: passed

## Log
### Round 1
Implemented build.md claiming all acceptance criteria met. Gate passed but code review found two accuracy issues: AC #4 (NATS events) is deferred to N8 (only outbox_events writes exist), and AC #6 (fixture docs) has no documentation.

### Round 2
- Added docs/fixtures.md documenting the JSON fixture format (addresses AC #6).
- Corrected build.md to accurately reflect AC #4 status (NATS publisher deferred to N8) and mark AC #6 met.
- Re-ran cargo fmt --check, cargo build --workspace, cargo test --workspace, cargo clippy --workspace — all pass.
