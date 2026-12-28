//! Reuse the actual native catalog query source with no UI-owned filtering.
//! This wrapper supplies only the existing parent-module helpers needed by
//! catalog_clients/queries.rs. The query/ordering algorithm is NOT copied.

use serde_json::{Value,json};
fn field<'a>(value:&'a Value,key:&str)->&'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
fn items<'a>(value:&'a Value,key:&str)->&'a [Value] {
    value.get(key).and_then(Value::as_array)
        .map(Vec::as_slice).unwrap_or(&[])
}
fn product_url_ok(value:&str)->bool {
    let Ok(url)=reqwest::Url::parse(value) else{return false};
    url.scheme()=="https" &&
        ["bandostand.com","www.bandostand.com",
         "bandomall.co.kr","www.bandomall.co.kr"]
            .contains(&url.host_str().unwrap_or("")) &&
        url.path().starts_with("/product/")
}
use bando_data_access::native_client_search as client_search;
#[path = "../../crates/bando-data-access/src/business_core/catalog_clients/queries.rs"]
mod native_queries;
pub(crate) use native_queries::{registered_product,UNASSIGNED_BRAND_FILTER};
#[path = "../../crates/bando-data-access/src/business_core/catalog_clients/model_groups.rs"]
mod native_model_groups;
#[path = "../../crates/bando-data-access/src/business_core/catalog_clients/aliases.rs"]
mod native_aliases;

/// Render the exact Rust alias diagnostics from the original React query.
/// No second duplicate, color-suffix or model-conflict heuristic in egui.
pub fn alias_problems(catalog:&Value)->Result<Value,String>{
    native_aliases::execute("alias_problems",&json!({"state":catalog}))
}


/// The exact Rust catalog_clients validator is also the pre-backup gate.
/// Return only product IDs the existing model-family Rust validator accepts.
/// The egui candidate list must not duplicate active/demo/sale-unit rules.
pub fn eligible_model_group_products(catalog:&Value)->Result<Value,String>{
    native_model_groups::execute("eligible_model_group_product_ids",
        &json!({"state":catalog}))
}

pub fn validate_model_groups(catalog:&Value,groups:&Value)->Result<(),String>{
    let payload=json!({
        "state":{
            "products":catalog.get("products").ok_or("상품 목록을 확인할 수 없습니다.")?,
            "settings":{"colorGuidanceGroups":groups}
        }
    });
    native_model_groups::execute("validate_model_groups",&payload)?;
    Ok(())
}

/// Reuse the client-search module already loaded by native catalog queries.
/// The gateway must not compile another independent copy of the same rule.
pub fn client_candidates(payload:&Value)->Result<Value,String>{
    client_search::execute(payload)
}

pub fn search_products(payload:&Value)->Result<Value,String>{
    native_queries::execute("search_products_with_urls",payload)
}

// Use the actual shared query and its typed evidence boundary for both
// normal gateway requests and the existing release benchmark.
pub use bando_data_access::native_catalog_recommendations::{
    review_product_recommendations,review_prepared_recommendations,
};

pub fn management_products(payload:&Value)->Result<Value,String>{
    native_queries::execute("management_products",payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sqlite_recommendation_projection_preserves_full_snapshot_results(){
        use rusqlite::{Connection,params};
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);").unwrap();
        for (position,id,name) in [(0,"a","GT150H / 기타 스탠드 A"),(1,"b","GT150H / 기타 스탠드 B")]{
            conn.execute("INSERT INTO core_products VALUES (?1,?2,?3)",
                params![id,position,json!({"id":id,"name":name,"saleStatus":"판매중"}).to_string()]).unwrap();
            conn.execute("INSERT INTO core_product_prices VALUES (?1,?2)",
                params![id,json!({"id":format!("v-{id}"),"color":"Black"}).to_string()]).unwrap();
        }
        let mut root=json!({"revision":7,"settings":{},"workflow":{"shipments":[],"groups":[{"id":"deleted","deletedAt":"2026-01-01"}]}});
        for (position,id,client,product,step,group,status,confirmed) in [
            (0,"a1","c","a",1,"live","",true),
            (1,"b1","c","b",1,"live","",true),
            (2,"b2","c","b",0,"live","",true),
            (3,"a2","c","a",1,"deleted","",true),
            (4,"a3","c","a",1,"live","CANCELLED",true),
            (5,"a4","c","a",1,"live","",false),
            (6,"a5","other","a",1,"live","",true),
        ]{
            let snapshot=json!({"recipients":[{"items":[{"productId":product,
                "variantId":format!("v-{product}"),"selectionEvidence":{
                    "productId":product,"variantId":format!("v-{product}"),
                    "expression":"특수 주문 2EA"}}]}]});
            let order=json!({"id":id,"clientId":client,"status":status,
                "confirmedAt":if confirmed{"2026-01-01"}else{""},
                "raw":"large unrelated order payload","confirmationSnapshot":snapshot});
            conn.execute("INSERT INTO core_orders VALUES (?1,?2,?3)",params![id,position,order.to_string()]).unwrap();
            for recipient_no in 0..2{
                let rid=format!("{id}-r{recipient_no}");
                let recipient=json!({"id":rid,"address":"unrelated address","phone":"unrelated contact"});
                conn.execute("INSERT INTO core_recipients VALUES (?1,?2,?3,?4)",
                    params![rid,id,recipient_no,recipient.to_string()]).unwrap();
                for item_no in 0..2{
                    let iid=format!("{rid}-i{item_no}");
                    conn.execute("INSERT INTO core_items VALUES (?1,?2,?3,?4)",
                        params![iid,rid,item_no,json!({"id":iid,"productId":product,"quantity":1000}).to_string()]).unwrap();
                }
                root["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                    "orderId":id,"recipientId":rid,"groupId":group,"step":step,"transferred":id=="b2"}));
            }
        }
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        conn.execute_batch("PRAGMA query_only=ON; BEGIN DEFERRED;").unwrap();
        let full=bando_data_access::read_v2_snapshot(&conn).unwrap();
        for client in ["c","other",""]{
            let compact=bando_data_access::read_v2_recommendation_snapshot(&conn,client).unwrap();
            assert!(compact.catalog.get("workflow").is_none());
            assert!(compact.catalog.get("orders").is_none());
            assert_eq!(compact.catalog["products"],full["products"]);
            assert_eq!(compact.evidence,bando_data_access::recommendation_evidence::RecommendationEvidence::from_state(&full,client));
            let mut payload=json!({"clientId":client,"requests":[
                    {"kind":"MODEL","text":"GT150H 기타 스탠드 1EA"},
                    {"kind":"MODEL","text":"특수 주문 3개"},
                    {"kind":"MODEL","text":"GT150H 기타 스탠드 1EA","refreshRecognition":true}
                ]});
            let actual=review_prepared_recommendations(compact,&payload).unwrap();
            payload["state"]=full.clone();
            let expected=review_product_recommendations(&payload).unwrap();
            assert!(!expected[0].as_array().unwrap().is_empty());
            assert_eq!(actual,expected);
        }
        conn.execute_batch("COMMIT").unwrap();
        conn.execute_batch("PRAGMA query_only=OFF;").unwrap();
        // Non-string identifiers must never be converted into valid products.
        conn.execute("INSERT INTO core_items VALUES ('bad','a1-r0',3,?1)",
            [json!({"id":"bad","productId":{"id":"b"}}).to_string()]).unwrap();
        let full=bando_data_access::read_v2_snapshot(&conn).unwrap();
        let compact=bando_data_access::read_v2_recommendation_snapshot(&conn,"c").unwrap();
        assert_eq!(compact.evidence,bando_data_access::recommendation_evidence::RecommendationEvidence::from_state(&full,"c"));
        let mut payload=json!({"clientId":"c","requests":[{"kind":"MODEL","text":"GT150H 기타 스탠드 1EA"}]});
        let actual=review_prepared_recommendations(compact,&payload).unwrap();
        payload["state"]=full;
        assert_eq!(actual,review_product_recommendations(&payload).unwrap());
        // Missing owner and mismatched recipient identity remain read errors.
        conn.execute("INSERT INTO core_items VALUES ('orphan','missing',0,?1)",
            [json!({"id":"orphan","productId":"a"}).to_string()]).unwrap();
        assert!(bando_data_access::read_v2_recommendation_snapshot(&conn,"c").is_err());
        conn.execute("DELETE FROM core_items WHERE id='orphan'",[]).unwrap();
        conn.execute("UPDATE core_recipients SET payload=?1 WHERE id='a1-r0'",
            [json!({"id":"mismatched"}).to_string()]).unwrap();
        assert!(bando_data_access::read_v2_recommendation_snapshot(&conn,"c").is_err());
    }

    #[test]
    fn native_catalog_search_respects_alias_and_demo() {
        let state=json!({
            "products":[
                {"id":"one","name":"BD 709","active":true,"catalog":"BANDOSTAND",
                 "variants":[{"id":"v1","source":"OFFICIAL",
                   "url":"https://bandostand.com/product/bd-709"}]},
                {"id":"two","name":"BD 708","active":true,"catalog":"DEMO",
                 "variants":[{"id":"v2","source":"DEMO","url":""}]}
            ],
            "aliases":[{"productId":"one","clientId":null,"text":"보면대"}],
            "categories":[],"brands":[]
        });
        let a=search_products(&json!({"state":state,"query":"보면대",
            "excludeDemo":true})).unwrap();
        assert_eq!(a["ids"],json!(["one"]));
        assert_eq!(a["detailLinkIds"],json!(["one"]));
    }
}
