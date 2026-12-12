# Seed Fixture Format — `fixtures/seed-network.json`

**PRD §14.4 D9** — deterministic seed fixtures for a sample single-hub network.
**Status:** Accepted (Aurora Air demo network)

## Overview

`fixtures/seed-network.json` is the single source of truth for the deterministic
Aurora Air seed network loaded by `services/inventory-service/src/seed.rs`
(`load_fixture_network`). Every identifier in the network derives from a fixed
UUIDv5 namespace (`SEED_NAMESPACE = 53454544-0000-5000-8000-000000000001`)
plus a stable name string, so reloading the fixture yields byte-identical ids
across environments (AC-22).

The fixture is loaded idempotently (`ON CONFLICT (id) DO NOTHING`) and
early-exits when the anchor flight already exists, so a running service never
duplicates seed data.

## Top-level structure

| Key | Type | Description |
|-----|------|-------------|
| `_meta` | object | Airline metadata, determinism notes, hub |
| `expansion` | object | Anchor date, number of days, id scheme |
| `airports` | array | IATA airport definitions (hub flagged) |
| `fleet` | array | Aircraft types with per-cabin seat totals |
| `routes` | array | Directional routes with departures & flight numbers |
| `od_pairs` | object | Origin-destination pairs (direct + connecting via hub) |
| `initial_od_allocations` | array | Per (pair, route, cabin) allocation limits |
| `inventory_bootstrap` | object | Per-cabin bucket splits (pct of cabin total) |
| `defaults` | object | Hold TTL, guardrail defaults |

## `expansion` — deterministic network expansion

```json
{
  "anchor_date": "2027-01-01",
  "days": 90,
  "id_scheme": "FLT-{flight_number}-{yyyymmdd}",
  "example_ids_for_day_0": ["FLT-AX100-20270101", "FLT-AX101-20270101", ...]
}
```

- `anchor_date`: first date of the scheduling window.
- `days`: how many days to expand each route (e.g. 90 days → 32 legs/day × 90 = 2880 flights).
- `id_scheme`: stable flight id name `FLT-{flight_number}-{yyyymmdd}`, hashed with UUIDv5 into `SEED_NAMESPACE` to produce the flight's primary key.

## `fleet` — aircraft cabin layout

```json
{
  "aircraft_type": "A321neo",
  "cabins": { "Y": 176, "W": 12, "C": 12 },
  "total_seats": 200,
  "use": "trunk routes"
}
```

Each fleet entry maps an aircraft type to a per-cabin seat total (`cabins`).
Routes reference an `aircraft_type`, which determines each flight's cabin totals
and default bucket splits.

## `routes` — directional legs

```json
{
  "route_id": "DEN-LAX",
  "origin": "DEN",
  "destination": "LAX",
  "aircraft_type": "A321neo",
  "freq_per_day": 2,
  "duration_minutes": 165,
  "departures": ["07:00", "17:30"],
  "flight_numbers": ["AX100", "AX102"]
}
```

One route row per directional leg. `departures` and `flight_numbers` are
parallel arrays of equal length; each index pairs a departure time with a
flight number. The network expands each departure × each day in the window
into one flight leg.

## `od_pairs` — origin-destination pairs

```json
{
  "direct": [
    { "pair_id": "OD-DEN-LAX", "origin": "DEN", "destination": "LAX", "via_legs": ["DEN-LAX"] }
  ],
  "connecting_via_hub": [
    { "pair_id": "OD-ABQ-LAS", "origin": "ABQ", "destination": "LAS", "via_legs": ["ABQ-DEN", "DEN-LAS"] }
  ]
}
```

- `direct`: pairs served by a single leg.
- `connecting_via_hub`: pairs whose itinerary spans multiple legs via the DEN hub.

Pair ids are hashed (`ODP-{pair_id}`) into deterministic `od_pairs` rows.

## `initial_od_allocations` — per-pair leg cabin caps

```json
{
  "od_pair_id": "OD-ABQ-LAS",
  "route_id": "ABQ-DEN",
  "cabin": "Y",
  "allocation_limit": 24,
  "note": "protect regional leg for connecting traffic"
}
```

One row constrains how many seats a given O&D pair may consume on one
(leg, cabin). Expanded per scheduled flight on the referenced route
(allocation is per od_pair × leg × cabin).

## `inventory_bootstrap` — bucket splits per cabin

```json
{
  "description": "Seed bucket splits per cabin (percentages of cabin total, floored). Remainder goes to the cabin overflow pool. Invariant Σ buckets + pool ≤ cabin_total holds by construction.",
  "splits": {
    "Y": [
      { "attribute_combination": { "refundable": false, "fare_type": "value" }, "pct": 40 },
      { "attribute_combination": { "refundable": true, "fare_type": "flex" }, "pct": 30 }
    ],
    "W": [
      { "attribute_combination": { "refundable": true, "fare_type": "premium_flex" }, "pct": 50 }
    ],
    "C": [
      { "attribute_combination": { "refundable": true, "fare_type": "business_flex" }, "pct": 60 }
    ]
  }
}
```

For each cabin:
1. `attribute_combination` is a typed JSON object (booleans stay booleans,
   enums stay strings — N3b).
2. `pct` is the percentage of `cabin_total` allocated to that bucket,
   floored to an integer.
3. The sum of bucket capacities is subtracted from `cabin_total`; the
   remainder becomes one `pool` record for the cabin.

**Invariant (BR-01):** per cabin, `Σ bucket capacities + pool capacity == cabin_total`. This holds by construction for the seed network and is re-validated on every schedule edit / equipment swap (`plan_capacity_change`).

Cabins not listed in `inventory_bootstrap.splits` open pool-only (100% overflow).

## `defaults` — operational defaults

```json
{
  "hold_ttl_minutes": 20,
  "guardrails": {
    "capacity_cap_pct": 15,
    "rate_limit_minutes": 30,
    "lock_state": "unlocked",
    "circuit_breaker": { "max_auto_changes_per_hour": 6, "action": "pause_and_alert" }
  }
}
```

Default hold TTL and network-wide guardrail defaults applied at seed time.

## Determinism rules

1. **Fixed anchor date + fixed expansion rules** — no random elements.
2. **UUIDv5 ids** — every id = `UUIDv5(SEED_NAMESPACE, stable_name)` where `stable_name` is a documented string (e.g. `FLT-AX100-20270101`, `INV-AX100-20270101-Y-1`, `ODP-OD-DEN-LAX`, `ALLOC-OD-ABQ-LAS-FLT-AX100-20270101-Y`).
3. **Idempotent loads** — all inserts use `ON CONFLICT (id) DO NOTHING`; the loader early-exits when the anchor flight is already present.
4. **Consumed units are never reset** — re-seeding leaves holds/sales in place (ancillary caps never reset their `confirmed_seats` counter).

## Verification

The fixture is unit-tested without a database in
`services/inventory-service/src/seed.rs`:
- `fixture_parses_and_expands_deterministically` — ids stable across expansions (AC-22)
- `bucket_plus_pool_equals_cabin_total` — BR-01 invariant holds for every flight × cabin
- `record_ids_are_stable_across_expansions` — deterministic id scheme
