//! Client command service shared by desktop hosts.
//! The original Rust catalog client validator/mutator owns all domain decisions.
//! This service reads the authoritative v2 snapshot and delegates the CAS,
//! relation synchronization, indexes and archive to the shared writer.

use rusqlite::Connection;
use serde_json::Value;

#[path = "../../../crates/bando-data-access/src/business_core/catalog_clients/client_mutation.rs"]
mod native_client_mutation;

const CLIENT_LIMIT: usize = 5_000;
const PAYLOAD_LIMIT: usize = 2 * 1024 * 1024;

fn validate_limits(clients: &Value) -> Result<(), String> {
    let rows=clients.as_array().ok_or("거래처 데이터가 배열이 아닙니다.")?;
    if rows.len()>CLIENT_LIMIT || clients.to_string().len()>PAYLOAD_LIMIT {
        return Err("거래처 데이터가 허용 범위를 초과했습니다.".into());
    }
    let mut ids=std::collections::HashSet::new();
    for row in rows {
        let id=row.get("id").and_then(Value::as_str)
            .filter(|s|!s.trim().is_empty()).ok_or("거래처 ID 누락")?;
        if !ids.insert(id){return Err("중복된 거래처 ID가 있습니다.".into());}
    }
    Ok(())
}

/// Execute only the original customer upsert/soft-archive commands.
/// The caller must hold an explicitly authorized existing v2 DB connection.
/// The final revision check and every SQL change occur in update_v2_snapshot.
pub fn mutate_client_v2(
    conn: &mut Connection,
    expected_revision: u64,
    action: &str,
    client: &Value,
) -> Result<Value, String> {
    if !matches!(action,"upsert_client"|"archive_client"){
        return Err("허용되지 않은 거래처 변경 명령입니다.".into());
    }
    let version:i64=conn.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",
        [],|row|row.get(0),
    ).map_err(|_|crate::terminology::DB_SCHEMA_UNAVAILABLE.to_owned())?;
    if !crate::supported_relational_version(version){return Err("지원하지 않는 운영 DB 버전입니다.".into());}

    let revision=crate::read_envelope(conn)?["revision"].as_u64()
        .ok_or("운영 DB 리비전 오류")?;
    if revision!=expected_revision{
        return Err("다른 작업에서 거래처가 변경됐습니다. 새로고침 후 다시 저장하세요.".into());
    }
    // The same transactional before-image is used for native mutation,
    // validation and persistence. No second pre-write ledger hydration.
    crate::update_v2_snapshot(conn,expected_revision,true,|before|{
        let mut transition=if action=="upsert_client"{
            let canonical=crate::client_names::normalized(client);
            native_client_mutation::validate_client(before,&canonical)?;
            native_client_mutation::upsert(before,&canonical,"clients")?
        }else{
            let id=client.get("id").and_then(Value::as_str).unwrap_or("");
            let now=chrono::Utc::now().to_rfc3339();
            native_client_mutation::archive_client(before,id,&now)?
        };
        let next=transition.as_object_mut().and_then(|obj|obj.remove("state"))
            .ok_or("Rust 거래처 변경 결과가 없습니다.")?;
        validate_limits(&next["clients"])?;
        Ok(next)
    })
}

/// Compare against the exact normalized record shown when editing began.
/// Null means creation, not permission to overwrite an existing ID.
fn checked_client_transition(before:&Value,expected:&Value,action:&str,client:&Value)
    ->Result<Option<Value>,String>{
    let id=client.get("id").and_then(Value::as_str)
        .filter(|id|!id.is_empty()).ok_or("거래처 ID가 없습니다.")?;
    let actual=before["clients"].as_array().ok_or("거래처 목록 누락")?.iter()
        .find(|row|row["id"].as_str()==Some(id))
        .map(crate::client_names::normalized).unwrap_or(Value::Null);
    let expected=crate::client_names::normalized(expected);
    let canonical=crate::client_names::normalized(client);
    if actual!=expected{
        return Err("편집 중인 거래처의 정보가 변경되었습니다. 입력 내용은 유지됩니다. 최신 거래처 정보를 확인하세요.".into());
    }
    let mut transition=match action{
        "upsert_client"=>{
            native_client_mutation::validate_client(before,&canonical)?;
            if actual==canonical{return Ok(None);}
            native_client_mutation::upsert(before,&canonical,"clients")?
        },
        "archive_client"=>{
            if actual.is_null(){return Err("삭제할 거래처를 찾지 못했습니다.".into());}
            if !actual["deletedAt"].is_null(){return Ok(None);}
            native_client_mutation::archive_client(before,id,&chrono::Utc::now().to_rfc3339())?
        },
        _=>return Err("허용되지 않은 거래처 변경 명령입니다.".into())
    };
    let next=transition.as_object_mut().and_then(|obj|obj.remove("state"))
        .ok_or("Rust 거래처 변경 결과가 없습니다.")?;
    validate_limits(&next["clients"])?;
    Ok(Some(next))
}

pub fn mutate_client_checked_v2(conn:&mut Connection,expected:&Value,action:&str,client:&Value)
    ->Result<Value,String>{
    crate::storage::update_v2_entity_if_changed(conn,true,|before|
        checked_client_transition(before,expected,action,client))
}

#[cfg(test)]
mod client_entity_cas_tests{
    use super::*;
    use serde_json::json;
    fn client(id:&str,name:&str)->Value{
        json!({"id":id,"name":name,"address":"서울","phone":"02-1234-5678"})
    }
    #[test]
    fn unrelated_revision_and_other_client_do_not_block_target_edit(){
        let old=client("c","이전");
        let new=client("c","수정");
        let other=client("d","다른 거래처");
        let before=json!({"revision":99,"clients":[old,other],"orders":[{"id":"o"}]});
        let next=checked_client_transition(&before,&old,"upsert_client",&new).unwrap().unwrap();
        assert_eq!(next["clients"][0],new);
        assert_eq!(next["clients"][1],other);
        assert_eq!(next["orders"],before["orders"]);
    }
    #[test]
    fn transaction_reads_latest_revision_and_leaves_database_untouched_on_noop_or_conflict(){
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);").unwrap();
        let latest=client("c","최신");
        let root=json!({"revision":99,"settings":{},"workflow":{"shipments":[]}});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        conn.execute("INSERT INTO core_clients VALUES ('c',0,?1)",[latest.to_string()]).unwrap();
        let count:i64=conn.query_row("SELECT total_changes()",[],|row|row.get(0)).unwrap();
        let result=mutate_client_checked_v2(&mut conn,&latest,"upsert_client",&latest).unwrap();
        assert_eq!(result["revision"],99);
        assert_eq!(result["clients"][0],latest);
        let old=client("c","이전");
        assert!(mutate_client_checked_v2(&mut conn,&old,"upsert_client",&old).is_err());
        assert_eq!(crate::read_v2_snapshot(&conn).unwrap(),result);
        assert_eq!(conn.query_row("SELECT total_changes()",[],|row|row.get::<_,i64>(0)).unwrap(),count);
    }
    #[test]
    fn client_vat_preference_round_trips_inherit_included_separate_then_inherit(){
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
        crate::recovery::create_v2_schema_for_tests(&conn).unwrap();
        conn.execute("INSERT INTO core_schema(key,version) VALUES('business-core',2)",[]).unwrap();
        let root=json!({"revision":7,"settings":{"accounts":[]},"aliases":[],"queue":[],"exports":[]});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        let mut previous=Value::Null;
        for (index,choice) in [Value::Null,json!(true),json!(false),Value::Null].into_iter().enumerate(){
            let mut proposed=client("c","테스트 거래처");
            proposed["tier"]=json!("wholesale");
            proposed["defaultApplyVat"]=choice.clone();
            let result=mutate_client_checked_v2(&mut conn,&previous,"upsert_client",&proposed).unwrap();
            let persisted=crate::read_v2_snapshot(&conn).unwrap();
            assert_eq!(result["revision"],8+index as u64);
            assert_eq!(persisted["revision"],result["revision"]);
            assert_eq!(persisted["clients"][0].get("defaultApplyVat"),Some(&choice));
            previous=persisted["clients"][0].clone();
        }
    }
    #[test]
    fn same_client_conflict_and_new_id_collision_are_rejected(){
        let old=client("c","이전");
        let latest=client("c","외부 수정");
        let proposed=client("c","내 수정");
        let before=json!({"clients":[latest]});
        assert!(checked_client_transition(&before,&old,"upsert_client",&proposed).is_err());
        assert!(checked_client_transition(&before,&old,"archive_client",&old).is_err());
        assert!(checked_client_transition(&before,&Value::Null,"upsert_client",&proposed).is_err());
        assert!(checked_client_transition(&before,&latest,"upsert_client",&latest).unwrap().is_none());
    }
}

#[path = "../../../crates/bando-data-access/src/business_core/catalog_clients/client_preview.rs"]
mod native_client_preview;

/// Reuse the existing row validator. Keep the original source and assigned
/// IDs so commit can reproduce the exact preview instead of trusting UI rows.
pub fn preview_client_workbook(state:&Value,source:&Value)->Result<Value,String>{
    let rows=source["input"].as_array().ok_or("거래처 Excel 행 누락")?;
    let ids=source["newIds"].as_array().ok_or("거래처 신규 ID 누락")?;
    if rows.len()>20_000||ids.len()!=rows.len()||source.to_string().len()>40_000_000{
        return Err("거래처 Excel 검토 범위를 초과했습니다.".into());
    }
    let mut payload=source.clone();
    payload["state"]=state.clone();
    let mut review=native_client_preview::preview(&payload)?;
    review["_source"]=source.clone();
    Ok(review)
}

/// The local address worker supplies a frozen observation, not replacement
/// client records. Derive the same existing workbook review shape on each
/// replay. Only the two address metadata fields may change.
pub fn preview_client_address_review(state:&Value,source:&Value)->Result<Value,String>{
    use serde_json::json;
    let revision=state["revision"].as_u64().ok_or("거래처 리비전 누락")?;
    if source["sourceRevision"].as_u64()!=Some(revision){
        return Err("검토 후 거래처 데이터가 변경되었습니다. 주소 정리를 다시 검토하세요.".into());
    }
    let observed=&source["addressReconciliation"];
    let date=observed["dataDate"].as_str().filter(|s|s.len()==8&&s.bytes().all(|b|b.is_ascii_digit()))
        .ok_or("공식 주소 기준일 누락")?;
    let observations=observed["observations"].as_array().ok_or("공식 주소 검토 근거 누락")?;
    if observations.len()>CLIENT_LIMIT||source.to_string().len()>40_000_000{
        return Err("주소 정리 검토 범위를 초과했습니다.".into());
    }
    let clients=state["clients"].as_array().ok_or("거래처 목록 누락")?;
    let by_id=clients.iter().filter_map(|row|row["id"].as_str().map(|id|(id,row)))
        .collect::<std::collections::HashMap<_,_>>();
    let mut seen=std::collections::HashSet::new();
    let mut rows=Vec::new();
    let mut updates=0;
    for (index,entry) in observations.iter().enumerate(){
        let id=entry["id"].as_str().filter(|s|!s.is_empty()).ok_or("거래처 ID 누락")?;
        let original=by_id.get(id).copied().ok_or("주소 정리 거래처 누락")?;
        if !seen.insert(id)||(!original["deletedAt"].is_null()&&original["deletedAt"]!=false&&original["deletedAt"]!="")
            ||entry["address"].as_str()!=original["address"].as_str()
            ||entry["postcode"].as_str()!=Some(original["postcode"].as_str().unwrap_or("")){
            return Err("주소 정리 검토 대상이 달라졌습니다.".into());
        }
        let mut changes=Vec::new();
        let mut next=original.clone();
        let status=if let Some(info)=entry.get("officialAddress"){
            let code=info["postcode"].as_str().filter(|s|s.len()==5&&s.bytes().all(|b|b.is_ascii_digit()))
                .ok_or("공식 우편번호 오류")?;
            let old=original["postcode"].as_str().unwrap_or("");
            if !old.trim().is_empty()&&old!=code||info["verifiedAddress"]!=original["address"]
                ||info["dataDate"].as_str()!=Some(date)
                ||!info["roadAddressManagementNo"].as_str().is_some_and(|s|!s.is_empty())
                ||!info["verifiedAt"].as_str().is_some_and(|s|!s.is_empty()){
                return Err("공식 주소 검토 근거가 현재 주소와 일치하지 않습니다.".into());
            }
            if old!=code{changes.push(format!("우편번호: {} → {code}",if old.is_empty(){"미등록"}else{old}));}
            changes.push(format!("공식 주소 검증 근거 보완 ({date})"));
            next["postcode"]=json!(code);
            next["officialAddress"]=info.clone();
            native_client_mutation::validate_client(state,&next)?;
            updates+=1;
            if updates>500{return Err("한 번에 반영할 주소 정리는 최대 500건입니다.".into());}
            "UPDATE"
        }else{
            changes.push(entry["reason"].as_str().unwrap_or("공식 주소 미확인 — 원본 유지").to_owned());
            "UNCHANGED"
        };
        rows.push(json!({"row":index+1,"id":id,"name":original["name"],"status":status,
            "changes":changes,"errors":[],"client":next}));
    }
    Ok(json!({"revision":revision,"rows":rows,"missing":0,"_source":source}))
}

/// Both reviewed modes use the same authoritative transaction, backup,
/// revision CAS, whole-review comparison and existing client reducer.
pub fn commit_client_address_review_v2(conn:&mut Connection,base:&std::path::Path,
    reviewed:&Value)->Result<Value,String>{
    commit_reviewed_clients(conn,base,reviewed,preview_client_address_review)
}
pub fn commit_client_workbook_v2(conn:&mut Connection,base:&std::path::Path,
    reviewed:&Value)->Result<Value,String>{
    commit_reviewed_clients(conn,base,reviewed,preview_client_workbook)
}
fn commit_reviewed_clients(conn:&mut Connection,base:&std::path::Path,reviewed:&Value,
    preview:fn(&Value,&Value)->Result<Value,String>)->Result<Value,String>{
    let revision=reviewed["revision"].as_u64().ok_or("거래처 Excel 리비전 누락")?;
    let source=reviewed.get("_source").ok_or("거래처 Excel 원본 검토 누락")?;
    let before=crate::read_v2_snapshot(conn)?;
    let fresh=preview(&before,source)?;
    if &fresh!=reviewed{return Err("검토 내용이 달라졌습니다. Excel을 다시 검증하세요.".into());}
    let checked=native_client_mutation::apply_client_workbook(&before,&fresh)?;
    if checked["created"].as_u64().unwrap_or(0)+checked["updated"].as_u64().unwrap_or(0)==0{
        return Err("저장할 거래처 변경사항이 없습니다.".into());
    }
    validate_limits(&checked["next"]["clients"])?;
    drop(before);
    drop(checked);
    crate::backup_service::manual_backup(conn,base)?;
    crate::update_v2_snapshot(conn,revision,true,|current|{
        let fresh=preview(current,source)?;
        if &fresh!=reviewed{return Err("검토 후 거래처가 변경되었습니다.".into());}
        let mut result=native_client_mutation::apply_client_workbook(current,&fresh)?;
        let next=result.as_object_mut().and_then(|o|o.remove("next"))
            .ok_or("거래처 Excel 저장 결과 누락")?;
        validate_limits(&next["clients"])?;
        Ok(next)
    })
}
