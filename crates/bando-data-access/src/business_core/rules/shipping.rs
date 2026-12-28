//! Port of shippingBundles / recommendShipping in src/shipping.ts.
//! Tariff selection is read-only; historical shipment charges are not rewritten.
use std::collections::{BTreeMap,HashMap};
use serde_json::{json, Value};
use super::{checked_sum, field, find_by_id, flag, has_value, rows, safe, set, str_field};

// Read-only shipping-manager projections from editableShippingRule and
// combinationCurrent. Active pricing never depends on historical tariff dates.
fn editable_rule(rule:&Value)->Value {
    let mut next=rule.clone();
    let price=field(rule,"perItem");
    if super::safe(price).is_some() {
        if !field(&next,"fees").is_object() {next["fees"]=json!({});}
        next["fees"]["1"]=price.clone();
        next["perItem"]=Value::Null;
        next["maxBundle"]=json!(1);
        next["maxConfirmed"]=json!(true);
    }
    next
}
pub fn combination_origin(record:&Value)->&str{
    str_field(record,"key").split('|').next()
        .filter(|s|!s.is_empty()).unwrap_or("FACTORY")
}
pub fn dispatch_basis(shipping:&Value,origin:&str)->i64{
    field(field(field(shipping,"dispatchBases"),origin),"selected")
        .as_i64().unwrap_or(1)
}
pub(super) fn combination_basis(record:&Value)->i64{
    field(record,"dispatchBasis").as_i64().unwrap_or(1)
}
pub fn dispatch_basis_rows(shipping:&Value,origin:&str)->Value{
    if let Some(ledger)=field(shipping,"dispatchBases").get(origin){
        return field(ledger,"rows").clone();
    }
    let epoch=field(shipping,"epoch").as_i64().unwrap_or(1);
    let at=field(field(shipping,"basisStartedAtByEpoch"),&epoch.to_string()).as_str()
        .or_else(||(epoch==1).then_some(INITIAL_BASIS_STARTED_AT));
    json!([{"id":1,"createdAt":at,"periods":[{"from":at,"until":null}]}])
}
pub(super) fn current_combination(record:&Value,state:&Value,shipping:&Value)->bool {
    if !shipping.is_object()||!flag(record,"active")||field(record,"epoch")!=field(shipping,"epoch"){
        return false;
    }
    let historical_versions=field(record,"versions");
    if !historical_versions.is_object(){return false;}
    let registered=|id:&str|!id.is_empty()&&find_by_id(field(state,"products"),id)
        .is_some_and(super::catalog_membership::registered_product);
    // The canonical key names each product even when an older version map
    // contains only group tariffs. Preserve the record, not its eligibility.
    let key=str_field(record,"key");
    let origin=combination_origin(record);
    if combination_basis(record)!=dispatch_basis(shipping,origin){return false;}
    let restored=field(field(field(shipping,"dispatchBases"),origin),"restoredVersions");
    let versions=restored.get(str_field(record,"id")).unwrap_or(historical_versions);
    let Some(versions)=versions.as_object() else{return false;};
    let custom=!origin.is_empty()&&!matches!(origin,"STORE"|"FACTORY");
    if custom&&!registered_dispatch_location(state,origin){return false;}
    for chunk in key.split('|').skip(1){
        let pid=chunk.split('@').next().unwrap_or("");
        if !registered(pid){return false;}
        let Some(product)=find_by_id(field(state,"products"),pid)else{return false;};
        let actual=str_field(product,"origin");
        let group=active_group_at(shipping,product,origin);
        if group.is_none()&&!actual.is_empty()&&(custom||!matches!(actual,"STORE"|"FACTORY"))&&actual!=origin{return false;}
        if actual.is_empty()&&rule_for_at(shipping,product,origin).1.is_none(){return false;}
        if group.is_none(){
            let rule=field(field(shipping,"productRules"),pid);
            if !str_field(rule,"dispatchLocationId").is_empty()&&!dispatch_tariff_matches(rule,origin){return false;}
        }
    }
    if custom{
        return !versions.is_empty()&&versions.iter().eq(
            versions_value(&combination_versions(key,shipping,state)).as_object().into_iter().flatten());
    }
    for (key,version) in versions {
        if let Some(pid)=key.strip_prefix("product:").or_else(||key.strip_prefix("assignment:")){
            if !registered(pid){return false;}
        }
        let expected=if let Some(group_id)=key.strip_prefix("group:"){
            rows(field(shipping,"groups")).iter().any(|g|
                str_field(g,"id")==group_id && shipping_group_origin(g)==origin &&
                field(field(g,"current"),"version")==version &&
                !field(g,"current").is_null())
        }else if let Some(pid)=key.strip_prefix("product:"){
            let rule=field(field(shipping,"productRules"),pid);
            let actual=if rule.is_null(){"unregistered"}else{str_field(rule,"version")};
            actual==version.as_str().unwrap_or("") 
        }else if let Some(pid)=key.strip_prefix("assignment:"){
            let product=find_by_id(field(state,"products"),pid);
            let group=product.map(|p|shipping_group_id_at(p,shipping,origin))
                .filter(|v|!v.is_empty()).unwrap_or("individual");
            group==version.as_str().unwrap_or("")
        }else{
            rows(field(shipping,"groups")).iter().any(|g|
                str_field(g,"id")==key && shipping_group_origin(g)==origin &&
                field(field(g,"current"),"version")==version)
        };
        if !expected{return false;}
    }
    true
}
pub(super) fn shipping_manager_view(payload:&Value)->Result<Value,String>{
    let state=super::req(payload,"state")?;
    let shipping=super::req(payload,"shipping")?;
    let mut editable=serde_json::Map::new();
    for group in rows(field(shipping,"groups")){
        editable.insert(str_field(group,"id").into(),editable_rule(field(group,"current")));
    }
    let mut current=serde_json::Map::new();
    for record in rows(field(shipping,"combinations")){
        current.insert(str_field(record,"id").into(),
            json!(current_combination(record,state,shipping)));
    }
    Ok(json!({"editableRules":editable,"currentCombinations":current}))
}
/// Business-approved initial global freight basis; not a derived timestamp.
pub const INITIAL_BASIS_STARTED_AT:&str="2026-12-01T00:00:00+09:00";

fn initial_shipping() -> Value {
    // The seed tariff values are from initialShipping(). Versions in the
    // persisted SQLite state always take precedence over these fallbacks.
    let group = |id: &str, name: &str, fees: Value, max: Value, confirmed: bool, per_item: Value| {
        json!({"id":id,"name":name,"current":{
            "version":"unpersisted-initial-tariff","fees":fees,
            "maxBundle":max,"maxConfirmed":confirmed,"perItem":per_item
        }})
    };
    json!({"epoch":1,"basisStartedAtByEpoch":{"1":INITIAL_BASIS_STARTED_AT},"productRules":{},"combinations":[],"groups":[
        group("music","일반 보면대",json!({"1":3000,"2":4000,"3":null,"4":null,"5":null,"6":null}),json!(4),false,Value::Null),
        group("microphone","일반 마이크스탠드",json!({"1":3000,"2":4000,"3":null,"4":null,"5":null,"6":null}),Value::Null,false,Value::Null),
        group("940","940 계열",json!({"1":null,"2":null,"3":null,"4":null,"5":null,"6":null}),Value::Null,false,Value::Null),
        group("conductor","지휘자 스탠드",json!({}),json!(1),true,json!(5000))
    ]})
}
fn assign(versions: &mut Vec<(String, String)>, key: String, value: String) {
    if let Some(entry) = versions.iter_mut().find(|(k, _)| k == &key) {
        entry.1 = value;
    } else {
        versions.push((key, value));
    }
}
fn versions_value(pairs: &[(String, String)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        m.insert(k.clone(), json!(v));
    }
    Value::Object(m)
}
fn versions_json(pairs: &[(String, String)]) -> String {
    let inner = pairs.iter().map(|(k, v)| {
        format!("{}:{}", json!(k), json!(v))
    }).collect::<Vec<_>>().join(",");
    format!("{{{inner}}}")
}
/// Existing unscoped tariffs keep their original two-origin semantics.
pub fn dispatch_tariff_matches(scope:&Value,origin:&str)->bool{
    let assigned=str_field(scope,"dispatchLocationId");
    if assigned.is_empty(){matches!(origin,""|"STORE"|"FACTORY")}
    else{assigned==origin}
}
/// Unscoped legacy delivery groups belong to the built-in factory.
pub fn shipping_group_origin(group:&Value)->&str{
    match str_field(group,"dispatchLocationId"){""=>"FACTORY",id=>id}
}
/// Read only the group registered for the applicable dispatch location.
pub fn shipping_group_id_at<'a>(product:&'a Value,shipping:&Value,origin:&str)->&'a str{
    let origin=if origin.is_empty(){"FACTORY"}else{origin};
    if let Some(value)=field(product,"shippingGroupIdsByDispatchLocation").get(origin){
        return value.as_str().unwrap_or("");
    }
    let legacy=str_field(product,"shippingGroupId");
    if !legacy.is_empty()&&rows(field(shipping,"groups")).iter().any(|g|
        str_field(g,"id")==legacy&&shipping_group_origin(g)==origin){
        legacy
    }else{""}
}
pub fn set_shipping_group_at(product:&mut Value,origin:&str,group:&str)->Result<(),String>{
    if origin.trim().is_empty(){return Err("출고지를 선택하세요.".into());}
    if !field(product,"shippingGroupIdsByDispatchLocation").is_object(){
        set(product,"shippingGroupIdsByDispatchLocation",json!({}))?;
    }
    set(&mut product["shippingGroupIdsByDispatchLocation"],origin,json!(group))
}
#[test]
fn scoped_group_assignments_preserve_factory_and_never_supply_another_location(){
    let old=json!({"products":[{"id":"p","name":"Item","origin":"FACTORY","shippingGroupId":"g-f"}],
        "shipping":{"epoch":1,"productRules":{},"productHistory":{},"combinations":[],"groups":[
            {"id":"g-f","current":{"version":"vf","maxBundle":1,"maxConfirmed":true,"fees":{"1":3100}}},
            {"id":"g-s","dispatchLocationId":"STORE","current":{"version":"vs","maxBundle":1,"maxConfirmed":true,"fees":{"1":5700}}}
        ]}});
    let quote=|state:&Value,scope:&str|recommend(&json!({
        "orderType":"AGENCY","recipients":[{"id":"r","dispatchOrigin":scope,
            "items":[{"productId":"p","variantId":"v","origin":scope,"quantity":1}]}]}),state).unwrap()["total"].clone();
    assert_eq!(quote(&old,"FACTORY"),3100);
    assert!(quote(&old,"STORE").is_null());
    let assign_at=|state:&Value,target:&str|shipping_action(&json!({
        "action":"assign_products","state":state,"assignments":{"p":target},
        "dispatchLocationId":"STORE","now":"2026-12-18T10:00:00Z"
    }));
    assert!(assign_at(&old,"g-f").is_err());
    let configured=assign_at(&old,"g-s").unwrap()["state"].clone();
    assert_eq!(quote(&configured,"FACTORY"),3100);
    assert_eq!(quote(&configured,"STORE"),5700);
    let removed=assign_at(&configured,"").unwrap()["state"].clone();
    assert_eq!(quote(&removed,"FACTORY"),3100);
    assert!(quote(&removed,"STORE").is_null());
    assert_eq!(removed["shipping"]["productRules"],old["shipping"]["productRules"]);
}
fn product_rule_at<'a>(shipping:&'a Value,product:&Value,origin:&str)->Option<&'a Value>{
    let rule=field(field(shipping,"productRules"),str_field(product,"id"));
    rule.as_object().filter(|_|dispatch_tariff_matches(rule,origin)).map(|_|rule)
}
fn product_rule<'a>(shipping:&'a Value,product:&Value)->Option<&'a Value>{
    product_rule_at(shipping,product,str_field(product,"origin"))
}
fn active_group_at<'a>(shipping:&'a Value,product:&Value,origin:&str)->Option<&'a Value>{
    let origin=if origin.is_empty(){"FACTORY"}else{origin};
    let group_id=shipping_group_id_at(product,shipping,origin);
    rows(field(shipping,"groups")).iter()
        .find(|g|!group_id.is_empty()&&str_field(g,"id")==group_id&&!has_value(field(g,"deletedAt"))&&shipping_group_origin(g)==origin)
}
pub(super) fn active_group<'a>(shipping:&'a Value,product:&Value)->Option<&'a Value>{
    active_group_at(shipping,product,str_field(product,"origin"))
}
pub(super) fn rule_for<'a>(shipping:&'a Value,product:&Value)->(Option<&'a Value>,Option<&'a Value>){
    rule_for_at(shipping,product,str_field(product,"origin"))
}
fn rule_for_at<'a>(shipping:&'a Value,product:&Value,origin:&str)->(Option<&'a Value>,Option<&'a Value>){
    let group=active_group_at(shipping,product,origin);
    (group,group.map(|g|field(g,"current")).or_else(||product_rule_at(shipping,product,origin)))
}
fn tariff_origin<'a>(product:&'a Value,origin:&'a str)->&'a str{
    let assigned=str_field(product,"origin");if assigned.is_empty(){origin}else{assigned}
}
fn combination_versions(key: &str, shipping: &Value, state: &Value) -> Vec<(String, String)> {
    let mut versions = Vec::new();
    let origin=key.split('|').next().filter(|s|!s.is_empty()).unwrap_or("FACTORY");
    for chunk in key.split('|').skip(1) {
        let pid = chunk.split('@').next().unwrap_or("");
        let product = find_by_id(field(state, "products"), pid);
        let group = product.and_then(|p|active_group_at(shipping,p,origin));
        let group_id = group.map(|g| str_field(g, "id")).unwrap_or("individual");
        assign(&mut versions, format!("assignment:{pid}"), group_id.to_string());
        let rule_key = group.map(|g| format!("group:{}",str_field(g,"id")))
            .unwrap_or_else(|| format!("product:{pid}"));
        let version = group.map(|g| str_field(field(g,"current"),"version"))
            .or_else(|| {
                product.and_then(|p|product_rule_at(shipping,p,tariff_origin(p,origin))).and_then(|r|r.get("version")).and_then(Value::as_str)
            })
            .unwrap_or("unregistered");
        assign(&mut versions, rule_key, version.to_string());
    }
    versions
}
fn valid_item(item: &Value) -> bool {
    !str_field(item,"productId").is_empty()
        && !str_field(item,"variantId").is_empty()
        && field(item,"quantity").as_i64().is_some_and(|q| q != 0)
}
pub(super) fn parcel_combination_allowed(order:&Value,recipient:&Value)->bool{
    // Historical records without a type are retained on their former parcel
    // path; explicitly non-parcel and retail orders cannot update tariffs.
    matches!(str_field(order,"orderType"),"AGENCY"|"DEALER"|"")
        && !flag(recipient,"quickDelivery")
}
/// Registered location identity is independent of its execution mode.
/// Execution mode is separate from physical origin identity.
pub fn dispatch_mode<'a>(state:&'a Value,id:&str)->Option<&'a str>{
    if let Some(locations)=field(state,"settings").get("dispatchLocations"){
        return locations.as_array()?.iter()
            .find(|r|!id.is_empty()&&str_field(r,"id")==id)
            .and_then(|r|r.get("mode")).and_then(Value::as_str)
            .filter(|mode|matches!(*mode,"DIRECT"|"REQUEST"));
    }
    // Only records predating the registry inherit the original defaults.
    match id{"STORE"=>Some("DIRECT"),"FACTORY"=>Some("REQUEST"),_=>None}
}
/// Read frozen mode, not mutable settings, for previously transferred work.
pub fn queue_dispatch_mode(entry:&Value)->Option<&str>{
    if let Some(mode)=field(entry,"snapshot").get("dispatchMode"){
        return mode.as_str().filter(|mode|matches!(*mode,"DIRECT"|"REQUEST"));
    }
    // Legacy queues never stored the fixed modes. Never consult live settings.
    match str_field(entry,"origin"){"STORE"=>Some("DIRECT"),"FACTORY"=>Some("REQUEST"),_=>None}
}
/// Check the actual selected location, not only the channel's default.
pub(super) fn fulfillment_location_supported(state:&Value,id:&str,method:&str)->bool{
    registered_dispatch_location(state,id)&&
        find_by_id(field(field(state,"settings"),"dispatchLocations"),id)
            .is_some_and(|row|super::sales_channel_policy::dispatch_supports_fulfillment(row,method))
}

/// Display names are independent of the frozen dispatch execution codes.
pub fn dispatch_location_label(settings:&Value,id:&str)->String{
    settings["dispatchLocations"].as_array().into_iter().flatten()
        .find(|row|row["id"].as_str()==Some(id))
        .and_then(|row|row["name"].as_str()).map(str::trim)
        .filter(|name|!name.is_empty()).map(str::to_owned)
        .unwrap_or_else(||match id{"STORE"=>"매장","FACTORY"=>"공장",_=>id}.to_owned())
}
pub fn resolve_product_dispatch_location(state:&Value,raw:&str)->Result<String,String>{
    let raw=raw.trim();
    if raw.is_empty()||raw=="판매 경로 기본 출고지"{return Ok(String::new());}
    let settings=&state["settings"];
    let mut ids=vec!["STORE".to_owned(),"FACTORY".to_owned()];
    for row in rows(field(settings,"dispatchLocations")){
        let id=str_field(row,"id");
        if !id.is_empty()&&!ids.iter().any(|old|old==id){ids.push(id.to_owned());}
    }
    let candidates=ids.into_iter().filter(|id|
        active_dispatch_location(state,id)&&(id==raw||dispatch_location_label(settings,id)==raw
            ||(id=="STORE"&&raw=="매장")||(id=="FACTORY"&&raw=="공장")))
        .collect::<Vec<_>>();
    if candidates.len()!=1{return Err("등록된 사용 중인 출고지를 확인하세요.".into());}
    Ok(candidates[0].clone())
}
pub fn registered_dispatch_location(state:&Value,id:&str)->bool{
    dispatch_mode(state,id).is_some()
}

/// New work may only select active entries. Historical registration remains
/// available independently of activation.
pub fn active_dispatch_location(state:&Value,id:&str)->bool{
    registered_dispatch_location(state,id)&&rows(field(field(state,"settings"),"dispatchLocations")).iter()
        .find(|r|str_field(r,"id")==id).is_none_or(|r|field(r,"active")!=false)
}
pub(super) fn reception_channel<'a>(state:&'a Value,order:&Value)->Option<&'a Value>{
    let id=str_field(order,"salesChannelId");
    if id.is_empty(){return None;}
    find_by_id(field(field(state,"settings"),"salesChannels"),id)
}
/// Each resolved delivery has exactly one origin and one handover method.
/// Unresolved mixed deliveries remain pending until their origins are known.
pub(super) fn reception_location_methods(
    state:&Value,channel:Option<&Value>,row:&Value
)->Result<Option<super::sales_channel_policy::FulfillmentMethods>,String>{
    use super::sales_channel_policy::{channel_allows_location,FulfillmentMethods,FULFILLMENT_METHODS};
    let Some(channel)=channel.filter(|r|r.get("dispatchLocationIds").is_some())else{return Ok(None);};
    let mut origins=std::collections::BTreeSet::new();
    let origin=str_field(row,"dispatchOrigin");
    if !origin.is_empty(){origins.insert(origin);}
    for item in rows(field(row,"items")){
        let origin=str_field(item,"origin");
        if !origin.is_empty(){origins.insert(origin);}
    }
    if origins.is_empty(){return Ok(None);}
    if origins.iter().any(|id|!channel_allows_location(channel,id)||!active_dispatch_location(state,id)){
        return Err("판매 경로에서 사용하는 출고지를 확인하세요.".into());
    }
    let methods=FULFILLMENT_METHODS.iter().filter(|(method,_)|
        origins.iter().all(|id|fulfillment_location_supported(state,id,method)))
        .map(|(method,_)|(*method).to_owned()).collect::<Vec<_>>();
    if origins.len()>1&&pending_dispatch(row){return Ok(None);}
    if origins.len()>1{return Err("출고지별로 배송 건을 나누세요.".into());}
    if methods.is_empty(){return Err("출고지의 상품 인계 방식을 설정하세요.".into());}
    Ok(Some(FulfillmentMethods::Choices(methods)))
}

/// Resolve a new item from the registered product, then its channel default.
fn catalog_dispatch_assignment<'a>(state:&'a Value,product_id:&str)->&'a str{
    find_by_id(field(state,"products"),product_id).map(|p|str_field(p,"origin")).unwrap_or("")
}
pub(super) fn reception_catalog_dispatch_origin<'a>(state:&'a Value,channel:&'a Value,product_id:&str)->Option<&'a str>{
    let assigned=catalog_dispatch_assignment(state,product_id);
    let candidate=if assigned.is_empty(){str_field(channel,"defaultDispatchLocationId")}else{assigned};
    (!candidate.is_empty()&&active_dispatch_location(state,candidate)&&
        super::sales_channel_policy::channel_allows_location(channel,candidate)).then_some(candidate)
}
pub fn reception_dispatch_basis(state:&Value,order:&Value)->Value{
    let id=str_field(order,"salesChannelId");
    if id.is_empty(){return Value::Null;}
    let channel=reception_channel(state,order);
    let default=channel.map(|r|str_field(r,"defaultDispatchLocationId")).unwrap_or("");
    let mut origins=std::collections::BTreeSet::new();
    if !default.is_empty(){origins.insert(default);}
    for row in rows(field(order,"recipients")){
        let origin=str_field(row,"dispatchOrigin");if !origin.is_empty(){origins.insert(origin);}
        for item in rows(field(row,"items")){
            let origin=str_field(item,"origin");if !origin.is_empty(){origins.insert(origin);}
        }
    }
    if let Some(ids)=channel.and_then(|r|r["dispatchLocationIds"].as_array()){
        origins.extend(ids.iter().filter_map(Value::as_str));
    }
    json!({"channelId":id,"active":channel.map(|r|field(r,"active")),
        "defaultDispatchLocationId":default,"dispatchLocationIds":channel.and_then(|r|r.get("dispatchLocationIds")),
        "locations":origins.into_iter().map(|id|{
            let capabilities=find_by_id(&state["settings"]["dispatchLocations"],id).and_then(|r|r.get("fulfillmentMethods"));
            json!({"id":id,"active":active_dispatch_location(state,id),"mode":dispatch_mode(state,id),"fulfillmentMethods":capabilities})
        }).collect::<Vec<_>>()})
}
/// Legacy nonempty recipient origins with no provenance are explicit, not
/// guessed defaults. AUTO is written only by new automatic initialization.
/// An unassigned product uses the selected channel; a saved catalog origin wins.
pub fn resolve_reception_recipient_dispatch(state:&Value,order:&Value,recipient:&mut Value)->Result<(),String>{
    let old=str_field(recipient,"dispatchOrigin").to_owned();
    let auto=old.is_empty()||str_field(recipient,"dispatchOriginSource")=="AUTO";
    let channel=reception_channel(state,order);
    let has_channel=!str_field(order,"salesChannelId").is_empty();
    let authoritative=state.get("settings").is_some_and(Value::is_object);
    if has_channel&&authoritative&&channel.is_none_or(|r|field(r,"active")==false){
        return Err("사용 중인 판매 경로를 선택하세요.".into());
    }
    if auto&&has_channel&&!authoritative&&channel.is_none(){
        // A state-free manual model must not invent a channel default.
        super::set(recipient,"dispatchOriginSource",json!("AUTO"))?;
        return Ok(());
    }
    let mut origin=old.clone();
    if auto{
        if let Some(channel)=channel{
            let default=str_field(channel,"defaultDispatchLocationId");
            // Unassigned items do not force a second (or third) delivery
            // when another item already determines a valid origin.
            let fallback=if channel.get("dispatchLocationIds").is_some(){
                let fixed=rows(field(recipient,"items")).iter()
                    .map(|item|catalog_dispatch_assignment(state,str_field(item,"productId")))
                    .filter(|id|!id.is_empty()&&active_dispatch_location(state,id)&&
                        super::sales_channel_policy::channel_allows_location(channel,id)).collect::<Vec<_>>();
                if fixed.contains(&default){default}else{fixed.first().copied().unwrap_or(default)}
            }else{default};
            let mut chosen:Option<String>=None;
            let mut conflict=false;
            let mut missing=false;
            if let Some(items)=recipient.get_mut("items").and_then(Value::as_array_mut){
                for item in items{
                    let pid=str_field(item,"productId");
                    // An unused worksheet slot is not a competing shipment.
                    if pid.is_empty()&&str_field(item,"name").trim().is_empty(){continue;}
                    let candidate=if fallback!=default&&catalog_dispatch_assignment(state,pid).is_empty(){
                        Some(fallback)
                    }else{reception_catalog_dispatch_origin(state,channel,pid)};
                    let Some(candidate)=candidate else{
                        missing=true;
                        super::set(item,"origin",json!(""))?;
                        continue;
                    };
                    conflict|=chosen.as_deref().is_some_and(|previous|previous!=candidate);
                    if chosen.is_none(){chosen=Some(candidate.to_owned());}
                    super::set(item,"origin",json!(candidate))?;
                }
            }
            origin=if conflict||missing{String::new()}else{chosen.unwrap_or_else(||default.to_owned())};
            if !origin.is_empty()&&!active_dispatch_location(state,&origin){origin.clear();}
        }else if old.is_empty()||authoritative{
            // Preserve the established non-channel workflow.
            origin="FACTORY".to_owned();
        }
        super::set(recipient,"dispatchOriginSource",json!("AUTO"))?;
    }
    if auto&&!old.is_empty()&&old!=origin{
        let retained=rows(field(recipient,"items")).iter()
            .map(|i|str_field(i,"origin").to_owned()).collect::<Vec<_>>();
        if let Some(map)=recipient.as_object_mut(){
            map.remove("shippingCharge");map.remove("actualFreight");
            if let Some(charges)=map.get_mut("shippingCharges").and_then(Value::as_object_mut){
                charges.retain(|id,_|retained.contains(id));
            }
        }
    }
    if origin.is_empty(){
        if let Some(map)=recipient.as_object_mut(){map.remove("dispatchOrigin");}
        return Ok(());
    }
    if channel.is_some_and(|channel|!super::sales_channel_policy::channel_allows_location(channel,&origin)){
        return Err("판매 경로에서 사용하는 출고지를 선택하세요.".into());
    }
    if authoritative&&!registered_dispatch_location(state,&origin){return Err("등록된 출고지를 확인하세요.".into());}
    super::set(recipient,"dispatchOrigin",json!(origin))?;
    if let Some(items)=recipient.get_mut("items").and_then(Value::as_array_mut){
        for item in items{super::set(item,"origin",json!(origin))?;}
    }
    Ok(())
}
/// The source recipient can appear on several deliveries, each with its own
/// destination identity, origin, actual method and accounting. Never duplicate
/// a generic manual amount across those deliveries.
fn split_channel_deliveries(order:&mut Value)->Result<(),String>{
    let recipients=order["recipients"].as_array_mut().ok_or("배송 정보를 확인하세요.")?;
    let mut ids=recipients.iter().filter_map(|r|r["id"].as_str()).map(str::to_owned)
        .collect::<std::collections::HashSet<_>>();
    let mut deliveries=Vec::new();
    for row in recipients.iter().cloned(){
        let mut groups:Vec<(String,Vec<Value>)>=Vec::new();
        // A missing origin is still resolved in the original worksheet row.
        if str_field(&row,"dispatchOriginSource")!="AUTO"||pending_dispatch(&row){
            deliveries.push(row);continue;
        }
        for item in rows(field(&row,"items")){
            let origin=str_field(item,"origin");
            if let Some((_,items))=groups.iter_mut().find(|(id,_)|id==origin){items.push(item.clone());}
            else{groups.push((origin.to_owned(),vec![item.clone()]));}
        }
        if groups.iter().filter(|(origin,_)|!origin.is_empty()).count()<2{
            deliveries.push(row);continue;
        }
        let source=str_field(&row,"id");
        if source.is_empty(){return Err("배송 건을 확인하세요.".into());}
        let fallback=groups.iter().find(|(origin,_)|!origin.is_empty()).map(|(origin,_)|origin.clone()).unwrap_or_default();
        if let Some(blank)=groups.iter().position(|(origin,_)|origin.is_empty()){
            let (_,placeholders)=groups.remove(blank);
            groups.iter_mut().find(|(origin,_)|*origin==fallback).unwrap().1.extend(placeholders);
        }
        for (index,(origin,mut items)) in groups.into_iter().enumerate(){
            let mut delivery=row.clone();
            if index>0{
                let base=format!("{source}:dispatch:{origin}");
                let mut id=base.clone();let mut collision=0;
                while !ids.insert(id.clone()){collision+=1;id=format!("{base}:{collision}");}
                super::set(&mut delivery,"id",json!(id))?;
                super::set(&mut delivery,"dispatchSplitFrom",json!(source))?;
                for item in &mut items{
                    if let Some(spans)=item.get_mut("sources").and_then(Value::as_array_mut){
                        for span in spans{
                            if str_field(span,"recipientId")==source{span["recipientId"]=json!(id);}
                        }
                    }
                }
            }
            super::set(&mut delivery,"dispatchOrigin",json!(origin))?;
            super::set(&mut delivery,"items",json!(items))?;
            let map=delivery.as_object_mut().ok_or("배송 정보 형식 오류")?;
            for key in ["shippingCharge","actualFreight","fulfillmentMethod","quickDelivery"]{map.remove(key);}
            if let Some(charges)=map.get_mut("shippingCharges").and_then(Value::as_object_mut){
                charges.retain(|id,_|id==&origin);
            }
            deliveries.push(delivery);
        }
    }
    *recipients=deliveries;
    // Manual source bindings follow the item when it moves to the sibling.
    let moves=recipients.iter().filter_map(|row|row["dispatchSplitFrom"].as_str().map(|source|(source,row)))
        .flat_map(|(source,row)|rows(&row["items"]).iter().filter_map(move |item|
            item["id"].as_str().map(|item|(source.to_owned(),item.to_owned(),row["id"].clone()))))
        .collect::<Vec<_>>();
    if let Some(assignments)=order.pointer_mut("/manualClassification/assignments").and_then(Value::as_object_mut){
        for assignment in assignments.values_mut(){
            if let Some((_,_,target))=moves.iter().find(|(source,item,_)|
                assignment["recipientId"].as_str()==Some(source)&&assignment["itemId"].as_str()==Some(item)){
                assignment["recipientId"]=target.clone();
            }
        }
    }
    Ok(())
}

pub fn resolve_reception_dispatch(state:&Value,order:&mut Value)->Result<(),String>{
    if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked")||str_field(order,"orderType").is_empty(){return Ok(());}
    let context=json!({"salesChannelId":field(order,"salesChannelId")});
    for row in order.get_mut("recipients").and_then(Value::as_array_mut).ok_or("배송 행을 확인하세요.")?{
        resolve_reception_recipient_dispatch(state,&context,row)?;
    }
    if reception_channel(state,&context).is_some_and(|r|r.get("dispatchLocationIds").is_some()){
        split_channel_deliveries(order)?;
    }
    Ok(())
}
/// A missing origin postpones billing, not recognition or dealer pricing.
/// Mixed rows already have independently billable origins on their items.
pub(super) fn pending_dispatch(row:&Value)->bool{
    str_field(row,"dispatchOriginSource")=="AUTO" &&
        rows(field(row,"items")).iter().any(|item|
            str_field(item,"origin").is_empty() &&
            (!str_field(item,"productId").is_empty()||!str_field(item,"name").trim().is_empty()))
}
pub(super) fn resolve_reception_quote_dispatch(state:&Value,order:&mut Value)->Result<(),String>{
    if !str_field(order,"salesChannelId").is_empty()||rows(field(order,"recipients")).iter()
        .any(|r|str_field(r,"dispatchOriginSource")=="AUTO"){
        resolve_reception_dispatch(state,order)?;
    }
    Ok(())
}

/// Preserve the legacy ordering of quote bundles. Additional locations
/// are grouped by their exact IDs, never by their common dispatch mode.
fn quote_items<'a>(recipient:&'a Value,state:&Value)->Result<Vec<(&'a str,Vec<&'a Value>)>,String>{
    let mut origins=vec![("STORE",Vec::new()),("FACTORY",Vec::new())];
    let mut positions=HashMap::from([("STORE",0usize),("FACTORY",1usize)]);
    for item in rows(field(recipient,"items")){
        let id=str_field(item,"origin");
        if id.is_empty(){continue;}
        let index=if let Some(index)=positions.get(id){*index}else{
            if !registered_dispatch_location(state,id){
                return Err("등록되지 않은 출고지의 상품이 있습니다. 출고지를 확인하세요.".into());
            }
            let index=origins.len();
            positions.insert(id,index);
            origins.push((id,Vec::new()));
            index
        };
        origins[index].1.push(item);
    }
    Ok(origins)
}

pub(super) fn recommend(order: &Value, state: &Value) -> Result<Value, String> {
    recommend_for(order,state,None)
}

pub(super) fn recommend_for_recipient(order:&Value,state:&Value,recipient:&Value)->Result<Value,String>{
    let mut updated=order.clone();
    if let Some(row)=updated["recipients"].as_array_mut().and_then(|rows|
        rows.iter_mut().find(|row|field(row,"id")==field(recipient,"id"))){
        *row=recipient.clone();
    }
    recommend_for(&updated,state,Some(recipient))
}

fn recommend_for(order:&Value,state:&Value,recipient:Option<&Value>)->Result<Value,String>{
    let current=super::sales_channel_decision::current_order_terms(state,order,&Value::Null)?;
    let recipients=recipient.map(std::slice::from_ref).unwrap_or_else(||rows(field(order,"recipients")));
    let fallback;
    let shipping = if has_value(field(state,"shipping")) { field(state,"shipping") }
        else {
            // A current channel cannot inherit an unpersisted historical
            // instrument tariff merely because its shipping ledger is absent.
            fallback=if current.is_some(){json!({})}else{initial_shipping()};
            &fallback
        };
    let epoch = field(shipping,"epoch").as_i64().unwrap_or(1);
    use super::sales_channel_policy::FreightPolicy;
    let amount=if let Some(FreightPolicy::RegisteredTariff(id))=current.as_ref().and_then(|(_,_,freight)|freight.as_ref())
        .filter(|_|current.as_ref().is_some_and(|(_,methods,_)|
            recipients.iter().any(|r|methods.actual(r).is_ok_and(|m|m=="PARCEL")))){
        // First approval uses the current version of the frozen selected
        // tariff. The existing shipment approval owns the applied version.
        let tariff=if has_value(field(order,"confirmedAt"))||flag(order,"pricesLocked"){
            super::amount_freight::registered_amount_tariff(shipping,id)?
        }else{super::amount_freight::selectable_amount_tariff(shipping,id)?}
            .ok_or("선택한 금액별 운임 정책을 확인하세요.")?;
        let record=find_by_id(field(shipping,"amountTariffs"),id).ok_or("금액별 운임 정책 누락")?;
        let version=str_field(&record["current"],"version");
        if version.trim().is_empty(){return Err("금액별 운임 정책 버전 누락".into());}
        Some((id.as_str(),version,tariff))
    }else{None};
    let mut bundles: Vec<Value> = Vec::new();
    let mut versions_for_string: Vec<String> = Vec::new();
    for recipient in recipients {
        for (origin,items) in quote_items(recipient,state)? {
            if items.is_empty() { continue; }
            let mut grouped: BTreeMap<String,i64> = BTreeMap::new();
            for item in &items {
                let product = field(item,"productId").as_str().unwrap_or("?");
                let variant = field(item,"variantId").as_str().unwrap_or("?");
                let key = format!("{product}@{variant}");
                let quantity = field(item,"quantity").as_i64().unwrap_or(0);
                let current = grouped.entry(key).or_default();
                *current = current.checked_add(quantity)
                    .ok_or_else(|| "수량 합계를 확인하세요.".to_string())?;
            }
            let key = format!("{}|{}",origin,grouped.iter()
                .map(|(name, quantity)| format!("{name}:{quantity}"))
                .collect::<Vec<_>>().join("|"));
            // Retail and non-parcel transport never consult the parcel tariff ledger.
            let actual=current.as_ref().map(|(_,methods,_)|methods.actual(recipient)).transpose()?;
            let group_allowed=if let Some((_,_,freight))=current.as_ref(){
                actual==Some("PARCEL")
                    &&freight.as_ref().is_some_and(FreightPolicy::uses_delivery_group)
                    &&!flag(recipient,"quickDelivery")
            }else{parcel_combination_allowed(order,recipient)};
            if !group_allowed{
                // Direct handover has no carrier charge by default. An
                // explicit customer charge remains a manual override, never a cost.
                let no_carrier_charge=actual.is_some_and(super::sales_channel_policy::optional_delivery_address);
                let default=if no_carrier_charge{Some(0_i64)}else{None};
                bundles.push(json!({
                    "key":key,"recipientId":field(recipient,"id"),"origin":origin,
                    "items":items,"versions":{},"description":"",
                    "recommendation":default,"baseRecommendation":default,
                    "reason":match actual{Some("PICKUP")=>"방문 수령 기본 운임 없음",
                        Some("DIRECT_HANDOVER")=>"직접 인계 기본 운임 없음",_=>"직접 운임 확인 필요"},"source":"MANUAL"
                }));
                continue;
            }
            let mut versions = combination_versions(&key,shipping,state);
            let mut by_group: Vec<(String,Vec<&Value>,&Value,String)> = Vec::new();
            let mut unknown = false;
            let mut expired = false;
            for &item in &items {
                // A new automatic quote must not consume a retired tariff.
                // Previously approved charges are owned by the shipment and
                // preserved by reconciliation, not by this current-rate lookup.
                let product = find_by_id(field(state,"products"),str_field(item,"productId"))
                    .filter(|p|super::catalog_membership::registered_product(p));
                let Some(product) = product else { unknown = true; continue };
                let group=active_group_at(shipping,product,origin);
                let basis=group.map(|g|field(g,"current"))
                    .or_else(||product_rule_at(shipping,product,tariff_origin(product,origin)));
                let scoped=basis.is_some_and(|r|!str_field(r,"dispatchLocationId").is_empty());
                if group.is_none()&&(has_value(field(recipient,"dispatchOrigin"))||scoped||!matches!(origin,"STORE"|"FACTORY")
                    ||!matches!(str_field(product,"origin"),""|"STORE"|"FACTORY"))
                    && !str_field(product,"origin").is_empty() && str_field(product,"origin") != origin {
                    unknown = true;
                    continue;
                }
                let Some(rule) = basis else {
                    unknown = true;
                    continue;
                };
                // A ShippingRule exists regardless of the legacy validity dates.
                if !rule.is_object() {
                    unknown = true;
                    expired = true;
                    continue;
                }
                let effective = group.map(|g| format!("group:{}",str_field(g,"id")))
                    .unwrap_or_else(|| format!("product:{}",str_field(product,"id")));
                assign(&mut versions,effective.clone(),str_field(rule,"version").to_string());
                assign(&mut versions,
                    format!("assignment:{}",str_field(product,"id")),
                    group.map(|g| str_field(g,"id")).unwrap_or("individual").to_string());
                let name = group.map(|g| str_field(g,"name"))
                    .unwrap_or_else(|| str_field(product,"name")).to_string();
                if let Some(entry) = by_group.iter_mut().find(|(k,_,_,_)| *k == effective) {
                    entry.1.push(item);
                    entry.2 = rule;
                } else {
                    by_group.push((effective,vec![item],rule,name));
                }
            }
            let values = versions_value(&versions);
            let known = rows(field(shipping,"combinations")).iter()
                .filter(|c| str_field(c,"key") == key &&
                    current_combination(c,state,shipping) &&
                    field(field(field(shipping,"dispatchBases"),origin),"restoredVersions")
                        .get(str_field(c,"id")).unwrap_or_else(||field(c,"versions"))==&values)
                .max_by(|a,b| str_field(a,"at").cmp(str_field(b,"at")));
            let (recommendation,reason,source): (Option<i64>,String,&str) =
                if items.iter().any(|i| !valid_item(i) ||
                    field(i,"quantity").as_i64().is_none_or(|q| q > super::MAX_SAFE)) {
                    (None,"상품/옵션/수량 확인 필요".into(),"MANUAL")
                } else if let Some(known) = known.filter(|_| !expired) {
                    (safe(field(known,"charge")),"현재 기준의 확인된 동일 조합".into(),"COMBINATION")
                } else if unknown {
                    (None,"상품별 기본 운임 미등록 / 확인 필요".into(),"MANUAL")
                } else {
                    let mut charges = Vec::new();
                    let mut reason = String::new();
                    for (_key, group_items, rule, group_name) in &by_group {
                        let q = group_items.iter().filter_map(|i| field(i,"quantity").as_i64())
                            .try_fold(0_i64, |sum, n| sum.checked_add(n))
                            .unwrap_or(i64::MAX);
                        if group_items.iter().any(|i| field(i,"quantity").as_i64()
                            .is_none_or(|n| n == 0)) {
                            reason = "수량 확인 필요".into(); break;
                        }
                        // Since the approved freight-range redesign, maxBundle and
                        // registered fees are authoritative. Legacy packable flags
                        // must not override a confirmed rate (Nov 10 change).
                        if let Some(per_item) = safe(field(rule,"perItem")) {
                            if let Some(v) = per_item.checked_mul(q).filter(|n| safe(&json!(n)).is_some()) {
                                charges.push(v);
                                continue;
                            }
                            reason = "운임 금액 오류".into(); break;
                        }
                        if flag(rule,"maxConfirmed") && field(rule,"maxBundle").as_i64() == Some(1) {
                            if let Some(single) = safe(field(field(rule,"fees"),"1")) {
                                if let Some(v) = single.checked_mul(q).filter(|n| safe(&json!(n)).is_some()) {
                                    charges.push(v); continue;
                                }
                            }
                            reason = format!("{group_name} 1개 운임 확인 필요"); break;
                        }
                        // REQ-059: the confirmed maximum limits each parcel,
                        // not the total order. Use full parcels and the exact
                        // remainder; never invent an unregistered tariff.
                        if flag(rule,"maxConfirmed") {
                            if let Some(max)=field(rule,"maxBundle").as_i64()
                                .filter(|m| *m>1 && *m<=super::MAX_SAFE && q>*m)
                            {
                                let full_count=q/max;
                                let remainder=q%max;
                                let fees=field(rule,"fees");
                                let Some(full_fee)=safe(field(fees,&max.to_string())) else{
                                    reason=format!("{group_name} {max}개 운임 확인 필요");
                                    break;
                                };
                                let remainder_fee=if remainder==0{0}else{
                                    let Some(fee)=safe(field(fees,&remainder.to_string())) else{
                                        reason=format!("{group_name} {remainder}개 운임 확인 필요");
                                        break;
                                    };
                                    fee
                                };
                                let charge=full_fee.checked_mul(full_count)
                                    .and_then(|v|v.checked_add(remainder_fee))
                                    .filter(|v| (0..=super::MAX_SAFE).contains(v));
                                if let Some(charge)=charge{
                                    charges.push(charge);
                                    continue;
                                }
                                reason="운임 금액 오류".into();
                                break;
                            }
                        }
                        if let Some(fee) = safe(field(field(rule,"fees"),&q.to_string())) {
                            charges.push(fee);
                        } else {
                            reason = format!("{group_name} {q}개 운임 확인 필요"); break;
                        }
                    }
                    if reason.is_empty() && !by_group.is_empty() {
                        (checked_sum(charges),"현재 상품별/동급 그룹 기본 운임표".into(),"GROUP")
                    } else {
                        (None,reason,"MANUAL")
                    }
                };
            let description = format!("{} / {}",
                if str_field(recipient,"name").is_empty() {"수취인 확인"}
                else {str_field(recipient,"name")},
                items.iter().map(|i| {
                    let q = if field(i,"quantity").is_null() {"null".to_string()}
                        else {field(i,"quantity").to_string()};
                    format!("{} × {q}",str_field(i,"name"))
                }).collect::<Vec<_>>().join(" + "));
            // All tariffs and combinations yield a BASE charge. The actual
            // recommendation is derived once from the staff-controlled
            // remote-area flag, never written back into the tariff table.
            let remote = super::remote_delivery::resolve_recipient(recipient)?;
            let selected = flag(&remote,"checked");
            let applied = if selected {
                super::remote_delivery::multiply(recommendation,recipient)
            } else {recommendation};
            let mut bundle=json!({
                "key":key,"recipientId":field(recipient,"id"),"origin":origin,
                "items":items,"versions":values,"description":description,
                "recommendation":applied,"reason":if selected && recommendation.is_some() && applied.is_none()
                    {"도서/산간 운임 금액 오류"}else{reason.as_str()},
                "source":if selected && recommendation.is_some() && applied.is_none()
                    {"MANUAL"}else{source}
            });
            // Preserve the normal-order Rust/TS contract. The optional
            // baseRecommendation field is emitted only when multiplying:
            // reconciliation must persist the undoubled base in ship.charges.
            if selected {bundle["baseRecommendation"]=json!(recommendation);}
            let basis=dispatch_basis(shipping,origin);
            if basis!=1{
                bundle["dispatchBasis"]=json!(basis);
                assign(&mut versions,format!("dispatchBasis:{origin}"),basis.to_string());
            }
            versions_for_string.push(versions_json(&versions));
            bundles.push(bundle);
        }
    }
    if let (Some((id,version,tariff)),Some((transaction,methods,_)))=(amount,current.as_ref()){
        super::direct_shipment_policy::apply_recipient_amount_freight(order,recipients,&mut bundles,Some(tariff),
            Some(methods),order_parcel_scope(order,*transaction))?;
        // Record the exact selected tariff version in the existing freight
        // basis. Keep it separate from the product/group rule ledger.
        for bundle in &mut bundles{
            if bundle["source"]=="AMOUNT_TARIFF"{
                let versions=vec![(format!("amountTariff:{id}"),version.to_owned())];
                bundle["versions"]=versions_value(&versions);
                versions_for_string.push(versions_json(&versions));
            }
        }
    }else if current.is_none()&&super::direct_shipment_policy::enabled(order) {
        super::direct_shipment_policy::apply_base_freight(order,recipients,&mut bundles)?;
    }
    let total = if recipients.iter().any(pending_dispatch) || bundles.is_empty() || bundles.iter()
        .any(|b| !has_value(field(b,"recommendation"))) {
        None
    } else {
        bundles.iter().map(|b| safe(field(b,"recommendation")))
            .collect::<Option<Vec<_>>>().and_then(checked_sum)
    };
    let version = format!("{{\"epoch\":{epoch},\"groups\":[{}]}}",
        versions_for_string.join(","));
    Ok(json!({"bundles":bundles,"total":total,"version":version}))
}



/// Quote an UNCONFIRMED edited reception without modifying tariff masters.
/// Existing shipping::recommend remains the sole product/group rate engine.
/// An explicitly typed base charge takes precedence only for that recipient
/// and origin, and the native remote-delivery multiplier applies exactly once.
/// Return the unmultipled automatic tariff for one shipment origin.
pub(super) fn base_recommendation(quote:&Value,origin:&str)->Value{
    rows(field(quote,"bundles")).iter()
        .find(|bundle|str_field(bundle,"origin")==origin)
        .map(|bundle|bundle.get("baseRecommendation")
            .unwrap_or_else(||field(bundle,"recommendation")))
        .cloned().unwrap_or(Value::Null)
}

/// Billing is independent of the available underlying tariff.
pub(super) fn billing_charge(applied:Option<i64>,exempt:bool,code:&str)->(Option<i64>,&'static str){
    if exempt{(Some(0),"EXEMPT")}
    else if code=="020"{(Some(0),"COLLECT")}
    else if applied.is_none(){(None,"UNREGISTERED")}
    else{(applied,"CHARGED")}
}

/// Draft B2C orders use order scope; already confirmed orders retain their
/// original calculation unless their confirmation explicitly captured it.
pub(super) fn order_parcel_scope(order:&Value,transaction:super::sales_channel_policy::TransactionType)->bool{
    transaction==super::sales_channel_policy::TransactionType::B2C
        && ((!has_value(field(order,"confirmedAt"))&&!flag(order,"pricesLocked"))
            || order.pointer("/confirmationSnapshot/salesChannelTerms/parcelFreightScope")
                .and_then(Value::as_str)==Some("ORDER"))
}

pub(super) fn whole_order_item_subtotal(order:&Value)->Option<i64>{
    super::pricing::item_subtotal(rows(field(order,"recipients")).iter()
        .flat_map(|row|rows(field(row,"items")).iter()))
}

/// The threshold waives the billed parcel charge, never the outlet tariff.
pub(super) fn parcel_charge_waived(order:&Value,row:&Value,transaction:Option<super::sales_channel_policy::TransactionType>,
    freight:Option<&super::sales_channel_policy::FreightPolicy>,code:&str)->bool{
    if flag(row,"quickDelivery")||code=="020"{return false;}
    let Some(super::sales_channel_policy::FreightPolicy::DeliveryGroupWithFreeParcel{minimum})=freight
        else{return false;};
    let amount=if transaction.is_some_and(|kind|order_parcel_scope(order,kind)){
        whole_order_item_subtotal(order)
    }else{super::pricing::item_subtotal(rows(field(row,"items")).iter())};
    amount.is_some_and(|amount|amount>=*minimum)
}

pub(super) fn reception_client_exempt(order:&Value,state:&Value,client:&Value)->Result<bool,String>{
    let current=super::sales_channel_decision::current_order_terms(state,order,client)?;
    let dealer=if let Some((transaction,_,_))=current{
        transaction==super::sales_channel_policy::TransactionType::B2B
    }else{!super::direct_shipment_policy::enabled(order)};
    Ok(dealer&&flag(client,"shippingFeeExcluded"))
}

pub(super) fn reception_recommend_for_client(order:&Value,state:&Value,client:&Value)->Result<Value,String>{
    let mut quote=reception_recommend(order,state)?;
    let exempt=reception_client_exempt(order,state,client)?;
    let bundles=quote["bundles"].as_array_mut().ok_or("배송 운임 목록 오류")?;
    let mut charges=Vec::new();
    for bundle in bundles{
        let quick=rows(field(order,"recipients")).iter().find(|r|field(r,"id")==field(bundle,"recipientId"))
            .is_some_and(|r|flag(r,"quickDelivery"));
        let (amount,reason)=if exempt&&!quick{(Some(0),"EXEMPT")}
            else{(safe(field(bundle,"billableCharge")),str_field(bundle,"billingReason"))};
        let reason=if (bundle["source"]=="AMOUNT_TARIFF" ||
            (super::sales_channel_decision::legacy_direct_payment(state,order)))
            && !quick && reason=="CHARGED" && amount==Some(0){
            "DIRECT_EXEMPT"
        }else{reason};
        bundle["billingReason"]=json!(reason);
        bundle["billableCharge"]=json!(amount);
        charges.push(amount);
    }
    quote["total"]=json!(if rows(field(order,"recipients")).iter().any(pending_dispatch){None}
        else if exempt && !rows(field(order,"recipients")).iter().any(|r|flag(r,"quickDelivery")){Some(0)}
        else if charges.is_empty(){None}
        else{charges.into_iter().collect::<Option<Vec<_>>>().and_then(checked_sum)});
    Ok(quote)
}

pub(super) fn reception_recommend(order:&Value,state:&Value)->Result<Value,String>{
    let current=super::sales_channel_decision::current_order_terms(state,order,&Value::Null)?;
    let mut quote=recommend(order,state)?;
    let bundles=quote["bundles"].as_array_mut().ok_or("배송 운임 목록 오류")?;
    let mut billed=Vec::new();
    for bundle in bundles {
        let recipient_id=str_field(bundle,"recipientId");
        let origin=str_field(bundle,"origin").to_owned();
        let recipient=rows(field(order,"recipients")).iter().find(|r|
            str_field(r,"id")==recipient_id
        ).ok_or("계산할 수취인을 찾을 수 없습니다.")?;
        let nonparcel=current.as_ref().map(|(_,methods,_)|methods.actual(recipient)).transpose()?
            .is_some_and(|method|method!="PARCEL");
        let manual=if nonparcel{super::manual_freight(recipient,&origin)?}
            else{super::applied_manual_freight(recipient,&origin)?};
        let from_staff=manual.is_some();
        let applied=manual.or_else(||safe(field(bundle,"recommendation")));
        bundle["appliedCharge"]=json!(applied);
        bundle["source"]=json!(if from_staff{"MANUAL"}else{
            str_field(bundle,"source")
        });
        let code=super::workflow::shipment_freight_code(order,recipient);
        bundle["freightCode"]=json!(if code=="020"{"020"}else{"010"});
        let free_parcel=if nonparcel{false}else{
            parcel_charge_waived(order,recipient,current.as_ref().map(|(kind,_,_)|*kind),
                current.as_ref().and_then(|(_,_,freight)|freight.as_ref()),code)
        };
        let (billable,reason)=billing_charge(applied,free_parcel,code);
        let reason=if free_parcel{"DIRECT_EXEMPT"}else{reason};
        bundle["billableCharge"]=json!(billable);
        bundle["billingReason"]=json!(reason);
        billed.push(billable);
    }
    let total=if billed.is_empty()||rows(field(order,"recipients")).iter().any(pending_dispatch){None}else{
        billed.into_iter().collect::<Option<Vec<_>>>()
            .and_then(checked_sum)
    };
    quote["total"]=json!(total);
    Ok(quote)
}

/// State-changing tariff operations corresponding to src/shipping.ts. IDs and
/// timestamps are supplied by the caller instead of reading process globals.
pub(super) fn shipping_action(payload: &Value) -> Result<Value, String> {
    use super::{req, required_str};
    let action=required_str(payload,"action")?;
    match action {
        "create_dispatch_basis" | "apply_dispatch_basis" => {
            let state=req(payload,"state")?;
            let origin=required_str(payload,"dispatchLocationId")?;
            if !active_dispatch_location(state,origin){return Err("사용 중인 출고지를 선택하세요.".into());}
            let mut shipping=req(payload,"shipping")?.clone();
            let now=required_str(payload,"now")?;
            let records=dispatch_basis_rows(&shipping,origin);
            if !field(&shipping,"dispatchBases").is_object(){shipping["dispatchBases"]=json!({});}
            if shipping["dispatchBases"].get(origin).is_none(){
                shipping["dispatchBases"][origin]=json!({"selected":1,"rows":records});
            }
            // Capture only valid learned amounts, not obsolete/deleted items.
            // Fixed tariffs are edited in their own screen; this is the ledger
            // for the previously observed combinations, not a tariff rollback.
            let previous=rows(field(&shipping,"combinations")).iter()
                .filter(|r|combination_origin(r)==origin && current_combination(r,state,&shipping))
                .map(|r|json!(str_field(r,"id"))).collect::<Vec<_>>();
            let old=dispatch_basis(&shipping,origin);
            let restored=field(payload,"basisId").as_i64().filter(|id|*id!=old)
                .and_then(|id|rows(&shipping["dispatchBases"][origin]["rows"]).iter().find(|r|r["id"]==id))
                .into_iter().flat_map(|entry|rows(&entry["lastCurrentCombinations"])).filter_map(|id|{
                    let id=id.as_str()?;
                    let record=find_by_id(field(&shipping,"combinations"),id)?;
                    if combination_origin(record)!=origin||!flag(record,"active"){return None;}
                    let key=str_field(record,"key");
                    let stored=field(record,"versions").as_object()?;
                    let current=versions_value(&combination_versions(key,&shipping,state));
                    let current_map=current.as_object()?;
                    // Only amounts for the same product/group assignments apply
                    // when an operator explicitly restores a prior basis.
                    let assignments_match=current_map.iter().filter(|(k,_)|k.starts_with("assignment:"))
                        .all(|(k,v)|stored.get(k)==Some(v));
                    if !assignments_match || current_map.len()!=stored.len()
                        || current_map.keys().any(|key|!stored.contains_key(key)){return None;}
                    Some((id.to_owned(),current))
                }).collect::<serde_json::Map<_,_>>();
            let ledger=&mut shipping["dispatchBases"][origin];
            let old=field(ledger,"selected").as_i64().ok_or("적용 중인 운임 기준을 확인하세요.")?;
            let records=ledger["rows"].as_array_mut().ok_or("운임 기준 목록을 확인하세요.")?;
            if action=="create_dispatch_basis"{
                let id=records.iter().filter_map(|row|row["id"].as_i64()).max()
                    .and_then(|id|id.checked_add(1)).ok_or("새 운임 기준을 만들 수 없습니다.")?;
                records.push(json!({"id":id,"createdAt":now,"periods":[]}));
                return Ok(json!({"shipping":shipping}));
            }
            let id=field(payload,"basisId").as_i64().filter(|v|*v>0).ok_or("운임 기준을 선택하세요.")?;
            if !records.iter().any(|r|r["id"]==id){return Err("이 출고지의 운임 기준을 선택하세요.".into());}
            if old==id{return Ok(json!({"shipping":shipping}));}
            let old_row=records.iter_mut().find(|r|r["id"]==old).ok_or("적용 중인 운임 기준을 확인하세요.")?;
            let period=old_row["periods"].as_array_mut().and_then(|v|v.last_mut())
                .filter(|p|p["until"].is_null()).ok_or("운임 기준 사용 이력을 확인하세요.")?;
            period["until"]=json!(now);
            old_row["lastCurrentCombinations"]=json!(previous);
            records.iter_mut().find(|r|r["id"]==id).and_then(|r|r["periods"].as_array_mut())
                .ok_or("운임 기준 사용 이력을 확인하세요.")?.push(json!({"from":now,"until":null}));
            ledger["selected"]=json!(id);
            ledger["restoredVersions"]=Value::Object(restored);
            Ok(json!({"shipping":shipping}))
        }
        "upgrade" => {
            // src/shipping.ts::upgradeShipping: preserve every existing record
            // and append only missing historical base classifications.
            let mut shipping=req(payload,"shipping")?.clone();
            let now=required_str(payload,"now")?;
            for (prefix,label,names) in [
                ("music","일반 보면대",["경량형","표준형","중량형"]),
                ("microphone","일반 마이크스탠드",["소형 포장","중형 포장","대형 포장"])
            ] {
                for (i,name) in names.iter().enumerate() {
                    let id=format!("{prefix}-type-{}",i+1);
                    let exists=rows(field(&shipping,"groups")).iter()
                        .any(|g|str_field(g,"id")==id);
                    if exists {continue;}
                    let version=field(field(payload,"groupVersions"),&id)
                        .as_str().filter(|value|!value.is_empty())
                        .ok_or_else(||format!("기존 운임 그룹 버전 ID 누락: {id}"))?;
                    let group=json!({"id":id,"name":format!("{label} / {name}"),
                        "current":{
                            "version":version,"at":now,
                            "fees":{"1":null,"2":null,"3":null,"4":null,"5":null,"6":null},
                            "maxBundle":null,"maxConfirmed":false,"perItem":null,
                            "notes":"분류와 운임을 확인해 입력하세요."
                        },"history":[]});
                    shipping["groups"].as_array_mut().ok_or("운임 그룹 목록 누락")?
                        .push(group);
                }
            }
            Ok(json!({"shipping":shipping}))
        }
        "create_amount_tariff" => {
            let next=super::amount_freight::create_amount_tariff(req(payload,"shipping")?,
                required_str(payload,"tariffId")?,required_str(payload,"name")?,req(payload,"rule")?,
                required_str(payload,"versionId")?,required_str(payload,"now")?)?;
            Ok(json!({"shipping":next}))
        }
        "set_amount_tariff_active"|"delete_amount_tariff" => {
            let state=req(payload,"state")?;
            let active=if action=="set_amount_tariff_active"{
                Some(field(payload,"active").as_bool().ok_or("금액별 운임 사용 상태 오류")?)
            }else{None};
            let next=super::amount_freight::change_amount_tariff_state(state,required_str(payload,"tariffId")?,active)?;
            Ok(json!({"shipping":next}))
        }
        "save_amount_tariff" => {
            let shipping=req(payload,"shipping")?;
            let version=required_str(payload,"versionId")?;
            let now=required_str(payload,"now")?;
            let next=if payload.get("tariffId").is_some(){
                super::amount_freight::save_amount_tariff(shipping,required_str(payload,"tariffId")?,req(payload,"rule")?,version,now)?
            }else{
                super::amount_freight::save_legacy_amount_tariff(shipping,field(payload,"rule"),version,now)?
            };
            Ok(json!({"shipping":next}))
        }
        "save_group_rule" => {
            // Port of ShippingManager::saveEditedRule. Preserve the old
            // current rate as immutable history, and leave other groups
            // untouched. The caller supplies version and timestamp.
            let mut shipping=req(payload,"shipping")?.clone();
            let group_id=required_str(payload,"groupId")?;
            let rule=req(payload,"rule")?;
            let over_limit=field(rule,"maxBundle").as_f64().is_some_and(|max| {
                field(rule,"fees").as_object().is_some_and(|fees| fees.iter().any(|(count,fee)| {
                    fee.is_number() && count.parse::<f64>().is_ok_and(|qty|qty>max)
                }))
            });
            if over_limit {
                return Err("최대 묶음 수량을 초과하는 운임 구간을 확인하세요.".into());
            }
            let version=required_str(payload,"versionId")?;
            let at=required_str(payload,"now")?;
            let index=rows(field(&shipping,"groups")).iter()
                .position(|g|str_field(g,"id")==group_id)
                .ok_or("수정할 운임 그룹이 없습니다.")?;
            let previous=field(&shipping["groups"][index],"current").clone();
            shipping["groups"][index]["history"].as_array_mut()
                .ok_or("그룹 운임 변경 이력을 확인하세요.")?.push(previous);
            let mut next=rule.clone();
            set(&mut next,"maxConfirmed",json!(!field(rule,"maxBundle").is_null()))?;
            set(&mut next,"version",json!(version))?;
            set(&mut next,"at",json!(at))?;
            let object=next.as_object_mut().ok_or("운임 규칙 형식 오류")?;
            for field in ["validFrom","validUntil","basis","packable"] {
                object.remove(field);
            }
            set(&mut shipping["groups"][index],"current",next)?;
            Ok(json!({"shipping":shipping}))
        }
        "copy_group_rule" => {
            // ProductFreightPanel: manually copy a confirmed group tariff
            // into selected standalone product tariff slots. Preserve the
            // per-product history, without changing group membership.
            let mut shipping=req(payload,"shipping")?.clone();
            let group_id=required_str(payload,"groupId")?;
            let selected=rows(req(payload,"productIds")?);
            let group=rows(field(&shipping,"groups")).iter()
                .find(|g|str_field(g,"id")==group_id)
                .ok_or("복사할 운임 그룹을 찾지 못했습니다.")?;
            let template=field(group,"current").clone();
            let scope=group.get("dispatchLocationId").cloned();
            let now=required_str(payload,"now")?;
            if !field(&shipping,"productRules").is_object() {
                set(&mut shipping,"productRules",json!({}))?;
            }
            if !field(&shipping,"productHistory").is_object() {
                set(&mut shipping,"productHistory",json!({}))?;
            }
            for id in selected {
                let pid=id.as_str().ok_or("선택한 상품 ID를 확인하세요.")?;
                let old=field(&shipping["productRules"],pid).clone();
                if !old.is_null() {
                    if !field(&shipping["productHistory"],pid).is_array() {
                        set(&mut shipping["productHistory"],pid,json!([]))?;
                    }
                    shipping["productHistory"][pid].as_array_mut()
                        .ok_or("상품 운임 이력 형식 오류")?.push(old);
                }
                let version=required_str(field(payload,"versionIds"),pid)?;
                let mut copy=template.clone();
                if let Some(product)=find_by_id(field(field(payload,"state"),"products"),pid){
                    let origin=str_field(product,"origin");
                    if !dispatch_tariff_matches(&json!({"dispatchLocationId":scope}),origin){
                        return Err("상품과 배송 그룹의 출고지가 다릅니다.".into());
                    }
                    if !origin.is_empty(){set(&mut copy,"dispatchLocationId",json!(origin))?;}
                }else if let Some(scope)=scope.as_ref(){set(&mut copy,"dispatchLocationId",scope.clone())?;}
                set(&mut copy,"version",json!(version))?;
                set(&mut copy,"at",json!(now))?;
                set(&mut shipping["productRules"],pid,copy)?;
            }
            Ok(json!({"shipping":shipping}))
        }
        "assign_products" => {
            // ShippingManager::savePending: batch assignment changes apply to
            // current products only; clearing an assignment issues a fresh
            // standalone unresolved tariff and archives any earlier version.
            let mut state=req(payload,"state")?.clone();
            let assignments=req(payload,"assignments")?.as_object()
                .ok_or("배송 그룹 지정 내역 형식 오류")?;
            let now=required_str(payload,"now")?;
            if !field(&state,"shipping").is_object() {
                return Err("운임 기준을 확인하세요.".into());
            }
            let scope=str_field(payload,"dispatchLocationId");
            if !scope.is_empty()&&!active_dispatch_location(&state,scope){
                return Err("사용 중인 출고지를 선택하세요.".into());
            }
            for (pid,group) in assignments {
                let target=group.as_str().ok_or("배송 그룹 값을 확인하세요.")?;
                if !target.is_empty() {
                    let product=find_by_id(field(&state,"products"),pid).ok_or("등록 상품을 확인하세요.")?;
                    let group=find_by_id(field(field(&state,"shipping"),"groups"),target)
                        .filter(|g|!has_value(field(g,"deletedAt"))).ok_or("현재 배송 그룹을 선택하세요.")?;
                    let origin=if scope.is_empty(){match str_field(product,"origin"){""=>"FACTORY",id=>id}}else{scope};
                    if shipping_group_origin(group)!=origin{
                        return Err("상품과 배송 그룹의 출고지가 다릅니다.".into());
                    }
                    continue;
                }
                // The other locations' product tariffs are not changed.
                if !scope.is_empty(){continue;}
                if !field(&state["shipping"],"productRules").is_object() {
                    set(&mut state["shipping"],"productRules",json!({}))?;
                }
                if !field(&state["shipping"],"productHistory").is_object() {
                    set(&mut state["shipping"],"productHistory",json!({}))?;
                }
                let previous=field(field(&state["shipping"],"productRules"),pid).clone();
                if !previous.is_null() {
                    if !field(&state["shipping"]["productHistory"],pid).is_array() {
                        set(&mut state["shipping"]["productHistory"],pid,json!([]))?;
                    }
                    state["shipping"]["productHistory"][pid].as_array_mut()
                        .ok_or("이전 상품 운임 기록 형식 오류")?.push(previous);
                }
                let version=required_str(field(payload,"versionIds"),pid)?;
                let mut current=json!({
                    "version":version,"at":now,
                    "fees":{"1":null,"2":null,"3":null,"4":null,"5":null,"6":null},
                    "maxBundle":null,"maxConfirmed":false,"perItem":null,
                    "notes":"상품의 최대 묶음 수량과 운임을 확인해 입력하세요."
                });
                if let Some(product)=find_by_id(field(&state,"products"),pid){
                    let origin=str_field(product,"origin");
                    if !origin.is_empty(){set(&mut current,"dispatchLocationId",json!(origin))?;}
                }
                set(&mut state["shipping"]["productRules"],pid,current)?;
            }
            for product in state["products"].as_array_mut()
                .ok_or("상품 목록을 확인하세요.")? {
                let pid=str_field(product,"id");
                let Some(group)=assignments.get(pid).and_then(Value::as_str) else {continue};
                if !scope.is_empty(){
                    set_shipping_group_at(product,scope,group)?;
                }else if group.is_empty() {
                    product.as_object_mut().ok_or("상품 정보 형식 오류")?
                        .remove("shippingGroupId");
                } else {
                    set(product,"shippingGroupId",json!(group))?;
                }
            }
            Ok(json!({"state":state}))
        }
        "save_product_rule" => {
            // Port of ProductFreightPanel::writeRule for a standalone product.
            // Older versions must remain intact even when the new group
            // assignment later replaces which tariff is currently used.
            let mut shipping=req(payload,"shipping")?.clone();
            let product_id=required_str(payload,"productId")?;
            let rule=req(payload,"rule")?;
            let over_limit=field(rule,"maxBundle").as_f64().is_some_and(|max| {
                field(rule,"fees").as_object().is_some_and(|fees| fees.iter().any(|(count,fee)| {
                    fee.is_number() && count.parse::<f64>().is_ok_and(|qty|qty>max)
                }))
            });
            if over_limit {
                return Err("최대 묶음 수량을 초과하는 운임 구간을 삭제하거나 수량을 다시 설정하세요.".into());
            }
            if !field(&shipping,"productRules").is_object() {
                set(&mut shipping,"productRules",json!({}))?;
            }
            if !field(&shipping,"productHistory").is_object() {
                set(&mut shipping,"productHistory",json!({}))?;
            }
            let old=field(field(&shipping,"productRules"),product_id).clone();
            if !old.is_null() {
                if !field(&shipping["productHistory"],product_id).is_array() {
                    set(&mut shipping["productHistory"],product_id,json!([]))?;
                }
                shipping["productHistory"][product_id].as_array_mut()
                    .ok_or("상품 운임 변경 이력을 확인하세요.")?.push(old.clone());
            }
            let mut next=rule.clone();
            set(&mut next,"maxConfirmed",json!(!field(rule,"maxBundle").is_null()))?;
            set(&mut next,"version",json!(required_str(payload,"versionId")?))?;
            set(&mut next,"at",json!(required_str(payload,"now")?))?;
            let object=next.as_object_mut().ok_or("운임 규칙 형식 오류")?;
            for key in ["validFrom","validUntil","basis","packable"] {
                object.remove(key);
            }
            if let Some(product)=find_by_id(field(field(payload,"state"),"products"),product_id){
                let origin=str_field(product,"origin");
                if !origin.is_empty(){set(&mut next,"dispatchLocationId",json!(origin))?;}
            }else if let Some(scope)=old.get("dispatchLocationId"){set(&mut next,"dispatchLocationId",scope.clone())?;}
            set(&mut shipping["productRules"],product_id,next)?;
            Ok(json!({"shipping":shipping}))
        }
        "create_group" => {
            // ShippingManager: staff adds a new, unconfirmed packaging group.
            let mut shipping=req(payload,"shipping")?.clone();
            let id=required_str(payload,"groupId")?;
            let name=required_str(payload,"name")?.trim();
            let version=required_str(payload,"versionId")?;
            let now=required_str(payload,"now")?;
            if name.is_empty() {return Err("새 배송 그룹명을 입력하세요.".into());}
            let scope=match str_field(payload,"dispatchLocationId"){""=>"FACTORY",id=>id};
            if rows(field(&shipping,"groups")).iter().any(|g|
                str_field(g,"name")==name&&shipping_group_origin(g)==scope) {
                return Err("같은 배송 그룹이 있습니다.".into());
            }
            if payload.get("state").is_some()&&!active_dispatch_location(field(payload,"state"),scope){
                return Err("등록된 출고지를 선택하세요.".into());
            }
            let mut group=json!({
                "id":id,"name":name,
                "current":{"version":version,"at":now,"fees":{},"maxBundle":null,
                    "maxConfirmed":false,"perItem":null,"notes":"운임 확인 필요"},
                "history":[]
            });
            set(&mut group,"dispatchLocationId",json!(scope))?;
            shipping["groups"].as_array_mut().ok_or("운임 그룹 목록 오류")?.push(group);
            Ok(json!({"shipping":shipping}))
        }
        "rename_group" => {
            // Match ShippingManager::rename group: does not rotate tariff
            // versions and must not erase existing rate history.
            let mut shipping=req(payload,"shipping")?.clone();
            let group_id=required_str(payload,"groupId")?;
            let name=required_str(payload,"name")?.trim();
            if name.is_empty() {return Err("배송 그룹명을 입력하세요.".into());}
            let index=rows(field(&shipping,"groups")).iter()
                .position(|g|str_field(g,"id")==group_id)
                .ok_or("수정할 운임 그룹이 없습니다.")?;
            let scope=shipping_group_origin(&shipping["groups"][index]);
            if rows(field(&shipping,"groups")).iter().any(|g|str_field(g,"id")!=group_id&&
                str_field(g,"name")==name&&shipping_group_origin(g)==scope&&field(g,"deletedAt").is_null()){
                return Err("이 출고지에 같은 이름의 배송 그룹이 있습니다.".into());
            }
            set(&mut shipping["groups"][index],"name",json!(name))?;
            Ok(json!({"shipping":shipping}))
        }
        "revise_combination" => {
            // ShippingManager history: a manual price revision retires
            // only the selected combination and retains its charge/actual
            // metadata on a new active version. Calculation of the version
            // fingerprint uses the actual current product/group assignments.
            let mut shipping=req(payload,"shipping")?.clone();
            let state=req(payload,"state")?;
            let source_id=required_str(payload,"combinationId")?;
            let new_id=required_str(payload,"newId")?;
            let charge=safe(req(payload,"charge")?)
                .ok_or("올바른 운임을 입력하세요.")?;
            let now=required_str(payload,"now")?;
            let index=rows(field(&shipping,"combinations")).iter()
                .position(|v|str_field(v,"id")==source_id)
                .ok_or("수정할 예외 운임 기록이 없습니다.")?;
            let original=shipping["combinations"][index].clone();
            let key=str_field(&original,"key");
            let basis=dispatch_basis(&shipping,combination_origin(&original));
            if combination_basis(&original)!=basis
                || field(&original,"epoch")!=field(&shipping,"epoch"){
                return Err("적용 중인 운임 기준의 조합만 변경할 수 있습니다.".into());
            }
            let versions=combination_versions(key,&shipping,state);
            let mut next=original.clone();
            let obj=next.as_object_mut().ok_or("예외 운임 기록 형식 오류")?;
            for key in ["verifiedAt","shipmentId","observedCharge"] {
                obj.remove(key);
            }
            set(&mut next,"sampleCount",json!(0))?;
            set(&mut next,"id",json!(new_id))?;
            set(&mut next,"charge",json!(charge))?;
            set(&mut next,"epoch",field(&shipping,"epoch").clone())?;
            set(&mut next,"versions",versions_value(&versions))?;
            set(&mut next,"at",json!(now))?;
            set(&mut next,"active",json!(true))?;
            set(&mut shipping["combinations"][index],"active",json!(false))?;
            shipping["combinations"].as_array_mut()
                .ok_or("예외 운임 이력 형식 오류")?.push(next);
            Ok(json!({"shipping":shipping}))
        }
        "save_combination" => {
            let mut shipping=req(payload,"shipping")?.clone();
            let bundle=req(payload,"bundle")?;
            let charge=safe(req(payload,"charge")?)
                .ok_or("운임은 0 이상의 원 단위 정수로 입력하세요.")?;
            let actual=field(payload,"actual");
            if !actual.is_null() && safe(actual).is_none() {
                return Err("운임은 0 이상의 원 단위 정수로 입력하세요.".into());
            }
            let id=required_str(payload,"combinationId")?;
            let at=required_str(payload,"now")?;
            if find_by_id(field(&shipping,"combinations"),id).is_some() {
                return Err("운임 조합 ID가 중복됩니다.".into());
            }
            let key=str_field(bundle,"key");
            let basis=dispatch_basis(&shipping,combination_origin(bundle));
            if field(bundle,"dispatchBasis").as_i64().unwrap_or(1)!=basis{
                return Err("운임 기준이 변경됐습니다. 다시 불러오세요.".into());
            }
            let epoch=field(&shipping,"epoch").clone();
            for previous in shipping["combinations"].as_array_mut()
                .ok_or("운임 조합 목록 누락")? {
                if str_field(previous,"key")==key && flag(previous,"active") &&
                    combination_basis(previous)==basis && field(previous,"epoch")==&epoch {
                    set(previous,"active",json!(false))?;
                }
            }
            let combination=json!({
                "id":id,"key":key,"epoch":epoch,"dispatchBasis":basis,
                "versions":field(bundle,"versions"),"charge":charge,
                "actual":actual,"at":at,"active":true,
                "description":field(bundle,"description")
            });
            shipping["combinations"].as_array_mut()
                .ok_or("운임 조합 목록 누락")?.push(combination);
            Ok(json!({"shipping":shipping}))
        }
        "delete_group" => {
            let mut state=req(payload,"state")?.clone();
            let id=required_str(payload,"groupId")?;
            let idx=rows(field(field(&state,"shipping"),"groups")).iter().position(|g|
                str_field(g,"id")==id && !has_value(field(g,"deletedAt")))
                .ok_or("현재 그룹이 없습니다.")?;
            let linked=rows(field(&state,"products")).iter().filter(|p|
                super::catalog_membership::registered_product(p) &&
                shipping_group_id_at(p,field(&state,"shipping"),shipping_group_origin(&state["shipping"]["groups"][idx]))==id)
                .map(|p|str_field(p,"name").to_string())
                .collect::<Vec<_>>();
            if !linked.is_empty() && !flag(payload,"detach") {
                return Err(format!("사용 중인 상품: {}",linked.join(", ")));
            }
            for product in state["products"].as_array_mut().ok_or("상품 목록 누락")? {
                if super::catalog_membership::archived_product(product){continue;}
                if let Some(locations)=product.get_mut("shippingGroupIdsByDispatchLocation").and_then(Value::as_object_mut){
                    for group in locations.values_mut().filter(|group|group.as_str()==Some(id)){
                        *group=json!("");
                    }
                }
                if str_field(product,"shippingGroupId")==id {
                    product.as_object_mut().ok_or("상품 정보 오류")?.remove("shippingGroupId");
                }
            }
            set(&mut state["shipping"]["groups"][idx],"deletedAt",
                json!(required_str(payload,"now")?))?;
            for combination in state["shipping"]["combinations"].as_array_mut()
                .ok_or("운임 조합 목록 누락")? {
                if has_value(field(field(combination,"versions"),&format!("group:{id}"))) {
                    set(combination,"active",json!(false))?;
                }
            }
            Ok(json!({"state":state}))
        }
        "change_basis" => {
            let mut shipping=req(payload,"shipping")?.clone();
            let group_id=payload.get("groupId").and_then(Value::as_str);
            let now=required_str(payload,"now")?;
            if let Some(id)=group_id {
                if !rows(field(&shipping,"groups")).iter().any(|g|
                    str_field(g,"id")==id && !has_value(field(g,"deletedAt"))) {
                    return Err("현재 배송 그룹을 선택하세요.".into());
                }
            }
            if group_id.is_none() {
                if field(&shipping,"dispatchBases").as_object().is_some_and(|m|!m.is_empty()){
                    return Err("출고지별로 적용할 운임 기준을 선택하세요.".into());
                }
                let epoch=field(&shipping,"epoch").as_i64().unwrap_or(1);
                let next_epoch=epoch.checked_add(1).ok_or("운임 기준 번호 범위 초과")?;
                set(&mut shipping,"epoch",json!(next_epoch))?;
                // Global basis start is distinct from mutable per-group/rule
                // timestamps. Retain the original start for every known epoch.
                if !field(&shipping,"basisStartedAtByEpoch").is_object(){
                    set(&mut shipping,"basisStartedAtByEpoch",json!({}))?;
                }
                if field(&shipping["basisStartedAtByEpoch"],"1").is_null(){
                    set(&mut shipping["basisStartedAtByEpoch"],"1",json!(INITIAL_BASIS_STARTED_AT))?;
                }
                set(&mut shipping["basisStartedAtByEpoch"],&next_epoch.to_string(),json!(now))?;
                let rules=field(&shipping,"productRules").as_object()
                    .cloned().unwrap_or_default();
                // Archived, superseded and non-operational catalog entries
                // retain their last tariff and its historical versions.
                // Product membership is authoritative in the supplied state.
                let products=if rules.is_empty(){&[][..]}else{
                    req(req(payload,"state")?,"products")?.as_array()
                        .ok_or("상품 목록 오류")?.as_slice()
                };
                let registered=products.iter()
                    .filter(|p|super::catalog_membership::registered_product(p))
                    .map(|p|str_field(p,"id")).collect::<std::collections::HashSet<_>>();
                for (pid,old) in rules {
                    if !registered.contains(pid.as_str()){continue;}
                    if !shipping["productHistory"].is_object() {
                        set(&mut shipping,"productHistory",json!({}))?;
                    }
                    if !shipping["productHistory"][&pid].is_array() {
                        set(&mut shipping["productHistory"],&pid,json!([]))?;
                    }
                    shipping["productHistory"][&pid].as_array_mut()
                        .ok_or("운임 이력 오류")?.push(old.clone());
                    let new_version=field(field(payload,"productVersions"),&pid)
                        .as_str().filter(|v|!v.is_empty())
                        .ok_or_else(||format!("상품 운임 버전 ID 누락: {pid}"))?;
                    let mut next=old;
                    set(&mut next,"version",json!(new_version))?;
                    set(&mut next,"at",json!(now))?;
                    set(&mut next,"fees",json!({}))?;
                    set(&mut next,"perItem",Value::Null)?;
                    set(&mut next,"notes",json!("새 기준의 운임 확인 필요"))?;
                    set(&mut shipping["productRules"],&pid,next)?;
                }
            }
            for group in shipping["groups"].as_array_mut()
                .ok_or("운임 그룹 목록 누락")? {
                let group_key=str_field(group,"id").to_string();
                if has_value(field(group,"deletedAt")) ||
                    group_id.is_some_and(|id|id!=group_key) {continue;}
                let new_version=field(field(payload,"groupVersions"),&group_key)
                    .as_str().filter(|v|!v.is_empty())
                    .ok_or_else(||format!("그룹 운임 버전 ID 누락: {group_key}"))?;
                let old=field(group,"current").clone();
                if !field(group,"history").is_array() {set(group,"history",json!([]))?;}
                group["history"].as_array_mut().ok_or("운임 이력 오류")?.push(old.clone());
                let mut next=old;
                set(&mut next,"version",json!(new_version))?;
                set(&mut next,"at",json!(now))?;
                set(&mut next,"fees",json!({
                    "1":null,"2":null,"3":null,"4":null,"5":null,"6":null
                }))?;
                set(&mut next,"perItem",Value::Null)?;
                set(&mut next,"notes",json!("새 기준의 운임 확인 필요"))?;
                set(group,"current",next)?;
            }
            Ok(json!({"shipping":shipping}))
        }
        // Pure read-side projection used by the live product-freight editor.
        // Group assignment wins over individual rates; deleted groups never apply.
        "product_freight_view" => {
            let state=req(payload,"state")?;
            let shipping=field(state,"shipping");
            let mut views=serde_json::Map::new();
            for product in rows(field(state,"products")){
                let pid=str_field(product,"id");
                if pid.is_empty() || !super::catalog_membership::registered_product(product){continue;}
                let (group,rate)=rule_for(shipping,product);
                let rate=rate.unwrap_or(&Value::Null);
                let editable=if rate.is_null(){Value::Null}else{editable_rule(rate)};
                views.insert(pid.into(),json!({
                    "group":group.cloned().unwrap_or(Value::Null),
                    "rule":rate,"editableRule":editable
                }));
            }
            Ok(json!({"views":views}))
        }
        // Same input and output shape as TypeScript emptyProductRule; caller
        // supplies the version and timestamp explicitly to avoid hidden clocks.
        "default_product_rule" => {
            let version=required_str(payload,"versionId")?;
            let now=required_str(payload,"now")?;
            Ok(json!({"rule":{
                "version":version,"at":now,
                "fees":{"1":null,"2":null,"3":null,"4":null,"5":null,"6":null},
                "maxBundle":null,"maxConfirmed":false,"perItem":null,
                "notes":"상품의 최대 묶음 수량과 운임을 확인해 입력하세요."
            }}))
        }
        "reset_product_freight_rule" => {
            let mut state=req(payload,"state")?.clone();
            let pid=required_str(payload,"productId")?;
            let version=required_str(payload,"versionId")?;
            let now=required_str(payload,"now")?;
            let product=find_by_id(field(&state,"products"),pid)
                .ok_or("등록된 상품을 확인하세요.")?;
            let group_id=active_group(field(&state,"shipping"),product).map(|g|str_field(g,"id")).unwrap_or("").to_owned();
            let group_index=rows(field(field(&state,"shipping"),"groups")).iter()
                .position(|g|!group_id.is_empty()&&str_field(g,"id")==group_id);
            let product_origin=str_field(product,"origin").to_owned();
            let mut default=json!({
                "version":version,"at":now,
                "fees":{"1":null,"2":null,"3":null,"4":null,"5":null,"6":null},
                "maxBundle":null,"maxConfirmed":false,"perItem":null,
                "notes":"상품의 최대 묶음 수량과 운임을 확인해 입력하세요."
            });
            if let Some(index)=group_index{
                let group=&mut state["shipping"]["groups"][index];
                let old=field(group,"current").clone();
                if !field(group,"history").is_array(){set(group,"history",json!([]))?;}
                group["history"].as_array_mut().ok_or("운임 이력 오류")?
                    .push(old);
                set(group,"current",default)?;
            } else {
                let shipping=&mut state["shipping"];
                if !field(shipping,"productHistory").is_object() {
                    set(shipping,"productHistory",json!({}))?;
                }
                if !field(shipping,"productRules").is_object() {
                    set(shipping,"productRules",json!({}))?;
                }
                let old=field(field(shipping,"productRules"),pid).clone();
                if !field(&shipping["productHistory"],pid).is_array(){
                    set(&mut shipping["productHistory"],pid,json!([]))?;
                }
                shipping["productHistory"][pid].as_array_mut()
                    .ok_or("상품 운임 이력 오류")?.push(old);
                if !product_origin.is_empty(){set(&mut default,"dispatchLocationId",json!(product_origin))?;}
                set(&mut shipping["productRules"],pid,default)?;
            }
            Ok(json!({"state":state}))
        }
        "editable_rule" => {
            let mut rule=req(payload,"rule")?.clone();
            if let Some(per_item)=safe(field(&rule,"perItem")) {
                if !field(&rule,"fees").is_object() {set(&mut rule,"fees",json!({}))?;}
                set(&mut rule["fees"],"1",json!(per_item))?;
                set(&mut rule,"perItem",Value::Null)?;
                set(&mut rule,"maxBundle",json!(1))?;
                set(&mut rule,"maxConfirmed",json!(true))?;
            }
            Ok(json!({"rule":rule}))
        }
        "combination_versions" => {
            let state=req(payload,"state")?;
            let key=required_str(payload,"key")?;
            let fallback;
            let shipping=if field(state,"shipping").is_object() {field(state,"shipping")}
                else {fallback=initial_shipping(); &fallback};
            let versions=combination_versions(key,shipping,state);
            Ok(json!({"versions":versions_value(&versions)}))
        }
        "combination_current" => {
            let state=req(payload,"state")?;
            let c=req(payload,"combination")?;
            Ok(json!({"current":current_combination(c,state,field(state,"shipping"))}))
        }
        _=>Err(format!("지원하지 않는 운임 action: {action}"))
    }
}

#[cfg(test)]
mod dispatch_basis_tests{
    use super::*;
    fn mutate(state:&mut Value,action:&str,origin:&str,id:i64,now:&str){
        state["shipping"]=shipping_action(&json!({"action":action,"state":state,"shipping":state["shipping"],
            "dispatchLocationId":origin,"basisId":id,"now":now})).unwrap()["shipping"].clone();
    }
    fn fixture()->(Value,Value,Value){
        let order=|pid:&str,origin:&str|json!({"orderType":"AGENCY","freightCode":"010",
            "recipients":[{"id":"r","items":[{"productId":pid,"variantId":"v","origin":origin,"quantity":1}]}]});
        let factory=order("f","FACTORY");
        let store=order("s","STORE");
        let mut state=json!({"products":[{"id":"f","origin":"FACTORY","shippingGroupId":"gf","variants":[{"id":"v"}]},
            {"id":"s","origin":"STORE","shippingGroupId":"gs","variants":[{"id":"v"}]}],
            "orders":[{"id":"old","confirmedAt":"2026-12-02","shippingFee":7250}],
            "workflow":{"shipments":[{"id":"old-s","confirmedFreightVersion":"booked","charges":{"FACTORY":7250}}]},
            "shipping":{"epoch":1,"groups":[
                {"id":"gf","dispatchLocationId":"FACTORY","current":{"version":"vf","fees":{"1":3100}}},
                {"id":"gs","dispatchLocationId":"STORE","current":{"version":"vs","fees":{"1":4100}}}
            ],"combinations":[]}});
        let known=|order:&Value,state:&Value,id:&str,charge:i64,at:&str|{
            let q=recommend(order,state).unwrap();
            let bundle=&q["bundles"][0];
            json!({"id":id,"key":bundle["key"],"versions":bundle["versions"],"epoch":1,
                "active":true,"charge":charge,"at":at})
        };
        state["shipping"]["combinations"]=json!([
            known(&factory,&state,"cf",3500,"2026-12-05"),known(&store,&state,"cs",4500,"2026-12-05")]);
        (state,factory,store)
    }
    #[test]
    fn dispatch_basis_round_trip_preserves_store_orders_and_all_use_periods(){
        let (mut state,factory,store)=fixture();
        let initial=state.clone();
        let price=|order:&Value,state:&Value|recommend(order,state).unwrap()["total"].clone();
        assert_eq!(price(&factory,&state),3500);
        let store_before=recommend(&store,&state).unwrap();
        assert_eq!(store_before["total"],4500);
        mutate(&mut state,"create_dispatch_basis","FACTORY",0,"2026-12-20T09:00:00+09:00");
        assert_eq!(price(&factory,&state),3500);
        assert_eq!(dispatch_basis_rows(&state["shipping"],"FACTORY")[1]["periods"],json!([]));
        assert!(shipping_action(&json!({"action":"apply_dispatch_basis","basisId":2,
            "dispatchLocationId":"STORE","shipping":state["shipping"],"state":state,"now":"2026-12-21"})).is_err());
        mutate(&mut state,"apply_dispatch_basis","FACTORY",2,"2026-12-22T09:00:00+09:00");
        assert_eq!(price(&factory,&state),3100,"base tariff remains separately editable");
        assert_eq!(recommend(&store,&state).unwrap(),store_before);
        let quote=recommend(&factory,&state).unwrap();
        assert_eq!(quote["bundles"][0]["dispatchBasis"],2);
        state["shipping"]=shipping_action(&json!({"action":"save_combination","state":state,
            "shipping":state["shipping"],"bundle":quote["bundles"][0],"charge":3800,
            "combinationId":"cf2","now":"2026-12-23T09:00:00+09:00"})).unwrap()["shipping"].clone();
        assert_eq!(price(&factory,&state),3800);
        // The current basic rate can be edited independently of the archived learned rate.
        state["shipping"]["groups"][0]["current"]=json!({"version":"vf2","fees":{"1":3200}});
        mutate(&mut state,"apply_dispatch_basis","FACTORY",1,"2026-12-24T09:00:00+09:00");
        assert_eq!(price(&factory,&state),3500);
        assert_eq!(recommend(&store,&state).unwrap(),store_before);
        assert_eq!(state["orders"],initial["orders"]);
        assert_eq!(state["workflow"],initial["workflow"]);
        assert_eq!(state["shipping"]["combinations"][0],initial["shipping"]["combinations"][0]);
        let ledger=dispatch_basis_rows(&state["shipping"],"FACTORY");
        assert_eq!(ledger[0]["createdAt"],INITIAL_BASIS_STARTED_AT);
        assert_eq!(ledger[0]["periods"][0]["until"],"2026-12-22T09:00:00+09:00");
        assert_eq!(ledger[0]["periods"][1],json!({"from":"2026-12-24T09:00:00+09:00","until":null}));
        assert_eq!(ledger[1]["createdAt"],"2026-12-20T09:00:00+09:00");
        assert_eq!(ledger[1]["periods"][0]["until"],"2026-12-24T09:00:00+09:00");
        // A later edit invalidates the currently restored observation normally.
        state["shipping"]["groups"][0]["current"]=json!({"version":"vf3","fees":{"1":3300}});
        assert_eq!(price(&factory,&state),3300);
    }
    #[test]
    fn late_delivery_from_old_dispatch_basis_never_replaces_new_basis_amount(){
        let (mut state,mut factory,_)=fixture();
        let applied=recommend(&factory,&state).unwrap();
        factory["id"]=json!("order");
        factory["confirmedAt"]=json!("2026-12-02");
        factory["pricesLocked"]=json!(true);
        state["orders"]=json!([factory]);
        state["workflow"]=json!({"events":[],"queue":[],"deliveries":[],"shipments":[{
            "id":"shipment","orderId":"order","recipientId":"r","groupId":"group",
            "transferred":true,"step":4,"charges":{"FACTORY":3500},"appliedEpoch":1,
            "appliedBundles":applied["bundles"],"confirmedFreightVersion":applied["version"]}]});
        mutate(&mut state,"create_dispatch_basis","FACTORY",0,"2026-12-20");
        mutate(&mut state,"apply_dispatch_basis","FACTORY",2,"2026-12-22");
        let quoted=recommend(&factory,&state).unwrap();
        state["shipping"]=shipping_action(&json!({"action":"save_combination","shipping":state["shipping"],
            "bundle":quoted["bundles"][0],"charge":3800,"combinationId":"new","now":"2026-12-23"}))
            .unwrap()["shipping"].clone();
        let completed=super::super::workflow::apply(&json!({
            "state":state,"action":"complete_delivery","shipmentId":"shipment",
            "actual":{"FACTORY":4200},"eventId":"late","now":"2026-12-24T09:00:00+09:00",
            "combinationIds":["late-combo"],"deliveryIds":["late-delivery"]
        })).unwrap()["state"].clone();
        assert_eq!(find_by_id(&completed["shipping"]["combinations"],"new").unwrap()["active"],true);
        let late=find_by_id(&completed["shipping"]["combinations"],"late-combo").unwrap();
        assert_eq!(late["dispatchBasis"],1);
        assert_eq!(late["active"],false);
        assert_eq!(recommend(&factory,&completed).unwrap()["total"],3800);
        assert_eq!(completed["workflow"]["deliveries"][0]["actual"],4200);
    }
}

#[cfg(test)]
mod p1_product_freight_tests {
    use super::*;
    #[test]
    fn archived_product_combination_is_not_current_on_any_read_path(){
        let mut state=json!({"products":[{"id":"p","shippingGroupId":"g"},{"id":"q","shippingGroupId":"g"}],
            "shipping":{"epoch":1,"groups":[{"id":"g","current":{"version":"v","fees":{"1":3000}}}],
            "combinations":[{"id":"c","key":"FACTORY|p@v1:1|q@v2:1","active":true,"epoch":1,
                "versions":{"group:g":"v","assignment:p":"g","assignment:q":"g"},"charge":5000}]}});
        let verify=|state:&Value,expected:bool|{
            let shipping=&state["shipping"];
            let c=&shipping["combinations"][0];
            assert_eq!(current_combination(c,state,shipping),expected);
            assert_eq!(shipping_manager_view(&json!({"state":state,"shipping":shipping})).unwrap()["currentCombinations"]["c"],expected);
            assert_eq!(super::super::shipping_read::project(&json!({"state":state})).unwrap()["combinations"][0]["current"],expected);
        };
        verify(&state,true);
        let original=state["shipping"].clone();
        state["products"][1]["deletedAt"]=json!("2026-11-30");
        verify(&state,false);
        assert_eq!(state["shipping"],original);
        let mut legacy=state["shipping"]["combinations"][0].clone();
        legacy["versions"]=json!({"group:g":"v"});
        assert!(!current_combination(&legacy,&state,&state["shipping"]));
    }
    #[test]
    fn deleting_group_preserves_retired_product_links_and_tariff_history(){
        let state=json!({"products":[
            {"id":"live","shippingGroupId":"g"},
            {"id":"old","shippingGroupId":"g","deletedAt":"2026-11-29"},
            {"id":"replaced","shippingGroupId":"g","supersededBy":"live"},
            {"id":"demo","shippingGroupId":"g","catalog":"DEMO"}],
            "shipping":{"groups":[{"id":"g","current":{"version":"v1"},"history":[{"version":"v0"}]}],
                "combinations":[{"id":"c","active":true,"versions":{"group:g":"v1"},"charge":3000}]}});
        let apply=|state:&Value,detach:bool|shipping_action(&json!({
            "action":"delete_group","state":state,"groupId":"g","detach":detach,"now":"2026-11-30"
        }));
        assert!(apply(&state,false).is_err());
        let next=apply(&state,true).unwrap()["state"].clone();
        assert!(next["products"][0]["shippingGroupId"].is_null());
        assert_eq!(next["products"][1],state["products"][1]);
        assert_eq!(next["products"][2],state["products"][2]);
        assert!(next["products"][3]["shippingGroupId"].is_null());
        assert_eq!(next["shipping"]["groups"][0]["history"],state["shipping"]["groups"][0]["history"]);
        assert_eq!(next["shipping"]["groups"][0]["current"],state["shipping"]["groups"][0]["current"]);
        assert_eq!(next["shipping"]["combinations"][0]["charge"],3000);
        assert_eq!(next["shipping"]["combinations"][0]["active"],false);
        let mut only_retired=state.clone();
        only_retired["products"].as_array_mut().unwrap().remove(0);
        assert!(apply(&only_retired,false).is_ok());
    }
    #[test]
    fn reception_manual_freight_replaces_tariff_without_double_adding_remote(){
        let state=json!({"products":[]});
        let order=json!({"recipients":[{"id":"r","name":"검증","address":"제주특별자치도 제주시 연동 1",
            "dispatchOrigin":"FACTORY","freightCode":"010",
            "shippingCharges":{"FACTORY":3000},
            "remoteDelivery":{"address":"제주특별자치도 제주시 연동 1",
                "checked":true,"manual":true},
            "items":[{"id":"i","productId":"p","variantId":"v","quantity":2,
                "origin":"FACTORY"}]}]});
        let quote=reception_recommend(&order,&state).unwrap();
        assert_eq!(quote["bundles"][0]["appliedCharge"],6000);
        assert_eq!(quote["bundles"][0]["billableCharge"],6000);
        assert_eq!(quote["total"],6000);
        let mut cod=order.clone();
        cod["recipients"][0]["freightCode"]=json!("020");
        let cod_quote=reception_recommend(&cod,&state).unwrap();
        assert_eq!(cod_quote["bundles"][0]["appliedCharge"],6000);
        assert_eq!(cod_quote["bundles"][0]["billableCharge"],0);
        assert_eq!(cod_quote["total"],0);
    }
    #[test]
    fn legacy_packable_false_cannot_block_a_current_confirmed_two_item_rate(){
        // Nov 10 shipping contract: maxBundle + registered fee is sufficient.
        let state=json!({
            "products":[{"id":"p","origin":"FACTORY","shippingGroupId":"g"}],
            "shipping":{"epoch":1,
                "groups":[{"id":"g","name":"보면대",
                    "current":{"version":"v2","packable":false,"maxBundle":3,
                        "maxConfirmed":true,"perItem":null,"fees":{"2":4000}}}],
                "combinations":[]}
        });
        let order=json!({"recipients":[{"id":"r","name":"작업자 확인",
            "dispatchOrigin":"FACTORY",
            "items":[{"id":"i","name":"709","productId":"p","variantId":"v",
                "origin":"FACTORY","quantity":2}]}]});
        let quote=recommend(&order,&state).unwrap();
        assert_eq!(quote["total"],json!(4000));
        assert_eq!(quote["bundles"][0]["recommendation"],json!(4000));
        assert_eq!(quote["bundles"][0]["source"],json!("GROUP"));
        let mut retired=state.clone();
        for (key,value) in [("deletedAt",json!("2026-11-30")),
            ("supersededBy",json!("replacement")),("catalog",json!("DEMO"))] {
            retired["products"][0]=state["products"][0].clone();
            retired["products"][0][key]=value;
            let quote=recommend(&order,&retired).unwrap();
            assert!(quote["total"].is_null());
            assert_eq!(quote["bundles"][0]["source"],"MANUAL");
            assert_eq!(retired["shipping"],state["shipping"]);
        }
    }

    #[test]
    fn confirmed_bundle_limit_splits_full_parcels_and_remainder(){
        let mut state=json!({
            "products":[{"id":"p","origin":"FACTORY","shippingGroupId":"g"},
                {"id":"p2","origin":"FACTORY","shippingGroupId":"g"}],
            "shipping":{"epoch":1,"groups":[{"id":"g","name":"보면대",
                "current":{"version":"v1","maxBundle":5,"maxConfirmed":true,
                    "fees":{"1":3000,"2":4000,"3":5000,"4":6000,"5":7000}}}],
                "combinations":[]}
        });
        let mut order=json!({"recipients":[{"id":"r","name":"가상 수취인",
            "dispatchOrigin":"FACTORY","address":"서울시 중구",
            "items":[{"id":"i","productId":"p","variantId":"v","origin":"FACTORY",
                "quantity":5}]}]});
        for (q,expected) in [(1,3000),(5,7000),(6,10000),(7,11000),
            (9,13000),(10,14000),(11,17000),(15,21000)]{
            order["recipients"][0]["items"][0]["quantity"]=json!(q);
            let quote=recommend(&order,&state).unwrap();
            assert_eq!(quote["total"],json!(expected),"quantity {q}");
            assert_eq!(quote["bundles"][0]["source"],"GROUP");
            assert_eq!(quote["bundles"].as_array().unwrap().len(),1);
        }
        // Same recipient, origin and shipping group can combine distinct models.
        order["recipients"][0]["items"][0]["quantity"]=json!(3);
        order["recipients"][0]["items"].as_array_mut().unwrap().push(json!({
            "id":"i2","productId":"p2","variantId":"v2","origin":"FACTORY","quantity":3
        }));
        assert_eq!(recommend(&order,&state).unwrap()["total"],10000);
        order["recipients"][0]["items"].as_array_mut().unwrap().pop();
        order["recipients"][0]["items"][0]["quantity"]=json!(6);
        state["shipping"]["groups"][0]["current"]["fees"]["1"]=Value::Null;
        let missing=recommend(&order,&state).unwrap();
        assert!(missing["total"].is_null());
        assert_eq!(missing["bundles"][0]["source"],"MANUAL");
        assert!(missing["bundles"][0]["reason"].as_str().unwrap().contains("1개 운임"));
        // A zero remainder never requires a one-item rate.
        order["recipients"][0]["items"][0]["quantity"]=json!(10);
        assert_eq!(recommend(&order,&state).unwrap()["total"],14000);
        state["shipping"]["groups"][0]["current"]["fees"]["5"]=Value::Null;
        assert!(recommend(&order,&state).unwrap()["total"].is_null());
        state["shipping"]["groups"][0]["current"]["fees"]["5"]=json!(super::super::MAX_SAFE);
        assert!(recommend(&order,&state).unwrap()["total"].is_null());
        state["shipping"]["groups"][0]["current"]["fees"]["5"]=json!(7000);
        state["shipping"]["groups"][0]["current"]["maxConfirmed"]=json!(false);
        assert!(recommend(&order,&state).unwrap()["total"].is_null());
        // The same rule also applies to independent products.
        state["products"][0]["shippingGroupId"]=Value::Null;
        state["shipping"]["productRules"]["p"]=json!({"version":"p1",
            "maxBundle":5,"maxConfirmed":true,"fees":{"5":7000,"1":3000}});
        order["recipients"][0]["items"][0]["quantity"]=json!(6);
        assert_eq!(recommend(&order,&state).unwrap()["total"],10000);
    }

    #[test]
    fn island_check_doubles_applied_recommendation_but_never_the_base() {
        let state=json!({
            "products":[{"id":"p","origin":"FACTORY","shippingGroupId":"g"}],
            "shipping":{"epoch":1,"groups":[{"id":"g","name":"테스트 운임",
                "current":{"version":"v2","maxBundle":3,"maxConfirmed":true,
                    "perItem":null,"fees":{"2":4000}}}],"combinations":[]}
        });
        let mut order=json!({"recipients":[{"id":"r",
            "name":"가상 수취인",
            "address":"제주특별자치도 서귀포시 대정읍 테스트로 3",
            "dispatchOrigin":"FACTORY",
            "items":[{"id":"i","name":"제품","productId":"p","variantId":"v",
                "origin":"FACTORY","quantity":2}]}]});
        let remote=recommend(&order,&state).unwrap();
        assert_eq!(remote["total"],8000);
        assert_eq!(remote["bundles"][0]["recommendation"],8000);
        assert_eq!(remote["bundles"][0]["baseRecommendation"],4000);
        // Repeating the calculation NEVER multiplies the prior result.
        assert_eq!(recommend(&order,&state).unwrap()["total"],8000);
        order["recipients"][0]["remoteDelivery"]=json!({
            "address":"제주특별자치도 서귀포시 대정읍 테스트로 3",
            "checked":false,"manual":true
        });
        let ordinary=recommend(&order,&state).unwrap();
        assert_eq!(ordinary["total"],4000);
        assert!(ordinary["bundles"][0].get("baseRecommendation").is_none());
        order["recipients"][0]["remoteDelivery"]["checked"]=json!(true);
        let restored=recommend(&order,&state).unwrap();
        assert_eq!(restored["total"],8000);
        assert_eq!(restored["bundles"][0]["baseRecommendation"],4000);
    }

    #[test]
    fn group_reset_keeps_historical_rate_and_unrelated_orders() {
        let state=json!({
            "products":[{"id":"p1","shippingGroupId":"g1"},{"id":"p2"}],
            "orders":[{"id":"old-paid","shippingFee":3800,"paid":true}],
            "shipping":{"epoch":2,"groups":[{"id":"g1","name":"가상 그룹",
                "current":{"version":"original","fees":{"1":3800},
                    "maxBundle":1,"maxConfirmed":true,"perItem":null,"notes":""},
                "history":[]}],"productRules":{},"productHistory":{},
                "combinations":[]}
        });
        let original=state["orders"].clone();
        let r=shipping_action(&json!({"action":"reset_product_freight_rule",
            "state":state,"productId":"p1",
            "versionId":"new","now":"2026-11-15T00:00:00Z"})).unwrap();
        assert_eq!(r["state"]["orders"],original);
        assert_eq!(r["state"]["shipping"]["groups"][0]["history"][0]["version"],"original");
        assert_eq!(r["state"]["shipping"]["groups"][0]["current"]["version"],"new");
        assert_eq!(r["state"]["shipping"]["groups"][0]["current"]["fees"]["1"],Value::Null);
    }
    #[test]
    fn individual_rate_reset_keeps_previous_rule(){
        let state=json!({
            "products":[{"id":"p1"}],
            "shipping":{"groups":[],"productHistory":{},
                "productRules":{"p1":{"version":"old","fees":{"1":6000},
                    "maxBundle":1,"maxConfirmed":true,"perItem":null,"notes":""}}}
        });
        let r=shipping_action(&json!({"action":"reset_product_freight_rule",
            "state":state,"productId":"p1",
            "versionId":"new","now":"2026-11-15T00:00:00Z"})).unwrap();
        assert_eq!(r["state"]["shipping"]["productHistory"]["p1"][0]["version"],"old");
        assert_eq!(r["state"]["shipping"]["productRules"]["p1"]["version"],"new");
    }
}


#[cfg(test)]
#[test]
fn global_basis_records_immutable_start_and_group_change_keeps_it(){
    let shipping=json!({"epoch":1,"groups":[{"id":"g","current":{"version":"old","fees":{}}}],
        "productRules":{},"combinations":[]});
    let changed=shipping_action(&json!({"action":"change_basis","shipping":shipping,
        "now":"2026-12-27T15:00:00Z","groupVersions":{"g":"new"},"productVersions":{}})).unwrap();
    let first=&changed["shipping"];
    assert_eq!(first["epoch"],2);
    assert_eq!(first["basisStartedAtByEpoch"]["2"],"2026-12-27T15:00:00Z");
    assert_eq!(first["basisStartedAtByEpoch"]["1"],INITIAL_BASIS_STARTED_AT);
    let grouped=shipping_action(&json!({"action":"change_basis","shipping":first,
        "groupId":"g","now":"2027-01-01T00:00:00Z","groupVersions":{"g":"group-new"}})).unwrap();
    assert_eq!(grouped["shipping"]["epoch"],2);
    assert_eq!(grouped["shipping"]["basisStartedAtByEpoch"],first["basisStartedAtByEpoch"]);
    let next=shipping_action(&json!({"action":"change_basis","shipping":grouped["shipping"],
        "now":"2027-12-31T15:00:00Z","groupVersions":{"g":"next"},"productVersions":{}})).unwrap();
    assert_eq!(next["shipping"]["epoch"],3);
    assert_eq!(next["shipping"]["basisStartedAtByEpoch"]["2"],"2026-12-27T15:00:00Z");
    assert_eq!(next["shipping"]["basisStartedAtByEpoch"]["3"],"2027-12-31T15:00:00Z");
}

#[cfg(test)]
#[test]
fn new_basis_preserves_nonregistered_product_and_deleted_group_tariffs(){
    let rate=|version:&str|json!({"version":version,"at":"2026-01-01",
        "fees":{"1":3000},"perItem":null,"maxBundle":1,"maxConfirmed":true});
    let state=json!({"products":[
        {"id":"live"},{"id":"archived","deletedAt":"2026-11-30"},
        {"id":"replaced","supersededBy":"live"},{"id":"demo","catalog":"DEMO"}],
        "shipping":{"epoch":1,"groups":[
            {"id":"g","current":rate("g-old"),"history":[]},
            {"id":"retired","deletedAt":"2026-11-30","current":rate("retired-old"),"history":[rate("retired-earlier")]}],
            "productRules":{"live":rate("live-old"),"archived":rate("archived-old"),
                "replaced":rate("replaced-old"),"demo":rate("demo-old"),"missing":rate("missing-old")},
            "productHistory":{"archived":[rate("archived-earlier")]},"combinations":[]}});
    let old=&state["shipping"];
    let result=shipping_action(&json!({"action":"change_basis","state":state,"shipping":old,
        "now":"2026-12-01","groupVersions":{"g":"g-new"},"productVersions":{"live":"live-new"}})).unwrap();
    let next=&result["shipping"];
    assert_eq!(next["epoch"],2);
    assert_eq!(next["productRules"]["live"]["version"],"live-new");
    assert_eq!(next["productHistory"]["live"][0],old["productRules"]["live"]);
    assert_eq!(next["groups"][0]["current"]["version"],"g-new");
    assert_eq!(next["groups"][0]["history"][0],old["groups"][0]["current"]);
    for id in ["archived","replaced","demo","missing"]{
        assert_eq!(next["productRules"][id],old["productRules"][id]);
        assert_eq!(next["productHistory"][id],old["productHistory"][id]);
    }
    assert_eq!(next["groups"][1],old["groups"][1]);
    assert!(shipping_action(&json!({"action":"change_basis","state":state,"shipping":old,
        "groupId":"retired","now":"2026-12-01","groupVersions":{"retired":"not-allowed"}})).is_err());
}

#[cfg(test)]
mod frozen_channel_freight_tests{
    use super::*;
    #[test]
    fn current_channel_missing_ledger_does_not_inherit_instrument_tariff(){
        let state=json!({"products":[{"id":"p","origin":"FACTORY","shippingGroupId":"music","variants":[{"id":"v"}]}]});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"c","confirmedAt":"2026-12-14","pricesLocked":true,
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
                "transactionType":"B2B","fulfillmentMethod":"PARCEL","freight":"DELIVERY_GROUP"}},
            "recipients":[{"id":"r","items":[{"productId":"p","variantId":"v","origin":"FACTORY","quantity":1}]}]});
        assert!(recommend(&order,&state).unwrap()["total"].is_null());
        order.as_object_mut().unwrap().remove("confirmationSnapshot");
        order.as_object_mut().unwrap().remove("salesChannelId");
        assert_eq!(recommend(&order,&state).unwrap()["total"],3000);
    }
    #[test]
    fn free_parcel_preserves_origin_rates_and_uses_frozen_terms(){
        let mut state=json!({"products":[
            {"id":"p","origin":"FACTORY","shippingGroupId":"g-f","variants":[{"id":"v"}]},
            {"id":"q","origin":"STORE","variants":[{"id":"v"}]}],
            "shipping":{"epoch":1,"groups":[{"id":"g-f","dispatchLocationId":"FACTORY",
                "current":{"version":"v-f","fees":{"1":4000}}}],
                "productRules":{"q":{"dispatchLocationId":"STORE","version":"v-s","fees":{"1":5500}}}},
            "settings":{"salesChannels":[{"id":"c","policy":{"version":2,"freight":"DELIVERY_GROUP"}}]}});
        let policy=json!({"kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":50_000});
        let mut order=json!({"orderType":"AGENCY","salesChannelId":"c","confirmedAt":"2026-12-14","pricesLocked":true,
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
                "transactionType":"B2B","fulfillmentMethods":["PARCEL","QUICK"],"freight":policy}},
            "recipients":[{"id":"r","items":[
                {"id":"i","productId":"p","variantId":"v","origin":"FACTORY","quantity":1,"unitPrice":30_000},
                {"id":"j","productId":"q","variantId":"v","origin":"STORE","quantity":1,"unitPrice":19_999}
            ]} ]});
        let ship=json!({"charges":{"FACTORY":4000,"STORE":5500}});
        let client=json!({"shippingFeeExcluded":false});
        for (unit,expected) in [(19_999,9500),(20_000,0),(20_001,0)]{
            order["recipients"][0]["items"][1]["unitPrice"]=json!(unit);
            let quote=reception_recommend_for_client(&order,&state,&client).unwrap();
            let bundles=rows(&quote["bundles"]);
            for (origin,amount) in [("FACTORY",4000),("STORE",5500)]{
                let bundle=bundles.iter().find(|b|b["origin"]==origin).unwrap();
                assert_eq!(bundle["appliedCharge"],amount);
                assert_eq!(bundle["billableCharge"],if expected==0{0}else{amount});
            }
            assert_eq!(quote["total"],expected);
            assert_eq!(super::super::workflow::billable_fee_total(&state,&ship,&order["recipients"][0],&order,&client),
                Some(expected));
        }
        order["freightCode"]=json!("020");
        let collect=reception_recommend_for_client(&order,&state,&client).unwrap();
        assert!(rows(&collect["bundles"]).iter().all(|b|b["billingReason"]=="COLLECT"));
        order["freightCode"]=json!("010");
        order["id"]=json!("order");
        order["clientSnapshot"]=client.clone();
        state["orders"]=json!([order]);
        state["shipping"]["combinations"]=json!([]);
        state["workflow"]=json!({"events":[],"queue":[],"deliveries":[],"shipments":[{
            "id":"shipment","orderId":"order","recipientId":"r","groupId":"group",
            "transferred":true,"step":4,"charges":ship["charges"]}]});
        let completed=super::super::workflow::apply(&json!({
            "state":state,"action":"complete_delivery","shipmentId":"shipment",
            "actual":{"FACTORY":4200,"STORE":5800},"eventId":"free-delivery","now":"2026-12-19T09:00:00+09:00",
            "combinationIds":["cs","cf"],"deliveryIds":["ds","df"]
        })).unwrap();
        for (origin,actual) in [("FACTORY",4200),("STORE",5800)]{
            let record=rows(&completed["state"]["workflow"]["deliveries"]).iter()
                .find(|r|r["origin"]==origin).unwrap();
            assert_eq!(record["charge"],0);
            assert_eq!(record["actual"],actual);
            let combination=rows(&completed["state"]["shipping"]["combinations"]).iter()
                .find(|r|r["key"].as_str().unwrap().starts_with(origin)).unwrap();
            assert_eq!(combination["charge"],actual);
            assert_eq!(combination["observedCharge"],0);
        }
        order["recipients"][0]["quickDelivery"]=json!(true);
        order["recipients"][0]["shippingCharges"]=json!({"FACTORY":14000,"STORE":11000});
        assert_eq!(reception_recommend_for_client(&order,&state,&client).unwrap()["total"],25_000);
        order["recipients"][0]["quickDelivery"]=json!(false);
        order["recipients"][0].as_object_mut().unwrap().remove("shippingCharges");
        order["recipients"][0]["items"][0]["unitPrice"]=Value::Null;
        assert_eq!(reception_recommend_for_client(&order,&state,&client).unwrap()["total"],9_500);
        order["recipients"][0]["items"][0]["unitPrice"]=json!(30_000);
        state["shipping"]["groups"][0]["current"]["fees"]["1"]=Value::Null;
        let free_unknown=reception_recommend_for_client(&order,&state,&client).unwrap();
        assert_eq!(free_unknown["total"],0);
        assert!(rows(&free_unknown["bundles"]).iter().find(|b|b["origin"]=="FACTORY").unwrap()["appliedCharge"].is_null());
    }
    fn two_consumer_shipments(freight:Value)->(Value,Value){
        let state=json!({"products":[
            {"id":"p","origin":"FACTORY","variants":[{"id":"v"}]},
            {"id":"q","origin":"STORE","variants":[{"id":"v"}]}],
            "shipping":{"epoch":1,"productRules":{
                "p":{"dispatchLocationId":"FACTORY","version":"v-f","fees":{"1":4000}},
                "q":{"dispatchLocationId":"STORE","version":"v-s","fees":{"1":5500}}},
                "amountTariffs":[{"id":"t","active":true,"current":{"version":"t1","freeThreshold":80000,"baseFee":3000}}]}});
        let order=json!({"orderType":"RETAIL","salesChannelId":"c","confirmedAt":"2026-12-21","pricesLocked":true,
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
                "transactionType":"B2C","fulfillmentMethods":["PARCEL","QUICK"],"freight":freight,"parcelFreightScope":"ORDER"}},
            "recipients":[
                {"id":"r","items":[{"productId":"p","variantId":"v","origin":"FACTORY","unitPrice":50000,"quantity":1}]},
                {"id":"s","items":[{"productId":"q","variantId":"v","origin":"STORE","unitPrice":40000,"quantity":1}]}
            ]});
        (state,order)
    }

    #[test]
    fn consumer_free_parcel_checks_whole_order_and_keeps_each_cost(){
        let (state,mut order)=two_consumer_shipments(json!({"kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":80000}));
        let bill=|order:&Value|reception_recommend(order,&state).unwrap();
        for (unit,expected) in [(29999,9500),(30000,0),(40000,0)]{
            order["recipients"][1]["items"][0]["unitPrice"]=json!(unit);
            let quote=bill(&order);
            assert_eq!(quote["total"],expected);
            assert_eq!(quote["bundles"][0]["appliedCharge"],4000);
            assert_eq!(quote["bundles"][1]["appliedCharge"],5500);
        }
        let ship=json!({"charges":{"FACTORY":4000}});
        let confirm=|order:&Value|super::super::workflow::billable_fee_total(&state,&ship,&order["recipients"][0],order,&Value::Null);
        assert_eq!(confirm(&order),Some(0));
        order["recipients"][1]["quickDelivery"]=json!(true);
        order["recipients"][1]["shippingCharges"]=json!({"STORE":10000});
        assert_eq!(bill(&order)["total"],10000);
        order["recipients"][1]["quickDelivery"]=json!(false);
        order["recipients"][1]["freightCode"]=json!("020");
        assert_eq!(bill(&order)["bundles"][1]["billingReason"],"COLLECT");
        order["recipients"][1]["freightCode"]=json!("010");
        order["recipients"][1].as_object_mut().unwrap().remove("shippingCharges");
        let terms=&mut order["confirmationSnapshot"]["salesChannelTerms"];
        terms["transactionType"]=json!("B2B");
        assert_eq!(bill(&order)["total"],9500);
        order["confirmationSnapshot"]["salesChannelTerms"]["transactionType"]=json!("B2C");
        order["confirmationSnapshot"]["salesChannelTerms"].as_object_mut().unwrap().remove("parcelFreightScope");
        assert_eq!(bill(&order)["total"],9500);
        assert_eq!(confirm(&order),Some(4000));
    }

    #[test]
    fn consumer_registered_tariff_is_once_per_order_even_when_requoting_one_shipment(){
        let (state,mut order)=two_consumer_shipments(json!({"kind":"REGISTERED_TARIFF","tariffId":"t"}));
        assert_eq!(recommend(&order,&state).unwrap()["total"],0);
        order["recipients"][1]["items"][0]["unitPrice"]=json!(29999);
        let full=recommend(&order,&state).unwrap();
        assert_eq!(full["total"],3000);
        for (row,expected) in [(0,3000),(1,0)]{
            let isolated=recommend_for_recipient(&order,&state,&order["recipients"][row]).unwrap();
            assert_eq!(isolated["total"],expected);
            assert_eq!(isolated["bundles"][0],full["bundles"][row]);
        }
        order["recipients"][0]["freightCode"]=json!("020");
        assert_eq!(recommend_for_recipient(&order,&state,&order["recipients"][1]).unwrap()["total"],3000);
        order["recipients"][0]["freightCode"]=json!("010");
        order["confirmationSnapshot"]["salesChannelTerms"].as_object_mut().unwrap().remove("parcelFreightScope");
        assert_eq!(recommend(&order,&state).unwrap()["total"],6000);
    }

    #[test]
    fn first_freight_uses_current_version_of_frozen_tariff_not_changed_channel(){
        let mut state=json!({"settings":{"salesChannels":[{"id":"c","active":false,
            "policy":{"version":2,"freight":{"kind":"REGISTERED_TARIFF","tariffId":"other"}}}]},
            "products":[{"id":"p","origin":"STORE","variants":[{"id":"v"}]}],
            "shipping":{"epoch":1,"groups":[],"amountTariffs":[
                {"id":"t","current":{"version":"v1","freeThreshold":80000,"baseFee":3000}},
                {"id":"other","current":{"version":"other","freeThreshold":80000,"baseFee":9999}}]}});
        let order=json!({"orderType":"RETAIL","directShipmentVersion":1,"salesChannelId":"c",
            "confirmedAt":"2026-12-14","pricesLocked":true,
            "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
                "transactionType":"B2C","fulfillmentMethod":"PARCEL","freight":{"kind":"REGISTERED_TARIFF","tariffId":"t"}}},
            "recipients":[{"id":"r","items":[{"productId":"p","variantId":"v","origin":"STORE","unitPrice":40000,"quantity":1}]}]});
        let first=recommend(&order,&state).unwrap();
        assert_eq!(first["total"],3000);
        state["shipping"]["amountTariffs"][0]["current"]=json!({"version":"v2","freeThreshold":80000,"baseFee":4200});
        let second=recommend(&order,&state).unwrap();
        assert_eq!(second["total"],4200);
        assert!(second["version"].as_str().unwrap().contains("v2"));
        assert!(!second["version"].as_str().unwrap().contains("other"));
        assert_eq!(first["total"],3000);
    }
}

#[cfg(test)]
#[test]
fn current_fulfillment_checks_exact_location_capability(){
    let state=json!({"settings":{"dispatchLocations":[
        {"id":"custom","mode":"DIRECT","active":true,"fulfillmentMethods":["QUICK","PICKUP"]},
        {"id":"STORE","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]},
        {"id":"FACTORY","mode":"REQUEST","active":true}] }});
    assert!(fulfillment_location_supported(&state,"custom","QUICK"));
    assert!(fulfillment_location_supported(&state,"custom","PICKUP"));
    assert!(!fulfillment_location_supported(&state,"custom","PARCEL"));
    assert!(!fulfillment_location_supported(&state,"STORE","QUICK"));
    assert!(!fulfillment_location_supported(&state,"FACTORY","PARCEL"));
    assert!(!fulfillment_location_supported(&state,"missing","PICKUP"));
}

#[cfg(test)]
#[test]
fn pickup_quote_defaults_to_no_customer_freight_and_preserves_manual_charge(){
    let state=json!({"products":[{"id":"p","origin":"STORE","variants":[{"id":"v"}]}]});
    let mut order=json!({"salesChannelId":"c","confirmedAt":"2026-12-14",
        "confirmationSnapshot":{"data":{"salesChannelId":"c"},"salesChannelTerms":{
            "transactionType":"B2B","fulfillmentMethod":"PICKUP","freight":null}},
        "recipients":[{"id":"r","address":"제주특별자치도 제주시 연동 1","freightCode":"010",
            "items":[{"productId":"p","variantId":"v","origin":"STORE","quantity":1}]}]});
    let first=reception_recommend(&order,&state).unwrap();
    assert_eq!(first["total"],0);
    assert_eq!(base_recommendation(&first,"STORE"),0);
    order["recipients"][0]["shippingCharges"]=json!({"STORE":3000});
    assert_eq!(reception_recommend(&order,&state).unwrap()["total"],3000);
    order["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"]=json!("DIRECT_HANDOVER");
    assert_eq!(reception_recommend(&order,&state).unwrap()["total"],3000);
    order["recipients"][0].as_object_mut().unwrap().remove("shippingCharges");
    assert_eq!(reception_recommend(&order,&state).unwrap()["total"],0);
    order["confirmationSnapshot"]["salesChannelTerms"]["fulfillmentMethod"]=json!("CARGO");
    assert!(reception_recommend(&order,&state).unwrap()["total"].is_null());
}
