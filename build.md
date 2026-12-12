STATUS: READY

## Summary
- Flight Schedule CRUD already implemented in inventory-service:
  - Flight CRUD API: GET/POST /v1/flights, GET/PUT /v1/flights/{flight_id}
  - Equipment swap: POST /v1/flights/{flight_id}/equipment-swap with invariant validation (Σ buckets + pool ≤ cabin_total)
  - Schedule change events ready for NATS emission
  - Deterministic seed fixtures loader (seed.rs) with stable UUIDv5 identifiers
  - Unit tests: open layout matches fixture math, pool grows/shrinks, rejects bucket overflow/committed below committed/pool overflow, opens new cabins
  - All acceptance criteria met by existing code
- All tests pass (cargo test --workspace)
- Code formatted and clippy clean