//! Workflow decision layer. The caller supplies all timestamps and new IDs.
//! Integration must persist the returned state using the existing SQLite transaction.
use serde_json::{json, Value};
use super::{checked_sum, field, find_by_id, flag, has_value, req, required_str, rows, safe, set, str_field};
use super::{pricing,workflow_stages as stages};

pub(super) fn dispatch_state(state: &Value, order_id: &str) -> Result<Value,String> {
    let shipments=rows(field(field(state,"workflow"),"shipments")).iter()
        .filter(|ship|str_field(ship,"orderId")==order_id)
        .collect::<Vec<_>>();
    let completed=!shipments.is_empty() && shipments.iter().all(|ship| {
        let order=find_by_id(field(state,"orders"),order_id);
        let row=order.and_then(|o|find_by_id(field(o,"recipients"),str_field(ship,"recipientId")));
        let Some(row)=row else {return false};
        if field(ship,"fulfillmentSnapshot").is_object(){
            return flag(ship,"transferred") && field(ship,"delivery").is_object();
        }
        row_origins(row).iter().all(|origin| {
            let tracking=str_field(field(ship,"tracking"),origin);
            let actual=field(ship,"actualFreight").get(*origin)
                .unwrap_or_else(||if matches!(*origin,"FACTORY"|"STORE"){field(row,"actualFreight")}else{&Value::Null});
            !tracking.is_empty() && !actual.is_null()
        })
    });
    Ok(json!({"status":if completed {"처리 완료"} else {"처리 중"}}))
}
fn index_by_id(values: &Value, id: &str) -> Option<usize> {
    rows(values).iter().position(|v|str_field(v,"id")==id)
}
fn shipment_indices(state: &Value, id: &str) -> Result<(usize,usize,usize),String> {
    let shipments = field(field(state,"workflow"),"shipments");
    let si = index_by_id(shipments,id).ok_or_else(||"수정할 배송 건을 확인하세요.".to_string())?;
    let ship = &rows(shipments)[si];
    let oi = index_by_id(field(state,"orders"),str_field(ship,"orderId"))
        .ok_or_else(||"배송 건의 발주서 / 수취인 / 거래처 연결을 확인하세요.".to_string())?;
    let ri = index_by_id(field(&state["orders"][oi],"recipients"),str_field(ship,"recipientId"))
        .ok_or_else(||"배송 건의 발주서 / 수취인 / 거래처 연결을 확인하세요.".to_string())?;
    Ok((si,oi,ri))
}
fn group_indices(state: &Value, id: &str) -> Result<(usize,Vec<usize>),String> {
    let w=field(state,"workflow");
    let gi=index_by_id(field(w,"groups"),id)
        .ok_or_else(||"현재 주문 묶음을 찾지 못했습니다.".to_string())?;
    if has_value(field(&w["groups"][gi],"deletedAt")) {
        return Err("묶음의 배송 건이 없습니다.".into());
    }
    let shipments:Vec<usize>=rows(field(w,"shipments")).iter().enumerate()
        .filter(|(_,s)|str_field(s,"groupId")==id && !flag(s,"legacyArchived")
            && !find_by_id(field(state,"orders"),str_field(s,"orderId"))
                .is_some_and(|o|has_value(field(o,"deletedAt"))))
        .map(|(i,_)|i).collect();
    if shipments.is_empty() {return Err("묶음의 배송 건이 없습니다.".into());}
    Ok((gi,shipments))
}
fn group_step(state: &Value, group_id: &str) -> Result<i64,String> {
    let (_,ids)=group_indices(state,group_id)?;
    Ok(stages::prefix(stages::aggregate(ids.iter().map(|i|&state["workflow"]["shipments"][*i]))))
}
pub fn party<'a>(state: &'a Value, order: &'a Value) -> Option<&'a Value> {
    if (has_value(field(order,"confirmedAt")) || flag(order,"pricesLocked") ||
        str_field(order,"orderType")=="RETAIL") &&
        has_value(field(order,"clientSnapshot")) {
        return Some(field(order,"clientSnapshot"));
    }
    find_by_id(field(state,"clients"),str_field(order,"clientId"))
        .or_else(||order.get("clientSnapshot"))
}
/// Read-only shipment party and saved-freight projection. These values are
/// resolved by Rust before React filters rows or compares editable drafts.
/// No TypeScript dealer selection or freight fallback is required.
/// Manual request text for a pending, frozen REQUEST location. Copying is
/// not proof of transmission or completion. No price, sender or parcel queue.
fn handover_request_text(ship:&Value,order:&Value,row:&Value,origin:&str)->Option<String>{
    let snapshot=field(ship,"fulfillmentSnapshot");
    let method=str_field(snapshot,"method");
    if !flag(ship,"transferred")||flag(ship,"legacyArchived")||
        has_value(field(order,"deletedAt"))||has_value(field(ship,"delivery"))||
        !super::sales_channel_policy::is_noncarrier_handover(method)||
        str_field(field(snapshot,"dispatchModes"),origin)!="REQUEST"{return None;}
    let label=super::sales_channel_policy::fulfillment_label(method)?;
    let mut lines=vec![format!("{label} 출고 요청"),format!("수취인: {}",str_field(row,"name"))];
    for key in ["mobile","phone"]{
        let number=str_field(row,key).trim();
        if !number.is_empty()&&!lines.iter().any(|line|line==&format!("연락처: {number}")){
            lines.push(format!("연락처: {number}"));
        }
    }
    let address=str_field(row,"address").trim();
    if method!="PICKUP"&&!address.is_empty(){lines.push(format!("주소: {address}"));}
    let mut count=0;
    for item in rows(field(row,"items")).iter().filter(|item|str_field(item,"origin")==origin){
        let name=str_field(item,"name").trim();
        let qty=field(item,"quantity").as_i64().filter(|n|*n>0)?;
        if name.is_empty(){return None;}
        let color=str_field(item,"color").trim();
        let option=if color.is_empty(){String::new()}else{format!(" / {color}")};
        lines.push(format!("{name}{option} {qty}개"));
        count+=1;
    }
    if count==0{return None;}
    let note=str_field(row,"note").trim();
    if !note.is_empty(){lines.push(format!("요청사항: {note}"));}
    Some(lines.join("\n"))
}

pub(super) fn read_shipments(payload: &Value) -> Result<Value,String> {
    let state=req(payload,"state")?;
    let scope=payload.get("groupIds").map(|ids|ids.as_array()
        .ok_or("배송 조회 묶음 목록 오류")).transpose()?;
    let result=rows(field(field(state,"workflow"),"shipments")).iter().filter_map(|ship| {
        if scope.is_some_and(|ids|!ids.iter().any(|id|
            id.as_str()==Some(str_field(ship,"groupId")))){return None;}
        let order=find_by_id(field(state,"orders"),str_field(ship,"orderId"))?;
        let recipient=find_by_id(field(order,"recipients"),str_field(ship,"recipientId"))?;
        let mut freight=serde_json::Map::new();
        let mut origins=vec!["FACTORY","STORE"];
        for origin in row_origins(recipient){
            if !origins.contains(&origin){origins.push(origin);}
        }
        for origin in origins {
            let value=field(ship,"actualFreight").get(origin).cloned()
                .unwrap_or_else(||if !field(ship,"fulfillmentSnapshot").is_object()&&matches!(origin,"FACTORY"|"STORE"){field(recipient,"actualFreight").clone()}else{Value::Null});
            freight.insert(origin.to_string(),value);
        }
        let mut projection=json!({
            "shipmentId":field(ship,"id"),
            "client":super::order_edit::client(order,state),
            "actualFreight": Value::Object(freight),
            "undoAvailable":stages::read(ship).iter().any(|done|*done),
            "editPermissions":super::order_edit::edit_permissions(state,order,str_field(ship,"recipientId"))
        });
        if field(ship,"fulfillmentSnapshot").is_object(){
            let requests=row_origins(recipient).into_iter().filter_map(|origin|
                handover_request_text(ship,order,recipient,origin).map(|text|(origin.to_owned(),json!(text))))
                .collect::<serde_json::Map<String,Value>>();
            projection["handoverRequests"]=Value::Object(requests);
        }
        Some(projection)
    }).collect::<Vec<_>>();
    Ok(json!({"shipments":result}))
}

fn row_origins(row: &Value) -> Vec<&str> {
    let mut origins:Vec<&str>=Vec::new();
    for i in rows(field(row,"items")) {
        let origin=str_field(i,"origin");
        if !origins.contains(&origin) {origins.push(origin);}
    }
    origins
}
/// The transfer preview and writer must reject the same current-policy
/// fulfillment mismatch. Legacy orders retain their established route.
pub(super) fn validate_current_transfer(state:&Value,order:&Value,row:&Value)->Result<(),String>{
    let client=party(state,order).unwrap_or(&Value::Null);
    if let Some((_,method,_))=super::sales_channel_decision::current_shipment_terms(state,order,client,row)?{
        let origins=row_origins(row);
        if origins.is_empty()||origins.iter().any(|origin|
            !super::shipping::active_dispatch_location(state,origin) ||
            !super::shipping::fulfillment_location_supported(state,origin,&method)){
            return Err("선택한 상품 인계 방식을 지원하는 출고지를 확인하세요.".into());
        }
        // Non-parcel handover uses the existing order-detail completion
        // action, not an Excel queue or a quick-driver registration.
        if (method=="QUICK")!=flag(row,"quickDelivery"){
            return Err("판매 경로의 인계 방식과 배송 건을 확인하세요.".into());
        }
    }
    Ok(())
}

/// Existing parcel and quick completion writers must not reinterpret an
/// order's frozen fulfillment choice, even through a direct native request.
fn validate_current_completion(state:&Value,order:&Value,row:&Value,expected:&str)->Result<(),String>{
    let client=party(state,order).unwrap_or(&Value::Null);
    if super::sales_channel_decision::current_shipment_terms(state,order,client,row)?
        .is_some_and(|(_,method,_)|method!=expected){
        return Err("판매 경로에 지정된 상품 인계 방식과 완료 처리가 일치하지 않습니다.".into());
    }
    Ok(())
}

pub(super) fn shipment_freight_code<'a>(order: &'a Value, row: &'a Value) -> &'a str {
    if has_value(field(row,"freightCode")) {str_field(row,"freightCode")}
    else {str_field(order,"freightCode")}
}
pub(super) fn fee_total(ship: &Value, row: &Value, order: &Value) -> Option<i64> {
    if shipment_freight_code(order,row)=="020" {return Some(0);}
    let os=row_origins(row);
    if os.is_empty() {return None;}
    let base=os.iter().map(|origin|safe(field(field(ship,"charges"),origin)))
        .collect::<Option<Vec<_>>>().and_then(checked_sum);
    super::remote_delivery::multiply_shipment(base,row,ship,order)
}
pub(super) fn billable_fee_total(state:&Value,ship:&Value,row:&Value,order:&Value,client:&Value)->Option<i64>{
    let exempt=if super::sales_channel_decision::is_current_order(state,order){
        super::shipping::reception_client_exempt(order,state,client).ok()?
    }else{flag(client,"shippingFeeExcluded")};
    let current=super::sales_channel_decision::current_shipment_terms(state,order,client,row).ok()?;
    let nonparcel=current.as_ref().is_some_and(|(_,method,_)|method!="PARCEL");
    let free_parcel=super::shipping::parcel_charge_waived(order,row,current.as_ref().map(|(kind,_,_)|*kind),
        current.as_ref().and_then(|(_,_,freight)|freight.as_ref()),shipment_freight_code(order,row));
    let fee=if nonparcel{
        let origins=row_origins(row);
        if origins.is_empty(){None}else{origins.iter().map(|origin|
            safe(field(field(ship,"charges"),origin))).collect::<Option<Vec<_>>>().and_then(checked_sum)}
    }else{fee_total(ship,row,order)};
    super::shipping::billing_charge(fee,
        (exempt&&!flag(row,"quickDelivery"))||free_parcel,shipment_freight_code(order,row)).0
}
fn frozen_snapshot<'a>(state: &'a Value, ship: &'a Value) -> Option<&'a Value> {
    if !flag(ship,"transferred") || has_value(field(ship,"latestRecipient")) {return None;}
    if field(ship,"quickSnapshot").is_object(){return Some(field(ship,"quickSnapshot"));}
    if field(ship,"fulfillmentSnapshot").is_object(){return Some(field(ship,"fulfillmentSnapshot"));}
    rows(field(field(state,"workflow"),"queue")).iter()
        .find(|q|str_field(q,"shipmentId")==str_field(ship,"id") &&
            str_field(q,"status")!="CANCELLED")
        .and_then(|q|q.get("snapshot"))
}
pub(super) fn shipment_totals(state: &Value, shipment_id: &str) -> Result<Value,String> {
    let (si,oi,ri)=shipment_indices(state,shipment_id)?;
    let ship=&state["workflow"]["shipments"][si];
    if let Some(snap)=frozen_snapshot(state,ship) {
        return Ok(json!({
            "subtotal":field(snap,"subtotal"),"shipping":field(snap,"shipping"),
            "vat":field(snap,"vat"),"total":field(snap,"total")
        }));
    }
    let order=&state["orders"][oi];
    let row=field(order,"recipients").as_array()
        .and_then(|rs|rs.get(ri))
        .ok_or_else(||"수취인 정보를 확인하세요.".to_string())?;
    let client=party(state,order).ok_or_else(||"거래처 정보를 확인하세요.".to_string())?;
    pricing::shipment_amounts(order,row,billable_fee_total(state,ship,row,order,client))
}
pub(super) use super::sales_channel_decision::reception_sales_channel_decision;

/// Reuse in quote and transactional replay. Unresolved drafts stay editable;
/// the existing first-stage validation owns the final confirmation gate.
pub fn resolve_reception_sales_channel(state:&Value,order:&mut Value,client:&Value)->Result<Value,String>{
    let decision=reception_sales_channel_decision(state,order,client);
    if (!super::direct_shipment_policy::enabled(order)&&!matches!(str_field(order,"orderType"),"AGENCY"|"DEALER"))||has_value(field(order,"confirmedAt"))
        ||flag(order,"pricesLocked"){return Ok(decision);}
    // Do not erase an invalid explicit v2 identity and then accidentally
    // admit the draft through the legacy AUTO/repricing path.
    if super::sales_channel_decision::selected_current_channel(state,order).is_some()
        &&str_field(&decision,"status")!="MANUAL"{return Ok(decision);}
    if str_field(order,"salesChannelSelection")=="AUTO"{
        let fields=order.as_object_mut().ok_or("주문 형식 오류")?;
        for key in ["salesChannelId","businessId","businessName","salesChannelSelection"]{fields.remove(key);}
    }
    if matches!(str_field(&decision,"status"),"AUTO"|"MANUAL"){
        set(order,"salesChannelId",field(&decision,"salesChannelId").clone())?;
        set(order,"businessId",field(&decision,"businessId").clone())?;
        if str_field(&decision,"status")=="AUTO"{set(order,"salesChannelSelection",json!("AUTO"))?;}
    }
    Ok(decision)
}

/// Keep directory-backed orders independent of legacy catalog account policy.
pub(crate) fn directory_context<'a>(
    state:&'a Value,order:&Value,_client:&Value
)->Option<(Option<&'a Value>,Option<&'a Value>)>{
    directory_context_with_draft_lock(state,order,false)
}
fn directory_context_with_draft_lock<'a>(
    state:&'a Value,order:&Value,allow_locked_draft:bool
)->Option<(Option<&'a Value>,Option<&'a Value>)>{
    let settings=field(state,"settings");
    let channel_id=str_field(order,"salesChannelId");
    let channel=if channel_id.is_empty(){None}else{
        find_by_id(field(settings,"salesChannels"),channel_id).or_else(||{
            if has_value(field(order,"confirmedAt"))||has_value(field(order,"deletedAt")){
                find_by_id(field(settings,"retiredSalesChannels"),channel_id)
            }else{None}
        })
    };
    let explicit=str_field(order,"businessId");
    let business_id=if !explicit.is_empty(){explicit}
        else if !channel_id.is_empty(){
            channel.map(|c|str_field(c,"businessId")).unwrap_or("")
        }else if has_value(field(order,"confirmedAt"))||(!allow_locked_draft&&flag(order,"pricesLocked")){
            ""
        }else{
            str_field(settings,"defaultBusinessId")
        };
    if business_id.is_empty()&&channel_id.is_empty(){return None;}
    let business=if business_id.is_empty(){None}
        else{find_by_id(field(settings,"businessProfiles"),business_id)};
    Some((business,channel))
}

/// Freeze the selected business before first confirmation, so a later
/// default change or legacy account fallback cannot reassign the order.
pub(crate) fn capture_order_directory(state:&Value,order:&mut Value,_client:&Value)->Result<(),String>{
    // This helper runs only on a new/working order, including a repriced
    // draft whose prices have already been locked. Do not treat it as legacy.
    if !has_value(field(order,"confirmedAt"))&&!order.is_object(){
        // Preserve the original malformed-order error from the setter.
        return set(order,"pricesLocked",json!(false));
    }
    let Some((business,channel))=directory_context_with_draft_lock(state,order,true)else{
        if !has_value(field(order,"confirmedAt")){
            order.as_object_mut().ok_or("주문 형식 오류")?.remove("businessName");
        }
        return Ok(());
    };
    let channel_id=str_field(order,"salesChannelId");
    if !channel_id.is_empty(){
        let channel=channel.filter(|c|field(c,"active").as_bool()!=Some(false))
            .ok_or("사용 중인 판매 경로를 선택하세요.")?;
        if !has_value(field(order,"confirmedAt")){
            set(order,"directoryAccountIndependent",json!(true))?;
            // A path may be used without a business profile. Keep a valid
            // existing attribution, but don't require it to admit the order.
            let linked_id=str_field(channel,"businessId");
            if let Some(b)=business.filter(|b|field(b,"active").as_bool()!=Some(false)&&str_field(b,"id")==linked_id){
                set(order,"businessId",json!(linked_id))?;
                return set(order,"businessName",field(b,"name").clone());
            }
            let row=order.as_object_mut().ok_or("주문 데이터 오류")?;
            row.remove("businessId");
            row.remove("businessName");
        }
        return Ok(());
    }
    let business=business.filter(|b|field(b,"active").as_bool()!=Some(false))
        .ok_or("사용 중인 사업자를 선택하세요.")?;
    set(order,"businessId",json!(str_field(business,"id")))?;
    set(order,"businessName",field(business,"name").clone())
}

/// Preserve the first confirmation name rather than a subsequent rename.
pub fn directory_business_name<'a>(state:&'a Value,order:&'a Value,client:&Value)->Option<&'a str>{
    if has_value(field(order,"confirmedAt"))&&!str_field(order,"businessId").is_empty(){
        let name=str_field(order,"businessName").trim();
        if !name.is_empty(){return Some(name);}
    }
    let (business,_)=directory_context(state,order,client)?;
    business.map(|b|str_field(b,"name").trim()).filter(|name|!name.is_empty())
}

/// Outer Some means directory policy applies; missing account must not
/// silently borrow an unrelated legacy brand account.
pub fn directory_account<'a>(
    state:&'a Value,order:&Value,client:&Value
)->Option<Option<&'a Value>>{
    let (business,channel)=directory_context(state,order,client)?;
    let accounts=field(field(state,"settings"),"accounts");
    let common=str_field(client,"preferredAccountId");
    let historical=has_value(field(order,"confirmedAt"))&&!str_field(order,"businessId").is_empty()
        &&!flag(order,"directoryAccountIndependent");
    let chosen=if !str_field(order,"salesChannelId").is_empty()&&!historical{
        // For a working or newly detached path a tax identity is neither
        // an account source nor a prerequisite for an explicit path account.
        let path_account=channel.map(|c|str_field(c,"accountId")).unwrap_or("");
        channel.and_then(|_|[common,path_account].into_iter().find(|id|!id.is_empty()))
    }else{
        // Preserve historical and non-path account ordering.
        let Some(business)=business else{
            let path_account=channel.map(|c|str_field(c,"accountId")).unwrap_or("");
            return Some(channel.and_then(|_|find_by_id(accounts,path_account)));
        };
        let business_id=str_field(business,"id");
        let specific=str_field(field(client,"businessAccountIds"),business_id);
        let path_account=channel.filter(|c|str_field(c,"businessId")==business_id)
            .map(|c|str_field(c,"accountId")).unwrap_or("");
        let main=str_field(business,"accountId");
        [specific,common,path_account,main].into_iter().find(|id|!id.is_empty())
    };
    Some(chosen.and_then(|id|find_by_id(accounts,id)))
}

pub(super) fn account_for<'a>(state: &'a Value,group:&Value,order:&Value,client:&Value) -> Option<&'a Value> {
    let settings=field(state,"settings");
    let accounts=field(settings,"accounts");
    if str_field(group,"accountMode")=="MANUAL" || str_field(order,"accountMode")=="MANUAL" {
        let id=if str_field(group,"accountMode")=="MANUAL" {str_field(group,"accountId")}
            else {str_field(order,"accountId")};
        return find_by_id(accounts,id);
    }
    if let Some(account)=directory_account(state,order,client){return account;}
    if str_field(order,"orderType")!="RETAIL" {
        let preferred=str_field(client,"preferredAccountId");
        if let Some(a)=find_by_id(accounts,preferred) {return Some(a);}
    }
    None
}
/// A freight configuration can change without changing the actual approved
/// shipping result (e.g. AUTO -> MANUAL at the same price).
fn freight_effect(ship:&Value,row:&Value,order:&Value)->Option<Value>{
    let code=shipment_freight_code(order,row);
    let remote=super::remote_delivery::resolve_shipment(row,ship,order).ok()?;
    let checked=field(&remote,"checked").as_bool()?;
    let mut amounts=serde_json::Map::new();
    for origin in row_origins(row){
        let amount=if code=="020" && !flag(row,"quickDelivery"){0}else{
            super::remote_delivery::multiply_shipment(
                safe(field(field(ship,"charges"),origin)),row,ship,order)?
        };
        amounts.insert(origin.to_owned(),json!(amount));
    }
    if amounts.is_empty(){return None;}
    Some(json!({"code":code,"remote":checked,"amounts":amounts}))
}
fn same_freight_effect(before:Option<Value>,after:Option<Value>)->bool{
    before.zip(after).is_some_and(|(a,b)|a==b)
}

fn stage_issues(state:&Value,group_id:&str,next:i64)->Result<Vec<String>,String>{
    super::workflow_issues::stage_issues(state,group_id,next)
}
// The existing confirmation ledger can carry an employee's explicit
// confirmation of a fully paid consumer order without inventing a bank
// account or bank receipt. Only the frozen v2 transaction and exact
// current shipment amounts are eligible; a platform name is not evidence.
fn frozen_consumer(state:&Value,order:&Value)->bool{
    has_value(field(order,"confirmedAt"))&&
        party(state,order).is_some_and(|client|
            super::sales_channel_decision::current_order_terms(state,order,client)
                .is_ok_and(|terms|terms.is_some_and(|(transaction,_,_)|
                    transaction==super::sales_channel_policy::TransactionType::B2C)))
}
fn active_confirmation_for(state:&Value,confirmation:&Value,shipment_id:&str)->bool{
    rows(field(confirmation,"shipmentIds")).iter().any(|id|id.as_str()==Some(shipment_id))&&
        !rows(field(&state["workflow"],"events")).iter().any(|event|
            str_field(event,"action")=="입금 승인 재확인 필요"&&
            field(event,"before")==field(confirmation,"id")&&
            rows(field(event,"shipmentIds")).iter().any(|id|id.as_str()==Some(shipment_id)))
}
// The original group is the historical context, not the payment owner.
// An existing shipment may move only within its immutable source order.
fn external_confirmation_source_matches(state:&Value,confirmation:&Value,source_id:&str)->bool{
    !source_id.is_empty()&&find_by_id(field(&state["workflow"],"groups"),
        str_field(confirmation,"groupId")).is_some_and(|g|str_field(g,"sourceId")==source_id)
}
pub(super) fn external_payment_for(state:&Value,ship:&Value,order:&Value)->Result<bool,String>{
    let id=str_field(ship,"id");
    let source_id=str_field(ship,"sourceId");
    let candidates=rows(field(&state["workflow"],"confirmations")).iter().filter(|c|
        flag(c,"externalPayment")&&
        field(c,"announcedAccount").is_null()&&str_field(c,"dealerId")==str_field(order,"clientId")&&
        active_confirmation_for(state,c,id)&&
        external_confirmation_source_matches(state,c,source_id)).collect::<Vec<_>>();
    if candidates.len()!=1||!frozen_consumer(state,order){return Ok(false);}
    let c=candidates[0];
    let total=safe(field(&shipment_totals(state,id)?,"total"));
    let allocated=rows(field(c,"allocations")).iter().filter(|a|str_field(a,"shipmentId")==id)
        .collect::<Vec<_>>();
    Ok(total.is_some_and(|amount|amount>0)&&safe(field(field(c,"amounts"),id))==total&&
        allocated.len()==1&&safe(field(allocated[0],"amount"))==total)
}
pub fn external_payment_covered(state:&Value,group_id:&str)->Result<bool,String>{
    Ok(bank_notice_indices(state,group_id)?.1.is_empty())
}
/// Bank notices cover only shipments without valid account-free payment.
/// Keep the normal bank-only path and the immutable original group intact.
fn bank_notice_indices(state:&Value,group_id:&str)->Result<(usize,Vec<usize>),String>{
    let (gi,ships)=group_indices(state,group_id)?;
    // Fast path for bank-only groups; do not resolve every historical
    // confirmation's original group just to test current membership.
    if !rows(field(&state["workflow"],"confirmations")).iter().any(|c|
        flag(c,"externalPayment")&&rows(field(c,"shipmentIds")).iter().any(|id|
            ships.iter().any(|si|id.as_str()==Some(str_field(&state["workflow"]["shipments"][*si],"id"))))){
        return Ok((gi,ships));
    }
    let mut pending=Vec::new();
    for si in ships{
        let ship=&state["workflow"]["shipments"][si];
        let (_,oi,_)=shipment_indices(state,str_field(ship,"id"))?;
        if !external_payment_for(state,ship,&state["orders"][oi])?{pending.push(si);}
    }
    Ok((gi,pending))
}
pub fn bank_notice_shipments<'a>(state:&'a Value,group_id:&str)->Result<(usize,Vec<&'a Value>),String>{
    let (gi,ships)=bank_notice_indices(state,group_id)?;
    Ok((gi,ships.into_iter().map(|si|&state["workflow"]["shipments"][si]).collect()))
}
/// Reuse valid per-shipment approvals; the remaining exact amount is the
/// only amount eligible for a new account-free confirmation.
fn external_payment_targets(state:&Value,group_id:&str)->Result<Option<Vec<(usize,i64)>>,String>{
    let (gi,ships)=group_indices(state,group_id)?;
    if !rows(field(&state["workflow"]["groups"][gi],"notices")).is_empty(){return Ok(None);}
    let mut pending=Vec::new();
    for si in ships{
        let ship=&state["workflow"]["shipments"][si];
        let id=str_field(ship,"id");
        let (_,oi,_)=shipment_indices(state,id)?;
        let order=&state["orders"][oi];
        if flag(ship,"transferred")||!frozen_consumer(state,order){return Ok(None);}
        if stages::read(ship)==[true;4]&&external_payment_for(state,ship,order)?{continue;}
        if stages::read(ship)!=[true,true,false,false]||
            rows(field(&state["workflow"],"payments")).iter().any(|p|
                rows(field(p,"allocations")).iter().any(|a|str_field(a,"shipmentId")==id))||
            rows(field(&state["workflow"],"confirmations")).iter().any(|c|active_confirmation_for(state,c,id)){
            return Ok(None);
        }
        let Some(amount)=safe(field(&shipment_totals(state,id)?,"total")).filter(|v|*v>0)else{return Ok(None);};
        pending.push((si,amount));
    }
    Ok((!pending.is_empty()).then_some(pending))
}
pub(super) fn external_payment_amount(state:&Value,group_id:&str)->Result<Option<i64>,String>{
    Ok(external_payment_targets(state,group_id)?.and_then(|targets|
        checked_sum(targets.into_iter().map(|(_,amount)|amount))))
}
pub(super) fn payment_due(state:&Value,ship:&Value,order:&Value,client:&Value)->Result<Option<i64>,String>{
    if external_payment_for(state,ship,order)?{return Ok(Some(0));}
    let t=shipment_totals(state,str_field(ship,"id"))?;
    let total=safe(field(&t,"total"));
    let group_id=str_field(ship,"groupId");
    let group=find_by_id(field(field(state,"workflow"),"groups"),group_id)
        .ok_or_else(||"현재 주문 묶음을 찾지 못했습니다.".to_string())?;
    let account=account_for(state,group,order,client);
    let key=|a:&Value|json!([field(a,"id"),str_field(a,"bank").trim(),
        str_field(a,"number").trim(),str_field(a,"holder").trim()]);
    let paid=rows(field(field(state,"workflow"),"payments")).iter()
        .filter(|p|str_field(p,"dealerId")==str_field(order,"clientId") &&
            account.is_some_and(|a|key(field(p,"account"))==key(a)))
        .flat_map(|p|rows(field(p,"allocations")).iter())
        .filter(|a|str_field(a,"shipmentId")==str_field(ship,"id"))
        .filter_map(|a|safe(field(a,"amount")))
        .try_fold(0_i64, |sum, value| sum.checked_add(value))
        .ok_or("입금액 / 배분액 오류")?;
    let acknowledged=rows(field(field(state,"workflow"),"confirmations")).iter()
        .filter(|p|!flag(p,"externalPayment")&&str_field(p,"dealerId")==str_field(order,"clientId") &&
            account.is_some_and(|a|key(field(p,"announcedAccount"))==key(a)))
        .filter(|p| !rows(field(field(state,"workflow"),"events")).iter().any(|event|
            str_field(event,"action")=="입금 승인 재확인 필요" &&
            field(event,"before")==field(p,"id") &&
            rows(field(event,"shipmentIds")).iter().any(|sid|
                sid.as_str()==Some(str_field(ship,"id")))))
        .flat_map(|p|rows(field(p,"allocations")).iter())
        .filter(|a|str_field(a,"shipmentId")==str_field(ship,"id"))
        .filter_map(|a|safe(field(a,"amount")))
        .try_fold(0_i64, |sum, value| sum.checked_add(value))
        .ok_or("입금액 / 배분액 오류")?;
    Ok(total.map(|t|(t-paid-acknowledged.min((t-paid).max(0))).max(0)))
}
pub(super) fn evaluate(payload:&Value)->Result<Value,String> {
    let state=req(payload,"state")?;
    let group_id=required_str(payload,"groupId")?;
    let (_,ids)=group_indices(state,group_id)?;
    let step=group_step(state,group_id)?;
    let needs_notice=super::workflow_issues::notice_pending(state,group_id)?;
    let first=&state["workflow"]["shipments"][ids[0]];
    let (_,oi,_)=shipment_indices(state,str_field(first,"id"))?;
    let direct=super::sales_channel_decision::legacy_direct_payment(state,&state["orders"][oi]);
    let next=if direct && step>=2 {5}else if needs_notice && step>=2 {3} else {step+1};
    let issues=if next<=4 {stage_issues(state,group_id,next)?} else {Vec::new()};
    let mut result=json!({"step":step,"nextStep":next,"issues":issues,
        "shipmentsCount":ids.len(),"needsNotice":needs_notice,
        "transferred":ids.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred"))});
    if !direct && super::workflow_issues::renotice_approved(state,group_id)?{
        result["renoticeApproved"]=json!(true);
    }
    Ok(result)
}
fn append_event(state:&mut Value,payload:&Value,action:&str,ids:&[String],
    before:Value,after:Value,group_id:&str)->Result<(),String> {
    let id=required_str(payload,"eventId")?;
    let now=required_str(payload,"now")?;
    let actor=str_field(payload,"actor");
    if find_by_id(&state["workflow"]["events"],id).is_some() {
        return Err("업무 이벤트 ID가 중복됩니다.".into());
    }
    let mut event=json!({"id":id,"at":now,"actor":if actor.is_empty() {super::terminology::UNASSIGNED_ACTOR}else{actor},
        "action":action,"shipmentIds":ids});
    // Original TypeScript event() receives optional before/after/groupId
    // arguments. An absent argument serializes as an OMITTED property, not
    // explicit null. Preserve genuine null only for recordActualFreight's
    // "before" evidence when no old freight exists.
    if !["실제 출고 운임 입력","매장 발송 확인"].contains(&action) {
        set(&mut event,"groupId",json!(group_id))?;
    }
    if !["처리완료 / 엑셀 관리 목록 이관","실제 입금 기록",
        "처리완료 / 퀵 발송 대기","처리완료 / 엑셀 관리 목록 이관 및 퀵 발송 대기",
        "엑셀 이관 복구","퀵 배송 접수 복귀","매장 발송 확인",
        "전달 후 변경 요청 기록","묶음 입금 계좌 변경",
        "실제 배송 완료 / 운임 검증"].contains(&action) {
        set(&mut event,"before",before)?;
    }
    if !["엑셀 이관 복구","퀵 배송 접수 복귀","매장 발송 확인"].contains(&action) {
        set(&mut event,"after",after)?;
    }
    if action=="이전 단계 취소" {
        set(&mut event,"reason",json!("입금 기록과 이전 완료 이력은 보존"))?;
    }
    state["workflow"]["events"].as_array_mut().ok_or("업무 이벤트 목록 누락")?.push(event);
    Ok(())
}
fn append_extra_event(state:&mut Value,payload:&Value,id:&str,action:&str,
    ship_ids:&[String],group_id:&str,before:Value,after:Value,actor:&str,reason:&str)
    ->Result<(),String> {
    if find_by_id(field(field(state,"workflow"),"events"),id).is_some() {
        return Err("업무 이벤트 ID가 중복됩니다.".into());
    }
    let mut event=json!({"id":id,"at":required_str(payload,"now")?,
        "actor":actor,"action":action,"shipmentIds":ship_ids,
        "groupId":group_id,"before":before,"reason":reason});
    // The original downgrade event does not supply an "after" argument
    // for confirmation invalidation, only for the stage recheck.
    if action!="입금 승인 재확인 필요" {
        set(&mut event,"after",after)?;
    }
    state["workflow"]["events"].as_array_mut()
        .ok_or("업무 이벤트 목록 누락")?.push(event);
    Ok(())
}
fn invalidate_cancelled_approvals(state:&mut Value,payload:&Value,group_id:&str,affected:&[String])->Result<(),String>{
    let mut invalidations=Vec::new();
    for confirmation in rows(field(&state["workflow"],"confirmations")){
        let confirmation_id=str_field(confirmation,"id");
        let active=affected.iter().filter(|sid|
            rows(field(confirmation,"shipmentIds")).iter().any(|v|v.as_str()==Some(sid.as_str())) &&
            !rows(field(&state["workflow"],"events")).iter().any(|event|
                str_field(event,"action")=="입금 승인 재확인 필요" &&
                field(event,"before")==field(confirmation,"id") &&
                rows(field(event,"shipmentIds")).iter().any(|v|v.as_str()==Some(sid.as_str())))
            ).cloned().collect::<Vec<_>>();
        if !active.is_empty(){invalidations.push((confirmation_id.to_owned(),active));}
    }
    let seed=required_str(payload,"eventId")?;
    for (index,(confirmation_id,ids)) in invalidations.into_iter().enumerate(){
        let event_id=format!("{seed}:undo-approval:{index}");
        append_extra_event(state,payload,&event_id,"입금 승인 재확인 필요",
            &ids,group_id,json!(confirmation_id),Value::Null,"시스템","입금 확인 취소")?;
    }
    Ok(())
}
// The receipt source positions are JavaScript UTF-16 offsets, not Rust byte
// indices. Never slice a Korean address or product expression by byte offset.
fn source_expression(raw:&str, start:&Value, end:&Value)->Option<String>{
    let a=usize::try_from(start.as_u64()?).ok()?;
    let b=usize::try_from(end.as_u64()?).ok()?;
    let units=raw.encode_utf16().collect::<Vec<_>>();
    if a>b || b>units.len(){return None;}
    String::from_utf16(&units[a..b]).ok()
}
fn preserve_confirmed_selections(order:&mut Value)->Result<(),String>{
    let raw=str_field(order,"raw").to_string();
    let recipients=order.get_mut("recipients").and_then(Value::as_array_mut)
        .ok_or("수취인 목록 오류")?;
    for recipient in recipients {
        let items=recipient.get_mut("items").and_then(Value::as_array_mut)
            .ok_or("상품 목록 오류")?;
        for item in items {
            if !flag(item,"manuallyConfirmed") ||
                str_field(item,"productId").is_empty() ||
                str_field(item,"variantId").is_empty() {
                continue;
            }
            let span=rows(field(item,"sources")).iter()
                .find(|source|str_field(source,"field")=="product");
            let Some(span)=span else {continue;};
            let text=str_field(span,"text");
            if text.is_empty() || source_expression(&raw,
                field(span,"start"),field(span,"end")).as_deref()!=Some(text) {
                continue;
            }
            set(item,"selectionEvidence",json!({
                "expression":text,"productId":field(item,"productId"),
                "variantId":field(item,"variantId")
            }))?;
        }
    }
    Ok(())
}
fn ensure_clock(payload:&Value)->Result<(),String>{
    if required_str(payload,"now")?.trim().is_empty(){return Err("현재 시각을 입력하세요.".into());}
    if required_str(payload,"eventId")?.trim().is_empty(){return Err("이벤트 ID를 입력하세요.".into());}
    Ok(())
}
/// Whole-order scope for unshipped Excel queue management. Refuse any
/// already exported/dispatched sibling before changing even one row.
fn queued_order_scope(state:&Value,shipment_id:&str)->Result<(usize,Vec<usize>,Vec<usize>),String>{
    let (si,oi,_)=shipment_indices(state,shipment_id)?;
    let order=&state["orders"][oi];
    if has_value(field(order,"deletedAt")) || str_field(order,"status")=="EXPORTED" ||
        flag(&state["workflow"]["shipments"][si],"legacyArchived"){
        return Err("관리할 주문을 다시 선택하세요.".into());
    }
    let order_id=str_field(order,"id");
    let ships=rows(field(&state["workflow"],"shipments")).iter().enumerate()
        .filter(|(_,s)|str_field(s,"orderId")==order_id&&!flag(s,"legacyArchived"))
        .map(|(i,_)|i).collect::<Vec<_>>();
    let ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id"))
        .collect::<std::collections::HashSet<_>>();
    if ships.iter().any(|i|has_value(field(&state["workflow"]["shipments"][*i],"delivery")) ||
        !str_field(&state["workflow"]["shipments"][*i],"quickDriverPhone").is_empty()) ||
        rows(field(&state["workflow"],"deliveries")).iter().any(|d|ids.contains(str_field(d,"shipmentId"))){
        return Err("이미 발송된 배송 건이 있어 주문 전체를 변경할 수 없습니다.".into());
    }
    let queue=rows(field(&state["workflow"],"queue"));
    let affected=queue.iter().enumerate()
        .filter(|(_,q)|ids.contains(str_field(q,"shipmentId"))&&str_field(q,"status")!="CANCELLED")
        .collect::<Vec<_>>();
    let quick_pending=|s:&Value| flag(s,"transferred") &&
        ((field(s,"quickSnapshot").is_object() && str_field(s,"quickDriverPhone").is_empty()) ||
        (field(s,"fulfillmentSnapshot").is_object() && field(s,"delivery").is_null()));
    if (!quick_pending(&state["workflow"]["shipments"][si]) && !affected.iter().any(|(_,q)|str_field(q,"shipmentId")==shipment_id&&str_field(q,"status")=="QUEUED")) ||
        affected.iter().any(|(_,q)|str_field(q,"status")!="QUEUED") ||
        ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred") &&
            !quick_pending(&state["workflow"]["shipments"][*i]) && !affected.iter().any(|(_,q)|str_field(q,"shipmentId")==str_field(&state["workflow"]["shipments"][*i],"id"))){
        return Err("이미 출력하거나 발송한 배송 건이 있습니다. 대기 중인 주문만 관리할 수 있습니다.".into());
    }
    Ok((oi,ships,affected.into_iter().map(|(i,_)|i).collect()))
}
fn order_charge_total(state:&Value,ids:&[String])->Result<Option<i64>,String>{
    let mut amounts=Vec::with_capacity(ids.len());
    for id in ids{
        let total=shipment_totals(state,id)?;
        let Some(amount)=safe(field(&total,"total"))else{return Ok(None);};
        amounts.push(amount);
    }
    Ok(checked_sum(amounts))
}
/// Explicitly authorized queued-order deletion. Keep structural identities and
/// immutable prior events for integrity, remove ONLY this order's financial
/// allocations/confirmations and tombstone the operational order.
pub(super) fn cancel_queued_order(payload:&Value)->Result<Value,String>{
    let before=req(payload,"state")?;
    let shipment_id=required_str(payload,"shipmentId")?;
    let (oi,ships,queue)=queued_order_scope(before,shipment_id)?;
    cancel_order_scope(payload,before,oi,ships,queue,false,shipment_id)
}
/// Explicit history deletion is a distinct command; the old queue-only
/// route retains its original restrictions.
pub(super) fn cancel_history_order(payload:&Value)->Result<Value,String>{
    let before=req(payload,"state")?;
    let order_id=required_str(field(payload,"value"),"orderId")?;
    let oi=rows(field(before,"orders")).iter().position(|o|
        str_field(o,"id")==order_id&&!has_value(field(o,"deletedAt")))
        .ok_or("삭제할 주문을 다시 확인하세요.")?;
    let ships=rows(field(&before["workflow"],"shipments")).iter().enumerate()
        .filter(|(_,s)|str_field(s,"orderId")==order_id)
        .map(|(i,_)|i).collect::<Vec<_>>();
    let ids=ships.iter().map(|i|str_field(&before["workflow"]["shipments"][*i],"id"))
        .collect::<std::collections::HashSet<_>>();
    let queue=rows(field(&before["workflow"],"queue")).iter().enumerate()
        .filter(|(_,q)|ids.contains(str_field(q,"shipmentId"))&&str_field(q,"status")!="CANCELLED")
        .map(|(i,_)|i).collect::<Vec<_>>();
    let shipment_id=ships.first().map(|i|str_field(&before["workflow"]["shipments"][*i],"id")).unwrap_or("");
    cancel_order_scope(payload,before,oi,ships,queue,true,shipment_id)
}
fn cancel_order_scope(payload:&Value,before:&Value,oi:usize,ships:Vec<usize>,queue:Vec<usize>,
    history:bool,shipment_id:&str)->Result<Value,String>{
    let mut state=before.clone();
    if history&&state["workflow"].is_null(){
        set(&mut state,"workflow",json!({"sources":[],"groups":[],"shipments":[],"payments":[],
            "confirmations":[],"queue":[],"events":[],"deliveries":[],"changeRequests":[]}))?;
    }
    let order_id=str_field(&state["orders"][oi],"id").to_owned();
    let retail=str_field(&state["orders"][oi],"orderType")=="RETAIL";
    let group_id=ships.iter().find_map(|i|{
        let s=&state["workflow"]["shipments"][*i];
        (str_field(s,"id")==shipment_id).then(||str_field(s,"groupId").to_owned())
    }).unwrap_or_default();
    let ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id").to_owned())
        .collect::<Vec<_>>();
    let belongs=|id:&str|ids.iter().any(|x|x==id);
    let now=required_str(payload,"now")?;
    for i in queue{set(&mut state["workflow"]["queue"][i],"status",json!("CANCELLED"))?;}
    for i in ships{
        let ship=&mut state["workflow"]["shipments"][i];
        set(ship,"legacyArchived",json!(true))?;
        if history{
            set(ship,"tracking",json!({}))?;
            if let Some(map)=ship.as_object_mut(){for key in ["quickDriverPhone","quickDriverPhoneUpdatedAt","quickDispatchedAt"]{map.remove(key);}}
            if ship.get("delivery").is_some(){set(ship,"delivery",Value::Null)?;}
        }
        if !retail{
            set(ship,"transferred",json!(false))?;
            stages::reset(ship,0)?;
            set(ship,"legacyApproval",json!(false))?;
        }
    }
    let mut payments=Vec::new();
    for old in rows(field(&before["workflow"],"payments")){
        let removed=rows(field(old,"allocations")).iter().filter(|a|belongs(str_field(a,"shipmentId"))).collect::<Vec<_>>();
        if removed.is_empty(){payments.push(old.clone());continue;}
        let sum=checked_sum(removed.iter().map(|a|safe(field(a,"amount")).ok_or("입금 배분 금액 오류")).collect::<Result<Vec<_>,_>>()?)
            .ok_or("입금 배분 금액 오류")?;
        let amount=safe(field(old,"amount")).and_then(|n|n.checked_sub(sum))
            .filter(|n|*n>=0).ok_or("입금액 오류")?;
        let allocations=rows(field(old,"allocations")).iter().filter(|a|!belongs(str_field(a,"shipmentId"))).cloned().collect::<Vec<_>>();
        if amount==0&&allocations.is_empty(){continue;}
        let mut payment=old.clone();
        set(&mut payment,"amount",json!(amount))?;
        set(&mut payment,"allocations",json!(allocations))?;
        payments.push(payment);
    }
    let mut confirmations=Vec::new();
    for old in rows(field(&before["workflow"],"confirmations")){
        let previous=rows(field(old,"shipmentIds"));
        if !previous.iter().any(|id|id.as_str().is_some_and(belongs)){confirmations.push(old.clone());continue;}
        let surviving=previous.iter().filter_map(Value::as_str).filter(|id|!belongs(id)).collect::<Vec<_>>();
        if surviving.is_empty(){continue;}
        let mut next=old.clone();
        let amounts=surviving.iter().map(|id|((*id).to_owned(),field(field(old,"amounts"),id).as_i64().map_or(json!(0),|n|json!(n))))
            .collect::<serde_json::Map<String,Value>>();
        let amount=checked_sum(amounts.values().filter_map(safe)).ok_or("입금 확인 금액 오류")?;
        let allocations=rows(field(old,"allocations")).iter().filter(|a|surviving.contains(&str_field(a,"shipmentId"))).cloned().collect::<Vec<_>>();
        set(&mut next,"shipmentIds",json!(surviving))?;
        set(&mut next,"amounts",Value::Object(amounts))?;
        set(&mut next,"amount",json!(amount))?;
        set(&mut next,"allocations",json!(allocations))?;
        confirmations.push(next);
    }
    set(&mut state["workflow"],"payments",json!(payments))?;
    set(&mut state["workflow"],"confirmations",json!(confirmations))?;
    set(&mut state["orders"][oi],"deletedAt",json!(now))?;
    if let Some(legacy)=state.get_mut("queue").and_then(Value::as_array_mut){
        legacy.retain(|id|id.as_str()!=Some(order_id.as_str()));
    }
    if history{
        if let Some(deliveries)=state["workflow"].get_mut("deliveries").and_then(Value::as_array_mut){
            deliveries.retain(|d|!belongs(str_field(d,"shipmentId")));
        }
    }
    append_event(&mut state,payload,if history{"주문 내역 삭제"}else{"대기 주문 삭제"},&ids,json!({"orderId":order_id,"shipmentId":shipment_id}),Value::Null,&group_id)?;
    Ok(json!({"state":state,"deleted":true}))
}
/// The only exception to immutable payment records: reproduce the exact
/// dedicated deletion from the prior snapshot. No arbitrary payment edits.
pub(super) fn exact_queued_order_deletion(before:&Value,next:&Value)->bool{
    let old=rows(field(&before["workflow"],"events"));
    let new=rows(field(&next["workflow"],"events"));
    if new.len()!=old.len()+1||!new.starts_with(old){return false;}
    let event=&new[old.len()];
    if str_field(event,"action")!="대기 주문 삭제"{return false;}
    let request=json!({"state":before,"shipmentId":field(field(event,"before"),"shipmentId"),
        "eventId":field(event,"id"),"now":field(event,"at"),"actor":field(event,"actor")});
    cancel_queued_order(&request).is_ok_and(|expected|
        field(&expected["state"],"workflow")==field(next,"workflow") &&
        field(&expected["state"],"orders")==field(next,"orders") &&
        field(&expected["state"],"queue")==field(next,"queue"))
}
/// Verify the complete deterministic deletion, not merely an event label.
pub(super) fn exact_history_order_deletion(before:&Value,next:&Value)->bool{
    let old=rows(field(&before["workflow"],"events"));
    let new=rows(field(&next["workflow"],"events"));
    if new.len()!=old.len()+1||!new.starts_with(old){return false;}
    let event=&new[old.len()];
    if str_field(event,"action")!="주문 내역 삭제"{return false;}
    let request=json!({"state":before,"value":{"orderId":field(field(event,"before"),"orderId")},
        "eventId":field(event,"id"),"now":field(event,"at"),"actor":field(event,"actor")});
    cancel_history_order(&request).is_ok_and(|expected|
        field(&expected["state"],"workflow")==field(next,"workflow") &&
        field(&expected["state"],"orders")==field(next,"orders") &&
        field(&expected["state"],"queue")==field(next,"queue"))
}
fn restore_queued_order(state:&mut Value,payload:&Value)->Result<(),String>{
    let id=required_str(payload,"shipmentId")?;
    let (oi,ships,queue)=queued_order_scope(state,id)?;
    if str_field(&state["orders"][oi],"orderType")=="RETAIL" &&
        !super::direct_shipment_policy::enabled(&state["orders"][oi]){
        return Err("이전 방식의 소매 주문은 접수 화면으로 되돌릴 수 없습니다.".into());
    }
    let ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id").to_owned()).collect::<Vec<_>>();
    let group_id=ships.iter().find_map(|i|{
        let s=&state["workflow"]["shipments"][*i];
        (str_field(s,"id")==id).then(||str_field(s,"groupId").to_owned())
    }).ok_or("배송 묶음을 확인하세요.")?;
    let total=order_charge_total(state,&ids)?;
    let order_id=str_field(&state["orders"][oi],"id").to_owned();
    for i in queue{set(&mut state["workflow"]["queue"][i],"status",json!("CANCELLED"))?;}
    for i in ships{
        let ship=&mut state["workflow"]["shipments"][i];
        set(ship,"transferred",json!(false))?;
        if let Some(map)=ship.as_object_mut(){map.remove("quickSnapshot");map.remove("fulfillmentSnapshot");}
    }
    append_event(state,payload,"접수 화면으로 되돌리기",&ids,
        json!({"orderId":order_id,"total":total}),Value::Null,&group_id)
}
fn compare_returned_order_amount(state:&mut Value,payload:&Value,group_id:&str,ship_ids:&[String])->Result<(),String>{
    let order_ids=rows(field(&state["workflow"],"shipments")).iter()
        .filter(|s|ship_ids.iter().any(|id|id==str_field(s,"id")))
        .map(|s|str_field(s,"orderId").to_owned()).collect::<std::collections::BTreeSet<_>>();
    for order_id in order_ids{
        let ships=rows(field(&state["workflow"],"shipments")).iter()
            .filter(|s|str_field(s,"orderId")==order_id&&!flag(s,"legacyArchived"))
            .collect::<Vec<_>>();
        if ships.is_empty()||ships.iter().any(|s|!stages::read(s)[1]){continue;}
        let ids=ships.iter().map(|s|str_field(s,"id").to_owned()).collect::<Vec<_>>();
        let events=rows(field(&state["workflow"],"events"));
        let Some(baseline)=events.iter().rev().find(|e|
            str_field(e,"action")=="접수 화면으로 되돌리기"&&str_field(field(e,"before"),"orderId")==order_id)
        else{continue;};
        let Some(before)=safe(field(field(baseline,"before"),"total"))else{continue;};
        let basis=str_field(baseline,"id").to_owned();
        let Some(after)=order_charge_total(state,&ids)?else{continue;};
        let last=events.iter().rev().find(|e|
            matches!(str_field(e,"action"),"주문 금액 변경 안내"|"주문 금액 확인")&&str_field(e,"reason")==basis);
        if last.map_or(before==after,|e|field(e,"after").as_i64()==Some(after)){continue;}
        let event_id=format!("{}:amount:{}",required_str(payload,"eventId")?,order_id);
        let action=if before==after{"주문 금액 확인"}else{"주문 금액 변경 안내"};
        append_extra_event(state,payload,&event_id,action,&ids,group_id,
            json!(before),json!(after),super::terminology::UNASSIGNED_ACTOR,&basis)?;
    }
    Ok(())
}

// The original audited freight input path is shared with the first quick dispatch.
fn record_actual_freight(state:&mut Value,payload:&Value,explicit:bool)->Result<bool,String>{
    let ship_id=required_str(payload,"shipmentId")?;
    let origin=required_str(payload,"origin")?;
    let (si,oi,ri)=shipment_indices(state,ship_id)?;
    let ship=&state["workflow"]["shipments"][si];
    let handover=field(ship,"fulfillmentSnapshot").is_object();
    let frozen_origin=matches!(str_field(field(field(ship,"fulfillmentSnapshot"),"dispatchModes"),origin),"DIRECT"|"REQUEST");
    if handover && (!flag(ship,"transferred")||flag(ship,"legacyArchived")||
        has_value(field(&state["orders"][oi],"deletedAt"))||!frozen_origin){
        return Err("인계 대상과 출고지를 확인하세요.".into());
    }
    if !frozen_origin && !super::shipping::registered_dispatch_location(state,origin) &&
        !rows(field(&state["workflow"],"queue")).iter().any(|q|
            str_field(q,"shipmentId")==ship_id&&str_field(q,"origin")==origin&&
            str_field(q,"status")=="STORE_SENT"&&super::shipping::queue_dispatch_mode(q)==Some("DIRECT")){
        return Err("등록된 출고지를 확인하세요.".into());
    }
    let value=req(payload,"value")?;
    if !value.is_null() && safe(value).is_none() {
        return Err("발생 운임은 0 이상의 원 단위 정수로 입력하세요.".into());
    }
    if !row_origins(&state["orders"][oi]["recipients"][ri]).contains(&origin) {
        return Err("출고지와 배송 건을 확인하세요.".into());
    }
    let ship=&state["workflow"]["shipments"][si];
    let group_id=str_field(ship,"groupId").to_string();
    let before=if ship.get("actualFreight").and_then(|v|v.get(origin)).is_some() {
        field(field(ship,"actualFreight"),origin).clone()
    } else if matches!(origin,"FACTORY"|"STORE") {
        field(&state["orders"][oi]["recipients"][ri],"actualFreight").clone()
    } else {Value::Null};
    if before==*value && (!(explicit||handover) || ship.get("actualFreight").and_then(|v|v.get(origin)).is_some()){return Ok(false);}
    if !state["workflow"]["shipments"][si]["actualFreight"].is_object() {
        set(&mut state["workflow"]["shipments"][si],"actualFreight",json!({}))?;
    }
    set(&mut state["workflow"]["shipments"][si]["actualFreight"],origin,value.clone())?;
    let mut state=state;
    append_event(&mut state,payload,"실제 출고 운임 입력",&[ship_id.to_string()],
        before,json!({"origin":origin,"amount":value}),&group_id)?;
    Ok(true)

}

pub(super) fn apply(payload:&Value)->Result<Value,String> {
    ensure_clock(payload)?;
    let action=required_str(payload,"action")?;
    let mut state=req(payload,"state")?.clone();
    // All original workflow mutations except the three direct-clone
    // operations first run reconcileWorkflow(input). Keep that transition
    // inside this pure Rust entry point: without it, recipientSnapshot,
    // infoSignature and tariff revisions can remain stale between actions.
    // Any reconcile-created audit IDs are caller-injected independently of
    // the action's own eventId, preserving the original chronology.
    if payload.get("reconcileEventIds").is_some() &&
        !["record_actual_freight","mark_store_sent","record_change_request"]
            .contains(&action) {
        let reconciled=super::reconciliation::reconcile(&json!({
            "state":state,"now":required_str(payload,"now")?,
            "eventIds":field(payload,"reconcileEventIds")
        }))?;
        state=field(&reconciled,"state").clone();
    }
    match action {
        "delete_queued_order"=>cancel_queued_order(payload),
        "delete_history_order"=>cancel_history_order(payload),
        "restore_queued_order"=>{
            restore_queued_order(&mut state,payload)?;
            Ok(json!({"state":state,"restored":true}))
        }
        "approve_renotice"|"cancel_renotice_approval"=>{
            let group_id=required_str(payload,"groupId")?;
            let (_,ships)=group_indices(&state,group_id)?;
            if ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred")){
                return Err("이미 엑셀 관리 목록으로 이관한 배송 건입니다.".into());
            }
            let basis=super::workflow_issues::renotice_approval_basis(&state,group_id)?
                .ok_or("현재 확정된 재안내 대상이 없습니다.")?;
            if field(payload,"approvalBasis")!=&basis{
                return Err("청구 정보가 변경되었습니다. 최신 정보를 확인하세요.".into());
            }
            let approved=super::workflow_issues::renotice_approved(&state,group_id)?;
            if approved!=(action=="cancel_renotice_approval"){
                return Err("재안내 승인 상태가 변경되었습니다.".into());
            }
            let ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id").to_owned())
                .collect::<Vec<_>>();
            append_event(&mut state,payload,if approved{"재안내 사용자 승인 취소"}else{"재안내 사용자 승인"},
                &ids,Value::Null,basis,group_id)?;
            Ok(json!({"state":state}))
        }
        "advance_group" => {
            let id=required_str(payload,"groupId")?;
            let (gi,ships)=group_indices(&state,id)?;
            if ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred")) {
                return Err("이미 엑셀 관리 목록으로 이관한 배송 건입니다.".into());
            }
            let step=group_step(&state,id)?;
            let first=&state["workflow"]["shipments"][ships[0]];
            let (_,direct_oi,_)=shipment_indices(&state,str_field(first,"id"))?;
            let direct=super::sales_channel_decision::legacy_direct_payment(&state,&state["orders"][direct_oi]);
            let notice=super::workflow_issues::notice_pending(&state,id)?;
            if (step>=4 || (direct && step>=2)) && !notice {return Err("처리완료 버튼으로 이관하세요.".into());}
            let next=if notice && step>=2 {3} else {step+1};
            let issues=stage_issues(&state,id,next)?;
            let blocking:Vec<String>=if notice && next==3 {
                issues.into_iter().filter(|s|!s.contains("변경된 금액 / 계좌 재안내 필요")).collect()
            } else {issues};
            if !blocking.is_empty(){return Err(blocking.join("\n"));}
            let first=&state["workflow"]["shipments"][ships[0]];
            let (_,oi,_)=shipment_indices(&state,str_field(first,"id"))?;
            if str_field(&state["orders"][oi],"orderType")=="RETAIL" && !direct &&
                !super::sales_channel_decision::is_current_order(&state,&state["orders"][oi]) {
                return Err("이전 방식의 소매 주문은 전용 작성 화면에서 접수하세요.".into());
            }
            let now=required_str(payload,"now")?.to_string();
            let actor=if str_field(payload,"actor").trim().is_empty() {
                super::terminology::UNASSIGNED_ACTOR.to_string()
            } else {str_field(payload,"actor").to_string()};
            let mut client=party(&state,&state["orders"][oi])
                .ok_or_else(||"거래처 정보를 확인하세요.".to_string())?.clone();
            let payment=super::sales_channel_decision::payment_method(&state,&state["orders"][oi],&client)?.to_owned();
            let mut notices:Option<Value>=None;
            let stage_ships=if next==3{bank_notice_indices(&state,id)?.1}else{ships.clone()};
            if stage_ships.is_empty(){return Err("결제 확인 상태를 다시 확인하세요.".into());}
            if next==3 && notice{
                super::reconciliation::invalidate_notice_approvals(&mut state,payload,&stage_ships)?;
            }
            if next==3 {
                let group=&state["workflow"]["groups"][gi];
                let account=account_for(&state,group,&state["orders"][oi],&client)
                    .ok_or_else(||"등록된 계좌를 선택하세요.".to_string())?.clone();
                let notice_id=required_str(payload,"noticeId")?;
                // The Rust output engine renders this frozen text before
                // invoking rules. Keep the pure rules crate independent of
                // the output crate for isolated TS/Rust differential tests.
                let payment_message=required_str(payload,"paymentMessage")?;
                let mut amounts=serde_json::Map::new();
                for si in &stage_ships {
                    let id=str_field(&state["workflow"]["shipments"][*si],"id");
                    let amount=safe(field(&shipment_totals(&state,id)?,"total"))
                        .ok_or("청구액 미확정")?;
                    amounts.insert(id.to_string(),json!(amount));
                }
                let total=checked_sum(amounts.values().filter_map(safe))
                    .ok_or("금액 합계를 확인하세요.")?;
                notices=Some(json!({"id":notice_id,"at":now,"actor":actor,
                    "shipmentIds":stage_ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id"))
                        .collect::<Vec<_>>(),
                    "amounts":Value::Object(amounts),"total":total,"account":account,
                    "message":payment_message}));
            }
            if next==1 && field(&state["orders"][oi],"receptionVersion").as_i64()==Some(1)
                && !has_value(field(&state["orders"][oi],"confirmedAt")) {
                // First confirmation and validation use the same projection.
                // The caller cannot supply a separate sender decision.
                let mut selected_order=state["orders"][oi].clone();
                if let Some(row)=client.as_object_mut(){row.remove("defaultBusinessId");}
                capture_order_directory(&state,&mut selected_order,&client)?;
                if str_field(&selected_order,"orderType")=="RETAIL"{
                    if let Some(company)=super::reconciliation::directory_company_party(&state,&selected_order){
                        client=company;
                        set(&mut selected_order,"clientSnapshot",client.clone())?;
                    }
                }
                super::reconciliation::validate_client_sender(&state,&selected_order,&client)?;
                let channel_terms=super::sales_channel_decision::confirmation_terms(&state,&selected_order,&client)?;
                if channel_terms.is_some(){
                    set(&mut client,"payment",json!(payment))?;
                    if payment=="PREPAID"&&channel_terms.as_ref().is_some_and(|p|p["transactionType"]=="B2C"){
                        set(&mut client,"shippingFeeExcluded",json!(false))?;
                    }
                }
                state["orders"][oi]=selected_order;
                let sender=super::reconciliation::sender_for_confirmation(
                    &state,&state["orders"][oi]);
                let delivery_senders=super::reconciliation::delivery_sender_snapshots(&state,&state["orders"][oi]);
                let order=&mut state["orders"][oi];
                if let Some(snapshots)=delivery_senders{
                    set(order,"senderSnapshotsByRecipient",snapshots)?;
                }else if let Some(map)=order.as_object_mut(){
                    map.remove("senderSnapshotsByRecipient");
                }
                // Preserve the explicit staff-to-source product selection
                // before capturing the immutable first-receipt snapshot.
                preserve_confirmed_selections(order)?;
                set(order,"confirmedAt",json!(now))?;
                set(order,"createdAt",json!(now))?;
                let receipt_original=field(order,"raw").clone();
                let receipt_client_id=field(order,"clientId").clone();
                let receipt=json!({"original":receipt_original,
                    "at":now,"actor":actor,"clientId":receipt_client_id,"legacy":false});
                set(order,"receipt",receipt)?;
                set(order,"clientSnapshot",client.clone())?;
                set(order,"senderSnapshot",sender)?;
                set(order,"pricesLocked",json!(true))?;
                set(order,"status",json!("STATEMENT"))?;
                // Transfer the optional first-analysis evidence into the
                // immutable snapshot only. Do not duplicate it in live order
                // fields and do not require it for legacy/direct receipts.
                let baseline=order.as_object_mut().ok_or("주문 JSON 형식 오류")?
                    .remove("recognitionBaseline");
                let mut data=order.clone();
                data.as_object_mut().ok_or("주문 JSON 형식 오류")?.remove("confirmationSnapshot");
                let mut snapshot=json!({"at":now,"raw":field(order,"raw"),"client":client,
                    "recipients":field(order,"recipients"),"data":data});
                if let Some(terms)=channel_terms{snapshot["salesChannelTerms"]=terms;}
                if let Some(baseline)=baseline.filter(|v|
                    v["schemaVersion"]==1 && v["initialAnalysis"]["recipients"].is_array()
                    && v["initialAnalysis"]["candidates"].is_array()){
                    snapshot["recognitionBaseline"]=baseline;
                }
                set(order,"confirmationSnapshot",snapshot)?;
            }
            if let Some(notice_value)=notices {
                state["workflow"]["groups"][gi]["notices"].as_array_mut()
                    .ok_or("안내 이력 누락")?.push(notice_value);
                set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(false))?;
            }
            let external_approval=next==4&&external_payment_covered(&state,id)?;
            let ship_ids=stage_ships.iter().filter(|i|
                !external_approval||!stages::read(&state["workflow"]["shipments"][**i])[3])
                .map(|i|str_field(&state["workflow"]["shipments"][*i],"id").to_string()).collect::<Vec<_>>();
            for si in &stage_ships {
                // Only repeat a stage whose own approval is missing. Notice
                // renewal is a group-level operation and always refreshes 3.
                if stages::read(&state["workflow"]["shipments"][*si])[(next-1) as usize] && next!=3{
                    continue;
                }
                // advanceGroup resolves rechecks when the new step reaches
                // their original fromStage. It does not erase audit history.
                if let Some(rechecks)=state["workflow"]["shipments"][*si].get_mut("rechecks")
                    .and_then(Value::as_array_mut) {
                    for record in rechecks {
                        if !has_value(field(record,"resolvedAt")) &&
                            field(record,"fromStage").as_i64().is_some_and(|n|next>=n){
                            set(record,"resolvedAt",json!(now))?;
                        }
                    }
                }
                let ship_id=str_field(&state["workflow"]["shipments"][*si],"id").to_string();
                let (_index,oi,ri)=shipment_indices(&state,&ship_id)?;
                if next==1 {
                    let sender=super::reconciliation::sender_for_recipient(&state,&state["orders"][oi],&state["orders"][oi]["recipients"][ri]);
                    set(&mut state["workflow"]["shipments"][*si],"sender",sender)?;
                }
                if next==2 {
                    let order=&state["orders"][oi];
                    let recommendation=super::shipping::recommend_for_recipient(order,&state,&order["recipients"][ri])?;
                    let version=field(&state["workflow"]["shipments"][*si],"freightVersion").clone();
                    let basis_current=version==*field(&recommendation,"version");
                    // Confirmation freezes the current shipment charges via
                    // stage validity; it does not create manual overrides.
                    set(&mut state["workflow"]["shipments"][*si],"confirmedFreightVersion",version)?;
                    if basis_current {
                        let epoch=field(field(&state,"shipping"),"epoch").as_i64().unwrap_or(1);
                        let applied=rows(field(&recommendation,"bundles")).iter().map(|bundle|
                            json!({"origin":field(bundle,"origin"),
                                "key":field(bundle,"key"),
                                "dispatchBasis":field(bundle,"dispatchBasis"),
                                "versions":field(bundle,"versions"),
                                "description":field(bundle,"description")}))
                            .collect::<Vec<_>>();
                        set(&mut state["workflow"]["shipments"][*si],"appliedEpoch",json!(epoch))?;
                        set(&mut state["workflow"]["shipments"][*si],"appliedBundles",json!(applied))?;
                    }
                }
                if next==3 {
                    // Shipment signatures differ by recipient, freight and VAT.
                    // Compute each using the Rust equivalent of TS billing(),
                    // never reuse one group's signature across all recipients.
                    let signature=super::reconciliation::billing(&state,*si)?;
                    set(&mut state["workflow"]["shipments"][*si],
                        "billingSignature",json!(signature))?;
                }
                if stages::complete(&mut state["workflow"]["shipments"][*si],next)? || next==3 {
                    set(&mut state["workflow"]["shipments"][*si]["completedAt"],
                        &next.to_string(),json!(now))?;
                }
                let effective=field(&state["workflow"]["shipments"][*si],"step").as_i64().unwrap_or(0);
                if let Some(rechecks)=state["workflow"]["shipments"][*si].get_mut("rechecks").and_then(Value::as_array_mut){
                    for record in rechecks{
                        if !has_value(field(record,"resolvedAt"))&&
                            field(record,"fromStage").as_i64().is_some_and(|n|effective>=n){
                            set(record,"resolvedAt",json!(now))?;
                        }
                    }
                }
            }
            let label=match next {1=>"주문 확인 완료",2=>"운임 적용",
                3=>"계좌 안내 완료",4=>if payment=="POSTPAID" {"후불 출고 승인"}
                    else if external_approval{"외부 결제 확인 완료"}
                    else {"입금 확인 완료"}, _=>return Err("잘못된 진행 단계".into())};
            append_event(&mut state,payload,label,&ship_ids,json!(step),json!(next),id)?;
            if next==2 && !direct{compare_returned_order_amount(&mut state,payload,id,&ship_ids)?;}
            let effective=group_step(&state,id)?;
            Ok(json!({"state":state,"step":effective}))
        }
        "undo_group" => {
            let id=required_str(payload,"groupId")?;
            let (gi,ships)=group_indices(&state,id)?;
            if ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred")) {
                return Err("엑셀 관리 목록에서 이관 복구를 먼저 진행하세요.".into());
            }
            // Prefix progress may be zero even when another shipment or an
            // independent later approval remains valid. Undo the highest
            // valid approval first so those edit locks can always be released.
            let step=ships.iter().filter_map(|i|stages::read(&state["workflow"]["shipments"][*i])
                .iter().rposition(|done|*done).map(|i|i as i64+1)).max().unwrap_or(0);
            if step==0 {return Err("첫 단계입니다.".into());}
            let ships=ships.into_iter().filter(|i|stages::read(&state["workflow"]["shipments"][*i])
                [(step-1) as usize]).collect::<Vec<_>>();
            let mut external_undo=std::collections::HashSet::new();
            if step==4{
                for si in &ships{
                    let sid=str_field(&state["workflow"]["shipments"][*si],"id");
                    if rows(field(&state["workflow"],"confirmations")).iter().any(|c|
                        flag(c,"externalPayment")&&active_confirmation_for(&state,c,sid)){
                        external_undo.insert(*si);
                    }
                }
            }
            if step==4 {
                // Preserve the original approval as historical evidence.
                // Existing billing/settlement rules already exclude an
                // approval for each shipment named by an invalidation event.
                let affected=ships.iter().map(|i|
                    str_field(&state["workflow"]["shipments"][*i],"id").to_string())
                    .collect::<Vec<_>>();
                invalidate_cancelled_approvals(&mut state,payload,id,&affected)?;
            }
            if step==3{
                super::reconciliation::invalidate_notice_approvals(&mut state,payload,&ships)?;
            }else{
                for si in &ships{
                    let ship=&mut state["workflow"]["shipments"][*si];
                    let mut validity=stages::read(ship);
                    validity[(step-1) as usize]=false;
                    // Stage three was not a bank notice; undo it together
                    // with the account-free confirmation.
                    if external_undo.contains(si){validity[2]=false;}
                    stages::write(ship,validity)?;
                    if step==4{set(ship,"legacyApproval",json!(false))?;}
                }
            }
            if step==3 && !rows(field(&state["workflow"]["groups"][gi],"notices")).is_empty() {
                set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(true))?;
            }
            let ship_ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id").to_string()).collect::<Vec<_>>();
            append_event(&mut state,payload,"이전 단계 취소",&ship_ids,
                json!(step),json!(if external_undo.is_empty(){step-1}else{2}),id)?;
            let current=group_step(&state,id)?;
            Ok(json!({"state":state,"step":current}))
        }
        "set_shipment_freight" => {
            let ship_id=required_str(payload,"shipmentId")?;
            let origin=required_str(payload,"origin")?;
            if !super::shipping::registered_dispatch_location(&state,origin) {
                return Err("등록된 출고지를 확인하세요.".into());
            }
            let has_applied=payload.get("appliedCharge").is_some();
            let has_legacy_value=payload.get("value").is_some();
            let has_amount=has_applied||has_legacy_value;
            let requested_code=payload.get("freightCode");
            let requested_remote=payload.get("remoteChecked");
            let requested_quick=payload.get("quickDelivery").map(|v|v.as_bool().ok_or("퀵 배송 선택값 오류")).transpose()?;
            let requested_method=payload.get("fulfillmentMethod").map(|v|v.as_str().ok_or("상품 인계 방식 선택값 오류")).transpose()?;
            if requested_method.is_some()&&requested_quick.is_some(){return Err("상품 인계 방식은 하나만 선택하세요.".into());}
            if !has_amount && requested_code.is_none() && requested_remote.is_none() && requested_quick.is_none()&&requested_method.is_none(){
                return Err("변경할 운임 정보가 없습니다.".into());
            }
            if let Some(code)=requested_code {
                if !matches!(code.as_str(),Some("010"|"020")){
                    return Err("운임 구분은 선불 또는 착불을 선택하세요.".into());
                }
            }
            if requested_remote.is_some() && requested_remote.and_then(Value::as_bool).is_none(){
                return Err("도서/산간 선택값이 올바르지 않습니다.".into());
            }
            if has_applied {
                if super::manual_amount(&payload["appliedCharge"])?
                    .is_some_and(|n|n>99_999){
                    return Err("적용 운임은 0~99,999원의 정수로 입력하세요.".into());
                }
            }else if has_legacy_value{
                super::manual_amount(&payload["value"])?;
            }
            let (si,oi,ri)=shipment_indices(&state,ship_id)?;
            if flag(&state["workflow"]["shipments"][si],"transferred") {
                return Err("수정할 배송 건을 확인하세요.".into());
            }
            if !row_origins(&state["orders"][oi]["recipients"][ri]).contains(&origin) {
                return Err("이 배송 건의 출고지가 아닙니다.".into());
            }
            if !super::order_edit::direct_edit_allowed(&state,&state["orders"][oi],
                Some(str_field(&state["workflow"]["shipments"][si],"recipientId"))){
                return Err("운임 확인을 취소한 뒤 운임을 수정하세요.".into());
            }
            let group_id=str_field(&state["workflow"]["shipments"][si],"groupId").to_string();
            let old_stages=stages::read(&state["workflow"]["shipments"][si]);
            let old_step=old_stages.iter().rposition(|done|*done).map_or(0,|i|i as i64+1);
            let previous=json!({
                "origin":origin,
                "value":field(&state["workflow"]["shipments"][si]["charges"],origin),
                "freightCode":field(&state["orders"][oi]["recipients"][ri],"freightCode"),
                "remoteDelivery":field(&state["orders"][oi]["recipients"][ri],"remoteDelivery"),
                "shippingCharges":field(&state["orders"][oi]["recipients"][ri],"shippingCharges"),
                "chargeMode":field(&state["workflow"]["shipments"][si],"chargeMode"),
                "quickDelivery":field(&state["orders"][oi]["recipients"][ri],"quickDelivery"),
                "fulfillmentMethod":field(&state["orders"][oi]["recipients"][ri],"fulfillmentMethod")
            });
            let prior_freight=freight_effect(&state["workflow"]["shipments"][si],
                &state["orders"][oi]["recipients"][ri],&state["orders"][oi]);
            let mut recipient=state["orders"][oi]["recipients"][ri].clone();
            let order=&state["orders"][oi];
            let client=party(&state,order).unwrap_or(&Value::Null);
            let terms=super::sales_channel_decision::current_order_terms(&state,order,client)?;
            let mut method_changed=false;
            if let Some(method)=requested_method{
                let (_,methods,_)=terms.as_ref().ok_or("판매 경로를 확인하세요.")?;
                method_changed=super::set_fulfillment_method(&mut recipient,methods,method)?;
            }
            let next_quick=requested_quick.unwrap_or_else(||flag(&recipient,"quickDelivery"));
            let actual=terms.as_ref().map(|(_,methods,_)|methods.actual_with_quick(&recipient,next_quick)).transpose()?;
            let nonparcel=actual.is_some_and(|method|method!="PARCEL");
            if nonparcel&&requested_remote.is_some(){
                return Err("택배가 아닌 인계 방식에는 도서/산간 운임을 적용하지 않습니다.".into());
            }
            if let Some(quick)=requested_quick{
                if terms.as_ref().is_some_and(|(_,methods,_)|
                    !methods.is_legacy_pair()&&actual.is_some_and(|method|(method=="QUICK")!=quick)){
                    return Err("판매 경로에 지정된 상품 인계 방식은 운임 편집에서 변경할 수 없습니다.".into());
                }
            }
            if let Some(code)=requested_code {
                if actual==Some(super::sales_channel_policy::DIRECT_HANDOVER)&&code=="020"{
                    return Err("직접 인계에는 착불 운임을 적용할 수 없습니다.".into());
                }
                set(&mut recipient,"freightCode",code.clone())?;
            }
            if let Some(checked)=requested_remote {
                let remote_delivery=json!({
                    "address":field(&recipient,"address"),
                    "checked":checked,
                    "manual":true
                });
                set(&mut recipient,"remoteDelivery",remote_delivery)?;
            }
            let mut shipment=state["workflow"]["shipments"][si].clone();
            if let Some(quick)=requested_quick{
                if quick!=flag(&recipient,"quickDelivery"){
                    super::set_quick_delivery(&mut recipient,quick)?;
                    method_changed=true;
                }
            }
            if method_changed{
                    let recommendation=super::shipping::recommend_for_recipient(&state["orders"][oi],&state,&recipient)?;
                    let charges=row_origins(&recipient).into_iter().map(|origin|
                        (origin.to_owned(),super::shipping::base_recommendation(&recommendation,origin)))
                        .collect::<serde_json::Map<String,Value>>();
                    set(&mut shipment,"charges",Value::Object(charges))?;
                    set(&mut shipment,"chargeMode",json!("AUTO"))?;
                    set(&mut shipment,"freightVersion",field(&recommendation,"version").clone())?;
            }
            if has_amount {
                let base_value=if has_applied {
                    if str_field(&recipient,"freightCode")=="020" && !flag(&recipient,"quickDelivery"){
                        return Err("착불 운임은 직접 수정할 수 없습니다.".into());
                    }
                    let order=state["orders"][oi].clone();
                    let normalized=if nonparcel{json!({"baseCharge":payload["appliedCharge"]})}
                        else{super::remote_delivery::normalize_applied_input(&json!({
                            "recipient":recipient,"shipment":shipment,"order":order,
                            "appliedCharge":payload["appliedCharge"]
                        }))?};
                    field(&normalized,"baseCharge").clone()
                }else{
                    field(payload,"value").clone()
                };
                let mut charges=field(&shipment,"charges").clone();
                if !charges.is_object(){charges=json!({});}
                let mut overrides=field(&recipient,"shippingCharges").clone();
                if !overrides.is_object(){
                    // Old MANUAL records may not carry a separate override map.
                    // Preserve known legacy amounts, not automatic charges.
                    overrides=if str_field(&shipment,"chargeMode")=="MANUAL"{
                        charges.clone()
                    }else{json!({})};
                }
                let manual=super::manual_amount(&base_value)?;
                set(&mut overrides,origin,json!(manual))?;
                let effective=if let Some(amount)=manual{json!(amount)}else{
                    let recommendation=super::shipping::recommend_for_recipient(&state["orders"][oi],&state,&recipient)?;
                    set(&mut shipment,"freightVersion",field(&recommendation,"version").clone())?;
                    super::shipping::base_recommendation(&recommendation,origin)
                };
                set(&mut charges,origin,effective)?;
                set(&mut shipment,"charges",charges)?;
                set(&mut recipient,"shippingCharges",overrides)?;
                let has_manual=row_origins(&recipient).into_iter().map(|origin|
                    super::manual_freight(&recipient,origin))
                    .collect::<Result<Vec<_>,_>>()?.iter().any(Option::is_some);
                set(&mut shipment,"chargeMode",json!(if has_manual{"MANUAL"}else{"AUTO"}))?;
            }
            let changed=previous!=json!({
                "origin":origin,
                "value":field(&shipment["charges"],origin),
                "freightCode":field(&recipient,"freightCode"),
                "remoteDelivery":field(&recipient,"remoteDelivery"),
                "shippingCharges":field(&recipient,"shippingCharges"),
                "chargeMode":field(&shipment,"chargeMode"),
                "quickDelivery":field(&recipient,"quickDelivery"),
                "fulfillmentMethod":field(&recipient,"fulfillmentMethod")
            });
            if !changed {
                return Ok(json!({"state":state,"unchanged":true}));
            }
            let same_freight=!method_changed&&previous["quickDelivery"]==recipient["quickDelivery"] &&
                same_freight_effect(prior_freight,
                freight_effect(&shipment,&recipient,&state["orders"][oi]));
            state["orders"][oi]["recipients"][ri]=recipient.clone();
            state["workflow"]["shipments"][si]=shipment;
            if old_step>1 && !same_freight {
                let gi=index_by_id(field(&state["workflow"],"groups"),&group_id)
                    .ok_or("현재 주문 묶음을 찾지 못했습니다.")?;
                stages::write(&mut state["workflow"]["shipments"][si],
                    [old_stages[0],false,false,false])?;
                if old_step>=3 {
                    set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(true))?;
                }
                set(&mut state["workflow"]["shipments"][si],"legacyApproval",json!(false))?;
                let active_confirms=rows(field(&state["workflow"],"confirmations")).iter()
                    .filter(|c|rows(field(c,"shipmentIds")).iter()
                        .any(|id|id.as_str()==Some(ship_id)))
                    .filter(|c|!rows(field(&state["workflow"],"events")).iter().any(|e|
                        str_field(e,"action")=="입금 승인 재확인 필요" &&
                        field(e,"before")==field(c,"id") &&
                        rows(field(e,"shipmentIds")).iter().any(|id|id.as_str()==Some(ship_id))))
                    .map(|c|str_field(c,"id").to_string()).collect::<Vec<_>>();
                if !state["workflow"]["shipments"][si]["rechecks"].is_array() {
                    set(&mut state["workflow"]["shipments"][si],"rechecks",json!([]))?;
                }
                state["workflow"]["shipments"][si]["rechecks"].as_array_mut()
                    .ok_or("재확인 이력 목록 오류")?.push(json!({
                    "at":required_str(payload,"now")?,"reason":"운임 설정 변경",
                    "fromStage":old_step,"toStage":1
                }));
                let seed=required_str(payload,"eventId")?;
                let audit_ids=rows(field(payload,"auditEventIds"));
                let mut audit_cursor=0usize;
                for confirmation_id in active_confirms {
                    let fallback=format!("{seed}:reconfirm:{ship_id}:{confirmation_id}");
                    let id=audit_ids.get(audit_cursor).and_then(Value::as_str)
                        .unwrap_or(fallback.as_str());
                    audit_cursor+=1;
                    append_extra_event(&mut state,payload,id,
                        "입금 승인 재확인 필요",&[ship_id.to_string()],&group_id,
                        json!(confirmation_id),Value::Null,"시스템","운임 설정 변경")?;
                }
                let fallback=format!("{seed}:recheck:{ship_id}");
                let id=audit_ids.get(audit_cursor).and_then(Value::as_str)
                    .unwrap_or(fallback.as_str());
                append_extra_event(&mut state,payload,id,"재검증 필요",
                    &[ship_id.to_string()],&group_id,json!(old_step),json!(1),
                    "시스템","운임 설정 변경")?;
            }
            let after=json!({
                "origin":origin,
                "value":field(&state["workflow"]["shipments"][si]["charges"],origin),
                "freightCode":field(&state["orders"][oi]["recipients"][ri],"freightCode"),
                "remoteDelivery":field(&state["orders"][oi]["recipients"][ri],"remoteDelivery"),
                "quickDelivery":field(&state["orders"][oi]["recipients"][ri],"quickDelivery"),
                "fulfillmentMethod":field(&state["orders"][oi]["recipients"][ri],"fulfillmentMethod")
            });
            append_event(&mut state,payload,"배송 건 운임 수정",&[ship_id.to_string()],
                previous,after,&group_id)?;
            let result_step=field(&state["workflow"]["shipments"][si],"step").clone();
            Ok(json!({"state":state,"step":result_step}))
        }
        "process_group" => {
            let group_id=required_str(payload,"groupId")?;
            let (_,ships)=group_indices(&state,group_id)?;
            if ships.iter().all(|i|flag(&state["workflow"]["shipments"][*i],"transferred")) {
                return Ok(json!({"state":state,"entries":[]}));
            }
            if ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred")) {
                return Err("이미 일부가 이관되어 있습니다. 이관 상태를 먼저 확인하세요.".into());
            }
            let first=&state["workflow"]["shipments"][ships[0]];
            let (_,oi,_)=shipment_indices(&state,str_field(first,"id"))?;
            let direct=super::sales_channel_decision::legacy_direct_payment(&state,&state["orders"][oi]);
            let required_step=if direct{2}else{4};
            if ships.iter().any(|i|field(&state["workflow"]["shipments"][*i],"step").as_i64()!=Some(required_step))
                || super::workflow_issues::notice_pending(&state,group_id)? {
                return Err("네 단계와 변경 금액 재안내를 먼저 완료하세요.".into());
            }
            let issues=stage_issues(&state,group_id,required_step)?;
            if !issues.is_empty(){return Err(issues.join("\n"));}
            let actor=if str_field(payload,"actor").is_empty() {super::terminology::UNASSIGNED_ACTOR}
                else {str_field(payload,"actor")}.to_string();
            let now=required_str(payload,"now")?.to_string();
            let mut entries=Vec::new();
            let mut quick_count=0;
            let mut handover_count=0;
            let ids=ships.iter().map(|si|str_field(&state["workflow"]["shipments"][*si],"id")
                .to_string()).collect::<Vec<_>>();
            for si in ships {
                let ship_id=str_field(&state["workflow"]["shipments"][si],"id").to_string();
                let (_index,oi,ri)=shipment_indices(&state,&ship_id)?;
                let order=state["orders"][oi].clone();
                let row=order["recipients"][ri].clone();
                validate_current_transfer(&state,&order,&row)?;
                let mut modes=std::collections::BTreeMap::new();
                for origin in row_origins(&row){
                    let mode=super::shipping::dispatch_mode(&state,origin)
                        .ok_or("등록된 출고 방식을 확인하세요.")?;
                    modes.insert(origin.to_owned(),mode.to_owned());
                }
                // Freeze only the existing billing result and per-location
                // handover mode. No sender or parcel export belongs here.
                let client=party(&state,&order).ok_or("거래처 정보를 확인하세요.")?;
                let terms=super::sales_channel_decision::current_shipment_terms(&state,&order,client,&row)?;
                let current_quick=terms.as_ref().is_some_and(|(_,method,_)|method=="QUICK");
                if let Some((_,method,_))=terms.filter(|(_,method,_)|!matches!(method.as_str(),"PARCEL"|"QUICK")){
                    let totals=shipment_totals(&state,&ship_id)?;
                    if ["total","subtotal","shipping","vat"].iter().any(|key|safe(field(&totals,key)).is_none()){
                        return Err("청구액 미확정".into());
                    }
                    let snapshot=json!({"method":method,"dispatchModes":modes,
                        "total":field(&totals,"total"),"subtotal":field(&totals,"subtotal"),
                        "shipping":field(&totals,"shipping"),"vat":field(&totals,"vat")});
                    let ship=&mut state["workflow"]["shipments"][si];
                    set(ship,"fulfillmentSnapshot",snapshot)?;
                    set(ship,"transferred",json!(true))?;
                    handover_count+=1;
                    continue;
                }
                // Retain the existing client-link check without using that
                // client as an independent shipment sender fallback.
                party(&state,&order).ok_or("거래처 정보를 확인하세요.")?;
                let origins=row_origins(&row);
                if !current_quick&&origins.iter().any(|origin|!super::reconciliation::has_frozen_delivery_sender(&order,&row,origin)){
                    return Err("최초 확정된 출고지별 송하인 정보가 없습니다.".into());
                }
                let sender_for_origin=|origin:&str|super::reconciliation::sender_for_delivery(
                    &state,&order,&state["workflow"]["shipments"][si],&row,origin);
                // Resolve before mutating state; each queue entry owns its sender.
                // New quick dispatch does not use parcel sender profiles.
                // Preserve the quick snapshot shape and legacy quick behavior.
                let senders=if current_quick{std::collections::BTreeMap::new()}else{
                    origins.iter().map(|origin|((*origin).to_owned(),sender_for_origin(origin)))
                        .collect::<std::collections::BTreeMap<_,_>>()
                };
                let sender=if current_quick{json!({})}else{
                    origins.first().and_then(|origin|senders.get(*origin)).cloned()
                        .unwrap_or_else(||super::reconciliation::sender_for_transfer(&state,&order,&state["workflow"]["shipments"][si]))
                };
                let totals=shipment_totals(&state,&ship_id)?;
                // The original processGroup persists RETAIL queue snapshots
                // even when their outside-payment accounting fields are null.
                // Other order types still require confirmed numeric totals.
                if str_field(&order,"orderType")!="RETAIL" || direct ||
                    super::sales_channel_decision::is_current_order(&state,&order) {
                    for key in ["total","subtotal","shipping","vat"] {
                        if safe(field(&totals,key)).is_none() {
                            return Err("청구액 미확정".into());
                        }
                    }
                }
                let freight_code=shipment_freight_code(&order,&row).to_string();
                if flag(&row,"quickDelivery"){
                    if senders.values().any(|other|other!=&sender){return Err("송하인이 다른 퀵 배송은 배송 건을 분리하세요.".into());}
                    quick_count+=1;
                    let snapshot=json!({"recipient":row,"sender":sender,
                        "freightCode":freight_code,"total":field(&totals,"total"),
                        "vat":field(&totals,"vat"),"subtotal":field(&totals,"subtotal"),
                        "shipping":field(&totals,"shipping")});
                    let ship=&mut state["workflow"]["shipments"][si];
                    set(ship,"quickSnapshot",snapshot)?;
                    set(ship,"transferred",json!(true))?;
                    continue;
                }
                for origin in row_origins(&row) {
                    let queue=rows(field(&state["workflow"],"queue"));
                    if queue.iter().any(|q|str_field(q,"shipmentId")==ship_id&&
                        str_field(q,"origin")==origin&&str_field(q,"status")!="CANCELLED"){
                        return Err("이미 등록된 배송 건입니다.".into());
                    }
                    let base_id=format!("excel:{ship_id}:{origin}");
                    let used=|id:&str|queue.iter().any(|q|str_field(q,"id")==id)||
                        rows(field(&state,"exports")).iter().any(|e|
                            rows(field(e,"queueEntryIds")).iter().any(|v|v.as_str()==Some(id)));
                    let entry_id=if used(&base_id){
                        let id=format!("{base_id}:{}",required_str(payload,"eventId")?);
                        if used(&id){return Err("엑셀 재이관 ID가 중복됩니다.".into());}
                        id
                    }else{base_id};
                    let mut selected=row.clone();
                    set(&mut selected,"items",json!(rows(field(&row,"items")).iter()
                        .filter(|item|str_field(item,"origin")==origin)
                        .cloned().collect::<Vec<_>>()))?;
                    let mut entry=json!({
                        "id":entry_id,"shipmentId":ship_id,"origin":origin,
                        "at":now,"actor":actor,"status":"QUEUED",
                        "snapshot":{"recipient":selected,"sender":senders.get(origin).cloned().unwrap_or_else(||sender.clone()),
                            "freightCode":freight_code,"total":field(&totals,"total"),
                            "vat":field(&totals,"vat"),"subtotal":field(&totals,"subtotal"),
                            "shipping":field(&totals,"shipping")}
                    });
                    entry["snapshot"]["dispatchMode"]=json!(modes.get(origin).ok_or("출고 방식 누락")?);
                    state["workflow"]["queue"].as_array_mut()
                        .ok_or("엑셀 관리 대기열 형식 오류")?.push(entry.clone());
                    entries.push(entry);
                }
                set(&mut state["workflow"]["shipments"][si],"transferred",json!(true))?;
            }
            let event=if handover_count>0{"처리완료 / 상품 인계 대기"}
                else if quick_count==0{"처리완료 / 엑셀 관리 목록 이관"}
                else if entries.is_empty(){"처리완료 / 퀵 발송 대기"}
                else{"처리완료 / 엑셀 관리 목록 이관 및 퀵 발송 대기"};
            append_event(&mut state,payload,event,&ids,
                Value::Null,json!({"entries":entries}),group_id)?;
            Ok(json!({"state":state,"entries":entries}))
        }
        "record_actual_freight" => {
            let changed=record_actual_freight(&mut state,payload,false)?;
            Ok(json!({"state":state,"unchanged":!changed}))
        }
        "save_quick_driver_phone" => {
            let id=required_str(payload,"shipmentId")?;
            let phone=required_str(payload,"phone")?.trim();
            if !super::valid_quick_phone(phone){return Err("퀵 기사 전화번호를 확인하세요.".into());}
            let (si,oi,ri)=shipment_indices(&state,id)?;
            let ship=&state["workflow"]["shipments"][si];
            let order=&state["orders"][oi];
            let row=&order["recipients"][ri];
            if has_value(field(order,"deletedAt")) || flag(ship,"legacyArchived") ||
                !flag(ship,"transferred") || !flag(row,"quickDelivery"){
                return Err("처리 완료된 퀵 배송 건을 선택하세요.".into());
            }
            validate_current_completion(&state,order,row,"QUICK")?;
            if str_field(ship,"quickDriverPhone")==phone{return Ok(json!({"state":state,"unchanged":true}));}
            if str_field(ship,"quickDriverPhone").is_empty(){
                let frozen=field(ship,"quickSnapshot");
                let code=if has_value(field(frozen,"freightCode")){str_field(frozen,"freightCode")}
                    else{shipment_freight_code(order,row)};
                if !["010","020"].contains(&code){return Err("퀵 배송 선불 / 착불을 확인하세요.".into());}
                let origins=row_origins(row);
                if origins.is_empty(){return Err("퀵 배송 출고지를 확인하세요.".into());}
                let mut costs=Vec::new();
                for origin in origins{
                    if !super::shipping::registered_dispatch_location(&state,origin){return Err("퀵 배송 출고지를 확인하세요.".into());}
                    let fee=safe(field(field(ship,"charges"),origin)).ok_or("퀵 배송 운임을 확인하세요.")?;
                    costs.push((origin.to_owned(),if code=="020"{0}else{fee}));
                }
                for (origin,cost) in costs{
                    let event_id=format!("{}:{}",required_str(payload,"eventId")?,origin);
                    let fee_payload=json!({"shipmentId":id,"origin":origin,"value":cost,
                        "now":field(payload,"now"),"actor":field(payload,"actor"),"eventId":event_id});
                    record_actual_freight(&mut state,&fee_payload,true)?;
                }
            }
            let ship=&mut state["workflow"]["shipments"][si];
            set(ship,"quickDriverPhone",json!(phone))?;
            if field(ship,"quickDispatchedAt").is_null(){set(ship,"quickDispatchedAt",field(payload,"now").clone())?;}
            set(ship,"quickDriverPhoneUpdatedAt",field(payload,"now").clone())?;
            Ok(json!({"state":state,"unchanged":false}))
        }
        "confirm_group_payment" => {
            let group_id=required_str(payload,"groupId")?;
            let (gi,ships)=group_indices(&state,group_id)?;
            let first_id=str_field(&state["workflow"]["shipments"][ships[0]],"id");
            let (_si,oi,_ri)=shipment_indices(&state,first_id)?;
            if payload.get("alreadyPaidAmount").is_some(){
                let targets=external_payment_targets(&state,group_id)?
                    .ok_or("이미 결제된 소비자 주문의 주문 / 운임 / 결제 기록을 확인하세요.")?;
                let total=checked_sum(targets.iter().map(|(_,amount)|*amount))
                    .ok_or("금액 합계를 확인하세요.")?;
                if payload["ack"]!=true||safe(field(payload,"alreadyPaidAmount"))!=Some(total){
                    return Err("결제 확인 금액 또는 승인 정보가 일치하지 않습니다.".into());
                }
                let issues=stage_issues(&state,group_id,2)?;
                if !issues.is_empty(){return Err(issues.join("\n"));}
                let confirmation_id=required_str(payload,"confirmationId")?;
                if find_by_id(field(&state["workflow"],"confirmations"),confirmation_id).is_some(){
                    return Err("입금 확인 기록 중복".into());
                }
                let mut amounts=serde_json::Map::new();
                let mut allocations=Vec::new();
                let mut ids=Vec::new();
                for (si,amount) in &targets{
                    let ship=&state["workflow"]["shipments"][*si];
                    let id=str_field(ship,"id").to_owned();
                    amounts.insert(id.clone(),json!(amount));
                    allocations.push(json!({"shipmentId":id,"amount":amount}));
                    ids.push(id);
                }
                let confirmation=json!({"id":confirmation_id,"groupId":group_id,
                    "dealerId":field(&state["workflow"]["groups"][gi],"dealerId"),
                    "shipmentIds":ids,"amount":total,"amounts":amounts,"allocations":allocations,
                    "confirmedAt":required_str(payload,"now")?,
                    "actor":if str_field(payload,"actor").is_empty(){super::terminology::UNASSIGNED_ACTOR}else{str_field(payload,"actor")},
                    "announcedAccount":Value::Null,"externalPayment":true});
                state["workflow"]["confirmations"].as_array_mut()
                    .ok_or("입금 확인 기록 형식 오류")?.push(confirmation);
                set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(false))?;
                // Keep the four-stage storage compatibility. Stage 3 is
                // satisfied by the explicit account-free evidence, NOT a
                // fabricated notice, message or bank receipt.
                for (si,_) in &targets{
                    let signature=super::reconciliation::billing(&state,*si)?;
                    let ship=&mut state["workflow"]["shipments"][*si];
                    set(ship,"billingSignature",json!(signature))?;
                    stages::complete(ship,3)?;
                    set(&mut ship["completedAt"],"3",json!(required_str(payload,"now")?))?;
                }
                let mut request=payload.clone();
                set(&mut request,"action",json!("advance_group"))?;
                set(&mut request,"state",state)?;
                return apply(&request);
            }
            if super::sales_channel_decision::legacy_direct_payment(&state,&state["orders"][oi]){
                return Err("직접발송에는 입금 확인 단계가 없습니다.".into());
            }
            let client=party(&state,&state["orders"][oi])
                .ok_or("거래처 정보를 확인하세요.")?.clone();
            if super::sales_channel_decision::payment_method(&state,&state["orders"][oi],&client)?=="POSTPAID" {
                let mut request=payload.clone();
                set(&mut request,"action",json!("advance_group"))?;
                return apply(&request);
            }
            if ships.iter().all(|i|stages::read(&state["workflow"]["shipments"][*i]).iter().all(|done|*done)) &&
                !super::workflow_issues::notice_pending(&state,group_id)? {
                return Ok(json!({"state":state,"unchanged":true}));
            }
            if group_step(&state,group_id)?!=3 ||
                super::workflow_issues::notice_pending(&state,group_id)? {
                return Err("계좌 안내를 먼저 완료하세요.".into());
            }
            let issues=stage_issues(&state,group_id,3)?;
            if !issues.is_empty(){return Err(issues.join("\n"));}
            let group=&state["workflow"]["groups"][gi];
            let notice=rows(field(group,"notices")).last()
                .ok_or("확정 청구액과 안내 계좌가 필요합니다.")?;
            let pending=ships.iter().copied().filter(|i|
                !stages::read(&state["workflow"]["shipments"][*i])[3]).collect::<Vec<_>>();
            let total=pending.iter().map(|i|{
                let sid=str_field(&state["workflow"]["shipments"][*i],"id");
                shipment_totals(&state,sid).ok()
                    .and_then(|t|safe(field(&t,"total")))
            }).collect::<Option<Vec<i64>>>()
              .and_then(checked_sum).ok_or("확정 청구액과 안내 계좌가 필요합니다.")?;
            let shipment_ids=pending.iter().map(|i|
                str_field(&state["workflow"]["shipments"][*i],"id").to_string()).collect::<Vec<_>>();
            for confirmation in rows(field(&state["workflow"],"confirmations")) {
                if str_field(confirmation,"groupId")==group_id &&
                    rows(field(confirmation,"shipmentIds")).iter().any(|sid|
                        shipment_ids.iter().any(|id|sid.as_str()==Some(id.as_str())) &&
                        !rows(field(&state["workflow"],"events")).iter().any(|event|
                            str_field(event,"action")=="입금 승인 재확인 필요" &&
                            field(event,"before")==field(confirmation,"id") &&
                            rows(field(event,"shipmentIds")).contains(sid))) {
                    return Err("이미 입금 확인한 묶음입니다.".into());
                }
            }
            let mut allocations=Vec::new();
            for si in &pending {
                let ship=&state["workflow"]["shipments"][*si];
                let (_x,oi,_r)=shipment_indices(&state,str_field(ship,"id"))?;
                let order=&state["orders"][oi];
                let payer=party(&state,order).ok_or("거래처 정보를 확인하세요.")?;
                let due=payment_due(&state,ship,order,payer)?
                    .ok_or("입금액 확인 필요")?;
                allocations.push(json!({"shipmentId":field(ship,"id"),"amount":due}));
            }
            let confirmation_id=required_str(payload,"confirmationId")?;
            if find_by_id(field(&state["workflow"],"confirmations"),confirmation_id).is_some() {
                return Err("입금 확인 기록 중복".into());
            }
            let notice_amounts=shipment_ids.iter().map(|sid|
                (sid.clone(),field(field(notice,"amounts"),sid).clone()))
                .collect::<serde_json::Map<String,Value>>();
            let confirmation=json!({
                "id":confirmation_id,"groupId":group_id,
                "dealerId":field(group,"dealerId"),"shipmentIds":shipment_ids,
                "amount":total,"confirmedAt":required_str(payload,"now")?,
                "actor":if str_field(payload,"actor").is_empty() {super::terminology::UNASSIGNED_ACTOR}
                    else {str_field(payload,"actor")},
                "announcedAccount":field(notice,"account"),
                "amounts":notice_amounts,"allocations":allocations
            });
            if !state["workflow"]["confirmations"].is_array() {
                set(&mut state["workflow"],"confirmations",json!([]))?;
            }
            state["workflow"]["confirmations"].as_array_mut()
                .ok_or("입금 확인 기록 형식 오류")?.push(confirmation);
            let mut request=payload.clone();
            set(&mut request,"action",json!("advance_group"))?;
            set(&mut request,"state",state)?;
            apply(&request)
        }
        "record_payment" => {
            let group_id=required_str(payload,"groupId")?;
            let (gi,_ships)=group_indices(&state,group_id)?;
            let group=&state["workflow"]["groups"][gi];
            let first=rows(field(&state["workflow"],"shipments")).iter()
                .find(|s|str_field(s,"groupId")==group_id)
                .ok_or("묶음의 배송 건이 없습니다.")?;
            let (_si,oi,_ri)=shipment_indices(&state,str_field(first,"id"))?;
            let order=&state["orders"][oi];
            let client=party(&state,order).ok_or("거래처 정보를 확인하세요.")?;
            let account=account_for(&state,group,order,client)
                .ok_or("입금액과 입금 계좌를 확인하세요.")?.clone();
            if ["number","bank","holder"].iter().any(|key|str_field(&account,key).trim().is_empty()) {
                return Err("입금액과 입금 계좌를 확인하세요.".into());
            }
            let paid=safe(req(payload,"paidAmount")?)
                .filter(|v|*v>0).ok_or("입금액과 입금 계좌를 확인하세요.")?;
            let paid_at=required_str(payload,"paidAt")?;
            if paid_at.len()<10 || !(paid_at.contains('T') || paid_at.contains(' ')) {
                return Err("입금 일시를 입력하세요.".into());
            }
            let allocations=rows(req(payload,"allocations")?);
            let ids=rows(req(payload,"allocationIds")?);
            if ids.len()!=allocations.len() {
                return Err("입금 배분 ID 수를 확인하세요.".into());
            }
            let mut seen=std::collections::HashSet::new();
            let mut total=Vec::new();
            let mut result_allocations=Vec::new();
            let mut shipment_ids=Vec::new();
            for (idx,a) in allocations.iter().enumerate() {
                let shipment_id=str_field(a,"shipmentId");
                if !seen.insert(shipment_id) {return Err("배분 대상이 중복됩니다.".into());}
                let value=safe(field(a,"amount")).ok_or("입금 배분을 확인하세요.")?;
                let (_s,order_idx,_r)=shipment_indices(&state,shipment_id)?;
                let target_order=&state["orders"][order_idx];
                if rows(field(&state["workflow"],"confirmations")).iter().any(|c|
                    flag(c,"externalPayment")&&active_confirmation_for(&state,c,shipment_id)){
                    return Err("이미 외부 결제를 확인한 배송 건입니다. 기존 결제 확인을 먼저 취소하세요.".into());
                }
                let target_ship=find_by_id(field(&state["workflow"],"shipments"),shipment_id)
                    .ok_or("입금 배분을 확인하세요.")?;
                let target_group=find_by_id(field(&state["workflow"],"groups"),
                    str_field(target_ship,"groupId")).ok_or("입금 배분을 확인하세요.")?;
                let target_client=party(&state,target_order).ok_or("입금 배분을 확인하세요.")?;
                let target_account=account_for(&state,target_group,target_order,target_client);
                let key=|acct:&Value|json!([field(acct,"id"),
                    str_field(acct,"bank").trim(),str_field(acct,"number").trim(),
                    str_field(acct,"holder").trim()]);
                // A current consumer receipt has an empty compatibility
                // client ID. That is not a shared customer identity.
                let anonymous_current=str_field(order,"clientId").is_empty()&&
                    super::sales_channel_decision::is_current_order(&state,order);
                if (anonymous_current&&str_field(target_order,"id")!=str_field(order,"id"))||
                    str_field(target_order,"clientId")!=str_field(group,"dealerId") ||
                    !target_account.is_some_and(|a|key(a)==key(&account)) {
                    return Err("다른 거래처 / 계좌의 배송 건에 배분할 수 없습니다.".into());
                }
                total.push(value);
                shipment_ids.push(shipment_id.to_string());
                if value>0 {
                    let id=ids[idx].as_str().filter(|s|!s.trim().is_empty())
                        .ok_or("입금 배분 ID 누락")?;
                    result_allocations.push(json!({"id":id,"shipmentId":shipment_id,"amount":value}));
                }
            }
            if checked_sum(total).is_none_or(|sum|sum>paid) {
                return Err("배분액이 입금액을 초과합니다.".into());
            }
            let payment_id=required_str(payload,"paymentId")?;
            if find_by_id(field(&state["workflow"],"payments"),payment_id).is_some() {
                return Err("입금 기록 ID가 중복됩니다.".into());
            }
            let payment=json!({"id":payment_id,"dealerId":field(group,"dealerId"),
                "account":account,"amount":paid,"paidAt":paid_at,
                "recordedAt":required_str(payload,"now")?,
                "actor":if str_field(payload,"actor").is_empty() {super::terminology::UNASSIGNED_ACTOR}
                    else {str_field(payload,"actor")},
                "memo":str_field(payload,"memo"),"allocations":result_allocations});
            state["workflow"]["payments"].as_array_mut()
                .ok_or("입금 기록 목록 형식 오류")?.push(payment.clone());
            append_event(&mut state,payload,"실제 입금 기록",&shipment_ids,
                Value::Null,payment,group_id)?;
            Ok(json!({"state":state,"paymentId":payment_id}))
        }
        "restore_shipment" => {
            let id=required_str(payload,"shipmentId")?;
            let (si,oi,ri)=shipment_indices(&state,id)?;
            let quick=flag(&state["orders"][oi]["recipients"][ri],"quickDelivery");
            if !flag(&state["workflow"]["shipments"][si],"transferred") {
                return Err("이관된 배송 건을 선택하세요.".into());
            }
            if !str_field(&state["workflow"]["shipments"][si],"quickDriverPhone").is_empty(){return Err("퀵 발송 완료 건은 접수로 되돌릴 수 없습니다.".into());}
            if field(&state["workflow"]["shipments"][si],"fulfillmentSnapshot").is_object() &&
                has_value(field(&state["workflow"]["shipments"][si],"delivery")){
                return Err("이미 상품을 인계한 건은 접수로 되돌릴 수 없습니다.".into());
            }
            let group_id=str_field(&state["workflow"]["shipments"][si],"groupId").to_string();
            let affected=rows(field(&state["workflow"],"queue")).iter().enumerate()
                .filter(|(_,q)|str_field(q,"shipmentId")==id &&
                    str_field(q,"status")!="CANCELLED")
                .map(|(index,q)|(index,str_field(q,"status").to_string()))
                .collect::<Vec<_>>();
            if affected.iter().any(|(_,status)|status!="QUEUED") {
                return Err("이미 공장 전달 / 매장 발송한 건입니다. 변경 요청을 기록하세요.".into());
            }
            for (i,_) in affected {set(&mut state["workflow"]["queue"][i],"status",json!("CANCELLED"))?;}
            set(&mut state["workflow"]["shipments"][si],"transferred",json!(false))?;
            let handover=field(&state["workflow"]["shipments"][si],"fulfillmentSnapshot").is_object();
            if let Some(map)=state["workflow"]["shipments"][si].as_object_mut(){map.remove("quickSnapshot");map.remove("fulfillmentSnapshot");}
            append_event(&mut state,payload,if handover{"상품 인계 접수 복귀"}else if quick{"퀵 배송 접수 복귀"}else{"엑셀 이관 복구"},&[id.to_string()],
                Value::Null,Value::Null,&group_id)?;
            Ok(json!({"state":state,"restored":true}))
        }
        "mark_store_sent" => {
            let queue_id=required_str(payload,"queueId")?;
            let qi=index_by_id(field(&state["workflow"],"queue"),queue_id)
                .ok_or("매장 발송 대기 건을 선택하세요.")?;
            let q=&state["workflow"]["queue"][qi];
            let status=str_field(q,"status");
            if super::shipping::queue_dispatch_mode(q)!=Some("DIRECT") || !["QUEUED","EXPORTED"].contains(&status) {
                return Err("매장 발송 대기 건을 선택하세요.".into());
            }
            if status=="EXPORTED" {
                let export=find_by_id(field(&state,"exports"),str_field(q,"exportId"));
                if !export.is_some_and(|e|rows(field(e,"queueEntryIds")).iter().any(|x|
                    x.as_str()==Some(queue_id))) {
                    return Err("해당 매장 Excel 출력 이력을 확인할 수 없습니다.".into());
                }
            }
            let shipment_id=str_field(q,"shipmentId").to_string();
            set(&mut state["workflow"]["queue"][qi],"status",json!("STORE_SENT"))?;
            set(&mut state["workflow"]["queue"][qi],"fileOnly",json!(false))?;
            if !has_value(field(&state["workflow"]["queue"][qi],"exportedAt")) {
                set(&mut state["workflow"]["queue"][qi],"exportedAt",
                    json!(required_str(payload,"now")?))?;
            }
            let group_id=find_by_id(field(&state["workflow"],"shipments"),&shipment_id)
                .map(|s|str_field(s,"groupId")).unwrap_or("").to_string();
            append_event(&mut state,payload,"매장 발송 확인",&[shipment_id],
                Value::Null,Value::Null,&group_id)?;
            Ok(json!({"state":state,"status":"STORE_SENT"}))
        }
        "record_change_request" => {
            let ship_id=required_str(payload,"shipmentId")?;
            let reason=required_str(payload,"text")?.trim();
            if reason.is_empty(){return Err("배송 건과 변경 요청 내용을 확인하세요.".into());}
            if !rows(field(&state["workflow"],"shipments")).iter()
                .any(|ship|str_field(ship,"id")==ship_id) {
                return Err("배송 건과 변경 요청 내용을 확인하세요.".into());
            }
            let (si,_oi,_ri)=shipment_indices(&state,ship_id)?;
            let group_id=str_field(&state["workflow"]["shipments"][si],"groupId").to_string();
            let request_id=required_str(payload,"changeRequestId")?;
            if find_by_id(field(&state["workflow"],"changeRequests"),request_id).is_some(){
                return Err("변경 요청 ID가 중복됩니다.".into());
            }
            let actor=if str_field(payload,"actor").is_empty() {super::terminology::UNASSIGNED_ACTOR}
                else {str_field(payload,"actor")};
            let entry=json!({"id":request_id,"shipmentId":ship_id,"text":reason,
                "actor":actor,"at":required_str(payload,"now")?});
            state["workflow"]["changeRequests"].as_array_mut()
                .ok_or("변경 요청 이력 목록 오류")?.push(entry);
            append_event(&mut state,payload,"전달 후 변경 요청 기록",&[ship_id.to_string()],
                Value::Null,json!(reason),&group_id)?;
            Ok(json!({"state":state,"changeRequestId":request_id}))
        }
        "set_group_account" => {
            let group_id=required_str(payload,"groupId")?;
            let (gi,ships)=group_indices(&state,group_id)?;
            if ships.iter().any(|si|flag(&state["workflow"]["shipments"][*si],"transferred")) {
                return Err("이관한 묶음의 계좌는 변경할 수 없습니다.".into());
            }
            let account_id=payload.get("accountId").and_then(Value::as_str);
            if account_id.is_some_and(|id|find_by_id(field(field(&state,"settings"),"accounts"),id)
                .is_none()) {
                return Err("등록된 계좌를 선택하세요.".into());
            }
            let mode=if account_id.is_some() {"MANUAL"} else {"AUTO"};
            let group_account=json!({"mode":mode,"id":account_id});
            let first_id=str_field(&state["workflow"]["shipments"][ships[0]],"id").to_string();
            let (_,oi,_ri)=shipment_indices(&state,&first_id)?;
            let old_account=super::workflow_issues::payment_copy_basis(&state,group_id)?["account"].clone();
            set(&mut state["workflow"]["groups"][gi],"accountMode",json!(mode))?;
            set(&mut state["workflow"]["groups"][gi],"accountId",json!(account_id))?;
            if !state["orders"][oi]["groupAccounts"].is_object() {
                set(&mut state["orders"][oi],"groupAccounts",json!({}))?;
            }
            set(&mut state["orders"][oi]["groupAccounts"],group_id,group_account)?;
            let new_account=super::workflow_issues::payment_copy_basis(&state,group_id)?["account"].clone();
            let same_account=super::workflow_issues::same_payment_account(&old_account,&new_account);
            let now=required_str(payload,"now")?.to_string();
            let seed=required_str(payload,"eventId")?;
            let audit_ids=rows(field(payload,"auditEventIds"));
            let mut audit_cursor=0usize;
            for si in &ships {
                let old_stages=stages::read(&state["workflow"]["shipments"][*si]);
                let old_step=old_stages.iter().rposition(|done|*done).map_or(0,|i|i as i64+1);
                if old_step < 3 || same_account {continue;}
                let ship=&state["workflow"]["shipments"][*si];
                let (_,order_index,_)=shipment_indices(&state,str_field(ship,"id"))?;
                if external_payment_for(&state,ship,&state["orders"][order_index])?{continue;}
                let ship_id=str_field(ship,"id").to_string();
                let active_confirms=rows(field(&state["workflow"],"confirmations")).iter()
                    .filter(|c| {
                        rows(field(c,"shipmentIds")).iter().any(|sid|sid.as_str()==Some(&ship_id)) &&
                        !rows(field(&state["workflow"],"events")).iter().any(|e|
                            str_field(e,"action")=="입금 승인 재확인 필요" &&
                            field(e,"before")==field(c,"id") &&
                            rows(field(e,"shipmentIds")).iter().any(|sid|sid.as_str()==Some(&ship_id)))
                    })
                    .map(|c|str_field(c,"id").to_string())
                    .collect::<Vec<_>>();
                stages::write(&mut state["workflow"]["shipments"][*si],
                    [old_stages[0],old_stages[1],false,false])?;
                set(&mut state["workflow"]["shipments"][*si],"legacyApproval",json!(false))?;
                set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(true))?;
                if !state["workflow"]["shipments"][*si]["rechecks"].is_array() {
                    set(&mut state["workflow"]["shipments"][*si],"rechecks",json!([]))?;
                }
                state["workflow"]["shipments"][*si]["rechecks"].as_array_mut()
                    .ok_or("재검증 이력 오류")?.push(json!({
                        "at":now,"reason":"입금 계좌 변경","fromStage":old_step,"toStage":2
                    }));
                for confirmation_id in active_confirms {
                    let fallback=format!("{seed}:reconfirm:{ship_id}:{confirmation_id}");
                    let id=audit_ids.get(audit_cursor).and_then(Value::as_str)
                        .unwrap_or(fallback.as_str());
                    audit_cursor+=1;
                    append_extra_event(&mut state,payload,id,
                        "입금 승인 재확인 필요",&[ship_id.clone()],group_id,
                        json!(confirmation_id),Value::Null,"시스템","입금 계좌 변경")?;
                }
                let fallback=format!("{seed}:recheck:{ship_id}");
                let id=audit_ids.get(audit_cursor).and_then(Value::as_str)
                    .unwrap_or(fallback.as_str());
                audit_cursor+=1;
                append_extra_event(&mut state,payload,id,"재검증 필요",&[ship_id],
                    group_id,json!(old_step),json!(2),"시스템","입금 계좌 변경")?;
            }
            let all_ids=ships.iter().map(|i|str_field(&state["workflow"]["shipments"][*i],"id")
                .to_string()).collect::<Vec<_>>();
            append_event(&mut state,payload,"묶음 입금 계좌 변경",&all_ids,
                Value::Null,json!(account_id.unwrap_or("AUTO")),group_id)?;
            Ok(json!({"state":state,"accountMode":mode,"accountId":account_id}))
        }
        "detach_shipment" => {
            // Parity target: workflow.ts::detachShipment. IDs and clock are
            // injected by the host to keep this module deterministic.
            let id=required_str(payload,"shipmentId")?;
            let (si,oi,_ri)=shipment_indices(&state,id)?;
            if flag(&state["workflow"]["shipments"][si],"transferred") {
                return Err("현재 관리 중인 배송 건을 선택하세요.".into());
            }
            let old_group_id=str_field(&state["workflow"]["shipments"][si],"groupId").to_string();
            let (gi,ships)=group_indices(&state,&old_group_id)?;
            if ships.len()<2 {return Err("이미 독립 관리 중입니다.".into());}
            let new_group_id=required_str(payload,"newGroupId")?;
            if new_group_id.trim().is_empty() ||
                find_by_id(field(&state["workflow"],"groups"),new_group_id).is_some() {
                return Err("새로운 묶음 ID를 확인하세요.".into());
            }
            let old_group=state["workflow"]["groups"][gi].clone();
            let order=state["orders"][oi].clone();
            let client=party(&state,&order).ok_or("거래처 정보를 확인하세요.")?;
            let account=account_for(&state,&old_group,&order,client).cloned();
            let had_notices=!rows(field(&old_group,"notices")).is_empty();
            let any_advanced=ships.iter().any(|i|
                field(&state["workflow"]["shipments"][*i],"step").as_i64().unwrap_or(0)>=3);
            let mut separated=old_group.clone();
            set(&mut separated,"id",json!(new_group_id))?;
            set(&mut separated,"createdAt",json!(required_str(payload,"now")?))?;
            set(&mut separated,"notices",json!([]))?;
            set(&mut separated,"needsNotice",json!(had_notices ||
                field(&state["workflow"]["shipments"][si],"step").as_i64().unwrap_or(0)>=3))?;
            if let Some(ref account)=account {
                set(&mut separated,"accountMode",json!("MANUAL"))?;
                set(&mut separated,"accountId",field(account,"id").clone())?;
            }
            state["workflow"]["groups"].as_array_mut()
                .ok_or("주문 묶음 목록 누락")?.push(separated);
            set(&mut state["workflow"]["shipments"][si],"groupId",json!(new_group_id))?;
            if had_notices || any_advanced {
                set(&mut state["workflow"]["groups"][gi],"needsNotice",json!(true))?;
                if let Some(ref account)=account {
                    set(&mut state["workflow"]["groups"][gi],"accountMode",json!("MANUAL"))?;
                    set(&mut state["workflow"]["groups"][gi],"accountId",field(account,"id").clone())?;
                }
            }
            append_event(&mut state,payload,"묶음 해제",&[id.to_string()],
                json!(old_group_id),json!(new_group_id),new_group_id)?;
            Ok(json!({"state":state,"groupId":new_group_id}))
        }
        "regroup_shipment" => {
            // Parity target: workflow.ts::regroupShipment.
            let id=required_str(payload,"shipmentId")?;
            let target_id=required_str(payload,"targetGroupId")?;
            let (si,oi,_ri)=shipment_indices(&state,id)?;
            if flag(&state["workflow"]["shipments"][si],"transferred") {
                return Err("엑셀 이관 배송 건은 일반 다시 묶기에서 제외됩니다.".into());
            }
            let old_id=str_field(&state["workflow"]["shipments"][si],"groupId").to_string();
            let (old_gi,_old_ships)=group_indices(&state,&old_id)?;
            let (target_gi,target_ships)=group_indices(&state,target_id)?;
            if old_id==target_id {return Err("이미 같은 묶음입니다.".into());}
            let old_group=state["workflow"]["groups"][old_gi].clone();
            let target_group=state["workflow"]["groups"][target_gi].clone();
            if field(&old_group,"sourceId")!=field(&target_group,"sourceId") ||
                field(&old_group,"dealerId")!=field(&target_group,"dealerId") {
                return Err("같은 최초 발주서 / 거래처의 배송 건만 다시 묶을 수 있습니다.".into());
            }
            let step=field(&state["workflow"]["shipments"][si],"step");
            if target_ships.iter().any(|i|flag(&state["workflow"]["shipments"][*i],"transferred") ||
                field(&state["workflow"]["shipments"][*i],"step")!=step ||
                stages::read(&state["workflow"]["shipments"][*i])!=stages::read(&state["workflow"]["shipments"][si])) {
                return Err("진행 단계가 같고 이관되지 않은 배송 건만 다시 묶을 수 있습니다.".into());
            }
            let order=&state["orders"][oi];
            let client=party(&state,order).ok_or("거래처 정보를 확인하세요.")?;
            let key=|account:Option<&Value>|->Value {
                if let Some(a)=account {
                    json!([field(a,"id"),str_field(a,"bank").trim(),
                        str_field(a,"number").trim(),str_field(a,"holder").trim()])
                } else {Value::Null}
            };
            let old_account=account_for(&state,&old_group,order,client);
            let target_account=account_for(&state,&target_group,order,client);
            if key(old_account)!=key(target_account) {
                return Err("입금 계좌가 다른 묶음은 합칠 수 없습니다.".into());
            }
            let affected_ids=std::iter::once(id.to_string()).chain(
                target_ships.iter().map(|i|
                    str_field(&state["workflow"]["shipments"][*i],"id").to_string())
            ).collect::<Vec<_>>();
            let payments_affected=rows(field(&state["workflow"],"payments")).iter()
                .any(|p|rows(field(p,"allocations")).iter().any(|a|
                    affected_ids.iter().any(|sid|sid==str_field(a,"shipmentId"))));
            let warned=step.as_i64().unwrap_or(0)>=3 ||
                !rows(field(&old_group,"notices")).is_empty() ||
                !rows(field(&target_group,"notices")).is_empty() ||
                payments_affected;
            if warned && !flag(payload,"ack") {
                return Err("기존 안내 금액과 입금 배분을 확인한 뒤 다시 묶기를 승인하세요.".into());
            }
            set(&mut state["workflow"]["shipments"][si],"groupId",json!(target_id))?;
            if warned {
                set(&mut state["workflow"]["groups"][old_gi],"needsNotice",json!(true))?;
                set(&mut state["workflow"]["groups"][target_gi],"needsNotice",json!(true))?;
            }
            let actor=if str_field(payload,"actor").trim().is_empty() {
                super::terminology::UNASSIGNED_ACTOR
            } else {str_field(payload,"actor")};
            let event_id=required_str(payload,"eventId")?.to_string();
            append_extra_event(&mut state,payload,&event_id,"다시 묶기",
                &[id.to_string()],target_id,json!(old_id),json!(target_id),
                actor,"배송 ID / 단계 / 입금 배분 유지")?;
            Ok(json!({"state":state,"groupId":target_id}))
        }
        "record_direct_dispatch" => {
            let shipment_id=required_str(payload,"shipmentId")?;
            let origin=required_str(payload,"origin")?;
            let queue_id=required_str(payload,"queueId")?;
            let (si,oi,ri)=shipment_indices(&state,shipment_id)?;
            let ship=&state["workflow"]["shipments"][si];
            let recipient=&state["orders"][oi]["recipients"][ri];
            let queue=find_by_id(field(&state["workflow"],"queue"),queue_id)
                .ok_or("직접 출고 이력을 선택하세요.")?;
            if str_field(queue,"shipmentId")!=shipment_id||str_field(queue,"origin")!=origin||
                str_field(queue,"status")!="STORE_SENT"||super::shipping::queue_dispatch_mode(queue)!=Some("DIRECT")||
                !flag(ship,"transferred")||flag(ship,"legacyArchived")||flag(recipient,"quickDelivery")||
                has_value(field(&state["orders"][oi],"deletedAt"))||has_value(field(ship,"delivery")){
                return Err("발송 확인된 미완료 직접 출고 건만 입력하세요.".into());
            }
            validate_current_completion(&state,&state["orders"][oi],recipient,"PARCEL")?;
            let value=req(payload,"value")?;
            let tracking=required_str(value,"tracking")?.chars().filter(|c|*c!='-'&&!c.is_whitespace()).collect::<String>();
            if !super::factory_reply::valid_tracking(&tracking)||safe(field(value,"actual")).is_none(){
                return Err("운송장번호와 발생 운임을 확인하세요.".into());
            }
            if rows(field(&state["workflow"],"shipments")).iter().any(|other|
                str_field(other,"id")!=shipment_id&&str_field(field(other,"tracking"),origin)==tracking){
                return Err("다른 배송 건에 이미 등록된 운송장번호입니다.".into());
            }
            let previous=str_field(field(ship,"tracking"),origin).to_owned();
            if !previous.is_empty()&&previous!=tracking{
                return Err("이미 등록된 운송장번호는 별도 정정 절차로 변경하세요.".into());
            }
            let group_id=str_field(ship,"groupId").to_owned();
            let mut freight=payload.clone();
            freight["value"]=field(value,"actual").clone();
            freight["eventId"]=json!(format!("{}:freight",required_str(payload,"eventId")?));
            let changed=record_actual_freight(&mut state,&freight,true)?;
            if previous!=tracking{
                let ship=&mut state["workflow"]["shipments"][si];
                if !field(ship,"tracking").is_object(){set(ship,"tracking",json!({}))?;}
                set(&mut ship["tracking"],origin,json!(tracking))?;
                append_event(&mut state,payload,"직접 출고 운송장번호 입력",&[shipment_id.to_owned()],
                    json!(previous),json!({"origin":origin,"queueId":queue_id,"tracking":tracking}),&group_id)?;
            }
            Ok(json!({"state":state,"unchanged":!changed&&previous==tracking}))
        }
        "complete_delivery" => {
            let shipment_id=required_str(payload,"shipmentId")?;
            let (si,oi,ri)=shipment_indices(&state,shipment_id)?;
            if !flag(&state["workflow"]["shipments"][si],"transferred") {
                return Err("발송 처리한 배송 건을 선택하세요.".into());
            }
            if has_value(field(&state["workflow"]["shipments"][si],"delivery")) {
                return Ok(json!({"state":state,"unchanged":true}));
            }
            let order=state["orders"][oi].clone();
            let recipient=state["orders"][oi]["recipients"][ri].clone();
            if flag(&recipient,"quickDelivery"){return Err("퀵 배송은 기사 전화번호로 발송을 확인하세요.".into());}
            let ship=&state["workflow"]["shipments"][si];
            if field(ship,"fulfillmentSnapshot").is_object(){
                let snapshot=field(ship,"fulfillmentSnapshot");
                let method=str_field(snapshot,"method");
                if !super::sales_channel_policy::is_noncarrier_handover(method) ||
                    flag(ship,"legacyArchived")||has_value(field(&order,"deletedAt")){
                    return Err("인계를 완료할 주문을 확인하세요.".into());
                }
                validate_current_completion(&state,&order,&recipient,method)?;
                if !flag(field(payload,"value"),"handoverConfirmed"){
                    return Err("상품 인계 여부를 확인하세요.".into());
                }
                let origins=row_origins(&recipient);
                let modes=field(snapshot,"dispatchModes");
                if origins.is_empty()||modes.as_object().is_none_or(|m|m.len()!=origins.len())||
                    origins.iter().any(|origin|!matches!(str_field(modes,origin),"DIRECT"|"REQUEST"))||
                    rows(field(&state["workflow"],"queue")).iter().any(|q|
                        str_field(q,"shipmentId")==shipment_id&&str_field(q,"status")!="CANCELLED"){
                    return Err("최초 인계 방식 및 출고지 기록을 확인하세요.".into());
                }
                // Actual costs are independent evidence. Do not fabricate a
                // zero, infer from customer charges, or learn parcel tariffs.
                let actual=origins.iter().map(|origin|((*origin).to_owned(),
                    field(field(ship,"actualFreight"),origin).clone()))
                    .collect::<serde_json::Map<String,Value>>();
                let group_id=str_field(ship,"groupId").to_owned();
                let actor=str_field(payload,"actor");
                let delivery=json!({"at":required_str(payload,"now")?,
                    "actor":if actor.is_empty(){super::terminology::UNASSIGNED_ACTOR}else{actor},
                    "fulfillmentMethod":method,"actual":actual,"versions":{},"recordIds":[]});
                set(&mut state["workflow"]["shipments"][si],"delivery",delivery.clone())?;
                append_event(&mut state,payload,"상품 인계 완료",&[shipment_id.to_string()],
                    Value::Null,delivery,&group_id)?;
                return Ok(json!({"state":state,"completed":true}));
            }
            validate_current_completion(&state,&order,&recipient,"PARCEL")?;
            let ship=state["workflow"]["shipments"][si].clone();
            let origins=row_origins(&recipient);
            for q in rows(field(&state["workflow"],"queue"))
                .iter().filter(|q|str_field(q,"shipmentId")==shipment_id) {
                if str_field(q,"status")=="EXPORTED" && flag(q,"fileOnly") {
                    return Err("공장 전달 확인 후 배송 완료를 처리하세요.".into());
                }
                if str_field(q,"status")=="QUEUED" {
                    return Err("공장 전달 또는 매장 발송 확인 후 배송 완료를 기록하세요.".into());
                }
            }
            // Native callers may request the saved per-origin actuals rather
            // than supplying a second editable copy of the same amounts.
            let stored=flag(payload,"useSavedActual");
            let mut saved=serde_json::Map::new();
            if stored{
                for origin in &origins{
                    let q=rows(field(&state["workflow"],"queue")).iter().find(|q|
                        str_field(q,"shipmentId")==shipment_id&&str_field(q,"origin")==*origin&&
                        str_field(q,"status")!="CANCELLED").ok_or("출고지별 발송 이력이 없습니다.")?;
                    let ready=match super::shipping::queue_dispatch_mode(q){
                        Some("DIRECT")=>str_field(q,"status")=="STORE_SENT",
                        Some("REQUEST")=>str_field(q,"status")=="EXPORTED"&&!flag(q,"fileOnly"),
                        _=>false,
                    };
                    if !ready||!super::factory_reply::valid_tracking(str_field(field(&ship,"tracking"),origin)){
                        return Err("모든 출고지의 발송 및 운송장번호를 확인하세요.".into());
                    }
                    let value=field(&ship,"actualFreight").get(*origin)
                        .cloned().unwrap_or_else(||if matches!(*origin,"STORE"|"FACTORY"){
                            field(&recipient,"actualFreight").clone()
                        }else{Value::Null});
                    saved.insert((*origin).to_owned(),value);
                }
            }
            let saved=Value::Object(saved);
            let actual=if stored{&saved}else{req(payload,"actual")?};
            for origin in &origins {
                if safe(field(actual,origin)).is_none() {
                    return Err("출고지별 택배 운임을 확인하세요.".into());
                }
            }
            if !has_value(field(&state,"shipping")) {
                return Err("배송 완료에 적용할 운임표가 없습니다.".into());
            }
            let reco=super::shipping::recommend_for_recipient(&order,&state,&recipient)?;
            let bundles=rows(field(&reco,"bundles")).to_vec();
            let native_combo;
            let native_delivery;
            let (combo_ids,delivery_ids)=if stored{
                let id=required_str(payload,"eventId")?;
                native_combo=bundles.iter().enumerate().map(|(i,_)|json!(format!("{id}:combo:{i}"))).collect::<Vec<_>>();
                native_delivery=bundles.iter().enumerate().map(|(i,_)|json!(format!("{id}:delivery:{i}"))).collect::<Vec<_>>();
                (native_combo.as_slice(),native_delivery.as_slice())
            }else{(rows(req(payload,"combinationIds")?),rows(req(payload,"deliveryIds")?))};
            if bundles.len()!=combo_ids.len() || bundles.len()!=delivery_ids.len() {
                return Err("출고지별 운임 확인 기록 ID가 누락되었습니다.".into());
            }
            let now=required_str(payload,"now")?.to_string();
            let actor=if str_field(payload,"actor").is_empty() {super::terminology::UNASSIGNED_ACTOR}
                else {str_field(payload,"actor")}.to_string();
            let group_id=str_field(&ship,"groupId").to_string();
            let mut record_ids=Vec::new();
            let mut versions=serde_json::Map::new();
            let confirmed_version=if has_value(field(&ship,"confirmedFreightVersion")) {
                field(&ship,"confirmedFreightVersion").clone()
            } else {field(&reco,"version").clone()};
            for (index,bundle) in bundles.iter().enumerate() {
                let origin=str_field(bundle,"origin");
                let amount=safe(field(actual,origin))
                    .ok_or("출고지별 택배 운임을 확인하세요.")?;
                let client=party(&state,&order).unwrap_or(&Value::Null);
                let exempt=(if super::sales_channel_decision::is_current_order(&state,&order){
                    super::shipping::reception_client_exempt(&order,&state,client)?
                }else{flag(client,"shippingFeeExcluded")}) && !flag(&recipient,"quickDelivery");
                let applied=super::remote_delivery::multiply_shipment(
                    safe(field(field(&ship,"charges"),origin)),&recipient,&ship,&order);
                let current=super::sales_channel_decision::current_shipment_terms(&state,&order,client,&recipient)?;
                let free_parcel=super::shipping::parcel_charge_waived(&order,&recipient,current.as_ref().map(|(kind,_,_)|*kind),
                    current.as_ref().and_then(|(_,_,freight)|freight.as_ref()),shipment_freight_code(&order,&recipient));
                let (charged,_)=super::shipping::billing_charge(applied,exempt||free_parcel,
                    shipment_freight_code(&order,&recipient));
                let charged=charged.ok_or("청구 운임 확인 필요")?;
                let applied=if has_value(field(&ship,"latestRecipient")) {None}
                    else {rows(field(&ship,"appliedBundles")).iter()
                        .find(|b|str_field(b,"origin")==origin)};
                let key=applied.map(|v|field(v,"key")).unwrap_or_else(||field(bundle,"key")).clone();
                let basis_versions=applied.map(|v|field(v,"versions"))
                    .unwrap_or_else(||field(bundle,"versions")).clone();
                if let Some(map)=basis_versions.as_object() {
                    for (key,v) in map {versions.insert(key.clone(),v.clone());}
                }
                let combo_id=combo_ids[index].as_str().filter(|v|!v.is_empty())
                    .ok_or("운임 조합 ID 누락")?.to_string();
                let delivery_id=delivery_ids[index].as_str().filter(|v|!v.is_empty())
                    .ok_or("배송 증빙 ID 누락")?.to_string();
                let learn=if let Some((_,method,freight))=current{
                    method=="PARCEL"&&freight.as_ref().is_some_and(super::sales_channel_policy::FreightPolicy::uses_delivery_group)
                        &&!flag(&recipient,"quickDelivery")
                }else{super::shipping::parcel_combination_allowed(&order,&recipient)};
                if (learn && find_by_id(field(field(&state,"shipping"),"combinations"),&combo_id).is_some())
                    || find_by_id(field(field(&state,"workflow"),"deliveries"),&delivery_id).is_some() {
                    return Err("운임 및 배송 증빙 ID가 중복됩니다.".into());
                }
                if rows(field(field(&state,"workflow"),"deliveries")).iter().any(|d|
                    str_field(d,"shipmentId")==shipment_id && str_field(d,"origin")==origin) {
                    return Err("같은 배송 건 / 출고지의 배송 완료 기록이 중복됩니다.".into());
                }
                // A 2x locality delivery is valid historical evidence,
                // but its actual charge must NEVER become a universal
                // product-combination base tariff for normal addresses.
                let remote_state=super::remote_delivery::resolve_shipment(&recipient,&ship,&order)?;
                let remote_selected=flag(&remote_state,"checked");
                // Even if staff unchecked an auto/review locality, an actual
                // island delivery fee must not replace a normal destination's
                // reusable base tariff for this product combination.
                let remote_candidate=matches!(str_field(&remote_state,"status"),"auto"|"review");
                let eligible_base=learn && !remote_selected && !remote_candidate;
                let current_basis=super::shipping::dispatch_basis(&state["shipping"],origin);
                let basis=applied.and_then(|b|field(b,"dispatchBasis").as_i64()).unwrap_or(1);
                let global_epoch=field(field(&state,"shipping"),"epoch").as_i64().unwrap_or(1);
                let epoch=field(&ship,"appliedEpoch").as_i64().unwrap_or(global_epoch);
                let active=eligible_base && epoch==global_epoch && basis==current_basis
                    && basis_versions==*field(bundle,"versions");
                if active {
                    for previous in state["shipping"]["combinations"].as_array_mut()
                        .ok_or("운임 조합 목록 오류")? {
                        if field(previous,"key")==&key && flag(previous,"active") &&
                            field(previous,"epoch")==&json!(epoch) && super::shipping::combination_basis(previous)==basis {
                            set(previous,"active",json!(false))?;
                        }
                    }
                }
                let count=if learn{rows(field(&state["workflow"],"deliveries")).iter().filter(|d|{
                    let prior_combo=find_by_id(field(&state["shipping"],"combinations"),
                        str_field(d,"combinationId"));
                    prior_combo.is_some_and(|c|field(c,"key")==&key && super::shipping::combination_basis(c)==basis) &&
                        field(d,"version")==&confirmed_version
                }).count()+1}else{0};
                let combination=json!({"id":combo_id,"key":key,"epoch":epoch,"dispatchBasis":basis,
                    "versions":basis_versions,"charge":amount,"actual":amount,
                    "observedCharge":charged,"shipmentId":shipment_id,
                    "verifiedAt":now,"at":now,"active":active,
                    "sampleCount":count,"description":field(bundle,"description")});
                if learn{
                    state["shipping"]["combinations"].as_array_mut()
                        .ok_or("운임 조합 목록 오류")?.push(combination);
                }
                let items=rows(field(bundle,"items")).iter().map(|item|{
                    let pid=str_field(item,"productId");
                    let product=find_by_id(field(&state,"products"),pid);
                    json!({"productId":field(item,"productId"),
                        "variantId":field(item,"variantId"),"quantity":field(item,"quantity"),
                        "shippingGroupId":if let Some(group)=basis_versions[format!("assignment:{pid}")].as_str(){
                            (group!="individual"&&!group.is_empty()).then_some(group)
                        }else{
                            product.map(|p|super::shipping::shipping_group_id_at(p,&state["shipping"],origin))
                                .filter(|id|!id.is_empty())
                        }})
                }).collect::<Vec<_>>();
                let record=json!({"id":delivery_id,"shipmentId":shipment_id,
                    "recipientId":field(&ship,"recipientId"),
                    "origin":origin,"at":now,"actor":actor,"items":items,
                    "bundles":null,"charge":charged,"actual":amount,
                    "version":confirmed_version,"combinationId":if learn{json!(combo_id)}else{Value::Null}});
                state["workflow"]["deliveries"].as_array_mut()
                    .ok_or("배송 증빙 목록 오류")?.push(record);
                if learn{record_ids.push(combo_id);}
            }
            let delivery=json!({"at":now,"actor":actor,"actual":actual,
                "versions":Value::Object(versions),"recordIds":record_ids});
            set(&mut state["workflow"]["shipments"][si],"delivery",delivery.clone())?;
            append_event(&mut state,payload,"실제 배송 완료 / 운임 검증",
                &[shipment_id.to_string()],Value::Null,delivery,&group_id)?;
            Ok(json!({"state":state,"completed":true}))
        }
        _ => Err(format!("지원하지 않는 업무 action: {action}")),
    }
}


#[cfg(test)]
mod remote_freight_multiplier_tests {
    use super::*;
    #[test]
    fn invoice_uses_one_checked_multiplier_on_summed_undoubled_base_charges() {
        let ship=json!({"charges":{"FACTORY":3000,"STORE":2500}});
        let mut recipient=json!({
            "address":"제주특별자치도 서귀포시 대정읍 테스트로 3",
            "items":[{"origin":"FACTORY"},{"origin":"STORE"}]
        });
        let mut order=json!({"freightCode":"010"});
        assert_eq!(fee_total(&ship,&recipient,&order),Some(11000));
        let old_paid=json!({"charges":{"FACTORY":3000,"STORE":2500},"step":2});
        assert_eq!(fee_total(&old_paid,&recipient,&order),Some(5500));
        recipient["remoteDelivery"]=json!({
            "address":"제주특별자치도 서귀포시 대정읍 테스트로 3",
            "checked":false,"manual":true
        });
        assert_eq!(fee_total(&ship,&recipient,&order),Some(5500));
        recipient["remoteDelivery"]["checked"]=json!(true);
        assert_eq!(fee_total(&ship,&recipient,&order),Some(11000));
        order["freightCode"]=json!("020");
        assert_eq!(fee_total(&ship,&recipient,&order),Some(0));
    }
}

#[cfg(test)]
mod shipment_read_migration_tests {
    use super::*;
    #[test]
    fn master_and_frozen_party_come_from_native_and_freight_null_is_authoritative(){
        let state=json!({
            "clients":[{"id":"c","name":"현재 거래처"}],
            "orders":[
                {"id":"active","clientId":"c","recipients":[{"id":"r1","actualFreight":2500}]},
                {"id":"frozen","clientId":"c","confirmedAt":"2026-11-18",
                 "clientSnapshot":{"id":"c","name":"확정 당시 거래처"},
                 "recipients":[{"id":"r2","actualFreight":3000}]}
            ],
            "workflow":{"shipments":[
                {"id":"s1","orderId":"active","recipientId":"r1",
                 "actualFreight":{"FACTORY":null,"STORE":0}},
                {"id":"s2","orderId":"frozen","recipientId":"r2"}
            ]}
        });
        let result=read_shipments(&json!({"state":state})).unwrap();
        assert_eq!(result["shipments"][0]["client"]["name"],"현재 거래처");
        assert_eq!(result["shipments"][0]["actualFreight"]["FACTORY"],Value::Null);
        assert_eq!(result["shipments"][0]["actualFreight"]["STORE"],0);
        assert_eq!(result["shipments"][1]["client"]["name"],"확정 당시 거래처");
        assert_eq!(result["shipments"][1]["actualFreight"]["FACTORY"],3000);
        assert_eq!(result["shipments"][1]["actualFreight"]["STORE"],3000);
    }
}
 
#[cfg(test)]
mod workflow_freight_edit_tests {
    use super::*;

    fn state()->Value{
        json!({
            "clients":[{
                "id":"c","name":"가상 거래처","payment":"PREPAID",
                "shippingFeeExcluded":false
            }],
            "orders":[{
                "id":"o","clientId":"c","orderType":"AGENCY",
                "freightCode":"010","recipients":[{
                    "id":"r","name":"가상 수취인",
                    "address":"제주특별자치도 서귀포시 대정읍 테스트로 3",
                    "freightCode":"010",
                    "items":[{"id":"i","origin":"FACTORY","quantity":1}],
                    "shippingCharges":{"FACTORY":null}
                }]
            }],
            "workflow":{
                "groups":[{"id":"g","needsNotice":false}],
                "shipments":[{
                    "id":"s","orderId":"o","recipientId":"r","groupId":"g",
                    "step":1,"completedAt":{},"charges":{"FACTORY":null},
                    "transferred":false,"rechecks":[]
                }],
                "events":[],"confirmations":[],"payments":[]
            }
        })
    }

    #[test]
    fn applied_remote_freight_is_normalized_to_base_before_saving(){
        let result=apply(&json!({
            "state":state(),"action":"set_shipment_freight",
            "groupId":"g","shipmentId":"s","origin":"FACTORY",
            "appliedCharge":6000,"remoteChecked":true,
            "eventId":"event-freight-remote","now":"2026-11-25T08:00:00+09:00",
            "actor":"검증 담당자"
        })).expect("workflow freight edit");
        let next=&result["state"];
        assert_eq!(next["workflow"]["shipments"][0]["charges"]["FACTORY"],3000);
        assert_eq!(next["orders"][0]["recipients"][0]["shippingCharges"]["FACTORY"],3000);
        assert_eq!(next["orders"][0]["recipients"][0]["remoteDelivery"]["checked"],true);
        assert_eq!(fee_total(
            &next["workflow"]["shipments"][0],
            &next["orders"][0]["recipients"][0],
            &next["orders"][0]
        ),Some(6000));
        assert_eq!(next["workflow"]["shipments"][0]["step"],1);
        assert_eq!(next["workflow"]["shipments"][0]["transferred"],false);
    }

    #[test]
    fn clearing_manual_freight_does_not_copy_other_automatic_origins(){
        let mut input=state();
        input["orders"][0]["recipients"][0]["items"]=json!([
            {"id":"i","origin":"FACTORY","quantity":1},
            {"id":"j","origin":"STORE","quantity":1}
        ]);
        input["orders"][0]["recipients"][0]["shippingCharges"]=json!({"FACTORY":7000});
        input["workflow"]["shipments"][0]["charges"]=json!({"FACTORY":7000,"STORE":2500});
        input["workflow"]["shipments"][0]["chargeMode"]=json!("MANUAL");
        let next=apply(&json!({"state":input,"action":"set_shipment_freight",
            "groupId":"g","shipmentId":"s","origin":"FACTORY","appliedCharge":null,
            "eventId":"clear","now":"2026-11-27T00:00:00+09:00"})).unwrap()["state"].clone();
        assert_eq!(next["orders"][0]["recipients"][0]["shippingCharges"],json!({"FACTORY":null}));
        assert_eq!(next["workflow"]["shipments"][0]["charges"]["FACTORY"],Value::Null);
        assert_eq!(next["workflow"]["shipments"][0]["charges"]["STORE"],2500);
        assert_eq!(next["workflow"]["shipments"][0]["chargeMode"],"AUTO");
    }

    #[test]
    fn workflow_freight_code_and_remote_override_are_independently_editable(){
        let result=apply(&json!({
            "state":state(),"action":"set_shipment_freight",
            "groupId":"g","shipmentId":"s","origin":"FACTORY",
            "freightCode":"020","remoteChecked":false,
            "eventId":"event-freight-options","now":"2026-11-25T08:01:00+09:00",
            "actor":"검증 담당자"
        })).expect("workflow freight options");
        let next=&result["state"];
        assert_eq!(next["orders"][0]["recipients"][0]["freightCode"],"020");
        assert_eq!(next["orders"][0]["recipients"][0]["remoteDelivery"]["checked"],false);
        assert_eq!(fee_total(
            &next["workflow"]["shipments"][0],
            &next["orders"][0]["recipients"][0],
            &next["orders"][0]
        ),Some(0));
    }

    #[test]
    fn cod_freight_amount_cannot_be_manually_edited(){
        let result=apply(&json!({
            "state":state(),"action":"set_shipment_freight",
            "groupId":"g","shipmentId":"s","origin":"FACTORY",
            "freightCode":"020","appliedCharge":3000,
            "eventId":"event-freight-cod","now":"2026-11-25T08:02:00+09:00",
            "actor":"검증 담당자"
        }));
        assert!(result.unwrap_err().contains("착불 운임은 직접 수정할 수 없습니다."));
    }
}

#[cfg(test)]
mod stage_effect_tests{
    use super::*;
    #[test]
    fn identical_effective_freight_keeps_stage_even_when_charge_mode_changes(){
        let order=json!({"freightCode":"010"});
        let mut row=json!({"address":"서울 주소","items":[{"origin":"FACTORY"}]});
        let mut ship=json!({"step":3,"charges":{"FACTORY":3000},"chargeMode":"AUTO"});
        let old=freight_effect(&ship,&row,&order);
        ship["chargeMode"]=json!("MANUAL");
        row["shippingCharges"]=json!({"FACTORY":3000});
        assert!(same_freight_effect(old.clone(),freight_effect(&ship,&row,&order)));
        ship["charges"]["FACTORY"]=json!(4000);
        assert!(!same_freight_effect(old,freight_effect(&ship,&row,&order)));
    }
}

#[cfg(test)]
mod undo_approval_history_tests{
    use super::*;
    #[test]
    fn undo_preserves_original_approval_and_invalidates_only_affected_shipment(){
        let mut state=json!({"workflow":{"confirmations":[{"id":"c","shipmentIds":["a","b"],
            "amount":3000,"allocations":[{"shipmentId":"a","amount":1000},{"shipmentId":"b","amount":2000}]}],
            "payments":[{"id":"p","amount":1000}],"events":[]}});
        let before=state.clone();
        let request=json!({"eventId":"undo","now":"2026-11-27"});
        invalidate_cancelled_approvals(&mut state,&request,"g",&["a".into()]).unwrap();
        assert_eq!(state["workflow"]["confirmations"],before["workflow"]["confirmations"]);
        assert_eq!(state["workflow"]["payments"],before["workflow"]["payments"]);
        assert_eq!(state["workflow"]["events"][0]["shipmentIds"],json!(["a"]));
        assert_eq!(state["workflow"]["events"][0]["before"],"c");
        invalidate_cancelled_approvals(&mut state,&request,"g",&["a".into()]).unwrap();
        assert_eq!(state["workflow"]["events"].as_array().unwrap().len(),1);
        invalidate_cancelled_approvals(&mut state,&json!({"eventId":"undo2","now":"2026-11-27"}),"g2",&["b".into()]).unwrap();
        assert_eq!(state["workflow"]["events"][1]["shipmentIds"],json!(["b"]));
    }
}

#[cfg(test)]
mod quick_delivery_workflow_tests{
    use super::*;

    fn frozen_fulfillment(method:&str)->Value{
        json!({"id":"o","clientId":"c","orderType":"AGENCY","confirmedAt":"2026-12-14",
            "salesChannelId":"channel","confirmationSnapshot":{"data":{"salesChannelId":"channel"},
                "salesChannelTerms":{"transactionType":"B2B","fulfillmentMethod":method,
                    "freight":if super::super::sales_channel_policy::policy_has_parcel(method){json!("DELIVERY_GROUP")}else{Value::Null}}}})
    }

    #[test]
    fn current_transfer_and_completion_do_not_reinterpret_frozen_fulfillment(){
        let state=json!({"settings":{"dispatchLocations":[{"id":"STORE","mode":"DIRECT","active":true,
            "fulfillmentMethods":["PARCEL","QUICK","CARGO","SELF_DELIVERY","PICKUP","OTHER"]}]}});
        let mut row=json!({"items":[{"origin":"STORE"}],"quickDelivery":false});
        let parcel=frozen_fulfillment("PARCEL");
        let quick=frozen_fulfillment("QUICK");
        assert!(validate_current_transfer(&state,&parcel,&row).is_ok());
        assert!(validate_current_transfer(&state,&quick,&row).is_err());
        assert!(validate_current_completion(&state,&parcel,&row,"PARCEL").is_ok());
        assert!(validate_current_completion(&state,&quick,&row,"PARCEL").is_err());
        row["quickDelivery"]=json!(true);
        assert!(validate_current_transfer(&state,&quick,&row).is_ok());
        assert!(validate_current_transfer(&state,&parcel,&row).is_err());
        assert!(validate_current_completion(&state,&quick,&row,"QUICK").is_ok());
        row["quickDelivery"]=json!(false);
        for method in ["CARGO","SELF_DELIVERY","PICKUP","DIRECT_HANDOVER","OTHER"]{
            let order=frozen_fulfillment(method);
            assert!(validate_current_transfer(&state,&order,&row).is_ok());
            assert!(validate_current_completion(&state,&order,&row,"PARCEL").is_err());
            assert!(validate_current_completion(&state,&order,&row,"QUICK").is_err());
        }
        let mixed=frozen_fulfillment(super::super::sales_channel_policy::PARCEL_QUICK);
        assert!(validate_current_transfer(&state,&mixed,&row).is_ok());
        assert!(validate_current_completion(&state,&mixed,&row,"PARCEL").is_ok());
        assert!(validate_current_completion(&state,&mixed,&row,"QUICK").is_err());
        row["quickDelivery"]=json!(true);
        assert!(validate_current_transfer(&state,&mixed,&row).is_ok());
        assert!(validate_current_completion(&state,&mixed,&row,"QUICK").is_ok());
        assert!(validate_current_completion(&state,&mixed,&row,"PARCEL").is_err());
        row["quickDelivery"]=json!(false);
        row["items"][0]["origin"]=json!("missing");
        assert!(validate_current_transfer(&state,&parcel,&row).is_err());
        // The historical path has no frozen v2 policy requirement.
        assert!(validate_current_transfer(&state,&json!({"orderType":"AGENCY"}),&row).is_ok());
        assert!(validate_current_completion(&state,&json!({"orderType":"AGENCY"}),&row,"PARCEL").is_ok());
    }

    #[test]
    fn explicit_nonparcel_handover_is_not_a_parcel_delivery_or_cost_approval(){
        for method in ["CARGO","SELF_DELIVERY","PICKUP","DIRECT_HANDOVER","OTHER"]{
            let mut order=frozen_fulfillment(method);
            order["recipients"]=json!([{"id":"r","items":[{"origin":"STORE"}]}]);
            let state=json!({"orders":[order],"workflow":{"queue":[],"events":[],"shipments":[{
                "id":"s","orderId":"o","recipientId":"r","groupId":"g","step":4,"transferred":true,
                "fulfillmentSnapshot":{"method":method,"dispatchModes":{"STORE":"DIRECT"},
                    "total":1000,"subtotal":1000,"shipping":0,"vat":0}}]}});
            let mut request=json!({"state":state,"shipmentId":"s","action":"complete_delivery",
                "eventId":"handover","now":"2026-12-14T00:00:00Z"});
            assert!(apply(&request).is_err());
            request["value"]=json!({"handoverConfirmed":true});
            let next=apply(&request).unwrap()["state"].clone();
            let ship=&next["workflow"]["shipments"][0];
            assert_eq!(ship["delivery"]["fulfillmentMethod"],method);
            assert!(ship["delivery"]["actual"]["STORE"].is_null());
            assert!(ship["actualFreight"].is_null());
            assert_eq!(next["workflow"]["queue"],json!([]));
            assert_eq!(shipment_totals(&next,"s").unwrap()["total"],1000);
            assert_eq!(dispatch_state(&next,"o").unwrap()["status"],"처리 완료");
            request["state"]=next.clone();
            assert_eq!(apply(&request).unwrap()["state"],next);
            request["action"]=json!("restore_shipment");
            assert!(apply(&request).is_err());
        }
    }

    #[test]
    fn quick_frozen_snapshot_preserves_bill_without_excel_queue(){
        let ship=json!({"id":"s","transferred":true,"quickSnapshot":{"total":75000,"shipping":25000}});
        let state=json!({"workflow":{"queue":[]}});
        assert_eq!(frozen_snapshot(&state,&ship).unwrap()["total"],75000);
        let mut restored=ship.clone();restored["transferred"]=json!(false);
        assert!(frozen_snapshot(&state,&restored).is_none());
    }
    #[test]
    fn quick_collect_still_tracks_the_manual_fee_without_billing_it(){
        let row=json!({"quickDelivery":true,"freightCode":"020","items":[{"origin":"FACTORY"}]});
        let ship=json!({"charges":{"FACTORY":25000}});
        let order=json!({});
        assert_eq!(fee_total(&ship,&row,&order),Some(0));
        assert_eq!(freight_effect(&ship,&row,&order).unwrap()["amounts"]["FACTORY"],25000);
    }
}

#[cfg(test)]
#[test]
fn handover_request_copy_uses_only_pending_requested_origin_items(){
    let mut ship=json!({"transferred":true,"fulfillmentSnapshot":{"method":"PICKUP",
        "dispatchModes":{"FACTORY":"REQUEST","STORE":"DIRECT"}}});
    let order=json!({});
    let row=json!({"name":"가상 수취인","address":"가상 배송 주소","phone":"010-0000-0000",
        "items":[{"name":"요청 상품","origin":"FACTORY","quantity":2,"unitPrice":10000},
                 {"name":"직접 상품","origin":"STORE","quantity":1}]});
    let request=handover_request_text(&ship,&order,&row,"FACTORY").unwrap();
    assert!(request.contains("요청 상품 2개"));
    assert!(!request.contains("직접 상품")&&!request.contains("가상 배송 주소")&&!request.contains("10000"));
    assert!(handover_request_text(&ship,&order,&row,"STORE").is_none());
    ship["fulfillmentSnapshot"]["method"]=json!("DIRECT_HANDOVER");
    let request=handover_request_text(&ship,&order,&row,"FACTORY").unwrap();
    assert!(request.contains("직접 인계 출고 요청")&&request.contains("가상 배송 주소"));
    assert!(request.contains("요청 상품 2개")&&!request.contains("직접 상품"));
    let mut no_address=row.clone();no_address["address"]=json!("");
    assert!(!handover_request_text(&ship,&order,&no_address,"FACTORY").unwrap().contains("주소:"));
    ship["delivery"]=json!({"at":"2026-12-14"});
    assert!(handover_request_text(&ship,&order,&row,"FACTORY").is_none());
}

#[cfg(test)]
#[test]
fn current_payment_stage_uses_existing_allocations_not_legacy_flags(){
    let account=json!({"id":"a","bank":"가상 은행","number":"123","holder":"가상 사업자"});
    let mut state=json!({
        "settings":{"accounts":[account],"dispatchLocations":[
            {"id":"STORE","name":"가상 매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PICKUP"]}]},
        "clients":[{"id":"c","name":"가상 거래처","payment":"POSTPAID"}],
        "products":[{"id":"p","variants":[{"id":"v"}]}],
        "orders":[{"id":"o","clientId":"c","orderType":"AGENCY","salesChannelId":"channel",
            "confirmedAt":"2026-12-14","pricesLocked":true,"paid":true,"postpaidApproved":true,
            "clientSnapshot":{"id":"c","name":"가상 거래처","payment":"POSTPAID"},
            "confirmationSnapshot":{"data":{"salesChannelId":"channel"},
                "salesChannelTerms":{"transactionType":"B2C","fulfillmentMethod":"PICKUP","freight":null}},
            "applyVat":false,"freightCode":"010",
            "recipients":[{"id":"r","name":"가상 수취인","phone":"01000000000",
                "items":[{"id":"i","name":"가상 상품","origin":"STORE","productId":"p","variantId":"v",
                    "quantity":1,"quantityConfirmed":true,"unitPrice":1000}]}]}],
        "workflow":{"groups":[{"id":"g","dealerId":"c","accountMode":"MANUAL","accountId":"a","notices":[],"needsNotice":false}],
            "shipments":[{"id":"s","groupId":"g","orderId":"o","recipientId":"r","step":3,
                "legacyApproval":true,"charges":{"STORE":0},"transferred":false}],
            "payments":[],"confirmations":[],"events":[]}
    });
    let has_due=|state:&Value|stage_issues(state,"g",4).unwrap().iter().any(|m|m.contains("입금 청구"));
    let due=|state:&Value|payment_due(state,&state["workflow"]["shipments"][0],
        &state["orders"][0],&state["orders"][0]["clientSnapshot"]).unwrap();
    assert_eq!(due(&state),Some(1000));
    assert!(has_due(&state));
    state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["transactionType"]=json!("B2B");
    assert!(!has_due(&state)); // permitted dealer credit uses the existing stage
    state["orders"][0]["clientSnapshot"]["payment"]=json!("PREPAID");
    assert!(has_due(&state));
    state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["transactionType"]=json!("B2C");
    state["orders"][0]["clientSnapshot"]["payment"]=json!("POSTPAID");
    let payment=|state:&Value,id:&str,amount:i64|apply(&json!({
        "state":state,"action":"record_payment","groupId":"g","paidAmount":amount,
        "paidAt":"2026-12-14T00:00:00Z","now":"2026-12-14T00:00:00Z",
        "paymentId":id,"eventId":format!("event-{id}"),"allocationIds":[format!("allocation-{id}")],
        "allocations":[{"shipmentId":"s","amount":amount}]
    })).unwrap()["state"].clone();
    state=payment(&state,"partial",400);
    assert_eq!(due(&state),Some(600));
    assert!(has_due(&state));
    state=payment(&state,"remaining",600);
    assert_eq!(due(&state),Some(0));
    assert!(!has_due(&state));
    assert_eq!(state["workflow"]["shipments"][0]["step"],3);
    assert_eq!(state["workflow"]["confirmations"],json!([]));
}

#[cfg(test)]
mod v4_directory_account_tests{
    use super::*;

    #[test]
    fn legacy_client_default_is_ignored_but_explicit_order_history_is_retained(){
        let state=json!({"settings":{"defaultBusinessId":"program",
            "businessProfiles":[{"id":"program","name":"program"},{"id":"obsolete","name":"old"}],
            "salesChannels":[{"id":"selected","businessId":"program"}]}});
        let client=json!({"id":"c","defaultBusinessId":"obsolete","preferredAccountId":"a"});
        let mut open=json!({"orderType":"AGENCY"});
        assert!(capture_order_directory(&state,&mut open,&client).is_ok());
        assert_eq!(open["businessId"],"program");
        let mut no_program=state.clone();
        no_program["settings"].as_object_mut().unwrap().remove("defaultBusinessId");
        let no_link=json!({"orderType":"AGENCY"});
        assert!(directory_context(&no_program,&no_link,&client).is_none());
        let old=json!({"businessId":"obsolete","businessName":"frozen","confirmedAt":"2026-12-05"});
        assert_eq!(directory_business_name(&state,&old,&client),Some("frozen"));
    }

    #[test]
    fn detached_paths_admit_orders_and_resolve_explicit_accounts(){
        let state=json!({"settings":{
            "accounts":[{"id":"a"},{"id":"partner"},{"id":"manual"},{"id":"business"}],
            "salesChannels":[{"id":"detached","accountId":"a"},{"id":"linked","accountId":"a","businessId":"b"},
                {"id":"old","businessId":"b"},{"id":"archived","active":false}],
            "businessProfiles":[{"id":"b","name":"tax name","accountId":"business"}]
        }});
        let client=Value::Null;
        let mut order=json!({"orderType":"DEALER","salesChannelId":"detached"});
        assert!(capture_order_directory(&state,&mut order,&client).is_ok());
        assert!(order.get("businessId").is_none());
        assert_eq!(str_field(account_for(&state,&Value::Null,&order,&client).unwrap(),"id"),"a");
        let partner=json!({"preferredAccountId":"partner"});
        assert_eq!(str_field(account_for(&state,&Value::Null,&order,&partner).unwrap(),"id"),"partner");
        let manual=json!({"accountMode":"MANUAL","accountId":"manual"});
        assert_eq!(str_field(account_for(&state,&manual,&order,&partner).unwrap(),"id"),"manual");
        order["salesChannelId"]=json!("linked");
        assert_eq!(str_field(account_for(&state,&Value::Null,&order,&client).unwrap(),"id"),"a");
        order["salesChannelId"]=json!("archived");
        assert!(capture_order_directory(&state,&mut order,&client).is_err());
        let mut next=json!({"orderType":"DEALER","salesChannelId":"old"});
        capture_order_directory(&state,&mut next,&client).unwrap();
        next["confirmedAt"]=json!("2026-12-20");
        assert!(account_for(&state,&Value::Null,&next,&client).is_none());
        let historical=json!({"salesChannelId":"old","businessId":"b","confirmedAt":"2026-12-19"});
        assert_eq!(str_field(account_for(&state,&Value::Null,&historical,&client).unwrap(),"id"),"business");
    }
}
