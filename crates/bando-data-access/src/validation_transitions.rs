//! Read-only transition checks for the ten previously unbound requirements.
//! No mutations, clocks, SQL, or command replay. Existing command-specific
//! guards remain authoritative and must not be removed by this stage.
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet};
use crate::product_commands::catalog_clients as catalog;
type CheckResult=Result<(),String>;
fn text<'a>(v:&'a Value,k:&str)->&'a str{v[k].as_str().unwrap_or("")}
fn list(v:&Value)->&[Value]{v.as_array().map(Vec::as_slice).unwrap_or(&[])}
fn find<'a>(v:&'a Value,id:&str)->Option<&'a Value>{list(v).iter().find(|r|text(r,"id")==id)}
use crate::archived_product as archived;
fn changed_ids<'a>(before:&'a Value,next:&'a Value)->CheckResult{
    if before==next{return Ok(());}
    if !next.is_array(){return Err("업무 목록 형식 오류".into());}
    let mut ids=BTreeSet::new();
    for row in list(next){
        let id=text(row,"id");
        if id.trim().is_empty()||!ids.insert(id){return Err("업무 ID 누락 또는 중복".into());}
    }
    Ok(())
}
fn append_only<'a>(old:&Value,new:&'a Value)->Result<&'a [Value],String>{
    if old==new{return Ok(&[]);}
    let old=if old.is_null(){&[][..]}else{old.as_array().ok_or("기존 이력 형식 오류")?.as_slice()};
    let new=new.as_array().ok_or("변경 이력 형식 오류")?;
    if !new.starts_with(old){return Err("기존 이력을 수정하거나 삭제할 수 없습니다.".into());}
    Ok(&new[old.len()..])
}
fn changed_product_rows<'a>(before:&Value,next:&'a Value)->impl Iterator<Item=&'a Value>{
    let changed:BTreeSet<String>=list(&next["products"]).iter()
        .filter(|p|find(&before["products"],text(p,"id"))!=Some(*p))
        .map(|p|text(p,"id").to_owned()).collect();
    list(&next["products"]).iter().filter(move|p|changed.contains(text(p,"id")))
}
pub(super) fn product(before:&Value,next:&Value)->CheckResult{
    changed_ids(&before["products"],&next["products"])?;
    for p in changed_product_rows(before,next){
        let prior=find(&before["products"],text(p,"id"));
        // Resolve against the saved catalog, not against the new product's
        // own key in the legacy root projection.
        crate::validate_product_catalog_identity(before,p,prior)?;
        if !archived(p){catalog::validate_product_fields(next,p,prior.is_none())?;}
    }
    Ok(())
}
pub(super) fn price(before:&Value,next:&Value)->CheckResult{
    for p in changed_product_rows(before,next).filter(|p|!archived(p)){
        let prior=find(&before["products"],text(p,"id"));
        for v in list(&p["variants"]){
            let old=prior.and_then(|p|find(&p["variants"],text(v,"id")));
            for field in crate::price_tiers::IDS.into_iter().chain(["officialRetail"]){
                if old.is_some_and(|o|o[field]==v[field]){continue;}
                if !catalog::valid_money(&v[field]){return Err("상품 가격은 0 이상의 안전한 원 단위 정수여야 합니다.".into());}
            }
        }
        if prior.is_none_or(|old|old["baseRetail"]!=p["baseRetail"])&&!catalog::valid_money(&p["baseRetail"]){
            return Err("기본 소매가 금액 오류".into());
        }
    }
    Ok(())
}
pub(super) fn price_history(before:&Value,next:&Value)->CheckResult{
    if before["products"]==next["products"]{return Ok(());}
    for old in list(&before["products"]){
        let Some(p)=find(&next["products"],text(old,"id"))else{
            if !list(&old["priceHistory"]).is_empty(){return Err("가격 이력을 가진 상품을 제거할 수 없습니다.".into());}
            continue;
        };
        if old==p{continue;}
        // A normal product edit must retain the persisted sale-unit identity.
        // Migration is a separate boundary, not an ordinary price edit.
        if old["variants"]!=p["variants"]{
            changed_ids(&old["variants"],&p["variants"])?;
            let ids=|v:&Value|list(v).iter().map(|r|text(r,"id").to_owned()).collect::<BTreeSet<_>>();
            if ids(&old["variants"])!=ids(&p["variants"]){
                return Err("기존 상품의 가격 기록 ID는 변경하거나 제거할 수 없습니다.".into());
            }
        }
        let added=append_only(&old["priceHistory"],&p["priceHistory"])?;
        let mut expected=BTreeMap::new();
        for v in list(&p["variants"]){
            let Some(prior)=find(&old["variants"],text(v,"id"))else{continue;};
            for tier in crate::price_tiers::IDS{
                if prior[tier]!=v[tier]{
                    expected.insert(format!("{}.{tier}",text(v,"id")),(&prior[tier],&v[tier]));
                }
            }
        }
        for entry in added{
            let key=text(entry,"field");
            let Some((a,b))=expected.remove(key)else{return Err("가격 변경과 일치하지 않는 이력".into());};
            if entry["before"]!=*a||entry["after"]!=*b||text(entry,"at").is_empty()||text(entry,"source").is_empty(){
                return Err("가격 변경 이력의 전후 금액 또는 기록 정보 오류".into());
            }
        }
        if !expected.is_empty(){return Err("가격 변경 이력이 누락되었습니다.".into());}
    }
    // New product registration may have an empty or absent history; no
    // prior persisted price exists. Imported historical rows need a
    // separately reviewed migration policy.
    for p in list(&next["products"]){
        if find(&before["products"],text(p,"id")).is_none()&&!p["priceHistory"].is_null()&&
            p["priceHistory"].as_array().is_none_or(|h|!h.is_empty()){
            return Err("신규 상품의 기존 가격 이력은 별도 확인이 필요합니다.".into());
        }
    }
    Ok(())
}
pub(super) fn brand_link(before:&Value,next:&Value)->CheckResult{
    for p in list(&next["products"]){
        let id=text(p,"brandId");if id.is_empty(){continue;}
        if find(&next["brands"],id).is_some(){continue;}
        let existed=find(&before["products"],text(p,"id")).is_some_and(|o|text(o,"brandId")==id);
        if !existed||find(&before["brands"],id).is_some(){return Err("등록되지 않은 브랜드 연결".into());}
    }
    Ok(())
}
pub(super) fn alias(before:&Value,next:&Value)->CheckResult{
    changed_ids(&before["aliases"],&next["aliases"])?;
    if before["aliases"]==next["aliases"]&&before["products"]==next["products"]&&before["clients"]==next["clients"]{return Ok(());}
    for row in list(&next["aliases"]){
        let prior=find(&before["aliases"],text(row,"id"));
        let old=prior.map(|r|catalog::alias_findings(before,r)).unwrap_or_default();
        let new=catalog::alias_findings(next,row);
        let compared=crate::validation_policy::compare(old,new);
        if let Some(problem)=compared.blocking.into_iter().next(){return Err(problem);}
        let cid=text(row,"clientId");
        if !cid.is_empty()&&find(&next["clients"],cid).is_none()&&
            (prior.is_none_or(|p|text(p,"clientId")!=cid)||find(&before["clients"],cid).is_some()){
            return Err("별칭의 거래처 연결이 없습니다.".into());
        }
    }
    Ok(())
}
fn active_group<'a>(state:&'a Value,id:&str)->Option<&'a Value>{
    find(&state["shipping"]["groups"],id).filter(|g|g["deletedAt"].is_null())
}
fn rate(rule:&Value)->CheckResult{
    crate::shipping_action::validate_rate_input(rule)?;
    if !catalog::valid_money(&rule["perItem"]){return Err("개별 운임 금액 오류".into());}
    if let Some(max)=rule["maxBundle"].as_i64(){
        if rule["fees"].as_object().is_some_and(|fees|fees.iter().any(|(n,v)|
            !v.is_null()&&n.parse::<i64>().is_ok_and(|n|n>max))){
            return Err("최대 묶음 수량을 초과한 운임 구간".into());
        }
    }
    if text(rule,"version").is_empty()||text(rule,"at").is_empty(){return Err("운임 버전 또는 기록 시각 누락".into());}
    Ok(())
}
pub(super) fn shipping(before:&Value,next:&Value)->CheckResult{
    let a=&before["shipping"];let b=&next["shipping"];
    if a!=b{
        if !b.is_object(){return Err("운임 정보 형식 오류".into());}
        changed_ids(&a["groups"],&b["groups"])?;
        changed_ids(&a["combinations"],&b["combinations"])?;
        if !b["productRules"].is_object()||!b["productHistory"].is_object(){return Err("개별 운임 목록 형식 오류".into());}
        for group in list(&b["groups"]){
            let prior=find(&a["groups"],text(group,"id"));
            if prior!=Some(group)&&text(group,"name").trim().is_empty(){return Err("배송 그룹명 누락".into());}
            if prior.is_none_or(|old|old["current"]!=group["current"]){rate(&group["current"])?;}
        }
        for (id,rule) in b["productRules"].as_object().ok_or("개별 운임 목록 오류")?{
            if a["productRules"][id]!=*rule{
                if find(&next["products"],id).is_none(){return Err("개별 운임 상품 연결 오류".into());}
                rate(rule)?;
            }
        }
        for record in list(&b["combinations"]){
            if find(&a["combinations"],text(record,"id"))!=Some(record)&&
                (text(record,"key").is_empty()||!record["charge"].is_number()||
                !catalog::valid_money(&record["charge"])||!catalog::valid_money(&record["actual"])){
                return Err("조합 운임 정보 오류".into());
            }
        }
    }
    for p in list(&next["products"]).iter().filter(|p|!archived(p)){
        let old=find(&before["products"],text(p,"id"));
        if !p["shippingGroupIdsByDispatchLocation"].is_null(){
            let assignments=p["shippingGroupIdsByDispatchLocation"].as_object()
                .ok_or("출고지별 배송 그룹 설정을 확인하세요.")?;
            for (origin,value) in assignments{
                let id=value.as_str().ok_or("배송 그룹 설정을 확인하세요.")?;
                if id.is_empty(){continue;}
                let valid=crate::registered_dispatch_location(next,origin)&&
                    active_group(next,id).is_some_and(|group|crate::shipping_group_origin(group)==origin);
                if !valid && old.is_none_or(|before|before["shippingGroupIdsByDispatchLocation"][origin]!=*value){
                    return Err("출고지가 일치하는 배송 그룹을 지정하세요.".into());
                }
            }
        }
        let id=text(p,"shippingGroupId");
        if id.is_empty()||active_group(next,id).is_some(){continue;}
        if old.is_none_or(|o|text(o,"shippingGroupId")!=id)||active_group(before,id).is_some(){
            return Err("상품 배송 그룹 연결 오류".into());
        }
    }
    Ok(())
}
fn rate_history(old:&Value,new:&Value,history_old:&Value,history_new:&Value)->CheckResult{
    let added=append_only(history_old,history_new)?;
    if old==new{
        if !added.is_empty(){return Err("운임 기준 변경 없이 이력을 추가할 수 없습니다.".into());}
    }else if !old.is_null(){
        if added.len()!=1||added.first()!=Some(old)||new.is_null()||text(old,"version")==text(new,"version"){
            return Err("변경 전 운임 또는 신규 버전이 누락되었습니다.".into());
        }
    }else if !added.is_empty()&&(added.len()!=1||!added[0].is_null()||new.is_null()){
        // The native initial reset may append one null previous rule.
        return Err("최초 운임 등록의 이전 기준 이력이 올바르지 않습니다.".into());
    }
    Ok(())
}
pub(super) fn dispatch_basis_history(before:&Value,next:&Value)->CheckResult {
    let a=&before["shipping"];let b=&next["shipping"];
    if a["dispatchBases"]==b["dispatchBases"]{return Ok(());}
    let invalid=||"운임 기준 사용 이력을 확인하세요.".to_string();
    let next_bases=b["dispatchBases"].as_object().ok_or_else(invalid)?;
    if a["dispatchBases"].as_object().is_some_and(|old|old.keys().any(|id|!next_bases.contains_key(id))){
        return Err(invalid());
    }
    // Replaying the one authoritative transition verifies the old periods,
    // handles the implicit legacy initial basis, and rejects fabricated archives.
    let mut scoped=next_bases.iter().filter(|(origin,new)|a["dispatchBases"][origin.as_str()]!=**new);
    let (origin,ledger)=scoped.next().ok_or_else(invalid)?;
    if scoped.next().is_some(){return Err(invalid());}
    let selected=ledger["selected"].as_i64().ok_or_else(invalid)?;
    let (action,event)=if selected==crate::dispatch_basis(a,origin){
        ("create_dispatch_basis",list(&ledger["rows"]).last().map(|r|text(r,"createdAt")))
    }else{
        ("apply_dispatch_basis",list(&ledger["rows"]).iter().find(|r|r["id"]==selected)
            .and_then(|r|list(&r["periods"]).last()).map(|p|text(p,"from")))
    };
    let at=event.filter(|at|chrono::DateTime::parse_from_rfc3339(at).is_ok()).ok_or_else(invalid)?;
    let replay=crate::rules::execute("apply_shipping_action",serde_json::json!({"action":action,
        "state":before,"shipping":a,"dispatchLocationId":origin,"basisId":selected,"now":at}))?;
    if replay["shipping"]!=*b{return Err(invalid());}
    Ok(())
}
pub(super) fn shipping_history(before:&Value,next:&Value)->CheckResult{
    let a=&before["shipping"];let b=&next["shipping"];if a==b{return Ok(());}
    dispatch_basis_history(before,next)?;
    crate::rules::amount_freight::validate_amount_tariff_state_transition(before,next)?;
    for group in list(&a["groups"]){
        let new=find(&b["groups"],text(group,"id")).ok_or("기존 배송 그룹 이력 삭제")?;
        rate_history(&group["current"],&new["current"],&group["history"],&new["history"])?;
    }
    if let Some(rules)=a["productRules"].as_object(){
        for (id,old) in rules{
            rate_history(old,&b["productRules"][id],&a["productHistory"][id],&b["productHistory"][id])?;
        }
    }
    if let Some(groups)=b["groups"].as_array(){
        for group in groups{
            if find(&a["groups"],text(group,"id")).is_none()&&!group["history"].is_null()&&
                group["history"].as_array().is_none_or(|h|!h.is_empty()){
                return Err("신규 배송 그룹에 과거 운임을 임의로 추가할 수 없습니다.".into());
            }
        }
    }
    // Check the union of history/rule keys, including new history keys
    // without a corresponding current tariff.
    let mut ids=BTreeSet::new();
    for map in [&a["productHistory"],&b["productHistory"],&b["productRules"]]{
        if let Some(map)=map.as_object(){ids.extend(map.keys().cloned());}
    }
    for id in ids{
        if !a["productRules"][&id].is_null(){continue;} // checked above
        rate_history(&a["productRules"][&id],&b["productRules"][&id],
            &a["productHistory"][&id],&b["productHistory"][&id])?;
    }
    for record in list(&a["combinations"]){
        let new=find(&b["combinations"],text(record,"id")).ok_or("기존 운임 조합 이력 삭제")?;
        // Operational observations and retirement are legitimate updates.
        for key in ["key","epoch","dispatchBasis","versions","charge","actual","at","description"]{
            if record[key]!=new[key]{return Err("기존 운임 조합 기준을 덮어쓸 수 없습니다.".into());}
        }
    }
    Ok(())
}
pub(super) fn factory_reply(before:&Value,next:&Value)->CheckResult{
    let a=&before["factoryReplies"];let b=&next["factoryReplies"];
    if a==b{return Ok(());}
    changed_ids(a,b)?;
    let added=append_only(a,b)?;
    // A factory reply is a dedicated native transaction, not a combined
    // payment/catalog/order edit. Reuse its existing protected boundaries.
    crate::storage::validate_factory_scope(before,next)?;
    crate::rules::factory_reply::ensure_customer_payment_unchanged(before,next)?;
    for record in added{
        let dispatch_origin=crate::rules::factory_reply::reply_origin(record);
        if dispatch_origin.is_empty(){
            return Err("회신 출고지 오류".into());
        }
        if !matches!(text(record,"status"),"APPLIED"|"PARTIAL"|"REVIEW")||!record["rows"].is_array(){
            return Err("공장 회신 상태 또는 행 목록 오류".into());
        }
        if !record["resolves"].is_null(){
            let origin=find(a,text(&record["resolves"],"id")).ok_or("원본 공장 회신 누락")?;
            if crate::rules::factory_reply::reply_origin(origin)!=dispatch_origin||
                !list(&origin["rows"]).iter().any(|r|r["row"]==record["resolves"]["row"]){
                return Err("원본 공장 회신 행 누락".into());
            }
        }
        let mut claimed=BTreeSet::new();
        for row in list(&record["rows"]).iter().filter(|r|r["applied"]==true){
            let ship=text(row,"shipmentId");
            let tracking=text(row,"tracking");
            if ship.is_empty()||!claimed.insert(ship)||!(8..=30).contains(&tracking.len())||
                !tracking.bytes().all(|b|b.is_ascii_digit())||!row["actual"].is_number()||
                !catalog::valid_money(&row["actual"]){
                return Err("반영된 공장 회신 행의 배송/송장/운임 오류".into());
            }
            let target=find(&next["workflow"]["shipments"],ship).ok_or("공장 회신 배송 연결 오류")?;
            let queue=list(&before["workflow"]["queue"]);
            let requires_queue=dispatch_origin!="FACTORY"||
                crate::rules::dispatch_mode(before,dispatch_origin)!=Some("REQUEST")||
                queue.iter().any(|q|text(q,"shipmentId")==ship&&text(q,"origin")==dispatch_origin);
            if requires_queue&&(
                crate::rules::factory_reply::reply_origin(row)!=dispatch_origin||
                !queue.iter().any(|q|
                    text(q,"shipmentId")==ship&&text(q,"origin")==dispatch_origin&&
                    text(q,"status")=="EXPORTED"&&crate::rules::queue_dispatch_mode(q)==Some("REQUEST"))){
                return Err("회신 배송 건의 확정 출고지 또는 출고 방식 불일치".into());
            }
            if target["orderId"]!=row["orderId"]||target["tracking"][dispatch_origin]!=row["tracking"]||
                target["actualFreight"][dispatch_origin]!=row["actual"]{
                return Err("공장 회신 반영값과 배송 기록 불일치".into());
            }
        }
    }
    Ok(())
}
pub(super) fn registration(before:&Value,next:&Value)->CheckResult{
    // Reuse the exact native registration/archive key; no new identity
    // normalization or fuzzy matching policy is introduced here.
    for product in list(&next["products"]){
        let prior=find(&before["products"],text(product,"id"));
        if prior.is_none()||prior.is_some_and(|p|archived(p)&&!archived(product)){
            let key=catalog::product_key(product);
            if !archived(product)&&[&before["deletedProductKeys"],&next["deletedProductKeys"]].iter()
                .any(|keys|list(keys).iter().any(|v|v.as_str()==Some(key.as_str()))){
                return Err("삭제된 상품은 재등록하지 않습니다.".into());
            }
        }
        if prior.is_some_and(|p|text(p,"deletedAt").is_empty())&&!text(product,"deletedAt").is_empty(){
            let key=catalog::product_key(prior.unwrap());
            if !list(&next["deletedProductKeys"]).iter().any(|v|v.as_str()==Some(key.as_str())){
                return Err("상품 삭제 기록이 누락되었습니다.".into());
            }
        }
    }
    let a=&before["registrationBatches"];let b=&next["registrationBatches"];
    if a!=b{
        changed_ids(a,b)?;
        let added=append_only(a,b)?;
        let mut claimed=BTreeSet::new();
        for batch in added{
            if text(batch,"at").is_empty()||!batch["rows"].is_array()||!batch["createdIds"].is_array(){
                return Err("상품 등록 기록 형식 오류".into());
            }
            for id in list(&batch["createdIds"]){
                let id=id.as_str().filter(|s|!s.is_empty()).ok_or("등록 상품 ID 오류")?;
                if !claimed.insert(id)||find(&before["products"],id).is_some()||find(&next["products"],id).is_none(){
                    return Err("상품 등록 기록과 신규 상품 불일치".into());
                }
            }
        }
    }
    if before["deletedProductKeys"]!=next["deletedProductKeys"]{
        let keys=next["deletedProductKeys"].as_array().ok_or("삭제 상품 기록 형식 오류")?;
        let mut seen=BTreeSet::new();
        for key in keys{
            if !key.as_str().is_some_and(|k|!k.is_empty()&&seen.insert(k)){return Err("삭제 상품 기록 오류".into());}
        }
        if list(&before["deletedProductKeys"]).iter().any(|k|!keys.contains(k)){return Err("기존 삭제 상품 기록 제거".into());}
    }
    Ok(())
}
pub(super) fn mapping(before:&Value,next:&Value)->CheckResult{
    for key in ["productMappings","variantMappings"]{
        let a=&before[key];let b=&next[key];
        if a!=b&&!b.is_object(){return Err("상품 매핑 목록 형식 오류".into());}
        let Some(map)=b.as_object()else{continue;};
        for (source,target) in map{
            if key=="variantMappings"{
                // No current native writer/consumer for this legacy map
                // was identified; do not invent a semantic mapping rule.
                if a[source]!=*target{return Err("기존 옵션 매핑 변경은 별도 규격 확인이 필요합니다.".into());}
                continue;
            }
            let valid=|state:&Value,value:&Value|->bool{
                let Some((pid,vid))=source.split_once('|')else{return false;};
                let Some(dest)=value.as_str().and_then(|id|find(&state["products"],id))else{return false;};
                !pid.is_empty()&&!vid.is_empty()&&text(dest,"sourceProductId")==pid&&
                    list(&dest["variants"]).len()==1&&text(&dest["variants"][0],"id")==vid
            };
            if !valid(next,target)&&(a[source]!=*target||valid(before,&a[source])){
                return Err("과거 상품 매핑 대상 오류".into());
            }
        }
        // The existing migration appends mappings, never removes them.
        if let Some(old)=a.as_object(){
            if old.iter().any(|(k,v)|map.get(k)!=Some(v)){
                return Err("기존 상품 매핑을 변경하거나 제거할 수 없습니다.".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn dispatch_fulfillment_capability_validation_preserves_legacy_and_rejects_invalid_transitions(){
        use crate::{validate_dispatch_fulfillment,validate_dispatch_location_transition,validate_business_directory,DISPATCH_FULFILLMENT_METHODS};
        let legacy=json!({"id":"STORE","name":"매장","mode":"DIRECT","active":true});
        let factory=json!({"id":"FACTORY","name":"공장","mode":"REQUEST","active":true});
        let state=json!({"settings":{"dispatchLocations":[legacy.clone(),factory.clone()]}});
        assert!(validate_dispatch_location_transition(&state,&json!([legacy.clone(),factory.clone()])).is_ok());
        let new=json!({"id":"new","name":"신규","mode":"DIRECT","active":true});
        assert!(validate_dispatch_location_transition(&state,&json!([legacy.clone(),factory.clone(),new.clone()])).is_err());
        for invalid in [json!(null),json!([]),json!("PARCEL"),json!([1]),json!(["INVALID"]),json!(["PARCEL","PARCEL"])]{
            let mut row=new.clone();row["fulfillmentMethods"]=invalid;
            assert!(validate_dispatch_fulfillment(&row,false).is_err());
            assert!(validate_dispatch_location_transition(&state,&json!([legacy.clone(),factory.clone(),row])).is_err());
        }
        let mut configured=new.clone();
        configured["fulfillmentMethods"]=json!(DISPATCH_FULFILLMENT_METHODS.map(|(code,_)|code));
        let next=json!([legacy.clone(),factory.clone(),configured.clone()]);
        assert!(validate_dispatch_location_transition(&state,&next).is_ok());
        assert!(validate_business_directory(&json!({"dispatchLocations":next.clone()})).is_ok());
        let configured_state=json!({"settings":{"dispatchLocations":next}});
        assert!(validate_dispatch_location_transition(&configured_state,&json!([legacy.clone(),factory.clone(),new])).is_err());
        configured["fulfillmentMethods"]=json!(["PICKUP"]);
        assert!(validate_dispatch_location_transition(&configured_state,&json!([legacy,factory,configured])).is_ok());
    }

    #[test]
    fn dispatch_fulfillment_settings_patch_round_trips_and_rejects_erasure(){
        let mut conn=rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);").unwrap();
        let locations=json!([{"id":"STORE","name":"매장","mode":"DIRECT","active":true},
            {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true}]);
        let root=json!({"revision":7,"settings":{"accounts":[],"dispatchLocations":locations.clone()},
            "aliases":[],"queue":[],"exports":[],"workflow":{"shipments":[]}});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let mut configured=locations.clone();
        configured[0]["fulfillmentMethods"]=json!(["PARCEL","PICKUP"]);
        let saved=crate::patch_settings_v2(&mut conn,false,
            &json!({"dispatchLocations":configured.clone()}),&json!({"dispatchLocations":locations.clone()})).unwrap();
        let reloaded=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(saved,reloaded);
        assert_eq!(reloaded["settings"]["dispatchLocations"],configured);
        assert_eq!(reloaded["revision"],8);
        for key in ["products","orders","clients","aliases","queue","exports","workflow"]{
            assert_eq!(before[key],reloaded[key],"capability update must preserve {key}");
        }
        assert!(crate::patch_settings_v2(&mut conn,false,
            &json!({"dispatchLocations":locations}),&json!({"dispatchLocations":configured})).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),reloaded);
    }
    #[test]
    fn staged_sales_channel_transition_preserves_legacy_receipts_in_sqlite(){
        // Use the same production settings CAS and relational readback
        // fixture pattern as the dispatch capability round-trip above.
        let mut conn=rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);").unwrap();
        let legacy=json!({"id":"legacy","name":"기존 판매","businessId":"b",
            "platform":"B2B 접수","active":false});
        let channels=json!([legacy.clone()]);
        let root=json!({"revision":7,"settings":{"accounts":[],
            "businessProfiles":[{"id":"b","name":"가상 사업자","active":true}],
            "salesChannels":channels.clone()},
            "aliases":[],"queue":[],"exports":[],"workflow":{"shipments":[]}});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        // All historical reception shapes must remain byte-equivalent in the
        // relational read projection, including the distinct old retail flow.
        use crate::rules::sales_channel_policy::{classify_legacy_order,LegacyOrderKind};
        for (position,(id,kind,marker,expected)) in [
            ("agency","AGENCY",None,LegacyOrderKind::Agency),
            ("dealer","DEALER",None,LegacyOrderKind::Dealer),
            ("retail","RETAIL",None,LegacyOrderKind::HistoricalRetail),
            ("direct","RETAIL",Some(1),LegacyOrderKind::DirectShipmentV1),
        ].into_iter().enumerate(){
            let mut historical=json!({"id":id,"orderType":kind,"salesChannelId":"legacy",
                "confirmedAt":"2026-11-01","pricesLocked":true,
                "confirmationSnapshot":{"data":{"salesChannelId":"legacy"}}});
            if let Some(version)=marker{historical["directShipmentVersion"]=json!(version);}
            assert_eq!(classify_legacy_order(&historical).unwrap(),expected);
            conn.execute("INSERT INTO core_orders VALUES (?1,?2,?3)",
                rusqlite::params![id,position as i64,historical.to_string()]).unwrap();
        }
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let mut converted=legacy.clone();
        converted["policy"]=json!({"version":2,"transactionType":"B2B","fulfillmentMethod":"PICKUP",
            "pricing":"CLIENT_TIER","sender":null,"freight":null,"vat":{"enabled":false,"rateBps":1000}});
        // The obsolete B2B platform must be rejected independently of
        // historical receipt protection. Then use a valid current platform
        // to reach the actual history guard rather than the earlier validator.
        let invalid_platform=json!([converted.clone()]);
        let error=crate::patch_settings_v2(&mut conn,false,
            &json!({"salesChannels":invalid_platform}),&json!({"salesChannels":channels.clone()})).unwrap_err();
        assert!(error.contains("거래 유형에 맞는 플랫폼"));
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
        converted["platform"]=json!("발주서 접수");
        let same_id=json!([converted.clone()]);
        let error=crate::patch_settings_v2(&mut conn,false,
            &json!({"salesChannels":same_id}),&json!({"salesChannels":channels.clone()})).unwrap_err();
        assert!(error.contains("기존 확정 주문"));
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
        // Explicit separate staged identity is allowed, without automatically
        // creating a mapping or altering the existing receipt/registry row.
        converted["id"]=json!("staged");converted["name"]=json!("신규 판매");
        let staged=json!([legacy,converted]);
        let saved=crate::patch_settings_v2(&mut conn,false,
            &json!({"salesChannels":staged.clone()}),&json!({"salesChannels":channels})).unwrap();
        assert_eq!(saved["revision"],8);
        assert_eq!(saved["orders"],before["orders"]);
        assert_eq!(saved["workflow"],before["workflow"]);
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),saved);
        // A visible/selected working copy is protected before activation,
        // and stale settings CAS cannot overwrite a more recent staging edit.
        let mut edited=staged.clone();
        edited[1]["policy"]["fulfillmentMethod"]=json!("OTHER");
        let working=json!({"id":"draft","salesChannelId":"staged","businessId":"b"});
        let error=crate::patch_settings_v2_with_working_refs(&mut conn,false,
            &json!({"salesChannels":edited.clone()}),&json!({"salesChannels":staged.clone()}),
            &[working]).unwrap_err();
        assert!(error.contains("미확정 주문"));
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),saved);
        assert!(crate::patch_settings_v2(&mut conn,false,
            &json!({"salesChannels":edited}),&json!({"salesChannels":[]})).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),saved);
        let mut activated=staged.clone();activated[1]["active"]=json!(true);
        let active=crate::patch_settings_v2(&mut conn,false,
            &json!({"salesChannels":activated.clone()}),&json!({"salesChannels":staged})).unwrap();
        assert_eq!(active["revision"],9);
        assert_eq!(active["settings"]["salesChannels"],activated);
        assert_eq!(active["orders"],before["orders"]);
        assert_eq!(active["workflow"],before["workflow"]);
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),active);
    }
    #[test] fn immutable_variant_id_cannot_hide_price_change(){
        let a=json!({"products":[{"id":"p","variants":[{"id":"v","retail":10}]}]});
        let mut b=a.clone();b["products"][0]["variants"][0]=json!({"id":"other","retail":20});
        assert!(price_history(&a,&b).is_err());
    }
    #[test] fn new_conflict_same_message_is_not_legacy(){
        let a=json!({"products":[{"id":"p","name":"A"},{"id":"q","name":"X"},{"id":"r","name":"Y"}],"aliases":[{"id":"a","text":"X","productId":"p"}]});
        let mut b=a.clone();b["products"][1]["name"]=json!("Q");b["products"][2]["name"]=json!("X");
        assert!(alias(&a,&b).is_err());
        let mut b=a.clone();b["products"][0]["updatedAt"]=json!("new");assert!(alias(&a,&b).is_ok());
    }
    #[test] fn existing_mapping_cannot_be_repointed_to_another_valid_sale_unit(){
        let a=json!({"products":[{"id":"a","sourceProductId":"old","variants":[{"id":"v"}]},{"id":"b","sourceProductId":"old","variants":[{"id":"v"}]}],"productMappings":{"old|v":"a"}});
        let mut b=a.clone();b["productMappings"]["old|v"]=json!("b");assert!(mapping(&a,&b).is_err());
    }
    #[test] fn history_cannot_be_fabricated_without_rate_change(){
        let a=json!({"shipping":{"groups":[],"productRules":{"p":{"version":"a"}},"productHistory":{"p":[]},"combinations":[]}});
        let mut b=a.clone();b["shipping"]["productHistory"]["p"]=json!([{"version":"a"}]);assert!(shipping_history(&a,&b).is_err());
        let mut b=a.clone();b["shipping"]["productHistory"]["other"]=json!([{"version":"x"}]);assert!(shipping_history(&a,&b).is_err());
    }
    #[test] fn registration_checks_tombstone_even_without_batch(){
        let a=json!({"products":[],"deletedProductKeys":["BANDOSTAND|P|sale:v"]});
        let mut b=a.clone();b["products"]=json!([{"id":"p","catalog":"BANDOSTAND","code":"P","saleUnit":true,"variants":[{"id":"v"}]}]);
        assert!(registration(&a,&b).is_err());
    }
    #[test] fn product_and_price_reject_bad_candidate(){
        let a=json!({"products":[]});
        let b=json!({"products":[{"id":"p","variants":[{"id":"v","retail":-1}]}]});
        assert!(product(&a,&b).is_err());assert!(price(&a,&b).is_err());

        let mut before=json!({"products":[],"settings":{"businessProfiles":[
            {"id":"business-1","name":"가상 사업자","active":true},
            {"id":"business-2","name":"중지 사업자","active":false},
            {"id":"old-business","name":"이관 사업자","legacyCatalogKey":"BANDOMALL","active":true}
        ]}});
        let candidate=json!({"id":"p","code":"P","name":"일반 상품","category":"",
            "defaultColor":"Black","active":true,"createdAt":"old","updatedAt":"now",
            "variants":[{"id":"v","color":"Black","source":"MANUAL","url":"",
                "wholesale":100,"semi":150,"retail":200}]});
        let mut next=before.clone();
        next["products"]=json!([candidate.clone()]);
        assert!(product(&before,&next).unwrap_err().contains("상품군"));
        for wrong in [Value::Null,json!(""),json!("BANDOSTAND"),json!("가상 사업자"),json!("business-2")]{
            next["products"][0]["catalog"]=wrong;
            assert!(product(&before,&next).unwrap_err().contains("상품군"));
        }
        for valid in ["business-1","BANDOMALL"]{
            next["products"][0]["catalog"]=json!(valid);
            assert!(product(&before,&next).is_ok());
        }
        // Unrelated edits of an old missing catalog remain permitted.
        before["products"]=json!([candidate]);
        let mut edited=before.clone();
        edited["products"][0]["name"]=json!("기존 상품 수정");
        assert!(product(&before,&edited).is_ok());
        edited["products"][0]["catalog"]=json!("business-1");
        assert!(product(&before,&edited).unwrap_err().contains("기존 상품군"));
        // Even valid registered keys cannot silently replace an existing one.
        before["products"][0]["catalog"]=json!("BANDOMALL");
        assert!(product(&before,&edited).unwrap_err().contains("기존 상품군"));
        edited["products"][0]["catalog"]=json!("BANDOMALL");
        assert!(product(&before,&edited).is_ok());
    }
    #[test] fn price_history_matches_actual_delta_and_is_immutable(){
        let a=json!({"products":[{"id":"p","variants":[{"id":"v","retail":1}],"priceHistory":[{"old":true}]}]});
        let mut b=a.clone();b["products"][0]["variants"][0]["retail"]=json!(2);
        assert!(price_history(&a,&b).is_err());
        b["products"][0]["priceHistory"].as_array_mut().unwrap().push(json!({"field":"v.retail","before":1,"after":2,"at":"now","source":"MANUAL"}));
        assert!(price_history(&a,&b).is_ok());
        b["products"][0]["priceHistory"][0]=json!({});assert!(price_history(&a,&b).is_err());
    }
    #[test] fn brand_deletion_and_alias_target_deletion_are_detected(){
        let a=json!({"products":[{"id":"p","brandId":"b","name":"P"}],"brands":[{"id":"b"}],"aliases":[{"id":"a","text":"별칭","productId":"p"}]});
        let mut b=a.clone();b["brands"]=json!([]);assert!(brand_link(&a,&b).is_err());
        b["products"]=json!([]);assert!(alias(&a,&b).is_err());
    }
    #[test] fn shipping_requires_valid_rate_and_previous_version(){
        let a=json!({"shipping":{"groups":[{"id":"g","name":"G","current":{"version":"a","at":"t","fees":{"1":1},"maxBundle":1},"history":[]}],"combinations":[],"productRules":{},"productHistory":{}}});
        let mut b=a.clone();b["shipping"]["groups"][0]["current"]["fees"]["1"]=json!(-1);
        assert!(shipping(&a,&b).is_err());assert!(shipping_history(&a,&b).is_err());
        b["shipping"]["groups"][0]["current"]=json!({"version":"b","at":"u","fees":{"1":2},"maxBundle":1});
        b["shipping"]["groups"][0]["history"]=json!([a["shipping"]["groups"][0]["current"]]);
        assert!(shipping(&a,&b).is_ok());assert!(shipping_history(&a,&b).is_ok());
    }
    #[test] fn factory_reply_cannot_change_customer_payment_or_unrelated_data(){
        let a=json!({"factoryReplies":[],"workflow":{"payments":[],"confirmations":[],"shipments":[]},"products":[]});
        let mut b=a.clone();b["factoryReplies"]=json!([{"id":"f","status":"REVIEW","rows":[]}]);
        assert!(factory_reply(&a,&b).is_ok());
        b["workflow"]["payments"]=json!([{"id":"pay"}]);assert!(factory_reply(&a,&b).is_err());
        b["workflow"]["payments"]=json!([]);b["products"]=json!([{"id":"p"}]);assert!(factory_reply(&a,&b).is_err());
    }
    #[test] fn factory_and_registration_history_cannot_be_rewritten(){
        let a=json!({"factoryReplies":[{"id":"f"}],"registrationBatches":[{"id":"r"}]});
        let b=json!({"factoryReplies":[],"registrationBatches":[]});
        assert!(factory_reply(&a,&b).is_err());assert!(registration(&a,&b).is_err());
    }
    #[test] fn mapping_must_reference_exact_migrated_sale_unit(){
        let a=json!({"products":[],"productMappings":{}});
        let mut b=json!({"products":[{"id":"p","sourceProductId":"old","variants":[{"id":"v"}]}],"productMappings":{"old|v":"p"}});
        assert!(mapping(&a,&b).is_ok());
        b["products"][0]["variants"][0]["id"]=json!("other");assert!(mapping(&a,&b).is_err());
    }
}
