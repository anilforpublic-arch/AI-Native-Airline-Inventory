use crate::error::{InventoryError, Result};
use crate::model::{
    Allocation, AttributeCombination, Cabin, HoldLeg, InventoryRecord, RecordSeed, RecordState,
    RecordType,
};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug)]
pub struct CabinLedger {
    pub cabin: Cabin,
    pub cabin_total: u32,
    pub buckets: Vec<InventoryRecord>,
    pub pool: InventoryRecord,
}

impl CabinLedger {
    pub fn new(
        cabin: Cabin,
        cabin_total: u32,
        bucket_specs: Vec<(AttributeCombination, u32)>,
    ) -> Result<Self> {
        let bucket_sum: u32 = bucket_specs.iter().map(|(_, cap)| cap).sum();
        if bucket_sum > cabin_total {
            return Err(InventoryError::CapacityInvariant {
                sum: bucket_sum,
                total: cabin_total,
            });
        }
        let buckets = bucket_specs
            .into_iter()
            .map(|(combination, cap)| InventoryRecord {
                id: Uuid::new_v4(),
                record_type: RecordType::Bucket,
                combination: Some(combination),
                state: RecordState::new(cap),
            })
            .collect();
        let pool = InventoryRecord {
            id: Uuid::new_v4(),
            record_type: RecordType::Pool,
            combination: None,
            state: RecordState::new(cabin_total - bucket_sum),
        };
        Ok(Self {
            cabin,
            cabin_total,
            buckets,
            pool,
        })
    }

    pub fn from_seeds(cabin: Cabin, cabin_total: u32, seeds: Vec<RecordSeed>) -> Result<Self> {
        let capacity_sum: u32 = seeds.iter().map(|seed| seed.capacity).sum();
        if capacity_sum > cabin_total {
            return Err(InventoryError::CapacityInvariant {
                sum: capacity_sum,
                total: cabin_total,
            });
        }
        let mut buckets = Vec::new();
        let mut pool: Option<InventoryRecord> = None;
        for seed in seeds {
            let record_type = if seed.combination.is_some() {
                RecordType::Bucket
            } else {
                RecordType::Pool
            };
            let record = InventoryRecord {
                id: seed.id,
                record_type,
                combination: seed.combination,
                state: RecordState {
                    capacity: seed.capacity,
                    blocked: seed.blocked,
                    holds: seed.holds,
                    confirmed: seed.confirmed,
                    version: seed.version,
                },
            };
            match record_type {
                RecordType::Bucket => buckets.push(record),
                RecordType::Pool => {
                    if pool.is_some() {
                        return Err(InventoryError::InvariantViolation(format!(
                            "cabin {cabin} has multiple pool records"
                        )));
                    }
                    pool = Some(record);
                }
            }
        }
        let pool = pool.ok_or_else(|| {
            InventoryError::InvariantViolation(format!("cabin {cabin} has no pool record"))
        })?;
        Ok(Self {
            cabin,
            cabin_total,
            buckets,
            pool,
        })
    }

    pub fn records(&self) -> impl Iterator<Item = &InventoryRecord> {
        self.buckets.iter().chain(std::iter::once(&self.pool))
    }

    pub fn find(&self, record_id: Uuid) -> Option<&InventoryRecord> {
        self.records().find(|r| r.id == record_id)
    }

    pub fn find_mut(&mut self, record_id: Uuid) -> Option<&mut InventoryRecord> {
        self.buckets
            .iter_mut()
            .chain(std::iter::once(&mut self.pool))
            .find(|r| r.id == record_id)
    }

    /// Records a demand may draw from, in draw order (PRD §3.2.2 / D5, Q26=A):
    /// buckets whose combination covers the entire demand, most-specific first
    /// (specificity DESC, tie by record id for determinism), then the cabin
    /// overflow pool last. An empty-attribute demand is covered by every
    /// bucket, so unrestricted demand drains the bucket hierarchy before the
    /// pool; a more-specific demand than a bucket only matches buckets that
    /// cover all of its attributes.
    pub fn matched_records<'a>(
        &'a self,
        request: &AttributeCombination,
    ) -> Vec<&'a InventoryRecord> {
        let mut matched: Vec<&InventoryRecord> = self
            .buckets
            .iter()
            .filter(|b| {
                b.combination
                    .as_ref()
                    .is_some_and(|c| c.is_consistent_with(request))
            })
            .collect();
        matched.sort_by(|a, b| {
            let sa = a
                .combination
                .as_ref()
                .map(AttributeCombination::specificity)
                .unwrap_or(0);
            let sb = b
                .combination
                .as_ref()
                .map(AttributeCombination::specificity)
                .unwrap_or(0);
            sb.cmp(&sa).then_with(|| a.id.cmp(&b.id))
        });
        matched.push(&self.pool);
        matched
    }

    pub fn plan_allocation(
        &self,
        request: &AttributeCombination,
        seats: u32,
    ) -> Result<Vec<Allocation>> {
        let mut remaining = seats;
        let mut allocations = Vec::new();
        for record in self.matched_records(request) {
            if remaining == 0 {
                break;
            }
            let take = remaining.min(record.state.sellable());
            if take > 0 {
                allocations.push(Allocation {
                    record_id: record.id,
                    seats: take,
                });
                remaining -= take;
            }
        }
        if remaining > 0 {
            return Err(InventoryError::InsufficientAvailability {
                cabin: self.cabin.clone(),
                requested: seats,
                available: seats - remaining,
            });
        }
        Ok(allocations)
    }

    pub fn apply_sell(&mut self, allocations: &[Allocation]) -> Result<()> {
        let cabin = self.cabin.clone();
        for allocation in allocations {
            let record =
                self.find_mut(allocation.record_id)
                    .ok_or(InventoryError::RecordNotFound(
                        allocation.record_id.to_string(),
                    ))?;
            if allocation.seats > record.state.sellable() {
                return Err(InventoryError::InsufficientAvailability {
                    cabin: cabin.clone(),
                    requested: allocation.seats,
                    available: record.state.sellable(),
                });
            }
            record.state.confirmed += allocation.seats;
            record.state.version += 1;
        }
        Ok(())
    }

    pub fn apply_hold(&mut self, legs: &[HoldLeg]) -> Result<()> {
        let cabin = self.cabin.clone();
        for leg in legs {
            let record = self
                .find_mut(leg.record_id)
                .ok_or(InventoryError::RecordNotFound(leg.record_id.to_string()))?;
            if leg.seats > record.state.sellable() {
                return Err(InventoryError::InsufficientAvailability {
                    cabin: cabin.clone(),
                    requested: leg.seats,
                    available: record.state.sellable(),
                });
            }
            record.state.holds += leg.seats;
            record.state.version += 1;
        }
        Ok(())
    }

    pub fn release_hold(&mut self, legs: &[HoldLeg]) -> Result<()> {
        for leg in legs {
            let record = self
                .find_mut(leg.record_id)
                .ok_or(InventoryError::RecordNotFound(leg.record_id.to_string()))?;
            record.state.holds = record.state.holds.saturating_sub(leg.seats);
            record.state.version += 1;
        }
        Ok(())
    }

    pub fn confirm_hold(&mut self, legs: &[HoldLeg]) -> Result<()> {
        let cabin = self.cabin.clone();
        for leg in legs {
            let record = self
                .find_mut(leg.record_id)
                .ok_or(InventoryError::RecordNotFound(leg.record_id.to_string()))?;
            if leg.seats > record.state.holds {
                return Err(InventoryError::InvariantViolation(format!(
                    "cannot confirm {} seats from cabin {}: record holds only {}",
                    leg.seats, cabin, record.state.holds
                )));
            }
            record.state.holds -= leg.seats;
            record.state.confirmed += leg.seats;
            record.state.version += 1;
        }
        Ok(())
    }

    pub fn set_blocked(&mut self, record_id: Uuid, blocked: u32) -> Result<()> {
        let record = self
            .find_mut(record_id)
            .ok_or(InventoryError::RecordNotFound(record_id.to_string()))?;
        if blocked + record.state.holds + record.state.confirmed > record.state.capacity {
            return Err(InventoryError::InvariantViolation(format!(
                "blocked {} exceeds capacity {} for record {}",
                blocked, record.state.capacity, record_id
            )));
        }
        record.state.blocked = blocked;
        record.state.version += 1;
        Ok(())
    }

    pub fn capacity_sum(&self) -> u32 {
        self.records().map(|r| r.state.capacity).sum()
    }

    pub fn check_floor(&self) -> Result<()> {
        for record in self.records() {
            if !record.state.floor_holds() {
                return Err(InventoryError::InvariantViolation(format!(
                    "cabin {} record {} violates floor: blocked {} + holds {} + confirmed {} > capacity {}",
                    self.cabin,
                    record.id,
                    record.state.blocked,
                    record.state.holds,
                    record.state.confirmed,
                    record.state.capacity
                )));
            }
        }
        Ok(())
    }
}

pub fn build_ledgers(
    cabin_totals: &BTreeMap<Cabin, u32>,
    bucket_specs: &BTreeMap<Cabin, Vec<(AttributeCombination, u32)>>,
) -> Result<BTreeMap<Cabin, CabinLedger>> {
    let mut ledgers = BTreeMap::new();
    for (cabin, total) in cabin_totals {
        let specs = bucket_specs.get(cabin).cloned().unwrap_or_default();
        ledgers.insert(
            cabin.clone(),
            CabinLedger::new(cabin.clone(), *total, specs)?,
        );
    }
    Ok(ledgers)
}
