//! Shared data-access sale reducer; legacy regression entry.
#[cfg(test)]
use bando_data_access::recommendation_evidence::{SaleOrderCounts,weight};
#[cfg(test)]
use chrono::NaiveDate;
#[cfg(test)]
pub(super) use bando_data_access::recommendation_evidence::today;
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn count_once_per_order_with_recency_and_cancelled_scope(){
        let as_of=NaiveDate::from_ymd_opt(2026,11,30).unwrap();
        let mut state=json!({"orders":[],"workflow":{"shipments":[],"groups":[
            {"id":"deleted","deletedAt":"2026-11-30"}]}});
        let mut add=|id:&str,client:&str,age:i64,pid:&str,qty:u64,group:&str,step:i32|{
            let day=as_of.checked_sub_signed(chrono::Duration::days(age)).unwrap().to_string();
            state["orders"].as_array_mut().unwrap().push(json!({
                "id":id,"clientId":client,"confirmedAt":day,"recipients":[
                    {"id":"r1","items":[{"productId":pid,"quantity":qty},{"productId":pid,"quantity":qty}]},
                    {"id":"r2","items":[{"productId":pid,"quantity":qty}]}
                ]}));
            for rid in ["r1","r2","r2"]{
                state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                    "orderId":id,"recipientId":rid,"groupId":group,"step":step}));
            }
        };
        add("a","c",0,"p",10000,"live",1);
        add("b","c",30,"p",1,"live",1);
        add("c","other",90,"p",1,"live",1);
        add("d","other",365,"p",1,"live",1);
        add("e","c",0,"p",1,"deleted",1);
        add("f","c",0,"p",1,"live",0);
        add("g","c",-1,"p",1,"live",1);
        add("h","c",0,"p",1,"live",1);
        state["orders"][7]["deletedAt"]=json!("2026-11-30");
        assert_eq!(SaleOrderCounts::at(&state,"c",as_of).rank("p"),(170,220));
        assert_eq!(SaleOrderCounts::at(&state,"other",as_of).rank("p"),(50,220));
        assert_eq!(SaleOrderCounts::at(&state,"",as_of).rank("p"),(0,220));
        assert_eq!([weight(0),weight(29),weight(30),weight(89),weight(90),weight(364),weight(365),weight(-1)],
            [100,100,70,70,40,40,10,0]);
    }
}
