//! Prepare frozen Logen rows. No XLSX serialization or mutable order rewrites occur here.
//! The factory and store use different product-label policies from the legacy UI.
use serde_json::{json, Value};
use std::collections::HashSet;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const LOGEN_COLUMN_COUNT: usize = 16;

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
fn children<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn trimmed(value: &Value, key: &str) -> String {
    text(value, key).trim().to_owned()
}
fn active(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}
fn sender_complete(sender: &Value) -> bool {
    !trimmed(sender, "name").is_empty()
        && !trimmed(sender, "address").is_empty()
        && (!trimmed(sender, "phone").is_empty() || !trimmed(sender, "mobile").is_empty())
}

/// Read-only sender-completeness projection for the Excel queue settings hint.
/// The same check is used by the native export transaction boundary.
pub(super) fn sender_review(state: &Value, ids: &Value) -> Result<Value, String> {
    let selected = ids.as_array().ok_or("선택한 배송 건을 확인하세요.")?;
    let queue = state.get("workflow").map(|w| children(w, "queue")).unwrap_or(&[]);
    let shipments = state.get("workflow").map(|w| children(w, "shipments")).unwrap_or(&[]);
    let orders = children(state, "orders");
    let missing = selected.iter().filter_map(Value::as_str).any(|id| {
        let Some(entry) = find_by_id(queue, id) else { return false };
        let Some(ship) = find_by_id(shipments, text(entry, "shipmentId")) else { return false };
        let Some(order) = find_by_id(orders, text(ship, "orderId")) else { return false };
        if !super::super::rules::sales_channel_decision::is_current_order(state,order)
            && !matches!(text(order, "orderType"), "DEALER" | "RETAIL") {
            return false;
        }
        !sender_complete(&super::super::rules::sender_for_export(state,order,&entry["snapshot"]["sender"]))
    });
    Ok(json!({"companyMissing": missing}))
}
fn find_by_id<'a>(items: &'a [Value], id: &str) -> Option<&'a Value> {
    items.iter().find(|item| text(item, "id") == id)
}
fn valid_quantity(value: &Value) -> Option<i64> {
    value.as_i64().filter(|n| *n > 0 && *n <= MAX_SAFE_INTEGER)
}
fn regex_capture(text: &str, expression: &str) -> Option<String> {
    let re = regex::Regex::new(expression).expect("constant regex");
    re.captures(text).and_then(|parts| parts.get(1)).map(|m| m.as_str().to_owned())
}
fn equipment_group(option: &str) -> &str {
    match option {
        "미포함" | "미장착" | "없음" => "EXCLUDED",
        "포함" | "장착" | "있음" => "INCLUDED",
        _ => "UNKNOWN",
    }
}
fn top_type(text: &str) -> Option<&'static str> {
    if regex::Regex::new(r"(?:비타공|무타공)\s*상판").unwrap().is_match(text) {
        Some("NONPERFORATED")
    } else if regex::Regex::new(r"타공\s*상판").unwrap().is_match(text) {
        Some("PERFORATED")
    } else {
        None
    }
}
fn top_style(text: &str) -> Option<String> {
    regex_capture(text, r"([AB])타입\s*상판")
}
fn resolve_historical<'a>(
    state: &'a Value,
    product_id: &str,
    variant_id: &str,
) -> Option<(&'a Value, bool)> {
    let products = children(state, "products");
    if let Some(direct) = find_by_id(products, product_id) {
        let variants = children(direct, "variants");
        return if variants.len() == 1 && text(&variants[0], "id") == variant_id {
            Some((direct, false))
        } else {
            None
        };
    }
    let mapping_key = format!("{}|{}", product_id, variant_id);
    let mapped_id = state.get("productMappings")?.get(mapping_key.as_str())?.as_str()?;
    let mapped = find_by_id(products, mapped_id)?;
    let variants = children(mapped, "variants");
    if text(mapped, "sourceProductId") == product_id
        && variants.len() == 1 && text(&variants[0], "id") == variant_id
    {
        Some((mapped, true))
    } else {
        None
    }
}
fn validate_factory_product(state: &Value, item: &Value) -> Result<(), String> {
    let product_id = text(item, "productId");
    let variant_id = text(item, "variantId");
    if product_id.is_empty() || variant_id.is_empty() {
        return Err("과거 주문의 상품 또는 가격 기록 ID가 없습니다. 발송 전 품목을 확인하세요.".into());
    }
    let (product, historical) = match resolve_historical(state, product_id, variant_id) {
        Some(linked) => linked,
        None => {
            if let Some(older) = find_by_id(children(state, "products"), product_id) {
                if children(older, "variants").len() != 1 {
                    return Err("복수 판매 구성이 묶인 옛 상품은 출고할 수 없습니다. 독립 상품을 확인하세요.".into());
                }
            }
            return Err("과거 주문의 상품 ID와 가격 기록 ID가 현재 독립 상품에 연결되지 않습니다. 발송 전 확인하세요.".into());
        }
    };
    let variants = children(product, "variants");
    if variants.len() != 1 {
        return Err("복수 판매 구성이 묶인 옛 상품은 출고할 수 없습니다. 독립 상품을 확인하세요.".into());
    }
    if variant_id != text(&variants[0], "id") {
        return Err("출고 상품과 가격 기록의 식별자가 다릅니다.".into());
    }

    let stored_name = text(product, "name");
    let frozen_name = text(item, "name");
    for component in ["가방", "바퀴"] {
        let expression = format!(r"{}\s*(미포함|포함|미장착|장착|없음|있음)", component);
        if let Some(expected) = regex_capture(stored_name, &expression) {
            let actual = regex_capture(frozen_name, &expression);
            if equipment_group(&expected) != equipment_group(actual.as_deref().unwrap_or("")) {
                return Err(format!("{} 포함 / 미포함 정보가 출고 구성과 다릅니다. 주문을 확인하세요.", component));
            }
        }
    }
    if let Some(expected) = top_type(stored_name) {
        if top_type(frozen_name) != Some(expected) {
            return Err("상판 타공 / 비타공 구분이 확정된 출고 품목명과 다릅니다.".into());
        }
    }
    if let Some(expected) = top_style(stored_name) {
        if top_style(frozen_name) != Some(expected) {
            return Err("상판 A/B타입 구분이 확정된 출고 품목명과 다릅니다.".into());
        }
    }
    if historical {
        let color = trimmed(&variants[0], "color");
        if !color.is_empty() && color != "단일" && color != "색상 미표기"
            && stored_name.contains(color.as_str()) && !frozen_name.contains(color.as_str())
        {
            return Err("과거 주문의 색상 구분이 독립 상품 기록과 일치하는지 확인하세요.".into());
        }
    }
    Ok(())
}
fn recipient_postcode(recipient:&Value,factory:bool)->String{
    let official=&recipient["officialAddress"];
    let code=text(official,"postcode");
    let current=text(recipient,"postcode");
    if factory && code.len()==5 && code.bytes().all(|b|b.is_ascii_digit())
        && (current.is_empty() || current==code)
        && !text(recipient,"address").trim().is_empty()
        && official["verifiedAddress"]==recipient["address"] {
        code.to_owned()
    }else{String::new()}
}

fn export_row(state: &Value, entry: &Value, origin: &str) -> Result<Value, String> {
    let mode=super::super::rules::queue_dispatch_mode(entry)
        .ok_or("확정된 출고 방식이 없습니다.")?;
    let factory=mode=="REQUEST";
    let label=bando_data_access::dispatch_location_label(&state["settings"],origin);
    if text(entry, "origin") != origin
        || text(entry, "status") != "QUEUED"
        || !entry.get("snapshot").is_some_and(Value::is_object)
    {
        return Err(format!("{} {} 상태의 배송 건만 선택하세요.", label, if factory { "출력 대기" } else { "발송 대기" }));
    }
    let shipment_id = text(entry, "shipmentId");
    let shipments = state.get("workflow").map(|w| children(w, "shipments")).unwrap_or(&[]);
    let ship = find_by_id(shipments, shipment_id);
    let ship = match ship {
        Some(s) if active(s, "transferred") && !active(s, "legacyArchived") => s,
        _ => return Err(format!("{} 이관이 완료된 배송 건인지 확인하세요.", label)),
    };
    let entry_id = text(entry, "id");
    if children(state, "exports").iter().any(|ex| children(ex, "queueEntryIds")
        .iter().any(|id| id.as_str() == Some(entry_id)))
        || state.get("workflow").map(|w| children(w, "queue")).unwrap_or(&[])
            .iter().any(|other| text(other, "id") != entry_id
                && text(other, "shipmentId") == shipment_id
                && text(other, "origin") == origin
                && text(other, "status") == "EXPORTED")
    {
        return Err(format!("이미 작성한 {} Excel이 있습니다. 출력 이력을 확인하세요.", label));
    }
    let order_id = text(ship, "orderId");
    let order = find_by_id(children(state, "orders"), order_id);
    let order = match order {
        Some(order) if text(order, "deletedAt").is_empty() => order,
        _ => return Err(if factory { "원본 주문을 찾을 수 없습니다." } else { "원본 주문을 찾지 못했습니다." }.into()),
    };
    let current=super::super::rules::sales_channel_decision::current_order_terms(
        state,order,super::super::rules::workflow_party(state,order).unwrap_or(&Value::Null))?;
    if let Some((_,method,_))=current.as_ref(){
        use super::super::rules::sales_channel_policy::FulfillmentMethods;
        let actual=if method.is_legacy_pair()||matches!(method,FulfillmentMethods::Choices(_)){
            let row=find_by_id(children(order,"recipients"),text(ship,"recipientId"))
                .ok_or("출력할 배송 건을 찾을 수 없습니다.")?;
            method.actual(row)?
        }else{method.actual(&Value::Null)?};
        if actual!="PARCEL"{
            return Err("택배 인계 방식의 배송 건만 택배 엑셀로 출력할 수 있습니다.".into());
        }
    }
    let required_step=if super::super::rules::legacy_direct_payment(state,order){2}else{4};
    if ship.get("step").and_then(Value::as_i64)!=Some(required_step){
        return Err(format!("{} 이관이 완료된 배송 건인지 확인하세요.",label));
    }
    let snapshot = &entry["snapshot"];
    let recipient = &snapshot["recipient"];
    // Do not submit a quick delivery to a parcel carrier by accident.
    // A dedicated quick handoff format requires a separate confirmed contract.
    if recipient["quickDelivery"]==true{
        return Err("퀵 배송은 택배 엑셀 출력 대상이 아닙니다.".into());
    }
    let resolved_sender=super::super::rules::sender_for_export(state,order,&snapshot["sender"]);
    let sender = &resolved_sender;
    if trimmed(recipient, "name").is_empty()
        || trimmed(recipient, "address").is_empty()
        || (trimmed(recipient, "phone").is_empty() && trimmed(recipient, "mobile").is_empty())
    {
        return Err("수취인 성함, 주소, 연락처가 누락되었습니다.".into());
    }
    if !sender_complete(sender) {
        return Err(if current.is_some()||matches!(text(order,"orderType"),"DEALER"|"RETAIL"){
            "배송 건의 송하인 상호, 주소, 연락처를 확인하세요."
        }else{
            "대리발송 송하인의 상호, 주소, 연락처가 누락되었습니다."
        }.into());
    }
    let code = text(snapshot, "freightCode");
    if code != "010" && code != "020" {
        return Err("운임구분은 010(선불) 또는 020(착불)이어야 합니다.".into());
    }
    let items = children(recipient, "items");
    if items.is_empty() || items.iter().any(|item|
        text(item, "origin") != origin || trimmed(item, "name").is_empty()
            || item.get("quantity").and_then(valid_quantity).is_none()
    ) {
        return Err(format!("{} 출고 품목명과 수량이 불명확합니다.", label));
    }
    if factory {
        for item in items {
            validate_factory_product(state, item)?;
        }
    }
    let goods = if factory {
        items.iter().map(|item| {
            format!("◆ {} {}개", trimmed(item, "name"), item["quantity"].as_i64().unwrap())
        }).collect::<Vec<_>>().join(" ")
    } else {
        items.iter().map(|item| {
            let name = trimmed(item, "name");
            let raw_color = text(item, "color");
            let color = raw_color.trim();
            // TypeScript checks the untrimmed raw value against "단일" while
            // rendering a trimmed label. Keep even this legacy boundary case.
            let color_suffix = if color.is_empty() || raw_color == "단일" {
                String::new()
            } else {
                format!(" {}", color)
            };
            format!("{}{} {}개", name, color_suffix, item["quantity"].as_i64().unwrap())
        }).collect::<Vec<_>>().join(" / ")
    };
    let sender_name = if text(sender, "displayName").is_empty() {
        trimmed(sender, "name")
    } else {
        trimmed(sender, "displayName")
    };
    let values = vec![
        text(recipient, "name").to_owned(), recipient_postcode(recipient,factory), trimmed(recipient, "address"),
        trimmed(recipient, "phone"), trimmed(recipient, "mobile"),
        String::new(), String::new(), code.to_owned(),
        goods, String::new(), trimmed(recipient, "note"), sender_name,
        super::super::rules::sender_profile::export_sender_postcode(sender).to_owned(), trimmed(sender, "address"),
        trimmed(sender, "phone"), trimmed(sender, "mobile"),
    ];
    if values.len() != LOGEN_COLUMN_COUNT {
        return Err("로젠 열 수가 일치하지 않습니다.".into());
    }
    Ok(json!({
        "queueId": entry_id, "shipmentId": shipment_id, "orderId": order_id, "values": values
    }))
}
pub(super) fn prepare(state: &Value, ids: &Value, origin: &str) -> Result<Value, String> {
    if !state.is_object() {
        return Err("현재 주문 데이터를 확인할 수 없습니다.".into());
    }
    let ids = ids.as_array().ok_or("배송 건 선택 목록이 올바르지 않습니다.")?;
    if ids.is_empty() || ids.len() > 500 {
        return Err(format!("{} 배송 1~500건을 선택하세요.",bando_data_access::dispatch_location_label(&state["settings"],origin)));
    }
    let mut selected = HashSet::new();
    let mut shipments = HashSet::new();
    let mut batch_mode:Option<&str>=None;
    let mut rows = Vec::with_capacity(ids.len());
    let queue = state.get("workflow").map(|w| children(w, "queue")).unwrap_or(&[]);
    for id in ids {
        let id = id.as_str().ok_or("배송 건 선택 ID가 올바르지 않습니다.")?;
        if !selected.insert(id) {
            return Err("중복 선택한 배송 건이 있습니다.".into());
        }
        let entry = find_by_id(queue, id).ok_or_else(||
            format!("존재하지 않거나 이관 전인 {} 배송 건입니다. 주문 이관 상태를 확인하세요.",
                bando_data_access::dispatch_location_label(&state["settings"],origin)))?;
        let mode=super::super::rules::queue_dispatch_mode(entry)
            .ok_or("확정된 출고 방식이 없습니다.")?;
        if batch_mode.is_some_and(|prior|prior!=mode){
            return Err("출고 방식이 다른 배송 건은 따로 출력하세요.".into());
        }
        batch_mode=Some(mode);
        let row = export_row(state, entry, origin)?;
        let shipment_id = row["shipmentId"].as_str().unwrap_or("");
        if !shipments.insert(shipment_id.to_owned()) {
            return Err("동일 배송 건을 두 번 선택했습니다.".into());
        }
        rows.push(row);
    }
    Ok(json!({ "revision": state.get("revision").and_then(Value::as_i64).unwrap_or(0),
        "ids": ids, "rows": rows, "origin":origin, "dispatchMode":batch_mode }))
}

#[cfg(test)]
mod sender_review_tests {
    use super::{sender_review,prepare};
    use serde_json::json;

    #[test]
    fn independent_sender_export_does_not_fill_missing_contact_from_dealer() {
        let raw="가상 발주서";
        let mut state=json!({
            "clients":[{"id":"c","name":"등록 상호","address":"등록 주소","phone":"02-123-4567"}],
            "orders":[{"id":"o","orderType":"AGENCY","clientId":"c","raw":raw,"analysisRaw":raw,
                "senderReview":{"sourceRaw":raw,"clientId":"c","orderType":"AGENCY","released":false,
                    "dispatch":{"status":"explicit","groupIndex":0,"sameDealer":false},
                    "groups":[{"origin":"explicitSender","sameDealer":false,"fields":{"name":"별도 상호","address":"별도 주소"}}]}}],
            "products":[{"id":"p","name":"709","variants":[{"id":"v"}]}],
            "workflow":{"shipments":[{"id":"s","orderId":"o","step":4,"transferred":true}],
                "queue":[{"id":"q","shipmentId":"s","origin":"STORE","status":"QUEUED","snapshot":{
                    "sender":{"name":"별도 상호","address":"별도 주소","phone":"","mobile":""},
                    "freightCode":"010","recipient":{"name":"가상 수취인","address":"가상 주소","phone":"02-234-5678",
                        "items":[{"origin":"STORE","name":"709","productId":"p","variantId":"v","quantity":1}]}}}]}
        });
        let receiver=&mut state["workflow"]["queue"][0]["snapshot"]["recipient"];
        receiver["postcode"]=json!("01234");
        receiver["officialAddress"]=json!({"verifiedAddress":"가상 주소","postcode":"01234"});
        assert_eq!(super::recipient_postcode(receiver,true),"01234");
        let mut stale=receiver.clone();
        stale["address"]=json!("변경 주소");
        assert_eq!(super::recipient_postcode(&stale,true),"");
        stale=receiver.clone();
        stale["postcode"]=json!("12345");
        assert_eq!(super::recipient_postcode(&stale,true),"");
        for origin in ["STORE","FACTORY"]{
            state["workflow"]["queue"][0]["origin"]=json!(origin);
            state["workflow"]["queue"][0]["snapshot"]["recipient"]["items"][0]["origin"]=json!(origin);
            assert_eq!(prepare(&state,&json!(["q"]),origin).unwrap_err(),
                "대리발송 송하인의 상호, 주소, 연락처가 누락되었습니다.");
            state["workflow"]["queue"][0]["snapshot"]["sender"]["phone"]=json!("031-234-5678");
            let output=prepare(&state,&json!(["q"]),origin).unwrap();
            assert_eq!(output["rows"][0]["values"][1],if origin=="FACTORY"{"01234"}else{""});
            assert_eq!(output["rows"][0]["values"][11],"별도 상호");
            assert_eq!(output["rows"][0]["values"][13],"별도 주소");
            let sender=&mut state["workflow"]["queue"][0]["snapshot"]["sender"];
            sender["postcode"]=json!("01234");
            sender["postcodeVerificationVersion"]=json!(1);
            sender["officialAddress"]=json!({"verifiedAddress":"일치하지 않는 주소","postcode":"01234",
                "verifiedAt":"2026-12-17","roadAddress":"일치하지 않는 주소","buildingManagementNo":"proof"});
            assert_eq!(prepare(&state,&json!(["q"]),origin).unwrap()["rows"][0]["values"][12],"");
            state["workflow"]["queue"][0]["snapshot"]["sender"]["officialAddress"]["verifiedAddress"]=json!("별도 주소");
            assert_eq!(prepare(&state,&json!(["q"]),origin).unwrap()["rows"][0]["values"][12],"01234");
            assert_eq!(output["rows"][0]["values"][14],"031-234-5678");
            state["workflow"]["queue"][0]["snapshot"]["sender"]["phone"]=json!("");
        }
    }

    #[test]
    fn export_errors_use_registered_dispatch_name(){
        let state=json!({"settings":{"dispatchLocations":[{"id":"custom","name":"외부 물류센터","mode":"REQUEST"}]}});
        assert_eq!(prepare(&state,&json!([]),"custom").unwrap_err(),"외부 물류센터 배송 1~500건을 선택하세요.");
        assert!(prepare(&state,&json!(["missing"]),"custom").unwrap_err().contains("외부 물류센터"));
    }
    #[test]
    fn current_parcel_export_uses_four_stages_and_frozen_fulfillment(){
        let mut state=json!({
            "orders":[{"id":"o","orderType":"RETAIL","directShipmentVersion":1,"confirmedAt":"2026-12-14",
                "salesChannelId":"c","confirmationSnapshot":{"data":{"salesChannelId":"c"},
                    "salesChannelTerms":{"transactionType":"B2C","fulfillmentMethod":"PARCEL","freight":"DELIVERY_GROUP"}}}],
            "products":[{"id":"p","name":"709","variants":[{"id":"v"}]}],
            "workflow":{"shipments":[{"id":"s","orderId":"o","step":4,"transferred":true}],
                "queue":[{"id":"q","shipmentId":"s","origin":"STORE","status":"QUEUED","snapshot":{
                    "sender":{"name":"가상 송하인","address":"가상 주소","phone":"02-123-4567"},
                    "freightCode":"010","recipient":{"name":"가상 수취인","address":"가상 주소","phone":"02-234-5678",
                        "items":[{"origin":"STORE","name":"709","productId":"p","variantId":"v","quantity":1}]}}}]}
        });
        assert!(prepare(&state,&json!(["q"]),"STORE").is_ok());
        state["workflow"]["shipments"][0]["step"]=json!(2);
        assert!(prepare(&state,&json!(["q"]),"STORE").is_err());
        state["workflow"]["shipments"][0]["step"]=json!(4);
        for method in ["QUICK","CARGO","SELF_DELIVERY","PICKUP","DIRECT_HANDOVER","OTHER"]{
            state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"]=json!(method);
            state["orders"][0]["confirmationSnapshot"]["salesChannelTerms"]["freight"]=serde_json::Value::Null;
            assert!(prepare(&state,&json!(["q"]),"STORE").unwrap_err().contains("택배 인계 방식"));
        }
        state["orders"][0].as_object_mut().unwrap().remove("confirmationSnapshot");
        assert!(prepare(&state,&json!(["q"]),"STORE").is_err());
        state["workflow"]["shipments"][0]["step"]=json!(2);
        assert!(prepare(&state,&json!(["q"]),"STORE").is_ok());
    }
    #[test]
    fn sender_hint_uses_native_export_sender_validation() {
        let mut state = json!({
            "orders": [{"id":"o1","orderType":"DEALER"}],
            "workflow": {
                "shipments":[{"id":"s1","orderId":"o1"}],
                "queue":[{"id":"q1","shipmentId":"s1","snapshot":{
                    "sender":{"name":"반도","address":"  ","phone":"02-1234-5678"}
                }}]
            }
        });
        assert_eq!(sender_review(&state,&json!(["q1"])).unwrap()["companyMissing"],true);
        state["workflow"]["queue"][0]["snapshot"]["sender"]["address"]=json!("서울특별시 마포구 1");
        assert_eq!(sender_review(&state,&json!(["q1"])).unwrap()["companyMissing"],false);
        state["orders"][0]["orderType"]=json!("AGENCY");
        state["workflow"]["queue"][0]["snapshot"]["sender"]["name"]=json!("");
        assert_eq!(sender_review(&state,&json!(["q1"])).unwrap()["companyMissing"],false);
        state["orders"][0]["salesChannelId"]=json!("channel");
        state["orders"][0]["confirmationSnapshot"]=json!({"data":{"salesChannelId":"channel"},
            "salesChannelTerms":{"transactionType":"B2B","fulfillmentMethod":"PARCEL","freight":"DELIVERY_GROUP"}});
        assert_eq!(sender_review(&state,&json!(["q1"])).unwrap()["companyMissing"],true);
        assert_eq!(sender_review(&state,&json!([])).unwrap()["companyMissing"],false);
        assert!(sender_review(&state,&json!("bad")).is_err());
    }
}

