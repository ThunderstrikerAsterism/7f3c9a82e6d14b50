//! Derived daily workbook publisher. The SQLite reservation is authoritative.
use bando_data_access::excel_aggregate_jobs as jobs;
use calamine::{Data,Reader,Xlsx};
use chrono::Utc;
use rusqlite::{Connection,TransactionBehavior};
use rust_xlsxwriter::{Format,Workbook};
use sha2::{Digest,Sha256};
use std::{collections::HashMap,fs,io::{Cursor,Read,Write},path::{Path,PathBuf},sync::{OnceLock,mpsc::{self,SyncSender,Receiver,RecvTimeoutError},atomic::{AtomicBool,Ordering}},time::Duration};
#[cfg(test)]
use std::time::Instant;
use uuid::Uuid;

fn err(e:impl std::fmt::Display)->String{e.to_string()}
// No idle reconciliation timer. Reconcile once at startup, or after
// an explicit archive configuration change / successful database restore.
const WORKER_ERROR_RETRY:Duration=Duration::from_secs(60);
static WORKER:OnceLock<Option<SyncSender<()>>>=OnceLock::new();
static RECONCILE_REQUESTED:AtomicBool=AtomicBool::new(false);
static LICENSE_RECONCILE_DEFERRED:AtomicBool=AtomicBool::new(false);

fn encode(rows:&[Vec<String>],reply:bool)->Result<Vec<u8>,String>{
    let columns=if reply{17}else{16};
    let mut book=Workbook::new();let sheet=book.add_worksheet();
    sheet.set_name("로젠택배").map_err(err)?;
    let header=Format::new().set_bold();
    for col in 0..columns{
        let title=crate::excel_service::HEADERS.get(col).copied().unwrap_or("운송장번호");
        let width=crate::excel_service::WIDTHS.get(col).copied().unwrap_or(22.);
        sheet.write_string_with_format(0,col as u16,title,&header).map_err(err)?;
        sheet.set_column_width(col as u16,width).map_err(err)?;
    }
    for (i,row) in rows.iter().enumerate(){
        if row.len()!=columns{return Err("취합 열 수 오류".into())}
        let n=u32::try_from(i+1).map_err(err)?;
        for (c,value) in row.iter().enumerate(){sheet.write_string(n,c as u16,value).map_err(err)?;}
    }
    sheet.set_freeze_panes(1,0).map_err(err)?;
    sheet.autofilter(0,0,u32::try_from(rows.len()).map_err(err)?,(columns-1) as u16).map_err(err)?;
    let bytes=book.save_to_buffer().map_err(err)?;
    // Validate actual serialized cell values, including all leading zeros.
    let mut check=Xlsx::new(Cursor::new(bytes.as_slice())).map_err(err)?;
    let range=check.worksheet_range("로젠택배").map_err(err)?;
    if range.end().map(|(r,_)|r as usize)!=Some(rows.len()){return Err("취합 Excel 행 수 불일치".into())}
    for (i,row) in rows.iter().enumerate(){
        for (c,value) in row.iter().enumerate(){
            match range.get_value(((i+1) as u32,c as u32)).unwrap_or(&Data::Empty){
                Data::String(s) if s==value=>{},
                Data::Empty if value.is_empty()=>{},
                _=>return Err("취합 Excel 기록값 불일치".into()),
            }
        }
    }
    Ok(bytes)
}
fn file_hash(path:&Path)->Result<String,String>{
    let mut f=fs::File::open(path).map_err(err)?;
    let mut h=Sha256::new();let mut buffer=[0u8;65536];
    loop{let n=f.read(&mut buffer).map_err(err)?;if n==0{break}h.update(&buffer[..n]);}
    Ok(format!("{:x}",h.finalize()))
}
fn checked_target(j:&jobs::Job)->Result<PathBuf,String>{
    let isolated=if crate::business_state::test_launch(){Some(crate::business_state::test_directory("Excel")?)}else{None};
    checked_target_in(j,isolated.as_deref())
}
fn checked_target_in(j:&jobs::Job,isolated:Option<&Path>)->Result<PathBuf,String>{
    let path=Path::new(&j.path);
    let root=path.ancestors().nth(5).ok_or("취합 보관함 경로 오류")?;
    if jobs::target(root,&j.date,&j.origin)?!=path{return Err("취합 파일 경로 오류".into())}
    let actual=root.canonicalize().map_err(err)?;
    if !actual.is_dir(){return Err("취합 보관함 폴더가 없습니다.".into())}
    if isolated.is_some_and(|root|actual!=root){
        return Err("테스트 취합 폴더 격리 위반".into())
    }
    let relative=path.strip_prefix(root).map_err(err)?;
    let mut current=actual;
    let parent=relative.parent().ok_or("취합 상대 경로 오류")?;
    for component in parent.components(){
        match component{std::path::Component::Normal(c)=>current.push(c),_=>return Err("취합 경로 오류".into())}
        match fs::create_dir(&current){
            Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(err(e)),
        }
        if current.canonicalize().map_err(err)?!=current||!current.is_dir(){return Err("취합 경로 리디렉션 금지".into())}
    }
    current.push(path.file_name().ok_or("취합 파일명 오류")?);
    match fs::symlink_metadata(&current){
        Ok(m) if !m.file_type().is_file()=>return Err("취합 경로는 일반 파일이어야 합니다.".into()),
        Ok(_)=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(err(e)),
    }
    Ok(current)
}
// Compare cell content against the frozen output ledger. Never overwrite a
// workbook containing unrelated edits, and allow a retry after earlier rows
// have already been removed. Missing files are not recreated.
fn subsequence(need:&[Vec<String>],have:&[Vec<String>])->bool{
    let mut at=0;
    for row in have{if need.get(at)==Some(row){at+=1;}}
    at==need.len()
}
fn rewrite_individual(target:&Path,job:&jobs::IndividualRewrite)->Result<(),String>{
    let name=job.path.file_name().ok_or("개별 Excel 파일명 오류")?;
    let path=target.with_file_name(name);
    match fs::symlink_metadata(&path){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(()),
        Ok(m) if m.file_type().is_file()&&m.len()<=25*1024*1024=>{},
        Ok(_)=>return Err("개별 Excel 경로 또는 파일 크기 오류".into()),
        Err(e)=>return Err(err(e)),
    }
    let before_hash=file_hash(&path)?;
    let mut book=Xlsx::new(fs::File::open(&path).map_err(err)?).map_err(err)?;
    if book.sheet_names()!=vec!["로젠택배".to_owned()]{return Err("개별 Excel 시트가 변경되어 자동 정리를 중단했습니다.".into())}
    let range=book.worksheet_range("로젠택배").map_err(err)?;
    let Some((last,col))=range.end()else{return Err("개별 Excel 원본 확인 실패".into())};
    if col!=15{return Err("개별 Excel 열이 변경되었습니다.".into())}
    let cell=|r:u32,c:u32|->Result<String,String>{
        match range.get_value((r,c)).unwrap_or(&Data::Empty){
            Data::String(s)=>Ok(s.clone()),Data::Empty=>Ok(String::new()),
            _=>Err("개별 Excel 셀 형식이 변경되었습니다.".into())
        }
    };
    for (c,header) in crate::excel_service::HEADERS.iter().enumerate(){
        if cell(0,c as u32)?!=*header{return Err("개별 Excel 제목이 변경되었습니다.".into())}
    }
    let mut existing=Vec::new();
    for r in 1..=last{existing.push((0..16).map(|c|cell(r,c)).collect::<Result<Vec<_>,_>>()?);}
    if existing==job.kept{return Ok(())}
    if !subsequence(&job.kept,&existing)||!subsequence(&existing,&job.original){
        return Err("개별 Excel의 다른 주문 행 또는 내용이 변경되어 자동 정리를 중단했습니다.".into())
    }
    drop(book);
    let bytes=encode(&job.kept,false)?;
    let dir=path.parent().ok_or("개별 Excel 폴더 오류")?;
    let temp=Temp(dir.join(format!(".bando-aggregate-{}.tmp",Uuid::new_v4())));
    let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&temp.0).map_err(err)?;
    file.write_all(&bytes).and_then(|_|file.sync_all()).map_err(err)?;drop(file);
    if file_hash(&path)?!=before_hash{return Err("개별 Excel 파일이 정리 중 변경되었습니다.".into())}
    fs::rename(&temp.0,&path).map_err(err)?;
    #[cfg(unix)]
    fs::File::open(dir).and_then(|f|f.sync_all()).map_err(err)?;
    Ok(())
}
struct Temp(PathBuf);
impl Drop for Temp{fn drop(&mut self){let _=fs::remove_file(&self.0);}}
type LegacyRows=HashMap<String,HashMap<u64,Vec<String>>>;
fn read_legacy_reply(base:&Path,record:&serde_json::Value,row:&serde_json::Value,cache:&mut LegacyRows)->Result<Vec<String>,String>{
    let id=record["id"].as_str().ok_or("원본 회신 ID 누락")?;
    let digest=id.strip_prefix("factory-reply-").filter(|s|s.len()==64&&s.bytes().all(|c|c.is_ascii_hexdigit()))
        .ok_or("기존 회신 원본 ID를 검증할 수 없습니다.")?;
    if !cache.contains_key(id){
        // Shared internal-original protection and the same 50MB byte
        // boundary as intake; parsing and exact-row lookup remain unchanged.
        let bytes=crate::factory_reply_inbox::read_protected_original(base,digest)?;
        let source=crate::native_workbooks::read_factory_reply("original.xlsx",&bytes)?;
        if source["id"].as_str()!=Some(id){return Err("회신 원본 식별자 불일치".into())}
        let mut index=HashMap::new();
        for row in source["sourceRows"].as_array().ok_or("회신 원본 행 누락")?{
            let number=row["row"].as_u64().ok_or("회신 원본 행 번호 오류")?;
            let v=row["aggregateValues"].as_array().ok_or("회신 원본 열 누락")?;
            let values=v.iter().map(|x|x.as_str().map(str::to_owned).ok_or_else(||"회신 원본 값 오류".to_owned())).collect::<Result<Vec<_>,_>>()?;
            index.entry(number).or_insert(values);
        }
        cache.insert(id.to_owned(),index);
    }
    let number=row["row"].as_u64().ok_or("회신 원본 행 번호 오류")?;
    cache.get(id).and_then(|rows|rows.get(&number)).cloned().ok_or_else(||"회신 원본 행 누락".into())
}
#[cfg(test)]
fn crash_checkpoint(stage:&str){
    if std::env::var("BANDO_AGGREGATE_CRASH_STAGE").ok().as_deref()!=Some(stage){return}
    let root=PathBuf::from(std::env::var_os("BANDO_AGGREGATE_CRASH_ROOT").expect("isolated crash fixture"));
    fs::write(root.join("crash-ready"),stage).expect("write crash checkpoint");
    loop{std::thread::sleep(Duration::from_millis(100));}
}
#[cfg(test)]
pub(crate) fn publish(conn:&mut Connection,requested:&jobs::Job,base:&Path)->Result<(),String>{
    publish_with(conn,requested,base,|_|Ok(()))
}
#[cfg(test)]
fn publish_with<F>(conn:&mut Connection,requested:&jobs::Job,base:&Path,checkpoint:F)->Result<(),String>
where F:FnMut(&str)->Result<(),String>{
    publish_cached(conn,requested,base,&mut HashMap::new(),checkpoint)
}
struct Prepared{revision:i64,binding:Vec<String>,target:PathBuf,temp:Temp,hash:String}
type PreparedCache=HashMap<String,Prepared>;
fn publish_cached<F>(conn:&mut Connection,requested:&jobs::Job,base:&Path,prepared:&mut PreparedCache,mut checkpoint:F)->Result<(),String>
where F:FnMut(&str)->Result<(),String>{
    let tx=conn.transaction().map_err(err)?;
    let candidate=prepared.remove(&requested.path);
    let Some(j)=jobs::current(&tx,requested)? else{return Ok(())};
    if j.desired<=j.saved{return Ok(())}
    let binding=jobs::legacy_ids(&tx,&j)?;
    let cached=candidate.filter(|p|p.revision==j.desired&&p.binding==binding);
    let stage=if let Some(p)=cached{
        tx.commit().map_err(err)?;
        // Retained bytes are never trusted without rechecking the hash and
        // destination. A missing/damaged temp is discarded on this attempt.
        if checked_target(&j)?!=p.target||!fs::symlink_metadata(&p.temp.0).map_err(err)?.file_type().is_file()
            ||file_hash(&p.temp.0)?!=p.hash{return Err("재시도 임시 Excel 검증 실패".into())}
        checkpoint("reuse_prepared")?;
        p
    }else{
    let mut cache=HashMap::new();
    let rows=jobs::daily_rows_with_binding(&tx,&j,&binding,|record,row|read_legacy_reply(base,record,row,&mut cache))?;
    tx.commit().map_err(err)?;
    #[cfg(test)]
    crash_checkpoint("after_db_commit");
    checkpoint("after_projection")?;
    let bytes=encode(&rows,jobs::is_reply_job(&j.origin))?;
    checkpoint("before_target")?;
    let target=checked_target(&j)?;
    let dir=target.parent().ok_or("취합 저장 폴더 누락")?;
    let tmp=Temp(dir.join(format!(".bando-aggregate-{}.tmp",Uuid::new_v4())));
    checkpoint("before_temp_open")?;
    let mut file=fs::OpenOptions::new().create_new(true).write(true).open(&tmp.0).map_err(err)?;
    checkpoint("before_temp_write")?;
    #[cfg(test)]
    {
        let half=bytes.len()/2;
        file.write_all(&bytes[..half]).map_err(err)?;
        crash_checkpoint("during_temp_write");
        file.write_all(&bytes[half..]).and_then(|_|file.sync_all()).map_err(err)?;
    }
    #[cfg(not(test))]
    file.write_all(&bytes).and_then(|_|file.sync_all()).map_err(err)?;
    drop(file);
    checkpoint("after_temp_write")?;
    let hash=format!("{:x}",Sha256::digest(&bytes));
    if file_hash(&tmp.0)?!=hash{return Err("임시 취합 Excel 해시 불일치".into())}
    Prepared{revision:j.desired,binding:binding.clone(),target,temp:tmp,hash}
    };
    checkpoint("before_commit_lock")?;
    // Hold only the short final publish transaction; concurrent writers cannot
    // replace a newer generation with this obsolete snapshot.
    let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
    let Some(latest)=jobs::current(&tx,&j)? else{return Ok(())};
    if latest.desired!=j.desired||latest.saved>=j.desired||jobs::legacy_ids(&tx,&j)?!=binding{return Ok(())}
    if checked_target(&j)?!=stage.target{return Err("취합 보관함 경로 변경".into())}
    // Complete all linked individual workbooks before marking the same
    // durable generation saved. A sharing violation leaves the job pending.
    for rewrite in jobs::individual_rewrites(&tx,&j)?{rewrite_individual(&stage.target,&rewrite)?;}
    // Same-directory rename replaces the destination without truncating it
    // first. On Windows a sharing violation leaves the previous file intact.
    #[cfg(test)]
    crash_checkpoint("before_replace");
    checkpoint("before_replace")?;
    if let Err(e)=fs::rename(&stage.temp.0,&stage.target){
        // Bounded retention: only verified files for failed replacements,
        // at most eight; drop removes the temporary file on eviction.
        if prepared.len()>=8{
            if let Some(key)=prepared.keys().next().cloned(){prepared.remove(&key);}
        }
        prepared.insert(j.path.clone(),stage);
        return Err(err(e))
    }
    #[cfg(test)]
    crash_checkpoint("after_replace");
    #[cfg(unix)]
    fs::File::open(stage.target.parent().ok_or("취합 저장 폴더 누락")?).and_then(|f|f.sync_all()).map_err(err)?;
    jobs::mark_saved(&tx,&j,&stage.hash)?;
    #[cfg(test)]
    crash_checkpoint("after_mark_before_commit");
    tx.commit().map_err(err)?;
    Ok(())
}
// Reconciliation happens only on explicit wakeups, not a timer.
// Share path validation and the single job-list scan between integrity
// checking and stale temp cleanup; no writer lock during filesystem I/O.
fn reconcile_files(conn:&Connection,verify:bool,cleanup:Option<Duration>)->Result<(),String>{
    for j in jobs::all_initialized(conn)?{
        let target=checked_target(&j);
        if verify&&j.saved==j.desired{
            let valid=target.as_ref().ok().and_then(|p|file_hash(p).ok()).as_ref()==j.hash.as_ref()&&j.hash.is_some();
            if !valid{jobs::invalidate(conn,&j)?;}
        }
        let (Ok(target),Some(min_age))=(target,cleanup)else{continue};
        let Some(dir)=target.parent()else{continue};
        let Ok(entries)=fs::read_dir(dir)else{continue};
        for entry in entries.flatten(){
            let name=entry.file_name();let Some(name)=name.to_str()else{continue};
            let Some(token)=name.strip_prefix(".bando-aggregate-").and_then(|s|s.strip_suffix(".tmp"))else{continue};
            if Uuid::parse_str(token).is_err(){continue}
            let Ok(meta)=fs::symlink_metadata(entry.path())else{continue};
            if meta.file_type().is_file()&&meta.modified().ok().and_then(|t|t.elapsed().ok()).is_some_and(|age|age>=min_age){
                let _=fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}
#[cfg(test)]
fn verify_completed(conn:&Connection)->Result<(),String>{reconcile_files(conn,true,None)}
#[cfg(test)]
fn clean_stale_temps(conn:&mut Connection,min_age:Duration)->Result<(),String>{reconcile_files(conn,false,Some(min_age))}
fn run(reconcile:bool,prepared:&mut PreparedCache)->Result<Option<Duration>,String>{
    let restricted=!crate::license_access::allowed();
    let (mut conn,base)=if restricted{
        // Existing committed reservations may be regenerated while read-only.
        // Schema/legacy history recovery waits for normal authorization.
        if reconcile{LICENSE_RECONCILE_DEFERRED.store(true,Ordering::Release);}
        let Some(connection)=crate::business_state::open_bound_aggregate_repair_connection()? else{
            prepared.clear();
            LICENSE_RECONCILE_DEFERRED.store(true,Ordering::Release);
            return Ok(None)
        };
        connection
    }else{crate::factory_reply_inbox::open_db()?};
    if restricted{
        if reconcile{
            prepared.clear();
            reconcile_files(&conn,true,Some(Duration::from_secs(24*3600)))?;
        }
    }else if reconcile{
        prepared.clear();
        // Network/path normalization can block. Do it before taking the
        // writer lock, then recheck the raw setting in the transaction.
        let configured=jobs::archive_directory_v2(&conn)?;
        let root=if crate::business_state::test_launch(){Some(crate::business_state::test_directory("Excel")?)}else{
            configured.as_deref().filter(|p|!p.trim().is_empty()).map(PathBuf::from)
                .filter(|p|p.is_absolute()).map(|p|p.canonicalize().unwrap_or(p))
        };
        let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
        if jobs::archive_directory_v2(&tx)?!=configured{return Err("취합 보관함 설정 변경".into())}
        jobs::recover_history(&tx,root.as_deref())?;
        tx.commit().map_err(err)?;
        reconcile_files(&conn,true,Some(Duration::from_secs(24*3600)))?;
    }else{jobs::initialize(&conn)?;}
    let now=Utc::now().timestamp();
    for job in jobs::pending_initialized(&conn,now,16)?{
        if let Err(e)=publish_cached(&mut conn,&job,&base,prepared,|_|Ok(())){
            jobs::mark_failed(&conn,&job,Utc::now().timestamp(),&e)?;
        }
    }
    let now=Utc::now().timestamp();
    let next=jobs::next_due(&conn)?;
    if next.is_none(){prepared.clear();}
    Ok(next.map(|due|Duration::from_secs(due.saturating_sub(now).max(0) as u64)))
}
#[cfg(test)]
pub(crate) fn verify_license_aggregate_repair(reconcile:bool)->Result<Option<Duration>,String>{
    run(reconcile,&mut HashMap::new())
}
/// Start once on the first application frame, not once per poll interval.
pub fn start(){
    if cfg!(test){return}
    let _=WORKER.get_or_init(||{
        // Path authorization alone admits only committed derived repair;
        // normal business writers still require a valid license.
        if crate::business_state::authorized_business_backup_path().is_err(){return None}
        let (tx,rx)=mpsc::sync_channel(1);
        match std::thread::Builder::new().name("bando-excel-aggregate".into()).spawn(move||worker_loop(rx)){
            Ok(_)=>Some(tx),Err(e)=>{eprintln!("Excel aggregate worker: {e}");None}
        }
    });
    // A deferred startup/history scan needs one authenticated wake, not
    // periodic polling or an extra worker. A queued wake is sufficient.
    if LICENSE_RECONCILE_DEFERRED.load(Ordering::Acquire)&&crate::license_access::allowed()
        &&LICENSE_RECONCILE_DEFERRED.swap(false,Ordering::AcqRel){
        RECONCILE_REQUESTED.store(true,Ordering::Release);
        if let Some(Some(tx))=WORKER.get(){let _=tx.try_send(());}
    }
}
/// Only call after a successful business commit. The channel is a wake-up
/// hint; the transactional SQLite reservation remains authoritative.
pub(crate) fn notify(reconcile:bool){
    if cfg!(test){return}
    if reconcile{RECONCILE_REQUESTED.store(true,Ordering::Release);}
    // Initialization can race with the first commit. Ensure the channel
    // has been published before sending the wakeup.
    start();
    if let Some(Some(tx))=WORKER.get(){let _=tx.try_send(());}
}
fn worker_loop(rx:Receiver<()>){
    let mut prepared=HashMap::new();
    worker_loop_with(rx,&RECONCILE_REQUESTED,WORKER_ERROR_RETRY,|reconcile|run(reconcile,&mut prepared));
}
fn worker_loop_with<F>(rx:Receiver<()>,requested_flag:&AtomicBool,error_retry:Duration,mut run_work:F)
where F:FnMut(bool)->Result<Option<Duration>,String>{
    let mut retry_reconcile=true; // one startup recovery
    loop{
        let requested=requested_flag.swap(false,Ordering::AcqRel);
        let reconcile=retry_reconcile||requested;
        let retry=match run_work(reconcile){
            Ok(next)=>{
                retry_reconcile=false;
                next
            },
            Err(error)=>{
                // Restore admission is temporary, not a failed workbook.
                // Do not echo raw paths or business data to the console.
                if error!=crate::business_state::RESTORE_IN_PROGRESS{
                    eprintln!("Excel aggregate: worker operation failed");
                }
                retry_reconcile=reconcile;
                Some(error_retry)
            }
        };
        // An empty durable queue has no deadline at all. Do not wake to
        // inspect the database or archive when no work was scheduled.
        match retry{
            Some(delay)=>match rx.recv_timeout(delay){
                Ok(())|Err(RecvTimeoutError::Timeout)=>{},
                Err(RecvTimeoutError::Disconnected)=>break,
            },
            None=>if rx.recv().is_err(){break},
        }
    }
}
#[cfg(test)]
fn spawn_worker(ctx:&eframe::egui::Context,work:impl FnOnce()+Send+'static)->std::thread::JoinHandle<()>{
    let ctx=ctx.clone();
    std::thread::spawn(move||{work();ctx.request_repaint();})
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn resident_worker_waits_for_events_and_durable_retry_without_idle_polling(){
        let (wake_tx,wake_rx)=mpsc::sync_channel(1);
        let (observed_tx,observed_rx)=mpsc::channel();
        let requested=std::sync::Arc::new(AtomicBool::new(false));
        let flag=requested.clone();
        let handle=std::thread::spawn(move||{
            let mut count=0;
            worker_loop_with(wake_rx,&flag,Duration::from_secs(60),|reconcile|{
                count+=1;observed_tx.send((count,reconcile)).unwrap();
                Ok(if count==2{Some(Duration::from_millis(30))}else{None})
            });
        });
        let bound=Duration::from_secs(5);
        assert_eq!(observed_rx.recv_timeout(bound).unwrap(),(1,true));
        assert!(matches!(observed_rx.recv_timeout(Duration::from_millis(100)),Err(RecvTimeoutError::Timeout)));
        wake_tx.send(()).unwrap();
        assert_eq!(observed_rx.recv_timeout(bound).unwrap(),(2,false));
        assert_eq!(observed_rx.recv_timeout(bound).unwrap(),(3,false));
        assert!(matches!(observed_rx.recv_timeout(Duration::from_millis(100)),Err(RecvTimeoutError::Timeout)));
        requested.store(true,Ordering::Release);wake_tx.send(()).unwrap();
        assert_eq!(observed_rx.recv_timeout(bound).unwrap(),(4,true));
        assert!(matches!(observed_rx.recv_timeout(Duration::from_millis(100)),Err(RecvTimeoutError::Timeout)));
        drop(wake_tx);handle.join().unwrap();
    }
    #[test]
    fn serialized_reply_keeps_q_waybill_and_g_freight_as_text(){
        let mut row=vec![String::new();17];row[0]="가상 수하인".into();row[6]="3000".into();row[16]="0000123456".into();
        let b=encode(&[row],true).unwrap();let mut x=Xlsx::new(Cursor::new(b)).unwrap();
        let r=x.worksheet_range("로젠택배").unwrap();
        assert_eq!(r.get_value((1,16)),Some(&Data::String("0000123456".into())));
        assert_eq!(r.get_value((1,6)),Some(&Data::String("3000".into())));
    }
    struct Fixture{root:PathBuf,conn:Connection,job:jobs::Job}
    impl Fixture{
        fn new()->Self{
            let root=std::env::temp_dir().join(format!("bando-aggregate-db-{}",Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let root=root.canonicalize().unwrap();
            let conn=Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
                INSERT INTO core_schema VALUES('business-core',2);
                CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
            jobs::initialize(&conn).unwrap();
            let target=jobs::target(&root,"2026-11-27","STORE").unwrap();
            let job=jobs::Job{date:"2026-11-27".into(),origin:"STORE".into(),path:target.to_str().unwrap().into(),
                desired:1,saved:0,retries:0,hash:None};
            conn.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision)
                VALUES (?1,?2,?3,1)",rusqlite::params![job.date,job.origin,job.path]).unwrap();
            Self{root,conn,job}
        }
        fn update(&mut self,n:i64){
            let path=Path::new(&self.job.path);
            let records=(1..=n).map(|i|{
                let mut v=vec![String::new();16];v[0]=format!("수하인{i}");v[1]="01234".into();
                serde_json::json!({"id":format!("id-{i}"),"savedPath":path.with_file_name(format!("20261127(매장{i}).xlsx")),
                    "outputRows":[{"values":v}]})
            }).collect::<Vec<_>>();
            let state=serde_json::json!({"revision":n,"exports":records});
            self.conn.execute("INSERT INTO app_state(id,payload) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
                [state.to_string()]).unwrap();
            self.conn.execute("UPDATE excel_aggregate_jobs SET desired_revision=?1,next_retry_at=NULL",[n]).unwrap();
            self.job=jobs::current(&self.conn,&self.job).unwrap().unwrap();
        }
    }
    impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.root);}}
    #[test]
    fn actual_publish_rebuilds_from_db_after_damage_and_preserves_generation(){
        let mut f=Fixture::new();f.update(1);
        publish(&mut f.conn,&f.job,&f.root).unwrap();
        let one=fs::read(&f.job.path).unwrap();
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,1);
        f.update(2);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let mut x=Xlsx::new(Cursor::new(fs::read(&f.job.path).unwrap())).unwrap();
        let r=x.worksheet_range("로젠택배").unwrap();
        assert_eq!(r.get_value((2,1)),Some(&Data::String("01234".into())));
        assert_ne!(one,fs::read(&f.job.path).unwrap());
        fs::write(&f.job.path,b"damaged").unwrap();
        verify_completed(&f.conn).unwrap();
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,0);
        publish(&mut f.conn,&f.job,&f.root).unwrap();
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,2);
        fs::remove_file(&f.job.path).unwrap();verify_completed(&f.conn).unwrap();
        publish(&mut f.conn,&f.job,&f.root).unwrap();assert!(Path::new(&f.job.path).is_file());
    }
    #[cfg(windows)]
    #[test]
    fn actual_publish_retries_locked_file_without_losing_generation(){
        use std::os::windows::fs::OpenOptionsExt;
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let old=fs::read(&f.job.path).unwrap();
        let lock=fs::OpenOptions::new().read(true).share_mode(0).open(&f.job.path).unwrap();
        let mut prepared=HashMap::new();
        f.update(2);let e=publish_cached(&mut f.conn,&f.job,&f.root,&mut prepared,|_|Ok(())).unwrap_err();
        assert_eq!(prepared.len(),1);
        let retained=prepared[&f.job.path].temp.0.clone();assert!(retained.is_file());
        jobs::mark_failed(&f.conn,&f.job,100,&e).unwrap();
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,1);
        drop(lock);assert_eq!(fs::read(&f.job.path).unwrap(),old);
        assert!(jobs::jobs(&f.conn,104,false).unwrap().is_empty());
        let pending=jobs::jobs(&f.conn,105,false).unwrap();assert_eq!(pending.len(),1);
        let mut reused=false;
        publish_cached(&mut f.conn,&pending[0],&f.root,&mut prepared,|stage|{
            if stage=="reuse_prepared"{reused=true;}
            assert_ne!(stage,"before_temp_open");
            Ok(())
        }).unwrap();
        assert!(reused);assert!(prepared.is_empty());assert!(!retained.exists());
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,2);
    }
    #[test]
    fn stale_temp_cleanup_ignores_original_and_unknown_files(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let dir=Path::new(&f.job.path).parent().unwrap();
        let stale=dir.join(format!(".bando-aggregate-{}.tmp",Uuid::new_v4()));
        let unknown=dir.join(".bando-aggregate-not-a-uuid.tmp");
        let original=dir.join("20261127(매장1).xlsx");
        for p in [&stale,&unknown,&original]{fs::write(p,b"test").unwrap();}
        clean_stale_temps(&mut f.conn,Duration::ZERO).unwrap();
        assert!(!stale.exists());assert!(unknown.exists());assert!(original.exists());
        assert!(Path::new(&f.job.path).exists());
    }
    #[test]
    fn legacy_original_is_verified_and_read_from_exact_row(){
        let f=Fixture::new();let dir=f.root.join("factory-replies");fs::create_dir(&dir).unwrap();
        let mut row=vec![String::new();17];row[0]="가상 수하인".into();row[1]="01234".into();
        row[6]="3000".into();row[16]="0000123456".into();
        let bytes=encode(&[row],true).unwrap();let digest=format!("{:x}",Sha256::digest(&bytes));
        let path=dir.join(format!("{digest}.xlsx"));fs::write(&path,&bytes).unwrap();
        let record=serde_json::json!({"id":format!("factory-reply-{digest}")});
        let source=serde_json::json!({"row":2});
        let mut cache=HashMap::new();
        let v=read_legacy_reply(&f.root,&record,&source,&mut cache).unwrap();
        assert_eq!(v[1],"01234");assert_eq!(v[16],"0000123456");
        fs::write(path,b"bad").unwrap();
        assert!(read_legacy_reply(&f.root,&record,&source,&mut HashMap::new()).is_err());
    }
    #[test]
    fn aggregate_crash_child(){
        let Some(root)=std::env::var_os("BANDO_AGGREGATE_CRASH_ROOT").map(PathBuf::from)else{return};
        let mut conn=Connection::open(root.join("crash.sqlite")).unwrap();
        let job=jobs::jobs(&conn,0,false).unwrap().remove(0);
        publish(&mut conn,&job,&root).unwrap();
        panic!("crash checkpoint not reached");
    }
    #[test]
    fn process_kill_recovers_all_publication_boundaries(){
        use std::process::{Command,Stdio};
        for stage in ["after_db_commit","during_temp_write","before_replace","after_replace","after_mark_before_commit"]{
            let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
            let old=fs::read(&f.job.path).unwrap();f.update(2);
            let state:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
            let disk=Connection::open(f.root.join("crash.sqlite")).unwrap();
            disk.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
                INSERT INTO core_schema VALUES('business-core',2);
                CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
            disk.execute("INSERT INTO app_state VALUES(1,?1)",[state]).unwrap();
            jobs::initialize(&disk).unwrap();
            disk.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision,saved_revision,file_hash)
                VALUES (?1,?2,?3,2,1,?4)",rusqlite::params![f.job.date,f.job.origin,f.job.path,f.job.hash]).unwrap();
            drop(disk);
            let mut child=Command::new(std::env::current_exe().unwrap())
                .args(["--exact","excel_aggregate::tests::aggregate_crash_child","--nocapture"])
                .env("BANDO_AGGREGATE_CRASH_ROOT",&f.root).env("BANDO_AGGREGATE_CRASH_STAGE",stage)
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let deadline=Instant::now()+Duration::from_secs(30);
            let ready=loop{
                if fs::read_to_string(f.root.join("crash-ready")).ok().as_deref()==Some(stage){break true}
                if child.try_wait().unwrap().is_some()||Instant::now()>=deadline{break false}
                std::thread::sleep(Duration::from_millis(20));
            };
            let _=child.kill();let _=child.wait();assert!(ready,"child never reached {stage}");
            let after_kill=fs::read(&f.job.path).unwrap();
            if matches!(stage,"after_db_commit"|"during_temp_write"|"before_replace"){
                assert_eq!(after_kill,old,"old file was changed before replace: {stage}");
            }else{assert_ne!(after_kill,old);}
            let mut reopened=Connection::open(f.root.join("crash.sqlite")).unwrap();
            let pending=jobs::jobs(&reopened,0,false).unwrap();
            assert_eq!(pending.len(),1);assert_eq!(pending[0].saved,1);
            publish(&mut reopened,&pending[0],&f.root).unwrap();
            let mut book=Xlsx::new(Cursor::new(fs::read(&f.job.path).unwrap())).unwrap();
            let range=book.worksheet_range("로젠택배").unwrap();
            assert_eq!(range.end().unwrap().0,2);
            assert_eq!(range.get_value((2,1)),Some(&Data::String("01234".into())));
            assert!(jobs::jobs(&reopened,0,false).unwrap().is_empty());
            clean_stale_temps(&mut reopened,Duration::ZERO).unwrap();
            assert!(!fs::read_dir(Path::new(&f.job.path).parent().unwrap()).unwrap()
                .filter_map(Result::ok).any(|e|e.file_name().to_string_lossy().starts_with(".bando-aggregate-")));
        }
    }
    #[test]
    fn injected_io_failures_preserve_old_workbook_and_pending_revision(){
        for (stage,kind) in [("before_temp_open",std::io::ErrorKind::PermissionDenied),
            ("before_temp_write",std::io::ErrorKind::StorageFull),
            ("after_temp_write",std::io::ErrorKind::Other),
            ("before_replace",std::io::ErrorKind::PermissionDenied)]{
            let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
            let old=fs::read(&f.job.path).unwrap();f.update(2);
            let result=publish_with(&mut f.conn,&f.job,&f.root,|s|{
                if s==stage{Err(std::io::Error::from(kind).to_string())}else{Ok(())}
            });
            assert!(result.is_err(),"{stage}");assert_eq!(fs::read(&f.job.path).unwrap(),old);
            let pending=jobs::current(&f.conn,&f.job).unwrap().unwrap();
            assert_eq!((pending.saved,pending.desired),(1,2));
            assert!(!fs::read_dir(Path::new(&f.job.path).parent().unwrap()).unwrap()
                .filter_map(Result::ok).any(|e|e.file_name().to_string_lossy().starts_with(".bando-aggregate-")));
            publish(&mut f.conn,&f.job,&f.root).unwrap();
            assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,2);
        }
    }
    #[test]
    fn missing_archive_root_recovers_without_redirecting_to_other_folder(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let old=fs::read(&f.job.path).unwrap();f.update(2);
        let offline=f.root.with_extension("offline");
        fs::rename(&f.root,&offline).unwrap();
        let failed=publish(&mut f.conn,&f.job,&f.root);
        fs::rename(&offline,&f.root).unwrap();
        assert!(failed.is_err());assert_eq!(fs::read(&f.job.path).unwrap(),old);
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,1);
        publish(&mut f.conn,&f.job,&f.root).unwrap();
        assert_eq!(jobs::current(&f.conn,&f.job).unwrap().unwrap().saved,2);
    }
    #[test]
    fn ten_locked_generations_coalesce_to_one_latest_workbook(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let old=fs::read(&f.job.path).unwrap();
        for n in 2..=11{
            f.update(n);
            assert!(publish_with(&mut f.conn,&f.job,&f.root,|s|if s=="before_replace"{Err("sharing violation fixture".into())}else{Ok(())}).is_err());
            assert_eq!(fs::read(&f.job.path).unwrap(),old);
        }
        let pending=jobs::jobs(&f.conn,0,false).unwrap();assert_eq!(pending.len(),1);
        publish(&mut f.conn,&pending[0],&f.root).unwrap();
        let mut book=Xlsx::new(Cursor::new(fs::read(&f.job.path).unwrap())).unwrap();
        assert_eq!(book.worksheet_range("로젠택배").unwrap().end().unwrap().0,11);
        assert!(jobs::jobs(&f.conn,0,false).unwrap().is_empty());
    }
    #[test]
    fn independent_connections_cannot_publish_a_stale_generation(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        f.update(2);
        let db=f.root.join("race.sqlite");
        let mut a=Connection::open(&db).unwrap();
        a.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
        let before:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        a.execute("INSERT INTO app_state VALUES(1,?1)",[before]).unwrap();jobs::initialize(&a).unwrap();
        a.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision,saved_revision,file_hash)
            VALUES (?1,?2,?3,2,1,?4)",rusqlite::params![f.job.date,f.job.origin,f.job.path,f.job.hash]).unwrap();
        f.update(3);
        let newest:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        let root=f.root.clone();let job=jobs::jobs(&a,0,false).unwrap().remove(0);
        let mut b=Connection::open(&db).unwrap();
        let mut swapped=false;
        publish_with(&mut a,&job,&root,|stage|{
            if stage=="before_commit_lock"&&!swapped{
                let tx=b.transaction().unwrap();
                tx.execute("UPDATE app_state SET payload=?1 WHERE id=1",[&newest]).unwrap();
                tx.execute("UPDATE excel_aggregate_jobs SET desired_revision=3",[]).unwrap();tx.commit().unwrap();
                let pending=jobs::jobs(&b,0,false).unwrap().remove(0);
                publish(&mut b,&pending,&root).unwrap();swapped=true;
            }
            Ok(())
        }).unwrap();
        assert!(swapped);
        let j=jobs::current(&a,&job).unwrap().unwrap();
        assert_eq!((j.saved,j.desired),(3,3));
        let mut book=Xlsx::new(Cursor::new(fs::read(&j.path).unwrap())).unwrap();
        assert_eq!(book.worksheet_range("로젠택배").unwrap().end().unwrap().0,3);
    }
    #[test]
    fn next_day_reply_does_not_modify_previous_daily_file(){
        let mut f=Fixture::new();
        f.conn.execute("DELETE FROM excel_aggregate_jobs",[]).unwrap();
        let dates=["2026-11-27","2026-11-28"];
        let paths=dates.map(|d|jobs::target(&f.root,d,"REPLY").unwrap());
        let records:Vec<_>=dates.iter().enumerate().map(|(i,date)|{
            let mut values=vec!["".to_owned();17];values[0]="가상 수취인".into();
            serde_json::json!({"id":format!("reply-{i}"),"businessDate":date,"aggregateTargetPath":paths[i],
                "rows":[{"shipmentId":"s","applied":true,"tracking":format!("{:012}",i+1),"actual":3000,"aggregateValues":values}]})
        }).collect();
        for n in 1..=2{
            let state=serde_json::json!({"revision":n,"factoryReplies":records[..n]});
            f.conn.execute("INSERT INTO app_state VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",[state.to_string()]).unwrap();
            jobs::recover_history(&f.conn,Some(&f.root)).unwrap();
            let pending=jobs::jobs(&f.conn,0,false).unwrap();assert_eq!(pending.len(),1);
            assert_eq!(pending[0].date,dates[n-1]);
            publish(&mut f.conn,&pending[0],&f.root).unwrap();
            assert!(jobs::jobs(&f.conn,0,false).unwrap().is_empty());
        }
        for (i,path) in paths.iter().enumerate(){
            let mut book=Xlsx::new(Cursor::new(fs::read(path).unwrap())).unwrap();
            assert_eq!(book.worksheet_range("로젠택배").unwrap().get_value((1,16)),
                Some(&Data::String(format!("{:012}",i+1))));
        }
    }
    #[test]
    fn parallel_publisher_child(){
        let Some(root)=std::env::var_os("BANDO_AGGREGATE_PARALLEL_ROOT").map(PathBuf::from)else{return};
        let mut c=Connection::open(root.join("parallel.sqlite")).unwrap();
        c.busy_timeout(Duration::from_secs(10)).unwrap();
        let job=jobs::jobs(&c,0,false).unwrap().into_iter().next();
        if let Some(job)=job{publish(&mut c,&job,&root).unwrap();}
    }
    #[test]
    fn parallel_processes_publish_one_complete_generation(){
        use std::process::{Command,Stdio};
        let mut f=Fixture::new();f.update(100);
        let path=f.root.join("parallel.sqlite");
        let c=Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
        let state:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        c.execute("INSERT INTO app_state VALUES(1,?1)",[state]).unwrap();jobs::initialize(&c).unwrap();
        c.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision)
            VALUES (?1,?2,?3,100)",rusqlite::params![f.job.date,f.job.origin,f.job.path]).unwrap();
        drop(c);
        let mut children=(0..4).map(|_|Command::new(std::env::current_exe().unwrap())
            .args(["--exact","excel_aggregate::tests::parallel_publisher_child"])
            .env("BANDO_AGGREGATE_PARALLEL_ROOT",&f.root)
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()).collect::<Vec<_>>();
        let deadline=Instant::now()+Duration::from_secs(45);
        let mut statuses=Vec::new();
        for child in &mut children{
            let status=loop{
                if let Some(status)=child.try_wait().unwrap(){break status}
                if Instant::now()>=deadline{let _=child.kill();break child.wait().unwrap()}
                std::thread::sleep(Duration::from_millis(20));
            };
            statuses.push(status);
        }
        assert!(statuses.iter().all(|s|s.success()),"{statuses:?}");
        let c=Connection::open(path).unwrap();let j=jobs::current(&c,&f.job).unwrap().unwrap();
        assert_eq!((j.saved,j.desired),(100,100));
        let mut book=Xlsx::new(Cursor::new(fs::read(&j.path).unwrap())).unwrap();
        assert_eq!(book.worksheet_range("로젠택배").unwrap().end().unwrap().0,100);
        assert_eq!(fs::read_dir(Path::new(&j.path).parent().unwrap()).unwrap().count(),1);
    }
    #[test]
    fn same_revision_legacy_binding_change_prevents_stale_replace(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let old=fs::read(&f.job.path).unwrap();f.update(2);
        let db=f.root.join("binding.sqlite");let mut a=Connection::open(&db).unwrap();
        a.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
        let state:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        a.execute("INSERT INTO app_state VALUES(1,?1)",[state]).unwrap();jobs::initialize(&a).unwrap();
        a.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision,saved_revision)
            VALUES (?1,?2,?3,2,1)",rusqlite::params![f.job.date,f.job.origin,f.job.path]).unwrap();
        let b=Connection::open(&db).unwrap();
        let j=jobs::jobs(&a,0,false).unwrap().remove(0);
        publish_with(&mut a,&j,&f.root,|stage|{
            if stage=="before_commit_lock"{
                b.execute("UPDATE excel_aggregate_jobs SET legacy_reply_ids=?1,saved_revision=0",
                    ["[\"new-binding\"]"]).unwrap();
            }
            Ok(())
        }).unwrap();
        assert_eq!(fs::read(&j.path).unwrap(),old);
        let pending=jobs::current(&a,&j).unwrap().unwrap();
        assert_eq!((pending.saved,pending.desired),(0,2));
        publish(&mut a,&pending,&f.root).unwrap();
        assert_eq!(jobs::current(&a,&j).unwrap().unwrap().saved,2);
    }
    #[test]
    fn durable_backoff_survives_connection_restart(){
        let mut f=Fixture::new();f.update(1);publish(&mut f.conn,&f.job,&f.root).unwrap();
        let old=fs::read(&f.job.path).unwrap();f.update(2);
        let path=f.root.join("retry.sqlite");let c=Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
        let state:String=f.conn.query_row("SELECT payload FROM app_state WHERE id=1",[],|r|r.get(0)).unwrap();
        c.execute("INSERT INTO app_state VALUES(1,?1)",[state]).unwrap();jobs::initialize(&c).unwrap();
        c.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision,saved_revision)
            VALUES (?1,?2,?3,2,1)",rusqlite::params![f.job.date,f.job.origin,f.job.path]).unwrap();
        let j=jobs::jobs(&c,100,false).unwrap().remove(0);
        jobs::mark_failed(&c,&j,100,"offline").unwrap();drop(c);
        let mut c=Connection::open(&path).unwrap();
        assert!(jobs::jobs(&c,104,false).unwrap().is_empty());assert_eq!(fs::read(&j.path).unwrap(),old);
        let pending=jobs::jobs(&c,100_000,false).unwrap().remove(0);
        publish(&mut c,&pending,&f.root).unwrap();
        assert!(jobs::jobs(&c,100_000,false).unwrap().is_empty());
        assert_eq!(jobs::current(&c,&j).unwrap().unwrap().saved,2);
    }
    #[test]
    fn worker_does_not_block_egui_frames_while_publication_waits(){
        use std::sync::mpsc;
        let ctx=eframe::egui::Context::default();
        let (entered_tx,entered_rx)=mpsc::channel();
        let (release_tx,release_rx)=mpsc::channel();
        let worker=spawn_worker(&ctx,move||{
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut rendered=0;
        for _ in 0..10{
            let _=ctx.run(eframe::egui::RawInput::default(),|ctx|{
                eframe::egui::CentralPanel::default().show(ctx,|ui|{ui.label("업무 화면");rendered+=1;});
            });
        }
        release_tx.send(()).unwrap();worker.join().unwrap();
        assert!(rendered>=10);
    }
    #[test]
    fn isolated_archive_guard_rejects_other_workspace_before_creating_folders(){
        let f=Fixture::new();
        let other=f.root.join("isolated-test");fs::create_dir(&other).unwrap();
        let other=other.canonicalize().unwrap();
        assert!(checked_target_in(&f.job,Some(&other)).is_err());
        assert!(!Path::new(&f.job.path).parent().unwrap().exists());
        let mut isolated=f.job.clone();
        isolated.path=jobs::target(&other,&isolated.date,&isolated.origin).unwrap().to_str().unwrap().into();
        assert!(checked_target_in(&isolated,Some(&other)).is_ok());
        assert!(!Path::new(&f.job.path).parent().unwrap().exists());
    }
    #[test]
    #[ignore = "isolated Rust XLSX performance comparison; run with --ignored --nocapture --test-threads=1"]
    fn accumulated_history_publication_benchmark_10000_and_100000(){
        fn median(samples:&mut [Duration])->f64{
            samples.sort_unstable();samples[samples.len()/2].as_secs_f64()*1000.
        }
        eprintln!("AGGREGATE_PUBLISH_BENCH profile={} sqlite={} samples=3 daily=100 disk_sqlite=true",
            if cfg!(debug_assertions){"debug"}else{"release"},rusqlite::version());
        for origin in ["STORE","REPLY"]{
            for historical in [10_000_u32,100_000]{
                let f=Fixture::new();
                let target=jobs::target(&f.root,"2026-11-27",origin).unwrap();
                let old=jobs::target(&f.root,"2025-11-27",origin).unwrap();
                let mut conn=Connection::open(f.root.join("benchmark.sqlite")).unwrap();
                conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
                    INSERT INTO core_schema VALUES('business-core',2);
                    CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);").unwrap();
                jobs::initialize(&conn).unwrap();
                let j=jobs::Job{date:"2026-11-27".into(),origin:origin.into(),path:target.to_str().unwrap().into(),desired:1,saved:0,retries:0,hash:None};
                let make=|n:u32,day:&str,path:&Path|{
                    let mut v=vec![String::new();if origin=="REPLY"{17}else{16}];
                    v[0]=format!("수하인{n}");v[1]="01234".into();
                    if origin=="STORE"{
                        serde_json::json!({"id":format!("export-{n}"),"savedPath":path.with_file_name(format!("{}(매장{n}).xlsx",day.replace('-',""))),"outputRows":[{"values":v}]})
                    }else{
                        serde_json::json!({"id":format!("reply-{n}"),"businessDate":day,"aggregateTargetPath":path,
                            "rows":[{"shipmentId":format!("shipment-{n}"),"applied":true,"actual":3000,
                                "tracking":format!("{n:012}"),"aggregateValues":v}]})
                    }
                };
                let mut records=(1..=historical).map(|n|make(n,"2025-11-27",&old)).collect::<Vec<_>>();
                records.extend((historical+1..=historical+100).map(|n|make(n,"2026-11-27",&target)));
                let state=if origin=="STORE"{serde_json::json!({"revision":1,"exports":records})}
                    else{serde_json::json!({"revision":1,"factoryReplies":records})};
                conn.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();drop(state);
                conn.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision) VALUES(?1,?2,?3,1)",
                    rusqlite::params![j.date,j.origin,j.path]).unwrap();
                let mut projection=Vec::new();let mut encoding=Vec::new();let mut storage=Vec::new();let mut total=Vec::new();
                // Warm up once; then requeue exactly the same generation
                // solely in this isolated fixture for repeatable comparisons.
                publish(&mut conn,&j,&f.root).unwrap();
                for _ in 0..3{
                    conn.execute("UPDATE excel_aggregate_jobs SET saved_revision=0,file_hash=NULL",[]).unwrap();
                    let start=Instant::now();let mut projected=None;let mut encoded=None;
                    publish_with(&mut conn,&j,&f.root,|stage|{
                        if stage=="after_projection"{projected=Some(start.elapsed());}
                        if stage=="before_target"{encoded=Some(start.elapsed());}
                        Ok(())
                    }).unwrap();
                    let elapsed=start.elapsed();
                    let p=projected.expect("projection checkpoint");
                    let e=encoded.expect("encoding checkpoint");
                    projection.push(p);encoding.push(e.saturating_sub(p));storage.push(elapsed.saturating_sub(e));total.push(elapsed);
                    let mut book=Xlsx::new(Cursor::new(fs::read(&target).unwrap())).unwrap();
                    let range=book.worksheet_range("로젠택배").unwrap();
                    assert_eq!(range.end().unwrap().0,100);
                    for i in 1..=100_u32{
                        let n=historical+i;
                        assert_eq!(range.get_value((i,0)),Some(&Data::String(format!("수하인{n}"))));
                        assert_eq!(range.get_value((i,1)),Some(&Data::String("01234".into())));
                        if origin=="REPLY"{assert_eq!(range.get_value((i,16)),Some(&Data::String(format!("{n:012}"))));}
                    }
                    assert_eq!(jobs::current(&conn,&j).unwrap().unwrap().saved,1);
                }
                eprintln!("AGGREGATE_PUBLICATION origin={origin} historical={historical} daily=100 projection_median_ms={:.3} encoding_verify_median_ms={:.3} write_replace_commit_median_ms={:.3} total_median_ms={:.3}",
                    median(&mut projection),median(&mut encoding),median(&mut storage),median(&mut total));
            }
        }
    }
    #[test]
    fn large_daily_workbook_roundtrip_without_individual_files(){
        let mut f=Fixture::new();f.update(5000);
        let start=Instant::now();publish(&mut f.conn,&f.job,&f.root).unwrap();
        let elapsed=start.elapsed();
        let mut book=Xlsx::new(Cursor::new(fs::read(&f.job.path).unwrap())).unwrap();
        let range=book.worksheet_range("로젠택배").unwrap();
        assert_eq!(range.end().unwrap().0,5000);
        for (i,h) in crate::excel_service::HEADERS.iter().enumerate(){
            if h.is_empty(){continue}
            assert_eq!(range.get_value((0,i as u32)),Some(&Data::String((*h).into())));
        }
        assert_eq!(range.get_value((5000,1)),Some(&Data::String("01234".into())));
        assert_eq!(fs::read_dir(Path::new(&f.job.path).parent().unwrap()).unwrap().count(),1);
        eprintln!("synthetic 5000-row aggregate publish: {elapsed:?}");
    }
    #[test]
    fn individual_rewrite_retains_other_rows_and_is_idempotent(){
        let f=Fixture::new();
        let path=Path::new(&f.job.path).with_file_name("individual.xlsx");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original=vec![vec!["deleted".to_owned();16],vec!["kept".to_owned();16]];
        fs::write(&path,encode(&original,false).unwrap()).unwrap();
        let rewrite=jobs::IndividualRewrite{path:path.clone(),original:original.clone(),kept:vec![original[1].clone()]};
        rewrite_individual(Path::new(&f.job.path),&rewrite).unwrap();
        rewrite_individual(Path::new(&f.job.path),&rewrite).unwrap();
        let mut workbook=Xlsx::new(fs::File::open(&path).unwrap()).unwrap();
        let range=workbook.worksheet_range("로젠택배").unwrap();
        assert_eq!(range.end(),Some((1,15)));
        assert_eq!(range.get_value((1,0)),Some(&Data::String("kept".into())));
        drop(workbook);
        fs::write(&path,encode(&[vec!["changed".to_owned();16]],false).unwrap()).unwrap();
        assert!(rewrite_individual(Path::new(&f.job.path),&rewrite).is_err());
    }
    #[test]
    fn deleted_order_individual_job_survives_database_reopen(){
        let f=Fixture::new();
        let db=f.root.join("persistent.sqlite");
        let mut conn=Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT PRIMARY KEY,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,payload TEXT);").unwrap();
        jobs::initialize(&conn).unwrap();
        let path=Path::new(&f.job.path).with_file_name("20261127(매장1).xlsx");
        let removed=vec!["deleted".to_owned();16];let kept=vec!["kept".to_owned();16];
        let original=vec![removed.clone(),kept.clone()];
        let state=serde_json::json!({"revision":1,"exports":[{"id":"one","savedPath":path,
            "orderIds":["gone","keep"],"outputRows":[
                {"orderId":"gone","shipmentId":"s1","values":removed},
                {"orderId":"keep","shipmentId":"s2","values":kept}]}]});
        conn.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        conn.execute("INSERT INTO core_orders VALUES('gone','{}')",[]).unwrap();
        conn.execute("INSERT INTO excel_aggregate_jobs(business_date,origin,target_path,desired_revision)
            VALUES (?1,?2,?3,1)",rusqlite::params![f.job.date,f.job.origin,f.job.path]).unwrap();
        publish(&mut conn,&f.job,&f.root).unwrap();
        let old_daily=fs::read(&f.job.path).unwrap();
        let original_bytes=encode(&original,false).unwrap();
        fs::write(&path,&original_bytes).unwrap();
        conn.execute("UPDATE core_orders SET payload=?1 WHERE id='gone'",
            [serde_json::json!({"deletedAt":"2026-11-27"}).to_string()]).unwrap();
        conn.execute("UPDATE excel_aggregate_jobs SET desired_revision=2",[]).unwrap();
        let pending=jobs::current(&conn,&f.job).unwrap().unwrap();
        #[cfg(windows)]
        let lock={
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap()
        };
        #[cfg(not(windows))]
        fs::write(&path,b"invalid workbook").unwrap();
        let error=publish(&mut conn,&pending,&f.root).unwrap_err();
        jobs::mark_failed(&conn,&pending,100,&error).unwrap();
        assert_eq!(jobs::current(&conn,&pending).unwrap().unwrap().saved,1);
        assert_eq!(fs::read(&f.job.path).unwrap(),old_daily);
        #[cfg(windows)]
        {drop(lock);assert_eq!(fs::read(&path).unwrap(),original_bytes);}
        #[cfg(not(windows))]
        fs::write(&path,&original_bytes).unwrap();
        drop(conn);
        let mut reopened=Connection::open(&db).unwrap();
        let pending=jobs::jobs(&reopened,1000,false).unwrap();
        assert_eq!(pending.len(),1);
        publish(&mut reopened,&pending[0],&f.root).unwrap();
        assert_eq!(jobs::current(&reopened,&pending[0]).unwrap().unwrap().saved,2);
        for path in [path,PathBuf::from(&f.job.path)]{
            let mut book=Xlsx::new(fs::File::open(path).unwrap()).unwrap();
            let range=book.worksheet_range("로젠택배").unwrap();
            assert_eq!(range.end(),Some((1,15)));
            assert_eq!(range.get_value((1,0)),Some(&Data::String("kept".into())));
        }
    }
    #[test]
    fn same_directory_replacement_preserves_complete_bytes(){
        let d=std::env::temp_dir().join(format!("bando-aggregate-{}",Uuid::new_v4()));
        fs::create_dir(&d).unwrap();let p=d.join("daily.xlsx");let t=d.join("new.tmp");
        fs::write(&p,b"old").unwrap();fs::write(&t,b"new").unwrap();
        fs::rename(&t,&p).unwrap();assert_eq!(fs::read(&p).unwrap(),b"new");
        fs::remove_dir_all(d).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn windows_exclusive_handle_preserves_old_file_on_sharing_violation(){
        use std::os::windows::fs::OpenOptionsExt;
        let d=std::env::temp_dir().join(format!("bando-aggregate-lock-{}",Uuid::new_v4()));
        fs::create_dir(&d).unwrap();let p=d.join("daily.xlsx");let t=d.join("new.tmp");
        fs::write(&p,b"old").unwrap();fs::write(&t,b"new").unwrap();
        let lock=fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert!(fs::rename(&t,&p).is_err());drop(lock);
        assert_eq!(fs::read(&p).unwrap(),b"old");fs::rename(&t,&p).unwrap();
        assert_eq!(fs::read(&p).unwrap(),b"new");fs::remove_dir_all(d).unwrap();
    }
}
