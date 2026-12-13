//! Frontend components for the Revenue Management dashboard.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, NaiveDate, Utc};
use leptos::either::Either;
use leptos::prelude::*;
use leptos_router::*;
use uuid::Uuid;

use crate::api::{
    ApiClient, ApiError, AvailabilityResponse, FlightView, ForecastView, LegAvailability,
    OdForecastView, RecordView,
};
use crate::utils::{format_delta, format_percent, ActualLoad};

#[component]
pub fn AppShell() -> impl IntoView {
    view! {
        <div class="min-h-screen bg-gray-50">
            <header class="bg-white shadow-sm border-b border-gray-200">
                <div class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
                    <div class="flex justify-between items-center h-16">
                        <h1 class="text-xl font-semibold text-gray-900">Revenue Management</h1>
                        <div class="text-sm text-gray-500">
                            <span class="inline-flex items-center px-2.5 py-0.5 rounded-full bg-yellow-100 text-yellow-800">
                                "Access control not enforced yet"
                            </span>
                        </div>
                    </div>
                </div>
            </header>
            <main class="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 py-8">
                <RevenueManagement/>
            </main>
        </div>
    }
}

#[component]
pub fn RevenueManagement() -> impl IntoView {
    let api = use_context::<ApiClient>().expect("ApiClient context");

    // State for data loading
    let (flights, set_flights) = create_signal(Vec::<FlightView>::new());
    let (forecasts, set_forecasts) = create_signal(Vec::<ForecastView>::new());
    let (od_forecasts, set_od_forecasts) = create_signal(Vec::<OdForecastView>::new());
    let (availability, set_availability) = create_signal(None::<AvailabilityResponse>);
    let (view_mode, set_view_mode) = create_signal(ViewMode::Leg);
    let (loading, set_loading) = create_signal(true);
    let (error, set_error) = create_signal(None::<String>);
    let (refresh_trigger, set_refresh_trigger) = create_signal(0);

    // Load data - use a local function to avoid capturing api in the async block
    let load_data = create_action(move |_: &()| {
        // Clone api inside the closure to ensure it's moved, not captured
        let api = api.clone();
        async move {
            set_loading.set(true);
            set_error.set(None);

            // Load flights, forecasts, and O&D forecasts in parallel
            let flights_result = api.get_all_flights().await;
            let forecasts_result = api.get_all_forecasts().await;
            let od_forecasts_result = api.get_all_od_forecasts().await;

            match (flights_result, forecasts_result, od_forecasts_result) {
                (Ok(f), Ok(fc), Ok(od)) => {
                    set_flights.set(f);
                    set_forecasts.set(fc);
                    set_od_forecasts.set(od);
                }
                (Err(e), _, _) => {
                    set_error.set(Some(e.to_string()));
                    set_loading.set(false);
                    return;
                }
                (_, Err(e), _) => {
                    set_error.set(Some(e.to_string()));
                    set_loading.set(false);
                    return;
                }
                (_, _, Err(e)) => {
                    set_error.set(Some(e.to_string()));
                    set_loading.set(false);
                    return;
                }
            }

            // Load availability for all flights
            let flight_ids: Vec<Uuid> = flights.get().iter().map(|f| f.id).collect();
            if !flight_ids.is_empty() {
                match api.get_availability(flight_ids).await {
                    Ok(avail) => set_availability.set(Some(avail)),
                    Err(e) => set_error.set(Some(format!("Availability load failed: {}", e))),
                }
            }

            set_loading.set(false);
        }
    });

    // Effect to trigger initial load and refresh
    create_effect(move |_| {
        refresh_trigger.get();
        load_data.dispatch(());
    });

    let retry = move |_| {
        set_refresh_trigger.update(|n| *n += 1);
    };

    let refresh = move |_| {
        set_refresh_trigger.update(|n| *n += 1);
    };

    // Derive joined data for leg view
    let leg_rows = create_memo(move |_| {
        let flights = flights.get();
        let forecasts = forecasts.get();
        let availability = availability.get();

        join_forecasts(&flights, &forecasts, availability.as_ref())
    });

    // Derive O&D rows
    let od_rows = create_memo(move |_| {
        let od_forecasts = od_forecasts.get();
        od_forecasts
            .into_iter()
            .map(|f| OdRow {
                origin: f.origin,
                destination: f.destination,
                departure_date: f.departure_date,
                cabin: f.cabin,
                predicted_pax: f.predicted_pax,
                confidence_lower: f.confidence_lower,
                confidence_upper: f.confidence_upper,
                model_version: f.model_version,
            })
            .collect::<Vec<_>>()
    });

    view! {
        <div class="space-y-6">
            // View mode toggle
            <div class="flex items-center gap-4">
                <div class="inline-flex rounded-md bg-gray-100 p-1" role="group" aria-label="View mode">
                    <button
                        type="button"
                        class=move || format!(
                            "px-4 py-2 text-sm font-medium rounded-md transition-colors {}",
                            if view_mode.get() == ViewMode::Leg {
                                "bg-white text-gray-900 shadow-sm"
                            } else {
                                "text-gray-500 hover:text-gray-700"
                            }
                        )
                        on:click=move |_| set_view_mode.set(ViewMode::Leg)
                        aria-pressed=move || view_mode.get() == ViewMode::Leg
                    >
                        "Leg"
                    </button>
                    <button
                        type="button"
                        class=move || format!(
                            "px-4 py-2 text-sm font-medium rounded-md transition-colors {}",
                            if view_mode.get() == ViewMode::Od {
                                "bg-white text-gray-900 shadow-sm"
                            } else {
                                "text-gray-500 hover:text-gray-700"
                            }
                        )
                        on:click=move |_| set_view_mode.set(ViewMode::Od)
                        aria-pressed=move || view_mode.get() == ViewMode::Od
                    >
                        "O&D"
                    </button>
                </div>
                <div class="ml-auto flex items-center gap-2">
                    <button
                        type="button"
                        class="px-4 py-2 text-sm font-medium text-white bg-blue-600 rounded-md hover:bg-blue-700 transition-colors"
                        on:click=refresh
                        disabled=loading.get()
                    >
                        "Refresh"
                    </button>
                </div>
            </div>

            // Error state
            {move || error.get().map(|err| view! {
                <div class="bg-red-50 border border-red-200 rounded-lg p-4" role="alert">
                    <div class="flex items-center gap-3">
                        <svg class="w-5 h-5 text-red-500" fill="currentColor" viewBox="0 0 20 20">
                            <path fill-rule="evenodd" d="M10 18a8 8 0 100-16 8 8 0 000 16zM8.707 7.293a1 1 0 00-1.414 1.414L8.586 10l-1.293 1.293a1 1 0 101.414 1.414L10 11.414l1.293 1.293a1 1 0 001.414-1.414L11.414 10l1.293-1.293a1 1 0 00-1.414-1.414L10 8.586 8.707 7.293z" clip-rule="evenodd"/>
                        </svg>
                        <div class="flex-1">
                            <p class="text-sm text-red-800">{err}</p>
                        </div>
                        <button
                            type="button"
                            class="px-3 py-1 text-sm font-medium text-red-800 bg-red-100 rounded-md hover:bg-red-200 transition-colors"
                            on:click=retry
                        >
                            "Retry"
                        </button>
                    </div>
                </div>
            })}

            // Loading state
            {move || loading.get().then(|| view! {
                <div class="bg-white rounded-lg border border-gray-200 p-8 text-center" role="status" aria-live="polite">
                    <div class="inline-flex items-center gap-2 text-gray-600">
                        <svg class="animate-spin h-6 w-6 text-blue-600" fill="none" viewBox="0 0 24 24">
                            <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"/>
                            <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"/>
                        </svg>
                        <span class="text-sm">"Loading revenue management data..."</span>
                    </div>
                </div>
            })}

            // Content
            {move || (!loading.get() && error.get().is_none()).then(|| {
                match view_mode.get() {
                    ViewMode::Leg => Either::Left(view! {
                        <LegTable rows=leg_rows.get()/>
                    }),
                    ViewMode::Od => Either::Right(view! {
                        <OdTable rows=od_rows.get()/>
                    }),
                }
            })}

            // Empty state
            {move || (!loading.get() && error.get().is_none() && {
                match view_mode.get() {
                    ViewMode::Leg => leg_rows.get().is_empty(),
                    ViewMode::Od => od_rows.get().is_empty(),
                }
            }).then(|| {
                match view_mode.get() {
                    ViewMode::Leg => Either::Left(view! {
                        <div class="bg-white rounded-lg border border-gray-200 p-12 text-center">
                            <svg class="mx-auto h-12 w-12 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M13.828 10.172a4 4 0 00-5.656 0l-4 4a4 4 0 105.656 5.656l1.102-1.101m-.758-4.899a4 4 0 005.656 0l4-4a4 4 0 00-5.656-5.656l-1.1 1.1"/>
                            </svg>
                            <h3 class="mt-2 text-sm font-medium text-gray-900">"No flights"</h3>
                            <p class="mt-1 text-sm text-gray-500">"No flights found matching the current criteria."</p>
                        </div>
                    }),
                    ViewMode::Od => Either::Right(view! {
                        <div class="bg-white rounded-lg border border-gray-200 p-12 text-center">
                            <svg class="mx-auto h-12 w-12 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z"/>
                            </svg>
                            <h3 class="mt-2 text-sm font-medium text-gray-900">"No O&D forecasts"</h3>
                            <p class="mt-1 text-sm text-gray-500">"No origin-destination forecasts found."</p>
                        </div>
                    }),
                }
            })}
        </div>
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ViewMode {
    Leg,
    Od,
}

#[derive(Clone, PartialEq)]
pub struct LegRow {
    pub flight_number: String,
    pub route: String,
    pub departure_date: NaiveDate,
    pub cabin: String,
    pub capacity: u32,
    pub predicted_bookings: Option<u32>,
    pub predicted_load_factor: Option<f64>,
    pub confidence_lower: Option<f64>,
    pub confidence_upper: Option<f64>,
    pub actual_load_factor: Option<f64>,
    pub delta_pp: Option<f64>,
    pub model_version: Option<String>,
}

#[derive(Clone, PartialEq)]
pub struct OdRow {
    pub origin: String,
    pub destination: String,
    pub departure_date: NaiveDate,
    pub cabin: String,
    pub predicted_pax: u32,
    pub confidence_lower: f64,
    pub confidence_upper: f64,
    pub model_version: String,
}

#[component]
fn LegTable(rows: Vec<LegRow>) -> impl IntoView {
    view! {
        <div class="bg-white rounded-lg border border-gray-200 overflow-hidden">
            <div class="overflow-x-auto">
                <table class="min-w-full divide-y divide-gray-200" role="table">
                    <thead class="bg-gray-50">
                        <tr>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Flight</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Route</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Date</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Cabin</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Capacity</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Predicted Bookings</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Predicted Load</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Actual Load</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Delta (pp)</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Model</th>
                        </tr>
                    </thead>
                    <tbody class="bg-white divide-y divide-gray-200">
                        {rows.into_iter().map(|row| view! {
                            <tr class="hover:bg-gray-50">
                                <td class="px-4 py-3 text-sm font-medium text-gray-900">{row.flight_number}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">{row.route}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">{row.departure_date.format("%Y-%m-%d").to_string()}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">{row.cabin}</td>
                                <td class="px-4 py-3 text-right text-sm text-gray-600">{row.capacity.to_string()}</td>
                                <td class="px-4 py-3 text-right text-sm text-gray-600">
                                    {row.predicted_bookings.map(|b| b.to_string()).unwrap_or_else(|| "No forecast".to_string())}
                                </td>
                                <td class="px-4 py-3 text-right text-sm text-gray-600">
                                    {row.predicted_load_factor.map(|p| format_percent(p)).unwrap_or_else(|| "No forecast".to_string())}
                                </td>
                                <td class="px-4 py-3 text-right text-sm text-gray-600">
                                    {row.actual_load_factor.map(|p| format_percent(p)).unwrap_or_else(|| "—".to_string())}
                                </td>
                                <td class=move || format!("px-4 py-3 text-right text-sm font-medium {}", row.delta_pp.map(|d| if d < 0.0 { "text-red-600" } else { "text-green-600" }).unwrap_or("text-gray-600"))>
                                    {row.delta_pp.map(|d| format_delta(d)).unwrap_or_else(|| "—".to_string())}
                                </td>
                                <td class="px-4 py-3 text-sm text-gray-500">{row.model_version.unwrap_or_else(|| "—".to_string())}</td>
                            </tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
        </div>
    }
}

#[component]
fn OdTable(rows: Vec<OdRow>) -> impl IntoView {
    view! {
        <div class="bg-white rounded-lg border border-gray-200 overflow-hidden">
            <div class="overflow-x-auto">
                <table class="min-w-full divide-y divide-gray-200" role="table">
                    <thead class="bg-gray-50">
                        <tr>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Origin -> Destination</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Departure Date</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Cabin</th>
                            <th class="px-4 py-3 text-right text-xs font-medium text-gray-500 uppercase tracking-wider">Predicted Pax</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Confidence</th>
                            <th class="px-4 py-3 text-left text-xs font-medium text-gray-500 uppercase tracking-wider">Model</th>
                        </tr>
                    </thead>
                    <tbody class="bg-white divide-y divide-gray-200">
                        {rows.into_iter().map(|row| view! {
                            <tr class="hover:bg-gray-50">
                                <td class="px-4 py-3 text-sm font-medium text-gray-900">{format!("{} -> {}", row.origin, row.destination)}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">{row.departure_date.format("%Y-%m-%d").to_string()}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">{row.cabin}</td>
                                <td class="px-4 py-3 text-right text-sm text-gray-600">{row.predicted_pax.to_string()}</td>
                                <td class="px-4 py-3 text-sm text-gray-600">
                                    {format!("{:.1}% – {:.1}%", row.confidence_lower * 100.0, row.confidence_upper * 100.0)}
                                </td>
                                <td class="px-4 py-3 text-sm text-gray-500">{row.model_version}</td>
                            </tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
        </div>
    }
}

pub fn join_forecasts(
    flights: &[FlightView],
    forecasts: &[ForecastView],
    availability: Option<&AvailabilityResponse>,
) -> Vec<LegRow> {
    // Build availability lookup: flight_id -> cabin -> (confirmed + hold)
    let mut availability_map: HashMap<Uuid, HashMap<String, u32>> = HashMap::new();
    if let Some(avail) = availability {
        for leg in &avail.legs {
            let mut cabin_map = HashMap::new();
            for record in &leg.records {
                *cabin_map.entry(record.cabin.clone()).or_insert(0) +=
                    record.confirmed_seats + record.hold_seats;
            }
            availability_map.insert(leg.flight_id, cabin_map);
        }
    }

    // Group forecasts by (flight_id, cabin) for efficient lookup
    let mut forecasts_by_key: HashMap<(Uuid, String), Vec<&ForecastView>> = HashMap::new();
    for forecast in forecasts {
        let key = (forecast.flight_id, forecast.cabin.clone());
        forecasts_by_key.entry(key).or_default().push(forecast);
    }

    let mut rows = Vec::new();
    for flight in flights {
        for (cabin, capacity) in &flight.total_seats {
            if *capacity == 0 {
                continue;
            }

            // Find best forecast for this flight/cabin
            // Prefer exact date match (forecast_date == flight.departure_date), otherwise most recent
            let forecast = forecasts_by_key
                .get(&(flight.id, cabin.clone()))
                .and_then(|fs| {
                    // First try to find exact match
                    fs.iter()
                        .find(|f| f.forecast_date == flight.departure_date)
                        .copied()
                        .or_else(|| {
                            // Otherwise take most recent
                            fs.iter().max_by_key(|f| f.forecast_date).copied()
                        })
                });

            let predicted_bookings = forecast.map(|f| f.predicted_bookings);
            let predicted_load_factor = forecast.map(|f| f.predicted_load_factor);
            let confidence_lower = forecast.map(|f| f.confidence_lower);
            let confidence_upper = forecast.map(|f| f.confidence_upper);
            let model_version = forecast.map(|f| f.model_version.clone());

            // Calculate actual load
            let actual_load = availability_map
                .get(&flight.id)
                .and_then(|m| m.get(cabin))
                .map(|&taken| ActualLoad::new(taken, *capacity))
                .unwrap_or(ActualLoad::none());

            let actual_load_factor = actual_load.load_factor;
            let delta_pp = predicted_load_factor
                .zip(actual_load_factor)
                .map(|(pred, actual)| actual - pred);

            rows.push(LegRow {
                flight_number: flight.flight_number.clone(),
                route: format!("{} → {}", flight.departure_airport, flight.arrival_airport),
                departure_date: flight.departure_date,
                cabin: cabin.clone(),
                capacity: *capacity,
                predicted_bookings,
                predicted_load_factor,
                confidence_lower,
                confidence_upper,
                actual_load_factor,
                delta_pp,
                model_version,
            });
        }
    }

    // Sort by flight number, departure date, cabin
    rows.sort_by(|a, b| {
        a.flight_number
            .cmp(&b.flight_number)
            .then_with(|| a.departure_date.cmp(&b.departure_date))
            .then_with(|| a.cabin.cmp(&b.cabin))
    });

    rows
}
