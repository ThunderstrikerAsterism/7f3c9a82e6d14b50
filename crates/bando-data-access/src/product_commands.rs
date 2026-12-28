//! Authoritative product-management command through the shared v2 writer.
//! All catalog decisions call the EXACT existing Tauri Rust catalog_clients
//! source. This module never opens a database, uses UI drafts for decisions,
//! invokes a helper EXE, or implements duplicate product validation.
use rusqlite::Connection;
use serde_json::{json,Value};
use std::time::{SystemTime,UNIX_EPOCH};

#[path = "../../../crates/bando-data-access/src/business_core/catalog_clients.rs"]
pub(super) mod catalog_clients;

pub(crate) fn validate_native_model_groups(state:&Value)->Result<(),String>{
    catalog_clients::validate_model_groups(state)
}
pub(crate) fn native_model_group_diagnostics(state:&Value)->Vec<(Vec<String>,Value,String)>{
    catalog_clients::model_group_diagnostics(state)
}

pub(crate) fn validate_native_category_topology(state:&Value)->Result<(),String>{
    catalog_clients::validate_category_topology(state)
}

/// Derive committed history from the authoritative before/after product, not
/// from the editable draft or workbook preview. The existing history is
/// append-only; a missing price and explicit null are equivalent.
fn record_price_changes(
    before:&Value,after:&mut Value,at:&str,source:&str,
)->Result<(),String>{
    let mut entries=Vec::new();
    if let (Some(old),Some(new))=(before["variants"].as_array(),after["variants"].as_array()){
        for variant in new{
            let Some(id)=variant["id"].as_str().filter(|id|!id.is_empty()) else{continue};
            let Some(prior)=old.iter().find(|v|v["id"].as_str()==Some(id)) else{continue};
            for tier in ["wholesale","semi","retail","price4","price5"]{
                let previous=prior.get(tier).unwrap_or(&Value::Null);
                let current=variant.get(tier).unwrap_or(&Value::Null);
                if previous!=current{
                    entries.push(json!({
                        "at":at,"field":format!("{id}.{tier}"),
                        "before":previous,"after":current,"source":source
                    }));
                }
            }
        }
    }
    let target=after.as_object_mut().ok_or("상품 정보 형식 오류")?;
    // Never trust a UI draft to rewrite committed history; workbook preview
    // entries are replaced by the single authoritative commit-time record.
    if let Some(history)=before.get("priceHistory"){
        target.insert("priceHistory".into(),history.clone());
    }else{
        target.remove("priceHistory");
    }
    if !entries.is_empty(){
        let history=target.entry("priceHistory".to_owned()).or_insert_with(||json!([]));
        if history.is_null(){*history=json!([]);}
        history.as_array_mut().ok_or("상품 가격 이력이 올바르지 않습니다.")?
            .extend(entries);
    }
    Ok(())
}

pub fn apply_product_price(
    state:&mut Value,product_id:&str,variant_id:&str,tier:&str,
    price:Option<i64>,expected:Option<i64>,
)->Result<(),String>{
    if !crate::price_tiers::active(&state["settings"],tier){
        return Err("가격 등급 오류".into());
    }
    if price.is_some_and(|amount|amount<0){
        return Err("가격은 음수가 될 수 없습니다.".into());
    }
    let product=state["products"].as_array_mut()
        .ok_or("상품 목록 오류")?.iter_mut()
        .find(|p|p["id"].as_str()==Some(product_id))
        .ok_or("상품을 찾을 수 없습니다.")?;
    let before=product.clone();
    let variant=product["variants"].as_array_mut()
        .ok_or("상품 옵션 오류")?.iter_mut()
        .find(|v|v["id"].as_str()==Some(variant_id))
        .ok_or("상품 옵션을 찾을 수 없습니다.")?;
    if variant[tier].as_i64()!=expected {
        return Err("가격이 다른 곳에서 수정됐습니다. 새로고침 후 다시 시도하세요.".into());
    }
    if price==expected{return Ok(());}
    variant[tier]=json!(price);
    record_price_changes(&before,product,&chrono::Utc::now().to_rfc3339(),"MANUAL")
}


/// Preserve the Tauri settings_patch per-field CAS for model families.
/// Product-group policy is the SAME native catalog validator; the shared
/// snapshot writer owns optimistic revision and atomic SQLite persistence.
/// The caller performs the original mandatory manual backup beforehand.
pub fn patch_model_groups_v2(
    conn:&mut Connection,groups:&Value,expected:&Value
)->Result<Value,String>{
    if !groups.is_object(){
        return Err("모델군 목록은 객체여야 합니다.".into());
    }
    let version:i64=conn.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",
        [],|row|row.get(0),
    ).map_err(|_|crate::terminology::DB_SCHEMA_UNAVAILABLE.to_owned())?;
    if !crate::supported_relational_version(version){return Err("지원하지 않는 운영 DB 버전입니다.".into());}
    crate::storage::update_v2_entity_if_changed(conn,true,|before|{
    let mut state=before.clone();
    let settings=state["settings"].as_object_mut()
        .ok_or("설정 데이터 오류")?;
    let prior=settings.get("colorGuidanceGroups").unwrap_or(&Value::Null);
    if prior!=expected && prior!=groups {
        return Err(crate::terminology::settings_changed("colorGuidanceGroups"));
    }
    settings.insert("colorGuidanceGroups".into(),groups.clone());
    validate_native_model_groups(&state)?;
    Ok((state!=*before).then_some(state))
    })
}

fn required<'a>(value:&'a Value,key:&str)->Result<&'a str,String>{
    value.get(key).and_then(Value::as_str)
        .filter(|text|!text.trim().is_empty())
        .ok_or_else(||format!("{key} 필수값이 없습니다."))
}
fn unique_id(kind:&str)->Result<String,String>{
    let now=SystemTime::now().duration_since(UNIX_EPOCH)
        .map_err(|_|"상품 등록 ID 생성에 실패했습니다.")?;
    Ok(format!("egui-{kind}-{}-{}",std::process::id(),now.as_nanos()))
}

/// The workbook's parsing is a UI/file-boundary concern; original catalog
/// validation, ID collision handling and price changes stay in the Tauri
/// Rust engine. Preview never opens SQLite or writes a snapshot.
pub fn preview_unified_product_workbook(
    state:&Value,source:&Value
)->Result<Value,String>{
    let products=source["products"].as_array()
        .ok_or("상품 Excel 상품 행이 없습니다.")?;
    let options=source["options"].as_array()
        .ok_or("상품 Excel 가격 행이 없습니다.")?;
    if products.len()>20_000 || options.len()>20_000 ||
        products.len()!=options.len(){
        return Err("상품 Excel은 최대 20,000개의 독립 상품 행만 지원합니다.".into());
    }
    let prefix=unique_id("workbook")?;
    let ids=(0..products.len())
        .map(|i|format!("{prefix}-product-{i}")).collect::<Vec<_>>();
    let option_ids=(0..options.len())
        .map(|i|format!("{prefix}-variant-{i}")).collect::<Vec<_>>();
    catalog_clients::execute("preview_product_sync_rows",json!({
        "state":state,"source":source,"unified":true,
        "productIds":ids,"optionIds":option_ids,
        "now":chrono::Utc::now().to_rfc3339(),
    }))
}

// Price cells already carry an exact field CAS. Editor commands carry
// the original entity; older callers without an entity retain global CAS.
// Bulk workbook review deliberately keeps its reviewed revision boundary.
/// Only fields participating in classification or freight operations enter
/// their scope token; unrelated order, customer, price and settings changes
/// cannot invalidate a pending management edit.
pub fn management_scope_token(state:&Value,domain:&str)->String{
    use sha2::{Digest,Sha256};
    let keys:&[&str]=if domain=="categories"{
        &["id","category","categories","catalog","deletedAt","supersededBy"]
    }else{
        &["id","shippingGroupId","shippingGroupIdsByDispatchLocation","origin","active","deletedAt","supersededBy"]
    };
    let products=state["products"].as_array().into_iter().flatten().map(|p|{
        let mut row=serde_json::Map::new();
        for key in keys{row.insert((*key).into(),p[*key].clone());}
        if domain=="shipping"{
            row.insert("variants".into(),json!(p["variants"].as_array().into_iter().flatten()
                .map(|v|v["id"].clone()).collect::<Vec<_>>()));
        }
        Value::Object(row)
    }).collect::<Vec<_>>();
    let mut input=json!({"domain":domain,"data":state[domain],"products":products});
    if domain=="categories"{
        input["catalogGroups"]=json!(crate::catalog_groups(state));
    }
    format!("{:x}",Sha256::digest(input.to_string().as_bytes()))
}

fn check_catalog_write_scope(before:&Value,action:&str,data:&Value,
    expected:u64,current:u64)->Result<(),String>{
    if matches!(action,"set_price"|"change_product_sales_channels"|"change_product_dispatch_location"){return Ok(());}
    if matches!(action,"change_category"|"delete_category"|"move_products_to_category"){
        if let Some(token)=data["expectedScope"].as_str(){
            if token!=management_scope_token(before,"categories"){
                return Err("분류 또는 연결 상품이 변경되었습니다. 입력 내용을 유지합니다.".into());
            }
            return Ok(());
        }
    }
    if action=="delete_brand" && !data.get("expectedEntity").is_some_and(Value::is_object){
        return Err("삭제할 브랜드의 원본 정보가 없습니다.".into());
    }
    if action=="delete_alias" && !data.get("expectedEntity").is_some_and(Value::is_object){
        return Err("삭제할 별칭의 원본 정보가 없습니다.".into());
    }
    if let Some(original)=data.get("expectedEntity"){
        let (collection,id)=match action{
            "upsert_product"=>("products",data["product"]["id"].as_str().unwrap_or("")),
            "archive_product"=>("products",data["productId"].as_str().unwrap_or("")),
            "upsert_brand"=>("brands",data["editing"].as_str().unwrap_or("")),
            "delete_brand"=>("brands",data["brandId"].as_str().unwrap_or("")),
            "save_alias"=>("aliases",data["record"]["id"].as_str().unwrap_or("")),
            "delete_alias"=>("aliases",data["aliasId"].as_str().unwrap_or("")),
            _=>return Err("지원하지 않는 개별 저장 기준입니다.".into())
        };
        let actual=before[collection].as_array().into_iter().flatten()
            .find(|row|!id.is_empty() && row["id"].as_str()==Some(id))
            .unwrap_or(&Value::Null);
        if actual!=original{
            return Err("편집 중인 항목이 변경되었습니다. 입력 내용을 유지합니다.".into());
        }
        return Ok(());
    }
    if expected!=current{
        return Err("다른 작업에서 상품 데이터가 수정되었습니다. 새로고침 후 다시 저장하세요.".into());
    }
    Ok(())
}

// A product editor opened before a brand was deleted must not re-create
// a dangling link. Unchanged legacy references are left untouched.
fn validate_product_brand_selection(before:&Value,product:&Value)->Result<(),String>{
    let Some(id)=product["brandId"].as_str().filter(|id|!id.is_empty())else{return Ok(());};
    let prior=before["products"].as_array().into_iter().flatten()
        .find(|p|p["id"]==product["id"]);
    if prior.is_some_and(|p|p["brandId"].as_str()==Some(id)){return Ok(());}
    if !before["brands"].as_array().into_iter().flatten().any(|b|b["id"].as_str()==Some(id)){
        return Err("선택한 브랜드가 삭제되었거나 등록되어 있지 않습니다. 다시 조회한 후 선택하세요.".into());
    }
    Ok(())
}

// The existing entity transaction supplies current settings and the product
// before-image. New links must target active registered channels; unchanged
// inactive links survive edits and can be removed explicitly.
fn validate_product_sales_channels(state:&Value,prior:&Value,product:&Value)->Result<(),String>{
    validate_product_sales_channels_with_staged(state,prior,product,&[])
}

fn validate_product_sales_channels_with_staged(state:&Value,prior:&Value,product:&Value,
    staged:&[String])->Result<(),String>{
    let Some(value)=product.get("salesChannelIds") else{return Ok(());};
    let ids=value.as_array().ok_or("상품 판매 경로 목록 형식 오류")?;
    let previous=prior["salesChannelIds"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut seen=std::collections::HashSet::new();
    for value in ids{
        let id=value.as_str().filter(|id|!id.trim().is_empty())
            .ok_or("상품 판매 경로 ID 오류")?;
        if !seen.insert(id){return Err("동일한 판매 경로가 중복 연결되어 있습니다.".into());}
        let channel=state["settings"]["salesChannels"].as_array().into_iter().flatten()
            .find(|row|row["id"].as_str()==Some(id))
            .ok_or("선택한 판매 경로가 삭제되었거나 등록되어 있지 않습니다. 다시 조회한 후 선택하세요.")?;
        if channel["active"]==false&&!previous.contains(value)&&!staged.iter().any(|allowed|allowed==id){
            return Err("사용 중지된 판매 경로에는 상품을 신규 연결할 수 없습니다.".into());
        }
    }
    Ok(())
}

/// Identify the two reserved seller-scoped B2B slots, not arbitrary routes
/// named after the former catalogs.
pub(crate) fn legacy_scoped_product_route(row:&Value,group:&str)->bool{
    use crate::rules::sales_channel_policy::{legacy_intake_route,legacy_scoped_intake_id};
    matches!(legacy_intake_route(row),Ok(Some(key))
        if legacy_scoped_intake_id(group,key).is_some_and(|id|row["id"].as_str()==Some(id.as_str())))
}

/// First migration, or recovery with its exact verified before-image, may
/// stage membership on its newly registered B2B routes. Ordinary product
/// edits and bulk links continue to require active routes.
/// Preserve explicit lists (even empty), all prices and historical records.
pub(crate) fn migrate_legacy_product_sales_channels(before:&Value,next:&mut Value,
    proof:Option<&Value>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{legacy_intake_route,pending_legacy_intake_route,
        read_channel_policy,compatible_legacy_intake_route,ChannelPolicy,legacy_scoped_intake_id};
    use crate::rules::catalog_membership::LEGACY_GROUPS;
    let Some(products)=before.get("products")else{return Ok(());};
    let products=products.as_array().ok_or("상품 목록 오류")?;
    let original=proof.unwrap_or(before);
    let previous=original["settings"]["salesChannels"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let channels=next["settings"]["salesChannels"].as_array().ok_or("판매 경로 목록 오류")?;
    let profiles=next["settings"]["businessProfiles"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut groups=std::collections::HashMap::<&str,Vec<String>>::new();
    for (group,_) in LEGACY_GROUPS{
        let mut owners=profiles.iter().filter(|b|b["legacyCatalogKey"]==group&&b["active"]!=false);
        let Some(owner)=owners.next()else{continue;};
        if owners.next().is_some(){continue;}
        let Some(owner_id)=owner["id"].as_str().filter(|id|!id.is_empty())else{continue;};
        let mut ids=Vec::new();
        for slot in ["AGENCY","DEALER"]{
            let reserved=legacy_scoped_intake_id(group,slot).ok_or("기존 판매 경로 식별 정보 오류")?;
            if previous.iter().any(|row|row["id"]==reserved){continue;}
            if let Some(row)=channels.iter().find(|row|row["id"]==reserved&&
                row["businessId"].as_str()==Some(owner_id)&&
                matches!(legacy_intake_route(row),Ok(Some(key)) if key==slot)){
                let eligible=if proof.is_some(){
                    // Active or inactive rows may already have been prepared
                    // by the proven first upgrade. Never trust identity alone.
                    row["showInReception"]==true&&
                        (pending_legacy_intake_route(row)==Some(slot)||
                         matches!(read_channel_policy(row),Ok(Some(ChannelPolicy::Current(policy)))
                            if matches!(compatible_legacy_intake_route(row,&policy),Ok(Some(key)) if key==slot)))
                }else{row["active"]==false};
                if eligible{ids.push(row["id"].as_str().ok_or("이전 판매 경로 ID 오류")?.to_owned());}
            }
        }
        if !ids.is_empty(){groups.insert(group,ids);}
    }
    if groups.is_empty(){return Ok(());}
    let original_products:std::collections::HashMap<&str,&Value>=proof.into_iter()
        .flat_map(|state|state["products"].as_array().into_iter().flatten())
        .filter_map(|row|row["id"].as_str().map(|id|(id,row))).collect();
    for (index,prior) in products.iter().enumerate(){
        if !crate::registered_product(prior)||prior.get("salesChannelIds").is_some(){continue;}
        // Only the recorded legacy catalog identity authorizes this initial
        // membership. Never infer it from name, price, origin or category text.
        let Some(group)=prior["catalog"].as_str()else{continue;};
        let Some(ids)=groups.get(group)else{continue;};
        if proof.is_some()&&prior["id"].as_str().and_then(|id|original_products.get(id)).copied()!=Some(prior){
            continue;
        }
        let mut row=prior.clone();
        row["salesChannelIds"]=json!(ids);
        validate_product_sales_channels_with_staged(next,prior,&row,ids)?;
        next["products"][index]=row;
    }
    Ok(())
}

/// Resolve complete ancestry from authoritative category records. Virtual
/// roots are available even before their first persisted category operation.
fn move_category_path(state:&Value,id:&str)->Result<Vec<(String,String)>,String>{
    let mut path=Vec::new();
    let mut visited=std::collections::HashSet::new();
    let mut cursor=id;
    while !cursor.is_empty(){
        if !visited.insert(cursor){return Err("카테고리 경로 오류".into());}
        if let Some(cat)=state["categories"].as_array().into_iter().flatten()
            .find(|c|c["id"].as_str()==Some(cursor)){
            if cat["active"]==false||cat["deletedAt"].as_str().is_some_and(|v|!v.is_empty()){
                return Err("이동할 카테고리를 사용할 수 없습니다.".into());
            }
            path.push((cursor.to_owned(),required(cat,"name")?.to_owned()));
            cursor=cat["parentId"].as_str().unwrap_or("");
        }else{
            let roots=crate::catalog_roots(state);
            let root=roots.iter().find(|r|r["id"].as_str()==Some(cursor))
                .ok_or("카테고리가 존재하지 않습니다.")?;
            path.push((cursor.to_owned(),required(root,"name")?.to_owned()));
            break;
        }
    }
    path.reverse();
    if path.is_empty(){return Err("카테고리 경로가 없습니다.".into());}
    Ok(path)
}

/// Derive logical leaf memberships before replacing the dragged membership.
/// Redundant ancestor IDs are not separate placements. Reject inconsistent
/// or cross-catalog moves rather than silently changing product identity.
fn moved_product(before:&Value,actual:&Value,source:&str,target:&str,at:&str)->Result<Value,String>{
    let target_path=move_category_path(before,target)?;
    let source_path=move_category_path(before,source)?;
    if source_path.first().map(|p|&p.0)!=target_path.first().map(|p|&p.0)
        && [source_path.first(),target_path.first()].into_iter().flatten()
            .any(|p|p.0.starts_with("catalog-root:")){
        return Err("최상위 상품 구분이 다른 카테고리로 이동할 수 없습니다.".into());
    }
    if let Some((root,_))=target_path.first(){
        let expected=crate::catalog_group_for_category(before,root);
        if let Some(expected)=expected{
            if actual["catalog"].as_str().is_some_and(|v|!v.is_empty()&&v!="DEMO"&&v!=expected.as_str()){
                return Err("상품의 최상위 구분과 이동 대상이 일치하지 않습니다.".into());
            }
        }
    }
    if before["categories"].as_array().into_iter().flatten()
        .any(|c|c["parentId"].as_str()==Some(target)){
        return Err("활성 최하위 카테고리에 배정하세요.".into());
    }
    let ids=actual["categories"].as_array().ok_or("상품 카테고리 목록 오류")?;
    let mut paths=Vec::new();
    for id in ids{
        let id=id.as_str().filter(|s|!s.is_empty()).ok_or("상품 카테고리 ID 오류")?;
        if !paths.iter().any(|(key,_):&(String,Vec<(String,String)>)|key==id){
            paths.push((id.to_owned(),move_category_path(before,id)?));
        }
    }
    let mut leaves=paths.iter().filter(|(id,_)|!paths.iter().any(|(other,path)|
        other!=id&&path.iter().any(|(key,_)|key==id)))
        .map(|(id,_)|id.clone()).collect::<Vec<_>>();
    let slot=leaves.iter().position(|id|id==source).ok_or("이동할 상품 소속이 변경되었습니다.")?;
    if leaves.iter().any(|id|id==target){
        leaves.remove(slot);
    }else{
        leaves[slot]=target.to_owned();
    }
    let primary=leaves.last().ok_or("상품 카테고리 목록 오류")?;
    let primary_path=move_category_path(before,primary)?;
    let mut product=actual.clone();
    product["categories"]=json!(leaves);
    product["category"]=json!(primary_path.iter().map(|(_,name)|name.as_str()).collect::<Vec<_>>().join(" > "));
    product["updatedAt"]=json!(at);
    Ok(product)
}

/// All before-images are checked inside the same IMMEDIATE SQLite write
/// transaction. Category moves are narrow edits, not product editor saves.
fn apply_category_moves(before:&Value,data:&Value)->Result<Value,String>{
    let changes=data["changes"].as_array().filter(|v|!v.is_empty())
        .ok_or("이동할 상품이 없습니다.")?;
    let mut seen=std::collections::HashSet::new();
    let mut next=before.clone();
    let at=chrono::Utc::now().to_rfc3339();
    for change in changes{
        let original=change.get("expectedEntity").filter(|v|v.is_object()).ok_or("상품 원본 정보가 없습니다.")?;
        let id=required(original,"id")?;
        let source=required(change,"source")?;
        let target=required(change,"target")?;
        if !seen.insert(id.to_owned())||source==target{return Err("중복 또는 동일 카테고리 이동입니다.".into());}
        let (position,actual)=before["products"].as_array().into_iter().flatten().enumerate()
            .find(|(_,p)|p["id"].as_str()==Some(id)).ok_or("이동할 상품이 삭제되었습니다.")?;
        if actual!=original||crate::archived_product(actual){
            return Err("선택 상품이 변경되었습니다. 전체 이동을 취소합니다.".into());
        }
        next["products"][position]=moved_product(before,actual,source,target,&at)?;
    }
    Ok(next)
}

fn apply_product_sales_channel_changes(before:&Value,data:&Value)
    ->Result<(Value,[usize;2]),String>{
    let channel_id=required(data,"salesChannelId")?;
    let desired=match required(data,"operation")?{
        "add"=>true,"remove"=>false,_=>return Err("판매 경로 변경 방식 오류".into())
    };
    let channel=before["settings"]["salesChannels"].as_array().into_iter().flatten()
        .find(|row|row["id"].as_str()==Some(channel_id))
        .ok_or("판매 경로가 삭제되었거나 등록되어 있지 않습니다.")?;
    if desired&&channel["active"]==false{
        return Err("사용 중지된 판매 경로에는 상품을 신규 연결할 수 없습니다.".into());
    }
    let requested=data["products"].as_array().filter(|rows|!rows.is_empty())
        .ok_or("선택한 상품이 없습니다.")?;
    let products=before["products"].as_array().ok_or("상품 목록 오류")?;
    let indexed:std::collections::HashMap<&str,usize>=products.iter().enumerate()
        .filter_map(|(index,p)|p["id"].as_str().map(|id|(id,index))).collect();
    let mut seen=std::collections::HashSet::new();
    let mut next=before.clone();
    let mut counts=[0,0];
    let target=json!(channel_id);
    let at=chrono::Utc::now().to_rfc3339();
    for request in requested{
        let id=required(request,"productId")?;
        let expected=request["expectedLinked"].as_bool().ok_or("기존 판매 경로 연결 정보가 없습니다.")?;
        if !seen.insert(id){return Err("중복 선택 상품입니다.".into());}
        let index=*indexed.get(id).ok_or("선택 상품이 삭제되었습니다.")?;
        let prior=&products[index];
        if !crate::registered_product(prior){return Err("선택 상품이 삭제되었거나 관리 대상이 아닙니다.".into());}
        let mut ids=match prior.get("salesChannelIds"){
            None=>Vec::new(),
            Some(value)=>value.as_array().ok_or("상품 판매 경로 목록 형식 오류")?.clone(),
        };
        let actual=ids.contains(&target);
        if actual==desired{counts[1]+=1;continue;}
        if actual!=expected{return Err("선택 상품의 판매 경로 연결이 변경되었습니다.".into());}
        if desired{ids.push(target.clone());}else{ids.retain(|id|id!=&target);}
        let product=&mut next["products"][index];
        product["salesChannelIds"]=json!(ids);
        validate_product_sales_channels(before,prior,product)?;
        product["updatedAt"]=json!(at);
        counts[0]+=1;
    }
    Ok((next,counts))
}

/// Batch edit just the default dispatch decision. Scope and all selected rows
/// are validated against the latest snapshot inside the write transaction.
fn apply_product_dispatch_location_changes(before:&Value,data:&Value)->Result<(Value,[usize;2]),String>{
    let origin=data["dispatchLocationId"].as_str()
        .ok_or("변경할 기본 출고지를 선택하세요.")?;
    if !origin.is_empty()&&!crate::active_dispatch_location(before,origin){
        return Err("사용 중인 출고지를 선택하세요.".into());
    }
    let requested=data["products"].as_array().filter(|rows|(1..=20_000).contains(&rows.len()))
        .ok_or("변경할 상품을 1개 이상, 20,000개 이하로 선택하세요.")?;
    let products=before["products"].as_array().ok_or("상품 목록을 확인하세요.")?;
    let indexed:std::collections::HashMap<&str,usize>=products.iter().enumerate()
        .filter_map(|(index,p)|p["id"].as_str().map(|id|(id,index))).collect();
    let mut seen=std::collections::HashSet::new();
    let mut changes=Vec::new();
    let mut unchanged=0;
    for request in requested{
        let id=required(request,"productId")?;
        let expected=request["expectedOrigin"].as_str()
            .ok_or("기존 기본 출고지를 확인할 수 없습니다. 목록을 새로고침하세요.")?;
        if !seen.insert(id){return Err("같은 상품이 두 번 선택됐습니다.".into());}
        let index=*indexed.get(id).ok_or("선택한 상품을 찾을 수 없습니다. 목록을 새로고침하세요.")?;
        let prior=&products[index];
        if !crate::registered_product(prior){
            return Err("삭제되었거나 등록되지 않은 상품은 변경할 수 없습니다.".into());
        }
        let actual=match prior.get("origin"){
            None|Some(Value::Null)=>"",
            Some(value)=>value.as_str().ok_or("상품에 저장된 기본 출고지를 확인하세요.")?,
        };
        if actual==origin{unchanged+=1;continue;}
        if actual!=expected{
            return Err("선택한 상품의 기본 출고지가 바뀌었습니다. 목록을 새로고침하세요.".into());
        }
        changes.push(index);
    }
    let mut next=before.clone();
    let at=chrono::Utc::now().to_rfc3339();
    for index in &changes{
        let product=&mut next["products"][*index];
        product["origin"]=json!(origin);
        product["updatedAt"]=json!(at);
    }
    Ok((next,[changes.len(),unchanged]))
}

pub fn patch_product_v2(conn:&mut Connection, request:&Value)->Result<Value,String>{
    let expected=request.get("expectedRevision").and_then(Value::as_u64)
        .ok_or("상품 변경 비교 리비전이 없습니다.")?;
    let action=required(request,"action")?;
    // Preserve the old Tauri CLI's explicit schema guard before hydration.
    let version:i64=conn.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",
        [],|row|row.get(0),
    ).map_err(|_|crate::terminology::DB_SCHEMA_UNAVAILABLE.to_owned())?;
    if !crate::supported_relational_version(version){return Err("지원하지 않는 운영 DB 버전입니다.".into());}
    let data=request.get("data").ok_or("상품 변경 입력이 없습니다.")?;
    let mut channel_result=None;
    let mut dispatch_result=None;
    let mutate=|before:&Value|->Result<Option<Value>,String>{
    let current=before["revision"].as_u64().ok_or("운영 DB revision 오류")?;
    check_catalog_write_scope(before,action,data,expected,current)?;
    let mut next=match action {
        "apply_product_workbook"=>{
            let preview=data.get("preview").filter(|value|value.is_object())
                .ok_or("상품 Excel 변경 검토 결과가 없습니다.")?;
            // Reuse the original native reducer's revision and ERROR/HOLD
            // checks. The shared snapshot writer still validates and commits
            // the complete candidate in one optimistic SQLite transaction.
            let result=catalog_clients::execute("apply_product_workbook",
                json!({"state":&before,"preview":preview}))?;
            let mut candidate=result.get("next").filter(|value|value.is_object()).cloned()
                .ok_or("상품 Excel Rust 저장 결과 형식 오류")?;
            let old_by_id:std::collections::HashMap<&str,&Value>=before["products"]
                .as_array().ok_or("상품 목록 오류")?.iter()
                .filter_map(|p|p["id"].as_str().map(|id|(id,p))).collect();
            let at=chrono::Utc::now().to_rfc3339();
            for product in candidate["products"].as_array_mut().ok_or("상품 목록 오류")?{
                if let Some(prior)=product["id"].as_str().and_then(|id|old_by_id.get(id)){
                    if prior.get("catalog")!=product.get("catalog")||prior.get("origin")!=product.get("origin"){
                        return Err("상품 Excel에서 기존 상품군과 출고지를 변경할 수 없습니다.".into());
                    }
                    if prior.get("salesChannelIds")!=product.get("salesChannelIds"){
                        return Err("상품 Excel에서 판매 경로 연결을 변경할 수 없습니다.".into());
                    }
                    record_price_changes(prior,product,&at,"MANUAL_EXCEL")?;
                }else{
                    if product.get("salesChannelIds").is_some(){
                        return Err("상품 Excel에서 판매 경로를 신규 연결할 수 없습니다.".into());
                    }
                    let group=required(product,"catalog")?;
                    if crate::resolve_catalog_group(before,group)?!=group{
                        return Err("등록된 상품군 식별자를 확인하세요.".into());
                    }
                    let origin=product["origin"].as_str().unwrap_or("");
                    if crate::resolve_product_dispatch_location(before,origin)?!=origin{
                        return Err("등록된 출고지 식별자를 확인하세요.".into());
                    }
                }
            }
            candidate
        }
        "set_price"=>{
            let product_id=required(data,"productId")?;
            let variant_id=required(data,"variantId")?;
            let tier=required(data,"tier")?;
            // Null is the explicit "price not registered" state, and is
            // checked by the same Tauri price_set CAS rule.
            let new_price=match data.get("price") {
                Some(Value::Null)=>None,
                Some(v)=>Some(v.as_i64().ok_or("상품 단가 형식 오류")?),
                None=>return Err("새로운 상품 단가가 없습니다.".into()),
            };
            let old_price=match data.get("expected") {
                Some(Value::Null)=>None,
                Some(v)=>Some(v.as_i64().ok_or("기존 상품 단가 형식 오류")?),
                None=>return Err("기존 상품 단가를 확인할 수 없습니다.".into()),
            };
            let mut changed=before.clone();
            apply_product_price(
                &mut changed,product_id,variant_id,tier,new_price,old_price,
            )?;
            changed
        }
        "move_products_to_category"=>{
            apply_category_moves(before,data)?
        }
        "change_product_sales_channels"=>{
            let (candidate,counts)=apply_product_sales_channel_changes(before,data)?;
            channel_result=Some(json!({"changed":counts[0],"unchanged":counts[1],"operation":data["operation"]}));
            candidate
        }
        "change_product_dispatch_location"=>{
            let (candidate,counts)=apply_product_dispatch_location_changes(before,data)?;
            dispatch_result=Some(json!({"changed":counts[0],"unchanged":counts[1],
                "dispatchLocationId":data["dispatchLocationId"]}));
            candidate
        }
        "upsert_product"=>{
            let mut product=data.get("product").filter(|value|value.is_object())
                .cloned().ok_or("상품 상세 입력이 없습니다.")?;
            validate_product_brand_selection(before,&product)?;
            let prior=before["products"].as_array().into_iter().flatten()
                .find(|p|p["id"]==product["id"]).unwrap_or(&Value::Null);
            if product.get("salesChannelIds").is_none(){
                if let Some(ids)=prior.get("salesChannelIds"){product["salesChannelIds"]=ids.clone();}
            }
            validate_product_sales_channels(before,prior,&product)?;
            let at=chrono::Utc::now().to_rfc3339();
            if product["id"].as_str().unwrap_or("").is_empty(){
                product["id"]=json!(unique_id("product")?);
                product["createdAt"]=json!(at);
            }
            let variants=product["variants"].as_array_mut()
                .ok_or("상품 가격 구성이 없습니다.")?;
            if variants.len()!=1 {return Err("한 상품에는 하나의 판매 구성만 등록합니다.".into());}
            if variants[0]["id"].as_str().unwrap_or("").is_empty(){
                variants[0]["id"]=json!(unique_id("variant")?);
            }
            if let Some(prior)=before["products"].as_array().into_iter().flatten()
                .find(|p|p["id"]==product["id"]){
                for variant in product["variants"].as_array_mut().into_iter().flatten(){
                    if let Some(old)=prior["variants"].as_array().into_iter().flatten().find(|v|v["id"]==variant["id"]){
                        for id in &crate::price_tiers::IDS[3..]{
                            if variant.get(*id).is_none(){if let Some(price)=old.get(*id){variant[*id]=price.clone();}}
                        }
                    }
                }
                record_price_changes(prior,&mut product,&at,"MANUAL")?;
            }
            let result=catalog_clients::execute("upsert_product_from_editor",
                json!({"state":&before,"product":product,"updatedAt":at}),
            )?;
            result.get("state").filter(|s|s.is_object()).cloned()
                .ok_or("Rust 상품 저장 결과 형식 오류")?
        }
        "upsert_brand"=>{
            // React RegistrySettings supplies only the four edited fields.
            // Brand normalization, HTTPS evidence, aliases and collisions
            // belong exclusively to the existing Rust catalog_clients rule.
            let editing=data["editing"].as_str().unwrap_or("");
            let id=if editing.is_empty(){
                unique_id("brand")?
            }else{editing.to_owned()};
            let result=catalog_clients::execute("upsert_brand",
                json!({
                    "state":&before,
                    "editing":editing,
                    "id":id,
                    "name":data["name"],
                    "korean":data["korean"],
                    "aliases":data["aliases"],
                    "evidence":data["evidence"],
                }),
            )?;
            result.get("state").filter(|v|v.is_object()).cloned()
                .ok_or("Rust 브랜드 저장 결과 형식 오류")?
        }
        "delete_brand"=>{
            let id=required(data,"brandId")?;
            let result=catalog_clients::execute("delete_brand",
                json!({"state":before,"brandId":id,"expectedProductIds":data["expectedProductIds"]}))?;
            result.get("state").filter(|v|v.is_object()).cloned()
                .ok_or("Rust 브랜드 삭제 결과 형식 오류")?
        }
        "save_alias"=>{
            // The original React AliasManager submits one product id and
            // its first sale-unit variant; the Rust catalog engine owns
            // overlap/model/color/option conflict decisions.
            let mut record=data.get("record").filter(|v|v.is_object())
                .cloned().ok_or("별칭 저장 정보가 없습니다.")?;
            let id=record["id"].as_str().unwrap_or("");
            if id.is_empty(){record["id"]=json!(unique_id("alias")?);}
            let target=required(&record,"productId")?;
            let variant=before["products"].as_array()
                .and_then(|items|items.iter().find(|p|p["id"].as_str()==Some(target)))
                .and_then(|p|p["variants"].as_array())
                .and_then(|vs|vs.first())
                .and_then(|v|v["id"].as_str());
            record["variantId"]=variant.map_or(Value::Null,|id|json!(id));
            record["actor"]=json!(before["settings"]["operatorName"]
                .as_str().filter(|v|!v.trim().is_empty()).unwrap_or(bando_data_access::terminology::UNASSIGNED_ACTOR));
            record["createdAt"]=json!(chrono::Utc::now().to_rfc3339());
            let result=catalog_clients::execute("save_alias",
                json!({"state":&before,"record":record}),
            )?;
            result.get("state").filter(|v|v.is_object()).cloned()
                .ok_or("Rust 별칭 저장 결과 형식 오류")?
        }
        "delete_alias"=>{
            let id=required(data,"aliasId")?;
            let result=catalog_clients::execute("delete_alias",json!({"state":before,"aliasId":id}))?;
            result.get("state").filter(|v|v.is_object()).cloned()
                .ok_or("Rust 별칭 삭제 결과 형식 오류")?
        }
        "change_category" if data["catalogGroup"]==true=>{
            let mut candidate=before.clone();
            let id=data["categoryId"].as_str().unwrap_or("");
            let key=if id.is_empty(){unique_id("catalog")?}else{
                id.strip_prefix("catalog-root:").ok_or("상품군 ID 오류")?.to_owned()
            };
            crate::category_assignment::put_catalog_group(&mut candidate,&key,required(data,"name")?,id.is_empty())?;
            candidate
        }
        "change_category" | "delete_category"=>{
            // React CategoryManager supplies virtual catalog roots in its
            // state. The same roots must be present before native validation,
            // while retaining every existing category and product ID.
            let mut state=before.clone();
            if !state["categories"].is_array(){return Err("운영 카테고리 목록을 확인할 수 없습니다.".into());}
            state["categories"]=json!(crate::catalog_categories(before));
            let payload=if action=="change_category" {
                let category_id=data["categoryId"].as_str().unwrap_or("");
                let id=if category_id.is_empty(){
                    unique_id("category")?
                }else{category_id.to_owned()};
                let new_name=data["newProductCategoryName"].as_str().unwrap_or("").trim();
                let new_id=if new_name.is_empty(){String::new()}else{unique_id("category")?};
                json!({
                    "state":state,
                    "categoryId":id,
                    "newProductCategoryId":new_id,
                    "newProductCategoryName":new_name,
                    "name":required(data,"name")?,
                    "parentId":data.get("parentId").unwrap_or(&Value::Null),
                    "transfer":data.get("transfer")==Some(&Value::Bool(true)),
                    "guardCatalogMove":data.get("guardCatalogMove")==Some(&Value::Bool(true)),
                    "guardError":data.get("guardError").and_then(Value::as_str).unwrap_or(""),
                })
            }else{
                json!({
                    "state":state,
                    "categoryId":required(data,"categoryId")?,
                    "destination":"",
                })
            };
            let result=catalog_clients::execute(action,payload)?;
            let mut candidate=result.get("state").filter(|v|v.is_object()).cloned()
                .ok_or("Rust 카테고리 처리 결과 형식 오류")?;
            // Virtual roots are not independent organization records.
            let required_roots=crate::catalog_roots(&candidate);
            let used:std::collections::HashSet<String>=candidate["categories"].as_array().into_iter().flatten()
                .filter_map(|c|c["parentId"].as_str().map(str::to_owned))
                .chain(candidate["products"].as_array().into_iter().flatten().flat_map(|p|
                    p["categories"].as_array().into_iter().flatten().filter_map(|v|v.as_str().map(str::to_owned))))
                .collect();
            if let Some(cats)=candidate["categories"].as_array_mut(){
                cats.retain(|c|{
                    let id=c["id"].as_str().unwrap_or("");
                    !required_roots.iter().any(|r|r["id"]==c["id"])||used.contains(id)
                        ||before["categories"].as_array().into_iter().flatten().any(|old|old["id"]==c["id"])
                });
                for cat in cats.iter_mut().filter(|c|required_roots.iter().any(|r|r["id"]==c["id"])){
                    // Display-name changes are owned by the business registry,
                    // not by an unrelated category write.
                    if let Some(old)=before["categories"].as_array().into_iter().flatten().find(|old|old["id"]==cat["id"]){
                        cat["name"]=old["name"].clone();
                    }
                }
            }
            candidate
        }
        "archive_product"=>{
            let product_id=required(data,"productId")?;
            let result=catalog_clients::execute("archive_product",
                json!({"state":&before,"productId":product_id,
                       "at":chrono::Utc::now().to_rfc3339()}),
            )?;
            result.get("state").filter(|s|s.is_object()).cloned()
                .ok_or("Rust 상품 삭제 결과 형식 오류")?
        }
        _=>return Err("허용되지 않은 상품관리 저장 명령입니다.".into()),
    };
    if matches!(action,"upsert_product"|"apply_product_workbook"|"change_category"|"delete_category"|"move_products_to_category"){
        crate::category_assignment::materialize_catalog_groups(&mut next);
    }
    next["revision"]=json!(current);
    Ok((next!=*before).then_some(next))
    };
    let mut saved=if action=="apply_product_workbook"{
        crate::storage::update_v2_reviewed_workbook(conn,mutate)
    }else if action=="delete_brand"{
        crate::storage::update_v2_brand_delete(conn,mutate)
    }else if matches!(action,"move_products_to_category"|"change_category"|"delete_category"){
        crate::storage::update_v2_category_change(conn,mutate)
    }else if matches!(action,"change_product_sales_channels"|"change_product_dispatch_location"){
        crate::storage::update_v2_entity_with_color_policy(conn,true,false,mutate)
    }else{
        crate::storage::update_v2_entity_if_changed(conn,true,mutate)
    }?;
    // Result metadata is returned only after commit; never stored in the snapshot.
    if let Some(result)=channel_result{saved["productSalesChannelResult"]=result;}
    if let Some(result)=dispatch_result{saved["productDispatchLocationResult"]=result;}
    Ok(saved)
}


#[cfg(test)]
mod drag_write_replay_tests{
    use super::*;

    fn fixture()->Connection{fixture_on(Connection::open_in_memory().unwrap())}
    fn fixture_on(conn:Connection)->Connection{
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,code TEXT,name TEXT,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT PRIMARY KEY,price_record_id TEXT,color TEXT,wholesale INTEGER,semi INTEGER,retail INTEGER,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,name TEXT NOT NULL,tier TEXT NOT NULL,address TEXT NOT NULL,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE product_index(id TEXT PRIMARY KEY,code TEXT,name TEXT,payload TEXT);").unwrap();
        let root=json!({"revision":7,"settings":{"accounts":[]},"aliases":[],"queue":[],"exports":[],
            "categories":[{"id":"a","name":"이전","parentId":"catalog-root:BANDOSTAND"},
                {"id":"b","name":"대상","parentId":"catalog-root:BANDOSTAND"},
                {"id":"c","name":"폴더","parentId":"catalog-root:BANDOSTAND"}]});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        for (position,id) in ["p1","p2"].into_iter().enumerate(){
            let product=json!({"id":id,"code":id,"name":id,"createdAt":"2026-01-01",
                "updatedAt":"2026-01-01","active":true,"origin":"FACTORY","catalog":"BANDOSTAND",
                "defaultColor":"Black","categories":["a"],"category":"이전"});
            let price=json!({"id":format!("{id}-v"),"color":"Black","source":"MANUAL","url":"",
                "wholesale":1000,"semi":1500,"retail":2000});
            conn.execute("INSERT INTO core_products VALUES (?1,?2,?1,?1,?3)",
                rusqlite::params![id,position as i64,product.to_string()]).unwrap();
            conn.execute("INSERT INTO core_product_prices VALUES (?1,?2,'Black',1000,1500,2000,?3)",
                rusqlite::params![id,price["id"].as_str().unwrap(),price.to_string()]).unwrap();
        }
        conn
    }
    fn count(conn:&Connection)->i64{
        conn.query_row("SELECT total_changes()",[],|row|row.get(0)).unwrap()
    }
    fn request(before:&Value)->Value{
        json!({"expectedRevision":before["revision"],"action":"move_products_to_category","data":{
            "expectedScope":management_scope_token(before,"categories"),
            "changes":before["products"].as_array().unwrap().iter().map(|p|
                json!({"expectedEntity":p,"source":"a","target":"b"})).collect::<Vec<_>>()
        }})
    }
    fn dispatch_fixture()->Connection{
        let conn=fixture();
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|row|row.get(0)).unwrap();
        let mut root:Value=serde_json::from_str(&raw).unwrap();
        root["settings"]["dispatchLocations"]=json!([
            {"id":"FACTORY","name":"Factory","mode":"REQUEST","active":true},
            {"id":"branch","name":"Branch","mode":"DIRECT","active":true},
            {"id":"retired","name":"Retired","mode":"DIRECT","active":false}
        ]);
        root["settings"]["salesChannels"]=json!([{"id":"web","name":"Web","active":true}]);
        root["shipping"]=json!({"groups":[
            {"id":"factory-package","dispatchLocationId":"FACTORY"},
            {"id":"branch-package","dispatchLocationId":"branch"}
        ],"productRules":{},"productHistory":{},"combinations":[]});
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[root.to_string()]).unwrap();
        for id in ["p1","p2"]{
            let raw:String=conn.query_row("SELECT payload FROM core_products WHERE id=?1",[id],|row|row.get(0)).unwrap();
            let mut product:Value=serde_json::from_str(&raw).unwrap();
            product["salesChannelIds"]=json!(["web"]);
            product["shippingGroupIdsByDispatchLocation"]=json!({"FACTORY":"factory-package","branch":"branch-package"});
            conn.execute("UPDATE core_products SET payload=?1 WHERE id=?2",
                rusqlite::params![product.to_string(),id]).unwrap();
        }
        conn
    }
    #[test]
    fn register_product_and_manage_catalog_without_a_business(){
        let mut conn=dispatch_fixture();
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let mut root:Value=serde_json::from_str(&raw).unwrap();
        root["settings"]["businessProfiles"]=json!([]);
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[root.to_string()]).unwrap();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let saved=patch_product_v2(&mut conn,&json!({"expectedRevision":before["revision"],"action":"upsert_product","data":{"product":{
            "name":"독립 신규 상품","catalog":"BANDOSTAND","origin":"FACTORY","categories":["b"],"category":"test-leaf","defaultColor":"","active":true,
            "salesChannelIds":["web"],"variants":[{"retail":12000,"wholesale":null,"semi":null,"color":"","url":"","source":"MANUAL"}]
        }}})).unwrap();
        let product=saved["products"].as_array().unwrap().iter().find(|p|p["name"]=="독립 신규 상품").unwrap().clone();
        assert_eq!(product["salesChannelIds"],json!(["web"]));
        let added=patch_product_v2(&mut conn,&json!({"expectedRevision":saved["revision"],"action":"change_category","data":{
            "catalogGroup":true,"name":"독립 상품군","expectedScope":management_scope_token(&saved,"categories")
        }})).unwrap();
        let group=crate::resolve_catalog_group(&added,"독립 상품군").unwrap();
        let renamed=patch_product_v2(&mut conn,&json!({"expectedRevision":added["revision"],"action":"change_category","data":{
            "catalogGroup":true,"categoryId":crate::category_root_id(&group),"name":"독립 상품군 이름","expectedScope":management_scope_token(&added,"categories")
        }})).unwrap();
        let moved=patch_product_v2(&mut conn,&json!({"expectedRevision":renamed["revision"],"action":"change_category","data":{
            "name":"신규 하위 분류","parentId":crate::category_root_id(&group),
            "expectedScope":management_scope_token(&renamed,"categories")
        }})).unwrap();
        let again=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(again["settings"]["businessProfiles"],json!([]));
        assert_eq!(crate::resolve_catalog_group(&again,"독립 상품군 이름").unwrap(),group);
        assert!(again["products"].as_array().unwrap().contains(&product));
        assert!(again["categories"].as_array().unwrap().iter().any(|c|c["name"]=="신규 하위 분류"));
        assert_eq!(again["orders"],before["orders"]);
        assert_eq!(again["revision"],moved["revision"]);
        let source=json!({"revision":again["revision"],"products":[
            {"row":2,"cells":["","NO-BUSINESS","엑셀 신규 상품","","",group,"FACTORY","","","","","",""]}],
            "options":[{"row":2,"cells":["","NO-BUSINESS","","","","","","8900","",""]}]});
        let preview=preview_unified_product_workbook(&again,&source).unwrap();
        assert_eq!(preview["rows"][0]["status"],"ADD","{preview}");
        let stored=patch_product_v2(&mut conn,&json!({"expectedRevision":again["revision"],"action":"apply_product_workbook","data":{"preview":preview}})).unwrap();
        let xlsx=stored["products"].as_array().unwrap().iter().find(|p|p["name"]=="엑셀 신규 상품").unwrap();
        assert_eq!(xlsx["catalog"],group);
        assert_eq!(xlsx["variants"][0]["retail"],8900);
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap()["products"],stored["products"]);
    }
    fn dispatch_request(target:&str,expected:&str)->Value{
        json!({"expectedRevision":7,"action":"change_product_dispatch_location","data":{
            "dispatchLocationId":target,"products":[
                {"productId":"p1","expectedOrigin":expected},
                {"productId":"p2","expectedOrigin":expected}
            ]
        }})
    }
    #[test]
    fn dispatch_location_batch_keeps_channels_groups_prices_and_explicit_channel_default(){
        let mut conn=dispatch_fixture();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let request=dispatch_request("branch","FACTORY");
        let saved=patch_product_v2(&mut conn,&request).unwrap();
        assert_eq!(saved["revision"],8);
        assert_eq!(saved["productDispatchLocationResult"],json!({"changed":2,"unchanged":0,"dispatchLocationId":"branch"}));
        let persisted=crate::read_v2_snapshot(&conn).unwrap();
        assert!(persisted.get("productDispatchLocationResult").is_none());
        assert_eq!(persisted["shipping"],before["shipping"]);
        for (after,prior) in persisted["products"].as_array().unwrap().iter().zip(before["products"].as_array().unwrap()){
            assert_eq!(after["origin"],"branch");
            for key in ["salesChannelIds","shippingGroupIdsByDispatchLocation","variants","priceHistory","categories","active"]{
                assert_eq!(after[key],prior[key],"{key} changed");
            }
        }
        let committed=count(&conn);
        let replay=patch_product_v2(&mut conn,&request).unwrap();
        assert_eq!(replay["revision"],8);
        assert_eq!(replay["productDispatchLocationResult"]["unchanged"],2);
        assert_eq!(count(&conn),committed);
        let cleared=patch_product_v2(&mut conn,&dispatch_request("","branch")).unwrap();
        assert_eq!(cleared["revision"],9);
        for product in cleared["products"].as_array().unwrap(){
            assert_eq!(product["origin"],"");
            assert_eq!(product["salesChannelIds"],json!(["web"]));
            assert_eq!(product["shippingGroupIdsByDispatchLocation"],json!({"FACTORY":"factory-package","branch":"branch-package"}));
        }
    }
    #[test]
    fn dispatch_location_batch_rolls_back_all_rows_on_stale_invalid_or_duplicate_selection(){
        let mut conn=dispatch_fixture();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let original=count(&conn);
        let valid=dispatch_request("branch","FACTORY");
        let mut stale=valid.clone();
        stale["data"]["products"][1]["expectedOrigin"]=json!("");
        let mut missing=valid.clone();
        missing["data"]["products"][1]["productId"]=json!("absent");
        let mut duplicate=valid.clone();
        duplicate["data"]["products"][1]=duplicate["data"]["products"][0].clone();
        let mut omitted=valid.clone();
        omitted["data"]["products"][1].as_object_mut().unwrap().remove("expectedOrigin");
        for rejected in [stale,missing,duplicate,omitted,dispatch_request("retired","FACTORY"),dispatch_request("missing","FACTORY")]{
            assert!(patch_product_v2(&mut conn,&rejected).is_err());
            assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
            assert_eq!(count(&conn),original);
        }
    }
    #[test]
    fn optional_price_table_cell_save_reaches_native_reception_quote(){
        struct TestDb(std::path::PathBuf);
        impl Drop for TestDb{fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
        let db=TestDb(std::env::temp_dir().join(format!("asterism-price-table-{}-{}.sqlite",
            std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())));
        let mut conn=fixture_on(Connection::open(&db.0).unwrap());
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let mut root:Value=serde_json::from_str(&raw).unwrap();
        root["settings"]["dispatchLocations"]=json!([
            {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true,"fulfillmentMethods":["PARCEL","QUICK"]},
            {"id":"STORE","name":"매장","mode":"DIRECT","active":true,"fulfillmentMethods":["PARCEL"]}
        ]);
        root["settings"]["salesChannels"]=json!([{"id":"agency","name":"대리발송","active":true,
            "intakeSources":["kakao"],"defaultDispatchLocationId":"FACTORY",
            "policy":{"version":2,"transactionType":"B2B","orderType":"AGENCY",
                "fulfillmentMethods":["PARCEL","QUICK"],"sender":"RECOGNIZED_CLIENT",
                "pricing":{"kind":"REGISTERED_TIER","tierId":"wholesale"},"freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}}]);
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[root.to_string()]).unwrap();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let cell=|state:&Value,price:Value,expected:Value|json!({"expectedRevision":state["revision"],
            "action":"set_price","data":{"productId":"p1","variantId":"p1-v","tier":"price4",
                "price":price,"expected":expected}});
        assert!(patch_product_v2(&mut conn,&cell(&before,json!(2400),Value::Null)).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
        let mut tiers=crate::price_tiers::slots(&before["settings"]);
        tiers[3]["active"]=json!(true);
        tiers[3]["name"]=json!("특별 판매가");
        let active=crate::patch_settings_v2(&mut conn,true,&json!({"priceTiers":tiers}),
            &json!({"priceTiers":before["settings"]["priceTiers"]})).unwrap();
        // A real registered customer and the same native selected-product
        // reception quote feed the exact issue query used by the review panel.
        // The data-access test does not claim to drive the egui price editor.
        let client=json!({"id":"test-client","name":"합성 거래처","address":"서울특별시 중구 세종대로 1",
            "phone":"02-1234-5678","tier":"price4","active":true,"payment":"PREPAID","overrides":{}});
        let active=crate::client_commands::mutate_client_checked_v2(&mut conn,&Value::Null,"upsert_client",&client).unwrap();
        let order=json!({"id":"o","orderType":"AGENCY","clientId":"test-client","salesChannelId":"agency","salesChannelSelection":"MANUAL",
            "recipients":[{"id":"r","name":"합성 수취인","dispatchOrigin":"FACTORY","quickDelivery":true,
                "fulfillmentMethod":"QUICK","freightCode":"010","shippingCharges":{"FACTORY":3500},
                "items":[{"id":"i","name":"p1","productId":"p1","variantId":"p1-v","quantity":2,"quantityConfirmed":true}]}]});
        let quote=|s:&Value,tier:&str|{
            let mut current=s["clients"].as_array().unwrap().iter().find(|c|c["id"]=="test-client").unwrap().clone();
            // wholesale is a counterfactual tier control; price4 is the
            // actual persisted client configuration.
            current["tier"]=json!(tier);
            crate::rules::execute("calculate_reception_quote",json!({
                "state":s,"order":&order,"client":current})).unwrap()
        };
        let unit=|s:&Value,tier:&str|quote(s,tier)["order"]["recipients"][0]["items"][0]["unitPrice"].clone();
        let price_issues=|s:&Value,tier:&str|{
            let quoted=quote(s,tier);
            let issues=crate::rules::execute("order_issues_with_actions",json!({"order":quoted["order"],"state":s})).unwrap();
            issues["issues"].as_array().unwrap().iter().filter(|issue|issue["kind"]=="PRICE").cloned().collect::<Vec<_>>()
        };
        let missing=|s:&Value|{
            let issues=price_issues(s,"price4");
            assert_eq!(issues.len(),1,"missing applied tier must produce exactly one message");
            assert_eq!(issues[0]["recipientId"],"r");assert_eq!(issues[0]["itemId"],"i");
            assert_eq!(issues[0]["severity"],"ACTION");assert_eq!(issues[0]["blockingStage"],1);
            assert_eq!(issues[0]["title"],"판매가를 등록하세요");
            assert!(price_issues(s,"wholesale").is_empty());
        };
        assert!(unit(&active,"price4").is_null());
        assert_eq!(unit(&active,"wholesale"),1000);
        missing(&active);
        // The review card's "단가 입력" destination reaches this exact
        // native edit command. Price override is order-local and clearing it
        // must restore the missing-price issue, without changing the tariff.
        let original=quote(&active,"price4")["order"].clone();
        let model=json!({"rows":original["recipients"],"blocks":[],"assignments":{}});
        let edit=|model:&Value,value:Value,item:&str|crate::rules::execute("apply_manual_classification",
            json!({"action":"set_manual_unit_price","order":original,"model":model,
                "cell":{"recipientId":"r","itemId":item,"field":"unitPrice"},"value":value}));
        assert!(edit(&model,json!(-1),"i").is_err());
        assert!(edit(&model,json!(2200),"wrong").is_err());
        let edited=edit(&model,json!(2200),"i").unwrap()["model"].clone();
        let quote_edited=|model:&Value|{
            let mut next=original.clone();next["recipients"]=model["rows"].clone();
            let client=active["clients"].as_array().unwrap().iter().find(|c|c["id"]=="test-client").unwrap();
            crate::rules::execute("calculate_reception_quote",json!({"state":active,"order":next,"client":client})).unwrap()
        };
        let manual=quote_edited(&edited);
        assert_eq!(manual["order"]["recipients"][0]["items"][0]["unitPrice"],2200);
        assert_eq!(manual["totals"]["total"],7900);
        let review=|q:&Value|crate::rules::execute("order_issues_with_actions",json!({"order":q["order"],"state":active})).unwrap();
        assert!(!review(&manual)["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="PRICE"));
        let reset=edit(&edited,Value::Null,"i").unwrap()["model"].clone();
        let restored=quote_edited(&reset);
        assert!(restored["order"]["recipients"][0]["items"][0]["unitPrice"].is_null());
        assert!(review(&restored)["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="PRICE"&&i["itemId"]=="i"));
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),active);
        let saved=patch_product_v2(&mut conn,&cell(&active,json!(2400),Value::Null)).unwrap();
        drop(conn);
        let mut conn=Connection::open(&db.0).unwrap();
        let persisted=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(persisted,saved);
        assert_eq!(unit(&persisted,"price4"),2400);
        assert!(price_issues(&persisted,"price4").is_empty());
        assert_eq!(quote(&persisted,"price4")["totals"]["subtotal"],4800);
        assert_eq!(quote(&persisted,"price4")["totals"]["total"],8300);
        assert_eq!(unit(&persisted,"wholesale"),1000);
        assert_eq!(persisted["products"][0]["priceHistory"][0]["field"],"p1-v.price4");
        assert_eq!(persisted["products"][0]["priceHistory"][0]["after"],2400);
        assert!(patch_product_v2(&mut conn,&cell(&persisted,json!(2600),Value::Null)).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),persisted);
        let changed=patch_product_v2(&mut conn,&cell(&persisted,json!(2600),json!(2400))).unwrap();
        assert_eq!(quote(&changed,"price4")["totals"]["total"],8700);
        assert!(price_issues(&changed,"price4").is_empty());
        let cleared=patch_product_v2(&mut conn,&cell(&changed,Value::Null,json!(2600))).unwrap();
        drop(conn);
        let conn=Connection::open(&db.0).unwrap();
        let reopened=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(reopened,cleared);
        assert!(unit(&reopened,"price4").is_null());
        missing(&reopened);
        assert_eq!(unit(&reopened,"wholesale"),1000);
        assert_eq!(reopened["products"][0]["priceHistory"].as_array().unwrap().len(),3);
        assert_eq!(reopened["products"][1],before["products"][1]);
        assert_eq!(reopened["orders"],before["orders"]);
    }
    #[test]
    fn dispatch_location_and_sales_channel_batches_do_not_erase_each_other(){
        let mut conn=dispatch_fixture();
        let remove=json!({"expectedRevision":7,"action":"change_product_sales_channels","data":{
            "salesChannelId":"web","operation":"remove",
            "products":[{"productId":"p2","expectedLinked":true}]
        }});
        let first=patch_product_v2(&mut conn,&remove).unwrap();
        assert_eq!(first["revision"],8);
        let second=patch_product_v2(&mut conn,&dispatch_request("branch","FACTORY")).unwrap();
        assert_eq!(second["revision"],9);
        assert_eq!(second["products"][0]["salesChannelIds"],json!(["web"]));
        assert_eq!(second["products"][1]["salesChannelIds"],json!([]));
        assert!(second["products"].as_array().unwrap().iter().all(|p|p["origin"]=="branch"));
    }
    #[test]
    fn archived_product_disappears_from_new_recognition_but_retains_old_order(){
        struct TestDb(std::path::PathBuf);
        impl Drop for TestDb{fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
        let db=TestDb(std::env::temp_dir().join(format!("asterism-archive-recognition-{}-{}.sqlite",
            std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())));
        let mut conn=fixture_on(Connection::open(&db.0).unwrap());
        for (id,code,name) in [("p1","709","709 / 타공 상판"),("p2","GT-1","GT-1 / 기타 스탠드")]{
            let raw:String=conn.query_row("SELECT payload FROM core_products WHERE id=?1",[id],|r|r.get(0)).unwrap();
            let mut product:Value=serde_json::from_str(&raw).unwrap();
            product["code"]=json!(code);
            product["name"]=json!(name);
            conn.execute("UPDATE core_products SET code=?1,name=?2,payload=?3 WHERE id=?4",
                rusqlite::params![code,name,product.to_string(),id]).unwrap();
        }
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let mut root:Value=serde_json::from_str(&raw).unwrap();
        root["aliases"]=json!([{"id":"a1","text":"가상타공","productId":"p1"},
            {"id":"a2","text":"가상기타","productId":"p2"}]);
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[root.to_string()]).unwrap();
        // Historical fixture: preserve original IDs and prices, not a second live catalog copy.
        conn.execute("INSERT INTO core_orders VALUES ('old-order',0,?1)",[json!({"id":"old-order",
            "confirmedAt":"2026-12-10T10:00:00+09:00","pricesLocked":true,"status":"CONFIRMED"}).to_string()]).unwrap();
        conn.execute("INSERT INTO core_recipients VALUES ('old-recipient','old-order',0,?1)",
            [json!({"id":"old-recipient","name":"가상 수취인"}).to_string()]).unwrap();
        conn.execute("INSERT INTO core_items VALUES ('old-item','old-recipient',0,?1)",
            [json!({"id":"old-item","productId":"p1","variantId":"p1-v","name":"709 / 타공 상판",
                "quantity":2,"unitPrice":1000}).to_string()]).unwrap();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let recognize=|state:&Value,line:&str|crate::recognition::execute("analyze_order",json!({
            "state":state,"raw":format!("수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n{line}")
        })).unwrap();
        let match_model=|state:&Value,text:&str|crate::recognition::execute("match_products",
            json!({"state":state,"text":text})).unwrap();
        let item=|result:&Value|result["recipients"][0]["items"][0].clone();
        let recognized=item(&recognize(&before,"709 블랙 2개"));
        assert_eq!(recognized["productId"],"p1","{recognized}");
        assert_eq!(recognized["variantId"],"p1-v");
        assert_eq!(recognized["quantity"],2);
        assert_eq!(match_model(&before,"가상타공")["productId"],"p1");
        let other=item(&recognize(&before,"GT-1 블랙 3개"));
        assert_eq!(other["productId"],"p2","{other}");
        let result=patch_product_v2(&mut conn,&json!({"expectedRevision":before["revision"],
            "action":"archive_product","data":{"productId":"p1","expectedEntity":before["products"][0]}})).unwrap();
        drop(conn);
        let conn=Connection::open(&db.0).unwrap();
        let saved=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(saved,result);
        assert_eq!(saved["orders"],before["orders"]);
        assert_eq!(saved["orders"][0]["recipients"][0]["items"][0]["unitPrice"],1000);
        assert!(saved["products"][0]["deletedAt"].as_str().is_some());
        assert_eq!(saved["products"][0]["variants"],before["products"][0]["variants"]);
        assert_eq!(saved["products"][1],before["products"][1]);
        assert_eq!(saved["aliases"],json!([{"id":"a2","text":"가상기타","productId":"p2"}]));
        for raw in ["709 블랙 2개","가상타공 2개"]{
            let result=recognize(&saved,raw);
            for row in result["recipients"].as_array().unwrap(){
                for item in row["items"].as_array().unwrap(){
                    assert!(item["productId"].is_null(),"archived item resolved: {item}");
                    assert!(!item["productCandidates"].as_array().into_iter().flatten().any(|c|c["productId"]=="p1"));
                }
            }
            let matches=match_model(&saved,raw);
            assert!(matches["productId"].is_null(),"{matches}");
            assert!(!matches["match"]["productIds"].as_array().unwrap().contains(&json!("p1")));
        }
        let retained=item(&recognize(&saved,"GT-1 블랙 3개"));
        for key in ["productId","variantId","quantity"]{assert_eq!(retained[key],other[key]);}
        assert_eq!(match_model(&saved,"가상기타")["productId"],"p2");
    }
    #[test]
    fn archive_product_detaches_model_group_atomically_in_sqlite(){
        let mut conn=fixture();
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|row|row.get(0)).unwrap();
        let mut root:Value=serde_json::from_str(&raw).unwrap();
        root["settings"]["colorGuidanceGroups"]=json!({
            "g":{"name":"Family","productIds":["p1","p2","p3"],"representativeProductId":"p1"}
        });
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[root.to_string()]).unwrap();
        let mut product:Value=serde_json::from_str(&conn.query_row("SELECT payload FROM core_products WHERE id='p2'",[],|row|row.get::<_,String>(0)).unwrap()).unwrap();
        product["id"]=json!("p3");product["code"]=json!("p3");product["name"]=json!("p3");
        let mut price:Value=serde_json::from_str(&conn.query_row("SELECT payload FROM core_product_prices WHERE product_id='p2'",[],|row|row.get::<_,String>(0)).unwrap()).unwrap();
        price["id"]=json!("p3-v");
        conn.execute("INSERT INTO core_products VALUES ('p3',2,'p3','p3',?1)",[product.to_string()]).unwrap();
        conn.execute("INSERT INTO core_product_prices VALUES ('p3','p3-v','Black',1000,1500,2000,?1)",[price.to_string()]).unwrap();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let request=|state:&Value,id:&str|json!({"expectedRevision":state["revision"],"action":"archive_product","data":{
            "productId":id,"expectedEntity":state["products"].as_array().unwrap().iter().find(|p|p["id"]==id).unwrap()
        }});
        assert!(patch_product_v2(&mut conn,&request(&before,"p1")).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
        let saved=patch_product_v2(&mut conn,&request(&before,"p3")).unwrap();
        let persisted=crate::read_v2_snapshot(&conn).unwrap();
        assert_eq!(persisted,saved);
        assert_eq!(persisted["settings"]["colorGuidanceGroups"]["g"]["productIds"],json!(["p1","p2"]));
        let archived=persisted["products"].as_array().unwrap().iter().find(|p|p["id"]=="p3").unwrap();
        assert!(archived["deletedAt"].as_str().is_some());
        assert_eq!(archived["variants"],before["products"][2]["variants"]);
        assert!(patch_product_v2(&mut conn,&request(&persisted,"p2")).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),persisted);
    }
    #[test]
    fn product_drag_batch_replay_and_duplicate_member_do_not_write_twice(){
        let mut conn=fixture();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let initial=count(&conn);
        let good=request(&before);
        let mut duplicate=good.clone();
        duplicate["data"]["changes"][1]=duplicate["data"]["changes"][0].clone();
        assert!(patch_product_v2(&mut conn,&duplicate).is_err());
        assert_eq!(count(&conn),initial);
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),before);
        let mut invalid=good.clone();
        invalid["data"]["changes"][1]["target"]=json!("missing");
        assert!(patch_product_v2(&mut conn,&invalid).is_err());
        assert_eq!(count(&conn),initial);
        let saved=patch_product_v2(&mut conn,&good).unwrap();
        assert_eq!(saved["revision"],8);
        for (index,product) in saved["products"].as_array().unwrap().iter().enumerate(){
            assert_eq!(product["categories"],json!(["b"]));
            assert_eq!(product["variants"],before["products"][index]["variants"]);
        }
        let committed=count(&conn);
        assert!(committed>initial);
        for replay in [good.clone(),{
            let mut refreshed=good.clone();
            refreshed["expectedRevision"]=saved["revision"].clone();
            refreshed["data"]["expectedScope"]=json!(management_scope_token(&saved,"categories"));
            refreshed
        }]{
            assert!(patch_product_v2(&mut conn,&replay).is_err());
            assert_eq!(count(&conn),committed);
            assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),saved);
        }
    }
    #[test]
    fn folder_drag_confirmation_replay_does_not_create_second_child(){
        let mut conn=fixture();
        let before=crate::read_v2_snapshot(&conn).unwrap();
        let move_request=json!({"expectedRevision":7,"action":"change_category","data":{
            "categoryId":"c","name":"폴더","parentId":"a","transfer":false,
            "guardCatalogMove":true,"newProductCategoryName":"기존 상품",
            "expectedScope":management_scope_token(&before,"categories")
        }});
        let saved=patch_product_v2(&mut conn,&move_request).unwrap();
        assert_eq!(saved["revision"],8);
        let categories=saved["categories"].as_array().unwrap();
        assert_eq!(categories.iter().filter(|c|c["parentId"]=="a"&&c["name"]=="기존 상품").count(),1);
        assert_eq!(categories.iter().filter(|c|c["id"]=="c"&&c["parentId"]=="a").count(),1);
        let committed=count(&conn);
        assert!(patch_product_v2(&mut conn,&move_request).is_err());
        assert_eq!(count(&conn),committed);
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),saved);
    }
}

#[cfg(test)]
mod management_scope_cas_tests{
    use super::*;
    #[test]
    fn borrowed_model_group_validation_matches_existing_dispatch(){
        for state in [
            json!({"products":[],"settings":{"colorGuidanceGroups":{}}}),
            json!({"products":[],"settings":{"colorGuidanceGroups":{"g":{"name":"","productIds":[]}}}}),
            json!({"products":[],"settings":{"colorGuidanceGroups":{"g":{"name":"그룹","productIds":["a","b"],"representativeProductId":"a"}}}}),
        ]{
            let native=validate_native_model_groups(&state);
            let dispatched=catalog_clients::execute("validate_model_groups",json!({"state":&state})).map(|_|());
            assert_eq!(native,dispatched);
        }
    }

    #[test]
    fn category_batch_move_is_all_or_nothing_and_keeps_prices(){
        let product=|id:&str|json!({"id":id,"code":id,"name":id,
            "createdAt":"2026-01-01","updatedAt":"2026-01-01","active":true,
            "origin":"FACTORY","catalog":"BANDOSTAND","defaultColor":"Black",
            "categories":["a"],"category":"이전","variants":[
                {"id":format!("{id}-v"),"color":"Black","source":"MANUAL","url":"",
                "wholesale":1000,"semi":1500,"retail":2000} ]});
        let p1=product("p1");let p2=product("p2");
        let before=json!({"revision":7,"categories":[
            {"id":"a","name":"이전","parentId":"catalog-root:BANDOSTAND"},
            {"id":"b","name":"대상","parentId":"catalog-root:BANDOSTAND"}
        ],"products":[p1,p2]});
        let change=|product:&Value|json!({"expectedEntity":product,"source":"a","target":"b"});
        let good=json!({"changes":[change(&before["products"][0]),change(&before["products"][1])]});
        let after=apply_category_moves(&before,&good).unwrap();
        for i in 0..2{
            assert_eq!(after["products"][i]["categories"],json!(["b"]));
            assert_eq!(after["products"][i]["variants"],before["products"][i]["variants"]);
        }
        let mut bad=good.clone();
        bad["changes"][1]["expectedEntity"]["name"]=json!("stale");
        assert!(apply_category_moves(&before,&bad).is_err());
        assert_eq!(before["products"][0]["categories"],json!(["a"]));
        let mut bad=good.clone();
        bad["changes"][1]["target"]=json!("missing");
        assert!(apply_category_moves(&before,&bad).is_err());
        let mut bad=good.clone();
        bad["changes"][1]=bad["changes"][0].clone();
        assert!(apply_category_moves(&before,&bad).is_err());
    }

    #[test]
    fn category_move_preserves_independent_memberships_and_all_non_category_fields(){
        let before=json!({"revision":1,"categories":[
            {"id":"a","name":"A","parentId":"catalog-root:BANDOSTAND"},
            {"id":"a1","name":"A1","parentId":"a"},
            {"id":"b","name":"B","parentId":"catalog-root:BANDOSTAND"},
            {"id":"c","name":"C","parentId":"catalog-root:BANDOSTAND"},
            {"id":"x","name":"X","parentId":"catalog-root:BANDOMALL"}
        ],"products":[{"id":"p","catalog":"BANDOSTAND","modelKey":"unchanged","name":"상품",
            "categories":["a","a1","c"],"category":"C","defaultColor":"검정",
            "variants":[{"id":"v","color":"검정","retail":2000}],"priceHistory":[{"at":"old"}]},
            {"id":"other","defaultColor":"검정"}],"orders":[{"id":"o","price":5000}]});
        let original=&before["products"][0];
        let request=|target:&str|json!({"changes":[{"expectedEntity":original,"source":"a1","target":target}]});
        let after=apply_category_moves(&before,&request("b")).unwrap();
        let mut expected=before.clone();
        expected["products"][0]["categories"]=json!(["b","c"]);
        expected["products"][0]["category"]=json!("반도스탠드 > C");
        expected["products"][0]["updatedAt"]=after["products"][0]["updatedAt"].clone();
        assert_eq!(after,expected);
        assert!(apply_category_moves(&before,&request("x")).is_err());
        assert!(apply_category_moves(&before,&request("a")).is_err());
        let dedup=apply_category_moves(&before,&request("c")).unwrap();
        assert_eq!(dedup["products"][0]["categories"],json!(["c"]));
    }
    #[test]
    fn management_scopes_ignore_unrelated_order_revision_and_prices(){
        let old=json!({"revision":1,"orders":[],"clients":[],
            "categories":[{"id":"c","name":"분류"}],
            "shipping":{"groups":[{"id":"g","name":"그룹"}]},
            "products":[{"id":"p","category":"c","shippingGroupId":"g","origin":"FACTORY",
                "variants":[{"id":"v","wholesale":1000}]}]});
        let cat=management_scope_token(&old,"categories");
        let freight=management_scope_token(&old,"shipping");
        let mut new=old.clone();
        new["revision"]=json!(7);
        new["orders"]=json!([{"id":"o"}]);
        new["clients"]=json!([{"id":"dealer"}]);
        new["products"][0]["variants"][0]["wholesale"]=json!(2000);
        assert_eq!(management_scope_token(&new,"categories"),cat);
        assert_eq!(management_scope_token(&new,"shipping"),freight);
        new["products"][0]["shippingGroupId"]=json!("g2");
        assert_ne!(management_scope_token(&new,"shipping"),freight);
        assert_eq!(management_scope_token(&new,"categories"),cat);
        new["products"][0]["category"]=json!("c2");
        assert_ne!(management_scope_token(&new,"categories"),cat);
    }
    #[test]
    fn alias_delete_checks_original_entity_not_unrelated_revision(){
        let alias=json!({"id":"a","text":"709","productId":"p"});
        let state=json!({"aliases":[alias.clone()]});
        let request=json!({"aliasId":"a","expectedEntity":alias});
        assert!(check_catalog_write_scope(&state,"delete_alias",&request,1,2).is_ok());
        assert!(check_catalog_write_scope(&state,"delete_alias",&json!({"aliasId":"a"}),2,2).is_err());
        let changed=json!({"aliases":[{"id":"a","text":"other","productId":"p"}]});
        assert!(check_catalog_write_scope(&changed,"delete_alias",&request,2,2).is_err());
    }
    #[test]
    fn brand_delete_rejects_stale_product_editor_relink(){
        let state=json!({"brands":[{"id":"current"}],"products":[{"id":"p","brandId":null}]});
        assert!(validate_product_brand_selection(&state,&json!({"id":"p","brandId":"deleted"})).is_err());
        assert!(validate_product_brand_selection(&state,&json!({"id":"p","brandId":"current"})).is_ok());
        assert!(validate_product_brand_selection(&state,&json!({"id":"p","brandId":null})).is_ok());
    }
    #[test]
    fn brand_delete_requires_original_entity_and_rejects_stale_edits(){
        let brand=json!({"id":"b","name":"BANDO"});
        let state=json!({"brands":[brand.clone()]});
        let request=json!({"brandId":"b","expectedEntity":brand});
        assert!(check_catalog_write_scope(&state,"delete_brand",&request,1,2).is_ok());
        assert!(check_catalog_write_scope(&state,"delete_brand",&json!({"brandId":"b"}),2,2).is_err());
        let changed=json!({"brands":[{"id":"b","name":"changed"}]});
        assert!(check_catalog_write_scope(&changed,"delete_brand",&request,2,2).is_err());
        assert!(check_catalog_write_scope(&json!({"brands":[]}),"delete_brand",&request,2,2).is_err());
    }
    #[test]
    fn target_entity_cas_and_bulk_review_have_different_scope(){
        let original=json!({"id":"p","name":"원본"});
        let before=json!({"revision":12,"products":[original,{"id":"other"}]});
        let request=json!({"product":{"id":"p","name":"수정"},"expectedEntity":original});
        assert!(check_catalog_write_scope(&before,"upsert_product",&request,1,12).is_ok());
        assert!(check_catalog_write_scope(&before,"set_price",&json!({}),1,12).is_ok());
        let mut changed=before.clone();
        changed["products"][0]["name"]=json!("외부 변경");
        assert!(check_catalog_write_scope(&changed,"upsert_product",&request,1,12).is_err());
        assert!(check_catalog_write_scope(&before,"apply_product_workbook",&json!({}),1,12).is_err());
    }
}

#[cfg(test)]
mod price_history_tests{
    use super::*;

    fn product()->Value{
        json!({"id":"p1","variants":[{"id":"v1","wholesale":1000,
            "semi":null,"retail":3000}],"priceHistory":[{
                "at":"old","field":"v1.retail","before":2000,"after":3000,
                "source":"MANUAL"}]})
    }

    #[test]
    fn detail_and_workbook_commit_use_actual_changes_and_preserve_history(){
        for source in ["MANUAL","MANUAL_EXCEL"]{
            let before=product();
            let mut after=before.clone();
            after["variants"][0]["wholesale"]=json!(1200);
            after["variants"][0]["semi"]=json!(2000);
            after["variants"][0]["retail"]=Value::Null;
            // Simulate an untrusted draft or a workbook preview record.
            after["priceHistory"]=json!([{"field":"preview"}]);
            record_price_changes(&before,&mut after,"now",source).unwrap();
            let history=after["priceHistory"].as_array().unwrap();
            assert_eq!(history.len(),4);
            assert_eq!(history[0],before["priceHistory"][0]);
            assert_eq!(history[1],json!({"at":"now","field":"v1.wholesale",
                "before":1000,"after":1200,"source":source}));
            assert_eq!(history[2]["before"],Value::Null);
            assert_eq!(history[3]["after"],Value::Null);
            let prior=after.clone();
            record_price_changes(&prior,&mut after,"later",source).unwrap();
            assert_eq!(after["priceHistory"],prior["priceHistory"]);
        }
    }

    #[test]
    fn cell_save_records_once_and_rejects_stale_price_without_history(){
        let mut state=json!({"products":[product()]});
        apply_product_price(&mut state,"p1","v1","wholesale",Some(1200),Some(1000)).unwrap();
        let saved=state.clone();
        let history=state["products"][0]["priceHistory"].as_array().unwrap();
        assert_eq!(history.len(),2);
        assert_eq!(history[1]["field"],"v1.wholesale");
        assert_eq!(history[1]["before"],1000);
        assert_eq!(history[1]["after"],1200);
        assert!(history[1]["at"].as_str().is_some_and(|at|!at.is_empty()));
        assert!(apply_product_price(&mut state,"p1","v1","wholesale",Some(1400),Some(1000)).is_err());
        assert_eq!(state,saved);
        apply_product_price(&mut state,"p1","v1","wholesale",Some(1200),Some(1200)).unwrap();
        assert_eq!(state,saved);
        apply_product_price(&mut state,"p1","v1","wholesale",Some(1000),Some(1200)).unwrap();
        assert_eq!(state["products"][0]["priceHistory"].as_array().unwrap().len(),3);
    }

    #[test]
    fn unchanged_missing_price_and_metadata_edits_do_not_create_history(){
        let before=json!({"id":"p","variants":[{"id":"v","retail":null}]});
        let mut after=json!({"id":"p","name":"edited","variants":[{"id":"v"}]});
        record_price_changes(&before,&mut after,"now","MANUAL").unwrap();
        assert!(after.get("priceHistory").is_none());
    }
}
