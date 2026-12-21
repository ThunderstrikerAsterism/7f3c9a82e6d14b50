//! Native settings CAS service used by both Tauri and egui.
//! No UI-provided snapshot is accepted: every write reads the authoritative
//! business state and the shared v2 SQLite writer checks revision in its
//! transaction. Per-field CAS preserves unrelated settings edits.

use rusqlite::Connection;
use std::collections::HashSet;
use serde_json::{Map,Value};
use crate::rules::{catalog_membership::LEGACY_GROUPS,sales_channel_policy::{legacy_intake_id,legacy_scoped_intake_id}};

/// Keep optional official evidence bound to the exact persisted address/postcode.
/// A manual change must not leave a previous address's postal code or evidence.
pub fn reconcile_sender_address_metadata(settings:&mut Value,changes:&Map<String,Value>,prior_address:&Value)->Result<(),String>{
    if !["senderAddress","senderPostcode","senderOfficialAddress"].iter().any(|key|changes.contains_key(*key)){
        return Ok(());
    }
    if changes.contains_key("senderAddress")&&settings["senderAddress"]!=*prior_address&&!changes.contains_key("senderPostcode"){
        settings["senderPostcode"]=Value::String(String::new());
    }
    let info=settings.get("senderOfficialAddress").filter(|v|!v.is_null());
    if let Some(info)=info{
        let code=settings["senderPostcode"].as_str().unwrap_or("");
        let address=settings["senderAddress"].as_str().unwrap_or("");
        let valid=crate::rules::sender_profile::official_address_bound(info,address,code);
        if !valid{
            if changes.get("senderOfficialAddress").is_some_and(|v|!v.is_null()){
                return Err("공식 주소 정보와 현재 주소 또는 우편번호가 일치하지 않습니다.".into());
            }
            settings.as_object_mut().ok_or("설정 데이터 오류")?.remove("senderOfficialAddress");
        }
    }
    Ok(())
}


pub fn sender_reference_counts(settings:&Value,id:&str)->[usize;3]{
    let count=|key:&str|settings[key].as_array().into_iter().flatten()
        .filter(|row|row["senderId"].as_str()==Some(id)).count();
    // Retain the six/three-slot compatibility shapes used by existing clients;
    // historical outlet sender fields are not live assignments.
    [count("businessProfiles"),count("salesChannels"),0]
}
pub use crate::rules::sender_profile::{legacy_sender,project_legacy_sender};
/// The before-image is authoritative. An explicit order selection is not a
/// settings reference and must not be deleted or silently disabled by a master edit.
pub fn validate_sender_transition(before:&Value,after:&Value,orders:&Value)->Result<(),String>{
    if before["senderProfiles"]!=after["senderProfiles"]{
        crate::rules::sender_profile::validate_legacy_sender_link(after)?;
    }
    // Only a newly selected business default must be active. Existing
    // unchanged references are not reinterpreted by unrelated edits.
    for business in after["businessProfiles"].as_array().into_iter().flatten(){
        let Some(id)=business["senderId"].as_str().filter(|id|!id.is_empty())else{continue;};
        let unchanged=before["businessProfiles"].as_array().into_iter().flatten()
            .any(|old|old["id"]==business["id"]&&old["senderId"].as_str()==Some(id));
        if !unchanged&&!after["senderProfiles"].as_array().into_iter().flatten()
            .any(|sender|sender["id"].as_str()==Some(id)&&sender["active"]!=false){
            return Err("사용 중인 기본 송하인을 선택하세요.".into());
        }
    }
    if let Some(old)=legacy_sender(before){
        if legacy_sender(after).is_none_or(|row|row["id"]!=old["id"]){
            return Err("기존 기본 송하인 연결은 유지해야 합니다.".into());
        }
    }
    let Some(old_rows)=before["senderProfiles"].as_array()else{return Ok(());};
    let next=after["senderProfiles"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    for old in old_rows{
        let Some(id)=old["id"].as_str().filter(|id|!id.is_empty())else{continue;};
        let replacement=next.iter().find(|row|row["id"].as_str()==Some(id));
        let removed=replacement.is_none();
        let disabled=old["active"]!=false&&replacement.is_some_and(|row|row["active"]==false);
        if !removed&&!disabled{continue;}
        if sender_reference_counts(after,id).iter().any(|n|*n>0){
            return Err("사업자 또는 판매 경로에서 사용 중인 송하인은 삭제하거나 사용을 중지할 수 없습니다.".into());
        }
        let explicit=|row:&Value|row["senderId"].as_str()==Some(id);
        if orders.as_array().into_iter().flatten().any(|order|explicit(order)||
            order["recipients"].as_array().into_iter().flatten().any(explicit)){
            return Err("기존 주문에 직접 지정된 송하인은 삭제하거나 사용 중지할 수 없습니다.".into());
        }
    }
    Ok(())
}

/// Location capabilities only. The existing DIRECT/REQUEST and quickDelivery
/// execution contracts are deliberately independent of these choices.
pub use crate::rules::sales_channel_policy::FULFILLMENT_METHODS as DISPATCH_FULFILLMENT_METHODS;

/// Missing is valid only for an existing unconfigured location. An explicit
/// empty list, null, non-string, unknown code or duplicate is never valid.
pub fn validate_dispatch_fulfillment(row:&Value,required:bool)->Result<(),String>{
    let Some(value)=row.get("fulfillmentMethods") else{
        return if required{Err("상품 인계 방식을 하나 이상 선택하세요.".into())}else{Ok(())};
    };
    let methods=value.as_array().ok_or("상품 인계 방식 목록 형식 오류")?;
    if methods.is_empty(){return Err("상품 인계 방식을 하나 이상 선택하세요.".into());}
    let mut seen=std::collections::HashSet::new();
    for method in methods{
        let code=method.as_str().ok_or("상품 인계 방식 코드 형식 오류")?;
        if crate::rules::sales_channel_policy::fulfillment_label(code).is_none(){
            return Err("등록되지 않은 상품 인계 방식입니다.".into());
        }
        if !seen.insert(code){return Err("상품 인계 방식이 중복되었습니다.".into());}
    }
    Ok(())
}

/// A declared location capability, not an inferred delivery mode.
pub use crate::rules::sales_channel_policy::dispatch_supports_fulfillment;

/// Independent business, sender and sales-channel registries. Existing settings
/// without these keys are valid; no legacy company identity is inferred.
/// SC-05: a configured channel must resolve its selected master records.
pub fn validate_channel_policy_refs(settings:&Value,row:&Value)->Result<(),String>{
    use crate::rules::sales_channel_policy::{read_channel_policy,uses_interview_intake,ChannelPolicy,SenderPolicy,PricingPolicy,WorkflowPolicy};
    let Some(policy)=read_channel_policy(row)?else{return Ok(());};
    crate::rules::sales_channel_policy::channel_location_methods(row,&dispatch_rows(settings))?;
    let business=dispatch_text(row,"businessId");
    let business=dispatch_list(&settings["businessProfiles"]).iter().find(|r|
        !business.is_empty()&&dispatch_text(r,"id")==business&&r["active"]!=false);
    if matches!(&policy,ChannelPolicy::Legacy(_))&&business.is_none(){
        return Err("사용 중인 사업자를 선택하세요.".into());
    }
    let sender=match &policy{
        ChannelPolicy::Legacy(p)=>match p.sender{
            SenderPolicy::RecognizedClient=>None,
            SenderPolicy::BusinessDefault=>business.map(|row|dispatch_text(row,"senderId")),
            SenderPolicy::RegisteredSender=>Some(dispatch_text(row,"senderId")),
        },
        ChannelPolicy::Current(p)=>match p.sender{
            Some(SenderPolicy::RegisteredSender) if uses_interview_intake(row)&&
                dispatch_text(row,"senderId").is_empty()=>None,
            Some(SenderPolicy::RegisteredSender)=>Some(dispatch_text(row,"senderId")),
            _=>None,
        },
    };
    if let Some(id)=sender{
        let sender=dispatch_list(&settings["senderProfiles"]).iter()
            .find(|r|!id.is_empty()&&dispatch_text(r,"id")==id&&r["active"]!=false)
            .ok_or("사용 중인 기본 또는 등록 송하인을 선택하세요.")?;
        // The picker already excludes incomplete profiles, but a stored
        // reference or a direct settings write must obey the same rule.
        // Legacy reference compatibility is unchanged.
        if matches!(&policy,ChannelPolicy::Current(_))&&
            !crate::rules::sender_profile::sender_complete(sender){
            return Err("등록 송하인의 이름, 주소 및 연락처를 확인하세요.".into());
        }

    }
    if let PricingPolicy::RegisteredTier(id)=policy.pricing(){
        if !crate::price_tiers::active(settings,id){return Err("등록된 가격 단계를 선택하세요.".into());}
    }
    let platform=sales_channel_platform_key(row);
    if platform.is_empty()&&!uses_interview_intake(row){
        return Err("플랫폼을 선택하세요.".into());
    }
    match &policy{
        ChannelPolicy::Legacy(p) if (platform=="b2b")!=(p.workflow==WorkflowPolicy::ClientOrder)=>
            return Err("기존 업무 경로와 플랫폼의 접수 유형이 일치하지 않습니다.".into()),
        ChannelPolicy::Current(p)=>{
            let origin=dispatch_text(row,"defaultDispatchLocationId");
            if row.get("dispatchLocationIds").is_none()&&!origin.is_empty()&&!dispatch_rows(settings).iter().any(|r|
                dispatch_text(r,"id")==origin&&r["active"]!=false&&
                p.fulfillment_methods.supports_location(r)){
                return Err("선택한 상품 인계 방식을 지원하는 출고지를 확인하세요.".into());
            }
        }
        _=>{}
    }
    Ok(())
}
fn validate_legacy_intake_routes(settings:&Value)->Result<(),String>{
    let mut slots:std::collections::HashMap<&str,Vec<&str>>=std::collections::HashMap::new();
    for row in dispatch_list(&settings["salesChannels"]){
        if let Some(key)=crate::rules::sales_channel_policy::legacy_intake_route(row)?{
            let owner=dispatch_text(row,"businessId");
            let owners=slots.entry(key).or_default();
            // B2B templates can be reused by different sellers, never twice
            // by the same seller or beside an unassigned compatibility slot.
            if owners.iter().any(|other|key==crate::rules::sales_channel_policy::LEGACY_DIRECT_ROUTE||owner.is_empty()||other.is_empty()||*other==owner){
                return Err("같은 사업자의 기존 접수 버튼은 하나의 판매 경로에만 연결하세요.".into());
            }
            owners.push(owner);
        }
    }
    Ok(())
}
/// Register the historical direct-shipment tariff only when an unconfigured,
/// unused reserved route establishes its need. The same action serves first
/// upgrade and recovery after the one-time marker. Never replace an existing
/// policy, even if edited/disabled, or duplicate an existing name.
fn repair_legacy_direct_tariff(before:&Value,next:&mut Value,auxiliary_refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{pending_legacy_intake_route,LEGACY_DIRECT_ROUTE};
    if !dispatch_list(&next["settings"]["salesChannels"]).iter().any(|row|
        pending_legacy_intake_route(row)==Some(LEGACY_DIRECT_ROUTE)&&
        !legacy_route_has_receipts(before,dispatch_text(row,"id"),auxiliary_refs)){return Ok(());}
    if legacy_direct_tariff_missing(&next["shipping"])?{
        let payload=crate::shipping_action::action_payload("save_amount_tariff",&serde_json::json!({}),next)?;
        let saved=crate::rules::execute("apply_shipping_action",payload)?;
        next["shipping"]=saved["shipping"].clone();
    }
    Ok(())
}

fn legacy_direct_tariff_missing(shipping:&Value)->Result<bool,String>{
    use crate::rules::amount_freight::{registered_amount_tariff,LEGACY_DIRECT_TARIFF_ID,LEGACY_DIRECT_TARIFF_NAME};
    Ok(registered_amount_tariff(shipping,LEGACY_DIRECT_TARIFF_ID)?.is_none()&&
        !dispatch_list(&shipping["amountTariffs"]).iter().any(|r|dispatch_name(r)==LEGACY_DIRECT_TARIFF_NAME))
}

fn sole_legacy_default_business(settings:&Value)->Option<&str>{
    let mut active=dispatch_list(&settings["businessProfiles"]).iter().filter(|row|row["active"]!=false);
    let first=active.next()?;
    let default=dispatch_text(settings,"defaultBusinessId");
    (active.next().is_none()&&!default.is_empty()&&dispatch_text(first,"id")==default).then_some(default)
}

/// The historical Bando deployment has a known direct-shipment owner.
/// Prefer its stable catalog link. Early deployments may have only the
/// exact registered business name plus the old BANDOSTAND account slot.
/// Never use this for ordinary routes, new databases, or an ambiguous owner.
fn legacy_bando_stand_owner(settings:&Value)->Option<&str>{
    let profiles=dispatch_list(&settings["businessProfiles"]);
    let valid=|row:&Value|row["active"]!=false&&!dispatch_text(row,"id").trim().is_empty();
    let mut linked=profiles.iter().filter(|row|row["legacyCatalogKey"]=="BANDOSTAND");
    if let Some(row)=linked.next(){
        return (linked.next().is_none()&&valid(row)).then(||dispatch_text(row,"id"));
    }
    if dispatch_text(&settings["brandAccounts"],"BANDOSTAND").trim().is_empty(){return None;}
    let mut named=profiles.iter().filter(|row|dispatch_name(row)=="반도스탠드");
    let row=named.next()?;
    (named.next().is_none()&&valid(row)&&row.get("legacyCatalogKey").is_none())
        .then(||dispatch_text(row,"id"))
}

fn apply_legacy_b2b_account(settings:&Value,owner:&Value,row:&mut Value){
    if row.get("accountId").is_none_or(|v|v.as_str()==Some("")){
        if let Some(id)=legacy_b2b_account_id(settings,owner){row["accountId"]=serde_json::json!(id);}
    }
}

/// Pure preparation shared by startup admission and authoritative repair.
/// Receipt protection is deliberately checked only on the full snapshot.
fn pending_legacy_candidate(settings:&Value,shipping:&Value,row:&Value,key:&str)->Result<Value,String>{
    use crate::rules::sales_channel_policy::{current_legacy_template_policy,LEGACY_DIRECT_ROUTE};
    use crate::rules::amount_freight::{selectable_amount_tariff,LEGACY_DIRECT_TARIFF_ID,LEGACY_DIRECT_TARIFF};
    let mut candidate=row.clone();
    let stand=legacy_bando_stand_owner(settings);
    if candidate.get("businessId").is_none_or(|v|v.as_str()==Some("")){
        if let Some(owner)=stand.or_else(||sole_legacy_default_business(settings)){
            candidate["businessId"]=serde_json::json!(owner);
        }
    }
    let assigned_stand=stand.is_some_and(|id|candidate["businessId"]==id);
    if assigned_stand&&candidate.get("platform").is_none_or(|v|v.as_str()==Some("")){
        candidate["platform"]=serde_json::json!("발주서 접수");
    }
    let business=dispatch_list(&settings["businessProfiles"]).iter().find(|business|
        business["active"]!=false&&!dispatch_text(&candidate,"businessId").is_empty()&&
        dispatch_text(business,"id")==dispatch_text(&candidate,"businessId"));
    if let Some(owner)=business{
        if key!="AGENCY"&&candidate.get("senderId").is_none_or(|v|v.as_str()==Some("")){
            // A previously imported sender preserves the old work route.
            // If that source is missing, reuse the known Bando seller's
            // explicitly configured default, never another seller's profile.
            let sender=crate::rules::sender_profile::selectable_legacy_sender_id(settings)
                .or_else(||{
                    if !assigned_stand{return None;}
                    let id=dispatch_text(owner,"senderId");
                    dispatch_list(&settings["senderProfiles"]).iter().find(|row|
                        !id.is_empty()&&dispatch_text(row,"id")==id&&row["active"]!=false&&
                        crate::rules::sender_profile::sender_complete(row)).map(|_|id)
                });
            if let Some(id)=sender{candidate["senderId"]=serde_json::json!(id);}
        }
        if matches!(key,"AGENCY"|"DEALER"){apply_legacy_b2b_account(settings,owner,&mut candidate);}
        if key==LEGACY_DIRECT_ROUTE&&candidate.get("accountId").is_none_or(|v|v.as_str()==Some("")){
            if let Some(id)=unambiguous_legacy_direct_account(settings){
                candidate["accountId"]=serde_json::json!(id);
            }
        }
        let can_complete=key=="AGENCY"||(key=="DEALER"&&!dispatch_text(&candidate,"senderId").is_empty())||
            (key==LEGACY_DIRECT_ROUTE&&!dispatch_text(&candidate,"senderId").is_empty()&&
                selectable_amount_tariff(shipping,LEGACY_DIRECT_TARIFF_ID)
                    .is_ok_and(|tariff|tariff==Some(LEGACY_DIRECT_TARIFF)));
        if can_complete{
            let mut configured=candidate.clone();
            configured["policy"]=current_legacy_template_policy(key)?.to_value()?;
            if validate_channel_policy_refs(settings,&configured).is_ok(){candidate=configured;}
        }
    }
    Ok(candidate)
}

/// Repair only the reserved incomplete rows left by an earlier upgrade.
/// Do not reset the one-time marker, recreate deleted routes, change a
/// configured policy, or reinterpret a receipt that already used a route.
fn repair_pending_legacy_sales_routes(before:&Value,next:&mut Value,auxiliary_refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::pending_legacy_intake_route;
    repair_legacy_direct_tariff(before,next,auxiliary_refs)?;
    let settings=&next["settings"];
    let mut channels=dispatch_list(&settings["salesChannels"]).to_vec();
    let mut changed=false;
    for row in &mut channels{
        let Some(key)=pending_legacy_intake_route(row)else{continue;};
        // Product membership is not evidence of a receipt executing this route.
        if legacy_route_has_receipts(before,dispatch_text(row,"id"),auxiliary_refs){continue;}
        let candidate=pending_legacy_candidate(settings,&next["shipping"],row,key)?;
        if candidate!=*row{*row=candidate;changed=true;}
    }
    if changed{
        next["settings"]["salesChannels"]=serde_json::json!(channels);
        validate_business_directory(&next["settings"])?;
    }
    Ok(())
}
/// The 12/05 retail receipt chose the BANDOMALL account for mall-only
/// orders, and BANDOSTAND for every other order. Each fell back to the
/// default only when its slot was blank. The new route has a single account:
/// reuse it only if both old paths resolve to the same usable registration.
fn unambiguous_legacy_direct_account(settings:&Value)->Option<&str>{
    let effective=|key:&str|{
        if settings["brandAccounts"].get(key).is_some_and(|v|!v.is_string()){return None;}
        let slot=dispatch_text(&settings["brandAccounts"],key);
        let id=if slot.is_empty(){dispatch_text(settings,"defaultAccountId")}else{slot};
        (!id.is_empty()).then_some(id)
    };
    let stand=effective("BANDOSTAND")?;
    let mall=effective("BANDOMALL")?;
    if stand!=mall{return None;}
    let mut matching=dispatch_list(&settings["accounts"]).iter().filter(|row|row["id"]==stand);
    let row=matching.next()?;
    if matching.next().is_some()||row["active"]==false||account_identity(row).is_none()||
        dispatch_text(row,"holder").trim().is_empty(){return None;}
    Some(stand)
}

/// Same proven account source for the first upgrade and incomplete-row repair.
fn legacy_b2b_account_id<'a>(settings:&'a Value,owner:&Value)->Option<&'a str>{
    if !dispatch_text(owner,"accountId").is_empty(){return None;}
    let declared=dispatch_text(owner,"legacyCatalogKey");
    let key=if declared.is_empty()&&legacy_bando_stand_owner(settings)==Some(dispatch_text(owner,"id")){
        "BANDOSTAND"
    }else{declared};
    if !LEGACY_GROUPS.iter().any(|(id,_)|*id==key){return None;}
    let old=dispatch_text(&settings["brandAccounts"],key);
    if settings["brandAccounts"].get(key).is_some_and(|v|!v.is_string()){return None;}
    let id=if old.is_empty()&&key=="BANDOSTAND"{dispatch_text(settings,"defaultAccountId")}else{old};
    if id.is_empty(){return None;}
    let mut accounts=dispatch_list(&settings["accounts"]).iter().filter(|a|a["id"].as_str()==Some(id));
    let account=accounts.next()?;
    if accounts.next().is_some()||account["active"]==false||
        !["bank","number","holder"].iter().all(|k|!dispatch_text(account,k).trim().is_empty()){return None;}
    Some(id)
}
/// Recover an unlinked historical sender independently of the sales-route
/// marker. Use the existing import/identity/address-proof contract. A
/// completed link is immutable here; incomplete or conflicting evidence
/// remains in the original settings for explicit review.
fn legacy_sender_import_plan(settings:&Value)->Result<Option<Value>,String>{
    use crate::rules::sender_profile::{legacy_sender_row,sender_identity,prepare_legacy_sender_import,sender_complete};
    if legacy_sender(settings).is_some(){return Ok(None);}
    let legacy=legacy_sender_row(settings);
    if !sender_complete(&legacy){return Ok(None);}
    let identity=sender_identity(&legacy);
    let matches=dispatch_list(&settings["senderProfiles"]).iter().filter(|s|sender_identity(s)==identity).collect::<Vec<_>>();
    let imported=match matches.as_slice(){
        []=>prepare_legacy_sender_import(settings,None,"legacy-intake:sender"),
        [row] if row["active"]!=false=>prepare_legacy_sender_import(settings,
            Some(dispatch_text(row,"id")),"legacy-intake:sender"),
        _=>Err("동일한 송하인이 여러 개이거나 사용 중지 상태입니다.".into()),
    }?;
    Ok(Some(imported))
}
fn legacy_sender_registry_upgrade(settings:&Value)->Option<Value>{
    // Automatic repair must not block other safe migrations on unresolved
    // sender evidence. The explicit editor reports the underlying error.
    Some(legacy_sender_import_plan(settings).ok()??["senderProfiles"].clone())
}
const LEGACY_SENDER_FIELDS:[&str;6]=["senderName","senderAddress","senderPostcode","senderPhone","senderMobile","senderOfficialAddress"];

/// The ordinary sender editor may correct incomplete historical fields.
/// Project the edited address with the existing proof contract, and validate
/// the intended import before changing the settings draft. If the identity
/// was corrected, keep its scalar edit explicit for the authoritative CAS;
/// an unchanged identity can use the existing exact-import contract.
pub fn prepare_legacy_sender_correction(settings:&Value,row:&Value)->Result<Value,String>{
    use crate::rules::sender_profile::sender_complete;
    if legacy_sender(settings).is_some()||!sender_complete(row){
        return Err("기존 송하인 이름, 주소 및 연락처를 확인하세요.".into());
    }
    let mut projected=serde_json::json!({"senderProfiles":[row]});
    projected["senderProfiles"][0]["legacyDefault"]=serde_json::json!(true);
    project_legacy_sender(&mut projected)?;
    let mut next=settings.clone();
    let corrected=LEGACY_SENDER_FIELDS.iter().any(|key|{
        if *key=="senderOfficialAddress"{settings[*key]!=projected[*key]}
        else{settings[*key].as_str().unwrap_or("")!=projected[*key].as_str().unwrap_or("")}
    });
    for key in LEGACY_SENDER_FIELDS{next[key]=projected[key].clone();}
    let imported=legacy_sender_import_plan(&next)?
        .ok_or("기존 송하인의 이름, 주소 및 연락처를 확인하세요.")?;
    validate_business_directory(&imported)?;
    // Changed identity stays an explicit scalar edit until authoritative
    // CAS; unchanged identity can use the exact-import contract immediately.
    Ok(if corrected{next}else{imported})
}

/// Complete an explicitly corrected legacy identity inside the same normal
/// settings transaction, after all original fields and registry CAS checks
/// and address validation. The original exact-link validator is unchanged.
pub fn complete_edited_legacy_sender(settings:&mut Value,changes:&Map<String,Value>)->Result<(),String>{
    if legacy_sender(settings).is_some()||!changes.contains_key("senderProfiles")||
        !LEGACY_SENDER_FIELDS.iter().all(|key|changes.contains_key(*key))||
        !crate::rules::sender_profile::sender_complete(&crate::rules::sender_profile::legacy_sender_row(settings)){
        return Ok(());
    }
    let imported=legacy_sender_import_plan(settings)?
        .ok_or("기존 송하인의 이름, 주소 및 연락처를 확인하세요.")?;
    settings["senderProfiles"]=imported["senderProfiles"].clone();
    validate_business_directory(settings)
}

/// One-time upgrade of an already used DB. Register the approved old B2B
/// routes per identified seller, plus the old direct route, as inactive
/// rows; do not invent a v2 policy
/// with missing required references. An existing row or name collision is
/// never replaced or interpreted as an implicit mapping.
#[path = "december_bando_migration.rs"]
pub(crate) mod december_bando_migration;

pub fn december_bando_pending_account_route(settings:&Value)->Option<&Value>{
    december_bando_migration::pending_account_route(settings)
}

pub fn prepare_legacy_sales_routes(state:&Value)->Result<Option<Value>,String>{
    prepare_legacy_sales_routes_with_refs(state,&HashSet::new())
}
fn prepare_legacy_sales_routes_with_refs(state:&Value,auxiliary_refs:&HashSet<String>)->Result<Option<Value>,String>{
    use crate::rules::sales_channel_policy::{legacy_intake_route,LEGACY_TEMPLATES};
    let settings=state.get("settings").filter(|v|v.is_object()).ok_or("설정 데이터 오류")?;
    if settings["legacySalesRoutesMigrated"]==true{
        // Completed/deleted routes remain untouched. Sender recovery has
        // its own evidence, even if no pending sales-route row remains.
        let profiles=legacy_sender_registry_upgrade(settings);
        let pending=dispatch_list(&settings["salesChannels"]).iter().any(|row|
            crate::rules::sales_channel_policy::pending_legacy_intake_route(row).is_some());
        if profiles.is_none()&&!pending{return Ok(None);}
        let mut next=state.clone();
        if let Some(profiles)=profiles{
            next["settings"]["senderProfiles"]=profiles;
        }
        if pending{
            repair_pending_legacy_sales_routes(state,&mut next,auxiliary_refs)?;
            activate_completed_legacy_routes(state,&mut next,auxiliary_refs)?;
        }
        if next!=*state{validate_business_directory(&next["settings"])?;return Ok(Some(next));}
        return Ok(None);
    }
    // These records were empty in the legacy deployment seed. Their
    // presence is independent evidence of use, even if the operator has
    // cleared the company/contact settings and has not received an order.
    // The bundled catalog, product mappings and initial freight epoch are
    // not evidence: they were already populated before any user activity.
    let used=!auxiliary_refs.is_empty()||["clients","orders","aliases","brands","queue","exports","factoryReplies",
            "sourceLinks","registrationBatches","deletedProductKeys"].iter()
            .any(|key|!dispatch_list(&state[*key]).is_empty())||
        ["groups","combinations"].iter().any(|key|!dispatch_list(&state["shipping"][*key]).is_empty())||
        ["productRules","productHistory"].iter().any(|key|
            state["shipping"][*key].as_object().is_some_and(|map|!map.is_empty()))||
        ["sources","groups","shipments","payments","queue","events","deliveries","changeRequests"].iter()
            .any(|key|!dispatch_list(&state["workflow"][*key]).is_empty())||
        ["accounts","businessProfiles","senderProfiles","salesChannels"].iter()
            .any(|key|!dispatch_list(&settings[*key]).is_empty())||
        ["senderName","senderAddress","senderPhone","senderMobile","operatorName",
            "excelDirectory","factoryReplyDirectory","orderImageInboxDirectory","defaultAccountId"].iter()
            .any(|key|!dispatch_text(settings,key).trim().is_empty())||
        ["brandAccounts","automaticMessageTemplates","provisionalProductNotices"].iter().any(|key|
            settings[*key].as_object().is_some_and(|fields|fields.values().any(|v|
                v.as_str().is_some_and(|s|!s.trim().is_empty()))))||
        !dispatch_list(&settings["colorGuidanceGroups"]).is_empty();
    if !used{return Ok(None);}
    validate_legacy_intake_routes(settings)?;
    let mut channels=match settings.get("salesChannels"){
        None=>Vec::new(),
        Some(rows)=>rows.as_array().ok_or("판매 경로 목록 형식 오류")?.clone(),
    };
    // An existing explicit default is safe only when it is the sole active
    // business. Do not infer an owner from a name, account or platform.
    let business=sole_legacy_default_business(settings);
    let mut next=state.clone();
    if let Some(profiles)=legacy_sender_registry_upgrade(settings){
        next["settings"]["senderProfiles"]=profiles;
    }
    // The user confirmed both historical catalog groups are independent
    // B2B sellers. Reuse explicit catalog identity, or register only the
    // known name and stable catalog link if that group actually exists.
    // Never derive registration number, address or legal status from sender.
    let roots=crate::catalog_roots(state);
    let mut profiles=match settings.get("businessProfiles"){
        None=>Vec::new(),
        Some(rows)=>rows.as_array().ok_or("사업자 목록 형식 오류")?.clone(),
    };
    let mut scoped=false;
    for (key,label) in LEGACY_GROUPS{
        let root=crate::category_root_id(key);
        let known=roots.iter().any(|r|r["id"].as_str()==Some(root.as_str()));
        if !known{continue;}
        scoped=true;
        if profiles.iter().any(|r|r["legacyCatalogKey"]==key){continue;}
        let id=format!("legacy-intake:business:{key}");
        if profiles.iter().any(|r|dispatch_text(r,"id")==id||dispatch_name(r)==label){continue;}
        profiles.push(serde_json::json!({"id":id,"name":label,"active":true,"legacyCatalogKey":key}));
    }
    if dispatch_list(&settings["businessProfiles"])!=profiles.as_slice(){
        let rows=serde_json::json!(profiles);
        validate_business_profile_transition(state,&rows)?;
        next["settings"]["businessProfiles"]=rows;
    }
    // Reuse only an existing or safely imported linked, usable sender.
    let sender=crate::rules::sender_profile::selectable_legacy_sender_id(&next["settings"]);
    for (key,label) in LEGACY_TEMPLATES{
        if scoped&&matches!(key,"AGENCY"|"DEALER"){
            for (group,group_label) in LEGACY_GROUPS{
                let Some(owner)=profiles.iter().find(|r|r["legacyCatalogKey"]==group&&r["active"]!=false)else{continue;};
                let business_id=dispatch_text(owner,"id");
                let id=legacy_scoped_intake_id(group,key).ok_or("기존 판매 경로 식별 정보 오류")?;
                if group=="BANDOMALL"&&december_bando_migration::omit_unlinked_mall_route(
                    state,&next["settings"],&id,auxiliary_refs){continue;}
                let name=format!("{group_label} {label}");
                let mut mapped=false;
                for row in &channels{
                    if legacy_intake_route(row)?==Some(key)&&
                        (dispatch_text(row,"businessId").is_empty()||dispatch_text(row,"businessId")==business_id){
                        mapped=true;break;
                    }
                }
                if mapped||legacy_route_has_receipts(state,&id,auxiliary_refs)||
                    channels.iter().any(|r|dispatch_text(r,"id")==id||dispatch_name(r)==name){continue;}
                let mut row=serde_json::json!({"id":id,"name":name,"active":false,
                    "showInReception":true,"legacyIntakeRoute":key,"businessId":business_id,"platform":"발주서 접수"});
                if key=="DEALER"{if let Some(id)=sender{row["senderId"]=serde_json::json!(id);}}
                // Both B2B workflows were explicitly confirmed. When all
                // references are known, save the complete inactive policy
                // instead of making the operator repeat the same choices.
                if key=="AGENCY"||sender.is_some(){
                    row["policy"]=crate::rules::sales_channel_policy::current_legacy_template_policy(key)?.to_value()?;
                    validate_channel_policy_refs(&next["settings"],&row)?;
                }
                channels.push(row);
            }
            continue;
        }
        let id=legacy_intake_id(key);
        let mut mapped=false;
        for row in &channels{if legacy_intake_route(row)?==Some(key){mapped=true;break;}}
        if mapped||legacy_route_has_receipts(state,&id,auxiliary_refs)||
            channels.iter().any(|r|dispatch_text(r,"id")==id||dispatch_name(r)==label){continue;}
        let mut row=serde_json::json!({"id":id,"name":label,"active":false,
            "showInReception":true,"legacyIntakeRoute":key,"platform":"발주서 접수"});
        // Owner attribution for a blank reserved slot is applied by the
        // shared pending repair, for both this first upgrade and later boots.
        if !scoped{if let Some(id)=business{row["businessId"]=serde_json::json!(id);}}
        if key!="AGENCY"{if let Some(id)=sender{row["senderId"]=serde_json::json!(id);}}
        channels.push(row);
    }
    // Connect the old account to each explicitly assigned B2B destination.
    // The old group recommendation is not a bank-account ownership rule.
    for (key,_) in LEGACY_GROUPS{
        let businesses=profiles.iter()
            .filter(|b|b["legacyCatalogKey"]==key&&b["active"]!=false).collect::<Vec<_>>();
        let [owner]=businesses.as_slice()else{continue;};
        let owner_id=dispatch_text(owner,"id");
        if owner_id.is_empty()||!dispatch_text(owner,"accountId").is_empty(){continue;}
        let explicit_b2b=|row:&Value|matches!(legacy_intake_route(row),Ok(Some("AGENCY"|"DEALER")))&&
            (row["policy"]["transactionType"]=="B2B"||
                crate::rules::sales_channel_policy::pending_legacy_intake_route(row).is_some());
        for row in &mut channels{
            if row["businessId"].as_str()!=Some(owner_id)||!explicit_b2b(row)||
                row["active"]!=false||row.get("accountId").is_some_and(|v|{
                    // A configured route may deliberately use an empty account
                    // selection. Only an incomplete row can repair an empty slot.
                    v.as_str()!=Some("")||row.get("policy").is_some()
                })||auxiliary_refs.contains(dispatch_text(row,"id"))||
                channel_usage_counts(state,dispatch_text(row,"id"),&[]).iter().any(|n|*n>0){continue;}
            apply_legacy_b2b_account(settings,owner,row);
        }
    }
    materialize_legacy_price_tiers(&mut next["settings"])?;
    next["settings"]["salesChannels"]=serde_json::json!(channels);
    repair_pending_legacy_sales_routes(state,&mut next,auxiliary_refs)?;
    // A deleted or renamed row must not be silently recreated on next launch.
    next["settings"]["legacySalesRoutesMigrated"]=serde_json::json!(true);
    validate_business_directory(&next["settings"])?;
    crate::product_commands::migrate_legacy_product_sales_channels(state,&mut next,None)?;
    activate_completed_legacy_routes(state,&mut next,auxiliary_refs)?;
    december_bando_migration::apply_first_upgrade(state,&mut next,auxiliary_refs)?;
    validate_business_directory(&next["settings"])?;
    Ok(Some(next))
}

/// The old UI called the stable semi slot 반도매. Only materialize an
/// absent registry; never rename a stored price slot or alter prices.
fn materialize_legacy_price_tiers(settings:&mut Value)->Result<(),String>{
    if settings.get("priceTiers").is_none(){
        let mut slots=crate::price_tiers::slots(settings);
        let semi=slots.as_array_mut().and_then(|rows|rows.iter_mut().find(|r|r["id"]=="semi"))
            .ok_or("기존 반도매 가격 단계 누락")?;
        semi["name"]=serde_json::json!("반도매");
        settings["priceTiers"]=slots;
    }
    Ok(())
}

fn legacy_price_recovery_candidate(settings:&Value)->bool{
    use crate::rules::sales_channel_policy::legacy_intake_route;
    settings.get("priceTiers").is_none()&&dispatch_list(&settings["salesChannels"]).iter().any(|row|{
        matches!(legacy_intake_route(row),Ok(Some(key))
            if row["id"].as_str()==Some(legacy_intake_id(key).as_str()))||
        LEGACY_GROUPS.iter().any(|(group,_)|crate::product_commands::legacy_scoped_product_route(row,group))
    })
}

fn legacy_scoped_membership_candidate(settings:&Value)->bool{
    dispatch_list(&settings["salesChannels"]).iter().any(|row|
        LEGACY_GROUPS.iter().any(|(group,_)|crate::product_commands::legacy_scoped_product_route(row,group)))
}

/// A reserved identity is necessary, but does not by itself prove that
/// the operator has not subsequently changed the inactive policy.
fn configured_legacy_candidate(row:&Value)->Option<&str>{
    use crate::rules::sales_channel_policy::{reserved_legacy_intake_slot,CURRENT_VERSION};
    if row["active"]!=false||row["showInReception"]!=true||
        row["policy"]["version"]!=CURRENT_VERSION{return None;}
    reserved_legacy_intake_slot(row)
}
fn legacy_route_has_receipts(state:&Value,id:&str,auxiliary_refs:&HashSet<String>)->bool{
    auxiliary_refs.contains(id)||["orders","queue","exports","workflow","factoryReplies","sourceLinks"].iter()
        .any(|name|channel_record_reference(&state[*name],id))
}

/// Activate each newly completed row. The reception projection retains the
/// fixed entry until the other identified sellers have compatible routes.
fn activate_completed_legacy_routes(before:&Value,next:&mut Value,auxiliary_refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{pending_legacy_intake_route,read_channel_policy,
        compatible_legacy_intake_route,ChannelPolicy,FreightPolicy,LEGACY_DIRECT_ROUTE};
    use crate::rules::amount_freight::selectable_amount_tariff;
    let settings=&next["settings"];
    let old=dispatch_list(&before["settings"]["salesChannels"]);
    let original=dispatch_list(&settings["salesChannels"]);
    if !original.iter().any(|row|configured_legacy_candidate(row).is_some()){return Ok(());}
    let roots=crate::catalog_roots(next);
    let unknown_owner=LEGACY_GROUPS.iter().any(|(group,_)|{
        let root=crate::category_root_id(group);
        roots.iter().any(|r|r["id"].as_str()==Some(root.as_str()))&&
            !dispatch_list(&settings["businessProfiles"]).iter().any(|b|
                b["legacyCatalogKey"].as_str()==Some(*group)&&b["active"]!=false)
    });
    let mut rows=original.to_vec();
    for row in &mut rows{
        let Some(slot)=configured_legacy_candidate(row)else{continue;};
        if slot!=LEGACY_DIRECT_ROUTE&&unknown_owner&&
            !legacy_bando_stand_owner(settings).is_some_and(|id|row["businessId"]==id){continue;}
        let id=dispatch_text(row,"id");
        let prior=old.iter().find(|r|r["id"]==row["id"]);
        if prior.is_some_and(|r|pending_legacy_intake_route(r)!=Some(slot))||
            legacy_route_has_receipts(next,id,auxiliary_refs){continue;}
        let Some(ChannelPolicy::Current(policy))=read_channel_policy(row)?else{continue;};
        if compatible_legacy_intake_route(row,&policy)?!=Some(slot){continue;}
        if let Some(FreightPolicy::RegisteredTariff(tariff))=&policy.freight{
            if selectable_amount_tariff(&next["shipping"],tariff)?.is_none(){continue;}
        }
        let mut activated=row.clone();
        activated["active"]=serde_json::json!(true);
        if validate_channel_policy_refs(settings,&activated).is_ok()&&
            sales_channel_error(settings,original,&activated).is_none(){
            *row=activated;
        }
    }
    if rows.as_slice()!=original{
        next["settings"]["salesChannels"]=serde_json::json!(rows);
        validate_business_directory(&next["settings"])?;
    }
    Ok(())
}

/// Only the immediately preceding verified backup and first migration
/// marker transition can distinguish untouched old defaults from user edits.
fn repair_proven_first_upgrade(before:&Value,proof:&Value,next:&mut Value,auxiliary_refs:&HashSet<String>)->Result<(),String>{
    use crate::rules::sales_channel_policy::{FulfillmentMethods,PARCEL_QUICK,pending_legacy_intake_route,
        current_legacy_template_policy};
    if before["settings"]["legacySalesRoutesMigrated"]!=true||
        proof["settings"]["legacySalesRoutesMigrated"]==true||
        proof["revision"].as_u64().and_then(|rev|rev.checked_add(1))!=before["revision"].as_u64(){
        return Ok(());
    }
    let prior=dispatch_list(&proof["settings"]["salesChannels"]);
    let current=dispatch_list(&before["settings"]["salesChannels"]);
    let mut rows=dispatch_list(&next["settings"]["salesChannels"]).to_vec();
    let mut policy=current_legacy_template_policy("DEALER")?;
    let corrected=policy.to_value()?;
    policy.fulfillment_methods=FulfillmentMethods::Legacy(PARCEL_QUICK.into());
    let old_policy=policy.to_value()?;
    for row in &mut rows{
        let Some("DEALER")=configured_legacy_candidate(row)else{continue;};
        let id=dispatch_text(row,"id");
        if !current.iter().any(|r|r==&*row)||
            prior.iter().find(|r|r["id"]==row["id"]).is_some_and(|r|pending_legacy_intake_route(r)!=Some("DEALER"))||
            legacy_route_has_receipts(before,id,auxiliary_refs)||row["policy"]!=old_policy{continue;}
        let mut candidate=row.clone();
        candidate["policy"]=corrected.clone();
        if validate_channel_policy_refs(&next["settings"],&candidate).is_ok(){*row=candidate;}
    }
    if rows.as_slice()!=dispatch_list(&next["settings"]["salesChannels"]){
        next["settings"]["salesChannels"]=serde_json::json!(rows);
        validate_business_directory(&next["settings"])?;
    }
    activate_completed_legacy_routes(proof,next,auxiliary_refs)
}

/// The old STORE/FACTORY execution accepted both parcel and quick for
/// either origin (pre-capability workflow_issues and workflow_preview).
/// The missing field is the old representation, not an explicit choice.
fn legacy_location_needs_capabilities(row:&Value)->bool{
    matches!(row["id"].as_str(),Some("STORE"|"FACTORY"))&&row.get("fulfillmentMethods").is_none()
}
fn legacy_location_upgrade_needed(settings:&Value)->bool{
    settings.get("dispatchLocations").is_none()||
        dispatch_list(&settings["dispatchLocations"]).iter().any(legacy_location_needs_capabilities)
}
/// Only mutable directory settings are consolidated. Never rewrite order,
/// shipment, receipt or confirmation snapshots. Existing explicit options
/// are mapped, not replaced by an inferred delivery capability.
fn old_handover_code(value:&Value)->bool{
    matches!(value.as_str(),Some("SELF_DELIVERY"|"PICKUP"))
}
fn has_old_handover(value:&Value)->bool{
    old_handover_code(&value["fulfillmentMethod"])||
        dispatch_list(&value["fulfillmentMethods"]).iter().any(old_handover_code)
}
fn direct_handover_upgrade_needed(settings:&Value)->bool{
    dispatch_list(&settings["dispatchLocations"]).iter().any(|row|
        dispatch_list(&row["fulfillmentMethods"]).iter().any(old_handover_code))||
    dispatch_list(&settings["salesChannels"]).iter().any(|row|
        row["policy"]["version"]==crate::rules::sales_channel_policy::CURRENT_VERSION&&has_old_handover(&row["policy"]))
}
fn unify_handover_array(value:&mut Value){
    use crate::rules::sales_channel_policy::{canonical_fulfillment,DIRECT_HANDOVER};
    let Some(items)=value.as_array_mut()else{return;};
    let mut handover=false;
    items.retain_mut(|item|{
        if item.as_str().is_some_and(|code|canonical_fulfillment(code)==DIRECT_HANDOVER){
            if handover{return false;}
            *item=serde_json::json!(DIRECT_HANDOVER);handover=true;
        }
        true
    });
}
fn repair_direct_handover_settings(settings:&mut Value)->Result<(),String>{
    use crate::rules::sales_channel_policy::{read_channel_policy,DIRECT_HANDOVER,CURRENT_VERSION};
    for row in settings.get_mut("dispatchLocations").and_then(Value::as_array_mut).into_iter().flatten(){
        if dispatch_list(&row["fulfillmentMethods"]).iter().any(old_handover_code){
            validate_dispatch_fulfillment(row,true)?;
            unify_handover_array(&mut row["fulfillmentMethods"]);
        }
    }
    for row in settings.get_mut("salesChannels").and_then(Value::as_array_mut).into_iter().flatten(){
        if row["policy"]["version"]!=CURRENT_VERSION||!has_old_handover(&row["policy"]){continue;}
        read_channel_policy(row)?;
        if old_handover_code(&row["policy"]["fulfillmentMethod"]){
            row["policy"]["fulfillmentMethod"]=serde_json::json!(DIRECT_HANDOVER);
        }else{unify_handover_array(&mut row["policy"]["fulfillmentMethods"]);}
        read_channel_policy(row)?;
    }
    Ok(())
}

/// Shared cheap startup admission; the migration itself owns authoritative
/// checks, including the previous backup proof for already configured rows.
pub fn legacy_directory_upgrade_needed(settings:&Value)->bool{
    settings["legacySalesRoutesMigrated"]!=true||legacy_location_upgrade_needed(settings)||direct_handover_upgrade_needed(settings)||
        (legacy_sender(settings).is_none()&&
            crate::rules::sender_profile::sender_complete(&crate::rules::sender_profile::legacy_sender_row(settings)))||
        december_bando_migration::historical_channel_upgrade_needed(settings)||
        legacy_price_recovery_candidate(settings)||legacy_scoped_membership_candidate(settings)||
        dispatch_list(&settings["salesChannels"]).iter().any(|row|
            crate::rules::sales_channel_policy::pending_legacy_intake_route(row).is_some()||
            configured_legacy_candidate(row).is_some())
}
fn repair_legacy_location_capabilities(state:&mut Value)->Result<(),String>{
    let settings=&mut state["settings"];
    if !legacy_location_upgrade_needed(settings){return Ok(());}
    let mut locations=dispatch_rows(settings);
    for row in &mut locations{
        if legacy_location_needs_capabilities(row){
            row["fulfillmentMethods"]=serde_json::json!(["PARCEL","QUICK"]);
            validate_dispatch_fulfillment(row,true)?;
        }
    }
    // Materialize the exact previously implicit STORE/FACTORY identities;
    // never recreate a row in an explicitly stored registry or overwrite
    // an explicit capability list. Custom origins have no legacy proof.
    settings["dispatchLocations"]=serde_json::json!(locations);
    Ok(())
}

fn pending_legacy_metadata_change(metadata:&Value)->bool{
    use crate::rules::sales_channel_policy::{pending_legacy_intake_route,LEGACY_DIRECT_ROUTE};
    let settings=&metadata["settings"];
    let shipping=&metadata["shipping"];
    dispatch_list(&settings["salesChannels"]).iter().any(|row|{
        let Some(key)=pending_legacy_intake_route(row)else{return false;};
        // A missing or unreadable shipping projection is not proof of a no-op.
        if key==LEGACY_DIRECT_ROUTE&&(!shipping.is_object()||legacy_direct_tariff_missing(shipping).unwrap_or(true)){
            return true;
        }
        pending_legacy_candidate(settings,shipping,row,key).map_or(true,|next|next!=*row)
    })
}

/// Probe only missing membership fields in the relational product payloads;
/// the exact backup proof and full product comparison are still mandatory.
fn missing_legacy_product_membership(conn:&Connection,settings:&Value)->Result<bool,String>{
    let channels=dispatch_list(&settings["salesChannels"]);
    let eligible=|group:&'static str|channels.iter().any(|row|
        crate::product_commands::legacy_scoped_product_route(row,group)).then_some(group);
    let groups=LEGACY_GROUPS.map(|(group,_)|eligible(group));
    if groups.iter().all(Option::is_none){return Ok(false);}
    // NULL placeholders do not match a catalog. One EXISTS scan covers
    // both eligible catalogs, retaining the missing-vs-explicit-null test.
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_products
         WHERE json_extract(payload,'$.catalog') IN (?1,?2)
         AND json_type(payload,'$.salesChannelIds') IS NULL)",
        rusqlite::params![groups[0],groups[1]],|row|row.get(0)).map_err(|e|e.to_string())
}

fn legacy_recovery_proof_needed(conn:&Connection,settings:&Value)->Result<bool,String>{
    Ok(settings["legacySalesRoutesMigrated"]==true&&
        (legacy_price_recovery_candidate(settings)||
         dispatch_list(&settings["salesChannels"]).iter().any(|r|configured_legacy_candidate(r).is_some())||
         missing_legacy_product_membership(conn,settings)?))
}

/// The core snapshot deliberately excludes separately persisted working and
/// archived receptions. Read only explicit channel IDs from their JSON,
/// including the original and edited versions of a confirmed order.
pub(crate) fn legacy_auxiliary_channel_refs(conn:&Connection)->Result<HashSet<String>,String>{
    let mut refs=HashSet::new();
    for (table,column) in [("reception_working_orders","payload"),
        ("reception_confirmed_edits","base_payload"),("reception_confirmed_edits","payload"),
        ("receipt_archive","record")]{
        let exists:bool=conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],|row|row.get(0)).map_err(|e|e.to_string())?;
        if !exists{
            // Working tables were not present in older databases. The
            // receipt archive is mandatory in the relational schema.
            if table=="receipt_archive"{return Err("기존 접수 감사 기록 테이블 누락".into());}
            continue;
        }
        let sql=format!("SELECT DISTINCT j.atom FROM {table} r, json_tree(r.{column}) j
            WHERE j.type='text' AND (j.key='salesChannelId' OR
            (typeof(j.key)='integer' AND j.path LIKE '%.salesChannelIds'))");
        let mut stmt=conn.prepare(&sql).map_err(|e|e.to_string())?;
        let rows=stmt.query_map([],|row|row.get::<_,String>(0)).map_err(|e|e.to_string())?;
        for row in rows{
            let id=row.map_err(|e|e.to_string())?;
            if !id.is_empty(){refs.insert(id);}
        }
    }
    Ok(refs)
}

pub fn migrate_legacy_sales_routes(conn:&mut Connection,backup_base:&std::path::Path)->Result<bool,String>{
    let metadata=crate::read_metadata_fields(conn,&["revision","settings","shipping"])?;
    let settings=&metadata["settings"];
    let metadata_revision=metadata["revision"].as_u64().ok_or("업무 DB revision 누락")?;
    let proof=if legacy_recovery_proof_needed(conn,settings)?{
        crate::backup_service::recent_first_upgrade_before_image(backup_base,metadata_revision)
    }else{None};
    if settings.is_object()&&settings["legacySalesRoutesMigrated"]==true&&
        !legacy_location_upgrade_needed(settings)&&!direct_handover_upgrade_needed(settings)&&
        legacy_sender_registry_upgrade(settings).is_none()&&!pending_legacy_metadata_change(&metadata)&&proof.is_none()&&
        !december_bando_migration::historical_channel_upgrade_needed(settings){
        return Ok(false);
    }
    let before=crate::read_v2_snapshot(conn)?;
    let auxiliary_refs=legacy_auxiliary_channel_refs(conn)?;
    let revision=before["revision"].as_u64().ok_or("업무 DB revision 누락")?;
    // Most recovery paths already have a complete location registry. Avoid
    // cloning the entire hydrated DB solely for an inapplicable repair.
    let mut prepared=if legacy_location_upgrade_needed(&before["settings"]){
        let mut working=before.clone();
        repair_legacy_location_capabilities(&mut working)?;
        match prepare_legacy_sales_routes_with_refs(&working,&auxiliary_refs)?{
            Some(next)=>Some(next),
            None if working!=before=>Some(working),
            None=>None,
        }
    }else{prepare_legacy_sales_routes_with_refs(&before,&auxiliary_refs)?};
    let proof=if revision==metadata_revision{proof}else if legacy_recovery_proof_needed(conn,&before["settings"])?{
        crate::backup_service::recent_first_upgrade_before_image(backup_base,revision)
    }else{None};
    if let Some(proof)=proof{
        let next=prepared.get_or_insert_with(||before.clone());
        if legacy_price_recovery_candidate(&before["settings"])&&proof["settings"].get("priceTiers").is_none(){
            materialize_legacy_price_tiers(&mut next["settings"])?;
        }
        // Recover only products identical to their pre-upgrade rows, and
        // only routes newly created in that verified transition.
        if legacy_scoped_membership_candidate(&before["settings"]){
            crate::product_commands::migrate_legacy_product_sales_channels(&before,next,Some(&proof))?;
        }
        if dispatch_list(&before["settings"]["salesChannels"]).iter().any(|r|configured_legacy_candidate(r).is_some()){
            repair_proven_first_upgrade(&before,&proof,next,&auxiliary_refs)?;
        }
    }
    if direct_handover_upgrade_needed(&before["settings"])||
        prepared.as_ref().is_some_and(|next|direct_handover_upgrade_needed(&next["settings"])){
        let next=prepared.get_or_insert_with(||before.clone());
        repair_direct_handover_settings(&mut next["settings"])?;
    }
    let directory=prepared.as_ref().unwrap_or(&before);
    if let Some(linked)=december_bando_migration::historical_channel_upgrade(&directory["settings"],&before["orders"]){
        prepared.get_or_insert_with(||before.clone())["settings"][december_bando_migration::HISTORICAL_CHANNELS]=linked;
    }
    let Some(next)=prepared.filter(|next|next!=&before)else{return Ok(false);};
    validate_business_directory(&next["settings"])?;
    // The existing verified backup and authoritative revision CAS writer
    // preserve the old DB and reject a concurrent update.
    crate::backup_service::manual_backup(conn,backup_base)?;
    crate::storage::write_legacy_directory_upgrade(conn,&before,next,revision,&auxiliary_refs)?;
    Ok(true)
}

pub fn validate_business_directory(settings:&Value)->Result<(),String>{
    validate_legacy_intake_routes(settings)?;
    for (key,label) in [("businessProfiles","사업자"),("senderProfiles","송하인"),("salesChannels","판매 경로"),("dispatchLocations","출고지")]{
        let Some(value)=settings.get(key) else{continue;};
        let rows=value.as_array().ok_or_else(||format!("{label} 목록 형식 오류"))?;
        let mut ids=std::collections::HashSet::new();
        for row in rows{
            let id=row["id"].as_str().filter(|v|!v.trim().is_empty())
                .ok_or_else(||format!("{label} ID 누락"))?;
            if !ids.insert(id){return Err(format!("{label} ID 중복"));}
            if row["name"].as_str().is_none_or(|v|v.trim().is_empty()){
                return Err(format!("{label} 이름을 입력하세요."));
            }
            if row.get("active").is_some_and(|v|!v.is_boolean()){
                return Err(format!("{label} 사용 상태 오류"));
            }
        }
    }
    let mut groups=std::collections::HashSet::new();
    for row in settings["businessProfiles"].as_array().into_iter().flatten(){
        let id=dispatch_text(row,"id");
        if matches!(id,"BANDOSTAND"|"BANDOMALL"|"DEMO")||id.contains('|')||id.trim()!=id{
            return Err("사업자 상품군 식별자 형식 오류".into());
        }
        if let Some(key)=row.get("legacyCatalogKey"){
            if !matches!(key.as_str(),Some("BANDOSTAND"|"BANDOMALL")){
                return Err("기존 상품군 연결 형식 오류".into());
            }
        }
        if !groups.insert(crate::business_catalog_key(row)){
            return Err("기존 상품군을 여러 사업자에게 연결할 수 없습니다.".into());
        }
    }
    let check=|row:&Value,key:&str,registry:&str,label:&str|->Result<(),String>{
        let Some(value)=row.get(key) else{return Ok(());};
        let id=value.as_str().ok_or_else(||format!("{label} 연결 형식 오류"))?;
        if !id.is_empty()&&!settings[registry].as_array().is_some_and(|rows|
            rows.iter().any(|r|r["id"].as_str()==Some(id))){
            return Err(format!("{label} 연결 대상이 등록되어 있지 않습니다."));
        }
        Ok(())
    };
    if let Some(locations)=settings.get("dispatchLocations").and_then(Value::as_array){
        for id in ["STORE","FACTORY"]{
            if !locations.iter().any(|row|row["id"]==id&&row["active"].as_bool()!=Some(false)){
                return Err("기존 출고 방식의 식별자는 유지해야 합니다.".into());
            }
        }
        for row in locations{
            // Existing combination keys use | as a separator.
            if row["id"].as_str().is_none_or(|id|id.contains('|')||id.trim()!=id){
                return Err("출고지 식별자 형식 오류".into());
            }
            if !matches!(row["mode"].as_str(),Some("DIRECT"|"REQUEST")){
                return Err("출고 방식을 선택하세요.".into());
            }
            validate_dispatch_fulfillment(row,false)?;
        }
    }
    check(settings,"defaultBusinessId","businessProfiles","기본 사업자")?;
    for key in ["businessProfiles","salesChannels"]{
        for row in settings[key].as_array().into_iter().flatten(){
            check(row,"accountId","accounts","입금 계좌")?;
            check(row,"senderId","senderProfiles","송하인")?;
            if key=="salesChannels"{
                // Inactive historical rows retain their policy shape without
                // forcing retired masters to be reactivated.
                let _=crate::rules::sales_channel_policy::read_channel_policy(row)?;
                if row["active"]!=false{validate_channel_policy_refs(settings,row)?;}
                if let Some(display_name)=row.get("customerDisplayName"){
                    if display_name.as_str().is_none_or(|text|text.chars().any(char::is_control)||text.encode_utf16().count()>200){
                        return Err("고객에게 보일 이름을 200자 이내로 입력하세요.".into());
                    }
                }
                if let Some(greeting)=row.get("greeting"){
                    if greeting.as_str().is_none_or(|text|text.encode_utf16().count()>2000){
                        return Err("판매 경로 인사말은 1자 이상, 2000자 이하로 입력하세요.".into());
                    }
                    // Same plain-text contract as the existing common greeting.
                    crate::validate_message_templates(&serde_json::json!({"settings":{
                        "automaticMessageTemplates":{"paymentGreeting":greeting}
                    }}))?;
                }
                check(row,"businessId","businessProfiles","사업자")?;
                crate::rules::sales_channel_policy::channel_location_methods(row,&dispatch_rows(settings))?;
                if let Some(value)=row.get("defaultDispatchLocationId"){
                    let id=value.as_str().ok_or("기본 출고지 연결 형식 오류")?;
                    if !id.is_empty()&&!dispatch_rows(settings).iter().any(|r|dispatch_text(r,"id")==id&&r["active"]!=false){return Err("사용 중인 기본 출고지를 선택하세요.".into());}
                }
            }
        }
    }
    Ok(())
}

/// Apply the original Tauri settings_patch rules to an authoritative snapshot.
/// Also used for legacy Tauri snapshots so no second host-owned rule remains.
pub fn apply_settings_changes(
    state:Value,is_test:bool,changes:&Value,expected:&Value
)->Result<Value,String>{
    apply_settings_changes_with_working_refs(state,is_test,changes,expected,&[])
}

fn apply_settings_changes_with_working_refs(
    mut state:Value,is_test:bool,changes:&Value,expected:&Value,working_refs:&[Value]
)->Result<Value,String>{
    let changes=changes.as_object().ok_or("설정 변경 형식 오류")?;
    let expected=expected.as_object().ok_or("설정 기준값 형식 오류")?;
    if changes.is_empty(){return Ok(state);}
    if is_test && ["excelDirectory","factoryReplyDirectory","orderImageInboxDirectory"]
        .iter().any(|key|changes.contains_key(*key)){
        return Err("격리 작업공간의 Excel 보관 경로는 변경할 수 없습니다.".into());
    }
    let allowed=[
        "senderPostcode","senderOfficialAddress","excelDirectory","factoryReplyDirectory",
        "orderImageInboxDirectory","colorGuidanceGroups",
        "automaticMessageTemplates","provisionalProductNotices",
        "kakaoTitleMappings","kakaoTitleEnabled","panelRatios",
        "receptionVerticalRatio","operatorName","uiScale","accounts",
        "senderName","senderAddress","senderPhone",
        "senderMobile","rounding","specialPolicy",
        "businessProfiles","senderProfiles","salesChannels","defaultBusinessId","dispatchLocations","priceTiers",
    ];
    for (field,updated) in changes{
        if !allowed.contains(&field.as_str()) || !expected.contains_key(field){
            return Err("허용되지 않은 설정 변경이거나 기준값이 누락되었습니다.".into());
        }
        let before=state["settings"].get(field.as_str()).unwrap_or(&Value::Null);
        if before!=&expected[field] && before!=updated{
            return Err(crate::terminology::settings_changed(field));
        }
    }
    if let Some(accounts)=changes.get("accounts"){
        validate_account_identity_transition(&state["settings"]["accounts"],accounts)?;
    }
    if let Some(profiles)=changes.get("businessProfiles"){
        validate_business_profile_transition_with_working_refs(&state,profiles,working_refs)?;
    }
    if let Some(locations)=changes.get("dispatchLocations"){validate_dispatch_location_transition(&state,locations)?;}
    if let Some(channels)=changes.get("salesChannels"){
        if !channels.is_array(){return Err("판매 경로 목록 형식 오류".into());}
        let mut next=state["settings"].clone();for (key,value) in changes{next[key]=value.clone();}
        validate_sales_channel_transition_with_working_refs(&state,&next,working_refs)?;
        let old=dispatch_list(&state["settings"]["salesChannels"]);
        let mut retired=dispatch_list(&state["settings"]["retiredSalesChannels"]).to_vec();
        for row in old{
            let id=dispatch_text(row,"id");
            if !dispatch_list(channels).iter().any(|r|dispatch_text(r,"id")==id)&&
                !retired.iter().any(|r|dispatch_text(r,"id")==id)&&
                !id.is_empty()&&channel_usage_counts(&state,id,&[])[1]>0{
                retired.push(row.clone());
            }
        }
        if !retired.is_empty(){
            state["settings"]["retiredSalesChannels"]=Value::Array(retired);
        }
    }
    if changes.contains_key("businessProfiles"){crate::category_assignment::materialize_catalog_groups(&mut state);}
    let prior_sender_settings=(changes.contains_key("senderProfiles")||changes.contains_key("businessProfiles")).then(||state["settings"].clone());
    let prior_address=state["settings"].get("senderAddress").cloned().unwrap_or(Value::Null);
    let prior_notices=state["settings"].get("provisionalProductNotices").cloned().unwrap_or(Value::Null);
    {
        let settings=state["settings"].as_object_mut().ok_or("설정 데이터 오류")?;
        for (field,updated) in changes{
            if updated.is_null(){settings.remove(field);}
            else{settings.insert(field.clone(),updated.clone());}
        }
    }
    if changes.contains_key("salesChannels"){december_bando_migration::clear_resolved_account_review(&mut state["settings"]);}
    if let Some(before)=prior_sender_settings.as_ref(){
        crate::rules::sender_profile::preserve_legacy_sender_import(before,&mut state["settings"])?;
    }
    reconcile_sender_address_metadata(&mut state["settings"],changes,&prior_address)?;
    complete_edited_legacy_sender(&mut state["settings"],changes)?;
    if let Some(before)=prior_sender_settings.as_ref(){
        validate_sender_transition(before,&state["settings"],&state["orders"])?;
    }
    if changes.contains_key("colorGuidanceGroups"){
        // Reuse the exact Rust SKU/model-family validator.
        crate::validate_native_model_groups(&state)?;
    }
    if changes.contains_key("automaticMessageTemplates"){
        crate::validate_message_templates(&state)?;
    }
    if changes.contains_key("provisionalProductNotices"){
        let before=serde_json::json!({"settings":{"provisionalProductNotices":prior_notices}});
        crate::validate_provisional_notice_transition(&before,&state)?;
    }
    if changes.contains_key("accounts"){
        crate::validation::validate_accounts(&state)?;
    }
    if ["accounts","businessProfiles","senderProfiles","salesChannels","defaultBusinessId","dispatchLocations","priceTiers"]
        .iter().any(|key|changes.contains_key(*key)){
        validate_business_directory(&state["settings"])?;
        if changes.contains_key("businessProfiles")||changes.contains_key("accounts"){
            for client in state["clients"].as_array().into_iter().flatten(){
                if client["deletedAt"].is_null(){
                    crate::validate_client_directory(&state["settings"],client)?;
                }
            }
        }
    }
    Ok(state)
}

/// Schema-v2 settings mutation, including per-field CAS and the shared SQLite
/// transaction. This performs no migrations, backups or path selection.
pub fn patch_settings_v2(
    conn:&mut Connection,is_test:bool,changes:&Value,expected:&Value
)->Result<Value,String>{
    patch_settings_v2_with_working_refs(conn,is_test,changes,expected,&[])
}

/// Host-owned, read-only explicit working-copy references. They affect only
/// directory transition checks, never the persisted business snapshot.
pub fn patch_settings_v2_with_working_refs(
    conn:&mut Connection,is_test:bool,changes:&Value,expected:&Value,working_refs:&[Value]
)->Result<Value,String>{
    let version:i64=conn.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",
        [],|row|row.get(0),
    ).map_err(|_|"운영 DB 스키마 버전 확인에 실패했습니다.".to_owned())?;
    if !crate::supported_relational_version(version){return Err("지원하지 않는 업무 DB 버전입니다.".into());}
    if changes.as_object().is_some_and(serde_json::Map::is_empty){
        return crate::read_v2_snapshot(conn);
    }
    crate::storage::update_v2_entity_if_changed(conn,true,|before|{
        let next=apply_settings_changes_with_working_refs(before.clone(),is_test,changes,expected,working_refs)?;
        Ok((next!=*before).then_some(next))
    })
}


// Account transfer only changes registry references, never order or payment history.
pub fn account_identity(account:&Value)->Option<(String,String)>{
    let bank=account["bank"].as_str()?.chars().filter(|c|!c.is_whitespace()).collect::<String>().to_lowercase();
    let canonical=match bank.as_str(){
        "kb국민은행"|"kb국민"|"국민은행"|"국민"=>"국민은행",
        "신한은행"|"신한"=>"신한은행",
        "우리은행"|"우리"=>"우리은행",
        "하나은행"|"하나"|"keb하나은행"|"keb하나"=>"하나은행",
        "nh농협은행"|"nh농협"|"농협은행"=>"농협은행",
        "ibk기업은행"|"ibk기업"|"기업은행"|"기업"=>"기업은행",
        "sc제일은행"|"sc제일"|"제일은행"=>"sc제일은행",
        "카카오뱅크"|"카카오은행"=>"카카오뱅크",
        "케이뱅크"|"k뱅크"=>"케이뱅크",
        "토스뱅크"=>"토스뱅크",
        _=>bank.as_str(),
    };
    let number=account["number"].as_str()?.chars().filter(|c|!c.is_whitespace()&&*c!='-').collect::<String>();
    if canonical.is_empty()||number.is_empty()||!number.bytes().all(|b|b.is_ascii_digit()){return None;}
    Some((canonical.to_owned(),number))
}
/// Additional registration constraints apply to newly introduced errors only.
/// Existing required-field/reference validators remain unchanged.
fn validate_account_identity_transition(before:&Value,after:&Value)->Result<(),String>{
    let rows=after.as_array().ok_or("입금 계좌 목록 형식 오류")?;
    let old=before.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let prior=|id:&str|old.iter().find(|row|row["id"].as_str()==Some(id));
    let mut seen=std::collections::HashMap::<(String,String),bool>::new();
    for row in rows{
        let id=row["id"].as_str().unwrap_or("");
        let previous=prior(id);
        // Missing fields are handled by the existing mandatory-field rule.
        let present=["bank","number"].iter().all(|key|row[*key].as_str().is_some_and(|s|!s.trim().is_empty()));
        if !present{continue;}
        let Some(identity)=account_identity(row)else{
            let retained=previous.is_some_and(|p|p["bank"]==row["bank"]&&p["number"]==row["number"]);
            if !retained{return Err("계좌번호는 숫자와 하이픈, 공백만 입력할 수 있습니다.".into());}
            continue;
        };
        let retained=previous.and_then(account_identity).as_ref()==Some(&identity);
        if let Some(earlier_retained)=seen.get_mut(&identity){
            // Every member of a retained duplicate group must have been in
            // that same identity group before; new/moved members are blocked.
            if !*earlier_retained||!retained{return Err("이미 등록된 계좌입니다.".into());}
        }else{
            seen.insert(identity,retained);
        }
    }
    Ok(())
}

fn account_references(state:&Value,id:&str)->[usize;3]{
    let settings=&state["settings"];
    let count=|key:&str|settings[key].as_array().into_iter().flatten()
        .filter(|r|r["accountId"].as_str()==Some(id)).count();
    let clients=state["clients"].as_array().into_iter().flatten().filter(|r|
        r["deletedAt"].is_null()&&r["preferredAccountId"].as_str()==Some(id)).count();
    // Keep the first slot for protocol compatibility; tax identities and
    // historical business-bound account references are not transfer targets.
    [0,count("salesChannels"),clients]
}
pub fn preview_account_transfer(state:&Value,revision:u64,source:&str)->Result<Value,String>{
    if state["revision"].as_u64()!=Some(revision){return Err("설정이 변경되었습니다. 다시 불러온 후 이전하세요.".into());}
    let accounts=state["settings"]["accounts"].as_array().ok_or("입금 계좌 목록 오류")?;
    if source.is_empty()||!accounts.iter().any(|a|a["id"].as_str()==Some(source)){
        return Err("선택한 계좌를 확인하세요.".into());
    }
    let counts=account_references(state,source);
    if counts.iter().all(|n|*n==0){return Err("이전할 계좌 연결이 없습니다.".into());}
    Ok(serde_json::json!({"revision":revision,"counts":counts}))
}
#[cfg(test)]
#[test]
fn account_transfer_excludes_historical_business_identities(){
    let state=serde_json::json!({"revision":1,"settings":{
        "accounts":[{"id":"old"},{"id":"new"}],
        "businessProfiles":[{"id":"tax","accountId":"old"}],
        "salesChannels":[{"id":"route","accountId":"old"}]},
        "clients":[{"id":"legacy","businessAccountIds":{"tax":"old"}},
            {"id":"direct","preferredAccountId":"old"}]});
    assert_eq!(preview_account_transfer(&state,1,"old").unwrap()["counts"],serde_json::json!([0,1,1]));
    let request=serde_json::json!({"sourceId":"old","existingId":"new","revision":1,
        "counts":[0,1,1],"selected":[true,false,false]});
    assert!(apply_account_transfer(&state,true,&request).is_err());
}

pub fn apply_account_transfer(state:&Value,is_test:bool,request:&Value)->Result<Value,String>{
    let revision=request["revision"].as_u64().ok_or("이전 기준 revision 누락")?;
    let source=request["sourceId"].as_str().ok_or("선택한 계좌 누락")?;
    let preview=preview_account_transfer(state,revision,source)?;
    if preview["counts"]!=request["counts"]{return Err("이전 대상이 변경되었습니다. 다시 확인하세요.".into());}
    let selected:Vec<bool>=serde_json::from_value(request["selected"].clone()).map_err(|_|"이전 대상 선택 오류")?;
    let counts:Vec<usize>=serde_json::from_value(preview["counts"].clone()).map_err(|_|"이전 대상 수 오류")?;
    if selected.len()!=3||!selected.iter().any(|v|*v)||selected.iter().zip(&counts).any(|(s,n)|*s&&*n==0){
        return Err("이전할 대상을 선택하세요.".into());
    }
    let original=&state["settings"];
    let accounts=original["accounts"].as_array().ok_or("입금 계좌 목록 오류")?;
    let source_row=accounts.iter().find(|a|a["id"].as_str()==Some(source)).ok_or("선택한 계좌 누락")?;
    let mut settings=original.clone();
    let target=if let Some(id)=request["existingId"].as_str(){
        if !request["newAccount"].is_null(){return Err("이전 대상 계좌 지정 오류".into());}
        let row=accounts.iter().find(|a|a["id"].as_str()==Some(id)).ok_or("이전 대상 계좌가 등록되어 있지 않습니다.")?;
        if id==source||account_identity(row).is_some_and(|key|Some(key)==account_identity(source_row)){
            return Err("선택한 계좌와 동일한 계좌로 이전할 수 없습니다.".into());
        }
        if account_identity(row).is_none()||row["holder"].as_str().is_none_or(|s|s.trim().is_empty()){
            return Err("이전 대상 계좌 정보를 확인하세요.".into());
        }
        id.to_owned()
    }else{
        let row=&request["newAccount"];
        let id=row["id"].as_str().filter(|s|!s.is_empty()).ok_or("신규 계좌 ID 누락")?;
        let identity=account_identity(row).ok_or("계좌번호는 숫자와 하이픈, 공백만 입력할 수 있습니다.")?;
        let holder=row["holder"].as_str().filter(|s|!s.trim().is_empty()).ok_or("예금주를 입력하세요.")?;
        if accounts.iter().any(|a|a["id"].as_str()==Some(id)||account_identity(a).as_ref()==Some(&identity)){
            return Err("이미 등록된 계좌입니다. 등록된 계좌를 사용하세요.".into());
        }
        settings["accounts"].as_array_mut().ok_or("계좌 목록 오류")?.push(serde_json::json!({
            "id":id,"bank":row["bank"],"number":row["number"],"holder":holder
        }));
        id.to_owned()
    };
    let mut next=state.clone();
    if selected[1]{
        for row in settings["salesChannels"].as_array_mut().into_iter().flatten(){
            if row["accountId"].as_str()==Some(source){row["accountId"]=serde_json::json!(target);}
        }
    }
    if selected[2]{
        for row in next["clients"].as_array_mut().into_iter().flatten(){
            if !row["deletedAt"].is_null(){continue;}
            if row["preferredAccountId"].as_str()==Some(source){row["preferredAccountId"]=serde_json::json!(target);}
        }
    }
    let mut changes=Map::new();let mut expected=Map::new();
    for key in ["accounts","salesChannels"]{
        if settings[key]!=original[key]{changes.insert(key.into(),settings[key].clone());expected.insert(key.into(),original[key].clone());}
    }
    let next=apply_settings_changes(next,is_test,&Value::Object(changes),&Value::Object(expected))?;
    crate::validation::validate_accounts(&next)?;
    for client in next["clients"].as_array().into_iter().flatten().filter(|c|c["deletedAt"].is_null()){
        crate::validate_client_directory(&next["settings"],client)?;
    }
    Ok(next)
}
pub fn transfer_account_v2(conn:&mut Connection,is_test:bool,request:&Value)->Result<Value,String>{
    crate::storage::update_v2_entity_with_color_policy(conn,true,false,|before|{
        let next=apply_account_transfer(before,is_test,request)?;
        Ok((next!=*before).then_some(next))
    })
}


fn dispatch_rows(settings:&Value)->Vec<Value>{
    settings["dispatchLocations"].as_array().cloned().unwrap_or_else(||vec![
        serde_json::json!({"id":"STORE","name":"매장","mode":"DIRECT","active":true}),
        serde_json::json!({"id":"FACTORY","name":"공장","mode":"REQUEST","active":true})
    ])
}
fn dispatch_text<'a>(row:&'a Value,key:&str)->&'a str{row[key].as_str().unwrap_or("")}
fn dispatch_list(value:&Value)->&[Value]{value.as_array().map(Vec::as_slice).unwrap_or(&[])}
fn dispatch_name(row:&Value)->String{dispatch_text(row,"name").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()}
struct DispatchCatalogRefs<'a>{
    products:std::collections::HashMap<&'a str,&'a Value>,
}
impl<'a> DispatchCatalogRefs<'a>{
    fn new(state:&'a Value)->Self{
        let mut products=std::collections::HashMap::new();
        for row in dispatch_list(&state["products"]).iter().filter(|p|!crate::archived_product(p)){
            products.insert(dispatch_text(row,"id"),row);
        }
        Self{products}
    }
}
fn dispatch_rule_owner(catalog:&DispatchCatalogRefs<'_>,id:&str,rule:&Value,source:&str)->bool{
    catalog.products.get(id).is_some_and(|p|{
        let scope=dispatch_text(rule,"dispatchLocationId");
        scope==source||(scope.is_empty()&&dispatch_text(p,"origin")==source&&crate::dispatch_tariff_matches(rule,source))
    })
}
fn dispatch_group_owner(group:&Value,source:&str)->bool{
    group["deletedAt"].is_null()&&crate::shipping_group_origin(group)==source
}
// Historical references are checked without editing or rebasing any recorded snapshot.
fn dispatch_history_reference(value:&Value,id:&str)->bool{
    match value{
        Value::Array(rows)=>rows.iter().any(|row|dispatch_history_reference(row,id)),
        Value::Object(fields)=>fields.iter().any(|(key,child)|{
            (matches!(key.as_str(),"origin"|"dispatchOrigin"|"dispatchLocationId")&&child.as_str()==Some(id))
                ||(key=="key"&&child.as_str().is_some_and(|s|s.split('|').next()==Some(id)&&s.contains('|')))
                ||dispatch_history_reference(child,id)
        }),
        _=>false
    }
}
fn dispatch_counts(state:&Value,catalog:&DispatchCatalogRefs<'_>,location:&Value)->[usize;6]{
    let id=dispatch_text(location,"id");
    let shipping=&state["shipping"];
    let products=dispatch_list(&state["products"]);
    let rules=shipping["productRules"].as_object();
    let groups=dispatch_list(&shipping["groups"]);
    let product_count=products.iter().filter(|p|!crate::archived_product(p)&&dispatch_text(p,"origin")==id).count();
    let rule_count=rules.into_iter().flatten().filter(|(pid,rule)|dispatch_rule_owner(catalog,pid,rule,id)).count();
    let group_count=groups.iter().filter(|g|dispatch_group_owner(g,id)).count();
    let historical=products.iter().filter(|p|crate::archived_product(p)&&dispatch_text(p,"origin")==id).count()
        +groups.iter().filter(|g|!g["deletedAt"].is_null()&&dispatch_text(g,"dispatchLocationId")==id).count()
        +rules.into_iter().flatten().filter(|(pid,rule)|dispatch_text(rule,"dispatchLocationId")==id&&!dispatch_rule_owner(catalog,pid,rule,id)).count()
        +dispatch_list(&shipping["combinations"]).iter().filter(|r|dispatch_text(r,"key").split('|').next()==Some(id)).count()
        +usize::from(dispatch_history_reference(&shipping["productHistory"],id))
        +usize::from(shipping["dispatchBases"].get(id).is_some())
        +groups.iter().filter(|g|dispatch_history_reference(&g["history"],id)).count()
        +["orders","queue","exports","workflow","factoryReplies","sourceLinks"].iter()
            .filter(|key|dispatch_history_reference(&state[**key],id)).count();
    [product_count,rule_count,group_count,0,
        channel_dispatch_reference_count(&state["settings"],id),historical]
}
pub fn dispatch_location_usage(state:&Value,revision:u64)->Result<Value,String>{
    if state["revision"].as_u64()!=Some(revision){return Err("업무 정보가 변경되었습니다. 저장된 설정을 다시 불러오세요.".into());}
    let mut counts=Map::new();
    let catalog=DispatchCatalogRefs::new(state);
    for location in dispatch_rows(&state["settings"]){
        counts.insert(dispatch_text(&location,"id").into(),serde_json::json!(dispatch_counts(state,&catalog,&location)));
    }
    Ok(serde_json::json!({"revision":revision,"locations":counts}))
}
pub fn validate_dispatch_location_transition(state:&Value,updated:&Value)->Result<(),String>{
    let next=updated.as_array().ok_or("출고지 목록 형식 오류")?;
    let old=dispatch_rows(&state["settings"]);
    for row in next{
        let id=dispatch_text(row,"id");
        let name=dispatch_name(row);
        let previous=old.iter().find(|r|dispatch_text(r,"id")==id);
        if row.get("senderId").is_some_and(|v|!v.is_null()&&v!="")&&
            previous.and_then(|old|old.get("senderId"))!=row.get("senderId"){
            return Err("입출고지에 기본 송하인을 지정할 수 없습니다.".into());
        }
        // New locations must declare capabilities; existing unconfigured
        // locations may remain missing, but configured ones cannot erase them.
        validate_dispatch_fulfillment(row,previous.is_none_or(|r|r.get("fulfillmentMethods").is_some()))?;
        if previous.is_none_or(|r|dispatch_name(r)!=name)&&
            next.iter().any(|r|dispatch_text(r,"id")!=id&&dispatch_name(r)==name){
            return Err("동일한 입출고지 명칭이 등록되어 있습니다.".into());
        }
    }
    let mut catalog=None;
    for row in &old{
        let id=dispatch_text(row,"id");
        let after=next.iter().find(|r|dispatch_text(r,"id")==id);
        // A mode edit preserves location identity and every reference. Existing
        // queues own their frozen mode; only removal/deactivation need this gate.
        if after.is_none_or(|r|row["active"]!=false&&r["active"]==false){
            if matches!(id,"STORE"|"FACTORY"){return Err("기존 출고 방식의 식별자는 유지해야 합니다.".into());}
            if dispatch_counts(state,catalog.get_or_insert_with(||DispatchCatalogRefs::new(state)),row).iter().any(|n|*n>0){
                return Err(format!("{} 입출고지에 연결된 업무 정보가 있어 삭제하거나 사용 중지할 수 없습니다.",dispatch_text(row,"name")));
            }
        }
    }
    Ok(())
}
// Only current catalog, tariff and sales-channel assignments may be transferred. Existing
// orders, queues, exports, combinations, archived products and rate history stay intact.
pub fn apply_dispatch_transfer(state:&Value,request:&Value)->Result<Value,String>{
    let revision=request["revision"].as_u64().ok_or("이전 기준 revision 누락")?;
    let source=request["sourceId"].as_str().ok_or("선택한 출고지 누락")?;
    let target=request["targetId"].as_str().ok_or("이전 대상 출고지 누락")?;
    let usage=dispatch_location_usage(state,revision)?;
    let counts: [usize;6]=serde_json::from_value(usage["locations"][source].clone()).map_err(|_|"선택한 출고지 확인 오류")?;
    if usage["locations"][source]!=request["counts"]{return Err("이전 대상이 변경되었습니다. 다시 확인하세요.".into());}
    let selected:[bool;5]=serde_json::from_value(request["selected"].clone()).map_err(|_|"이전 대상 선택 오류")?;
    if !selected.iter().any(|v|*v)||selected.iter().zip(counts).any(|(s,n)|*s&&n==0){return Err("이전할 대상을 선택하세요.".into());}
    let locations=dispatch_rows(&state["settings"]);
    let source_index=locations.iter().position(|r|dispatch_text(r,"id")==source).ok_or("선택한 출고지 누락")?;
    let target_index=locations.iter().position(|r|dispatch_text(r,"id")==target&&r["active"]!=false).ok_or("사용 중인 이전 대상 입출고지를 선택하세요.")?;
    if source_index==target_index{return Err("동일한 출고지로 이전할 수 없습니다.".into());}
    let mut next=state.clone();
    if selected[0]{
        for p in next["products"].as_array_mut().ok_or("상품 목록 오류")?{
            if !crate::archived_product(p)&&dispatch_text(p,"origin")==source{p["origin"]=serde_json::json!(target);}
        }
    }
    let catalog=DispatchCatalogRefs::new(state);
    let now=chrono::Utc::now().to_rfc3339();
    if selected[1]{
        let ids=state["shipping"]["productRules"].as_object().into_iter().flatten()
            .filter(|(id,rule)|dispatch_rule_owner(&catalog,id,rule,source)).map(|(id,_)|id.clone()).collect::<Vec<_>>();
        for id in ids{
            let old=state["shipping"]["productRules"][&id].clone();
            if next["shipping"]["productHistory"].is_null(){next["shipping"]["productHistory"]=serde_json::json!({});}
            if next["shipping"]["productHistory"][&id].is_null(){next["shipping"]["productHistory"][&id]=serde_json::json!([]);}
            next["shipping"]["productHistory"][&id].as_array_mut().ok_or("개별 운임 이력 오류")?.push(old.clone());
            let mut rule=old;
            rule["dispatchLocationId"]=serde_json::json!(target);
            rule["version"]=serde_json::json!(format!("dispatch-{revision}-product-{id}"));
            rule["at"]=serde_json::json!(now);
            next["shipping"]["productRules"][&id]=rule;
        }
    }
    if selected[2]{
        let mut moved=std::collections::HashSet::new();
        let groups=next["shipping"]["groups"].as_array_mut().ok_or("배송 그룹 목록 오류")?;
        for group in groups{
            if !dispatch_group_owner(group,source){continue;}
            let id=dispatch_text(group,"id").to_owned();
            moved.insert(id.clone());
            let old=group["current"].clone();
            if !old.is_object(){return Err("배송 그룹 운임 기준 오류".into());}
            if group["history"].is_null(){group["history"]=serde_json::json!([]);}
            group["history"].as_array_mut().ok_or("배송 그룹 이력 오류")?.push(old.clone());
            let mut rate=old;
            rate["version"]=serde_json::json!(format!("dispatch-{revision}-group-{id}"));
            rate["at"]=serde_json::json!(now);
            group["current"]=rate;
            group["dispatchLocationId"]=serde_json::json!(target);
        }
        for product in next["products"].as_array_mut().ok_or("상품 목록을 확인하세요.")?{
            if crate::archived_product(product){continue;}
            let Some(old)=catalog.products.get(dispatch_text(product,"id"))else{continue;};
            let group=crate::shipping_group_id_at(old,&state["shipping"],source);
            if !moved.contains(group){continue;}
            let existing=crate::shipping_group_id_at(old,&state["shipping"],target);
            if !existing.is_empty()&&existing!=group{
                return Err(format!("{} 상품에 옮길 출고지의 배송 그룹이 이미 있습니다.",dispatch_text(product,"name")));
            }
            crate::set_shipping_group_at(product,source,"")?;
            crate::set_shipping_group_at(product,target,group)?;
        }
    }
    // Reject partial selections that would disconnect an existing valid tariff,
    // activate a dormant tariff on an unrelated product, or move a scoped rate
    // to a different origin than its active product. Shared legacy groups are
    // not rewritten merely because one member changes location.
    let new_catalog=DispatchCatalogRefs::new(&next);
    let old_groups:std::collections::HashMap<_,_>=dispatch_list(&state["shipping"]["groups"]).iter()
        .filter(|g|g["deletedAt"].is_null()).map(|g|(dispatch_text(g,"id"),g)).collect();
    let new_groups:std::collections::HashMap<_,_>=dispatch_list(&next["shipping"]["groups"]).iter()
        .filter(|g|g["deletedAt"].is_null()).map(|g|(dispatch_text(g,"id"),g)).collect();
    for old in dispatch_list(&state["products"]).iter().filter(|p|!crate::archived_product(p)){
        let id=dispatch_text(old,"id");
        let Some(new)=new_catalog.products.get(id)else{continue;};
        let before_origin=dispatch_text(old,"origin");let after_origin=dispatch_text(new,"origin");
        let group_before=crate::shipping_group_id_at(old,&state["shipping"],before_origin);
        let group_after=crate::shipping_group_id_at(new,&next["shipping"],after_origin);
        let gb=old_groups.contains_key(group_before);
        let ga=new_groups.contains_key(group_after);
        let rb=&state["shipping"]["productRules"][id];
        let ra=&next["shipping"]["productRules"][id];
        let valid_before=rb.is_object()&&crate::dispatch_tariff_matches(rb,before_origin);
        let valid_after=ra.is_object()&&crate::dispatch_tariff_matches(ra,after_origin);
        if (gb&&!ga)||(valid_before&&!valid_after)||(before_origin==after_origin&&(gb!=ga||valid_before!=valid_after)){
            return Err(format!("{} 상품과 운임과 배송 그룹의 출고지가 일치하도록 이전 대상을 선택하세요.",dispatch_text(old,"name")));
        }
        if rb!=ra&&!valid_after{
            return Err("개별 운임의 상품과 이전 대상 출고지가 일치하지 않습니다.".into());
        }
        if before_origin!=after_origin&&!matches!(after_origin,"STORE"|"FACTORY")&&!ga&&!valid_after{
            return Err("이전 대상 출고지에서 사용할 운임 기준이 없는 상품이 있습니다.".into());
        }
    }
    if selected[4]{
        let channels=next["settings"]["salesChannels"].as_array_mut().ok_or("판매 경로 목록 오류")?;
        for channel in channels{
            if dispatch_text(channel,"defaultDispatchLocationId")==source{
                channel["defaultDispatchLocationId"]=serde_json::json!(target);
            }
            let allow_no_default=crate::rules::sales_channel_policy::uses_interview_intake(channel);
            let only=channel.get_mut("dispatchLocationIds").and_then(Value::as_array_mut).and_then(|ids|{
                let mut seen=std::collections::HashSet::new();
                ids.retain_mut(|id|{
                    if id.as_str()==Some(source){*id=serde_json::json!(target);}
                    id.as_str().is_some_and(|id|seen.insert(id.to_owned()))
                });
                if allow_no_default&&ids.len()==1{ids.first().cloned()}else{None}
            });
            if let Some(id)=only{
                if channel["defaultDispatchLocationId"]==""{channel["defaultDispatchLocationId"]=id;}
            }
        }
    }
    next["settings"]["dispatchLocations"]=serde_json::json!(locations);
    validate_business_directory(&next["settings"])?;
    Ok(next)
}
pub fn transfer_dispatch_v2(conn:&mut Connection,request:&Value)->Result<Value,String>{
    crate::storage::update_v2_entity_with_color_policy(conn,true,false,|before|{
        let next=apply_dispatch_transfer(before,request)?;
        Ok((next!=*before).then_some(next))
    })
}

pub fn business_registration_key(row:&Value)->String{
    row["registrationNo"].as_str().unwrap_or("").chars().filter(|c|!c.is_whitespace()&&*c!='-').collect()
}

const BUSINESS_VERIFY_FIELDS:[&str;8]=["b_no","start_dt","p_nm","b_nm","corp_no","b_sector","b_type","b_adr"];

pub fn business_lookup_number(row:&Value)->Option<String>{
    let number=business_registration_key(row);
    (number.len()==10&&number.bytes().all(|b|b.is_ascii_digit())).then_some(number)
}

pub fn business_number_classification(number:&str)->Option<(&'static str,&'static str)>{
    if number.len()!=10||!number.bytes().all(|b|b.is_ascii_digit()){return None;}
    Some(match number[3..5].parse::<u8>().ok()?{
        1..=79=>("개인사업자","개인 과세사업자 계열"),
        90..=99=>("개인사업자","개인 면세사업자 계열"),
        81|86|87|88=>("법인사업자","영리법인 본점"),
        85=>("법인사업자","영리법인 지점"),
        80=>("기타 사업자/단체","기타 개인 및 단체"),
        82=>("기타 사업자/단체","비영리법인 및 단체"),
        83=>("기타 사업자/단체","국가 및 지방자치단체"),
        84=>("기타 사업자/단체","외국법인 계열"),
        89=>("기타 사업자/단체","비법인 종교단체"),
        _=>return None,
    })
}

pub fn business_date(raw:&str)->Option<String>{
    let raw=raw.trim();
    let format=match raw.len(){
        8 if raw.bytes().all(|b|b.is_ascii_digit())=>"%Y%m%d",
        10 if raw.as_bytes()[4]==b'-'&&raw.as_bytes()[7]==b'-'
            &&raw.bytes().enumerate().all(|(i,b)|i==4||i==7||b.is_ascii_digit())=>"%Y-%m-%d",
        _=>return None,
    };
    let date=chrono::NaiveDate::parse_from_str(raw,format).ok()?;
    if chrono::Datelike::year(&date)<1{return None;}
    Some(date.format("%Y-%m-%d").to_string())
}

pub fn business_corporation_number(raw:&str)->Option<String>{
    let digits=raw.chars().filter(|c|!c.is_whitespace()&&*c!='-').collect::<String>();
    (digits.len()==13&&digits.bytes().all(|b|b.is_ascii_digit())).then_some(digits)
}

/// Distinguish malformed supplied values from missing required inputs.
pub fn business_lookup_input_error(row:&Value)->Option<(&'static str,&'static str)>{
    for (key,error) in [
        ("registrationNo","사업자등록번호 10자리를 확인하세요."),
        ("name","상호명 입력 형식을 확인하세요."),
        ("representative","대표자명 입력 형식을 확인하세요."),
        ("openingDate","개업일자를 확인하세요."),
        ("address","사업장 주소 입력 형식을 확인하세요."),
        ("industry","업태 입력 형식을 확인하세요."),
        ("category","종목 입력 형식을 확인하세요.")
    ]{
        let Some(value)=row.get(key)else{continue};
        if value.is_null()&&key!="registrationNo"{continue;}
        let Some(raw)=value.as_str()else{return Some((key,error));};
        if raw.trim().is_empty(){continue;}
        if (key=="registrationNo"&&business_lookup_number(row).is_none())||
            (key=="openingDate"&&business_date(raw).is_none()){
            return Some((key,error));
        }
    }
    None
}

pub fn business_verification_request(row:&Value)->Result<Value,&'static str>{
    if let Some((_,error))=business_lookup_input_error(row){return Err(error);}
    business_verification_request_inner(row,false)
}

// Preserve the exact historical request binding without sending hidden legacy fields.
fn business_verification_request_inner(row:&Value,legacy:bool)->Result<Value,&'static str>{
    let number=business_lookup_number(row).ok_or("사업자등록번호 10자리를 확인하세요.")?;
    let date=business_date(row["openingDate"].as_str().unwrap_or(""))
        .ok_or("개업일자를 확인하세요.")?;
    let representative=row["representative"].as_str().unwrap_or("").trim();
    if representative.is_empty(){return Err("대표자를 입력하세요.");}
    let mut request=serde_json::json!({"b_no":number,"start_dt":date.replace('-',""),
        "p_nm":representative});
    if !legacy&&row["name"].as_str().is_none_or(|s|s.trim().is_empty()){
        return Err("상호명을 입력하세요.");
    }
    for (key,api) in [("name","b_nm"),("corporationNo","corp_no"),("industry","b_sector"),("category","b_type"),("address","b_adr")]{
        if !legacy&&key=="corporationNo"{continue;}
        let raw=row[key].as_str().unwrap_or("").trim();
        if raw.is_empty(){continue;}
        request[api]=if key=="corporationNo"{
            serde_json::json!(business_corporation_number(raw).ok_or("법인등록번호 13자리를 확인하세요.")?)
        }else{serde_json::json!(raw)};
    }
    Ok(request)
}

pub fn business_verification_binding(request:&Value)->(Vec<String>,String){
    use sha2::{Digest,Sha256};
    let pairs:Vec<(&str,&str)>=BUSINESS_VERIFY_FIELDS.iter().filter_map(|&key|
        request[key].as_str().map(|value|(key,value))).collect();
    let bytes=serde_json::to_vec(&pairs).expect("string pairs serialize");
    let digest=format!("{:x}",Sha256::digest(bytes));
    (pairs.iter().map(|(key,_)|(*key).to_owned()).collect(),digest)
}

pub fn business_identity_format_error(row:&Value,prior:Option<&Value>)->Option<&'static str>{
    for (key,error) in [("openingDate","개업일자 형식을 확인하세요."),("corporationNo","법인등록번호 13자리를 확인하세요.")]{
        if prior.is_some_and(|old|old.get(key)==row.get(key)){continue;}
        let Some(value)=row.get(key)else{continue};
        let Some(raw)=value.as_str()else{return Some(error)};
        if raw.trim().is_empty(){continue;}
        let canonical=if key=="openingDate"{business_date(raw)}else{
            business_corporation_number(raw).map(|n|format!("{}-{}",&n[..6],&n[6..]))
        };
        if canonical.as_deref()!=Some(raw){return Some(error);}
    }
    for (key,error) in [("representative","대표자명 입력 형식을 확인하세요."),
        ("name","상호명 입력 형식을 확인하세요."),("address","사업장 주소 입력 형식을 확인하세요."),
        ("industry","업태 입력 형식을 확인하세요."),("category","종목 입력 형식을 확인하세요.")]{
        if prior.is_some_and(|old|old.get(key)==row.get(key)){continue;}
        if row.get(key).is_some_and(|value|!value.is_null()&&!value.is_string()){return Some(error);}
    }
    if !prior.is_some_and(|old|old.get("email")==row.get("email")){
        if let Some(value)=row.get("email").filter(|value|!value.is_null()){
            let Some(raw)=value.as_str()else{return Some("이메일 형식을 확인하세요.");};
            if !raw.is_empty()&&!raw.split_once('@').is_some_and(|(local,domain)|
                !local.is_empty()&&!domain.is_empty()&&!domain.contains('@')&&
                !raw.chars().any(|c|c.is_whitespace()||c.is_control())){
                return Some("이메일 형식을 확인하세요.");
            }
        }
    }
    if !prior.is_some_and(|old|old.get("subBusinessNo")==row.get("subBusinessNo")){
        if let Some(value)=row.get("subBusinessNo"){
            if value.as_str().is_none_or(|s|!s.is_empty()&&(s.len()!=4||!s.bytes().all(|b|b.is_ascii_digit()))){
                return Some("종사업장번호는 숫자 4자리를 입력하세요.");
            }
        }
    }
    None
}

fn business_checked_at(value:&Value)->bool{
    value.as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok())
        .is_some_and(|dt|dt.offset().local_minus_utc()==0)
}

pub fn business_status_valid(status:&Value)->bool{
    let Some(fields)=status.as_object()else{return false};
    if !business_checked_at(&status["checkedAt"]){return false;}
    match status["result"].as_str(){
        Some("notFound")=>fields.len()==2,
        Some("found")=>{
            const TEXT:[&str;6]=["statusCode","statusName","taxTypeCode","taxTypeName","previousTaxTypeCode","previousTaxTypeName"];
            const DATES:[&str;3]=["closedDate","taxTypeChangeDate","invoiceApplyDate"];
            fields.keys().all(|key|matches!(key.as_str(),"result"|"checkedAt"|"unitTaxClosure")
                ||TEXT.contains(&key.as_str())||DATES.contains(&key.as_str()))
                &&TEXT[..4].iter().all(|key|status[*key].as_str().is_some_and(|s|!s.trim().is_empty()))
                &&TEXT[4..].iter().all(|key|status.get(*key).is_some_and(|v|v.is_null()||v.as_str().is_some_and(|s|!s.trim().is_empty())))
                &&DATES.iter().all(|key|status.get(*key).is_some_and(|v|v.is_null()||
                    v.as_str().is_some_and(|s|business_date(s).as_deref()==Some(s))))
                &&status.get("unitTaxClosure").is_some_and(|v|v.is_null()||v.is_boolean())
        }
        _=>false,
    }
}

/// Validate newly acquired NTS status against the documented code/name pairs.
/// Historical status uses business_status_valid for read compatibility.
pub fn business_status_response_valid(status:&Value)->bool{
    if !business_status_valid(status){return false;}
    if status["result"]=="notFound"{return true;}
    let same_name=|value:&Value,expected:&str|value.as_str().is_some_and(|name|
        name.chars().filter(|c|!c.is_whitespace()).eq(expected.chars().filter(|c|!c.is_whitespace())));
    let expected_state=match status["statusCode"].as_str(){
        Some("01")=>"계속사업자",
        Some("02")=>"휴업자",
        Some("03")=>"폐업자",
        _=>return false,
    };
    if !same_name(&status["statusName"],expected_state){return false;}
    let tax_name=|code:&str|match code{
        "01"=>Some("부가가치세 일반과세자"),
        "02"=>Some("부가가치세 간이과세자"),
        "03"=>Some("부가가치세 과세특례자"),
        "04"=>Some("부가가치세 면세사업자"),
        "05"=>Some("수익사업을 영위하지 않는 비영리법인이거나 고유번호가 부여된 단체,국가기관 등"),
        "06"=>Some("고유번호가 부여된 단체"),
        "07"=>Some("부가가치세 간이과세자(세금계산서 발급사업자)"),
        _=>None,
    };
    let Some(expected_tax)=status["taxTypeCode"].as_str().and_then(tax_name)else{return false;};
    if !same_name(&status["taxTypeName"],expected_tax){return false;}
    let previous_name=&status["previousTaxTypeName"];
    match status["previousTaxTypeCode"].as_str(){
        // Optional properties may be absent independently in the API.
        None=>true,
        Some(code @ ("01"|"02"|"07"|"99"))=>{
            let expected=if code=="99"{"해당없음"}else{tax_name(code).expect("known previous tax code")};
            previous_name.is_null()||same_name(previous_name,expected)
        }
        _=>false,
    }
}

fn business_verification_matches(row:&Value,verification:&Value,legacy:bool)->bool{
    let Some(fields)=verification.as_object()else{return false};
    if fields.len()!=4||!business_checked_at(&verification["checkedAt"])||
        !matches!(verification["result"].as_str(),Some("matched"|"notMatched")){return false;}
    let request=if legacy{business_verification_request_inner(row,true)}else{business_verification_request(row)};
    let Ok(request)=request else{return false};
    let (names,digest)=business_verification_binding(&request);
    verification["fields"]==serde_json::json!(names)&&verification["requestDigest"].as_str()==Some(digest.as_str())
}
pub fn business_verification_valid(row:&Value,verification:&Value)->bool{
    // Read compatibility only: historical bindings do not authorize a new confirmation.
    business_verification_matches(row,verification,false)||business_verification_matches(row,verification,true)
}

/// Current request scope only. The digest is not a signature from NTS.
pub fn business_verification_current(row:&Value)->bool{
    business_official_error(row).is_none()&&
        business_verification_matches(row,&row["officialBusiness"]["verification"],false)
}

pub fn business_official_error(row:&Value)->Option<&'static str>{
    let info=row.get("officialBusiness")?;
    let bad="국세청 조회 정보가 현재 입력과 일치하지 않습니다. 다시 조회하거나 확인 정보를 제거하세요.";
    let Some(fields)=info.as_object()else{return Some(bad)};
    let Some(number)=business_lookup_number(row)else{return Some(bad)};
    if info["registrationNo"].as_str()!=Some(number.as_str())||
        fields.keys().any(|key|!matches!(key.as_str(),"registrationNo"|"status"|"verification"))||
        (info.get("status").is_none()&&info.get("verification").is_none()){
        return Some(bad);
    }
    if info.get("status").is_some_and(|v|!business_status_valid(v))||
        info.get("verification").is_some_and(|v|!business_verification_valid(row,v))||
        (info["verification"]["result"]=="matched"&&info["status"]["result"]!="found"){
        return Some(bad);
    }
    None
}

pub fn business_registration_error(rows:&[Value],row:&Value)->Option<&'static str>{
    let id=dispatch_text(row,"id");
    let number=business_registration_key(row);
    let prior=rows.iter().find(|r|!id.is_empty()&&dispatch_text(r,"id")==id);
    if row.get("registrationNo").is_some_and(|value|!value.is_string())&&
        !prior.is_some_and(|old|old.get("registrationNo")==row.get("registrationNo")){
        return Some("사업자등록번호는 문자열로 입력하세요.");
    }
    if prior.is_some_and(|r|business_registration_key(r)==number){return None;}
    if number.is_empty(){return None;}
    if number.len()!=10||!number.bytes().all(|b|b.is_ascii_digit()){return Some("사업자등록번호 10자리를 확인하세요.");}
    if rows.iter().any(|r|dispatch_text(r,"id")!=id&&business_registration_key(r)==number){
        return Some("동일한 사업자등록번호가 등록되어 있습니다.");
    }
    None
}
// The retired client default is not a business reference. The independent
// program default is checked separately in business_usage_counts.
fn business_record_reference(value:&Value,id:&str)->bool{
    match value{
        Value::Array(rows)=>rows.iter().any(|r|business_record_reference(r,id)),
        Value::Object(fields)=>fields.iter().any(|(key,child)|
            (key=="businessId"&&child.as_str()==Some(id))
                ||(key=="businessAccountIds"&&child.as_object().is_some_and(|m|m.contains_key(id)))
                ||business_record_reference(child,id)),
        _=>false
    }
}
// The egui host supplies only explicit selections, never a quote projection.
// A retained source for a confirmed/deleted order is not a working reference;
// the actual order/history already owns that protection.
fn working_directory_reference_count(state:&Value,working_refs:&[Value],key:&str,id:&str)->usize{
    if id.is_empty(){return 0;}
    let orders=dispatch_list(&state["orders"]);
    working_refs.iter().filter(|reference|
        reference[key].as_str()==Some(id)&&!orders.iter().any(|order|
            order["id"]==reference["id"]&&(
                !dispatch_text(order,"confirmedAt").is_empty()||!order["deletedAt"].is_null()
                ||order[key].as_str()==Some(id)
            ))
    ).count()
}
// Current configuration, working orders and immutable history are deliberately
// separate: closing a business must not erase its historical identity.
fn catalog_reference_count(state:&Value,key:&str)->usize{
    let root=crate::category_root_id(key);
    dispatch_list(&state["products"]).iter().filter(|p|
        crate::product_catalog_key(p)==key||
        p["categories"].as_array().into_iter().flatten().any(|id|id.as_str()==Some(root.as_str()))).count()
        +dispatch_list(&state["categories"]).iter().filter(|c|c["parentId"].as_str()==Some(root.as_str())).count()
}
fn business_usage_counts(state:&Value,row:&Value,working_refs:&[Value])->[usize;5]{
    let id=dispatch_text(row,"id");
    let settings=&state["settings"];
    let channels=dispatch_list(&settings["salesChannels"]);
    let clients=dispatch_list(&state["clients"]);
    let orders=dispatch_list(&state["orders"]);
    [
        usize::from(settings["defaultBusinessId"].as_str()==Some(id)),
        channels.iter().filter(|c|c["businessId"].as_str()==Some(id)&&c["active"]!=false).count(),
        clients.iter().filter(|c|c["deletedAt"].is_null()&&business_record_reference(c,id)).count(),
        orders.iter().filter(|o|o["businessId"].as_str()==Some(id)&&o["confirmedAt"].as_str().is_none_or(str::is_empty)&&o["deletedAt"].is_null()).count()
            +working_directory_reference_count(state,working_refs,"businessId",id),
        catalog_reference_count(state,crate::business_catalog_key(row))
            +orders.iter().filter(|o|business_record_reference(o,id)).count()
            +channels.iter().filter(|c|c["businessId"].as_str()==Some(id)&&c["active"]==false).count()
            +clients.iter().filter(|c|!c["deletedAt"].is_null()&&business_record_reference(c,id)).count()
            +["queue","exports","workflow","factoryReplies","sourceLinks"].iter().filter(|key|business_record_reference(&state[**key],id)).count()
    ]
}
pub fn validate_business_profile_transition(state:&Value,updated:&Value)->Result<(),String>{
    validate_business_profile_transition_with_working_refs(state,updated,&[])
}
pub fn validate_business_profile_transition_with_working_refs(state:&Value,updated:&Value,working_refs:&[Value])->Result<(),String>{
    let rows=updated.as_array().ok_or("사업자 목록 형식 오류")?;
    let old=dispatch_list(&state["settings"]["businessProfiles"]);
    for row in rows{
        if let Some(error)=business_registration_error(old,row){return Err(error.into());}
        let number=business_registration_key(row);
        let id=dispatch_text(row,"id");
        let prior=old.iter().find(|r|dispatch_text(r,"id")==id);
        if let Some(error)=business_identity_format_error(row,prior){return Err(error.into());}
        if row.get("officialBusiness").is_some()&&prior.is_none_or(|previous|
            ["registrationNo","openingDate","representative","name","corporationNo","industry","category","address","officialBusiness"]
                .iter().any(|key|previous.get(*key)!=row.get(*key))){
            if let Some(error)=business_official_error(row){return Err(error.into());}
            let status=row["officialBusiness"].get("status");
            // Preserve unchanged historical evidence, but do not promote
            // historical status through a new matched verification.
            let mut validate_status=prior.is_none_or(|previous|
                previous["officialBusiness"].get("status")!=status);
            if let Some(verification)=row["officialBusiness"].get("verification"){
                let unchanged=prior.is_some_and(|previous|
                    previous["officialBusiness"].get("verification")==Some(verification)&&
                    ["registrationNo","openingDate","representative","name","corporationNo","industry","category","address"]
                        .iter().all(|key|previous.get(*key)==row.get(*key)));
                if !unchanged{
                    if !business_verification_current(row){
                        return Err("현재 등록정보의 검증 범위가 아닙니다. 다시 조회하세요.".into());
                    }
                    validate_status|=verification["result"]=="matched";
                }
            }
            if validate_status&&status.is_some_and(|status|!business_status_response_valid(status)){
                return Err("국세청 사업자 상태 또는 과세유형 응답이 올바르지 않습니다. 다시 조회하세요.".into());
            }
        }
        if let Some(previous)=prior{
            if previous.get("legacyCatalogKey").is_some()&&previous.get("legacyCatalogKey")!=row.get("legacyCatalogKey"){
                return Err("확정된 기존 상품군 연결은 변경할 수 없습니다.".into());
            }
            if crate::business_catalog_key(previous)!=crate::business_catalog_key(row)
                &&catalog_reference_count(state,crate::business_catalog_key(previous))>0{
                return Err("이미 상품이나 분류가 등록된 사업자의 상품군은 변경할 수 없습니다.".into());
            }
        }
        if row.get("legacyCatalogKey").is_some()&&prior.is_none_or(|r|r.get("legacyCatalogKey")!=row.get("legacyCatalogKey"))
            &&!crate::catalog_roots(state).iter().any(|r|r["id"].as_str()==Some(crate::category_root_id(crate::business_catalog_key(row)).as_str())){
            return Err("연결할 기존 상품군이 존재하지 않습니다.".into());
        }
        if !number.is_empty()&&prior.is_none_or(|r|business_registration_key(r)!=number)&&
            rows.iter().any(|r|dispatch_text(r,"id")!=id&&business_registration_key(r)==number){
            return Err("동일한 사업자등록번호가 등록되어 있습니다.".into());
        }
    }
    for row in old{
        let after=rows.iter().find(|r|r["id"]==row["id"]);
        let removing=after.is_none();
        let stopping=after.is_some_and(|r|r["active"]==false&&row["active"]!=false);
        let number=business_registration_key(row);
        let changing_number=!number.is_empty()&&after.is_some_and(|r|business_registration_key(r)!=number);
        if !(removing||stopping||changing_number){continue;}
        let usage=business_usage_counts(state,row,working_refs);
        if (removing||changing_number)&&usage.iter().any(|n|*n>0){
            return Err("연결된 업무 또는 기존 기록이 있는 사업자는 삭제하거나 사업자등록번호를 변경할 수 없습니다.".into());
        }
        if stopping&&usage[..4].iter().any(|n|*n>0){
            return Err("사용 중인 기본 사업자, 판매 경로, 거래처 또는 미확정 주문의 연결을 먼저 변경하세요.".into());
        }
    }
    Ok(())
}
pub fn business_profile_usage(state:&Value)->Value{
    business_profile_usage_with_working_refs(state,&[])
}
pub fn business_profile_usage_with_working_refs(state:&Value,working_refs:&[Value])->Value{
    let mut usage=Map::new();
    for row in dispatch_list(&state["settings"]["businessProfiles"]){
        usage.insert(dispatch_text(row,"id").to_owned(),serde_json::json!(business_usage_counts(state,row,working_refs)));
    }
    Value::Object(usage)
}

pub use crate::rules::settings_accounts::sales_channel_platform_key;
fn channel_uses_cafe24(row:&Value)->bool{
    row["intakeSources"].as_array().map_or_else(||sales_channel_platform_key(row)=="cafe24",
        |sources|sources.iter().any(|source|source=="cafe24"))
}

fn channel_mall_key(row:&Value)->Option<(String,String)>{
    if !channel_uses_cafe24(row){return None;}
    let mall=dispatch_text(row,"mallId").trim().to_ascii_lowercase();
    if mall.is_empty(){return None;}
    let shop=dispatch_text(row,"shopNo").trim();
    let shop=if shop.is_empty(){"1".to_owned()}else{shop.parse::<u64>().ok().filter(|v|*v>0)?.to_string()};
    Some((mall,shop))
}
pub fn sales_channel_error(settings:&Value,rows:&[Value],row:&Value)->Option<&'static str>{
    let id=dispatch_text(row,"id");
    let old=rows.iter().find(|r|!id.is_empty()&&dispatch_text(r,"id")==id);
    let name=dispatch_name(row);
    if name.is_empty(){return Some("판매 경로 명칭을 입력하세요.");}
    if old.is_none_or(|r|dispatch_name(r)!=name)&&rows.iter().any(|r|dispatch_text(r,"id")!=id&&dispatch_name(r)==name){
        return Some("동일한 판매 경로 명칭이 등록되어 있습니다.");
    }
    let platform=sales_channel_platform_key(row);
    let interview=crate::rules::sales_channel_policy::uses_interview_intake(row);
    if row.get("intakeSources").is_some()&&!interview{
        return Some("주문을 받는 곳을 확인하세요.");
    }
    if interview&&old.is_none_or(|r|r.get("intakeSources")!=row.get("intakeSources")){
        let sources=row["intakeSources"].as_array().expect("validated order sources");
        let malls=sources.iter().filter(|source|matches!(source.as_str(),Some("cafe24"|"smartstore"|"coupang"|"online"))).count();
        if malls>0&&malls<sources.len(){
            return Some("쇼핑몰 주문과 직접 받은 주문은 별도 판매 경로로 등록하세요.");
        }
        if malls>1{
            return Some("판매 경로마다 온라인 쇼핑몰을 하나만 선택하세요.");
        }
        if sources.iter().any(|source|source=="online")&&dispatch_text(row,"onlineMallName").trim().is_empty(){
            return Some("쇼핑몰 이름을 입력하세요.");
        }
    }
    if !interview&&platform.is_empty()&&old.is_none_or(|r|sales_channel_platform_key(r)!=platform){
        return Some("플랫폼을 선택하세요.");
    }
    // Existing raw platform values are preserved; validate new combinations
    // at the Rust save boundary, including custom platform text aliases.
    let current=row["policy"]["version"].as_u64()==Some(crate::rules::sales_channel_policy::CURRENT_VERSION);
    if interview&&!current{return Some("주문 유형을 확인하세요.");}
    if current&&!interview&&
        old.is_none_or(|r|r["policy"]["version"]!=row["policy"]["version"]||
            r["policy"]["transactionType"]!=row["policy"]["transactionType"]||r["platform"]!=row["platform"]||
            (r["active"]==false&&row["active"]!=false)){
        let transaction=dispatch_text(&row["policy"],"transactionType");
        if !matches!(transaction,"B2B"|"B2C"){return Some("거래 유형을 먼저 선택하세요.");}
        if !crate::rules::settings_accounts::platform_allowed_for_transaction(&platform,transaction){
            return Some("거래 유형에 맞는 플랫폼을 선택하세요.");
        }
    }
    let business=dispatch_text(row,"businessId");
    if row["active"]!=false&&old.is_none_or(|r|r["businessId"]!=row["businessId"]||r["active"]==false)&&
        ((!current&&business.is_empty())||(!business.is_empty()&&
            !dispatch_list(&settings["businessProfiles"]).iter().any(|r|dispatch_text(r,"id")==business&&r["active"]!=false))){
        return Some("사용 중인 사업자를 선택하세요.");
    }
    let origin=dispatch_text(row,"defaultDispatchLocationId");
    if !origin.is_empty()&&!dispatch_rows(settings).iter().any(|r|dispatch_text(r,"id")==origin&&r["active"]!=false){
        return Some("사용 중인 기본 출고지를 선택하세요.");
    }
    if channel_uses_cafe24(row)&&old.is_none_or(|r|!channel_uses_cafe24(r)||r["mallId"]!=row["mallId"]||r["shopNo"]!=row["shopNo"]){
        let shop=dispatch_text(row,"shopNo").trim();
        if !shop.is_empty()&&shop.parse::<u64>().ok().is_none_or(|n|n==0){return Some("멀티쇼핑몰 번호를 확인하세요.");}
        if let Some(key)=channel_mall_key(row){
            if rows.iter().any(|r|dispatch_text(r,"id")!=id&&channel_mall_key(r).as_ref()==Some(&key)){
                return Some("동일한 카페24 쇼핑몰이 등록되어 있습니다.");
            }
        }
    }
    None
}
fn channel_record_reference(value:&Value,id:&str)->bool{
    match value{
        Value::Array(rows)=>rows.iter().any(|r|channel_record_reference(r,id)),
        Value::Object(fields)=>fields.iter().any(|(key,child)|
            (key=="salesChannelId"&&child.as_str()==Some(id))||
            (key=="salesChannelIds"&&child.as_array().is_some_and(|ids|ids.iter().any(|value|value.as_str()==Some(id))))||
            channel_record_reference(child,id)),
        _=>false
    }
}
fn channel_usage_counts(state:&Value,id:&str,working_refs:&[Value])->[usize;2]{
    let orders=dispatch_list(&state["orders"]);
    [orders.iter().filter(|o|o["salesChannelId"].as_str()==Some(id)&&dispatch_text(o,"confirmedAt").is_empty()&&o["deletedAt"].is_null()).count()
        +working_directory_reference_count(state,working_refs,"salesChannelId",id),
        orders.iter().filter(|o|channel_record_reference(o,id)||
            (dispatch_text(o,"salesChannelId").trim().is_empty()&&
                state["settings"][december_bando_migration::HISTORICAL_CHANNELS]
                    [dispatch_text(o,"id")].as_str()==Some(id))).count()
            +["queue","exports","workflow","factoryReplies","sourceLinks","products","productMappings","variantMappings"].iter()
                .filter(|key|channel_record_reference(&state[**key],id)).count()]
}
fn channel_removal_counts(state:&Value,id:&str,working_refs:&[Value])->[usize;2]{
    use crate::rules::history::{self,FACTORY_REPLIED,DISPATCH_REPLIED,DELIVERY_COMPLETE,QUICK_COMPLETE,HANDOVER_COMPLETE};
    let deleted_groups=history::orders_with_only_deleted_groups(state);
    let active_orders=dispatch_list(&state["orders"]).iter().filter(|order|{
        let order_id=dispatch_text(order,"id");
        channel_record_reference(order,id)&&order["deletedAt"].is_null()&&
            (order_id.is_empty()||(!deleted_groups.contains(order_id)&&
                !matches!(history::status(state,order_id).as_str(),
                    FACTORY_REPLIED|DISPATCH_REPLIED|DELIVERY_COMPLETE|QUICK_COMPLETE|HANDOVER_COMPLETE)))
    }).count()+working_directory_reference_count(state,working_refs,"salesChannelId",id);
    let products=["products","productMappings","variantMappings"].iter().map(|key|{
        let entries=&state[*key];
        entries.as_array().map_or_else(||usize::from(channel_record_reference(entries,id)),
            |rows|rows.iter().filter(|row|row["deletedAt"].is_null()&&channel_record_reference(row,id)).count())
    }).sum();
    [active_orders,products]
}

pub fn sales_channel_usage(state:&Value)->Value{
    sales_channel_usage_with_working_refs(state,&[])
}
pub fn sales_channel_usage_with_working_refs(state:&Value,working_refs:&[Value])->Value{
    let mut result=Map::new();
    for row in dispatch_list(&state["settings"]["salesChannels"]){
        let id=dispatch_text(row,"id");
        let [working,history]=channel_usage_counts(state,id,working_refs);
        let [unfinished,products]=channel_removal_counts(state,id,working_refs);
        result.insert(id.into(),serde_json::json!([working,history,unfinished,products]));
    }
    Value::Object(result)
}
pub fn validate_sales_channel_transition(state:&Value,settings:&Value)->Result<(),String>{
    validate_sales_channel_transition_with_working_refs(state,settings,&[])
}
pub fn validate_sales_channel_transition_with_working_refs(state:&Value,settings:&Value,working_refs:&[Value])->Result<(),String>{
    validate_legacy_intake_routes(settings)?;
    let old=dispatch_list(&state["settings"]["salesChannels"]);
    let next=dispatch_list(&settings["salesChannels"]);
    for row in next{
        if let Some(error)=sales_channel_error(settings,old,row){return Err(error.into());}
        let id=dispatch_text(row,"id");
        let prior=old.iter().find(|r|dispatch_text(r,"id")==id);
        if prior.is_none()&&dispatch_list(&state["settings"]["retiredSalesChannels"]).iter()
            .any(|r|dispatch_text(r,"id")==id){
            return Err("이전에 삭제한 판매 경로의 식별자는 다시 사용할 수 없습니다.".into());
        }
        if row.get("showInReception").is_some_and(|value|!value.is_boolean()){
            return Err("접수창 표시 설정을 확인하세요.".into());
        }
        use crate::rules::sales_channel_policy::{read_channel_policy,ChannelPolicy,FreightPolicy,LEGACY_TEMPLATES,legacy_template_policy};
        let parsed=read_channel_policy(row)?;
        let policy_changed=prior.and_then(|r|r.get("policy"))!=row.get("policy");
        let current=matches!(&parsed,Some(ChannelPolicy::Current(_)));
        use crate::rules::sales_channel_policy::pending_legacy_intake_route;
        // Only the upgrade writer creates incomplete registrations. Ordinary
        // edits must finish the policy; unrelated unchanged rows stay valid.
        if prior!=Some(row)&&(pending_legacy_intake_route(row).is_some()||
            (prior.is_some_and(|old|pending_legacy_intake_route(old).is_some())&&!current)){
            return Err("기존 판매 경로의 연결 정보를 먼저 확인하세요.".into());
        }
        if policy_changed{
            // A confirmed legacy order has no v2 frozen terms. Reusing its
            // channel ID for a v2 policy would make the historical order
            // resolve against the new registry contract, even while staged.
            // Do not infer or backfill historical policy from today's settings.
            if current&&prior.is_some_and(|r|
                r["policy"]["version"].as_u64()!=Some(crate::rules::sales_channel_policy::CURRENT_VERSION))&&
                dispatch_list(&state["orders"]).iter().any(|order|
                    dispatch_text(order,"salesChannelId")==id&&
                    (!order["confirmedAt"].is_null()||order["pricesLocked"]==true)&&
                    order.pointer("/confirmationSnapshot/salesChannelTerms").is_none()){
                return Err("기존 확정 주문이 연결된 판매 경로의 정책을 전환할 수 없습니다.".into());
            }
            if prior.is_some_and(|r|r.get("policy").is_some())&&!current{
                return Err("등록된 업무 정책을 제거하거나 이전 정책으로 되돌릴 수 없습니다.".into());
            }
            let policy=parsed.as_ref().ok_or("판매 경로 업무 정책 누락")?;
            if let ChannelPolicy::Legacy(legacy)=policy{
                if !LEGACY_TEMPLATES.iter().any(|(key,_)|legacy_template_policy(key).ok().as_ref()==Some(legacy)){
                    return Err("지원하는 기존 업무 경로를 선택하세요.".into());
                }
                if prior.is_none()&&row["active"]!=false{
                    return Err("새 이전 판매 경로는 사용 중지 상태로 등록하세요.".into());
                }
            }
            if prior.is_some()&&channel_usage_counts(state,id,working_refs)[0]>0{
                return Err("미확정 주문에 적용된 업무 정책을 변경하기 전에 주문을 확인하세요.".into());
            }
        }
        if policy_changed||(current&&prior!=Some(row)){
            if current&&policy_changed&&prior.is_some_and(|r|r["active"]!=false&&
                r["policy"]["version"].as_u64()!=Some(crate::rules::sales_channel_policy::CURRENT_VERSION)){
                return Err("사용 중인 기존 판매 경로를 신규 정책으로 변경하기 전에 업무 연결을 확인하세요.".into());
            }
            validate_channel_policy_refs(settings,row)?;
            if let Some(FreightPolicy::RegisteredTariff(tariff))=parsed.as_ref().and_then(|p|p.freight()){
                if crate::rules::amount_freight::selectable_amount_tariff(&state["shipping"],tariff)?.is_none(){
                    return Err("등록된 금액별 운임 정책을 선택하세요.".into());
                }
            }
        }
        if prior.is_none_or(|r|dispatch_name(r)!=dispatch_name(row))&&next.iter().any(|r|dispatch_text(r,"id")!=id&&dispatch_name(r)==dispatch_name(row)){
            return Err("동일한 판매 경로 명칭이 등록되어 있습니다.".into());
        }
        if let Some(key)=channel_mall_key(row){
            if prior.and_then(channel_mall_key).as_ref()!=Some(&key)&&next.iter().any(|r|dispatch_text(r,"id")!=id&&channel_mall_key(r).as_ref()==Some(&key)){
                return Err("동일한 카페24 쇼핑몰이 등록되어 있습니다.".into());
            }
        }
    }
    for row in old{
        let id=dispatch_text(row,"id");
        let after=next.iter().find(|r|dispatch_text(r,"id")==id);
        let removed=after.is_none();
        let changed=after.is_some_and(|r|(r["active"]==false&&row["active"]!=false)||r["businessId"]!=row["businessId"]);
        // Preserve the old platform constraint for historical execution.
        // Current rows resolve by their explicit policy and frozen terms.
        let b2b_changed=after.is_some_and(|r|
            row["policy"]["version"]!=crate::rules::sales_channel_policy::CURRENT_VERSION&&
            (sales_channel_platform_key(row)=="b2b")!=(sales_channel_platform_key(r)=="b2b"));
        if removed||changed||b2b_changed{
            let counts=channel_usage_counts(state,id,working_refs);
            if b2b_changed&&counts.iter().any(|n|*n>0){
                return Err("연결된 주문 또는 기존 업무 기록이 있어 B2B 접수 유형을 변경할 수 없습니다.".into());
            }
            if removed{
                let [unfinished,products]=channel_removal_counts(state,id,working_refs);
                if unfinished>0{
                    return Err(format!("이 판매 경로로 처리 중인 주문이 {unfinished}건 있습니다. 주문을 완료하거나 삭제한 뒤 다시 시도하세요."));
                }
                if products>0{
                    return Err("이 판매 경로를 사용하는 상품이 있습니다. 상품의 판매 경로를 변경한 뒤 다시 시도하세요.".into());
                }
            }
            if changed&&counts[0]>0{
                return Err("연결된 주문 또는 기존 업무 기록이 있습니다.".into());
            }
        }
    }
    Ok(())
}
pub fn channel_dispatch_reference_count(settings:&Value,id:&str)->usize{
    dispatch_list(&settings["salesChannels"]).iter().filter(|row|dispatch_text(row,"defaultDispatchLocationId")==id||
        row["dispatchLocationIds"].as_array().is_some_and(|ids|ids.iter().any(|value|value.as_str()==Some(id)))).count()
}


#[cfg(test)]
mod legacy_channel_migration_tests{
    #[test]
    fn linked_sender_settings_patch_does_not_rewrite_import_fields(){
        use serde_json::json;
        let original=json!([{"id":"s","name":"구 송하인","address":"구 주소","phone":"02-123-0000","legacyDefault":true}]);
        let state=json!({"settings":{"senderName":"구 송하인","senderAddress":"구 주소","senderPhone":"02-123-0000","senderProfiles":original},
            "orders":[{"id":"saved","senderSnapshot":{"address":"과거 발송 주소"}}]});
        let mut profiles=original.clone();
        profiles[0]["address"]=json!("현재 기본주소");
        profiles[0]["detailAddress"]=json!("상세주소");
        let expected=json!({"senderProfiles":original});
        let next=super::apply_settings_changes_with_working_refs(state.clone(),false,&json!({"senderProfiles":profiles}),&expected,&[]).unwrap();
        assert_eq!(next["settings"]["senderAddress"],state["settings"]["senderAddress"]);
        assert_eq!(next["settings"]["senderProfiles"][0]["address"],"현재 기본주소");
        assert_eq!(next["orders"],state["orders"]);
        let mut disabled=profiles;
        disabled[0]["active"]=json!(false);
        assert!(super::apply_settings_changes_with_working_refs(state,false,&json!({"senderProfiles":disabled}),&expected,&[]).is_err());
    }
    use super::*;
    use serde_json::json;
    use crate::rules::sales_channel_policy::stage_legacy_channel;

    fn fixture()->Value{
        json!({"settings":{"businessProfiles":[{"id":"b","name":"가상 사업자","active":true,"senderId":"s"}],
            "senderProfiles":[{"id":"s","name":"가상 송하인","active":true}],
            "salesChannels":[{"id":"c","name":"기존 경로","businessId":"b","platform":"B2B 접수","active":true}]},
            "orders":[],"shipping":{}})
    }
    #[test]
    fn retired_client_business_default_is_not_a_live_business_reference(){
        let mut state=json!({"settings":{"businessProfiles":[{"id":"b","name":"Example"}]},
            "clients":[{"id":"client","defaultBusinessId":"b"}],
            "orders":[{"id":"confirmed","confirmedAt":"2026-12-05","businessId":"b"}]});
        let row=state["settings"]["businessProfiles"][0].clone();
        assert_eq!(business_usage_counts(&state,&row,&[]),[0,0,0,0,1]);
        state["settings"]["defaultBusinessId"]=json!("b");
        assert_eq!(business_usage_counts(&state,&row,&[]),[1,0,0,0,1]);
    }

    #[test]
    fn migration_keeps_channel_identity_and_rejects_working_order(){
        let state=fixture();
        let mut next=state["settings"].clone();
        next["salesChannels"][0]=stage_legacy_channel(&next["salesChannels"][0],"DEALER").unwrap();
        assert!(validate_sales_channel_transition(&state,&next).is_ok());
        let mut busy=state.clone();
        busy["orders"]=json!([{"id":"o","salesChannelId":"c"}]);
        assert!(validate_sales_channel_transition(&busy,&next).is_err());
        busy["orders"][0]["confirmedAt"]=json!("2026-12-14");
        assert!(validate_sales_channel_transition(&busy,&next).is_ok());
        assert_eq!(state["settings"]["salesChannels"][0]["id"],next["salesChannels"][0]["id"]);
        next["businessProfiles"][0]["senderId"]=json!("");
        assert!(validate_sales_channel_transition(&state,&next).is_err());
    }
    #[test]
    fn bando_first_upgrade_and_pending_recovery_activate_all_three_routes(){
        use crate::rules::sales_channel_policy::{LEGACY_DIRECT_ROUTE,LEGACY_TEMPLATES};
        use crate::rules::amount_freight::{LEGACY_DIRECT_TARIFF_ID,LEGACY_DIRECT_TARIFF};
        let state=json!({"settings":{"defaultBusinessId":"stand","businessProfiles":[
                {"id":"stand","name":"반도스탠드","legacyCatalogKey":"BANDOSTAND","senderId":"s","active":true},
                {"id":"other","name":"다른 사업자","senderId":"other-s","active":true}],
            "senderProfiles":[{"id":"s","name":"반도 발송처","address":"가상로 1","phone":"02-010-0000","active":true},
                {"id":"other-s","name":"다른 곳","address":"가상로 2","phone":"02-020-0000","active":true}]},
            "shipping":{"amountTariffs":[{"id":LEGACY_DIRECT_TARIFF_ID,"name":"기본 소매 운임",
                "current":{"version":"v1","at":"t1","freeThreshold":LEGACY_DIRECT_TARIFF.free_threshold,
                    "baseFee":LEGACY_DIRECT_TARIFF.base_fee},"history":[]}]},
            "orders":[{"id":"historical","senderSnapshot":{"address":"보존 주소"}}]});
        for recovering in [false,true]{
            let mut old=state.clone();
            if recovering{
                old["settings"]["legacySalesRoutesMigrated"]=json!(true);
                old["settings"]["salesChannels"]=json!(LEGACY_TEMPLATES.iter().map(|(key,label)|json!({
                    "id":legacy_intake_id(key),"name":label,"legacyIntakeRoute":key,"active":false,
                    "showInReception":true,"businessId":"stand","platform":"발주서 접수"
                })).collect::<Vec<_>>());
            }
            let next=prepare_legacy_sales_routes(&old).unwrap().unwrap();
            for key in ["AGENCY","DEALER",LEGACY_DIRECT_ROUTE]{
                let row=dispatch_list(&next["settings"]["salesChannels"]).iter().find(|r|r["legacyIntakeRoute"]==key && r["businessId"]=="stand").unwrap_or_else(|| panic!("missing {key}: {}",next["settings"]["salesChannels"]));
                assert_eq!(row["active"],true,"{key}");
                assert_eq!(row["showInReception"],true);
                assert_eq!(row["businessId"],"stand");
                assert_eq!(row["policy"]["version"],2);
                if key=="AGENCY"{assert!(row.get("senderId").is_none());}
                else{assert_eq!(row["senderId"],"s");}
            }
            assert_eq!(next["orders"],old["orders"]);
            assert!(prepare_legacy_sales_routes(&next).unwrap().is_none());
        }
        let mut missing=state;
        missing["settings"]["businessProfiles"][0]["senderId"]=json!("");
        let next=prepare_legacy_sales_routes(&missing).unwrap().unwrap();
        for row in dispatch_list(&next["settings"]["salesChannels"]){
            if row["legacyIntakeRoute"]==LEGACY_DIRECT_ROUTE || row["legacyIntakeRoute"]=="DEALER"{
                assert_eq!(row["active"],false);
                assert!(row.get("senderId").is_none(),"do not borrow the other seller's sender");
            }
        }
    }
    #[test]
    fn direct_migration_requires_registered_tariff_and_inactive_new_row(){
        let mut state=fixture();
        let mut next=state["settings"].clone();
        let row=stage_legacy_channel(&json!({"id":"d","name":"직접발송","businessId":"b",
            "platform":"오프라인","active":false}),"DIRECT_SHIPMENT_V1").unwrap();
        next["salesChannels"].as_array_mut().unwrap().push(row);
        assert!(validate_sales_channel_transition(&state,&next).is_err());
        state["shipping"]["amountTariffs"]=json!([{"id":crate::rules::amount_freight::LEGACY_DIRECT_TARIFF_ID,
            "name":"기본 소매 운임","current":{"version":"v1","at":"t1","freeThreshold":80000,"baseFee":3000},"history":[]}]);
        assert!(validate_sales_channel_transition(&state,&next).is_ok());
        next["salesChannels"][1]["active"]=json!(true);
        assert!(validate_sales_channel_transition(&state,&next).is_err());
        next["salesChannels"][1]["active"]=json!(false);
        next["salesChannels"][1]["platform"]=json!("B2B 접수");
        assert!(validate_sales_channel_transition(&state,&next).is_err());
    }
}

#[cfg(test)]
#[test]
fn current_channel_policy_stages_activates_and_edits_independent_platform(){
    use serde_json::json;
    let state=json!({"settings":{"businessProfiles":[{"id":"b","name":"사업자","active":true}],
        "salesChannels":[]},"orders":[],"shipping":{}});
    let mut next=state["settings"].clone();
    next["salesChannels"]=json!([{"id":"c","name":"경로","businessId":"b","platform":"발주서 접수","active":false,
        "policy":{"version":2,"transactionType":"B2C","fulfillmentMethod":"PICKUP","pricing":"RETAIL_PRICE",
            "sender":null,"freight":null,"vat":{"enabled":true,"rateBps":1000}}}]);
    assert!(validate_sales_channel_transition(&state,&next).is_ok());
    assert!(validate_business_directory(&next).is_ok());
    let mut saved=state.clone();saved["settings"]=next.clone();
    next["salesChannels"][0]["platform"]=json!("카페24");
    next["salesChannels"][0]["policy"]["transactionType"]=json!("B2B");
    next["salesChannels"][0]["policy"]["pricing"]=json!("CLIENT_TIER");
    assert!(validate_sales_channel_transition(&saved,&next).is_ok());
    for forbidden in ["네이버 스마트스토어","naver","쿠팡","coupang","B2B 접수","카카오톡"]{
        let mut invalid=next.clone();invalid["salesChannels"][0]["platform"]=json!(forbidden);
        assert!(validate_sales_channel_transition(&saved,&invalid).is_err());
    }
    for allowed in ["발주서 접수","오프라인","카페24","합성 기타"]{
        let mut valid=next.clone();valid["salesChannels"][0]["platform"]=json!(allowed);
        assert!(validate_sales_channel_transition(&saved,&valid).is_ok());
    }
    let mut historic=saved.clone();
    historic["settings"]["salesChannels"][0]["platform"]=json!("B2B 접수");
    let mut retained=historic["settings"].clone();
    retained["salesChannels"][0]["name"]=json!("기존 경로 수정");
    assert!(validate_sales_channel_transition(&historic,&retained).is_ok());
    let mut consumer=saved["settings"].clone();
    consumer["salesChannels"][0]["platform"]=json!("네이버 스마트스토어");
    assert!(validate_sales_channel_transition(&saved,&consumer).is_ok());
    consumer["salesChannels"][0]["platform"]=json!("쿠팡");
    assert!(validate_sales_channel_transition(&saved,&consumer).is_ok());
    // A registered ID alone is not a complete parcel sender. Apply
    // the same selection rule at the authoritative settings boundary.
    let mut parcel=saved["settings"].clone();
    parcel["salesChannels"][0]["policy"]["fulfillmentMethod"]=json!("PARCEL");
    parcel["salesChannels"][0]["policy"]["sender"]=json!("REGISTERED_SENDER");
    parcel["salesChannels"][0]["policy"]["freight"]=json!("DELIVERY_GROUP");
    parcel["salesChannels"][0]["senderId"]=json!("s");
    parcel["senderProfiles"]=json!([{"id":"s","name":"합성 송하인","active":true}]);
    assert!(validate_sales_channel_transition(&saved,&parcel).unwrap_err().contains("주소 및 연락처"));
    parcel["senderProfiles"][0]["address"]=json!("가상로 1");
    assert!(validate_sales_channel_transition(&saved,&parcel).is_err());
    parcel["senderProfiles"][0]["mobile"]=json!("010-0000-0000");
    assert!(validate_sales_channel_transition(&saved,&parcel).is_ok());
    parcel["senderProfiles"][0]["active"]=json!(false);
    assert!(validate_sales_channel_transition(&saved,&parcel).is_err());

    let mut busy=saved.clone();busy["orders"]=json!([{"id":"o","salesChannelId":"c"}]);
    assert!(validate_sales_channel_transition(&busy,&next).is_err());
    next["salesChannels"][0]["active"]=json!(true);
    assert!(validate_sales_channel_transition(&saved,&next).is_ok());
    assert!(validate_business_directory(&next).is_ok());
    let mut live=saved.clone();live["settings"]=next.clone();
    let mut edited=next.clone();
    edited["salesChannels"][0]["name"]=json!("수정 경로");
    edited["salesChannels"][0]["showInReception"]=json!(false);
    assert!(validate_sales_channel_transition(&live,&edited).is_ok());
    edited["salesChannels"][0]["policy"]["vat"]["rateBps"]=json!(500);
    assert!(validate_sales_channel_transition(&live,&edited).is_ok());
    let mut busy_live=live.clone();busy_live["orders"]=json!([{"id":"o","salesChannelId":"c"}]);
    assert!(validate_sales_channel_transition(&busy_live,&edited).is_err());
    let mut stopped=next.clone();stopped["salesChannels"][0]["active"]=json!(false);
    assert!(validate_sales_channel_transition(&live,&stopped).is_ok());
    assert!(validate_sales_channel_transition(&busy_live,&stopped).is_err());
    let mut invalid=historic["settings"].clone();
    invalid["salesChannels"][0]["active"]=json!(true);
    assert!(validate_sales_channel_transition(&historic,&invalid).is_err());

    // A staged compatibility slot must preserve the existing mixed delivery
    // capability, and one slot cannot be claimed by two registry rows.
    next["salesChannels"][0]["active"]=json!(false);
    next["salesChannels"][0]["policy"]["fulfillmentMethod"]=json!("PARCEL_QUICK");
    next["salesChannels"][0]["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
    next["salesChannels"][0]["policy"]["freight"]=json!("DELIVERY_GROUP");
    next["salesChannels"][0]["legacyIntakeRoute"]=json!("AGENCY");
    assert!(validate_sales_channel_transition(&saved,&next).is_ok());
    assert!(validate_business_directory(&next).is_ok());
    let mut duplicate=next["salesChannels"][0].clone();
    duplicate["id"]=json!("duplicate");
    duplicate["name"]=json!("다른 등록 경로");
    next["salesChannels"].as_array_mut().unwrap().push(duplicate);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
    assert!(validate_business_directory(&next).is_err());
}

#[cfg(test)]
#[test]
fn interview_channel_validates_multiple_intake_sources_and_businessless_existing_accounts(){
    use serde_json::json;
    let state=json!({"settings":{"accounts":[{"id":"a","bank":"bank","number":"1234","holder":"owner"}],
        "salesChannels":[]},"orders":[],"shipping":{}});
    let mut next=state["settings"].clone();
    next["salesChannels"]=json!([{"id":"c","name":"Route","active":true,"showInReception":true,
        "accountId":"a","intakeSources":["cafe24"],"mallId":"test-mall","shopNo":"7",
        "customerDisplayName":"Example store","policy":{"version":2,"transactionType":"B2C","orderType":"RETAIL",
        "fulfillmentMethods":["PARCEL"],"pricing":"MANUAL_QUOTE","sender":"REGISTERED_SENDER",
        "freight":"DELIVERY_GROUP","vat":{"enabled":false,"rateBps":1000}}}]);
    assert_eq!(validate_sales_channel_transition(&state,&next),Ok(()));
    let saved=apply_settings_changes(state.clone(),true,&json!({"salesChannels":next["salesChannels"]}),
        &json!({"salesChannels":state["settings"]["salesChannels"]})).unwrap();
    assert_eq!(saved["settings"]["salesChannels"],next["salesChannels"]);
    next["salesChannels"][0]["name"]=json!("Route renamed");
    assert_eq!(validate_sales_channel_transition(&saved,&next),Ok(()));
    next["salesChannels"][0]["intakeSources"]=json!(["sms","cafe24"]);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
    let combined=json!({"settings":next.clone(),"orders":[]});
    assert!(validate_sales_channel_transition(&combined,&next).is_ok());
    next["salesChannels"][0]["intakeSources"]=json!(["cafe24","coupang"]);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
    let legacy=json!({"settings":next.clone(),"orders":[]});
    assert!(validate_sales_channel_transition(&legacy,&next).is_ok());
    next["salesChannels"][0]["intakeSources"]=json!(["online"]);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
    next["salesChannels"][0]["onlineMallName"]=json!("별무리상사");
    assert_eq!(validate_sales_channel_transition(&saved,&next),Ok(()));
    next["salesChannels"][0]["intakeSources"]=json!(["sms","kakao"]);
    assert_eq!(validate_sales_channel_transition(&saved,&next),Ok(()));
    next["salesChannels"][0]["intakeSources"]=json!(["sms","sms"]);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
    next=saved["settings"].clone();
    let mut duplicate=next["salesChannels"][0].clone();
    duplicate["id"]=json!("duplicate");
    duplicate["name"]=json!("Duplicate route");
    duplicate["intakeSources"]=json!(["cafe24"]);
    next["salesChannels"].as_array_mut().unwrap().push(duplicate);
    assert!(validate_sales_channel_transition(&saved,&next).is_err());
}

#[cfg(test)]
#[test]
fn retired_location_sender_is_not_a_live_reference_or_transfer_choice(){
    use serde_json::json;
    let settings=json!({"dispatchLocations":[{"id":"STORE","senderId":"s","name":"Store","mode":"DIRECT",
        "fulfillmentMethods":["PARCEL"]}],"senderProfiles":[{"id":"s","name":"old sender"}]});
    let state=json!({"settings":settings.clone(),"revision":1});
    assert_eq!(sender_reference_counts(&settings,"s"),[0,0,0]);
    assert_eq!(dispatch_location_usage(&state,1).unwrap()["locations"]["STORE"][3],0);
    let keep=settings["dispatchLocations"].clone();
    assert!(validate_dispatch_location_transition(&state,&keep).is_ok());
    let mut invalid=keep.clone();
    invalid[0]["senderId"]=json!("new");
    assert!(validate_dispatch_location_transition(&state,&invalid).is_err());
    invalid[0].as_object_mut().unwrap().remove("senderId");
    assert!(validate_dispatch_location_transition(&state,&invalid).is_ok());
}



#[test]
fn sales_channel_removal_preserves_completed_and_deleted_history() {
    use serde_json::json;
    let row=json!({"id":"old","name":"대리발송","platform":"발주서 접수","active":false});
    let original=json!({"settings":{"salesChannels":[row.clone()]},
        "orders":[{"id":"parcel","salesChannelId":"old","confirmedAt":"confirmed"},
            {"id":"quick","salesChannelId":"old","confirmedAt":"confirmed"},
            {"id":"deleted","salesChannelId":"old","deletedAt":"deleted"},
            {"id":"trashed-bundle","salesChannelId":"old","confirmedAt":"confirmed"}],
        "workflow":{
            "groups":[{"id":"trashed","deletedAt":"deleted"}],
            "shipments":[
              {"id":"discarded","orderId":"trashed-bundle","groupId":"trashed","transferred":false},
              {"id":"ps","orderId":"parcel","transferred":true,"tracking":{"FACTORY":"123"}},
              {"id":"qs","orderId":"quick","transferred":true,"quickDriverPhone":"010-0000-0000",
               "quickSnapshot":{"recipient":{"quickDelivery":true}}}],
            "queue":[{"id":"q","shipmentId":"ps","origin":"FACTORY","status":"EXPORTED"}]},
        "factoryReplies":[{"origin":"FACTORY","rows":[{"shipmentId":"ps","tracking":"123","applied":true}]}],
        "exports":[{"id":"old-export","salesChannelId":"old"}]
    });
    let change=json!({"salesChannels":[]});
    let expected=json!({"salesChannels":[row.clone()]});
    let refs=[json!({"id":"parcel","salesChannelId":"old"})];
    assert_eq!(sales_channel_usage_with_working_refs(&original,&refs)["old"],json!([0,5,0,0]));
    let saved=apply_settings_changes_with_working_refs(original.clone(),true,&change,&expected,&refs).unwrap();
    assert_eq!(saved["settings"]["salesChannels"],json!([]));
    assert_eq!(saved["settings"]["retiredSalesChannels"],json!([row]));
    for key in ["orders","workflow","factoryReplies","exports"]{assert_eq!(saved[key],original[key]);}
    assert!(crate::rules::execute("apply_group_action",json!({"state":&saved,"groupId":"trashed",
        "action":"restore_group","now":"now","eventId":"event"})).unwrap_err().contains("판매 경로"));
    let same_id=apply_settings_changes(saved.clone(),true,&expected,&change).unwrap_err();
    assert!(same_id.contains("식별자"));
    let mut replacement=expected.clone();replacement["salesChannels"][0]["id"]=json!("new");
    assert!(apply_settings_changes(saved,true,&replacement,&change).is_ok());
    let mut pending=original.clone();
    pending["factoryReplies"][0]["rows"][0]["applied"]=json!(false);
    assert!(apply_settings_changes(pending,true,&change,&expected).unwrap_err().contains("처리 중인 주문이 1건"));
    let mut pending=original.clone();
    pending["workflow"]["shipments"][2]["quickDriverPhone"]=Value::Null;
    assert!(apply_settings_changes(pending,true,&change,&expected).unwrap_err().contains("처리 중인 주문이 1건"));
    let draft=[json!({"id":"draft","salesChannelId":"old"})];
    assert!(apply_settings_changes_with_working_refs(original.clone(),true,&change,&expected,&draft).is_err());
    let mut linked=original.clone();
    linked["products"]=json!([{"id":"p","salesChannelIds":["old"]}]);
    assert!(apply_settings_changes(linked,true,&change,&expected).unwrap_err().contains("사용하는 상품"));
    let mut partial=original;
    partial["workflow"]["shipments"].as_array_mut().unwrap().push(
        json!({"id":"second","orderId":"parcel","transferred":false}));
    assert!(apply_settings_changes(partial,true,&change,&expected).unwrap_err().contains("처리 중인 주문이 1건"));
}


#[test]
fn december_legacy_orders_never_block_removing_recreated_routes(){
    use serde_json::json;
    let orders=(0..360).map(|i|{
        let (kind,direct)=match i%3{0=>("AGENCY",0),1=>("DEALER",0),_=>("RETAIL",1)};
        json!({"id":format!("legacy-order-{i}"),"orderType":kind,"directShipmentVersion":direct,
            "confirmedAt":"2026-12-05T00:00:00Z","status":"STATEMENT","pricesLocked":true})
    }).collect::<Vec<_>>();
    let before=json!({"settings":{},"orders":orders,
        "shipping":{"amountTariffs":[{"id":crate::rules::amount_freight::LEGACY_DIRECT_TARIFF_ID,
            "name":"기본 소매 운임","current":{"version":"v1","at":"t1","freeThreshold":80000,"baseFee":3000},"history":[]}]}});
    let migrated=prepare_legacy_sales_routes(&before).unwrap().unwrap();
    assert_eq!(migrated["settings"]["salesChannels"].as_array().unwrap().len(),3);
    let expected=json!({"salesChannels":migrated["settings"]["salesChannels"]});
    let removed=apply_settings_changes(migrated,true,&json!({"salesChannels":[]}),&expected).unwrap();
    assert_eq!(removed["settings"]["salesChannels"],json!([]));
    assert_eq!(removed["orders"],before["orders"]);
    assert_eq!(removed["settings"]["legacySalesRoutesMigrated"],true);
    assert!(prepare_legacy_sales_routes(&removed).unwrap().is_none());
}


#[test]
fn december_retail_account_migrates_only_when_both_catalogs_agree(){
    use serde_json::json;
    use crate::rules::sales_channel_policy::LEGACY_DIRECT_ROUTE;
    let mut settings=json!({
        "accounts":[{"id":"a","bank":"은행","number":"1234","holder":"합성"},
            {"id":"b","bank":"은행","number":"5678","holder":"합성"}],
        "businessProfiles":[{"id":"owner","name":"반도스탠드","legacyCatalogKey":"BANDOSTAND"}],
        "brandAccounts":{"BANDOSTAND":"a","BANDOMALL":""},"defaultAccountId":"a"
    });
    let row=json!({"id":"legacy-intake:DIRECT_SHIPMENT_V1","name":"직접발송","businessId":"owner","active":false});
    let migrate=|settings:&Value,row:&Value|pending_legacy_candidate(settings,&json!({}),row,LEGACY_DIRECT_ROUTE).unwrap();
    assert_eq!(migrate(&settings,&row)["accountId"],"a");
    settings["brandAccounts"]["BANDOMALL"]=json!("b");
    assert!(migrate(&settings,&row).get("accountId").is_none());
    settings["brandAccounts"]["BANDOMALL"]=json!("");
    settings["defaultAccountId"]=json!("");
    assert!(migrate(&settings,&row).get("accountId").is_none());
    settings["defaultAccountId"]=json!("a");
    let mut manually_set=row.clone();
    manually_set["accountId"]=json!("b");
    assert_eq!(migrate(&settings,&manually_set)["accountId"],"b");
    settings["accounts"][0]["active"]=json!(false);
    assert!(migrate(&settings,&row).get("accountId").is_none());
}
