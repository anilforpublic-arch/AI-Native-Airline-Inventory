//! Store-level conformance for N3e (attribute inheritance FR-PRT-09 +
//! attribute compatibility FR-PRT-10, DD-03): ONE conformance function run
//! against BOTH backends, proving the merge/provenance/matrix semantics are
//! backend-identical.
//!
//! The postgres variant is gated on `DATABASE_URL` (`run.sh verify` does not
//! export it — export DATABASE_URL to run against Postgres; otherwise the
//! test skips with a note). Unlike inventory-service, product-service's
//! PostgresStore has NO reset() and migration 0006 seeds products with fixed
//! ids, so every identifier here is run-unique (a v4-uuid suffix on product
//! codes, the route id, and the attribute names): repeated runs never collide
//! with each other or with the seeded rows.
//!
//! Flight-scope overrides are intentionally NOT exercised here:
//! `attribute_overrides.flight_id` is a foreign key to `flights(id)`, a table
//! product-service does not own (AppState has no pool access, and there is no
//! flight API on this service). Flight scope is covered by the memory
//! router-level tests in `attribute_api.rs`; the shape validation and merge
//! logic are shared code, and the FK itself is a schema guarantee.

use std::collections::BTreeMap;
use std::sync::Arc;

use product_core::ProductCategory;
use product_service::api::{
    AttributeOverrideCreateRequest, AttributeOverrideListQuery, AttributeOverrideUpdateRequest,
    CompatibilityCheckRequest, CompatibilityCreateRequest, CompatibilityListQuery,
    CompatibilityUpdateRequest, OverrideResolveQuery, OverrideScope, ProductCreateRequest,
};
use product_service::store::{AppState, ProductStore, StoreError};
use serde_json::{json, Value};
use uuid::Uuid;

fn attrs(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

async fn conformance(store: Arc<dyn ProductStore>) {
    let run = Uuid::new_v4();
    // Run-unique identifiers: attribute names, route id and product codes
    // all carry the uuid suffix so repeated postgres runs stay isolated.
    let attr_name = |base: &str| format!("{base}_{run}");
    let route = format!("R-{run}");

    // -- products -----------------------------------------------------------

    let fare = store
        .create_product(
            ProductCreateRequest {
                code: format!("CONF-VALUE-{run}"),
                name: "Conformance Value Fare".to_string(),
                category: ProductCategory::Fare,
                description: None,
                attributes: attrs(&[
                    (attr_name("fare_type").as_str(), json!("value")),
                    ("flag", json!(false)), // boolean false — see typed check below
                ]),
                base_price: 99.0,
                currency: "USD".to_string(),
                capacity_cap: None,
            },
            None,
        )
        .await
        .expect("create value fare");

    let flex_fare = store
        .create_product(
            ProductCreateRequest {
                code: format!("CONF-FLEX-{run}"),
                name: "Conformance Flex Fare".to_string(),
                category: ProductCategory::Fare,
                description: None,
                attributes: attrs(&[(attr_name("fare_type").as_str(), json!("flex"))]),
                base_price: 299.0,
                currency: "USD".to_string(),
                capacity_cap: None,
            },
            None,
        )
        .await
        .expect("create flex fare");

    let flag_fare = store
        .create_product(
            ProductCreateRequest {
                code: format!("CONF-FLAG-{run}"),
                name: "Conformance Flag Fare".to_string(),
                category: ProductCategory::Fare,
                description: None,
                attributes: attrs(&[("flag", json!(false))]),
                base_price: 49.0,
                currency: "USD".to_string(),
                capacity_cap: None,
            },
            None,
        )
        .await
        .expect("create flag fare");

    let bag = store
        .create_product(
            ProductCreateRequest {
                code: format!("CONF-BAG-{run}"),
                name: "Conformance Checked Bag".to_string(),
                category: ProductCategory::Ancillary,
                description: None,
                attributes: BTreeMap::new(),
                base_price: 35.0,
                currency: "USD".to_string(),
                capacity_cap: Some(40),
            },
            None,
        )
        .await
        .expect("create bag");

    let lounge = store
        .create_product(
            ProductCreateRequest {
                code: format!("CONF-LOUNGE-{run}"),
                name: "Conformance Lounge".to_string(),
                category: ProductCategory::Service,
                description: None,
                attributes: BTreeMap::new(),
                base_price: 75.0,
                currency: "USD".to_string(),
                capacity_cap: Some(10),
            },
            None,
        )
        .await
        .expect("create lounge");

    // -- attribute overrides: CRUD + merge + provenance ----------------------

    let net_attr = attr_name("fare_type");
    let net = store
        .create_attribute_override(AttributeOverrideCreateRequest {
            scope_type: OverrideScope::Network,
            route_id: None,
            flight_id: None,
            attribute_name: net_attr.clone(),
            attribute_value: json!("value"),
            precedence: None,
        })
        .await
        .expect("network override");
    assert_eq!(net.version, 1);
    assert!(net.is_active);

    // Duplicate active override for the same scope + attribute -> 409-equivalent.
    let err = store
        .create_attribute_override(AttributeOverrideCreateRequest {
            scope_type: OverrideScope::Network,
            route_id: None,
            flight_id: None,
            attribute_name: net_attr.clone(),
            attribute_value: json!("flex"),
            precedence: None,
        })
        .await
        .expect_err("duplicate network override");
    assert!(
        matches!(err, StoreError::AttributeOverrideExists(_)),
        "expected AttributeOverrideExists, got {err:?}"
    );

    // Route-level override on the same attribute name.
    let route_row = store
        .create_attribute_override(AttributeOverrideCreateRequest {
            scope_type: OverrideScope::Route,
            route_id: Some(route.clone()),
            flight_id: None,
            attribute_name: net_attr.clone(),
            attribute_value: json!("flex"),
            precedence: None,
        })
        .await
        .expect("route override");

    // List filters (membership, not length: other runs' rows may coexist in
    // the shared postgres database — the run-unique identifiers are what make
    // these assertions deterministic).
    let rows = store
        .list_attribute_overrides(AttributeOverrideListQuery {
            scope_type: Some(OverrideScope::Network),
            route_id: None,
            flight_id: None,
        })
        .await
        .expect("list network");
    assert!(rows.iter().any(|r| r.id == net.id));
    let rows = store
        .list_attribute_overrides(AttributeOverrideListQuery {
            scope_type: None,
            route_id: Some(route.clone()),
            flight_id: None,
        })
        .await
        .expect("list by route");
    assert!(rows.iter().any(|r| r.id == route_row.id));
    assert!(rows
        .iter()
        .all(|r| r.route_id.as_deref() == Some(route.as_str())));

    // Resolve with route context: route beats network, provenance names the
    // winning scope (FR-PRT-13 inheritance display).
    let resolved = store
        .resolve_attribute_overrides(OverrideResolveQuery {
            flight_id: Some(Uuid::new_v4()), // no flight-scope rows exist for it
            route_id: Some(route.clone()),
        })
        .await
        .expect("resolve with route");
    assert_eq!(resolved.attributes[&net_attr], json!("flex"));
    let provenance = resolved
        .provenance
        .iter()
        .find(|p| p.attribute_name == net_attr)
        .expect("provenance for merged attribute");
    assert!(matches!(provenance.scope_type, OverrideScope::Route));

    // Resolve WITHOUT the route reference: the route row must not participate
    // (explicit-reference contract — no implicit flight→route derivation).
    let resolved = store
        .resolve_attribute_overrides(OverrideResolveQuery {
            flight_id: Some(Uuid::new_v4()),
            route_id: None,
        })
        .await
        .expect("resolve without route");
    assert_eq!(resolved.attributes[&net_attr], json!("value"));

    // No scope reference at all -> validation error.
    let err = store
        .resolve_attribute_overrides(OverrideResolveQuery {
            flight_id: None,
            route_id: None,
        })
        .await
        .expect_err("resolve without refs");
    assert!(matches!(err, StoreError::Validation(_)), "got {err:?}");

    // Optimistic-lock update.
    let updated = store
        .update_attribute_override(
            net.id,
            AttributeOverrideUpdateRequest {
                attribute_value: Some(json!("premium")),
                precedence: None,
                is_active: None,
                version: 1,
            },
        )
        .await
        .expect("update override");
    assert_eq!(updated.version, 2);
    let err = store
        .update_attribute_override(
            net.id,
            AttributeOverrideUpdateRequest {
                attribute_value: Some(json!("stale")),
                precedence: None,
                is_active: None,
                version: 1,
            },
        )
        .await
        .expect_err("stale version");
    assert!(
        matches!(err, StoreError::VersionConflict { .. }),
        "got {err:?}"
    );

    // Delete + not-found, then resolve reflects the deletion.
    store
        .delete_attribute_override(route_row.id)
        .await
        .expect("delete route override");
    let err = store
        .delete_attribute_override(route_row.id)
        .await
        .expect_err("delete twice");
    assert!(
        matches!(err, StoreError::AttributeOverrideNotFound(_)),
        "got {err:?}"
    );
    let resolved = store
        .resolve_attribute_overrides(OverrideResolveQuery {
            flight_id: None,
            route_id: Some(route.clone()),
        })
        .await
        .expect("resolve after delete");
    assert_eq!(resolved.attributes[&net_attr], json!("premium"));

    // Shared shape validation: network scope must not carry references.
    let err = store
        .create_attribute_override(AttributeOverrideCreateRequest {
            scope_type: OverrideScope::Network,
            route_id: Some("DXB-BKK".to_string()),
            flight_id: None,
            attribute_name: attr_name("bad_shape"),
            attribute_value: json!(1),
            precedence: None,
        })
        .await
        .expect_err("network with route_id");
    assert!(matches!(err, StoreError::Validation(_)), "got {err:?}");

    // -- attribute compatibility: the matrix ---------------------------------

    let rule = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: fare.product.id,
            attribute_name: net_attr.clone(),
            attribute_value: json!("value"),
            allowed_categories: Some(vec!["ancillary".to_string()]),
            allowed_product_codes: Some(vec![bag.product.code.clone()]),
        })
        .await
        .expect("compatibility rule");
    assert_eq!(rule.version, 1);
    assert!(rule.is_active);

    // Duplicate active rule for the same product × attribute × value.
    let err = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: fare.product.id,
            attribute_name: net_attr.clone(),
            attribute_value: json!("value"),
            allowed_categories: None,
            allowed_product_codes: None,
        })
        .await
        .expect_err("duplicate rule");
    assert!(
        matches!(err, StoreError::CompatibilityRuleExists(_)),
        "got {err:?}"
    );

    // Ancillary candidate: allowed by category AND code.
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: fare.product.id,
            candidate_product_id: bag.product.id,
        })
        .await
        .expect("check bag");
    assert!(verdict.allowed);
    assert_eq!(verdict.matching_rules.len(), 1);

    // Service candidate: excluded by the rule -> denied with a reason.
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: fare.product.id,
            candidate_product_id: lounge.product.id,
        })
        .await
        .expect("check lounge");
    assert!(!verdict.allowed);
    assert!(verdict.reason.is_some());
    assert_eq!(verdict.matching_rules.len(), 1);

    // Open world: a fare with no matching rule is unconstrained.
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: flex_fare.product.id,
            candidate_product_id: lounge.product.id,
        })
        .await
        .expect("check flex fare");
    assert!(verdict.allowed);
    assert!(verdict.matching_rules.is_empty());

    // Typed comparison (Q26=A regression): a rule keyed on the STRING "false"
    // never fires against a boolean false attribute. Isolated on flag_fare
    // (its only attribute is flag=false) so the verdict is decided by this
    // rule alone.
    let str_rule = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: flag_fare.product.id,
            attribute_name: "flag".to_string(),
            attribute_value: json!("false"), // string, deliberately
            allowed_categories: Some(vec![]),
            allowed_product_codes: None,
        })
        .await
        .expect("string-keyed rule");
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: flag_fare.product.id,
            candidate_product_id: bag.product.id,
        })
        .await
        .expect("check string rule");
    assert!(
        verdict.allowed && verdict.matching_rules.is_empty(),
        "string \"false\" must not match boolean false: {verdict:?}"
    );

    // The native boolean rule DOES match and (with empty allow-lists) denies.
    let bool_rule = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: flag_fare.product.id,
            attribute_name: "flag".to_string(),
            attribute_value: json!(false),
            allowed_categories: Some(vec![]),
            allowed_product_codes: None,
        })
        .await
        .expect("bool-keyed rule");
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: flag_fare.product.id,
            candidate_product_id: bag.product.id,
        })
        .await
        .expect("check bool rule");
    assert!(!verdict.allowed);
    assert!(verdict.reason.is_some());
    assert_eq!(verdict.matching_rules.len(), 1);
    assert_eq!(verdict.matching_rules[0].id, bool_rule.id);

    // Update: partial (codes preserved), optimistic lock.
    let updated = store
        .update_attribute_compatibility(
            rule.id,
            CompatibilityUpdateRequest {
                allowed_categories: Some(vec!["ancillary".to_string(), "service".to_string()]),
                allowed_product_codes: None, // preserved
                is_active: None,
                version: 1,
            },
        )
        .await
        .expect("update rule");
    assert_eq!(updated.version, 2);
    assert!(updated.allowed_product_codes.contains(&bag.product.code));
    let err = store
        .update_attribute_compatibility(
            rule.id,
            CompatibilityUpdateRequest {
                allowed_categories: None,
                allowed_product_codes: None,
                is_active: None,
                version: 1,
            },
        )
        .await
        .expect_err("stale rule version");
    assert!(
        matches!(err, StoreError::VersionConflict { .. }),
        "got {err:?}"
    );

    // Widening to services lifts the lounge denial.
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: fare.product.id,
            candidate_product_id: lounge.product.id,
        })
        .await
        .expect("check lounge after widen");
    assert!(verdict.allowed);

    // Unknown category in the allow-list -> validation error.
    let err = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: flag_fare.product.id,
            attribute_name: "whatever".to_string(),
            attribute_value: json!("x"),
            allowed_categories: Some(vec!["hotel".to_string()]),
            allowed_product_codes: None,
        })
        .await
        .expect_err("unknown category");
    assert!(matches!(err, StoreError::Validation(_)), "got {err:?}");

    // Unknown product references -> not-found.
    let err = store
        .create_attribute_compatibility(CompatibilityCreateRequest {
            product_id: Uuid::new_v4(),
            attribute_name: "fare_type".to_string(),
            attribute_value: json!("value"),
            allowed_categories: None,
            allowed_product_codes: None,
        })
        .await
        .expect_err("unknown product");
    assert!(matches!(err, StoreError::ProductNotFound(_)), "got {err:?}");
    let err = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: fare.product.id,
            candidate_product_id: Uuid::new_v4(),
        })
        .await
        .expect_err("unknown candidate");
    assert!(matches!(err, StoreError::ProductNotFound(_)), "got {err:?}");

    // List filters.
    let rows = store
        .list_attribute_compatibility(CompatibilityListQuery {
            product_id: Some(fare.product.id),
            attribute_name: None,
        })
        .await
        .expect("list by product");
    assert!(rows.iter().any(|r| r.id == rule.id));
    let rows = store
        .list_attribute_compatibility(CompatibilityListQuery {
            product_id: None,
            attribute_name: Some(net_attr.clone()),
        })
        .await
        .expect("list by attribute");
    assert!(rows.iter().any(|r| r.id == rule.id));

    // Deleting the last rule lifts the constraint (open world again).
    store
        .delete_attribute_compatibility(rule.id)
        .await
        .expect("delete rule");
    let verdict = store
        .check_compatibility(CompatibilityCheckRequest {
            product_id: fare.product.id,
            candidate_product_id: lounge.product.id,
        })
        .await
        .expect("check after delete");
    assert!(verdict.allowed);
    assert!(verdict.matching_rules.is_empty());

    // -- best-effort cleanup (rows are run-unique; this only keeps the shared
    // postgres database tidy between runs). Order matters: rules and overrides
    // reference products, products are deleted last.
    let _ = store.delete_attribute_compatibility(str_rule.id).await;
    let _ = store.delete_attribute_compatibility(bool_rule.id).await;
    let _ = store.delete_attribute_override(net.id).await;
    for product in [&fare, &flex_fare, &flag_fare, &bag, &lounge] {
        let _ = store.delete_product(product.product.id).await;
    }
}

#[tokio::test]
async fn memory_conformance() {
    conformance(AppState::memory().store).await;
}

#[tokio::test]
async fn postgres_conformance() {
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let state = AppState::postgres(&url)
                .await
                .expect("connect to postgres (DATABASE_URL)");
            conformance(state.store).await;
        }
        Err(_) => {
            eprintln!(
                "skipping postgres_conformance: DATABASE_URL not set \
                 (export DATABASE_URL=postgres://... to run the postgres conformance)"
            );
        }
    }
}
