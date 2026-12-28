//! Final manual classification, ported from src/orders/manual-classification.ts::applyManual.
//! The grid keeps local UI draft state; this reducer exclusively owns the
//! application of rows, evidence ownership and issue resolution updates.
use serde_json::{json, Value, Map};
use super::super::recognition::postcode;
use super::{field, flag, has_value, req, required_str, rows, set, str_field};

// Exact single-cell quantity syntax from parser.ts::quantities and
// manual-classification.ts::setManualValue. A draft can contain a partial
// input, so invalid values yield null rather than an error.
fn quantity_from_input(input: &str) -> Value {
    let text = input.trim();
    if text.is_empty() { return Value::Null; }
    let integer = if !text.is_empty() && text.bytes().all(|b|b.is_ascii_digit()) {
        text.parse::<i64>().ok()
    } else {
        let korean = [("하나",1),("둘",2),("셋",3),("다섯",5),
            ("여섯",6),("일곱",7),("여덟",8),("아홉",9),
            ("한",1),("두",2),("세",3),("네",4),("넷",4),("열",10),
            ("일",1),("이",2),("삼",3),("사",4),("오",5),
            ("육",6),("칠",7),("팔",8),("구",9),("십",10)];
        let prefix = regex::Regex::new(r"(?i)^(\d+|다섯|여섯|일곱|여덟|아홉|하나|둘|셋|넷|한|두|세|네|열|일|이|삼|사|오|육|칠|팔|구|십)\s*(개|대|세트|ea|pcs)$").unwrap();
        let multiplier = regex::Regex::new(r"^[x×*]\s*(\d+)$").unwrap();
        if let Some(caps) = prefix.captures(text) {
            let word = caps.get(1).unwrap().as_str();
            word.parse::<i64>().ok().or_else(||korean.iter()
                .find(|(spelling,_)|*spelling==word).map(|(_,count)|*count))
        } else if let Some(caps) = multiplier.captures(text) {
            caps.get(1).and_then(|m|m.as_str().parse::<i64>().ok())
        } else { None }
    };
    integer.filter(|n|(1..=super::MAX_SAFE).contains(n))
        .map_or(Value::Null, |n|json!(n))
}
// Port of parser.ts::addressParts, used by the manual recipient address cell.
// Keys with no evidence must be absent (not null), matching JS undefined.
pub(super) fn manual_address_parts(value:&str)->Value{
    super::super::recognition::address_relation::address_info(value).2
}

fn pending_quantity(model: &Value) -> bool {
    rows(field(model, "rows")).iter().any(|r|
        rows(field(r, "items")).iter().any(|i|
            (!str_field(i, "productId").is_empty() ||
                !str_field(i, "name").trim().is_empty()) &&
            !super::issues::quantity_accepted(r,i)
        )
    )
}
fn valid_quantity_item(row:&Value,item:&Value)->bool{
    super::issues::quantity_accepted(row,item)
}
fn apply_final(payload:&Value,draft_preview:bool)->Result<Value,String>{
    let order=req(payload,"order")?;
    let model=req(payload,"model")?;
    if has_value(field(order,"confirmedAt")){
        return Err("정식 주문은 수동 분류로 변경할 수 없습니다.".into());
    }
    let model_rows=req(model,"rows")?.as_array().ok_or("배송 행이 없습니다.")?;
    if model_rows.is_empty(){return Err("배송 건수를 설정하세요.".into());}
    if !draft_preview {
        // The authoritative order commit and the explicit final manual
        // apply still require every product quantity to be confirmed.
        for row in model_rows {
            for item in rows(field(row,"items")){
                if (!str_field(item,"productId").is_empty()
                    || !str_field(item,"name").trim().is_empty())
                    && !valid_quantity_item(row,item) {
                    return Err("선택한 상품의 수량을 먼저 확정하세요.".into());
                }
            }
        }
    }
    let mut next=order.clone();
    super::document_review::copy_approvals(&mut next,model);
    set(&mut next,"recipients",json!(model_rows))?;
    set(&mut next,"manualClassification",json!({
        "blocks":field(model,"blocks"),"assignments":field(model,"assignments")
    }))?;
    let original=order.get("analysisRaw").filter(|value|!value.is_null())
        .unwrap_or_else(||field(order,"raw"));
    set(&mut next,"analysisRaw",original.clone())?;
    set(&mut next,"analysisClientId",field(order,"clientId").clone())?;
    set(&mut next,"pricesLocked",json!(false))?;
    super::shipping::resolve_reception_dispatch(field(payload,"state"),&mut next)?;
    let projected_assignments=next["manualClassification"]["assignments"].clone();
    let recipients=next.get_mut("recipients").and_then(Value::as_array_mut)
        .ok_or("배송 행이 없습니다.")?;
    for recipient in recipients.iter_mut(){
        super::issues::prune_validation_approvals(recipient);
        set(recipient,"sources",json!([]))?;
        if let Some(items)=recipient.get_mut("items").and_then(Value::as_array_mut){
            for item in items {
                set(item,"sources",json!([]))?;
            }
        }
    }
    let blocks=rows(field(model,"blocks"));
    let assignments=&projected_assignments;
    let assign_order=rows(field(payload,"assignmentOrder"));
    let mut ids=assign_order.iter().filter_map(Value::as_str)
        .map(str::to_owned).collect::<Vec<_>>();
    // No silent reordering: the frontend passes Object.keys(assignments).
    // A missing explicit order is invalid when assignment links exist.
    if assignments.as_object().is_some_and(|map|map.len()!=ids.len()) {
        return Err("수동 분류 원문 연결 순서가 일치하지 않습니다.".into());
    }
    let mut seen=std::collections::HashSet::new();
    for id in ids.drain(..) {
        if !seen.insert(id.clone()) {
            return Err("중복된 수동 원문 연결입니다.".into());
        }
        let Some(assignment)=assignments.get(&id) else {
            return Err("존재하지 않는 수동 원문 연결입니다.".into());
        };
        let Some(block)=blocks.iter().find(|b|str_field(b,"id")==id) else {continue};
        let Some(recipient)=recipients.iter_mut().find(|r|
            str_field(r,"id")==str_field(assignment,"recipientId")) else {continue};
        let mut span=block.clone();
        set(&mut span,"recipientId",field(recipient,"id").clone())?;
        let item_id=str_field(assignment,"itemId");
        set(&mut span,"targetId",if item_id.is_empty(){
            field(recipient,"id").clone()
        }else{json!(item_id)})?;
        set(&mut span,"field",field(assignment,"field").clone())?;
        if !item_id.is_empty(){
            if let Some(item)=recipient.get_mut("items").and_then(Value::as_array_mut)
                .and_then(|items|items.iter_mut().find(|item|str_field(item,"id")==item_id)){
                item.get_mut("sources").and_then(Value::as_array_mut)
                    .ok_or("상품 출처 정보 오류")?.push(span);
            }
        }else{
            recipient.get_mut("sources").and_then(Value::as_array_mut)
                .ok_or("수취인 출처 정보 오류")?.push(span);
        }
    }
    super::document_review::prune(&mut next);
    super::issues::synchronize(&mut next)?;
    Ok(json!({"order":next}))
}

pub(super) fn apply(payload: &Value) -> Result<Value, String> {
    let action = required_str(payload, "action")?;
    if action=="resolve_address_review"{
        let order=req(payload,"order")?;
        if !super::issues::address_review_editable(order){return Err("확정된 주문은 주소 보정할 수 없습니다.".into());}
        let mut model=req(payload,"model")?.clone();
        let cell=req(payload,"cell")?;
        let rid=required_str(cell,"recipientId")?;
        let request=req(payload,"value")?;
        let row=model["rows"].as_array_mut().and_then(|rows|rows.iter_mut().find(|row|str_field(row,"id")==rid))
            .ok_or("주소 보정 대상 수취인이 없습니다.")?;
        let review=super::issues::active_address_review(row).ok_or("주소 보정 후보가 변경되었습니다.")?;
        if review!=field(request,"review"){return Err("주소 보정 후보가 변경되었습니다.".into());}
        if field(request,"candidate").is_null(){
            // Keeping the source dismisses only this recommendation. It is
            // not an approval of unrelated address or document issues.
            row.as_object_mut().ok_or("배송 정보 오류")?.remove("addressReview");
            return Ok(json!({"model":model}));
        }
        let candidate=field(request,"candidate");
        if !matches!(str_field(review,"kind"),"NEAR_ADDRESS"|"POSTCODE_CONFLICT")
            ||!rows(field(review,"candidates")).contains(candidate){return Err("주소 보정 후보가 변경되었습니다.".into());}
        let verified=req(payload,"verifiedAddress")?;
        let official=field(verified,"officialAddress");
        let address=required_str(candidate,"address")?;
        let code=required_str(candidate,"postcode")?;
        if code.len()!=5||!code.bytes().all(|b|b.is_ascii_digit())||
            (!str_field(row,"postcode").is_empty()&&str_field(row,"postcode")!=code&&
                !(str_field(review,"kind")=="POSTCODE_CONFLICT"&&str_field(review,"officialPostcode")==code))||
            field(verified,"normalizedAddress")!=field(candidate,"address")||
            field(verified,"postcode")!=field(candidate,"postcode")||
            field(official,"verifiedAddress")!=field(candidate,"address")||
            field(official,"postcode")!=field(candidate,"postcode")||
            field(official,"dataDate")!=field(review,"dataDate")||
            field(official,"matchedAddress")!=field(candidate,"baseAddress"){
            return Err("공식 주소 보정 근거가 일치하지 않습니다.".into());
        }
        let mut result=apply(&json!({"action":"set_manual_recipient_field","model":model,
            "cell":{"recipientId":rid,"field":"address"},"value":format!("[{code}] {address}")}))?;
        let row=result["model"]["rows"].as_array_mut().and_then(|rows|rows.iter_mut().find(|row|str_field(row,"id")==rid))
            .ok_or("수정한 수취인 정보가 없습니다.")?;
        if str_field(row,"address")!=address||str_field(row,"postcode")!=code{return Err("주소 보정 결과가 일치하지 않습니다.".into());}
        set(row,"officialAddress",official.clone())?;
        set(row,"addressKind",json!(if field(official,"matchedAddress")==field(official,"roadAddress"){"ROAD"}else{"LOT"}))?;
        set(row,"addressStatus",json!(if super::issues::valid_address(address){"COMPLETE"}else{"INCOMPLETE"}))?;
        return Ok(result);
    }
    if action == "set_manual_recipient_field" {
        let mut model = req(payload,"model")?.clone();
        let cell = req(payload,"cell")?;
        let field_name = required_str(cell,"field")?;
        if field_name=="deliverySender"{
            let order=req(payload,"order")?;
            if has_value(field(order,"confirmedAt"))||has_value(field(order,"deletedAt"))||field(order,"pricesLocked")==true{
                return Err("확정된 주문의 송하인은 변경할 수 없습니다.".into());
            }
            let rid=required_str(cell,"recipientId")?;
            let row=model["rows"].as_array_mut().and_then(|rows|rows.iter_mut().find(|r|str_field(r,"id")==rid))
                .ok_or("배송 행을 선택하세요.")?;
            let value=payload.get("value").ok_or("송하인 정보가 없습니다.")?;
            if value.is_null(){
                row.as_object_mut().ok_or("배송 정보 오류")?.remove("deliverySender");
            }else{
                if !super::sender_profile::sender_complete(value){return Err("송하인 이름, 주소와 연락처를 확인하세요.".into());}
                let mut sender=json!({});
                for key in ["name","phone","mobile","address","postcode","officialAddress"]{
                    sender[key]=field(value,key).clone();
                }
                let snapshot=super::sender_profile::current_sender_snapshot(&sender);
                if !sender["officialAddress"].is_null()&&snapshot["officialAddress"].is_null(){
                    return Err("송하인 주소를 다시 검색하세요.".into());
                }
                row["deliverySender"]=snapshot;
            }
            return Ok(json!({"model":model}));
        }
        if !["name","address","phone","mobile","note"].contains(&field_name) {
            return Err("입력 필드를 확인하세요.".into());
        }
        let rid = required_str(cell,"recipientId")?;
        // An empty edit is a valid employee correction (clear a mistaken
        // source assignment). Require a string, not a non-empty string.
        let value = payload.get("value").and_then(Value::as_str)
            .ok_or("수동 분류 입력값은 문자열이어야 합니다.")?;
        let row = model["rows"].as_array_mut().ok_or("배송 행을 선택하세요.")?
            .iter_mut().find(|r|str_field(r,"id")==rid)
            .ok_or("배송 행을 선택하세요.")?;
        if field_name=="address" {
            let (address,code)=postcode::manual_address(value);
            let changed=str_field(row,"address")!=address;
            let postcode_changed=code.is_some_and(|code|str_field(row,"postcode")!=code);
            set(row,field_name,json!(address))?;
            if let Some(code)=code{
                set(row,"postcode",json!(code))?;
            }else if changed{
                // An old postal code must not travel with a corrected address.
                row.as_object_mut().ok_or("수취인 데이터 오류")?.remove("postcode");
            }
            set(row,"addressParts",manual_address_parts(address))?;
            let fields=row.as_object_mut().ok_or("수취인 데이터 오류")?;
            fields.remove("addressStatus");
            fields.remove("addressReview");
            if changed||postcode_changed{
                fields.remove("officialAddress");
                fields.remove("addressKind");
            }
            // A manual remote-delivery decision belongs to the exact
            // address. The previous checkbox must never survive a new one.
            fields.remove("remoteDelivery");
        }else{
            set(row,field_name,json!(value))?;
        }
        super::issues::prune_validation_approvals(row);
        if !field(row,"confirmedFields").is_array() {
            set(row,"confirmedFields",json!([]))?;
        }
        let confirmed = row["confirmedFields"].as_array_mut()
            .ok_or("수취인 확인 목록 오류")?;
        if !confirmed.iter().any(|v|v.as_str()==Some(field_name)) {
            confirmed.push(json!(field_name));
        }
        super::issues::prune_validation_approvals(row);
        return Ok(json!({"model":model}));
    }
    if action == "set_manual_unit_price" {
        let mut model=req(payload,"model")?.clone();
        let cell=req(payload,"cell")?;
        let rid=required_str(cell,"recipientId")?;
        let iid=required_str(cell,"itemId")?;
        let value=payload.get("value").ok_or("수정 단가 입력이 없습니다.")?;
        let parsed=super::manual_amount(value)?;
        let row=model["rows"].as_array_mut().ok_or("배송 행 목록 오류")?
            .iter_mut().find(|r|str_field(r,"id")==rid)
            .ok_or("수취인 ID를 확인하세요.")?;
        let item=row["items"].as_array_mut().ok_or("상품 목록 오류")?
            .iter_mut().find(|i|str_field(i,"id")==iid)
            .ok_or("상품 ID를 확인하세요.")?;
        if str_field(item,"productId").is_empty() || str_field(item,"variantId").is_empty(){
            return Err("등록된 상품 및 옵션을 확인한 뒤 단가를 수정하세요.".into());
        }
        if let Some(price)=parsed{
            // Explicit staff override, never a new customer tariff.
            // Repricing honours this field only in an editable draft.
            set(item,"manualUnitPrice",json!(price))?;
            set(item,"unitPrice",json!(price))?;
        }else{
            item.as_object_mut().ok_or("상품 데이터 오류")?.remove("manualUnitPrice");
            // The catalog price is resolved again by the native repricer.
            set(item,"unitPrice",Value::Null)?;
        }
        return Ok(json!({"model":model}));
    }
    if action == "set_manual_vat_settings" {
        // One authoritative reducer updates all recipients as an atomic
        // model revision, never N separate per-shipment UI clicks.
        let mut model=req(payload,"model")?.clone();
        let settings=req(payload,"value")?;
        let scope=required_str(settings,"scope")?;
        if !matches!(scope,"none"|"all"|"partial"){
            return Err("부가세 적용 범위를 선택하세요.".into());
        }
        let rate=settings["rateBps"].as_i64().filter(|bps|
            (0..=10_000).contains(bps)
        ).ok_or("부가세율은 0%~100% 범위에서 0.01% 단위로 입력하세요.")?;
        let applied=settings["recipientIds"].as_array()
            .ok_or("부가세 적용 배송건이 없습니다.")?;
        let rows=model["rows"].as_array_mut().ok_or("배송건 목록이 없습니다.")?;
        if rows.is_empty(){return Err("배송건이 없습니다.".into());}
        let ids=rows.iter().map(|row|str_field(row,"id").to_owned())
            .collect::<std::collections::HashSet<_>>();
        if ids.len()!=rows.len() || ids.contains(""){
            return Err("배송건 ID가 중복되거나 누락됐습니다.".into());
        }
        let mut chosen=std::collections::HashSet::new();
        for item in applied {
            let id=item.as_str().ok_or("배송건 ID 형식이 잘못됐습니다.")?;
            if !ids.contains(id) || !chosen.insert(id.to_owned()){
                return Err("부가세 적용 배송건이 중복되거나 변경됐습니다.".into());
            }
        }
        if scope=="partial" && (chosen.is_empty() || chosen.len()>=rows.len()){
            return Err("일부 적용은 전체 배송건 중 일부를 선택하세요.".into());
        }
        let mut recipient_edits=std::collections::HashMap::new();
        if let Some(input)=settings.get("recipientEdits"){
            for edit in input.as_array().ok_or("수취인별 부가세 설정을 확인해 주세요.")?{
                let rid=required_str(edit,"recipientId")?;
                let included=field(edit,"included").as_bool().ok_or("부가세 적용 여부를 선택해 주세요.")?;
                if !ids.contains(rid) || recipient_edits.insert(rid,included).is_some(){
                    return Err("수취인 목록이 바뀌었습니다. 다시 열어 주세요.".into());
                }
            }
        }
        let mut edits=std::collections::HashMap::new();
        if let Some(input)=settings.get("lineEdits"){
            for edit in input.as_array().ok_or("품목별 부가세 설정을 확인해 주세요.")?{
                let rid=required_str(edit,"recipientId")?;
                let row=rows.iter().find(|row|str_field(row,"id")==rid)
                    .ok_or("수취인 목록이 바뀌었습니다. 다시 열어 주세요.")?;
                let known=field(row,"items").as_array().map(Vec::as_slice).unwrap_or_default();
                let items=field(edit,"items").as_object().ok_or("품목별 부가세 설정을 확인해 주세요.")?;
                if items.iter().any(|(id,v)|id.is_empty()||!v.is_boolean()||
                    !known.iter().any(|item|str_field(item,"id")==id)){
                    return Err("품목 목록이 바뀌었습니다. 다시 열어 주세요.".into());
                }
                let freight=edit.get("freight").filter(|v|!v.is_null());
                if freight.is_some_and(|v|!v.is_boolean())||edits.insert(rid,(items,freight)).is_some(){
                    return Err("부가세 설정을 다시 확인해 주세요.".into());
                }
            }
        }
        for row in rows {
            let included=match scope {
                "none"=>false,"all"=>true,
                _=>chosen.contains(str_field(row,"id"))
            };
            if settings.get("recipientEdits").is_none(){
                set(row,"vatOverride",json!(included))?;
            }else if let Some(included)=recipient_edits.get(str_field(row,"id")){
                set(row,"vatOverride",json!(included))?;
            }
            if settings["managedChoices"]!=true{set(row,"vatRateBps",json!(rate))?;}
            if let Some((items,freight))=edits.get(str_field(row,"id")){
                let managed=settings["managedChoices"]==true;
                let mut overrides=json!({"items":items});
                if managed{overrides["managed"]=json!(true);}
                if let Some(freight)=freight{overrides["freight"]=(*freight).clone();}
                if items.is_empty()&&freight.is_none()&&!managed{
                    if let Some(row)=row.as_object_mut(){row.remove("lineVatOverrides");}
                }else{set(row,"lineVatOverrides",overrides)?;}
            }
        }
        return Ok(json!({"model":model}));
    }
    if action == "set_manual_delivery_option" {
        // The manual editor may change an UNCONFIRMED recipient only.
        // Freight amounts are normalized through the same Rust 2x rule
        // used by the React shipping editor; no UI-side billing math.
        let mut model=req(payload,"model")?.clone();
        let cell=req(payload,"cell")?;
        let rid=required_str(cell,"recipientId")?;
        let option=required_str(cell,"field")?;
        let value=payload.get("value").ok_or("운임 수정값이 없습니다.")?;
        let order=field(payload,"order");
        let state=field(payload,"state");
        let client=super::workflow::party(state,order).unwrap_or(&Value::Null);
        let terms=super::sales_channel_decision::current_order_terms(state,order,client)?;
        let recipient=model["rows"].as_array_mut()
            .ok_or("배송 행을 선택하세요.")?
            .iter_mut().find(|r|str_field(r,"id")==rid)
            .ok_or("배송 행을 선택하세요.")?;
        if option=="lineVatIncluded"{
            if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked"){
                return Err("확정 전 주문에서만 거래 방식을 변경할 수 있습니다.".into());
            }
            let valid=value.as_object().is_some_and(|v|v.len()==3);
            let ids=field(value,"itemIds").as_array().filter(|_|valid)
                .ok_or("부가세를 변경할 품목을 확인해 주세요.")?;
            let freight=field(value,"freight").as_bool().ok_or("운임 거래 방식을 확인해 주세요.")?;
            let included=field(value,"included").as_bool().ok_or("거래 방식을 확인해 주세요.")?;
            if ids.is_empty()&&!freight{return Err("거래 방식을 변경할 행을 선택해 주세요.".into());}
            let known=rows(field(recipient,"items"));
            let mut ids_seen=std::collections::HashSet::new();
            for id in ids{
                let id=id.as_str().filter(|id|!id.is_empty()&&ids_seen.insert(*id)&&
                    known.iter().any(|item|str_field(item,"id")==*id))
                    .ok_or("품목 목록이 바뀌었습니다. 다시 선택해 주세요.")?;
                debug_assert!(!id.is_empty());
            }
            let mut overrides=field(recipient,"lineVatOverrides").as_object().cloned().unwrap_or_default();
            let mut items=overrides.get("items").and_then(Value::as_object).cloned().unwrap_or_default();
            items.retain(|id,v|v.is_boolean()&&known.iter().any(|item|str_field(item,"id")==id));
            for id in ids_seen{items.insert(id.to_owned(),json!(included));}
            overrides.insert("items".into(),Value::Object(items));
            if freight{overrides.insert("freight".into(),json!(included));}
            set(recipient,"lineVatOverrides",Value::Object(overrides))?;
            return Ok(json!({"model":model}));
        }
        if option=="fulfillmentMethod"{
            if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked"){
                return Err("확정 배송은 처리 중 주문에서 수정하세요.".into());
            }
            let (_,methods,_)=terms.as_ref().ok_or("판매 경로를 선택하세요.")?;
            let method=value.as_str().ok_or("상품 인계 방식을 선택하세요.")?;
            let scoped=super::shipping::reception_location_methods(state,super::shipping::reception_channel(state,order),recipient)?;
            super::set_fulfillment_method(recipient,scoped.as_ref().unwrap_or(methods),method)?;
            return Ok(json!({"model":model}));
        }
        // A new origin can repair a method no longer supported at the old origin.
        let actual=if option=="dispatchOrigin"{None}else{
            terms.as_ref().map(|(_,methods,_)|methods.actual(recipient)).transpose()?
        };
        if option=="quickDelivery"&&terms.as_ref().is_some_and(|(_,methods,_)|
            !methods.is_legacy_pair()&&value.as_bool()!=actual.map(|method|method=="QUICK")){
            return Err("판매 경로의 상품 인계 방식은 운임 편집에서 변경할 수 없습니다.".into());
        }
        let nonparcel=actual.is_some_and(|method|method!="PARCEL");
        if option=="remoteDelivery"&&nonparcel{
            return Err("택배가 아닌 인계 방식에는 도서/산간 운임을 적용하지 않습니다.".into());
        }
        match option {
            "dispatchOrigin" => {
                let origin=value.as_str().ok_or("발송지를 선택하세요.")?;
                if !super::shipping::active_dispatch_location(field(payload,"state"),origin){
                    return Err("등록된 출고지를 선택하세요.".into());
                }
                if super::shipping::reception_channel(state,order)
                    .is_some_and(|channel|!super::sales_channel_policy::channel_allows_location(channel,origin)){
                    return Err("판매 경로에서 사용하는 출고지를 선택하세요.".into());
                }
                let channel_bound=!str_field(field(payload,"order"),"salesChannelId").is_empty();
                let old=recipient.get("dispatchOrigin").and_then(Value::as_str)
                    .unwrap_or(if channel_bound{""}else{"FACTORY"}).to_owned();
                let channel=super::shipping::reception_channel(state,order);
                let may_refresh=old!=origin&&channel.is_some_and(|row|row.get("dispatchLocationIds").is_some())
                    &&!has_value(field(order,"confirmedAt"))&&!flag(order,"pricesLocked");
                let previous_method=if may_refresh{
                    super::shipping::reception_location_methods(state,channel,recipient).ok().flatten()
                        .as_ref().or_else(||terms.as_ref().map(|(_,methods,_)|methods))
                        .and_then(|methods|methods.actual(recipient).ok()).map(str::to_owned)
                }else{None};
                set(recipient,"dispatchOrigin",json!(origin))?;
                if let Some(map)=recipient.as_object_mut(){map.remove("dispatchOriginSource");}
                if let Some(items)=recipient.get_mut("items").and_then(Value::as_array_mut){
                    for item in items{set(item,"origin",json!(origin))?;}
                }
                if old!=origin && channel_bound{
                    // A channel-bound draft must not carry a charge from a
                    // different location. Preserve only a charge for the target.
                    if let Some(map)=recipient.as_object_mut(){
                        map.remove("shippingCharge");map.remove("actualFreight");
                        if let Some(charges)=map.get_mut("shippingCharges").and_then(Value::as_object_mut){
                            charges.retain(|id,_|id==origin);
                        }
                    }
                    if may_refresh{
                        if let Some(methods)=super::shipping::reception_location_methods(state,channel,recipient)?{
                            // Keep the chosen method only if the new origin supports it.
                            let next=match previous_method.as_deref().filter(|m|methods.has(m)){
                                Some(method)=>method,
                                None=>methods.actual(&Value::Null)?,
                            };
                            if previous_method.as_deref()!=Some(next){
                                // Fees and parcel-only overrides cannot move to a different method,
                                // even when the new origin would already imply that method by default.
                                set(recipient,"shippingCharges",json!({}))?;
                                if let Some(map)=recipient.as_object_mut(){map.remove("remoteDelivery");}
                            }
                            super::set_fulfillment_method(recipient,&methods,next)?;
                        }
                    }
                }else if old!=origin && (!matches!(old.as_str(),"FACTORY"|"STORE")||!matches!(origin,"FACTORY"|"STORE")){
                    let retained=field(field(recipient,"shippingCharges"),origin).clone();
                    set(recipient,"shippingCharges",json!({(origin):retained}))?;
                    if let Some(map)=recipient.as_object_mut(){map.remove("shippingCharge");}
                }else if old!=origin {
                    if let Some(previous)=recipient.get("shippingCharges")
                        .and_then(|v|v.get(&old)).cloned() {
                        let mut charges=Map::new();
                        charges.insert(origin.to_owned(),previous);
                        set(recipient,"shippingCharges",Value::Object(charges))?;
                    }
                }
            },
            "freightCode" => {
                let code=value.as_str().ok_or("선불/착불 선택값이 잘못되었습니다.")?;
                if !matches!(code,"010"|"020"){
                    return Err("선불(010) 또는 착불(020)만 선택할 수 있습니다.".into());
                }
                if actual==Some(super::sales_channel_policy::DIRECT_HANDOVER)&&code=="020"{
                    return Err("직접 인계에는 착불 운임을 적용할 수 없습니다.".into());
                }
                set(recipient,"freightCode",json!(code))?;
            },
            "quickDelivery" => {
                let quick=value.as_bool().ok_or("퀵 배송 선택값이 잘못되었습니다.")?;
                super::set_quick_delivery(recipient,quick)?;
            },
            "remoteDelivery" => {
                let checked=value.as_bool().ok_or("도서/산간 적용값이 잘못되었습니다.")?;
                let address=str_field(recipient,"address").to_owned();
                if address.trim().is_empty(){
                    return Err("도서/산간 설정 전에 수취인 주소를 확인하세요.".into());
                }
                set(recipient,"remoteDelivery",json!({
                    "address":address,"checked":checked,"manual":true
                }))?;
            },
            "vatOverride" => {
                if !value.is_null() && !value.is_boolean(){
                    return Err("부가세 선택값이 잘못되었습니다.".into());
                }
                set(recipient,"vatOverride",value.clone())?;
            },
            "shippingBaseCharge" => {
                // The same native reducer replays an employee's persisted
                // base charge inside the SQLite transaction. This is not an
                // applied (possibly doubled) UI amount; do not halve twice.
                let amount=super::manual_amount(value)?;
                let channel_bound=!str_field(field(payload,"order"),"salesChannelId").is_empty();
                let origin=recipient.get("dispatchOrigin")
                    .and_then(Value::as_str).unwrap_or(if channel_bound{""}else{"FACTORY"}).to_owned();
                if !super::shipping::registered_dispatch_location(field(payload,"state"),&origin){
                    return Err("출고지 정보를 확인하세요.".into());
                }
                if !nonparcel&&super::remote_delivery::multiply(amount,recipient).is_none()
                    && amount.is_some() {
                    return Err("도서/산간 적용 운임이 허용 범위를 초과했습니다.".into());
                }
                let mut charges=recipient.get("shippingCharges")
                    .and_then(Value::as_object).cloned().unwrap_or_default();
                charges.insert(origin,value.clone());
                set(recipient,"shippingCharges",Value::Object(charges))?;
            },
            "shippingCharge" => {
                super::manual_amount(value)?;
                let channel_bound=!str_field(field(payload,"order"),"salesChannelId").is_empty();
                let origin=recipient.get("dispatchOrigin")
                    .and_then(Value::as_str).unwrap_or(if channel_bound{""}else{"FACTORY"}).to_owned();
                if !super::shipping::registered_dispatch_location(field(payload,"state"),&origin){
                    return Err("운임을 변경할 출고지가 잘못되었습니다.".into());
                }
                let applied=if nonparcel{json!({"baseCharge":value})}
                    else{super::remote_delivery::normalize_applied_input(&json!({
                        "recipient":recipient.clone(),
                        "shipment":{},
                        "order":payload.get("order").cloned().unwrap_or(Value::Null),
                        "appliedCharge":value
                    }))?};
                let mut charges=recipient.get("shippingCharges")
                    .and_then(Value::as_object).cloned().unwrap_or_default();
                charges.insert(origin,applied["baseCharge"].clone());
                set(recipient,"shippingCharges",Value::Object(charges))?;
            },
            _=>return Err("허용되지 않은 운임 수정 항목입니다.".into())
        }
        return Ok(json!({"model":model}));
    }
    if action == "manual_quantity_status" {
        let model=req(payload,"model")?;
        let mut items=Vec::new();
        for row in rows(field(model,"rows")) {
            for item in rows(field(row,"items")) {
                items.push(json!({
                    "recipientId":field(row,"id"),
                    "itemId":field(item,"id"),
                    "valid":valid_quantity_item(row,item)
                }));
            }
        }
        return Ok(json!({"pending":pending_quantity(model),"items":items}));
    }
    if action == "parse_manual_quantity" {
        let input = required_str(payload, "value")?;
        let quantity = quantity_from_input(input);
        return Ok(json!({"quantityConfirmed":!quantity.is_null(),
            "quantity":quantity}));
    }
    if !matches!(action,"apply_manual"|"preview_manual") {
        return Err(format!("지원하지 않는 수동 분류 명령: {action}"));
    }
    // preview_manual never commits to operational SQLite. It permits a
    // partially entered product row in an unconfirmed screen; the normal
    // apply_manual path remains strict for actual order persistence.
    apply_final(payload,action=="preview_manual")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_scoped_reception_origin_requotes_quick_without_parcel_overrides(){
        let state=json!({"products":[{"id":"p","origin":"","variants":[{"id":"v","wholesale":20000}]}],
          "shipping":{"epoch":1},"settings":{"businessProfiles":[{"id":"b","active":true}],
          "dispatchLocations":[
            {"id":"FACTORY","mode":"REQUEST","active":true,"fulfillmentMethods":["QUICK"]},
            {"id":"STORE","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]},
            {"id":"BOTH","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
            {"id":"EXTRA","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]}],
          "salesChannels":[{"id":"c","businessId":"b","platform":"B2B 접수","active":true,
           "defaultDispatchLocationId":"STORE","dispatchLocationIds":["STORE","FACTORY","BOTH"],
           "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL","pricing":"CLIENT_TIER",
             "sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}}]}});
        let order=json!({"id":"d","orderType":"AGENCY","salesChannelId":"c","businessId":"b",
            "salesChannelSelection":"MANUAL","recipients":[{"id":"r","address":"서울 중구 세종대로 110",
                "freightCode":"010","items":[{"id":"i","productId":"p","variantId":"v","quantity":1}]}]});
        let quote=|order:&Value|super::super::execute("calculate_reception_quote",json!({
            "state":state,"order":order,"client":{"id":"client","tier":"wholesale"}}));
        let edit=|order:&Value,field:&str,value:Value|apply(&json!({
            "action":"set_manual_delivery_option","state":state,"order":order,
            "model":{"rows":order["recipients"],"assignments":{}},
            "cell":{"recipientId":"r","field":field},"value":value
        })).map(|result|{
            let mut next=order.clone(); next["recipients"]=result["model"]["rows"].clone(); next
        });
        let mut start=quote(&order).unwrap()["order"].clone();
        assert_eq!(start["recipients"][0]["fulfillmentMethod"],"PARCEL");
        assert!(edit(&start,"dispatchOrigin",json!("EXTRA")).is_err());
        for explicit in [true,false]{
            if !explicit{start["recipients"][0].as_object_mut().unwrap().remove("fulfillmentMethod");}
            start["recipients"][0]["shippingCharges"]=json!({"STORE":4700,"FACTORY":8800});
            start["recipients"][0]["remoteDelivery"]=json!({"address":"서울 중구 세종대로 110","checked":true,"manual":true});
            let changed=edit(&start,"dispatchOrigin",json!("FACTORY")).unwrap();
            let row=&changed["recipients"][0];
            assert_eq!(row["dispatchOrigin"],"FACTORY");
            assert_eq!(row["items"][0]["origin"],"FACTORY");
            assert_eq!(row["fulfillmentMethod"],"QUICK");
            assert_eq!(row["quickDelivery"],true);
            assert_eq!(row["shippingCharges"],json!({}));
            assert!(row.get("remoteDelivery").is_none());
            let quick=quote(&changed).unwrap();
            assert_eq!(quick["freightLines"][0]["fulfillmentMethod"],"QUICK");
            let priced=edit(&quick["order"],"shippingCharge",json!(7600)).unwrap();
            let repriced=quote(&priced).unwrap();
            assert_eq!(repriced["freightLines"][0]["appliedCharge"],7600);
            let both=edit(&repriced["order"],"dispatchOrigin",json!("BOTH")).unwrap();
            assert_eq!(quote(&both).unwrap()["freightLines"][0]["fulfillmentMethod"],"QUICK");
            let parcel=edit(&both,"dispatchOrigin",json!("STORE")).unwrap();
            assert_eq!(parcel["recipients"][0]["quickDelivery"],false);
            assert_eq!(quote(&parcel).unwrap()["freightLines"][0]["fulfillmentMethod"],"PARCEL");
        }
    }

    #[test]
    fn line_vat_mutation_validates_every_id_and_retains_editable_other_rows(){
        let model=json!({"rows":[{"id":"r","items":[{"id":"i"},{"id":"j"}]},
            {"id":"x","items":[{"id":"other"}]}]});
        let toggle=|ids:Value,locked|json!({"action":"set_manual_delivery_option",
            "cell":{"recipientId":"r","field":"lineVatIncluded"},"model":model,
            "value":{"itemIds":ids,"freight":true,"included":true},"order":{"pricesLocked":locked}});
        let next=apply(&toggle(json!(["i","j"]),false)).unwrap();
        assert_eq!(next["model"]["rows"][0]["lineVatOverrides"],
            json!({"items":{"i":true,"j":true},"freight":true}));
        assert!(next["model"]["rows"][1].get("lineVatOverrides").is_none());
        assert!(apply(&toggle(json!(["i","other"]),false)).is_err());
        assert!(apply(&toggle(json!(["i","i"]),false)).is_err());
        assert!(apply(&toggle(json!(["i"]),true)).is_err());
    }
    #[test]
    fn order_wide_vat_policy_changes_all_rows_and_validates_selection(){
        let model=json!({"rows":[{"id":"a"},{"id":"b"},{"id":"c"}]});
        let updated=apply(&json!({"action":"set_manual_vat_settings",
            "model":model,
            "value":{"scope":"partial","recipientIds":["a","c"],"rateBps":750}
        })).unwrap()["model"].clone();
        assert_eq!(updated["rows"][0]["vatOverride"],true);
        assert_eq!(updated["rows"][1]["vatOverride"],false);
        assert_eq!(updated["rows"][2]["vatOverride"],true);
        for row in rows(field(&updated,"rows")) {
            assert_eq!(row["vatRateBps"],750);
        }
        let invalid=apply(&json!({"action":"set_manual_vat_settings",
            "model":model,
            "value":{"scope":"partial","recipientIds":["x"],"rateBps":1000}
        }));
        assert!(invalid.is_err());
    }
    #[test]
    fn vat_management_validates_sparse_recipient_and_item_changes_atomically(){
        let model=json!({"rows":[
            {"id":"a","vatOverride":true,"items":[{"id":"i"}]},
            {"id":"b","vatOverride":false,"lineVatOverrides":{"items":{"j":true}},"items":[{"id":"j"}]}
        ]});
        let request=|id:&str|json!({"action":"set_manual_vat_settings","model":model,
            "value":{"scope":"none","recipientIds":[],"rateBps":1000,
                "recipientEdits":[{"recipientId":"a","included":false}],
                "lineEdits":[{"recipientId":"a","items":{(id):true},"freight":false}]}
        });
        let updated=apply(&request("i")).unwrap()["model"].clone();
        assert_eq!(updated["rows"][0]["vatOverride"],false);
        assert_eq!(updated["rows"][0]["lineVatOverrides"],json!({"items":{"i":true},"freight":false}));
        assert_eq!(updated["rows"][1]["lineVatOverrides"],model["rows"][1]["lineVatOverrides"]);
        assert!(apply(&request("j")).is_err());
    }

    #[test]
    fn address_fields_follow_original_parts_shape() {
        assert_eq!(manual_address_parts(""),json!({}));
        assert_eq!(manual_address_parts("서울특별시 강남구 테헤란로 10 101호"),
            json!({"province":"서울특별시","district":"강남구","road":"테헤란로",
                "building":"10","detail":"101호"}));
        assert_eq!(manual_address_parts("경기도 수원시 팔달구 인계동 123"),
            json!({"province":"경기도","city":"수원시","district":"팔달구",
                "town":"인계동","building":"123"}));
    }
    #[test]
    fn edits_recipient_only_without_changing_other_cells() {
        let p=json!({"action":"set_manual_recipient_field",
            "model":{"rows":[{"id":"r","name":"","items":[{"id":"i","quantity":3}]}],
                "blocks":[],"assignments":{}},
            "cell":{"recipientId":"r","field":"name"},
            "value":"가상 고객"});
        let result=apply(&p).unwrap();
        assert_eq!(result["model"]["rows"][0]["name"],"가상 고객");
        assert_eq!(result["model"]["rows"][0]["confirmedFields"],json!(["name"]));
        assert_eq!(result["model"]["rows"][0]["items"][0]["quantity"],3);
    }
    #[test]
    fn native_manual_quantity_status_uses_the_same_guard_as_apply() {
        let mut model=json!({"rows":[{"id":"r1","items":[
            {"id":"i1","name":"709","productId":"p1","quantity":null,"quantityConfirmed":false}
        ]}]});
        let read=apply(&json!({"action":"manual_quantity_status","model":model}))
            .expect("status");
        assert_eq!(read["pending"],json!(true));
        assert_eq!(read["items"][0]["valid"],json!(false));
        model["rows"][0]["items"][0]["quantity"]=json!(2);
        model["rows"][0]["items"][0]["quantityConfirmed"]=json!(true);
        let ready=apply(&json!({"action":"manual_quantity_status","model":model}))
            .expect("status");
        assert_eq!(ready["pending"],json!(false));
        assert_eq!(ready["items"][0]["valid"],json!(true));
    }
    #[test]
    fn empty_manual_recipient_edit_is_a_valid_native_clear() {
        let result=apply(&json!({
            "action":"set_manual_recipient_field",
            "model":{"rows":[{"id":"r1","name":"김가상","items":[]}],
                "blocks":[],"assignments":{}},
            "cell":{"recipientId":"r1","field":"name"},
            "value":""
        })).unwrap();
        assert_eq!(result["model"]["rows"][0]["name"],"");
        assert_eq!(result["model"]["rows"][0]["confirmedFields"],json!(["name"]));
    }
    #[test]
    fn manual_unit_price_is_explicit_validated_and_reversible() {
        let base=json!({"rows":[{"id":"r1","items":[{"id":"i1",
            "productId":"p1","variantId":"v1","unitPrice":12000,"quantity":2}]}]});
        let req=|model:Value,value:Value|json!({
            "action":"set_manual_unit_price","model":model,
            "cell":{"recipientId":"r1","itemId":"i1"},"value":value
        });
        let changed=apply(&req(base.clone(),json!(9900))).unwrap()["model"].clone();
        assert_eq!(changed["rows"][0]["items"][0]["manualUnitPrice"],9900);
        assert_eq!(changed["rows"][0]["items"][0]["unitPrice"],9900);
        assert_eq!(changed["rows"][0]["items"][0]["quantity"],2);
        assert!(apply(&req(base.clone(),json!(-1))).is_err());
        assert!(apply(&req(base,json!(9_007_199_254_740_992_i64))).is_err());
        let reset=apply(&req(changed,Value::Null)).unwrap()["model"].clone();
        assert!(reset["rows"][0]["items"][0].get("manualUnitPrice").is_none());
        assert!(reset["rows"][0]["items"][0]["unitPrice"].is_null());
    }
    #[test]
    fn delivery_options_reuse_native_remote_double_freight_and_guard_fields() {
        let base=json!({"rows":[{"id":"r","address":"제주특별자치도 제주시 연동 1",
            "dispatchOrigin":"FACTORY","items":[{"id":"i","name":"709","quantity":1}]}],
            "blocks":[],"assignments":{}});
        let make=|model:Value,field:&str,value:Value|json!({
            "action":"set_manual_delivery_option","model":model,
            "cell":{"recipientId":"r","field":field},"value":value,
            "order":{"confirmedAt":null}
        });
        let remote=apply(&make(base,"remoteDelivery",json!(true))).unwrap()["model"].clone();
        let normalized=apply(&make(remote,"shippingCharge",json!(6000))).unwrap()["model"].clone();
        assert_eq!(normalized["rows"][0]["shippingCharges"]["FACTORY"],3000);
        assert!(apply(&make(normalized.clone(),"shippingCharge",json!(6001)))
            .unwrap_err().contains("짝수"));
        let store=apply(&make(normalized,"dispatchOrigin",json!("STORE"))).unwrap()["model"].clone();
        assert_eq!(store["rows"][0]["shippingCharges"]["STORE"],3000);
        assert_eq!(store["rows"][0]["items"][0]["origin"],"STORE");
        let cod=apply(&make(store,"freightCode",json!("020"))).unwrap()["model"].clone();
        assert_eq!(cod["rows"][0]["freightCode"],"020");
        let vat=apply(&make(cod,"vatOverride",json!(true))).unwrap()["model"].clone();
        assert_eq!(vat["rows"][0]["vatOverride"],true);
        assert!(apply(&make(vat,"dispatchOrigin",json!("UNKNOWN"))).is_err());
    }
    #[test]
    fn manual_address_edit_invalidates_an_old_remote_delivery_choice() {
        let recipient=json!({"rows":[{"id":"r","address":"제주특별자치도 제주시 1",
            "remoteDelivery":{"address":"제주특별자치도 제주시 1","checked":true,"manual":true}}]});
        let revised=apply(&json!({"action":"set_manual_recipient_field",
            "model":recipient,"cell":{"recipientId":"r","field":"address"},
            "value":"경기도 의정부시 2"})).unwrap();
        assert!(revised["model"]["rows"][0].get("remoteDelivery").is_none());
    }
    #[test]
    fn parses_original_manual_quantity_tokens() {
        for (input, expected) in [("3",json!(3)),(" 2 개 ",json!(2)),
            ("세트",Value::Null),("한개",json!(1)),("세 세트",json!(3)),
            ("× 7",json!(7)),("x 5",json!(5)),("10cm",Value::Null),
            ("수량 2개",Value::Null),("0",Value::Null),("1.5",Value::Null),
            ("",Value::Null)] {
            assert_eq!(quantity_from_input(input),expected,"{input}");
        }
    }
    #[test]
    fn inline_draft_can_show_new_product_before_quantity_but_final_apply_refuses() {
        let order=json!({"id":"draft","raw":"검증 원문","confirmedAt":null,
            "orderType":"AGENCY","clientId":"c","recipients":[]});
        let model=json!({"rows":[{"id":"r","name":"김가상","items":[{
            "id":"i","name":"709","productId":"p",
            "variantId":"v","quantity":null,"quantityConfirmed":false
        }]}],"blocks":[],"assignments":{}});
        let preview=apply(&json!({"action":"preview_manual",
            "order":order,"model":model,"assignmentOrder":[]}))
            .expect("editable draft projection");
        assert_eq!(preview["order"]["recipients"][0]["items"][0]["name"],"709");
        assert!(apply(&json!({"action":"apply_manual",
            "order":order,"model":model,"assignmentOrder":[]})).is_err());
    }
    #[test]
    fn rejects_confirmed_and_missing_quantities() {
        let mut p=json!({"action":"apply_manual","order":{"id":"o","raw":"원문"},
            "model":{"rows":[{"id":"r","items":[{"id":"i","name":"BD 709",
                "quantity":null,"quantityConfirmed":false}]}],
                "blocks":[],"assignments":{}}});
        assert!(apply(&p).unwrap_err().contains("수량"));
        p["model"]["rows"][0]["items"][0]["quantity"]=json!(2);
        p["model"]["rows"][0]["items"][0]["quantityConfirmed"]=json!(true);
        p["order"]["confirmedAt"]=json!("2026-11-15T00:00:00Z");
        assert!(apply(&p).unwrap_err().contains("정식 주문"));
    }
    #[test]
    fn retains_original_and_rebuilds_cited_sources() {
        let p=json!({"action":"apply_manual",
            "order":{"id":"o","raw":"가상", "clientId":"c", "orderType":"AGENCY",
                "updatedAt":"2026-11-15T00:00:00Z","issueResolutions":{}},
            "model":{"rows":[{"id":"r","name":"테스트","address":"",
                "phone":"","mobile":"","items":[{"id":"i","name":"BD 709",
                    "quantity":2,"quantityConfirmed":true,"issues":[],
                    "sources":[{"old":"owner"}]}]}],
                "blocks":[{"id":"0:3","start":0,"end":3,"text":"가상7","field":"product"}],
                "assignments":{"0:3":{"recipientId":"r","itemId":"i","field":"product","value":"BD 709"}}},
            "assignmentOrder":["0:3"]});
        let result=apply(&p).unwrap();
        assert_eq!(result["order"]["raw"],"가상");
        assert_eq!(result["order"]["recipients"][0]["items"][0]["origin"],"FACTORY");
        assert_eq!(result["order"]["recipients"][0]["items"][0]["sources"][0]["targetId"],"i");
        assert_eq!(result["order"]["manualClassification"]["assignments"],
            p["model"]["assignments"]);
    }
}

#[cfg(test)]
#[test]
fn nonparcel_manual_editor_preserves_entered_charge_and_rejects_parcel_controls(){
    let order=json!({"salesChannelId":"c","confirmedAt":"2026-12-14",
        "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
            "transactionType":"B2B","fulfillmentMethod":"CARGO","freight":null}}});
    let state=json!({});
    let model=json!({"rows":[{"id":"r","dispatchOrigin":"FACTORY",
        "address":"제주특별자치도 제주시 연동 1"}]});
    let request=|field:&str,value:Value|json!({"action":"set_manual_delivery_option",
        "state":state,"order":order,"model":model,"cell":{"recipientId":"r","field":field},"value":value});
    let result=apply(&request("shippingCharge",json!(3001))).unwrap();
    assert_eq!(result["model"]["rows"][0]["shippingCharges"]["FACTORY"],3001);
    assert!(apply(&request("remoteDelivery",json!(true))).is_err());
    assert!(apply(&request("quickDelivery",json!(true))).is_err());
}
