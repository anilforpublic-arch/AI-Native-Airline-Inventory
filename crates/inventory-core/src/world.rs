use crate::error::{InventoryError, Result};
use crate::ledger::{build_ledgers, CabinLedger};
use crate::model::{
    AttributeCombination, Cabin, FlightId, HoldId, HoldLeg, HoldPlan, HoldPlanLeg, HoldStatus,
    LegPlan, LegRequest, RecordSeed, SeatHold,
};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug)]
pub struct FlightInventory {
    pub flight_id: FlightId,
    pub cabins: BTreeMap<Cabin, CabinLedger>,
}

impl FlightInventory {
    pub fn new(
        flight_id: FlightId,
        cabin_totals: &BTreeMap<Cabin, u32>,
        bucket_specs: &BTreeMap<Cabin, Vec<(AttributeCombination, u32)>>,
    ) -> Result<Self> {
        Ok(Self {
            flight_id,
            cabins: build_ledgers(cabin_totals, bucket_specs)?,
        })
    }

    pub fn from_seed_map(
        flight_id: FlightId,
        cabins: BTreeMap<Cabin, (u32, Vec<RecordSeed>)>,
    ) -> Result<Self> {
        let mut ledgers = BTreeMap::new();
        for (cabin, (total, seeds)) in cabins {
            let ledger = CabinLedger::from_seeds(cabin.clone(), total, seeds)?;
            ledgers.insert(cabin, ledger);
        }
        Ok(Self {
            flight_id,
            cabins: ledgers,
        })
    }

    pub fn sellable_for_cabin(&self, cabin: &Cabin) -> Option<u32> {
        self.cabins
            .get(cabin)
            .map(|ledger| ledger.records().map(|r| r.state.sellable()).sum())
    }
}

pub struct WorldState {
    flights: BTreeMap<FlightId, FlightInventory>,
    holds: BTreeMap<HoldId, SeatHold>,
}

impl WorldState {
    pub fn new() -> Self {
        Self {
            flights: BTreeMap::new(),
            holds: BTreeMap::new(),
        }
    }

    pub fn add_flight(&mut self, flight: FlightInventory) -> Result<()> {
        if self.flights.contains_key(&flight.flight_id) {
            return Err(InventoryError::InvariantViolation(format!(
                "flight {} already present",
                flight.flight_id
            )));
        }
        self.flights.insert(flight.flight_id, flight);
        Ok(())
    }

    pub fn add_flight_from_seeds(
        &mut self,
        flight_id: FlightId,
        cabins: BTreeMap<Cabin, (u32, Vec<RecordSeed>)>,
    ) -> Result<()> {
        let flight = FlightInventory::from_seed_map(flight_id, cabins)?;
        self.add_flight(flight)
    }

    pub fn flight(&self, flight_id: &FlightId) -> Option<&FlightInventory> {
        self.flights.get(flight_id)
    }

    pub fn flights(&self) -> impl Iterator<Item = &FlightInventory> {
        self.flights.values()
    }

    pub fn flight_mut(&mut self, flight_id: &FlightId) -> Option<&mut FlightInventory> {
        self.flights.get_mut(flight_id)
    }

    pub fn hold(&self, hold_id: &HoldId) -> Option<&SeatHold> {
        self.holds.get(hold_id)
    }

    pub fn holds(&self) -> impl Iterator<Item = &SeatHold> {
        self.holds.values()
    }

    fn ledger_for<'a>(&'a self, flight_id: &FlightId, cabin: &Cabin) -> Result<&'a CabinLedger> {
        let flight = self.flights.get(flight_id).ok_or_else(|| {
            InventoryError::InvariantViolation(format!("unknown flight {flight_id}"))
        })?;
        flight
            .cabins
            .get(cabin)
            .ok_or_else(|| InventoryError::UnknownCabin(cabin.clone(), flight_id.to_string()))
    }

    fn ledger_for_mut<'a>(
        &'a mut self,
        flight_id: &FlightId,
        cabin: &Cabin,
    ) -> Result<&'a mut CabinLedger> {
        let flight = self.flights.get_mut(flight_id).ok_or_else(|| {
            InventoryError::InvariantViolation(format!("unknown flight {flight_id}"))
        })?;
        flight
            .cabins
            .get_mut(cabin)
            .ok_or_else(|| InventoryError::UnknownCabin(cabin.clone(), flight_id.to_string()))
    }

    pub fn plan_sell(&self, legs: &[LegRequest]) -> Result<Vec<LegPlan>> {
        let mut plans = Vec::with_capacity(legs.len());
        for leg in legs {
            let ledger = self.ledger_for(&leg.flight_id, &leg.cabin)?;
            let allocations = ledger.plan_allocation(&leg.combination, leg.seats)?;
            plans.push(LegPlan {
                flight_id: leg.flight_id,
                cabin: leg.cabin.clone(),
                allocations,
            });
        }
        Ok(plans)
    }

    pub fn commit_sell(&mut self, plans: Vec<LegPlan>) -> Result<()> {
        for plan in &plans {
            let ledger = self.ledger_for(&plan.flight_id, &plan.cabin)?;
            for allocation in &plan.allocations {
                let record =
                    ledger
                        .find(allocation.record_id)
                        .ok_or(InventoryError::RecordNotFound(
                            allocation.record_id.to_string(),
                        ))?;
                if allocation.seats > record.state.sellable() {
                    return Err(InventoryError::InsufficientAvailability {
                        cabin: plan.cabin.clone(),
                        requested: allocation.seats,
                        available: record.state.sellable(),
                    });
                }
            }
        }
        for plan in &plans {
            let ledger = self.ledger_for_mut(&plan.flight_id, &plan.cabin)?;
            ledger.apply_sell(&plan.allocations)?;
        }
        Ok(())
    }

    pub fn sell_legs(&mut self, legs: &[LegRequest]) -> Result<Vec<LegPlan>> {
        let plans = self.plan_sell(legs)?;
        self.commit_sell(plans.clone())?;
        Ok(plans)
    }

    pub fn plan_hold(&self, legs: &[LegRequest]) -> Result<HoldPlan> {
        let mut plan_legs = Vec::with_capacity(legs.len());
        for leg in legs {
            let ledger = self.ledger_for(&leg.flight_id, &leg.cabin)?;
            let allocations = ledger.plan_allocation(&leg.combination, leg.seats)?;
            plan_legs.push(HoldPlanLeg {
                flight_id: leg.flight_id,
                cabin: leg.cabin.clone(),
                allocations,
            });
        }
        Ok(HoldPlan { legs: plan_legs })
    }

    pub fn commit_hold(
        &mut self,
        plan: HoldPlan,
        seats: u32,
        now: DateTime<Utc>,
        ttl_minutes: i64,
        created_by_order: Option<Uuid>,
    ) -> Result<SeatHold> {
        for plan_leg in &plan.legs {
            let ledger = self.ledger_for(&plan_leg.flight_id, &plan_leg.cabin)?;
            for allocation in &plan_leg.allocations {
                let record =
                    ledger
                        .find(allocation.record_id)
                        .ok_or(InventoryError::RecordNotFound(
                            allocation.record_id.to_string(),
                        ))?;
                if allocation.seats > record.state.sellable() {
                    return Err(InventoryError::InsufficientAvailability {
                        cabin: plan_leg.cabin.clone(),
                        requested: allocation.seats,
                        available: record.state.sellable(),
                    });
                }
            }
        }
        let mut hold_legs = Vec::new();
        for plan_leg in &plan.legs {
            let ledger = self.ledger_for_mut(&plan_leg.flight_id, &plan_leg.cabin)?;
            let legs: Vec<HoldLeg> = plan_leg
                .allocations
                .iter()
                .map(|a| HoldLeg {
                    flight_id: plan_leg.flight_id,
                    cabin: plan_leg.cabin.clone(),
                    record_id: a.record_id,
                    seats: a.seats,
                })
                .collect();
            ledger.apply_hold(&legs)?;
            hold_legs.extend(legs);
        }
        let hold = SeatHold {
            id: Uuid::new_v4(),
            legs: hold_legs,
            seats,
            status: HoldStatus::Active,
            expires_at: now + chrono::Duration::minutes(ttl_minutes),
            created_by_order,
        };
        self.holds.insert(hold.id, hold.clone());
        Ok(hold)
    }

    pub fn confirm_hold(&mut self, hold_id: HoldId) -> Result<SeatHold> {
        let hold = self
            .holds
            .get(&hold_id)
            .ok_or(InventoryError::HoldNotFound(hold_id.to_string()))?
            .clone();
        if hold.status != HoldStatus::Active {
            return Err(InventoryError::HoldNotActive {
                id: hold_id.to_string(),
                status: hold.status.as_str().to_string(),
            });
        }
        let mut by_flight: BTreeMap<(FlightId, Cabin), Vec<HoldLeg>> = BTreeMap::new();
        for leg in &hold.legs {
            by_flight
                .entry((leg.flight_id, leg.cabin.clone()))
                .or_default()
                .push(leg.clone());
        }
        for ((flight_id, cabin), legs) in &by_flight {
            let ledger = self.ledger_for(flight_id, cabin)?;
            for leg in legs {
                let record = ledger
                    .find(leg.record_id)
                    .ok_or(InventoryError::RecordNotFound(leg.record_id.to_string()))?;
                if leg.seats > record.state.holds {
                    return Err(InventoryError::InvariantViolation(format!(
                        "cannot confirm {} seats from cabin {}: record holds only {}",
                        leg.seats, cabin, record.state.holds
                    )));
                }
            }
        }
        for ((flight_id, cabin), legs) in by_flight {
            let ledger = self.ledger_for_mut(&flight_id, &cabin)?;
            ledger.confirm_hold(&legs)?;
        }
        let mut confirmed = hold;
        confirmed.status = HoldStatus::Confirmed;
        self.holds.insert(hold_id, confirmed.clone());
        Ok(confirmed)
    }

    pub fn release_hold(&mut self, hold_id: HoldId) -> Result<SeatHold> {
        let hold = self
            .holds
            .get(&hold_id)
            .ok_or(InventoryError::HoldNotFound(hold_id.to_string()))?
            .clone();
        if hold.status != HoldStatus::Active {
            return Err(InventoryError::HoldNotActive {
                id: hold_id.to_string(),
                status: hold.status.as_str().to_string(),
            });
        }
        let mut by_flight: BTreeMap<(FlightId, Cabin), Vec<HoldLeg>> = BTreeMap::new();
        for leg in &hold.legs {
            by_flight
                .entry((leg.flight_id, leg.cabin.clone()))
                .or_default()
                .push(leg.clone());
        }
        for ((flight_id, cabin), legs) in by_flight {
            let ledger = self.ledger_for_mut(&flight_id, &cabin)?;
            ledger.release_hold(&legs)?;
        }
        let mut released = hold;
        released.status = HoldStatus::Released;
        self.holds.insert(hold_id, released.clone());
        Ok(released)
    }

    pub fn expire_due(&mut self, now: DateTime<Utc>) -> Vec<HoldId> {
        let due: Vec<HoldId> = self
            .holds
            .iter()
            .filter(|(_, h)| h.status == HoldStatus::Active && h.expires_at <= now)
            .map(|(id, _)| *id)
            .collect();
        let mut expired = Vec::new();
        for hold_id in due {
            if let Ok(hold) = self.release_hold(hold_id) {
                let mut hold = hold;
                hold.status = HoldStatus::Expired;
                self.holds.insert(hold_id, hold);
                expired.push(hold_id);
            }
        }
        expired
    }

    pub fn itinerary_available(&self, legs: &[LegRequest]) -> Option<u32> {
        let mut min: Option<u32> = None;
        for leg in legs {
            let flight = self.flights.get(&leg.flight_id)?;
            let available = flight
                .cabins
                .get(&leg.cabin)
                .map(|ledger| ledger.records().map(|r| r.state.sellable()).sum())?;
            min = Some(min.map_or(available, |m: u32| m.min(available)));
        }
        min
    }

    pub fn check_invariants(&self) -> Result<()> {
        for (flight_id, flight) in &self.flights {
            for (cabin, ledger) in &flight.cabins {
                ledger.check_floor()?;
                if ledger.capacity_sum() != ledger.cabin_total {
                    return Err(InventoryError::InvariantViolation(format!(
                        "flight {flight_id} cabin {cabin}: record capacities sum to {} but cabin_total is {}",
                        ledger.capacity_sum(),
                        ledger.cabin_total
                    )));
                }
            }
        }
        for (hold_id, hold) in &self.holds {
            if hold.status == HoldStatus::Active {
                for leg in &hold.legs {
                    let ledger = self.ledger_for(&leg.flight_id, &leg.cabin)?;
                    let record = ledger
                        .find(leg.record_id)
                        .ok_or(InventoryError::RecordNotFound(leg.record_id.to_string()))?;
                    if record.state.holds < leg.seats {
                        return Err(InventoryError::InvariantViolation(format!(
                            "active hold {hold_id} references {} seats on record {} which holds {}",
                            leg.seats, leg.record_id, record.state.holds
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

impl Default for WorldState {
    fn default() -> Self {
        Self::new()
    }
}
