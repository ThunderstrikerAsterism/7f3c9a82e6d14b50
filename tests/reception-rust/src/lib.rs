// Keep the isolated catalog fixtures. Sender validation uses the production
// rule graph via a test-only dependency, without opening a database.
#[cfg(test)]
extern crate self as bando_data_access;
#[cfg(test)]
#[path = "../../../crates/bando-data-access/src/business_core/rules/catalog_membership.rs"]
pub mod catalog_membership;
#[cfg(test)]
pub use catalog_membership::{registered_product,selectable_product};
// Bind the receipt contract to production attribution and shipping rules.
// A second partial compile of sales_channel_decision would diverge from
// its production dispatch and tariff dependencies.
#[cfg(test)]
pub mod native_rules {
    pub use production_data_access::native_rules::{
        reception_sales_channel_decision, is_current_order, validate_first_confirmation_terms,
        validate_first_confirmation_senders,
    };
}
// Exercise the exact Rust reception boundary used in the Windows Tauri app.
#[cfg(test)]
#[path = "../../../crates/bando-data-access/src/reception.rs"]
mod reception;

#[test]
fn first_confirmation_rejects_a_changed_sender_address() {
    use serde_json::json;
    let client = json!({"id":"client","name":"합성 거래처","address":"세종대로 175 3층","postcode":"03172"});
    let state = json!({"clients":[client.clone()]});
    let draft = json!({"orderType":"AGENCY","clientId":"client","recipients":[],"senderReview":null});
    let mut order = json!({"senderSnapshot":client});
    native_rules::validate_first_confirmation_senders(&state,&order,&draft).unwrap();
    order["senderSnapshot"]["address"] = json!("세종대로 175 4층");
    assert!(native_rules::validate_first_confirmation_senders(&state,&order,&draft).is_err());
}
