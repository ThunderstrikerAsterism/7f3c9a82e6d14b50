//! Strictly isolated local SQLite storage for egui development.
//! This database is NOT a migration of BANDO HUB's Tauri business database.
//! Never open, import or modify the operational app_state/core_* tables.

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::{HashMap,HashSet,BTreeMap}, fs, path::{Path,PathBuf}, time::Duration};

#[path="recognition_learning_store.rs"]
mod recognition_learning_store;
use recognition_learning_store::LearningError;
const SIGNATURE: &str = "bando-hub-egui-preview-v1";
const SOURCE_LIMIT_BYTES: usize = 2 * 1024 * 1024;
static LEARNING_SERIAL:std::sync::Mutex<()>=std::sync::Mutex::new(());

/// Full OCR recognition and employee-approved correction, retained locally
/// for an auditable future pattern-review process. Not an auto-learning rule.
#[derive(Clone, Debug)]
pub struct OcrFeedback {
    pub id: String,
    pub order_id: String,
    /// Verified staff-selected dealer; can be bound later after OCR intake.
    pub client_id: Option<String>,
    pub original_text: String,
    pub corrected_text: String,
    /// Whether the employee enabled local learned suggestions on this review.
    pub learning_used: bool,
    /// Proposed result before employee edits (None if no patterns applied).
    pub model_suggestion: Option<String>,
}

/// One manually verified OCR table-layout example. Source text remains
/// private in the local isolated SQLite database; caller uses it on a
/// background thread and never transmits it to a model service.
#[derive(Clone, Debug)]
pub struct OcrLayoutExample {
    pub order_id:String,
    pub client_id:Option<String>,
    pub original_text:String,
    pub corrected_text:String,
}

/// Compute reproducible, candidate line changes. The two full documents are
/// authoritative: this digest is never treated as an automatic correction.
/// LCS is bounded so pasted 20k-character documents cannot force an
/// unbounded allocation. Large documents retain full text + a fallback digest.
fn correction_changes(before: &str, after: &str) -> Value {
    let old: Vec<&str> = before.split('\n').collect();
    let new: Vec<&str> = after.split('\n').collect();
    let n = old.len();
    let m = new.len();
    if n.saturating_mul(m) > 40_000 {
        return json!({
            "algorithm":"line-lcs-v1", "truncated":true,
            "originalLines":n, "correctedLines":m,
            "same":before==after,
        });
    }
    let mut dp = vec![vec![0usize; m+1]; n+1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old[i]==new[j] {
                dp[i+1][j+1]+1
            } else {dp[i+1][j].max(dp[i][j+1])};
        }
    }
    let (mut i,mut j)=(0usize,0usize);
    let mut changes=Vec::new();
    while i<n || j<m {
        if i<n && j<m && old[i]==new[j] {
            i+=1; j+=1;
        } else if i<n && (j==m || dp[i+1][j]>=dp[i][j+1]) {
            changes.push(json!({"kind":"delete","originalLine":i+1,
                "before":old[i]}));
            i+=1;
        } else if j<m {
            changes.push(json!({"kind":"insert","correctedLine":j+1,
                "after":new[j]}));
            j+=1;
        }
    }
    json!({"algorithm":"line-lcs-v1","truncated":false,
        "same":before==after,"changes":changes})
}

/// Learnable layout supervision for narrow-table OCR captures.
///
/// Old line-based LCS describes changed lines, but misses the crucial
/// difference between a character error and a hard table-cell wrap.
/// These examples are aligned by non-whitespace characters, so *only* actual
/// line break/space edits become labeled boundaries. A document that also
/// has transcription errors remains intact and is marked unaligned for a
/// later, more capable alignment engine.
fn layout_correction_trace(before:&str,after:&str)->Value{
    fn split(text:&str)->(Vec<char>,Vec<String>){
        let mut characters=Vec::new();
        let mut gaps=vec![String::new()];
        for ch in text.chars(){
            if ch.is_whitespace(){
                gaps.last_mut().expect("initial gap").push(ch);
            }else{
                characters.push(ch);
                gaps.push(String::new());
            }
        }
        (characters,gaps)
    }
    fn shape(text:&str)->Vec<Value>{
        text.lines().take(200).map(|line|{
            let meaningful=line.chars().filter(|c|!c.is_whitespace())
                .take(100).collect::<Vec<_>>();
            json!({
                "widthBucket":match meaningful.len(){
                    0=>0,1=>1,2=>2,3..=5=>3,6..=10=>4,11..=20=>5,_=>6,
                },
                "containsDigits":meaningful.iter().any(|c|c.is_ascii_digit()),
                "containsHangul":meaningful.iter().any(|c|
                    ('가'..='힣').contains(c)),
                "containsHyphen":meaningful.contains(&'-'),
                "containsParentheses":meaningful.contains(&'(')
                    ||meaningful.contains(&')'),
            })
        }).collect()
    }
    let (left_chars,left_gaps)=split(before);
    let (right_chars,right_gaps)=split(after);
    let mut result=json!({
        "schema":"ocr-layout-boundaries-v1",
        "originalLineCount":before.lines().count(),
        "correctedLineCount":after.lines().count(),
        "originalLineShapes":shape(before),
        "contentAligned":left_chars==right_chars,
        "boundaryChanges":[],
        "truncated":false,
    });
    if left_chars!=right_chars {
        return result;
    }
    let mut changes=Vec::new();
    let mut truncated=false;
    for (i,(old,new)) in left_gaps.iter().zip(right_gaps.iter()).enumerate(){
        if old==new {continue;}
        // We deliberately keep no duplicated text here. Original/corrected
        // full documents already support any future re-alignment.
        if changes.len()==2000 {truncated=true;break;}
        changes.push(json!({
            "afterNonWhitespaceChars":i,
            "before":old,
            "after":new,
            "wasLineBreak":old.contains('\n')||old.contains('\r'),
            "isLineBreak":new.contains('\n')||new.contains('\r'),
        }));
    }
    result["boundaryChanges"]=Value::Array(changes);
    result["truncated"]=json!(truncated);
    result
}

/// Key-level delta of the SAME Rust parser on original and corrected
/// OCR text. Full JSON snapshots are retained separately for future audit.
fn compare_ocr_analyses(initial:&Value,corrected:&Value)->Value{
    let mut changed=Vec::<String>::new();
    fn visit(a:&Value,b:&Value,path:&str,depth:usize,changes:&mut Vec<String>){
        if changes.len()>=150 || a==b {return;}
        if depth>=8 {changes.push(path.to_owned());return;}
        if let (Some(x),Some(y))=(a.as_object(),b.as_object()){
            let keys=x.keys().map(String::as_str)
                .chain(y.keys().map(String::as_str))
                .collect::<HashSet<_>>();
            for key in keys {
                if changes.len()>=150 {break;}
                visit(x.get(key).unwrap_or(&Value::Null),
                    y.get(key).unwrap_or(&Value::Null),
                    &format!("{path}/{key}"),depth+1,changes);
            }
        }else if let (Some(x),Some(y))=(a.as_array(),b.as_array()){
            if x.len()!=y.len(){changes.push(format!("{path}/length"));}
            for (i,(a,b)) in x.iter().zip(y.iter()).enumerate(){
                if changes.len()>=150{break;}
                visit(a,b,&format!("{path}/{i}"),depth+1,changes);
            }
        }else {
            changes.push(path.to_owned());
        }
    }
    visit(initial,corrected,"",0,&mut changed);
    changed.sort();
    json!({
        "schema":"ocr-rust-analysis-diff-v1",
        "analysisChanged":initial!=corrected,
        "changedPaths":changed,
        "initialRecipientCount":initial.get("recipients")
            .and_then(Value::as_array).map(Vec::len),
        "correctedRecipientCount":corrected.get("recipients")
            .and_then(Value::as_array).map(Vec::len),
    })
}

#[derive(Clone, Debug)]
pub struct WorkingReception {
    pub id: String,
    pub raw: String,
    pub order_type: String,
    /// Route of the FIRST source content; None means legacy/unknown.
    /// Adding OCR later never overwrites the original route.
    pub source_input_method: Option<String>,
    /// Most recent imported input route, even when sources were appended.
    pub last_input_method: Option<String>,
    /// Rust evidence is valid only for this exact source string.
    pub analysis_raw: Option<String>,
    pub analysis_evidence: Option<Value>,
    /// Display-only native analysis projection; rebuild linked spans from the
    /// exact saved source on restore. No full Order or live catalog is stored.
    pub analysis_view: Option<Value>,
    /// Advisory Rust dealer decision, never a confirmed client assignment.
    pub client_match: Option<Value>,
    /// Verified on each use against the current native chat list.
    pub chat_handle: Option<String>,
    pub chat_title: Option<String>,
    /// Isolated preview selection; never a confirmed order-client edit.
    pub client_id: Option<String>,
    pub client_selection: Option<String>, // AUTO or MANUAL
    pub business_id: Option<String>,
    pub sales_channel_id: Option<String>,
    /// Small, source-bound pricing/freight result of the real Rust rules.
    /// Never store the native Order or the full live client/state here.
    pub pricing_preview: Option<Value>,
    /// Cross-process CAS token from the native Tauri working-reception row.
    /// This is not an order-confirmation status.
    pub working_version: Option<u64>,
    /// True only when current raw, kind and client match the last native save.
    pub working_synced: bool,
    /// The employee-approved native manual model for THIS exact raw/kind/
    /// dealer. The full Tauri Order and master client details are excluded.
    pub manual_model: Option<Value>,
    /// Persisted snapshots of every employee-applied recipient/item edit.
    /// Kept even if the original source is later replaced or the manual
    /// model is invalidated; the append-only audit table is authoritative.
    pub edit_history: Vec<Value>,
    /// Approved image identity, committed in the same isolated source CAS.
    pub folder_image_key: Option<String>,
}

impl WorkingReception{
    /// Only employee-selected directory IDs, never an AUTO quote projection.
    pub(crate) fn has_explicit_sales_selection(&self)->bool{
        [&self.business_id,&self.sales_channel_id].iter().any(|id|
            id.as_deref().is_some_and(|id|!id.trim().is_empty()))
    }

    pub(crate) fn attach_directory(&self,order:&mut Value){
        if let Some(id)=self.business_id.as_deref(){order["businessId"]=json!(id);}
        if let Some(id)=self.sales_channel_id.as_deref(){order["salesChannelId"]=json!(id);}
    }
    // The quote is a display projection, not an explicit selection. Native
    // edit/commit inputs still attach only the user's explicit directory.
    pub(crate) fn attach_effective_directory(&self,order:&mut Value){
        self.attach_directory(order);
        if self.sales_channel_id.is_some(){return;}
        let Some(quote)=self.pricing_preview.as_ref()else{return;};
        let decision=quote.get("salesChannelDecision")
            .or_else(||quote.pointer("/pricingBasis/salesChannelDecision"));
        if let Some(decision)=decision.filter(|d|matches!(d["status"].as_str(),Some("AUTO"|"MANUAL"))
            &&self.business_id.as_deref().is_none_or(|id|d["businessId"].as_str()==Some(id))){
            order["salesChannelId"]=decision["salesChannelId"].clone();
            order["businessId"]=decision["businessId"].clone();
        }
    }
}

#[derive(Clone, Debug)]
pub struct WorkingSource {
    pub raw: String,
    pub order_type: String,
    pub revision: u64,
    pub active_id: Option<String>,
    pub drafts: Vec<WorkingReception>,
}

pub struct PreviewStore {
    path: PathBuf,
}

// Never interpret a missing or malformed user-data root relative to the
// launcher's current working directory. Preserve valid existing locations.
fn preview_data_root(local:Option<std::ffi::OsString>,home:Option<std::ffi::OsString>)->Result<PathBuf,String>{
    if let Some(local)=local{
        let path=PathBuf::from(local);
        if !path.is_absolute(){return Err("LOCALAPPDATA 저장 경로가 올바르지 않습니다. 기존 접수 데이터 위치를 확인하세요.".into());}
        return Ok(path);
    }
    if let Some(home)=home{
        let path=PathBuf::from(home);
        if !path.is_absolute(){return Err("HOME 저장 경로가 올바르지 않습니다. 기존 접수 데이터 위치를 확인하세요.".into());}
        return Ok(path.join(".config"));
    }
    Err("egui 전용 DB 저장 폴더를 찾지 못했습니다.".into())
}

// Reject orphan SQLite sidecars instead of silently creating a new primary.
fn prepare_preview_primary(path:&std::path::Path)->Result<bool,String>{
    let existed=match fs::symlink_metadata(path){
        Ok(_)=>true,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
        Err(_)=>return Err("egui 전용 DB 경로 확인 실패".into()),
    };
    if !existed{
        for suffix in ["-wal","-shm","-journal"]{
            let mut name=path.as_os_str().to_os_string();name.push(suffix);
            match fs::symlink_metadata(PathBuf::from(name)){
                Ok(_)=>return Err("접수 및 학습 DB가 누락되었습니다. 기존 보조 파일을 보존하고 복구하세요.".into()),
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(_)=>return Err("기존 접수 및 학습 DB 보조 파일 확인 실패".into()),
            }
        }
        let base=path.parent().ok_or("접수 및 학습 DB 저장 폴더 오류")?;
        if !bando_data_access::backup_service::list_backups(base)?.is_empty(){
            return Err("접수 및 학습 DB가 누락되었습니다. 기존 백업을 보존하고 복구하세요.".into())
        }
        fs::OpenOptions::new().write(true).create_new(true).open(path)
            .map_err(|_|"egui 전용 DB 생성 실패")?;
    }
    if let Err(error)=crate::private_storage::protect_sqlite_files(path){
        // Only the new, still empty primary belongs to this attempt.
        if !existed{let _=fs::remove_file(path);}
        return Err(error)
    }
    Ok(existed)
}

fn verify_preview_identity(path:&std::path::Path)->Result<(),String>{
    let conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_|"기존 egui 전용 DB 조회 실패")?;
    let signature:Option<String>=conn.query_row(
        "SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0)
    ).optional().map_err(|_|"기존 egui 전용 DB 식별자 확인 실패")?;
    if signature.as_deref()!=Some(SIGNATURE){return Err("egui 전용 DB 식별자가 다릅니다.".into())}
    Ok(())
}

#[cfg(windows)]
fn preview_process_access(base:&std::path::Path,exclusive:bool)->Result<fs::File,String>{
    let path=base.join("preview-access.lock");
    match fs::symlink_metadata(&path){
        Ok(_)=>crate::private_storage::protect_file(&path)?,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(_)=>return Err("접수 및 학습 DB 접근 상태 확인 실패".into()),
    }
    let file=fs::OpenOptions::new().read(true).write(true).create(true)
        .truncate(false).open(&path).map_err(|_|"접수 및 학습 DB 접근 파일 열기 실패")?;
    crate::private_storage::protect_file(&path)?;
    let locked=if exclusive{file.try_lock()}else{file.try_lock_shared()};
    locked.map_err(|_|"다른 별무리 실행 또는 DB 복구 작업을 종료한 뒤 다시 시도하세요.")?;
    Ok(file)
}

// Fixed immutable fields precede later enrichment fields.
#[cfg(any(windows,test))]
const OCR_RECORD_COLUMNS:&[&str]=&["id","order_id","original_text","corrected_text","changes_json","recorded_at","learning_used","model_suggestion","layout_trace_json","client_id","initial_analysis_json","corrected_analysis_json","analysis_comparison_json","analysis_status","analysis_error","analyzer_label","catalog_revision","analyzed_at"];
#[cfg(any(windows,test))]
const AUDIT_RECORD_COLUMNS:&[&str]=&["id","order_id","source_raw","initial_analysis_json","before_rows_json","after_rows_json","recorded_at","context_json"];

#[cfg(any(windows,test))]
fn recover_learning_records(current:&mut Connection,backup:&Connection,business:&Connection)->Result<Value,String>{
    let tx=current.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_|"접수 및 학습 기록 복구를 시작하지 못했습니다.")?;
    PreviewStore::validate_backup(&tx)?;
    let ocr=merge_missing_records(&tx,backup,"ocr_feedback",OCR_RECORD_COLUMNS,8,|_|Ok(true))?;
    let audit=merge_missing_records(&tx,backup,"reception_edit_audit",AUDIT_RECORD_COLUMNS,7,|_|Ok(true))?;
    let source=PreviewStore::read_source(&tx)?;
    let receipts=merge_missing_records(&tx,backup,"folder_image_receipts",
        &["image_key","order_id","accepted_at"],2,|values|{
        use rusqlite::types::Value as SqlValue;
        let (SqlValue::Text(key),SqlValue::Text(owner))=(&values[0],&values[1])
            else{return Err("이미지 접수 기록 형식 오류".into())};
        // A returned receipt is deliberately absent. An older backup
        // cannot resurrect it or overwrite a newer acceptance.
        if PreviewStore::folder_image_returned(&tx,key,owner)?{return Ok(false)}
        let saved=bando_data_access::notification_store::find_image_archive_job(business,&format!("image-return:{owner}"))?;
        if saved.is_some_and(|job|job["phase"]=="return"&&job["archivePending"]==false
            &&job["orderId"].as_str()==Some(owner.as_str())&&job["imageKey"].as_str()==Some(key.as_str())){
            return Ok(false)
        }
        if source.drafts.iter().any(|draft|draft.folder_image_key.as_deref()==Some(key.as_str())&&draft.id!=*owner){
            return Err("현재 발주서와 백업의 이미지 접수 기록이 충돌합니다.".into())
        }
        Ok(true)
    })?;
    tx.commit().map_err(|_|"접수 및 학습 기록 복구를 확정하지 못했습니다.")?;
    Ok(json!({"ocr":ocr,"audit":audit,"receipts":receipts}))
}

#[cfg(any(windows,test))]
fn merge_missing_records(
    current:&Connection,backup:&Connection,table:&str,columns:&[&str],stable:usize,
    check:impl Fn(&[rusqlite::types::Value])->Result<bool,String>
)->Result<usize,String>{
    use rusqlite::{params_from_iter,types::Value as SqlValue};
    let names=columns.join(",");
    let key=columns[0];
    let placeholders=vec!["?";columns.len()].join(",");
    let select=format!("SELECT {names} FROM {table}");
    let lookup=format!("{select} WHERE {key}=?1");
    let insert=format!("INSERT INTO {table} ({names}) VALUES ({placeholders})");
    let failure=||format!("{table} 기록 복구 실패");
    let mut scan=backup.prepare(&select).map_err(|_|failure())?;
    let mut rows=scan.query([]).map_err(|_|failure())?;
    let mut existing=current.prepare(&lookup).map_err(|_|failure())?;
    let mut write=current.prepare(&insert).map_err(|_|failure())?;
    let read_row=|row:&rusqlite::Row<'_>|{
        (0..columns.len()).map(|i|row.get::<_,SqlValue>(i)).collect::<rusqlite::Result<Vec<_>>>()
    };
    let mut added=0;
    while let Some(row)=rows.next().map_err(|_|failure())?{
        let values=read_row(row).map_err(|_|failure())?;
        if !matches!(&values[0],SqlValue::Text(id) if !id.trim().is_empty()) ||
            !matches!(&values[1],SqlValue::Text(id) if !id.trim().is_empty()){
            return Err(failure());
        }
        if !check(&values)?{continue}
        let previous=existing.query_row([&values[0]],read_row).optional().map_err(|_|failure())?;
        if let Some(previous)=previous{
            if previous[..stable]!=values[..stable]{
                return Err(format!("{table} 동일 기록의 내용이 충돌합니다. 변경하지 않았습니다."));
            }
            // Later analysis, client bindings and optional audit enrichment
            // in the current database must not be rolled back.
            continue;
        }
        write.execute(params_from_iter(values.iter())).map_err(|_|failure())?;
        added+=1;
    }
    Ok(added)
}

pub(crate) const DIRECTORY_ADMISSION_BUSY:&str="\u{c811}\u{c218} \u{c800}\u{c7a5} \u{b610}\u{b294} \u{d310}\u{b9e4} \u{acbd}\u{b85c} \u{c124}\u{c815} \u{bcc0}\u{acbd} \u{c911}\u{c785}\u{b2c8}\u{b2e4}. \u{c7a0}\u{c2dc} \u{d6c4} \u{b2e4}\u{c2dc} \u{c2dc}\u{b3c4}\u{d574} \u{c8fc}\u{c138}\u{c694}.";
pub(crate) const DIRECTORY_SELECTION_CHANGED:&str="\u{d310}\u{b9e4} \u{acbd}\u{b85c} \u{b610}\u{b294} \u{c0ac}\u{c5c5}\u{c790}\u{ac00} \u{bcc0}\u{acbd}\u{b418}\u{c5c8}\u{c2b5}\u{b2c8}\u{b2e4}. \u{c120}\u{d0dd} \u{b0b4}\u{c6a9}\u{c744} \u{d655}\u{c778}\u{d55c} \u{d6c4} \u{b2e4}\u{c2dc} \u{c800}\u{c7a5}\u{d574} \u{c8fc}\u{c138}\u{c694}.";
impl PreviewStore {
    // Cross-window admission shares an OS lock for the same local preview
    // directory. No SQLite transaction is held while taking this lock.
    pub(crate) fn directory_admission()->Result<fs::File,String>{
        let directory=Self::directory()?;
        #[cfg(unix)]
        if let Some(parent)=directory.parent(){fs::create_dir_all(parent).map_err(|_|DIRECTORY_ADMISSION_BUSY.to_owned())?;}
        let base=crate::private_storage::private_directory(&directory)?;
        let path=base.join("directory-admission.lock");
        match fs::symlink_metadata(&path){
            Ok(_)=>crate::private_storage::protect_file(&path)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(_)=>return Err(DIRECTORY_ADMISSION_BUSY.into()),
        }
        let file=fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(|_|DIRECTORY_ADMISSION_BUSY)?;
        crate::private_storage::protect_file(&path)?;
        file.try_lock().map_err(|_|DIRECTORY_ADMISSION_BUSY)?;
        Ok(file)
    }
    fn directory() -> Result<PathBuf,String>{
        if crate::business_state::test_launch(){
            return crate::business_state::test_directory("preview");
        }
        let root=preview_data_root(std::env::var_os("LOCALAPPDATA"),std::env::var_os("HOME"))?;
        Ok(root.join("BANDO-HUB-egui-preview"))
    }

    #[cfg(windows)]
    pub(crate) fn process_access()->Result<fs::File,String>{
        let directory=if crate::business_state::test_launch(){
            crate::business_state::test_preview_admission_directory()?
        }else{
            Self::directory()?
        };
        let base=crate::private_storage::private_directory(&directory)?;
        preview_process_access(&base,false)
    }

    // Explicit offline maintenance. Restore missing historical records,
    // never the current draft list, operating DB or image files.
    #[cfg(windows)]
    pub(crate) fn recover_learning_records(filename:&std::ffi::OsStr)->Result<Value,String>{
        if cfg!(debug_assertions)&&!crate::business_state::test_launch(){
            return Err("개발 실행에서는 운영 접수 및 학습 DB를 복구할 수 없습니다.".into())
        }
        let directory=Self::directory()?;
        if !directory.is_dir(){return Err("기존 접수 및 학습 DB 저장 폴더 누락".into())}
        let base=crate::private_storage::private_directory(&directory)?;
        let _exclusive=preview_process_access(&base,true)?;
        let selected=bando_data_access::backup_service::list_backups(&base)?
            .into_iter().map(PathBuf::from).find(|p|p.file_name()==Some(filename))
            .ok_or("현재 접수 및 학습 백업 폴더의 파일 이름을 지정하세요.")?;
        crate::private_storage::protect_sqlite_files(&selected)?;
        let backup=Connection::open_with_flags(&selected,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_|"접수 및 학습 백업 조회 실패")?;
        backup.execute_batch("PRAGMA query_only=ON; BEGIN;").map_err(|_|"백업 읽기 시작 실패")?;
        Self::validate_backup(&backup)?;
        let path=base.join("egui-preview.sqlite3");
        crate::private_storage::protect_sqlite_files(&path)?;
        verify_preview_identity(&path)?;
        let permit=crate::license_access::permit()?;
        let mut current=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_|"기존 접수 및 학습 DB 연결 실패")?;
        current.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        permit.protect_connection(&mut current)?;
        let business=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        business.execute_batch("PRAGMA query_only=ON; BEGIN;")
            .map_err(|_|"운영 이미지 반환 이력 조회 실패")?;
        recover_learning_records(&mut current,&backup,&business)
    }

    pub fn initialize() -> Result<Self, String> {
        Self::initialize_at(Self::directory()?)
    }

    // Isolated fixture for the opt-in image performance audit only.
    #[cfg(all(test,windows))]
    pub(crate) fn image_benchmark_store(directory:PathBuf,count:usize)->Result<Self,String>{
        let store=Self::initialize_at(directory)?;
        let mut conn=store.open_connection()?;
        let tx=conn.transaction().map_err(|e|e.to_string())?;
        {
            let mut stmt=tx.prepare("INSERT INTO folder_image_receipts(image_key,order_id) VALUES(?1,?2)")
                .map_err(|e|e.to_string())?;
            for i in 0..count{
                stmt.execute(rusqlite::params![format!("{i:064x}"),format!("synthetic-{i}")])
                    .map_err(|e|e.to_string())?;
            }
        }
        tx.commit().map_err(|e|e.to_string())?;
        Ok(store)
    }

    fn initialize_at(directory:PathBuf)->Result<Self,String>{
        Self::initialize_open(directory).map(|(store,_)|store)
    }

    // Keep the freshly initialized handle only for this operation.
    fn initialize_open(directory:PathBuf)->Result<(Self,Connection),String>{
        #[cfg(unix)]
        if let Some(parent)=directory.parent(){fs::create_dir_all(parent).map_err(|_|"egui 전용 상위 폴더 생성 실패")?;}
        let directory=crate::private_storage::private_directory(&directory)?;
        let path = directory.join("egui-preview.sqlite3");
        let store = Self { path };
        let existed = prepare_preview_primary(&store.path)?;
        if existed{verify_preview_identity(&store.path)?;}
        // Existing rows and migrations are never modified in restricted mode.
        // Only the verified new isolated database may receive its initial schema.
        let permit = crate::license_access::permit();
        if existed && permit.is_err() {
            let conn=store.open_read_connection()?;
            return Ok((store,conn));
        }
        let mut conn = store.open_unchecked_new_connection()?;
        if existed { permit?.protect_connection(&mut conn)?; }
        if existed {
            let signature: Option<String> = conn.query_row(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='preview_meta'",
                [],
                |r| r.get(0),
            ).optional().map_err(|e| e.to_string())?;
            if signature.is_none() {
                return Err("기존 egui DB 파일의 구조가 다릅니다. 자동 덮어쓰기를 중단했습니다.".into());
            }
            let stored: Option<String> = conn.query_row(
                "SELECT value FROM preview_meta WHERE key='signature'",
                [],
                |r| r.get(0),
            ).optional().map_err(|e| e.to_string())?;
            if stored.as_deref() != Some(SIGNATURE) {
                return Err("egui 전용 DB 식별자가 다릅니다. 자동 마이그레이션하지 않습니다.".into());
            }
        } else {
            let initialization = (|| {
                conn.execute_batch(
                "BEGIN IMMEDIATE;
                 CREATE TABLE preview_meta (
                     key TEXT PRIMARY KEY, value TEXT NOT NULL
                 );
                 CREATE TABLE catalog_snapshot (
                     id INTEGER PRIMARY KEY CHECK(id=1),
                     payload TEXT NOT NULL CHECK(json_valid(payload))
                 );
                 CREATE TABLE working_source (
                     id INTEGER PRIMARY KEY CHECK(id=1),
                     raw TEXT NOT NULL,
                     order_type TEXT NOT NULL DEFAULT 'AGENCY'
                       CHECK(order_type IN ('AGENCY','DEALER','RETAIL')),
                     revision INTEGER NOT NULL CHECK(revision >= 0),
                     active_id TEXT NOT NULL DEFAULT '',
                     drafts_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(drafts_json)),
                     updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );"
                ).map_err(|e| e.to_string())?;
                let full: Value = serde_json::from_str(
                    include_str!("../../crates/bando-data-access/resources/state-seed.json")
                ).map_err(|e| format!("내장 상품 시드가 손상되었습니다: {e}"))?;
                let catalog = json!({
                    "products": full["products"],
                    "aliases": full["aliases"],
                    "brands": full["brands"],
                });
                if !catalog["products"].is_array() || !catalog["aliases"].is_array() {
                    return Err("내장 상품 목록이 올바르지 않습니다.".into());
                }
                conn.execute(
                    "INSERT INTO preview_meta(key,value) VALUES('signature',?1)",
                    [SIGNATURE],
                ).map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO catalog_snapshot(id,payload) VALUES(1,?1)",
                    [catalog.to_string()],
                ).map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO working_source(id,raw,order_type,revision)
                     VALUES(1,'','AGENCY',0)",
                    [],
                ).map_err(|e| e.to_string())?;
                conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
                Ok::<_, String>(())
            })();
            if let Err(error) = initialization {
                let _ = conn.execute_batch("ROLLBACK;");
                drop(conn);
                // Only a file that did NOT exist before this initialization
                // can be discarded. Never remove an existing database.
                let _ = fs::remove_file(&store.path);
                return Err(error);
            }
        }
        // Private, append-only OCR verification corpus. Retain BOTH full
        // texts so false correction rules can be independently re-audited.
        // No screenshot, external upload, or runtime model training is stored.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS ocr_feedback (
                id TEXT PRIMARY KEY,
                order_id TEXT NOT NULL,
                original_text TEXT NOT NULL,
                corrected_text TEXT NOT NULL,
                changes_json TEXT NOT NULL CHECK(json_valid(changes_json)),
                layout_trace_json TEXT CHECK(layout_trace_json IS NULL
                    OR json_valid(layout_trace_json)),
                client_id TEXT,
                recorded_at TEXT NOT NULL DEFAULT
                    (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
                learning_used INTEGER NOT NULL DEFAULT 0,
                model_suggestion TEXT,
                initial_analysis_json TEXT CHECK(initial_analysis_json IS NULL
                    OR json_valid(initial_analysis_json)),
                corrected_analysis_json TEXT CHECK(corrected_analysis_json IS NULL
                    OR json_valid(corrected_analysis_json)),
                analysis_comparison_json TEXT CHECK(analysis_comparison_json IS NULL
                    OR json_valid(analysis_comparison_json)),
                analysis_status TEXT NOT NULL DEFAULT 'pending',
                analysis_error TEXT,
                analyzer_label TEXT,
                catalog_revision TEXT,
                analyzed_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_ocr_feedback_order
                ON ocr_feedback(order_id,recorded_at);"
        ).map_err(|e| format!("OCR 정정 이력 테이블 준비 실패: {e}"))?;
        // Immutable change records are committed in the SAME CAS transaction
        // as the corrected working reception. Deleting a draft does not erase
        // its previously accepted employee edit history.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS reception_edit_audit (
                id TEXT PRIMARY KEY,
                order_id TEXT NOT NULL,
                source_raw TEXT NOT NULL,
                initial_analysis_json TEXT NOT NULL CHECK(json_valid(initial_analysis_json)),
                before_rows_json TEXT NOT NULL CHECK(json_valid(before_rows_json)),
                after_rows_json TEXT NOT NULL CHECK(json_valid(after_rows_json)),
                recorded_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_reception_edit_audit_order
                ON reception_edit_audit(order_id,recorded_at,id);"
        ).map_err(|e|format!("수취인/품목 수정 감사 테이블 준비 실패: {e}"))?;
        ensure_reception_audit_context(&conn)?;
        ensure_folder_image_receipts(&conn)?;
        // Non-destructive migration of corpus rows already collected by
        // earlier 65th-session builds; NEVER drop original/corrected text.
        let mut stmt=conn.prepare("PRAGMA table_info(ocr_feedback)")
            .map_err(|e|e.to_string())?;
        let columns=stmt.query_map([],|row|row.get::<_,String>(1))
            .map_err(|e|e.to_string())?
            .collect::<Result<HashSet<_>,_>>().map_err(|e|e.to_string())?;
        drop(stmt);
        let additions=[
            ("layout_trace_json","TEXT"),
            ("client_id","TEXT"),
            ("learning_used","INTEGER NOT NULL DEFAULT 0"),
            ("model_suggestion","TEXT"),
            ("initial_analysis_json","TEXT"),
            ("corrected_analysis_json","TEXT"),
            ("analysis_comparison_json","TEXT"),
            ("analysis_status","TEXT NOT NULL DEFAULT 'pending'"),
            ("analysis_error","TEXT"),
            ("analyzer_label","TEXT"),
            ("catalog_revision","TEXT"),
            ("analyzed_at","TEXT"),
        ];
        for (name,definition) in additions {
            if !columns.contains(name) {
                conn.execute_batch(&format!(
                    "ALTER TABLE ocr_feedback ADD COLUMN {name} {definition}"
                )).map_err(|e|format!("OCR 학습 이력 확장 실패 ({name}): {e}"))?;
            }
        }
        // Form learning is always scoped to an explicitly confirmed client.
        // Index after the non-destructive client_id migration so older local
        // preview databases remain compatible.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_ocr_feedback_client_form
                ON ocr_feedback(client_id,recorded_at,id);"
        ).map_err(|e|format!("거래처별 OCR 양식 학습 인덱스 준비 실패: {e}"))?;
        // Incrementally backfill table-layout labels for legacy corpus rows.
        // Full OCR text stays byte-for-byte unchanged, so older employee
        // corrections remain useful when the experimental model evolves.
        // A bounded batch prevents a large old corpus from stalling startup.
        let mut pending_stmt=conn.prepare(
            "SELECT id,original_text,corrected_text FROM ocr_feedback
             WHERE layout_trace_json IS NULL
             ORDER BY recorded_at,id LIMIT 100"
        ).map_err(|e|e.to_string())?;
        let pending=pending_stmt.query_map([],|row|Ok((
            row.get::<_,String>(0)?,
            row.get::<_,String>(1)?,
            row.get::<_,String>(2)?,
        ))).map_err(|e|e.to_string())?
            .collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
        drop(pending_stmt);
        for (id,initial,corrected) in pending {
            let layout=layout_correction_trace(&initial,&corrected).to_string();
            conn.execute(
                "UPDATE ocr_feedback SET layout_trace_json=?2
                 WHERE id=?1 AND layout_trace_json IS NULL",
                params![id,layout],
            ).map_err(|e|format!("기존 OCR 줄바꿈 학습 이력 보강 실패: {e}"))?;
        }
        // Non-destructive migration of the isolated egui preview database.
        // Never touch Tauri operational tables or truncate an existing source.
        let mut stmt = conn.prepare("PRAGMA table_info(working_source)")
            .map_err(|e| e.to_string())?;
        let columns = stmt.query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
        drop(stmt);
        if !columns.iter().any(|name| name == "order_type") {
            conn.execute_batch(
                "ALTER TABLE working_source ADD COLUMN order_type TEXT
                 NOT NULL DEFAULT 'AGENCY'
                 CHECK(order_type IN ('AGENCY','DEALER','RETAIL'))"
            ).map_err(|e| format!("egui 접수 유형 마이그레이션 실패: {e}"))?;
        }
        if !columns.iter().any(|name| name == "active_id") {
            conn.execute_batch(
                "ALTER TABLE working_source ADD COLUMN active_id TEXT NOT NULL DEFAULT ''"
            ).map_err(|e| format!("egui 활성 접수 마이그레이션 실패: {e}"))?;
        }
        if !columns.iter().any(|name| name == "drafts_json") {
            conn.execute_batch(
                "ALTER TABLE working_source ADD COLUMN drafts_json TEXT NOT NULL DEFAULT '[]'"
            ).map_err(|e| format!("egui 접수 목록 마이그레이션 실패: {e}"))?;
        }
        // SQLite cannot alter a CHECK constraint. Rebuild only this private
        // singleton table atomically, retaining every column and value.
        let source_schema:String=conn.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='working_source'",
            [],|r|r.get(0)
        ).map_err(|e|e.to_string())?;
        if source_schema.contains("CHECK(order_type IN ('AGENCY','DEALER'))"){
            let next_schema=source_schema.replacen("CHECK(order_type IN ('AGENCY','DEALER'))",
                "CHECK(order_type IN ('AGENCY','DEALER','RETAIL'))",1);
            let next_schema=next_schema.replacen("working_source","working_source_retail_next",1);
            let migrate=(||->Result<(),String>{
                conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e|e.to_string())?;
                conn.execute_batch(&next_schema).map_err(|e|e.to_string())?;
                conn.execute_batch("INSERT INTO working_source_retail_next SELECT * FROM working_source;
                    DROP TABLE working_source;
                    ALTER TABLE working_source_retail_next RENAME TO working_source;
                    COMMIT;").map_err(|e|e.to_string())
            })();
            if let Err(error)=migrate{
                let _=conn.execute_batch("ROLLBACK;");
                return Err(format!("직접발송 접수 저장소 마이그레이션 실패: {error}"));
            }
        }
        // Preserve the fresh permission check formerly performed by reopening.
        crate::private_storage::protect_sqlite_files(&store.path)?;
        if !existed {
            drop(conn);
            let conn=if crate::license_access::allowed(){store.open_connection()?}
                else{store.open_read_connection()?};
            return Ok((store,conn));
        }
        Ok((store,conn))
    }

    fn open_read_connection(&self)->Result<Connection,String>{
        crate::private_storage::protect_sqlite_files(&self.path)?;
        let conn=Connection::open_with_flags(&self.path,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e|format!("egui 전용 SQLite 조회 오류: {e}"))?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        conn.execute_batch("PRAGMA query_only=ON;").map_err(|e|e.to_string())?;
        Ok(conn)
    }
    fn open_connection(&self) -> Result<Connection, String> {
        let permit=crate::license_access::permit()?;
        let mut conn=self.open_unchecked_new_connection()?;
        permit.protect_connection(&mut conn)?;
        Ok(conn)
    }
    // Only called by the guarded writer or an exclusive fresh bootstrap.
    fn open_unchecked_new_connection(&self)->Result<Connection,String>{
        crate::private_storage::protect_sqlite_files(&self.path)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        let conn = Connection::open_with_flags(&self.path, flags)
            .map_err(|e| format!("egui 전용 SQLite 접근 오류: {e}"))?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")
            .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    pub fn load_catalog(&self) -> Result<Value, String> {
        let conn = self.open_read_connection()?;
        Self::read_catalog(&conn)
    }
    pub(crate) fn read_catalog(conn:&Connection)->Result<Value,String>{
        let serialized: String = conn.query_row(
            "SELECT payload FROM catalog_snapshot WHERE id=1", [], |r| r.get(0)
        ).map_err(|e| format!("egui 카탈로그를 읽지 못했습니다: {e}"))?;
        let catalog: Value = serde_json::from_str(&serialized)
            .map_err(|e| format!("egui 카탈로그 JSON 오류: {e}"))?;
        if !catalog["products"].is_array()
            || !catalog["aliases"].is_array()
            || !catalog["brands"].is_array()
        {
            return Err("egui 상품, 별칭, 브랜드 데이터 형식이 올바르지 않습니다.".into());
        }
        Ok(catalog)
    }

    pub(crate) fn load_initialized_source()->Result<WorkingSource,String>{
        let (_,conn)=Self::initialize_open(Self::directory()?)?;
        Self::read_source(&conn)
    }

    #[cfg(test)]
    pub fn load_source(&self) -> Result<WorkingSource, String> {
        let conn = self.open_read_connection()?;
        Self::read_source(&conn)
    }

    pub(crate) fn read_source(conn:&Connection)->Result<WorkingSource,String>{
        let query=|sql:&str|conn.query_row(sql,[],|r|Ok((
            r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,
            r.get::<_,String>(3)?,r.get::<_,String>(4)?)));
        let result=query("SELECT raw,order_type,revision,active_id,drafts_json FROM working_source WHERE id=1");
        let (raw, order_type, rev, active, encoded)=match result{
            Ok(row)=>row,
            Err(original) if !crate::license_access::allowed()=>{
                // The old schema migration adds exactly these three defaults.
                // Read them virtually until registration permits the migration;
                // never create a blank replacement for a real legacy draft.
                let mut stmt=conn.prepare("PRAGMA table_info(working_source)").map_err(|e|e.to_string())?;
                let cols=stmt.query_map([],|r|r.get::<_,String>(1)).map_err(|e|e.to_string())?
                    .collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
                let has=|name:&str|cols.iter().any(|col|col==name);
                if !["id","raw","revision"].iter().all(|name|has(name))||
                    ["order_type","active_id","drafts_json"].iter().all(|name|has(name)){
                    return Err(format!("egui 접수 원문을 복원하지 못했습니다: {original}"));
                }
                let kind=if has("order_type"){"order_type"}else{"'AGENCY'"};
                let active=if has("active_id"){"active_id"}else{"''"};
                let drafts=if has("drafts_json"){"drafts_json"}else{"'[]'"};
                query(&format!("SELECT raw,{kind},revision,{active},{drafts} FROM working_source WHERE id=1"))
                    .map_err(|e|format!("egui 접수 원문을 복원하지 못했습니다: {e}"))?
            }
            Err(e)=>return Err(format!("egui 접수 원문을 복원하지 못했습니다: {e}")),
        };
        if !matches!(order_type.as_str(), "AGENCY" | "DEALER" | "RETAIL") {
            return Err("egui 저장된 접수 유형이 잘못되었습니다.".into());
        }
        let revision = u64::try_from(rev)
            .map_err(|_| "egui 저장 revision이 잘못되었습니다.".to_owned())?;
        let values: Value = serde_json::from_str(&encoded)
            .map_err(|e| format!("egui 접수 목록 형식 오류: {e}"))?;
        let rows = values.as_array()
            .ok_or("egui 접수 목록은 JSON 배열이어야 합니다.")?;
        let mut drafts = Vec::with_capacity(rows.len());
        for row in rows {
            let id = row.get("id").and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or("저장된 접수 ID가 잘못되었습니다.")?;
            let source = row.get("raw").and_then(Value::as_str)
                .ok_or("저장된 접수 원문이 잘못되었습니다.")?;
            let kind = row.get("orderType").and_then(Value::as_str)
                .ok_or("저장된 접수 유형이 잘못되었습니다.")?;
            if !matches!(kind, "AGENCY" | "DEALER" | "RETAIL") {
                return Err("저장된 접수 유형이 잘못되었습니다.".into());
            }
            let analysis_raw = row.get("analysisRaw").and_then(Value::as_str)
                .map(str::to_owned);
            let analysis_evidence = row.get("analysisEvidence")
                .filter(|value| !value.is_null()).cloned();
            let client_match = row.get("clientMatch")
                .filter(|value| !value.is_null()).cloned();
            drafts.push(WorkingReception {
                id: id.to_owned(), raw: source.to_owned(), order_type: kind.to_owned(),
                source_input_method: row.get("sourceInputMethod").and_then(Value::as_str).map(str::to_owned),
                last_input_method: row.get("lastInputMethod").and_then(Value::as_str).map(str::to_owned),
                analysis_raw, analysis_evidence,
                analysis_view: row.get("analysisView").filter(|v|!v.is_null()).cloned(),
                client_match,
                chat_handle: row.get("chatHandle").and_then(Value::as_str).map(str::to_owned),
                chat_title: row.get("chatTitle").and_then(Value::as_str).map(str::to_owned),
                client_id: row.get("clientId").and_then(Value::as_str).map(str::to_owned),
                client_selection: row.get("clientSelection").and_then(Value::as_str).map(str::to_owned),
                business_id:row.get("businessId").and_then(Value::as_str).map(str::to_owned),
                sales_channel_id:row.get("salesChannelId").and_then(Value::as_str).map(str::to_owned),
                pricing_preview: row.get("pricingPreview").filter(|v| !v.is_null()).cloned(),
                working_version: row.get("workingVersion").and_then(Value::as_u64),
                working_synced: row.get("workingSynced").and_then(Value::as_bool).unwrap_or(false),
                manual_model: row.get("manualModel").filter(|v|!v.is_null()).cloned(),
                folder_image_key:row.get("folderImageKey").and_then(Value::as_str).map(str::to_owned),
                edit_history: row.get("editHistory").and_then(Value::as_array)
                    .cloned().unwrap_or_default(),
            });
        }
        // Preserve a previous single-source editing session without changing
        // its SQLite row. A subsequent explicit edit migrates it atomically.
        if drafts.is_empty() && !raw.is_empty() {
            drafts.push(WorkingReception {
                id: "legacy-working-source".into(),
                raw: raw.clone(), order_type: order_type.clone(),
                source_input_method: None, last_input_method: None,
                analysis_raw: None, analysis_evidence: None, analysis_view:None,
                client_match: None,
                chat_handle: None, chat_title: None,
                client_id: None, client_selection: None, business_id:None,sales_channel_id:None, pricing_preview: None,
                working_version: None, working_synced: false, manual_model: None,
                folder_image_key:None,edit_history: Vec::new(),
            });
        }
        let active_id = if !active.is_empty() {
            Some(active)
        } else {
            drafts.first().map(|item| item.id.clone())
        };
        let mut result = WorkingSource { raw, order_type, revision, active_id, drafts };
        let draft_bytes = validate_source(&result)?;
        let quotes = cacheable_quotes(&result,draft_bytes);
        for (draft, quote) in result.drafts.iter_mut().zip(quotes) {
            draft.pricing_preview = quote;
            draft.working_synced &= draft.pricing_preview.is_some();
        }
        Ok(result)
    }

    /// This receipt is independent of the inbox file and survives draft removal.
    pub(crate) fn existing_image_connection()->Result<Connection,String>{
        Self::open_existing_image_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)
    }

    pub(crate) fn existing_image_read_connection()->Result<Connection,String>{
        Self::open_existing_image_connection(OpenFlags::SQLITE_OPEN_READ_ONLY)
    }

    fn open_existing_image_connection(flags:OpenFlags)->Result<Connection,String>{
        let permit=if flags==OpenFlags::SQLITE_OPEN_READ_WRITE{
            Some(crate::license_access::permit()?)
        }else{None};
        let directory=Self::directory()?;
        if !directory.is_dir(){return Err("기존 접수 및 학습 DB 저장 폴더 누락".into())}
        let base=crate::private_storage::private_directory(&directory)?;
        let path=base.join("egui-preview.sqlite3");
        crate::private_storage::protect_sqlite_files(&path)?;
        if flags==OpenFlags::SQLITE_OPEN_READ_WRITE{verify_preview_identity(&path)?;}
        let mut conn=Connection::open_with_flags(&path,flags)
            .map_err(|_|"기존 접수 및 학습 DB 연결 실패")?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        if flags==OpenFlags::SQLITE_OPEN_READ_ONLY{
            conn.execute_batch("PRAGMA query_only=ON;").map_err(|e|e.to_string())?;
            let signature:String=conn.query_row("SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0))
                .map_err(|_|"기존 egui 전용 DB 식별자 확인 실패")?;
            if signature!=SIGNATURE{return Err("egui 전용 DB 식별자가 다릅니다.".into())}
        }
        if let Some(permit)=permit{permit.protect_connection(&mut conn)?;}
        Ok(conn)
    }

    pub(crate) fn owns_folder_image(conn:&Connection,key:&str,id:&str)->Result<bool,String>{
        conn.query_row("SELECT EXISTS(SELECT 1 FROM folder_image_receipts WHERE image_key=?1 AND order_id=?2)",
            params![key,id],|row|row.get(0)).map_err(|e|e.to_string())
    }

    pub(crate) fn pending_image_stages(conn:&Connection)->Result<Vec<Value>,String>{
        let mut stmt=conn.prepare("SELECT value FROM preview_meta WHERE key LIKE 'image-stage:%'").map_err(|e|e.to_string())?;
        let rows=stmt.query_map([],|r|r.get::<_,String>(0)).map_err(|e|e.to_string())?;
        rows.map(|row|serde_json::from_str(&row.map_err(|e|e.to_string())?).map_err(|e|e.to_string())).collect()
    }

    pub(crate) fn pending_image_returns(conn:&Connection)->Result<Vec<(String,String)>,String>{
        let mut stmt=conn.prepare("SELECT substr(key,14),value FROM preview_meta WHERE key LIKE 'image-return:%'").map_err(|e|e.to_string())?;
        let rows=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(|e|e.to_string())?;
        rows.map(|row|row.map_err(|e|e.to_string())).collect()
    }

    pub(crate) fn pending_image_stages_for(conn:&Connection,ids:&[&str])->Result<Vec<Value>,String>{
        if ids.is_empty(){return Ok(Vec::new())}
        let ids=serde_json::to_string(ids).map_err(|e|e.to_string())?;
        let mut stmt=conn.prepare("SELECT value FROM preview_meta WHERE key IN
            (SELECT 'image-stage:'||value FROM json_each(?1))").map_err(|e|e.to_string())?;
        let rows=stmt.query_map([ids],|r|r.get::<_,String>(0)).map_err(|e|e.to_string())?;
        rows.map(|row|serde_json::from_str(&row.map_err(|e|e.to_string())?).map_err(|e|e.to_string())).collect()
    }

    pub(crate) fn pending_image_stage(conn:&Connection,id:&str)->Result<Option<Value>,String>{
        let raw:Option<String>=conn.query_row("SELECT value FROM preview_meta WHERE key=?1",
            [format!("image-stage:{id}")],|r|r.get(0)).optional().map_err(|e|e.to_string())?;
        raw.map(|s|serde_json::from_str(&s).map_err(|e|e.to_string())).transpose()
    }

    pub(crate) fn pending_image_return(conn:&Connection,key:&str,id:&str)->Result<bool,String>{
        conn.query_row("SELECT EXISTS(SELECT 1 FROM preview_meta WHERE key=?1 AND value=?2)",
            params![format!("image-return:{id}"),key],|row|row.get(0)).map_err(|e|e.to_string())
    }

    pub(crate) fn folder_image_returned(conn:&Connection,key:&str,id:&str)->Result<bool,String>{
        conn.query_row("SELECT EXISTS(SELECT 1 FROM preview_meta WHERE key=?1 AND value=?2)",
            params![format!("image-returned:{id}"),key],|row|row.get(0)).map_err(|e|e.to_string())
    }

    pub(crate) fn release_returned_image(conn:&mut Connection,key:&str,id:&str)->Result<(),String>{
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e|e.to_string())?;
        if Self::read_source(&tx)?.drafts.iter().any(|row|row.id==id){
            return Err("발주서가 아직 접수 목록에 있습니다.".into())
        }
        if Self::folder_image_returned(&tx,key,id)?{return Ok(())}
        if !Self::pending_image_return(&tx,key,id)? || !Self::owns_folder_image(&tx,key,id)?{
            return Err("이미지 반환 소유권을 확인하지 못했습니다.".into())
        }
        let changed=tx.execute("INSERT OR IGNORE INTO preview_meta(key,value) VALUES(?1,?2)",
            params![format!("image-returned:{id}"),key]).map_err(|e|e.to_string())?;
        if changed!=1{return Err("기존 이미지 반환 기록 충돌".into())}
        tx.execute("DELETE FROM folder_image_receipts WHERE image_key=?1 AND order_id=?2",
            params![key,id]).map_err(|e|e.to_string())?;
        tx.execute("DELETE FROM preview_meta WHERE key=?1 AND value=?2",
            params![format!("image-return:{id}"),key]).map_err(|e|e.to_string())?;
        Self::complete_image_stage(&tx,id,key)?;
        tx.commit().map_err(|e|e.to_string())
    }

    pub(crate) fn complete_image_stage(conn:&Connection,id:&str,key:&str)->Result<(),String>{
        conn.execute("DELETE FROM preview_meta WHERE key=?1 AND json_extract(value,'$.imageKey')=?2",
            params![format!("image-stage:{id}"),key]).map_err(|e|e.to_string())?;
        Ok(())
    }

    pub(crate) fn folder_image_accepted(&self,key:&str)->Result<bool,String>{
        let conn=self.open_read_connection()?;
        conn.query_row("SELECT EXISTS(SELECT 1 FROM folder_image_receipts WHERE image_key=?1)",[key],|row|row.get(0))
            .map_err(|e|e.to_string())
    }

    /// Atomically persist the complete unconfirmed reception workspace.
    /// This never changes the Tauri ledger or marks a receipt confirmed.
    pub(crate) fn save_initialized_source(source:&WorkingSource,deleted:Option<&str>,
        images:&[(String,crate::folder_image_inbox::Candidate)])->Result<u64,String>{
        crate::license_access::permit()?;
        let _directory_admission=Self::directory_admission()?;
        let (_,conn)=Self::initialize_open(Self::directory()?)?;
        let prior=Self::read_source(&conn)?;
        // For stale writers preserve the existing CAS conflict. Only new or
        // changed explicit references need a current directory lookup; old
        // restored receipts are not silently removed or rewritten.
        if prior.revision==source.revision{
            let changed:Vec<_>=source.drafts.iter().filter(|row|row.has_explicit_sales_selection()&&
                prior.drafts.iter().find(|old|old.id==row.id).is_none_or(|old|
                    old.business_id!=row.business_id||old.sales_channel_id!=row.sales_channel_id)).collect();
            if !changed.is_empty(){
                let current=crate::settings_store::load()?;
                let settings=&current["settings"];
                let active=|key:&str,id:&str|settings[key].as_array().into_iter().flatten()
                    .find(|row|row["id"].as_str()==Some(id)&&row["active"]!=false);
                for row in changed{
                    let business=row.business_id.as_deref().filter(|id|!id.is_empty());
                    let channel=row.sales_channel_id.as_deref().filter(|id|!id.is_empty());
                    if business.is_some_and(|id|active("businessProfiles",id).is_none()){
                        return Err(DIRECTORY_SELECTION_CHANGED.into());
                    }
                    if let Some(id)=channel{
                        let ch=active("salesChannels",id).ok_or(DIRECTORY_SELECTION_CHANGED)?;
                        if business.is_some_and(|bid|ch["businessId"].as_str().is_some_and(|owner|!owner.is_empty()&&owner!=bid)){
                            return Err(DIRECTORY_SELECTION_CHANGED.into());
                        }
                    }
                }
            }
        }
        Self::save_source_using(source,deleted,images,||Ok(conn))
    }

    #[cfg(test)]
    pub fn save_source(&self, source: &WorkingSource) -> Result<u64, String> {
        self.save_source_with_images(source,None,&[])
    }

    #[cfg(test)]
    pub(crate) fn save_source_with_images(&self,source:&WorkingSource,deleted:Option<&str>,
        images:&[(String,crate::folder_image_inbox::Candidate)])->Result<u64,String>{
        Self::save_source_using(source,deleted,images,||self.open_connection())
    }

    fn save_source_using(source:&WorkingSource,deleted:Option<&str>,
        images:&[(String,crate::folder_image_inbox::Candidate)],
        open:impl FnOnce()->Result<Connection,String>)->Result<u64,String>{
        let draft_bytes = validate_source(source)?;
        if deleted.is_some_and(|id|source.drafts.iter().any(|row|row.id==id)){
            return Err("삭제 대상 발주서가 저장 목록에 남아 있습니다.".into())
        }
        let expected = i64::try_from(source.revision)
            .map_err(|_| "egui 접수 저장 revision 범위를 초과했습니다.".to_owned())?;
        let next = expected.checked_add(1).ok_or("egui 접수 revision 한도 초과")?;
        let quotes = cacheable_quotes(source,draft_bytes);
        let payload = Value::Array(source.drafts.iter().zip(quotes).map(|(item, quote)| json!({
            "id": item.id,
            "raw": item.raw,
            "orderType": item.order_type,
            "sourceInputMethod": item.source_input_method,
            "lastInputMethod": item.last_input_method,
            "analysisRaw": item.analysis_raw,
            "analysisEvidence": item.analysis_evidence,
            "analysisView": item.analysis_view,
            "clientMatch": item.client_match,
            "chatHandle": item.chat_handle,
            "chatTitle": item.chat_title,
            "clientId": item.client_id,
            "clientSelection": item.client_selection,
            "businessId":item.business_id,"salesChannelId":item.sales_channel_id,
            "pricingPreview": quote,
            "workingVersion": item.working_version,
            "workingSynced": item.working_synced && quote.is_some(),
            "manualModel": item.manual_model,
            "editHistory": item.edit_history,
            "folderImageKey": item.folder_image_key,
        })).collect());
        let encoded = payload.to_string();
        let mut conn = open()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let affected = tx.execute(
            "UPDATE working_source SET raw=?1,order_type=?2,revision=?3,
             active_id=?4,drafts_json=?5,updated_at=CURRENT_TIMESTAMP
             WHERE id=1 AND revision=?6",
            params![
                source.raw, source.order_type, next,
                source.active_id.as_deref().unwrap_or(""), encoded, expected
            ],
        ).map_err(|e| format!("egui 접수 목록 저장 실패: {e}"))?;
        if affected != 1 {
            return Err("다른 egui 창에서 원문이 변경됐습니다. 저장을 덮어쓰지 않았습니다.".into());
        }
        // Commit local image intentions with the exact source CAS. No file
        // movement, operating DB access or archive lock in this transaction.
        if let Some(id)=deleted{
            tx.execute("INSERT OR IGNORE INTO preview_meta(key,value)
                SELECT ?1,image_key FROM folder_image_receipts WHERE order_id=?2",
                params![format!("image-return:{id}"),id]).map_err(|e|e.to_string())?;
        }
        for (id,image) in images{
            if !source.drafts.iter().any(|row|row.id==*id&&row.folder_image_key.as_deref()==Some(image.key.as_str())){
                return Err("발주 이미지와 저장 대상이 일치하지 않습니다.".into())
            }
            let key=format!("image-stage:{id}");
            let intent=json!({"orderId":id,"imageKey":image.key,"inbox":image.inbox(),
                "sourcePath":image.source_path(),"day":chrono::Local::now().format("%Y-%m-%d").to_string()});
            tx.execute("INSERT OR IGNORE INTO preview_meta(key,value) VALUES(?1,?2)",
                params![key,intent.to_string()]).map_err(|e|e.to_string())?;
            let saved:String=tx.query_row("SELECT value FROM preview_meta WHERE key=?1",[&key],|r|r.get(0))
                .map_err(|e|e.to_string())?;
            let saved:Value=serde_json::from_str(&saved).map_err(|_|"기존 이미지 작업 기록 형식 오류")?;
            if ["orderId","imageKey","inbox","sourcePath"].iter().any(|field|saved[*field]!=intent[*field]){
                return Err("기존 이미지 작업 기록과 충돌합니다.".into())
            }
        }
        // Only audit snapshots submitted with a successful source CAS may
        // become durable. INSERT OR IGNORE makes retry/coalescing idempotent.
        // A saved audit is never deleted when an employee deletes the draft.
        for receipt in &source.drafts {
            if let Some(key)=receipt.folder_image_key.as_deref().filter(|_|!receipt.raw.trim().is_empty()){
                ensure_folder_image_receipts(&tx)?;
                tx.execute("INSERT OR IGNORE INTO folder_image_receipts(image_key,order_id) VALUES (?1,?2)",
                    params![key,receipt.id]).map_err(|e|e.to_string())?;
                let owner:String=tx.query_row("SELECT order_id FROM folder_image_receipts WHERE image_key=?1",
                    [key],|row|row.get(0)).map_err(|e|e.to_string())?;
                if owner!=receipt.id{return Err("이미 접수된 이미지입니다. 기존 접수 내역을 확인하세요.".into());}
            }
            for event in &receipt.edit_history {
                tx.execute(
                    "INSERT OR IGNORE INTO reception_edit_audit
                     (id,order_id,source_raw,initial_analysis_json,
                      before_rows_json,after_rows_json,recorded_at,context_json)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        event["id"].as_str().unwrap_or(""),
                        receipt.id.as_str(),
                        event["sourceRaw"].as_str().unwrap_or(""),
                        event["initialAnalysis"].to_string(),
                        event["beforeRows"].to_string(),
                        event["afterRows"].to_string(),
                        event["at"].as_str().unwrap_or(""),
                        event.get("context").filter(|v|!v.is_null()).map(Value::to_string)
                    ],
                ).map_err(|e|format!("수취인/품목 수정 감사 이력 저장 실패: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("egui 접수 목록 저장 확정 실패: {e}"))?;
        Ok(next as u64)
    }

    /// Commit approved OCR comparisons only AFTER the reception source was
    /// successfully persisted. A stable UUID makes worker retries idempotent.
    pub fn append_ocr_feedback(samples: &[OcrFeedback]) -> Result<(), String> {
        if samples.is_empty() {return Ok(());}
        let store = Self::initialize()?;
        let mut conn = store.open_connection()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for sample in samples {
            if sample.id.trim().is_empty() || sample.order_id.trim().is_empty() ||
                sample.original_text.trim().is_empty() ||
                sample.corrected_text.trim().is_empty() ||
                sample.original_text.chars().count()>20_000 ||
                sample.corrected_text.chars().count()>20_000 {
                return Err("OCR 학습용 원문과 정정문 자료가 유효하지 않습니다.".into());
            }
            let changes=correction_changes(
                &sample.original_text,&sample.corrected_text
            ).to_string();
            let layout_trace=layout_correction_trace(
                &sample.original_text,&sample.corrected_text
            ).to_string();
            tx.execute(
                "INSERT OR IGNORE INTO ocr_feedback
                 (id,order_id,original_text,corrected_text,changes_json,
                  layout_trace_json,client_id,learning_used,model_suggestion)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![sample.id,sample.order_id,sample.original_text,
                    sample.corrected_text,changes,layout_trace,
                    sample.client_id,i64::from(sample.learning_used),
                    sample.model_suggestion],
            ).map_err(|e| format!("OCR 정정 이력 저장 실패: {e}"))?;
        }
        tx.commit().map_err(|e| format!("OCR 정정 이력 확정 실패: {e}"))
    }

    /// Enrich existing OCR pairs after a staff member explicitly assigns
    /// the dealer. The record may predate client selection; do not guess
    /// its origin from OCR text or an unconfirmed client suggestion.
    pub fn bind_verified_ocr_clients(source:&WorkingSource)->Result<(),String>{
        let verified=source.drafts.iter().filter_map(|row|{
            if row.client_selection.as_deref()!=Some("MANUAL"){
                return None;
            }
            Some((row.id.as_str(),row.client_id.as_deref()?))
        }).collect::<Vec<_>>();
        if verified.is_empty(){return Ok(());}
        let store=Self::initialize()?;
        let mut conn=store.open_connection()?;
        let tx=conn.transaction().map_err(|e|e.to_string())?;
        for (receipt_id,client_id) in verified{
            tx.execute("UPDATE ocr_feedback SET client_id=?2 WHERE order_id=?1",
                params![receipt_id,client_id])
                .map_err(|e|format!("OCR 양식 거래처 연결 실패: {e}"))?;
        }
        tx.commit().map_err(|e|e.to_string())
    }

    /// Candidate examples for the optional local pattern learner. Samples
    /// accepted unchanged from a model proposal are excluded so predictions
    /// cannot reinforce themselves as independent employee corrections.
    pub fn list_ocr_feedback(limit: usize) -> Result<Vec<(String,String,String,String)>,String> {
        let store=Self::initialize()?;
        let conn=store.open_read_connection()?;
        let mut stmt=conn.prepare(
            "SELECT id,order_id,original_text,corrected_text
             FROM ocr_feedback
             WHERE learning_used=0 OR model_suggestion IS NULL
                 OR corrected_text<>model_suggestion
             ORDER BY recorded_at DESC,id DESC LIMIT ?1"
        ).map_err(|e|e.to_string())?;
        let rows=stmt.query_map([limit.min(1000) as i64],|row|Ok((
            row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?
        ))).map_err(|e|e.to_string())?;
        rows.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())
    }

    /// Retrieve ONLY a confirmed client's form examples. A global LIMIT
    /// would starve infrequent clients when the shared OCR corpus grows.
    /// Unverified dealer associations and predictions accepted without an
    /// independent human correction cannot teach that client's layout.
    pub fn list_ocr_layout_examples_for_client(
        client_id:&str,limit:usize
    )->Result<Vec<OcrLayoutExample>,String>{
        if client_id.trim().is_empty(){return Ok(Vec::new());}
        let store=Self::initialize()?;
        let conn=store.open_read_connection()?;
        let mut stmt=conn.prepare(
            "SELECT order_id,client_id,original_text,corrected_text
             FROM ocr_feedback
             WHERE client_id=?1
               AND (learning_used=0 OR model_suggestion IS NULL
                 OR corrected_text<>model_suggestion)
               AND layout_trace_json IS NOT NULL
             ORDER BY recorded_at DESC,id DESC LIMIT ?2"
        ).map_err(|e|e.to_string())?;
        let rows=stmt.query_map(
            params![client_id,limit.min(1000) as i64],
            |row|Ok(OcrLayoutExample{
                order_id:row.get(0)?,
                client_id:row.get(1)?,
                original_text:row.get(2)?,
                corrected_text:row.get(3)?,
            })
        ).map_err(|e|e.to_string())?;
        rows.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())
    }

    /// Store BOTH Rust-order-analysis snapshots and their structured
    /// difference. A future engine version can re-run either original text.
    /// This local artifact is independent from the employee's approved order.
    pub fn store_ocr_analysis(
        id:&str,initial:&Value,corrected:&Value,catalog_revision:Option<String>
    )->Result<(),String>{
        let store=Self::initialize()?;
        let conn=store.open_connection()?;
        let diff=compare_ocr_analyses(initial,corrected);
        conn.execute(
            "UPDATE ocr_feedback SET initial_analysis_json=?2,
             corrected_analysis_json=?3,analysis_comparison_json=?4,
             analysis_status='complete',analysis_error=NULL,
             analyzer_label='rust.analyze_order',
             catalog_revision=?5,
             analyzed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE id=?1",
            params![id,initial.to_string(),corrected.to_string(),
                diff.to_string(),catalog_revision],
        ).map_err(|e|format!("OCR 양쪽 분석 결과 저장 실패: {e}"))?;
        Ok(())
    }

    /// Preserve full originals even when analysis cannot run. Failures
    /// are visible to future reprocessing; reception stays unaffected.
    pub fn fail_ocr_analysis(id:&str,error:&str)->Result<(),String>{
        let store=Self::initialize()?;
        let conn=store.open_connection()?;
        conn.execute(
            "UPDATE ocr_feedback SET analysis_status='failed',
             analysis_error=?2,analyzer_label='rust.analyze_order',
             analyzed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE id=?1",
            params![id,error.chars().take(1000).collect::<String>()],
        ).map_err(|e|format!("OCR 분석 실패 이력 저장 실패: {e}"))?;
        Ok(())
    }

    // Read the existing isolated audit DB without initializing or migrating it.
    pub(crate) fn read_reception_audit_page(query:&Value)->Result<Value,String>{
        query_reception_audit_page(&Self::audit_read_connection()?,query).map_err(String::from)
    }
    pub(crate) fn audit_read_connection()->Result<Connection,String>{
        let directory=Self::directory()?;
        if !directory.is_dir(){return Err("기존 접수 및 학습 DB 저장 폴더 누락".into())}
        let directory=crate::private_storage::private_directory(&directory)?;
        let path=directory.join("egui-preview.sqlite3");
        crate::private_storage::protect_sqlite_files(&path)?;
        let conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e|format!("정정 이력 읽기 실패: {e}"))?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        let signature:String=conn.query_row(
            "SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0))
            .map_err(|e|e.to_string())?;
        if signature!=SIGNATURE{return Err("egui 전용 DB 식별자가 다릅니다.".into());}
        Ok(conn)
    }

    // Read the original confirmation and audit manifest through the same
    // source projection as the ledger. No new source or catalog storage.
    pub(crate) fn learning_source_candidates(state:&Value,pattern:&Value,
        scope:Option<&std::collections::BTreeSet<Option<String>>>)->Vec<Value>{
        let scoped=scope.filter(|scope|!scope.contains(&None));
        let mut ids=Vec::new();
        let mut included=HashSet::new();
        for order in state["orders"].as_array().into_iter().flatten().filter(|order|
            order["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
                ["documentStructure"]["pattern"]==*pattern){
            if let Some(id)=order["id"].as_str(){
                ids.push(id);
                if scoped.is_some_and(|scope|fit_scope_contains(scope,crate::gateway::fit_snapshot_client_id(order))){
                    included.insert(id);
                }
            }
        }
        // Retain all occurrences of a selected ID; do not hide duplicate
        // sources from the existing native verification.
        if scoped.is_some(){ids.retain(|id|included.contains(id));}
        learning_inputs(state,&ids).into_iter().filter(|input|input["learningActive"]==true).collect()
    }
    pub(crate) fn read_learning_sources(conn:&Connection,sources:&mut [Value],isolate:bool)
        ->Result<std::collections::BTreeSet<Option<String>>,String>{
        let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
        let mut failed=std::collections::BTreeSet::new();
        for input in sources{
            let context=&input["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"];
            if context["catalogInputDigest"].as_str().is_some_and(|s|s.len()==64)&&
                context["analysisAt"].as_str().is_some(){
                match attach_learning_audit(&tx,input){
                    Ok(())=>{},
                    Err(LearningError::Evidence(_)) if isolate=>{
                        failed.insert(crate::gateway::fit_snapshot_client_id(input).map(str::to_owned));
                        // An unavailable audit is not a verified empty history.
                        input["recognitionAuditEvents"]=Value::Null;
                    },
                    Err(error)=>return Err(error.into()),
                }
            }
        }
        tx.commit().map_err(|e|e.to_string())?;
        Ok(failed)
    }


    // OS ownership ends when the handle closes, including process exit.
    // Only the background consumer waits here; no SQLite transaction or
    // foreground learning lock is held. Never unlink a live lock file.
    fn fit_review_lock(path:&Path)->Result<fs::File,String>{
        match fs::symlink_metadata(path){
            Ok(_)=>crate::private_storage::protect_file(path)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.to_string()),
        }
        let file=fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(path).map_err(|e|e.to_string())?;
        crate::private_storage::protect_file(path)?;
        file.lock().map_err(|e|e.to_string())?;
        Ok(file)
    }
    pub(crate) fn consumed_fit_holdouts(conn:&Connection,scope:&str)
        ->Result<std::collections::BTreeSet<String>,String>{
        recognition_learning_store::consumed_holdouts(conn,scope)
    }
    pub(crate) fn pending_fit_reviews()->Result<(Connection,PathBuf,String,fs::File,Vec<(String,i64)>),String>{
        let (conn,business,scope)=Self::learning_connection()?;
        let lock=Self::fit_review_lock(&Self::directory()?.join(format!("recognition-fit-{scope}.lock")))?;
        recognition_learning_store::prepare(&conn)?;
        let pending=recognition_learning_store::pending_fit_reviews(&conn,&scope)?;
        Ok((conn,business,scope,lock,pending))
    }
    // Read the current approved record of each applicable context, not the
    // diagnostic. No record means no extra source/audit projection.
    pub(crate) fn stored_type_profiles(pattern:&Value,client:Option<&str>,review:bool)
        ->Result<Vec<crate::gateway::StoredTypePolicy>,String>{
        // No stored JSON, even a syntactically valid row, establishes
        // separate operational permission. No database read in the
        // ordinary analysis path until the real authority exists.
        let Some(_authority)=operational_approval_authority()else{return Ok(Vec::new());};
        let business=crate::business_state::authorized_business_write_path()?.canonicalize()
            .map_err(|_|"업무 DB 식별 실패")?;
        let scope=learning_scope(&business);
        let conn=Self::audit_read_connection()?;
        let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
        let clients=if review&&client.is_none(){
            recognition_learning_store::approved_client_ids(&tx,&scope,pattern)?
        }else{client.into_iter().map(str::to_owned).collect()};
        let mut records=Vec::new();
        for c in clients.iter().map(|id|Some(id.as_str())).chain(std::iter::once(None)){
            let key=json!({"pattern":pattern,"task":"type","feature":null,"client":c}).to_string();
            match recognition_learning_store::approved_slots(&tx,&scope,&key){
                Ok(Some(slots))=>records.push((key,slots)),
                Ok(None)=>{},
                Err(e)=>{if review{return Err(e);}}
            }
        }
        if records.is_empty(){return Ok(Vec::new());}
        let state=crate::business_state::load()?;
        let revision=state["revision"].as_u64().ok_or("승인 원본 개정 누락")?;
        let mut profiles=Vec::new();
        for (key,slots) in records{
            match select_live_approval(&tx,&scope,&key,slots,&state){
                Ok(Some((_,policy)))=>profiles.push(policy),
                Ok(None)=>{},
                Err(e)=>{if review{return Err(e);}}
            }
        }
        tx.commit().map_err(|e|e.to_string())?;
        if crate::business_state::authorized_business_write_path()?.canonicalize()
            .map_err(|_|"승인 원본 DB 식별 실패")?!=business{
                if review{return Err("현재 승인 DB 변경".into());}
                return Ok(Vec::new());
            }
        let source=Connection::open_with_flags(business,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e|e.to_string())?;
        let current:u64=source.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
            [],|r|r.get(0)).map_err(|e|e.to_string())?;
        if revision!=current{
            if review{return Err("현재 승인 원본 변경".into());}
            return Ok(Vec::new());
        }
        Ok(profiles)
    }
    pub(crate) fn fit_source_version(conn:&Connection)->Result<i64,String>{
        conn.query_row("PRAGMA data_version",[],|r|r.get(0)).map_err(|e|e.to_string())
    }
    fn learning_connection()->Result<(Connection,PathBuf,String),String>{
        Self::learning_connection_with_permit(crate::license_access::permit()?)
    }
    fn learning_connection_with_permit(permit:crate::license_access::WritePermit)
        ->Result<(Connection,PathBuf,String),String>{
        permit.validate()?;
        let business=crate::business_state::authorized_business_write_path()?.canonicalize()
            .map_err(|_|"업무 DB 식별 실패")?;
        let scope=learning_scope(&business);
        let directory=Self::directory()?;
        if !directory.is_dir(){return Err("기존 접수 및 학습 DB 저장 폴더 누락".into())}
        let directory=crate::private_storage::private_directory(&directory)?;
        let path=directory.join("egui-preview.sqlite3");
        crate::private_storage::protect_sqlite_files(&path)?;
        let mut conn=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_|"기존 정정 이력 DB 연결 실패")?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        conn.execute_batch("PRAGMA foreign_keys=ON").map_err(|e|e.to_string())?;
        let signature:String=conn.query_row("SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0))
            .map_err(|e|e.to_string())?;
        if signature!=SIGNATURE{return Err("egui 전용 DB 식별자가 다릅니다.".into());}
        permit.protect_connection(&mut conn)?;
        Ok((conn,business,scope))
    }

    // Reuse the isolated audit DB and the old transactional delta ledger.
    // A confirmed order never depends on derived learning storage success.
    // Mark pending before computing; preserve the prior sealed contribution.
    // Its replacement is one delta transaction; pending facts are not eligible.
    pub(crate) fn synchronize_learning(state:&Value,ids:&[String],approval_ids:&[String],
        summarize:impl Fn(&Value,bool)->Result<(Value,Option<Value>),String>)->Result<(),String>{
        if ids.is_empty()&&approval_ids.is_empty(){return Ok(());}
        let _guard=LEARNING_SERIAL.lock().map_err(|_|"학습 갱신 잠금 오류")?;
        let (mut conn,business,scope)=Self::learning_connection()?;
        recognition_learning_store::prepare(&conn)?;
        let tx=conn.transaction().map_err(|e|e.to_string())?;
        for id in ids{recognition_learning_store::mark_pending(&tx,&scope,id)?;}
        tx.commit().map_err(|e|e.to_string())?;
        let mut deferred=0usize;
        let audit_version=Self::fit_source_version(&conn)?;
        // The pending marker is durable before optional approval work.
        let references={
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            let result=recognition_learning_store::approval_references(&tx,&scope,Some(approval_ids));
            tx.commit().map_err(|e|e.to_string())?;
            match result{
                Ok(references)=>Some(references),
                Err(error)=>{eprintln!("승인 참조 확인 보류: {error}");deferred+=1;None}
            }
        };
        let business_conn=Connection::open_with_flags(&business,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e|e.to_string())?;
        business_conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        let current_revision=||->Result<u64,String>{
            business_conn.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
                [],|r|r.get(0)).map_err(|e|e.to_string())
        };
        let revision=state["revision"].as_u64().ok_or("학습 원본 revision 누락")?;
        if current_revision()?!=revision{return Err("학습 원본 변경: 갱신 보류".into());}
        let mut prepared=Vec::new();
        let mut compared_orders=BTreeMap::new();
        let order_ids=ids.iter().map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        for mut input in learning_inputs(state,&order_ids){
            let Some(id)=input["id"].as_str().map(str::to_owned)else{deferred+=1;continue;};
            let referenced=references.as_ref().is_some_and(|r|r.orders.contains(&id));
            // This batch contains ordinary contributions only; the
            // separate approval preparation consumes lifecycle-only orders.
            let result=match attach_learning_audit(&conn,&mut input){
                Ok(())=>summarize(&input,referenced).map_err(LearningError::from),
                Err(error)=>Err(error),
            };
            let (report,compared)=match result{
                Ok((report,compared))=>(Some(report),compared),
                Err(error) if !error.storage_failure()=>{eprintln!("주문 학습 준비 보류: {error:?}");deferred+=1;(None,None)},
                Err(error)=>return Err(error.into()),
            };
            if referenced&&compared.is_some(){
                compared_orders.insert(id.clone(),(input.clone(),compared));
            }
            if let Some(report)=report{
                match recognition_learning_store::prepare_order(&input,&report){
                    Ok(item)=>prepared.push((id,input,item)),
                    Err(error)=>{eprintln!("주문 기여량 준비 보류: {error}");deferred+=1;}
                }
            }
        }
        let mut revocations=Vec::new();
        if let Some(references)=references.as_ref(){
            if !references.orders.is_empty()||references.held>0{
                let tx=conn.transaction().map_err(|e|e.to_string())?;
                let result=recognition_learning_store::prepare_approval_revocations(&tx,state,references,&compared_orders);
                tx.commit().map_err(|e|e.to_string())?;
                match result{
                    Ok((updates,held))=>{revocations=updates;deferred+=held;},
                    Err(error)=>{eprintln!("승인 회수 준비 보류: {error}");deferred+=1;}
                }
            }
        }
        if crate::business_state::authorized_business_write_path()?.canonicalize().map_err(|_|"업무 DB 식별 실패")?!=business
            ||current_revision()?!=revision{return Err("학습 원본 변경: 갱신 보류".into());}
        if !prepared.is_empty(){
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        let audit_changed=Self::fit_source_version(&tx)?!=audit_version;
        for (id,input,item) in &prepared{
            // Ordinary contribution freshness does not depend on approval
            // membership. Compare the actual audit when its DB changed.
            if audit_changed&&input["learningActive"]==true{
                match audit_events_for_order(&tx,id){
                    Ok(events) if input["recognitionAuditEvents"]==json!(events)=>{},
                    Ok(_)=>{deferred+=1;continue;},
                    Err(error) if !error.storage_failure()=>{deferred+=1;continue;},
                    Err(error)=>return Err(error.into()),
                }
            }
            tx.execute_batch("SAVEPOINT order_delta").map_err(|e|e.to_string())?;
            let result=recognition_learning_store::apply(&tx,&scope,item);
            if result.is_err(){
                tx.execute_batch("ROLLBACK TO order_delta").map_err(|e|e.to_string())?;
            }
            tx.execute_batch("RELEASE order_delta").map_err(|e|e.to_string())?;
            match result{
                Ok(())=>{},
                Err(error) if !error.storage_failure()=>{deferred+=1;},
                Err(error)=>return Err(error.into()),
            }
        }
        tx.commit().map_err(|e|e.to_string())?;
        }
        // A separate, short irreversible commit. Acquire the audit writer
        // first, then try the business writer without waiting. Do not hold
        // the business lock during general contribution updates.
        if !revocations.is_empty(){
            let result=(||->Result<usize,String>{
                let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
                let mut held=recognition_learning_store::verify_revocation_audits(&tx,&mut revocations)?;
                if revocations.is_empty(){return Ok(held);}
                let guard=lock_approval_source(&business,revision)?;
                held+=recognition_learning_store::apply_approval_revocations(&tx,&scope,&revocations)?;
                tx.commit().map_err(|e|e.to_string())?;
                drop(guard);
                Ok(held)
            })();
            match result{
                Ok(held)=>deferred+=held,
                Err(error)=>{eprintln!("승인 회수 보류: {error}");deferred+=1;}
            }
        }
        // Another process may have committed between the revision read and
        // the separate derived DB commit. Quarantine this stale contribution.
        if current_revision()?!=revision{
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            for id in ids{
                recognition_learning_store::mark_pending(&tx,&scope,id)?;
            }
            tx.commit().map_err(|e|e.to_string())?;
            return Err("학습 원본 변경: 갱신 보류".into());
        }
        if deferred>0{return Err(format!("학습 또는 승인 갱신 보류: {deferred}건"));}
        Ok(())
    }

    // Reconcile at startup, including the gap between the business commit
    // and the first pending write. The isolated adapter owns authorization.
    pub(crate) fn recover_learning(state:&Value,permit:crate::license_access::WritePermit,
        summarize:impl Fn(&Value)->Result<Value,String>)->Result<(),String>{
        let (mut conn,business,scope)=Self::learning_connection_with_permit(permit.clone())?;
        permit.validate()?;
        recognition_learning_store::prepare(&conn)?;
        let business_conn=Connection::open_with_flags(&business,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e|e.to_string())?;
        business_conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        let revision=state["revision"].as_u64().ok_or("학습 원본 revision 누락")?;
        let verify=||->Result<(),String>{
            permit.validate()?;
            let current:u64=business_conn.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
                [],|r|r.get(0)).map_err(|e|e.to_string())?;
            if current!=revision||crate::business_state::authorized_business_write_path()?.canonicalize()
                .map_err(|_|"업무 DB 식별 실패")?!=business{
                return Err("학습 원본 변경: 복구 보류".into());
            }
            Ok(())
        };
        recover_learning_in(&mut conn,&scope,state,Some(&business),summarize,verify)
    }

    fn validate_backup(conn:&Connection)->Result<(),String>{
        let integrity:String=conn.query_row("PRAGMA integrity_check",[],|r|r.get(0))
            .map_err(|_|"접수 및 학습 백업 무결성 확인 실패".to_owned())?;
        if integrity!="ok"{return Err("접수 및 학습 백업 무결성 오류".into())}
        let signature:String=conn.query_row("SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0))
            .map_err(|_|"접수 및 학습 백업 식별자 확인 실패".to_owned())?;
        if signature!=SIGNATURE{return Err("접수 및 학습 백업 식별자가 다릅니다.".into())}
        Self::read_source(conn)?;
        let payload:String=conn.query_row("SELECT payload FROM catalog_snapshot WHERE id=1",[],|r|r.get(0))
            .map_err(|_|"접수 및 학습 백업 상품 자료 확인 실패".to_owned())?;
        let catalog:Value=serde_json::from_str(&payload).map_err(|_|"접수 및 학습 백업 상품 자료 오류".to_owned())?;
        if !["products","aliases","brands"].iter().all(|key|catalog[*key].is_array()){
            return Err("접수 및 학습 백업 상품 자료 형식 오류".into())
        }
        // Use the same fixed columns as record restoration, including the
        // enrichment fields queried by the live OCR/audit readers.
        for (table,columns) in [("ocr_feedback","id,order_id,original_text,corrected_text,changes_json,layout_trace_json,client_id,recorded_at,learning_used,model_suggestion,initial_analysis_json,corrected_analysis_json,analysis_comparison_json,analysis_status,analysis_error,analyzer_label,catalog_revision,analyzed_at"),
            ("reception_edit_audit","id,order_id,source_raw,initial_analysis_json,before_rows_json,after_rows_json,recorded_at,context_json"),
            ("folder_image_receipts","image_key,order_id,accepted_at")]{
            conn.prepare(&format!("SELECT {} FROM {table} LIMIT 0",columns))
                .map_err(|_|"접수 및 학습 백업 필수 기록 구조 오류".to_owned())?;
        }
        conn.prepare("SELECT updated_at FROM working_source LIMIT 0")
            .map_err(|_|"접수 및 학습 백업 저장 구조 오류".to_owned())?;
        // Check the actual row formats read by existing learning and audit
        // paths. integrity_check alone is not an application schema check.
        for sql in [
            "SELECT EXISTS(SELECT 1 FROM ocr_feedback WHERE
             typeof(id)<>'text' OR id='' OR typeof(order_id)<>'text' OR order_id=''
             OR typeof(original_text)<>'text' OR typeof(corrected_text)<>'text'
             OR typeof(recorded_at)<>'text' OR typeof(learning_used)<>'integer'
             OR learning_used NOT IN (0,1) OR NOT json_valid(changes_json)
             OR (client_id IS NOT NULL AND typeof(client_id)<>'text')
             OR (layout_trace_json IS NOT NULL AND NOT json_valid(layout_trace_json))
             OR (initial_analysis_json IS NOT NULL AND NOT json_valid(initial_analysis_json))
             OR (corrected_analysis_json IS NOT NULL AND NOT json_valid(corrected_analysis_json))
             OR (analysis_comparison_json IS NOT NULL AND NOT json_valid(analysis_comparison_json)))",
            "SELECT EXISTS(SELECT 1 FROM reception_edit_audit WHERE
             typeof(id)<>'text' OR id='' OR typeof(order_id)<>'text' OR order_id=''
             OR typeof(source_raw)<>'text' OR typeof(recorded_at)<>'text'
             OR NOT json_valid(initial_analysis_json) OR NOT json_valid(before_rows_json)
             OR NOT json_valid(after_rows_json) OR (context_json IS NOT NULL AND NOT json_valid(context_json)))",
            "SELECT EXISTS(SELECT 1 FROM folder_image_receipts WHERE
             typeof(image_key)<>'text' OR image_key='' OR typeof(order_id)<>'text' OR order_id=''
             OR typeof(accepted_at)<>'text')",
        ]{
            let invalid:bool=conn.query_row(sql,[],|row|row.get(0))
                .map_err(|_|"접수 및 학습 백업 기록 확인 실패".to_owned())?;
            if invalid{return Err("접수 및 학습 백업 기록 형식 오류".into())}
        }
        Ok(())
    }

    pub(crate) fn automatic_backup(today:chrono::NaiveDate)->Result<(),String>{
        Self::automatic_backup_at(Self::directory()?,today).map(|_|())
    }

    fn automatic_backup_at(directory:PathBuf,today:chrono::NaiveDate)->Result<Option<String>,String>{
        if !directory.is_dir(){return Err("기존 접수 및 학습 DB 저장 폴더 누락".into())}
        let base=crate::private_storage::private_directory(&directory)?;
        let path=base.join("egui-preview.sqlite3");
        crate::private_storage::protect_sqlite_files(&path)?;
        let conn=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_|"기존 접수 및 학습 DB 조회 실패")?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(|e|e.to_string())?;
        let signature:String=conn.query_row("SELECT value FROM preview_meta WHERE key='signature'",[],|r|r.get(0))
            .map_err(|_|"접수 및 학습 DB 식별자 확인 실패")?;
        if signature!=SIGNATURE{return Err("접수 및 학습 DB 식별자가 다릅니다.".into())}
        crate::private_storage::private_directory(&base.join("backups"))?;
        bando_data_access::backup_service::automatic_backup_if_needed_with(
            &conn,&base,today,Self::validate_backup,crate::private_storage::protect_file)
    }

    pub fn path(&self) -> &std::path::Path { &self.path }
}

// Every native business writer uses SQLite on this bound file. Hold
// its existing write exclusion only across an irreversible approval
// commit; no business rows, schema, or journal mode are changed.
// Drop closes the read-only-in-effect transaction without committing it.
fn lock_approval_source(business:&Path,revision:u64)->Result<Connection,String>{
    if crate::business_state::authorized_business_write_path()?.canonicalize()
        .map_err(|_|"승인 원본 DB 식별 실패")?!=business{return Err("승인 원본 DB 변경".into());}
    let conn=Connection::open_with_flags(business,OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e|e.to_string())?;
    conn.busy_timeout(Duration::ZERO).map_err(|e|e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE").map_err(|e|e.to_string())?;
    let current:u64=conn.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
        [],|r|r.get(0)).map_err(|e|e.to_string())?;
    if current!=revision{return Err("승인 원본 개정 변경".into());}
    Ok(conn)
}

// Match only learning-relevant source fields, never prices or shipping fees.
// Keep the frozen confirmation; later edits invalidate only affected evidence.
fn learning_rows(rows:&Value)->Value{
    let sources=|r:&Value|r["sources"].as_array().into_iter().flatten()
        .map(|s|json!({"start":s["start"],"end":s["end"],"field":s["field"],"text":s["text"]})).collect::<Vec<_>>();
    Value::Array(rows.as_array().into_iter().flatten().map(|r|{
        let items=r["items"].as_array().into_iter().flatten().map(|i|json!({
            "id":i["id"],"productId":i["productId"],"variantId":i["variantId"],"name":i["name"],
            "color":i["color"],"quantity":i["quantity"],"quantityConfirmed":i["quantityConfirmed"],
            "sources":sources(i)
        })).collect::<Vec<_>>();
        json!({"id":r["id"],"name":r["name"],"address":r["address"],"phone":r["phone"],"mobile":r["mobile"],
            "note":r["note"],"sources":sources(r),"items":items})
    }).collect())
}
fn learning_scope(business:&Path)->String{
    use sha2::{Digest,Sha256};
    // Same canonical bound DB scope used by existing delta writes.
    format!("{:x}",Sha256::digest(business.as_os_str().as_encoded_bytes()))
}
#[cfg(test)]
pub(crate) fn learning_input(state:&Value,id:&str)->Value{
    learning_inputs(state,&[id]).pop().expect("one requested order")
}
// One borrowed workflow projection for the requested orders. Ordinary
// learning only requests corrections; approval also needs lifecycle events.
pub(super) struct LearningOrder<'a>{
    order:&'a Value,id:&'a str,shipments:Vec<&'a Value>,events:Vec<&'a Value>,
    active:bool,whole_cancelled:bool,workflow_complete:bool,
}
fn correction_event(e:&Value)->bool{
    e["action"]=="확정 주문 수정"&&matches!(e["reason"].as_str(),
        Some("name"|"address"|"phone"|"mobile"|"note"|"quantity"|"product"|"color"|"variant"|"addItem"|"removeItem"))
}
fn cancellation_event(e:&Value)->bool{
    (e["action"]=="이전 단계 취소"&&e["after"]==0)||e["action"]=="묶음 소프트 삭제"||
        (e["action"]=="재검증 필요"&&e["after"]==0)||e["action"]=="배송 건 제외"
}
pub(super) fn learning_orders<'a>(state:&'a Value,ids:&[&'a str],approval:bool)->Vec<LearningOrder<'a>>{
    project_learning_orders(state,ids,approval,true)
}
// The same shipment/group predicates also serve the transaction-local
// cancellation witness; that producer has no use for historical events.
fn project_learning_orders<'a>(state:&'a Value,ids:&[&'a str],approval:bool,include_events:bool)->Vec<LearningOrder<'a>>{
    let requested=ids.iter().copied().collect::<HashSet<_>>();
    let mut orders=HashMap::new();
    for order in state["orders"].as_array().into_iter().flatten(){
        if let Some(id)=order["id"].as_str().filter(|id|requested.contains(id)){
            orders.entry(id).or_insert(order);
        }
    }
    let groups=state["workflow"]["groups"].as_array().into_iter().flatten()
        .filter(|g|g["deletedAt"].as_str().is_none_or(|v|v.is_empty()))
        .filter_map(|g|g["id"].as_str()).collect::<HashSet<_>>();
    let deleted_groups=approval.then(||state["workflow"]["groups"].as_array().into_iter().flatten()
        .filter(|g|g["deletedAt"].as_str().is_some_and(|v|!v.is_empty()))
        .filter_map(|g|g["id"].as_str()).collect::<HashSet<_>>());
    let mut shipments=HashMap::<&str,Vec<&Value>>::new();
    let mut shipment_orders=HashMap::<&str,HashSet<&str>>::new();
    for s in state["workflow"]["shipments"].as_array().into_iter().flatten(){
        let Some(id)=s["orderId"].as_str().filter(|id|requested.contains(id))else{continue;};
        shipments.entry(id).or_default().push(s);
        if include_events{
            if let Some(sid)=s["id"].as_str(){shipment_orders.entry(sid).or_default().insert(id);}
        }
    }
    let mut events=HashMap::<&str,Vec<&Value>>::new();
    for e in state["workflow"]["events"].as_array().filter(|_|include_events).into_iter().flatten(){
        if approval&&e["action"]=="발주 삭제"{
            if let Some(id)=e["before"].as_str().filter(|id|requested.contains(id)){
                events.entry(id).or_default().push(e);
            }
            continue;
        }
        if !correction_event(e)&&!(approval&&cancellation_event(e)){continue;}
        let mut related=e["shipmentIds"].as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter_map(|sid|shipment_orders.get(sid)).flatten().copied().collect::<HashSet<_>>();
        if approval&&cancellation_event(e){
            related.extend(e["committedWholeCancellationOrders"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).filter(|id|requested.contains(id)));
        }
        for id in related{events.entry(id).or_default().push(e);}
    }
    let complete=state["orders"].is_array()&&["groups","shipments","events"].iter()
        .all(|key|state["workflow"][*key].is_array());
    ids.iter().map(|&id|{
        let ships=shipments.get(id).cloned().unwrap_or_default();
        let mut live=ships.iter().filter(|s|s["legacyArchived"]!=true).peekable();
        let active=live.peek().is_some()&&live.all(|s|s["step"].as_i64().is_some_and(|v|(1..=4).contains(&v))
            &&s["groupId"].as_str().is_some_and(|id|groups.contains(id)));
        let whole_cancelled=deleted_groups.as_ref().is_some_and(|deleted|{
            let mut live=ships.iter().filter(|s|s["legacyArchived"]!=true).peekable();
            live.peek().is_some()&&live.all(|s|s["step"]==0||s["groupId"].as_str().is_some_and(|id|deleted.contains(id)))
        });
        LearningOrder{order:orders.get(id).copied().unwrap_or(&Value::Null),id,shipments:ships,
            events:events.get(id).cloned().unwrap_or_default(),active,whole_cancelled,workflow_complete:complete}
    }).collect()
}
pub(crate) fn learning_inputs(state:&Value,ids:&[&str])->Vec<Value>{
    learning_orders(state,ids,false).iter().map(LearningOrder::input).collect()
}
impl LearningOrder<'_>{
    pub(super) fn input(&self)->Value{
    let order=self.order;
    let id=self.id;
    let snapshot=&order["confirmationSnapshot"];
    let active=self.active;
    let confirmed=order["confirmedAt"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok());
    let mut edits=Vec::new();
    let mut malformed_edit=false;
    for e in self.events.iter().filter(|e|correction_event(e)){
        let Some(at)=e["at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok())else{
            malformed_edit=true;continue;
        };
        if confirmed.as_ref().is_none_or(|b|at<*b){continue;}
        if !e["before"].is_object()||!e["after"].is_object()
            ||e["before"]["id"].as_str().is_none_or(str::is_empty)
            ||e["before"]["id"]!=e["after"]["id"]{
            malformed_edit=true;continue;
        }
        let before=learning_rows(&json!([e["before"]]));
        let after=learning_rows(&json!([e["after"]]));
        if before!=after{edits.push(json!({"before":before,"after":after,"eventId":e["id"]}));}
    }
    let live=learning_rows(&order["recipients"]);
    let frozen=learning_rows(&snapshot["recipients"]);
    let active=active&&!malformed_edit&&order["deletedAt"].as_str().is_none_or(|v|v.is_empty())
        &&snapshot["recognitionBaseline"]["schemaVersion"]==1
        &&order["raw"]==snapshot["raw"]&&order["clientId"]==snapshot["data"]["clientId"]
        &&order["recipients"].is_array()&&snapshot["recipients"].is_array()
        &&edits.len()<=1000;
    let mut input=json!({"id":id,"confirmedAt":order["confirmedAt"],"deletedAt":order["deletedAt"],
        "learningActive":active,"confirmationSnapshot":snapshot,"recognitionAuditEvents":[]});
    if active&&(live!=frozen||!edits.is_empty()){
        input["currentRecipients"]=live;
        input["postConfirmationEdits"]=json!(edits);
    }
    input
    }
}
fn attach_learning_audit(conn:&Connection,input:&mut Value)->Result<(),LearningError>{
    if input["learningActive"]==true{
        let id=input["id"].as_str().ok_or("학습 주문 ID 누락")?;
        input["recognitionAuditEvents"]=json!(audit_events_for_order(conn,id)?);
    }
    Ok(())
}

// Called only on a native transaction's complete before/after workflow.
// Attach the actual committed transition to an existing appended event,
// so a later restore cannot erase the whole-cancellation observation.
// Do not reconstruct this witness for old history or a scoped snapshot.
pub(crate) fn record_committed_whole_cancellations(before:&Value,after:&mut Value)->Result<(),String>{
    let Some(old)=before["workflow"]["events"].as_array()else{return Ok(());};
    let Some(new)=after["workflow"]["events"].as_array()else{return Ok(());};
    let Some(suffix)=new.get(old.len()..)else{return Err("기존 업무 사건 변경".into());};
    let appended=suffix.iter().enumerate().filter(|(_,e)|cancellation_event(e)).collect::<Vec<_>>();
    if appended.is_empty(){return Ok(());}
    if !new.starts_with(old){return Err("기존 업무 사건 변경".into());}
    let mut targets=BTreeMap::<&str,Option<usize>>::new();
    for (index,event) in appended{
        let index=old.len()+index;
        for id in event["shipmentIds"].as_array().into_iter().flatten().filter_map(Value::as_str){
            targets.entry(id).and_modify(|prior|{
                if *prior!=Some(index){*prior=None;}
            }).or_insert(Some(index));
        }
    }
    let groups=before["workflow"]["groups"].as_array().into_iter().flatten()
        .filter(|g|g["deletedAt"].as_str().is_none_or(str::is_empty))
        .filter_map(|g|g["id"].as_str()).collect::<HashSet<_>>();
    let mut candidates=BTreeMap::<&str,Option<usize>>::new();
    for ship in before["workflow"]["shipments"].as_array().into_iter().flatten(){
        if ship["legacyArchived"]==true||!ship["step"].as_i64().is_some_and(|v|(1..=4).contains(&v))||
            !ship["groupId"].as_str().is_some_and(|id|groups.contains(id)){continue;}
        if let Some((id,index))=ship["orderId"].as_str().zip(ship["id"].as_str().and_then(|id|targets.get(id))){
            candidates.entry(id).and_modify(|prior|{
                if prior!=index{*prior=None;}
            }).or_insert(*index);
        }
    }
    // A transaction-level transition is real, but cannot be attached to
    // an arbitrary first event if several distinct events could own it.
    let ids=candidates.iter().filter_map(|(&id,index)|index.map(|_|id)).collect::<Vec<_>>();
    if ids.is_empty(){return Ok(());}
    let previous=project_learning_orders(before,&ids,true,false);
    let current=project_learning_orders(after,&ids,true,false);
    let mut witnesses=BTreeMap::<usize,Vec<String>>::new();
    for (old,new) in previous.iter().zip(&current){
        if old.workflow_complete&&new.workflow_complete&&!old.whole_cancelled&&new.whole_cancelled&&
            !old.order.is_null()&&!new.order.is_null(){
            if let Some(index)=candidates[old.id]{
                witnesses.entry(index).or_default().push(old.id.to_owned());
            }
        }
    }
    for (index,ids) in witnesses{
        after["workflow"]["events"][index]["committedWholeCancellationOrders"]=json!(ids);
    }
    Ok(())
}

impl<'a> LearningOrder<'a>{
    fn shipment_ids(&self,active_only:bool)->Option<std::collections::BTreeSet<&'a str>>{
        let mut ids=std::collections::BTreeSet::new();
        for ship in self.shipments.iter().filter(|s|!active_only||s["legacyArchived"]!=true){
            if !ids.insert(ship["id"].as_str().filter(|id|!id.is_empty())?){return None;}
        }
        Some(ids)
    }
    fn event_ids(&self)->Option<BTreeMap<&'a str,&'a Value>>{
        let mut events=BTreeMap::new();
        for &event in &self.events{
            let id=event["id"].as_str().filter(|id|!id.is_empty())?;
            if !event["shipmentIds"].as_array().is_some_and(|ids|ids.iter().all(|v|
                v.as_str().is_some_and(|id|!id.is_empty())))||events.insert(id,event).is_some(){return None;}
        }
        Some(events)
    }
    fn approval_boundary(&self)->Option<Value>{
        if !self.workflow_complete||!self.active{return None;}
        let shipments=self.shipment_ids(true)?;
        let events=self.event_ids()?;
        Some(json!({"shipments":shipments,"events":events.keys().collect::<Vec<_>>()}))
    }
    fn approval_state(&self,boundary:&Value)->recognition_learning_store::ApprovalEvidence{
        use recognition_learning_store::ApprovalEvidence::{Valid,Held,Invalid};
        if !self.workflow_complete{return Held;}
        if self.order["deletedAt"].as_str().is_some_and(|v|!v.is_empty())||
            self.events.iter().any(|e|e["action"]=="발주 삭제"&&e["before"].as_str()==Some(self.id)){
            return Invalid;
        }
        if self.order.is_null(){return Held;}
        let Some(current)=self.shipment_ids(true)else{return Held;};
        let Some(known)=self.shipment_ids(false)else{return Held;};
        let Some(frozen)=boundary["shipments"].as_array().and_then(|v|v.iter().map(Value::as_str)
            .collect::<Option<std::collections::BTreeSet<_>>>())else{return Held;};
        let Some(old)=boundary["events"].as_array().and_then(|v|v.iter().map(Value::as_str)
            .collect::<Option<std::collections::BTreeSet<_>>>())else{return Held;};
        if frozen.is_empty()||frozen.len()!=boundary["shipments"].as_array().map_or(0,Vec::len)||
            old.len()!=boundary["events"].as_array().map_or(0,Vec::len){return Held;}
        let Some(events)=self.event_ids()else{return Held;};
        // A new, uniquely identified committed whole-cancellation witness
        // does not depend on reconstructing unrelated earlier membership.
        // Retain the validated frozen boundary and current event identities.
        if events.iter().any(|(id,event)|!old.contains(id)&&cancellation_event(event)&&
            event["committedWholeCancellationOrders"].as_array().is_some_and(|ids|
                ids.iter().filter(|v|v.as_str()==Some(self.id)).count()==1)){
            return Invalid;
        }
        if old.iter().any(|e|!events.contains_key(e)){return Held;}
        if !frozen.is_subset(&known){return Held;}
        if self.whole_cancelled{return Invalid;}
        let membership_proven=frozen==current&&known.difference(&current).all(|shipment|
            events.iter().any(|(id,e)|old.contains(id)&&e["action"]=="배송 건 제외"&&
                e["shipmentIds"].as_array().is_some_and(|ids|ids.iter().any(|v|v.as_str()==Some(*shipment)))))&&
            !events.iter().any(|(id,e)|!old.contains(id)&&e["action"]=="배송 건 제외");
        let mut untouched=frozen.intersection(&current).copied().collect::<std::collections::BTreeSet<_>>();
        let mut uncertain=false;
        for (id,event) in events{
            if old.contains(id){continue;}
            if correction_event(event){
                let at=event["at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok());
                let confirmed=self.order["confirmedAt"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok());
                if !at.zip(confirmed).is_some_and(|(at,confirmed)|at>=confirmed)||
                    event["before"]["id"].as_str().is_none_or(str::is_empty)||
                    event["before"]["id"]!=event["after"]["id"]{uncertain=true;}
                continue;
            }
            let targets=event["shipmentIds"].as_array().expect("validated event");
            let covers=|ids:&std::collections::BTreeSet<&str>|ids.iter().all(|id|
                targets.iter().any(|v|v.as_str()==Some(*id)));
            // Membership changes cannot establish historical membership.
            // A single full event is conclusive only if the known active
            // membership is unchanged and no newly archived member exists.
            if membership_proven&&covers(&current)&&
                ((event["action"]=="이전 단계 취소"&&event["before"]==1&&event["after"]==0)||
                (event["action"]=="묶음 소프트 삭제"&&event["before"]["deletedAt"].is_null()&&
                 event["after"]["deletedAt"].as_str().is_some_and(|v|!v.is_empty()))){
                return Invalid;
            }
            untouched.retain(|id|!targets.iter().any(|v|v.as_str()==Some(*id)));
        }
        // A continuously retained shipment never targeted by a relevant
        // cancellation rules out whole-order cancellation in this history.
        // Without that witness, do not infer an ordering from a union of IDs.
        if uncertain||!self.active||untouched.is_empty(){Held}else{Valid}
    }
}
#[cfg(test)]
fn approval_workflow_boundary(state:&Value,id:&str)->Option<Value>{
    learning_orders(state,&[id],true).pop()?.approval_boundary()
}
#[cfg(test)]
fn workflow_approval_state(state:&Value,id:&str,boundary:&Value)->recognition_learning_store::ApprovalEvidence{
    learning_orders(state,&[id],true)[0].approval_state(boundary)
}

// Selection is identical for operating consumption and replacement.
// Held preserves the current slot and does not authorize a previous one.
enum LiveApproval{
    Valid(crate::gateway::StoredTypePolicy),
    Held,
    Invalid,
}
// Same native-produced membership contract at the writer and reader.
// Reserved cohorts protect independence; actual evidence must reproduce
// the producer's per-role digest and the actual training support.
fn approval_members_match(candidate:&Value,members:&[BTreeMap<&str,&Value>;3])->bool{
    use sha2::{Digest,Sha256};
    let mut reserved=HashSet::new();
    let mut seen=HashSet::new();
    let mut support=serde_json::Map::new();
    for (role,part) in ["training","calibration","validation"].into_iter().zip(members){
        if part.is_empty(){return false;}
        let Some(hashes)=candidate["cohortOrderHashes"][role].as_array()else{return false;};
        let mut cohort=HashSet::new();
        for value in hashes{
            let Some(hash)=value.as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))else{return false;};
            if !reserved.insert(hash)||!cohort.insert(hash){return false;}
        }
        let Ok(bytes)=serde_json::to_vec(&json!(part))else{return false;};
        if candidate["usedCohortDigests"][role].as_str()!=Some(format!("{:x}",Sha256::digest(bytes)).as_str()){return false;}
        for (&id,&used) in part{
            let hash=format!("{:x}",Sha256::digest(id.as_bytes()));
            if !seen.insert(id)||!cohort.contains(hash.as_str())||
                !crate::gateway::valid_used_order_evidence(used)||
                (role=="training")!=used["trainingCounts"].is_object()||
                (role!="calibration"&&used["observations"].as_array().is_some_and(Vec::is_empty)){
                return false;
            }
            if role=="training"{
                for (metric,field) in [("weakCandidateOrders","weak"),("explicitPositiveCandidateOrders","positive"),
                    ("explicitNegativeCandidateOrders","negative")]{
                    let Some(counts)=used["trainingCounts"][metric].as_object()else{return false;};
                    for (name,count) in counts{
                        let entry=support.entry(name.clone()).or_insert_with(||json!({"weak":0,"positive":0,"negative":0}));
                        let Some(n)=entry[field].as_u64().zip(count.as_u64()).and_then(|(a,b)|a.checked_add(b))else{return false;};
                        entry[field]=json!(n);
                    }
                }
            }
        }
    }
    candidate["support"]==Value::Object(support)
}
fn live_approval_policy(tx:&rusqlite::Transaction<'_>,scope:&str,key:&str,record:&Value,state:&Value)
    ->Result<LiveApproval,String>{
    use recognition_learning_store::ApprovalEvidence;
    if operational_approval_authority().is_none(){return Ok(LiveApproval::Held);}
    if record["contributionVersion"].as_i64().is_some_and(|v|v!=recognition_learning_store::contribution_version()){
        return Ok(LiveApproval::Invalid);
    }
    if record["contributionVersion"].as_i64()!=Some(recognition_learning_store::contribution_version())||
        !record["businessRevision"].as_u64().zip(state["revision"].as_u64()).is_some_and(|(a,b)|a<=b)||
        record["candidate"]["context"]!=serde_json::from_str::<Value>(key).map_err(|_|"승인 문맥 오류")?{
        return Ok(LiveApproval::Held);
    }
    let Some(policy)=record["input"].as_str().and_then(|input|
        crate::gateway::StoredTypePolicy::decode(&record["candidate"],&record["proposal"],input))else{return Ok(LiveApproval::Held);};
    let Some(evidence)=record["evidence"].as_object().filter(|v|!v.is_empty())else{return Ok(LiveApproval::Held);};
    let mut members:[BTreeMap<&str,&Value>;3]=Default::default();
    for (id,proof) in evidence{
        let Some(role)=["training","calibration","validation"].iter().position(|r|proof["cohort"].as_str()==Some(*r))else{
            return Ok(LiveApproval::Held);
        };
        if !proof["fingerprint"].as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))||
            (role==0)!=proof["proof"].as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())){
            return Ok(LiveApproval::Held);
        }
        members[role].insert(id.as_str(),&proof["used"]);
    }
    if !approval_members_match(&record["candidate"],&members){return Ok(LiveApproval::Held);}
    let mut catalogs=std::collections::BTreeSet::new();
    let ids=evidence.keys().map(String::as_str).collect::<Vec<_>>();
    let mut held=false;
    for order in learning_orders(state,&ids,true){
        let mut input=order.input();
        let id=order.id;
        match order.approval_state(&evidence[id]["workflowBoundary"]){
            ApprovalEvidence::Invalid=>{
                if record["businessRevision"].as_u64().zip(state["revision"].as_u64()).is_some_and(|(a,b)|a<b){
                    return Ok(LiveApproval::Invalid);
                }
                held=true;
            },
            ApprovalEvidence::Held=>held=true,
            ApprovalEvidence::Valid=>{},
        }
        if input["learningActive"]!=true{held=true;continue;}
        let Some(digest)=input["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]
            ["recognitionContext"]["catalogInputDigest"].as_str()
            .filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))else{held=true;continue;};
        catalogs.insert(digest.to_owned());
        if attach_learning_audit(tx,&mut input).is_err(){held=true;continue;}
        let Some(id)=input["id"].as_str()else{held=true;continue;};
        match recognition_learning_store::approval_input_state(tx,scope,id,&evidence[id],&input,
            &record["candidate"]["context"]){
            Ok(ApprovalEvidence::Valid)=>{},
            // Observation invalidation already requires the independently
            // verified original fact and committed change; unlike a
            // workflow cancellation it is not inferred from revision.
            Ok(ApprovalEvidence::Invalid)=>return Ok(LiveApproval::Invalid),
            _=>held=true,
        }
    }
    if held||!crate::gateway::verify_learning_catalogs(state,catalogs)?{return Ok(LiveApproval::Held);}
    Ok(LiveApproval::Valid(policy))
}
// Keep the original encoded record for the existing atomic slot update.
// A held record is not equivalent to an absent or invalid record.
fn select_live_approval(tx:&rusqlite::Transaction<'_>,scope:&str,key:&str,
    slots:[Option<String>;2],state:&Value)->Result<Option<(String,crate::gateway::StoredTypePolicy)>,String>{
    for (slot,encoded) in slots.into_iter().enumerate(){
        let Some(encoded)=encoded else{continue;};
        let record:Value=serde_json::from_str(&encoded).map_err(|_|"승인 저장 규격 오류")?;
        match live_approval_policy(tx,scope,key,&record,state)?{
            LiveApproval::Valid(mut policy)=>{
                policy.bind_reference(slot,&encoded);
                return Ok(Some((encoded,policy)));
            },
            LiveApproval::Invalid=>continue,
            LiveApproval::Held=>return Err("현재 승인 원본 또는 규격 확인 보류".into()),
        }
    }
    Ok(None)
}

// Reuse the same source projection and sealed fingerprint at selection and
// commit. The latter read runs inside the SQLite write transaction because
// reception audit writes do not share the business revision or learning lock.
fn recovery_input_status(tx:&rusqlite::Transaction<'_>,scope:&str,id:&str,input:&mut Value)
    ->Result<(String,Option<i64>),LearningError>{
    attach_learning_audit(tx,input)?;
    let digest=recognition_learning_store::fingerprint(input)?;
    let cached=recognition_learning_store::cached_count(tx,scope,id,&digest)?;
    Ok((digest,cached))
}

// Startup and the isolated lifecycle test use this same recovery path.
// Independent orders are not one foreground business transaction.
fn recover_learning_in(conn:&mut Connection,scope:&str,state:&Value,business:Option<&Path>,
    summarize:impl Fn(&Value)->Result<Value,String>,
    verify:impl Fn()->Result<(),String>)->Result<(),String>{
    verify()?;
    let tracked={
        let tx=conn.transaction().map_err(|e|e.to_string())?;
        let ids=recognition_learning_store::tracked_order_ids(&tx,scope)?;
        tx.commit().map_err(|e|e.to_string())?;
        ids
    };
    let mut ids=tracked.clone();
    ids.extend(state["orders"].as_array().into_iter().flatten()
        .filter(|order|order["confirmationSnapshot"]["recognitionBaseline"]["schemaVersion"]==1)
        .filter_map(|order|order["id"].as_str().map(str::to_owned)));
    let refs=ids.iter().map(String::as_str).collect::<Vec<_>>();
    let mut deferred=0usize;
    for mut input in learning_inputs(state,&refs){
        let id=input["id"].as_str().ok_or("학습 주문 ID 누락")?.to_owned();
        if input["learningActive"]!=true&&!tracked.contains(&id){continue;}
        let selected={
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            let selected=recovery_input_status(&tx,scope,&id,&mut input);
            tx.commit().map_err(|e|e.to_string())?;
            selected
        };
        if selected.as_ref().err().is_some_and(LearningError::storage_failure){
            return Err(selected.unwrap_err().into());
        }
        if matches!(&selected,Ok((_,Some(_)))){continue;}
        // No foreground lock or SQLite write transaction during summarization.
        // A revoked generation cannot start another derived calculation.
        verify()?;
        let prepared=match &selected{
            Ok((_,None))=>summarize(&input).and_then(|report|
                recognition_learning_store::prepare_order(&input,&report)),
            _=>Err("학습 복구 입력 검증 실패".into()),
        };
        let _guard=LEARNING_SERIAL.lock().map_err(|_|"학습 갱신 잠금 오류")?;
        verify()?;
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e|e.to_string())?;
        let current=recovery_input_status(&tx,scope,&id,&mut input);
        if current.as_ref().err().is_some_and(LearningError::storage_failure){
            return Err(current.unwrap_err().into());
        }
        if matches!(&current,Ok((_,Some(_)))){
            tx.commit().map_err(|e|e.to_string())?;
            continue;
        }
        recognition_learning_store::mark_pending(&tx,scope,&id)?;
        // Preserve pending even if this order's existing delta fails. A
        // savepoint rolls back only the attempted replacement, not pending.
        let result=match (selected,current,prepared){
            (Ok((before,None)),Ok((now,None)),Ok(item)) if before==now=>{
                tx.execute_batch("SAVEPOINT recovery_delta").map_err(|e|e.to_string())?;
                let result=recognition_learning_store::apply_with_source(&tx,scope,&item,true);
                if result.is_err(){
                    tx.execute_batch("ROLLBACK TO recovery_delta").map_err(|e|e.to_string())?;
                }
                tx.execute_batch("RELEASE recovery_delta").map_err(|e|e.to_string())?;
                result
            },
            _=>Err("학습 복구 입력 변경 또는 검증 실패".into()),
        };
        if result.as_ref().err().is_some_and(LearningError::storage_failure){
            return Err(result.unwrap_err().into());
        }
        verify()?;
        tx.commit().map_err(|e|e.to_string())?;
        if let Err(error)=verify(){
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            recognition_learning_store::mark_pending(&tx,scope,&id)?;
            tx.commit().map_err(|e|e.to_string())?;
            return Err(error);
        }
        if result.is_err(){deferred+=1;}
    }
    verify()?;
    // Ledger freshness does not mean the approval's irreversible
    // cancellation was consumed. Recovery reuses the same stored-slot
    // reconciliation, even for orders with an unchanged fingerprint.
    let tx=conn.transaction().map_err(|e|e.to_string())?;
    let references=recognition_learning_store::approval_references(&tx,scope,None)?;
    let (mut revocations,held)=recognition_learning_store::prepare_approval_revocations(&tx,state,&references,&BTreeMap::new())?;
    deferred+=held;
    tx.commit().map_err(|e|e.to_string())?;
    if !revocations.is_empty(){
        verify()?;
        // The isolated tests pass no business file; the native startup
        // path supplies its authorized file and cannot skip the guard.
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        deferred+=recognition_learning_store::verify_revocation_audits(&tx,&mut revocations)?;
        let source_guard=if revocations.is_empty(){None}else{business.map(|path|lock_approval_source(path,
            state["revision"].as_u64().ok_or("승인 원본 개정 누락")?)).transpose()?};
        verify()?;
        deferred+=recognition_learning_store::apply_approval_revocations(&tx,scope,&revocations)?;
        verify()?;
        tx.commit().map_err(|e|e.to_string())?;
        drop(source_guard);
    }
    if deferred>0{return Err(format!("학습 복구 보류 주문: {deferred}건"));}
    Ok(())
}

// The immutable client requirement is shared by source preparation and
// change revalidation. A common context can consume every source.
pub(crate) fn fit_scope_contains(scope:&std::collections::BTreeSet<Option<String>>,client:Option<&str>)->bool{
    scope.contains(&None)||scope.iter().any(|c|c.as_deref()==client)
}
pub(crate) fn fit_audit_affects(changed:&std::collections::BTreeSet<Option<String>>,client:Option<&str>)->bool{
    if client.is_none(){!changed.is_empty()}else{changed.iter().any(|c|c.as_deref()==client)}
}

// A sealed native authorization has no producer until independent
// evidence and E03/E04 permission are defined and actually verified.
struct IndependentApprovalAuthority{_private:()}
fn operational_approval_authority()->Option<IndependentApprovalAuthority>{None}
pub(super) struct AuthorizedFit{record:Value,previous:Option<String>}
impl AuthorizedFit{
    pub(super) fn record(&self)->&Value{&self.record}
    pub(super) fn previous(&self)->Option<&str>{self.previous.as_deref()}
}
// One automatic pattern request owns only the facts actually read by
// its contexts. The token is a fast path, not proof that inputs changed.
pub(crate) struct FitReviewInputs<'a>{
    request:&'a Value,scope:&'a str,version:i64,
    // A checked database version can contain changed inputs. Keep that
    // observation separate from the version accepted by a consumer.
    audit_version:i64,changed_audits:std::collections::BTreeSet<Option<String>>,
    preparation_failed:std::collections::BTreeSet<Option<String>>,
    remaining:std::collections::BTreeSet<Option<String>>,
    client:Option<String>,
    facts:BTreeMap<String,(String,Option<recognition_learning_store::VerifiedFacts>)>,
    consumed:std::collections::BTreeSet<String>,
}
impl<'a> FitReviewInputs<'a>{
    pub(crate) fn new(request:&'a Value,scope:&'a str,version:i64,
        remaining:std::collections::BTreeSet<Option<String>>,
        preparation_failed:std::collections::BTreeSet<Option<String>>)->Self{
        Self{request,scope,version,audit_version:version,changed_audits:Default::default(),
            remaining,preparation_failed,client:None,facts:BTreeMap::new(),consumed:Default::default()}
    }
    // The request can only lose scheduled consumers. An already checked
    // version therefore never gains a previously unchecked dependency.
    pub(crate) fn end(&mut self,client:Option<&str>){self.remaining.retain(|c|c.as_deref()!=client);}
    fn refresh(&mut self,tx:&rusqlite::Transaction<'_>)->Result<(),String>{
        let version=PreviewStore::fit_source_version(tx)?;
        if version!=self.audit_version{
            // The full audit content is still needed: an unchanged ID or
            // manifest cannot detect a same-ID edit or damaged stored row.
            // Compare once per changed version, including formerly excluded
            // orders, and retain only which immutable client can be affected.
            let mut changed=std::collections::BTreeSet::new();
            for entry in self.request["orders"].as_array().into_iter().flatten(){
                let source=&entry["sourceOrder"];
                let client=crate::gateway::fit_snapshot_client_id(source);
                if !fit_scope_contains(&self.remaining,client){continue;}
                let id=source["id"].as_str().ok_or("학습 주문 ID 누락")?;
                let differs=match audit_events_for_order(tx,id){
                    Ok(events)=>Value::Array(events)!=source["recognitionAuditEvents"],
                    Err(LearningError::Evidence(_))=>true,
                    Err(error)=>return Err(error.into()),
                };
                if differs{changed.insert(client.map(str::to_owned));}
            }
            self.changed_audits=changed;
            self.audit_version=version;
        }
        self.check_audit_context()?;
        if version==self.version{return Ok(());}
        // Only the current context's consumed facts must still match.
        // Other cached facts are discarded, not eagerly reverified.
        for id in &self.consumed{
            let (digest,previous)=self.facts.get(id).ok_or("적합 원장 입력 누락")?;
            if &recognition_learning_store::verified_facts(tx,self.scope,id,digest)?!=previous{
                return Err("적합 원장 입력 변경: 검토 보류".into());
            }
        }
        self.facts.retain(|id,_|self.consumed.contains(id));
        self.version=version;
        Ok(())
    }
    fn check_audit_context(&self)->Result<(),String>{
        // Exact client selection requires this same immutable snapshot ID.
        // A general context can consume any order, including one whose new
        // audit makes it eligible for the first time.
        if fit_audit_affects(&self.preparation_failed,self.client.as_deref()){
            return Err("적합 준비 감사 증거 오류: 검토 보류".into());
        }
        if fit_audit_affects(&self.changed_audits,self.client.as_deref()){
            return Err("적합 감사 입력 변경: 검토 보류".into());
        }
        Ok(())
    }
    fn refresh_before_write(&mut self,conn:&Connection)->Result<(),String>{
        if PreviewStore::fit_source_version(conn)?==self.version{return self.check_audit_context();}
        let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
        self.refresh(&tx)?;
        tx.commit().map_err(|e|e.to_string())?;
        self.check_version(conn)
    }
    fn check_version(&self,conn:&Connection)->Result<(),String>{
        if PreviewStore::fit_source_version(conn)?!=self.version{
            return Err("적합 입력 재확인 중 변경: 검토 보류".into());
        }
        Ok(())
    }
    pub(crate) fn begin(&mut self,conn:&Connection,client:Option<&str>)->Result<(),String>{
        self.consumed.clear();
         self.client=client.map(str::to_owned);
        if !self.remaining.contains(&self.client){return Err("적합 문맥 범위 오류".into());}
        self.refresh_before_write(conn)
    }
    pub(crate) fn read(&mut self,conn:&Connection,orders:&[&Value],key:&Value)->Result<BTreeMap<String,Value>,String>{
        if orders.is_empty(){return Ok(BTreeMap::new());}
        let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
        self.refresh(&tx)?;
        let result=verified_candidate_orders_with(orders,|order,id|{
            // All orders come from this same immutable, duplicate-checked
            // native request; no caller-supplied replacements are accepted.
            self.bind_fact(&tx,order,id)?;
            self.facts[id].1.as_ref().map(|facts|facts.candidate_orders(key)).transpose()
                .map(|v|v.map(|counts|counts.unwrap_or(Value::Null)))
        })?;
        tx.commit().map_err(|e|e.to_string())?;
        self.check_version(conn)?;
        Ok(result)
    }
    fn bind_fact(&mut self,tx:&rusqlite::Transaction<'_>,order:&Value,id:&str)->Result<(),String>{
        if !self.facts.contains_key(id){
            let digest=recognition_learning_store::fingerprint(order)?;
            let facts=recognition_learning_store::verified_facts(tx,self.scope,id,&digest)?;
            self.facts.insert(id.to_owned(),(digest,facts));
        }
        self.consumed.insert(id.to_owned());
        Ok(())
    }
    // Validate actual producer membership without querying a training
    // ledger for independent calibration and validation consumers.
    fn validate_approval_members(&self,key:&str,review:&crate::gateway::BoundFitReview)->Result<(),String>{
        let candidate=&review.report["probability"]["approvalReview"]["frozenCandidate"];
        if candidate.is_null(){return Ok(());}
        let members=review.members.as_ref().ok_or("적합에 사용된 집단 누락")?;
        let borrowed=std::array::from_fn(|i|members[i].iter().map(|(id,used)|(id.as_str(),used)).collect());
        if candidate["context"]!=serde_json::from_str::<Value>(key).map_err(|_|"승인 후보 문맥 오류")?||
            !approval_members_match(candidate,&borrowed){
            return Err("적합에 사용된 집단 근거 불일치".into());
        }
        for (id,used) in &members[0]{
            let facts=self.facts.get(id).and_then(|(_,facts)|facts.as_ref())
                .filter(|_|self.consumed.contains(id)).ok_or("학습에 사용된 집단의 원장 근거 누락")?;
            if facts.candidate_orders(&candidate["context"])?.as_ref()!=Some(&used["trainingCounts"]){
                return Err("학습에 사용된 집단의 기여량 불일치".into());
            }
        }
        Ok(())
    }
    pub(crate) fn reserve(&mut self,conn:&mut Connection,key:&str,generation:i64,
        input:&str,holdout:&std::collections::BTreeSet<String>,consume:bool)->Result<bool,String>{
        self.refresh_before_write(conn)?;
        let behavior=if consume{rusqlite::TransactionBehavior::Immediate}else{rusqlite::TransactionBehavior::Deferred};
        let tx=conn.transaction_with_behavior(behavior).map_err(|e|e.to_string())?;
        self.check_version(&tx)?;
        let allowed=recognition_learning_store::reserve_fit_review(&tx,self.scope,key,generation,input,holdout,consume)?;
        tx.commit().map_err(|e|e.to_string())?;
         Ok(allowed)
    }
    // The only issuer of a persisted approval must have independently
    // established historical, representative, full-business evidence and
    // the separate E03/E04 authority. None has a trusted producer yet.
    // No request flag, stored diagnostic or synthetic fixture can mint it.
    fn authorized_fit(&self,tx:&rusqlite::Transaction<'_>,review:&crate::gateway::BoundFitReview,source:Option<&Value>)
        ->Result<Option<AuthorizedFit>,String>{
        let candidate=&review.report["probability"]["approvalReview"]["frozenCandidate"];
        if candidate.is_null(){return Ok(None);}
        let members=review.members.as_ref().ok_or("적합에 사용된 집단 누락")?;
        // A passing local improvement rule is necessary, not sufficient.
        // These are produced by the native engine, never caller JSON.
        let probability=&review.report["probability"];
        if probability["historicalProvenanceVerified"]!=true||
            probability["representativeLabelsVerified"]!=true||
            probability["approvalReview"]["otherVerifiedObservationProtection"]["fullBusinessRulesVerified"]!=true||
            probability["approvalReview"]["reason"]!="full_validation_and_operational_authorization_pending"{
            return Ok(None);
        }
        let Some(_authority)=operational_approval_authority()else{return Ok(None);};
        // Both independently verified evidence and the separate authority
        // are required. Neither positive proof producer exists today.
        let proposal=&review.report["probability"]["proposal"];
        let input=review.report["automaticReviewInput"].as_str().ok_or("승인 입력 식별 누락")?;
        if crate::gateway::StoredTypePolicy::decode(candidate,proposal,input).is_none(){return Ok(None);}
        // The current reference may have changed while the independent
        // replay ran. Do not replace a different or newly appeared record.
        let context=&candidate["context"];
        let clients=if context["client"].is_null(){
            // Include old references that vanished and newly appeared
            // slots. Count of stored slots is not count of valid policies.
            let mut clients=recognition_learning_store::approved_client_ids(tx,self.scope,&context["pattern"])?;
            clients.extend(review.current_inputs.iter().filter_map(|(c,_)|c.clone()));
            clients.sort();clients.dedup();
            clients
        }else{context["client"].as_str().into_iter().map(str::to_owned).collect()};
        let mut previous=None;
        for client in clients.iter().map(|id|Some(id.as_str())).chain(std::iter::once(None)){
            let key=json!({"pattern":context["pattern"],"task":"type","feature":null,"client":client}).to_string();
            let expected=review.current_inputs.iter().find(|(c,_)|c.as_deref()==client).map(|(_,input)|input.as_str());
            let selected=match recognition_learning_store::approved_slots(tx,self.scope,&key)?{
                Some(slots)=>select_live_approval(tx,self.scope,&key,slots,source.ok_or("승인 원본 확인 누락")?)?,
                None=>None,
            };
            if selected.as_ref().map(|(_,policy)|policy.reference_digest())!=expected{
                return Err("현재 승인 비교 기준 변경: 승인 보류".into());
            }
            if context["client"].as_str()==client{
                previous=selected.map(|(encoded,_)|encoded);
            }
        }
        let mut evidence=serde_json::Map::new();
        let state=source.ok_or("승인 원본 확인 누락")?;
        let ids=members.iter().flat_map(|part|part.keys().map(String::as_str)).collect::<Vec<_>>();
        let projections=learning_orders(state,&ids,true);
        let requested=self.request["orders"].as_array().ok_or("적합 원본 누락")?;
        let sources=requested.iter().filter_map(|entry|{
            let source=&entry["sourceOrder"];
            source["id"].as_str().map(|id|(id,source))
        }).collect::<BTreeMap<_,_>>();
        for ((role,(id,used)),order) in ["training","calibration","validation"].into_iter()
            .zip(members).flat_map(|(role,part)|part.iter().map(move |entry|(role,entry))).zip(&projections){
            let (fingerprint,proof)=if role=="training"{
                let (fingerprint,facts)=self.facts.get(id).ok_or("승인 근거 누락")?;
                (fingerprint.clone(),Some(facts.as_ref().ok_or("승인 기여 증명 누락")?.proof()?))
            }else{
                let input=sources.get(id.as_str()).ok_or("독립 검증 원본 누락")?;
                (recognition_learning_store::fingerprint(input)?,None)
            };
            if !crate::gateway::valid_used_order_evidence(used){
                return Err("사용 근거 누락".into());
            }
            let workflow=order.approval_boundary().ok_or("승인 업무 사건 경계 확인 보류")?;
            if evidence.insert(id.clone(),json!({"cohort":role,"fingerprint":fingerprint,"proof":proof,"used":used,"workflowBoundary":workflow})).is_some(){
                return Err("승인 집단 주문 중복".into());
            }
        }
        Ok(Some(AuthorizedFit{record:json!({"candidate":candidate,"proposal":proposal,
            "input":review.report["automaticReviewInput"],"contributionVersion":recognition_learning_store::contribution_version(),
            "businessRevision":source.and_then(|v|v["revision"].as_u64()).ok_or("승인 원본 개정 누락")?,
            "evidence":evidence}),previous}))
    }
    pub(crate) fn finish_bound(&mut self,conn:&mut Connection,business:&Path,key:&str,generation:i64,
        review:&crate::gateway::BoundFitReview)->Result<(),String>{
        if crate::business_state::authorized_business_write_path()?.canonicalize()
            .map_err(|_|"적합 원본 DB 식별 실패")?!=business{return Err("적합 원본 DB 변경".into());}
        self.finish_bound_business_inner(conn,business,key,generation,&review.report,Some(review))
    }
    pub(crate) fn finish(&mut self,conn:&mut Connection,business:&Path,key:&str,generation:i64,result:&Value)->Result<(),String>{
        if crate::business_state::authorized_business_write_path()?.canonicalize()
            .map_err(|_|"적합 원본 DB 식별 실패")?!=business{return Err("적합 원본 DB 변경".into());}
        self.finish_bound_business(conn,business,key,generation,result)
    }
    fn finish_bound_business(&mut self,conn:&mut Connection,business:&Path,key:&str,generation:i64,result:&Value)->Result<(),String>{
        self.finish_bound_business_inner(conn,business,key,generation,result,None)
    }
    fn finish_bound_business_inner(&mut self,conn:&mut Connection,business:&Path,key:&str,generation:i64,
        result:&Value,review:Option<&crate::gateway::BoundFitReview>)->Result<(),String>{
        let source=Connection::open_with_flags(business,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e|e.to_string())?;
        let revision:u64=source.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
            [],|r|r.get(0)).map_err(|e|e.to_string())?;
        if result["inputCoverage"]["businessRevision"].as_u64()!=Some(revision){return Err("적합 원본 개정 변경".into());}
        // Full source loading is needed only for an actually authorized
        // candidate. Keep it outside the audit write transaction.
        let approval_source=if operational_approval_authority().is_some()&&review.is_some_and(|r|{
            let p=&r.report["probability"];
            !p["approvalReview"]["frozenCandidate"].is_null()&&p["historicalProvenanceVerified"]==true&&
                p["representativeLabelsVerified"]==true&&
                p["approvalReview"]["otherVerifiedObservationProtection"]["fullBusinessRulesVerified"]==true&&
                p["approvalReview"]["reason"]=="full_validation_and_operational_authorization_pending"
        }){
            let state=crate::business_state::load()?;
            if state["revision"].as_u64()!=Some(revision){return Err("승인 원본 개정 변경".into());}
            Some(state)
        }else{None};
        if let Some(review)=review{
            // The report being committed must be the very report whose
            // actual producer membership was checked, not another JSON value.
            if !std::ptr::eq(result,&review.report){return Err("적합 결과와 사용 근거 연결 불일치".into());}
            self.validate_approval_members(key,review)?;
        }
        self.refresh_before_write(conn)?;
        // No approval-specific source load or slot scan for an ordinary
        // diagnostic. Prepare a genuinely eligible approval in a read
        // snapshot, then retain the existing audit version check across
        // the final write boundary.
        let mut approval_held=false;
        let mut approval=if let Some(review)=review{
            if approval_source.is_some(){
                let read=conn.unchecked_transaction().map_err(|e|e.to_string())?;
                self.check_version(&read)?;
                let prepared=self.authorized_fit(&read,review,approval_source.as_ref());
                read.commit().map_err(|e|e.to_string())?;
                match prepared{
                    Ok(value)=>value,
                    Err(error)=>{eprintln!("승인 준비 보류: {error}");approval_held=true;None}
                }
            }else{None}
        }else{
            if !result["probability"]["approvalReview"]["frozenCandidate"].is_null(){
                return Err("네이티브 후보 근거 누락".into());
            }
            None
        };
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|e.to_string())?;
        if PreviewStore::fit_source_version(&tx)?!=self.version{
            // Recheck the actual diagnostic inputs. A prepared approval
            // still belongs to the earlier reference snapshot.
            self.refresh(&tx)?;
            if approval.take().is_some(){approval_held=true;}
        }
        self.check_version(&tx)?;
        let mut source_guard=if approval.is_some(){
            match lock_approval_source(business,revision){
                Ok(guard)=>Some(guard),
                Err(error)=>{eprintln!("승인 저장 잠금 보류: {error}");approval=None;approval_held=true;None}
            }
        }else{None};
        let latest:u64=source.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",
            [],|r|r.get(0)).map_err(|e|e.to_string())?;
        if latest!=revision{return Err("적합 저장 직전 원본 개정 변경".into());}
        if let Some(approved)=approval.as_ref(){
            tx.execute_batch("SAVEPOINT approval_finish").map_err(|e|e.to_string())?;
            let stored=recognition_learning_store::finish_bound_fit_review(&tx,self.scope,key,generation,result,Some(approved),approval_source.as_ref());
            if let Err(error)=stored{
                tx.execute_batch("ROLLBACK TO approval_finish; RELEASE approval_finish").map_err(|e|e.to_string())?;
                source_guard.take();
                eprintln!("승인 확정 보류: {error}");
                approval_held=true;
            }else{
                tx.execute_batch("RELEASE approval_finish").map_err(|e|e.to_string())?;
                tx.commit().map_err(|e|e.to_string())?;
                drop(source_guard);
                return Ok(());
            }
        }
        // No authorization is minted by a diagnostic. If a separate
        // approval-only operation failed, preserve the completed genuine
        // diagnostic and the already-consumed independent input.
        let mut held;
        let diagnostic=if approval_held{
            held=result.clone();
            held["probability"]["approvalReview"]["reason"]=json!("approval_finalization_held");
            &held
        }else{result};
        recognition_learning_store::finish_bound_fit_review(&tx,self.scope,key,generation,diagnostic,None,None)?;
        tx.commit().map_err(|e|e.to_string())?;
        drop(source_guard);
        Ok(())
    }
}

// Tests use an isolated SQLite transaction and the shared contribution reader.
#[cfg(test)]
fn verified_candidate_orders_in(tx:&rusqlite::Transaction<'_>,scope:&str,
    orders:&[&Value],key:&Value)->Result<BTreeMap<String,Value>,String>{
    verified_candidate_orders_with(orders,|order,id|{
        let digest=recognition_learning_store::fingerprint(order)?;
        let Some(facts)=recognition_learning_store::verified_facts(tx,scope,id,&digest)?else{return Ok(None);};
        Ok(Some(facts.candidate_orders(key)?.unwrap_or(Value::Null)))
    })
}
fn verified_candidate_orders_with(orders:&[&Value],
    mut counts:impl FnMut(&Value,&str)->Result<Option<Value>,String>)->Result<BTreeMap<String,Value>,String>{
    let mut result=BTreeMap::new();
    for order in orders{
        let id=order["id"].as_str().ok_or("학습 주문 ID 누락")?;
        if let Some(value)=counts(order,id)?{result.insert(id.to_owned(),value);}
    }
    Ok(result)
}
#[cfg(test)]
mod pattern_learning_lifecycle_tests{
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn partial_recorrection_preserves_unrelated_persisted_learning_facts(){
        let raw="가 GT-1 2개";
        let source=|token:&str,field:&str|{
            let start=raw[..raw.find(token).unwrap()].encode_utf16().count();
            json!({"start":start,"end":start+token.encode_utf16().count(),"text":token,"field":field})
        };
        let name=source("가","name");let product=source("GT-1","product");let quantity=source("2개","quantity");
        let row=json!({"id":"r","name":"가","sources":[name],"items":[{"id":"i","name":"GT-1",
            "productId":"p","quantity":2,"quantityConfirmed":true,"sources":[product,quantity]}]});
        let candidates=[(&name,"name","가"),(&product,"product","GT-1"),(&quantity,"quantity","2")]
            .into_iter().map(|(s,kind,value)|json!({"start":s["start"],"end":s["end"],"text":s["text"],
                "kind":kind,"value":value})).collect::<Vec<_>>();
        let pattern=json!({"version":1,"roles":[1,8,16]});
        let first=json!({"recipients":[row],"candidates":candidates,
            "documentStructure":{"schemaVersion":2,"pattern":pattern,
                "slots":[{"start":name["start"],"line":0,"scalar":0,"paragraph":0},
                    {"start":product["start"],"line":0,"scalar":2,"paragraph":0},
                    {"start":quantity["start"],"line":0,"scalar":7,"paragraph":0}],"repeats":[]}});
        let mut state=json!({"orders":[{"id":"a","confirmedAt":"2026-01-01T00:00:00Z","raw":raw,"clientId":"c",
            "recipients":[row],"confirmationSnapshot":{"at":"2026-01-01T00:00:00Z","raw":raw,"recipients":[row],
            "data":{"clientId":"c"},"recognitionBaseline":{"schemaVersion":1,"auditEventIds":[],"initialAnalysis":first}}}],
            "workflow":{"groups":[{"id":"g"}],"shipments":[{"id":"s","orderId":"a","groupId":"g","step":1}],"events":[]}});
        let path=std::env::temp_dir().join(format!("bando-learning-recovery-{}-{}.sqlite3",
            std::process::id(),chrono::Utc::now().timestamp_nanos_opt().unwrap()));
        let mut conn=Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        recognition_learning_store::prepare(&conn).unwrap();
        conn.execute_batch("CREATE TABLE reception_edit_audit(
            id TEXT PRIMARY KEY,order_id TEXT NOT NULL,source_raw TEXT NOT NULL,
            initial_analysis_json TEXT NOT NULL,before_rows_json TEXT NOT NULL,
            after_rows_json TEXT NOT NULL,recorded_at TEXT NOT NULL,context_json TEXT);").unwrap();
        // Independent handles must not both own the automatic fit consumer.
        let lock_path=path.with_extension("fit-lock");
        let owner=PreviewStore::fit_review_lock(&lock_path).unwrap();
        let contender=fs::OpenOptions::new().read(true).write(true).open(&lock_path).unwrap();
        assert!(contender.try_lock().is_err());
        drop(owner);
        contender.try_lock().unwrap();
        drop(contender);
        fs::remove_file(&lock_path).unwrap();
        // Reuse the actual source projection and verify that unrelated
        // writes do not invalidate it, while a changed audit does.
        conn.execute("INSERT INTO reception_edit_audit VALUES('baseline','a','가','{}','[]','[]','2026-01-01T00:00:00Z',NULL)",[]).unwrap();
        let mut input=learning_input(&state,"a");
        attach_learning_audit(&conn,&mut input).unwrap();
        let request=json!({"orders":[{"sourceOrder":input}]});
        let version=PreviewStore::fit_source_version(&conn).unwrap();
        let planned=[None,Some("c".to_owned()),Some("client-b".to_owned())].into_iter().collect();
        let mut review=FitReviewInputs::new(&request,"test",version,planned,Default::default());
        conn.execute_batch("CREATE TABLE fit_version_test(x INTEGER)").unwrap();
        review.begin(&conn,None).unwrap();
        let external=Connection::open(&path).unwrap();
        external.execute("INSERT INTO fit_version_test VALUES(1)",[]).unwrap();
        review.begin(&conn,None).unwrap();
        external.execute("INSERT INTO reception_edit_audit VALUES('changed','a','가','{}','[]','[]','2026-01-01T00:00:00Z',NULL)",[]).unwrap();
        assert!(review.begin(&conn,None).is_err());
        let checked=review.audit_version;
        assert_ne!(review.version,checked);
        assert!(review.begin(&conn,Some("c")).is_err());
        assert_eq!(review.audit_version,checked);
        review.begin(&conn,Some("client-b")).unwrap();
        assert_eq!(review.version,checked);
        assert!(review.begin(&conn,Some("c")).is_err());
        // Even after an independent consumer accepts the version, the
        // changed input remains blocked for every potentially affected one.
        assert!(review.begin(&conn,None).is_err());
        external.execute("DELETE FROM reception_edit_audit WHERE id='changed'",[]).unwrap();
        review.begin(&conn,None).unwrap();
        // Same ID and count as the original snapshot, but different data.
        external.execute("UPDATE reception_edit_audit SET source_raw='different' WHERE id='baseline'",[]).unwrap();
        assert!(review.begin(&conn,Some("c")).is_err());
        review.begin(&conn,Some("client-b")).unwrap();
        assert!(review.begin(&conn,None).is_err());
        external.execute("UPDATE reception_edit_audit SET source_raw='가' WHERE id='baseline'",[]).unwrap();
        review.begin(&conn,None).unwrap();
        // Once the common and c consumers end, B has no audit dependency
        // on this order. An actual changed row must not be re-read for B.
        review.end(None);
        review.begin(&conn,Some("c")).unwrap();
        review.end(Some("c"));
        external.execute("UPDATE reception_edit_audit SET source_raw='different' WHERE id='baseline'",[]).unwrap();
        review.begin(&conn,Some("client-b")).unwrap();
        assert!(review.changed_audits.is_empty());
        assert!(review.begin(&conn,Some("c")).is_err());
        // Initial preparation must keep invalid evidence distinct from
        // an empty audit and must not convert missing tables into row errors.
        let mut input=learning_input(&state,"a");
        input["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]=
            json!({"catalogInputDigest":"0".repeat(64),"analysisAt":"2025-12-31T00:00:00Z"});
        external.execute("UPDATE reception_edit_audit SET initial_analysis_json='not-json' WHERE id='baseline'",[]).unwrap();
        let mut sources=vec![input];
        let failed=PreviewStore::read_learning_sources(&conn,&mut sources,true).unwrap();
        assert_eq!(failed,[Some("c".to_owned())].into_iter().collect());
        assert!(sources[0]["recognitionAuditEvents"].is_null());
        assert!(PreviewStore::read_learning_sources(&conn,&mut sources,false).is_err());
        let failed_request=json!({"orders":[{"sourceOrder":sources[0]}]});
        let planned=[None,Some("c".to_owned()),Some("client-b".to_owned())].into_iter().collect();
        let mut blocked=FitReviewInputs::new(&failed_request,"test",PreviewStore::fit_source_version(&conn).unwrap(),planned,failed);
        assert!(blocked.begin(&conn,None).is_err());
        assert!(blocked.begin(&conn,Some("c")).is_err());
        blocked.begin(&conn,Some("client-b")).unwrap();
        assert!(PreviewStore::read_learning_sources(&Connection::open_in_memory().unwrap(),&mut sources,true).is_err());
        // Remove the isolated audit fixture before the lifecycle checks.
        external.execute("DELETE FROM reception_edit_audit WHERE id='baseline'",[]).unwrap();
        drop(external);
        conn.execute_batch("DROP TABLE fit_version_test").unwrap();
        assert_eq!(PreviewStore::learning_source_candidates(&state,&pattern,None).len(),1);
        let other_scope=[Some("client-b".to_owned())].into_iter().collect();
        assert!(PreviewStore::learning_source_candidates(&state,&pattern,Some(&other_scope)).is_empty());
        let common_scope=[None,Some("client-b".to_owned())].into_iter().collect();
        assert_eq!(PreviewStore::learning_source_candidates(&state,&pattern,Some(&common_scope)).len(),1);
        // The upper-bound phase has no audit connection or backup path.
        // All insufficient contexts return an empty heavy preparation input.
        let empty_audit=Connection::open_in_memory().unwrap();
        let mut early_state=state.clone();
        early_state["revision"]=json!(1);
        let source=&mut early_state["orders"][0]["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"];
        source["recognitionContext"]=json!({"analysisAt":"2025-12-31T00:00:00Z",
            "catalogInputDigest":"0".repeat(64)});
        let query=json!({"pattern":pattern,"task":"type","initialReview":true});
        let scope=[None,Some("c".to_owned()),Some("client-b".to_owned())].into_iter().collect();
        let (sources,early)=crate::gateway::prepare_learning_sources(&query,&early_state,&scope).unwrap();
        assert!(sources.is_empty());
        for (client,upper) in [(None,1),(Some("c".to_owned()),1),(Some("client-b".to_owned()),0)]{
            let result=&early[&client];
            assert_eq!(result["inputCoverage"]["sourceUpperBoundOrders"],upper);
            assert!(result["inputCoverage"]["matchedOrders"].is_null());
            assert_eq!(result["initialReview"]["reason"],"insufficient_source_order_upper_bound");
        }
        let (sources,other_early)=crate::gateway::prepare_learning_sources(&query,&early_state,&other_scope).unwrap();
        assert!(sources.is_empty());
        assert_eq!(other_early[&Some("client-b".to_owned())]["inputCoverage"]["sourceUpperBoundOrders"],0);
        assert_eq!(other_early.len(),1);
        let summaries=std::cell::Cell::new(0usize);
        let summarize=|input:&Value|{
            summaries.set(summaries.get()+1);
            crate::gateway::summarize_learning_for_test(input)
        };
        let persist=|conn:&mut Connection,state:&Value|{
            recover_learning_in(conn,"test",state,None,&summarize,||Ok(())).unwrap();
            recognition_learning_store::pattern_totals(conn,"test",&pattern).unwrap()
        };
        // First fail on malformed JSON and on a stored row's wrong type.
        // A fresh ledger processes untracked orders in state-array order.
        for (id,shipment) in [("1-bad-type","bad-type-shipment"),("0-broken","broken-shipment")]{
            let mut broken=state["orders"].as_array().unwrap().last().unwrap().clone();
            broken["id"]=json!(id);
            state["orders"].as_array_mut().unwrap().insert(0,broken);
            state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                "id":shipment,"orderId":id,"groupId":"g","step":1}));
        }
        conn.execute("INSERT INTO reception_edit_audit VALUES(
            'broken','0-broken','invalid','not-json','[]','[]','2026-01-01T00:00:00Z',NULL)",[]).unwrap();
        // SQLite TEXT affinity permits a BLOB; inject it only into the test
        // audit row, not the shared schema or a real business database.
        conn.execute("INSERT INTO reception_edit_audit VALUES(
            'bad-type','1-bad-type',X'80','{}','[]','[]','2026-01-01T00:00:00Z',NULL)",[]).unwrap();
        assert!(recover_learning_in(&mut conn,"test",&state,None,|input|{
            assert_eq!(input["id"],"a");
            let other=Connection::open(&path).unwrap();
            // Both failures have already committed pending, and a has not
            // yet been sealed. An early return cannot satisfy this assertion.
            assert_eq!(other.query_row("SELECT count(*) FROM recognition_learning_pending
                WHERE scope='test' AND order_id IN ('0-broken','1-bad-type')",[],|r|r.get::<_,i64>(0)).unwrap(),2);
            assert_eq!(other.query_row("SELECT count(*) FROM recognition_learning_fingerprints
                WHERE scope='test' AND order_id='a'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
            summarize(input)
        },||Ok(())).is_err());
        assert_eq!(conn.query_row("SELECT count(*) FROM recognition_learning_pending
            WHERE scope='test' AND order_id IN ('0-broken','1-bad-type')",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        assert_eq!(summaries.get(),1);
        let input=learning_input(&state,"a");
        let digest=recognition_learning_store::fingerprint(&input).unwrap();
        let tx=conn.transaction().unwrap();
        assert!(recognition_learning_store::cached_count(&tx,"test","a",&digest).unwrap().is_some_and(|n|n>0));
        tx.commit().unwrap();
        // The same committed recovery delta must publish a durable
        // review notification even when other orders were deferred.
        let pending=recognition_learning_store::pending_fit_reviews(&conn,"test").unwrap();
        assert!(!pending.is_empty());
        let mut reopened=Connection::open(&path).unwrap();
        assert_eq!(recognition_learning_store::pending_fit_reviews(&reopened,"test").unwrap(),pending);
        // Reuse a real pending context from the existing recovery fixture.
        // The isolated writer uses the same revision/version/CAS transaction
        // body as production without rebinding the process's business DB.
        {
            let (key,generation)=&pending[0];
            let context:Value=serde_json::from_str(key).unwrap();
            let client=context["client"].as_str();
            let result=&early[&client.map(str::to_owned)];
            // An existing writer's reserved lock must not prevent the
            // read-only preflight, but must prevent actual reservation.
            // Reuse the two handles to this isolated pending-context DB.
            let empty=Value::Null;
            let mut lock_check=FitReviewInputs::new(&empty,"test",PreviewStore::fit_source_version(&reopened).unwrap(),
                [client.map(str::to_owned)].into_iter().collect(),Default::default());
            lock_check.begin(&reopened,client).unwrap();
            let timeout:u64=reopened.query_row("PRAGMA busy_timeout",[],|r|r.get(0)).unwrap();
            reopened.busy_timeout(Duration::ZERO).unwrap();
            let holdout=std::collections::BTreeSet::from(["test-held".to_owned()]);
            let writer=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
            assert!(lock_check.reserve(&mut reopened,key,*generation,"test-input",&holdout,false).unwrap());
            let error=lock_check.reserve(&mut reopened,key,*generation,"test-input",&holdout,true).unwrap_err();
            assert!(error.contains("database is locked"),"{error}");
            writer.rollback().unwrap();
            reopened.busy_timeout(Duration::from_millis(timeout)).unwrap();
            assert!(lock_check.reserve(&mut reopened,key,generation+1,"test-input",&holdout,false).is_err());
            assert_eq!(recognition_learning_store::pending_fit_reviews(&reopened,"test").unwrap(),pending);
            let feature:i64=conn.query_row("SELECT feature_version FROM recognition_learning_fit_review
                WHERE scope='test' AND context_key=?1",[key],|r|r.get(0)).unwrap();
            let mut isolated=Connection::open_in_memory().unwrap();
            recognition_learning_store::prepare(&isolated).unwrap();
            isolated.execute("INSERT INTO recognition_learning_fit_review(scope,feature_version,context_key,generation)
                VALUES('test',?1,?2,?3)",rusqlite::params![feature,key,generation]).unwrap();
            let business=path.with_extension("business.sqlite3");
            let db=Connection::open(&business).unwrap();
            db.execute_batch("CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
                INSERT INTO app_state VALUES(1,'{\"revision\":1}');").unwrap();
            let empty=Value::Null;
            let mut inputs=FitReviewInputs::new(&empty,"test",PreviewStore::fit_source_version(&isolated).unwrap(),
                [client.map(str::to_owned)].into_iter().collect(),Default::default());
            inputs.begin(&isolated,client).unwrap();
            assert!(inputs.finish_bound_business(&mut isolated,&business,key,generation+1,result).is_err());
            db.execute("UPDATE app_state SET payload='{\"revision\":2}'",[]).unwrap();
            assert!(inputs.finish_bound_business(&mut isolated,&business,key,*generation,result).is_err());
            db.execute("UPDATE app_state SET payload='{\"revision\":1}'",[]).unwrap();
            assert_eq!(recognition_learning_store::pending_fit_reviews(&isolated,"test").unwrap(),vec![(key.clone(),*generation)]);
            // A claimed candidate without the actual native reservation
            // is rejected at the same writer boundary, not approved by JSON.
            let mut malformed=result.clone();
            malformed["probability"]["approvalReview"]=json!({"frozenCandidate":{}});
            assert!(inputs.finish_bound_business(&mut isolated,&business,key,*generation,&malformed)
                .unwrap_err().contains("네이티브 후보 근거 누락"));
            assert_eq!(recognition_learning_store::pending_fit_reviews(&isolated,"test").unwrap(),vec![(key.clone(),*generation)]);
            inputs.finish_bound_business(&mut isolated,&business,key,*generation,result).unwrap();
            assert!(recognition_learning_store::pending_fit_reviews(&isolated,"test").unwrap().is_empty());
            let tx=isolated.transaction().unwrap();
            assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
            tx.commit().unwrap();
            assert!(operational_approval_authority().is_none());
            // The fixture has no clients array: catalog projection fails
            // before backup lookup. Verify that exact downstream error.
            let sources=PreviewStore::learning_source_candidates(&early_state,&pattern,None);
            let error=crate::gateway::prepare_learning_review(&query,Path::new(""),&early_state,sources,Some(&empty_audit))
                .expect_err("catalog projection must fail before backup lookup");
            assert_eq!(error,"거래처 인덱스에는 clients 배열이 필요합니다.");
            assert!(recognition_learning_store::pending_fit_reviews(&isolated,"test").unwrap().is_empty());
            let stored:String=isolated.query_row("SELECT diagnostic FROM recognition_learning_fit_review
                WHERE scope='test' AND context_key=?1",[key],|r|r.get(0)).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(),*result);
            drop(db);
            fs::remove_file(&business).unwrap();
        }
        // Real sealed input, two exact context reads, one lazily retained
        // proof. Unrelated writes may be revalidated without changing it.
        let mut input=learning_input(&state,"a");
        attach_learning_audit(&conn,&mut input).unwrap();
        let request=json!({"orders":[{"sourceOrder":input}]});
        let source=&request["orders"][0]["sourceOrder"];
        let key:Value=serde_json::from_str(&pending[0].0).unwrap();
        let mut shared=FitReviewInputs::new(&request,"test",PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        assert!(shared.facts.is_empty());
        shared.begin(&conn,None).unwrap();
        let first=shared.read(&conn,&[source],&key).unwrap();
        assert!(first["a"].is_object());
        assert_eq!(shared.facts.len(),1);
        shared.begin(&conn,None).unwrap();
        let mut other=key.clone();other["client"]=json!("not-this-client");
        assert!(shared.read(&conn,&[source],&other).unwrap()["a"].is_null());
        assert_eq!(shared.facts.len(),1);
        shared.begin(&conn,None).unwrap();
        assert_eq!(shared.read(&conn,&[source],&key).unwrap(),first);
        reopened.execute_batch("CREATE TABLE fit_unrelated_write(x INTEGER)").unwrap();
        shared.refresh_before_write(&conn).unwrap();
        assert_eq!(shared.read(&conn,&[source],&key).unwrap(),first);
        {
            let tx=reopened.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,"test","a").unwrap();
            tx.commit().unwrap();
        }
        assert!(shared.refresh_before_write(&conn).is_err());
        reopened.execute("DELETE FROM recognition_learning_pending WHERE scope='test' AND order_id='a'",[]).unwrap();
        shared.refresh_before_write(&conn).unwrap();
        reopened.execute_batch("DROP TABLE fit_unrelated_write").unwrap();
        drop(reopened);
        state["orders"].as_array_mut().unwrap().retain(|o|o["id"]=="a");
        state["workflow"]["shipments"].as_array_mut().unwrap().retain(|s|s["orderId"]=="a");
        let amount=|facts:&Vec<Value>,task:&str,metric:&str,candidate:&str|->i64{
            facts.iter().filter(|f|f["metric"]==metric&&f["candidate"]==candidate
                &&serde_json::from_str::<Value>(f["key"].as_str().unwrap()).unwrap()["task"]==task)
                .filter_map(|f|f["amount"].as_i64()).sum()
        };
        let initial=persist(&mut conn,&state);
        // A storage/schema failure is not a damaged order: stop without
        // marking the otherwise valid orders pending.
        conn.execute_batch("ALTER TABLE reception_edit_audit RENAME TO unavailable_audit").unwrap();
        assert!(recover_learning_in(&mut conn,"test",&state,None,&summarize,||Ok(())).is_err());
        assert_eq!(conn.query_row("SELECT count(*) FROM recognition_learning_pending
            WHERE scope='test'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        conn.execute_batch("ALTER TABLE unavailable_audit RENAME TO reception_edit_audit").unwrap();
        let unchanged=summaries.get();
        assert_eq!(persist(&mut conn,&state),initial);
        assert_eq!(summaries.get(),unchanged);
        {
            let tx=conn.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,"test","a").unwrap();
            recognition_learning_store::mark_pending(&tx,"other-scope","unrelated").unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(persist(&mut conn,&state),initial);
        assert_eq!(summaries.get(),unchanged+1);
        conn.execute("UPDATE recognition_learning_fingerprints SET contribution_version=0
            WHERE scope='test' AND order_id='a'",[]).unwrap();
        assert_eq!(persist(&mut conn,&state),initial);
        assert_eq!(summaries.get(),unchanged+2);
        // A foreground writer may complete the same order while recovery
        // prepares it. The recheck must skip a second fingerprint write.
        {
            let tx=conn.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,"test","a").unwrap();
            tx.commit().unwrap();
        }
        recover_learning_in(&mut conn,"test",&state,None,|input|{
            let report=summarize(input)?;
            let mut other=Connection::open(&path).unwrap();
            let tx=other.transaction().unwrap();
            let prepared=recognition_learning_store::prepare_order(input,&report)?;
            recognition_learning_store::apply(&tx,"test",&prepared)?;
            tx.commit().unwrap();
            other.execute_batch("CREATE TRIGGER no_second_recovery BEFORE UPDATE ON recognition_learning_fingerprints
                WHEN OLD.order_id='a' BEGIN SELECT RAISE(ABORT,'duplicate recovery'); END;").unwrap();
            Ok(report)
        },||Ok(())).unwrap();
        conn.execute_batch("DROP TRIGGER no_second_recovery").unwrap();
        assert_eq!(recognition_learning_store::pattern_totals(&conn,"test",&pattern).unwrap(),initial);
        // An independently committed audit edit changes the input without
        // a business revision change. A prepared contribution must not seal.
        {
            let tx=conn.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,"test","a").unwrap();
            tx.commit().unwrap();
        }
        assert!(recover_learning_in(&mut conn,"test",&state,None,|input|{
            let report=summarize(input)?;
            let other=Connection::open(&path).unwrap();
            other.execute("INSERT INTO reception_edit_audit VALUES(
                'late','a','changed','{}','[]','[]','2026-01-02T00:00:00Z',NULL)",[]).unwrap();
            Ok(report)
        },||Ok(())).is_err());
        assert!(recognition_learning_store::pattern_totals(&conn,"test",&pattern).is_err());
        conn.execute("DELETE FROM reception_edit_audit WHERE id='late'",[]).unwrap();
        assert_eq!(persist(&mut conn,&state),initial);
        assert_eq!(amount(&initial,"type","weakCandidates","name"),1);
        assert_eq!(amount(&initial,"product","weakCandidates","p"),1);
        assert_eq!(amount(&initial,"quantity","weakCandidates","2"),1);
        assert_eq!(amount(&initial,"quantity_link","weakCandidates","previous"),1);
        let mut changed=row.clone();changed["items"][0]["quantity"]=json!(3);
        state["orders"][0]["recipients"][0]=changed.clone();
        state["workflow"]["events"]=json!([{"action":"확정 주문 수정","reason":"quantity",
            "at":"2026-01-02T00:00:00Z","shipmentIds":["s"],"before":row,"after":changed}]);
        // Fail after the delta has modified facts but before its fingerprint
        // seals. Pending must survive while the old contribution rolls back.
        let previous_fingerprint:String=conn.query_row("SELECT fingerprint FROM recognition_learning_fingerprints
            WHERE scope='test' AND order_id='a'",[],|r|r.get(0)).unwrap();
        let previous_proof:String=conn.query_row("SELECT digest FROM recognition_learning_fact_proofs
            WHERE scope='test' AND order_id='a'",[],|r|r.get(0)).unwrap();
        let previous_quantity_facts:i64=conn.query_row("SELECT count(*) FROM recognition_learning_facts
            WHERE scope='test' AND order_id='a' AND metric='weakCandidates' AND candidate='2'",
            [],|r|r.get(0)).unwrap();
        assert!(previous_quantity_facts>0);
        conn.execute_batch("CREATE TRIGGER fail_recovery_delta BEFORE UPDATE ON recognition_learning_fingerprints
            WHEN OLD.order_id='a' BEGIN SELECT RAISE(ABORT,'isolated write failure'); END;").unwrap();
        // a is already tracked; the new independent order follows it.
        let mut next=state["orders"][0].clone();
        next["id"]=json!("z-after-write-failure");
        next["recipients"]=next["confirmationSnapshot"]["recipients"].clone();
        state["orders"].as_array_mut().unwrap().push(next);
        state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
            "id":"next-shipment","orderId":"z-after-write-failure","groupId":"g","step":1}));
        let pending_before=recognition_learning_store::pending_fit_reviews(&conn,"test").unwrap();
        let visited=std::cell::RefCell::new(Vec::new());
        assert!(recover_learning_in(&mut conn,"test",&state,None,|input|{
            let id=input["id"].as_str().unwrap();
            visited.borrow_mut().push(id.to_owned());
            if id=="z-after-write-failure"{
                let other=Connection::open(&path).unwrap();
                assert_eq!(other.query_row("SELECT count(*) FROM recognition_learning_pending
                    WHERE scope='test' AND order_id='a'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
                assert_eq!(other.query_row("SELECT count(*) FROM recognition_learning_fingerprints
                    WHERE scope='test' AND order_id='z-after-write-failure'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
            }
            summarize(input)
        },||Ok(())).is_err());
        assert_eq!(*visited.borrow(),vec!["a".to_owned(),"z-after-write-failure".to_owned()]);
        let pending_after=recognition_learning_store::pending_fit_reviews(&conn,"test").unwrap();
        assert!(!pending_before.is_empty());
        assert_eq!(pending_after,pending_before.into_iter().map(|(key,generation)|(key,generation+1)).collect::<Vec<_>>());
        let next_input=learning_input(&state,"z-after-write-failure");
        let next_digest=recognition_learning_store::fingerprint(&next_input).unwrap();
        let tx=conn.transaction().unwrap();
        assert!(recognition_learning_store::cached_count(&tx,"test","z-after-write-failure",&next_digest)
            .unwrap().is_some_and(|n|n>0));
        tx.commit().unwrap();
        assert_eq!(conn.query_row("SELECT fingerprint FROM recognition_learning_fingerprints
            WHERE scope='test' AND order_id='a'",[],|r|r.get::<_,String>(0)).unwrap(),previous_fingerprint);
        assert_eq!(conn.query_row("SELECT digest FROM recognition_learning_fact_proofs
            WHERE scope='test' AND order_id='a'",[],|r|r.get::<_,String>(0)).unwrap(),previous_proof);
        assert_eq!(conn.query_row("SELECT count(*) FROM recognition_learning_facts
            WHERE scope='test' AND order_id='a' AND metric='weakCandidates' AND candidate='2'",
            [],|r|r.get::<_,i64>(0)).unwrap(),previous_quantity_facts);
        assert!(recognition_learning_store::pattern_totals(&conn,"test",&pattern).is_err());
        conn.execute_batch("DROP TRIGGER fail_recovery_delta").unwrap();
        state["orders"].as_array_mut().unwrap().pop();
        state["workflow"]["shipments"].as_array_mut().unwrap().pop();
        let partial=persist(&mut conn,&state);
        assert_eq!(amount(&partial,"type","weakCandidates","name"),1);
        assert_eq!(amount(&partial,"product","weakCandidates","p"),1);
        assert_eq!(amount(&partial,"quantity","weakCandidates","2"),0);
        assert_eq!(amount(&partial,"quantity_link","weakCandidates","previous"),0);
        assert_eq!(amount(&partial,"quantity","explicitPositiveCandidates","3"),0);
        assert_eq!(amount(&partial,"quantity","pendingCorrectionCount",""),1);
        assert_eq!(persist(&mut conn,&state),partial);
        state["workflow"]["shipments"][0]["step"]=json!(0);
        assert!(persist(&mut conn,&state).is_empty());
        let unchanged=summaries.get();
        assert!(persist(&mut conn,&state).is_empty());
        assert_eq!(summaries.get(),unchanged);
        state["orders"]=json!([]);
        assert!(persist(&mut conn,&state).is_empty());
        assert_eq!(summaries.get(),unchanged+1);
        assert!(persist(&mut conn,&state).is_empty());
        assert_eq!(summaries.get(),unchanged+1);
        drop(conn);
        let _=std::fs::remove_file(&path);
    }
    #[test]
    fn requested_type_learning_uses_native_assignment_and_audit(){
        use crate::gateway::{LocalGateway,BandoGateway,ReadOperation,rules};
        // Run the real worker in a single-test child process. Its path
        // bindings never alter the parent or another parallel test.
        if let Some(root)=std::env::var_os("BANDO_TEST_NATIVE_WORKER_ROOT"){
            let root=PathBuf::from(root).canonicalize().unwrap();
            assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()));
            assert!(root.file_name().unwrap().to_string_lossy().starts_with("bando-native-worker-"));
            assert_eq!(crate::business_state::authorized_business_write_path().unwrap().canonicalize().unwrap(),
                root.join("bando-native-worker.sqlite3"));
            assert_eq!(PreviewStore::directory().unwrap(),root.join("BANDO-HUB-egui-preview"));
            crate::gateway::run_learning_worker_for_test();
            return;
        }
        let client=json!({"id":"c","name":"가상 거래처","tier":"wholesale","payment":"POSTPAID",
            "address":"서울특별시 강남구 테헤란로 1","phone":"02-1234-5678","active":true,
            "shippingFeeExcluded":false,"overrides":{}});
        let mut second_client=client.clone();
        second_client["id"]=json!("d");
        second_client["name"]=json!("가상 제이 거래처");
        second_client["phone"]=json!("02-2345-6789");
        let catalog=json!({"revision":1,"products":[
            {"id":"p709","code":"709","name":"709 / 타공 상판","category":"보면대","origin":"FACTORY",
             "active":true,"salesChannelIds":["channel:learning-fixture"],"defaultColor":"Black","variants":[{"id":"v709","color":"Black","wholesale":30000}]},
            {"id":"p709-1","code":"709-1","name":"709-1 / 비타공 상판","category":"보면대","origin":"FACTORY",
             "active":true,"salesChannelIds":["channel:learning-fixture"],"defaultColor":"Black","variants":[{"id":"v709-1","color":"Black","wholesale":30000}]}
        ],"aliases":[],"clients":[client,second_client]});
        // Use the worker's real catalog projection at original analysis time.
        // Keep the complete business catalog for the manual rules.
        let mut worker_state=catalog.clone();
        for field in ["orders","queue","exports"]{worker_state[field]=json!([]);}
        worker_state["shipping"]=json!({"epoch":1,"productRules":{"p709":{"version":"v1","fees":{"1":3000},"maxBundle":4,"maxConfirmed":true}}});
        // The actual B2B first-confirmation gate also applies to this
        // isolated learning fixture. Keep its catalog and worker authority aligned.
        worker_state["settings"]=json!({
            "businessProfiles":[{"id":"business:learning-fixture","name":"가상 학습 사업자","active":true}],
            "salesChannels":[{"id":"channel:learning-fixture","name":"가상 B2B 접수","platform":"B2B 접수","businessId":"business:learning-fixture","active":true}]
        });
        worker_state["workflow"]=json!({"groups":[],"shipments":[],"events":[]});
        let analysis_catalog=crate::gateway::learning_catalog_for_test(&worker_state).unwrap();
        // Use the production reception analysis and its original manual
        // client context writer. Only the catalog transport is isolated.
        struct FixtureAnalysisGateway<'a>(&'a Value);
        impl BandoGateway for FixtureAnalysisGateway<'_>{
            fn load_catalog(&self)->Result<Value,String>{Ok(self.0.clone())}
            fn load_working_source(&self)->Result<WorkingSource,String>{Err("fixture analysis is read-only".into())}
            fn save_working_source(&self,_:&WorkingSource)->Result<u64,String>{Err("fixture analysis is read-only".into())}
            fn execute(&self,operation:ReadOperation,payload:Value)->Result<Value,String>{
                LocalGateway.execute(operation,payload)
            }
        }
        let analysis_gateway=FixtureAnalysisGateway(&analysis_catalog);
        let root=std::env::temp_dir().join(format!("bando-native-worker-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let root=root.canonicalize().unwrap();
        let preview=root.join("BANDO-HUB-egui-preview");
        std::fs::create_dir(&preview).unwrap();
        let path=preview.join("egui-preview.sqlite3");
        let business=root.join("bando-native-worker.sqlite3");
        let db=Connection::open(&business).unwrap();
        db.execute_batch(include_str!("test_workspace_schema.sql")).unwrap();
        db.execute("INSERT INTO app_state(id,payload) VALUES(1,?1)",
            [json!({"revision":1}).to_string()]).unwrap();
        drop(db);
        let scope_value=learning_scope(&business.canonicalize().unwrap());
        let scope=scope_value.as_str();
        let audit_db=Connection::open(&path).unwrap();
        audit_db.execute_batch("CREATE TABLE preview_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);").unwrap();
        audit_db.execute("INSERT INTO preview_meta(key,value) VALUES('signature',?1)",[SIGNATURE]).unwrap();
        audit_db.execute_batch("CREATE TABLE working_source(
            id INTEGER PRIMARY KEY,raw TEXT NOT NULL,order_type TEXT NOT NULL,
            revision INTEGER NOT NULL,active_id TEXT NOT NULL,drafts_json TEXT NOT NULL,updated_at TEXT);
            INSERT INTO working_source(id,raw,order_type,revision,active_id,drafts_json)
                VALUES(1,'','AGENCY',0,'','[]');
            CREATE TABLE reception_edit_audit(
                id TEXT PRIMARY KEY,order_id TEXT NOT NULL,source_raw TEXT NOT NULL,
                initial_analysis_json TEXT NOT NULL,before_rows_json TEXT NOT NULL,
                after_rows_json TEXT NOT NULL,recorded_at TEXT NOT NULL,context_json TEXT);").unwrap();
        drop(audit_db);
        let store=PreviewStore{path:path.clone()};
        let mut revision=0;
        // Same physical audit/ledger and canonical scope that the real
        // worker will open. Prior reservations are produced, not imported.
        let mut conn=store.open_connection().unwrap();
        recognition_learning_store::prepare(&conn).unwrap();
        let mut entries:Vec<Value>=Vec::new();
        let mut comparison_entries=Vec::new();
        let mut comparison_prepared=Vec::new();
        let mut unaffected_entries=Vec::new();
        let mut later_states=Vec::new();
        let mut later_prepared=Vec::new();
        // Separate isolated ledger history for the mixed-impact regression.
        // Reuse the same actual native contributions, not copied observations.
        let mixed_scope="test-mixed-impact";
        let replacement_scope="test-independent-policy-change";
        let client_policy_scope="test-independent-client-policy";
        let mut replacement_entries=Vec::new();
        let mut replacement_later_prepared=Vec::new();
        let alternate_scope="test-distinct-positive-pattern";
        let mut alternate_entries:Vec<Value>=Vec::new();
        // Each document is separately analyzed, assigned, audited and
        // confirmed. Keep the original two-order checks and exercise the
        // automatic chronological split on 50 independent inputs.
        let mut documents=vec![("010-1234-5678\n\n보면대".to_owned(),"name"),
            ("010-2345-6789\n\n보면대".to_owned(),"product")];
        documents.extend((0..48).map(|i|(
            format!("010-9876-{:04}\n\n보면대",1000+i),
            if i%5==0{"product"}else{"name"})));
        // The first 50 remain the original fit fixture. Ten additional
        // independent documents are needed only for a later comparison
        // against its real, unapproved diagnostic candidate.
        documents.extend((0..10).map(|i|(
            format!("010-7654-{:04}\n\n보면대",2000+i),
            if i%5==0{"product"}else{"name"})));
        // Explicit recipient boundaries cannot be replaced by the learned
        // name/product competition. Their actual pattern/eligibility and
        // exclusion from reservation must still be proven by native replay.
        documents.extend([
            ("010-7654-2010\n수취인: 김가상".to_owned(),"name"),
            ("010-7654-2011\n수취인: 이가상".to_owned(),"name"),
        ]);
        // Prespecified, separate synthetic inputs for an opposite policy.
        // 30 training (24 product, 6 name), 10 calibration (8 product, 2 name),
        // 10 product-only validation, then 10 mixed validation (5/5).
        // Every document traverses the same native analysis and audit path.
        documents.extend((0..60).map(|i|(
            format!("010-8642-{:04}\n\n보면대",3000+i),
            if i<40{if i%5==0{"name"}else{"product"}}
            else if i<50||i%2==1{"product"}else{"name"})));
        // The existing audited fixture supplies the other policy; only
        // one additional chronological minimum-sized cohort is needed.
        // Reverse the original material order, retaining the exact local
        // type competition and the real assignment/confirmation path.
        documents.extend((0..50).map(|i|(
            format!("보면대\n\n010-5432-{:04}",4000+i),
            if i<40&&i%5==0{"name"}else{"product"})));
        for (index,(raw,role)) in documents.iter().enumerate(){
            let raw=raw.as_str();
            let role=*role;
            let unaffected=(60..62).contains(&index);
            let replacement=index>=62;
            let alternate=index>=122;
            // Reuse the existing opposite-policy cohort as a second real
            // manual client, without copying or relabelling any audit.
            let client_id=if replacement&&!alternate{"d"}else{"c"};
            let item_id=format!("egui-manual-i-{index}");
            let token=if unaffected{raw.split_once("수취인: ").unwrap().1}else{"보면대"};
            // Ensure a strict boundary even on a coarse system clock.
            std::thread::sleep(std::time::Duration::from_millis(2));
            let analysis=crate::reception_service::analyze_raw(
                &analysis_gateway,raw,json!([]),None,Some(client_id.into()),"AGENCY").unwrap();
            let first=analysis.recognition;
            let context=&first["recognitionContext"];
            assert_eq!(context["clientId"],client_id);
            assert_eq!(context["clientBasis"],"MANUAL");
            assert_eq!(context["orderType"],"AGENCY");
            assert_eq!(context["catalogRevision"],catalog["revision"]);
            assert_eq!(context["catalogInputDigest"].as_str().unwrap().len(),64);
            let analysis_at=context["analysisAt"].as_str().unwrap().to_owned();
            let pattern=first["documentStructure"]["pattern"].clone();
            let mut initial_review=json!({});
            rules::install_document_review(&mut initial_review,&first);
            let at=raw[..raw.find(token).unwrap()].encode_utf16().count();
            if !unaffected{
                assert!(initial_review["documentReview"]["materials"].as_array().unwrap().iter()
                    .any(|m|m["start"]==at&&m["end"]==at+3));
            }else{
                assert_eq!(pattern,json!({"version":3,"roles":[2,1]}),
                    "explicit recipient must retain the actual original pattern: {raw}");
            }
            let mut source=WorkingReception{
                id:format!("egui-requested-{index}-{role}"),raw:raw.into(),order_type:"AGENCY".into(),
                source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
                analysis_raw:Some(raw.into()),analysis_evidence:Some(first),analysis_view:None,
                client_match:Some(analysis.client_match),chat_handle:None,chat_title:None,client_id:Some(client_id.into()),
                client_selection:Some("MANUAL".into()), business_id:None,sales_channel_id:None,pricing_preview:None,working_version:None,
                working_synced:false,manual_model:None,folder_image_key:None,edit_history:Vec::new()
            };
            let gateway=LocalGateway;
            let order=crate::manual_workspace::native_order(&gateway,&source,source.analysis_evidence.as_ref().unwrap()).unwrap();
            if !unaffected{
                assert!(order["documentReview"]["materials"].as_array().unwrap().iter()
                    .any(|m|m["start"]==at&&m["end"]==at+3),
                    "the actual analysis must request review of the exact source");
            }
            let rule=|payload|gateway.execute(ReadOperation::ManualClassification,payload).unwrap();
            let before=rule(json!({"action":"initial_manual","order":order,"assignmentOrder":[]}));
            let rid=before["model"]["rows"].as_array().unwrap().iter().find(|r|
                !r["mobile"].as_str().unwrap_or("").is_empty()||!r["phone"].as_str().unwrap_or("").is_empty())
                .expect("native recipient with contact")["id"].as_str().unwrap().to_owned();
            let already_named=unaffected&&before["model"]["rows"].as_array().unwrap().iter().any(|r|
                r["id"]==rid.as_str()&&r["name"]==token);
            let id=if already_named{String::new()}else{
                before["model"]["blocks"].as_array().unwrap().iter().find(|b|
                    b["start"]==at&&b["end"]==at+3).expect("real source name/type block")
                    ["id"].as_str().unwrap().to_owned()
            };
            if !unaffected{assert!(before["model"]["assignments"].get(&id).is_none());}
            let mut draft=if role=="name"&&!already_named{
                rule(json!({"action":"assign_manual_block","model":before["model"],
                    "assignmentOrder":before["assignmentOrder"],"id":id,
                    "cell":{"recipientId":rid,"field":"name"}}))
            }else{before.clone()};
            let edit=|draft:&mut Value,mut request:Value|{
                request["model"]=draft["model"].clone();
                request["assignmentOrder"]=draft["assignmentOrder"].clone();
                request["order"]=order.clone();
                let result=rule(request);
                draft["model"]=result["model"].clone();
                if result["assignmentOrder"].is_array(){draft["assignmentOrder"]=result["assignmentOrder"].clone();}
            };
            // Complete the other required business inputs through the existing
            // manual reducers; they are not invented source-linked truth.
            edit(&mut draft,json!({"action":"set_manual_recipient_field",
                "cell":{"recipientId":rid,"field":"address"},"value":"서울특별시 마포구 월드컵로 20"}));
            edit(&mut draft,json!({"action":"add_manual_item","recipientId":rid,"itemId":item_id}));
            if role=="name"{
                edit(&mut draft,json!({"action":"set_manual_product","cell":{"recipientId":rid,
                    "itemId":item_id,"field":"product"},"value":"709","state":catalog,"product":catalog["products"][0]}));
            }else{
                edit(&mut draft,json!({"action":"set_manual_recipient_field",
                    "cell":{"recipientId":rid,"field":"name"},"value":"가상 수취인"}));
                edit(&mut draft,json!({"action":"assign_manual_block","id":id,
                    "cell":{"recipientId":rid,"itemId":item_id,"field":"product"},
                    "state":catalog,"product":catalog["products"][0]}));
            }
            edit(&mut draft,json!({"action":"set_manual_quantity_draft","cell":{"recipientId":rid,
                "itemId":item_id,"field":"quantity"},"value":"1"}));
            edit(&mut draft,json!({"action":"confirm_manual_quantity","cell":{"recipientId":rid,
                "itemId":item_id,"field":"quantity"}}));
            let mut applied=rule(json!({"action":"apply_manual","order":order,"model":draft["model"],
                "assignmentOrder":draft["assignmentOrder"]}))["order"].clone();
            let keys=draft["assignmentOrder"].as_array().unwrap().iter().map(|v|v.as_str().unwrap().to_owned()).collect::<Vec<_>>();
            let event=reception_edit_event(&source,raw,&before,&draft["model"],&keys,&applied["recipients"]).unwrap();
            source.edit_history.push(event);
            // Persist through the actual source CAS writer and audit reader.
            revision=store.save_source(&WorkingSource{raw:raw.into(),order_type:"AGENCY".into(),
                revision,active_id:Some(source.id.clone()),drafts:vec![source.clone()]}).unwrap();
            let audit_db=store.open_connection().unwrap();
            let events=audit_events_for_order(&audit_db,&source.id).unwrap();
            assert_eq!(events.len(),1);
            assert_eq!(events[0]["id"],source.edit_history[0]["id"]);
            drop(audit_db);
            crate::native_order_change::attach_recognition_baseline(&mut applied,&source);
            std::thread::sleep(std::time::Duration::from_millis(2));
            let now=chrono::Utc::now().to_rfc3339();
            let mut state=catalog.clone();
            state["orders"]=json!([]);
            state["shipping"]=json!({"epoch":1,"productRules":{"p709":{"version":"v1","fees":{"1":3000},"maxBundle":4,"maxConfirmed":true}}});
            state["settings"]=worker_state["settings"].clone();
            let selected_client=catalog["clients"].as_array().unwrap().iter()
                .find(|client|client["id"].as_str()==Some(client_id)).unwrap();
            rules::resolve_reception_sales_channel(&state,&mut applied,selected_client).unwrap();
            let prepared=rules::execute("reconcile_workflow",json!({"state":state,"draft":applied,"now":now,
                "eventIds":(0..256).map(|i|format!("requested-reconcile-{index}-{i}")).collect::<Vec<_>>()})).unwrap();
            let confirmed=rules::execute("apply_workflow_action",json!({"state":prepared["state"],"action":"advance_group",
                "groupId":format!("group:{}",source.id),"now":now,"actor":"검증 담당자","eventId":format!("requested-confirm-{index}"),
                "auditEventIds":(0..256).map(|i|format!("requested-confirm-{index}-{i}")).collect::<Vec<_>>()})).unwrap();
            assert_eq!(confirmed["step"],1);
            let boundary=approval_workflow_boundary(&confirmed["state"],&source.id).unwrap();
            use recognition_learning_store::ApprovalEvidence;
            assert!(workflow_approval_state(&confirmed["state"],&source.id,&boundary)==ApprovalEvidence::Valid);
            if index<2{
            let mut undone=rules::execute("apply_workflow_action",json!({"state":confirmed["state"],"action":"undo_group",
                "groupId":format!("group:{}",source.id),"now":now,"actor":"검증 담당자","eventId":"requested-undo",
                "auditEventIds":(0..256).map(|i|format!("requested-undo-{i}")).collect::<Vec<_>>()})).unwrap();
            record_committed_whole_cancellations(&confirmed["state"],&mut undone["state"]).unwrap();
            assert!(undone["state"]["workflow"]["events"].as_array().unwrap().iter().any(|e|
                e["committedWholeCancellationOrders"].as_array().is_some_and(|ids|ids.contains(&json!(source.id)))));
            assert!(workflow_approval_state(&undone["state"],&source.id,&boundary)==ApprovalEvidence::Invalid);
            let reconfirmed=rules::execute("apply_workflow_action",json!({"state":undone["state"],"action":"advance_group",
                "groupId":format!("group:{}",source.id),"now":now,"actor":"검증 담당자","eventId":"requested-reconfirm",
                "auditEventIds":(0..256).map(|i|format!("requested-reconfirm-{i}")).collect::<Vec<_>>()})).unwrap();
            assert!(workflow_approval_state(&reconfirmed["state"],&source.id,&boundary)==ApprovalEvidence::Invalid);
            let new_boundary=approval_workflow_boundary(&reconfirmed["state"],&source.id).unwrap();
            assert!(workflow_approval_state(&reconfirmed["state"],&source.id,&new_boundary)==ApprovalEvidence::Valid);
            }
            // The first 60 form the earlier time snapshot. The final two
            // are subsequent confirmed orders, not ineligible/filtered ones.
            // Both enter the full persisted state before the real worker.
            if !replacement&&!unaffected{
                worker_state["orders"].as_array_mut().unwrap().extend(
                    confirmed["state"]["orders"].as_array().unwrap().iter().cloned());
                for key in ["groups","shipments","events"]{
                    worker_state["workflow"][key].as_array_mut().unwrap().extend(
                        confirmed["state"]["workflow"][key].as_array().unwrap().iter().cloned());
                }
            }else if unaffected{
                later_states.push(confirmed["state"].clone());
            }
            let mut input=learning_input(&confirmed["state"],&source.id);
            input["recognitionAuditEvents"]=json!(events);
            assert_eq!(input["learningActive"],true);
            let summarize=|input:&Value|crate::gateway::summarize_learning_for_test(input).unwrap();
            let report=summarize(&input);
            assert_eq!(report["auditCoverage"]["verifiedManifestOrders"],1);
            let snapshot=&input["confirmationSnapshot"];
            let baseline=&snapshot["recognitionBaseline"];
            assert_eq!(snapshot["data"]["clientId"],client_id);
            assert_eq!(baseline["finalClientId"],client_id);
            assert_eq!(baseline["finalClientSelection"],"MANUAL");
            assert_eq!(baseline["initialAnalysis"]["recognitionContext"]["clientId"],client_id);
            assert_eq!(baseline["initialAnalysis"]["recognitionContext"]["clientBasis"],"MANUAL");
            let audit=input["recognitionAuditEvents"].as_array().unwrap();
            assert_eq!(audit.len(),1);
            assert_eq!(audit[0]["context"]["clientId"],client_id);
            assert_eq!(audit[0]["context"]["clientSelection"],"MANUAL");
            assert_eq!(audit[0]["initialAnalysis"],baseline["initialAnalysis"]);
            let counts=|report:&Value,task:&str|report["fieldContextStatistics"].as_array().unwrap().iter()
                .find(|r|serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()==
                    json!({"pattern":pattern,"task":task,"feature":null,"client":null}))
                .map(|r|r["counts"].clone()).unwrap_or(Value::Null);
            let ty=counts(&report,"type");
            let client_context=json!({"pattern":pattern,"task":"type","feature":null,"client":client_id});
            let client_ty=&report["fieldContextStatistics"].as_array().unwrap().iter()
                .find(|r|serde_json::from_str::<Value>(r["key"].as_str().unwrap()).unwrap()==client_context)
                .expect("manual initial context must produce client type statistics")["counts"];
            assert!(client_ty.is_object());
            if !unaffected{
                assert_eq!(client_ty["explicitPositiveCandidateOrders"][role],1,"client type contribution {index}");
                assert_eq!(client_ty["explicitNegativeCandidates"],json!({}));
            }
            let prepared=recognition_learning_store::prepare_order(&input,&report).unwrap();
            if alternate{
                assert_eq!(ty["explicitPositiveCandidateOrders"][role],1);
                assert_eq!(ty["explicitNegativeCandidates"],json!({}));
                assert_ne!(pattern,entries[0]["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
                    ["initialAnalysis"]["documentStructure"]["pattern"]);
                if let Some(previous)=alternate_entries.first(){
                    assert_eq!(pattern,previous["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
                        ["initialAnalysis"]["documentStructure"]["pattern"]);
                }
                let tx=conn.transaction().unwrap();
                recognition_learning_store::mark_pending(&tx,alternate_scope,&source.id).unwrap();
                recognition_learning_store::apply(&tx,alternate_scope,&prepared).unwrap();
                tx.commit().unwrap();
                alternate_entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
                continue;
            }
            if replacement{
                assert_eq!(ty["explicitPositiveCandidateOrders"][role],1);
                assert_eq!(ty["explicitNegativeCandidates"],json!({}));
                assert_eq!(pattern,entries[0]["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
                    ["initialAnalysis"]["documentStructure"]["pattern"]);
                if index<112{
                    let tx=conn.transaction().unwrap();
                    recognition_learning_store::apply(&tx,replacement_scope,&prepared).unwrap();
                    recognition_learning_store::apply(&tx,client_policy_scope,&prepared).unwrap();
                    tx.commit().unwrap();
                }else{replacement_later_prepared.push(prepared);}
                replacement_entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
                continue;
            }
            if index<44||index>=50{
                let tx=conn.transaction().unwrap();
                recognition_learning_store::apply(&tx,mixed_scope,&prepared).unwrap();
                tx.commit().unwrap();
            }
            if unaffected{
                assert!(ty.is_object(),"explicit recipient must be eligible for the type context");
                unaffected_entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
                later_prepared.push(prepared);
                continue;
            }
            assert_eq!(ty["explicitPositiveCandidateOrders"][role],1);
            assert_eq!(ty["explicitNegativeCandidates"],json!({}));
            let partial=counts(&report,"partial_order");
            let relation=json!(["mobile",role]).to_string();
            assert_eq!(partial["explicitPositiveCandidateOrders"][relation.as_str()],1,"{role}");
            assert_eq!(partial["explicitNegativeCandidates"],json!({}),"{role}");
            if index>=50{
                // Do not schedule this new generation until the first
                // diagnostic has actually completed and reserved its holdout.
                comparison_prepared.push(prepared);
                comparison_entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
                continue;
            }
            let tx=conn.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,scope,&source.id).unwrap();
            recognition_learning_store::apply(&tx,scope,&prepared).unwrap();
            recognition_learning_store::apply(&tx,client_policy_scope,&prepared).unwrap();
            let key=json!({"pattern":pattern,"task":"type","feature":null,"client":null});
            let sealed=verified_candidate_orders_in(&tx,scope,&[&input],&key).unwrap();
            assert_eq!(sealed[&source.id]["explicitPositiveCandidateOrders"][role],1);
            assert_eq!(sealed[&source.id]["explicitNegativeCandidateOrders"],json!({}));
            if index==0{
                let client_sealed=verified_candidate_orders_in(&tx,scope,&[&input],&client_context).unwrap();
                assert_eq!(client_sealed[&source.id]["explicitPositiveCandidateOrders"][role],1);
                assert_eq!(client_sealed[&source.id]["explicitNegativeCandidateOrders"],json!({}));
            }
            let key=json!({"pattern":pattern,"task":"partial_order","feature":null,"client":null});
            let sealed=verified_candidate_orders_in(&tx,scope,&[&input],&key).unwrap();
            assert_eq!(sealed[&source.id]["explicitPositiveCandidateOrders"][relation.as_str()],1,"{role}");
            assert_eq!(sealed[&source.id]["explicitNegativeCandidateOrders"],json!({}),"{role}");
            tx.commit().unwrap();
            if index>=2{
                entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
                continue;
            }
            // A choice not tied to a requested review is not a new strong vote.
            let mut unrequested=input.clone();
            unrequested["confirmationSnapshot"]["data"]["documentReview"]["materials"]=json!([]);
            assert!(counts(&summarize(&unrequested),"type")["explicitPositiveCandidates"][role].is_null());
            let mut no_audit=input.clone();
            no_audit["recognitionAuditEvents"]=json!([]);
            assert!(counts(&summarize(&no_audit),"type")["explicitPositiveCandidates"][role].is_null());
            // The same real native assignment/audit, not an injected approval.
            // A type proof does not depend on a later unrelated quantity edit.
            let entry=json!({"sourceOrder":input,"frozenState":analysis_catalog});
            let used=crate::gateway::requested_observation_proof_for_test(&entry).unwrap();
            assert_eq!(used["observations"].as_array().unwrap().len(),1);
            assert_eq!(used["version"],2);
            assert!(used["observations"][0]["key"][0].get("text").is_none());
            let proof=json!({"used":used,"workflowBoundary":boundary});
            assert_eq!(crate::gateway::verify_used_order_evidence(&input,&proof).unwrap(),Some(true));
            assert!(crate::gateway::verify_used_order_evidence(&no_audit,&proof).is_err());
            let mut edited=input.clone();
            let frozen=learning_rows(&input["confirmationSnapshot"]["recipients"]);
            let row=frozen[0].clone();
            let mut other=row.clone();
            other["items"][0]["quantity"]=json!(2);
            let mut live=frozen.clone();
            live[0]=other.clone();
            edited["currentRecipients"]=live;
            edited["postConfirmationEdits"]=json!([{"before":[row],"after":[other],"eventId":"unrelated-edit"}]);
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&proof).unwrap(),Some(true));
            // A duplicate binding is uncertainty, not proof of deletion.
            let mut ambiguous=row.clone();
            let links=if role=="name"{&mut ambiguous["sources"]}else{&mut ambiguous["items"][0]["sources"]};
            let duplicate=links.as_array().unwrap().iter().find(|s|s["start"]==at&&s["end"]==at+3).unwrap().clone();
            links.as_array_mut().unwrap().push(duplicate);
            let mut live=frozen.clone();live[0]=ambiguous.clone();
            edited["currentRecipients"]=live;
            edited["postConfirmationEdits"]=json!([{"before":[row],"after":[ambiguous],"eventId":"ambiguous-edit"}]);
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&proof).unwrap(),None);
            // Remove the exact source link on the requested role. A
            // later restoration cannot erase the observed edit history.
            let mut removed=row.clone();
            if role=="name"{
                removed["sources"].as_array_mut().unwrap().retain(|s|s["start"]!=at||s["end"]!=at+3);
            }else{
                removed["items"][0]["sources"].as_array_mut().unwrap().retain(|s|s["start"]!=at||s["end"]!=at+3);
            }
            let mut live=frozen.clone();live[0]=removed.clone();
            edited["currentRecipients"]=live;
            edited["postConfirmationEdits"]=json!([{"before":[row],"after":[removed],"eventId":"used-edit"}]);
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&proof).unwrap(),Some(false));
            // Broader source context mismatch cannot erase an independently
            // proved edit of this exact confirmation. Old witnesses without
            // the independent anchor remain conservative.
            let mut changed_context=proof.clone();
            changed_context["used"]["source"]=json!("a".repeat(64));
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&changed_context).unwrap(),Some(false));
            let mut missing_identity=edited.clone();
            missing_identity["id"]=Value::Null;
            assert_eq!(crate::gateway::verify_used_order_evidence(&missing_identity,&changed_context).unwrap(),None);
            missing_identity=edited.clone();
            missing_identity["confirmationSnapshot"]["at"]=Value::Null;
            assert_eq!(crate::gateway::verify_used_order_evidence(&missing_identity,&changed_context).unwrap(),None);
            changed_context["used"].as_object_mut().unwrap().remove("sourceAnchor");
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&changed_context).unwrap(),None);
            // A separately unresolved observation must not mask the
            // already proven committed change of the real used fact.
            let mut wrong=proof.clone();
            wrong["used"]["observations"][0]["digest"]=json!("a".repeat(64));
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&wrong).unwrap(),None);
            let mut earlier=proof.clone();
            earlier["workflowBoundary"]["events"].as_array_mut().unwrap().push(json!("used-edit"));
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&earlier).unwrap(),None);
            let mut mixed=used.clone();
            let mut missing=used["observations"][0].clone();
            missing["key"][2]=json!("unavailable_test_source_kind");
            mixed["observations"].as_array_mut().unwrap().insert(0,missing);
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,
                &json!({"used":mixed,"workflowBoundary":boundary})).unwrap(),Some(false));
            edited["currentRecipients"]=frozen;
            edited["postConfirmationEdits"].as_array_mut().unwrap().push(json!({"before":[removed],"after":[row],"eventId":"restore-edit"}));
            assert_eq!(crate::gateway::verify_used_order_evidence(&edited,&proof).unwrap(),Some(false));
            println!("requested-type-learning role={role} positive={} negative={} partial={}",
                ty["explicitPositiveCandidates"],ty["explicitNegativeCandidates"],partial);
            entries.push(json!({"analysisAt":analysis_at,"sourceOrder":input,"frozenState":analysis_catalog}));
        }
        // Separate chronological cohorts, with no replicated orders and
        // no forced fitting. Inspect all existing order/distance tasks.
        let pattern=entries[0]["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
            ["initialAnalysis"]["documentStructure"]["pattern"].clone();
        assert_eq!(entries[1]["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
            ["initialAnalysis"]["documentStructure"]["pattern"],pattern);
        let validation=(chrono::Utc::now()+chrono::Duration::seconds(1)).to_rfc3339();
        let as_of=(chrono::Utc::now()+chrono::Duration::seconds(2)).to_rfc3339();
        for task in ["type","whole_order","partial_order","line_distance","character_distance","paragraph_distance"]{
            let request=json!({"pattern":pattern,"task":task,"orders":&entries[..2],
                "calibrationFrom":entries[1]["analysisAt"],"validationFrom":validation,"evaluationAsOf":as_of});
            let fit=crate::gateway::fit_learning_for_test(&request,|orders,key|{
                let tx=conn.transaction().map_err(|e|e.to_string())?;
                let rows=verified_candidate_orders_in(&tx,scope,orders,key)?;
                tx.commit().map_err(|e|e.to_string())?;
                Ok(rows)
            }).unwrap();
            let p=&fit["probability"];
            assert_eq!(p["activeBlendWeight"],0.0);
            assert_eq!(p["approved"],false);
            assert!(p["proposal"].is_null());
            // This fixture has one training order and a different calibration
            // order. Verified truth must survive even when support is incomplete.
            assert_eq!(fit["ledgerCoverage"]["verifiedContextOrders"],1,"{task}");
            assert_eq!(p["trainingOrders"],1,"{task}");
            assert_eq!(p["calibrationAttemptedOrders"],1,"{task}");
            assert_eq!(p["calibrationSamples"],1,"{task}");
            assert_eq!(p["calibrationSupportedSamples"],0,"{task}");
            assert_eq!(p["calibrationStructuralFactExplicit"],if task=="type"{0}else{1},"{task}");
            assert_eq!(p["selectionExclusions"],json!({}),"{task}");
            assert_eq!(p["probabilityEvaluationStatus"],"no_fit","{task}");
            println!("requested-type-fit task={task} ledger={} calibrationSamples={} supported={} explicitStructure={} status={} exclusions={}",
                fit["ledgerCoverage"]["verifiedContextOrders"],p["calibrationSamples"],
                p["calibrationSupportedSamples"],p["calibrationStructuralFactExplicit"],
                p["probabilityEvaluationStatus"],p["selectionExclusions"]);
        }
        // Reuse the two actual audited, confirmed independent inputs at
        // the automatic native entry. This is a shortage-path test, not
        // positive fitting or a full background-worker/storage test.
        let request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":&entries[..2]});
        let query=json!({"task":"type","clientId":null});
        let result=crate::gateway::fit_confirmed_profiles_review(&request,None,&query,true,
            |_,_|panic!("two independent orders cannot require initial ledger read"),
            |_,_,_|panic!("insufficient initial orders cannot check or reserve a holdout")).unwrap();
        assert_eq!(result["initialReview"]["reason"],"insufficient_independent_orders_for_split");
        assert_eq!(result["initialReview"]["preLedgerSelectedOrders"],2);
        assert_eq!(result["ledgerCoverage"]["status"],"not_read");
        assert!(result.get("automaticReviewInput").is_none());
        let p=&result["probability"];
        assert!(p["proposal"].is_null());
        assert!(p.get("approvalReview").is_none());
        assert_eq!(p["approved"],false);
        assert_eq!(p["activeBlendWeight"],0.0);
        assert_eq!(p["eligibleForAutomaticDecision"],false);
        assert_eq!(p["historicalProvenanceVerified"],false);
        assert_eq!(p["representativeLabelsVerified"],false);
        println!("requested-type-automatic-shortage selected={} reason={}",
            result["initialReview"]["preLedgerSelectedOrders"],result["initialReview"]["reason"]);
        // The larger fixture must reach the real bound adapter; never
        // inject a candidate, support, pattern, audit or authorization.
        assert_eq!(entries.len(),50);
        assert!(entries.iter().all(|entry|entry["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
            ["initialAnalysis"]["documentStructure"]["pattern"]==pattern));
        let context=json!({"pattern":pattern,"task":"type","feature":null,"client":null});
        let key=context.to_string();
        let client_key=json!({"pattern":pattern,"task":"type","feature":null,"client":"c"}).to_string();
        let pending=recognition_learning_store::pending_fit_reviews(&conn,scope).unwrap();
        assert_eq!(pending.iter().map(|(k,_)|k.as_str()).collect::<BTreeSet<_>>(),
            BTreeSet::from([key.as_str(),client_key.as_str()]),"first 50 actual contributions: {pending:?}");
        let generation=pending.into_iter()
            .find(|(k,_)|k==&key).expect("native ledger must schedule type review").1;
        let request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":entries});
        let mut binding=FitReviewInputs::new(&request,scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        binding.begin(&conn,None).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut binding));
        use sha2::{Digest,Sha256};
        use crate::gateway::approval_replay_counts_for_test;
        let scoped_row=|conn:&Connection,scope:&str|->(i64,i64,Option<String>,Option<String>,String,Option<String>,Option<String>){
            conn.query_row("SELECT generation,completed,last_input,reserved_input,used_holdout,reserved_holdout_digest,diagnostic
                FROM recognition_learning_fit_review WHERE scope=?1 AND context_key=?2",params![scope,&key],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap()
        };
        let review_row=|conn:&Connection|scoped_row(conn,scope);
        let hash=|id:&str|format!("{:x}",Sha256::digest(id.as_bytes()));
        let digest_set=|set:&std::collections::BTreeSet<String>|
            format!("{:x}",Sha256::digest(serde_json::to_vec(set).unwrap()));
        let assert_prepared=|selected:&std::collections::BTreeSet<String>|{
            let calls=approval_replay_counts_for_test(false);
            assert_eq!(calls.len(),selected.len());
            assert!(calls.values().all(|&count|count==(1,0)));
            assert_eq!(calls.keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),*selected);
        };
        let assert_consumed=|selected:&std::collections::BTreeSet<String>|{
            let calls=approval_replay_counts_for_test(false);
            assert_eq!(calls.len(),selected.len());
            assert!(calls.values().all(|&count|count==(1,1)));
            assert_eq!(calls.keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),*selected);
        };
        approval_replay_counts_for_test(true);
        let mut ledger_verified=false;
        let mut reserved_holdout=None;
        let mut review=crate::gateway::fit_confirmed_profiles_bound(&request,None,&query,true,&std::collections::BTreeSet::new(),
            |orders,key|{
                let (conn,binding)=&mut *calls.borrow_mut();
                let rows=binding.read(conn,orders,key)?;
                let requested=rows.values().filter(|v|v["explicitPositiveCandidateOrders"].as_object()
                    .is_some_and(|m|!m.is_empty())).count();
                println!("native-bound training requested={} sealed={} positive_orders={}",
                    orders.len(),rows.len(),requested);
                assert_eq!((orders.len(),rows.len(),requested),(50,50,50));
                ledger_verified=true;
                Ok(rows)
            },
            |input,holdout,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                if consume{assert_prepared(holdout);}
                let allowed=binding.reserve(conn,&key,generation,input,holdout,consume)?;
                println!("native-bound reservation consume={consume} orders={} allowed={allowed}",holdout.len());
                if consume{
                    assert!(allowed,"independent validation reservation must succeed");
                    assert_eq!(holdout.len(),10);
                    assert!(reserved_holdout.replace(holdout.clone()).is_none(),"one independent reservation expected");
                    let committed=review_row(conn);
                    assert_eq!(committed.3.as_deref(),Some(input));
                    assert_eq!(committed.5.as_deref(),Some(digest_set(holdout).as_str()));
                    assert_eq!(serde_json::from_str::<std::collections::BTreeSet<String>>(&committed.4).unwrap(),*holdout);
                    // Reuse the real reserved set and input, not an injected
                    // candidate. Failed direct retry probes leave every field intact.
                    assert!(binding.reserve(conn,&key,generation,input,holdout,true)?);
                    assert_eq!(review_row(conn),committed);
                    let mut different=holdout.clone();
                    different.pop_first().unwrap();
                    assert!(!binding.reserve(conn,&key,generation,input,&different,true)?);
                    assert!(binding.reserve(conn,&key,generation-1,input,holdout,true).is_err());
                    assert_eq!(review_row(conn),committed);
                    assert_prepared(holdout);
                    println!("native-bound reservation readback/retry mismatch/stale generation verified, ranking=10 truth=0");
                }
                Ok(allowed)
            },
            |_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        println!("native-bound result initial={} ledger={} status={} proposal={} review={}",
            review.report["initialReview"],review.report["ledgerCoverage"],
            review.report["probability"]["probabilityEvaluationStatus"],
            review.report["probability"]["proposal"],
            review.report["probability"]["approvalReview"]);
        // Positive-path regression, independent of the earlier shortage checks.
        // No candidate, support or authorization is injected into the engine.
        let initial=&review.report["initialReview"];
        assert_eq!(initial["ready"],true);
        assert_eq!(initial["eligibleOrders"],50);
        assert_eq!(initial["excludedCrossingOrders"],0);
        assert_eq!(initial["requestedTrainingOrders"],30);
        assert_eq!(initial["trainingOrders"],30);
        assert_eq!(initial["calibrationOrders"],10);
        assert_eq!(initial["validationOrders"],10);
        assert!(ledger_verified);
        assert_eq!(review.report["ledgerCoverage"]["verifiedContextOrders"],50);
        let p=&review.report["probability"];
        println!("native-bound calibration attempted={} samples={} supported={} exclusions={}",
            p["calibrationAttemptedOrders"],p["calibrationSamples"],p["calibrationSupportedSamples"],p["selectionExclusions"]);
        assert_eq!(p["trainingOrders"],30);
        assert_eq!(p["calibrationAttemptedOrders"],10);
        assert!(p["calibrationSupportedSamples"].as_u64().is_some_and(|n|n>=10));
        assert!(p["proposal"]["candidateBlendWeight"].as_f64().is_some_and(|w|w.is_finite()&&w>0.0));
        let approval=&p["approvalReview"];
        let candidate=&approval["frozenCandidate"];
        assert_eq!(candidate["support"]["name"]["positive"],23);
        assert_eq!(candidate["support"]["product"]["positive"],7);
        assert_eq!(candidate["typeCompetitionScopes"],json!([["name","product"]]));
        let holdout=reserved_holdout.expect("positive candidate must reserve independent orders");
        let frozen_holdout=candidate["cohortOrderHashes"]["validation"].as_array().unwrap().iter()
            .map(|v|v.as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(holdout,frozen_holdout);
        assert_consumed(&holdout);
        let actual_members=review.members.as_ref().expect("actual validation members");
        assert_eq!(actual_members[2].keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),holdout);
        assert_eq!(candidate["usedCohortDigests"]["validation"],
            json!(format!("{:x}",Sha256::digest(serde_json::to_vec(&json!(&actual_members[2])).unwrap()))));
        println!("native-bound first validation ranking=10 truth=10 actual members and digest verified");
        let tested=&approval["requestedTypeHoldout"];
        assert_eq!(tested["independentOrders"],10);
        assert_eq!(tested["combinedApplication"]["selectedLocalPolicyApplied"],10);
        assert_eq!(tested["baseline"]["unconfirmed"],10);
        assert_eq!(tested["combined"]["correct"],8);
        assert_eq!(tested["combined"]["incorrect"],2);
        assert_eq!(tested["combinedComparison"]["selectedLocalAppliedImprovement"],8);
        assert_eq!(approval["status"],"not_authorized");
        assert_eq!(approval["reason"],"full_validation_and_operational_authorization_pending");
        review.report["inputCoverage"]=json!({"businessRevision":1});
        binding.finish_bound_business_inner(&mut conn,&business,&key,generation,&review.report,Some(&review)).unwrap();
        let saved:String=conn.query_row("SELECT diagnostic FROM recognition_learning_fit_review
            WHERE scope=?2 AND context_key=?1",params![&key,scope],|r|r.get(0)).unwrap();
        let saved:Value=serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["probability"]["approved"],false);
        assert_eq!(saved["probability"]["activeBlendWeight"],0.0);
        assert_eq!(saved["probability"]["eligibleForAutomaticDecision"],false);
        assert_eq!(saved["probability"]["historicalProvenanceVerified"],false);
        assert_eq!(saved["probability"]["representativeLabelsVerified"],false);
        assert_eq!(saved["probability"]["proposal"],review.report["probability"]["proposal"]);
        assert_eq!(saved["probability"]["approvalReview"],review.report["probability"]["approvalReview"]);
        let used:String=conn.query_row("SELECT used_holdout FROM recognition_learning_fit_review
            WHERE scope=?2 AND context_key=?1",params![&key,scope],|r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<std::collections::BTreeSet<String>>(&used).unwrap(),holdout);
        assert!(operational_approval_authority().is_none());
        let tx=conn.transaction().unwrap();
        assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
        tx.commit().unwrap();
        println!("native-bound diagnostic committed proposal={} reason={}",
            saved["probability"]["proposal"],saved["initialReview"]["reason"]);
        drop(binding);
        // A real previous fitted diagnostic is a comparator ONLY in this
        // isolated test. No approved storage, authority or verification
        // flags are created. Do not reuse any prior independent truth.
        let first=&saved["probability"];
        let prior_input=saved["automaticReviewInput"].as_str().unwrap();
        let mut previous=Some(crate::gateway::StoredTypePolicy::decode(
            &first["approvalReview"]["frozenCandidate"],&first["proposal"],prior_input).unwrap());
        let tx=conn.transaction().unwrap();
        for prepared in &comparison_prepared{
            recognition_learning_store::apply(&tx,scope,prepared).unwrap();
        }
        tx.commit().unwrap();
        let later_generation=recognition_learning_store::pending_fit_reviews(&conn,scope).unwrap().into_iter()
            .find(|(k,_)|k==&key).unwrap().1;
        assert!(later_generation>generation);
        // Reuse all sixty genuine native fixture orders, rather than the
        // later positive control's manually sliced forty. The chronological
        // 60/20/20 split leaves two earlier validation orders in the new
        // twelve-order validation cohort. Neither rejection may read truth.
        let mut full_orders=request["orders"].as_array().unwrap().clone();
        full_orders.extend(comparison_entries.iter().cloned());
        // Replace the direct full60 request with the actual source and
        // frozen-catalog preparation used by the worker. Audit and ledger
        // remain in their existing isolated test connections.
        let worker_query=json!({"pattern":pattern,"task":"type","initialReview":true});
        let planned=std::collections::BTreeSet::from([None]);
        let (sources,early)=crate::gateway::prepare_learning_sources(&worker_query,&worker_state,&planned).unwrap();
        assert!(early.is_empty());
        assert_eq!(sources.len(),60);
        let audit_db=store.open_connection().unwrap();
        let (full_request,coverage,failed_audits)=crate::gateway::prepare_learning_review(
            &worker_query,&business,&worker_state,sources,Some(&audit_db)).unwrap();
        drop(audit_db);
        assert!(failed_audits.is_empty());
        assert_eq!(coverage["matchedOrders"],60);
        assert_eq!(coverage["unavailableOrders"],0);
        let by_id=|orders:&[Value]|orders.iter().map(|entry|(
            entry["sourceOrder"]["id"].as_str().unwrap().to_owned(),
            entry["sourceOrder"].clone())).collect::<BTreeMap<_,_>>();
        {
            let actual=by_id(full_request["orders"].as_array().unwrap());
            let expected=by_id(&full_orders);
            assert_eq!((actual.len(),expected.len()),(60,60));
            assert_eq!(actual,expected);
        }
        assert_eq!(full_request["frozenCatalogs"].as_object().unwrap().len(),1);
        println!("native-worker-preparation selected=60 matched=60 audit_failures=0 exact source equality");
        println!("native-worker-prior-consumed={}",json!(holdout));
        for compare_previous in [false,true]{
            let before=review_row(&conn);
            let mut full=FitReviewInputs::new(&full_request,scope,PreviewStore::fit_source_version(&conn).unwrap(),
                [None].into_iter().collect(),Default::default());
            full.begin(&conn,None).unwrap();
            let calls=std::cell::RefCell::new((&mut conn,&mut full));
            let mut consume_calls=0;
            let mut preflight_calls=0;
            approval_replay_counts_for_test(true);
            let rejected=crate::gateway::fit_confirmed_profiles_bound(&full_request,None,&query,true,&std::collections::BTreeSet::new(),
                |orders,key|{
                    let (conn,binding)=&mut *calls.borrow_mut();
                    binding.read(conn,orders,key)
                },
                |input,selected,consume|{
                    let (conn,binding)=&mut *calls.borrow_mut();
                    if consume{
                        consume_calls+=1;
                        assert!(!compare_previous);
                        assert_eq!(selected.len(),12);
                        assert_eq!(selected.intersection(&holdout).count(),2);
                        assert_prepared(selected);
                    }else{
                        preflight_calls+=1;
                        assert!(selected.is_empty());
                    }
                    let allowed=binding.reserve(conn,&key,later_generation,input,selected,consume)?;
                    assert_eq!(allowed,!consume);
                    Ok(allowed)
                },
                |_,_|{
                    if compare_previous{
                        Ok(vec![crate::gateway::StoredTypePolicy::decode(
                            &first["approvalReview"]["frozenCandidate"],&first["proposal"],prior_input)
                            .expect("actual prior diagnostic comparator")])
                    }else{Ok(Vec::new())}
                }).unwrap();
            drop(calls);
            let expected=if compare_previous{"current_approval_independence_not_verified"}
                else{"unchanged_input_or_consumed_holdout"};
            assert_eq!(rejected.report["initialReview"]["reason"],expected);
            assert_eq!(rejected.report["initialReview"]["ready"],false);
            assert!(rejected.members.is_none());
            assert!(rejected.report.get("automaticReviewInput").is_none());
            assert_eq!(preflight_calls,1);
            assert_eq!(consume_calls,usize::from(!compare_previous));
            let observed=approval_replay_counts_for_test(false);
            assert!(!observed.is_empty());
            assert!(observed.values().all(|&count|count==(1,0)));
            assert_eq!(review_row(&conn),before);
            println!("native-bound full60 rejection={} reserve_calls={} ranking={} truth=0 durable row unchanged",
                expected,consume_calls,observed.len());
        }
        approval_replay_counts_for_test(true);
        let mut later_orders=request["orders"].as_array().unwrap()[..40].to_vec();
        assert_eq!(comparison_entries.len(),10);
        later_orders.extend(comparison_entries);
        // Same training/calibration inputs, genuinely different later
        // validation orders. Assert actual clock ordering, not the sleep.
        for pair in later_orders.windows(2){
            let confirmed=pair[0]["sourceOrder"]["confirmedAt"].as_str().unwrap();
            let analyzed=pair[1]["analysisAt"].as_str().unwrap();
            assert!(chrono::DateTime::parse_from_rfc3339(confirmed).unwrap()<
                chrono::DateTime::parse_from_rfc3339(analyzed).unwrap());
        }
        let later_request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":later_orders});
        let mut later=FitReviewInputs::new(&later_request,scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        later.begin(&conn,None).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut later));
        let mut later_holdout=None;
        let mut next=crate::gateway::fit_confirmed_profiles_bound(&later_request,None,&query,true,&std::collections::BTreeSet::new(),
            |orders,key|{
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.read(conn,orders,key)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                if consume{assert_prepared(selected);}
                let allowed=binding.reserve(conn,&key,later_generation,input,selected,consume)?;
                if consume{
                    assert!(allowed);
                    assert_eq!(selected.len(),10);
                    assert!(selected.is_disjoint(&holdout));
                    later_holdout=Some(selected.clone());
                }
                Ok(allowed)
            },
            |_,_|Ok(vec![previous.take().expect("one real diagnostic reference")])).unwrap();
        drop(calls);
        let comparison=&next.report["probability"]["approvalReview"];
        assert_eq!(comparison["currentApprovalComparison"]["regressions"],0);
        assert_eq!(comparison["currentApprovalComparison"]["failedOrders"],0);
        // Identical training/calibration inputs produce the same policy.
        // Baseline improvement is not improvement over that prior policy.
        assert_eq!(next.report["probability"]["proposal"],first["proposal"]);
        assert_eq!(comparison["frozenCandidate"]["support"],first["approvalReview"]["frozenCandidate"]["support"]);
        assert_eq!(comparison["requestedTypeHoldout"]["selectedLocalAppliedImprovedOrders"],0);
        assert_eq!(comparison["reason"],"independent_requested_type_improvement_not_repeated");
        assert_eq!(comparison["status"],"not_authorized");
        assert_eq!(comparison["requestedTypeHoldout"]["independentOrders"],10);
        assert_eq!(comparison["requestedTypeHoldout"]["combinedApplication"]["selectedLocalPolicyApplied"],10);
        assert_eq!(next.current_inputs,vec![(None,prior_input.to_owned())]);
        assert!(previous.is_none());
        let later_holdout=later_holdout.expect("new independent reservation");
        assert_consumed(&later_holdout);
        let members=next.members.as_ref().expect("actual later validation members");
        assert_eq!(members[2].keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),later_holdout);
        assert_eq!(comparison["frozenCandidate"]["usedCohortDigests"]["validation"],
            json!(format!("{:x}",Sha256::digest(serde_json::to_vec(&json!(&members[2])).unwrap()))));
        println!("native-bound prior diagnostic comparison={} new independent orders={}",
            comparison["currentApprovalComparison"],later_holdout.len());
        next.report["inputCoverage"]=json!({"businessRevision":1});
        later.finish_bound_business_inner(&mut conn,&business,&key,later_generation,&next.report,Some(&next)).unwrap();
        let used:String=conn.query_row("SELECT used_holdout FROM recognition_learning_fit_review
            WHERE scope=?2 AND context_key=?1",params![&key,scope],|r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<std::collections::BTreeSet<String>>(&used).unwrap(),
            holdout.union(&later_holdout).cloned().collect());
        let tx=conn.transaction().unwrap();
        assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
        tx.commit().unwrap();
        // Preserve both established positive controls above. Mixed
        // history has its own ledger so none of their consumed affected
        // orders are reclassified as fresh independent evidence.
        assert_eq!(unaffected_entries.len(),2);
        let order_hash=|entry:&Value|hash(entry["sourceOrder"]["id"].as_str().unwrap());
        let previous_unaffected=order_hash(&unaffected_entries[0]);
        let fresh_unaffected=order_hash(&unaffected_entries[1]);
        // Independent worker expectations from the already confirmed
        // fixture, before the final two entries move into mixed_request.
        // Verify the actual frozen times and the original chronological order.
        assert_eq!(full_orders.len(),60);
        let worker_entries=full_orders.iter().chain(unaffected_entries.iter());
        let analysis_time=|entry:&Value|chrono::DateTime::parse_from_rfc3339(
            entry["analysisAt"].as_str().unwrap()).unwrap();
        let confirmation_time=|entry:&Value|chrono::DateTime::parse_from_rfc3339(
            entry["sourceOrder"]["confirmedAt"].as_str().unwrap()).unwrap();
        for entry in worker_entries.clone(){
            assert_eq!(entry["analysisAt"],entry["sourceOrder"]["confirmationSnapshot"]
                ["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]["analysisAt"]);
            assert!(analysis_time(entry)<confirmation_time(entry));
        }
        for (entry,next) in worker_entries.clone().zip(worker_entries.clone().skip(1)){
            assert!(confirmation_time(entry)<analysis_time(next));
        }
        assert_eq!(worker_entries.map(|entry|order_hash(entry)).collect::<BTreeSet<_>>().len(),62);
        // The real worker must exclude previously consumed orders across contexts.
        let generation=recognition_learning_store::pending_fit_reviews(&conn,mixed_scope).unwrap()
            .into_iter().find(|(k,_)|k==&key).unwrap().1;
        let mut shortage_orders=request["orders"].as_array().unwrap()[..40].to_vec();
        shortage_orders.extend(later_request["orders"].as_array().unwrap()[40..49].iter().cloned());
        shortage_orders.push(unaffected_entries[0].clone());
        let shortage_request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":shortage_orders});
        let before=scoped_row(&conn,mixed_scope);
        assert!(serde_json::from_str::<std::collections::BTreeSet<String>>(&before.4).unwrap().is_empty());
        let mut shortage=FitReviewInputs::new(&shortage_request,mixed_scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        shortage.begin(&conn,None).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut shortage));
        let mut preflight=0;
        approval_replay_counts_for_test(true);
        let rejected=crate::gateway::fit_confirmed_profiles_bound(&shortage_request,None,&query,true,&std::collections::BTreeSet::new(),
            |orders,key|{
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.read(conn,orders,key)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                assert!(!consume,"nine affected and one unaffected must not reserve");
                assert!(selected.is_empty());
                preflight+=1;
                binding.reserve(conn,&key,generation,input,selected,consume)
            },|_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        assert_eq!(preflight,1);
        assert_eq!(rejected.report["initialReview"]["validationOrders"],10);
        assert_eq!(rejected.report["initialReview"]["reason"],"insufficient_affected_validation_orders");
        assert_eq!(rejected.report["initialReview"]["ready"],false);
        assert!(rejected.members.is_none());
        assert!(rejected.report.get("automaticReviewInput").is_none());
        let observed=approval_replay_counts_for_test(false);
        assert_eq!(observed.keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),
            shortage_request["orders"].as_array().unwrap()[40..].iter().map(order_hash).collect());
        assert!(observed.values().all(|&count|count==(1,0)));
        assert_eq!(scoped_row(&conn,mixed_scope),before);
        println!("native-bound mixed shortage candidates=10 ranking=10 truth=0 consume=0 durable row unchanged");
        // Reproduce a prior over-broad reservation as an explicit
        // isolated storage precondition, NOT as a prior native fit or
        // a historic approval. The actual store reserves this real order
        // hash; neither its truth nor its replay status is fabricated.
        let prior_set=std::collections::BTreeSet::from([previous_unaffected.clone()]);
        let prior_fixture_input=hash(&format!("isolated-legacy-reservation:{previous_unaffected}"));
        let tx=conn.transaction().unwrap();
        assert!(recognition_learning_store::reserve_fit_review(&tx,mixed_scope,&key,generation,
            &prior_fixture_input,&prior_set,true).unwrap());
        tx.commit().unwrap();
        let before=scoped_row(&conn,mixed_scope);
        assert_eq!(serde_json::from_str::<std::collections::BTreeSet<String>>(&before.4).unwrap(),prior_set);
        assert_eq!(before.5.as_deref(),Some(digest_set(&prior_set).as_str()));
        // With 56 eligible native inputs the normal 60/20/20 split
        // leaves ten independently affected and two unaffected orders
        // in validation. The latter must be ranked, but not consumed.
        let mut mixed_orders=request["orders"].as_array().unwrap()[..44].to_vec();
        mixed_orders.extend(later_request["orders"].as_array().unwrap()[40..].iter().cloned());
        mixed_orders.extend(unaffected_entries);
        let mixed_request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":mixed_orders});
        let expected_selected=mixed_request["orders"].as_array().unwrap()[44..54].iter()
            .map(order_hash).collect::<std::collections::BTreeSet<_>>();
        let expected_unaffected=std::collections::BTreeSet::from([previous_unaffected,fresh_unaffected.clone()]);
        let expected_ranked=expected_selected.union(&expected_unaffected).cloned().collect::<std::collections::BTreeSet<_>>();
        assert!(expected_selected.is_disjoint(&expected_unaffected));
        let expected_used=prior_set.union(&expected_selected).cloned().collect::<std::collections::BTreeSet<_>>();
        let mut mixed=FitReviewInputs::new(&mixed_request,mixed_scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        mixed.begin(&conn,None).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut mixed));
        let mut consuming_calls=0;
        approval_replay_counts_for_test(true);
        let mut accepted=crate::gateway::fit_confirmed_profiles_bound(&mixed_request,None,&query,true,&std::collections::BTreeSet::new(),
            |orders,key|{
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.read(conn,orders,key)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                if consume{
                    consuming_calls+=1;
                    assert_eq!(selected,&expected_selected);
                    assert_eq!(scoped_row(conn,mixed_scope),before);
                    let observed=approval_replay_counts_for_test(false);
                    assert_eq!(observed.keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),expected_ranked);
                    assert!(observed.values().all(|&count|count==(1,0)));
                }else{assert!(selected.is_empty());}
                let allowed=binding.reserve(conn,&key,generation,input,selected,consume)?;
                assert!(allowed,"unaffected previously reserved order must not veto fresh affected orders");
                if consume{
                    let stored=scoped_row(conn,mixed_scope);
                    assert_eq!(stored.3.as_deref(),Some(input));
                    assert_eq!(stored.5.as_deref(),Some(digest_set(selected).as_str()));
                    assert_eq!(serde_json::from_str::<std::collections::BTreeSet<String>>(&stored.4).unwrap(),expected_used);
                }
                Ok(allowed)
            },|_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        assert_eq!(consuming_calls,1);
        let initial=&accepted.report["initialReview"];
        assert_eq!(initial["ready"],true);
        assert_eq!(initial["eligibleOrders"],56);
        assert_eq!(initial["validationOrders"],12);
        let observed=approval_replay_counts_for_test(false);
        assert_eq!(observed.keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),expected_ranked);
        for (id,count) in observed{
            let h=hash(&id);
            assert_eq!(count,(1,usize::from(expected_selected.contains(&h))));
        }
        let candidate=&accepted.report["probability"]["approvalReview"]["frozenCandidate"];
        assert_eq!(candidate["typeCompetitionScopes"],json!([["name","product"]]));
        let frozen=candidate["cohortOrderHashes"]["validation"].as_array().unwrap().iter()
            .map(|v|v.as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(frozen,expected_selected);
        let members=accepted.members.as_ref().unwrap();
        assert_eq!(members[2].keys().map(|id|hash(id)).collect::<std::collections::BTreeSet<_>>(),expected_selected);
        assert_eq!(candidate["usedCohortDigests"]["validation"],
            json!(format!("{:x}",Sha256::digest(serde_json::to_vec(&json!(&members[2])).unwrap()))));
        accepted.report["inputCoverage"]=json!({"businessRevision":1});
        mixed.finish_bound_business_inner(&mut conn,&business,&key,generation,&accepted.report,Some(&accepted)).unwrap();
        let stored=scoped_row(&conn,mixed_scope);
        let used=serde_json::from_str::<std::collections::BTreeSet<String>>(&stored.4).unwrap();
        assert_eq!(used,expected_used);
        assert!(!used.contains(&fresh_unaffected));
        assert!(prior_set.is_subset(&used));
        let saved:Value=serde_json::from_str(stored.6.as_deref().unwrap()).unwrap();
        assert_eq!(saved["probability"]["approvalReview"],accepted.report["probability"]["approvalReview"]);
        assert_eq!(saved["probability"]["approved"],false);
        assert_eq!(saved["probability"]["activeBlendWeight"],0.0);
        println!("native-bound mixed accepted R={} S={} U={} prior={} cumulative={} truth={} fresh unaffected not consumed",
            expected_ranked.len(),expected_selected.len(),expected_unaffected.len(),prior_set.len(),used.len(),expected_selected.len());
        let tx=conn.transaction().unwrap();
        assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
        tx.commit().unwrap();
        // Advance the fixture state with the last two genuine confirmations.
        // The earlier direct cases retain their exact 50/60/56 boundaries.
        assert_eq!(later_states.len(),2);
        for state in later_states{
            worker_state["orders"].as_array_mut().unwrap().extend(
                state["orders"].as_array().unwrap().iter().cloned());
            for field in ["groups","shipments","events"]{
                worker_state["workflow"][field].as_array_mut().unwrap().extend(
                    state["workflow"][field].as_array().unwrap().iter().cloned());
            }
        }
        worker_state["revision"]=json!(2);
        assert_eq!(worker_state["orders"].as_array().unwrap().len(),62);
        // The real v2 relational bootstrap, with the existing workflow
        // envelope. No production DB or synthesized approval is used.
        let mut db=Connection::open(&business).unwrap();
        let tx=db.transaction().unwrap();
        bando_data_access::store_v2_relational(&tx,&worker_state).unwrap();
        let mut envelope=worker_state.clone();
        for field in ["products","clients","orders"]{envelope.as_object_mut().unwrap().remove(field);}
        tx.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
        tx.commit().unwrap();
        assert_eq!(bando_data_access::read_v2_snapshot(&db).unwrap(),worker_state);
        drop(db);
        let tx=conn.transaction().unwrap();
        for prepared in &later_prepared{
            recognition_learning_store::apply(&tx,scope,prepared).unwrap();
        }
        tx.commit().unwrap();
        let before=review_row(&conn);
        assert!(before.0>before.1);
        let prior:BTreeSet<String>=serde_json::from_str(&before.4).unwrap();
        assert_eq!(prior.len(),20);
        assert_eq!(prior,holdout.union(&later_holdout).cloned().collect());
        let pending=recognition_learning_store::pending_fit_reviews(&conn,scope).unwrap();
        assert_eq!(pending.iter().map(|(k,_)|k.as_str()).collect::<BTreeSet<_>>(),
            BTreeSet::from([key.as_str(),client_key.as_str()]),"all 62 actual contributions: {pending:?}");
        println!("native-worker-start orders=62 contexts=2 prior_general_consumed={}",prior.len());
        // The child calls the real request entry; no duplicate worker body.
        // All path overrides belong only to this one process.
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","preview_store::pattern_learning_lifecycle_tests::requested_type_learning_uses_native_assignment_and_audit","--nocapture"])
            .env("BANDO_TEST_NATIVE_WORKER_ROOT",&root)
            .env("LOCALAPPDATA",&root)
            .env("BANDO_EGUI_BUSINESS_DB",&business)
            .env_remove("BANDO_EGUI_DEVELOPER_TEST")
            .env_remove("BANDO_EGUI_CLIENT_INDEX")
            .status().unwrap();
        assert!(status.success(),"isolated native worker child failed");
        assert!(recognition_learning_store::pending_fit_reviews(&conn,scope).unwrap().is_empty());
        let after=review_row(&conn);
        assert_eq!((after.0,after.1),(before.0,before.0));
        // A deferred review completes the pending generation, but preserves
        // the previous genuine diagnostic and permanent reservation.
        assert_eq!((&after.2,&after.3,&after.4,&after.5,&after.6),
            (&before.2,&before.3,&before.4,&before.5,&before.6));
        let (client_used,worker_client_diagnostic):(String,String)=conn.query_row(
            "SELECT used_holdout,diagnostic FROM recognition_learning_fit_review WHERE scope=?1 AND context_key=?2",
            params![scope,&client_key],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        let client_used:BTreeSet<String>=serde_json::from_str(&client_used).unwrap();
        let worker_diagnostic:Value=serde_json::from_str(&worker_client_diagnostic).unwrap();
        assert_eq!(worker_diagnostic["inputCoverage"]["matchedOrders"],62);
        assert_eq!(worker_diagnostic["inputCoverage"]["businessRevision"],2);
        assert_eq!(worker_diagnostic["ledgerCoverage"]["excludedPreviouslyConsumedHoldout"],20);
        assert_eq!(worker_diagnostic["initialReview"]["ready"],false);
        assert!(worker_diagnostic["probability"]["approvalReview"]["frozenCandidate"].is_null());
        assert!(client_used.is_empty());
        assert_eq!(worker_diagnostic["probability"]["approved"],false);
        assert_eq!(worker_diagnostic["probability"]["activeBlendWeight"],0.0);
        assert_eq!(worker_diagnostic["probability"]["eligibleForAutomaticDecision"],false);
        let tx=conn.transaction().unwrap();
        assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
        tx.commit().unwrap();
        println!("native-worker-finished pending=0 general_prior={} general_new=0 preserved_diagnostic=true client_reserved={} matched=62 revision=2 approval=false",
            prior.len(),client_used.len());
        // Compare a genuinely different fitted policy, not a fabricated
        // approval. Use two fixed disjoint validation sets; never search
        // the independent outcomes to choose a favorable cohort.
        assert_eq!(replacement_entries.len(),60);
        assert_eq!(replacement_later_prepared.len(),10);
        let entry_hash=|e:&Value|hash(e["sourceOrder"]["id"].as_str().unwrap());
        let hashes=|orders:&[Value]|orders.iter().map(entry_hash).collect::<BTreeSet<_>>();
        let new_all=hashes(&replacement_entries);
        assert_eq!(new_all.len(),60);
        let old_all=worker_state["orders"].as_array().unwrap().iter()
            .map(|o|hash(o["id"].as_str().unwrap())).collect::<BTreeSet<_>>();
        assert_eq!(old_all.len(),62);
        assert!(old_all.is_disjoint(&new_all));
        let old_candidate=&first["approvalReview"]["frozenCandidate"];
        let old_used=["training","calibration","validation"].into_iter()
            .flat_map(|part|old_candidate["cohortOrderHashes"][part].as_array().unwrap().iter())
            .map(|v|v.as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
        assert_eq!(old_used.len(),50);
        assert!(old_used.is_disjoint(&new_all));
        let t=hashes(&replacement_entries[..30]);
        let c=hashes(&replacement_entries[30..40]);
        let clean=hashes(&replacement_entries[40..50]);
        let mixed=hashes(&replacement_entries[50..60]);
        assert_eq!((t.len(),c.len(),clean.len(),mixed.len()),(30,10,10,10));
        for pair in replacement_entries.windows(2){
            assert!(confirmation_time(&pair[0])<analysis_time(&pair[1]));
        }
        let prior_record=review_row(&conn);
        let mut expected_consumed=BTreeSet::new();
        for (case,expected,validation,improvements) in [
            ("improvement",&clean,&replacement_entries[40..50],10usize),
            ("regression",&mixed,&replacement_entries[50..60],5usize),
        ]{
            if case=="regression"{
                let tx=conn.transaction().unwrap();
                for prepared in &replacement_later_prepared{
                    recognition_learning_store::apply(&tx,replacement_scope,prepared).unwrap();
                }
                tx.commit().unwrap();
            }
            let generation=recognition_learning_store::pending_fit_reviews(&conn,replacement_scope)
                .unwrap().into_iter().find(|(k,_)|k==&key).unwrap().1;
            let before=scoped_row(&conn,replacement_scope);
            assert_eq!(serde_json::from_str::<BTreeSet<String>>(&before.4).unwrap(),expected_consumed);
            assert!(expected.is_disjoint(&expected_consumed));
            let orders=replacement_entries[..40].iter().chain(validation).collect::<Vec<_>>();
            let comparison_request=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":orders});
            let mut binding=FitReviewInputs::new(&comparison_request,replacement_scope,
                PreviewStore::fit_source_version(&conn).unwrap(),[None].into_iter().collect(),Default::default());
            binding.begin(&conn,None).unwrap();
            let calls=std::cell::RefCell::new((&mut conn,&mut binding));
            approval_replay_counts_for_test(true);
            let mut reservation_count=0;
            let mut candidate_review=crate::gateway::fit_confirmed_profiles_bound(&comparison_request,None,&query,true,&std::collections::BTreeSet::new(),
                |orders,key|{
                    let (conn,binding)=&mut *calls.borrow_mut();
                    binding.read(conn,orders,key)
                },
                |input,selected,consume|{
                    let (conn,binding)=&mut *calls.borrow_mut();
                    if consume{
                        reservation_count+=1;
                        assert_eq!(selected,expected);
                        assert_prepared(selected);
                    }
                    let allowed=binding.reserve(conn,&key,generation,input,selected,consume)?;
                    assert!(allowed);
                    Ok(allowed)
                },
                |_,_|Ok(vec![crate::gateway::StoredTypePolicy::decode(
                    old_candidate,&first["proposal"],prior_input).expect("real prior diagnostic comparator")])).unwrap();
            drop(calls);
            let p=&candidate_review.report["probability"];
            let comparison=&p["approvalReview"];
            println!("native-bound different-policy case={case} initial={} proposal={} review={}",
                candidate_review.report["initialReview"],p["proposal"],comparison);
            assert_eq!(reservation_count,1);
            assert_consumed(expected);
            assert_eq!(candidate_review.report["initialReview"]["ready"],true);
            assert_eq!(candidate_review.report["initialReview"]["trainingOrders"],30);
            assert_eq!(candidate_review.report["initialReview"]["calibrationOrders"],10);
            assert_eq!(candidate_review.report["initialReview"]["validationOrders"],10);
            let candidate=&comparison["frozenCandidate"];
            assert_eq!(candidate["support"]["product"]["positive"],24);
            assert_eq!(candidate["support"]["name"]["positive"],6);
            assert_ne!(candidate["support"],old_candidate["support"]);
            assert_eq!(candidate["typeCompetitionScopes"],old_candidate["typeCompetitionScopes"]);
            assert!(p["proposal"]["candidateBlendWeight"].as_f64().is_some_and(|w|w>0.0));
            for (part,expected_part) in [("training",&t),("calibration",&c),("validation",expected)]{
                let actual=candidate["cohortOrderHashes"][part].as_array().unwrap().iter()
                    .map(|v|v.as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
                assert_eq!(&actual,expected_part);
            }
            assert_eq!(comparison["currentApprovalComparison"]["failedOrders"],0);
            let requested=&comparison["requestedTypeHoldout"];
            assert_eq!(requested["independentOrders"],10);
            assert_eq!(requested["combinedApplication"]["selectedLocalPolicyApplied"],10);
            assert_eq!(requested["combined"]["correct"],improvements);
            assert_eq!(requested["selectedLocalAppliedImprovedOrders"],improvements);
            if case=="improvement"{
                assert_eq!(comparison["currentApprovalComparison"]["regressions"],0);
                assert_eq!(comparison["reason"],"full_validation_and_operational_authorization_pending");
            }else{
                assert!(comparison["currentApprovalComparison"]["regressions"].as_u64().is_some_and(|n|n>=5));
                assert_eq!(comparison["reason"],"current_approval_regression");
            }
            assert_eq!(candidate_review.current_inputs,vec![(None,prior_input.to_owned())]);
            assert_eq!(p["approved"],false);
            assert_eq!(p["activeBlendWeight"],0.0);
            assert_eq!(p["eligibleForAutomaticDecision"],false);
            // This is the existing isolated bound diagnostic writer, not
            // a worker run or a real approval. Its revision anchor belongs
            // to the isolated business fixture, not a claimed source load.
            candidate_review.report["inputCoverage"]=json!({"businessRevision":2});
            binding.finish_bound_business_inner(&mut conn,&business,&key,generation,
                &candidate_review.report,Some(&candidate_review)).unwrap();
            expected_consumed.extend(expected.iter().cloned());
            let stored=scoped_row(&conn,replacement_scope);
            assert_eq!((stored.0,stored.1),(generation,generation));
            assert_eq!(serde_json::from_str::<BTreeSet<String>>(&stored.4).unwrap(),expected_consumed);
            let saved:Value=serde_json::from_str(stored.6.as_deref().unwrap()).unwrap();
            assert_eq!(saved["probability"]["approvalReview"],candidate_review.report["probability"]["approvalReview"]);
            assert_eq!(review_row(&conn),prior_record);
            let tx=conn.transaction().unwrap();
            assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
            tx.commit().unwrap();
        }
        // Preserve the existing positive c/d comparison in an isolated
        // unconsumed fixture scope. Each exact client is fitted once.
        let cq=json!({"task":"type","clientId":"c"});
        let cg=recognition_learning_store::pending_fit_reviews(&conn,client_policy_scope).unwrap()
            .into_iter().find(|(k,_)|k==&client_key).unwrap().1;
        let cr=json!({"pattern":pattern,"task":"type","initialReview":true,"orders":entries});
        let mut cbinding=FitReviewInputs::new(&cr,client_policy_scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [Some("c".to_owned())].into_iter().collect(),Default::default());
        cbinding.begin(&conn,Some("c")).unwrap();
        let consumed=recognition_learning_store::consumed_holdouts(&conn,client_policy_scope).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut cbinding));
        let mut creview=crate::gateway::fit_confirmed_profiles_bound(&cr,None,&cq,true,&consumed,
            |orders,key|{
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.read(conn,orders,key)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.reserve(conn,&client_key,cg,input,selected,consume)
            },|_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        creview.report["inputCoverage"]=json!({"businessRevision":2});
        cbinding.finish_bound_business_inner(&mut conn,&business,&client_key,cg,&creview.report,Some(&creview)).unwrap();
        let client_diagnostic:String=conn.query_row(
            "SELECT diagnostic FROM recognition_learning_fit_review WHERE scope=?1 AND context_key=?2",
            params![client_policy_scope,&client_key],|r|r.get(0)).unwrap();
        let diagnostic:Value=serde_json::from_str(&client_diagnostic).unwrap();
        let cp=&diagnostic["probability"];
        let cc=&cp["approvalReview"]["frozenCandidate"];
        let ci=diagnostic["automaticReviewInput"].as_str().unwrap();
        assert_eq!(cc["context"],json!({"pattern":pattern,"task":"type","feature":null,"client":"c"}));
        assert!(cp["proposal"]["candidateBlendWeight"].as_f64().is_some_and(|w|w>0.0));
        assert_eq!(cp["probabilityEvaluationStatus"],"selected_local_policy_applied");
        let dq=json!({"task":"type","clientId":"d"});
        let dk=json!({"pattern":pattern,"task":"type","feature":null,"client":"d"}).to_string();
        let dg=recognition_learning_store::pending_fit_reviews(&conn,client_policy_scope).unwrap()
            .into_iter().find(|(k,_)|k==&dk).unwrap().1;
        let d_orders=&replacement_entries[..50];
        let expected_d=hashes(d_orders);
        let dr=json!({"pattern":pattern,"task":"type","initialReview":true,
            "orders":entries.iter().chain(d_orders.iter()).collect::<Vec<_>>()});
        let mut dbind=FitReviewInputs::new(&dr,client_policy_scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [Some("d".to_owned())].into_iter().collect(),Default::default());
        dbind.begin(&conn,Some("d")).unwrap();
        let consumed=recognition_learning_store::consumed_holdouts(&conn,client_policy_scope).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut dbind));
        approval_replay_counts_for_test(true);
        let mut d_reserved=0;
        let dreview=crate::gateway::fit_confirmed_profiles_bound(&dr,None,&dq,true,&consumed,
            |orders,key|{
                assert_eq!(key,&json!({"pattern":pattern,"task":"type","feature":null,"client":"d"}));
                assert_eq!(orders.len(),50);
                assert!(orders.iter().all(|o|crate::gateway::fit_snapshot_client_id(o)==Some("d")));
                assert_eq!(orders.iter().map(|o|hash(o["id"].as_str().unwrap())).collect::<BTreeSet<_>>(),expected_d);
                let (conn,binding)=&mut *calls.borrow_mut();
                binding.read(conn,orders,key)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                if consume{
                    d_reserved+=1;
                    assert_eq!(selected,&clean);
                    assert_prepared(selected);
                }
                binding.reserve(conn,&dk,dg,input,selected,consume)
            },|_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        assert_eq!(d_reserved,1);
        assert_consumed(&clean);
        assert_eq!(dreview.report["ledgerCoverage"]["verifiedContextOrders"],50);
        assert_eq!(dreview.report["initialReview"]["trainingOrders"],30);
        assert_eq!(dreview.report["initialReview"]["calibrationOrders"],10);
        assert_eq!(dreview.report["initialReview"]["validationOrders"],10);
        let dp=&dreview.report["probability"];
        let dc=&dp["approvalReview"]["frozenCandidate"];
        let di=dreview.report["automaticReviewInput"].as_str().unwrap();
        assert_eq!(dc["context"],json!({"pattern":pattern,"task":"type","feature":null,"client":"d"}));
        assert_ne!(cc["support"],dc["support"]);
        assert!(dp["proposal"]["candidateBlendWeight"].as_f64().is_some_and(|w|w>0.0));
        assert_eq!(dp["approvalReview"]["requestedTypeHoldout"]["combinedApplication"]["selectedLocalPolicyApplied"],10);
        assert_eq!(dp["approved"],false);
        assert_eq!(dp["activeBlendWeight"],0.0);
        assert_eq!(dp["eligibleForAutomaticDecision"],false);
        for (part,expected) in [("training",&t),("calibration",&c),("validation",&clean)]{
            let actual=dc["cohortOrderHashes"][part].as_array().unwrap().iter()
                .map(|v|v.as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
            assert_eq!(&actual,expected);
        }
        let decode_c=||crate::gateway::StoredTypePolicy::decode(cc,&cp["proposal"],ci).unwrap();
        let decode_d=||crate::gateway::StoredTypePolicy::decode(dc,&dp["proposal"],di).unwrap();
        for (client_id,probes,own,foreign) in [
            ("c",&entries[40..42],1u8,2u8),
            ("d",&replacement_entries[40..42],2u8,1u8)
        ]{
            for entry in probes{
                assert_eq!(crate::gateway::fit_snapshot_client_id(&entry["sourceOrder"]),Some(client_id));
                let replay=|which:u8|{
                    let payload=json!({"raw":entry["sourceOrder"]["confirmationSnapshot"]["raw"],
                        "state":entry["frozenState"],"client":{"id":client_id,"orderType":"AGENCY"}});
                    crate::gateway::analyze_order_with_stored_profiles(payload,|actual,client|{
                        assert_eq!(actual,&pattern);
                        assert_eq!(client,Some(client_id));
                        match which{
                            0=>Vec::new(),1=>vec![decode_c()],2=>vec![decode_d()],
                            3=>vec![decode_c(),decode_d()],4=>vec![decode_d(),decode_c()],
                            _=>unreachable!()
                        }
                    }).unwrap()
                };
                let baseline=replay(0);
                let isolated=replay(own);
                assert_eq!(replay(foreign),baseline);
                assert!(isolated["competitionInputs"].as_array().unwrap().iter().any(|input|
                    input["task"]=="type"&&input["policyStatus"]=="applied"));
                assert_ne!(isolated["recipients"],baseline["recipients"]);
                assert_eq!(replay(3),isolated);
                assert_eq!(replay(4),isolated);
            }
            println!("same-pattern-client policy={client_id} probes=2 applied=2 foreign_baseline_equal=true both_orders_full_response_equal=true");
        }
        let client_diagnostic_after:String=conn.query_row(
            "SELECT diagnostic FROM recognition_learning_fit_review WHERE scope=?1 AND context_key=?2",
            params![client_policy_scope,&client_key],|r|r.get(0)).unwrap();
        assert_eq!(client_diagnostic_after,client_diagnostic);
        println!("same-pattern-client isolation c_blend={} d_blend={} d_sources=50 mixed_sources=100 c_diagnostic_unchanged=true approved=false",
            cp["proposal"]["candidateBlendWeight"],dp["proposal"]["candidateBlendWeight"]);
        // Distinct-pattern positive policies: use B's already fitted
        // diagnostic, and fit A once from its own 50 audited orders.
        // No repeat B30 fit, no A1000 feature fitting, no approval.
        assert_eq!(alternate_entries.len(),50);
        let a_pattern=alternate_entries[0]["sourceOrder"]["confirmationSnapshot"]["recognitionBaseline"]
            ["initialAnalysis"]["documentStructure"]["pattern"].clone();
        assert_ne!(a_pattern,pattern);
        let a_key=json!({"pattern":a_pattern,"task":"type","feature":null,"client":null}).to_string();
        let a_generation=recognition_learning_store::pending_fit_reviews(&conn,alternate_scope).unwrap()
            .into_iter().find(|(k,_)|k==&a_key).unwrap().1;
        let a_request=json!({"pattern":a_pattern,"task":"type","initialReview":true,"orders":alternate_entries});
        let a_orders=a_request["orders"].as_array().unwrap();
        let a_holdout=hashes(&a_orders[40..]);
        assert_eq!(a_holdout.len(),10);
        assert!(hashes(a_orders).is_disjoint(&old_all));
        assert!(hashes(a_orders).is_disjoint(&new_all));
        let mut a_binding=FitReviewInputs::new(&a_request,alternate_scope,PreviewStore::fit_source_version(&conn).unwrap(),
            [None].into_iter().collect(),Default::default());
        a_binding.begin(&conn,None).unwrap();
        let calls=std::cell::RefCell::new((&mut conn,&mut a_binding));
        approval_replay_counts_for_test(true);
        let mut a_reserved=0;
        let a_review=crate::gateway::fit_confirmed_profiles_bound(&a_request,None,&query,true,&std::collections::BTreeSet::new(),
            |orders,key|{
                assert_eq!(key["pattern"],a_pattern);
                let (conn,binding)=&mut *calls.borrow_mut();
                let rows=binding.read(conn,orders,key)?;
                assert_eq!(rows.len(),50);
                Ok(rows)
            },
            |input,selected,consume|{
                let (conn,binding)=&mut *calls.borrow_mut();
                if consume{
                    assert_eq!(selected,&a_holdout);
                    assert_prepared(selected);
                    a_reserved+=1;
                }
                let allowed=binding.reserve(conn,&a_key,a_generation,input,selected,consume)?;
                assert!(allowed);
                Ok(allowed)
            },|_,_|Ok(Vec::new())).unwrap();
        drop(calls);
        let ap=&a_review.report["probability"];
        println!("distinct-positive-pattern A={} proposal={} review={}",a_pattern,ap["proposal"],ap["approvalReview"]);
        assert_eq!(a_reserved,1);
        assert_consumed(&a_holdout);
        assert_eq!(a_review.report["initialReview"]["trainingOrders"],30);
        assert_eq!(a_review.report["initialReview"]["calibrationOrders"],10);
        assert_eq!(a_review.report["initialReview"]["validationOrders"],10);
        assert!(ap["proposal"]["candidateBlendWeight"].as_f64().is_some_and(|w|w>0.0));
        assert_eq!(ap["approvalReview"]["requestedTypeHoldout"]["combinedApplication"]["selectedLocalPolicyApplied"],10);
        assert_eq!(ap["approvalReview"]["requestedTypeHoldout"]["combined"]["correct"],10);
        assert_eq!(ap["approved"],false);
        assert_eq!(ap["activeBlendWeight"],0.0);
        assert_eq!(ap["eligibleForAutomaticDecision"],false);
        let a_candidate=&ap["approvalReview"]["frozenCandidate"];
        let a_input=a_review.report["automaticReviewInput"].as_str().unwrap();
        assert_eq!(a_candidate["context"]["pattern"],a_pattern);
        assert_eq!(old_candidate["context"]["pattern"],pattern);
        assert_ne!(a_candidate["support"],old_candidate["support"]);
        let decode_a=||crate::gateway::StoredTypePolicy::decode(a_candidate,&ap["proposal"],a_input).unwrap();
        let decode_b=||crate::gateway::StoredTypePolicy::decode(old_candidate,&first["proposal"],prior_input).unwrap();
        // Replay existing fixed validation inputs only as invariance probes,
        // never as fresh independent truth or approval evidence. The native
        // loader receives both decoded, actually fitted candidates together.
        let replay=|entry:&Value,expected:&Value,which:u8|{
            let payload=json!({"raw":entry["sourceOrder"]["confirmationSnapshot"]["raw"],
                "state":entry["frozenState"],"client":{"id":"c","orderType":"AGENCY"}});
            crate::gateway::analyze_order_with_stored_profiles(payload,|actual,client|{
                assert_eq!(actual,expected);
                assert_eq!(client,Some("c"));
                match which{
                    0=>Vec::new(),1=>vec![decode_a()],2=>vec![decode_b()],
                    3=>vec![decode_a(),decode_b()],4=>vec![decode_b(),decode_a()],
                    _=>unreachable!()
                }
            }).unwrap()
        };
        for (label,expected,probes,own,foreign) in [
            ("A",&a_pattern,&a_orders[40..42],1u8,2u8),
            ("B",&pattern,&entries[40..42],2u8,1u8)
        ]{
            for entry in probes{
                let baseline=replay(entry,expected,0);
                let isolated=replay(entry,expected,own);
                assert_eq!(replay(entry,expected,foreign),baseline);
                assert!(isolated["competitionInputs"].as_array().unwrap().iter().any(|input|
                    input["task"]=="type"&&input["policyStatus"]=="applied"));
                assert_ne!(isolated["recipients"],baseline["recipients"]);
                assert_eq!(replay(entry,expected,3),isolated);
                assert_eq!(replay(entry,expected,4),isolated);
            }
            println!("distinct-positive-pattern policy={label} probes=2 applied=2 foreign_baseline_equal=true both_orders_full_response_equal=true");
        }
        assert_eq!(review_row(&conn),prior_record);
        assert!(operational_approval_authority().is_none());
        let tx=conn.transaction().unwrap();
        assert!(!recognition_learning_store::approval_storage_exists(&tx).unwrap());
        tx.commit().unwrap();
        println!("distinct-positive-pattern isolation A_blend={} B_blend={} A_probes=2 B_probes=2 approved=false",
            ap["proposal"]["candidateBlendWeight"],first["proposal"]["candidateBlendWeight"]);
        drop(conn);
        drop(store);
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn sealed_structural_learning_reaches_native_fit_without_mixing_cohorts(){
        let raw=concat!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-5678\n",
            "메모: 문 앞\n메모: 평일 배송\n메모: 경비실\n메모: 부재 시 연락\n",
            "경기도 성남시 분당구 불정로 6\n수취인: 박가상");
        let catalog=json!({"revision":1,"products":[],"aliases":[],"clients":[]});
        let first=crate::gateway::analyze_learning_for_test(raw,&catalog).unwrap();
        let digest=first["catalogInputDigest"].as_str().unwrap().to_owned();
        let pattern=first["documentStructure"]["pattern"].clone();
        let entries=(std::iter::once(1).chain(10..=20)).map(|day|{
            let start=format!("2026-01-{day:02}T00:00:00Z");
            let end=format!("2026-01-{day:02}T00:01:00Z");
            let mut frozen=first.clone();
            frozen["recognitionContext"]=json!({"catalogRevision":1,"catalogInputDigest":digest,"analysisAt":start});
            json!({"analysisAt":start,"sourceOrder":{"id":format!("sealed-{day}"),
                "confirmedAt":end,"learningActive":true,"recognitionAuditEvents":[],
                "confirmationSnapshot":{"raw":raw,"at":end,"recipients":frozen["recipients"],
                    "recognitionBaseline":{"schemaVersion":1,"auditEventIds":[],"initialAnalysis":frozen}}}})
        }).collect::<Vec<_>>();
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        recognition_learning_store::prepare(&conn).unwrap();
        // Persist every cohort so the reader must not accidentally use
        // aggregate counts that contain calibration or validation.
        for entry in &entries{
            let input=&entry["sourceOrder"];
            let report=crate::gateway::summarize_learning_for_test(input).unwrap();
            let prepared=recognition_learning_store::prepare_order(input,&report).unwrap();
            let tx=conn.transaction().unwrap();
            recognition_learning_store::mark_pending(&tx,"test",input["id"].as_str().unwrap()).unwrap();
            recognition_learning_store::apply(&tx,"test",&prepared).unwrap();
            // Replaying the same confirmation must not add a second vote.
            recognition_learning_store::apply(&tx,"test",&prepared).unwrap();
            tx.commit().unwrap();
        }
        let mut catalogs=serde_json::Map::new();
        catalogs.insert(digest,catalog);
        let mut request=json!({"pattern":pattern,"task":"partial_order",
            "calibrationFrom":"2026-01-10T00:00:00Z","validationFrom":"2026-01-20T00:00:00Z",
            "evaluationAsOf":"2026-01-30T00:00:00Z","frozenCatalogs":catalogs,"orders":entries});
        let training=&request["orders"][0]["sourceOrder"];
        let key=json!({"pattern":pattern,"task":"partial_order","feature":null,"client":null});
        {
            let tx=conn.transaction().unwrap();
            let rows=verified_candidate_orders_in(&tx,"test",&[training],&key).unwrap();
            let counts=&rows["sealed-1"]["weakCandidateOrders"];
            assert!(counts.as_object().is_some_and(|m|!m.is_empty()&&m.values().all(|v|v==1)));
            let mut other=key.clone();other["client"]=json!("not-this-client");
            assert!(verified_candidate_orders_in(&tx,"test",&[training],&other).unwrap()["sealed-1"].is_null());
            let mut other=key.clone();other["pattern"]=json!({"version":3,"roles":[16]});
            assert!(verified_candidate_orders_in(&tx,"test",&[training],&other).unwrap()["sealed-1"].is_null());
            assert!(verified_candidate_orders_in(&tx,"other-db",&[training],&key).unwrap().is_empty());
            let mut changed=training.clone();changed["confirmedAt"]=json!("2026-01-01T00:02:00Z");
            assert!(verified_candidate_orders_in(&tx,"test",&[&changed],&key).unwrap().is_empty());
            recognition_learning_store::mark_pending(&tx,"test","sealed-1").unwrap();
            assert!(verified_candidate_orders_in(&tx,"test",&[training],&key).unwrap().is_empty());
            tx.rollback().unwrap();
        }
        // Use the same persisted independent orders to exercise the
        // native binding boundary. The witness below is a structural
        // fixture, NOT a native positive candidate or approval proof.
        {
            use sha2::{Digest,Sha256};
            let context=json!({"pattern":pattern,"task":"type","feature":null,"client":null});
            let mut binding=FitReviewInputs::new(&request,"test",PreviewStore::fit_source_version(&conn).unwrap(),
                [None].into_iter().collect(),Default::default());
            binding.begin(&conn,None).unwrap();
            let counts=binding.read(&conn,&[training],&context).unwrap();
            assert!(counts["sealed-1"].is_object());
            let proof=|counts:Value|json!({"version":2,"source":"a".repeat(64),"trainingCounts":counts,
                "observations":[{"key":[{"start":0,"end":1},"type",null],"digest":"b".repeat(64),"protection":false}]});
            let hashes=|id:&str|vec![format!("{:x}",Sha256::digest(id.as_bytes()))];
            let candidate=json!({"context":context,"cohortOrderHashes":{"training":hashes("sealed-1"),
                "calibration":hashes("sealed-10"),"validation":hashes("sealed-20")}});
            let mut review=crate::gateway::BoundFitReview{
                report:json!({"probability":{"approvalReview":{"frozenCandidate":candidate}}}),
                members:Some([
                    [("sealed-1".to_owned(),proof(counts["sealed-1"].clone()))].into_iter().collect(),
                    [("sealed-10".to_owned(),proof(Value::Null))].into_iter().collect(),
                    [("sealed-20".to_owned(),proof(Value::Null))].into_iter().collect()]),
                current_inputs:Vec::new()
            };
            let mut support=serde_json::Map::new();
            for (metric,field) in [("weakCandidateOrders","weak"),("explicitPositiveCandidateOrders","positive"),
                ("explicitNegativeCandidateOrders","negative")]{
                for (name,count) in counts["sealed-1"][metric].as_object().unwrap(){
                    support.entry(name.clone()).or_insert_with(||json!({"weak":0,"positive":0,"negative":0}))[field]=count.clone();
                }
            }
            let candidate=&mut review.report["probability"]["approvalReview"]["frozenCandidate"];
            candidate["support"]=Value::Object(support);
            for (role,part) in ["training","calibration","validation"].into_iter().zip(review.members.as_ref().unwrap()){
                candidate["usedCohortDigests"][role]=json!(format!("{:x}",Sha256::digest(serde_json::to_vec(&json!(part)).unwrap())));
            }
            assert_eq!(binding.consumed.len(),1);
            binding.validate_approval_members(&context.to_string(),&review).unwrap();
            assert_eq!(binding.consumed.len(),1);
            assert_eq!(binding.facts.len(),1);
            let tx=conn.unchecked_transaction().unwrap();
            assert!(binding.authorized_fit(&tx,&review,None).unwrap().is_none());
            tx.commit().unwrap();
            let mut invalid=review;
            invalid.members.as_mut().unwrap()[2].insert("sealed-10".into(),proof(Value::Null));
            assert!(binding.validate_approval_members(&context.to_string(),&invalid).is_err());
        }
        conn.execute_batch("PRAGMA query_only=ON").unwrap();
        let mut read=|orders:&[&Value],key:&Value|{
            assert_eq!(orders.len(),1);
            assert_eq!(orders[0]["id"],"sealed-1");
            let tx=conn.transaction().map_err(|e|e.to_string())?;
            let rows=verified_candidate_orders_in(&tx,"test",orders,key)?;
            tx.commit().map_err(|e|e.to_string())?;
            Ok(rows)
        };
        let result=crate::gateway::fit_learning_for_test(&request,&mut read).unwrap();
        assert_eq!(result["ledgerCoverage"]["verifiedContextOrders"],1);
        let p=&result["probability"];
        assert_eq!(p["trainingOrders"],1);
        assert_eq!(p["calibrationAttemptedOrders"],10);
        assert_eq!(p["calibrationSamples"],0); // notes: existing structural exclusion
        assert_eq!(p["validationOrders"],1);
        assert!(p["proposal"].is_null());
        assert_eq!(p["probabilityEvaluationStatus"],"no_fit");
        let held=&p["holdout"]["unchangedProxy"];
        assert!(held["eligible"].as_u64().is_some_and(|n|n>0));
        assert_eq!(held["allDecisions"]["combined"]["total"],held["eligible"]);
        assert_eq!(held["allDecisions"]["combined"]["baselineFallback"],held["eligible"]);
        // Same sealed orders, existing eligible address competition:
        // the original calibration algorithm (not a forced fit) is used.
        request["task"]=json!("recipient_ownership");
        request["sourceKind"]=json!("address");
        let result=crate::gateway::fit_learning_for_test(&request,&mut read).unwrap();
        assert_eq!(result["ledgerCoverage"]["verifiedContextOrders"],1);
        let p=&result["probability"];
        assert_eq!(p["trainingOrders"],1);
        assert_eq!(p["calibrationOrders"],10);
        assert_eq!(p["validationOrders"],1);
        assert!(!p["proposal"].is_null());
        let held=&p["holdout"]["unchangedProxy"];
        assert!(held["paired"].as_u64().is_some_and(|n|n>0));
        assert_eq!(held["allDecisions"]["combined"]["total"],held["eligible"]);
        assert_eq!(p["activeBlendWeight"],0.0);
        assert_eq!(p["approved"],false);
        println!("sealed-learning synthetic address calibrationSamples={} supported={} blend={} paired={}",
            p["calibrationSamples"],p["calibrationSupportedSamples"],p["proposal"]["candidateBlendWeight"],held["paired"]);
    }
    #[test]
    fn pattern_a1000_b30_keeps_native_fit_independent(){
        // Synthetic structural stress only; never production provenance or approval.
        // Reuse the real source projection, analysis, sealed ledger and diagnostic fit.
        let catalog=json!({"revision":1,"products":[],"aliases":[],"clients":[]});
        let mut state=json!({"orders":[],"workflow":{"groups":[{"id":"g"}],"shipments":[],"events":[]}});
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        recognition_learning_store::prepare(&conn).unwrap();
        let build=|state:&mut Value,is_b:bool,count:usize|{
            let mut pattern=None;
            let mut digest=None;
            let mut raws=BTreeSet::new();
            for i in 0..count{
                let id=format!("scale-{}-{i:04}",if is_b{"b"}else{"a"});
                let raw=if is_b{
                    format!("수취인: 김가상\n서울특별시 마포구 월드컵로 20\n010-1234-{:04}\n메모: 문 앞\n메모: 평일 배송\n메모: 경비실\n메모: 부재 시 연락\n경기도 성남시 분당구 불정로 6\n수취인: 박가상",5000+i)
                }else{
                    format!("수취인: 이가상\n서울특별시 마포구 월드컵로 20\n010-8765-{:04}",1000+i)
                };
                assert!(raws.insert(raw.clone()));
                let mut first=crate::gateway::analyze_learning_for_test(&raw,&catalog).unwrap();
                let p=first["documentStructure"]["pattern"].clone();
                assert!(p["roles"].is_array());
                if let Some(prior)=&pattern{assert_eq!(prior,&p);}else{pattern=Some(p);}
                let d=first["catalogInputDigest"].as_str().unwrap().to_owned();
                if let Some(prior)=&digest{assert_eq!(prior,&d);}else{digest=Some(d.clone());}
                let day=if is_b{i+1}else{1};
                let minute=if is_b{0}else{i%60};
                let hour=if is_b{0}else{i/60};
                let start=format!("2026-01-{day:02}T{hour:02}:{minute:02}:00Z");
                let end=format!("2026-01-{day:02}T{hour:02}:{minute:02}:01Z");
                first["recognitionContext"]=json!({"catalogRevision":1,"catalogInputDigest":d,"analysisAt":start});
                state["orders"].as_array_mut().unwrap().push(json!({"id":id,"raw":raw,
                    "confirmedAt":end,"recipients":first["recipients"],
                    "confirmationSnapshot":{"raw":raw,"at":end,"recipients":first["recipients"],
                        "recognitionBaseline":{"schemaVersion":1,"auditEventIds":[],"initialAnalysis":first}}}));
                state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                    "id":format!("shipment-{id}"),"orderId":id,"groupId":"g","step":1}));
            }
            (pattern.unwrap(),digest.unwrap())
        };
        let persist=|conn:&mut Connection,sources:&[Value]|{
            let tx=conn.transaction().unwrap();
            for input in sources{
                let report=crate::gateway::summarize_learning_for_test(input).unwrap();
                assert_eq!(report["auditCoverage"]["verifiedManifestOrders"],1);
                assert!(report["fieldContextStatistics"].as_array().is_some_and(|v|!v.is_empty()));
                let prepared=recognition_learning_store::prepare_order(input,&report).unwrap();
                recognition_learning_store::mark_pending(&tx,"test-scale",input["id"].as_str().unwrap()).unwrap();
                recognition_learning_store::apply(&tx,"test-scale",&prepared).unwrap();
            }
            tx.commit().unwrap();
        };
        let (b_pattern,digest)=build(&mut state,true,30);
        let b=PreviewStore::learning_source_candidates(&state,&b_pattern,None);
        assert_eq!(b.len(),30);
        persist(&mut conn,&b);
        let b_totals=recognition_learning_store::pattern_totals(&conn,"test-scale",&b_pattern).unwrap();
        assert!(b_totals.iter().any(|r|r["metric"]=="independentOrders"&&r["amount"]==30));
        let fit=|conn:&mut Connection,sources:&[Value]|{
            let entries=sources.iter().map(|source|json!({
                "analysisAt":source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]["analysisAt"],
                "sourceOrder":source})).collect::<Vec<_>>();
            let mut catalogs=serde_json::Map::new();
            catalogs.insert(digest.clone(),catalog.clone());
            let request=json!({"pattern":b_pattern,"task":"recipient_ownership","sourceKind":"address",
                "calibrationFrom":"2026-01-11T00:00:00Z","validationFrom":"2026-01-21T00:00:00Z",
                "evaluationAsOf":"2026-02-01T00:00:00Z","frozenCatalogs":catalogs,"orders":entries});
            let expected=(0..10).map(|i|format!("scale-b-{i:04}")).collect::<BTreeSet<_>>();
            let mut actual_counts=None;
            let result=crate::gateway::fit_learning_for_test(&request,|orders,key|{
                let actual=orders.iter().map(|o|o["id"].as_str().unwrap().to_owned()).collect::<BTreeSet<_>>();
                assert_eq!(orders.len(),10);
                assert_eq!(actual,expected);
                assert_eq!(key["pattern"],b_pattern);
                let tx=conn.transaction().map_err(|e|e.to_string())?;
                let rows=verified_candidate_orders_in(&tx,"test-scale",orders,key)?;
                tx.commit().map_err(|e|e.to_string())?;
                assert_eq!(rows.len(),10);
                assert!(rows.values().all(Value::is_object));
                actual_counts=Some(rows.clone());
                Ok(rows)
            }).unwrap();
            assert_eq!(result["ledgerCoverage"]["verifiedContextOrders"],10);
            let p=&result["probability"];
            assert_eq!(p["trainingOrders"],10);
            assert_eq!(p["calibrationOrders"],10);
            assert_eq!(p["validationOrders"],10);
            assert!(!p["proposal"].is_null());
            assert!(p["holdout"]["unchangedProxy"]["paired"].as_u64().is_some_and(|n|n>0));
            assert_eq!(p["approved"],false);
            assert_eq!(p["activeBlendWeight"],0.0);
            (result,actual_counts.unwrap())
        };
        let before=fit(&mut conn,&b);
        let (a_pattern,a_digest)=build(&mut state,false,1000);
        assert_ne!(a_pattern,b_pattern);
        assert_eq!(a_digest,digest);
        let a=PreviewStore::learning_source_candidates(&state,&a_pattern,None);
        assert_eq!(a.len(),1000);
        persist(&mut conn,&a);
        let a_totals=recognition_learning_store::pattern_totals(&conn,"test-scale",&a_pattern).unwrap();
        assert!(a_totals.iter().any(|r|r["metric"]=="independentOrders"&&r["amount"]==1000));
        assert_eq!(recognition_learning_store::pattern_totals(&conn,"test-scale",&b_pattern).unwrap(),b_totals);
        let selected=PreviewStore::learning_source_candidates(&state,&b_pattern,None);
        assert_eq!(selected,b);
        let after=fit(&mut conn,&selected);
        assert_eq!(before,after);
        println!("A1000_B30 synthetic isolation: A=1000 B=30 training=10 calibration=10 validation=10 ledger_equal=true source_equal=true fit_equal=true proposal={} holdout={}",
            after.0["probability"]["proposal"],after.0["probability"]["holdout"]["unchangedProxy"]);
    }
    #[test]
    fn later_confirmed_edit_history_is_retained_even_after_value_restoration(){
        let row=json!({"id":"r","name":"가","items":[{"id":"i","quantity":1}]});
        let mut changed=row.clone();changed["items"][0]["quantity"]=json!(2);
        let state=json!({"orders":[{"id":"a","confirmedAt":"2026-01-01T00:00:00Z","raw":"가","clientId":"c",
            "recipients":[row],"confirmationSnapshot":{"at":"2026-01-01T00:00:00Z","raw":"가","recipients":[row],
            "data":{"clientId":"c"},"recognitionBaseline":{"schemaVersion":1}}}],
            "workflow":{"groups":[{"id":"g"}],"shipments":[{"id":"s","orderId":"a","groupId":"g","step":1}],
            "events":[{"action":"확정 주문 수정","reason":"quantity","at":"2026-01-02T00:00:00Z","shipmentIds":["s"],
                "before":row,"after":changed},{"action":"확정 주문 수정","reason":"quantity","at":"2026-01-03T00:00:00Z",
                "shipmentIds":["s"],"before":changed,"after":row}]}});
        let input=learning_input(&state,"a");
        assert_eq!(input["learningActive"],true);
        assert_eq!(input["postConfirmationEdits"].as_array().unwrap().len(),2);
        assert_eq!(input["currentRecipients"][0]["items"][0]["quantity"],1);
    }
    #[test]
    fn learning_lifecycle_retracts_cancelled_deleted_and_recorrected_orders(){
        let row=json!({"name":"가","items":[{"productId":"p","quantity":1}]});
        let mut state=json!({"orders":[{"id":"a","confirmedAt":"t","raw":"가","clientId":"c",
            "recipients":[row],"confirmationSnapshot":{"at":"t","raw":"가","recipients":[row],
            "data":{"clientId":"c"},"recognitionBaseline":{"schemaVersion":1}}}],
            "workflow":{"groups":[{"id":"g"}],"shipments":[{"orderId":"a","groupId":"g","step":1}]}});
        assert_eq!(learning_input(&state,"a")["learningActive"],true);
        state["workflow"]["shipments"][0]["step"]=json!(0);
        assert_eq!(learning_input(&state,"a")["learningActive"],false);
        state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({"orderId":"a","groupId":"g","step":1}));
        state["workflow"]["shipments"].as_array_mut().unwrap().pop();
        state["workflow"]["shipments"][0]["step"]=json!(1);
        state["workflow"]["groups"][0]["deletedAt"]=json!("t");
        assert_eq!(learning_input(&state,"a")["learningActive"],false);
        state["workflow"]["groups"][0]["deletedAt"]=Value::Null;
        state["orders"][0]["recipients"][0]["items"][0]["quantity"]=json!(2);
        let partial=learning_input(&state,"a");
        assert_eq!(partial["learningActive"],true);
        assert_eq!(partial["currentRecipients"][0]["items"][0]["quantity"],2);
        assert_eq!(partial["confirmationSnapshot"]["recipients"][0]["items"][0]["quantity"],1);
        state["orders"][0]["recipients"][0]["items"][0]["quantity"]=json!(1);
        assert_eq!(learning_input(&state,"a")["learningActive"],true);
        assert_eq!(learning_input(&state,"missing")["learningActive"],false);
        state["orders"][0]["deletedAt"]=json!("t");
        // Projection-only lifecycle cases. The separate native assignment
        // fixture executes the real advance/undo/advance rules.
        state["orders"][0]["deletedAt"]=Value::Null;
        state["workflow"]["shipments"][0]["id"]=json!("s1");
        state["workflow"]["groups"].as_array_mut().unwrap().push(json!({"id":"g2"}));
        state["workflow"]["shipments"].as_array_mut().unwrap().extend([
            json!({"id":"s2","orderId":"a","groupId":"g2","step":1}),
            json!({"id":"archived","orderId":"a","groupId":"g","step":0,"legacyArchived":true})
        ]);
        state["workflow"]["events"]=json!([{"id":"old-archive","action":"배송 건 제외","shipmentIds":["archived"]}]);
        let boundary=approval_workflow_boundary(&state,"a").unwrap();
        use recognition_learning_store::ApprovalEvidence::{Valid,Held,Invalid};
        assert_eq!(boundary["shipments"],json!(["s1","s2"]));
        assert!(workflow_approval_state(&state,"a",&boundary)==Valid);
        state["workflow"]["events"].as_array_mut().unwrap().push(json!({
            "id":"partial-undo","action":"이전 단계 취소","shipmentIds":["s1"],"before":1,"after":0
        }));
        state["workflow"]["shipments"][0]["step"]=json!(0);
        assert!(workflow_approval_state(&state,"a",&boundary)==Held);
        state["workflow"]["shipments"][0]["step"]=json!(1);
        assert!(workflow_approval_state(&state,"a",&boundary)==Valid);
        state["workflow"]["shipments"].as_array_mut().unwrap().push(json!({"id":"s3","orderId":"a","groupId":"g2","step":1}));
        assert!(workflow_approval_state(&state,"a",&boundary)==Valid);
        state["workflow"]["events"].as_array_mut().unwrap().push(json!({
            "id":"other-undo","action":"이전 단계 취소","shipmentIds":["s2"],"before":1,"after":0
        }));
        // Both IDs were cancelled at some time, but the order of
        // restoration is not established by the old unordered history.
        assert!(workflow_approval_state(&state,"a",&boundary)==Held);
        for ship in state["workflow"]["shipments"].as_array_mut().unwrap(){
            ship["step"]=json!(if ship["id"]=="s3"{1}else{0});
        }
        let before_last=state.clone();
        state["workflow"]["shipments"].as_array_mut().unwrap().iter_mut()
            .find(|ship|ship["id"]=="s3").unwrap()["step"]=json!(0);
        state["workflow"]["events"].as_array_mut().unwrap().push(json!({
            "id":"last-undo","action":"이전 단계 취소","shipmentIds":["s3"],"before":1,"after":0
        }));
        let mut ambiguous_commit=state.clone();
        ambiguous_commit["workflow"]["events"].as_array_mut().unwrap().push(json!({
            "id":"another-undo","action":"이전 단계 취소","shipmentIds":["s3"],"before":1,"after":0
        }));
        record_committed_whole_cancellations(&before_last,&mut ambiguous_commit).unwrap();
        assert!(ambiguous_commit["workflow"]["events"].as_array().unwrap().iter().all(|e|
            e.get("committedWholeCancellationOrders").is_none()));
        record_committed_whole_cancellations(&before_last,&mut state).unwrap();
        assert_eq!(state["workflow"]["events"].as_array().unwrap().last().unwrap()["committedWholeCancellationOrders"],json!(["a"]));
        assert!(workflow_approval_state(&state,"a",&boundary)==Invalid);
        for ship in state["workflow"]["shipments"].as_array_mut().unwrap().iter_mut().filter(|ship|ship["legacyArchived"]!=true){
            ship["step"]=json!(1);
        }
        assert!(workflow_approval_state(&state,"a",&boundary)==Invalid);
        let renewed=approval_workflow_boundary(&state,"a").unwrap();
        assert!(workflow_approval_state(&state,"a",&renewed)==Valid);
        // A retained committed cancellation is independent of a missing
        // earlier archive event. Without the witness, that gap is Held.
        let mut missing_history=state.clone();
        missing_history["workflow"]["events"].as_array_mut().unwrap()
            .retain(|e|e["id"]!="old-archive");
        assert!(workflow_approval_state(&missing_history,"a",&boundary)==Invalid);
        missing_history["workflow"]["events"].as_array_mut().unwrap()
            .iter_mut().find(|e|e["id"]=="last-undo").unwrap()
            .as_object_mut().unwrap().remove("committedWholeCancellationOrders");
        assert!(workflow_approval_state(&missing_history,"a",&boundary)==Held);
    }
}

// Stable keyset paging: no unbounded loading and no write on the audit path.
// A missing historical context is preserved as NULL, not reconstructed.
fn audit_events_for_order(conn:&Connection,id:&str)->Result<Vec<Value>,LearningError>{
    let mut events=Vec::new();let mut cursor=Value::Null;
    loop{
        let page=query_reception_audit_page(conn,&json!({"orderId":id,"limit":250,"cursor":cursor}))?;
        events.extend(page["events"].as_array().ok_or("정정 감사 조회 오류")?.iter().cloned());
        if events.len()>1000{return Err("정정 감사 조회 한도 초과".into());}
        cursor=page["nextCursor"].clone();
        if cursor.is_null(){break;}
    }
    Ok(events)
}
fn query_reception_audit_page(conn:&Connection,query:&Value)->Result<Value,LearningError>{
    let limit=query.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1,250) as usize;
    let order_id=query.get("orderId").and_then(Value::as_str);
    let client_id=query.get("clientId").and_then(Value::as_str);
    let since=query.get("since").and_then(Value::as_str);
    let cursor=query.get("cursor").filter(|v|!v.is_null());
    let (at,id)=if let Some(c)=cursor{
        (Some(c["at"].as_str().filter(|v|!v.is_empty()).ok_or("감사 조회 커서 시각 오류")?),
         Some(c["id"].as_str().filter(|v|!v.is_empty()).ok_or("감사 조회 커서 ID 오류")?))
    }else{(None,None)};
    let has_context:i64=conn.query_row(
        "SELECT count(*) FROM pragma_table_info('reception_edit_audit') WHERE name='context_json'",
        [],|r|r.get(0))?;
    let context=if has_context==1{"context_json"}else{"NULL"};
    let sql=format!("SELECT id,order_id,source_raw,initial_analysis_json,
        before_rows_json,after_rows_json,recorded_at,{context}
        FROM reception_edit_audit
        WHERE (?1 IS NULL OR order_id=?1)
          AND (?2 IS NULL OR json_extract({context},'$.clientId')=?2)
          AND (?3 IS NULL OR recorded_at>=?3)
          AND (?4 IS NULL OR (recorded_at,id)>(?4,?5))
        ORDER BY recorded_at,id LIMIT ?6");
    let mut stmt=conn.prepare(&sql)?;
    let records=stmt.query_map(params![order_id,client_id,since,at,id,(limit+1) as i64],|r|Ok((
        r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
        r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,
        r.get::<_,String>(6)?,r.get::<_,Option<String>>(7)?
    )))?;
    let mut events=Vec::new();
    let mut has_more=false;
    for record in records{
        // Only a row selected for one order can be quarantined as its
        // evidence. A broad audit read or SQL execution failure stays global.
        let (id,order,raw,initial,before,after,at,context)=record.map_err(|e|
            if order_id.is_some(){LearningError::order_row(e)}else{e.into()})?;
        if events.len()==limit{has_more=true;break;}
        let parse=|s:&str|serde_json::from_str::<Value>(s)
            .map_err(|e|format!("저장된 정정 이력 JSON 오류: {e}"));
        events.push(json!({"id":id,"orderId":order,"sourceRaw":raw,
            "initialAnalysis":parse(&initial)?,"beforeRows":parse(&before)?,
            "afterRows":parse(&after)?,"at":at,
            "context":context.as_deref().map(parse).transpose()?}));
    }
    let next=if has_more{events.last().map(|v|json!({"at":v["at"],"id":v["id"]}))}else{None};
    Ok(json!({"events":events,"nextCursor":next}))
}

// Legacy events have unknown context. Never synthesize historical evidence.
fn ensure_reception_audit_context(conn:&Connection)->Result<(),String>{
    let has_context=||->Result<bool,String>{
        let exists:i64=conn.query_row(
            "SELECT count(*) FROM pragma_table_info('reception_edit_audit') WHERE name='context_json'",
            [],|row|row.get(0)).map_err(|e|e.to_string())?;
        Ok(exists!=0)
    };
    // The ordinary initialized path is read-only. A missing column still
    // obtains the original writer reservation and rechecks under that lock.
    if has_context()?{return Ok(())}
    conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e|e.to_string())?;
    let result=(||->Result<(),String>{
        if !has_context()?{
            conn.execute_batch("ALTER TABLE reception_edit_audit ADD COLUMN context_json TEXT
                CHECK(context_json IS NULL OR json_valid(context_json));")
                .map_err(|e|e.to_string())?;
        }
        conn.execute_batch("COMMIT;").map_err(|e|e.to_string())
    })();
    if result.is_err(){let _=conn.execute_batch("ROLLBACK;");}
    result.map_err(|e|format!("수정 감사 이력 확장 실패: {e}"))
}

/// Audit the actual native worksheet, not an inferred reconstruction of
/// the initial parser output. Identical final values may have different
/// source bindings; a no-op or a reverted gesture must not count as a correction.
pub(crate) fn reception_edit_event(
    row:&WorkingReception,raw:&str,before:&Value,after_model:&Value,
    after_order:&[String],after_rows:&Value,
)->Option<Value>{
    if raw.trim().is_empty() || row.raw!=raw ||
        row.analysis_raw.as_deref()!=Some(raw){return None;}
    let original=row.analysis_evidence.as_ref()
        .filter(|v|v["recipients"].is_array())?;
    let previous=before.get("model")?;
    let before_rows=previous.get("rows").filter(|v|v.is_array())?;
    let snapshot=|model:&Value,order:&Value|json!({
        "blocks":model["blocks"],"assignments":model["assignments"],
        "assignmentOrder":order
    });
    let before_classification=snapshot(previous,&before["assignmentOrder"]);
    let after_classification=snapshot(after_model,&json!(after_order));
    if !valid_audit_classification(&before_classification) ||
       !valid_audit_classification(&after_classification) ||
       !after_model["rows"].is_array() || !after_rows.is_array(){return None;}
    if before_rows==&after_model["rows"] && before_classification==after_classification{
        return None;
    }
    let mut event=json!({
        "id":uuid::Uuid::new_v4().to_string(),
        "at":chrono::Utc::now().to_rfc3339(),
        "sourceRaw":raw,"initialAnalysis":original,
        "beforeRows":before_rows,"afterRows":after_rows,
        "context":{
            "schemaVersion":1,
            "beforeClassification":before_classification,
            "afterClassification":after_classification,
            "clientId":row.client_id,"clientSelection":row.client_selection,
            "orderType":row.order_type,
            "sourceInputMethod":row.source_input_method,
            "initialRecognition":original.get("recognitionContext"),
            "appVersionAtEdit":env!("CARGO_PKG_VERSION")
        }
    });
    if let Some(review)=before.get("addressReviewAction"){
        event["context"]["addressReviewAction"]=review.clone();
    }
    Some(event)
}

fn valid_audit_classification(value:&Value)->bool{
    value.is_object() && value["blocks"].is_array() &&
        value["assignments"].is_object() && value["assignmentOrder"].is_array()
}

fn ensure_folder_image_receipts(conn:&Connection)->Result<(),String>{
    conn.execute_batch("CREATE TABLE IF NOT EXISTS folder_image_receipts(
        image_key TEXT PRIMARY KEY,order_id TEXT NOT NULL,
        accepted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);")
        .map_err(|e|e.to_string())
}

/// One persistence boundary for derived quotes, used on both writes and restores.
/// A bad or obsolete quote never invalidates user-authored draft data.
fn cacheable_quotes(source: &WorkingSource, draft_bytes:usize) -> Vec<Option<Value>> {
    let mut remaining = DRAFT_EVIDENCE_LIMIT.saturating_sub(draft_bytes);
    source.drafts.iter().map(|draft| {
        let mut price = draft.pricing_preview.clone()?;
        // This live display card duplicates current sender/contact data.
        // Rebuild it via the native quote on the next visit instead.
        if let Some(lines) = price.get_mut("freightLines").and_then(Value::as_array_mut) {
            for fields in lines.iter_mut().filter_map(Value::as_object_mut) {
                fields.remove("senderPreview");
            }
        }
        validate_cached_quote(draft, &price).ok()?;
        remaining = remaining.checked_sub(price.to_string().len())?;
        Some(price)
    }).collect()
}

fn valid_method(method: &Value) -> bool {
    method.as_str().and_then(crate::gateway::rules::sales_channel_policy::fulfillment_label).is_some()
}

fn validate_cached_quote(draft: &WorkingReception, price: &Value) -> Result<(), String> {
    let keys=["sourceRaw","orderId","orderType","clientId","authorityRevision",
        "status","shippingFee","shippingVersion","vatAmount","vatCoverage",
        "subtotal","total","pendingRecipients","notified","paid","linePrices","freightLines","pricingBasis"];
    let map=price.as_object()
        .ok_or("Rust 가격 계산 결과는 JSON 객체여야 합니다.")?;
    if map.keys().any(|key|!keys.contains(&key.as_str())) ||
       price.get("sourceRaw").and_then(Value::as_str)!=Some(draft.raw.as_str()) ||
       price.get("orderId").and_then(Value::as_str)!=Some(draft.id.as_str()) ||
       price.get("orderType").and_then(Value::as_str)!=Some(draft.order_type.as_str()) ||
       price.get("clientId").and_then(Value::as_str)!=draft.client_id.as_deref() ||
       price.get("authorityRevision").and_then(Value::as_u64).is_none() ||
       price.get("linePrices").and_then(Value::as_array).is_none() {
        return Err("Rust 주문 가격 근거가 원문 또는 거래처와 일치하지 않습니다.".into());
    }
    if price.get("vatCoverage").is_some_and(|coverage|
        !coverage.is_null()&&!matches!(coverage.as_str(),Some("ALL"|"MIXED"|"NONE"))){
        return Err("부가세 표시값이 올바르지 않습니다.".into());
    }
    if let Some(basis)=price.get("pricingBasis").filter(|value|!value.is_null()){
        if !basis.is_object() ||
           !matches!(basis.get("schema").and_then(Value::as_u64),
               Some(1|2|crate::pricing_basis::SCHEMA_VERSION)) ||
           (matches!(basis.get("schema").and_then(Value::as_u64),
               Some(2|crate::pricing_basis::SCHEMA_VERSION)) &&
            !basis.pointer("/orderInputs/recipients")
                .is_some_and(Value::is_array)) {
            return Err("거래처, 상품, 운임 계산 기준 스냅샷이 올바르지 않습니다.".into());
        }
    }
    if let Some(pending)=price.get("pendingRecipients"){
        if !pending.is_array(){
            return Err("미확정 배송건 계산 결과는 배열이어야 합니다.".into());
        }
        for recipient in pending.as_array().into_iter().flatten(){
            if recipient.get("recipientId").and_then(Value::as_str).is_none() ||
               !recipient.get("product").is_some_and(Value::is_boolean) ||
               !recipient.get("freight").is_some_and(Value::is_boolean) ||
               !recipient.get("vat").is_some_and(Value::is_boolean) {
                return Err("미확정 배송건 계산 근거가 올바르지 않습니다.".into());
            }
        }
    }
    let vat_numbers=["supplyAmount","displayVatAmount","chargeAmount","vatAmount","transactionAmount","totalAmount","vatPreviewBase"];
    let vat_flags=["vatIncluded","lineVatConfigured","chargeSelected","vatPreviewInputIncluded"];
    let valid_vat_value=|key:&str,value:&Value|{
        value.is_null() || if vat_numbers.contains(&key){value.as_i64().is_some()}
        else if vat_flags.contains(&key){value.is_boolean()}
        else{value.as_u64().is_some_and(|v|v<=10_000)}
    };
    for line in price["linePrices"].as_array().into_iter().flatten() {
        let allowed=["recipientId","itemId","productId","variantId",
            "quantity","unitPrice","manualUnitPrice","amount"];
        let fields=line.as_object().ok_or("Rust 주문 품목 가격 결과 오류")?;
        if fields.iter().any(|(key,value)|{
            let key=key.as_str();
            !allowed.contains(&key)&&
                (!(vat_numbers.contains(&key)||vat_flags.contains(&key)||key=="vatPreviewRate")
                    ||!valid_vat_value(key,value))
        }) {
            return Err("Rust 계산 결과에 허용하지 않은 개인정보가 포함됐습니다.".into());
        }
    }
    if let Some(freight)=price.get("freightLines"){
        let rows=freight.as_array().ok_or("수취인별 운임 계산 형식 오류")?;
        for line in rows{
            let columns=line.as_object().ok_or("수취인 운임 행 오류")?;
            if columns.keys().any(|key|!matches!(key.as_str(),
                "recipientId"|"origin"|"appliedCharge"|"billableCharge"
                |"freightCode"|"source"|"billingReason"|"recipientCharge"
                |"fulfillmentMethod"|"fulfillmentMethods"|"quickDeliveryEditable")
                &&!(vat_numbers.contains(&key.as_str())||vat_flags.contains(&key.as_str())||key=="vatPreviewRate"))
                ||columns.iter().any(|(key,v)|(vat_numbers.contains(&key.as_str())||vat_flags.contains(&key.as_str())
                    ||key=="vatPreviewRate")&&!valid_vat_value(key,v))
                ||line.get("recipientCharge").is_some_and(|v|!v.is_null()&&v.as_u64().is_none()) {
                return Err("허용되지 않은 운임 계산 필드입니다.".into());
            }
            if line.get("fulfillmentMethod").is_some_and(|v|!valid_method(v)) ||
               line.get("fulfillmentMethods").is_some_and(|v|
                   v.as_array().is_none_or(|methods|!methods.iter().all(valid_method))) ||
               line.get("quickDeliveryEditable").is_some_and(|v|!v.is_boolean()) {
                return Err("운임의 상품 인계 방식이 올바르지 않습니다.".into());
            }
            if !line["origin"].as_str().is_some_and(|id|!id.trim().is_empty()){
                return Err("계산된 운임 발송지를 확인하세요.".into());
            }
        }
    }
    Ok(())
}

const DRAFT_EVIDENCE_LIMIT:usize=8 * 1024 * 1024;

fn validate_source(source: &WorkingSource) -> Result<usize, String> {
    if !matches!(source.order_type.as_str(), "AGENCY" | "DEALER" | "RETAIL") {
        return Err("접수 유형은 대리발송 또는 대리점 납품이어야 합니다.".into());
    }
    let mut ids = HashSet::new();
    if source.drafts.len() > 1000 {
        return Err("egui 미확정 접수는 최대 1,000건까지 보관할 수 있습니다.".into());
    }
    let mut bytes = 0usize;
    let mut analysis_bytes = 0usize;
    for draft in &source.drafts {
        if draft.id.trim().is_empty() || !ids.insert(draft.id.as_str()) {
            return Err("접수 ID가 비었거나 중복되었습니다.".into());
        }
        if !matches!(draft.order_type.as_str(), "AGENCY" | "DEALER" | "RETAIL") {
            return Err("저장할 접수 유형이 잘못되었습니다.".into());
        }
        if draft.folder_image_key.as_deref().is_some_and(|key|key.len()!=64||!key.bytes().all(|b|b.is_ascii_hexdigit())){
            return Err("발주 이미지 식별 정보가 올바르지 않습니다.".into());
        }
        // Imported legacy drafts have unknown provenance. Never silently
        // reinterpret their input as typed text or OCR.
        for method in [
            draft.source_input_method.as_deref(),
            draft.last_input_method.as_deref(),
        ].into_iter().flatten() {
            if !matches!(method, "TEXT_PASTE" | "OCR" | "DIRECT") {
                return Err("발주원문 접수 경로 정보가 잘못되었습니다.".into());
            }
        }
        if draft.last_input_method.is_some() && draft.source_input_method.is_none()
            && draft.raw.trim().is_empty() {
            return Err("빈 발주서에는 마지막 접수 경로를 기록할 수 없습니다.".into());
        }
        bytes = bytes.checked_add(draft.raw.len())
            .ok_or("접수 원문 총 크기가 너무 큽니다.")?;
        // A new/cleared selection must not masquerade as a confirmed customer.
        if draft.chat_handle.is_some() != draft.chat_title.is_some() ||
           draft.chat_handle.as_deref().is_some_and(|x| x.trim().is_empty()) ||
           draft.chat_title.as_deref().is_some_and(|x| x.trim().is_empty()) {
            return Err("대화창 연결 정보가 올바르지 않습니다.".into());
        }
        match (draft.client_id.as_deref(), draft.client_selection.as_deref()) {
            (None, None) => {}
            (Some(""), Some("AUTO"|"MANUAL")) if draft.order_type=="RETAIL" => {}
            (Some(id), Some(source)) if draft.order_type!="RETAIL" && !id.trim().is_empty() &&
                matches!(source, "AUTO" | "MANUAL") => {}
            _ => return Err("거래처 선택 상태가 올바르지 않습니다.".into()),
        }
        if draft.working_version == Some(0) ||
           (draft.working_synced && (draft.working_version.is_none() ||
               draft.client_id.is_none())) {
            return Err("운영 작업본 저장 상태가 올바르지 않습니다.".into());
        }
        if let Some(manual)=&draft.manual_model {
            let fields=["sourceRaw","orderType","clientId","model","assignmentOrder","mode"];
            let record=manual.as_object()
                .ok_or("수동 분류 작업본 형식이 잘못되었습니다.")?;
            if record.keys().any(|key|!fields.contains(&key.as_str())) ||
               manual.get("mode").is_some_and(|v|v.as_str()!=Some("DIRECT") || !draft.raw.is_empty()) ||
               manual.get("sourceRaw").and_then(Value::as_str)!=Some(draft.raw.as_str()) ||
               manual.get("orderType").and_then(Value::as_str)!=Some(draft.order_type.as_str()) ||
               manual.get("clientId").and_then(Value::as_str)!=draft.client_id.as_deref() ||
               !manual["model"]["rows"].is_array() ||
               !manual["model"]["blocks"].is_array() ||
               !manual["model"]["assignments"].is_object() ||
               !manual["assignmentOrder"].is_array() ||
               manual["model"]["rows"].as_array().is_some_and(|rows|rows.is_empty()||
                   rows.len()>100) {
                return Err("수동 분류 기록이 현재 발주서와 일치하지 않습니다.".into());
            }
            analysis_bytes=analysis_bytes.checked_add(manual.to_string().len())
                .ok_or("수동 분류 작업본 크기 초과")?;
        }
        for event in &draft.edit_history {
            if event["id"].as_str().is_none_or(|value|value.trim().is_empty()) ||
               event["at"].as_str().is_none_or(|value|value.trim().is_empty()) ||
               event["sourceRaw"].as_str().is_none_or(str::is_empty) ||
               !event["initialAnalysis"]["recipients"].is_array() ||
               !event["beforeRows"].is_array() ||
               !event["afterRows"].is_array() {
                return Err("수정 전후의 감사 스냅샷이 손상되었습니다.".into());
            }
            if let Some(context)=event.get("context").filter(|v|!v.is_null()){
                if !context.is_object() || context["schemaVersion"]!=1 ||
                    !valid_audit_classification(&context["beforeClassification"]) ||
                    !valid_audit_classification(&context["afterClassification"]) {
                    return Err("원문 배정 감사 이력의 형식이 잘못되었습니다.".into());
                }
            }
            analysis_bytes=analysis_bytes.checked_add(event.to_string().len())
                .ok_or("수정 이력의 크기를 확인할 수 없습니다.")?;
        }
        if let Some(view)=draft.analysis_view.as_ref(){
            if draft.analysis_raw.as_deref()!=Some(draft.raw.as_str()) ||
               draft.analysis_evidence.is_none() ||
               draft.client_match.is_none() ||
               !view.is_object() ||
               !view["reference"].is_array() ||
               !view["clientCandidates"].is_array() ||
               !view["directoryCount"].is_u64() {
                return Err("저장된 발주서 인식 화면의 기준이 맞지 않습니다.".into());
            }
            analysis_bytes=analysis_bytes.checked_add(view.to_string().len())
                .ok_or("접수 인식 화면 기록 크기 초과")?;
        }
        match (&draft.analysis_raw, &draft.analysis_evidence, &draft.client_match) {
            (None, None, None) => {}
            (Some(raw), Some(evidence), Some(match_result)) if raw == &draft.raw &&
                evidence.get("recipients").is_some_and(Value::is_array) &&
                evidence.get("candidates").is_some_and(Value::is_array) &&
                evidence.get("unassigned").is_some_and(Value::is_array) &&
                match_result.is_object() => {
                analysis_bytes = analysis_bytes.checked_add(evidence.to_string().len())
                    .and_then(|size| size.checked_add(match_result.to_string().len()))
                    .ok_or("접수 분석 근거 총 크기가 너무 큽니다.")?;
            }
            _ => return Err("현재 발주원문과 분석 근거가 일치하지 않습니다.".into()),
        }
    }
    if analysis_bytes > DRAFT_EVIDENCE_LIMIT {
        return Err("접수 분석 근거 전체는 최대 8MB까지 저장할 수 있습니다.".into());
    }
    if bytes > SOURCE_LIMIT_BYTES {
        return Err("egui 접수 원문 전체는 최대 2MB까지 저장할 수 있습니다.".into());
    }
    match &source.active_id {
        Some(active_id) => {
            let active = source.drafts.iter().find(|row| &row.id == active_id)
                .ok_or("활성 접수 ID를 찾지 못했습니다.")?;
            if active.raw != source.raw || active.order_type != source.order_type {
                return Err("활성 접수와 저장할 원문이 일치하지 않습니다.".into());
            }
        }
        None if source.drafts.is_empty() && source.raw.is_empty() => {}
        None => return Err("활성 접수 ID가 없습니다.".into()),
    }
    Ok(analysis_bytes)
}

#[cfg(test)]
mod autosave_reopen_tests{
    use super::*;
    use crate::{gateway::{BandoGateway,ReadOperation},source_autosave::{SaveStatus,SourceAutosave,SourceTextEdit}};

    struct TestDirectory(PathBuf);
    impl Drop for TestDirectory{
        fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}
    }
    struct IsolatedStore(PreviewStore);
    impl BandoGateway for IsolatedStore{
        fn load_catalog(&self)->Result<Value,String>{Err("unused".into())}
        fn load_working_source(&self)->Result<WorkingSource,String>{self.0.load_source()}
        fn save_working_source(&self,source:&WorkingSource)->Result<u64,String>{self.0.save_source(source)}
        fn execute(&self,_:ReadOperation,_:Value)->Result<Value,String>{Err("unused".into())}
    }

    #[test]
    fn autosave_reopens_two_independent_draft_edits_from_a_real_sqlite_file(){
        let path=TestDirectory(std::env::temp_dir().join(format!("bando-autosave-{}",uuid::Uuid::new_v4())));
        let store=PreviewStore::initialize_at(path.0.clone()).unwrap();
        let mut source=store.load_source().unwrap();
        let draft=|id:&str,raw:&str|WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:None,analysis_evidence:None,analysis_view:None,client_match:None,
            chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:None,sales_channel_id:None,pricing_preview:None,working_version:None,
            working_synced:false,manual_model:None,edit_history:vec![],folder_image_key:None,
        };
        source.drafts=vec![draft("a","A 1개"),draft("b","B 1개")];
        source.active_id=Some("a".into());
        source.order_type="AGENCY".into();
        source.raw="A 1개".into();
        source.revision=store.save_source(&source).unwrap();
        let worker=SourceAutosave::new(std::sync::Arc::new(IsolatedStore(store)),
            source.clone(),eframe::egui::Context::default());
        source.active_id=Some("b".into());
        source.raw="B 1개".into();
        worker.queue_with_feedback(source,vec![]).unwrap();
        for (id,raw) in [("a","A 2개"),("b","B 3개")]{
            worker.queue_source_edit(SourceTextEdit{
                order_id:id.into(),raw:raw.into(),order_type:"AGENCY".into(),
                source_input_method:Some("DIRECT".into()),last_input_method:Some("DIRECT".into()),
            }).unwrap();
        }
        assert!(worker.flush());
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(5);
        loop{
            match worker.try_status(){
                Some(SaveStatus::FlushFinished(result))=>{result.unwrap();break;},
                Some(SaveStatus::Failed(error))=>panic!("isolated save failed: {error}"),
                _=>{}
            }
            assert!(std::time::Instant::now()<deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(worker);
        let reopened=PreviewStore::initialize_at(path.0.clone()).unwrap().load_source().unwrap();
        assert_eq!(reopened.active_id.as_deref(),Some("b"));
        assert_eq!(reopened.raw,"B 3개");
        assert_eq!(reopened.drafts[0].raw,"A 2개");
        assert_eq!(reopened.drafts[1].raw,"B 3개");
    }
}

#[cfg(test)]
mod ocr_layout_tests {
    use super::*;

    #[test]
    fn narrow_table_wraps_are_recoverable_without_changing_content(){
        // Synthetic layout, not a customer document or real phone number.
        let raw="김\n수\n현\n010-1234-\n5678\n서울특별시 강남구 테\n헤란로 3\n뮤직\n트레이 회색\n1개\n메모\n문 앞에";
        let fixed="김수현\n010-1234-5678\n서울특별시 강남구 테헤란로 3\n뮤직트레이 회색 1개\n메모 문 앞에";
        let trace=layout_correction_trace(raw,fixed);
        assert_eq!(trace["contentAligned"],true);
        assert_eq!(trace["schema"],"ocr-layout-boundaries-v1");
        let changes=trace["boundaryChanges"].as_array().expect("changes");
        assert!(changes.iter().any(|x|
            x["wasLineBreak"]==true && x["after"]==""));
        assert!(changes.iter().any(|x|
            x["wasLineBreak"]==true && x["after"]==" "));
        assert!(changes.len()>=6);
    }

    #[test]
    fn character_recognition_errors_are_not_guessed_as_layout_only(){
        let trace=layout_correction_trace(
            "서울특별시 테\n헤란로 3","서울특별시 테헤란로 8"
        );
        assert_eq!(trace["contentAligned"],false);
        assert_eq!(trace["boundaryChanges"],json!([]));
    }
}

#[cfg(test)]
mod reception_edit_audit_tests {
    use super::*;

    #[test]
    fn correction_query_pages_and_filters_without_inventing_legacy_context(){
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE reception_edit_audit(
            id TEXT PRIMARY KEY,order_id TEXT,source_raw TEXT,initial_analysis_json TEXT,
            before_rows_json TEXT,after_rows_json TEXT,recorded_at TEXT,context_json TEXT);
            INSERT INTO reception_edit_audit VALUES
            ('a','o1','709','{\"recipients\":[]}','[]','[]','2026-11-01',NULL),
            ('b','o2','709','{\"recipients\":[]}','[]','[]','2026-11-01','{\"clientId\":\"c1\"}'),
            ('c','o3','270','{\"recipients\":[]}','[]','[]','2026-11-02','{\"clientId\":\"c2\"}');").unwrap();
        let first=query_reception_audit_page(&conn,&json!({"limit":1})).unwrap();
        assert_eq!(first["events"][0]["id"],"a");
        assert!(first["events"][0]["context"].is_null());
        let second=query_reception_audit_page(&conn,&json!({"limit":1,"cursor":first["nextCursor"]})).unwrap();
        assert_eq!(second["events"][0]["id"],"b");
        let client=query_reception_audit_page(&conn,&json!({"clientId":"c1"})).unwrap();
        assert_eq!(client["events"].as_array().unwrap().len(),1);
        assert_eq!(client["events"][0]["id"],"b");
        let last=query_reception_audit_page(&conn,&json!({"since":"2026-11-02","orderId":"o3"})).unwrap();
        assert_eq!(last["events"][0]["id"],"c");
        assert!(last["nextCursor"].is_null());
    }

    #[test]
    fn binding_only_correction_is_captured_without_counting_a_noop(){
        let rows=json!([{"id":"r1","name":"가상","items":[]}]);
        let blocks=json!([{"id":"0:2","text":"가상","field":"address"}]);
        let before=json!({"model":{"rows":rows,"blocks":blocks,"assignments":{}},
            "assignmentOrder":[]});
        let mut after=before["model"].clone();
        after["assignments"]["0:2"]=json!({"recipientId":"r1","field":"name","value":"가상"});
        let row=WorkingReception{
            id:"synthetic-order".into(),raw:"가상".into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some("가상".into()),
            analysis_evidence:Some(json!({"recipients":rows,"candidates":[],"unassigned":[],
                "recognitionContext":{"catalogRevision":42,"clientId":"c1"}})),
            analysis_view:None,client_match:Some(json!({})),
            chat_handle:None,chat_title:None,client_id:Some("c1".into()),
            client_selection:Some("MANUAL".into()), business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![]
        };
        assert!(reception_edit_event(&row,"가상",&before,&before["model"],&[],&rows).is_none());
        let event=reception_edit_event(&row,"가상",&before,&after,&["0:2".into()],&rows).unwrap();
        assert_eq!(event["beforeRows"],event["afterRows"]);
        assert_eq!(event["context"]["beforeClassification"]["blocks"][0]["field"],"address");
        assert_eq!(event["context"]["afterClassification"]["assignments"]["0:2"]["field"],"name");
        assert_eq!(event["context"]["initialRecognition"]["catalogRevision"],42);
        assert_eq!(event["context"]["clientSelection"],"MANUAL");
        assert!(reception_edit_event(&row,"다른 원문",&before,&after,&["0:2".into()],&rows).is_none());
    }

    #[test]
    fn initial_and_revised_snapshots_are_cas_committed_and_survive_draft_removal() {
        let path=std::env::temp_dir().join(format!(
            "bando-egui-edit-audit-{}.sqlite",uuid::Uuid::new_v4()
        ));
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE working_source(
                id INTEGER PRIMARY KEY,raw TEXT NOT NULL,order_type TEXT NOT NULL,
                revision INTEGER NOT NULL,active_id TEXT NOT NULL,
                drafts_json TEXT NOT NULL,updated_at TEXT
             );
             INSERT INTO working_source
                (id,raw,order_type,revision,active_id,drafts_json)
             VALUES(1,'','AGENCY',0,'','[]');
             CREATE TABLE reception_edit_audit(
                id TEXT PRIMARY KEY,order_id TEXT NOT NULL,source_raw TEXT NOT NULL,
                initial_analysis_json TEXT NOT NULL,
                before_rows_json TEXT NOT NULL,after_rows_json TEXT NOT NULL,
                recorded_at TEXT NOT NULL
             );"
        ).unwrap();
        conn.execute("INSERT INTO reception_edit_audit VALUES
            ('legacy','legacy-order','원문','{}','[]','[]','2026-11-21')",[]).unwrap();
        ensure_reception_audit_context(&conn).unwrap();
        ensure_reception_audit_context(&conn).unwrap();
        let legacy:Option<String>=conn.query_row(
            "SELECT context_json FROM reception_edit_audit WHERE id='legacy'",[],
            |row|row.get(0)).unwrap();
        assert!(legacy.is_none());
        drop(conn);
        let store=PreviewStore{path:path.clone()};
        let initial=json!({
            "recipients":[{"id":"r1","name":"초기 수취인"}],
            "candidates":[],"unassigned":[]
        });
        let updated=json!([{"id":"r1","name":"수정 수취인"}]);
        let draft=WorkingReception{
            id:"order-1".into(),raw:"원문".into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some("원문".into()),
            analysis_evidence:Some(initial.clone()),analysis_view:None,
            client_match:Some(json!({})),
            chat_handle:None,chat_title:None,client_id:None,
            client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,
            folder_image_key:Some("a".repeat(64)),edit_history:vec![json!({
                "id":"change-1","at":"2026-11-22T00:00:00Z","sourceRaw":"원문",
                "initialAnalysis":initial,"beforeRows":[{"id":"r1","name":"초기 수취인"}],
                "afterRows":updated,
                "context":{"schemaVersion":1,"clientId":"c1",
                    "beforeClassification":{"blocks":[{"id":"0:3","field":"quantity","text":"709"}],
                        "assignments":{},"assignmentOrder":[]},
                    "afterClassification":{"blocks":[{"id":"0:3","field":"quantity","text":"709"}],
                        "assignments":{"0:3":{"field":"product","recipientId":"r1","itemId":"i1"}},
                        "assignmentOrder":["0:3"]}}
            })]
        };
        let source=WorkingSource{
            raw:"원문".into(),order_type:"AGENCY".into(),revision:0,
            active_id:Some("order-1".into()),drafts:vec![draft]
        };
        assert_eq!(store.save_source(&source).unwrap(),1);
        assert!(store.folder_image_accepted(&"a".repeat(64)).unwrap());
        let mut duplicate=source.clone();
        duplicate.revision=1;
        duplicate.active_id=Some("another-order".into());
        duplicate.drafts[0].id="another-order".into();
        assert!(store.save_source(&duplicate).is_err());
        assert_eq!(store.load_source().unwrap().revision,1);
        let conn=store.open_connection().unwrap();
        let (before,after):(String,String)=conn.query_row(
            "SELECT before_rows_json,after_rows_json FROM reception_edit_audit
             WHERE id='change-1'",[],|row|Ok((row.get(0)?,row.get(1)?))
        ).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&before).unwrap()[0]["name"],
            "초기 수취인");
        assert_eq!(serde_json::from_str::<Value>(&after).unwrap()[0]["name"],
            "수정 수취인");
        drop(conn);
        assert_eq!(store.save_source(&WorkingSource{
            raw:"".into(),order_type:"AGENCY".into(),revision:1,
            active_id:None,drafts:vec![]
        }).unwrap(),2);
        let conn=store.open_connection().unwrap();
        assert!(store.folder_image_accepted(&"a".repeat(64)).unwrap());
        let preserved:i64=conn.query_row(
            "SELECT count(*) FROM reception_edit_audit WHERE order_id='order-1'",
            [],|row|row.get(0)
        ).unwrap();
        assert_eq!(preserved,1);
        let context:String=conn.query_row(
            "SELECT context_json FROM reception_edit_audit WHERE id='change-1'",[],
            |row|row.get(0)).unwrap();
        let context:Value=serde_json::from_str(&context).unwrap();
        assert_eq!(context["beforeClassification"]["blocks"][0]["field"],"quantity");
        assert_eq!(context["afterClassification"]["assignments"]["0:3"]["field"],"product");
        assert_eq!(context["clientId"],"c1");
        drop(conn);
        let _=std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod cached_reception_roundtrip_tests {
    use super::*;

    #[test]
    fn completed_pricing_and_recognition_survive_sqlite_save_reopen(){
        let path=std::env::temp_dir().join(format!(
            "bando-egui-cached-quote-{}.sqlite",uuid::Uuid::new_v4()
        ));
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE working_source(
                id INTEGER PRIMARY KEY,raw TEXT NOT NULL,order_type TEXT NOT NULL,
                revision INTEGER NOT NULL,active_id TEXT NOT NULL,
                drafts_json TEXT NOT NULL,updated_at TEXT
             );
             INSERT INTO working_source
                (id,raw,order_type,revision,active_id,drafts_json)
             VALUES(1,'','AGENCY',0,'','[]');"
        ).unwrap();
        drop(conn);
        let store=PreviewStore{path:path.clone()};
        let mut quote=json!({
            "sourceRaw":"원문","orderId":"order-1","orderType":"AGENCY",
            "clientId":"c1","authorityRevision":44,"status":"REVIEW",
            "shippingFee":3000,"shippingVersion":1,
            "vatAmount":0,"subtotal":12000,"total":15000,
            "pendingRecipients":[],"notified":false,"paid":false,
            "linePrices":[{"recipientId":"r1","itemId":"i1",
                "productId":"p","variantId":"v","quantity":2,
                "unitPrice":6000,"manualUnitPrice":null,"amount":12000}],
            "freightLines":[{"recipientId":"r1","origin":"FACTORY",
                "appliedCharge":3000,"billableCharge":3000,
                "freightCode":"010","source":"RULE"}]
        });
        let recognized=json!({
            "recipients":[{
                "id":"r1","name":"수취인","address":"서울",
                "items":[{"id":"i1","productId":"p","variantId":"v",
                    "quantity":2,"unitPrice":6000}]
            }],"candidates":[],"unassigned":[]
        });
        // Exercise the actual current producer, not a hand-written legacy basis.
        quote["pricingBasis"]=crate::pricing_basis::snapshot(
            &json!({}),&json!({"id":"c1","tier":"wholesale"}),&recognized
        );
        assert_eq!(quote["pricingBasis"]["schema"],crate::pricing_basis::SCHEMA_VERSION);
        let cache=json!({
            "reference":[{"remote":null,"remoteError":null,
                "itemPrices":[{"retail":6000,"error":null}]}],
            "clientCandidates":[{"clientId":"c1"}],
            "matchedClientName":"테스트 거래처",
            "chosenClientName":"테스트 거래처","directoryCount":1
        });
        let draft=WorkingReception{
            id:"order-1".into(),raw:"원문".into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some("원문".into()),
            analysis_evidence:Some(recognized.clone()),
            analysis_view:Some(cache.clone()),
            client_match:Some(json!({"clientId":"c1"})),
            chat_handle:None,chat_title:None,client_id:Some("c1".into()),
            client_selection:Some("MANUAL".into()), business_id:None,sales_channel_id:None,
            pricing_preview:Some(quote.clone()),working_version:None,
            working_synced:false,manual_model:None,folder_image_key:None,edit_history:Vec::new(),
        };
        let source=WorkingSource{
            raw:"원문".into(),order_type:"AGENCY".into(),revision:0,
            active_id:Some("order-1".into()),drafts:vec![draft]
        };
        let mut source=source;
        let freight=&mut quote["freightLines"][0];
        freight["origin"]=json!("registered-location-3");
        freight["fulfillmentMethod"]=json!("PARCEL");
        freight["fulfillmentMethods"]=json!(["PARCEL","QUICK"]);
        freight["quickDeliveryEditable"]=json!(true);
        let mut live=quote.clone();
        live["freightLines"][0]["senderPreview"]=json!({"name":"Synthetic sender","phone":"00-000-0000"});
        source.drafts[0].pricing_preview=Some(live);
        assert_eq!(store.save_source(&source).unwrap(),1);
        let loaded=store.load_source().unwrap();
        assert_eq!(loaded.revision,1);
        assert_eq!(loaded.active_id.as_deref(),Some("order-1"));
        assert_eq!(loaded.drafts[0].pricing_preview.as_ref(),Some(&quote));
        assert_eq!(loaded.drafts[0].analysis_evidence.as_ref(),Some(&recognized));
        assert_eq!(loaded.drafts[0].analysis_view.as_ref(),Some(&cache));
        assert_eq!(loaded.drafts[0].client_id.as_deref(),Some("c1"));

        let mut changed=loaded;
        let draft=&mut changed.drafts[0];
        draft.client_id=Some("c2".into());
        let quote=draft.pricing_preview.as_mut().unwrap();
        quote["clientId"]=json!("c2");
        quote["pricingBasis"]=crate::pricing_basis::snapshot(
            &json!({}),&json!({"id":"c2","tier":"retail"}),&recognized
        );
        for (coverage, expected_revision) in [
            (json!("MIXED"),2),(json!("ALL"),3),(json!("NONE"),4),(Value::Null,5)
        ]{
            changed.drafts[0].pricing_preview.as_mut().unwrap()["vatCoverage"]=coverage.clone();
            assert_eq!(store.save_source(&changed).unwrap(),expected_revision);
            changed=store.load_source().unwrap();
            assert_eq!(changed.revision,expected_revision);
            assert_eq!(changed.drafts[0].client_id.as_deref(),Some("c2"));
            let quote=changed.drafts[0].pricing_preview.as_ref().unwrap();
            assert_eq!(quote.get("vatCoverage"),Some(&coverage));
            assert_eq!(quote["clientId"],"c2");
            assert_eq!(changed.drafts[0].analysis_evidence.as_ref(),Some(&recognized));
            assert_eq!(changed.drafts[0].analysis_view.as_ref(),Some(&cache));
        }

        // Malformed/obsolete derived quotes are rejected as quotes, not as drafts.
        let good=changed.clone();
        for mut invalid in [
            json!({"pricingBasis":{"schema":5}}),
            json!({"pricingBasis":{"schema":u64::MAX}}),
            json!({"pricingBasis":{"schema":crate::pricing_basis::SCHEMA_VERSION}}),
            json!({"vatCoverage":"UNKNOWN"}),
            json!({"vatCoverage":true}),
            json!({"freightLines":[{"origin":"STORE","fulfillmentMethod":true}]}),
            json!({"freightLines":[{"origin":"STORE","customer":{"name":"not stored"}}]}),
        ] {
            let mut broken=good.drafts[0].clone();
            broken.id="broken".into();
            let mut broken_quote=broken.pricing_preview.take().unwrap();
            broken_quote["orderId"]=json!("broken");
            broken_quote.as_object_mut().unwrap().append(invalid.as_object_mut().unwrap());
            assert!(validate_cached_quote(&broken,&broken_quote).is_err());
            broken.pricing_preview=Some(broken_quote);
            broken.working_version=Some(2);
            broken.working_synced=true;
            changed.drafts.push(broken);
            changed.revision=store.save_source(&changed).unwrap();
            let reopened=store.load_source().unwrap();
            assert_eq!(reopened.drafts[0].pricing_preview,good.drafts[0].pricing_preview);
            assert_eq!(reopened.drafts[1].raw,good.raw);
            assert_eq!(reopened.drafts[1].working_version,Some(2));
            assert!(reopened.drafts[1].pricing_preview.is_none()&&!reopened.drafts[1].working_synced);
            changed=reopened;
            changed.drafts.pop();
        }

        // Reproduce a workspace already stored by a previous app, without
        // going through the new writer. Reading it must not rewrite SQLite.
        let conn=Connection::open(&path).unwrap();
        conn.execute("UPDATE working_source SET drafts_json=json_set(
            drafts_json, '$[0].pricingPreview.pricingBasis.schema', 5)",[]).unwrap();
        let restored=store.load_source().unwrap();
        assert_eq!(restored.drafts[0].raw, good.raw);
        assert_eq!(restored.drafts[0].analysis_evidence,good.drafts[0].analysis_evidence);
        assert!(restored.drafts[0].pricing_preview.is_none());
        let disk_version:i64=conn.query_row("SELECT json_extract(drafts_json,
            '$[0].pricingPreview.pricingBasis.schema') FROM working_source",[],|r|r.get(0)).unwrap();
        assert_eq!(disk_version,5);
        drop(conn);

        // Input-only entry has no source text or OCR cache; the manual
        // model and its staff edits are the primary data to preserve.
        let mut direct=restored;
        direct.raw.clear();
        let row=&mut direct.drafts[0];
        row.raw.clear();
        row.analysis_raw=None;
        row.analysis_evidence=None;
        row.analysis_view=None;
        row.client_match=None;
        row.manual_model=Some(json!({
            "mode":"DIRECT","sourceRaw":"","orderType":"AGENCY","clientId":"c2",
            "model":{"rows":[{"name":"Synthetic recipient","items":[{"quantity":2}]}],
                "blocks":[],"assignments":{}},
            "assignmentOrder":[]
        }));
        let expected_direct=row.manual_model.clone();
        store.save_source(&direct).unwrap();
        let reopened=store.load_source().unwrap();
        assert_eq!(reopened.drafts[0].manual_model,expected_direct);
        assert!(reopened.drafts[0].pricing_preview.is_none());
        drop(store);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn pending_recipient_details_must_keep_native_field_types(){
        let mut source=WorkingSource{
            raw:"원문".into(),order_type:"AGENCY".into(),revision:0,
            active_id:Some("order-1".into()),drafts:vec![WorkingReception{
                id:"order-1".into(),raw:"원문".into(),
                order_type:"AGENCY".into(),
                source_input_method:None,last_input_method:None,
                analysis_raw:None,analysis_evidence:None,analysis_view:None,
                client_match:None,chat_handle:None,chat_title:None,
                client_id:Some("c1".into()),
                client_selection:Some("MANUAL".into()), business_id:None,sales_channel_id:None,
                pricing_preview:Some(json!({
                    "sourceRaw":"원문","orderId":"order-1",
                    "orderType":"AGENCY","clientId":"c1",
                    "authorityRevision":4,"linePrices":[],
                    "freightLines":[],"pendingRecipients":[]
                })),
                working_version:None,working_synced:false,manual_model:None,
                folder_image_key:None,edit_history:Vec::new(),
            }]
        };
        assert!(validate_source(&source).is_ok());
        source.drafts[0].pricing_preview.as_mut().unwrap()["pendingRecipients"]=
            json!([{"recipientId":"r1","product":"yes",
                "freight":true,"vat":false}]);
        assert!(validate_source(&source).is_ok());
        assert!(cacheable_quotes(&source,0)[0].is_none());
    }
}

#[cfg(test)]
mod preview_data_root_tests{
    use super::preview_data_root;
    use std::{ffi::OsString,path::PathBuf};
    #[test]
    fn invalid_root_cannot_redirect_existing_reception_data_to_current_directory(){
        let absolute=std::env::temp_dir();
        assert!(absolute.is_absolute());
        for invalid in ["","relative-data","."]{
            assert!(preview_data_root(Some(OsString::from(invalid)),Some(absolute.clone().into_os_string())).is_err());
            assert!(preview_data_root(None,Some(OsString::from(invalid))).is_err());
        }
        assert!(preview_data_root(None,None).is_err());
        assert_eq!(preview_data_root(Some(absolute.clone().into_os_string()),None).unwrap(),absolute);
        assert_eq!(preview_data_root(None,Some(absolute.clone().into_os_string())).unwrap(),absolute.join(".config"));
        assert!(preview_data_root(Some(PathBuf::from("relative").into_os_string()),None).is_err());
    }
}

#[cfg(test)]
mod preview_security_tests{
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture{
        fn new()->Self{
            let root=std::env::temp_dir().join(format!("bando-preview-security-{}",uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();Self(root)
        }
    }
    impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    #[test]
    fn missing_primary_with_sidecar_is_not_recreated(){
        let f=Fixture::new();
        let path=f.0.join("egui-preview.sqlite3");
        let side=f.0.join("egui-preview.sqlite3-wal");
        fs::write(&side,b"synthetic recovery bytes").unwrap();
        assert!(prepare_preview_primary(&path).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&side).unwrap(),b"synthetic recovery bytes");
        assert!(PreviewStore{path}.open_connection().is_err());
    }
    #[test]
    fn image_intent_and_receipt_follow_source_cas_and_explicit_deletion(){
        let f=Fixture::new();
        let store=PreviewStore::initialize_at(f.0.join("preview")).unwrap();
        let key="a".repeat(64);
        let image=crate::folder_image_inbox::Candidate::synthetic(f.0.clone(),key.clone());
        let mut source=store.load_source().unwrap();
        source.raw="synthetic".into();source.active_id=Some("order".into());
        source.drafts.push(WorkingReception{
            id:"order".into(),raw:"synthetic".into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,analysis_raw:None,analysis_evidence:None,
            analysis_view:None,client_match:None,chat_handle:None,chat_title:None,client_id:None,
            client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,working_version:None,working_synced:false,
            manual_model:None,folder_image_key:Some(key.clone()),edit_history:vec![]
        });
        let images=vec![("order".into(),image)];
        assert_eq!(store.save_source_with_images(&source,None,&images).unwrap(),1);
        assert!(store.save_source_with_images(&source,None,&images).is_err());
        source.revision=1;
        let wrong=crate::folder_image_inbox::Candidate::synthetic(f.0.clone(),"b".repeat(64));
        assert!(store.save_source_with_images(&source,None,&[("order".into(),wrong)]).is_err());
        assert_eq!(store.load_source().unwrap().revision,1);
        let conn=store.open_connection().unwrap();
        let raw:String=conn.query_row("SELECT value FROM preview_meta WHERE key='image-stage:order'",[],|r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["imageKey"],key);
        assert_eq!(conn.query_row("SELECT count(*) FROM folder_image_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        drop(conn);
        source.drafts.clear();source.active_id=None;source.raw.clear();
        assert_eq!(store.save_source_with_images(&source,Some("order"),&[]).unwrap(),2);
        let conn=store.open_connection().unwrap();
        assert_eq!(conn.query_row("SELECT value FROM preview_meta WHERE key='image-return:order'",[],|r|r.get::<_,String>(0)).unwrap(),key);
        assert_eq!(PreviewStore::pending_image_returns(&conn).unwrap(),vec![("order".to_owned(),key.clone())]);
        assert_eq!(PreviewStore::pending_image_stages(&conn).unwrap().len(),1);
        assert_eq!(conn.query_row("SELECT count(*) FROM folder_image_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        drop(conn);
        let mut conn=store.open_connection().unwrap();
        assert!(PreviewStore::release_returned_image(&mut conn,&key,"other").is_err());
        PreviewStore::release_returned_image(&mut conn,&key,"order").unwrap();
        assert!(PreviewStore::folder_image_returned(&conn,&key,"order").unwrap());
        assert!(!PreviewStore::pending_image_return(&conn,&key,"order").unwrap());
        assert!(!PreviewStore::owns_folder_image(&conn,&key,"order").unwrap());
        conn.execute("INSERT INTO folder_image_receipts(image_key,order_id) VALUES(?1,'later')",[&key]).unwrap();
        PreviewStore::release_returned_image(&mut conn,&key,"order").unwrap();
        assert!(PreviewStore::owns_folder_image(&conn,&key,"later").unwrap());
    }
    #[test]
    fn learning_recovery_is_atomic_idempotent_and_preserves_current_source(){
        let f=Fixture::new();
        let live=PreviewStore::initialize_at(f.0.join("current")).unwrap();
        let saved=PreviewStore::initialize_at(f.0.join("saved")).unwrap();
        let mut current=live.open_connection().unwrap();
        let backup=saved.open_connection().unwrap();
        current.execute_batch("UPDATE working_source SET raw='current',revision=41;
            INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json,recorded_at,client_id)
            VALUES('shared','o','raw','corrected','[]','date','current-client');
            INSERT INTO reception_edit_audit(id,order_id,source_raw,initial_analysis_json,before_rows_json,after_rows_json,recorded_at)
            VALUES('shared-audit','o','current','{}','[]','[]','date');").unwrap();
        backup.execute_batch("UPDATE working_source SET raw='old',revision=2;
            INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json,recorded_at,client_id)
            VALUES('shared','o','raw','corrected','[]','date','old-client'),('missing','o','raw','corrected','[]','date','old-client');
            INSERT INTO reception_edit_audit(id,order_id,source_raw,initial_analysis_json,before_rows_json,after_rows_json,recorded_at)
            VALUES('shared-audit','o','conflict','{}','[]','[]','date'),('missing-audit','o','raw','{}','[]','[]','date');
            INSERT INTO folder_image_receipts(image_key,order_id) VALUES('returned-image','o');").unwrap();
        let business=Connection::open_in_memory().unwrap();
        let returned=json!({"id":"image-return:o","at":"date","source":"발주 이미지","phase":"return",
            "orderId":"o","imageKey":"returned-image","archivePending":false,"dismissed":true});
        bando_data_access::notification_store::begin_image_archive(&business,&returned).unwrap();
        assert!(recover_learning_records(&mut current,&backup,&business).is_err());
        assert_eq!(current.query_row("SELECT count(*) FROM ocr_feedback",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        backup.execute("UPDATE reception_edit_audit SET source_raw='current' WHERE id='shared-audit'",[]).unwrap();
        assert_eq!(recover_learning_records(&mut current,&backup,&business).unwrap(),json!({"ocr":1,"audit":1,"receipts":0}));
        assert_eq!(recover_learning_records(&mut current,&backup,&business).unwrap(),json!({"ocr":0,"audit":0,"receipts":0}));
        let source=PreviewStore::read_source(&current).unwrap();
        assert_eq!((source.raw.as_str(),source.revision),("current",41));
        assert_eq!(current.query_row("SELECT client_id FROM ocr_feedback WHERE id='shared'",[],|r|r.get::<_,String>(0)).unwrap(),"current-client");
        assert_eq!(current.query_row("SELECT count(*) FROM folder_image_receipts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    #[test]
    fn receipt_recovery_preserves_new_ownership_and_skips_exact_completed_returns(){
        let f=Fixture::new();
        let live=PreviewStore::initialize_at(f.0.join("current")).unwrap();
        let saved=PreviewStore::initialize_at(f.0.join("saved")).unwrap();
        let mut current=live.open_connection().unwrap();
        let backup=saved.open_connection().unwrap();
        let business=Connection::open_in_memory().unwrap();
        current.execute_batch("INSERT INTO preview_meta VALUES('image-returned:local','local-key');
            INSERT INTO folder_image_receipts(image_key,order_id) VALUES('local-key','later'),('business-key','later');").unwrap();
        backup.execute_batch("INSERT INTO folder_image_receipts(image_key,order_id) VALUES
            ('local-key','local'),('business-key','old'),('safe-key','safe'),('pending-key','pending');
            INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json) VALUES('new','safe','raw','corrected','[]');").unwrap();
        for (id,key,pending) in [("old","business-key",false),("pending","pending-key",true)]{
            let job=json!({"id":format!("image-return:{id}"),"at":"date","source":"발주 이미지","phase":"return",
                "orderId":id,"imageKey":key,"archivePending":pending});
            bando_data_access::notification_store::begin_image_archive(&business,&job).unwrap();
        }
        assert_eq!(recover_learning_records(&mut current,&backup,&business).unwrap(),json!({"ocr":1,"audit":0,"receipts":2}));
        assert!(PreviewStore::owns_folder_image(&current,"local-key","later").unwrap());
        assert!(PreviewStore::owns_folder_image(&current,"business-key","later").unwrap());
        assert!(PreviewStore::owns_folder_image(&current,"safe-key","safe").unwrap());
        assert!(PreviewStore::owns_folder_image(&current,"pending-key","pending").unwrap());
        assert_eq!(recover_learning_records(&mut current,&backup,&business).unwrap(),json!({"ocr":0,"audit":0,"receipts":0}));
        backup.execute_batch("INSERT INTO folder_image_receipts(image_key,order_id) VALUES('conflict','old');
            INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json) VALUES('rollback','old','raw','corrected','[]');").unwrap();
        current.execute("INSERT INTO folder_image_receipts(image_key,order_id) VALUES('conflict','new')",[]).unwrap();
        assert!(recover_learning_records(&mut current,&backup,&business).is_err());
        assert_eq!(current.query_row("SELECT count(*) FROM ocr_feedback WHERE id='rollback'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert!(PreviewStore::owns_folder_image(&current,"conflict","new").unwrap());
    }
    #[cfg(all(windows,debug_assertions))]
    #[test]
    fn developer_test_preview_admission_precedes_fresh_and_existing_db_binding(){
        // Exercise the actual startup functions with the DEV CMD environment
        // in a separate process, never modifying the test runner's environment.
        const CHILD:&str="BANDO_PREVIEW_ADMISSION_REGRESSION_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let f=Fixture::new();
            let status=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","preview_store::preview_security_tests::developer_test_preview_admission_precedes_fresh_and_existing_db_binding","--nocapture"])
                .env(CHILD,"1")
                .env("APPDATA",f.0.join("Roaming"))
                .env("LOCALAPPDATA",f.0.join("Local"))
                .env("BANDO_EGUI_DEVELOPER_TEST","1")
                .env("BANDO_HUB_GATEWAY","local")
                .env("BANDO_EGUI_UI_SAMPLE_DATA","0")
                .env_remove("BANDO_EGUI_BUSINESS_DB")
                .env_remove("BANDO_EGUI_CLIENT_INDEX")
                .status().unwrap();
            assert!(status.success(),"isolated DEV startup regression failed");
            return;
        }
        let roaming=PathBuf::from(std::env::var_os("APPDATA").unwrap());
        assert!(!roaming.exists());
        assert!(std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_none());
        let guard=PreviewStore::process_access().expect("fresh TEST preview admission before DB binding");
        let directory=crate::business_state::test_preview_admission_directory().unwrap();
        let root=directory.parent().unwrap();
        let db=root.join("bando-hub-test.sqlite");
        let operating=root.parent().unwrap().join("bando-hub-v001.sqlite");
        assert!(directory.join("preview-access.lock").is_file());
        assert!(!db.exists(),"admission must not create the business DB");
        assert!(!operating.exists(),"admission must not create operating DB");
        assert!(preview_process_access(&directory,true).is_err());
        assert_eq!(crate::business_state::bind_existing_tauri_database().unwrap(),Some(db.clone()));
        assert_eq!(PreviewStore::directory().unwrap(),directory);
        let (_,conn)=PreviewStore::initialize_open(directory.clone()).unwrap();
        drop(conn);
        drop(guard);
        // Reproduce DEV CMD on the next launch, with an existing DB and
        // a cleared binding. An exclusive recovery lock still blocks admission.
        std::env::remove_var("BANDO_EGUI_BUSINESS_DB");
        let exclusive=preview_process_access(&directory,true).unwrap();
        assert!(PreviewStore::process_access().is_err());
        drop(exclusive);
        let guard=PreviewStore::process_access().expect("existing TEST preview admission before DB binding");
        assert_eq!(crate::business_state::bind_existing_tauri_database().unwrap(),Some(db));
        assert_eq!(PreviewStore::directory().unwrap(),directory);
        assert!(directory.join("egui-preview.sqlite3").is_file());
        assert!(!operating.exists());
        drop(guard);

        // W18: use the same isolated DEV startup binding and actual
        // Windows recovery routine called by --recover-preview-records.
        // Produce a real backup first, then simulate missing historical data.
        let store=PreviewStore::initialize_at(directory.clone()).unwrap();
        let conn=store.open_connection().unwrap();
        conn.execute_batch("UPDATE working_source SET raw='saved',revision=2;
            INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json)
            VALUES('w18-record','synthetic-order','raw','corrected','[]');").unwrap();
        let day=chrono::NaiveDate::from_ymd_opt(2026,12,24).unwrap();
        let saved=PreviewStore::automatic_backup_at(directory.clone(),day).unwrap().unwrap();
        conn.execute_batch("DELETE FROM ocr_feedback WHERE id='w18-record';
            UPDATE working_source SET raw='current',revision=41;").unwrap();
        drop(conn);
        let path=PathBuf::from(saved);
        let filename=path.file_name().unwrap();
        let bytes=fs::read(&path).unwrap();
        let snapshot=crate::business_state::load().unwrap();
        crate::license_access::with_synthetic_gate(|set|{
            assert_eq!(PreviewStore::recover_learning_records(filename).unwrap_err(),crate::license_access::DENIED);
            let conn=Connection::open_with_flags(store.path(),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(conn.query_row("SELECT count(*) FROM ocr_feedback WHERE id='w18-record'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
            assert_eq!(PreviewStore::read_source(&conn).unwrap().revision,41);
            drop(conn);
            set(Some(std::time::Instant::now()+Duration::from_secs(60)));
            assert_eq!(PreviewStore::recover_learning_records(filename).unwrap(),json!({"ocr":1,"audit":0,"receipts":0}));
            assert_eq!(PreviewStore::recover_learning_records(filename).unwrap(),json!({"ocr":0,"audit":0,"receipts":0}));
            set(None);
            let conn=Connection::open_with_flags(store.path(),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(conn.query_row("SELECT corrected_text FROM ocr_feedback WHERE id='w18-record'",[],|r|r.get::<_,String>(0)).unwrap(),"corrected");
            let source=PreviewStore::read_source(&conn).unwrap();
            assert_eq!((source.raw.as_str(),source.revision),("current",41));
            assert_eq!(crate::business_state::load().unwrap(),snapshot);
            assert_eq!(fs::read(&path).unwrap(),bytes);
        });
        assert!(!operating.exists());
    }
    #[cfg(windows)]
    #[test]
    fn preview_recovery_lock_excludes_active_processes(){
        let f=Fixture::new();
        let base=crate::private_storage::private_directory(&f.0.join("preview")).unwrap();
        let a=preview_process_access(&base,false).unwrap();
        let b=preview_process_access(&base,false).unwrap();
        assert!(preview_process_access(&base,true).is_err());
        drop(a);drop(b);
        let exclusive=preview_process_access(&base,true).unwrap();
        assert!(preview_process_access(&base,false).is_err());
        drop(exclusive);
        assert!(preview_process_access(&base,false).is_ok());
    }
    #[test]
    fn initialized_source_handle_preserves_cas(){
        let f=Fixture::new();
        let directory=f.0.join("preview");
        let (_,conn)=PreviewStore::initialize_open(directory.clone()).unwrap();
        let source=PreviewStore::read_source(&conn).unwrap();
        assert_eq!(PreviewStore::save_source_using(&source,None,&[],||Ok(conn)).unwrap(),source.revision+1);
        let (_,conn)=PreviewStore::initialize_open(directory.clone()).unwrap();
        assert!(PreviewStore::save_source_using(&source,None,&[],||Ok(conn)).is_err());
        let (_,conn)=PreviewStore::initialize_open(directory).unwrap();
        assert_eq!(PreviewStore::read_source(&conn).unwrap().revision,source.revision+1);
    }

    #[test]
    fn initialized_audit_context_does_not_take_another_writer_reservation(){
        let root=std::env::temp_dir().join(format!("bando-preview-audit-lock-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path=root.join("fixture.sqlite");
        let writer=rusqlite::Connection::open(&path).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE reception_edit_audit(id TEXT PRIMARY KEY);").unwrap();
        super::ensure_reception_audit_context(&writer).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let reader=rusqlite::Connection::open(&path).unwrap();
        reader.busy_timeout(std::time::Duration::ZERO).unwrap();
        super::ensure_reception_audit_context(&reader).unwrap();
        assert!(reader.execute_batch("BEGIN IMMEDIATE;").is_err());
        writer.execute_batch("ROLLBACK;").unwrap();
        drop(reader);drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn automatic_backup_preserves_preview_records_and_never_recreates_missing_primary(){
        let f=Fixture::new();
        let root=f.0.join("preview");
        let store=PreviewStore::initialize_at(root.clone()).unwrap();
        let conn=store.open_connection().unwrap();
        conn.execute("UPDATE working_source SET raw='합성 발주 원문' WHERE id=1",[]).unwrap();
        conn.execute("INSERT INTO ocr_feedback(id,order_id,original_text,corrected_text,changes_json) VALUES('a','order','원문','수정문','[]')",[]).unwrap();
        conn.execute("INSERT INTO reception_edit_audit(id,order_id,source_raw,initial_analysis_json,before_rows_json,after_rows_json,recorded_at) VALUES('b','order','원문','{}','[]','[]','2026-11-30')",[]).unwrap();
        conn.execute("INSERT INTO folder_image_receipts(image_key,order_id) VALUES('image','order')",[]).unwrap();
        let day=chrono::NaiveDate::from_ymd_opt(2026,11,30).unwrap();
        let saved=PreviewStore::automatic_backup_at(root.clone(),day).unwrap().unwrap();
        assert!(PreviewStore::automatic_backup_at(root.clone(),day).unwrap().is_none());
        let backup=Connection::open_with_flags(&saved,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        PreviewStore::validate_backup(&backup).unwrap();
        assert_eq!(PreviewStore::read_source(&backup).unwrap().raw,"합성 발주 원문");
        for table in ["ocr_feedback","reception_edit_audit","folder_image_receipts"]{
            assert_eq!(backup.query_row(&format!("SELECT count(*) FROM {table}"),[],|r|r.get::<_,i64>(0)).unwrap(),1);
        }
        drop(backup);drop(conn);
        fs::remove_file(store.path()).unwrap();
        assert!(PreviewStore::initialize_at(root.clone()).is_err());
        assert!(PreviewStore::automatic_backup_at(root.clone(),day).is_err());
        assert!(!store.path().exists());
        assert_eq!(bando_data_access::backup_service::list_backups(&root).unwrap().len(),1);
    }
    #[test]
    fn existing_identity_is_checked_before_wal_and_bytes_are_preserved(){
        let f=Fixture::new();
        let base=crate::private_storage::private_directory(&f.0.join("preview")).unwrap();
        let path=base.join("egui-preview.sqlite3");
        assert!(!prepare_preview_primary(&path).unwrap());
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE unrelated(value TEXT); INSERT INTO unrelated VALUES('synthetic');").unwrap();
        drop(conn);
        let bytes=fs::read(&path).unwrap();
        assert!(prepare_preview_primary(&path).unwrap());
        assert!(verify_preview_identity(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(),bytes);
        assert!(!base.join("egui-preview.sqlite3-wal").exists());
        let conn=Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE preview_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);").unwrap();
        conn.execute("INSERT INTO preview_meta VALUES('signature',?1)",[SIGNATURE]).unwrap();
        drop(conn);
        verify_preview_identity(&path).unwrap();
        let conn=PreviewStore{path}.open_connection().unwrap();
        let value:String=conn.query_row("SELECT value FROM unrelated",[],|r|r.get(0)).unwrap();
        assert_eq!(value,"synthetic");
    }
}


#[cfg(test)]
mod license_legacy_source_tests{
    use super::*;
    #[test]
    fn license_access_legacy_source_read_then_migrate_preserves_raw(){
        let root=std::env::temp_dir().join(format!("asterism-lic-legacy-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(root.clone());
        let (store,conn)=PreviewStore::initialize_open(root.clone()).unwrap();
        conn.execute_batch("DROP TABLE working_source;
            CREATE TABLE working_source(id INTEGER PRIMARY KEY CHECK(id=1),raw TEXT NOT NULL,
                revision INTEGER NOT NULL CHECK(revision>=0),updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
            INSERT INTO working_source(id,raw,revision) VALUES(1,'합성 구버전 원문',12);").unwrap();
        drop(conn);
        let original=fs::read(&store.path).unwrap();
        crate::license_access::with_synthetic_gate(|set|{
            set(None);
            let (_,conn)=PreviewStore::initialize_open(root.clone()).unwrap();
            let before=PreviewStore::read_source(&conn).unwrap();
            assert_eq!(before.raw,"합성 구버전 원문");
            assert_eq!(before.revision,12);
            assert_eq!(before.order_type,"AGENCY");
            assert_eq!(before.drafts[0].id,"legacy-working-source");
            let count:i64=conn.query_row("SELECT count(*) FROM pragma_table_info('working_source')",[],|r|r.get(0)).unwrap();
            assert_eq!(count,4,"restricted startup cannot migrate the old table");
            drop(conn);
            assert_eq!(fs::read(&store.path).unwrap(),original);
            set(Some(std::time::Instant::now()+std::time::Duration::from_secs(120)));
            let (_,conn)=PreviewStore::initialize_open(root.clone()).unwrap();
            let after=PreviewStore::read_source(&conn).unwrap();
            assert_eq!(after.raw,before.raw);
            assert_eq!(after.revision,before.revision);
            assert_eq!(after.drafts[0].id,before.drafts[0].id);
            let count:i64=conn.query_row("SELECT count(*) FROM pragma_table_info('working_source')",[],|r|r.get(0)).unwrap();
            assert_eq!(count,7,"valid registration resumes the existing schema migration");
        });
    }
}
