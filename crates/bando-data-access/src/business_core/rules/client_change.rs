//! Exact source contract: src/workflow.ts::clientChangeIssue.
//! This is read-only validation; workflow and invoice snapshots are untouched.
use serde_json::{json, Value};
use super::{field,flag,req,required_str,rows,str_field};

pub(super) fn blocked(state:&Value,order:&Value,dealer_id:Option<&str>)->bool{
    let workflow=field(state,"workflow");
    if workflow.is_null(){return false;}
    let groups=rows(field(workflow,"groups"));
    let payments=rows(field(workflow,"payments"));
    let queue=rows(field(workflow,"queue"));
    let order_id=str_field(order,"id");
    rows(field(workflow,"shipments")).iter().any(|ship|{
        if str_field(ship,"orderId")!=order_id || flag(ship,"legacyArchived"){return false;}
        if super::workflow_stages::read(ship)[0]{return true;}
        let group_changed=groups.iter().any(|group|
            str_field(group,"id")==str_field(ship,"groupId") &&
            dealer_id.is_none_or(|id|str_field(group,"dealerId")!=id));
        if !group_changed{return false;}
        let sid=str_field(ship,"id");
        let has_payment=payments.iter().any(|payment|
            rows(field(payment,"allocations")).iter().any(|allocation|
                str_field(allocation,"shipmentId")==sid));
        let queued=queue.iter().any(|entry|
            str_field(entry,"shipmentId")==sid &&
            str_field(entry,"status")!="CANCELLED");
        flag(ship,"transferred") ||
        super::workflow_stages::read(ship)[3] ||
        !field(ship,"delivery").is_null() &&
            field(ship,"delivery")!=&json!(false) &&
            field(ship,"delivery")!=&json!("") ||
        has_payment || queued
    })
}
pub(super) fn check(payload:&Value)->Result<Value,String>{
    let state=req(payload,"state")?;
    let order=req(payload,"order")?;
    let dealer_id=required_str(payload,"dealerId")?;
    Ok(json!({"issue":if str_field(order,"clientId")!=dealer_id && blocked(state,order,Some(dealer_id)) {
        Some("주문 확인을 취소한 뒤 거래처를 변경하세요. 입금 기록 또는 발송 이력이 있는 주문은 변경할 수 없습니다.")
    } else {None}}))
}
#[cfg(test)]
mod stage_edit_lock_tests{
    use super::*;
    #[test]
    fn client_stage_lock_reopens_only_after_first_approval_is_undone(){
        let order=json!({"id":"o","clientId":"a"});
        let mut state=json!({"workflow":{"groups":[{"id":"g","dealerId":"a"}],
            "shipments":[{"id":"s","orderId":"o","groupId":"g","step":0}],
            "payments":[],"queue":[]}});
        for step in [0,1,2,3,4,3,2,1,0,1,0]{
            super::super::workflow_stages::reset(&mut state["workflow"]["shipments"][0],step).unwrap();
            assert_eq!(blocked(&state,&order,None),step>0);
        }
        state["workflow"]["payments"]=json!([{"allocations":[{"shipmentId":"s","amount":100}]}]);
        assert!(blocked(&state,&order,None));
    }
}
