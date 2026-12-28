//! Source-equivalent newRetailOrder/confirmRetail. No UI, database, parser.
use serde_json::{json,Value};
use super::{field,find_by_id,has_value,req,required_str,rows,set,str_field};

pub(super) fn apply(payload:&Value)->Result<Value,String>{
    match required_str(payload,"action")? {
        "retail_preflight"=>{
            let state=req(payload,"state")?;
            let draft=req(payload,"draft")?;
            let delivery=super::issues::delivery_requirements(&json!({
                "rows":field(draft,"recipients"),
                "allowLegacyAddressConfirmation":false
            }))?;
            Ok(json!({
                "delivery":field(&delivery,"results"),
                "senderIssues":super::validation::company_sender_missing(state),
                "issues":super::validation::retail_issues(draft,state)
            }))
        },
        "create_retail_item"=>{
            // The sale customer and catalog quote both originate in Rust.
            // Reuse the established catalog-item operation, not a second
            // client/price algorithm in the browser.
            let mut input=payload.clone();
            let client=super::reconciliation::company_client(req(payload,"state")?);
            set(&mut input,"client",client)?;
            super::catalog_item::make(&input)
        },
        "new_retail_order"=>{
            let order_id=required_str(payload,"orderId")?;
            let row_id=required_str(payload,"recipientId")?;
            let at=required_str(payload,"now")?;
            let mut order=super::reception_operations::new_reception(
                &json!({"now":at,"id":order_id,"clientId":"","orderType":"RETAIL"}))?;
            set(&mut order,"recipients",json!([{
                "id":row_id,"name":"","address":"","mobile":"","phone":"",
                "note":"","items":[],"dispatchOrigin":"FACTORY"
            }]))?;
            Ok(json!({"order":order}))
        },
        "confirm_retail"=>{
            let input=req(payload,"state")?;
            let draft=req(payload,"draft")?;
            if str_field(draft,"orderType")!="RETAIL"||
                has_value(field(draft,"confirmedAt"))||
                find_by_id(field(input,"orders"),str_field(draft,"id")).is_some(){
                return Err("신규 소매 주문만 접수할 수 있습니다.".into());
            }
            // This historical endpoint assumes external payment and clears
            // prices. A current-channel receipt must use the common workflow
            // with real price and payment evidence, never this shortcut.
            if super::sales_channel_decision::is_current_order(input,draft){
                return Err("신규 판매 경로 주문은 공통 주문 확인 절차를 사용하세요.".into());
            }
            let issues=super::validation::retail_issues(draft,input);
            if !issues.is_empty(){return Err(issues.join("\n"));}
            let at=required_str(payload,"now")?;
            let staff=str_field(field(input,"settings"),"operatorName");
            let actor=if staff.is_empty(){super::terminology::UNASSIGNED_ACTOR}else{staff};
            let mut order=draft.clone();
            set(&mut order,"clientId",json!(""))?;
            set(&mut order,"raw",json!(""))?;
            let mut party=super::validation::company_party(input);
            super::workflow::capture_order_directory(input,&mut order,&party)?;
            if let Some(company)=super::reconciliation::directory_company_party(input,&order){party=company;}
            let sender=super::reconciliation::sender_for_confirmation(input,&order);
            set(&mut order,"clientSnapshot",party.clone())?;
            set(&mut order,"senderSnapshot",sender.clone())?;
            for recipient in order["recipients"].as_array_mut().ok_or("수취인 목록 누락")?{
                set(recipient,"vatDefault",json!(false))?;
                let origin=field(recipient,"dispatchOrigin").clone();
                for item in recipient["items"].as_array_mut().ok_or("상품 목록 누락")?{
                    set(item,"unitPrice",Value::Null)?;
                    set(item,"origin",origin.clone())?;
                }
            }
            if let Some(snapshots)=super::reconciliation::delivery_sender_snapshots(input,&order){
                set(&mut order,"senderSnapshotsByRecipient",snapshots)?;
            }
            for (key,value) in [
                ("confirmedAt",json!(at)),("createdAt",json!(at)),
                ("updatedAt",json!(at)),("paid",json!(true)),
                ("status",json!("QUEUED")),("pricesLocked",json!(true)),
                ("applyVat",json!(false)),("vatAmount",Value::Null),
                ("shippingFee",Value::Null)
            ]{set(&mut order,key,value)?;}
            set(&mut order,"receipt",json!({
                "original":"","at":at,"actor":actor,"clientId":"",
                "legacy":false
            }))?;
            let data=order.clone();
            set(&mut order,"confirmationSnapshot",json!({
                "at":at,"raw":"","client":party,
                "recipients":field(&data,"recipients"),"data":data
            }))?;
            let initial=super::reconciliation::reconcile(&json!({
                "state":input,"draft":order,"now":at,
                "eventIds":field(payload,"reconcileEventIds")
            }))?;
            let mut state=field(&initial,"state").clone();
            let oid=str_field(&order,"id");
            let ship_ids=rows(field(field(&state,"workflow"),"shipments")).iter()
                .filter(|s|str_field(s,"orderId")==oid)
                .map(|s|str_field(s,"id").to_string()).collect::<Vec<_>>();
            for ship in state["workflow"]["shipments"].as_array_mut()
                .ok_or("배송건 목록 누락")?{
                if str_field(ship,"orderId")!=oid{continue;}
                super::workflow_stages::reset(ship,4)?;
                set(ship,"completedAt",json!({"1":at}))?;
                let row=find_by_id(field(&order,"recipients"),str_field(ship,"recipientId")).unwrap_or(&Value::Null);
                set(ship,"sender",super::reconciliation::sender_for_recipient(input,&order,row))?;
            }
            let group_id=format!("group:{oid}");
            state["workflow"]["events"].as_array_mut().ok_or("업무 이벤트 목록 누락")?
                .push(json!({
                    "id":required_str(payload,"receiptEventId")?,
                    "at":at,"actor":actor,"action":"주문 확인 완료",
                    "groupId":group_id,"shipmentIds":ship_ids,
                    "after":{"orderType":"RETAIL","externallyPaid":true}
                }));
            let processed=super::workflow::apply(&json!({
                "state":state,"action":"process_group",
                "groupId":group_id,"now":at,"actor":actor,
                "eventId":required_str(payload,"processEventId")?,
                "reconcileEventIds":field(payload,"processReconcileEventIds")
            }))?;
            Ok(json!({"state":field(&processed,"state")}))
        },
        other=>Err(format!("지원하지 않는 소매 접수 action: {other}"))
    }
}

#[cfg(test)]
#[test]
fn current_channel_cannot_use_historical_external_payment_confirmation(){
    let mut state=json!({"orders":[],"settings":{"salesChannels":[
        {"id":"c","active":false,"policy":{"version":2}}]}});
    let mut draft=json!({"id":"o","orderType":"RETAIL","salesChannelId":"c"});
    for active in [false,true]{
        state["settings"]["salesChannels"][0]["active"]=json!(active);
        let error=apply(&json!({"action":"confirm_retail","state":state,"draft":draft})).unwrap_err();
        assert!(error.contains("공통 주문 확인"));
    }
    state["settings"]["salesChannels"]=json!([]);
    draft["confirmationSnapshot"]=json!({"salesChannelTerms":{"transactionType":"B2C"}});
    assert!(apply(&json!({"action":"confirm_retail","state":state,"draft":draft}))
        .unwrap_err().contains("공통 주문 확인"));
}
