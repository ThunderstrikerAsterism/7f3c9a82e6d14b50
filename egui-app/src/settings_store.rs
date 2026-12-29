//! Settings for native egui, with strict storage ownership.
//!
//! - Explicit business DB: read the canonical snapshot and write through
//!   the shared in-process Rust settings CAS/SQLite transaction.
//! - No business DB: isolated egui-preview.sqlite3 settings domain, with
//!   per-field CAS and a local account-reference guard.
//! No implicit operational database discovery and no shadow settings rules.
use crate::{business_state, gateway::rules, preview_store::PreviewStore};
use rusqlite::{params,Connection,TransactionBehavior};
use serde_json::{json,Map,Value};
use std::{time::{Duration,SystemTime,UNIX_EPOCH},path::PathBuf};

#[path = "../../crates/bando-data-access/src/business_core/rules/settings_accounts.rs"]
mod native_settings_accounts;

const SETTINGS_CAP:usize=512*1024;
const EDIT_FIELDS:[&str;21]=[
    "uiScale","operatorName","senderName","senderAddress","senderPostcode",
    "senderPhone","senderMobile","senderOfficialAddress","accounts",
    "excelDirectory","factoryReplyDirectory",
    "orderImageInboxDirectory","colorGuidanceGroups",
    "automaticMessageTemplates","provisionalProductNotices",
    "businessProfiles","senderProfiles","salesChannels","defaultBusinessId","dispatchLocations","priceTiers",
];
fn local_defaults()->Value {
    json!({
        "uiScale":100,"operatorName":"",
        "senderName":"","senderAddress":"",
        "senderPostcode":"","senderPhone":"","senderMobile":"",
        "accounts":[],
        "businessProfiles":[],"senderProfiles":[],"salesChannels":[],"defaultBusinessId":"",
        "excelDirectory":"","factoryReplyDirectory":"",
        "orderImageInboxDirectory":"",
    })
}
fn using_business()->bool {
    std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_some_and(|v|!v.is_empty())
}
pub fn writable_business()->bool{
    business_state::authorized_business_write_path().is_ok()
}
/// Full SQLite backups and archive reads use the shared in-process Rust
/// service. No separate Tauri executable is required for these operations.
pub fn data_service_available()->bool{
    if !using_business(){return false;}
    let Some(path)=std::env::var_os("BANDO_EGUI_BUSINESS_DB")
        .filter(|p|!p.is_empty()).map(PathBuf::from) else{return false};
    path.is_file() &&
        std::env::var_os("BANDO_EGUI_CLIENT_INDEX").is_none_or(|x|x.is_empty())
}
fn used_accounts(clients:&Value)->Vec<String>{
    let mut refs=Vec::new();
    for client in clients.as_array().into_iter().flatten(){
        if client.get("deletedAt").is_some_and(|deleted|!deleted.is_null()){continue;}
        let common=client.get("preferredAccountId").into_iter();
        let specific=client["businessAccountIds"].as_object().into_iter().flat_map(|map|map.values());
        for id in common.chain(specific).filter_map(Value::as_str).filter(|id|!id.is_empty()){
            if !refs.iter().any(|existing|existing==id){refs.push(id.to_owned());}
        }
    }
    refs
}
fn connection()->Result<Connection,String>{
    let permit=crate::license_access::permit()?;
    let store=PreviewStore::initialize()?;
    let mut conn=Connection::open(store.path())
        .map_err(|_|"격리 설정 DB를 열지 못했습니다.".to_owned())?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
    permit.protect_connection(&mut conn)?;
    let defaults=local_defaults().to_string();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS egui_settings (
          id INTEGER PRIMARY KEY CHECK(id=1),
          revision INTEGER NOT NULL CHECK(revision>=0),
          payload TEXT NOT NULL CHECK(json_valid(payload))
         );"
    ).map_err(|e|format!("격리 설정 테이블을 열지 못했습니다: {e}"))?;
    conn.execute(
        "INSERT OR IGNORE INTO egui_settings(id,revision,payload) VALUES(1,0,?1)",
        params![defaults]
    ).map_err(|e|format!("격리 설정 초기화 실패: {e}"))?;
    Ok(conn)
}
fn read_local(conn:&Connection)->Result<(u64,Value),String>{
    let (revision,raw):(i64,String)=conn.query_row(
        "SELECT revision,payload FROM egui_settings WHERE id=1",
        [],|row|Ok((row.get(0)?,row.get(1)?))
    ).map_err(|_|"저장된 설정을 읽지 못했습니다.".to_owned())?;
    let revision=u64::try_from(revision).map_err(|_|"설정 revision 오류")?;
    let settings:Value=serde_json::from_str(&raw)
        .map_err(|_|"저장된 설정 JSON이 잘못되었습니다.".to_owned())?;
    if !settings.is_object(){return Err("설정은 JSON 객체여야 합니다.".into());}
    Ok((revision,settings))
}
pub fn load()->Result<Value,String>{
    if using_business(){
        let state=business_state::load_settings_metadata()?;
        let revision=state.get("revision").and_then(Value::as_u64)
            .ok_or("운영 설정 revision 확인 실패")?;
        let settings=state.get("settings").filter(|value|value.is_object())
            .ok_or("운영 설정 데이터가 올바르지 않습니다.")?;
        return Ok(json!({
            "revision":revision,"settings":settings,
            "readOnly":!writable_business(),"writePathAvailable":business_state::authorized_business_backup_path().is_ok(),"mode":"business",
            "dataAvailable":data_service_available(),
            "usedAccounts":used_accounts(&state["clients"])
        }));
    }
    let (revision,settings)=if crate::license_access::allowed(){
        read_local(&connection()?)?
    }else{
        let store=PreviewStore::initialize()?;
        let conn=Connection::open_with_flags(store.path(),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_|"격리 설정 DB를 열지 못했습니다.")?;
        let exists:i64=conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='egui_settings')",[],|r|r.get(0))
            .map_err(|e|e.to_string())?;
        if exists==0{(0,local_defaults())}else{read_local(&conn)?}
    };
    // The egui preview no longer owns a customer master. Only the live
    // business DB can provide actual account usage references.
    Ok(json!({
        "revision":revision,"settings":settings,
        "readOnly":!crate::license_access::allowed(),"writePathAvailable":true,"mode":"isolated","dataAvailable":false,
        "usedAccounts":[]
    }))
}
fn validate(changes:&Map<String,Value>,expected:&Map<String,Value>)->Result<(),String>{
    if changes.len()>EDIT_FIELDS.len() || changes.is_empty(){
        return Err("변경할 설정이 없거나 변경 수가 올바르지 않습니다.".into());
    }
    for (key,value) in changes{
        if !EDIT_FIELDS.contains(&key.as_str()) || !expected.contains_key(key){
            return Err(format!("변경할 수 없는 설정 항목입니다: {key}"));
        }
        if key=="uiScale"{
            if !matches!(value.as_u64(),Some(90|100|110|125)){
                return Err("UI 배율은 90/100/110/125%만 선택할 수 있습니다.".into());
            }
        }else if key=="priceTiers"{
            if !value.is_array(){return Err("가격 단계 설정 형식 오류".into());}
        }else if matches!(key.as_str(),"accounts"|"businessProfiles"|"senderProfiles"|"salesChannels"|"dispatchLocations"){
            if !value.is_array(){return Err("입금 계좌는 목록이어야 합니다.".into());}
        }else if key=="senderOfficialAddress"{
            if !value.is_object()&&!value.is_null(){return Err("공식 주소 정보 형식 오류".into());}
        }else if key=="colorGuidanceGroups"{
            if !value.is_object() && !value.is_null(){
                return Err("모델군 설정은 객체여야 합니다.".into());
            }
        }else if key=="automaticMessageTemplates" || key=="provisionalProductNotices"{
            if !value.is_object(){
                return Err("자동 메시지 설정은 유형별 문자열 객체여야 합니다.".into());
            }
        }else if !value.is_string() && !value.is_null(){
            return Err(format!("설정 문자 필드 형식 오류: {key}"));
        }
    }
    Ok(())
}
// Only explicit IDs from the existing source store participate in directory
// protection. Pricing previews and learning/recognition evidence are not read
// as references and never enter the operating DB.
fn working_directory_refs(source:crate::preview_store::WorkingSource)->Vec<Value>{
    crate::source_autosave::working_directory_refs(&source)
}
fn patch_local(changes:Value,expected:Value,required_revision:Option<u64>)->Result<Value,String>{
    let changes=changes.as_object().ok_or("설정 변경 객체가 없습니다.")?;
    let expected=expected.as_object().ok_or("설정 기존값 객체가 없습니다.")?;
    validate(changes,expected)?;
    // Isolated settings are preview-only. The canonical client master lives
    // exclusively in the operating SQLite DB; never blend its references
    // with this independent preview preference store.
    let account_changed=changes.contains_key("accounts");
    let directory_changed=changes.contains_key("salesChannels")||changes.contains_key("businessProfiles");
    let _directory_admission=if directory_changed{Some(PreviewStore::directory_admission()?)}else{None};
    let mut conn=connection()?;
    let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_|"설정 저장 트랜잭션 시작 실패")?;
    let (revision,mut settings)=read_local(&tx)?;
    if required_revision.is_some_and(|expected|expected!=revision){return Err("설정이 변경되었습니다. 다시 불러온 후 이전하세요.".into());}
    let prior_sender_settings=(changes.contains_key("senderProfiles")||changes.contains_key("businessProfiles")).then(||settings.clone());
    let working_refs=if changes.contains_key("salesChannels")||changes.contains_key("businessProfiles"){
        working_directory_refs(PreviewStore::read_source(&tx)?)
    }else{Vec::new()};
    if let Some(channels)=changes.get("salesChannels"){
        if !channels.is_array(){return Err("판매 경로 목록 형식 오류".into());}
        let mut next=settings.clone();for (key,value) in changes{next[key]=value.clone();}
        let catalog=PreviewStore::read_catalog(&tx)?;
        bando_data_access::validate_sales_channel_transition_with_working_refs(&json!({"settings":&settings,"products":catalog["products"],"shipping":catalog["shipping"]}),&next,&working_refs)?;
    }
    if let Some(profiles)=changes.get("businessProfiles"){
        bando_data_access::validate_business_profile_transition_with_working_refs(&json!({"settings":&settings}),profiles,&working_refs)?;
    }
    if let Some(locations)=changes.get("dispatchLocations"){
        let catalog=PreviewStore::read_catalog(&tx)?;
        bando_data_access::validate_dispatch_location_transition(&json!({"settings":&settings,"products":catalog["products"],"shipping":catalog["shipping"]}),locations)?;
    }
    let prior_address=settings.get("senderAddress").cloned().unwrap_or(Value::Null);
    let entries=settings.as_object_mut().ok_or("설정 구조 오류")?;
    for (key,value) in changes{
        let before=entries.get(key).unwrap_or(&Value::Null);
        let original=&expected[key];
        if before!=original && before!=value{
            return Err(bando_data_access::terminology::settings_changed(key));
        }
    }
    for (key,value) in changes{
        if value.is_null(){entries.remove(key);}
        else{entries.insert(key.clone(),value.clone());}
    }
    if let Some(before)=prior_sender_settings.as_ref(){
        bando_data_access::native_rules::sender_profile::preserve_legacy_sender_import(before,&mut settings)?;
    }
    bando_data_access::reconcile_sender_address_metadata(&mut settings,changes,&prior_address)?;
    bando_data_access::complete_edited_legacy_sender(&mut settings,changes)?;
    if let Some(before)=prior_sender_settings.as_ref(){
        bando_data_access::validate_sender_transition(before,&settings,&json!([]))?;
    }
    // Isolated preview writes must use the SAME compiled Rust validators as
    // business settings. Operating v2 writes validate again inside the
    // authoritative settings_patch transaction.
    if changes.contains_key("automaticMessageTemplates"){
        rules::execute("validate_automatic_templates",json!({
            "edits":settings.get("automaticMessageTemplates")
                .cloned().unwrap_or_else(||json!({}))
        }))?;
    }
    if changes.contains_key("provisionalProductNotices"){
        let catalog=PreviewStore::initialize()?.load_catalog()?;
        rules::execute("validate_provisional_product_notices",json!({
            "state":{
                "products":catalog.get("products").cloned()
                    .unwrap_or_else(||json!([])),
                "settings":{"provisionalProductNotices":
                    settings.get("provisionalProductNotices").cloned()
                        .unwrap_or_else(||json!({}))
                }
            }
        }))?;
    }
    // Account IDs and client references are not a UI-only decision.
    // Exactly like Tauri settings_patch: an unrelated sender/scale edit
    // must not be blocked by untouched historical account records.
    if account_changed{
        native_settings_accounts::validate(&json!({
            "settings":&settings,
            "clients":[]
        }))?;
    }
    if ["accounts","businessProfiles","senderProfiles","salesChannels","defaultBusinessId","dispatchLocations","priceTiers"]
        .iter().any(|key|changes.contains_key(*key)){
        bando_data_access::validate_business_directory(&settings)?;
    }
    let next=revision.checked_add(1).ok_or("설정 revision 한도 초과")?;
    let payload=serde_json::to_string(&settings).map_err(|e|e.to_string())?;
    if payload.len()>SETTINGS_CAP{
        return Err("설정 저장 크기 한도를 초과했습니다.".into());
    }
    let affected=tx.execute(
        "UPDATE egui_settings SET revision=?1,payload=?2 WHERE id=1 AND revision=?3",
        params![next as i64,payload,revision as i64],
    ).map_err(|e|format!("설정 저장 실패: {e}"))?;
    if affected!=1{return Err("설정 저장 중 다른 변경이 발생했습니다.".into());}
    tx.commit().map_err(|e|format!("설정 저장 확정 실패: {e}"))?;
    load()
}
fn patch_business(changes:Value,expected:Value)->Result<Value,String>{
    if !writable_business(){
        return Err("운영 설정은 읽기 전용입니다. 설정 변경 권한이 필요합니다.".into());
    }
    let changes_obj=changes.as_object().ok_or("설정 변경 객체 오류")?;
    let expected_obj=expected.as_object().ok_or("설정 기준값 객체 오류")?;
    validate(changes_obj,expected_obj)?;
    let request=json!({"changes":&changes,"expected":&expected}).to_string();
    if request.len()>SETTINGS_CAP{
        return Err("설정 변경 내용이 너무 큽니다.".into());
    }
    let directory_changed=changes_obj.contains_key("salesChannels")||changes_obj.contains_key("businessProfiles");
    let _directory_admission=if directory_changed{Some(PreviewStore::directory_admission()?)}else{None};
    let mut conn=crate::business_state::open_bound_business_connection(rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e|e.to_string())?;
    // Only the authorized operating path reaches this shared CAS validator.
    // The retired developer workspace is not an application setting.
    let working_refs=if changes_obj.contains_key("salesChannels")||changes_obj.contains_key("businessProfiles"){
        working_directory_refs(PreviewStore::load_initialized_source()?)
    }else{Vec::new()};
    let committed=bando_data_access::patch_settings_v2_with_working_refs(
        &mut conn,business_state::test_launch(),&changes,&expected,&working_refs
    )?;
    drop(conn);
    // The writer verifies the persisted snapshot before commit. Do not turn
    // a later unrelated revision (or failed follow-up read) into a save error.
    Ok(json!({
        "revision":committed["revision"],"settings":committed["settings"],
        "readOnly":!writable_business(),"writePathAvailable":business_state::authorized_business_backup_path().is_ok(),"mode":"business",
        "dataAvailable":data_service_available(),"usedAccounts":used_accounts(&committed["clients"])
    }))
}
// This runs only for a committed settings edit, before the existing
// per-field CAS and business-directory validation. Never scan old rows.
fn verify_sender_changes(changes:&mut Value,expected:&Value)->Result<Option<String>,String>{
    let mut notice=None;
    // Reuse only the exact persisted proof on a reviewed first link.
    let trusted_import=if bando_data_access::legacy_sender(expected).is_none(){
        if let Some(row)=bando_data_access::legacy_sender(changes){
            let id=row["id"].as_str().ok_or("송하인 ID를 확인하세요.")?;
            let existing=expected["senderProfiles"].as_array().into_iter().flatten().any(|r|r["id"].as_str()==Some(id));
            let checked=bando_data_access::native_rules::sender_profile::prepare_legacy_sender_import(expected,existing.then_some(id),id)?;
            bando_data_access::legacy_sender(&checked).cloned()
        }else{None}
    }else{None};
    if let Some(senders)=changes.get_mut("senderProfiles").and_then(Value::as_array_mut){
        let previous=expected["senderProfiles"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        for sender in senders{
            let id=sender["id"].as_str().unwrap_or("");
            if id.is_empty(){continue;}
            let old=previous.iter().find(|row|row["id"].as_str()==Some(id)).unwrap_or(&Value::Null);
            if trusted_import.as_ref().is_some_and(|r|["id","address","detailAddress","postcode","officialAddress"].iter().all(|key|r[*key]==sender[*key])){continue;}
            if let Some(message)=crate::address_service::verify_master_address(old,sender)?{
                if notice.is_none(){notice=Some(message);}
            }
        }
    }
    if bando_data_access::legacy_sender(changes).is_some(){
        // The existing projection owns these legacy fields. Use the
        // already checked profile instead of looking up the same address
        // twice. Do not introduce new keys into the per-field CAS patch.
        let mut projected=json!({"senderProfiles":changes["senderProfiles"]});
        bando_data_access::project_legacy_sender(&mut projected)?;
        for key in ["senderAddress","senderPostcode","senderOfficialAddress"]{
            if changes.get(key).is_some(){changes[key]=projected[key].clone();}
        }
    }else if changes.get("senderAddress").is_some()&&changes.get("senderPostcode").is_some()
        &&expected.get("senderAddress").is_some()&&expected.get("senderPostcode").is_some()
        &&expected.get("senderOfficialAddress").is_some(){
        let previous=json!({"address":expected["senderAddress"],"postcode":expected["senderPostcode"],
            "officialAddress":expected["senderOfficialAddress"]});
        let mut next=json!({"address":changes["senderAddress"],"postcode":changes["senderPostcode"],
            "officialAddress":changes["senderOfficialAddress"]});
        let message=crate::address_service::verify_master_address(&previous,&mut next)?;
        if notice.is_none(){notice=message;}
        changes["senderPostcode"]=next.get("postcode").cloned().unwrap_or_else(||json!(""));
        changes["senderOfficialAddress"]=next["officialAddress"].clone();
    }
    Ok(notice)
}

pub fn patch(mut changes:Value,expected:Value)->Result<Value,String>{
    // Model groups belong to the operating catalog/settings, never to the
    // isolated egui account/preferences SQLite domain.
    if changes.get("priceTiers").is_some() && !using_business(){
        return Err("가격 단계는 운영 상품 DB에서만 저장할 수 있습니다.".into());
    }
    if changes.get("colorGuidanceGroups").is_some() && !using_business(){
        return Err("모델군은 운영 상품 DB에서만 저장할 수 있습니다.".into());
    }
    if changes.as_object().is_some_and(Map::is_empty){return load();}
    if using_business()&&!writable_business(){
        return Err("운영 설정은 읽기 전용입니다. 설정 변경 권한이 필요합니다.".into());
    }
    validate(changes.as_object().ok_or("설정 변경 객체 오류")?,
        expected.as_object().ok_or("설정 기준값 객체 오류")?)?;
    // Combined address forms store the full verified value, unlike sender profiles.
    // Recheck only newly selected or edited proofs; unrelated legacy records stay untouched.
    for key in ["dispatchLocations","businessProfiles"]{
        if let Some(rows)=changes.get_mut(key).and_then(Value::as_array_mut){
            let previous=expected[key].as_array().map(Vec::as_slice).unwrap_or(&[]);
            for row in rows{
                if !row["officialAddress"].is_object(){continue;}
                let old=previous.iter().find(|r|r["id"]==row["id"]).unwrap_or(&Value::Null);
                if old["officialAddress"]!=row["officialAddress"]{
                    crate::address_service::verify_master_address(old,row)?;
                }
            }
        }
    }
    let notice=verify_sender_changes(&mut changes,&expected)?;
    let mut result=if using_business(){
        let archive_changed=changes.get("excelDirectory").is_some();
        let result=patch_business(changes,expected)?;
        if archive_changed{crate::excel_aggregate::notify(true);}
        result
    }else{patch_local(changes,expected,None)?};
    if let Some(message)=notice{
        result["saveNotice"]=json!(format!("설정 저장 완료. {message}"));
    }
    Ok(result)
}
/// Audits, snapshots, full SQLite backup and protected restore are now
/// executed inside this process through the EXACT Tauri backup engine moved
/// to bando-data-access. No helper EXE and no separate egui backup database.
pub fn data(operation:&str,filename:Option<&str>)->Result<Value,String>{
    use rusqlite::OpenFlags;
    if !data_service_available(){
        return Err("운영 감사 기록과 백업을 조회하려면 업무 DB 연결이 필요합니다.".into());
    }
    if !matches!(operation,"archive"|"backups"|"backup"|"restore"){
        return Err("허용되지 않은 데이터 관리 작업입니다.".into());
    }
    let write=operation=="restore";
    if operation=="backup"{business_state::authorized_business_backup_path()?;}
    if write && !writable_business(){
        return Err("현재 운영 데이터는 읽기 전용입니다. 백업 및 복원 권한을 확인하세요.".into());
    }
    let path=if write{
        business_state::authorized_business_write_path()?
    }else{
        business_state::authorized_business_read_path()?
    };
    if !path.is_file(){return Err("운영 DB 파일이 없습니다.".into());}
    let flags=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}
        else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    if operation=="restore"{
        let file=filename.filter(|name|!name.is_empty())
            .ok_or("복원할 백업 파일을 선택하세요.")?;
        business_state::restore_business_backup(&path,file)?;
        crate::excel_aggregate::notify(true);
        return Ok(json!({"restored":true}));
    }
    let conn=crate::business_state::open_business_connection(&path,flags)?;
    let result=match operation{
        "archive"=>bando_data_access::audit_service::receipt_archive_from_conn(&conn)?,
        "backups"=>match conn.backup_base(false)?{
            Some(base)=>json!(bando_data_access::backup_service::list_backups(&base)?),
            None=>json!([]),
        },
        "backup"=>{
            let base=conn.backup_base(true)?.ok_or("백업 폴더 누락")?;
            json!(bando_data_access::backup_service::manual_backup(&conn,&base)?)
        },
        _=>unreachable!(),
    };
    if result.to_string().len()>16_000_000{
        return Err("데이터 관리 응답 크기가 허용 범위를 초과했습니다.".into());
    }
    Ok(result)
}

pub fn new_account_id()->String{
    let time=SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|time|time.as_nanos()).unwrap_or(0);
    format!("egui-account-{}-{time}",std::process::id())
}


pub fn preview_account_transfer(revision:u64,source:&str)->Result<Value,String>{
    let state=if using_business(){business_state::load_settings_metadata()?}else{
        let mut state=load()?;state["clients"]=json!([]);state
    };
    bando_data_access::preview_account_transfer(&state,revision,source)
}
pub fn transfer_account(request:Value)->Result<Value,String>{
    let mut result=if using_business(){
        if !writable_business(){return Err("운영 설정은 읽기 전용입니다.".into());}
        let mut conn=business_state::open_bound_business_connection(rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e|e.to_string())?;
        let committed=bando_data_access::transfer_account_v2(&mut conn,business_state::test_launch(),&request)?;
        json!({"revision":committed["revision"],"settings":committed["settings"],"readOnly":!writable_business(),
            "mode":"business","dataAvailable":data_service_available(),"usedAccounts":used_accounts(&committed["clients"])})
    }else{
        let mut state=load()?;state["clients"]=json!([]);
        let next=bando_data_access::apply_account_transfer(&state,false,&request)?;
        let mut changes=Map::new();let mut expected=Map::new();
        for key in ["accounts","businessProfiles","salesChannels"]{
            if next["settings"][key]!=state["settings"][key]{
                changes.insert(key.into(),next["settings"][key].clone());
                expected.insert(key.into(),state["settings"][key].clone());
            }
        }
        patch_local(Value::Object(changes),Value::Object(expected),request["revision"].as_u64())?
    };
    result["saveNotice"]=json!("계좌 이전이 완료되었습니다.");
    Ok(result)
}

pub fn dispatch_location_usage(revision:u64)->Result<Value,String>{
    let state=if using_business(){business_state::load()?}else{
        let mut state=load()?;
        let catalog=PreviewStore::initialize()?.load_catalog()?;
        state["products"]=catalog["products"].clone();
        state["shipping"]=catalog["shipping"].clone();
        state
    };
    let mut usage=bando_data_access::dispatch_location_usage(&state,revision)?;
    let working_refs=working_directory_refs(PreviewStore::load_initialized_source()?);
    usage["businesses"]=bando_data_access::business_profile_usage_with_working_refs(&state,&working_refs);
    usage["legacyCatalogs"]=json!(bando_data_access::catalog_roots(&state).into_iter().filter_map(|root|{
        let key=root["id"].as_str()?.strip_prefix("catalog-root:")?;
        matches!(key,"BANDOSTAND"|"BANDOMALL").then(||json!({"id":key,"name":root["name"]}))
    }).collect::<Vec<_>>());
    usage["channels"]=bando_data_access::sales_channel_usage_with_working_refs(&state,&working_refs);
    Ok(usage)
}
pub fn transfer_dispatch(request:Value)->Result<Value,String>{
    if !using_business()||!writable_business(){return Err("업무 DB에서만 출고지를 이전할 수 있습니다.".into());}
    let mut conn=business_state::open_bound_business_connection(rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e|e.to_string())?;
    let committed=bando_data_access::transfer_dispatch_v2(&mut conn,&request)?;
    Ok(json!({"revision":committed["revision"],"settings":committed["settings"],"readOnly":!writable_business(),
        "mode":"business","dataAvailable":data_service_available(),"usedAccounts":used_accounts(&committed["clients"])}))
}
