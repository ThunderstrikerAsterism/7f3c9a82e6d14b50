//! Explicit new-order folder intake and verified processing-folder movement.
//! Only a durable, owned reception may move an accepted image.
use crate::clipboard_intake::ClipboardImage;
use eframe::egui::Context;
use sha2::{Digest,Sha256};
use std::{collections::{HashSet,VecDeque},fs,io::{Cursor,Read},
    path::{Path,PathBuf},sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}}};
#[cfg(windows)]
use std::{collections::HashMap,time::{Duration,Instant,SystemTime}};

const MAX_FILE:u64=15_000_000;
const MAX_PIXELS:u64=6_000_000;

fn supported(path:&Path)->bool{
    path.file_name().and_then(|s|s.to_str()).is_some_and(|name|
        !name.starts_with('.')&&name.len()<240) &&
    path.extension().and_then(|s|s.to_str()).is_some_and(|ext|
        ["png","jpg","jpeg","bmp"].iter().any(|allowed|ext.eq_ignore_ascii_case(allowed)))
}
fn fingerprint(path:&Path,bytes:&[u8])->String{
    let mut hash=Sha256::new();
    hash.update(path.to_string_lossy().as_bytes());
    hash.update([0]);
    hash.update(bytes);
    format!("{:x}",hash.finalize())
}
fn read_image(root:&Path,path:&Path)->Result<(PathBuf,Vec<u8>),String>{
    if !supported(path){return Err("지원하지 않는 발주 이미지 형식입니다.".into());}
    read_regular(root,path,false)
}
fn read_regular(root:&Path,path:&Path,allow_empty:bool)->Result<(PathBuf,Vec<u8>),String>{
    let metadata=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if !metadata.file_type().is_file()||(!allow_empty&&metadata.len()==0)||metadata.len()>MAX_FILE{
        return Err("발주 이미지 파일 형식 또는 크기를 확인하세요.".into());
    }
    let actual=path.canonicalize().map_err(|e|e.to_string())?;
    if actual.parent()!=Some(root){return Err("설정한 수신 폴더 밖의 파일은 읽지 않습니다.".into());}
    let mut bytes=Vec::new();
    fs::File::open(&actual).map_err(|e|e.to_string())?.take(MAX_FILE+1)
        .read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    let after=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if !after.file_type().is_file()||bytes.len() as u64!=metadata.len()
        ||after.len()!=metadata.len()||after.modified().ok()!=metadata.modified().ok()
        ||path.canonicalize().ok().as_ref()!=Some(&actual){
        return Err("발주 이미지가 아직 저장 중이거나 변경되었습니다.".into());
    }
    Ok((actual,bytes))
}
#[derive(Clone,Debug)]
pub(crate) struct Candidate{root:PathBuf,path:PathBuf,pub key:String}
impl Candidate{
    pub(crate) fn inbox(&self)->String{self.root.to_string_lossy().into_owned()}
    pub(crate) fn source_path(&self)->String{self.path.to_string_lossy().into_owned()}
    pub(crate) fn file_name(&self)->String{
        self.path.file_name().map(|name|name.to_string_lossy().into_owned()).unwrap_or_default()
    }
    #[cfg(test)]
    pub(crate) fn synthetic(root:PathBuf,key:String)->Self{
        Self{path:root.join("synthetic.png"),root,key}
    }
    pub(crate) fn decode(&self)->Result<ClipboardImage,String>{
        let (path,bytes)=read_image(&self.root,&self.path)?;
        if fingerprint(&path,&bytes)!=self.key{return Err("수신 이미지가 변경되었습니다. 다시 확인하세요.".into());}
        let reader=image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().map_err(|e|e.to_string())?;
        let format=reader.format().ok_or("지원하지 않는 이미지 형식입니다.")?;
        if !matches!(format,image::ImageFormat::Png|image::ImageFormat::Jpeg|image::ImageFormat::Bmp){
            return Err("PNG, JPG, BMP 이미지만 자동 접수할 수 있습니다.".into());
        }
        let (w,h)=reader.into_dimensions().map_err(|e|e.to_string())?;
        if w==0||h==0||u64::from(w)*u64::from(h)>MAX_PIXELS{
            return Err("수신 이미지 해상도가 허용 범위를 초과했습니다.".into());
        }
        let rgba=image::load_from_memory_with_format(&bytes,format).map_err(|e|e.to_string())?.into_rgba8();
        Ok(ClipboardImage{width:rgba.width() as usize,height:rgba.height() as usize,rgba:rgba.into_raw()})
    }
}
type Message=Result<Candidate,String>;
#[derive(Default)]
pub(crate) struct Watch{
    folder:Option<String>,stop:Option<Arc<AtomicBool>>,
    receiver:Option<mpsc::Receiver<Message>>,queue:VecDeque<Candidate>,seen:HashSet<String>,
    error:Option<String>,deferred:bool,single_attempt:bool,
}
impl Watch{
    pub(crate) fn sync(&mut self,folder:Option<&str>,ctx:&Context){
        if self.folder.as_deref()==folder{return;}
        self.stop();
        self.folder=folder.map(str::to_owned);
        let Some(folder)=self.folder.clone() else{return;};
        let stop=Arc::new(AtomicBool::new(false));
        let signal=Arc::clone(&stop);
        let (tx,rx)=mpsc::channel();
        self.stop=Some(stop);
        self.receiver=Some(rx);
        let ctx=ctx.clone();
        let single_attempt=self.single_attempt;
        std::thread::spawn(move||{
            if let Err(error)=run(&folder,&signal,&tx,&ctx,single_attempt){
                let _=tx.send(Err(error));
            }
            // Drop the sender before waking the UI so completion is observable.
            drop(tx);
            ctx.request_repaint();
        });
    }
    fn stop(&mut self){
        if let Some(stop)=self.stop.take(){stop.store(true,Ordering::Release);}
        self.receiver=None;self.queue.clear();self.seen.clear();self.error=None;self.deferred=false;
    }
    pub(crate) fn poll(&mut self){
        loop{
            match self.receiver.as_ref().map(|rx|rx.try_recv()){
                Some(Ok(Ok(item)))=>{if self.seen.insert(item.key.clone()){self.queue.push_back(item);}},
                Some(Ok(Err(error)))=>{self.error=Some(error);self.deferred=true;},
                Some(Err(mpsc::TryRecvError::Disconnected))=>{self.receiver=None;break;},
                _=>break,
            }
        }
    }
    pub(crate) fn snapshot(&self)->Option<impl ExactSizeIterator<Item=&Candidate>>{
        (self.single_attempt&&self.folder.is_some()&&self.receiver.is_none()).then(||self.queue.iter())
    }
    pub(crate) fn selected(&self,key:&str)->Option<Candidate>{
        self.snapshot()?.find(|item|item.key==key).cloned()
    }
    pub(crate) fn defer(&mut self,error:Option<String>){
        self.deferred=true;
        if let Some(error)=error{self.error=Some(error);}
    }
    pub(crate) fn error(&self)->Option<&str>{self.error.as_deref()}
    pub(crate) fn retry_available(&self)->bool{self.deferred}
    pub(crate) fn retry(&mut self){
        self.stop();self.folder=None;self.single_attempt=false;
    }
    pub(crate) fn retry_once(&mut self){
        self.retry();self.single_attempt=true;
    }
}
impl Drop for Watch{fn drop(&mut self){self.stop();}}

#[cfg(not(windows))]
fn run(_folder:&str,_stop:&AtomicBool,_tx:&mpsc::Sender<Message>,_ctx:&Context,_single_attempt:bool)->Result<(),String>{
    Err("발주 이미지 자동 수신은 Windows에서 지원합니다.".into())
}
#[cfg(windows)]
#[derive(Clone,Copy,PartialEq,Eq)]
struct Stamp{len:u64,modified:SystemTime}
#[cfg(windows)]
fn stamp(path:&Path)->Option<Stamp>{
    let m=fs::symlink_metadata(path).ok()?;
    if !m.file_type().is_file()||m.len()==0||m.len()>MAX_FILE{return None;}
    Some(Stamp{len:m.len(),modified:m.modified().ok()?})
}
#[cfg(windows)]
fn scan(root:&Path,seen:&mut HashMap<PathBuf,(Stamp,bool)>,mut accepted:impl FnMut(&str)->Result<bool,String>,
        stop:&AtomicBool,tx:&mpsc::Sender<Message>,ctx:&Context)->Result<bool,String>{
    let mut rows=fs::read_dir(root).map_err(|e|e.to_string())?
        .collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    rows.sort_by_key(|entry|entry.file_name());
    let mut active=HashSet::new();
    let mut pending=false;
    for entry in rows{
        if stop.load(Ordering::Acquire){return Ok(false);}
        let path=entry.path();
        if !supported(&path){continue;}
        let Some(current)=stamp(&path) else{continue;};
        active.insert(path.clone());
        match seen.get(&path){
            Some((prior,true)) if *prior==current=>continue,
            Some((prior,false)) if *prior==current=>{},
            _=>{seen.insert(path,(current,false));pending=true;continue;}
        }
        // Hash only after a second unchanged observation, not during idle.
        let result=read_image(root,&path).and_then(|(actual,bytes)|{
            let key=fingerprint(&actual,&bytes);
            Ok(Candidate{root:root.to_path_buf(),path:actual,key})
        });
        // If the file changed after the observation, wait for stability
        // again rather than delivering a newly replaced file immediately.
        if stamp(&path)!=Some(current){
            seen.remove(&path);pending=true;continue;
        }
        seen.insert(path,(current,true));
        match result{
            Ok(item)=>if !accepted(&item.key)?{
                if tx.send(Ok(item)).is_err(){return Ok(false);}
                ctx.request_repaint();
            },
            Err(error)=>{
                if tx.send(Err(format!("발주 이미지 수신 실패: {error}"))).is_err(){return Ok(false);}
                ctx.request_repaint();
            }
        }
    }
    seen.retain(|path,_|active.contains(path));
    Ok(pending)
}

#[cfg(windows)]
fn run(folder:&str,stop:&AtomicBool,tx:&mpsc::Sender<Message>,ctx:&Context,single_attempt:bool)->Result<(),String>{
    let path=Path::new(folder);
    if !path.is_absolute(){return Err("발주 이미지 수신 폴더는 절대 경로여야 합니다.".into());}
    let root=path.canonicalize().map_err(|_|"발주 이미지 수신 폴더를 찾을 수 없습니다.")?;
    if !root.is_dir(){return Err("발주 이미지 수신 폴더가 아닙니다.".into());}
    let store=crate::preview_store::PreviewStore::initialize()?;
    let mut seen=HashMap::new();
    let mut due=Instant::now();
    let mut first=true;
    while !stop.load(Ordering::Acquire){
        if Instant::now()>=due{
            let pending=scan(&root,&mut seen,|key|store.folder_image_accepted(key),stop,tx,ctx)?;
            // The first explicit attempt can verify a file's stability
            // promptly; subsequent idle checks occur every five seconds.
            // Manual retry is one attempt: a second observation is only
            // needed for files seen in the first pass, never idle polling.
            if single_attempt&&(!first||!pending){break;}
            let interval=if first&&pending{Duration::from_millis(750)}else{Duration::from_secs(5)};
            first=false;
            due=Instant::now()+interval;
        }
        std::thread::sleep(due.saturating_duration_since(Instant::now()).min(Duration::from_millis(250)));
    }
    Ok(())
}

fn lock_archive_file(db:&Path)->Result<fs::File,String>{
    let db=db.canonicalize().map_err(|_|"업무 DB 경로 확인 실패")?;
    let mut name=db.as_os_str().to_os_string();name.push(".image-archive.lock");
    let path=PathBuf::from(name);
    match fs::symlink_metadata(&path){
        Ok(meta) if !meta.file_type().is_file()=>return Err("발주 이미지 보관 잠금 경로 오류".into()),
        Ok(_)=>{},
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
        Err(_)=>return Err("발주 이미지 보관 잠금 경로 확인 실패".into()),
    }
    let mut options=fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Do not permit renaming/deleting the lock while any worker holds it.
        options.share_mode(3);
    }
    let file=options.open(&path).map_err(|_|"발주 이미지 보관 잠금 열기 실패")?;
    if path.canonicalize().ok().as_ref()!=Some(&path){
        return Err("발주 이미지 보관 잠금 경로가 변경되었습니다.".into())
    }
    // Only file workers acquire this lock. Bound the wait rather than
    // indefinitely blocking a workflow acknowledgement.
    for attempt in 0..20{
        if file.try_lock().is_ok(){return Ok(file)}
        if attempt<19{std::thread::sleep(std::time::Duration::from_millis(50));}
    }
    Err("다른 발주 이미지 보관 작업이 진행 중입니다. 잠시 후 다시 시도하세요.".into())
}
fn prepare_stage(conn:&rusqlite::Connection,inbox:&str,key:&str,order_id:&str,
    intent:Option<&serde_json::Value>)->Result<(),String>{
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let id=format!("image-processing:{order_id}");
    if let Some(existing)=store::find_image_archive_job(conn,&id)?{
        if existing["imageKey"].as_str()!=Some(key)||existing["inbox"].as_str()!=Some(inbox){
            return Err("기존 발주 이미지 접수 위치 또는 식별자가 일치하지 않습니다.".into())
        }
        return Ok(())
    }
    let now=chrono::Local::now();
    // The existing notification row is a dormant write-ahead intent.
    // It is not a completed receipt and must not move or alert until the
    // separate preview database confirms ownership.
    let intent=intent.filter(|v|v["imageKey"].as_str()==Some(key)&&v["inbox"].as_str()==Some(inbox));
    let job=json!({
        "id":id,"at":now.to_rfc3339(),
        "source":"발주 이미지","tone":"error","title":"발주 이미지 처리 중 이동 미완료",
        "detail":"접수는 저장했지만 처리 중 폴더로 옮기지 못했습니다.",
        "phase":"processing","archivePending":false,"dismissed":true,"awaitingReceipt":true,
        "orderId":order_id,"imageKey":key,"inbox":inbox,
        "sourcePath":intent.and_then(|v|v["sourcePath"].as_str()),
        "day":intent.and_then(|v|v["day"].as_str()).map(str::to_owned)
            .unwrap_or_else(||now.format("%Y-%m-%d").to_string())
    });
    store::begin_image_archive(conn,&job)?;
    let saved=store::image_archive_job(conn,&id)?;
    if saved["imageKey"].as_str()!=Some(key)||saved["inbox"].as_str()!=Some(inbox){
        return Err("동시 발주 이미지 접수 기록이 일치하지 않습니다.".into())
    }
    Ok(())
}
fn confirmed_order_exists(conn:&rusqlite::Connection,id:&str)->Result<bool,String>{
    conn.query_row("SELECT EXISTS(SELECT 1 FROM core_orders WHERE id=?1 UNION ALL
        SELECT 1 FROM order_index WHERE id=?1 UNION ALL
        SELECT 1 FROM receipt_archive WHERE order_id=?1)",[id],|r|r.get(0))
        .map_err(|_|"확정 주문 이력 확인 실패".into())
}

// The existing business journal records every file-side effect before
// publication. No file I/O is performed inside the source CAS.
pub(crate) fn stage_received(order_id:&str,key:&str)->Result<(),String>{
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let preview=crate::preview_store::PreviewStore::existing_image_connection()?;
    let conn=crate::notification_center::open_notification_db(true)?;
    let _access=lock_archive_file(&crate::business_state::authorized_business_write_path()?)?;
    let intent=crate::preview_store::PreviewStore::pending_image_stage(&preview,order_id)?;
    let id=format!("image-processing:{order_id}");
    let existing=store::find_image_archive_job(&conn,&id)?;
    if !crate::preview_store::PreviewStore::owns_folder_image(&preview,key,order_id)?{
        return Err("저장된 발주 이미지 접수 식별자를 확인하지 못했습니다.".into())
    }
    if crate::preview_store::PreviewStore::pending_image_return(&preview,key,order_id)?||
        store::find_image_archive_job(&conn,&format!("image-return:{order_id}"))?.is_some(){
        return Ok(())
    }
    if !confirmed_order_exists(&conn,order_id)? &&
        !crate::preview_store::PreviewStore::read_source(&preview)?.drafts.iter().any(|row|row.id==order_id){
        return Err("현재 발주서 또는 확정 주문을 확인하지 못했습니다.".into())
    }
    if let Some(saved)=existing.as_ref().or(intent.as_ref()){
        if saved["imageKey"].as_str()!=Some(key){
            return Err("발주 이미지 식별자가 일치하지 않습니다.".into())
        }
    }
    if existing.is_none(){
        let intent=intent.as_ref().ok_or("저장된 이미지 이동 예정 기록을 찾지 못했습니다.")?;
        let inbox=intent["inbox"].as_str().ok_or("기존 발주 이미지 수신 폴더를 확인할 수 없습니다.")?;
        prepare_stage(&conn,inbox,key,order_id,Some(intent))?;
    }
    let mut job=store::image_archive_job(&conn,&id)?;
    if job["awaitingReceipt"]==true{
        job["awaitingReceipt"]=json!(false);
        job["archivePending"]=json!(true);
        job["dismissed"]=json!(false);
        store::update_image_archive(&conn,&job)?;
    }
    if job["archivePending"]==true{
        let inbox=PathBuf::from(job["inbox"].as_str().ok_or("수신 폴더 확인 실패")?);
        if let Err(error)=archive_job_at(&inbox,&mut job,|progress|store::update_image_archive(&conn,progress)){
            job["title"]=json!("발주 이미지 처리 중 이동 실패");
            job["detail"]=json!(error);
            store::update_image_archive(&conn,&job)?;
            return Err(error)
        }
        job["archivePending"]=json!(false);
        job["dismissed"]=json!(true);
        store::update_image_archive(&conn,&job)?;
    }
    crate::preview_store::PreviewStore::complete_image_stage(&preview,order_id,key)
}

pub(crate) fn return_deleted(order_id:&str,key:&str)->Result<(),String>{
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let mut preview=crate::preview_store::PreviewStore::existing_image_connection()?;
    let conn=crate::notification_center::open_notification_db(true)?;
    let _access=lock_archive_file(&crate::business_state::authorized_business_write_path()?)?;
    if crate::preview_store::PreviewStore::read_source(&preview)?.drafts.iter().any(|row|row.id==order_id)||
        confirmed_order_exists(&conn,order_id)?{
        return Err("삭제된 미확정 발주서만 반환할 수 있습니다.".into())
    }
    let id=format!("image-return:{order_id}");
    let existing=store::find_image_archive_job(&conn,&id)?;
    if crate::preview_store::PreviewStore::folder_image_returned(&preview,key,order_id)?{
        if let Some(mut job)=existing{
            if job["imageKey"].as_str()!=Some(key){return Err("반환 기록 식별자 불일치".into())}
            job["archivePending"]=json!(false);job["dismissed"]=json!(true);
            store::update_image_archive(&conn,&job)?;
        }
        return Ok(())
    }
    if !crate::preview_store::PreviewStore::pending_image_return(&preview,key,order_id)?||
        !crate::preview_store::PreviewStore::owns_folder_image(&preview,key,order_id)?{
        return Err("저장된 삭제 및 이미지 소유권 기록을 확인하지 못했습니다.".into())
    }
    if existing.is_none(){
        let stage=store::find_image_archive_job(&conn,&format!("image-processing:{order_id}"))?;
        let intent=crate::preview_store::PreviewStore::pending_image_stage(&preview,order_id)?;
        // Never infer an old image's original location from current settings.
        let record=stage.as_ref().or(intent.as_ref()).ok_or("기존 이미지 수신 위치 기록을 찾지 못했습니다.")?;
        if record["imageKey"].as_str()!=Some(key){return Err("반환 대상 이미지 식별자 불일치".into())}
        let inbox=record["inbox"].as_str().ok_or("기존 수신 폴더 확인 실패")?;
        create_return_job(&conn,order_id,key,inbox)?;
    }
    let mut job=store::image_archive_job(&conn,&id)?;
    if job["imageKey"].as_str()!=Some(key){return Err("반환 기록 식별자 불일치".into())}
    match return_image(&conn,&mut preview,&mut job){
        Ok(())=>{
            job["archivePending"]=json!(false);job["dismissed"]=json!(true);
            store::update_image_archive(&conn,&job)
        }
        Err(error)=>{
            job["title"]=json!("발주 이미지 반환 실패");
            job["detail"]=json!(error);
            store::update_image_archive(&conn,&job)?;
            Err(error)
        }
    }
}

fn create_return_job(conn:&rusqlite::Connection,order_id:&str,key:&str,inbox:&str)->Result<(),String>{
    use serde_json::json;
    let now=chrono::Local::now();
    let job=json!({"id":format!("image-return:{order_id}"),"at":now.to_rfc3339(),
        "source":"발주 이미지","tone":"error","title":"발주 이미지 반환 미완료",
        "detail":"미확정 발주서는 삭제했지만 이미지를 돌려놓지 못했습니다.",
        "phase":"return","archivePending":true,"orderId":order_id,"imageKey":key,"inbox":inbox,
        "day":now.format("%Y-%m-%d").to_string()});
    bando_data_access::notification_store::begin_image_archive(conn,&job)
}

fn return_image(conn:&rusqlite::Connection,preview:&mut rusqlite::Connection,job:&mut serde_json::Value)->Result<(),String>{
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let order_id=job["orderId"].as_str().ok_or("발주서 ID 누락")?.to_owned();
    let key=job["imageKey"].as_str().ok_or("이미지 식별자 누락")?.to_owned();
    if crate::preview_store::PreviewStore::read_source(preview)?.drafts.iter().any(|row|row.id==order_id){
        return Err("발주서가 아직 접수 목록에 있습니다.".into())
    }
    if confirmed_order_exists(conn,&order_id)?{return Err("이미 확정된 발주서의 이미지는 반환하지 않습니다.".into())}
    // A restored pending return may refer to a file already returned and
    // accepted by a different order. Never move that file again.
    if crate::preview_store::PreviewStore::folder_image_returned(preview,&key,&order_id)?{return Ok(())}
    if !crate::preview_store::PreviewStore::pending_image_return(preview,&key,&order_id)? || !crate::preview_store::PreviewStore::owns_folder_image(preview,&key,&order_id)?{
        return Err("현재 이미지 접수 소유권을 확인하지 못했습니다. 기존 파일을 유지했습니다.".into())
    }
    let inbox=PathBuf::from(job["inbox"].as_str().ok_or("수신 폴더 확인 실패")?);
    if !inbox.is_absolute(){return Err("수신 폴더 확인 실패".into())}
    let inbox=inbox.canonicalize().map_err(|_|"수신 폴더 확인 실패")?;
    let stage_id=format!("image-processing:{order_id}");
    let stage=store::find_image_archive_job(conn,&stage_id)?;
    // Cancel any outstanding stage retry before returning a file. Its
    // durable source/destination fields remain available to this job.
    let mut stage=stage;
    if let Some(stage)=stage.as_mut(){
        if stage["imageKey"].as_str()!=Some(key.as_str()){
            return Err("처리 중 이미지 식별자가 일치하지 않습니다.".into())
        }
        // If the stage was interrupted after reserving a copy, complete
        // that exact move before returning it. Never orphan its temp file.
        if stage["tempPath"].is_string()&&stage["destination"].is_null(){
            archive_job_at(&inbox,stage,|progress|store::update_image_archive(conn,progress))?;
        }
        stage["archivePending"]=json!(false);stage["dismissed"]=json!(true);
        store::update_image_archive(conn,stage)?;
    }
    if job["identityPath"].is_null(){
        if let Some(stage)=stage.as_ref(){
            if let (Some(original),Some(staged))=(stage["sourcePath"].as_str(),stage["destination"].as_str()){
                job["identityPath"]=json!(original);
                job["sourcePath"]=json!(staged);
                store::update_image_archive(conn,job)?;
            }
        }
    }
    if job["identityPath"].is_null(){
        // The first move may have failed before a destination was saved.
        // Release only an exact original image that is still in the inbox.
        let intent=crate::preview_store::PreviewStore::pending_image_stage(preview,&order_id)?;
        let path=stage.as_ref().and_then(|v|v["sourcePath"].as_str())
            .or_else(||intent.as_ref().and_then(|v|v["sourcePath"].as_str()));
        verify_unmoved_return(&inbox,path,&key)?;
    }else{
        let original=PathBuf::from(job["identityPath"].as_str().ok_or("원본 이미지 경로 오류")?);
        let staged=PathBuf::from(job["sourcePath"].as_str().ok_or("처리 중 이미지 경로 오류")?);
        // A partially completed first move may already have left the
        // original in the intake folder without any remaining stage copy.
        if job["destination"].is_null()&&verified_archive(&inbox,&original,&original,&key)
            &&matches!(fs::symlink_metadata(&staged),Err(ref e) if e.kind()==std::io::ErrorKind::NotFound){
            job["destination"]=json!(original.to_string_lossy());
            store::update_image_archive(conn,job)?;
        }else{
            archive_job_at(&inbox,job,|progress|store::update_image_archive(conn,progress))?;
        }
    }
    crate::preview_store::PreviewStore::release_returned_image(preview,&key,&order_id)
}

// The fingerprint includes the canonical original path. With a known
// path, no other image can satisfy it; scanning is only for legacy jobs.
fn verify_unmoved_return(inbox:&Path,path:Option<&str>,key:&str)->Result<(),String>{
    if let Some(path)=path{
        let path=Path::new(path);
        if path.parent()==Some(inbox)&&verified_archive(inbox,path,path,key){return Ok(())}
        return Err("반환할 기존 이미지 원본을 확인하지 못했습니다.".into())
    }
    for entry in fs::read_dir(inbox).map_err(|_|"수신 폴더 조회 실패")?{
        let path=entry.map_err(|_|"수신 파일 조회 실패")?.path();
        if let Ok((actual,bytes))=read_image(inbox,&path){
            if fingerprint(&actual,&bytes)==key{return Ok(())}
        }
    }
    Err("반환할 이미지 원본을 찾지 못했습니다.".into())
}

fn paid_orders<'a>(state:&'a serde_json::Value,group:Option<&str>)->HashSet<&'a str>{
    let mut orders:std::collections::HashMap<&str,(bool,bool,bool)>=std::collections::HashMap::new();
    for shipment in state["workflow"]["shipments"].as_array().into_iter().flatten(){
        let Some(id)=shipment["orderId"].as_str() else{continue};
        let (in_group,active,all_paid)=orders.entry(id).or_insert((false,false,true));
        *in_group|=group.is_none()||shipment["groupId"].as_str()==group;
        if shipment["legacyArchived"]!=true{
            *active=true;
            *all_paid&=shipment["step"].as_i64()==Some(4)||shipment["transferred"]==true;
        }
    }
    orders.into_iter().filter_map(|(id,(in_group,active,all_paid))|
        (in_group&&active&&all_paid).then_some(id)).collect()
}

pub(crate) fn paid_order_ids(state:&serde_json::Value,group_id:&str)->Vec<String>{
    paid_orders(state,Some(group_id)).into_iter().map(str::to_owned).collect()
}

fn create_library_job(conn:&rusqlite::Connection,state:&serde_json::Value,order_id:&str,stage:&serde_json::Value)->Result<(),String>{
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let final_id=format!("image-archive:{order_id}");
    let order=state["orders"].as_array().into_iter().flatten()
        .find(|o|o["id"].as_str()==Some(order_id));
    let client_id=order.and_then(|o|o["clientId"].as_str()).unwrap_or("");
    let client=state["clients"].as_array().into_iter().flatten()
        .find(|v|v["id"].as_str()==Some(client_id))
        .and_then(|v|v["name"].as_str()).unwrap_or("");
    let now=chrono::Local::now();
    let job=json!({
        "id":final_id,"at":now.to_rfc3339(),"source":"발주 이미지","tone":"error",
        "title":"발주 이미지 보관 미완료","detail":format!("{client}\n입금 확인은 완료했지만 이미지를 보관하지 못했습니다."),
        "phase":"library","archivePending":true,"orderId":order_id,
        "imageKey":stage["imageKey"],"inbox":stage["inbox"],
        "clientId":client_id,"client":client,"day":stage["day"]
    });
    store::begin_image_archive(conn,&job)?;
    Ok(())
}

pub(crate) fn archive_paid(ids:&[String])->Result<(),String>{
    use bando_data_access::notification_store as store;
    use crate::preview_store::PreviewStore;
    use serde_json::json;
    if ids.is_empty(){return Ok(())}
    let mut candidates=Vec::new();
    let mut missing=Vec::new();
    {
        let conn=crate::notification_center::open_notification_db(false)?;
        for id in ids{
            let existing=store::find_image_archive_job(&conn,&format!("image-archive:{id}"))?;
            if existing.as_ref().is_some_and(|job|job["archivePending"]==false){continue}
            let job=match existing{
                Some(job)=>Some(job),
                None=>store::find_image_archive_job(&conn,&format!("image-processing:{id}"))?,
            };
            if let Some(job)=job{
                let key=job["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
                candidates.push((id.as_str(),key.to_owned()));
            }else{missing.push(id.as_str());}
        }
    }
    // A text-only payment uses one read-only, targeted query. Never open
    // the writable preview connection or take the file lock for it.
    if !missing.is_empty(){
        let preview=PreviewStore::existing_image_read_connection()?;
        for intent in PreviewStore::pending_image_stages_for(&preview,&missing)?{
            let id=intent["orderId"].as_str().ok_or("발주서 ID 누락")?;
            let known=missing.iter().copied().find(|known|*known==id)
                .ok_or("저장된 이미지 이동 작업 식별자 불일치")?;
            let key=intent["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
            candidates.push((known,key.to_owned()));
        }
    }
    if candidates.is_empty(){return Ok(())}
    let preview=PreviewStore::existing_image_connection()?;
    let mut errors=Vec::new();
    let mut ready=Vec::new();
    for (id,key) in &candidates{
        // Existing stage worker owns its own cross-process lock. Do not
        // acquire the same lock recursively. It also verifies receipt ownership.
        match stage_received(id,key){
            Ok(())=>ready.push(*id),
            Err(error)=>errors.push(error),
        }
    }
    if !ready.is_empty(){
        let conn=crate::notification_center::open_notification_db(true)?;
        let _access=lock_archive_file(&crate::business_state::authorized_business_write_path()?)?;
        let state={
            let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
            let state=bando_data_access::read_v2_image_archive_projection(&tx,&ready)?;
            tx.commit().map_err(|e|e.to_string())?;
            state
        };
        let paid=paid_orders(&state,None);
        for id in ready.into_iter().filter(|id|paid.contains(id)){
            let result=(||->Result<(),String>{
                let stage=store::image_archive_job(&conn,&format!("image-processing:{id}"))?;
                let key=stage["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
                if !PreviewStore::owns_folder_image(&preview,key,id)?||
                    PreviewStore::pending_image_return(&preview,key,id)?||
                    store::find_image_archive_job(&conn,&format!("image-return:{id}"))?.is_some()||
                    !confirmed_order_exists(&conn,id)?{
                    return Err("확정된 이미지 접수 기록을 확인하지 못했습니다.".into())
                }
                if stage["archivePending"]==true||stage["destination"].is_null()||stage["sourcePath"].is_null(){
                    return Err("처리 중 이미지의 보관 위치를 확인하지 못했습니다.".into())
                }
                let final_id=format!("image-archive:{id}");
                if store::find_image_archive_job(&conn,&final_id)?.is_none(){
                    create_library_job(&conn,&state,id,&stage)?;
                }
                let mut job=store::image_archive_job(&conn,&final_id)?;
                if job["imageKey"]!=stage["imageKey"]||job["inbox"]!=stage["inbox"]{
                    return Err("공동 보관 작업의 원본 식별자가 일치하지 않습니다.".into())
                }
                if job["archivePending"]!=true{return Ok(())}
                let moved=(||->Result<(),String>{
                    if job["client"].as_str().is_none_or(|v|v.trim().is_empty()){
                        return Err("확정 거래처명을 확인하지 못했습니다.".into())
                    }
                    if job["identityPath"].is_null(){
                        job["identityPath"]=stage["sourcePath"].clone();
                        job["sourcePath"]=stage["destination"].clone();
                        store::update_image_archive(&conn,&job)?;
                    }
                    let root=if let Some(saved)=job["archiveRoot"].as_str(){
                        let path=PathBuf::from(saved);
                        if !path.is_absolute()||path.canonicalize().ok().as_ref()!=Some(&path)||!path.is_dir(){
                            return Err("기존 공동 보관함 경로를 확인하지 못했습니다. 원본을 유지했습니다.".into())
                        }
                        path
                    }else{
                        let root=crate::excel_service::archive_root(&state)?;
                        job["archiveRoot"]=json!(root.to_string_lossy());
                        store::update_image_archive(&conn,&job)?;
                        root
                    };
                    archive_job_with_removal(&root,&mut job,
                        |progress|store::update_image_archive(&conn,progress),
                        |handle,source|with_paid_removal(&conn,id,||remove_verified_source(handle,source)))
                })();
                match moved{
                    Ok(())=>{
                        job["archivePending"]=json!(false);
                        job["dismissed"]=json!(true);
                        store::update_image_archive(&conn,&job)
                    }
                    Err(error)=>{
                        job["title"]=json!("발주 이미지 보관 실패");
                        job["detail"]=json!(error);
                        store::update_image_archive(&conn,&job)?;
                        Err(error)
                    }
                }
            })();
            if let Err(error)=result{errors.push(error)}
        }
    }
    if errors.is_empty(){Ok(())}else{Err(errors.join("\n"))}
}

// Startup reconciles only durable metadata. No automatic file movement,
// inbox enumeration, OCR or new order creation.
pub(crate) fn start_archive_reconciliation(ctx:&Context){
    if !cfg!(windows)||cfg!(test){return}
    if !std::env::var("BANDO_HUB_GATEWAY").unwrap_or_else(|_|"local".into()).trim().eq_ignore_ascii_case("local"){return}
    let ctx=ctx.clone();
    std::thread::spawn(move||{
        let result=reconcile_bound_image_jobs();
        if result.is_err(){
            crate::floating_notice::publish(&ctx,"reception.folder",crate::floating_notice::Tone::Error,
                "기존 발주 이미지 보관 상태를 확인하지 못했습니다. 알림센터를 확인하세요.");
        }
        ctx.request_repaint();
    });
}

pub(crate) fn reconcile_bound_image_jobs()->Result<(),String>{
    let Ok(path)=crate::business_state::authorized_business_write_path() else{return Ok(())};
    let preview=crate::preview_store::PreviewStore::existing_image_connection()?;
    let conn=crate::notification_center::open_notification_db(true)?;
    let _access=lock_archive_file(&path)?;
    reconcile_image_jobs(&conn,&preview)
}

fn reconcile_image_jobs(conn:&rusqlite::Connection,preview:&rusqlite::Connection)->Result<(),String>{
    use crate::preview_store::PreviewStore;
    use bando_data_access::notification_store as store;
    use serde_json::json;
    let source=PreviewStore::read_source(preview)?;
    let drafts:HashSet<&str>=source.drafts.iter().map(|row|row.id.as_str()).collect();
    for (id,key) in PreviewStore::pending_image_returns(preview)?{
        if drafts.contains(id.as_str())||confirmed_order_exists(conn,&id)?||!PreviewStore::owns_folder_image(preview,&key,&id)?{continue}
        let stage=store::find_image_archive_job(conn,&format!("image-processing:{id}"))?;
        let intent=PreviewStore::pending_image_stage(preview,&id)?;
        if let Some(record)=stage.as_ref().or(intent.as_ref()){
            if record["imageKey"].as_str()!=Some(key.as_str()){return Err("반환 이미지 식별자 불일치".into())}
            let inbox=record["inbox"].as_str().ok_or("기존 수신 폴더 확인 실패")?;
            create_return_job(conn,&id,&key,inbox)?;
        }
    }
    for intent in PreviewStore::pending_image_stages(preview)?{
        let id=intent["orderId"].as_str().ok_or("발주서 ID 누락")?;
        let key=intent["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
        let inbox=intent["inbox"].as_str().ok_or("기존 수신 폴더 확인 실패")?;
        if PreviewStore::pending_image_return(preview,key,id)?||
            store::find_image_archive_job(conn,&format!("image-return:{id}"))?.is_some(){continue}
        if PreviewStore::owns_folder_image(preview,key,id)? &&
            (drafts.contains(id)||confirmed_order_exists(conn,id)?){
            prepare_stage(conn,inbox,key,id,Some(&intent))?;
        }
    }
    let mut accepted=Vec::new();
    for mut job in store::unfinished_image_processing(conn)?{
        let id=job["orderId"].as_str().ok_or("발주서 ID 누락")?.to_owned();
        let key=job["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
        if PreviewStore::pending_image_return(preview,key,&id)?||
            !PreviewStore::owns_folder_image(preview,key,&id)?||
            (!drafts.contains(id.as_str())&&!confirmed_order_exists(conn,&id)?){continue}
        if job["awaitingReceipt"]==true{
            job["awaitingReceipt"]=json!(false);
            job["archivePending"]=json!(true);
            job["dismissed"]=json!(false);
            store::update_image_archive(conn,&job)?;
        }
        accepted.push(job);
    }
    if !accepted.is_empty(){
        let ids:Vec<&str>=accepted.iter().filter_map(|job|job["orderId"].as_str()).collect();
        let state={
            let tx=conn.unchecked_transaction().map_err(|e|e.to_string())?;
            let state=bando_data_access::read_v2_image_archive_projection(&tx,&ids)?;
            tx.commit().map_err(|e|e.to_string())?;
            state
        };
        let paid=paid_orders(&state,None);
        for job in &accepted{
            let id=job["orderId"].as_str().ok_or("발주서 ID 누락")?;
            if paid.contains(id){create_library_job(conn,&state,id,job)?;}
        }
    }
    Ok(())
}

pub(crate) fn retry_archive(id:&str)->Result<(),String>{
    use bando_data_access::notification_store as store;
    let job={
        let conn=crate::notification_center::open_notification_db(false)?;
        store::image_archive_job(&conn,id)?
    };
    let order=job["orderId"].as_str().ok_or("발주서 ID 누락")?;
    let key=job["imageKey"].as_str().ok_or("이미지 식별자 누락")?;
    if job["archivePending"]!=true{return Ok(())}
    match job["phase"].as_str(){
        Some("processing")=>stage_received(order,key)?,
        Some("return")=>return_deleted(order,key)?,
        Some("library")=>archive_paid(&[order.to_owned()])?,
        _=>return Err("지원하지 않는 이미지 보관 작업".into())
    }
    let conn=crate::notification_center::open_notification_db(false)?;
    if store::image_archive_job(&conn,id)?["archivePending"]==true{
        return Err("이미지 보관 조건이 충족되지 않았습니다. 기존 파일을 유지했습니다.".into())
    }
    Ok(())
}

// Hold SQLite's write reservation only for the final irreversible removal.
// The destination has already been verified and durably recorded. A payment
// reversal committed during copying leaves both files and the pending job.
fn with_paid_removal(conn:&rusqlite::Connection,id:&str,remove:impl FnOnce()->Result<(),String>)->Result<(),String>{
    let tx=rusqlite::Transaction::new_unchecked(conn,rusqlite::TransactionBehavior::Immediate)
        .map_err(|_|"최종 이미지 보관 전 업무 DB 상태 확인 실패")?;
    let state=bando_data_access::read_v2_image_archive_projection(&tx,&[id])?;
    if !paid_orders(&state,None).contains(id)||!confirmed_order_exists(&tx,id)?{
        return Err("입금 상태가 변경되어 처리 중 이미지를 유지했습니다.".into())
    }
    remove()?;
    tx.commit().map_err(|e|e.to_string())
}

fn archive_job_at(root:&Path,job:&mut serde_json::Value,persist:impl FnMut(&serde_json::Value)->Result<(),String>)->Result<(),String>{
    archive_job_with_removal(root,job,persist,remove_verified_source)
}

#[cfg(test)]
thread_local!{
    static REVOKE_AFTER_LIBRARY_PLAN:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
#[cfg(test)]
pub(crate) fn revoke_after_library_plan_for_isolated_test(){
    REVOKE_AFTER_LIBRARY_PLAN.with(|armed|assert!(!armed.replace(true)));
}
fn archive_job_with_removal(root:&Path,job:&mut serde_json::Value,mut persist:impl FnMut(&serde_json::Value)->Result<(),String>,
    mut remove:impl FnMut(fs::File,&Path)->Result<(),String>)->Result<(),String>{
    use std::io::Write;
    use serde_json::json;
    let key=job["imageKey"].as_str().filter(|v|v.len()==64&&v.bytes().all(|b|b.is_ascii_hexdigit()))
        .ok_or("발주 이미지 식별자 오류")?.to_owned();
    let inbox_raw=job["inbox"].as_str().filter(|v|!v.trim().is_empty())
        .ok_or("기존 발주 이미지 수신 폴더를 확인할 수 없습니다.")?;
    let original_inbox=Path::new(inbox_raw).canonicalize().map_err(|_|"발주 이미지 수신 폴더 확인 실패")?;
    let processing=job["phase"]=="processing";
    let library=job["phase"]=="library";
    let returning=job["phase"]=="return";
    let inbox=if library||returning{original_inbox.join("처리 중")}else{original_inbox.clone()};
    if inbox.canonicalize().ok().as_ref()!=Some(&inbox){return Err("처리 중 폴더 경로 확인 실패".into())}
    let root=root.canonicalize().map_err(|_|"공동 저장소 경로 확인 실패")?;
    let identity=job["identityPath"].as_str().map(PathBuf::from);
    let name:String=job["client"].as_str().unwrap_or("").trim().chars().take(80).map(|c|
        if c.is_control()||"<>:\"/\\|?*".contains(c){'_'}else{c}).collect();
    let name=name.trim_matches(|c:char|c==' '||c=='.');
    let name=if name.is_empty(){"거래처"}else{name}.to_owned();
    let day=job["day"].as_str().unwrap_or("").to_owned();
    let date=chrono::NaiveDate::parse_from_str(&day,"%Y-%m-%d").map_err(|_|"이미지 보관 날짜 형식 오류")?;
    let dir=if returning{original_inbox.clone()}else if processing{original_inbox.join("처리 중")}else{
        root.join("발주 이미지").join(date.format("%Y년").to_string())
            .join(date.format("%m월").to_string()).join(&name)
    };
    if !processing&&!returning&&dir.starts_with(&original_inbox){return Err("공동 보관 폴더는 수신 폴더 외부에 있어야 합니다.".into())}
    // Check each existing component before creating its child.
    let base=if processing||returning{&original_inbox}else{&root};
    let mut current=base.to_path_buf();
    for component in dir.strip_prefix(base).map_err(|_|"보관 폴더 경로 오류")?.components(){
        current.push(component);
        match fs::create_dir(&current){
            Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
            Err(_)=>return Err("발주 이미지 보관 폴더 생성 실패".into()),
        }
        if current.canonicalize().ok().as_ref()!=Some(&current)||!current.is_dir(){
            return Err("보관 폴더 경로가 변경되었습니다.".into())
        }
    }
    let mut found=None;
    if let Some(path)=job["sourcePath"].as_str(){
        let source=PathBuf::from(path);
        if source.parent()!=Some(inbox.as_path())||!supported(&source){
            return Err("저장된 수신 원본 경로를 확인하지 못했습니다.".into())
        }
        let observed=read_archive_source(&inbox,&source);
        match observed{
            Ok((actual,bytes,handle)) if fingerprint(identity.as_deref().unwrap_or(&actual),&bytes)==key=>found=Some((actual,bytes,handle)),
            other=>{
                // After a completed copy, the original path may be reused
                // by a new image before the completion status is recorded.
                // A verified recorded destination proves that the old
                // bytes are safe; never delete the unrelated replacement.
                // An unreadable source is not evidence of a replacement.
                let absent_or_replaced=other.is_ok()||
                    matches!(fs::symlink_metadata(&source),Err(ref e) if e.kind()==std::io::ErrorKind::NotFound);
                if absent_or_replaced{
                    if let Some(dest)=job["destination"].as_str(){
                        let dest=PathBuf::from(dest);
                        if verified_archive(&dir,&dest,identity.as_deref().unwrap_or(&source),&key){return Ok(())}
                    }
                }
                return Err("수신 원본이 없거나 변경되었습니다. 기존 파일을 유지했습니다.".into())
            }
        }
    }else{
        for entry in fs::read_dir(&inbox).map_err(|_|"수신 폴더 조회 실패")?{
            let path=entry.map_err(|_|"수신 파일 조회 실패")?.path();
            if let Ok((actual,bytes))=read_image(&inbox,&path){
                if fingerprint(identity.as_deref().unwrap_or(&actual),&bytes)==key{
                    // Legacy jobs have no source path. Only acquire DELETE
                    // access for the matching file, not every scanned image.
                    let locked=read_archive_source(&inbox,&actual)?;
                    if locked.1!=bytes{return Err("발주 이미지가 변경되어 이동하지 않았습니다.".into())}
                    found=Some(locked);break;
                }
            }
        }
    }
    let (source,bytes,source_handle)=found.ok_or("확정된 발주 이미지 원본을 찾지 못했습니다.")?;
    let ext=source.extension().and_then(|v|v.to_str()).ok_or("이미지 확장자 오류")?;
    // If staging copied the file but could not remove the original, use
    // the exact original rather than creating a second inbox image.
    if returning&&job["destination"].is_null()&&job["tempPath"].is_null(){
        if let Some(original)=identity.as_ref(){
            if verified_archive(&dir,original,original,&key){
                job["destination"]=json!(original.to_string_lossy());
                persist(job)?;
            }
        }
    }
    // Retry the exact destination already recorded by this job. Never
    // equate a different order's image with this one based on bytes alone.
    if let Some(dest)=job["destination"].as_str(){
        let dest=PathBuf::from(dest);
        let _destination_guard=lock_verified_destination(&dir,&dest,identity.as_deref().unwrap_or(&source),&key)?;
        remove(source_handle,&source)?;
        return Ok(())
    }
    let return_stem=identity.as_ref().and_then(|p|p.file_stem()).and_then(|v|v.to_str()).unwrap_or("발주 이미지");
    // A job-specific hidden temporary file is reserved durably before any
    // write. Publishing it is a same-directory, non-replacing operation.
    // The verified temp's disappearance proves promotion after a crash.
    let temp=if let Some(raw)=job["tempPath"].as_str(){
        let temp=PathBuf::from(raw);
        if !valid_archive_temp(&dir,&temp){return Err("임시 보관 파일 경로 오류".into())}
        temp
    }else{
        let temp=dir.join(format!(".bando-image-{}.part",uuid::Uuid::new_v4()));
        job["sourcePath"]=json!(source.to_string_lossy());
        job["tempPath"]=json!(temp.to_string_lossy());
        persist(job)?;
        temp
    };
    let planned=job["plannedDestination"].as_str().map(PathBuf::from);
    if let Some(dest)=planned.as_ref(){
        if dest.parent()!=Some(dir.as_path())||!supported(dest){
            return Err("예약된 이미지 보관 위치 오류".into())
        }
    }
    let temp_present=match fs::symlink_metadata(&temp){
        Ok(_)=>true,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
        Err(_)=>return Err("임시 보관 파일 확인 실패".into()),
    };
    let original=identity.as_deref().unwrap_or(&source);
    // On restart, a ready temp that no longer exists with a matching
    // planned destination is the already-published copy, not a new copy.
    let promoted=if job["tempReady"]==true&&!temp_present{
        let dest=planned.clone().ok_or("예약된 이미지 보관 위치 누락")?;
        if !verified_archive(&dir,&dest,original,&key){
            return Err("이전 이미지 보관 위치를 확인하지 못했습니다. 원본을 유지했습니다.".into())
        }
        Some(dest)
    }else{
        if temp_present{
            let (actual,partial)=read_regular(&dir,&temp,true)?;
            if actual!=temp{return Err("임시 보관 파일 경로가 변경되었습니다.".into())}
            if partial!=bytes{
                // A known interrupted write can be retried, but never
                // remove an unexpected or previously verified file.
                if job["tempReady"]==true||!bytes.starts_with(&partial){
                    return Err("임시 보관 파일 내용이 변경되었습니다. 원본을 유지했습니다.".into())
                }
                fs::remove_file(&temp).map_err(|_|"미완료 임시 보관 파일 정리 실패")?;
            }
        }
        if !temp.is_file(){
            let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&temp)
                .map_err(|_|"임시 이미지 보관 파일 생성 실패")?;
            file.write_all(&bytes).and_then(|_|file.sync_all())
                .map_err(|_|"임시 이미지 보관 파일 쓰기 실패")?;
        }else{
            // Only a recovered write might have been interrupted before flush.
            let file=fs::OpenOptions::new().read(true).write(true).open(&temp)
                .map_err(|_|"임시 이미지 보관 파일 열기 실패")?;
            file.sync_all().map_err(|_|"임시 이미지 보관 파일 동기화 실패")?;
        }
        if !read_regular(&dir,&temp,false).is_ok_and(|(_,v)|v==bytes){
            return Err("임시 이미지 보관 파일 검증 실패".into())
        }
        let mut published=None;
        for n in 1..=10000{
            let suffix=if n==1{String::new()}else{format!("-{n}")};
            let stem=if returning{format!("{return_stem}{suffix}")}else if processing{format!("{key}{suffix}")}else{format!("{day}-{name}{suffix}")};
            let dest=dir.join(format!("{stem}.{ext}"));
            // The non-Windows synthetic test implementation uses a hard
            // link; recover its possible link-before-unlink interruption.
            if planned.as_ref()==Some(&dest)&&job["tempReady"]==true&&same_archive_file(&temp,&dest){
                fs::remove_file(&temp).map_err(|_|"임시 이미지 보관 파일 정리 실패")?;
                published=Some(dest);break;
            }
            match fs::symlink_metadata(&dest){
                Ok(_)=>continue,
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(_)=>return Err("이미지 보관 위치 확인 실패".into()),
            }
            job["plannedDestination"]=json!(dest.to_string_lossy());
            job["tempReady"]=json!(true);
            persist(job)?;
            // Simulate loss of the exact admission after the actual durable
            // plan but before final destination journal / source removal.
            #[cfg(test)]
            if library&&REVOKE_AFTER_LIBRARY_PLAN.with(|armed|armed.replace(false)){
                crate::license_access::revoke_active_isolated_test_gate();
            }
            match promote_archive_temp(&temp,&dest){
                Ok(())=>{published=Some(dest);break;}
                Err(_) if temp.is_file()&&fs::symlink_metadata(&dest).is_ok()=>{
                    if same_archive_file(&temp,&dest){
                        fs::remove_file(&temp).map_err(|_|"임시 이미지 보관 파일 정리 실패")?;
                        published=Some(dest);break;
                    }
                    // Another writer won the filename, never overwrite it.
                    continue
                }
                Err(_)=>return Err("이미지 보관 파일 공개 실패. 원본을 유지했습니다.".into()),
            }
        }
        published
    };
    let dest=promoted.ok_or("동일 이름의 이미지 보관 파일이 너무 많습니다.")?;
    let _destination_guard=lock_verified_destination(&dir,&dest,original,&key)?;
    job["destination"]=json!(dest.to_string_lossy());
    // Keep the verified copy even if the destination commit fails: the
    // preceding durable plan permits recovery without another copy.
    persist(job)?;
    // Windows denies concurrent write/rename/delete while the verified
    // handle is held; the final pathname reread adds no protection there.
    #[cfg(not(windows))]
    {
        let (_,latest)=read_image(&inbox,&source)?;
        if latest!=bytes{return Err("이미지가 변경되었습니다. 수신 원본과 보관 사본을 유지했습니다.".into())}
    }
    remove(source_handle,&source)?;
    Ok(())
}

// Read the exact Windows handle that will later be deleted. Check its
// normalized path and reject reparse points before reading any bytes.
#[cfg(windows)]
fn read_archive_source(root:&Path,path:&Path)->Result<(PathBuf,Vec<u8>,fs::File),String>{
    read_locked_archive_file(root,path,true)
}
#[cfg(windows)]
fn read_locked_archive_file(root:&Path,path:&Path,delete_access:bool)->Result<(PathBuf,Vec<u8>,fs::File),String>{
    use std::os::windows::{ffi::OsStringExt,fs::MetadataExt,io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    if !supported(path){return Err("지원하지 않는 발주 이미지 형식입니다.".into())}
    let metadata=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if !metadata.is_file()||metadata.file_attributes()&0x400!=0||metadata.len()==0||metadata.len()>MAX_FILE{
        return Err("발주 이미지 파일 형식 또는 크기를 확인하세요.".into())
    }
    let actual=path.canonicalize().map_err(|e|e.to_string())?;
    if actual.parent()!=Some(root){return Err("설정한 수신 폴더 밖의 파일은 읽지 않습니다.".into())}
    let mut file=if delete_access{lock_source_for_move(&actual)?}else{
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x0020_0000)
            .open(&actual).map_err(|_|"보관 사본을 잠그지 못했습니다. 원본을 유지했습니다.")?
    };
    let handle=file.as_raw_handle() as _;
    let needed=unsafe{GetFinalPathNameByHandleW(handle,std::ptr::null_mut(),0,0)};
    if needed==0||needed>32768{return Err("잠긴 원본 이미지 경로 확인 실패".into())}
    let mut name=vec![0u16;needed as usize];
    let written=unsafe{GetFinalPathNameByHandleW(handle,name.as_mut_ptr(),needed,0)};
    if written==0||written>=needed{return Err("잠긴 원본 이미지 경로 확인 실패".into())}
    let opened=PathBuf::from(std::ffi::OsString::from_wide(&name[..written as usize]));
    let locked=file.metadata().map_err(|e|e.to_string())?;
    if opened!=actual||!locked.is_file()||locked.file_attributes()&0x400!=0
        ||locked.len()!=metadata.len()||locked.modified().ok()!=metadata.modified().ok(){
        return Err("발주 이미지가 변경되어 이동하지 않았습니다.".into())
    }
    let mut bytes=Vec::with_capacity(locked.len() as usize);
    (&mut file).take(MAX_FILE+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    let after=file.metadata().map_err(|e|e.to_string())?;
    if bytes.len() as u64!=locked.len()||after.len()!=locked.len()
        ||after.modified().ok()!=locked.modified().ok()
        ||path.canonicalize().ok().as_ref()!=Some(&actual){
        return Err("발주 이미지가 변경되어 이동하지 않았습니다.".into())
    }
    Ok((actual,bytes,file))
}

#[cfg(not(windows))]
fn read_archive_source(root:&Path,path:&Path)->Result<(PathBuf,Vec<u8>,fs::File),String>{
    // Synthetic non-Windows runs have no Windows deny-write/delete handle.
    let (actual,bytes)=read_image(root,path)?;
    let file=lock_source_for_move(&actual)?;
    let (_,latest)=read_image(root,&actual)?;
    if latest!=bytes{return Err("발주 이미지가 변경되어 이동하지 않았습니다.".into())}
    Ok((actual,bytes,file))
}

#[cfg(windows)]
fn lock_source_for_move(path:&Path)->Result<fs::File,String>{
    use std::os::windows::fs::OpenOptionsExt;
    // GENERIC_READ | DELETE, FILE_SHARE_READ: no new writer or renamer.
    fs::OpenOptions::new().read(true).access_mode(0x8000_0000|0x0001_0000)
        .share_mode(1).custom_flags(0x0020_0000).open(path)
        .map_err(|_|"원본 이미지가 사용 중이거나 이동 권한이 없습니다. 원본을 유지했습니다.".into())
}
#[cfg(not(windows))]
fn lock_source_for_move(path:&Path)->Result<fs::File,String>{
    fs::File::open(path).map_err(|_|"원본 이미지 열기 실패".into())
}
#[cfg(windows)]
fn remove_verified_source(file:fs::File,_source:&Path)->Result<(),String>{
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{SetFileInformationByHandle,FILE_DISPOSITION_INFO,FileDispositionInfo};
    // Mark the very handle whose bytes were verified for deletion. Do not
    // resolve its name again after the content check.
    let info=FILE_DISPOSITION_INFO{DeleteFile:true};
    let result=unsafe{SetFileInformationByHandle(file.as_raw_handle() as _,FileDispositionInfo,
        (&info as *const FILE_DISPOSITION_INFO).cast(),std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32)};
    if result==0{return Err("보관 사본은 저장됐지만 수신 원본을 이동하지 못했습니다.".into())}
    drop(file);
    Ok(())
}
#[cfg(not(windows))]
fn remove_verified_source(file:fs::File,source:&Path)->Result<(),String>{
    drop(file);
    fs::remove_file(source).map_err(|_|"보관 사본은 저장됐지만 수신 원본을 이동하지 못했습니다.".into())
}

fn valid_archive_temp(dir:&Path,path:&Path)->bool{
    path.parent()==Some(dir)&&path.file_name().and_then(|name|name.to_str())
        .and_then(|name|name.strip_prefix(".bando-image-"))
        .and_then(|name|name.strip_suffix(".part"))
        .is_some_and(|id|uuid::Uuid::parse_str(id).is_ok())
}
#[cfg(windows)]
fn promote_archive_temp(temp:&Path,dest:&Path)->std::io::Result<()>{
    use std::os::windows::ffi::OsStrExt;
    let source:Vec<u16>=temp.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let target:Vec<u16>=dest.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // MoveFileW fails when the target already exists. Both paths are
    // in the same canonical directory, so no cross-volume move occurs.
    if unsafe{windows_sys::Win32::Storage::FileSystem::MoveFileW(source.as_ptr(),target.as_ptr())}==0{
        Err(std::io::Error::last_os_error())
    }else{Ok(())}
}
#[cfg(not(windows))]
fn promote_archive_temp(temp:&Path,dest:&Path)->std::io::Result<()>{
    fs::hard_link(temp,dest)?;
    fs::remove_file(temp)
}
#[cfg(unix)]
fn same_archive_file(a:&Path,b:&Path)->bool{
    use std::os::unix::fs::MetadataExt;
    match (fs::symlink_metadata(a),fs::symlink_metadata(b)){
        (Ok(a),Ok(b))=>a.file_type().is_file()&&b.file_type().is_file()&&a.dev()==b.dev()&&a.ino()==b.ino(),
        _=>false,
    }
}
#[cfg(not(unix))]
fn same_archive_file(_a:&Path,_b:&Path)->bool{false}

fn lock_verified_destination(dir:&Path,dest:&Path,source:&Path,key:&str)->Result<fs::File,String>{
    #[cfg(windows)]
    let (actual,bytes,file)=read_locked_archive_file(dir,dest,false)?;
    #[cfg(not(windows))]
    let (actual,bytes,file)=read_archive_source(dir,dest)?;
    if actual!=dest||fingerprint(source,&bytes)!=key{
        return Err("보관 사본 검증 실패. 원본을 유지했습니다.".into())
    }
    Ok(file)
}

fn verified_archive(dir:&Path,dest:&Path,source:&Path,key:&str)->bool{
    if dest.parent()!=Some(dir)||!supported(dest){return false}
    read_image(dir,dest).is_ok_and(|(_,bytes)|fingerprint(source,&bytes)==key)
}

#[cfg(test)]
mod folder_image_inbox_tests{
    use super::*;
    #[test]
    fn known_return_path_is_verified_without_substituting_another_image(){
        let dir=std::env::temp_dir().join(format!("bando-return-path-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.canonicalize().unwrap();
        let original=inbox.join("one.png");
        let other=inbox.join("other.png");
        fs::write(&original,b"same").unwrap();fs::write(&other,b"same").unwrap();
        let key=fingerprint(&original,b"same");
        assert!(verify_unmoved_return(&inbox,original.to_str(),&key).is_ok());
        assert!(verify_unmoved_return(&inbox,other.to_str(),&key).is_err());
        assert!(verify_unmoved_return(&inbox,None,&key).is_ok());
        fs::remove_file(&original).unwrap();
        assert!(verify_unmoved_return(&inbox,original.to_str(),&key).is_err());
        assert!(verify_unmoved_return(&inbox,None,&key).is_err());
        assert_eq!(fs::read(&other).unwrap(),b"same");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn destination_guard_denies_modification_until_verified_source_removal(){
        use serde_json::json;
        let dir=std::env::temp_dir().join(format!("bando-dest-guard-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.canonicalize().unwrap();
        let source=inbox.join("one.png");fs::write(&source,b"original").unwrap();
        let key=fingerprint(&source,b"original");
        let mut job=json!({"inbox":inbox,"imageKey":key,"sourcePath":source,"phase":"processing","day":"2026-11-30"});
        let mut destination=None;
        archive_job_with_removal(&inbox,&mut job,|progress|{
            if let Some(path)=progress["destination"].as_str(){
                let path=PathBuf::from(path);
                assert!(fs::write(&path,b"tampered").is_err());
                assert!(fs::remove_file(&path).is_err());
                destination=Some(path);
            }
            Ok(())
        },remove_verified_source).unwrap();
        assert!(!source.exists());
        let destination=destination.unwrap();
        assert_eq!(fs::read(&destination).unwrap(),b"original");
        fs::remove_file(&destination).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn payment_reversal_before_final_removal_preserves_staged_original(){
        use serde_json::json;
        let dir=std::env::temp_dir().join(format!("bando-paid-race-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.join("inbox");let shared=dir.join("shared");
        fs::create_dir(&inbox).unwrap();fs::create_dir(&shared).unwrap();
        let inbox=inbox.canonicalize().unwrap();
        let source=inbox.join("one.png");fs::write(&source,b"original").unwrap();
        let key=fingerprint(&source,b"original");
        let mut stage=json!({"inbox":inbox,"imageKey":key,"sourcePath":source,"phase":"processing","day":"2026-11-30"});
        archive_job_at(&inbox,&mut stage,|_|Ok(())).unwrap();
        let staged=PathBuf::from(stage["destination"].as_str().unwrap());
        let conn=rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,client_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,payload TEXT);
            CREATE TABLE order_index(id TEXT PRIMARY KEY);
            CREATE TABLE receipt_archive(order_id TEXT PRIMARY KEY);
            INSERT INTO core_orders VALUES('one','c','{}');").unwrap();
        let mut state=json!({"workflow":{"shipments":[{"orderId":"one","step":4}]},"settings":{}});
        conn.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        let mut job=json!({"inbox":inbox,"imageKey":key,"identityPath":source,
            "sourcePath":staged,"phase":"library","day":"2026-11-30","client":"거래처"});
        let result=archive_job_with_removal(&shared,&mut job,|progress|{
            if progress["destination"].is_string(){
                state["workflow"]["shipments"][0]["step"]=json!(3);
                conn.execute("UPDATE app_state SET payload=?1",[state.to_string()]).unwrap();
            }
            Ok(())
        },|handle,path|with_paid_removal(&conn,"one",||remove_verified_source(handle,path)));
        assert!(result.is_err());
        assert_eq!(fs::read(&staged).unwrap(),b"original");
        let dest=PathBuf::from(job["destination"].as_str().unwrap());
        assert_eq!(fs::read(&dest).unwrap(),b"original");
        state["workflow"]["shipments"][0]["step"]=json!(4);
        conn.execute("UPDATE app_state SET payload=?1",[state.to_string()]).unwrap();
        archive_job_with_removal(&shared,&mut job,|_|Ok(()),
            |handle,path|with_paid_removal(&conn,"one",||remove_verified_source(handle,path))).unwrap();
        assert!(!staged.exists());
        assert_eq!(fs::read(&dest).unwrap(),b"original");
        assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(),1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn restart_reconciles_only_owned_committed_intents_without_moving_files(){
        use serde_json::json;
        use bando_data_access::notification_store as store;
        use rusqlite::{Connection,params};
        let dir=std::env::temp_dir().join(format!("bando-reconcile-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.canonicalize().unwrap();
        let preview=Connection::open_in_memory().unwrap();
        preview.execute_batch("CREATE TABLE preview_meta(key TEXT PRIMARY KEY,value TEXT);
            CREATE TABLE folder_image_receipts(image_key TEXT PRIMARY KEY,order_id TEXT);
            CREATE TABLE working_source(id INTEGER PRIMARY KEY,raw TEXT,order_type TEXT,revision INTEGER,active_id TEXT,drafts_json TEXT);").unwrap();
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,client_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,payload TEXT);
            CREATE TABLE order_index(id TEXT PRIMARY KEY);
            CREATE TABLE receipt_archive(order_id TEXT PRIMARY KEY);").unwrap();
        let state=json!({"workflow":{"shipments":[{"orderId":"paid","step":4}]},"settings":{"excelDirectory":inbox}});
        conn.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        conn.execute("INSERT INTO core_orders VALUES('paid','c',?1)",[json!({"id":"paid","clientId":"c"}).to_string()]).unwrap();
        conn.execute("INSERT INTO core_clients VALUES('c',?1)",[json!({"id":"c","name":"합성 거래처"}).to_string()]).unwrap();
        let mut drafts=Vec::new();
        for id in ["draft","deleted","paid","unowned"]{
            let path=inbox.join(format!("{id}.png"));fs::write(&path,id.as_bytes()).unwrap();
            let key=fingerprint(&path,id.as_bytes());
            let intent=json!({"orderId":id,"imageKey":key,"inbox":inbox,"sourcePath":path,"day":"2026-11-30"});
            preview.execute("INSERT INTO preview_meta VALUES(?1,?2)",params![format!("image-stage:{id}"),intent.to_string()]).unwrap();
            if id!="unowned"{preview.execute("INSERT INTO folder_image_receipts VALUES(?1,?2)",params![key,id]).unwrap();}
            if id=="deleted"{preview.execute("INSERT INTO preview_meta VALUES('image-return:deleted',?1)",[&key]).unwrap();}
            if id=="draft"||id=="unowned"{drafts.push(json!({"id":id,"raw":id,"orderType":"AGENCY","folderImageKey":key}));}
        }
        preview.execute("INSERT INTO working_source VALUES(1,'draft','AGENCY',1,'draft',?1)",[json!(drafts).to_string()]).unwrap();
        reconcile_image_jobs(&conn,&preview).unwrap();
        let count:i64=conn.query_row("SELECT count(*) FROM hub_notifications",[],|r|r.get(0)).unwrap();
        assert_eq!(count,4);
        for id in ["image-processing:draft","image-processing:paid","image-return:deleted","image-archive:paid"]{
            assert_eq!(store::image_archive_job(&conn,id).unwrap()["archivePending"],true);
        }
        assert!(store::find_image_archive_job(&conn,"image-processing:unowned").unwrap().is_none());
        assert!(store::find_image_archive_job(&conn,"image-processing:deleted").unwrap().is_none());
        let snapshot=store::load(&conn).unwrap();
        reconcile_image_jobs(&conn,&preview).unwrap();
        assert_eq!(store::load(&conn).unwrap(),snapshot);
        for id in ["draft","deleted","paid","unowned"]{
            assert_eq!(fs::read(inbox.join(format!("{id}.png"))).unwrap(),id.as_bytes());
        }
        assert!(!inbox.join("처리 중").exists());
        assert!(!inbox.join("발주 이미지").exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn return_move_preserves_unrelated_inbox_file(){
        use serde_json::json;
        let dir=std::env::temp_dir().join(format!("bando-return-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.canonicalize().unwrap();
        let source=inbox.join("one.png");fs::write(&source,b"original").unwrap();
        let key=fingerprint(&source,b"original");
        let mut stage=json!({"inbox":inbox,"imageKey":key,"sourcePath":source,"phase":"processing","day":"2026-11-30"});
        archive_job_at(&inbox,&mut stage,|_|Ok(())).unwrap();
        let staged=PathBuf::from(stage["destination"].as_str().unwrap());
        fs::write(&source,b"replacement").unwrap();
        let mut job=json!({"inbox":inbox,"imageKey":key,"identityPath":source,
            "sourcePath":staged,"phase":"return","day":"2026-11-30"});
        assert!(archive_job_at(&inbox,&mut job,|_|Err("synthetic journal failure".into())).is_err());
        assert!(staged.exists());
        archive_job_at(&inbox,&mut job,|_|Ok(())).unwrap();
        assert_eq!(fs::read(&source).unwrap(),b"replacement");
        assert_eq!(fs::read(inbox.join("one-2.png")).unwrap(),b"original");
        assert!(!staged.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn paid_library_requires_every_active_shipment_and_preserves_stage_identity(){
        use serde_json::json;
        let state=json!({"workflow":{"shipments":[
            {"orderId":"one","groupId":"g","step":4},{"orderId":"one","groupId":"other","step":3},
            {"orderId":"two","groupId":"g","step":4},{"orderId":"two","groupId":"other","legacyArchived":true,"step":1},
            {"orderId":"three","groupId":"g","legacyArchived":true,"step":4}
        ]}});
        assert_eq!(paid_order_ids(&state,"g"),vec!["two".to_string()]);
        let dir=std::env::temp_dir().join(format!("bando-library-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.join("inbox");let shared=dir.join("shared");
        fs::create_dir(&inbox).unwrap();fs::create_dir(&shared).unwrap();
        let inbox=inbox.canonicalize().unwrap();
        let source=inbox.join("one.png");fs::write(&source,b"original").unwrap();
        let key=fingerprint(&source,b"original");
        let mut stage=json!({"inbox":inbox,"imageKey":key,"sourcePath":source,"phase":"processing","day":"2026-11-30"});
        archive_job_at(&inbox,&mut stage,|_|Ok(())).unwrap();
        let staged=PathBuf::from(stage["destination"].as_str().unwrap());
        let mut job=json!({"inbox":inbox,"imageKey":key,"identityPath":source,
            "sourcePath":staged,"phase":"library","day":"2026-11-30","client":"거래처"});
        archive_job_at(&shared,&mut job,|_|Ok(())).unwrap();
        let target=shared.join("발주 이미지").join("2026년").join("11월").join("거래처").join("2026-11-30-거래처.png");
        assert_eq!(fs::read(&target).unwrap(),b"original");
        assert!(!staged.exists());
        archive_job_at(&shared,&mut job,|_|Ok(())).unwrap();
        assert_eq!(fs::read_dir(target.parent().unwrap()).unwrap().count(),1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn processing_move_preserves_original_on_failed_journal_and_resumes_without_duplicate(){
        use serde_json::json;
        let dir=std::env::temp_dir().join(format!("bando-stage-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let inbox=dir.canonicalize().unwrap();
        let source=inbox.join("one.png");
        fs::write(&source,b"original").unwrap();
        let key=fingerprint(&source,b"original");
        let mut job=json!({"inbox":inbox,"imageKey":key,"sourcePath":source,
            "phase":"processing","day":"2026-11-30"});
        let mut durable=job.clone();
        assert!(archive_job_at(&inbox,&mut job,|progress|{
            if progress["destination"].is_string(){return Err("synthetic interrupted commit".into())}
            durable=progress.clone();Ok(())
        }).is_err());
        assert!(source.is_file());
        let dest=PathBuf::from(durable["plannedDestination"].as_str().unwrap());
        assert_eq!(dest.parent(),Some(inbox.join("처리 중").as_path()));
        assert_eq!(fs::read(&dest).unwrap(),b"original");
        archive_job_at(&inbox,&mut durable,|_|Ok(())).unwrap();
        assert!(!source.exists());
        fs::write(&source,b"replacement").unwrap();
        archive_job_at(&inbox,&mut durable,|_|Ok(())).unwrap();
        assert_eq!(fs::read(&source).unwrap(),b"replacement");
        assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(),1);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn identity_is_scoped_to_path_and_exact_bytes(){
        let a=Path::new("folder-a/one.png");
        assert_eq!(fingerprint(a,b"same"),fingerprint(a,b"same"));
        assert_ne!(fingerprint(a,b"same"),fingerprint(a,b"changed"));
        assert_ne!(fingerprint(a,b"same"),fingerprint(Path::new("folder-b/one.png"),b"same"));
        assert!(supported(Path::new("a.JPEG")));
        assert!(!supported(Path::new("a.xlsx")));
        assert!(!supported(Path::new(".hidden.png")));
    }
    #[test]
    fn changed_or_outside_image_cannot_reach_ocr(){
        let dir=std::env::temp_dir().join(format!("bando-image-inbox-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let root=dir.canonicalize().unwrap();
        let path=root.join("sample.png");
        image::RgbaImage::from_pixel(2,2,image::Rgba([255,255,255,255])).save(&path).unwrap();
        let (actual,bytes)=read_image(&root,&path).unwrap();
        let item=Candidate{root:root.clone(),path:actual.clone(),key:fingerprint(&actual,&bytes)};
        assert_eq!(item.decode().unwrap().width,2);
        fs::write(&path,b"changed").unwrap();
        assert!(item.decode().is_err());
        assert!(read_image(root.parent().unwrap(),&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn initial_and_changed_files_wait_for_two_stable_observations_and_accepted_keys_are_skipped(){
        let dir=std::env::temp_dir().join(format!("bando-watch-scan-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let root=dir.canonicalize().unwrap();
        let path=root.join("new.png");
        fs::write(&path,b"first synthetic").unwrap();
        let mut seen=HashMap::new();
        let stop=AtomicBool::new(false);
        let (tx,rx)=mpsc::channel();
        let ctx=Context::default();
        assert!(scan(&root,&mut seen,|_|Ok(false),&stop,&tx,&ctx).unwrap());
        assert!(rx.try_recv().is_err());
        assert!(!scan(&root,&mut seen,|_|Ok(false),&stop,&tx,&ctx).unwrap());
        let first=rx.try_recv().unwrap().unwrap();
        assert!(rx.try_recv().is_err());
        fs::write(&path,b"second synthetic, different size").unwrap();
        assert!(scan(&root,&mut seen,|_|Ok(false),&stop,&tx,&ctx).unwrap());
        assert!(rx.try_recv().is_err());
        assert!(!scan(&root,&mut seen,|_|Ok(false),&stop,&tx,&ctx).unwrap());
        let second=rx.try_recv().unwrap().unwrap();
        assert_ne!(first.key,second.key);
        // A new watcher (restart) sees the file, but the committed key wins.
        seen.clear();
        assert!(scan(&root,&mut seen,|key|Ok(key==second.key),&stop,&tx,&ctx).unwrap());
        assert!(!scan(&root,&mut seen,|key|Ok(key==second.key),&stop,&tx,&ctx).unwrap());
        assert!(rx.try_recv().is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn retry_discards_old_folder_queue_and_releases_deferred_state(){
        let mut watch=Watch::default();
        watch.folder=Some("old-folder".into());
        watch.defer(Some("synthetic error".into()));
        assert!(watch.retry_available());
        assert!(watch.error().is_some());
        watch.retry();
        assert!(watch.folder.is_none());
        assert!(!watch.retry_available());
        assert!(watch.error().is_none());
    }
    #[test]
    fn one_shot_lists_all_files_and_resolves_only_the_explicit_selection(){
        let mut watch=Watch::default();
        watch.retry_once();
        assert!(watch.snapshot().is_none());
        watch.folder=Some("synthetic".into());
        let (tx,rx)=mpsc::channel();
        watch.receiver=Some(rx);
        let root=PathBuf::from("synthetic");
        let first=Candidate{root:root.clone(),path:root.join("01.png"),key:"a".repeat(64)};
        let second=Candidate{root:root.clone(),path:root.join("02.png"),key:"b".repeat(64)};
        tx.send(Ok(first.clone())).unwrap();
        watch.poll();
        assert!(watch.snapshot().is_none());
        assert!(watch.selected(&first.key).is_none());
        tx.send(Ok(second.clone())).unwrap();
        drop(tx);
        watch.poll();
        assert_eq!(watch.snapshot().unwrap().map(Candidate::file_name).collect::<Vec<_>>(),["01.png","02.png"]);
        assert_eq!(watch.selected(&second.key).unwrap().source_path(),second.source_path());
        assert!(watch.selected("missing").is_none());
        assert_eq!(watch.snapshot().unwrap().len(),2);
        watch.retry();
        assert!(watch.snapshot().is_none());
        assert!(watch.selected(&second.key).is_none());
        assert!(!watch.single_attempt);
    }
}

#[cfg(all(test,windows))]
#[path="folder_image_performance.rs"]
mod folder_image_performance;
