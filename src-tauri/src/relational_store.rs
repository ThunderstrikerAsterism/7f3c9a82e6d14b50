//! Relational, SQLite-native source of truth for the stable business core.
//! React still receives the existing State shape; this adapter reconstructs
//! products, clients and orders from constrained rows. Other workflow modules
//! continue to use the compatibility envelope until separately migrated.
//!
//! Version 2 is an atomic, one-time conversion of an existing JSON snapshot.
//! There is deliberately no automatic fallback to a new seed after failure.
use super::{err, valid_state};
use rusqlite::{Connection, Transaction};
#[cfg(test)]
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

const CORE_KEYS: [&str; 3] = ["products", "clients", "orders"];

/// Existing developer data is not throwaway: create a verified, immutable
/// pre-migration copy before adding tables or removing the legacy core arrays.
/// New empty databases skip this, because they are seeded after opening.
pub(super) fn backup_legacy_if_needed(conn:&Connection,path:&std::path::Path)->Result<(),String>{
    if active(conn)? { return Ok(()); }
    let found:bool=conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='app_state')",
        [],|r|r.get(0)).map_err(err)?;
    if !found { return Ok(()); }
    let previous:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).map_err(err)?;
    valid_state(&super::get_snapshot(conn)?)?;
    let dir=path.parent().ok_or("DB 파일의 폴더가 없습니다.")?.join("backups");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let nanos=std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map_err(err)?.as_nanos();
    let filename=format!("pre-relational-{}-{nanos}.sqlite",std::process::id());
    let dest=dir.join(filename);
    let outcome=(||{
        conn.execute("VACUUM INTO ?1",[dest.to_string_lossy().to_string()]).map_err(err)?;
        let copy=Connection::open_with_flags(&dest,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        let status:String=copy.query_row("PRAGMA integrity_check",[],|r|r.get(0)).map_err(err)?;
        if status!="ok" { return Err(format!("마이그레이션 안전 백업이 손상됐습니다: {status}")); }
        let text:String=copy.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).map_err(err)?;
        if text!=previous { return Err("마이그레이션 안전 백업 데이터가 원본과 다릅니다.".into()); }
        Ok::<_,String>(())
    })();
    if outcome.is_err() { let _=std::fs::remove_file(&dest); }
    outcome?;
    Ok(())
}

#[cfg(test)]
fn schema_version(conn:&Connection)->Result<i64,String>{
    let exists:bool=conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='core_schema')",
        [],|r|r.get(0)).map_err(err)?;
    if !exists {return Ok(0);}
    Ok(conn.query_row("SELECT version FROM core_schema WHERE key='business-core'",[],
        |r|r.get::<_,i64>(0)).optional().map_err(err)?.unwrap_or(0))
}
pub(super) fn active(conn:&Connection)->Result<bool,String>{
    bando_data_access::legacy_host_recovery::active(conn)
}


pub(super) fn strip_core(state: &mut Value) {
    if let Some(map) = state.as_object_mut() {
        for key in CORE_KEYS { map.remove(key); }
    }
}

// Historical v1 test fixture serialization only.
#[cfg(test)]
fn payload(value: &Value, child: Option<&str>) -> Result<String, String> {
    let mut stripped = value.clone();
    if let Some(child) = child {
        stripped.as_object_mut()
            .ok_or("업무 데이터가 객체가 아닙니다.")?.remove(child);
    }
    serde_json::to_string(&stripped).map_err(err)
}

pub(super) fn store(tx: &Transaction<'_>, state: &Value) -> Result<(), String> {
    // Shared with egui's direct native freight writer.
    bando_data_access::store_v2_relational(tx,state)
}

pub(super) fn hydrate(conn:&Connection,state:&mut Value)->Result<(),String>{
    bando_data_access::legacy_host_recovery::hydrate(conn,state)
}

pub(super) fn migrate(conn:&mut Connection)->Result<(),String>{
    bando_data_access::legacy_host_recovery::legacy_migrate_relational(conn)
}

pub(super) fn verify(conn:&Connection)->Result<(),String>{
    bando_data_access::legacy_host_recovery::verify(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime,UNIX_EPOCH};
    fn temp()->std::path::PathBuf {
        let id=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("bando-relational-{}-{id}.sqlite",std::process::id()))
    }
    fn close(path:&std::path::Path) { std::fs::remove_file(path).ok(); }
    #[test]
    fn migrates_360_independent_products_from_the_site_catalog() {
        let path=temp();
        let conn=super::super::initialize_database(&path).unwrap();
        assert!(active(&conn).unwrap());
        let state=super::super::get_snapshot(&conn).unwrap();
        assert_eq!(state["products"].as_array().unwrap().len(),360);
        assert!(state["products"].as_array().unwrap().iter()
            .all(|p|p["variants"].as_array().unwrap().len()==1));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM core_product_prices",[],|r|r.get::<_,i64>(0)).unwrap(),360);
        assert_eq!(schema_version(&conn).unwrap(),2);
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        assert!(!raw.contains("\"products\""));
        assert_eq!(state["products"][0]["id"],"bando-site-358");
        verify(&conn).unwrap();
        drop(conn); close(&path);
    }
    #[test]
    fn canonical_product_order_and_exact_price_survive_reopen() {
        let path=temp();
        let mut conn=super::super::initialize_database(&path).unwrap();
        let mut state=super::super::get_snapshot(&conn).unwrap();
        let price=state["products"][0]["variants"][0]["retail"].clone();
        state["products"][0]["name"]=json!("수정 상품명");
        let state=super::super::write_snapshot(&mut conn,state,0,false).unwrap();
        assert_eq!(state["products"][0]["variants"][0]["retail"],price);
        drop(conn);
        let conn=super::super::initialize_database(&path).unwrap();
        let next=super::super::get_snapshot(&conn).unwrap();
        assert_eq!(next["products"][0]["name"],"수정 상품명");
        assert_eq!(next["products"][0]["variants"][0]["retail"],price);
        verify(&conn).unwrap();
        drop(conn);close(&path);
    }

    #[test]
    fn duplicate_price_record_id_rolls_back_every_relation_and_revision() {
        let path=temp();
        let mut conn=super::super::initialize_database(&path).unwrap();
        let before=super::super::get_snapshot(&conn).unwrap();
        let mut tampered=before.clone();
        let existing=before["products"][0]["variants"][0]["id"].clone();
        tampered["products"][1]["variants"][0]["id"]=existing;
        let result=super::super::write_snapshot(&mut conn,tampered,0,false);
        assert!(result.unwrap_err().contains("가격 기록 ID 중복"));
        assert_eq!(super::super::get_snapshot(&conn).unwrap(),before);
        verify(&conn).unwrap();
        drop(conn);close(&path);
    }
    #[test]
    fn saves_second_recognized_order_after_historical_global_recipient_id(){
        let path=temp();
        let mut conn=super::super::initialize_database(&path).unwrap();
        let mut state=super::super::get_snapshot(&conn).unwrap();
        // A previously confirmed order could already own the old parser ID.
        state["orders"]=json!([{
            "id":"historical","clientId":"","createdAt":"2026-11-16",
            "status":"REVIEW","raw":"기존 발주","recipients":[{
                "id":"recognition:recipient:0","name":"기존 수취인",
                "items":[{"id":"recognition:item:3:0","name":"709","raw":"709 1개"}]
            }]
        }]);
        let first=super::super::write_snapshot(&mut conn,state,0,false).unwrap();
        assert_eq!(first["revision"],1);
        let evidence=json!({"recipients":[{
            "id":"recognition:recipient:0","name":"새 수취인",
            "address":"서울","mobile":"010-1111-2222",
            "sources":[],"items":[{
                "id":"recognition:item:3:0","name":"709","raw":"709 2개",
                "sources":[]
            }]
        }],"candidates":[]});
        let newer=super::super::business_core::execute(
            "rules","merge_reception_analysis",json!({
                "previous":{"id":"second-order","clientId":"dealer",
                    "createdAt":"2026-11-16","raw":"새 발주",
                    "orderType":"AGENCY","recipients":[]},
                "evidence":evidence,"raw":"새 발주","clientId":"dealer",
                "at":"2026-11-16","state":first.clone(),
                "client":{"id":"dealer","tier":"wholesale"}
            })
        ).unwrap()["order"].clone();
        let mut after=first;
        after["orders"].as_array_mut().unwrap().push(newer);
        // In production, this exact relational store formerly rejected
        // '수취인 ID 중복: recognition:recipient:0' at this boundary.
        let saved=super::super::write_snapshot(&mut conn,after,1,false).unwrap();
        assert_eq!(saved["revision"],2);
        assert_eq!(saved["orders"][0]["recipients"][0]["id"],
            "recognition:recipient:0"); // old history is NEVER rewritten
        assert_eq!(saved["orders"][1]["recipients"][0]["id"],
            "second-order:recognition:recipient:0");
        assert_eq!(saved["orders"][1]["recipients"][0]["items"][0]["id"],
            "second-order:recognition:item:3:0");
        verify(&conn).unwrap();
        drop(conn);
        let opened=super::super::initialize_database(&path).unwrap();
        let restored=super::super::get_snapshot(&opened).unwrap();
        assert_eq!(restored["orders"][0]["recipients"][0]["id"],
            "recognition:recipient:0");
        assert_eq!(restored["orders"][1]["recipients"][0]["id"],
            "second-order:recognition:recipient:0");
        drop(opened);close(&path);
    }
    #[test]
    fn upgrades_legacy_303_site_groups_to_360_units_with_verified_original_backup() {
        let folder=temp().with_extension("dir");
        std::fs::create_dir_all(&folder).unwrap();
        let path=folder.join("old.sqlite");
        let legacy=Connection::open(&path).unwrap();
        legacy.execute_batch("CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)").unwrap();
        // Exercise the *real prior 303-group layout*, not the new 360-unit seed.
        let original=include_str!("../../crates/bando-data-access/resources/legacy-state-seed-303.json");
        let previous:Value=serde_json::from_str(original).unwrap();
        assert_eq!(previous["products"].as_array().unwrap().len(),303);
        let previous_prices=previous["products"].as_array().unwrap().iter()
            .flat_map(|p|p["variants"].as_array().unwrap())
            .map(|v|(v["id"].clone(),v["retail"].clone())).collect::<Vec<_>>();
        assert_eq!(previous_prices.len(),360);
        legacy.execute("INSERT INTO app_state(id,payload) VALUES (1,?1)",[original]).unwrap();
        drop(legacy);

        let conn=super::super::initialize_database(&path).unwrap();
        assert!(active(&conn).unwrap());
        assert_eq!(schema_version(&conn).unwrap(),2);
        let snapshot=super::super::get_snapshot(&conn).unwrap();
        assert_eq!(snapshot["products"].as_array().unwrap().len(),360);
        assert!(snapshot["products"].as_array().unwrap().iter()
            .all(|p|p["variants"].as_array().unwrap().len()==1));
        let prices=snapshot["products"].as_array().unwrap().iter()
            .map(|p|(&p["variants"][0]["id"],&p["variants"][0]["retail"]))
            .map(|(id,retail)|(id.clone(),retail.clone())).collect::<Vec<_>>();
        assert_eq!(prices,previous_prices);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM core_product_prices",[],
            |r|r.get::<_,i64>(0)).unwrap(),360);
        verify(&conn).unwrap();

        // The original on-disk business snapshot must be retrievable *unchanged*.
        let backups=std::fs::read_dir(folder.join("backups")).unwrap()
            .map(|entry|entry.unwrap().path()).collect::<Vec<_>>();
        // Startup performs the relational migration and a separate,
        // verified color normalization. Both before-images are retained.
        for path in &backups{
            let backup=Connection::open_with_flags(path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(backup.query_row("PRAGMA integrity_check",[],
                |r|r.get::<_,String>(0)).unwrap(),"ok");
        }
        let original_backups=backups.iter().filter(|path|{
            let Ok(backup)=Connection::open_with_flags(path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else{return false;};
            backup.query_row("SELECT payload FROM app_state WHERE id=1",[],
                |r|r.get::<_,String>(0)).is_ok_and(|payload|payload==original)
        }).collect::<Vec<_>>();
        assert_eq!(original_backups.len(),1,
            "the exact original snapshot must remain in one pre-migration backup");
        let backup=Connection::open_with_flags(original_backups[0],
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let backed_up:String=backup.query_row("SELECT payload FROM app_state WHERE id=1",[],
            |r|r.get(0)).unwrap();
        assert_eq!(backed_up,original);
        drop(backup);
        drop(conn);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn upgrades_existing_v1_relational_database_to_v2_without_losing_original_options() {
        let folder=temp().with_extension("v1-migration-test");
        std::fs::create_dir_all(&folder).unwrap();
        let path=folder.join("v1.sqlite");
        let mut legacy_db=Connection::open(&path).unwrap();
        legacy_db.execute_batch(r#"
            PRAGMA foreign_keys=ON;
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT NOT NULL);
            CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER NOT NULL);
            CREATE TABLE core_products(
                id TEXT PRIMARY KEY,position INTEGER NOT NULL,
                code TEXT NOT NULL,name TEXT NOT NULL,payload TEXT NOT NULL);
            CREATE TABLE core_variants(
                id TEXT PRIMARY KEY,product_id TEXT NOT NULL REFERENCES core_products(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,color TEXT NOT NULL,
                wholesale INTEGER,semi INTEGER,retail INTEGER,payload TEXT NOT NULL);
            CREATE TABLE core_clients(
                id TEXT PRIMARY KEY,position INTEGER NOT NULL,name TEXT NOT NULL,
                tier TEXT NOT NULL,address TEXT NOT NULL,payload TEXT NOT NULL);
            CREATE TABLE core_orders(
                id TEXT PRIMARY KEY,position INTEGER NOT NULL,client_id TEXT,
                created_at TEXT,confirmed_at TEXT,status TEXT,payload TEXT NOT NULL);
            CREATE TABLE core_recipients(
                id TEXT PRIMARY KEY,order_id TEXT NOT NULL,position INTEGER NOT NULL,
                name TEXT NOT NULL,payload TEXT NOT NULL);
            CREATE TABLE core_items(
                id TEXT PRIMARY KEY,recipient_id TEXT NOT NULL,position INTEGER NOT NULL,
                product_id TEXT,variant_id TEXT,payload TEXT NOT NULL);
            INSERT INTO core_schema(key,version) VALUES ('business-core',1);
        "#).unwrap();
        let old:Value=serde_json::from_str(include_str!("../../crates/bando-data-access/resources/legacy-state-seed-303.json")).unwrap();
        let mut envelope=old.clone();
        strip_core(&mut envelope);
        let tx=legacy_db.transaction().unwrap();
        tx.execute("INSERT INTO app_state(id,payload) VALUES (1,?1)",
            [serde_json::to_string(&envelope).unwrap()]).unwrap();
        for (position,p) in old["products"].as_array().unwrap().iter().enumerate(){
            tx.execute("INSERT INTO core_products(id,position,code,name,payload) VALUES (?1,?2,?3,?4,?5)",
                params![p["id"].as_str().unwrap(),position as i64,
                    p["code"].as_str().unwrap(),p["name"].as_str().unwrap(),
                    payload(p,Some("variants")).unwrap()]).unwrap();
            for (vpos,v) in p["variants"].as_array().unwrap().iter().enumerate(){
                tx.execute("INSERT INTO core_variants(id,product_id,position,color,wholesale,semi,retail,payload)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![v["id"].as_str().unwrap(),p["id"].as_str().unwrap(),vpos as i64,
                        v["color"].as_str().unwrap_or(""),v["wholesale"].as_i64(),
                        v["semi"].as_i64(),v["retail"].as_i64(),payload(v,None).unwrap()]).unwrap();
            }
        }
        tx.commit().unwrap();
        assert_eq!(legacy_db.query_row("SELECT COUNT(*) FROM core_variants",[],
            |r|r.get::<_,i64>(0)).unwrap(),360);
        drop(legacy_db);

        let conn=super::super::initialize_database(&path).unwrap();
        assert_eq!(schema_version(&conn).unwrap(),2);
        let restored=super::super::get_snapshot(&conn).unwrap();
        assert_eq!(restored["products"].as_array().unwrap().len(),360);
        assert!(restored["products"].as_array().unwrap().iter()
            .all(|p|p["variants"].as_array().unwrap().len()==1));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM core_product_prices",[],
            |r|r.get::<_,i64>(0)).unwrap(),360);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='core_variants'",[],
            |r|r.get::<_,i64>(0)).unwrap(),0);
        verify(&conn).unwrap();

        let backups=std::fs::read_dir(folder.join("backups")).unwrap()
            .map(|entry|entry.unwrap().path()).collect::<Vec<_>>();
        for path in &backups{
            let backup=Connection::open_with_flags(path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(backup.query_row("PRAGMA integrity_check",[],
                |r|r.get::<_,String>(0)).unwrap(),"ok");
        }
        // Keep the original v1 relational before-image distinct from the
        // later v2 color-normalization backup.
        let v1_backups=backups.iter().filter(|path|{
            let Ok(backup)=Connection::open_with_flags(path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else{return false;};
            let version=backup.query_row("SELECT version FROM core_schema WHERE key='business-core'",[],
                |r|r.get::<_,i64>(0)).ok();
            let products=backup.query_row("SELECT COUNT(*) FROM core_products",[],
                |r|r.get::<_,i64>(0)).ok();
            let variants=backup.query_row("SELECT COUNT(*) FROM core_variants",[],
                |r|r.get::<_,i64>(0)).ok();
            version==Some(1)&&products==Some(303)&&variants==Some(360)
        }).collect::<Vec<_>>();
        assert_eq!(v1_backups.len(),1,
            "the original v1 schema and all 360 price rows must be preserved");
        let backup=Connection::open_with_flags(v1_backups[0],
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(backup.query_row("SELECT version FROM core_schema WHERE key='business-core'",[],
            |r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(backup.query_row("SELECT COUNT(*) FROM core_products",[],
            |r|r.get::<_,i64>(0)).unwrap(),303);
        assert_eq!(backup.query_row("SELECT COUNT(*) FROM core_variants",[],
            |r|r.get::<_,i64>(0)).unwrap(),360);
        drop(backup);
        drop(conn);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn ambiguous_alias_refuses_migration_without_overwriting_original_sqlite_or_backup(){
        let folder=temp().with_extension("legacy-ambiguous-rollback");
        std::fs::create_dir_all(&folder).unwrap();
        let path=folder.join("source.sqlite");
        let mut original:Value=serde_json::from_str(
            include_str!("../../crates/bando-data-access/resources/legacy-state-seed-303.json")).unwrap();
        original["aliases"]=json!([{"id":"ambiguous-alias","clientId":null,
            "text":"가상 아크릴","productId":"bando-site-351"}]);
        original["revision"]=json!(14);
        let initial=serde_json::to_string(&original).unwrap();
        let source=Connection::open(&path).unwrap();
        source.execute_batch("CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)").unwrap();
        source.execute("INSERT INTO app_state(id,payload) VALUES (1,?1)",[&initial]).unwrap();
        drop(source);
        let error=super::super::initialize_database(&path).err()
            .expect("Ambiguous source data must block migration");
        assert!(error.contains("별칭"),"Unexpected migration error: {error}");
        let remaining=Connection::open(&path).unwrap();
        let payload:String=remaining.query_row("SELECT payload FROM app_state WHERE id=1",
            [],|r|r.get(0)).unwrap();
        assert_eq!(payload,initial);
        assert_eq!(schema_version(&remaining).unwrap(),0);
        drop(remaining);

        let backups=std::fs::read_dir(folder.join("backups")).unwrap()
            .map(|entry|entry.unwrap().path()).collect::<Vec<_>>();
        assert_eq!(backups.len(),1);
        let preserved=Connection::open_with_flags(&backups[0],
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(preserved.query_row("SELECT payload FROM app_state WHERE id=1",
            [],|r|r.get::<_,String>(0)).unwrap(),initial);
        drop(preserved);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn detects_missing_or_mismatched_product_price_rows_even_if_foreign_keys_pass(){
        let path=temp();
        let conn=super::super::initialize_database(&path).unwrap();
        let product_id=conn.query_row("SELECT id FROM core_products ORDER BY position LIMIT 1",
            [],|r|r.get::<_,String>(0)).unwrap();
        conn.execute("DELETE FROM core_product_prices WHERE product_id=?1",[&product_id]).unwrap();
        assert!(verify(&conn).unwrap_err().contains("가격 기록이 누락"));
        drop(conn);close(&path);

        let other=temp();
        let conn=super::super::initialize_database(&other).unwrap();
        conn.execute("UPDATE core_product_prices SET price_record_id='corrupted-source-id'
            WHERE product_id=?1",[&product_id]).unwrap();
        assert!(verify(&conn).unwrap_err().contains("원본 식별자"));
        drop(conn);close(&other);
    }

    #[test]
    fn legacy_db_round_trip_preserves_prices_aliases_drafts_frozen_orders_and_receipt_audit(){
        let folder=temp().with_extension("legacy-business-roundtrip");
        std::fs::create_dir_all(&folder).unwrap();
        let path=folder.join("business.sqlite");
        let mut old:Value=serde_json::from_str(
            include_str!("../../crates/bando-data-access/resources/legacy-state-seed-303.json")).unwrap();
        // Recreate a historical placeholder explicitly: the bundled legacy
        // catalog itself has been cleaned. Exercise the actual migration.
        let obsolete=old["products"].as_array_mut().unwrap().iter_mut()
            .find(|p|p["defaultColor"]=="" && p["variants"].as_array().is_some_and(|vs|
                vs.len()==1 && vs[0]["color"]=="")).unwrap();
        let obsolete_id=obsolete["id"].as_str().unwrap().to_owned();
        obsolete["defaultColor"]=json!("색상 미표기");
        obsolete["variants"][0]["color"]=json!("단일");
        let product=old["products"].as_array().unwrap().iter()
            .position(|p|p["id"]=="bando-site-351").unwrap();
        let a=old["products"][product]["variants"][0]["id"].as_str().unwrap().to_owned();
        let b=old["products"][product]["variants"][1]["id"].as_str().unwrap().to_owned();
        old["products"][product]["variants"][0]["wholesale"]=json!(31731);
        old["products"][product]["variants"][0]["semi"]=json!(43731);
        old["products"][product]["variants"][0]["retail"]=json!(123457);
        old["products"][product]["variants"][1]["wholesale"]=json!(31732);
        old["products"][product]["variants"][1]["semi"]=json!(43732);
        old["products"][product]["variants"][1]["retail"]=json!(123458);
        let mut overrides=serde_json::Map::new();
        overrides.insert(a.clone(),json!(29817));
        old["clients"]=json!([{"id":"dealer-1","name":"가상거래처","tier":"special",
            "address":"가상 주소","phone":"010-0000-0000","overrides":overrides}]);
        old["aliases"]=json!([{"id":"scoped-1","clientId":"dealer-1",
            "text":"가상아크릴","productId":"bando-site-351","variantId":a}]);
        let frozen_item=json!({"id":"sold-1","productId":"bando-site-351",
            "variantId":a,"name":"역사적 상품명","quantity":3,"unitPrice":29817});
        let raw="가상원문 그대로 보관";
        let frozen=json!({"id":"confirmed-1","clientId":"dealer-1",
            "status":"STATEMENT","createdAt":"2026-11-08T00:00:00+09:00",
            "confirmedAt":"2026-11-08T00:05:00+09:00","raw":raw,
            "recipients":[{"id":"frozen-recipient","name":"받는사람",
                "items":[frozen_item.clone()]}],
            "receipt":{"original":raw,"at":"2026-11-08T00:05:00+09:00"},
            "rawCorrections":[{"id":"fix-1","before":"예전 원문","after":raw}],
            "confirmationSnapshot":{"recipients":[{"items":[frozen_item]}]}}
        );
        old["orders"]=json!([
            {"id":"draft-1","clientId":"dealer-1","status":"REVIEW",
             "createdAt":"2026-11-08T00:00:00+09:00",
             "recipients":[{"id":"draft-recipient","name":"받는사람",
                "items":[{"id":"pending-1","productId":"bando-site-351",
                    "variantId":b,"name":"BD 707A1 프로스트","quantity":2,
                    "unitPrice":43732}]}]},
            frozen
        ]);
        old["revision"]=json!(7);
        let confirmed_before=old["orders"][1].clone();
        let before_clients=old["clients"].clone();
        let before_revision=old["revision"].clone();
        let db=Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)").unwrap();
        db.execute("INSERT INTO app_state(id,payload) VALUES(1,?1)",
            [serde_json::to_string(&old).unwrap()]).unwrap();
        drop(db);

        let conn=super::super::initialize_database(&path).unwrap();
        let state=super::super::get_snapshot(&conn).unwrap();
        // The obsolete fields are normalized in one additional CAS write.
        assert_eq!(state["revision"],json!(before_revision.as_u64().unwrap()+1));
        let cleaned=state["products"].as_array().unwrap().iter()
            .find(|p|p["id"]==obsolete_id.as_str()).unwrap();
        assert_eq!(cleaned["defaultColor"],"");
        assert_eq!(cleaned["variants"][0]["color"],"");
        assert_eq!(state["products"].as_array().unwrap().len(),360);
        assert_eq!(state["clients"],before_clients);
        assert_eq!(state["orders"][1],confirmed_before);
        assert_eq!(state["aliases"][0]["clientId"],"dealer-1");
        let clear=state["products"].as_array().unwrap().iter()
            .find(|p|p["variants"][0]["id"]==a).unwrap();
        let frost=state["products"].as_array().unwrap().iter()
            .find(|p|p["variants"][0]["id"]==b).unwrap();
        assert_eq!(clear["variants"][0]["retail"],123457);
        assert_eq!(clear["variants"][0]["wholesale"],31731);
        assert_eq!(clear["variants"][0]["semi"],43731);
        assert_eq!(frost["variants"][0]["retail"],123458);
        assert_eq!(frost["variants"][0]["wholesale"],31732);
        assert_eq!(frost["variants"][0]["semi"],43732);
        assert_eq!(state["aliases"][0]["productId"],clear["id"]);
        // Confirmation snapshots keep their historical ID, while the
        // authoritative lookup key survives SQLite save and reopening.
        let source_key=format!("bando-site-351|{a}");
        let new_id=state["productMappings"][source_key.as_str()].as_str().unwrap();
        assert_eq!(new_id,clear["id"].as_str().unwrap());
        assert_eq!(state["orders"][1]["recipients"][0]["items"][0]["productId"],"bando-site-351");
        assert_eq!(state["orders"][1]["recipients"][0]["items"][0]["variantId"],a);
        assert_eq!(state["clients"][0]["overrides"][a.as_str()],29817);
        assert_eq!(state["orders"][0]["recipients"][0]["items"][0]["productId"],frost["id"]);
        assert_eq!(state["orders"][0]["recipients"][0]["items"][0]["unitPrice"],43732);
        let archived:String=conn.query_row(
            "SELECT record FROM receipt_archive WHERE id='receipt:confirmed-1'",[],
            |r|r.get(0)).unwrap();
        let receipt:Value=serde_json::from_str(&archived).unwrap();
        assert_eq!(receipt,old["orders"][1]["receipt"]);
        let correction:String=conn.query_row(
            "SELECT record FROM receipt_archive WHERE id='correction:fix-1'",[],
            |r|r.get(0)).unwrap();
        let correction:Value=serde_json::from_str(&correction).unwrap();
        assert_eq!(correction,old["orders"][1]["rawCorrections"][0]);
        verify(&conn).unwrap();
        drop(conn);

        let reopened=super::super::initialize_database(&path).unwrap();
        let after=super::super::get_snapshot(&reopened).unwrap();
        assert_eq!(after,state);
        verify(&reopened).unwrap();
        drop(reopened);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn client_order_recipient_and_item_have_reversible_foreign_keys() {
        let path=temp();
        let mut conn=super::super::initialize_database(&path).unwrap();
        let mut state=super::super::get_snapshot(&conn).unwrap();
        state["clients"]=json!([{"id":"c1","name":"가상 거래처","tier":"wholesale",
            "address":"주소","phone":"010-0000-0000"}]);
        state["orders"]=json!([{"id":"o1","clientId":"c1","createdAt":"2026-11-08",
            "recipients":[{"id":"r1","name":"테스트","items":[{"id":"i1","productId":"bando-site-358",
                "variantId":"bando-358-single","quantity":1}]}]}]);
        let result=super::super::write_snapshot(&mut conn,state,0,false).unwrap();
        assert_eq!(result["orders"][0]["recipients"][0]["items"][0]["quantity"],1);
        let raw=super::super::get_snapshot(&conn).unwrap();
        assert_eq!(raw,result);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM core_items",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        verify(&conn).unwrap();
        drop(conn);close(&path);
    }
}
