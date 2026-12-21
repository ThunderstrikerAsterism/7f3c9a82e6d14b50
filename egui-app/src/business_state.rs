//! Consistent read-only reconstruction of the Tauri v2 business snapshot.
//! This adapter is not an order writer. It cannot change app_state, relational
//! rows, receipts or the revision. On Windows, the existing Tauri app-data
//! path is discovered without creating any operational file. Release uses
//! the existing operating DB; debug builds never auto-discover it. Explicit
//! isolated unit/integration fixtures remain available to the test harness.

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::path::PathBuf;

#[path="test_workspace_init.rs"]
mod test_workspace_init;
#[cfg(windows)]
#[path="first_install.rs"]
mod first_install;
#[cfg(windows)]
pub(crate) use first_install::initialize_bando_first_install;

/// The setup namespace is separate from migrated identities. It may
/// prefill an unconfigured draft, never overwrite an operator's policy.
pub(crate) const BANDO_FIRST_INSTALL_ROUTE_PREFIX:&str="bando-first-install:";
pub(crate) fn bando_first_install_template(row:&Value)->Option<&'static str>{
    if row["active"]!=false || row.get("policy").is_some(){return None;}
    let key=row["id"].as_str()?.strip_prefix(BANDO_FIRST_INSTALL_ROUTE_PREFIX)?;
    bando_data_access::native_rules::sales_channel_policy::LEGACY_TEMPLATES.iter()
        .find_map(|&(allowed,_)|(key==allowed).then_some(allowed))
}
#[path="developer_ui_samples.rs"]
mod developer_ui_samples;

/// The Tauri app-data path is RoamingAppData/{identifier}. Read the identifier
/// from the exact bundled Tauri configuration rather than making up a second
/// egui directory. This function is pure, so path precedence can be tested
/// without touching the actual employee files.
fn tauri_database_path(roaming:&std::path::Path)->Result<PathBuf,String>{
    if !roaming.is_absolute(){return Err("APPDATA 저장 경로가 절대 경로가 아닙니다.".into());}
    let config:Value=serde_json::from_str(include_str!("../../src-tauri/tauri.conf.json"))
        .map_err(|_|"Tauri 프로그램 식별자 설정을 읽지 못했습니다.".to_owned())?;
    if config.pointer("/app/appDirectoriesOverride").is_some_and(|v|!v.is_null()){
        return Err("Tauri 데이터 폴더가 별도로 지정돼 있어 자동 연결을 중단했습니다.".into());
    }
    let identifier=config.get("identifier").and_then(Value::as_str)
        .filter(|id|!id.is_empty() && !id.contains('/') && !id.contains('\\'))
        .ok_or("Tauri 프로그램 식별자가 올바르지 않습니다.")?;
    Ok(roaming.join(identifier).join("bando-hub-v001.sqlite"))
}

// Compatibility entry for existing business callers; the launch profile
// is shared with native window persistence, not owned by the database.
pub use crate::launch_profile::test_launch;
fn test_database_path(roaming:&std::path::Path)->Result<PathBuf,String>{
    let production=tauri_database_path(roaming)?;
    Ok(production.parent().ok_or("업무 DB 폴더 오류")?
        .join("developer-test").join("bando-hub-test.sqlite"))
}
fn prepare_test_workspace_root(roaming:&std::path::Path)->Result<PathBuf,String>{
    let operating=tauri_database_path(roaming)?;
    let base=operating.parent().ok_or("업무 DB 폴더 오류")?;
    std::fs::create_dir_all(base).map_err(|e|e.to_string())?;
    let canonical_base=base.canonicalize().map_err(|e|e.to_string())?;
    let dir=canonical_base.join("developer-test");
    std::fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
    if dir.canonicalize().map_err(|e|e.to_string())?!=dir || !dir.is_dir(){
        return Err("테스트 폴더가 격리 경로와 일치하지 않습니다.".into());
    }
    Ok(dir)
}

// Admission precedes DB binding. Resolve only the isolated TEST workspace;
// do not open/create the business DB or trust inherited DB/index variables.
#[cfg(windows)]
pub(crate) fn test_preview_admission_directory()->Result<PathBuf,String>{
    if !test_launch(){return Err("테스트 실행이 아닙니다.".into());}
    let roaming=std::env::var_os("APPDATA").ok_or("APPDATA 누락")?;
    Ok(prepare_test_workspace_root(std::path::Path::new(&roaming))?.join("preview"))
}

fn checked_test_database(roaming:&std::path::Path)->Result<PathBuf,String>{
    let production=tauri_database_path(roaming)?;
    let root=production.parent().ok_or("업무 DB 폴더 오류")?
        .canonicalize().map_err(|_|"업무 DB 폴더 확인 실패")?;
    let expected=root.join("developer-test").join("bando-hub-test.sqlite");
    let db=test_database_path(roaming)?;
    let actual=db.canonicalize().map_err(|_|"기존 테스트 DB가 없습니다. 운영 DB를 사용하지 않습니다.")?;
    if actual!=expected || !actual.is_file() ||
        production.canonicalize().ok().as_ref()==Some(&actual){
        return Err("테스트 DB 경로가 격리된 위치와 일치하지 않습니다.".into());
    }
    Ok(actual)
}
fn test_path()->Result<PathBuf,String>{
    let roaming=std::env::var_os("APPDATA").ok_or("APPDATA 누락")?;
    checked_test_database(std::path::Path::new(&roaming))
}
pub fn test_directory(name:&str)->Result<PathBuf,String>{
    if !matches!(name,"Excel"|"factory-inbox"|"order-image-inbox"|"preview"){
        return Err("허용되지 않은 테스트 폴더".into());
    }
    let db=authorized_business_write_path()?;
    let root=db.parent().ok_or("테스트 DB 폴더 오류")?;
    let folder=root.join(name);
    std::fs::create_dir_all(&folder).map_err(|e|e.to_string())?;
    let actual=folder.canonicalize().map_err(|e|e.to_string())?;
    if actual!=folder || !actual.is_dir(){return Err("테스트 폴더 격리 위반".into());}
    Ok(actual)
}
fn prepare_test_directories(db:&PathBuf)->Result<(),String>{
    let mut conn=Connection::open_with_flags(db,OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e|e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e|e.to_string())?;
    conn.execute_batch("PRAGMA foreign_keys=ON").map_err(|e|e.to_string())?;
    let state=bando_data_access::read_v2_settings_snapshot(&conn)?;
    let mut changes=serde_json::Map::new();
    let mut expected=serde_json::Map::new();
    for (key,name) in [("excelDirectory","Excel"),("factoryReplyDirectory","factory-inbox"),
        ("orderImageInboxDirectory","order-image-inbox")]{
        let dir=test_directory(name)?;
        let value=Value::String(dir.to_string_lossy().into_owned());
        let old=state["settings"].get(key).unwrap_or(&Value::Null);
        if old!=&value{
            changes.insert(key.into(),value);
            expected.insert(key.into(),old.clone());
        }
    }
    if !changes.is_empty(){
        // Only the already-validated isolated DB is touched, before workers.
        bando_data_access::patch_settings_v2(&mut conn,false,&Value::Object(changes),&Value::Object(expected))?;
    }
    Ok(())
}

/// A developer test workspace is not a valid operating database.
/// Check both lexical and canonical paths (including aliases/junctions).
fn retired_workspace_path(path:&std::path::Path)->bool{
    path.components().any(|part|{
        let name=part.as_os_str().to_string_lossy();
        name.eq_ignore_ascii_case("developer-test") ||
        name.eq_ignore_ascii_case("bando-hub-test.sqlite")
    })
}
fn reject_retired_workspace(path:&std::path::Path)->Result<(),String>{
    if retired_workspace_path(path) ||
        path.canonicalize().ok().is_some_and(|p|retired_workspace_path(&p)){
        return Err("폐기된 개발자 DB는 운영 DB로 사용할 수 없습니다.".into());
    }
    Ok(())
}

fn plain_entry(path:&std::path::Path,directory:bool)->Result<(),String>{
    let meta=std::fs::symlink_metadata(path)
        .map_err(|_|"업무 DB 또는 보관 경로를 확인할 수 없습니다.")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0{
            return Err("업무 DB 경로에 연결 또는 재분석 지점을 사용할 수 없습니다.".into());
        }
    }
    if meta.file_type().is_symlink() ||
        (directory && !meta.is_dir()) || (!directory && !meta.is_file()){
        return Err("업무 DB 경로의 파일 형식이 올바르지 않습니다.".into());
    }
    Ok(())
}
// Preserve explicitly selected external databases as well as the standard
// operating DB. Validate the actual file and SQLite sidecars before opening.
// This is a path check, not a guarantee against concurrent external changes.
fn checked_existing_db_path(path:&std::path::Path)->Result<PathBuf,String>{
    let parent=path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or_else(||std::path::Path::new("."));
    plain_entry(parent,true)?;
    plain_entry(path,false)?;
    let canonical=path.canonicalize().map_err(|_|"업무 DB 경로 확인 실패")?;
    let expected=parent.canonicalize().map_err(|_|"업무 DB 폴더 확인 실패")?
        .join(path.file_name().ok_or("업무 DB 이름 오류")?);
    if canonical!=expected{return Err("업무 DB 경로가 변경되었습니다.".into())}
    plain_entry(&canonical,false)?;
    for suffix in ["-wal","-shm","-journal"]{
        let mut name=canonical.as_os_str().to_os_string();name.push(suffix);
        let side=PathBuf::from(name);
        match std::fs::symlink_metadata(&side){
            Ok(_)=>plain_entry(&side,false)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(_)=>return Err("운영 DB 보조 파일 경로 확인 실패".into()),
        }
    }
    Ok(canonical)
}

fn configured_business_path()->Result<PathBuf,String>{
    if !std::env::var("BANDO_HUB_GATEWAY").unwrap_or_else(|_|"local".into()).trim().eq_ignore_ascii_case("local"){
        return Err("로컬 업무 DB 조회는 로컬 연결에서만 허용됩니다.".into());
    }
    if std::env::var_os("BANDO_EGUI_CLIENT_INDEX").is_some_and(|v|!v.is_empty()){
        return Err("거래처 JSON 인덱스와 업무 DB를 함께 연결할 수 없습니다.".into());
    }
    std::env::var_os("BANDO_EGUI_BUSINESS_DB").filter(|v|!v.is_empty()).map(PathBuf::from)
        .ok_or("운영 DB가 연결되지 않았습니다.".into())
}
pub(crate) fn authorized_business_read_path()->Result<PathBuf,String>{
    let path=configured_business_path()?;
    let actual=checked_existing_db_path(&path)?;
    if test_launch(){
        if actual!=test_path()?{return Err("테스트 실행은 격리 테스트 DB만 조회할 수 있습니다.".into())}
    }else if retired_workspace_path(&path)||retired_workspace_path(&actual){
        return Err("폐기된 개발자 DB는 운영 DB로 사용할 수 없습니다.".into());
    }
    Ok(actual)
}

fn validate_business_schema(conn:&Connection)->Result<(),String>{
    let version:i64=conn.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",[],|r|r.get(0)
    ).map_err(|_|"운영 DB 스키마 버전을 확인하지 못했습니다.")?;
    if version!=2{return Err("지원되지 않는 운영 DB 스키마입니다. 자동 변경하지 않았습니다.".into())}
    Ok(())
}
// Every native egui business connection retains a shared admission token
// until its SQLite handle closes. Only an explicit restore needs exclusive
// admission. Ordinary readers/writers remain concurrent; SQLite still owns
// their transaction ordering. Try rather than block the UI or nested callers.
static BUSINESS_ACCESS:std::sync::RwLock<()>=std::sync::RwLock::new(());
pub(crate) const RESTORE_IN_PROGRESS:&str="업무 DB 복원 중입니다. 복원이 끝난 후 다시 시도하세요.";
struct BusinessAccess<'a>{
    _shared:Option<std::sync::RwLockReadGuard<'a,()>>,
    _restore:Option<std::sync::RwLockWriteGuard<'a,()>>,
}
fn acquire_business_access(gate:&std::sync::RwLock<()>,restore:bool)->Result<BusinessAccess<'_>,String>{
    if restore{
        let guard=gate.try_write().map_err(|_|"다른 업무 작업이 진행 중입니다. 작업이 끝난 후 복원을 다시 시도하세요.")?;
        Ok(BusinessAccess{_shared:None,_restore:Some(guard)})
    }else{
        let guard=gate.try_read().map_err(|error|match error{
            std::sync::TryLockError::WouldBlock=>RESTORE_IN_PROGRESS,
            std::sync::TryLockError::Poisoned(_)=>"업무 DB 접근 상태를 확인하지 못했습니다.",
        })?;
        Ok(BusinessAccess{_shared:Some(guard),_restore:None})
    }
}
pub(crate) struct BusinessConnection{
    // Field drop order closes SQLite before releasing the admission token.
    connection:Connection,
    _access:BusinessAccess<'static>,
    bound_path:PathBuf,
}
impl BusinessConnection{
    /// Resolve only this connection's approved DB backup workspace. Callers
    /// cannot supply a second database path to the backup policy.
    pub(crate) fn backup_base(&self,create:bool)->Result<Option<PathBuf>,String>{
        business_backup_base(&self.bound_path,create)
    }
}
impl std::ops::Deref for BusinessConnection{
    type Target=Connection;
    fn deref(&self)->&Connection{&self.connection}
}
impl std::ops::DerefMut for BusinessConnection{
    fn deref_mut(&mut self)->&mut Connection{&mut self.connection}
}

/// Open an already authorized business DB without CREATE, then validate the
/// schema on that same handle before any business mutation or query.
pub(crate) fn open_business_connection(path:impl AsRef<std::path::Path>,flags:OpenFlags)->Result<BusinessConnection,String>{
    open_business_connection_with_access(Some(path.as_ref()),flags,false,false,None)
}
/// Open the configured DB directly when the caller does not need a prior
/// path for filesystem work. Authorization is checked once, at open time.
pub(crate) fn open_bound_business_connection(flags:OpenFlags)->Result<BusinessConnection,String>{
    open_business_connection_with_access(None,flags,false,false,None)
}
pub(crate) fn open_restore_connection(path:impl AsRef<std::path::Path>)->Result<BusinessConnection,String>{
    open_business_connection_with_access(Some(path.as_ref()),OpenFlags::SQLITE_OPEN_READ_WRITE,true,false,None)
}
/// Return the guarded connection and its canonical authorized parent path.
pub(crate) fn open_bound_business_write_connection(denied:&str)->Result<(BusinessConnection,PathBuf),String>{
    let conn=open_business_connection_with_access(None,OpenFlags::SQLITE_OPEN_READ_WRITE,false,false,Some(denied))?;
    let path=conn.bound_path.clone();
    Ok((conn,path))
}
fn open_business_connection_with_access(supplied:Option<&std::path::Path>,flags:OpenFlags,restore:bool,
    read_snapshot:bool,denied:Option<&str>)->Result<BusinessConnection,String>{
    if flags!=OpenFlags::SQLITE_OPEN_READ_ONLY&&flags!=OpenFlags::SQLITE_OPEN_READ_WRITE{
        return Err("업무 DB 연결 모드가 올바르지 않습니다.".into())
    }
    let access=acquire_business_access(&BUSINESS_ACCESS,restore)?;
    let allowed=if flags==OpenFlags::SQLITE_OPEN_READ_WRITE{
        authorized_business_write_path()
    }else{authorized_business_read_path()}
        .map_err(|error|denied.map(str::to_owned).unwrap_or(error))?;
    if supplied.is_some_and(|path|path!=allowed){return Err("업무 DB 연결 경로가 변경되었습니다.".into())}
    let conn=Connection::open_with_flags(&allowed,flags)
        .map_err(|_|"기존 업무 DB를 열지 못했습니다.")?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e|e.to_string())?;
    if flags==OpenFlags::SQLITE_OPEN_READ_ONLY{
        conn.execute_batch("PRAGMA query_only=ON;").map_err(|e|e.to_string())?;
    }
    if read_snapshot{
        // Validate inside the same consistent read snapshot.
        conn.execute_batch("PRAGMA busy_timeout=2000; BEGIN DEFERRED TRANSACTION;")
            .map_err(|_|"운영 DB 읽기 전용 트랜잭션을 열지 못했습니다.".to_owned())?;
    }
    validate_business_schema(&conn)?;
    Ok(BusinessConnection{connection:conn,_access:access,bound_path:allowed})
}

/// Existing DB read-only auto-binding happens once at the app entrypoint,
/// before any workers start. Explicit configured DB/index or HTTP gateway wins.
/// Debug builds cannot silently bind the production database.
/// No schema creation, copies, migrations or edits are performed here.
pub fn bind_existing_tauri_database() -> Result<Option<PathBuf>,String>{
    if std::env::var("BANDO_EGUI_DEVELOPER_TEST").ok().as_deref()==Some("1"){
        if !test_launch(){return Err("테스트 실행은 Windows 디버그 빌드에서만 허용됩니다.".into());}
        let roaming=std::env::var_os("APPDATA").ok_or("APPDATA 누락")?;
        let candidate=test_database_path(std::path::Path::new(&roaming))?;
        if !candidate.exists(){
            // Never clone the operating DB. Only a new dedicated test file
            // from the bundled seed may be created, under a verified root.
            let dir=prepare_test_workspace_root(std::path::Path::new(&roaming))?;
            test_workspace_init::initialize_new(&dir.join("bando-hub-test.sqlite"))?;
        }
        let db=test_path()?;
        // Ignore inherited operational paths, indexes and remote gateways.
        std::env::set_var("BANDO_HUB_GATEWAY","local");
        std::env::remove_var("BANDO_EGUI_CLIENT_INDEX");
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        prepare_test_directories(&db)?;
        developer_ui_samples::seed_if_requested()?;
        return Ok(Some(db));
    }
    let mode=std::env::var("BANDO_HUB_GATEWAY").unwrap_or_else(|_|"local".into());
    if mode.trim().eq_ignore_ascii_case("http"){
        // Remote mode is selected explicitly. Do not allow inherited local
        // paths or local-only worker flags to mix data sources.
        clear_local_binding(|name|std::env::remove_var(name));
        return Ok(None);
    }
    if !cfg!(windows){return Ok(None);}
    if !mode.trim().eq_ignore_ascii_case("local"){
        return Err("BANDO_HUB_GATEWAY는 local 또는 http여야 합니다.".into());
    }
    let explicit=std::env::var_os("BANDO_EGUI_BUSINESS_DB")
        .filter(|v|!v.is_empty()).map(PathBuf::from);
    if let Some(path)=explicit.as_ref(){reject_retired_workspace(path)?;}
    let indexed=std::env::var_os("BANDO_EGUI_CLIENT_INDEX").is_some_and(|v|!v.is_empty());
    if indexed{
        if explicit.is_some(){
            return Err("거래처 JSON 인덱스와 업무 DB를 함께 연결할 수 없습니다.".into());
        }
        return Ok(None);
    }
    if cfg!(debug_assertions){return Ok(explicit);}
    // An explicit existing DB remains readable even if APPDATA is invalid.
    let path=match explicit{
        Some(path)=>path,
        None=>std::env::var_os("APPDATA").filter(|v|!v.is_empty())
            .ok_or_else(||"운영 데이터 폴더를 확인할 수 없습니다. 기존 업무 데이터를 확인해 주세요.".to_owned())
            .and_then(|root|tauri_database_path(std::path::Path::new(&root)))?,
    };
    let path=checked_existing_db_path(&path)?;
    validate_existing_operating_db(&path)?;
    std::env::set_var("BANDO_EGUI_BUSINESS_DB",&path);
    Ok(Some(path))
}

fn same_existing_path(a:&std::path::Path,b:&std::path::Path)->bool{
    match (a.canonicalize(),b.canonicalize()){
        (Ok(a),Ok(b))=>a==b,
        _=>false,
    }
}

fn validate_existing_operating_db(path:&std::path::Path)->Result<(),String>{
    reject_retired_workspace(path)?;
    if !path.is_file(){
        return Err("기존 운영 DB가 없습니다. 백업 및 기존 데이터 위치를 확인해 주세요. 새 업무 DB를 생성하지 않았습니다.".into());
    }
    let path=checked_existing_db_path(path)?;
    // A malformed existing file is NOT a reason to silently load a preview
    // seed. Fail here without touching it; Tauri owns all migrations.
    let connection=Connection::open_with_flags(
        path,OpenFlags::SQLITE_OPEN_READ_ONLY
    ).map_err(|_|"기존 Tauri 업무 DB를 읽기 전용으로 열지 못했습니다.".to_owned())?;
    connection.execute_batch("PRAGMA query_only=ON; PRAGMA busy_timeout=2000;")
        .map_err(|_|"기존 업무 DB를 읽기 전용으로 검증하지 못했습니다.".to_owned())?;
    let version:i64=connection.query_row(
        "SELECT version FROM core_schema WHERE key='business-core'",[],|r|r.get(0)
    ).map_err(|_|"기존 Tauri DB의 업무 스키마를 확인하지 못했습니다.".to_owned())?;
    if version!=2{
        return Err("기존 Tauri DB의 업무 스키마 버전이 지원되지 않습니다. 자동 변경하지 않았습니다.".into());
    }
    Ok(())
}

fn clear_local_binding(mut remove:impl FnMut(&str)){
    remove("BANDO_EGUI_BUSINESS_DB");
    remove("BANDO_EGUI_CLIENT_INDEX");
}

/// Session-only explanation, not a persisted factory reply or a write grant.
pub(crate) fn production_write_warning()->Option<String>{
    if !cfg!(windows)||cfg!(debug_assertions)||
        std::env::var("BANDO_HUB_GATEWAY").ok().is_some_and(|mode|mode.trim().eq_ignore_ascii_case("http")){
        return None;
    }
    authorized_business_write_path().err().map(|reason|format!("업무 기능 수정 제한: {reason}"))
}

#[cfg(test)]
mod production_launch_defaults_tests{
    use super::{clear_local_binding,same_existing_path,validate_existing_operating_db,require_standard_write_target};
    use rusqlite::{Connection,ErrorCode};
    // The exact non-test EXE is shared setup only. Each acceptance test
    // runs in its own process and has an independent, unconditional contract.
    #[cfg(all(windows,not(debug_assertions)))]
    struct ReleaseCleanup(std::path::PathBuf);
    #[cfg(all(windows,not(debug_assertions)))]
    impl Drop for ReleaseCleanup{
        fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}
    }
    #[cfg(all(windows,not(debug_assertions)))]
    struct ReleaseApp(std::process::Child);
    #[cfg(all(windows,not(debug_assertions)))]
    impl Drop for ReleaseApp{
        fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}
    }
    #[cfg(all(windows,not(debug_assertions)))]
    struct ReleaseFixture{
        root:std::path::PathBuf,
        roaming:std::path::PathBuf,
        local:std::path::PathBuf,
        work:std::path::PathBuf,
        db:std::path::PathBuf,
        packaged:std::path::PathBuf,
        _cleanup:ReleaseCleanup,
    }
    #[cfg(all(windows,not(debug_assertions)))]
    impl ReleaseFixture{
        fn new()->Self{
            use std::path::PathBuf;
            let exe=std::path::PathBuf::from(std::env::var_os("BANDO_ENV14_RELEASE_EXE")
                .expect("CI must provide the exact built Release executable"));
            assert!(exe.is_absolute()&&exe.is_file());
            let root=std::env::temp_dir().join(format!("bando-env14-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let cleanup=ReleaseCleanup(root.clone());
            let roaming=root.join("Roaming");
            let local=root.join("Local");
            let work=root.join("working");
            std::fs::create_dir_all(&local).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            let db=super::tauri_database_path(&roaming).unwrap();
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            super::test_workspace_init::initialize_new(&db).unwrap();
            let packaged=root.join("Asterism.exe");
            std::fs::copy(&exe,&packaged).unwrap();
            // Hosted Windows runners lack a suitable OpenGL ICD. The CI-only
            // software driver is staged beside this disposable EXE, never installed
            // into Windows or included in the distributed application.
            if let Some(value)=std::env::var_os("BANDO_ENV14_MESA_DIR"){
                let driver=PathBuf::from(value);
                assert!(driver.is_absolute()&&driver.join("opengl32.dll").is_file());
                for entry in std::fs::read_dir(&driver).unwrap(){
                    let entry=entry.unwrap();
                    let source=entry.path();
                    if entry.file_type().unwrap().is_file()&&source.extension().is_some_and(|ext|ext.eq_ignore_ascii_case("dll")){
                        std::fs::copy(&source,root.join(entry.file_name())).unwrap();
                    }
                }
            }
            // Never inherit an employee DB, developer profile or forced write flag.
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_")||key.starts_with("BANDO_OCR_"){
                    std::env::remove_var(name);
                }
            }
            std::env::set_var("APPDATA",&roaming);
            std::env::set_var("LOCALAPPDATA",&local);
            Self{root,roaming,local,work,db,packaged,_cleanup:cleanup}
        }
        fn launch(&self)->ReleaseApp{
            use std::process::Command;
            // The exact non-test EXE must start without the DEV launcher
            // and with a different current working directory.
            let mut app=ReleaseApp(Command::new(&self.packaged).current_dir(&self.work).spawn().unwrap());
            let script=format!(r#"$deadline=(Get-Date).AddSeconds(45); do {{ $p=Get-Process -Id {} -ErrorAction Stop; if ($p.MainWindowHandle -ne 0 -and $p.MainWindowTitle -eq $env:BANDO_CI_FIXTURE_WINDOW_TITLE -and $p.Responding) {{ Start-Sleep -Seconds 2; $p.Refresh(); if (!$p.HasExited -and $p.Responding) {{ exit 0 }} }}; Start-Sleep -Milliseconds 250 }} while ((Get-Date) -lt $deadline); exit 1"#,app.0.id());
            let status=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",&script])
                .env("BANDO_CI_FIXTURE_WINDOW_TITLE", crate::APP_DISPLAY_NAME).status().unwrap();
            assert!(status.success(),"Actual Release window did not become responsive");
            assert!(app.0.try_wait().unwrap().is_none(),"Release EXE exited unexpectedly");
            assert!(self.local.join("BANDO-HUB-egui-preview").join("egui-preview.sqlite3").is_file());
            app
        }
    }

    #[cfg(all(windows,not(debug_assertions)))]
    #[test]
    #[ignore = "requires exact Windows Release EXE and interactive desktop; run in a separate process"]
    fn isolated_release_actual_ui_capture(){
        use std::{path::PathBuf,process::Command};
        let output=PathBuf::from(std::env::var_os("BANDO_ENV14_UI_EVIDENCE_DIR")
            .expect("CI must provide actual UI evidence output directory"));
        assert!(output.is_absolute(),"capture output must be absolute");
        let fixture=ReleaseFixture::new();
        let product_name=format!("ENV14UI{}",uuid::Uuid::new_v4().simple());
        let group_name=format!("ENV14GR{}",uuid::Uuid::new_v4().simple());
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(fixture.db.canonicalize().unwrap()));
        let before=super::load_catalog().unwrap();
        let before_state=super::load().unwrap();
        let before_groups=before_state["shipping"]["groups"].as_array().unwrap();
        assert!(!before_groups.iter().any(|g|g["name"].as_str()==Some(group_name.as_str())));
        assert!(!before["products"].as_array().unwrap().iter().any(|p|p["name"].as_str()==Some(product_name.as_str())));
        let app=fixture.launch();
        let script=PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../scripts/env14-capture-real-window.ps1");
        assert!(script.is_file());
        let status=Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-ExecutionPolicy","Bypass","-File"])
            .arg(&script).arg("-AppProcessId").arg(app.0.id().to_string())
            .arg("-AppTitle").arg(crate::APP_DISPLAY_NAME)
            .arg("-OutputDirectory").arg(&output)
            .arg("-ProductName").arg(&product_name)
            .arg("-GroupName").arg(&group_name).status().unwrap();
        assert!(status.success(),"actual EXE capture blocked; inspect evidence manifest");
        assert!(output.join("manifest.json").is_file());
        for name in ["default-1920x1080.png","small-1440x900.png"]{
            assert!(output.join(name).is_file());
        }
        // The app is the sole writer. Close it, then open the exact isolated
        // business DB again and independently verify the native form result.
        drop(app);
        let after=super::load_catalog().unwrap();
        let rows=after["products"].as_array().unwrap().iter()
            .filter(|p|p["name"].as_str()==Some(product_name.as_str())).collect::<Vec<_>>();
        assert_eq!(rows.len(),1,"native registration must persist exactly one unique product");
        let product=rows[0];
        assert!(product["id"].as_str().is_some_and(|id|!id.is_empty()));
        let variants=product["variants"].as_array().unwrap();
        assert_eq!(variants.len(),1);
        assert_eq!(variants[0]["wholesale"],1000);
        assert_eq!(variants[0]["semi"],1500);
        assert_eq!(variants[0]["retail"],2000);
        assert!(after["revision"].as_u64().unwrap()>before["revision"].as_u64().unwrap());
        println!("ENV14-UI: native product registration persisted exactly once; all three prices verified after EXE close");
        let after_state=super::load().unwrap();
        let after_groups=after_state["shipping"]["groups"].as_array().unwrap();
        let matches=after_groups.iter().filter(|g|g["name"].as_str()==Some(group_name.as_str())).collect::<Vec<_>>();
        assert_eq!(matches.len(),1,"native freight registration must persist exactly one unique group");
        assert_eq!(after_groups.len(),before_groups.len()+1,"only the new group should be added");
        assert!(before_groups.iter().all(|g|after_groups.contains(g)),"existing freight groups must remain unchanged");
        let group=matches[0];
        assert!(group["id"].as_str().is_some_and(|id|!id.is_empty()));
        assert!(group["current"]["version"].as_str().is_some_and(|id|!id.is_empty()));
        assert_eq!(group["current"]["maxConfirmed"],false);
        assert!(group["current"]["maxBundle"].is_null());
        assert!(group["history"].as_array().is_some_and(|v|v.is_empty()));
        println!("ENV14-UI: native freight registration persisted exactly once; existing groups and unconfirmed tariff state verified after EXE close");
        let first_manifest:serde_json::Value=serde_json::from_str(
            std::fs::read_to_string(output.join("manifest.json")).unwrap().trim_start_matches('\u{feff}')
        ).unwrap();
        let restarted=fixture.launch();
        assert_ne!(first_manifest["processId"].as_u64().unwrap(),u64::from(restarted.0.id()),
            "reopen must use a different EXE process");
        let reopen=output.join("reopen");
        let status=Command::new("powershell.exe")
            .args(["-NoProfile","-NonInteractive","-ExecutionPolicy","Bypass","-File"])
            .arg(&script).arg("-AppProcessId").arg(restarted.0.id().to_string())
            .arg("-OutputDirectory").arg(&reopen)
            .arg("-ProductName").arg(&product_name).arg("-GroupName").arg(&group_name)
            .arg("-Reopen").status().unwrap();
        assert!(status.success(),"actual EXE restart search capture blocked");
        drop(restarted);
        let reopened=super::load().unwrap();
        assert_eq!(reopened["products"],after_state["products"],"read-only UI reopen changed products");
        assert_eq!(reopened["shipping"],after_state["shipping"],"read-only UI reopen changed shipping");
        println!("ENV14-UI: restarted exact EXE; native negative and positive search rows captured; products and shipping unchanged");
        println!("ENV14-UI: actual EXE desktop captures saved; visual review pending");
    }

    #[cfg(all(windows,not(debug_assertions)))]
    #[test]
    #[ignore = "requires an actual packaged Windows CMD and Release EXE; isolated CI process only"]
    fn isolated_packaged_cmd_launch(){
        use std::{path::PathBuf,process::Command};
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
        assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(),Ok("github-hosted"));
        let cmd=PathBuf::from(std::env::var_os("BANDO_CI_PACKAGED_CMD").expect("CI must provide exact packaged CMD"));
        let exe=PathBuf::from(std::env::var_os("BANDO_ENV14_RELEASE_EXE").expect("CI must provide exact packaged EXE"));
        assert!(cmd.is_absolute()&&cmd.is_file()&&exe.is_absolute()&&exe.is_file());
        assert_eq!(cmd.parent(),exe.parent());
        let fixture=ReleaseFixture::new();
        let launcher=fixture.root.join("RUN_BANDO_HUB.cmd");
        std::fs::copy(&cmd,&launcher).unwrap();
        assert_eq!(std::fs::read(&launcher).unwrap(),std::fs::read(&cmd).unwrap());
        assert_eq!(std::fs::read(&fixture.packaged).unwrap(),std::fs::read(&exe).unwrap());
        // The launcher must inherit only the fixture's disposable APPDATA and
        // LOCALAPPDATA, not select a developer or alternative business path.
        let script=r#"
$ErrorActionPreference='Stop'
$exe=$env:BANDO_CI_FIXTURE_EXE
function MatchingApp { @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($exe)) -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $exe}) }
if (@(MatchingApp).Count -ne 0) { throw 'Unexpected prior fixture process' }
try {
    & $env:BANDO_CI_FIXTURE_CMD
    if ($LASTEXITCODE -ne 0) { throw 'Packaged CMD launch failed' }
    $deadline=(Get-Date).AddSeconds(45)
    do {
        $apps=@(MatchingApp)
        if ($apps.Count -eq 1 -and $apps[0].MainWindowHandle -ne 0 -and $apps[0].MainWindowTitle -eq $env:BANDO_CI_FIXTURE_WINDOW_TITLE -and $apps[0].Responding) {
            Start-Sleep -Seconds 2
            $apps[0].Refresh()
            if (!$apps[0].HasExited -and $apps[0].Responding) { exit 0 }
        }
        Start-Sleep -Milliseconds 250
    } while ((Get-Date) -lt $deadline)
    throw 'Packaged CMD did not open a responsive matching EXE'
} finally {
    MatchingApp | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction Stop; $_.WaitForExit() }
}
"#;
        let status=Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",script])
            .current_dir(&fixture.work).env("BANDO_CI_FIXTURE_CMD",&launcher)
            .env("BANDO_CI_FIXTURE_EXE",&fixture.packaged)
            .env("BANDO_CI_FIXTURE_WINDOW_TITLE", crate::APP_DISPLAY_NAME).status().unwrap();
        assert!(status.success(),"actual packaged CMD launch failed");
        assert!(fixture.local.join("BANDO-HUB-egui-preview").join("egui-preview.sqlite3").is_file());
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(fixture.db.canonicalize().unwrap()));
        let gateway=crate::gateway::from_environment().unwrap();
        assert!(gateway.product_write_enabled()&&gateway.shipping_write_enabled());
        println!("ENV14-PACKAGE: exact packaged CMD launched the matching EXE against isolated standard DB");
    }

    #[cfg(all(windows,not(debug_assertions)))]
    #[test]
    #[ignore = "requires exact Windows Release executable; run in a separate process"]
    fn isolated_release_first_reported_buttons(){
        use std::{sync::Arc,time::Duration};
        use eframe::egui;
        let fixture=ReleaseFixture::new();
        // Unconditional startup and management contract; no UI evidence switch.
        drop(fixture.launch());
        let root=&fixture.root;
        let db=&fixture.db;
        let roaming=&fixture.roaming;
        println!("ENV14: exact Release EXE booted against isolated standard DB");
        // Same Release configuration and native startup policy, not a fake gateway.
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(db.canonicalize().unwrap()));
        super::migrate_bound_product_colors().unwrap();
        let gateway=crate::gateway::from_environment().unwrap();
        assert!(gateway.product_write_enabled());
        assert!(gateway.shipping_write_enabled());
        assert!(gateway.excel_write_enabled());
        assert!(crate::client_master::editable());
        assert!(crate::settings_store::writable_business());
        // The retired feature toggles must not disable a valid standard DB.
        for name in ["CLIENT","PRODUCT","SHIPPING","SETTINGS","EXCEL"]{
            std::env::set_var(format!("BANDO_EGUI_ENABLE_{name}_WRITE"),"0");
        }
        assert!(gateway.product_write_enabled()&&gateway.shipping_write_enabled()
            &&gateway.excel_write_enabled()&&crate::client_master::editable()
            &&crate::settings_store::writable_business());
        // Reuse loaded management fixtures solely to isolate the button
        // admission path. The authorization gateway is the real local service.
        fn probe(
            ctx:&egui::Context,label:&str,modal:&str,mut draw:impl FnMut(&egui::Context)
        ){
            let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,900.0));
            let mut frame=|events:Vec<egui::Event>|{
                let time=ctx.input(|i|i.time)+1.0/60.0;
                ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,focused:true,..Default::default()},|ctx|draw(ctx))
            };
            let mut output=frame(vec![]);
            for _ in 0..6{output=frame(vec![]);}
            let rect=crate::ui_test_support::painted_text_rects(&output,label).into_iter()
                .find(|(text,clip)|clip.contains(text.center())).expect("actual action label must be visible").0;
            let pos=rect.center();
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                frame(vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
            for _ in 0..10{
                output=frame(vec![]);
                if !crate::ui_test_support::painted_text_rects(&output,modal).is_empty(){return;}
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("Release management action did not open its actual editor: {label}");
        }
        {
            let ctx=crate::ui_test_support::test_context();
            let mut page=crate::product_manager::ProductManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,true);
            probe(&ctx,"상품 추가","상품 등록",|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|page.show_page(ui));
                page.show_detail(ctx,egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,900.0)));
            });
        }
        {
            let ctx=crate::ui_test_support::test_context();
            let mut page=crate::freight_manager::FreightManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),1,true);
            probe(&ctx,"배송 그룹 추가","배송 그룹명",|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|page.show_page(ui));
            });
        }
        println!("ENV14: both originally reported actions opened real native editor paths");
        let state=super::load().unwrap();
        let revision=state["revision"].as_u64().unwrap();
        let name=format!("ENV14-{}",&uuid::Uuid::new_v4().simple().to_string()[..8]);
        let group_request=serde_json::json!({"name":name});
        gateway.mutate_shipping(revision,"create_group",group_request).unwrap();
        let saved=super::load().unwrap();
        assert!(saved["shipping"]["groups"].as_array().unwrap().iter().any(|g|g["name"].as_str()==Some(name.as_str())));
        println!("ENV14: actual SQLite group registration persisted");

        // Verify real persistence through the canonical gateway with all
        // retired flags set to zero; the DB identity is the write boundary.
        use serde_json::{json,Value};
        let before=super::load().unwrap();
        let revision=before["revision"].as_u64().unwrap();
        let product_name=format!("ENV14 상품 {}",uuid::Uuid::new_v4().simple());
        let at=chrono::Utc::now().to_rfc3339();
        let product=json!({"id":"","code":product_name,"name":product_name,
            "subtitle":"","category":"","categories":[],"catalog":"BANDOSTAND",
            "origin":"FACTORY","defaultColor":"","active":true,"saleStatus":"판매중",
            "saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
            "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,
                "retail":2000,"url":"","source":"MANUAL"}]});
        let request=json!({"product":product,"expectedEntity":null});
        gateway.mutate_product(revision,"upsert_product",request.clone()).unwrap();
        let after=super::load().unwrap();
        let registered=after["products"].as_array().unwrap().iter()
            .find(|p|p["name"].as_str()==Some(product_name.as_str())).expect("product must persist in SQLite");
        assert!(!registered["id"].as_str().unwrap().is_empty());
        assert_eq!(registered["variants"][0]["retail"],2000);
        assert!(after["revision"].as_u64().unwrap()>revision);
        println!("ENV14: actual SQLite product registration persisted");

        let client_id=uuid::Uuid::new_v4().to_string();
        // Match the actual new-client editor's complete registration fields.
        // The shared SQLite validator must keep enforcing the selected tier.
        let client=json!({"id":client_id,"name":"ENV14 테스트 거래처",
            "shortNames":"","identifiers":"","address":"테스트 주소",
            "phone":"02-0000-0000","mobile":"","tier":"wholesale","payment":"PREPAID",
            "preferredAccountId":null,"shippingFeeExcluded":false,
            "defaultApplyVat":false,"active":true,"contact":"","overrides":{}});
        let mut invalid_client=client.clone();
        invalid_client.as_object_mut().unwrap().remove("tier");
        let invalid=gateway.mutate_client_master(Value::Null,"upsert_client",invalid_client)
            .expect_err("new client without a tier must be rejected");
        assert!(invalid.contains("거래처 가격 등급"),"{invalid}");
        assert_eq!(super::load().unwrap(),after);
        gateway.mutate_client_master(Value::Null,"upsert_client",client.clone()).unwrap();
        let after_client=super::load().unwrap();
        assert!(after_client["clients"].as_array().unwrap().iter().any(|c|
            c["id"].as_str()==Some(client_id.as_str())&&c["name"]=="ENV14 테스트 거래처"
            &&c["tier"]=="wholesale"&&c["payment"]=="PREPAID"));
        println!("ENV14: actual SQLite client registration persisted");

        let old_operator=after_client["settings"]["operatorName"].clone();
        let expected=json!({"operatorName":old_operator});
        let changes=json!({"operatorName":"ENV14 테스트"});
        gateway.patch_settings(changes,expected).unwrap();
        let after_settings=super::load().unwrap();
        assert_eq!(after_settings["settings"]["operatorName"],"ENV14 테스트");
        assert!(gateway.excel_write_enabled());
        println!("ENV14: actual SQLite settings change persisted; retired flags ignored");
        // The alternate file is schema-valid and readable but cannot be
        // modified through any business writer. Release tests do not use
        // the Debug fixture-only authorization exception.
        let alternate=root.join("readonly-copy.sqlite");
        std::fs::copy(&db,&alternate).unwrap();
        let standard_snapshot=super::load().unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&alternate);
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(alternate.canonicalize().unwrap()));
        let readonly=super::load().unwrap();
        assert_eq!(readonly,standard_snapshot,"schema-valid copy must contain the same snapshot");
        let readonly_revision=readonly["revision"].as_u64().unwrap();
        assert!(!gateway.product_write_enabled()&&!gateway.shipping_write_enabled()
            &&!gateway.excel_write_enabled()&&!crate::client_master::editable()
            &&!crate::settings_store::writable_business());
        assert!(gateway.mutate_shipping(readonly_revision,"create_group",json!({"name":"denied"}))
            .unwrap_err().contains("표준 운영 DB 이외의 연결은 읽기 전용입니다"));
        assert!(gateway.mutate_product(readonly_revision,"upsert_product",request)
            .unwrap_err().contains("표준 운영 DB 이외의 연결은 읽기 전용입니다"));
        assert!(gateway.mutate_client_master(Value::Null,"upsert_client",client)
            .unwrap_err().contains("거래처 저장 권한이 없거나 운영 DB가 연결되지 않았습니다"));
        assert!(gateway.patch_settings(json!({"operatorName":"denied"}),
            json!({"operatorName":readonly["settings"]["operatorName"]}))
            .unwrap_err().contains("운영 설정은 읽기 전용입니다"));
        assert!(gateway.export_excel("FACTORY",&[])
            .unwrap_err().contains("Excel 출력 권한 또는 운영 DB 연결이 없습니다"));
        assert_eq!(super::load().unwrap(),readonly);
        // Invalid APPDATA cannot authorize a write or block an explicit
        // read-only connection. With no explicit DB, discovery must fail.
        std::env::set_var("APPDATA","relative-appdata");
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(alternate.canonicalize().unwrap()));
        assert!(super::authorized_business_write_path().is_err());
        assert_eq!(super::load().unwrap(),readonly);
        std::env::remove_var("BANDO_EGUI_BUSINESS_DB");
        assert!(super::bind_existing_tauri_database().is_err());
        std::env::set_var("APPDATA",&roaming);
        assert_eq!(super::bind_existing_tauri_database().unwrap(),Some(db.canonicalize().unwrap()));
        assert_eq!(super::load().unwrap(),standard_snapshot);
        println!("ENV14: nonstandard DB readable; all five write domains denied; both DBs unchanged");
    }
    #[test]
    fn remote_mode_detaches_only_local_paths(){
        let mut removed=Vec::new();
        clear_local_binding(|name|removed.push(name.to_owned()));
        assert_eq!(removed,["BANDO_EGUI_BUSINESS_DB","BANDO_EGUI_CLIENT_INDEX"]);
    }
    #[test]
    fn existing_standard_identity_and_read_validation_preserve_data(){
        let root=std::env::temp_dir().join(format!("bando-launch-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path=root.join("standard.sqlite");
        let other=root.join("other.sqlite");
        let missing=root.join("missing.sqlite");
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER); INSERT INTO core_schema VALUES('business-core',2); CREATE TABLE sample(value INTEGER); INSERT INTO sample VALUES(7);").unwrap();
        drop(conn);
        drop(Connection::open(&other).unwrap());
        assert!(same_existing_path(&path,&root.join(".").join("standard.sqlite")));
        assert!(!same_existing_path(&path,&other));
        assert!(!same_existing_path(&path,&missing));
        validate_existing_operating_db(&path).unwrap();
        assert!(validate_existing_operating_db(&other).is_err());
        assert!(validate_existing_operating_db(&missing).is_err());
        assert!(!missing.exists());
        // An existing writer owns a RESERVED lock in rollback-journal
        // mode. Startup's read-only validation must still succeed.
        let owner=Connection::open(&path).unwrap();
        owner.execute_batch("PRAGMA journal_mode=DELETE; BEGIN IMMEDIATE;").unwrap();
        validate_existing_operating_db(&path).unwrap();
        let contender=Connection::open(&path).unwrap();
        contender.busy_timeout(std::time::Duration::ZERO).unwrap();
        let blocked=contender.execute_batch("BEGIN IMMEDIATE;").unwrap_err();
        assert_eq!(blocked.sqlite_error_code(),Some(ErrorCode::DatabaseBusy));
        owner.execute_batch("ROLLBACK;").unwrap();
        contender.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
        assert_eq!(contender.query_row("SELECT value FROM sample",[],|row|row.get::<_,i64>(0)).unwrap(),7);
        drop(contender);
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn standard_operating_db_rejects_relative_appdata(){
        assert!(super::tauri_database_path(std::path::Path::new("relative-appdata")).is_err());
        let root=std::env::temp_dir();
        let path=super::tauri_database_path(&root).unwrap();
        assert!(path.is_absolute()&&path.starts_with(root));
    }
    #[test]
    fn existing_nonstandard_db_is_read_only_under_release_policy(){
        let root=std::env::temp_dir().join(format!("bando-write-policy-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let root=root.canonicalize().unwrap();
        let standard=root.join("standard.sqlite");
        let other=root.join("other.sqlite");
        let conn=Connection::open(&standard).unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER); INSERT INTO core_schema VALUES('business-core',2);").unwrap();
        drop(conn);
        std::fs::copy(&standard,&other).unwrap();
        validate_existing_operating_db(&other).unwrap();
        let before=std::fs::read(&other).unwrap();
        assert_eq!(require_standard_write_target(standard.clone(),&standard).unwrap(),standard);
        assert!(require_standard_write_target(other.clone(),&standard).is_err());
        assert_eq!(std::fs::read(&other).unwrap(),before);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// The only writable production target is the verified standard DB.
/// Explicit valid nonstandard DBs remain readable, never writable.
fn require_standard_write_target(path:PathBuf,standard:&std::path::Path)->Result<PathBuf,String>{
    // Only identical raw or freshly canonical spelling may reuse the checked
    // standard path. Other spellings still get independent validation.
    if retired_workspace_path(&path){return Err("폐기된 개발자 DB는 운영 DB로 사용할 수 없습니다.".into());}
    let expected=checked_existing_db_path(standard)?;
    let actual=if path==standard||path==expected{expected.clone()}else{checked_existing_db_path(&path)?};
    if retired_workspace_path(&actual){return Err("폐기된 개발자 DB는 운영 DB로 사용할 수 없습니다.".into());}
    if actual!=expected{return Err("표준 운영 DB 이외의 연결은 읽기 전용입니다.".into());}
    Ok(actual)
}
pub fn authorized_business_write_path()->Result<PathBuf,String>{
    if cfg!(debug_assertions)&&!test_launch()&&!cfg!(test){
        return Err("디버그 빌드에서는 운영 DB에 저장할 수 없습니다. Release 실행파일을 사용하세요.".into());
    }
    // Only debug unit tests may use explicit synthetic fixtures. Release
    // acceptance must exercise the same boundary as the ordinary executable.
    if test_launch()||cfg!(all(test,debug_assertions)){return authorized_business_read_path();}
    let path=configured_business_path()?;
    let roaming=std::env::var_os("APPDATA").filter(|v|!v.is_empty())
        .ok_or("표준 운영 데이터 폴더를 확인할 수 없습니다.")?;
    require_standard_write_target(path,&tauri_database_path(std::path::Path::new(&roaming))?)
}

// Display-only availability. Several controls ask this in a single egui
// frame. Reuse only the boolean probe briefly, never a path or write grant.
// Every actual business connection still runs the uncached authorization.
const UI_WRITE_PROBE_TTL:std::time::Duration=std::time::Duration::from_millis(250);
type UiWriteKey=[Option<std::ffi::OsString>;5];
struct UiWriteProbe{
    key:UiWriteKey,
    at:std::time::Instant,
    available:bool,
}
impl UiWriteProbe{
    fn cached(&self,key:&UiWriteKey,now:std::time::Instant)->Option<bool>{
        (self.key==*key&&now.saturating_duration_since(self.at)<UI_WRITE_PROBE_TTL)
            .then_some(self.available)
    }
}
thread_local!{
    static UI_WRITE_PROBE:std::cell::RefCell<Option<UiWriteProbe>>=const{std::cell::RefCell::new(None)};
}
pub(crate) fn ui_business_write_available()->bool{
    // Test fixtures and relative bindings retain immediate validation.
    // Relative paths could change meaning with the working directory.
    let key:UiWriteKey=["BANDO_EGUI_BUSINESS_DB","BANDO_HUB_GATEWAY",
        "BANDO_EGUI_CLIENT_INDEX","BANDO_EGUI_DEVELOPER_TEST","APPDATA"].map(std::env::var_os);
    if cfg!(test)||key[0].as_ref().is_some_and(|p|!std::path::Path::new(p).is_absolute()){
        return authorized_business_write_path().is_ok();
    }
    let now=std::time::Instant::now();
    UI_WRITE_PROBE.with(|slot|{
        let mut slot=slot.borrow_mut();
        if let Some(value)=slot.as_ref().and_then(|probe|probe.cached(&key,now)){return value}
        let available=authorized_business_write_path().is_ok();
        *slot=Some(UiWriteProbe{key,at:std::time::Instant::now(),available});
        available
    })
}

#[cfg(test)]
mod ui_write_probe_tests{
    use super::*;
    #[test]
    fn display_probe_expires_and_never_reuses_a_different_binding(){
        let now=std::time::Instant::now();
        let key:UiWriteKey=[Some("fixture-a".into()),None,None,None,None];
        let probe=UiWriteProbe{key:key.clone(),at:now,available:true};
        assert_eq!(probe.cached(&key,now),Some(true));
        assert_eq!(probe.cached(&key,now+UI_WRITE_PROBE_TTL),None);
        let mut changed=key.clone();changed[0]=Some("fixture-b".into());
        assert_eq!(probe.cached(&changed,now),None);
        let mut remote=key.clone();remote[1]=Some("http".into());
        assert_eq!(probe.cached(&remote,now),None);
    }
}

/// Explicit startup maintenance, separate from read-only DB binding.
/// Existing DB only, with verified backup and revision-CAS in the shared
/// data-access migration. Never run for an ordinary debug or HTTP session.
pub fn migrate_bound_product_colors() -> Result<usize,String> {
    let path=authorized_business_write_path()?;
    // Inspect a consistent catalog snapshot without a write connection.
    // The shared migration rechecks current data and keeps its backup/CAS
    // contract if normalization is required.
    let mut catalog=load_product_maintenance_snapshot()?;
    if bando_data_access::product_colors::normalize_catalog_attributes(&mut catalog)?==0{return Ok(0);}
    drop(catalog);
    let mut conn=open_business_connection(&path,OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON").map_err(|e|e.to_string())?;
    let base=conn.backup_base(true)?.ok_or("상품 색상 정리 백업 경로를 확인할 수 없습니다.")?;
    bando_data_access::product_colors::migrate_v2(&mut conn,&base)
}

/// Run only on the existing authorized local startup maintenance path.
pub fn migrate_bound_legacy_sales_routes()->Result<bool,String>{
    let path=authorized_business_write_path()?;
    let metadata={
        let conn=open_read_projection()?;
        let metadata=bando_data_access::read_v2_settings_metadata(&conn)?;
        finish_read_projection(&conn,&metadata)?;
        metadata
    };
    if !bando_data_access::legacy_directory_upgrade_needed(&metadata["settings"]){return Ok(false);}
    let mut conn=open_business_connection(&path,OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys=ON").map_err(|e|e.to_string())?;
    // The shared migration owns no-op detection, including repair after the
    // old marker and backup-proven recovery. No duplicate full snapshot read.
    let base=conn.backup_base(true)?.ok_or("판매 경로 이전 백업 경로를 확인할 수 없습니다.")?;
    bando_data_access::migrate_legacy_sales_routes(&mut conn,&base)
}

/// Standard operating and isolated TEST backups retain their historical
/// directory. Explicit nonstandard DB files get a separate backup workspace.
/// Never adopt unidentified legacy backups from a shared external parent.
fn backup_workspace_base(path:&std::path::Path,legacy:bool,create:bool)->Result<Option<PathBuf>,String>{
    let parent=path.parent().ok_or("운영 DB 보관 폴더가 없습니다.")?;
    if legacy{return Ok(Some(parent.to_path_buf()));}
    let mut name=path.file_name().ok_or("업무 DB 파일 이름 오류")?.to_os_string();
    name.push(".backup-workspace");
    let base=parent.join(name);
    match std::fs::symlink_metadata(&base){
        Ok(_)=>{},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound && create=>{
            match std::fs::create_dir(&base){
                Ok(())=>{},
                Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
                Err(_)=>return Err("외부 DB 백업 폴더 생성 실패".into()),
            }
        }
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),
        Err(_)=>return Err("외부 DB 백업 폴더 확인 실패".into()),
    }
    plain_entry(&base,true)?;
    if base.canonicalize().map_err(|_|"외부 DB 백업 폴더 확인 실패")?!=base{
        return Err("외부 DB 백업 폴더 경로가 변경되었습니다.".into());
    }
    Ok(Some(base))
}

// Private path policy: production callers reach it only through the
// authorized BusinessConnection, not an independent path argument.
fn business_backup_base(path:&std::path::Path,create:bool)->Result<Option<PathBuf>,String>{
    let standard=std::env::var_os("APPDATA").filter(|p|!p.is_empty())
        .map(|root|tauri_database_path(std::path::Path::new(&root))).transpose()?;
    // An authorized TEST connection has already been constrained to the exact
    // reserved test path. Do not let a later launch flag reclassify an open DB.
    let legacy=retired_workspace_path(path)||standard.as_ref().is_some_and(|p|same_existing_path(p,path));
    backup_workspace_base(path,legacy,create)
}

/// Existing operating DB automatic backup: once per normal application
/// launch, after binding and startup maintenance, outside the GUI thread.
/// The shared backup service owns the daily/monthly/retention policy.
pub(crate) type StartupBackupResult=std::sync::mpsc::Receiver<Result<(),()>>;

pub(crate) fn start_automatic_backup(ctx:&eframe::egui::Context)->Option<StartupBackupResult>{
    if cfg!(test)||(cfg!(debug_assertions)&&!test_launch())||
        authorized_business_write_path().is_err(){
        return None;
    }
    let (tx,rx)=std::sync::mpsc::channel();
    let worker_ctx=ctx.clone();
    if std::thread::Builder::new().name("bando-startup-backup".into()).spawn(move||{
        let result=(||{
            let path=authorized_business_write_path()?;
            let conn=open_business_connection(&path,OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let base=conn.backup_base(true)?.ok_or("백업 폴더를 확인할 수 없습니다.")?;
            bando_data_access::backup_service::automatic_backup_if_needed(
                &conn,&base,chrono::Local::now().date_naive())?;
            Ok::<(),String>(())
        })();
        // Independent private DB backup is attempted even if the operating
        // backup failed. Reuse the existing worker and one generic outcome.
        let preview=crate::preview_store::PreviewStore::automatic_backup(chrono::Local::now().date_naive());
        // The GUI receives only the outcome, never sensitive diagnostics.
        let _=tx.send(result.and(preview).map_err(|_|()));
        worker_ctx.request_repaint();
    }).is_err(){
        // Dropping the failed spawn's closure disconnects the receiver.
        ctx.request_repaint();
    }
    Some(rx)
}

// Consume only after the current frame's page and overlay initialization.
// An early completion or a worker failure cannot be erased by begin_page.
pub(crate) fn take_startup_backup_result(receiver:&mut Option<StartupBackupResult>)->Option<Result<(),()>>{
    let result=match receiver.as_ref()?.try_recv(){
        Ok(result)=>result,
        Err(std::sync::mpsc::TryRecvError::Empty)=>return None,
        Err(std::sync::mpsc::TryRecvError::Disconnected)=>Err(()),
    };
    *receiver=None;
    Some(result)
}

#[cfg(test)]
mod startup_backup_result_tests{
    use super::*;
    #[test]
    fn early_result_and_worker_disconnect_are_consumed_once(){
        let (tx,rx)=std::sync::mpsc::channel();
        let mut pending=Some(rx);
        assert_eq!(take_startup_backup_result(&mut pending),None);
        assert!(pending.is_some());
        tx.send(Err(())).unwrap();
        drop(tx);
        assert_eq!(take_startup_backup_result(&mut pending),Some(Err(())));
        assert_eq!(take_startup_backup_result(&mut pending),None);

        let (tx,rx)=std::sync::mpsc::channel();
        tx.send(Ok(())).unwrap();
        drop(tx);
        let mut pending=Some(rx);
        assert_eq!(take_startup_backup_result(&mut pending),Some(Ok(())));
        assert!(pending.is_none());

        let (tx,rx)=std::sync::mpsc::channel();
        drop(tx);
        let mut pending=Some(rx);
        assert_eq!(take_startup_backup_result(&mut pending),Some(Err(())));
        assert!(pending.is_none());
    }
}

/// Backward-compatible client adapter; all direct writers use the same guard.
pub fn authorized_client_write_path() -> Result<PathBuf,String> {
    authorized_business_write_path()
}

/// The live catalog requires a real v2 Tauri DB. A seed fallback would mix
/// unrelated product IDs with prices and freight rules.
pub fn load() -> Result<Value,String> {
    load_projection(ReadScope::Full)
}

/// The operational catalog does not require order/recipient/item records.
/// Keep the same path, schema, revision and read-only transaction checks as
/// the full business snapshot, but avoid loading unrelated customer orders.
pub fn load_catalog() -> Result<Value,String> {
    load_projection(ReadScope::Catalog)
}
pub fn load_reception_catalog()->Result<Value,String>{
    load_projection(ReadScope::ReceptionCatalog)
}

pub fn load_settings_metadata()->Result<Value,String>{
    load_projection(ReadScope::Settings)
}

/// Read-only startup product admission. Preserve the same connection and
/// revision checks as the normal catalog reader, without its wider scope.
pub(crate) fn load_product_maintenance_snapshot()->Result<Value,String>{
    let conn=open_read_projection()?;
    let snapshot=bando_data_access::read_v2_product_maintenance_snapshot(&conn)?;
    finish_read_projection(&conn,&snapshot)?;
    Ok(snapshot)
}

pub fn load_export_metadata()->Result<Value,String>{
    load_projection(ReadScope::Exports)
}

/// Recommendation-only typed evidence; never use it for order editing.
pub fn load_recommendation_state(client:&str)
    ->Result<bando_data_access::recommendation_evidence::RecommendationSnapshot,String>{
    let conn=open_read_projection()?;
    let snapshot=bando_data_access::read_v2_recommendation_snapshot(&conn,client)?;
    finish_read_projection(&conn,&snapshot.catalog)?;
    Ok(snapshot)
}

enum ReadScope{Full,Catalog,ReceptionCatalog,Settings,Exports}

fn open_read_projection()->Result<BusinessConnection,String>{
    open_business_connection_with_access(None,OpenFlags::SQLITE_OPEN_READ_ONLY,false,true,None)
}
fn load_projection(scope:ReadScope)->Result<Value,String>{
    let conn=open_read_projection()?;
    // Share the same app_state and catalog-hydration rules with Tauri.
    let state=match scope{
        ReadScope::Full=>bando_data_access::read_v2_snapshot(&conn)?,
        ReadScope::Catalog=>bando_data_access::read_v2_catalog_snapshot(&conn)?,
        ReadScope::ReceptionCatalog=>{
            let mut catalog=bando_data_access::read_v2_catalog_snapshot(&conn)?;
            catalog["confirmedTitleCounts"]=confirmed_kakao_title_counts(&conn)?;
            catalog
        },
        ReadScope::Settings=>bando_data_access::read_v2_settings_snapshot(&conn)?,
        ReadScope::Exports=>bando_data_access::read_v2_export_metadata(&conn)?,
    };
    finish_read_projection(&conn,&state)?;
    Ok(state)
}
fn confirmed_kakao_title_counts(conn:&Connection)->Result<Value,String>{
    // Only compact match metadata, not recipients/items or raw orders.
    let mut stmt=conn.prepare("WITH confirmed AS (
        SELECT json_extract(payload,'$.clientId') AS client_id,
            coalesce(nullif(trim(json_extract(payload,'$.confirmedKakaoChatTitle')),''),
                CASE WHEN json_extract(payload,'$.clientMatch.source') IN ('KAKAO_TITLE','KAKAO_REMEMBERED')
                THEN nullif(trim(json_extract(payload,'$.clientMatch.chatTitle')),'') END) AS chat_title
        FROM core_orders
        WHERE coalesce(json_extract(payload,'$.confirmedAt'),'')<>''
          AND coalesce(json_extract(payload,'$.deletedAt'),'')=''
    ) SELECT client_id,chat_title,COUNT(*) FROM confirmed
    WHERE coalesce(client_id,'')<>'' AND chat_title IS NOT NULL
    GROUP BY client_id,chat_title").map_err(|e|e.to_string())?;
    let records=stmt.query_map([],|row|Ok((row.get::<_,String>(0)?,
        row.get::<_,String>(1)?,row.get::<_,u64>(2)?))).map_err(|e|e.to_string())?;
    let mut counts=serde_json::Map::new();
    for record in records{
        let (id,title,count)=record.map_err(|e|e.to_string())?;
        let title=crate::gateway::kakao_title_key(&title);
        let entry=counts.entry(title).or_insert_with(||serde_json::json!({}));
        let previous=entry.get(&id).and_then(Value::as_u64).unwrap_or(0);
        entry[&id]=serde_json::json!(previous.saturating_add(count));
    }
    Ok(Value::Object(counts))
}
#[test]
fn kakao_title_projection_counts_only_confirmed_non_deleted_orders_once(){
    let conn=Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE core_orders(payload TEXT NOT NULL)").unwrap();
    for row in [
        serde_json::json!({"clientId":"a","confirmedAt":"1","confirmedKakaoChatTitle":"  Chat  ",
            "clientMatch":{"source":"KAKAO_TITLE","chatTitle":"Other"}}),
        serde_json::json!({"clientId":"a","confirmedAt":"2","clientMatch":{"source":"KAKAO_TITLE","chatTitle":"CHAT"}}),
        serde_json::json!({"clientId":"b","confirmedAt":"3","confirmedKakaoChatTitle":"Chat","clientMatch":{"source":"MANUAL"}}),
        serde_json::json!({"clientId":"b","confirmedKakaoChatTitle":"Chat"}),
        serde_json::json!({"clientId":"b","confirmedAt":"4","deletedAt":"5","confirmedKakaoChatTitle":"Chat"}),
        serde_json::json!({"confirmedAt":"6","confirmedKakaoChatTitle":"Chat"}),
        serde_json::json!({"clientId":"a","confirmedAt":"7","clientMatch":{"source":"MANUAL","chatTitle":"Other"}}),
    ]{
        conn.execute("INSERT INTO core_orders VALUES (?1)",[row.to_string()]).unwrap();
    }
    assert_eq!(confirmed_kakao_title_counts(&conn).unwrap(),serde_json::json!({"chat":{"a":2,"b":1}}));
}

fn finish_read_projection(conn:&Connection,state:&Value)->Result<(),String>{
    let revision=state.get("revision").and_then(Value::as_u64)
        .ok_or("운영 DB revision을 확인할 수 없습니다.")?;
    if revision==u64::MAX{return Err("운영 DB revision 범위를 확인할 수 없습니다.".into());}
    conn.execute_batch("COMMIT")
        .map_err(|_|"운영 DB 읽기 트랜잭션을 완료하지 못했습니다.".to_owned())?;
    Ok(())
}


#[cfg(test)]
mod auto_database_location_tests {
    use super::*;
    // Preserve the current explicit-external-DB policy while testing the
    // read-only schema and path boundaries of the actual startup validator.
    struct SchemaFixture(PathBuf);
    impl SchemaFixture{
        fn new()->Self{
            let root=std::env::temp_dir().join(format!("bando-schema-test-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn valid_db(&self)->PathBuf{
            let db=tauri_database_path(&self.0).unwrap();
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            let conn=Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
                INSERT INTO core_schema VALUES('business-core',2);").unwrap();
            db
        }
    }
    impl Drop for SchemaFixture{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
    #[test]
    fn standard_and_explicit_existing_valid_db_are_accepted_without_mutation(){
        let t=SchemaFixture::new();
        let db=t.valid_db();
        let external=t.0.join("external.sqlite");
        std::fs::copy(&db,&external).unwrap();
        for path in [&db,&external]{
            let before=std::fs::read(path).unwrap();
            assert!(validate_existing_operating_db(path).is_ok());
            assert_eq!(std::fs::read(path).unwrap(),before);
        }
        assert!(!same_existing_path(&db,&external));
    }
    #[test]
    fn missing_or_invalid_schema_does_not_create_or_change_database(){
        let t=SchemaFixture::new();
        let db=t.0.join("invalid.sqlite");
        assert!(validate_existing_operating_db(&db).is_err());
        assert!(!db.exists());
        std::fs::write(&db,b"synthetic non-database").unwrap();
        assert!(validate_existing_operating_db(&db).is_err());
        assert_eq!(std::fs::read(&db).unwrap(),b"synthetic non-database");
        let other=t.0.join("no-schema.sqlite");
        let conn=Connection::open(&other).unwrap();
        conn.execute_batch("CREATE TABLE unrelated(id INTEGER);").unwrap();
        drop(conn);
        let before=std::fs::read(&other).unwrap();
        assert!(validate_existing_operating_db(&other).is_err());
        assert_eq!(std::fs::read(&other).unwrap(),before);
    }
    #[test]
    fn wrong_schema_version_rejected_read_only(){
        let t=SchemaFixture::new();
        let db=t.valid_db();
        let conn=Connection::open(&db).unwrap();
        conn.execute("UPDATE core_schema SET version=1",[]).unwrap();
        drop(conn);
        let before=std::fs::read(&db).unwrap();
        assert!(validate_existing_operating_db(&db).is_err());
        assert_eq!(std::fs::read(&db).unwrap(),before);
    }
    #[cfg(unix)]
    #[test]
    fn symlink_database_and_directory_are_rejected(){
        use std::os::unix::fs::symlink;
        let t=SchemaFixture::new();
        let db=t.valid_db();
        let other=t.0.join("other.sqlite");
        std::fs::rename(&db,&other).unwrap();
        symlink(&other,&db).unwrap();
        assert!(checked_existing_db_path(&db).is_err());
        std::fs::remove_file(&db).unwrap();
        std::fs::rename(&other,&db).unwrap();
        let dir=db.parent().unwrap();
        let moved=t.0.join("other-dir");
        std::fs::rename(dir,&moved).unwrap();
        symlink(&moved,dir).unwrap();
        assert!(checked_existing_db_path(&db).is_err());
    }
    #[test]
    fn existing_explicit_db_path_rejects_invalid_sidecars_without_creating_files(){
        let root=std::env::temp_dir().join(format!("bando-db-path-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path=root.join("explicit.sqlite");
        let missing=root.join("missing.sqlite");
        assert!(checked_existing_db_path(&missing).is_err());
        assert!(!missing.exists());
        std::fs::write(&path,b"synthetic").unwrap();
        assert_eq!(checked_existing_db_path(&path).unwrap(),path.canonicalize().unwrap());
        let side=root.join("explicit.sqlite-wal");
        std::fs::create_dir(&side).unwrap();
        assert!(checked_existing_db_path(&path).is_err());
        std::fs::remove_dir(&side).unwrap();
        #[cfg(unix)]{
            std::os::unix::fs::symlink(&path,&side).unwrap();
            assert!(checked_existing_db_path(&path).is_err());
            std::fs::remove_file(&side).unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(),b"synthetic");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn external_database_backups_are_isolated_without_adopting_legacy_files(){
        use bando_data_access::backup_service as backups;
        let root=std::env::temp_dir().join(format!("bando-backup-workspace-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let root=root.canonicalize().unwrap();
        let a=root.join("external-a.sqlite");
        let b=root.join("external-b.sqlite");
        test_workspace_init::initialize_new(&a).unwrap();
        test_workspace_init::initialize_new(&b).unwrap();
        // Exercise the production connection-owned workspace method. A local
        // admission gate isolates this fixture from parallel runtime tests.
        static FIXTURE_ACCESS:std::sync::RwLock<()>=std::sync::RwLock::new(());
        let fixture_connection=|path:&PathBuf|BusinessConnection{
            connection:Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap(),
            _access:acquire_business_access(&FIXTURE_ACCESS,false).unwrap(),
            bound_path:path.clone(),
        };
        let a_conn=fixture_connection(&a);
        let mut b_conn=fixture_connection(&b);
        let legacy=backup_workspace_base(&a,true,true).unwrap().unwrap();
        assert_eq!(legacy,root);
        let legacy_file=backups::manual_backup(&a_conn,&legacy).unwrap();
        assert!(a_conn.backup_base(false).unwrap().is_none());
        assert!(b_conn.backup_base(false).unwrap().is_none());
        let a_base=a_conn.backup_base(true).unwrap().unwrap();
        let b_base=b_conn.backup_base(true).unwrap().unwrap();
        assert_ne!(a_base,b_base);
        assert!(backups::list_backups(&a_base).unwrap().is_empty());
        assert!(backups::list_backups(&b_base).unwrap().is_empty());
        let day=chrono::NaiveDate::from_ymd_opt(2026,12,1).unwrap();
        let a_file=backups::automatic_backup_if_needed(&a_conn,&a_base,day).unwrap().unwrap();
        let b_file=backups::automatic_backup_if_needed(&b_conn,&b_base,day).unwrap().unwrap();
        assert_ne!(a_file,b_file);
        assert_eq!(backups::list_backups(&a_base).unwrap(),vec![a_file.clone()]);
        assert_eq!(backups::list_backups(&b_base).unwrap(),vec![b_file.clone()]);
        assert_eq!(backups::list_backups(&legacy).unwrap(),vec![legacy_file.clone()]);
        let before=bando_data_access::read_v2_snapshot(&b_conn).unwrap();
        assert!(backups::restore_backup(&mut b_conn,&b_base,&a_file).is_err());
        assert!(backups::restore_backup(&mut b_conn,&b_base,&legacy_file).is_err());
        assert_eq!(bando_data_access::read_v2_snapshot(&b_conn).unwrap(),before);
        assert_eq!(backups::list_backups(&b_base).unwrap(),vec![b_file]);
        let blocked=root.join("blocked.sqlite");
        let blocked_base=root.join("blocked.sqlite.backup-workspace");
        std::fs::write(&blocked_base,b"preserve").unwrap();
        assert!(backup_workspace_base(&blocked,false,true).is_err());
        assert_eq!(std::fs::read(&blocked_base).unwrap(),b"preserve");
        drop(a_conn);drop(b_conn);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn resolves_only_the_existing_operating_database(){
        let root=std::env::temp_dir();
        let production=tauri_database_path(&root).unwrap();
        assert!(production.ends_with(
            std::path::Path::new("com.bandostand.bandohub.tauri")
                .join("bando-hub-v001.sqlite")));
        assert!(!retired_workspace_path(&production));
    }
    #[test]
    fn developer_test_location_is_distinct_from_operating_database(){
        let root=std::env::temp_dir();
        let test=test_database_path(&root).unwrap();
        assert!(test.ends_with("developer-test/bando-hub-test.sqlite"));
        assert_ne!(test,tauri_database_path(&root).unwrap());
        assert!(reject_retired_workspace(&test).is_err());
    }
    #[test]
    fn retired_workspace_cannot_be_selected_as_operating_database(){
        let root=std::path::Path::new("roaming-root");
        assert!(reject_retired_workspace(&root.join("developer-test").join("other.sqlite")).is_err());
        assert!(reject_retired_workspace(&root.join("BANDO-HUB-TEST.SQLITE")).is_err());
        assert!(reject_retired_workspace(&root.join("bando-freight-gateway-e2e.sqlite")).is_ok());
    }
}

#[cfg(test)]
mod restore_access_tests {
    use super::*;
    #[test]
    fn restore_admission_excludes_active_connections_without_serializing_normal_access(){
        let gate=std::sync::RwLock::new(());
        let first=acquire_business_access(&gate,false).unwrap();
        let second=acquire_business_access(&gate,false).unwrap();
        assert!(acquire_business_access(&gate,true).is_err());
        drop(first);drop(second);
        let restore=acquire_business_access(&gate,true).unwrap();
        assert!(acquire_business_access(&gate,false).is_err());
        assert!(acquire_business_access(&gate,true).is_err());
        drop(restore);
        assert!(acquire_business_access(&gate,false).is_ok());
    }
}
