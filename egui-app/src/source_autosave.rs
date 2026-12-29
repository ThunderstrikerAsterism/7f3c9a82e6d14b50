//! Serialized, nonblocking autosave of the active egui reception source.
//! This is a preview-only working source, not a confirmed business order.
//! The worker coalesces rapid edits and commits the last source on shutdown.

use crate::gateway::{BandoGateway,ReadOperation};
use serde_json::{json,Value};
use crate::preview_store::{
    OcrFeedback, PreviewStore, WorkingReception, WorkingSource
};
use eframe::egui;
use std::{
    sync::{mpsc::{self, Receiver, Sender, RecvTimeoutError}, Arc},
    thread::{self, JoinHandle},
    time::Duration,
};

/// Only one draft's source fields cross the egui -> autosave channel for
/// keystrokes. The worker retains the last complete WorkingSource and applies
/// these deltas in FIFO order before the existing 180ms disk debounce.
#[derive(Clone, Debug)]
pub struct SourceTextEdit {
    pub order_id:String,
    pub raw:String,
    pub order_type:String,
    pub source_input_method:Option<String>,
    pub last_input_method:Option<String>,
}

/// Keep the source-dependent invalidation identical for full snapshots and
/// incremental edits; manual dealer selections and edit audit survive.
pub fn update_draft_source(
    row:&mut WorkingReception,raw:&str,order_type:&str
)->bool{
    let changed=row.raw!=raw || row.order_type!=order_type;
    if changed{
        row.analysis_raw=None;
        row.analysis_evidence=None;
        row.analysis_view=None;
        row.client_match=None;
        row.pricing_preview=None;
        row.manual_model=None;
        row.working_synced=false;
        if row.client_selection.as_deref()==Some("AUTO"){
            row.client_id=None;
            row.client_selection=None;
        }
    }
    row.raw=raw.to_owned();
    row.order_type=order_type.to_owned();
    changed
}

impl SourceTextEdit{
    fn apply(self,source:&mut WorkingSource)->Result<(),String>{
        // The active ID only identifies the restart view. A queued edit
        // owns its draft ID even if a different draft is now selected.
        let active=source.active_id.as_deref()==Some(self.order_id.as_str());
        let Some(row)=source.drafts.iter_mut().find(|row|
            row.id==self.order_id
        )else{
            return Err("직접 입력 저장 대상 발주서가 없습니다.".into());
        };
        update_draft_source(row,&self.raw,&self.order_type);
        row.source_input_method=self.source_input_method;
        row.last_input_method=self.last_input_method;
        if active{
            source.raw=self.raw;
            source.order_type=self.order_type;
        }
        Ok(())
    }
}

enum Command {
    Save { source: WorkingSource, feedback: Vec<OcrFeedback>, image:Option<crate::folder_image_inbox::Candidate> },
    Edit(SourceTextEdit),
    Delete { source: WorkingSource, id:String },
    Flush,
    Shutdown,
}
impl Command{
    fn needs_ocr_client_bind(&self)->bool{
        // Source-only keystrokes never change a verified dealer assignment.
        matches!(self,Self::Save{..})
    }
}

fn merge_command(
    snapshot:&mut WorkingSource,feedback:&mut Vec<OcrFeedback>,
    command:Command
)->Result<bool,String>{
    match command{
        Command::Save{source,feedback:additional,..}=>{
            *snapshot=source;
            feedback.extend(additional);
            Ok(true)
        }
        Command::Edit(edit)=>{edit.apply(snapshot)?;Ok(true)}
        Command::Delete{..}=>Err("삭제 요청은 전용 저장 경로를 사용해야 합니다.".into()),
        Command::Flush|Command::Shutdown=>Ok(false),
    }
}

// Retire only the requested draft. The remaining active selection and all
// unrelated edits survive both a failed write and a later stale snapshot.
fn remove_draft(source:&mut WorkingSource,id:&str){
    source.drafts.retain(|row|row.id!=id);
    if source.active_id.as_deref()==Some(id){
        source.active_id=source.drafts.last().map(|row|row.id.clone());
        if let Some(row)=source.drafts.last(){
            source.raw=row.raw.clone();
            source.order_type=row.order_type.clone();
        }else{
            source.raw.clear();
        }
    }
}

fn remember_image(command:&Command,pending:&mut std::collections::HashMap<String,crate::folder_image_inbox::Candidate>){
    if let Command::Save{source,image:Some(image),..}=command{
        if let Some(id)=source.active_id.as_ref(){pending.insert(id.clone(),image.clone());}
    }
}
fn merge_worker_command(
    source:&mut WorkingSource,feedback:&mut Vec<OcrFeedback>,command:Command,
    deletion:&mut Option<String>,committed:&std::collections::HashSet<String>
)->Result<bool,String>{
    let full_snapshot=matches!(&command,Command::Save{..}|Command::Delete{..});
    let dirty=match command{
        Command::Delete{source:snapshot,id}=>{
            if deletion.is_some(){return Err("발주서 삭제가 이미 진행 중입니다.".into());}
            *source=snapshot;
            *deletion=Some(id);
            true
        }
        // A pre-acknowledgement keystroke cannot resurrect a committed draft.
        Command::Edit(edit) if committed.contains(&edit.order_id)=>true,
        command=>merge_command(source,feedback,command)?,
    };
    if dirty && full_snapshot{
        for id in committed{remove_draft(source,id);}
    }
    Ok(dirty)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum SaveFailure{
    Busy, OtherWindow, DiskFull, Permission, License, DirectoryChanged, DraftMismatch, StorageRead, Other,
}
impl SaveFailure{
    pub(crate) fn from_error(error:&str)->Self{
        let lower=error.to_ascii_lowercase();
        let has=|phrases:&[&str]|phrases.iter().any(|text|lower.contains(text));
        if has(&["라이선스 인증이 필요합니다"]){Self::License}
        else if error==crate::preview_store::DIRECTORY_ADMISSION_BUSY{Self::Busy}
        else if error==crate::preview_store::DIRECTORY_SELECTION_CHANGED{Self::DirectoryChanged}
        else if has(&["database is locked","database table is locked","database is busy","sqlite_busy","sqlite_locked"]){Self::Busy}
        else if has(&["다른 egui 창에서 원문이 변경","source autosave revision conflict"]){Self::OtherWindow}
        else if has(&["disk is full","disk full","no space left","디스크 공간 부족"]){Self::DiskFull}
        else if has(&["read-only","readonly","permission denied","access is denied","읽기 전용","권한이 없습니다"]){Self::Permission}
        else if has(&["저장 대상 발주서가 없습니다","활성 접수","현재 발주서와 일치하지 않습니다",
            "분석 근거가 일치하지 않습니다","인식 화면의 기준이 맞지 않습니다"]){Self::DraftMismatch}
        else if has(&["disk image is malformed","file is not a database","복구하세요","열기 실패"]){Self::StorageRead}
        else{Self::Other}
    }
    pub(crate) fn message(self)->&'static str{
        match self{
            Self::DirectoryChanged=>crate::preview_store::DIRECTORY_SELECTION_CHANGED,
            Self::Busy=>"다른 작업이 저장 위치를 사용 중입니다. 잠시 후 ‘저장 다시 시도’를 눌러 주세요.",
            Self::OtherWindow=>"다른 창에서 발주서를 먼저 저장했습니다. 덮어쓰지 않았습니다. 이 창을 닫기 전에 변경 내용을 따로 보관해 주세요.",
            Self::DiskFull=>"저장 공간이 부족합니다. 공간을 확보한 뒤 ‘저장 다시 시도’를 눌러 주세요.",
            Self::Permission=>"저장 위치에 쓰기 권한이 없습니다. 권한을 확인한 뒤 ‘저장 다시 시도’를 눌러 주세요.",
            Self::License=>"라이선스 인증이 필요합니다. 창을 닫지 말고 인증 후 ‘저장 다시 시도’를 눌러 주세요.",
            Self::DraftMismatch=>"수정 내용과 저장할 발주서가 일치하지 않습니다. 창을 닫지 말고 ‘저장 다시 시도’를 눌러 주세요.",
            Self::StorageRead=>"저장된 발주서를 읽지 못했습니다. 창을 닫기 전에 변경 내용을 따로 보관하고 저장 위치를 확인해 주세요.",
            Self::Other=>"변경 내용을 저장하지 못했습니다. 창을 닫지 말고 ‘저장 다시 시도’를 눌러 주세요.",
        }
    }
    pub(crate) fn can_retry(self)->bool{!matches!(self,Self::OtherWindow|Self::StorageRead)}
    pub(crate) fn diagnostic(self){
        // Only an allowlisted reason, never order IDs, contents or paths.
        eprintln!("[Asterism] reception autosave failure: {self:?}");
    }
}

#[derive(Debug)]
pub enum SaveStatus {
    Saved { revision:u64, active_id:Option<String>, raw:String, order_type:String },
    Failed(String),
    DeleteFinished { id:String, result:Result<(),String> },
    FeedbackFailed(String),
    FlushFinished(Result<(),String>),
}

// Directory refs are registered synchronously before enqueue and retired only
// after the worker acknowledges the corresponding generation. No raw order text.
type DirectoryRef=(String,&'static str,String);
fn directory_keys(source:&WorkingSource)->impl Iterator<Item=DirectoryRef>+'_{
    source.drafts.iter().flat_map(|row|[
        ("businessId",row.business_id.as_deref()),
        ("salesChannelId",row.sales_channel_id.as_deref()),
    ].into_iter().filter_map(move |(key,id)|id.filter(|id|!id.is_empty()).map(|id|(row.id.clone(),key,id.to_owned()))))
}
#[derive(Default)]
struct PendingState{
    generation:u64,
    refs:std::collections::HashMap<DirectoryRef,u64>,
}
type PendingRefs=Arc<std::sync::Mutex<PendingState>>;
fn pending_registry()->&'static std::sync::Mutex<Vec<std::sync::Weak<std::sync::Mutex<PendingState>>>>{
    static REGISTRY:std::sync::OnceLock<std::sync::Mutex<Vec<std::sync::Weak<std::sync::Mutex<PendingState>>>>>=std::sync::OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}
fn track_source(pending:&PendingRefs,source:&WorkingSource)->u64{
    let mut state=pending.lock().unwrap_or_else(|e|e.into_inner());
    state.generation=state.generation.checked_add(1).expect("source generation exhausted");
    let generation=state.generation;
    for key in directory_keys(source){state.refs.insert(key,generation);}
    generation
}
fn ack_source(pending:&PendingRefs,generation:u64){
    pending.lock().unwrap_or_else(|e|e.into_inner()).refs.retain(|_,queued|*queued>generation);
}
pub(crate) fn working_directory_refs(source:&WorkingSource)->Vec<Value>{
    let mut keys=directory_keys(source).collect::<std::collections::HashSet<_>>();
    let mut registry=pending_registry().lock().unwrap_or_else(|e|e.into_inner());
    registry.retain(|weak|{
        if let Some(state)=weak.upgrade(){
            keys.extend(state.lock().unwrap_or_else(|e|e.into_inner()).refs.keys().cloned());
            true
        }else{false}
    });
    keys.into_iter().map(|(id,key,value)|{
        let mut row=json!({"id":id});row[key]=json!(value);row
    }).collect()
}
struct QueuedCommand{command:Command,generation:u64}
pub struct SourceAutosave {
    sender: Sender<QueuedCommand>,
    pending:PendingRefs,
    results: Receiver<SaveStatus>,
    thread: Option<JoinHandle<()>>,
}

impl SourceAutosave {
    pub fn new(
        gateway: Arc<dyn BandoGateway>,
        initial_source: WorkingSource,
        ctx: egui::Context,
    ) -> Self {
        let (sender, rx) = mpsc::channel::<QueuedCommand>();
        let (updates, results) = mpsc::channel::<SaveStatus>();
        let pending=Arc::new(std::sync::Mutex::new(PendingState::default()));
        pending_registry().lock().unwrap_or_else(|e|e.into_inner()).push(Arc::downgrade(&pending));
        let worker_pending=Arc::clone(&pending);
        let worker = thread::spawn(move || {
            let mut pending_generation=0;
            let mut revision = initial_source.revision;
            let mut source=initial_source;
            let mut committed_deletes=std::collections::HashSet::new();
            let mut pending_images=std::collections::HashMap::new();
            let mut retry_required=false;
            let mut last_merge_error:Option<String>=None;
            loop {
                let Ok(first)=rx.recv() else{break};
                let mut next_command=Some(first);
                let mut feedback=Vec::new();
                let mut dirty=false;
                let mut shutdown=false;
                let mut flush=false;
                let mut deletion=None;
                let mut bind_ocr_clients=false;
                // Every command uses the same reducer, in FIFO order.
                // Debounce IO without cloning the full draft collection again.
                while let Some(QueuedCommand{command,generation})=next_command.take(){
                    shutdown|=matches!(&command,Command::Shutdown);
                    flush|=matches!(&command,Command::Flush);
                    bind_ocr_clients|=command.needs_ocr_client_bind();
                    if matches!(&command,Command::Save{..}){last_merge_error=None;}
                    remember_image(&command,&mut pending_images);
                    match merge_worker_command(&mut source,&mut feedback,command,&mut deletion,&committed_deletes){
                        Ok(changed)=>{dirty|=changed;pending_generation=pending_generation.max(generation);},
                        Err(error)=>{
                            last_merge_error=Some(error.clone());
                            let _=updates.send(SaveStatus::Failed(error));
                            ctx.request_repaint();
                        }
                    }
                    if shutdown{break;}
                    next_command=match rx.recv_timeout(Duration::from_millis(180)){
                        Ok(command)=>Some(command),
                        Err(RecvTimeoutError::Timeout)=>None,
                        Err(RecvTimeoutError::Disconnected)=>{shutdown=true;None},
                    };
                }
                if !dirty && !(flush && retry_required) {
                    if flush {
                        let _=updates.send(SaveStatus::FlushFinished(last_merge_error.clone().map_or(Ok(()),Err)));
                        ctx.request_repaint();
                    }
                    if shutdown{break;}
                    continue;
                }
                source.revision = revision;
                // The live worker snapshot remains intact until SQLite
                // acknowledges the candidate. Failure never queues a retry
                // of the destructive change through ordinary autosave.
                let candidate=deletion.as_ref().map(|id|{
                    let mut next=source.clone();
                    remove_draft(&mut next,id);
                    next
                });
                let next_source=candidate.as_ref().unwrap_or(&source);
                let images:Vec<_>=pending_images.iter().filter(|(id,image)|
                    next_source.drafts.iter().any(|row|row.id.as_str()==id.as_str()&&
                        row.folder_image_key.as_deref()==Some(image.key.as_str())))
                    .map(|(id,image)|(id.clone(),image.clone())).collect();
                let save=||gateway.save_working_source_with_images(next_source,deletion.as_deref(),&images);
                #[cfg(test)]
                let injected_failure=if let Some(root)=std::env::var_os("ASTERISM_SYNTHETIC_DIRECTORY_REVIEW_CHILD"){
                    let root=std::path::PathBuf::from(root);
                    std::fs::write(root.join("save-entered"),b"1").unwrap();
                    let deadline=std::time::Instant::now()+Duration::from_secs(35);
                    while !root.join("save-release").exists(){
                        assert!(std::time::Instant::now()<deadline,"controlled source save timeout");
                        thread::sleep(Duration::from_millis(5));
                    }
                    if root.join("save-fail").exists(){
                        std::fs::remove_file(root.join("save-fail")).unwrap();
                        std::fs::remove_file(root.join("save-release")).unwrap();
                        true
                    }else{false}
                }else{false};
                #[cfg(not(test))]
                let injected_failure=false;
                let first=if injected_failure{Err("synthetic source storage failure".into())}else{save()};
                let result=if deletion.is_none() && first.as_ref().err()
                    .is_some_and(|error|SaveFailure::from_error(error)==SaveFailure::Busy){
                    thread::sleep(Duration::from_millis(150));
                    save()
                }else{first};
                let status = match result {
                    Ok(next) if next > revision => {
                        revision = next;
                        ack_source(&worker_pending,pending_generation);
                        let accepted:Vec<_>=images.iter().filter(|(id,_)|
                            next_source.drafts.iter().any(|row|row.id==*id&&!row.raw.trim().is_empty()))
                            .map(|(id,image)|(id.clone(),image.key.clone())).collect();
                        pending_images.retain(|id,_|images.iter().any(|(known,_)|known==id)
                            &&!accepted.iter().any(|(known,_)|known==id));
                        if !accepted.is_empty(){
                            let context=ctx.clone();
                            std::thread::spawn(move||{
                                for (id,key) in accepted{
                                    if let Err(error)=crate::folder_image_inbox::stage_received(&id,&key){
                                        crate::floating_notice::publish(&context,"reception.folder",crate::floating_notice::Tone::Error,error);
                                    }
                                }
                                context.request_repaint();
                            });
                        }
                        if let Some(candidate)=candidate{
                            source=candidate;
                            if let Some(id)=deletion.as_ref(){committed_deletes.insert(id.clone());}
                        }
                        // Never collect corrections for an unpersisted
                        // reception. This local-only write is separate from
                        // production orders and has no network fallback.
                        match PreviewStore::append_ocr_feedback(&feedback) {
                            Err(error)=>{
                                let _=updates.send(SaveStatus::FeedbackFailed(error));
                            }
                            Ok(()) if !feedback.is_empty()=>{
                                // Analysis must not delay the serialized
                                // working-source save queue. Compare BOTH
                                // texts with the existing Rust order engine
                                // in an independent background worker.
                                let engine=Arc::clone(&gateway);
                                let pairs=feedback;
                                std::thread::spawn(move||{
                                    let catalog=engine.load_catalog();
                                    for pair in pairs {
                                        let result=(||->Result<(Value,Value,Option<String>),String>{
                                            let state=catalog.as_ref().map_err(Clone::clone)?;
                                            let revision=state.get("revision").and_then(|v|
                                                v.as_str().map(str::to_owned)
                                                .or_else(||v.as_u64().map(|n|n.to_string()))
                                            );
                                            let parsed_initial=engine.execute(
                                                ReadOperation::AnalyzeOrder,
                                                json!({
                                                    "raw":pair.original_text,
                                                    "state":state,
                                                    "client":Value::Null
                                                })
                                            )?;
                                            let parsed_corrected=engine.execute(
                                                ReadOperation::AnalyzeOrder,
                                                json!({
                                                    "raw":pair.corrected_text,
                                                    "state":state,
                                                    "client":Value::Null
                                                })
                                            )?;
                                            Ok((parsed_initial,parsed_corrected,revision))
                                        })();
                                        match result {
                                            Ok((initial,corrected,revision))=>{
                                                if let Err(error)=PreviewStore::store_ocr_analysis(
                                                    &pair.id,&initial,&corrected,revision
                                                ){
                                                    let _=PreviewStore::fail_ocr_analysis(
                                                        &pair.id,&error
                                                    );
                                                }
                                            }
                                            Err(error)=>{
                                                let _=PreviewStore::fail_ocr_analysis(
                                                    &pair.id,&error
                                                );
                                            }
                                        }
                                    }
                                });
                            }
                            Ok(())=>{}
                        }
                        // This runs AFTER the append, so even an OCR event
                        // whose dealer was selected before capture is tagged.
                        // Future manual client selection updates earlier
                        // samples by the same unconfirmed receipt ID.
                        if bind_ocr_clients{
                            if let Err(error)=PreviewStore::bind_verified_ocr_clients(&source){
                                let _=updates.send(SaveStatus::FeedbackFailed(error));
                            }
                        }
                        SaveStatus::Saved {
                            revision:next,
                            active_id:source.active_id.clone(),
                            raw:source.raw.clone(),
                            order_type:source.order_type.clone(),
                        }
                    }
                    Ok(_) => SaveStatus::Failed(
                        "원문 저장 revision이 증가하지 않았습니다.".to_owned()
                    ),
                    Err(error) => SaveStatus::Failed(error),
                };
                let delete_status=deletion.map(|id|SaveStatus::DeleteFinished{
                    id,result:match &status{
                        SaveStatus::Saved{..}=>Ok(()),
                        SaveStatus::Failed(error)=>Err(error.clone()),
                        _=>Err("발주서 삭제 저장 결과를 확인하지 못했습니다.".into()),
                    }
                });
                retry_required=matches!(&status,SaveStatus::Failed(_));
                let flushed=flush.then(||match &status{
                    SaveStatus::Failed(error)=>Err(error.clone()),
                    _=>last_merge_error.clone().map_or(Ok(()),Err),
                });
                let _ = updates.send(status);
                if let Some(status)=delete_status{let _=updates.send(status);}
                if let Some(result)=flushed{let _=updates.send(SaveStatus::FlushFinished(result));}
                ctx.request_repaint();
                if shutdown { break; }
            }
        });
        Self { sender, pending, results, thread: Some(worker) }
    }

    /// Lightweight direct-source edit, never a full draft collection clone.
    pub fn queue_source_edit(&self,edit:SourceTextEdit)->Result<(),String>{
        self.sender.send(QueuedCommand{command:Command::Edit(edit),generation:0})
            .map_err(|_| "egui 원문 자동저장 작업이 중단되었습니다.".to_owned())
    }

    pub fn queue_with_feedback(
        &self,source: WorkingSource,feedback:Vec<OcrFeedback>
    ) -> Result<(),String> {
        let generation=track_source(&self.pending,&source);
        self.sender.send(QueuedCommand{command:Command::Save { source, feedback, image:None },generation})
            .map_err(|_| "egui 원문 자동저장 작업이 중단되었습니다.".to_owned())
    }

    pub(crate) fn queue_image_with_feedback(&self,source:WorkingSource,feedback:Vec<OcrFeedback>,
        image:crate::folder_image_inbox::Candidate)->Result<(),String>{
        let generation=track_source(&self.pending,&source);
        self.sender.send(QueuedCommand{command:Command::Save{source,feedback,image:Some(image)},generation})
            .map_err(|_|"egui 원문 자동저장 작업이 중단되었습니다.".into())
    }

    pub fn queue_delete(&self,source:WorkingSource,id:String)->Result<(),String>{
        let generation=track_source(&self.pending,&source);
        self.sender.send(QueuedCommand{command:Command::Delete{source,id},generation})
            .map_err(|_|"egui 원문 자동저장 작업이 중단되었습니다.".to_owned())
    }

    pub fn flush(&self)->bool{
        self.sender.send(QueuedCommand{command:Command::Flush,generation:0}).is_ok()
    }

    pub fn is_finished(&self)->bool{
        self.thread.as_ref().is_none_or(|worker|worker.is_finished())
    }

    pub fn try_status(&self) -> Option<SaveStatus> {
        self.results.try_recv().ok()
    }
}

impl Drop for SourceAutosave {
    fn drop(&mut self) {
        // Order-preserving: every queued Save/Edit precedes Shutdown. The worker
        // persists the newest source before it terminates, even on app close.
        let _ = self.sender.send(QueuedCommand{command:Command::Shutdown,generation:0});
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod source_delta_tests{
    use super::*;
    use serde_json::json;

    #[test]
    fn autosave_diagnostics_are_specific_without_echoing_source_or_paths(){
        for (raw,kind,recovery) in [
            ("database is locked",SaveFailure::Busy,"잠시 후"),
            ("다른 egui 창에서 원문이 변경됐습니다.",SaveFailure::OtherWindow,"덮어쓰지 않았습니다"),
            ("database or disk is full",SaveFailure::DiskFull,"공간을 확보"),
            ("permission denied",SaveFailure::Permission,"권한을 확인"),
            (crate::license_access::DENIED,SaveFailure::License,"인증 후"),
            ("직접 입력 저장 대상 발주서가 없습니다.",SaveFailure::DraftMismatch,"저장 다시 시도"),
        ]{
            let diagnostic=SaveFailure::from_error(&format!("{raw} [private-order-path]"));
            assert_eq!(diagnostic,kind);
            assert!(diagnostic.message().contains(recovery));
            assert!(!diagnostic.message().contains("private-order-path"));
        }
        assert!(!SaveFailure::OtherWindow.can_retry());
    }

    fn draft(id:&str)->WorkingReception{
        WorkingReception{
            id:id.into(),raw:"old".into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some("old".into()),
            analysis_evidence:Some(json!({"recipients":[{"id":"r1"}]})),
            analysis_view:Some(json!({"cached":true})),
            client_match:Some(json!({"clientId":"auto"})),
            chat_handle:None,chat_title:None,
            client_id:Some("auto".into()),client_selection:Some("AUTO".into()), business_id:None,sales_channel_id:None,
            pricing_preview:Some(json!({"total":42})),
            working_version:None,working_synced:true,
            manual_model:Some(json!({"model":"old"})),
            folder_image_key:None,edit_history:vec![json!({"id":"immutable-audit"})],
        }
    }
    fn snapshot()->WorkingSource{
        WorkingSource{
            raw:"old".into(),order_type:"AGENCY".into(),revision:12,
            active_id:Some("first".into()),
            drafts:vec![draft("first"),draft("second")]
        }
    }
    fn edit(text:&str)->SourceTextEdit{
        SourceTextEdit{
            order_id:"first".into(),raw:text.into(),order_type:"AGENCY".into(),
            source_input_method:Some("DIRECT".into()),
            last_input_method:Some("DIRECT".into())
        }
    }

    #[test]
    fn repeated_keystrokes_only_mutate_active_draft_and_keep_immutable_audit(){
        let mut state=snapshot();
        let untouched=state.drafts[1].clone();
        let mut feedback=Vec::new();
        assert!(!Command::Edit(edit("o")).needs_ocr_client_bind());
        for raw in ["o","or","ord","order"]{
            assert!(merge_command(
                &mut state,&mut feedback,Command::Edit(edit(raw))
            ).unwrap());
        }
        assert_eq!(state.raw,"order");
        assert_eq!(state.revision,12);
        assert_eq!(state.drafts[0].raw,"order");
        assert_eq!(state.drafts[0].source_input_method.as_deref(),Some("DIRECT"));
        assert!(state.drafts[0].analysis_evidence.is_none());
        assert!(state.drafts[0].pricing_preview.is_none());
        assert!(state.drafts[0].manual_model.is_none());
        assert!(state.drafts[0].client_id.is_none());
        assert!(state.drafts[0].client_selection.is_none());
        assert_eq!(state.drafts[0].edit_history[0]["id"],"immutable-audit");
        assert_eq!(state.drafts[1].raw,untouched.raw);
        assert_eq!(state.drafts[1].analysis_evidence,untouched.analysis_evidence);
        assert_eq!(state.drafts[1].pricing_preview,untouched.pricing_preview);
    }

    #[test]
    fn full_snapshot_and_delta_keep_fifo_order_and_ocr_feedback(){
        let mut state=snapshot();
        let mut feedback=Vec::new();
        let correction=OcrFeedback{
            id:"fb".into(),order_id:"first".into(),client_id:None,
            original_text:"O".into(),corrected_text:"o".into(),
            learning_used:false,model_suggestion:None
        };
        let mut full=snapshot();
        full.drafts.push(draft("third"));
        full.drafts[0].client_selection=Some("MANUAL".into());
        full.drafts[0].client_id=Some("staff".into());
        assert!(Command::Save{
            source:full.clone(),feedback:Vec::new(),image:None
        }.needs_ocr_client_bind());
        assert!(merge_command(
            &mut state,&mut feedback,Command::Save{
                source:full,feedback:vec![correction],image:None
            }
        ).unwrap());
        assert!(merge_command(
            &mut state,&mut feedback,Command::Edit(edit("after save"))
        ).unwrap());
        assert_eq!(feedback.len(),1);
        assert_eq!(feedback[0].id,"fb");
        assert_eq!(state.drafts.len(),3);
        assert_eq!(state.drafts[0].raw,"after save");
        assert_eq!(state.drafts[0].client_id.as_deref(),Some("staff"));
        assert_eq!(state.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        assert!(merge_command(
            &mut state,&mut feedback,Command::Save{
                source:snapshot(),feedback:Vec::new(),image:None
            }
        ).unwrap());
        assert_eq!(state.raw,"old","later full snapshot supersedes edits");
        assert_eq!(feedback.len(),1,"OCR feedback survives coalescing");
    }

    #[test]
    fn stale_or_missing_draft_patch_refuses_without_mutating_state(){
        let mut state=snapshot();
        let mut feedback=Vec::new();
        let original=state.drafts[0].raw.clone();
        let mut wrong=edit("new");
        wrong.order_id="missing".into();
        assert!(merge_command(&mut state,&mut feedback,Command::Edit(wrong))
            .is_err());
        assert_eq!(state.raw,"old");
        assert_eq!(state.drafts[0].raw,original);
        state.active_id=Some("missing".into());
        assert!(merge_command(
            &mut state,&mut feedback,Command::Edit(SourceTextEdit{
                order_id:"missing".into(),..edit("new")
            })
        ).is_err());
        assert_eq!(state.raw,"old");
    }

    /// A real worker-thread test, not just a model-level merge assertion.
    /// Only the last source is written despite several queued keystrokes.
    struct MockAutosaveGateway{
        saved:std::sync::Mutex<Vec<WorkingSource>>,
        fail_next:std::sync::atomic::AtomicBool,
        fail_with_busy:std::sync::atomic::AtomicBool,
    }
    impl BandoGateway for MockAutosaveGateway{
        fn load_catalog(&self)->Result<Value,String>{
            Err("not needed for source-only autosave".into())
        }
        fn load_working_source(&self)->Result<WorkingSource,String>{
            Err("not needed for source-only autosave".into())
        }
        fn save_working_source(&self,source:&WorkingSource)->Result<u64,String>{
            if self.fail_with_busy.swap(false,std::sync::atomic::Ordering::SeqCst){
                return Err("database is locked".into());
            }
            if self.fail_next.swap(false,std::sync::atomic::Ordering::SeqCst){
                return Err("synthetic deletion write failure".into());
            }
            let mut saved=self.saved.lock().unwrap();
            let expected=saved.last().map(|previous|previous.revision+1)
                .unwrap_or(12);
            if source.revision!=expected{
                return Err("source autosave revision conflict".into());
            }
            saved.push(source.clone());
            Ok(expected+1)
        }
        fn execute(
            &self,_op:ReadOperation,_request:Value
        )->Result<Value,String>{
            Err("not needed for source-only autosave".into())
        }
    }

    #[test]
    fn real_worker_coalesces_source_edits_and_flushes_on_drop(){
        let gateway=Arc::new(MockAutosaveGateway{
            saved:std::sync::Mutex::new(Vec::new()),
            fail_with_busy:std::sync::atomic::AtomicBool::new(false),
            fail_next:std::sync::atomic::AtomicBool::new(false),
        });
        let adapter:Arc<dyn BandoGateway>=gateway.clone();
        let worker=SourceAutosave::new(
            adapter,snapshot(),egui::Context::default()
        );
        for text in ["a","ab","abc","완료"]{
            worker.queue_source_edit(edit(text)).unwrap();
        }
        drop(worker);
        let saved=gateway.saved.lock().unwrap();
        assert_eq!(saved.len(),1,"rapid typing must produce one disk commit");
        assert_eq!(saved[0].raw,"완료");
        assert_eq!(saved[0].drafts[0].raw,"완료");
        assert_eq!(saved[0].revision,12);
        assert_eq!(saved[0].drafts[1].raw,"old");
    }

    #[test]
    fn worker_persists_edits_by_draft_when_selection_has_already_switched(){
        let gateway=Arc::new(MockAutosaveGateway{
            saved:std::sync::Mutex::new(Vec::new()),
            fail_with_busy:std::sync::atomic::AtomicBool::new(false),
            fail_next:std::sync::atomic::AtomicBool::new(false),
        });
        let worker=SourceAutosave::new(gateway.clone(),snapshot(),egui::Context::default());
        let mut switched=snapshot();
        switched.active_id=Some("second".into());
        worker.queue_with_feedback(switched,Vec::new()).unwrap();
        worker.queue_source_edit(edit("first latest")).unwrap();
        worker.queue_source_edit(SourceTextEdit{
            order_id:"second".into(),..edit("second latest")
        }).unwrap();
        assert!(worker.flush());
        wait_flush(&worker).expect("switching the visible order must not reject an edit of another live draft");
        let saved=gateway.saved.lock().unwrap();
        let reopened=saved.last().expect("flush committed a snapshot");
        assert_eq!(reopened.active_id.as_deref(),Some("second"));
        assert_eq!(reopened.raw,"second latest");
        assert_eq!(reopened.drafts[0].raw,"first latest");
        assert_eq!(reopened.drafts[1].raw,"second latest");
    }

    #[test]
    fn autosave_retries_a_transient_lock_without_losing_the_pending_edit(){
        let gateway=Arc::new(MockAutosaveGateway{
            saved:std::sync::Mutex::new(Vec::new()),
            fail_next:std::sync::atomic::AtomicBool::new(false),
            fail_with_busy:std::sync::atomic::AtomicBool::new(true),
        });
        let worker=SourceAutosave::new(gateway.clone(),snapshot(),egui::Context::default());
        worker.queue_source_edit(edit("saved after the lock")).unwrap();
        assert!(worker.flush());
        wait_flush(&worker).unwrap();
        let saved=gateway.saved.lock().unwrap();
        assert_eq!(saved.len(),1);
        assert_eq!(saved[0].drafts[0].raw,"saved after the lock");
    }

    fn wait_status(worker:&SourceAutosave,delete:bool)->SaveStatus{
        for _ in 0..500{
            while let Some(status)=worker.try_status(){
                if (delete && matches!(&status,SaveStatus::DeleteFinished{..})) ||
                   (!delete && matches!(&status,SaveStatus::Saved{..})){
                    return status;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("source worker acknowledgement timed out");
    }

    #[test]
    fn close_flush_retries_failed_write_without_replaying_a_delete() {
        let gateway=Arc::new(MockAutosaveGateway{
            saved:std::sync::Mutex::new(Vec::new()),
            fail_with_busy:std::sync::atomic::AtomicBool::new(false),
            fail_next:std::sync::atomic::AtomicBool::new(true),
        });
        let worker=SourceAutosave::new(gateway.clone(),snapshot(),egui::Context::default());
        worker.queue_source_edit(edit("must survive restart")).unwrap();
        worker.queue_delete(snapshot(),"second".into()).unwrap();
        assert!(matches!(wait_status(&worker,true),SaveStatus::DeleteFinished{result:Err(_),..}));
        // The last non-destructive snapshot can be written, not the failed deletion.
        worker.queue_source_edit(edit("must survive restart")).unwrap();
        gateway.fail_next.store(true,std::sync::atomic::Ordering::SeqCst);
        assert!(worker.flush());
        assert!(wait_flush(&worker).is_err());
        assert!(worker.flush());
        wait_flush(&worker).unwrap();
        let saved=gateway.saved.lock().unwrap();
        assert_eq!(saved.len(),1);
        assert_eq!(saved[0].drafts.len(),2);
        assert_eq!(saved[0].raw,"must survive restart");
    }

    fn wait_flush(worker:&SourceAutosave)->Result<(),String>{
        for _ in 0..500 {
            while let Some(status)=worker.try_status(){
                if let SaveStatus::FlushFinished(result)=status{return result;}
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("source worker flush timed out");
    }

    #[test]
    fn failed_delete_is_not_replayed_and_successful_retry_cannot_be_undone_by_stale_save(){
        let gateway=Arc::new(MockAutosaveGateway{
            saved:std::sync::Mutex::new(Vec::new()),
            fail_with_busy:std::sync::atomic::AtomicBool::new(false),
            fail_next:std::sync::atomic::AtomicBool::new(true),
        });
        let adapter:Arc<dyn BandoGateway>=gateway.clone();
        let worker=SourceAutosave::new(adapter,snapshot(),egui::Context::default());
        worker.queue_delete(snapshot(),"first".into()).unwrap();
        assert!(matches!(wait_status(&worker,true),SaveStatus::DeleteFinished{id,result:Err(_)} if id=="first"));
        worker.queue_source_edit(edit("after failure")).unwrap();
        let _=wait_status(&worker,false);
        {
            let saved=gateway.saved.lock().unwrap();
            assert_eq!(saved.len(),1);
            assert_eq!(saved[0].drafts.len(),2);
            assert_eq!(saved[0].drafts[0].raw,"after failure");
        }
        let mut current=snapshot();
        current.raw="after failure".into();
        current.drafts[0].raw=current.raw.clone();
        worker.queue_delete(current.clone(),"first".into()).unwrap();
        assert!(matches!(wait_status(&worker,true),SaveStatus::DeleteFinished{id,result:Ok(())} if id=="first"));
        // This snapshot represents a normal save queued before UI observed
        // the deletion acknowledgement. It may carry unrelated newer edits.
        current.drafts[1].raw="other draft updated".into();
        worker.queue_with_feedback(current,Vec::new()).unwrap();
        let _=wait_status(&worker,false);
        drop(worker);
        let saved=gateway.saved.lock().unwrap();
        assert_eq!(saved.len(),3);
        assert_eq!(saved[1].drafts.len(),1);
        assert_eq!(saved[2].drafts.len(),1);
        assert_eq!(saved[2].drafts[0].id,"second");
        assert_eq!(saved[2].raw,"other draft updated");
        assert_eq!(saved[2].active_id.as_deref(),Some("second"));
    }

    #[test]
    fn committed_delete_filters_stale_snapshots_and_keeps_unrelated_edits(){
        let mut source=snapshot();
        let mut feedback=Vec::new();
        let mut deletion=None;
        let mut committed=std::collections::HashSet::new();
        merge_worker_command(&mut source,&mut feedback,Command::Delete{
            source:snapshot(),id:"first".into()
        },&mut deletion,&committed).unwrap();
        assert_eq!(source.drafts.len(),2,"intent alone cannot remove the draft");
        let mut candidate=source.clone();
        remove_draft(&mut candidate,deletion.as_deref().unwrap());
        assert_eq!(candidate.active_id.as_deref(),Some("second"));
        // A failed attempt discards candidate; the normal snapshot is intact.
        deletion=None;
        merge_worker_command(&mut source,&mut feedback,Command::Edit(edit("after failure")),
            &mut deletion,&committed).unwrap();
        assert_eq!(source.drafts[0].raw,"after failure");
        assert_eq!(source.drafts.len(),2);
        // A successful retry tombstones only the committed identity.
        committed.insert("first".into());
        let mut stale=snapshot();
        stale.drafts[1].raw="unrelated edit".into();
        merge_worker_command(&mut source,&mut feedback,Command::Save{
            source:stale,feedback:Vec::new(),image:None
        },&mut deletion,&committed).unwrap();
        assert_eq!(source.drafts.len(),1);
        assert_eq!(source.active_id.as_deref(),Some("second"));
        assert_eq!(source.raw,"unrelated edit");
    }

    #[test]
    fn shutdown_signal_preserves_last_pending_delta_for_worker_flush(){
        let mut state=snapshot();
        let mut feedback=Vec::new();
        assert!(merge_command(
            &mut state,&mut feedback,Command::Edit(edit("final keystroke"))
        ).unwrap());
        assert!(!merge_command(
            &mut state,&mut feedback,Command::Shutdown
        ).unwrap());
        assert_eq!(state.raw,"final keystroke");
    }
}
