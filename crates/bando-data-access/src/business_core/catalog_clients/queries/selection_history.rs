//! Shared data-access selection reducer; legacy regression entry.
#[cfg(test)]
use bando_data_access::recommendation_evidence::SelectionHistory;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
fn selected_history(state:&Value,raw:&str,client:&str)->HashMap<String,u32>{
    SelectionHistory::new(state,client).for_text(raw).cloned().unwrap_or_default()
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn same_expression_counts_distinct_confirmed_orders_per_product(){
        let item=|pid:&str,vid:&str|json!({"productId":pid,"variantId":vid,
            "selectionEvidence":{"productId":pid,"variantId":vid,"expression":"BD 709 2EA"}});
        let order=|id:&str,client:&str|json!({"id":id,"clientId":client,"confirmedAt":"2026-01-01",
            "confirmationSnapshot":{"recipients":[{"items":[item("p","v1"),item("p","v1"),item("p","v2")]},
                {"items":[item("p","v1"),item("q","v3")]}]}});
        let mut state=json!({"orders":[order("a","c"),order("a","c"),order("b","c"),order("other","d"),order("cancel","c"),order("deleted","c"),order("draft","c")]});
        state["orders"][4]["status"]=json!("CANCELLED");
        state["orders"][5]["deletedAt"]=json!("2026-01-02");
        state["orders"][6]["confirmedAt"]=Value::Null;
        let result=selected_history(&state,"709 3개","c");
        assert_eq!(result.get("p"),Some(&2));
        assert_eq!(result.get("q"),Some(&2));
        assert!(selected_history(&state,"709 3개","").is_empty());
        assert!(selected_history(&state,"709-1 3개","c").is_empty());
    }
}
