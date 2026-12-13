//! Frontend entry point for the Leptos WASM SPA.
#![cfg_attr(target_arch = "wasm32", no_main)]

use leptos::prelude::*;
use leptos_meta::*;
use leptos_router::*;
use wasm_bindgen::prelude::*;

use crate::api::ApiClient;
use crate::components::{AppShell, RevenueManagement};

#[cfg(target_arch = "wasm32")]
use console_error_panic_hook;
#[cfg(target_arch = "wasm32")]
use tracing_wasm;

#[component]
fn App() -> impl IntoView {
    provide_meta_context();
    provide_context(ApiClient::new());

    view! {
        <Stylesheet id="leptos" href="/pkg/airline_inventory_frontend.css"/>
        <Title text="AI Native Airline Inventory"/>
        <Meta name="viewport" content="width=device-width, initial-scale=1"/>
        <Router>
            <Routes fallback=|| "Not found.">
                <Route path="/" view=|| view! { <Redirect path="/revenue-management"/> }/>
                <Route path="/revenue-management" view=AppShell/>
            </Routes>
        </Router>
    }
}

#[wasm_bindgen(start)]
pub fn main() {
    #[cfg(target_arch = "wasm32")]
    {
        console_error_panic_hook::set_once();
        tracing_wasm::set_as_global_default();
    }
    mount_to_body(App);
}
