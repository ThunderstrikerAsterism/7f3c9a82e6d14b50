//! Native factory reply inbox: scan only the saved configured directory,
//! preserve original bytes, and derive every mutation inside the native rules.
use crate::{business_state,excel_service,native_workbooks};
#[cfg(test)]
use crate::gateway::rules;
use chrono::{FixedOffset,Utc};
use eframe::egui::Context;
use rusqlite::{Connection};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::{HashMap,HashSet},fs,io::{Read,Write},path::{Path,PathBuf},
    sync::mpsc::{self,Receiver},time::{Duration,Instant,SystemTime}};
use uuid::Uuid;

const MAX_BYTES:u64=native_workbooks::FACTORY_REPLY_MAX_BYTES as u64;
const INTERVAL:Duration=Duration::from_secs(1);
fn id(bytes:&[u8])->String{format!("factory-reply-{:x}",Sha256::digest(bytes))}
fn text<'a>(v:&'a Value,k:&str)->&'a str{v[k].as_str().unwrap_or("")}
fn valid_name(n:&str)->bool{!n.is_empty()&&!n.starts_with("~$")&&
    !n.strip_suffix("(취합).xlsx").is_some_and(|stem|stem.len()==8&&stem.bytes().all(|c|c.is_ascii_digit()))&&
    !n.contains('/')&&!n.contains('\\')&&!n.contains('\0')&&n.to_ascii_lowercase().ends_with(".xlsx")}
pub(crate) fn open_db()->Result<(business_state::BusinessConnection,PathBuf),String>{
    let (conn,path)=business_state::open_bound_business_write_connection(
        bando_data_access::terminology::FACTORY_REPLY_WRITE_DENIED)?;
    let base=path.parent().ok_or("업무 DB 경로 오류")?.to_path_buf();
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e|e.to_string())?;
    Ok((conn,base))
}
fn directory(raw:&str)->Result<Option<PathBuf>,String>{
    if business_state::test_launch(){return business_state::test_directory("factory-inbox").map(Some);}
    if raw.trim().is_empty(){return Ok(None)}
    let path=Path::new(raw.trim());
    if !path.is_absolute(){return Err("공장 회신 폴더는 절대 경로여야 합니다.".into())}
    let path=path.canonicalize().map_err(|e|e.to_string())?;
    if !path.is_dir(){return Err("공장 회신 수신 폴더가 아닙니다.".into())}
    Ok(Some(path))
}
fn configured(conn:&Connection)->Result<Option<PathBuf>,String>{
    let raw:Option<String>=conn.query_row("SELECT json_extract(payload,'$.settings.factoryReplyDirectory') FROM app_state WHERE id=1",[],|r|r.get(0)).map_err(|e|e.to_string())?;
    directory(raw.as_deref().unwrap_or(""))
}
fn source_directory(root:&Path,origin:&str,create:bool)->Result<PathBuf,String>{
    if origin=="FACTORY"{return Ok(root.to_owned());}
    let key=bando_data_access::excel_aggregate_jobs::reply_job_origin(origin)?;
    let (category,_)=bando_data_access::excel_aggregate_jobs::reply_archive_parts(&key)?;
    let path=root.join(category);
    if create{
        match fs::create_dir(&path){
            Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.to_string()),
        }
    }
    let metadata=fs::symlink_metadata(&path).map_err(|e|e.to_string())?;
    if !metadata.file_type().is_dir()||path.canonicalize().map_err(|e|e.to_string())?!=path{
        return Err("출고지 회신 폴더 리디렉션 금지".into());
    }
    Ok(path)
}
fn inbox_origins(conn:&Connection)->Result<Vec<String>,String>{
    // Only the registry and frozen exported request queue are read.
    let mut stmt=conn.prepare("SELECT DISTINCT origin FROM (
        SELECT json_extract(l.value,'$.id') AS origin
        FROM app_state a,json_each(a.payload,'$.settings.dispatchLocations') l
        WHERE a.id=1 AND l.type='object' AND json_extract(l.value,'$.mode')='REQUEST'
        AND COALESCE(json_extract(l.value,'$.active'),1)<>0
        UNION
        SELECT 'FACTORY' FROM app_state a WHERE a.id=1
        AND json_type(a.payload,'$.settings.dispatchLocations') IS NULL
        UNION
        SELECT json_extract(q.value,'$.origin') AS origin
        FROM app_state a,json_each(a.payload,'$.workflow.queue') q
        WHERE a.id=1 AND q.type='object' AND json_extract(q.value,'$.status')='EXPORTED'
        AND (json_extract(q.value,'$.snapshot.dispatchMode')='REQUEST'
            OR (json_type(q.value,'$.snapshot.dispatchMode') IS NULL AND json_extract(q.value,'$.origin')='FACTORY')))
        WHERE typeof(origin)='text' AND origin<>''
        ORDER BY origin").map_err(|e|e.to_string())?;
    let ids=stmt.query_map([],|row|row.get::<_,String>(0)).map_err(|e|e.to_string())?
        .collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    Ok(ids)
}
fn stamp(path:&Path)->Result<(u64,SystemTime),String>{
    let m=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if !m.file_type().is_file()||m.len()==0||m.len()>MAX_BYTES{return Err("회신 파일 크기 또는 형식 오류".into())}
    Ok((m.len(),m.modified().map_err(|e|e.to_string())?))
}
fn read_bounded(path:&Path)->Result<Vec<u8>,String>{
    let mut bytes=Vec::new();
    fs::File::open(path).map_err(|e|e.to_string())?.take(MAX_BYTES+1)
        .read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    if bytes.is_empty()||bytes.len() as u64>MAX_BYTES{return Err("50MB 이하 회신 파일만 허용".into())}
    Ok(bytes)
}
fn preserve(base:&Path,bytes:&[u8])->Result<PathBuf,String>{
    let base=base.canonicalize().map_err(|e|e.to_string())?;
    let dir=crate::private_storage::private_directory(&base.join("factory-replies"))?;
    let path=dir.join(format!("{}.xlsx",&id(bytes)["factory-reply-".len()..]));
    match fs::OpenOptions::new().create_new(true).write(true).open(&path){
        Ok(mut f)=>{
            let outcome=crate::private_storage::protect_file(&path)
                .and_then(|_|f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|e|e.to_string()));
            if let Err(e)=outcome{
                drop(f);let _=fs::remove_file(&path);return Err(e)
            }
        },
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{
            crate::private_storage::protect_file(&path)?;
            if read_bounded(&path)?!=bytes{return Err("기존 회신 원본과 일치하지 않습니다.".into())}
        },
        Err(e)=>return Err(e.to_string()),
    }
    Ok(path)
}
// Only internal, content-addressed originals use this private ACL policy.
// The configured inbox and shared Excel exchange folders are not modified.
pub(crate) fn read_protected_original(base:&Path,digest:&str)->Result<Vec<u8>,String>{
    if digest.len()!=64||!digest.bytes().all(|c|c.is_ascii_hexdigit()){
        return Err("회신 원본 ID 오류".into())
    }
    let expected=base.canonicalize().map_err(|e|e.to_string())?.join("factory-replies");
    if !expected.is_dir(){return Err("회신 원본 보관 폴더 누락".into())}
    let dir=crate::private_storage::private_directory(&expected)?;
    let path=dir.join(format!("{digest}.xlsx"));
    crate::private_storage::protect_file(&path)?;
    if path.canonicalize().map_err(|e|e.to_string())?!=path{
        return Err("회신 원본 보관 경로 오류".into())
    }
    let bytes=read_bounded(&path)?;
    if format!("{:x}",Sha256::digest(&bytes))!=digest{
        return Err("회신 원본 파일 해시 불일치".into())
    }
    Ok(bytes)
}
fn today()->String{Utc::now().with_timezone(&FixedOffset::east_opt(9*3600).unwrap()).format("%Y-%m-%d").to_string()}
fn ids(n:usize)->Vec<String>{(0..n).map(|_|Uuid::new_v4().to_string()).collect()}
#[cfg(test)]
fn snapshot(conn:&mut Connection)->Result<Value,String>{
    let tx=conn.transaction().map_err(|e|e.to_string())?;
    let value=bando_data_access::read_v2_snapshot(&tx)?;
    tx.commit().map_err(|e|e.to_string())?;
    Ok(value)
}
/// The v2 envelope owns revision and reply history. Do not hydrate products,
/// clients or orders merely to identify a duplicate inbox file.
fn import_metadata(conn:&Connection,file_id:&str)->Result<(u64,bool),String>{
    let (revision,duplicate):(Option<i64>,bool)=conn.query_row(
        "SELECT CASE WHEN json_type(payload,'$.revision')='integer'
                     THEN json_extract(payload,'$.revision') END,
            EXISTS(SELECT 1 FROM json_each(CASE
                WHEN json_type(app_state.payload,'$.factoryReplies')='array'
                THEN json_extract(app_state.payload,'$.factoryReplies') ELSE '[]' END) AS entry
                WHERE CASE WHEN entry.type='object'
                    THEN json_type(entry.value,'$.id')='text'
                         AND json_extract(entry.value,'$.id')=?1 ELSE 0 END)
         FROM app_state WHERE id=1",
        [file_id],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|e|e.to_string())?;
    let revision=revision.and_then(|v|u64::try_from(v).ok()).ok_or("DB 리비전 누락")?;
    Ok((revision,duplicate))
}
fn check_source_path(dir:&Path,path:&Path)->Result<(),String>{
    path.file_name().and_then(|n|n.to_str()).filter(|n|valid_name(n)).ok_or("회신 파일명 오류")?;
    if path.canonicalize().map_err(|e|e.to_string())?.parent()!=Some(dir){
        return Err("지정한 수신 폴더 외부의 회신 파일은 허용하지 않습니다.".into());
    }
    Ok(())
}
/// Check durable content identity before opening or decompressing the XLSX.
/// Carry the same revision into the authoritative transaction; a concurrent
/// writer forces a retry rather than accepting stale metadata.
fn preflight(conn:&Connection,dir:&Path,path:&Path,file_id:&str,origin:&str)->Result<(u64,bool),String>{
    check_source_path(dir,path)?;
    let result=import_metadata(conn,file_id)?;
    if result.1{
        let saved:String=conn.query_row("SELECT CASE WHEN json_type(e.value,'$.origin') IS NULL
            THEN 'FACTORY' ELSE COALESCE(json_extract(e.value,'$.origin'),'') END
            FROM app_state a,json_each(a.payload,'$.factoryReplies') e
            WHERE a.id=1 AND e.type='object' AND json_extract(e.value,'$.id')=?1 LIMIT 1",
            [file_id],|r|r.get(0)).map_err(|e|e.to_string())?;
        if saved!=origin{return Err("동일 회신 원본이 다른 출고지에 이미 등록되어 있습니다.".into());}
    }
    Ok(result)
}
/// Stable bytes have already been parsed by the scanner. The only hydrated
/// before-image is the CAS transaction's authoritative state.
fn aggregate_target(conn:&Connection,date:&str,origin:&str)->Result<Option<String>,String>{
    let setting=bando_data_access::excel_aggregate_jobs::archive_directory_v2(conn)?.unwrap_or_default();
    let raw=setting.trim();
    if raw.is_empty(){return Ok(None)}
    let path=PathBuf::from(raw);
    if !path.is_absolute(){return Ok(None)}
    let root=path.canonicalize().unwrap_or(path);
    let key=bando_data_access::excel_aggregate_jobs::reply_job_origin(origin)?;
    let target=bando_data_access::excel_aggregate_jobs::target(&root,date,&key)?;
    Ok(Some(target.to_str().ok_or("취합 경로 인코딩 오류")?.to_owned()))
}
/// Read-only review uses the same native matcher and exact confirmation text
/// as the revision-checked correction transaction.
pub(crate) fn review_reply(conn:&Connection,request:&Value)->Result<Value,String>{
    let state=bando_data_access::read_v2_snapshot(conn)?;
    let id=text(request,"id");
    let row_number=request["rowNumber"].as_i64().ok_or("회신 행 번호 누락")?;
    let original=state["factoryReplies"].as_array().into_iter().flatten().find(|r|text(r,"id")==id)
        .ok_or("원본 회신 누락")?;
    let row=original["rows"].as_array().into_iter().flatten().find(|r|r["row"].as_i64()==Some(row_number))
        .ok_or("원본 회신 행 누락")?;
    let origin=original.get("origin").and_then(Value::as_str).unwrap_or("FACTORY");
    let selected=text(request,"selectedShipmentId");
    let payload=json!({"state":&state,"id":id,"rowNumber":row_number,"selectedShipmentId":selected});
    let candidates=crate::gateway::rules::execute("factory_reply_candidates",payload.clone())?;
    let list=candidates["candidates"].as_array().ok_or("회신 검토 대상 목록 누락")?;
    let confirmation=if !list.is_empty()&&selected.is_empty(){Value::Null}
        else{crate::gateway::rules::execute("factory_conflict_confirmation",payload)?["text"].clone()};
    Ok(json!({"id":id,"rowNumber":row_number,"revision":state["revision"],"origin":origin,
        "filename":original["filename"],"name":row["name"],"selectedShipmentId":selected,
        "candidates":list,"confirmedText":confirmation}))
}
pub(crate) fn approve_reply(review:&Value)->Result<(),String>{
    let (mut conn,_base)=open_db()?;
    let revision=review["revision"].as_u64().ok_or("회신 검토 revision 누락")?;
    let state=bando_data_access::read_v2_snapshot(&conn)?;
    if state["revision"].as_u64()!=Some(revision){return Err("회신 검토 후 DB가 변경됐습니다.".into());}
    let original=state["factoryReplies"].as_array().into_iter().flatten().find(|r|text(r,"id")==text(review,"id"))
        .ok_or("원본 회신 누락")?;
    let origin=original.get("origin").and_then(Value::as_str).unwrap_or("FACTORY");
    let day=today();let at=Utc::now().to_rfc3339();
    let mut payload=json!({"id":review["id"],"rowNumber":review["rowNumber"],"revision":revision,
        "selectedShipmentId":review["selectedShipmentId"],"confirmedText":review["confirmedText"],
        "correctionId":Uuid::new_v4().to_string(),"businessDate":day,"freightAt":at,
        "freightEventIds":ids(1),"replyEventIds":ids(1)});
    if let Some(path)=aggregate_target(&conn,&day,origin)?{payload["aggregateTargetPath"]=json!(path);}
    bando_data_access::update_v2_factory_correction_snapshot(&mut conn,revision,&payload)?;
    crate::excel_aggregate::notify(false);
    Ok(())
}
fn import(conn:&mut Connection,base:&Path,dir:&Path,path:&Path,bytes:&[u8],rev:u64,mut source:Value)->Result<Value,String>{
    check_source_path(dir,path)?;
    let origin=source.get("origin").and_then(Value::as_str).unwrap_or("FACTORY").to_owned();
    let root=configured(conn)?.ok_or("회신 수신 폴더 설정이 변경됐습니다.")?;
    if source_directory(&root,&origin,false)?!=dir{
        return Err("회신 수신 폴더 설정이 변경됐습니다.".into())
    }
    let at=Utc::now().to_rfc3339();
    let n=source["sourceRows"].as_array().map(Vec::len).unwrap_or(0);
    let day=today();
    source["businessDate"]=json!(day);
    if let Some(path)=aggregate_target(conn,&day,&origin)?{source["aggregateTargetPath"]=json!(path);}
    source["at"]=json!(at);
    source["freightAt"]=json!(at);
    source["freightEventIds"]=json!(ids(n));
    source["replyEventIds"]=json!(ids(n));
    let result=bando_data_access::update_v2_factory_reply_snapshot(conn,rev,&source,|before|{
        let root=directory(text(&before["settings"],"factoryReplyDirectory"))?.ok_or("회신 폴더 설정 변경")?;
        if source_directory(&root,&origin,false)?!=dir{
            return Err("회신 폴더 설정 변경".into())
        }
        // Only a semantically valid candidate is archived. Check the live
        // source bytes again before preserving and committing the candidate.
        if read_bounded(path)?!=bytes{return Err("회신 파일이 변경됐습니다.".into())}
        Ok(preserve(base,bytes)?.to_string_lossy().into_owned())
    })?;
    let warning=excel_service::archive_reply_workbook(&result["next"],bytes).err();
    Ok(json!({"duplicate":false,"applied":result["applied"],"held":result["held"],"archiveWarning":warning}))
}
// The existing storage boundary returns String errors. Recognize only
// SQLite's exact lock/busy diagnostics, not arbitrary business error text.
fn database_temporarily_busy(error:&str)->bool{
    let normalized=error.trim().to_ascii_lowercase();
    matches!(normalized.as_str(),"database is locked"|"database is busy"|"database table is locked"|"database schema is locked"|"sqlite_busy"|"sqlite_locked")
        || normalized.starts_with("database table is locked:")
        || normalized.starts_with("database schema is locked:")
}

/// A stale revision can be retried against a fresh authoritative snapshot.
/// A busy writer or repeated conflict defers the file to the next scan.
/// None is a retryable outcome, never a failed-file notification.
fn import_with_retry(conn:&mut Connection,base:&Path,dir:&Path,path:&Path,bytes:&[u8],
    expected_stamp:(u64,SystemTime),mut rev:u64,source:Value)->Result<Option<Value>,String>{
    let file_id=id(bytes);
    let origin=source.get("origin").and_then(Value::as_str).unwrap_or("FACTORY");
    for attempt in 0..3{
        if attempt>0{
            if stamp(path).ok()!=Some(expected_stamp){return Ok(None)}
            match preflight(conn,dir,path,&file_id,origin){
                Ok((_,true))=>return Ok(Some(json!({"duplicate":true}))),
                Ok((latest,false))=>rev=latest,
                Err(error) if database_temporarily_busy(&error)=>return Ok(None),
                Err(error)=>return Err(error),
            }
        }
        match import(conn,base,dir,path,bytes,rev,source.clone()){
            Ok(result)=>return Ok(Some(result)),
            Err(error) if bando_data_access::is_factory_reply_revision_conflict(&error)=>continue,
            Err(error) if database_temporarily_busy(&error)=>return Ok(None),
            Err(error)=>return Err(error),
        }
    }
    Ok(None)
}
#[derive(Clone)]
struct Seen{stamp:(u64,SystemTime),observations:u8,done:bool}
impl Seen{
    fn observe(&mut self,current:(u64,SystemTime))->bool{
        if self.stamp!=current{*self=Self{stamp:current,observations:0,done:false};}
        self.observations=self.observations.saturating_add(1);
        self.observations>=2&&!self.done
    }
}
#[derive(Default)]
struct Scan{seen:HashMap<PathBuf,Seen>,directory:Option<PathBuf>}
#[derive(Default)]
pub struct Outcome{pub files:usize,pub applied:usize,pub held:usize,pub error:Option<String>}
fn scan(cache:&mut Scan)->Result<Outcome,String>{
    let (mut conn,base)=match open_db(){
        Ok(db)=>db,
        // Losing restore admission is a temporary deferral, not a bad file.
        Err(error) if error==business_state::RESTORE_IN_PROGRESS=>return Ok(Outcome::default()),
        Err(error)=>return Err(error),
    };
    let outcome=scan_with_db(cache,&mut conn,&base)?;
    // All accepted files in this detection pass have committed. Wake the
    // aggregate worker once, not once per file and never on an empty scan.
    if outcome.applied>0{crate::excel_aggregate::notify(false);}
    Ok(outcome)
}
// The live caller retains authorization; tests supply an explicitly isolated DB.
fn scan_with_db(cache:&mut Scan,conn:&mut Connection,base:&Path)->Result<Outcome,String>{
    let dir=configured(conn)?;
    if cache.directory!=dir{cache.seen.clear();cache.directory=dir.clone();}
    let Some(root)=dir else{return Ok(Outcome::default())};
    let mut outcome=Outcome::default();let mut active=HashSet::new();
    for origin in inbox_origins(conn)?{
    let dir=match source_directory(&root,&origin,true){
        Ok(dir)=>dir,Err(error)=>{outcome.error=Some(error);continue}
    };
    let mut entries=fs::read_dir(&dir).map_err(|e|e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    entries.sort_by_key(|e|e.file_name());
    for entry in entries{
        let path=entry.path();let name=entry.file_name();
        if !name.to_str().is_some_and(valid_name){continue}
        // Report over-limit files through the existing transient outcome,
        // rather than silently ignoring them or creating new inbox alerts.
        if fs::symlink_metadata(&path).is_ok_and(|m|m.file_type().is_file()&&m.len()>MAX_BYTES){
            outcome.error=Some(format!("{}: 50MB 이하 회신 파일만 허용",name.to_string_lossy()));
            continue
        }
        let Ok(current)=stamp(&path)else{continue};
        active.insert(path.clone());
        let seen=cache.seen.entry(path.clone()).or_insert(Seen{stamp:current,observations:0,done:false});
        if !seen.observe(current){continue}
        let bytes=match read_bounded(&path){Ok(b)=>b,Err(e)=>{outcome.error=Some(e);continue}};
        if stamp(&path).ok()!=Some(current)||bytes.len() as u64!=current.0{continue}
        let file_id=id(&bytes);
        let rev=match preflight(conn,&dir,&path,&file_id,&origin){
            Ok((_,true))=>{seen.done=true;continue},
            Ok((rev,false))=>rev,
            Err(e) if database_temporarily_busy(&e)=>continue,
            Err(e)=>{outcome.error=Some(e);continue}
        };
        // Invalid binary files are reported once until the file changes.
        let mut source=match native_workbooks::read_factory_reply(name.to_str().unwrap_or(""),&bytes){
            Ok(source)=>source,
            Err(e)=>{
                let detail=format!("회신 파일 검토 필요: {e}");
                if let Err(save)=bando_data_access::notification_store::record_file_error(conn,&file_id,
                    name.to_str().unwrap_or(""),&Utc::now().to_rfc3339(),&detail){
                    outcome.error=Some(format!("{detail} / 알림 저장 실패: {save}"));continue;
                }
                seen.done=true;outcome.error=Some(detail);continue
            }
        };
        if text(&source,"id")!=file_id{
            outcome.error=Some("회신 원본 ID 불일치".into());continue
        }
        if origin!="FACTORY"{source["origin"]=json!(origin);}
        match import_with_retry(conn,base,&dir,&path,&bytes,current,rev,source){
            Ok(None)=>continue,
            Ok(Some(result))=>{
                seen.done=true;
                if result["duplicate"]!=true{
                    outcome.files+=1;outcome.applied+=result["applied"].as_u64().unwrap_or(0) as usize;
                    outcome.held+=result["held"].as_u64().unwrap_or(0) as usize;
                    if let Some(w)=result["archiveWarning"].as_str(){outcome.error=Some(format!("회신 DB 저장 완료, 보관함 복사 실패: {w}"));}
                }
            },
            Err(e)=>{
                if let Err(save)=bando_data_access::notification_store::record_file_error(conn,&file_id,
                    name.to_str().unwrap_or(""),&Utc::now().to_rfc3339(),&e){
                    outcome.error=Some(format!("{e} / 알림 저장 실패: {save}"));
                }else{outcome.error=Some(e);}
            },
        }
    }
    }
    cache.seen.retain(|p,_|active.contains(p));Ok(outcome)
}
#[derive(Default)]
pub struct Inbox{cache:Option<Scan>,receiver:Option<Receiver<(Scan,Result<Outcome,String>)>>,
    last:Option<Instant>,last_error:Option<String>}
impl Inbox{
    pub fn poll(&mut self,ctx:&Context)->Option<Outcome>{
        let mut result=None;
        if let Some(rx)=self.receiver.as_ref(){
            match rx.try_recv(){
                Ok((cache,answer))=>{
                    self.receiver=None;self.cache=Some(cache);
                    let mut value=answer.unwrap_or_else(|e|Outcome{error:Some(e),..Default::default()});
                    if value.error==self.last_error{value.error=None;}else{self.last_error=value.error.clone();}
                    if value.files>0||value.error.is_some(){result=Some(value)}
                },
                Err(mpsc::TryRecvError::Disconnected)=>{self.receiver=None;self.cache=None;}
                _=>{}
            }
        }
        let enabled=!cfg!(test)&&excel_service::ui_writable();
        if self.receiver.is_none()&&self.last.is_none_or(|t|t.elapsed()>=INTERVAL)&&enabled{
            self.last=Some(Instant::now());
            let mut cache=self.cache.take().unwrap_or_default();
            let (tx,rx)=mpsc::channel();self.receiver=Some(rx);let ctx=ctx.clone();
            std::thread::spawn(move||{let answer=scan(&mut cache);let _=tx.send((cache,answer));ctx.request_repaint();});
        }
        if enabled{
            ctx.request_repaint_after(INTERVAL);
        }
        result
    }
}

// Invoked only by the isolated end-to-end license fixture after the
// actual reception/pay/queue/export path has committed its one shipment.
#[cfg(test)]
pub(crate) fn verify_license_reply_admission(
    set:&dyn Fn(Option<Instant>),inbox:&Path,shipment_id:&str,
){
    let mut book=rust_xlsxwriter::Workbook::new();
    let sheet=book.add_worksheet();
    sheet.write_string(0,0,"수하인명").unwrap();
    sheet.write_string(0,16,"운송장번호").unwrap();
    for (column,value) in [(0,"합성 수취인"),(2,"서울특별시 강남구 테헤란로 123, 4층"),
        (3,"010-1234-5678"),(16,"001234567890")]{
        sheet.write_string(1,column,value).unwrap();
    }
    sheet.write_number(1,6,4000).unwrap();
    let bytes=book.save_to_buffer().unwrap();
    let original=inbox.join("synthetic-factory.xlsx");
    fs::write(&original,&bytes).unwrap();
    let before=business_state::load().unwrap();
    let mut cache=Scan::default();
    set(None);
    assert!(scan(&mut cache).err().unwrap().contains("라이선스"));
    assert_eq!(business_state::load().unwrap(),before);
    assert_eq!(fs::read(&original).unwrap(),bytes);
    set(Some(Instant::now()+Duration::from_secs(120)));
    let first=scan(&mut cache).unwrap();
    assert_eq!(first.files,0);
    let applied=scan(&mut cache).unwrap();
    assert!(applied.error.is_none(),"{:?}",applied.error);
    assert_eq!((applied.files,applied.applied,applied.held),(1,1,0));
    let after=business_state::load().unwrap();
    let shipment=after["workflow"]["shipments"].as_array().unwrap().iter()
        .find(|s|s["id"]==shipment_id).unwrap();
    assert_eq!(shipment["tracking"]["FACTORY"],"001234567890");
    assert_eq!(shipment["actualFreight"]["FACTORY"],4000);
    assert_eq!(shipment["charges"]["FACTORY"],3000);
    assert_eq!(after["orders"],before["orders"]);
    let record=&after["factoryReplies"][0];
    assert_eq!(record["status"],"APPLIED");
    assert_eq!(fs::read(record["archivedPath"].as_str().unwrap()).unwrap(),bytes);
    set(None);
    assert_eq!(business_state::load().unwrap(),after);
    assert_eq!(fs::read(&original).unwrap(),bytes);
    assert!(scan(&mut cache).err().unwrap().contains("라이선스"));
    set(Some(Instant::now()+Duration::from_secs(120)));
}

// A real held inbox record, not a fixture row inserted into the DB.
#[cfg(test)]
pub(crate) fn verify_license_held_reply_approval(
    set:&dyn Fn(Option<Instant>),inbox:&Path,shipment_ids:&[String],
){
    assert_eq!(shipment_ids.len(),2);
    let mut book=rust_xlsxwriter::Workbook::new();
    let sheet=book.add_worksheet();
    sheet.write_string(0,0,"수하인명").unwrap();
    sheet.write_string(0,16,"운송장번호").unwrap();
    for (column,value) in [(0,"합성 중복 수취인"),(2,"서울특별시 강남구 테헤란로 123, 4층"),
        (3,"010-1234-5678"),(16,"000099990001")]{
        sheet.write_string(1,column,value).unwrap();
    }
    sheet.write_number(1,6,5100).unwrap();
    let bytes=book.save_to_buffer().unwrap();
    let original=inbox.join("synthetic-held-factory.xlsx");
    fs::write(&original,&bytes).unwrap();
    let before=business_state::load().unwrap();
    let mut cache=Scan::default();
    set(None);
    assert!(scan(&mut cache).err().unwrap().contains("라이선스"));
    assert_eq!(business_state::load().unwrap(),before);
    set(Some(Instant::now()+Duration::from_secs(120)));
    assert_eq!(scan(&mut cache).unwrap().files,0);
    let held=scan(&mut cache).unwrap();
    assert!(held.error.is_none(),"{:?}",held.error);
    assert_eq!((held.files,held.applied,held.held),(1,0,1));
    let before_approval=business_state::load().unwrap();
    assert_eq!(before_approval["orders"],before["orders"]);
    assert_eq!(before_approval["workflow"]["shipments"],before["workflow"]["shipments"]);
    let reply_id=id(&bytes);
    let record=before_approval["factoryReplies"].as_array().unwrap().iter()
        .find(|r|r["id"]==reply_id).unwrap().clone();
    assert_eq!(record["rows"][0]["issueCode"],"AMBIGUOUS_TARGET");
    assert_eq!(fs::read(record["archivedPath"].as_str().unwrap()).unwrap(),bytes);
    set(None);
    let conn=crate::notification_center::open_notification_db(false).unwrap();
    let notices=bando_data_access::notification_store::load(&conn).unwrap();
    let notice=notices.iter().find(|n|n["replyId"]==reply_id).unwrap();
    assert_eq!(notice["issueCode"],"AMBIGUOUS_TARGET");
    assert_eq!(notice["applied"],false);
    let request=json!({"id":notice["replyId"],"rowNumber":notice["row"]});
    let review=review_reply(&conn,&request).unwrap();
    let candidates=review["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(),2);
    assert!(candidates.iter().all(|c|c["eligible"]==true&&
        shipment_ids.iter().any(|id|c["shipmentId"]==*id)));
    assert!(review["confirmedText"].is_null());
    let mut request=request;
    request["selectedShipmentId"]=json!(shipment_ids[1]);
    let selected=review_reply(&conn,&request).unwrap();
    assert!(selected["confirmedText"].as_str().is_some_and(|s|!s.is_empty()));
    drop(conn);
    assert!(approve_reply(&selected).unwrap_err().contains("라이선스"));
    assert_eq!(business_state::load().unwrap(),before_approval);
    set(Some(Instant::now()+Duration::from_secs(120)));
    approve_reply(&selected).unwrap();
    let after=business_state::load().unwrap();
    assert_eq!(after["orders"],before_approval["orders"]);
    let ships=after["workflow"]["shipments"].as_array().unwrap();
    for old in before_approval["workflow"]["shipments"].as_array().unwrap(){
        let new=ships.iter().find(|s|s["id"]==old["id"]).unwrap();
        if old["id"]==shipment_ids[1]{
            assert_eq!(new["tracking"]["FACTORY"],"000099990001");
            assert_eq!(new["actualFreight"]["FACTORY"],5100);
            assert_eq!(new["charges"],old["charges"]);
        }else{assert_eq!(new,old);}
    }
    assert_eq!(after["factoryReplies"].as_array().unwrap().iter()
        .find(|r|r["id"]==reply_id).unwrap(),&record);
    let reviews=crate::gateway::rules::execute("factory_reply_review_statuses",json!({"state":after})).unwrap();
    let resolved=reviews["reviews"].as_array().unwrap().iter()
        .find(|r|r["id"]==reply_id).unwrap();
    assert_eq!(resolved["resolvedRows"][0]["resolved"],true);
    assert_eq!(after["factoryReplies"].as_array().unwrap().len(),
        before_approval["factoryReplies"].as_array().unwrap().len()+1);
    assert_eq!(fs::read(&original).unwrap(),bytes);
    assert_eq!(fs::read(record["archivedPath"].as_str().unwrap()).unwrap(),bytes);
    assert!(approve_reply(&selected).is_err());
    assert_eq!(business_state::load().unwrap(),after);
}

#[cfg(test)]
mod tests{
    use super::*;

    struct Temp(PathBuf);
    impl Temp{
        fn new()->Self{
            let path=std::env::temp_dir().join(format!("bando-factory-inbox-{}",Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp{
        fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}
    }

    #[test]
    fn stable_observations_reset_on_change_and_skip_completed_files(){
        let first=(10,std::time::UNIX_EPOCH);
        let second=(10,std::time::UNIX_EPOCH+Duration::from_secs(1));
        let third=(11,second.1);
        let mut seen=Seen{stamp:first,observations:0,done:false};
        assert!(!seen.observe(first));
        assert!(seen.observe(first));
        assert!(!seen.observe(second));
        assert!(seen.observe(second));
        // A failed attempt stays eligible; successful imports stop retrying.
        assert!(seen.observe(second));
        seen.done=true;
        assert!(!seen.observe(second));
        assert!(!seen.observe(third));
        assert!(seen.observe(third));
    }

    #[test]
    fn original_archive_is_content_addressed_and_never_overwrites_mismatch(){
        let base=Temp::new();
        let mut book=rust_xlsxwriter::Workbook::new();
        let sheet=book.add_worksheet();
        sheet.write_string(0,0,"수하인명").unwrap();
        sheet.write_string(0,16,"운송장번호").unwrap();
        sheet.write_string(1,0,"합성 수취인").unwrap();
        sheet.write_string(1,16,"001234567890").unwrap();
        let bytes=book.save_to_buffer().unwrap();
        let original=preserve(&base.0,&bytes).unwrap();
        assert_eq!(read_bounded(&original).unwrap(),bytes);
        let digest=id(&bytes);let digest=&digest["factory-reply-".len()..];
        assert_eq!(read_protected_original(&base.0,digest).unwrap(),bytes);
        assert_eq!(preserve(&base.0,&bytes).unwrap(),original);
        assert_eq!(fs::read_dir(original.parent().unwrap()).unwrap().count(),1);
        fs::write(&original,b"corrupted original").unwrap();
        assert!(preserve(&base.0,&bytes).is_err());
        assert_eq!(fs::read(&original).unwrap(),b"corrupted original");
        assert!(read_protected_original(&base.0,digest).is_err());
        #[cfg(unix)]{
            use std::os::unix::fs::{symlink,PermissionsExt};
            assert_eq!(fs::metadata(&original).unwrap().permissions().mode()&0o777,0o600);
            assert_eq!(fs::metadata(original.parent().unwrap()).unwrap().permissions().mode()&0o777,0o700);
            let target=base.0.join("unrelated.xlsx");
            fs::write(&target,&bytes).unwrap();
            fs::set_permissions(&target,fs::Permissions::from_mode(0o644)).unwrap();
            fs::remove_file(&original).unwrap();
            symlink(&target,&original).unwrap();
            assert!(preserve(&base.0,&bytes).is_err());
            assert!(read_protected_original(&base.0,digest).is_err());
            assert_eq!(fs::read(&target).unwrap(),bytes);
            assert_eq!(fs::metadata(&target).unwrap().permissions().mode()&0o777,0o644);
        }
    }

    #[test]
    fn protected_original_read_uses_existing_inbox_size_boundary(){
        let base=Temp::new();
        assert!(read_protected_original(&base.0,&"0".repeat(64)).is_err());
        assert!(!base.0.join("factory-replies").exists());
        // Exercise the byte boundary, not workbook parsing. The existing
        // XLSX tests separately verify actual decoded workbook contents.
        let bytes=vec![0x5au8;10*1024*1024+1];
        let original=preserve(&base.0,&bytes).unwrap();
        let digest=id(&bytes);let digest=&digest["factory-reply-".len()..];
        assert_eq!(read_protected_original(&base.0,digest).unwrap(),bytes);
        fs::OpenOptions::new().write(true).open(&original).unwrap().set_len(MAX_BYTES+1).unwrap();
        assert!(read_protected_original(&base.0,digest).is_err());
        assert_eq!(fs::metadata(&original).unwrap().len(),MAX_BYTES+1);
    }

    // Isolated comparison against the pre-5670a39 original-file paths.
    // Historical routines are test-only and must never be used for production.
    #[cfg(windows)]
    #[test]
    #[ignore = "isolated Windows original protection benchmark"]
    fn s08_original_protection_windows_benchmark(){
        fn legacy_preserve(base:&Path,bytes:&[u8])->Result<PathBuf,String>{
            let base=base.canonicalize().map_err(|e|e.to_string())?;
            let dir=base.join("factory-replies");
            fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
            let dir=dir.canonicalize().map_err(|e|e.to_string())?;
            if !dir.starts_with(&base){return Err("legacy path mismatch".into())}
            let path=dir.join(format!("{}.xlsx",&id(bytes)["factory-reply-".len()..]));
            match fs::OpenOptions::new().create_new(true).write(true).open(&path){
                Ok(mut f)=>{
                    if let Err(e)=f.write_all(bytes).and_then(|_|f.sync_all()){
                        drop(f);let _=fs::remove_file(&path);return Err(e.to_string())
                    }
                },
                Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{
                    if fs::symlink_metadata(&path).map_err(|e|e.to_string())?.file_type().is_symlink()||
                        read_bounded(&path)?!=bytes{return Err("legacy bytes mismatch".into())}
                },
                Err(e)=>return Err(e.to_string()),
            }
            Ok(path)
        }
        fn legacy_read(base:&Path,digest:&str)->Result<Vec<u8>,String>{
            let dir=base.canonicalize().map_err(|e|e.to_string())?.join("factory-replies");
            let path=dir.join(format!("{digest}.xlsx"));
            if dir.canonicalize().map_err(|e|e.to_string())?!=dir||path.canonicalize().map_err(|e|e.to_string())?!=path{
                return Err("legacy path mismatch".into())
            }
            let file=fs::File::open(&path).map_err(|e|e.to_string())?;
            let mut bytes=Vec::new();file.take(10*1024*1024+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
            if bytes.len()>10*1024*1024||format!("{:x}",Sha256::digest(&bytes))!=digest{
                return Err("legacy hash mismatch".into())
            }
            Ok(bytes)
        }
        fn report(kind:&str,size:usize,operation:&str,mode:&str,values:&mut [Duration]){
            values.sort_unstable();
            eprintln!("S08_ORIGINAL kind={kind} bytes={size} operation={operation} mode={mode} samples={} min_ms={:.6} median_ms={:.6} max_ms={:.6}",
                values.len(),values[0].as_secs_f64()*1000.,values[values.len()/2].as_secs_f64()*1000.,
                values[values.len()-1].as_secs_f64()*1000.);
        }
        let mut book=rust_xlsxwriter::Workbook::new();
        let sheet=book.add_worksheet();
        sheet.write_string(0,0,"수하인명").unwrap();
        sheet.write_string(0,16,"운송장번호").unwrap();
        for row in 1..=100_u32{
            sheet.write_string(row,0,format!("합성 수취인{row}")).unwrap();
            sheet.write_string(row,16,format!("{row:012}")).unwrap();
        }
        let actual=book.save_to_buffer().unwrap();
        eprintln!("S08_ORIGINAL_BENCH profile={} platform=windows synthetic_only=true order=alternating warmup=1",
            if cfg!(debug_assertions){"debug"}else{"release"});
        for (kind,bytes) in [("xlsx100",actual),("raw1MiB",vec![0x5a;1024*1024]),("raw10MiB",vec![0x5a;10*1024*1024])]{
            let key=id(&bytes);
            let digest=&key["factory-reply-".len()..];
            let mut samples:[[Vec<Duration>;3];2]=std::array::from_fn(|_|std::array::from_fn(|_|Vec::new()));
            for sample in 0..10{
                for mode in [sample%2,1-sample%2]{
                    let base=Temp::new();
                    let write=if mode==0{legacy_preserve}else{preserve};
                    let read=if mode==0{legacy_read}else{read_protected_original};
                    let start=Instant::now();
                    let original=write(&base.0,&bytes).unwrap();
                    let created=start.elapsed();
                    let start=Instant::now();
                    let duplicate=write(&base.0,&bytes).unwrap();
                    let repeated=start.elapsed();
                    let start=Instant::now();
                    let result=read(&base.0,digest).unwrap();
                    let loaded=start.elapsed();
                    assert_eq!(original,duplicate);
                    assert_eq!(result,bytes);
                    assert_eq!(fs::read(&original).unwrap(),bytes);
                    assert_eq!(fs::read_dir(original.parent().unwrap()).unwrap().count(),1);
                    if sample>0{
                        for (operation,elapsed) in [created,repeated,loaded].into_iter().enumerate(){
                            samples[mode][operation].push(elapsed);
                        }
                    }
                }
            }
            for (mode,operations) in samples.iter_mut().enumerate(){
                for (operation,values) in operations.iter_mut().enumerate(){
                    report(kind,bytes.len(),["create","duplicate","verified_read"][operation],
                        ["legacy","protected"][mode],values);
                }
            }
        }
    }

    #[test]
    fn inbox_ignores_temporary_names_and_rejects_empty_or_oversized_files(){
        assert!(valid_name("회신.XLSX"));
        assert!(valid_name(&format!("{}.xlsx","회".repeat(90))));
        for name in ["~$회신.xlsx","../회신.xlsx","a\\b.xlsx","reply.xls","reply.tmp",""]{
            assert!(!valid_name(name));
        }
        let base=Temp::new();
        let path=base.0.join("reply.xlsx");
        let file=fs::File::create(&path).unwrap();
        assert!(stamp(&path).is_err());
        assert!(read_bounded(&path).is_err());
        file.set_len(MAX_BYTES+1).unwrap();
        drop(file);
        assert!(stamp(&path).is_err());
        assert!(read_bounded(&path).is_err());
    }

    // Isolated v2 fixture. Reuse the test workspace schema and seed both
    // relational business rows and the production lookup indexes.
    fn synthetic_db(base:&Path)->(Connection,PathBuf){
        synthetic_db_with_export(base,false)
    }
    fn synthetic_db_with_export(base:&Path,export_ready:bool)->(Connection,PathBuf){
        let inbox=base.join("inbox");
        let archive=base.join("excel");
        fs::create_dir(&inbox).unwrap();
        fs::create_dir(&archive).unwrap();
        let mut conn=Connection::open(base.join("synthetic.sqlite")).unwrap();
        conn.execute_batch(include_str!("test_workspace_schema.sql")).unwrap();
        let recipient=json!({"id":"r1","name":"합성 수취인","address":"서울 종로구 10",
            "phone":"010-0000-0000","mobile":"","actualFreight":null,
            "items":[{"id":"i1","origin":"FACTORY","quantity":1,"unitPrice":10000}]});
        let mut state=json!({"revision":7,"products":[],"clients":[],"aliases":[],"queue":[],"exports":[],
            "factoryReplies":[],"settings":{"accounts":[],"operatorName":"합성 작업자",
                "factoryReplyDirectory":inbox.to_string_lossy(),"excelDirectory":archive.to_string_lossy()},
            "orders":[{"id":"o1","clientId":"c1","raw":"합성 원문","recipients":[recipient.clone()]}],
            "workflow":{"sources":[{"id":"src1","orderId":"o1"}],
                "groups":[{"id":"g1","sourceId":"src1","dealerId":"c1","notices":[]}],
                "payments":[{"id":"pay1","dealerId":"c1","amount":13000,
                    "paidAt":"2026-11-13T09:00:00Z","allocations":[{"id":"a1","shipmentId":"s1","amount":13000}]}],
                "confirmations":[{"id":"conf1","groupId":"g1","dealerId":"c1",
                    "shipmentIds":["s1"],"amount":13000,"amounts":{"s1":13000},
                    "allocations":[{"id":"ca1","shipmentId":"s1","amount":13000}]}],
                "deliveries":[],"changeRequests":[],
                "shipments":[{"id":"s1","orderId":"o1","recipientId":"r1","sourceId":"src1","groupId":"g1",
                    "step":4,"transferred":true,"charges":{"FACTORY":3000},"tracking":{},"actualFreight":{}}],
                "queue":[{"id":"q1","shipmentId":"s1","origin":"FACTORY","status":"EXPORTED",
                    "snapshot":{"recipient":recipient,"shipping":3000,"subtotal":10000,"total":13000}}],"events":[]}});
        if export_ready {
            state["products"]=json!([{"id":"p1","name":"합성 상품","code":"SYNTHETIC",
                "origin":"FACTORY","active":true,"variants":[{"id":"v1","color":"단일","wholesale":10000}]}]);
            let client=json!({"id":"c1","name":"합성 거래처","tier":"wholesale",
                "payment":"POSTPAID","address":"서울 종로구 20","phone":"02-000-0000",
                "shippingFeeExcluded":false,"overrides":{}});
            state["clients"]=json!([client]);
            state["orders"][0]["orderType"]=json!("AGENCY");
            state["orders"][0]["clientSnapshot"]=client.clone();
            state["orders"][0]["confirmedAt"]=json!("2026-11-13T09:00:00Z");
            state["orders"][0]["createdAt"]=json!("2026-11-13T09:00:00Z");
            let item=&mut state["orders"][0]["recipients"][0]["items"][0];
            item["name"]=json!("합성 상품");
            item["productId"]=json!("p1");
            item["variantId"]=json!("v1");
            item["color"]=json!("단일");
            let recipient=state["orders"][0]["recipients"][0].clone();
            let q=&mut state["workflow"]["queue"][0];
            q["status"]=json!("QUEUED");
            q["snapshot"]["recipient"]=recipient;
            q["snapshot"]["sender"]=client;
            q["snapshot"]["freightCode"]=json!("010");
            q["snapshot"]["vat"]=json!(0);
        }
        let tx=conn.transaction().unwrap();
        bando_data_access::store_v2_relational(&tx,&state).unwrap();
        // Mirror the index rows maintained by the production snapshot writer.
        for product in state["products"].as_array().unwrap(){
            tx.execute("INSERT INTO product_index(id,code,name,payload) VALUES (?1,?2,?3,?4)",
                rusqlite::params![product["id"].as_str().unwrap(),
                    product["code"].as_str().unwrap(),product["name"].as_str().unwrap(),
                    product.to_string()]).unwrap();
        }
        for order in state["orders"].as_array().unwrap(){
            tx.execute("INSERT INTO order_index(id,client_id,created_at,confirmed_at,status) VALUES (?1,?2,?3,?4,?5)",
                rusqlite::params![order["id"].as_str().unwrap(),
                    order["clientId"].as_str().unwrap_or(""),
                    order["createdAt"].as_str().unwrap_or(""),order["confirmedAt"].as_str(),
                    order["status"].as_str().unwrap_or("REVIEW")]).unwrap();
        }
        for key in ["products","clients","orders"]{state.as_object_mut().unwrap().remove(key);}
        tx.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        tx.commit().unwrap();
        (conn,inbox)
    }
    fn reply_bytes(tracking:&str,freight:u32)->Vec<u8>{
        let mut book=rust_xlsxwriter::Workbook::new();
        let sheet=book.add_worksheet();
        sheet.write_string(0,0,"수하인명").unwrap();
        sheet.write_string(0,16,"운송장번호").unwrap();
        for (c,v) in [(0,"합성 수취인"),(2,"서울 종로구 10"),(3,"010-0000-0000"),(16,tracking)]{
            sheet.write_string(1,c,v).unwrap();
        }
        sheet.write_number(1,6,f64::from(freight)).unwrap();
        book.save_to_buffer().unwrap()
    }
    fn scan_ready(cache:&mut Scan,conn:&mut Connection,base:&Path)->Outcome{
        let out=scan_with_db(cache,conn,base).unwrap();
        assert_eq!(out.files,0);
        assert!(out.error.is_none(),"{:?}",out.error);
        scan_with_db(cache,conn,base).unwrap()
    }

    #[test]
    fn ambiguous_and_invalid_freight_rows_reach_notification_center_without_blocking_valid_rows(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        let mut book=rust_xlsxwriter::Workbook::new();
        let sheet=book.add_worksheet();
        sheet.write_string(0,0,"수하인명").unwrap();
        sheet.write_string(0,16,"운송장번호").unwrap();
        for (row,tracking,freight) in [
            (1,"001111111111",3000.),
            (2,"001111111111",3000.),
            (3,"002222222222",-1.),
            (4,"003333333333",4000.),
        ]{
            sheet.write_string(row,0,"합성 수취인").unwrap();
            sheet.write_string(row,2,"서울 종로구 10").unwrap();
            sheet.write_string(row,3,"010-0000-0000").unwrap();
            sheet.write_number(row,6,freight).unwrap();
            sheet.write_string(row,16,tracking).unwrap();
        }
        let bytes=book.save_to_buffer().unwrap();
        fs::write(inbox.join("mixed.xlsx"),&bytes).unwrap();
        let outcome=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(outcome.error.is_none(),"{:?}",outcome.error);
        assert_eq!((outcome.files,outcome.applied,outcome.held),(1,1,3));
        let notices=bando_data_access::notification_store::load(&conn).unwrap();
        assert_eq!(notices.len(),3);
        assert_eq!(notices.iter().filter(|n|n["issueCode"]=="AMBIGUOUS_TARGET").count(),2);
        assert_eq!(notices.iter().filter(|n|n["issueCode"]=="INVALID_FREIGHT").count(),1);
        assert!(notices.iter().all(|n|n["read"]==false&&n["applied"]==false));
        assert_eq!(snapshot(&mut conn).unwrap()["workflow"]["shipments"][0]["tracking"]["FACTORY"],"003333333333");
        fs::write(inbox.join("renamed.xlsx"),&bytes).unwrap();
        let replay=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((replay.files,replay.applied,replay.held),(0,0,0));
        drop(conn);
        let conn=Connection::open(base.0.join("synthetic.sqlite")).unwrap();
        assert_eq!(bando_data_access::notification_store::load(&conn).unwrap(),notices);
    }

    #[test]
    fn scanner_processes_more_than_eight_ready_files_in_one_pass(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        for n in 0..9 {
            fs::write(inbox.join(format!("reply-{n}.xlsx")),reply_bytes("001234567890",4000+n)).unwrap();
        }
        let result=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(result.error.is_none(),"{:?}",result.error);
        assert_eq!((result.files,result.applied,result.held),(9,9,0));
    }

    #[test]
    fn factory_binary_scan_persists_exact_waybill_freight_and_audit_across_restart(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        let before=snapshot(&mut conn).unwrap();
        let bytes=reply_bytes("001234567890",4000);
        let original=inbox.join("reply.xlsx");
        fs::write(&original,&bytes).unwrap();
        let result=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(result.error.is_none(),"{:?}",result.error);
        assert_eq!((result.files,result.applied,result.held),(1,1,0));
        drop(conn);
        let mut conn=Connection::open(base.0.join("synthetic.sqlite")).unwrap();
        let stored=snapshot(&mut conn).unwrap();
        assert_eq!(stored["revision"],8);
        let ship=&stored["workflow"]["shipments"][0];
        assert_eq!(ship["tracking"]["FACTORY"],"001234567890");
        assert_eq!(ship["actualFreight"]["FACTORY"],4000);
        assert_eq!(ship["charges"]["FACTORY"],3000);
        assert_eq!(stored["orders"],before["orders"]);
        assert_eq!(stored["workflow"]["queue"],before["workflow"]["queue"]);
        assert_eq!(stored["workflow"]["payments"],before["workflow"]["payments"]);
        assert_eq!(stored["workflow"]["confirmations"],before["workflow"]["confirmations"]);
        let events=stored["workflow"]["events"].as_array().unwrap();
        assert_eq!(events.len(),2);
        assert_eq!(events[0]["action"],"실제 출고 운임 입력");
        assert_eq!(events[1]["action"],"공장 회신 반영");
        assert_eq!(events[1]["after"]["fileId"],id(&bytes));
        let replies=stored["factoryReplies"].as_array().unwrap();
        assert_eq!(replies.len(),1);
        assert_eq!(replies[0]["id"],id(&bytes));
        assert_eq!(replies[0]["status"],"APPLIED");
        assert_eq!(fs::read(replies[0]["archivedPath"].as_str().unwrap()).unwrap(),bytes);
        assert_eq!(fs::read(&original).unwrap(),bytes);
        // Both a new file name and a fresh in-memory watcher must still
        // consult durable content identity rather than repeat the write.
        fs::write(inbox.join("renamed.xlsx"),&bytes).unwrap();
        let replay=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(replay.error.is_none(),"{:?}",replay.error);
        assert_eq!((replay.files,replay.applied,replay.held),(0,0,0));
        assert_eq!(snapshot(&mut conn).unwrap(),stored);
    }

    // Run only as a single explicitly selected Release test process. All
    // business and archive paths are beneath a fresh synthetic APPDATA root.
    #[cfg(all(windows,not(debug_assertions)))]
    #[test]
    #[ignore = "isolated Windows Release acceptance; run alone"]
    fn isolated_release_excel_service_roundtrip(){
        use calamine::{Data,Reader,Xlsx};
        assert!(std::env::var_os("BANDO_ENV14_RELEASE_EXE").is_some(),
            "explicit Release acceptance context required");
        let base=Temp::new();
        let (conn,inbox)=synthetic_db_with_export(&base.0,true);
        drop(conn);
        let roaming=base.0.join("Roaming");
        let local=base.0.join("Local");
        let config:Value=serde_json::from_str(include_str!("../../src-tauri/tauri.conf.json")).unwrap();
        let identifier=config["identifier"].as_str().unwrap();
        assert!(!identifier.is_empty()&&!identifier.contains('/')&&!identifier.contains('\\'));
        let db=roaming.join(identifier).join("bando-hub-v001.sqlite");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        fs::create_dir_all(&local).unwrap();
        fs::rename(base.0.join("synthetic.sqlite"),&db).unwrap();
        for (name,_) in std::env::vars_os(){
            let key=name.to_string_lossy().to_ascii_uppercase();
            if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_")||key.starts_with("BANDO_OCR_"){
                std::env::remove_var(name);
            }
        }
        std::env::set_var("APPDATA",&roaming);
        std::env::set_var("LOCALAPPDATA",&local);
        assert_eq!(business_state::bind_existing_tauri_database().unwrap(),Some(db.canonicalize().unwrap()));
        assert!(!business_state::test_launch());
        let g=crate::gateway::from_environment().unwrap();
        assert!(g.excel_write_enabled());
        let initial=business_state::load().unwrap();
        let ids=vec!["q1".to_owned()];
        let saved=g.export_excel("FACTORY",&ids).unwrap();
        assert_eq!(saved["count"],1);
        assert_eq!(saved["origin"],"FACTORY");
        let exported=PathBuf::from(saved["savedPath"].as_str().unwrap());
        assert!(exported.canonicalize().unwrap().starts_with(base.0.join("excel").canonicalize().unwrap()));
        let original=fs::read(&exported).unwrap();
        let mut book=Xlsx::new(std::io::Cursor::new(&original)).unwrap();
        let sheet=book.worksheet_range("로젠택배").unwrap();
        assert_eq!((sheet.width(),sheet.height()),(16,2));
        assert_eq!(sheet.get_value((1,0)),Some(&Data::String("합성 수취인".into())));
        assert_eq!(sheet.get_value((1,3)),Some(&Data::String("010-0000-0000".into())));
        assert_eq!(sheet.get_value((1,7)),Some(&Data::String("010".into())));
        let persisted=business_state::load().unwrap();
        assert_eq!(persisted,saved["state"]);
        assert_eq!(persisted["revision"],8);
        assert_eq!(persisted["workflow"]["queue"][0]["status"],"EXPORTED");
        assert_eq!(persisted["exports"].as_array().unwrap().len(),1);
        let backups=crate::settings_store::data("backups",None).unwrap();
        let entries=backups.as_array().unwrap();
        assert_eq!(entries.len(),1);
        let backup_path=PathBuf::from(entries[0].as_str().unwrap());
        assert!(backup_path.canonicalize().unwrap().starts_with(base.0.canonicalize().unwrap()));
        let backup=bando_data_access::backup_service::read_backup(&backup_path).unwrap();
        assert_eq!(bando_data_access::read_v2_snapshot(&backup).unwrap(),initial);
        drop(backup);
        println!("ENV14-EXCEL: gateway export, original XLSX, backup and history persisted");

        // Drive the real guarded inbox scan using a returned copy of the
        // actual export row. Scheduler is disabled in test builds only.
        let mut reply=rust_xlsxwriter::Workbook::new();
        let dest=reply.add_worksheet();
        for r in 0..2_u32{for c in 0..16_u32{
            match sheet.get_value((r,c)){
                Some(Data::String(value))=>{dest.write_string(r,c as u16,value).unwrap();},
                None|Some(Data::Empty)=>{},
                value=>panic!("unexpected export cell {r}/{c}: {value:?}"),
            }
        }}
        dest.write_string(0,16,"운송장번호").unwrap();
        dest.write_number(1,6,4000.).unwrap();
        dest.write_string(1,16,"001234567890").unwrap();
        let bytes=reply.save_to_buffer().unwrap();
        fs::write(inbox.join("returned-export.xlsx"),&bytes).unwrap();
        let mut cache=Scan::default();
        let first=scan(&mut cache).unwrap();
        assert_eq!(first.files,0);
        assert!(first.error.is_none(),"{:?}",first.error);
        let applied=scan(&mut cache).unwrap();
        assert!(applied.error.is_none(),"{:?}",applied.error);
        assert_eq!((applied.files,applied.applied,applied.held),(1,1,0));
        let stored=business_state::load().unwrap();
        assert_eq!(stored["revision"],9);
        let ship=&stored["workflow"]["shipments"][0];
        assert_eq!(ship["tracking"]["FACTORY"],"001234567890");
        assert_eq!(ship["charges"]["FACTORY"],3000);
        assert_eq!(ship["actualFreight"]["FACTORY"],4000);
        for field in ["orders","exports"]{assert_eq!(stored[field],persisted[field]);}
        for field in ["payments","confirmations","queue"]{assert_eq!(stored["workflow"][field],persisted["workflow"][field]);}
        assert_eq!(fs::read(stored["factoryReplies"][0]["archivedPath"].as_str().unwrap()).unwrap(),bytes);
        let history=rules::execute("list_order_history",json!({"state":stored,"query":"","date":"2026-11-13"})).unwrap();
        assert_eq!(history[0]["status"],"공장 회신 완료");
        let settlement=crate::gateway::output::execute("prepare_settlement",json!({"state":stored,"date":"2026-11-13","historyRows":history})).unwrap();
        assert_eq!(settlement["paidCash"],13000);
        assert_eq!(settlement["shippingKnown"],3000);
        assert_eq!(settlement["actualFreightKnown"],4000);
        let (mut conn,db_base)=open_db().unwrap();
        let jobs=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap();
        assert_eq!(jobs.len(),2);
        for job in &jobs{
            crate::excel_aggregate::publish(&mut conn,job,&db_base).unwrap();
            let mut output=Xlsx::new(std::io::Cursor::new(fs::read(&job.path).unwrap())).unwrap();
            let range=output.worksheet_range("로젠택배").unwrap();
            if job.origin=="REPLY"{
                assert_eq!(range.get_value((1,16)),Some(&Data::String("001234567890".into())));
                assert_eq!(range.get_value((1,6)),Some(&Data::String("4000".into())));
            }else{
                assert_eq!(job.origin,"FACTORY");
                for r in 0..2_u32{for c in 0..16_u32{
                    assert_eq!(range.get_value((r,c)).unwrap_or(&Data::Empty),sheet.get_value((r,c)).unwrap_or(&Data::Empty));
                }}
            }
        }
        drop(conn);
        fs::write(inbox.join("duplicate.xlsx"),&bytes).unwrap();
        let mut replay=Scan::default();
        let first=scan(&mut replay).unwrap();
        assert_eq!(first.files,0);
        let again=scan(&mut replay).unwrap();
        assert!(again.error.is_none(),"{:?}",again.error);
        assert_eq!((again.files,again.applied,again.held),(0,0,0));
        assert_eq!(business_state::load().unwrap(),stored);
        assert_eq!(fs::read(&exported).unwrap(),original);
        println!("ENV14-EXCEL: guarded inbox, aggregate, history, settlement and duplicate replay verified");
    }

    #[test]
    fn exported_xlsx_to_factory_inbox_and_settlement_roundtrip(){
        use calamine::{Data,Reader,Xlsx};
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db_with_export(&base.0,true);
        let initial=snapshot(&mut conn).unwrap();
        let output=crate::gateway::output::execute;
        let preview=output("prepare_factory_export",json!({"state":initial,"ids":["q1"]})).unwrap();
        let archive=base.0.join("excel").canonicalize().unwrap();
        let exported=excel_service::save_factory_test_export(&archive,&preview).unwrap();
        assert!(exported.is_file());
        let original=fs::read(&exported).unwrap();
        let mut book=Xlsx::new(std::io::Cursor::new(&original)).unwrap();
        let sheet=book.worksheet_range("로젠택배").unwrap();
        assert_eq!(sheet.width(),16);
        assert_eq!(sheet.height(),2);
        assert_eq!(sheet.get_value((1,7)),Some(&Data::String("010".into())));
        assert_eq!(sheet.get_value((1,3)),Some(&Data::String("010-0000-0000".into())));
        let finalized=output("finalize_export",json!({"state":initial,"preview":preview,
            "origin":"FACTORY","savedPath":exported.to_string_lossy(),
            "now":"2026-11-13T09:00:00Z","exportId":"export-roundtrip","eventId":"export-event"})).unwrap();
        let (day,target)=bando_data_access::excel_aggregate_jobs::export_target(&exported,"FACTORY").unwrap();
        bando_data_access::excel_aggregate_jobs::initialize(&conn).unwrap();
        conn.execute_batch("CREATE TRIGGER reject_aggregate BEFORE INSERT ON excel_aggregate_jobs
            BEGIN SELECT RAISE(ABORT,'synthetic aggregate reservation failure'); END;").unwrap();
        assert!(bando_data_access::write_v2_export_with_aggregate(&mut conn,finalized["next"].clone(),7,&day,"FACTORY",target.to_str().unwrap()).is_err());
        assert_eq!(snapshot(&mut conn).unwrap(),initial);
        assert!(bando_data_access::excel_aggregate_jobs::jobs(&conn,0,true).unwrap().is_empty());
        assert_eq!(fs::read(&exported).unwrap(),original);
        conn.execute_batch("DROP TRIGGER reject_aggregate").unwrap();
        let saved=bando_data_access::write_v2_export_with_aggregate(&mut conn,finalized["next"].clone(),7,&day,"FACTORY",target.to_str().unwrap()).unwrap();
        assert_eq!(saved["workflow"]["queue"][0]["status"],"EXPORTED");
        assert_eq!(saved["revision"],8);
        let job=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().remove(0);
        crate::excel_aggregate::publish(&mut conn,&job,&base.0).unwrap();
        let mut aggregate=Xlsx::new(std::io::Cursor::new(fs::read(&target).unwrap())).unwrap();
        let aggregate_sheet=aggregate.worksheet_range("로젠택배").unwrap();
        for r in 0..2_u32{for c in 0..16_u32{
            assert_eq!(aggregate_sheet.get_value((r,c)).unwrap_or(&Data::Empty),
                sheet.get_value((r,c)).unwrap_or(&Data::Empty));
        }}
        assert_eq!(fs::read(&exported).unwrap(),original);

        // Simulate a factory returning the actual exported row with G and Q filled.
        let mut reply=rust_xlsxwriter::Workbook::new();
        let dest=reply.add_worksheet();
        for r in 0..2_u32 {
            for c in 0..16_u32 {
                match sheet.get_value((r,c)){
                    Some(Data::String(value))=>{dest.write_string(r,c as u16,value).unwrap();},
                    None|Some(Data::Empty)=>{},
                    value=>panic!("unexpected non-text export cell {r}/{c}: {value:?}"),
                }
            }
        }
        dest.write_string(0,16,"운송장번호").unwrap();
        dest.write_number(1,6,4000.).unwrap();
        dest.write_string(1,16,"001234567890").unwrap();
        let bytes=reply.save_to_buffer().unwrap();
        fs::write(inbox.join("returned-export.xlsx"),&bytes).unwrap();
        let result=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(result.error.is_none(),"{:?}",result.error);
        assert_eq!((result.files,result.applied,result.held),(1,1,0));
        drop(conn);
        let mut conn=Connection::open(base.0.join("synthetic.sqlite")).unwrap();
        let stored=snapshot(&mut conn).unwrap();
        assert_eq!(stored["revision"],9);
        let job=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().remove(0);
        assert_eq!(job.origin,"REPLY");
        crate::excel_aggregate::publish(&mut conn,&job,&base.0).unwrap();
        let mut aggregate=Xlsx::new(std::io::Cursor::new(fs::read(&job.path).unwrap())).unwrap();
        let aggregate_sheet=aggregate.worksheet_range("로젠택배").unwrap();
        assert_eq!(aggregate_sheet.get_value((1,16)),Some(&Data::String("001234567890".into())));
        assert_eq!(aggregate_sheet.get_value((1,6)),Some(&Data::String("4000".into())));
        let ship=&stored["workflow"]["shipments"][0];
        assert_eq!(ship["id"],"s1");
        assert_eq!(ship["tracking"]["FACTORY"],"001234567890");
        assert_eq!(ship["charges"]["FACTORY"],3000);
        assert_eq!(ship["actualFreight"]["FACTORY"],4000);
        for field in ["orders","exports"]{
            assert_eq!(stored[field],saved[field]);
        }
        for field in ["payments","confirmations","queue"]{
            assert_eq!(stored["workflow"][field],saved["workflow"][field]);
        }
        let history=rules::execute("list_order_history",json!({"state":stored,"query":"","date":"2026-11-13"})).unwrap();
        assert_eq!(history[0]["shipmentIds"],json!(["s1"]));
        assert_eq!(history[0]["status"],"공장 회신 완료");
        let settlement=output("prepare_settlement",json!({"state":stored,"date":"2026-11-13","historyRows":history})).unwrap();
        assert_eq!(settlement["billedKnown"],13000);
        assert_eq!(settlement["paidCash"],13000);
        assert_eq!(settlement["shippingKnown"],3000);
        assert_eq!(settlement["actualFreightKnown"],4000);
        assert_eq!(settlement["freightUnknown"],0);
        assert_eq!(fs::read(&exported).unwrap(),original);
        assert_eq!(fs::read(stored["factoryReplies"][0]["archivedPath"].as_str().unwrap()).unwrap(),bytes);
        fs::write(inbox.join("duplicate.xlsx"),&bytes).unwrap();
        let replay=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(replay.error.is_none(),"{:?}",replay.error);
        assert_eq!((replay.files,replay.applied,replay.held),(0,0,0));
        assert_eq!(snapshot(&mut conn).unwrap(),stored);
    }

    #[test]
    fn scoped_factory_reply_matches_full_result_and_checks_unrelated_waybills(){
        let base=Temp::new();
        let (mut conn,_)=synthetic_db(&base.0);
        let mut initial=snapshot(&mut conn).unwrap();
        for (n,name,tracking) in [(2,"두번째 수취인",""),(3,"다른 수취인","001234567890")]{
            let mut recipient=initial["orders"][0]["recipients"][0].clone();
            recipient["id"]=json!(format!("r{n}"));
            recipient["name"]=json!(name);
            recipient["items"][0]["id"]=json!(format!("i{n}"));
            initial["orders"].as_array_mut().unwrap().push(json!({
                "id":format!("o{n}"),"clientId":"c1","recipients":[recipient.clone()]
            }));
            initial["workflow"]["shipments"].as_array_mut().unwrap().push(json!({
                "id":format!("s{n}"),"orderId":format!("o{n}"),"recipientId":format!("r{n}"),
                "charges":{"FACTORY":3000},"actualFreight":{},"tracking":{"FACTORY":tracking}
            }));
            initial["workflow"]["queue"].as_array_mut().unwrap().push(json!({
                "id":format!("q{n}"),"shipmentId":format!("s{n}"),
                "origin":"FACTORY","status":"EXPORTED","snapshot":{"recipient":recipient}
            }));
        }
        let tx=conn.transaction().unwrap();
        bando_data_access::store_v2_relational(&tx,&initial).unwrap();
        let mut envelope=initial.clone();
        for key in ["products","clients","orders"]{envelope.as_object_mut().unwrap().remove(key);}
        tx.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
        tx.commit().unwrap();
        let initial=snapshot(&mut conn).unwrap();
        let bytes=reply_bytes("001234567890",4000);
        let mut source=native_workbooks::read_factory_reply("reply.xlsx",&bytes).unwrap();
        let mut second=source["sourceRows"][0].clone();
        second["row"]=json!(3);
        second["name"]=json!("두번째 수취인");
        second["tracking"]=json!("009876543210");
        source["sourceRows"].as_array_mut().unwrap().push(second);
        source["sourceRowCount"]=json!(2);
        source["businessDate"]=json!("2026-11-25");
        source["at"]=json!("2026-11-25T01:00:00Z");
        source["freightAt"]=source["at"].clone();
        source["actor"]=json!("합성 작업자");
        source["freightEventIds"]=json!(["f1","f2"]);
        source["replyEventIds"]=json!(["e1","e2"]);
        let mut expected=rules::import_automatic_factory_reply(&initial,&source).unwrap();
        expected["next"]["revision"]=json!(8);
        expected["next"]["factoryReplies"][0]["archivedPath"]=json!("synthetic.xlsx");
        let result=bando_data_access::update_v2_factory_reply_snapshot(&mut conn,7,&source,|scope|{
            let orders=scope["orders"].as_array().unwrap();
            assert_eq!(orders.iter().map(|o|o["id"].as_str().unwrap()).collect::<Vec<_>>(),vec!["o1","o2"]);
            assert!(scope.get("products").is_none());
            assert!(scope.get("clients").is_none());
            assert_eq!(scope["workflow"]["shipments"].as_array().unwrap().len(),3);
            assert_eq!(scope["workflow"]["payments"],initial["workflow"]["payments"]);
            Ok("synthetic.xlsx".to_owned())
        }).unwrap();
        assert_eq!(result,expected);
        assert_eq!(result["applied"],1);
        assert_eq!(result["held"],1);
        let notices=bando_data_access::notification_store::load(&conn).unwrap();
        assert!(notices.iter().any(|n|n["issueCode"]=="DUPLICATE_TRACKING"&&n["applied"]==false&&n["read"]==false));
        assert_eq!(result["next"]["workflow"]["shipments"][2],initial["workflow"]["shipments"][2]);
        assert_eq!(snapshot(&mut conn).unwrap(),result["next"]);
        // Only the accepted row of the partially rejected file is eligible.
        // This fixture has no recorded archive binding because it bypasses
        // the inbox; recover_history binds its immutable accepted history.
        let root=base.0.join("excel").canonicalize().unwrap();
        bando_data_access::excel_aggregate_jobs::recover_history(&conn,Some(&root)).unwrap();
        let j=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().remove(0);
        crate::excel_aggregate::publish(&mut conn,&j,&base.0).unwrap();
        use calamine::{Data,Reader,Xlsx};
        let mut book=Xlsx::new(std::io::Cursor::new(fs::read(&j.path).unwrap())).unwrap();
        let range=book.worksheet_range("로젠택배").unwrap();
        assert_eq!(range.end().unwrap().0,1);
        assert_eq!(range.get_value((1,16)),Some(&Data::String("009876543210".into())));
    }

    #[test]
    fn duplicate_metadata_does_not_hydrate_relational_order_tables(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        let bytes=reply_bytes("001234567890",4000);
        fs::write(inbox.join("reply.xlsx"),&bytes).unwrap();
        let imported=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((imported.files,imported.applied),(1,1));
        assert!(imported.error.is_none(),"{:?}",imported.error);
        assert_eq!(import_metadata(&conn,&id(&bytes)).unwrap(),(8,true));
        // A missing relational table would make a full hydration fail.
        // A duplicate is nevertheless recognized from the envelope alone.
        conn.execute_batch("DROP TABLE core_items;").unwrap();
        assert!(snapshot(&mut conn).is_err());
        let replay=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(replay.error.is_none(),"{:?}",replay.error);
        assert_eq!((replay.files,replay.applied,replay.held),(0,0,0));
        assert_eq!(import_metadata(&conn,&id(&bytes)).unwrap(),(8,true));
    }

    #[test]
    fn durable_duplicate_is_skipped_before_binary_parser(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        // Deliberately synthetic history entry: these bytes cannot be decoded.
        // A known content ID must bypass the parser, while unknown malformed
        // bytes must still be reported by the real scanner.
        let known=b"synthetic registered non-XLSX bytes";
        let unknown=b"synthetic unregistered non-XLSX bytes";
        assert!(native_workbooks::read_factory_reply("known.xlsx",known).is_err());
        let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let mut envelope:Value=serde_json::from_str(&raw).unwrap();
        envelope["factoryReplies"]=json!([{"id":id(known),"status":"APPLIED","rows":[]}]);
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[envelope.to_string()]).unwrap();
        fs::write(inbox.join("renamed-known.xlsx"),known).unwrap();
        let mut cache=Scan::default();
        let skipped=scan_ready(&mut cache,&mut conn,&base.0);
        assert_eq!((skipped.files,skipped.applied,skipped.held),(0,0,0));
        assert!(skipped.error.is_none(),"{:?}",skipped.error);
        assert_eq!(import_metadata(&conn,&id(known)).unwrap(),(7,true));
        fs::write(inbox.join("unknown.xlsx"),unknown).unwrap();
        let invalid=scan_ready(&mut cache,&mut conn,&base.0);
        assert_eq!(invalid.files,0);
        assert!(invalid.error.as_deref().is_some_and(|e|e.contains("회신 파일 검토 필요")));
        assert_eq!(import_metadata(&conn,&id(unknown)).unwrap(),(7,false));
        let after:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&after).unwrap(),envelope);
    }

    #[test]
    fn stale_factory_revision_retries_without_failure_notification(){
        let base=Temp::new();
        let (mut conn,_inbox)=synthetic_db(&base.0);
        let inbox=configured(&conn).unwrap().unwrap();
        let bytes=reply_bytes("001234567890",4000);
        let path=inbox.join("reply.xlsx");
        fs::write(&path,&bytes).unwrap();
        let source=native_workbooks::read_factory_reply("reply.xlsx",&bytes).unwrap();
        let result=import_with_retry(&mut conn,&base.0,&inbox,&path,&bytes,
            stamp(&path).unwrap(),6,source).unwrap().unwrap();
        assert_eq!(result["applied"],1);
        assert_eq!(snapshot(&mut conn).unwrap()["revision"],8);
        assert!(bando_data_access::notification_store::load(&conn).unwrap().is_empty());
    }

    #[test]
    fn busy_writer_defers_factory_reply_without_failure_notification(){
        let base=Temp::new();
        let (mut conn,_inbox)=synthetic_db(&base.0);
        let inbox=configured(&conn).unwrap().unwrap();
        let bytes=reply_bytes("001234567890",4000);
        let path=inbox.join("reply.xlsx");
        fs::write(&path,&bytes).unwrap();
        conn.busy_timeout(Duration::ZERO).unwrap();
        let blocker=Connection::open(base.0.join("synthetic.sqlite")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let source=native_workbooks::read_factory_reply("reply.xlsx",&bytes).unwrap();
        let result=import_with_retry(&mut conn,&base.0,&inbox,&path,&bytes,
            stamp(&path).unwrap(),7,source).unwrap();
        assert!(result.is_none());
        blocker.execute_batch("ROLLBACK;").unwrap();
        assert_eq!(snapshot(&mut conn).unwrap()["revision"],7);
        assert!(bando_data_access::notification_store::load(&conn).unwrap().is_empty());
        let retry=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((retry.files,retry.applied,retry.held),(1,1,0));
        assert!(retry.error.is_none(),"{:?}",retry.error);
        assert!(bando_data_access::notification_store::load(&conn).unwrap().is_empty());
    }

    #[test]
    fn factory_binary_failed_sqlite_write_preserves_before_image_and_can_retry(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        let before=snapshot(&mut conn).unwrap();
        let bytes=reply_bytes("001234567890",4000);
        fs::write(inbox.join("reply.xlsx"),&bytes).unwrap();
        conn.execute_batch("CREATE TRIGGER reject_reply BEFORE UPDATE ON app_state
            BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END;").unwrap();
        let mut cache=Scan::default();
        let failed=scan_ready(&mut cache,&mut conn,&base.0);
        assert_eq!(failed.files,0);
        assert!(failed.error.is_some());
        assert_eq!(snapshot(&mut conn).unwrap(),before);
        // Source preservation is intentionally outside the DB transaction.
        assert_eq!(fs::read_dir(base.0.join("factory-replies")).unwrap().count(),1);
        conn.execute_batch("DROP TRIGGER reject_reply;").unwrap();
        let retry=scan_with_db(&mut cache,&mut conn,&base.0).unwrap();
        assert!(retry.error.is_none(),"{:?}",retry.error);
        assert_eq!((retry.files,retry.applied,retry.held),(1,1,0));
        assert_eq!(snapshot(&mut conn).unwrap()["revision"],8);
        assert_eq!(fs::read_dir(base.0.join("factory-replies")).unwrap().count(),1);
    }

    #[test]
    fn ten_real_replies_publish_only_latest_and_replays_do_not_change_customer_payment(){
        use calamine::{Data,Reader,Xlsx};
        let base=Temp::new();let (mut conn,inbox)=synthetic_db(&base.0);
        let initial=snapshot(&mut conn).unwrap();let mut cache=Scan::default();
        let mut originals=Vec::new();
        for n in 1..=10{
            let tracking=format!("{n:012}");
            let bytes=reply_bytes(&tracking,3000+n);
            let path=inbox.join(format!("reply-{n:02}.xlsx"));
            fs::write(&path,&bytes).unwrap();originals.push((path,bytes));
            let out=scan_ready(&mut cache,&mut conn,&base.0);
            assert_eq!((out.files,out.applied,out.held),(1,1,0),"{:?}",out.error);
            assert!(out.error.is_none());
        }
        let jobs=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap();
        assert_eq!(jobs.len(),1);assert_eq!(jobs[0].origin,"REPLY");
        crate::excel_aggregate::publish(&mut conn,&jobs[0],&base.0).unwrap();
        let mut book=Xlsx::new(std::io::Cursor::new(fs::read(&jobs[0].path).unwrap())).unwrap();
        let rows=book.worksheet_range("로젠택배").unwrap();
        assert_eq!(rows.end().unwrap().0,1);
        assert_eq!(rows.get_value((1,16)),Some(&Data::String("000000000010".into())));
        let current=snapshot(&mut conn).unwrap();
        assert_eq!(current["workflow"]["shipments"][0]["tracking"]["FACTORY"],"000000000010");
        assert_eq!(current["workflow"]["payments"],initial["workflow"]["payments"]);
        assert_eq!(current["workflow"]["confirmations"],initial["workflow"]["confirmations"]);
        assert_eq!(current["orders"],initial["orders"]);
        for (path,bytes) in &originals{assert_eq!(&fs::read(path).unwrap(),bytes);}
        fs::write(inbox.join("old-renamed.xlsx"),&originals[0].1).unwrap();
        let out=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!(out.files,0);assert_eq!(snapshot(&mut conn).unwrap(),current);
        assert!(bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().is_empty());
    }
    #[test]
    fn same_filename_with_new_bytes_updates_and_invalid_reply_never_enters_aggregate(){
        use calamine::{Data,Reader,Xlsx};
        let base=Temp::new();let (mut conn,inbox)=synthetic_db(&base.0);
        let path=inbox.join("reply.xlsx");
        let first=reply_bytes("001234567890",3000);
        fs::write(&path,&first).unwrap();
        assert_eq!(scan_ready(&mut Scan::default(),&mut conn,&base.0).applied,1);
        let second=reply_bytes("009876543210",4000);fs::write(&path,&second).unwrap();
        assert_eq!(scan_ready(&mut Scan::default(),&mut conn,&base.0).applied,1);
        let mut book=rust_xlsxwriter::Workbook::new();let sheet=book.add_worksheet();
        sheet.write_string(0,0,"수하인명").unwrap();sheet.write_string(0,16,"운송장번호").unwrap();
        sheet.write_string(1,0,"잘못된 수하인").unwrap();sheet.write_string(1,16,"001111111111").unwrap();
        sheet.write_number(1,6,5000.).unwrap();
        fs::write(&path,book.save_to_buffer().unwrap()).unwrap();
        let held=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((held.applied,held.held),(0,1));
        let notices=bando_data_access::notification_store::load(&conn).unwrap();
        assert!(notices.iter().any(|n|n["issueCode"]=="NO_MATCH"&&n["applied"]==false&&n["read"]==false));
        // A later blank Q cell must not replace the already accepted tracking.
        fs::write(&path,reply_bytes("",6000)).unwrap();
        let blank=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((blank.applied,blank.held),(0,1));
        let notices=bando_data_access::notification_store::load(&conn).unwrap();
        assert!(notices.iter().any(|n|n["issueCode"]=="INVALID_TRACKING"&&n["applied"]==false&&n["read"]==false));
        let j=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().remove(0);
        crate::excel_aggregate::publish(&mut conn,&j,&base.0).unwrap();
        let mut book=Xlsx::new(std::io::Cursor::new(fs::read(&j.path).unwrap())).unwrap();
        let rows=book.worksheet_range("로젠택배").unwrap();
        assert_eq!(rows.end().unwrap().0,1);
        assert_eq!(rows.get_value((1,16)),Some(&Data::String("009876543210".into())));
        assert_eq!(snapshot(&mut conn).unwrap()["workflow"]["shipments"][0]["tracking"]["FACTORY"],"009876543210");
    }
    #[test]
    fn reply_commit_is_not_reverted_when_aggregate_path_is_unavailable(){
        let base=Temp::new();let (mut conn,inbox)=synthetic_db(&base.0);
        let before=snapshot(&mut conn).unwrap();
        let bytes=reply_bytes("001234567890",4000);
        fs::write(inbox.join("reply.xlsx"),&bytes).unwrap();
        let out=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert_eq!((out.files,out.applied),(1,1));
        let j=bando_data_access::excel_aggregate_jobs::jobs(&conn,0,false).unwrap().remove(0);
        let root=base.0.join("excel");let offline=base.0.join("offline");
        fs::rename(&root,&offline).unwrap();
        let result=crate::excel_aggregate::publish(&mut conn,&j,&base.0);
        fs::rename(&offline,&root).unwrap();assert!(result.is_err());
        let after=snapshot(&mut conn).unwrap();
        assert_eq!(after["workflow"]["shipments"][0]["tracking"]["FACTORY"],"001234567890");
        assert_eq!(after["workflow"]["payments"],before["workflow"]["payments"]);
        crate::excel_aggregate::publish(&mut conn,&j,&base.0).unwrap();
        assert_eq!(snapshot(&mut conn).unwrap(),after);
    }
    #[test]
    fn automatic_factory_correction_updates_only_cost_and_preserves_paid_amounts_and_history(){
        let base=Temp::new();
        let (mut conn,inbox)=synthetic_db(&base.0);
        let initial=snapshot(&mut conn).unwrap();
        let first=reply_bytes("001234567890",4000);
        let correction=reply_bytes("009876543210",5500);
        fs::write(inbox.join("first.xlsx"),&first).unwrap();
        let mut cache=Scan::default();
        let imported=scan_ready(&mut cache,&mut conn,&base.0);
        assert!(imported.error.is_none(),"{:?}",imported.error);
        assert_eq!((imported.files,imported.applied,imported.held),(1,1,0));
        let before=snapshot(&mut conn).unwrap();
        fs::write(inbox.join("corrected.xlsx"),&correction).unwrap();
        let updated=scan_ready(&mut cache,&mut conn,&base.0);
        assert!(updated.error.is_none(),"{:?}",updated.error);
        assert_eq!((updated.files,updated.applied,updated.held),(1,1,0));
        drop(conn);
        let mut conn=Connection::open(base.0.join("synthetic.sqlite")).unwrap();
        let after=snapshot(&mut conn).unwrap();
        assert_eq!(after["revision"].as_u64().unwrap(),before["revision"].as_u64().unwrap()+1);
        let ship=&after["workflow"]["shipments"][0];
        assert_eq!(ship["actualFreight"]["FACTORY"],5500);
        assert_eq!(ship["tracking"]["FACTORY"],"009876543210");
        assert_eq!(ship["charges"]["FACTORY"],3000);
        for key in ["payments","confirmations","queue"]{
            assert_eq!(after["workflow"][key],initial["workflow"][key],"{key}");
        }
        assert_eq!(after["orders"],initial["orders"]);
        let replies=after["factoryReplies"].as_array().unwrap();
        assert_eq!(replies.len(),2);
        assert_eq!(replies[0],before["factoryReplies"][0]);
        assert_eq!(replies[1]["status"],"APPLIED");
        assert_eq!(replies[1]["rows"][0]["shipmentId"],"s1");
        let events=after["workflow"]["events"].as_array().unwrap();
        assert_eq!(events.len(),4);
        assert_eq!(events[2]["before"],4000);
        assert_eq!(events[2]["after"]["amount"],5500);
        assert_eq!(events[3]["action"],"공장 송장 / 운임 정정");
        assert_eq!(fs::read(replies[1]["archivedPath"].as_str().unwrap()).unwrap(),correction);
        let repeated=scan_ready(&mut Scan::default(),&mut conn,&base.0);
        assert!(repeated.error.is_none(),"{:?}",repeated.error);
        assert_eq!(repeated.files,0);
        assert_eq!(snapshot(&mut conn).unwrap(),after);
    }
}
