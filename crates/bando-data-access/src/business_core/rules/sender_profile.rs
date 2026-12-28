//! SC-03: shared sender-profile data owner. The legacy settings fields are
//! compatibility projections after an explicit import, never a second registry.
//! No automatic migration, seller attribution or frozen-order mutation.
use serde_json::{json,Value};

fn field(row:&Value,key:&str)->String {
    row[key].as_str().unwrap_or("").to_owned()
}

/// The existing sender selection and delivery snapshot completeness rule.
/// Apply it to a registered row before a new parcel policy can use it.
pub fn sender_complete(row:&Value)->bool{
    let present=|key:&str|row[key].as_str().is_some_and(|value|!value.trim().is_empty());
    present("name")&&present("address")&&(present("phone")||present("mobile"))
}

pub fn sender_identity(row:&Value)->[String;5]{
    ["name","postcode","address","phone","mobile"].map(|key|{
        let value=if key=="address"{sender_address(row)}else{field(row,key)};
        if matches!(key,"phone"|"mobile"|"postcode"){
            value.chars().filter(|c|!c.is_whitespace()&&*c!='-').collect()
        }else{value.split_whitespace().collect::<Vec<_>>().join(" ")}
    })
}

pub fn sender_address(row:&Value)->String{
    format!("{} {}",field(row,"address"),field(row,"detailAddress")).trim().to_owned()
}

/// The historical company-sender display name, not a business attribution.
pub(super) fn legacy_company_sender_name(settings:&Value)->&str{
    let name=settings["senderName"].as_str().unwrap_or("").trim();
    if name.is_empty(){"반도스탠드"}else{name}
}

pub fn legacy_sender_row(settings:&Value)->Value{
    let name=field(settings,"senderName");
    let mut row=json!({"name":name,"address":field(settings,"senderAddress"),
        "postcode":field(settings,"senderPostcode"),"phone":field(settings,"senderPhone"),
        "mobile":field(settings,"senderMobile"),"officialAddress":settings["senderOfficialAddress"],
        "active":true});
    // A blank stored name did not mean an unnamed sender in the old app.
    // Recover its effective default only when the saved address and at least
    // one contact make a complete sender. Empty/partial settings stay empty
    // or partial, and an explicitly saved name is never replaced.
    if name.trim().is_empty(){
        row["name"]=json!(legacy_company_sender_name(settings));
        if !sender_complete(&row){row["name"]=json!(name);}
    }
    row
}

pub fn legacy_sender(settings:&Value)->Option<&Value>{
    settings["senderProfiles"].as_array()?.iter().find(|row|row["legacyDefault"]==true)
}
/// Reuse only the uniquely linked, complete and active historical sender
/// for preparation of an explicit migrated sales route.
pub fn selectable_legacy_sender_id(settings:&Value)->Option<&str>{
    let mut linked=settings["senderProfiles"].as_array()?.iter().filter(|r|r["legacyDefault"]==true);
    let row=linked.next()?;
    if linked.next().is_some()||row["active"]==false||!sender_complete(row){return None;}
    row["id"].as_str().filter(|id|!id.trim().is_empty())
}
/// Existing persisted-address binding contract, shared with settings CAS.
pub fn official_address_bound(info:&Value,address:&str,code:&str)->bool{
    info.is_object()&&!address.is_empty()&&code.len()==5&&code.bytes().all(|b|b.is_ascii_digit())&&
        info["verifiedAddress"].as_str()==Some(address)&&info["postcode"].as_str()==Some(code)&&
        ["roadAddress","verifiedAt"].iter().all(|key|info[*key].as_str().is_some_and(|v|!v.trim().is_empty()))&&
        ["roadAddressManagementNo","buildingManagementNo"].iter().any(|key|
            info[*key].as_str().is_some_and(|v|!v.trim().is_empty()))
}
fn proof_error()->String{"기존 공식 주소 검증 정보가 일치하지 않습니다. 송하인 주소를 확인하세요.".into()}

/// Only the base is official; the suffix remains employee input.
fn combined_proof(row:&Value)->Result<Value,String>{
    let info=&row["officialAddress"];
    if info.is_null(){return Ok(Value::Null);}
    let address=sender_address(row);
    let code=field(row,"postcode");
    if official_address_bound(info,&address,&code){return Ok(info.clone());}
    let base=field(row,"address");
    if official_address_bound(info,&base,&code)&&info["matchedAddress"].as_str()==Some(base.as_str())
        &&info["detailAddress"].as_str()==Some(""){
        let mut combined=info.clone();
        combined["verifiedAddress"]=json!(address);
        combined["detailAddress"]=json!(field(row,"detailAddress").trim());
        return Ok(combined);
    }
    Err(proof_error())
}

fn merge_import_proof(source:&Value,target:&mut Value)->Result<(),String>{
    let old=combined_proof(source)?;
    let registered=combined_proof(target)?;
    if old.is_null(){return Ok(());}
    if !registered.is_null(){
        for key in ["postcode","roadAddress","matchedAddress","detailAddress","roadAddressManagementNo","buildingManagementNo","roadCode"]{
            let a=old[key].as_str().unwrap_or("");
            let b=registered[key].as_str().unwrap_or("");
            if !a.is_empty()&&!b.is_empty()&&a!=b{return Err(proof_error());}
        }
        if !["roadAddressManagementNo","buildingManagementNo"].iter().any(|key|
            old[*key].as_str().is_some_and(|id|!id.is_empty()&&registered[*key].as_str()==Some(id))){
            return Err(proof_error());
        }
        return Ok(());
    }
    if old["verifiedAddress"].as_str()!=Some(sender_address(target).as_str())||
        old["postcode"].as_str()!=target["postcode"].as_str(){return Err(proof_error());}
    let mut proof=old;
    let base=field(target,"address");
    let detail=field(target,"detailAddress");
    if !detail.trim().is_empty(){
        if proof["matchedAddress"].as_str()!=Some(base.as_str())||
            proof["detailAddress"].as_str()!=Some(detail.trim()){return Err(proof_error());}
        proof["verifiedAddress"]=json!(base);
        proof["detailAddress"]=json!("");
    }
    target["officialAddress"]=proof;
    combined_proof(target)?;
    Ok(())
}

/// First link only. Use the authoritative before-image at save, not the UI
/// projection, and do not resurrect a stale proof after a real address edit.
pub fn preserve_legacy_sender_import(before:&Value,after:&mut Value)->Result<(),String>{
    if legacy_sender(before).is_some()||legacy_sender(after).is_none(){return Ok(());}
    let legacy=legacy_sender_row(before);
    let rows=after["senderProfiles"].as_array_mut().ok_or("송하인 목록 형식 오류")?;
    if rows.iter().filter(|r|r["legacyDefault"]==true).count()!=1{return Err("기존 기본 송하인 연결은 하나만 유지할 수 있습니다.".into());}
    let row=rows.iter_mut().find(|r|r["legacyDefault"]==true).ok_or("등록 송하인을 선택하세요.")?;
    if row["active"]==false||sender_identity(row)!=sender_identity(&legacy){return Err("기존 정보와 일치하는 사용 중인 송하인을 선택하세요.".into());}
    if let Some(previous)=before["senderProfiles"].as_array().into_iter().flatten().find(|r|r["id"]==row["id"]){
        if previous["active"]==false||sender_identity(previous)!=sender_identity(row){return Err("기존 정보와 일치하는 사용 중인 송하인을 선택하세요.".into());}
        merge_import_proof(previous,row)?;
    }
    merge_import_proof(&legacy,row)?;
    Ok(())
}

pub fn validate_legacy_sender_link(settings:&Value)->Result<(),String>{
    let mut rows=settings["senderProfiles"].as_array().into_iter().flatten().filter(|row|row["legacyDefault"]==true);
    let Some(sender)=rows.next() else{return Ok(());};
    if rows.next().is_some(){return Err("기존 기본 송하인 연결은 하나만 유지할 수 있습니다.".into());}
    if sender["active"]==false{return Err("기존 기본 송하인은 사용 중지할 수 없습니다.".into());}
    combined_proof(sender)?;
    Ok(())
}

/// Used only for preparing an explicit import or correction, not ordinary saves.
pub fn project_legacy_sender(settings:&mut Value)->Result<bool,String>{
    validate_legacy_sender_link(settings)?;
    let Some(sender)=legacy_sender(settings).cloned() else{return Ok(false);};
    let next=combined_proof(&sender)?;
    let address=format!("{} {}",sender["address"].as_str().unwrap_or("").trim(),sender["detailAddress"].as_str().unwrap_or("").trim()).trim().to_owned();
    let mut changed=false;
    for (key,field) in [("senderName","name"),("senderPostcode","postcode"),("senderPhone","phone"),("senderMobile","mobile")]{
        let next=serde_json::json!(sender[field].as_str().unwrap_or(""));
        if settings[key]!=next{settings[key]=next;changed=true;}
    }
    if settings["senderAddress"]!=address{settings["senderAddress"]=serde_json::json!(address);changed=true;}
    if settings["senderOfficialAddress"]!=next{settings["senderOfficialAddress"]=next;changed=true;}
    Ok(changed)
}

/// Resolve the existing profile as a whole identity. Retain the established
/// address formatting and inactive-profile behavior in operational callers.
fn active_registered_sender<'a>(state:&'a Value,id:&str)->Option<&'a Value>{
    super::find_by_id(super::field(super::field(state,"settings"),"senderProfiles"),id)
        .filter(|s|!id.is_empty()&&super::field(s,"active").as_bool()!=Some(false))
}
pub fn registered_sender(state:&Value,id:&str)->Value{
    let Some(sender)=active_registered_sender(state,id) else{return json!({});};
    let mut value=sender.clone();
    let detail=super::str_field(sender,"detailAddress").trim();
    if !detail.is_empty(){
        value["address"]=json!(format!("{} {}",super::str_field(sender,"address").trim(),detail).trim());
    }
    value
}


/// Freeze the exact current master sender. Keep postcode evidence only if
/// the complete exported address is bound to the same five-digit code.
pub(super) fn current_sender_snapshot(sender:&Value)->Value{
    let mut snapshot=sender.clone();
    let Some(map)=snapshot.as_object_mut().filter(|m|!m.is_empty())else{return json!({});};
    map.insert("address".into(),json!(sender_address(sender)));
    map.remove("detailAddress");
    map.remove("officialAddress");
    if let Ok(proof)=combined_proof(sender){
        if proof.is_object(){map.insert("officialAddress".into(),proof);}
    }
    // Existing immutable queue entries were not required to retain proof.
    map.insert("postcodeVerificationVersion".into(),json!(1));
    snapshot
}
pub(super) fn current_registered_sender(state:&Value,id:&str)->Value{
    active_registered_sender(state,id).map(current_sender_snapshot).unwrap_or_else(||json!({}))
}

/// Preserve previous export history for a snapshot predating the proof marker.
pub fn export_sender_postcode(sender:&Value)->&str{
    let code=sender["postcode"].as_str().unwrap_or("").trim();
    if sender["postcodeVerificationVersion"]==1&&!official_address_bound(
        &sender["officialAddress"],sender["address"].as_str().unwrap_or(""),code
    ){""}else{code}
}

/// Prepare the existing explicit import/link action without mutating the
/// caller. Reuse an active exact match; never create an identical second
/// profile, revive an inactive record or infer which business owns it.
pub fn prepare_legacy_sender_import(settings:&Value, selected_id:Option<&str>, new_id:&str)->Result<Value,String>{
    if !settings.is_object(){return Err("설정 데이터 오류".into());}
    if legacy_sender(settings).is_some(){return Err("기존 기본 송하인이 이미 연결되어 있습니다.".into());}
    let legacy=legacy_sender_row(settings);
    if field(&legacy,"name").trim().is_empty() ||
        !["address","postcode","phone","mobile"].iter().any(|key|!field(&legacy,key).trim().is_empty()){
        return Err("가져올 기존 송하인 정보가 없습니다.".into());
    }
    let mut rows=match settings.get("senderProfiles"){
        None=>Vec::new(),
        Some(value)=>value.as_array().ok_or("송하인 목록 형식 오류")?.clone(),
    };
    let identity=sender_identity(&legacy);
    if let Some(id)=selected_id{
        if id.trim().is_empty(){return Err("등록 송하인을 선택하세요.".into());}
        let mut matches=rows.iter_mut().filter(|r|r["id"].as_str()==Some(id));
        let row=matches.next().ok_or("등록 송하인을 선택하세요.")?;
        if matches.next().is_some()||row["active"]==false||sender_identity(row)!=identity{
            return Err("기존 정보와 일치하는 사용 중인 송하인을 선택하세요.".into());
        }
        row["legacyDefault"]=json!(true);
    }else{
        if rows.iter().any(|r|sender_identity(r)==identity){
            return Err("동일한 송하인이 이미 등록되어 있습니다. 사용 상태를 확인하고 기존 송하인을 연결하세요.".into());
        }
        if new_id.is_empty()||new_id.trim()!=new_id||rows.iter().any(|r|r["id"].as_str()==Some(new_id)){
            return Err("송하인 ID를 확인하세요.".into());
        }
        let mut row=legacy;
        row["id"]=json!(new_id);
        row["legacyDefault"]=json!(true);
        rows.push(row);
    }
    let mut next=settings.clone();
    next["senderProfiles"]=json!(rows);
    preserve_legacy_sender_import(settings,&mut next)?;
    project_legacy_sender(&mut next)?;
    Ok(next)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn old()->Value{json!({"senderName":"가상 사업자","senderAddress":"가상로 1 101호",
        "senderPostcode":"12345","senderPhone":"02-1234-5678","senderMobile":"",
        "senderProfiles":[],"businessProfiles":[{"id":"b1"},{"id":"b2","senderId":"different"}]})}
    #[test]
    fn import_reuses_original_fields_and_is_explicit(){
        let original=old();
        let next=prepare_legacy_sender_import(&original,None,"s1").unwrap();
        assert_eq!(original["senderProfiles"],json!([]));
        assert_eq!(next["businessProfiles"],original["businessProfiles"]);
        assert_eq!(next["senderProfiles"][0]["name"],original["senderName"]);
        assert_eq!(next["senderAddress"],original["senderAddress"]);
        assert!(prepare_legacy_sender_import(&next,None,"s2").is_err());
        let mut edited=next.clone();
        edited["senderProfiles"][0]["phone"]=json!("02-1111-2222");
        assert!(project_legacy_sender(&mut edited).unwrap());
        assert_eq!(edited["senderPhone"],"02-1111-2222");
        assert!(!project_legacy_sender(&mut edited).unwrap());
    }
    #[test]
    fn import_reuses_exact_profile_without_duplicate_or_reactivation(){
        let mut settings=old();
        settings["senderProfiles"]=json!([{"id":"s1","name":"가상 사업자","address":"가상로 1",
            "detailAddress":"101호","postcode":"12345","phone":"02 1234 5678","active":true}]);
        assert!(prepare_legacy_sender_import(&settings,None,"s2").is_err());
        let next=prepare_legacy_sender_import(&settings,Some("s1"),"").unwrap();
        assert_eq!(next["senderProfiles"].as_array().unwrap().len(),1);
        assert_eq!(next["senderAddress"],"가상로 1 101호");
        assert_eq!(next["businessProfiles"],settings["businessProfiles"]);
        settings["senderProfiles"][0]["active"]=json!(false);
        assert!(prepare_legacy_sender_import(&settings,None,"s2").is_err());
        assert!(prepare_legacy_sender_import(&settings,Some("s1"),"").is_err());
    }
    fn proof()->Value{json!({"postcode":"12345","verifiedAddress":"가상로 1 101호",
        "matchedAddress":"가상로 1","roadAddress":"가상로 1","detailAddress":"101호",
        "roadAddressManagementNo":"synthetic-road","roadCode":"synthetic-code",
        "verifiedAt":"2026-12-14T00:00:00Z","dataDate":"20261214"})}
    fn existing()->Value{let mut s=old();s["senderProfiles"]=json!([{"id":"s1","name":"가상 사업자",
        "address":"가상로 1","detailAddress":"101호","postcode":"12345","phone":"02-1234-5678","active":true}]);s}
    #[test]
    fn import_preserves_legacy_proof_and_keeps_detail_unverified(){
        let mut settings=existing();settings["senderOfficialAddress"]=proof();
        let next=prepare_legacy_sender_import(&settings,Some("s1"),"").unwrap();
        assert_eq!(next["senderOfficialAddress"],proof());
        assert_eq!(next["senderProfiles"][0]["officialAddress"]["verifiedAddress"],"가상로 1");
        assert_eq!(next["senderProfiles"][0]["officialAddress"]["detailAddress"],"");
        assert_eq!(next["senderProfiles"][0]["detailAddress"],"101호");
        let mut direct=settings.clone();direct["senderProfiles"][0]["legacyDefault"]=json!(true);
        preserve_legacy_sender_import(&settings,&mut direct).unwrap();
        project_legacy_sender(&mut direct).unwrap();
        assert_eq!(direct,next);
        assert!(!project_legacy_sender(&mut direct).unwrap());
    }
    #[test]
    fn import_preserves_registered_proof_and_rejects_conflicting_or_invalid_evidence(){
        let mut s=existing();let mut base=proof();base["verifiedAddress"]=json!("가상로 1");base["detailAddress"]=json!("");
        s["senderProfiles"][0]["officialAddress"]=base.clone();
        let linked=prepare_legacy_sender_import(&s,Some("s1"),"").unwrap();
        assert_eq!(linked["senderProfiles"][0]["officialAddress"],base);
        assert_eq!(linked["senderOfficialAddress"],proof());
        s["senderOfficialAddress"]=proof();
        assert!(prepare_legacy_sender_import(&s,Some("s1"),"").is_ok());
        s["senderOfficialAddress"]["roadAddressManagementNo"]=json!("different");
        assert!(prepare_legacy_sender_import(&s,Some("s1"),"").is_err());
        s["senderOfficialAddress"]=proof();s["senderOfficialAddress"]["postcode"]=json!("99999");
        assert!(prepare_legacy_sender_import(&s,Some("s1"),"").is_err());
        let mut invalid=existing();invalid["senderOfficialAddress"]=proof();
        invalid["senderOfficialAddress"]["detailAddress"]=json!("102호");
        assert!(prepare_legacy_sender_import(&invalid,Some("s1"),"").is_err());
    }
    #[test]
    fn profile_resolution_never_borrows_unrelated_sender(){
        let mut settings=old();
        settings["senderProfiles"]=json!([{"id":"s1","name":"가상 사업자","address":"가상로 1",
            "detailAddress":"101호","phone":"02-1111-2222"},{"id":"s2","active":false}]);
        let state=json!({"settings":settings});
        assert_eq!(registered_sender(&state,"s1")["address"],"가상로 1 101호");
        for id in ["","s2","missing"]{assert_eq!(registered_sender(&state,id),json!({}));}
    }
}
