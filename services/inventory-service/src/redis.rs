//! Redis-backed hold TTL cache (Q5 / CON-05 / FR-HLD-06).
//!
//! Design (Q5=A, hybrid):
//! - The **Postgres row is the durable record**, written atomically with the
//!   inventory decrement inside the hold transaction. It is the source of truth.
//! - A **Redis key `hold:{id}` with a native TTL** is the live-expiry mirror: it
//!   lets expiry be observed instantly and off the database, and doubles as the
//!   NFR-10 L2 cache for hot hold reads.
//! - A **sweep-based reconciliation backstop** (see `PostgresStore::sweep_holds`)
//!   re-mirrors active holds missing from Redis (safe after a Redis restart,
//!   because PG is authoritative) and deletes stale keys for non-active holds.
//!
//! Every method here is best-effort by contract: callers in `PostgresStore`
//! treat a cache error as a warning, never as a request failure. Raw Redis
//! commands are used throughout so the module is stable across redis-rs minor
//! version bumps (only `Client::open_redis_connection` + `ConnectionManager`
//! come from the crate's typed surface).

use chrono::{DateTime, Utc};
use inventory_core::HoldStatus;
use uuid::Uuid;

use crate::store::HoldRecord;

/// Key prefix for hold mirrors. Scan patterns and reconciliation share it.
const KEY_PREFIX: &str = "hold:";
/// Upper bound on a single TTL (seconds) so a corrupt `expires_at` can never
/// park a key in Redis forever. 24h is far beyond any realistic hold TTL.
const MAX_TTL_SECONDS: i64 = 24 * 60 * 60;

pub struct HoldCache {
    conn: redis::aio::ConnectionManager,
}

impl HoldCache {
    /// Connect and verify with a PING. Returns an error the caller degrades on
    /// (Postgres-only holds) — connection failures are not fatal.
    pub async fn connect(url: &str) -> Result<Self, redis::RedisError> {
        let client = redis::Client::open(url)?;
        let conn = redis::aio::ConnectionManager::new(client).await?;
        // Verify the connection is live before declaring success.
        let _: String = redis::cmd("PING").query_async(&mut conn.clone()).await?;
        Ok(Self { conn })
    }

    fn key(hold_id: Uuid) -> String {
        format!("{KEY_PREFIX}{hold_id}")
    }

    /// Mirror an active hold into Redis with a TTL equal to its remaining life.
    /// No-op (Ok) when the hold is not active or has already expired.
    pub async fn mirror(&self, hold: &HoldRecord) -> Result<(), redis::RedisError> {
        if hold.status != HoldStatus::Active {
            return Ok(());
        }
        let ttl = ttl_seconds(hold.expires_at);
        if ttl <= 0 {
            // Already expired on the wire; let the sweep clean it up rather
            // than writing a key that is dead on arrival.
            return Ok(());
        }
        let payload = serde_json::to_string(hold).map_err(|e| {
            redis::RedisError::from(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })?;
        let key = Self::key(hold.id);
        let _: () = redis::cmd("SET")
            .arg(key)
            .arg(payload)
            .arg("EX")
            .arg(ttl)
            .query_async(&mut self.conn.clone())
            .await?;
        Ok(())
    }

    /// Remove a hold mirror (confirm / release / expire). Idempotent.
    pub async fn clear(&self, hold_id: Uuid) -> Result<(), redis::RedisError> {
        let _: () = redis::cmd("DEL")
            .arg(Self::key(hold_id))
            .query_async(&mut self.conn.clone())
            .await?;
        Ok(())
    }

    /// Whether a live mirror exists for a hold.
    pub async fn exists(&self, hold_id: Uuid) -> Result<bool, redis::RedisError> {
        let n: i64 = redis::cmd("EXISTS")
            .arg(Self::key(hold_id))
            .query_async(&mut self.conn.clone())
            .await?;
        Ok(n > 0)
    }

    /// Remaining TTL (seconds) for a hold mirror, or `None` when the key is
    /// absent. Used by reconciliation to decide whether a re-mirror is needed.
    pub async fn ttl(&self, hold_id: Uuid) -> Result<Option<i64>, redis::RedisError> {
        let n: i64 = redis::cmd("TTL")
            .arg(Self::key(hold_id))
            .query_async(&mut self.conn.clone())
            .await?;
        // Redis TTL returns -2 for a missing key, -1 for a key without TTL.
        Ok(if n >= 0 { Some(n) } else { None })
    }

    /// All hold ids currently mirrored in Redis (SCAN, non-blocking). Used by
    /// the sweeper to delete stale keys whose holds are no longer active.
    pub async fn scan_hold_ids(&self) -> Result<Vec<Uuid>, redis::RedisError> {
        let mut cursor: u64 = 0;
        let mut ids = Vec::new();
        loop {
            let (next, keys): (String, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(format!("{KEY_PREFIX}*"))
                .arg("COUNT")
                .arg(256)
                .query_async(&mut self.conn.clone())
                .await?;
            for key in keys {
                if let Some(id) = key
                    .strip_prefix(KEY_PREFIX)
                    .and_then(|s| Uuid::parse_str(s).ok())
                {
                    ids.push(id);
                }
            }
            cursor = next.parse().unwrap_or(0);
            if cursor == 0 {
                break;
            }
        }
        Ok(ids)
    }
}

/// Seconds remaining until `expires_at` (clamped to `MAX_TTL_SECONDS`).
fn ttl_seconds(expires_at: DateTime<Utc>) -> i64 {
    let now = Utc::now();
    let delta = (expires_at - now).num_seconds();
    delta.clamp(0, MAX_TTL_SECONDS)
}
