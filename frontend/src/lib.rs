//! Frontend library for AI Native Airline Inventory.
//! This is the WASM entry point when building for wasm32-unknown-unknown.

pub mod api;
pub mod components;
pub mod utils;

#[cfg(target_arch = "wasm32")]
pub mod main;

#[cfg(test)]
pub mod test_main;

// Re-export types needed for host tests
pub use api::ApiClient;
pub use components::{join_forecasts, AppShell, LegRow, OdRow, RevenueManagement};
