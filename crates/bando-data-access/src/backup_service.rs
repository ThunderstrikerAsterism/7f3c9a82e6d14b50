//! Full SQLite backups for production and isolated TEST workspaces.
//! Daily automatic snapshots retain 30 calendar days. The first actual
//! automatic backup in each local calendar month is promoted to permanent.
//! Manual backups and pre-restore safety backups are never pruned.
use rusqlite::Connection;
use serde_json::json;
use std::{fs,path::{Path,PathBuf}};
use chrono::{Datelike,Local};
use crate::valid_state;
use crate::recovery;
fn err<E:std::fmt::Display>(e:E)->String{e.to_string()}
fn get_snapshot(conn:&Connection)->Result<serde_json::Value,String>{
    recovery::get_snapshot(conn)
}
use chrono::{Duration as CalendarDuration, NaiveDate};
use rusqlite::{backup::Backup, OpenFlags};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BACKUP_KEEP_DAYS: i64 = 30;

pub fn backup_dir(base: &Path) -> PathBuf { base.join("backups") }

fn plain_entry(path: &Path, directory: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(err)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("백업 경로의 연결 지점은 허용되지 않습니다.".into());
        }
    }
    if meta.file_type().is_symlink() || (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err("백업 경로의 파일 형식 오류".into());
    }
    Ok(())
}

fn checked_backup_dir(base: &Path, create: bool) -> Result<Option<PathBuf>, String> {
    let expected = backup_dir(&base.canonicalize().map_err(err)?);
    match fs::symlink_metadata(&expected) {
        Ok(_) => {},
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
            match fs::create_dir(&expected) {
                Ok(()) => {},
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {},
                Err(e) => return Err(err(e)),
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(e)),
    }
    plain_entry(&expected, true)?;
    if expected.canonicalize().map_err(err)? != expected {
        return Err("백업 폴더 경로가 변경되었습니다.".into());
    }
    Ok(Some(expected))
}

fn filename(kind: &str, date: NaiveDate) -> Result<String, String> {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_err(err)?;
    Ok(format!("{kind}-{}-{}-{}.sqlite",
        date.format("%Y%m%d"), unix.as_nanos(), std::process::id()))
}

fn validate_database_snapshot(conn: &Connection) -> Result<serde_json::Value, String> {
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0)).map_err(err)?;
    if integrity != "ok" { return Err(format!("SQLite 데이터 무결성 오류: {integrity}")); }
    let state = get_snapshot(conn)?;
    valid_state(&state)?;
    recovery::verify(conn)?;
    for table in ["app_state", "product_index", "order_index", "receipt_archive"] {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        conn.query_row(&sql, [], |row| row.get::<_, i64>(0)).map_err(|e|
            format!("백업 파일의 필수 데이터 테이블 {table}을 확인할 수 없습니다: {e}"))?;
    }
    Ok(state)
}

fn validate_database(conn:&Connection)->Result<(),String>{
    validate_database_snapshot(conn).map(|_|())
}

pub fn read_backup(path: &Path) -> Result<Connection, String> {
    plain_entry(path, false)?;
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(err)?;
    validate_database(&conn)?;
    Ok(conn)
}

fn write_backup(conn: &Connection, base: &Path, kind: &str, date: NaiveDate)
    -> Result<PathBuf, String> {
    write_backup_with(conn,base,kind,date,validate_database,|_|Ok(()))
}

// Keep the same staged publication and retention for private, separate schemas.
fn write_backup_with(conn:&Connection,base:&Path,kind:&str,date:NaiveDate,
    validate:impl Fn(&Connection)->Result<(),String>,
    protect:impl Fn(&Path)->Result<(),String>)->Result<PathBuf,String>{
    let dir = checked_backup_dir(base, true)?.ok_or("백업 폴더 누락")?;
    let path = dir.join(filename(kind, date)?);
    // Publish only verified snapshots. A crash during VACUUM or verification
    // leaves a non-.sqlite staging name, never an apparent daily backup.
    let pending = path.with_extension("sqlite.pending");
    for candidate in [&path,&pending] {
        match fs::symlink_metadata(candidate) {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Ok(_)=>return Err("같은 이름의 백업 파일이 이미 존재합니다.".into()),
            Err(e)=>return Err(err(e)),
        }
    }
    // Reserve the staging name exclusively. SQLite VACUUM INTO accepts an
    // empty existing file; never overwrite a pre-existing staging entry.
    fs::OpenOptions::new().write(true).create_new(true).open(&pending).map_err(err)?;
    let outcome = (|| {
        protect(&pending)?;
        // A read-only/query_only source must not require write admission.
        {
            let mut target=Connection::open_with_flags(&pending,OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(err)?;
            let copy=rusqlite::backup::Backup::new(conn,&mut target).map_err(err)?;
            copy.run_to_completion(64,std::time::Duration::from_millis(10),None).map_err(err)?;
            drop(copy);
            target.execute_batch("PRAGMA journal_mode=DELETE; VACUUM;").map_err(err)?;
        }
        plain_entry(&pending,false)?;
        let snapshot=Connection::open_with_flags(&pending,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
        validate(&snapshot)?;
        drop(snapshot);
        fs::OpenOptions::new().write(true).open(&pending).and_then(|file|file.sync_all()).map_err(err)?;
        plain_entry(&pending,false)?;
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Ok(_)=>return Err("같은 이름의 백업 파일이 이미 존재합니다.".into()),
            Err(e)=>return Err(err(e)),
        }
        // Both names are in the same checked directory.
        fs::rename(&pending,&path).map_err(err)?;
        Ok::<_, String>(())
    })();
    if outcome.is_err() { let _ = fs::remove_file(&pending); }
    outcome?;
    Ok(path)
}

pub fn manual_backup(conn: &Connection, base: &Path) -> Result<String, String> {
    let path = write_backup(conn, base, "manual", Local::now().date_naive())?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn list_backups(base: &Path) -> Result<Vec<String>, String> {
    let Some(dir) = checked_backup_dir(base, false)? else { return Ok(vec![]); };
    let mut names = fs::read_dir(dir).map_err(err)?.filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|v| v == "sqlite") && plain_entry(&e.path(), false).is_ok())
        .map(|entry| entry.path().to_string_lossy().into_owned()).collect::<Vec<_>>();
    names.sort();
    names.reverse();
    Ok(names)
}

/// Read the latest manual backup's metadata first; run the existing full
/// integrity check only for the exact immediately preceding migration image.
/// Missing or ambiguous evidence must not authorize a settings overwrite.
pub(crate) fn recent_first_upgrade_before_image(base:&Path,current_revision:u64)->Option<serde_json::Value>{
    let backups=list_backups(base).ok()?;
    let path=backups.iter().find(|name|
        Path::new(name).file_name().and_then(|name|name.to_str()).is_some_and(|name|name.starts_with("manual-")))?;
    // Restore raises the business revision even when it restores a different
    // marker-true image. An older manual backup and that revision alone
    // cannot prove a first upgrade. The existing pre-restore safety file is
    // the boundary; do not use evidence created before that restore.
    let created_ns=|path:&str,prefix:&str|->Option<u128>{
        let name=Path::new(path).file_name()?.to_str()?.strip_prefix(prefix)?.strip_suffix(".sqlite")?;
        let (_,tail)=name.split_once('-')?;
        let (ns,_)=tail.rsplit_once('-')?;
        ns.parse().ok()
    };
    let manual_ns=created_ns(path,"manual-")?;
    if backups.iter().filter(|name|Path::new(name).file_name().and_then(|n|n.to_str())
        .is_some_and(|n|n.starts_with("pre-restore-"))).any(|name|
        created_ns(name,"pre-restore-").is_none_or(|ns|ns>=manual_ns)){
        return None;
    }
    let path=Path::new(path);
    plain_entry(path,false).ok()?;
    let conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let metadata=crate::read_metadata_fields(&conn,&["revision","settings"]).ok()?;
    if metadata["revision"].as_u64().and_then(|rev|rev.checked_add(1))!=Some(current_revision)||
        metadata["settings"]["legacySalesRoutesMigrated"]==true{return None;}
    validate_database_snapshot(&conn).ok()
}

fn name_date(name: &str, prefix: &str) -> Option<NaiveDate> {
    let date = name.strip_prefix(prefix)?.get(..8)?;
    NaiveDate::parse_from_str(date, "%Y%m%d").ok()
}

fn month_has_permanent(dir: &Path, date: NaiveDate) -> Result<bool, String> {
    if !dir.exists() { return Ok(false); }
    for entry in fs::read_dir(dir).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".sqlite")
            && name_date(&name, "monthly-").is_some_and(|saved|
                saved.year() == date.year() && saved.month() == date.month())
            && plain_entry(&entry.path(), false).is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn day_has_automatic(dir: &Path, date: NaiveDate) -> Result<bool, String> {
    if !dir.exists() { return Ok(false); }
    for entry in fs::read_dir(dir).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".sqlite") { continue; }
        if (name_date(&name, "auto-") == Some(date) ||
            name_date(&name, "monthly-") == Some(date))
            && plain_entry(&entry.path(), false).is_ok() { return Ok(true); }
    }
    Ok(false)
}

/// Never delete unknown, manual, monthly, pre-restore, or legacy backup names.
/// A missing/invalid date also means preservation, not deletion.
pub fn prune_automatic(dir: &Path, date: NaiveDate) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(_) => plain_entry(dir, true)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(err(e)),
    }
    let oldest = date - CalendarDuration::days(BACKUP_KEEP_DAYS - 1);
    for entry in fs::read_dir(dir).map_err(err)? {
        let entry = entry.map_err(err)?;
        let path = entry.path();
        if path.extension().is_none_or(|v| v != "sqlite") { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name_date(&name, "auto-").is_some_and(|saved| saved < oldest)
            && plain_entry(&path, false).is_ok() {
            fs::remove_file(path).map_err(err)?;
        }
    }
    Ok(())
}

/// Called once on application startup. An app left open across midnight
/// does not schedule another backup until it is launched again.
/// A day without a backup has no invented file: the next actual backup
/// becomes that month's permanent first-backup day.
pub fn automatic_backup_if_needed(
    conn: &Connection, base: &Path, today: NaiveDate
) -> Result<Option<String>, String> {
    automatic_backup_if_needed_with(conn,base,today,validate_database,|_|Ok(()))
}

pub fn automatic_backup_if_needed_with(conn:&Connection,base:&Path,today:NaiveDate,
    validate:impl Fn(&Connection)->Result<(),String>,
    protect:impl Fn(&Path)->Result<(),String>)->Result<Option<String>,String>{
    let dir = checked_backup_dir(base, true)?.ok_or("백업 폴더 누락")?;
    if day_has_automatic(&dir, today)? {
        prune_automatic(&dir, today)?;
        return Ok(None);
    }
    let kind = if month_has_permanent(&dir, today)? { "auto" } else { "monthly" };
    let path = write_backup_with(conn,base,kind,today,validate,protect)?;
    prune_automatic(&dir, today)?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

fn copy_entire_db(source: &Connection, target: &mut Connection) -> Result<(), String> {
    {
        let copy = Backup::new(source, target).map_err(err)?;
        copy.run_to_completion(128, Duration::from_millis(20), None).map_err(err)?;
    }
    validate_database(target)
}

fn restore_selected(conn: &mut Connection, base: &Path, filename: &str,
    preserve_image_jobs: bool, native_v2: bool, admit:impl FnOnce()->Result<(),String>) -> Result<String, String> {
    let allowed = checked_backup_dir(base, false)?.ok_or("백업 폴더 누락")?;
    plain_entry(Path::new(filename), false)?;
    let selected = fs::canonicalize(filename).map_err(err)?;
    if selected.parent() != Some(allowed.as_path()) ||
        selected.extension().is_none_or(|ext| ext != "sqlite") ||
        !selected.is_file() {
        return Err("현재 작업공간 백업 폴더 안의 SQLite 파일만 복원할 수 있습니다.".into());
    }
    // Validate the selected backup BEFORE writing anything to the live DB.
    let backup = read_backup(&selected)?;
    if native_v2 && !matches!(recovery::schema_version(&backup)?,0|1|2) {
        return Err("현재 프로그램에서 복원할 수 없는 백업 DB 구조입니다.".into());
    }
    let active_revision = get_snapshot(conn)?["revision"].as_u64().ok_or("현재 DB 리비전 오류")?;
    let selected_revision = get_snapshot(&backup)?["revision"].as_u64().ok_or("백업 DB 리비전 오류")?;
    // Never reuse an old revision after restoring history: a stale editor must
    // not accidentally overwrite the newly restored data.
    let next_revision = active_revision.max(selected_revision)
        .checked_add(1).ok_or("리비전 한도 초과로 복원할 수 없습니다.")?;
    // Save the current entire SQLite DB, not just the app_state JSON.
    let safety = write_backup(conn, base, "pre-restore", Local::now().date_naive())?;
    admit()?;
    let result:Result<(),String> = (|| {
        copy_entire_db(&backup, conn)?;
        // Backups made before the split still contain legacy JSON. Convert
        // them transactionally after the entire backup is restored.
        recovery::migrate(conn)?;
        // Older backups predate the working-reception table. A restored DB
        // must still accept durable, pre-confirmation orders immediately.
        recovery::initialize_working(conn)?;
        // Keep the physical split envelope rather than re-embedding events.
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",
            [],|row|row.get(0)).map_err(err)?;
        let mut restored=crate::decode_physical_envelope(conn,&raw)?;
        restored["revision"] = json!(next_revision);
        recovery::strip_core(&mut restored);
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",
            [crate::encode_physical_envelope(conn,&restored)?]).map_err(err)?;
        // Retire legacy invoice names BEFORE declaring restore success.
        // A failure now follows the established pre-restore rollback path;
        // migration reuses the verified safety copy rather than creating a
        // second backup of intermediate restored data.
        crate::client_names::migrate_v2_with_verified_restore_backup(conn)?;
        // A restored older backup can contain the retired color placeholder.
        // Normalize it within this restore's verified rollback boundary.
        crate::product_colors::migrate_v2_with_verified_restore_backup(conn)?;
        let restored_revision=get_snapshot(conn)?["revision"].as_u64().ok_or("복원 DB 리비전 오류")?;
        crate::excel_aggregate_jobs::invalidate_after_restore(conn,restored_revision)?;
        if preserve_image_jobs{
            let previous=read_backup(&safety)?;
            crate::notification_store::preserve_image_archive_jobs(conn,&previous)?;
        }
        validate_database(conn)?;
        if native_v2 && recovery::schema_version(conn)? != 2 {
            return Err("복원 결과가 현재 프로그램에서 지원하는 DB 구조가 아닙니다.".into());
        }
        Ok(())
    })();
    if let Err(primary_error) = result {
        // The SQLite backup API is transactional, but independently verify
        // the rollback path and retain the safety copy for manual recovery.
        let rollback = read_backup(&safety)
            .and_then(|previous| copy_entire_db(&previous, conn));
        return match rollback {
            Ok(()) => Err(format!("복원을 취소하고 직전 상태로 되돌렸습니다: {primary_error}")),
            Err(rollback_error) => Err(format!(
                "복원 및 자동 원상복구에 실패했습니다. 안전 백업 {}을 보존했습니다. 오류: {primary_error}; 원상복구: {rollback_error}",
                safety.display())),
        };
    }
    Ok(safety.to_string_lossy().into_owned())
}

pub fn restore_backup(conn: &mut Connection, base: &Path, filename: &str)
    -> Result<String, String> {
    restore_selected(conn, base, filename,false,false,||Ok(()))
}

/// Native egui retains image movement evidence at the current filesystem
/// generation while restoring business history. Merge failure rolls back
/// through the ordinary verified pre-restore safety snapshot.
pub fn restore_backup_preserving_image_jobs(conn:&mut Connection,base:&Path,filename:&str)
    ->Result<String,String>{
    restore_selected(conn,base,filename,true,false,||Ok(()))
}

/// A license-aware caller validates its specific operation after the verified
/// pre-restore snapshot and immediately before any replacement. Once begun,
/// the exclusive restore must be able to complete or restore that safety copy.
pub fn restore_backup_preserving_image_jobs_with_admission(
    conn:&mut Connection,base:&Path,filename:&str,admit:impl FnOnce()->Result<(),String>
)->Result<String,String>{
    restore_selected(conn,base,filename,true,false,admit)
}

/// Native egui currently opens only v2. Legacy v0/v1 can migrate into v2;
/// v3 (and newer) may be valid shared backups but must never replace this host.
pub fn restore_native_v2_backup_with_admission(
    conn:&mut Connection,base:&Path,filename:&str,admit:impl FnOnce()->Result<(),String>
)->Result<String,String>{
    restore_selected(conn,base,filename,true,true,admit)
}



#[cfg(test)]
mod operational_backup_tests {
    use super::*;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize,Ordering};

    // Each test owns an isolated directory. Never resolves an app workspace
    // or reads a user DB/environment variable.
    struct Temp(PathBuf);
    impl Temp {
        fn new()->Self{
            static SEQ:AtomicUsize=AtomicUsize::new(0);
            let path=std::env::temp_dir().join(format!("bando-native-backup-{}-{}-{}",
                std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
                SEQ.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp{
        fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}
    }

    fn fixture(base:&Path)->Connection{
        fixture_with_colors(base,"Black","Black")
    }

    fn fixture_with_colors(base:&Path,default_color:&str,variant_color:&str)->Connection{
        let mut conn=Connection::open(base.join("synthetic.sqlite")).unwrap();
        conn.execute_batch(r#"
            PRAGMA journal_mode=WAL;
            PRAGMA wal_autocheckpoint=0;
            PRAGMA foreign_keys=ON;
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE product_index(id TEXT PRIMARY KEY,code TEXT,name TEXT,payload TEXT);
            CREATE TABLE order_index(id TEXT PRIMARY KEY,client_id TEXT,created_at TEXT,confirmed_at TEXT,status TEXT);
            CREATE TABLE receipt_archive(id TEXT PRIMARY KEY,order_id TEXT,record TEXT);
        "#).unwrap();
        recovery::create_v2_schema_for_tests(&conn).unwrap();
        recovery::initialize_working(&conn).unwrap();
        conn.execute("INSERT INTO core_schema(key,version) VALUES('business-core',2)",[]).unwrap();
        let state=json!({
            "revision":7,"aliases":[{"id":"alias","text":"합성 별칭","productId":"p","variantId":"v"}],
            "queue":[],"exports":[],"settings":{"accounts":[],"operatorName":"합성 담당자"},
            "workflow":{"shipments":[{"id":"s","orderId":"o","recipientId":"r"}],
                "events":[{"id":"event","action":"합성 원문 기록"}],"payments":[]},
            "products":[{"id":"p","code":"709","name":"합성 상품","defaultColor":default_color,
                "variants":[{"id":"v","color":variant_color,"wholesale":10000,"semi":12000,"retail":15000}]}],
            "clients":[{"id":"c","name":"합성 거래처","tier":"special","address":"합성 주소",
                "phone":"010-0000-0000","overrides":{"v":9000},
                "dispatchSenders":[{"id":"branch","name":"합성 송하인","address":"별도 출고지 2층",
                    "postcode":"01234","phone":"02-000-0000"}]}],
            "orders":[{"id":"o","clientId":"c","raw":"합성 주문 원문","status":"STATEMENT",
                "createdAt":"2026-11-13T09:00:00Z",
                "recipients":[{"id":"r","name":"합성 수취인","items":[{
                    "id":"i","productId":"p","variantId":"v","unitPrice":9000,"quantity":2}]}]}]
        });
        let tx=conn.transaction().unwrap();
        crate::store_v2_relational(&tx,&state).unwrap();
        tx.execute("INSERT INTO product_index VALUES('p','709','합성 상품',?1)",
            [state["products"][0].to_string()]).unwrap();
        tx.execute("INSERT INTO order_index VALUES('o','c','2026-11-13T09:00:00Z',NULL,'STATEMENT')",[]).unwrap();
        let mut envelope=state;
        recovery::strip_core(&mut envelope);
        tx.execute("INSERT INTO app_state VALUES(1,?1)",[envelope.to_string()]).unwrap();
        tx.execute("INSERT INTO receipt_archive VALUES('receipt:o','o',?1)",
            [json!({"original":"합성 주문 원문"}).to_string()]).unwrap();
        tx.execute("INSERT INTO reception_working_orders VALUES('draft','2026-11-13',?1)",
            [json!({"id":"draft","raw":"합성 임시 발주"}).to_string()]).unwrap();
        tx.execute("INSERT INTO reception_confirmed_edits VALUES('o','2026-11-13',?1,?2)",
            [json!({"id":"o","raw":"이전 원문"}).to_string(),
             json!({"id":"o","raw":"합성 수정안"}).to_string()]).unwrap();
        tx.commit().unwrap();
        validate_database(&conn).unwrap();
        conn
    }
    fn auxiliary(conn:&Connection)->Vec<String>{
        [
            "SELECT record FROM receipt_archive WHERE id='receipt:o'",
            "SELECT payload FROM reception_working_orders WHERE id='draft'",
            "SELECT base_payload FROM reception_confirmed_edits WHERE id='o'",
            "SELECT payload FROM reception_confirmed_edits WHERE id='o'",
            "SELECT payload FROM product_index WHERE id='p'",
            "SELECT status FROM order_index WHERE id='o'"
        ].iter().map(|sql|conn.query_row(sql,[],|r|r.get::<_,String>(0)).unwrap()).collect()
    }

    #[test]
    fn native_v2_restore_rejects_valid_v3_before_safety_and_accepts_v2(){
        let t=Temp::new();
        let mut live=fixture(&t.0);
        // The synthetic shipment lacks a shipping group. Remove only this
        // incomplete fixture row before exercising real workflow migration.
        let raw:String=live.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let mut envelope:Value=serde_json::from_str(&raw).unwrap();
        envelope["workflow"]["shipments"]=json!([]);
        live.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
        let v2=manual_backup(&live,&t.0).unwrap();
        crate::workflow_events::migrate_with_backup(&mut live,&t.0).unwrap().unwrap();
        let v3=manual_backup(&live,&t.0).unwrap();
        assert_eq!(recovery::schema_version(&read_backup(Path::new(&v3)).unwrap()).unwrap(),3);
        restore_backup(&mut live,&t.0,&v2).unwrap();
        assert_eq!(recovery::schema_version(&live).unwrap(),2);
        let before=get_snapshot(&live).unwrap();
        let aux=auxiliary(&live);
        let entries=list_backups(&t.0).unwrap();
        let mut admitted=false;
        let error=restore_native_v2_backup_with_admission(&mut live,&t.0,&v3,||{admitted=true;Ok(())}).unwrap_err();
        assert!(error.contains("백업 DB 구조"),"{error}");
        assert!(!admitted);
        assert_eq!(list_backups(&t.0).unwrap(),entries);
        assert_eq!(get_snapshot(&live).unwrap(),before);
        assert_eq!(auxiliary(&live),aux);
        assert_eq!(recovery::schema_version(&live).unwrap(),2);
        let safety=restore_native_v2_backup_with_admission(&mut live,&t.0,&v2,||{admitted=true;Ok(())}).unwrap();
        assert!(admitted);
        assert_eq!(recovery::schema_version(&live).unwrap(),2);
        assert_eq!(get_snapshot(&read_backup(Path::new(&safety)).unwrap()).unwrap(),before);
        let mut expected=before;
        expected["revision"]=json!(expected["revision"].as_u64().unwrap()+1);
        assert_eq!(get_snapshot(&live).unwrap(),expected);
        assert_eq!(auxiliary(&live),aux);
        drop(live);
        let reopened=Connection::open(t.0.join("synthetic.sqlite")).unwrap();
        assert_eq!(get_snapshot(&reopened).unwrap(),expected);
    }

    #[test]
    fn denied_restore_admission_preserves_original_after_safety_snapshot(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let selected=manual_backup(&conn,&temp.0).unwrap();
        let before=get_snapshot(&conn).unwrap();
        let mut called=false;
        let result=restore_backup_preserving_image_jobs_with_admission(
            &mut conn,&temp.0,&selected,||{called=true;Err("license denied".into())});
        assert!(called);
        assert_eq!(result.unwrap_err(),"license denied");
        assert_eq!(get_snapshot(&conn).unwrap(),before);
        assert_eq!(list_backups(&temp.0).unwrap().len(),2);
    }

    #[test]
    fn completed_pre_document_review_order_survives_backup_restore(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        // Historical fixture only: preserve retired JSON metadata as opaque
        // saved data, without reintroducing an operational reader.
        let key=concat!("unassigned","Evidence");
        let mut order=get_snapshot(&conn).unwrap()["orders"][0].clone();
        order["confirmedAt"]=json!("2026-11-13T09:01:00Z");
        order["status"]=json!("EXPORTED");
        order["paid"]=json!(true);
        order["receipt"]=json!({"original":"합성 주문 원문"});
        let mut row=order["recipients"][0].clone();
        row[key]=json!([{"kind":"quantity","text":"한개","start":0,"end":2}]);
        row[concat!("unassigned","ReviewRetained")]=json!(true);
        row.as_object_mut().unwrap().remove("items");
        order.as_object_mut().unwrap().remove("recipients");
        conn.execute("UPDATE core_orders SET confirmed_at=?1,status='EXPORTED',payload=?2 WHERE id='o'",
            rusqlite::params!["2026-11-13T09:01:00Z",order.to_string()]).unwrap();
        conn.execute("UPDATE core_recipients SET payload=?1 WHERE id='r'",[row.to_string()]).unwrap();
        conn.execute("UPDATE order_index SET confirmed_at=?1,status='EXPORTED' WHERE id='o'",
            ["2026-11-13T09:01:00Z"]).unwrap();
        conn.execute("DELETE FROM reception_working_orders",[]).unwrap();
        conn.execute("DELETE FROM reception_confirmed_edits",[]).unwrap();
        let before=get_snapshot(&conn).unwrap()["orders"][0].clone();
        let backup=manual_backup(&conn,&temp.0).unwrap();
        let changed=crate::update_v2_snapshot(&mut conn,7,false,|current|{
            let mut next=current.clone();
            next["settings"]["operatorName"]=json!("변경 담당자");
            Ok(next)
        }).unwrap();
        assert_eq!(changed["orders"][0],before);
        restore_backup(&mut conn,&temp.0,&backup).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap()["orders"][0],before);
        assert_eq!(get_snapshot(&read_backup(Path::new(&backup)).unwrap()).unwrap()["orders"][0],before);
        for table in ["reception_working_orders","reception_confirmed_edits"]{
            assert_eq!(conn.query_row(&format!("SELECT COUNT(*) FROM {table}"),[],|r|r.get::<_,i64>(0)).unwrap(),0);
        }
    }

    #[test]
    fn aggregate_jobs_survive_real_backup_and_restore_with_new_generation(){
        use crate::excel_aggregate_jobs as jobs;
        let temp=Temp::new();let mut conn=fixture(&temp.0);
        let root=temp.0.canonicalize().unwrap();
        let p=jobs::target(&root,"2026-11-27","STORE").unwrap();
        jobs::enqueue(&conn,"2026-11-27","STORE",p.to_str().unwrap(),7).unwrap();
        let j=jobs::jobs(&conn,0,false).unwrap().remove(0);
        jobs::mark_saved(&conn,&j,"old-hash").unwrap();
        let backup=manual_backup(&conn,&temp.0).unwrap();
        let backup_db=read_backup(Path::new(&backup)).unwrap();
        assert_eq!(jobs::current(&backup_db,&j).unwrap().unwrap().saved,7);
        drop(backup_db);
        let changed=crate::update_v2_snapshot(&mut conn,7,false,|s|{
            let mut next=s.clone();next["settings"]["operatorName"]=json!("변경 담당자");Ok(next)
        }).unwrap();
        assert_eq!(changed["revision"],8);
        jobs::enqueue(&conn,"2026-11-27","STORE",p.to_str().unwrap(),8).unwrap();
        restore_backup(&mut conn,&temp.0,&backup).unwrap();
        let restored=jobs::current(&conn,&j).unwrap().unwrap();
        assert_eq!((restored.desired,restored.saved,restored.hash),(9,0,None));
        assert_eq!(get_snapshot(&conn).unwrap()["revision"],9);
        assert_eq!(jobs::jobs(&conn,0,false).unwrap().len(),1);
    }
    // Use the existing notification table directly for synthetic journal
    // fixtures until the native image movement writer is integrated.
    fn journal_row(conn:&Connection,id:&str)->Value{
        let raw:String=conn.query_row("SELECT payload FROM hub_notifications WHERE id=?1",
            [id],|r|r.get(0)).unwrap();
        serde_json::from_str(&raw).unwrap()
    }

    #[test]
    fn image_file_journal_keeps_latest_location_when_business_history_is_restored(){
        let temp=Temp::new();let mut conn=fixture(&temp.0);
        crate::notification_store::record_file_error(&conn,"old","old.xlsx","date","old").unwrap();
        let mut stage=json!({"id":"image-processing:one","at":"old","source":"발주 이미지",
            "phase":"processing","orderId":"one","imageKey":"key","archivePending":true});
        conn.execute("INSERT INTO hub_notifications(id,at,read,payload) VALUES(?1,'old',0,?2)",
            ["image-processing:one",&stage.to_string()]).unwrap();
        let saved=manual_backup(&conn,&temp.0).unwrap();
        stage["archivePending"]=json!(false);stage["dismissed"]=json!(true);
        stage["destination"]=json!("staged.png");
        conn.execute("UPDATE hub_notifications SET payload=?1,read=1 WHERE id='image-processing:one'",
            [stage.to_string()]).unwrap();
        let final_job=json!({"id":"image-archive:one","at":"new","source":"발주 이미지",
            "phase":"library","orderId":"one","imageKey":"key","destination":"library.png",
            "archivePending":false,"dismissed":true});
        conn.execute("INSERT INTO hub_notifications(id,at,read,payload) VALUES(?1,'new',1,?2)",
            ["image-archive:one",&final_job.to_string()]).unwrap();
        crate::notification_store::record_file_error(&conn,"new","new.xlsx","date","new").unwrap();
        crate::update_v2_snapshot(&mut conn,7,false,|current|{
            let mut next=current.clone();next["settings"]["operatorName"]=json!("later");Ok(next)
        }).unwrap();
        let safety=restore_backup_preserving_image_jobs(&mut conn,&temp.0,&saved).unwrap();
        assert_eq!(get_snapshot(&conn).unwrap()["revision"],9);
        assert_ne!(get_snapshot(&conn).unwrap()["settings"]["operatorName"],"later");
        assert_eq!(journal_row(&conn,"image-processing:one"),stage);
        assert_eq!(journal_row(&conn,"image-archive:one"),final_job);
        let read:i64=conn.query_row("SELECT read FROM hub_notifications WHERE id='image-processing:one'",[],|r|r.get(0)).unwrap();
        assert_eq!(read,1);
        let notices=crate::notification_store::load(&conn).unwrap();
        assert!(notices.iter().any(|n|n["id"]=="old:error"));
        assert!(!notices.iter().any(|n|n["id"]=="new:error"));
        let old=read_backup(Path::new(&saved)).unwrap();
        assert_eq!(journal_row(&old,"image-processing:one")["archivePending"],true);
        let prior=read_backup(Path::new(&safety)).unwrap();
        assert_eq!(journal_row(&prior,"image-archive:one"),final_job);
        drop(old);drop(prior);drop(conn);
        let reopened=Connection::open(temp.0.join("synthetic.sqlite")).unwrap();
        assert_eq!(journal_row(&reopened,"image-archive:one"),final_job);
    }

    #[test]
    fn image_journal_merge_skips_empty_history_and_streams_multiple_records(){
        use crate::notification_store as store;
        let prior=Connection::open_in_memory().unwrap();
        let mut restored=Connection::open_in_memory().unwrap();
        store::record_file_error(&prior,"old","old.xlsx","date","old").unwrap();
        store::preserve_image_archive_jobs(&mut restored,&prior).unwrap();
        let tables:i64=restored.query_row("SELECT count(*) FROM sqlite_master WHERE name='hub_notifications'",
            [],|r|r.get(0)).unwrap();
        assert_eq!(tables,0);
        store::record_file_error(&restored,"kept","kept.xlsx","date","kept").unwrap();
        {
            let mut insert=prior.prepare("INSERT INTO hub_notifications(id,at,read,payload) VALUES(?1,'date',?2,?3)").unwrap();
            for i in 0..128{
                let id=format!("image-archive:{i}");
                let job=json!({"id":id,"source":"발주 이미지","destination":format!("{i}.png"),"archivePending":false});
                insert.execute(rusqlite::params![id,i%2,job.to_string()]).unwrap();
            }
        }
        store::preserve_image_archive_jobs(&mut restored,&prior).unwrap();
        store::preserve_image_archive_jobs(&mut restored,&prior).unwrap();
        let count:i64=restored.query_row("SELECT count(*) FROM hub_notifications",[],|r|r.get(0)).unwrap();
        assert_eq!(count,129);
        for i in 0..128{
            let id=format!("image-archive:{i}");
            assert_eq!(journal_row(&restored,&id),journal_row(&prior,&id));
            let read:i64=restored.query_row("SELECT read FROM hub_notifications WHERE id=?1",[&id],|r|r.get(0)).unwrap();
            assert_eq!(read,i%2);
        }
        // Image retry notices now share the existing inbox. Verify every
        // visible record, while preserving the exact journal/read assertions.
        let notices=store::load(&restored).unwrap();
        assert_eq!(notices.len(),129);
        assert_eq!(notices.iter().filter(|n|n["id"]=="kept:error").count(),1);
        for i in 0..128{
            let id=format!("image-archive:{i}");
            let notice=notices.iter().find(|n|n["id"].as_str()==Some(id.as_str())).unwrap();
            assert_eq!(notice["destination"],format!("{i}.png"));
            assert_eq!(notice["read"],i%2!=0);
        }
    }

    #[test]
    fn image_journal_conflict_rolls_back_the_entire_restore(){
        let temp=Temp::new();let mut conn=fixture(&temp.0);
        crate::notification_store::record_file_error(&conn,"collision","old.xlsx","date","old").unwrap();
        let saved=manual_backup(&conn,&temp.0).unwrap();
        let job=json!({"id":"collision:error","at":"new","source":"발주 이미지",
            "phase":"library","orderId":"one","imageKey":"key","destination":"library.png",
            "archivePending":false});
        conn.execute("UPDATE hub_notifications SET at='new',payload=?1 WHERE id='collision:error'",
            [job.to_string()]).unwrap();
        crate::update_v2_snapshot(&mut conn,7,false,|current|{
            let mut next=current.clone();next["settings"]["operatorName"]=json!("later");Ok(next)
        }).unwrap();
        let before=get_snapshot(&conn).unwrap();
        assert!(restore_backup_preserving_image_jobs(&mut conn,&temp.0,&saved).is_err());
        assert_eq!(get_snapshot(&conn).unwrap(),before);
        assert_eq!(journal_row(&conn,"collision:error"),job);
        assert!(list_backups(&temp.0).unwrap().iter().any(|p|Path::new(p).file_name().unwrap().to_string_lossy().starts_with("pre-restore-")));
    }

    #[test]
    fn full_wal_backup_restore_preserves_core_auxiliary_and_pre_restore_snapshot(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let before=get_snapshot(&conn).unwrap();
        let before_aux=auxiliary(&conn);
        let backup=manual_backup(&conn,&temp.0).unwrap();
        {
            let saved=read_backup(Path::new(&backup)).unwrap();
            assert_eq!(get_snapshot(&saved).unwrap(),before);
            assert_eq!(auxiliary(&saved),before_aux);
        }
        let changed=crate::update_v2_snapshot(&mut conn,7,false,|current|{
            let mut next=current.clone();
            next["products"][0]["variants"][0]["retail"]=json!(16000);
            next["settings"]["operatorName"]=json!("변경 담당자");
            Ok(next)
        }).unwrap();
        assert_eq!(changed["revision"],8);
        conn.execute("UPDATE reception_working_orders SET payload=?1 WHERE id='draft'",
            [json!({"id":"draft","raw":"변경 임시 발주"}).to_string()]).unwrap();
        conn.execute("UPDATE receipt_archive SET record=?1 WHERE id='receipt:o'",
            [json!({"original":"합성 변경 기록"}).to_string()]).unwrap();
        conn.execute("UPDATE reception_confirmed_edits SET payload=?1 WHERE id='o'",
            [json!({"id":"o","raw":"변경 수정안"}).to_string()]).unwrap();
        let changed_aux=auxiliary(&conn);
        let safety=restore_backup(&mut conn,&temp.0,&backup).unwrap();
        assert!(Path::new(&safety).file_name().unwrap().to_string_lossy().starts_with("pre-restore-"));
        {
            let saved=read_backup(Path::new(&safety)).unwrap();
            assert_eq!(get_snapshot(&saved).unwrap(),changed);
            assert_eq!(auxiliary(&saved),changed_aux);
        }
        let mut restored=get_snapshot(&conn).unwrap();
        assert_eq!(restored["revision"],9);
        assert_eq!(auxiliary(&conn),before_aux);
        restored["revision"]=before["revision"].clone();
        assert_eq!(restored,before);
        // A pre-restore editor cannot overwrite a newer restored revision.
        assert!(crate::write_v2_snapshot(&mut conn,changed,8,false).is_err());
        drop(conn);
        let reopened=Connection::open(temp.0.join("synthetic.sqlite")).unwrap();
        validate_database(&reopened).unwrap();
        assert_eq!(get_snapshot(&reopened).unwrap()["revision"],9);
        assert_eq!(auxiliary(&reopened),before_aux);
    }

    #[test]
    fn restoring_old_v2_color_placeholders_clears_catalog_without_rewriting_backup(){
        let old_dir=Temp::new();
        let old=fixture_with_colors(&old_dir.0,"색상 미표기","단일");
        let historical=get_snapshot(&old).unwrap();
        let live_dir=Temp::new();
        let mut live=fixture(&live_dir.0);
        let backup=manual_backup(&old,&live_dir.0).unwrap();
        restore_backup(&mut live,&live_dir.0,&backup).unwrap();
        let restored=get_snapshot(&live).unwrap();
        assert_eq!(restored["products"][0]["defaultColor"],"");
        assert_eq!(restored["products"][0]["variants"][0]["color"],"");
        assert_eq!(restored["products"][0]["variants"][0]["id"],"v");
        assert_eq!(restored["products"][0]["variants"][0]["retail"],15000);
        assert_eq!(restored["orders"],historical["orders"]);
        let index:String=live.query_row("SELECT payload FROM product_index WHERE id='p'",[],|r|r.get(0)).unwrap();
        let indexed:Value=serde_json::from_str(&index).unwrap();
        assert_eq!(indexed["defaultColor"],"");
        assert_eq!(indexed["variants"][0]["color"],"");
        assert_eq!(get_snapshot(&read_backup(Path::new(&backup)).unwrap()).unwrap(),historical);
        assert_eq!(crate::product_colors::migrate_v2(&mut live,&live_dir.0).unwrap(),0);
    }

    #[test]
    fn invalid_and_outside_backups_are_rejected_before_any_restore_write(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let before=get_snapshot(&conn).unwrap();
        let before_aux=auxiliary(&conn);
        let saved=manual_backup(&conn,&temp.0).unwrap();
        let outside=temp.0.join("outside.sqlite");
        fs::copy(&saved,&outside).unwrap();
        let corrupt=backup_dir(&temp.0).join("corrupt.sqlite");
        fs::write(&corrupt,b"not a sqlite database").unwrap();
        let invalid=backup_dir(&temp.0).join("missing-price.sqlite");
        fs::copy(&saved,&invalid).unwrap();
        {
            let invalid_db=Connection::open(&invalid).unwrap();
            invalid_db.execute("DELETE FROM core_product_prices WHERE product_id='p'",[]).unwrap();
        }
        let count=list_backups(&temp.0).unwrap().len();
        for path in [&outside,&corrupt,&invalid] {
            assert!(restore_backup(&mut conn,&temp.0,path.to_str().unwrap()).is_err());
            assert_eq!(get_snapshot(&conn).unwrap(),before);
            assert_eq!(auxiliary(&conn),before_aux);
        }
        assert_eq!(list_backups(&temp.0).unwrap().len(),count);
    }

    #[test]
    fn automatic_backup_retention_preserves_monthly_manual_and_safety_files(){
        let temp=Temp::new();
        let conn=fixture(&temp.0);
        let day=|y,m,d|NaiveDate::from_ymd_opt(y,m,d).unwrap();
        // Simulated interruption before a snapshot can be published.
        let dir=backup_dir(&temp.0);
        fs::create_dir_all(&dir).unwrap();
        let incomplete=dir.join("monthly-20261001-interrupted.sqlite.pending");
        fs::write(&incomplete,b"partial snapshot").unwrap();
        assert!(list_backups(&temp.0).unwrap().is_empty());
        let monthly=automatic_backup_if_needed(&conn,&temp.0,day(2026,10,1)).unwrap().unwrap();
        assert_eq!(fs::read(&incomplete).unwrap(),b"partial snapshot");
        assert_eq!(list_backups(&temp.0).unwrap(),vec![monthly.clone()]);
        assert!(!Path::new(&monthly).with_extension("sqlite.pending").exists());
        assert!(Path::new(&monthly).file_name().unwrap().to_string_lossy().starts_with("monthly-20261001-"));
        assert!(automatic_backup_if_needed(&conn,&temp.0,day(2026,10,1)).unwrap().is_none());
        let expired=automatic_backup_if_needed(&conn,&temp.0,day(2026,10,2)).unwrap().unwrap();
        let boundary=automatic_backup_if_needed(&conn,&temp.0,day(2026,10,3)).unwrap().unwrap();
        let manual=manual_backup(&conn,&temp.0).unwrap();
        let safety=write_backup(&conn,&temp.0,"pre-restore",day(2026,10,1)).unwrap();
        let unknown=backup_dir(&temp.0).join("legacy-unknown.sqlite");
        fs::copy(&manual,&unknown).unwrap();
        let next=automatic_backup_if_needed(&conn,&temp.0,day(2026,11,1)).unwrap().unwrap();
        assert!(Path::new(&next).file_name().unwrap().to_string_lossy().starts_with("monthly-20261101-"));
        assert!(!Path::new(&expired).exists());
        for path in [Path::new(&monthly),Path::new(&boundary),Path::new(&manual),&safety,&unknown,Path::new(&next)]{
            assert!(path.is_file(),"preserve {}",path.display());
            assert!(read_backup(path).is_ok());
        }
    }

    // Former Tauri adapter test, now exercised through the common engine
    // already called by native startup. Use actual native fixture snapshots.
    #[test]
    fn first_actual_backup_in_month_becomes_permanent_even_after_closed_days(){
        let temp=Temp::new();
        let conn=fixture(&temp.0);
        let expected=get_snapshot(&conn).unwrap();
        let expected_aux=auxiliary(&conn);
        let date=|s|NaiveDate::parse_from_str(s,"%Y%m%d").unwrap();
        let dec=automatic_backup_if_needed(&conn,&temp.0,date("20261203")).unwrap().unwrap();
        assert!(dec.contains("monthly-20261203"));
        assert!(automatic_backup_if_needed(&conn,&temp.0,date("20261203")).unwrap().is_none());
        let daily=automatic_backup_if_needed(&conn,&temp.0,date("20261204")).unwrap().unwrap();
        assert!(daily.contains("auto-20261204"));
        let jan=automatic_backup_if_needed(&conn,&temp.0,date("20270105")).unwrap().unwrap();
        assert!(jan.contains("monthly-20270105"));
        let backups=list_backups(&temp.0).unwrap();
        assert_eq!(backups.len(),2);
        assert!(backups.contains(&dec)&&backups.contains(&jan));
        assert!(!Path::new(&daily).exists());
        for name in [dec,jan]{
            let backup=read_backup(Path::new(&name)).unwrap();
            assert_eq!(get_snapshot(&backup).unwrap(),expected);
            assert_eq!(auxiliary(&backup),expected_aux);
        }
        assert_eq!(get_snapshot(&conn).unwrap(),expected);
        assert_eq!(auxiliary(&conn),expected_aux);
    }

    #[test]
    fn retention_prunes_only_expired_auto_and_keeps_monthly_manual_safety_and_legacy(){
        let temp=Temp::new();
        let dir=backup_dir(&temp.0);
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "auto-20260901-1.sqlite","auto-20261009-1.sqlite",
            "auto-20261010-1.sqlite","auto-invalid.sqlite",
            "monthly-20260901-1.sqlite","manual-20260801-1.sqlite",
            "pre-restore-20260801-1.sqlite","bando-hub-old.sqlite"
        ]{fs::write(dir.join(name),b"fixture").unwrap();}
        prune_automatic(&dir,NaiveDate::from_ymd_opt(2026,11,8).unwrap()).unwrap();
        for expired in ["auto-20260901-1.sqlite","auto-20261009-1.sqlite"]{
            assert!(!dir.join(expired).exists());
        }
        for retained in [
            "auto-20261010-1.sqlite","auto-invalid.sqlite","monthly-20260901-1.sqlite",
            "manual-20260801-1.sqlite","pre-restore-20260801-1.sqlite","bando-hub-old.sqlite"
        ]{assert_eq!(fs::read(dir.join(retained)).unwrap(),b"fixture");}
    }

    #[test]
    fn legacy_backup_restores_exact_prices_aliases_draft_and_frozen_orders_then_rolls_back_ambiguous_input(){
        let temp=Temp::new();
        let base=temp.0.clone();
        let path=base.join("synthetic.sqlite");
        let mut live=fixture(&base);
        let current=get_snapshot(&live).unwrap();
        assert_eq!(current["revision"],7);

        let mut legacy:Value=serde_json::from_str(
            include_str!("../resources/legacy-state-seed-303.json")).unwrap();
        // Recreate obsolete stored values explicitly even though the
        // bundled legacy catalog no longer contains them.
        let obsolete=legacy["products"].as_array_mut().unwrap().iter_mut()
            .find(|p|p["defaultColor"]=="" && p["variants"].as_array().is_some_and(|vs|
                vs.len()==1 && vs[0]["color"]=="")).unwrap();
        let obsolete_id=obsolete["id"].as_str().unwrap().to_owned();
        obsolete["defaultColor"]=json!("색상 미표기");
        obsolete["variants"][0]["color"]=json!("단일");
        let idx=legacy["products"].as_array().unwrap().iter()
            .position(|p|p["id"]=="bando-site-351").unwrap();
        let first=legacy["products"][idx]["variants"][0]["id"].as_str().unwrap().to_owned();
        let second=legacy["products"][idx]["variants"][1]["id"].as_str().unwrap().to_owned();
        legacy["products"][idx]["variants"][0]["wholesale"]=json!(18321);
        legacy["products"][idx]["variants"][0]["semi"]=json!(28321);
        legacy["products"][idx]["variants"][0]["retail"]=json!(38321);
        legacy["products"][idx]["variants"][1]["wholesale"]=json!(18322);
        legacy["products"][idx]["variants"][1]["semi"]=json!(28322);
        legacy["products"][idx]["variants"][1]["retail"]=json!(38322);
        let mut overrides=serde_json::Map::new();
        overrides.insert(first.clone(),json!(16321));
        legacy["clients"]=json!([{
            "id":"legacy-dealer","name":"이전 대리점","tier":"special",
            "address":"예전 발송 주소","phone":"010-0000-0000","overrides":overrides
        }]);
        legacy["aliases"]=json!([
            {"id":"legacy-scoped","clientId":"legacy-dealer",
             "text":"거래처 내부 별칭","productId":"bando-site-351","variantId":first},
            {"id":"legacy-shared","clientId":null,
             "text":"공통 별칭","productId":"bando-site-351","variantId":second}
        ]);
        legacy["orders"]=json!([
            {"id":"legacy-draft","clientId":"legacy-dealer",
             "createdAt":"2026-11-08T01:00:00+09:00","status":"REVIEW",
             "recipients":[{
                 "id":"legacy-draft-recipient","name":"가상 수취인",
                 "items":[{"id":"legacy-draft-item","productId":"bando-site-351",
                     "variantId":second,"name":"프로스트 구성","quantity":2,"unitPrice":28322}]
             }]},
            {"id":"legacy-confirmed","clientId":"legacy-dealer",
             "createdAt":"2026-11-08T01:00:00+09:00",
             "confirmedAt":"2026-11-08T01:05:00+09:00","status":"STATEMENT",
             "raw":"과거 발주 원문","receipt":{"original":"과거 발주 원문","actor":"가상 작업자"},
             "confirmationSnapshot":{"raw":"과거 발주 원문","recipients":[{
                 "items":[{"productId":"bando-site-351","variantId":first,
                     "name":"과거 확정 상품명","quantity":3,"unitPrice":16321}]}]},
             "recipients":[{
                 "id":"legacy-confirmed-recipient","name":"가상 수취인",
                 "items":[{"id":"legacy-confirmed-item","productId":"bando-site-351",
                     "variantId":first,"name":"과거 확정 상품명","quantity":3,"unitPrice":16321}]
             }]}
        ]);
        let frozen=legacy["orders"][1].clone();
        legacy["revision"]=json!(7);
        // Unlike manual_backup, a hand-crafted historical fixture must create
        // its target directory before Connection::open on Windows.
        fs::create_dir_all(base.join("backups")).unwrap();
        let backup_file=base.join("backups").join("manual-legacy-v0.sqlite");
        let create_legacy=|destination:&Path,data:&Value|{
            let conn=Connection::open(destination).unwrap();
            conn.execute_batch(r#"
                CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT NOT NULL);
                CREATE TABLE product_index(
                    id TEXT PRIMARY KEY,code TEXT NOT NULL,name TEXT NOT NULL,payload TEXT NOT NULL);
                CREATE TABLE order_index(
                    id TEXT PRIMARY KEY,client_id TEXT NOT NULL,created_at TEXT NOT NULL,
                    confirmed_at TEXT,status TEXT NOT NULL);
                CREATE TABLE receipt_archive(
                    id TEXT PRIMARY KEY,order_id TEXT NOT NULL,record TEXT NOT NULL);
            "#).unwrap();
            conn.execute("INSERT INTO app_state(id,payload) VALUES (1,?1)",
                [serde_json::to_string(data).unwrap()]).unwrap();
            // Old backups can contain the frozen receipt only inside the order
            // JSON, before an independent receipt_archive row was introduced.
            // The restore migration must backfill it without changing the order.
            conn
        };
        let historical=create_legacy(&backup_file,&legacy);
        assert_eq!(get_snapshot(&historical).unwrap(),legacy);
        drop(historical);

        let safety=restore_native_v2_backup_with_admission(&mut live,&base,&backup_file.to_string_lossy(),||Ok(())).unwrap();
        assert_eq!(recovery::schema_version(&live).unwrap(),2);
        let restored=get_snapshot(&live).unwrap();
        // The restored revision-7 snapshot advances to 8; the verified
        // one-time legacy color normalization is a second committed write.
        assert_eq!(restored["revision"],9);
        assert_eq!(restored["clients"],legacy["clients"]);
        assert_eq!(restored["orders"][1],frozen);
        let cleaned=restored["products"].as_array().unwrap().iter()
            .find(|p|p["id"]==obsolete_id.as_str()).unwrap();
        assert_eq!(cleaned["defaultColor"],"");
        assert_eq!(cleaned["variants"][0]["color"],"");
        assert_eq!(get_snapshot(&read_backup(&backup_file).unwrap()).unwrap(),legacy);
        let clear=restored["products"].as_array().unwrap().iter()
            .find(|p|p["variants"][0]["id"]==first).unwrap();
        let frost=restored["products"].as_array().unwrap().iter()
            .find(|p|p["variants"][0]["id"]==second).unwrap();
        assert_eq!(clear["variants"][0]["wholesale"],18321);
        assert_eq!(clear["variants"][0]["semi"],28321);
        assert_eq!(clear["variants"][0]["retail"],38321);
        assert_eq!(frost["variants"][0]["wholesale"],18322);
        assert_eq!(frost["variants"][0]["semi"],28322);
        assert_eq!(frost["variants"][0]["retail"],38322);
        assert_eq!(restored["clients"][0]["overrides"][first.as_str()],16321);
        assert_eq!(restored["aliases"][0]["productId"],clear["id"]);
        assert_eq!(restored["aliases"][1]["productId"],frost["id"]);
        assert_eq!(restored["aliases"][0]["clientId"],"legacy-dealer");
        assert_eq!(restored["aliases"][1]["clientId"],Value::Null);
        assert_eq!(restored["orders"][0]["recipients"][0]["items"][0]["productId"],frost["id"]);
        assert_eq!(restored["orders"][0]["recipients"][0]["items"][0]["unitPrice"],28322);
        assert_eq!(restored["orders"][1]["recipients"][0]["items"][0]["productId"],"bando-site-351");
        assert_eq!(live.query_row("SELECT COUNT(*) FROM core_product_prices",[],
            |r|r.get::<_,i64>(0)).unwrap(),360);
        assert_eq!(live.query_row("SELECT COUNT(*) FROM order_index",[],
            |r|r.get::<_,i64>(0)).unwrap(),2);
        let archived:String=live.query_row(
            "SELECT record FROM receipt_archive WHERE id='receipt:legacy-confirmed'",[],
            |r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&archived).unwrap(),
            legacy["orders"][1]["receipt"]);
        recovery::verify(&live).unwrap();
        let safety_conn=read_backup(Path::new(&safety)).unwrap();
        assert_eq!(get_snapshot(&safety_conn).unwrap(),current);
        drop(safety_conn);

        // The same legacy database with an unresolvable alias can be opened
        // as a valid SQLite file, but its migration must fail and restore the
        // complete pre-restore state (rather than dropping any order or price).
        let mut ambiguous=legacy.clone();
        ambiguous["aliases"][0].as_object_mut().unwrap().remove("variantId");
        let invalid_path=base.join("backups").join("manual-ambiguous-v0.sqlite");
        let invalid=create_legacy(&invalid_path,&ambiguous);
        drop(invalid);
        let before=get_snapshot(&live).unwrap();
        let before_audit:String=live.query_row(
            "SELECT record FROM receipt_archive WHERE id='receipt:legacy-confirmed'",[],
            |r|r.get(0)).unwrap();
        let err=restore_native_v2_backup_with_admission(&mut live,&base,&invalid_path.to_string_lossy(),||Ok(())).unwrap_err();
        assert!(err.contains("별칭"),"unexpected restoration error: {err}");
        assert_eq!(get_snapshot(&live).unwrap(),before);
        let after_audit:String=live.query_row(
            "SELECT record FROM receipt_archive WHERE id='receipt:legacy-confirmed'",[],
            |r|r.get(0)).unwrap();
        assert_eq!(after_audit,before_audit);
        recovery::verify(&live).unwrap();

        // A legacy backup with a *different* receipt under an existing audit ID
        // is rejected rather than overwriting immutable evidence.
        let conflict_path=base.join("backups").join("manual-conflicting-audit-v0.sqlite");
        let conflicting=create_legacy(&conflict_path,&legacy);
        conflicting.execute(
            "INSERT INTO receipt_archive(id,order_id,record)
             VALUES ('receipt:legacy-confirmed','legacy-confirmed',?1)",
            [r#"{"original":"변조된 가상 접수 원문"}"#]
        ).unwrap();
        drop(conflicting);
        let before_conflict=get_snapshot(&live).unwrap();
        let failure=restore_backup(&mut live,&base,&conflict_path.to_string_lossy()).unwrap_err();
        assert!(failure.contains("충돌"),"unexpected conflict response: {failure}");
        assert_eq!(get_snapshot(&live).unwrap(),before_conflict);
        assert_eq!(live.query_row(
            "SELECT record FROM receipt_archive WHERE id='receipt:legacy-confirmed'",[],
            |r|r.get::<_,String>(0)).unwrap(),before_audit);
        recovery::verify(&live).unwrap();
        drop(live);
        let reopened=Connection::open(&path).unwrap();
        validate_database(&reopened).unwrap();
        assert_eq!(get_snapshot(&reopened).unwrap(),before);
        drop(reopened);
    }

    #[test]
    fn first_upgrade_proof_cannot_cross_a_pre_restore_safety_boundary(){
        let temp=Temp::new();
        let conn=fixture(&temp.0);
        manual_backup(&conn,&temp.0).unwrap();
        assert_eq!(recent_first_upgrade_before_image(&temp.0,8).unwrap()["revision"],7);
        write_backup(&conn,&temp.0,"pre-restore",Local::now().date_naive()).unwrap();
        assert!(recent_first_upgrade_before_image(&temp.0,8).is_none(),
            "a restore can also advance the revision from 7 to 8");
        manual_backup(&conn,&temp.0).unwrap();
        assert_eq!(recent_first_upgrade_before_image(&temp.0,8).unwrap()["revision"],7,
            "a new verified manual backup after the restore remains eligible");
    }

    #[test]
    fn native_revision_compare_and_swap_rejects_stale_independent_writer(){
        let temp=Temp::new();
        let mut first=fixture(&temp.0);
        let mut second=Connection::open(temp.0.join("synthetic.sqlite")).unwrap();
        let old=get_snapshot(&second).unwrap();
        let written=crate::update_v2_snapshot(&mut first,7,false,|state|{
            let mut next=state.clone();
            next["settings"]["operatorName"]=json!("첫 번째 저장");
            Ok(next)
        }).unwrap();
        assert_eq!(written["revision"],8);
        let mut stale=old;
        stale["settings"]["operatorName"]=json!("오래된 저장");
        assert!(crate::write_v2_snapshot(&mut second,stale,7,false).is_err());
        assert_eq!(get_snapshot(&second).unwrap(),written);
    }

    #[test]
    fn failed_envelope_write_rolls_back_relational_price_and_legacy_index(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let before=get_snapshot(&conn).unwrap();
        let before_aux=auxiliary(&conn);
        conn.execute_batch("CREATE TRIGGER fail_envelope BEFORE UPDATE ON app_state
            BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END;").unwrap();
        let result=crate::update_v2_snapshot(&mut conn,7,false,|state|{
            let mut next=state.clone();
            next["products"][0]["variants"][0]["retail"]=json!(99999);
            Ok(next)
        });
        assert!(result.is_err());
        assert_eq!(get_snapshot(&conn).unwrap(),before);
        assert_eq!(auxiliary(&conn),before_aux);
        validate_database(&conn).unwrap();
    }

    #[test]
    fn failure_after_selected_copy_restores_exact_pre_restore_database(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let selected=manual_backup(&conn,&temp.0).unwrap();
        // A valid SQLite backup whose trigger fails only when restoration
        // attempts to write its new revision, AFTER copying the selected DB.
        {
            let selected_db=Connection::open(&selected).unwrap();
            selected_db.execute_batch("CREATE TRIGGER synthetic_restore_failure BEFORE UPDATE ON app_state
                BEGIN SELECT RAISE(ABORT,'synthetic post-copy failure'); END;").unwrap();
            validate_database(&selected_db).unwrap();
        }
        let active=crate::update_v2_snapshot(&mut conn,7,false,|state|{
            let mut next=state.clone();
            next["products"][0]["variants"][0]["retail"]=json!(18000);
            next["settings"]["operatorName"]=json!("복원 직전 담당자");
            Ok(next)
        }).unwrap();
        conn.execute("UPDATE reception_working_orders SET payload=?1 WHERE id='draft'",
            [json!({"id":"draft","raw":"복원 직전 작업본"}).to_string()]).unwrap();
        let before_aux=auxiliary(&conn);
        let error=restore_backup(&mut conn,&temp.0,&selected).unwrap_err();
        assert!(error.contains("복원을 취소하고 직전 상태로 되돌렸습니다"),"{error}");
        assert!(error.contains("synthetic post-copy failure"),"{error}");
        assert_eq!(get_snapshot(&conn).unwrap(),active);
        assert_eq!(auxiliary(&conn),before_aux);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='synthetic_restore_failure'",
            [],|r|r.get::<_,i64>(0)).unwrap(),0);
        let safety=list_backups(&temp.0).unwrap().into_iter().find(|p|
            Path::new(p).file_name().unwrap().to_string_lossy().starts_with("pre-restore-")).unwrap();
        assert_eq!(get_snapshot(&read_backup(Path::new(&safety)).unwrap()).unwrap(),active);
        drop(conn);
        let reopened=Connection::open(temp.0.join("synthetic.sqlite")).unwrap();
        validate_database(&reopened).unwrap();
        assert_eq!(get_snapshot(&reopened).unwrap(),active);
        assert_eq!(auxiliary(&reopened),before_aux);
    }

    #[test]
    fn client_workbook_commit_preserves_unrelated_state_and_backup(){
        let temp=Temp::new();
        let mut conn=fixture(&temp.0);
        let before=get_snapshot(&conn).unwrap();
        let mut row=vec!["";17];row[0]="c";row[2]="변경된 합성 주소";
        let source=json!({"sourceRevision":7,"input":[{"row":2,"cells":row}],"newIds":["unused"]});
        let preview=crate::preview_client_workbook(&before,&source).unwrap();
        assert_eq!(preview["rows"][0]["status"],"UPDATE");
        let mut tampered=preview.clone();tampered["rows"][0]["client"]["overrides"]=json!({});
        assert!(crate::commit_client_workbook_v2(&mut conn,&temp.0,&tampered).is_err());
        assert_eq!(get_snapshot(&conn).unwrap(),before);
        let after=crate::commit_client_workbook_v2(&mut conn,&temp.0,&preview).unwrap();
        assert_eq!(after["revision"],8);
        assert_eq!(after["clients"][0]["address"],"변경된 합성 주소");
        assert_eq!(after["clients"][0]["overrides"],before["clients"][0]["overrides"]);
        for k in ["orders","products","workflow","settings"]{assert_eq!(after[k],before[k]);}
        let backups=list_backups(&temp.0).unwrap();
        assert_eq!(backups.len(),1);
        assert_eq!(get_snapshot(&read_backup(std::path::Path::new(&backups[0])).unwrap()).unwrap(),before);
        assert!(crate::commit_client_workbook_v2(&mut conn,&temp.0,&preview).is_err());
        assert_eq!(list_backups(&temp.0).unwrap().len(),1);
        assert_eq!(get_snapshot(&conn).unwrap(),after);
    }
}

#[cfg(test)]
mod backup_path_security_tests {
    use super::*;
    #[test]
    fn rejects_redirected_or_invalid_backup_entries_without_touching_target(){
        let base=std::env::temp_dir().join(format!("bando-backup-path-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&base).unwrap();
        let dir=backup_dir(&base);
        fs::write(&dir,b"unchanged").unwrap();
        assert!(list_backups(&base).is_err());
        assert_eq!(fs::read(&dir).unwrap(),b"unchanged");
        fs::remove_file(&dir).unwrap();
        #[cfg(unix)]{
            let other=base.join("other");fs::create_dir(&other).unwrap();
            std::os::unix::fs::symlink(&other,&dir).unwrap();
            assert!(list_backups(&base).is_err());
            assert!(prune_automatic(&dir,Local::now().date_naive()).is_err());
            fs::remove_file(&dir).unwrap();
        }
        fs::remove_dir_all(base).unwrap();
    }
}
