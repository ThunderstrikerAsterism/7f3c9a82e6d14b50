//! Reception attribution shared by the workflow and receipt boundary.
use serde_json::{json,Value};
use super::catalog_membership::registered_product;
#[path="sales_channel_platform.rs"]
mod platform;
use platform::sales_channel_platform_key;

fn field<'a>(value:&'a Value,key:&str)->&'a Value{value.get(key).unwrap_or(&Value::Null)}
fn str_field<'a>(value:&'a Value,key:&str)->&'a str{field(value,key).as_str().unwrap_or("")}
fn rows(value:&Value)->&[Value]{value.as_array().map(Vec::as_slice).unwrap_or(&[])}
fn flag(value:&Value,key:&str)->bool{field(value,key).as_bool()==Some(true)}
fn has_value(value:&Value)->bool{!value.is_null()}

/// A stored v2 row is never a legacy AUTO candidate, even when inactive.
pub(super) fn selected_current_channel<'a>(state:&'a Value,order:&Value)->Option<&'a Value>{
    let id=str_field(order,"salesChannelId");
    rows(&state["settings"]["salesChannels"]).iter().find(|c|
        !id.is_empty()&&str_field(c,"id")==id&&
        c["policy"]["version"].as_u64()==Some(super::sales_channel_policy::CURRENT_VERSION))
}

/// Resolve only the selected v2 draft policy. The existing attribution
/// decision owns identity validation; failed selections must not reprice
/// under unrelated legacy defaults.
pub(super) fn current_reception_policy(state:&Value,order:&Value,client:&Value)
    ->Result<Option<super::sales_channel_policy::CurrentSalesChannelPolicy>,String>{
    let Some(channel)=selected_current_channel(state,order)else{return Ok(None);};
    if reception_sales_channel_decision(state,order,client)["status"]!="MANUAL"{
        return Err("사용 중인 판매 경로와 연결 사업자를 확인하세요.".into());
    }
    match super::sales_channel_policy::read_location_channel_policy(&state["settings"],channel)?{
        Some(super::sales_channel_policy::ChannelPolicy::Current(policy))=>Ok(Some(policy)),
        _=>Err("판매 경로 정책을 확인하세요.".into()),
    }
}

/// Existing first-confirmation snapshot owns only the terms still needed
/// by later steps. Price/VAT/sender results already have their own fields.
pub fn current_order_terms(state:&Value,order:&Value,client:&Value)
    ->Result<Option<(super::sales_channel_policy::TransactionType,super::sales_channel_policy::FulfillmentMethods,Option<super::sales_channel_policy::FreightPolicy>)>,String>{
    use super::sales_channel_policy::{TransactionType,FulfillmentMethods,parse_freight};
    if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked"){
        if let Some(terms)=order.pointer("/confirmationSnapshot/salesChannelTerms"){
            if order.pointer("/confirmationSnapshot/data/salesChannelId")!=order.get("salesChannelId"){
                return Err("최초 확정 판매 경로가 현재 주문과 일치하지 않습니다.".into());
            }
            let transaction=match terms["transactionType"].as_str(){
                Some("B2B")=>TransactionType::B2B,Some("B2C")=>TransactionType::B2C,
                _=>return Err("확정 거래 유형 근거 누락".into()),
            };
            let methods=FulfillmentMethods::parse(terms).map_err(|_|"확정 상품 인계 방식 근거 누락".to_owned())?;
            let freight=if methods.has("PARCEL"){Some(parse_freight(terms)?)}else{
                if !terms.get("freight").is_some_and(Value::is_null){
                    return Err("확정 운임 기준이 인계 방식과 일치하지 않습니다.".into());
                }
                None
            };
            return Ok(Some((transaction,methods,freight)));
        }
        if selected_current_channel(state,order).is_some(){
            return Err("최초 확정 판매 경로 정책 근거가 없습니다.".into());
        }
        return Ok(None);
    }
    Ok(current_reception_policy(state,order,client)?.map(|p|(p.transaction_type,p.fulfillment_methods,p.freight)))
}

/// Resolve the actual delivery from the existing recipient flag, leaving
/// single-method and historical frozen terms unchanged.
pub fn current_shipment_terms(state:&Value,order:&Value,client:&Value,row:&Value)
    ->Result<Option<(super::sales_channel_policy::TransactionType,String,Option<super::sales_channel_policy::FreightPolicy>)>,String>{
    current_order_terms(state,order,client)?.map(|(transaction,methods,freight)|{
        let frozen=has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked");
        let scoped=if frozen{None}else{
            super::shipping::reception_location_methods(state,super::shipping::reception_channel(state,order),row)?
        };
        let actual=scoped.as_ref().unwrap_or(&methods).actual(row)?.to_owned();
        let freight=if actual=="PARCEL"{freight}else{None};
        Ok((transaction,actual,freight))
    }).transpose()
}

pub fn is_current_order(state:&Value,order:&Value)->bool{
    order.pointer("/confirmationSnapshot/salesChannelTerms").is_some()||selected_current_channel(state,order).is_some()
}

/// The old two-stage route represents an externally paid legacy receipt.
/// A v2 channel is not proof of payment and must not inherit this shortcut.
pub fn legacy_direct_payment(state:&Value,order:&Value)->bool{
    !is_current_order(state,order)&&super::direct_shipment_policy::enabled(order)
}

/// Keep the confirmation writer and the independent persistence validator
/// on the same narrow evidence projection.
pub(super) fn confirmation_terms(state:&Value,order:&Value,client:&Value)->Result<Option<Value>,String>{
    Ok(current_reception_policy(state,order,client)?.map(|p|p.to_value()).transpose()?
        .map(|p|{
            let mut terms=json!({"transactionType":p["transactionType"],"freight":p["freight"]});
            if p["transactionType"]=="B2C" && matches!(p["freight"]["kind"].as_str(),
                Some("DELIVERY_GROUP_WITH_FREE_PARCEL"|"REGISTERED_TARIFF")){
                terms["parcelFreightScope"]=json!("ORDER");
            }
            for key in ["fulfillmentMethod","fulfillmentMethods"]{
                if let Some(value)=p.get(key){terms[key]=value.clone();}
            }
            terms
        }))
}

/// Reuse existing dealer payment terms. A consumer sale never creates a
/// customer-credit approval, even if the compatibility shell says POSTPAID.
pub fn payment_method<'a>(state:&Value,order:&Value,client:&'a Value)->Result<&'a str,String>{
    use super::sales_channel_policy::TransactionType;
    let payment=str_field(client,"payment");
    match current_order_terms(state,order,client)?.map(|(transaction,_,_)|transaction){
        Some(TransactionType::B2C)=>Ok("PREPAID"),
        Some(TransactionType::B2B) if !matches!(payment,"PREPAID"|"POSTPAID")=>
            Err("거래처의 결제 조건을 확인하세요.".into()),
        _=>Ok(payment),
    }
}

/// Reuse the same first-confirmation evidence check in the independent
/// SQLite receipt boundary, not just the host's preflight command.
pub fn validate_first_confirmation_terms(state:&Value,order:&Value,draft:&Value,party:&Value)->Result<Option<Value>,String>{
    let expected_terms=confirmation_terms(state,draft,party)?;
    if order.pointer("/confirmationSnapshot/salesChannelTerms")!=expected_terms.as_ref(){
        return Err("최초 확정 판매 경로의 거래 유형 / 인계 방식 / 운임 기준이 일치하지 않습니다.".into());
    }
    if expected_terms.is_some(){
        let expected_payment=payment_method(state,draft,party)?;
        if str_field(field(order,"clientSnapshot"),"payment")!=expected_payment||
            (expected_terms.as_ref().is_some_and(|p|p["transactionType"]=="B2C")&&
                flag(field(order,"clientSnapshot"),"shippingFeeExcluded")){
            return Err("최초 확정 결제 조건을 확인하세요.".into());
        }
    }
    if expected_terms.is_some()&&order.pointer("/confirmationSnapshot/data/salesChannelId")!=order.get("salesChannelId"){
        return Err("최초 확정 판매 경로가 현재 주문과 일치하지 않습니다.".into());
    }
    Ok(expected_terms)
}

/// Whole-reception attribution; payment accounts and supplier origins
/// are not evidence of the seller. Unresolved legacy drafts remain editable.
pub fn reception_sales_channel_decision(state:&Value,order:&Value,_client:&Value)->Value{
    let retail=super::direct_shipment_policy::enabled(order);
    if (!retail&&!matches!(str_field(order,"orderType"),"AGENCY"|"DEALER")) || has_value(field(order,"confirmedAt"))
        ||flag(order,"pricesLocked"){return Value::Null;}
    use std::collections::{BTreeMap,BTreeSet,HashMap};
    let settings=field(state,"settings");
    // A state-free recognition preview is not an authoritative registry.
    if !settings.is_object(){return Value::Null;}
    let businesses=rows(field(settings,"businessProfiles")).iter()
        .filter(|b|field(b,"active")!=false)
        .map(|b|str_field(b,"id")).collect::<BTreeSet<_>>();
    let channels=rows(field(settings,"salesChannels"));
    let is_current=|channel:&Value|channel["policy"]["version"].as_u64()==
        Some(super::sales_channel_policy::CURRENT_VERSION);
    let auto=str_field(order,"salesChannelSelection")=="AUTO";
    let selected_id=str_field(order,"salesChannelId");
    let explicit_business=if auto{""}else{str_field(order,"businessId")};
    // The current contract is an explicit identity, not a product
    // eligibility rule. Never let a staged or invalid v2 row enter the
    // old platform/membership fallback. Activation is owned by the
    // authoritative settings transition.
    if let Some(channel)=selected_current_channel(state,order){
        let business=str_field(channel,"businessId");
        use super::sales_channel_policy::{ChannelPolicy,read_channel_policy,uses_interview_intake};
        let valid=!auto&&channel["active"]==true&&
            (business.is_empty()||businesses.contains(business))&&
            (explicit_business.is_empty()||explicit_business==business)&&
            (!sales_channel_platform_key(channel).is_empty()||uses_interview_intake(channel))&&
            matches!(read_channel_policy(channel),Ok(Some(ChannelPolicy::Current(policy)))
                if policy.explicit_order_type.is_none()||policy.reception_order_type()==str_field(order,"orderType"));
        return if valid{
            json!({"status":"MANUAL","salesChannelId":selected_id,"businessId":business,
                "candidates":[{"salesChannelId":selected_id,"businessId":business}],"missingProductIds":[]})
        }else{json!({"status":"INVALID_SELECTION","candidates":[],"missingProductIds":[]})};
    }
    let channels=channels.iter()
        .filter(|c|{
            if is_current(c){return false;}
            let platform=sales_channel_platform_key(c);
            if retail{!platform.is_empty()&&platform!="b2b"}else{platform=="b2b"}
        })
        .collect::<Vec<_>>();
    let eligible=channels.into_iter().filter(|c|field(c,"active")!=false
        &&!str_field(c,"id").is_empty()&&!str_field(c,"businessId").is_empty()
        &&businesses.contains(str_field(c,"businessId")))
        .map(|c|(str_field(c,"id"),str_field(c,"businessId")))
        .collect::<BTreeMap<_,_>>();
    let explicit_channel=if auto{""}else{selected_id};
    if retail{
        // Retail attribution is independent of product channel membership.
        // A choice identifies both the channel and its registered business.
        let candidates=eligible.iter().map(|(id,business)|
            json!({"salesChannelId":id,"businessId":business})).collect::<Vec<_>>();
        let mut result=json!({"status":if eligible.is_empty(){"NO_CHANNEL"}else{"AMBIGUOUS"},
            "candidates":candidates,"missingProductIds":[]});
        if eligible.is_empty(){return result;}
        let selected=if !explicit_channel.is_empty(){
            if let Some(business)=eligible.get(explicit_channel).filter(|business|
                explicit_business.is_empty()||**business==explicit_business){
                Some(("MANUAL",explicit_channel,*business))
            }else{
                result["status"]=json!("INVALID_SELECTION");return result;
            }
        }else if eligible.len()==1{
            eligible.iter().next().map(|(id,business)|("AUTO",*id,*business))
        }else{None};
        if let Some((status,id,business))=selected{
            result["status"]=json!(status);
            result["salesChannelId"]=json!(id);
            result["businessId"]=json!(business);
        }
        return result;
    }
    let mut used=BTreeSet::new();
    let mut incomplete=false;
    for recipient in rows(field(order,"recipients")){
        for item in rows(field(recipient,"items")){
            let id=str_field(item,"productId");
            if id.is_empty(){
                if !str_field(item,"name").trim().is_empty() || has_value(field(item,"variantId")){
                    incomplete=true;
                }
            }else{used.insert(id);}
        }
    }
    let products=rows(field(state,"products")).iter()
        .filter(|p|used.contains(str_field(p,"id"))&&registered_product(p))
        .map(|p|(str_field(p,"id"),p)).collect::<HashMap<_,_>>();
    let mut common=eligible.keys().copied().collect::<BTreeSet<_>>();
    let mut missing=Vec::new();
    for id in &used{
        let Some(product)=products.get(id)else{incomplete=true;continue;};
        let links=rows(field(product,"salesChannelIds")).iter()
            .filter_map(Value::as_str).filter(|id|eligible.contains_key(id))
            .collect::<BTreeSet<_>>();
        if links.is_empty(){missing.push(*id);}
        common.retain(|id|links.contains(id));
    }
    let candidate_rows=|ids:&BTreeSet<&str>|ids.iter().map(|id|
        json!({"salesChannelId":id,"businessId":eligible[*id]})).collect::<Vec<_>>();
    let status=if used.is_empty()||incomplete{"INCOMPLETE"}
        else if eligible.is_empty(){"NO_CHANNEL"}
        else if !missing.is_empty(){"UNREGISTERED"}
        else if common.is_empty(){"NO_COMMON_CHANNEL"}
        else{"AMBIGUOUS"};
    let mut decision=json!({"status":status,"candidates":candidate_rows(&common),"missingProductIds":missing});
    if status!="AMBIGUOUS"{return decision;}
    if !explicit_channel.is_empty(){
        if common.contains(explicit_channel) && (explicit_business.is_empty()
            ||eligible[explicit_channel]==explicit_business){
            decision["status"]=json!("MANUAL");
            decision["salesChannelId"]=json!(explicit_channel);
            decision["businessId"]=json!(eligible[explicit_channel]);
            // Resolved decisions have one canonical candidate even when
            // the first pass narrowed by an explicit business only.
            decision["candidates"]=json!([{"salesChannelId":explicit_channel,
                "businessId":eligible[explicit_channel]}]);
        }else{decision["status"]=json!("INVALID_SELECTION");}
        return decision;
    }
    if !explicit_business.is_empty(){
        common.retain(|id|eligible[*id]==explicit_business);
        if common.is_empty(){decision["status"]=json!("INVALID_SELECTION");return decision;}
    }
    decision["candidates"]=json!(candidate_rows(&common));
    if common.len()==1{
        if let Some(id)=common.iter().next().copied(){
            decision["status"]=json!(if explicit_business.is_empty(){"AUTO"}else{"MANUAL"});
            decision["salesChannelId"]=json!(id);
            decision["businessId"]=json!(eligible[id]);
        }
    }
    decision
}

#[cfg(test)]
mod current_channel_tests{
    use super::*;
    #[test]
    fn obsolete_client_business_cannot_choose_between_legacy_reception_routes(){
        let state=json!({"settings":{
            "businessProfiles":[{"id":"a","active":true},{"id":"b","active":true}],
            "salesChannels":[
                {"id":"one","businessId":"a","platform":"B2B","active":true},
                {"id":"two","businessId":"b","platform":"B2B","active":true}]},
            "products":[{"id":"p","salesChannelIds":["one","two"]}]});
        let mut order=json!({"orderType":"AGENCY","recipients":[{"items":[{"productId":"p"}]}]});
        let client=json!({"id":"c","defaultBusinessId":"a"});
        let ambiguous=reception_sales_channel_decision(&state,&order,&client);
        assert_eq!(ambiguous["status"],"AMBIGUOUS");
        assert_eq!(ambiguous["candidates"].as_array().unwrap().len(),2);
        assert_eq!(ambiguous,reception_sales_channel_decision(&state,&order,&Value::Null));
        order["salesChannelId"]=json!("two");
        let selected=reception_sales_channel_decision(&state,&order,&client);
        assert_eq!(selected["status"],"MANUAL");
        assert_eq!(selected["businessId"],"b");
    }
    #[test]
    fn explicit_current_identity_is_independent_of_platform_and_product_membership(){
        // This unit test exercises attribution only; the settings writer
        // and persisted lifecycle are covered by their existing integration tests.
        let mut state=json!({"settings":{"businessProfiles":[{"id":"b","active":true}],
            "salesChannels":[{"id":"chosen","businessId":"b","platform":"오프라인","active":true,
                "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PICKUP",
                    "pricing":"CLIENT_TIER","sender":null,"freight":null,"vat":{"enabled":false,"rateBps":1000}}}]},
            "products":[{"id":"p1","salesChannelIds":["other"]},{"id":"p2","salesChannelIds":[]}]});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"chosen","recipients":[{"items":[
            {"productId":"p1"},{"productId":"p2"},{"name":"미등록 상품"}]}]});
        let client=json!({"defaultBusinessId":"other"});
        let decision=reception_sales_channel_decision(&state,&order,&client);
        assert_eq!(decision["status"],"MANUAL");
        assert_eq!(decision["salesChannelId"],"chosen");
        assert_eq!(decision["businessId"],"b");
        order["businessId"]=json!("other");
        assert_eq!(reception_sales_channel_decision(&state,&order,&client)["status"],"INVALID_SELECTION");
        order.as_object_mut().unwrap().remove("businessId");
        order["salesChannelSelection"]=json!("AUTO");
        assert_eq!(reception_sales_channel_decision(&state,&order,&client)["status"],"INVALID_SELECTION");
        order.as_object_mut().unwrap().remove("salesChannelSelection");
        state["settings"]["salesChannels"][0]["active"]=json!(false);
        assert_eq!(reception_sales_channel_decision(&state,&order,&client)["status"],"INVALID_SELECTION");
        state["settings"]["salesChannels"][0]["active"]=json!(true);
        state["settings"]["salesChannels"][0]["policy"]["fulfillmentMethod"]=json!("UNKNOWN");
        assert_eq!(reception_sales_channel_decision(&state,&order,&client)["status"],"INVALID_SELECTION");
        order.as_object_mut().unwrap().remove("salesChannelId");
        assert_ne!(reception_sales_channel_decision(&state,&order,&client)["status"],"AUTO");
    }
}

#[cfg(test)]
mod frozen_terms_tests{
    use super::*;
    #[test]
    fn frozen_channel_terms_are_independent_of_live_channel_and_consumer_cannot_inherit_credit(){
        let state=json!({"settings":{"salesChannels":[]}});
        let mut order=json!({"id":"o","orderType":"RETAIL","directShipmentVersion":1,
            "salesChannelId":"c","confirmedAt":"2026-12-14",
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},
                "salesChannelTerms":{"transactionType":"B2C","fulfillmentMethod":"PARCEL",
                    "freight":{"kind":"REGISTERED_TARIFF","tariffId":"t"}}}});
        let client=json!({"payment":"POSTPAID"});
        assert_eq!(payment_method(&state,&order,&client).unwrap(),"PREPAID");
        assert!(!legacy_direct_payment(&state,&order));
        let terms=current_order_terms(&state,&order,&client).unwrap().unwrap();
        assert_eq!(terms.2,Some(super::super::sales_channel_policy::FreightPolicy::RegisteredTariff("t".into())));
        order["confirmationSnapshot"]["salesChannelTerms"]["transactionType"]=json!("B2B");
        assert_eq!(payment_method(&state,&order,&client).unwrap(),"POSTPAID");
        assert!(payment_method(&state,&order,&json!({})).is_err());
        order["salesChannelId"]=json!("other");
        assert!(current_order_terms(&state,&order,&client).is_err());
        assert!(legacy_direct_payment(&state,&json!({"orderType":"RETAIL","directShipmentVersion":1})));
    }
}

#[cfg(test)]
#[test]
fn interview_channel_receives_without_business_and_checks_explicit_type(){
    let state=json!({"settings":{"salesChannels":[{"id":"route","active":true,"intakeSources":["kakao","sms"],
        "policy":{"version":2,"transactionType":"B2B","orderType":"AGENCY","fulfillmentMethods":["QUICK"],
        "pricing":"MANUAL_QUOTE","sender":null,"freight":null,"vat":{"enabled":false,"rateBps":1000}}}]}});
    let mut order=json!({"orderType":"AGENCY","salesChannelId":"route"});
    let decision=reception_sales_channel_decision(&state,&order,&Value::Null);
    assert_eq!(decision["status"],"MANUAL");
    assert_eq!(decision["businessId"],"");
    assert_eq!(current_reception_policy(&state,&order,&Value::Null).unwrap().unwrap().reception_order_type(),"AGENCY");
    order["orderType"]=json!("DEALER");
    assert_eq!(reception_sales_channel_decision(&state,&order,&Value::Null)["status"],"INVALID_SELECTION");
}
