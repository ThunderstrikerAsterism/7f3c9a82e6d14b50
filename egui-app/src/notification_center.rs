//! Global explicit-open factory-reply and image notification center.
use crate::ui_layout::geometry::UiWidthPolicyExt as _;
use eframe::egui::{self,Context,Rect,Ui};
use serde_json::Value;
use std::{sync::mpsc::{self,Receiver},time::{Duration,Instant}};
use crate::{theme,typography};
#[derive(Default)]
pub(crate) struct Center{
    open:bool,items:Vec<Value>,error:Option<String>,
    pending:Option<Receiver<Result<(Vec<Value>,Option<Vec<String>>,Option<Option<Value>>),String>>>,last:Option<Instant>,
    reply_review:Option<Value>,
    launch_warning:Option<Option<String>>,
    launch_license_reason:Option<Option<String>>,
    folder_warnings:Option<Vec<String>>,
    local_read:std::collections::HashSet<String>,
    local_hidden:std::collections::HashSet<String>,
}
enum Action{Load,Read(Option<String>),Dismiss(Option<String>),RetryImage(String),ReviewReply(Value),ApproveReply(Value)}
pub(crate) fn open_notification_db(write:bool)->Result<crate::business_state::BusinessConnection,String>{
    use rusqlite::OpenFlags;
    if !write&&!crate::settings_store::data_service_available(){
        return Err("업무 데이터가 연결되지 않았습니다.".into());
    }
    let flags=if write{OpenFlags::SQLITE_OPEN_READ_WRITE}else{OpenFlags::SQLITE_OPEN_READ_ONLY};
    let conn=crate::business_state::open_bound_business_connection(flags)?;
    Ok(conn)
}
fn folder_warning(label:&str,raw:&str)->Option<String>{
    let raw=raw.trim();
    if raw.is_empty(){return None;}
    let path=std::path::Path::new(raw);
    let reason=if !path.is_absolute(){"절대 경로가 아닙니다"}
        else if !path.is_dir(){"폴더를 찾을 수 없거나 접근할 수 없습니다"}
        else if std::fs::read_dir(path).is_err(){"폴더를 읽을 수 없습니다"}
        else{return None;};
    Some(format!("{label}: {reason}. 설정의 파일 관리에서 확인하세요."))
}
fn configured_folder_warnings(conn:&rusqlite::Connection)->Result<Vec<String>,String>{
    let mut warnings=Vec::new();
    for (key,label) in [("excelDirectory","Excel 보관함"),("factoryReplyDirectory","공장 회신 수신 폴더"),("orderImageInboxDirectory","발주 이미지 수신 폴더")]{
        let raw:Option<String>=conn.query_row(
            "SELECT json_extract(payload,?1) FROM app_state WHERE id=1",
            [format!("$.settings.{key}")],|row|row.get(0)).map_err(|e|e.to_string())?;
        if let Some(warning)=folder_warning(label,raw.as_deref().unwrap_or("")){warnings.push(warning);}
    }
    Ok(warnings)
}
impl Center{
    // During restriction, reading/closing a notification is only a view
    // preference for this process. It cannot update the business journal,
    // clear an unfinished archive, approve a reply or retry a file move.
    fn local_mark_key(item:&Value)->Option<String>{
        // A reactivated journal or a newer notification with the same ID
        // must reach the user again. Bind view preferences to this event.
        let id=item["id"].as_str()?;
        Some(serde_json::json!([id,item["at"],item["title"],item["archivePending"],item["detail"]]).to_string())
    }
    fn apply_local_marks(&mut self){
        if self.local_read.is_empty()&&self.local_hidden.is_empty(){return;}
        self.items.retain(|n|n["archivePending"]==true||
            Self::local_mark_key(n).is_none_or(|key|!self.local_hidden.contains(&key)));
        for item in &mut self.items{
            if Self::local_mark_key(item).is_some_and(|key|self.local_read.contains(&key)){
                item["read"]=serde_json::json!(true);
            }
        }
    }
    fn local_view_action(&mut self,action:&Action)->bool{
        let (id,hide)=match action{
            Action::Read(id)=>(id.as_deref(),false),
            Action::Dismiss(id)=>(id.as_deref(),true),
            _=>return false,
        };
        for item in &self.items{
            let Some(item_id)=item["id"].as_str()else{continue;};
            if id.is_some_and(|id|id!=item_id)||hide&&item["archivePending"]==true{continue;}
            let Some(key)=Self::local_mark_key(item)else{continue;};
            self.local_read.insert(key.clone());
            if hide{self.local_hidden.insert(key);}
        }
        self.apply_local_marks();
        true
    }
    fn request(&mut self,ctx:&Context,action:Action){
        if self.pending.is_some(){return;}
        if !crate::license_access::allowed()&&self.local_view_action(&action){
            ctx.request_repaint();return;
        }
        if cfg!(test){return;}
        self.last=Some(Instant::now());
        let (tx,rx)=mpsc::channel();self.pending=Some(rx);
        let ctx=ctx.clone();
        let check_folders=cfg!(windows)&&!cfg!(debug_assertions)&&self.folder_warnings.is_none();
        std::thread::spawn(move||{
            let result=(||{
                // Retry opens its own bound connections; do not hold an
                // outer connection across the file-worker lock.
                let action=match action{
                    Action::RetryImage(id)=>{
                        crate::folder_image_inbox::retry_archive(&id)?;
                        Action::Load
                    }
                    other=>other,
                };
                let conn=open_notification_db(!matches!(&action,Action::Load|Action::ReviewReply(_)|Action::ApproveReply(_)))?;
                use bando_data_access::notification_store as store;
                let mut review_change=None;
                match action{
                    Action::Load=>{},
                    Action::Read(id)=>store::mark_read(&conn,id.as_deref())?,
                    Action::Dismiss(id)=>store::dismiss(&conn,id.as_deref())?,
                    Action::RetryImage(_)=>unreachable!("retry handled before connection"),
                    Action::ReviewReply(request)=>review_change=Some(Some(crate::factory_reply_inbox::review_reply(&conn,&request)?)),
                    Action::ApproveReply(review)=>{
                        crate::factory_reply_inbox::approve_reply(&review)?;
                        review_change=Some(None);
                    },
                }
                let items=store::load(&conn)?;
                let warnings=if check_folders{Some(configured_folder_warnings(&conn)?)}else{None};
                Ok((items,warnings,review_change))
            })();
            let _=tx.send(result);ctx.request_repaint();
        });
    }
    pub fn poll(&mut self,ctx:&Context,changed:bool){
        if let Some(rx)=self.pending.as_ref(){
            match rx.try_recv(){
                Ok(result)=>{self.pending=None;match result{
                    Ok((items,warnings,review_change))=>{self.items=items;self.apply_local_marks();self.error=None;
                        if let Some(warnings)=warnings{self.folder_warnings=Some(warnings);}
                        if let Some(review)=review_change{self.reply_review=review;}
                    },
                    Err(error)=>self.error=Some(error),
                }},
                Err(mpsc::TryRecvError::Disconnected)=>{self.pending=None;self.error=Some("알림 조회 중단".into());},
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
        if !cfg!(test){
            let reason=crate::license_access::permit().err();
            if self.launch_warning.is_none()||self.launch_license_reason.as_ref()!=Some(&reason){
                self.launch_warning=Some(crate::business_state::production_write_warning());
                self.launch_license_reason=Some(reason);
            }
        }
        if !cfg!(test)&&crate::settings_store::data_service_available(){
            if changed||self.last.is_none_or(|t|t.elapsed()>=Duration::from_secs(5)){self.request(ctx,Action::Load);}
            ctx.request_repaint_after(Duration::from_secs(5));
        }
    }
    pub fn header_button(&mut self,ui:&mut Ui){
        let unread=self.items.iter().filter(|n|n["read"]!=true).count()
            + usize::from(self.launch_warning.as_ref().is_some_and(|warning|warning.is_some()))
            + self.folder_warnings.as_ref().map_or(0,Vec::len);
        let response=crate::button::notification_button(ui,unread);
        if response.clicked(){self.open=true;self.folder_warnings=None;self.request(ui.ctx(),Action::Load);}
    }
    pub fn show(&mut self,ctx:&Context,area:Rect){
        if !self.open{return;}
        let busy=self.pending.is_some();let mut close=false;let mut action=None;let mut close_review=false;
        let writable=crate::business_state::ui_business_write_available();
        let local_view_only=!crate::license_access::allowed();
        let can_mark=writable||local_view_only;
        crate::popup::modal_backdrop(ctx,"notification-center-backdrop",false);
        crate::popup::bounded_modal_window(ctx,"알림","notification-center",area,theme::MODAL_DECISION_MAX_WIDTH).show(ctx,|ui|{
                crate::popup::modal_flow_workspace(ui,|workspace|{
                    let (closed,chosen)=workspace.header_with_status_actions("알림","닫기",true,self.error.as_deref(),&[
                        (if local_view_only{"전체 숨기기"}else{"전체 삭제"},!busy&&can_mark&&self.items.iter().any(|n|n["archivePending"]!=true)),
                        ("모두 읽음",!busy&&can_mark&&!self.items.is_empty()),
                    ]);
                    match chosen{
                        Some(0)=>action=Some(Action::Dismiss(None)),
                        Some(1)=>action=Some(Action::Read(None)),
                        _=>{},
                    }
                    close=closed;
                    workspace.toolbar_list_region("notification-center-list",area.height(),|ui|{
                        if let Some(review)=&self.reply_review{
                            crate::ui_primitives::section_title(ui,"회신 배송 건 검토");
                            let origin=review["origin"].as_str().unwrap_or("");
                            let filename=review["filename"].as_str().unwrap_or("");
                            let name=review["name"].as_str().unwrap_or("");
                            ui.label(typography::body(&format!("{origin} / {filename} / {name}")));
                            let mut selected=review["selectedShipmentId"].as_str().unwrap_or("").to_owned();
                            let original=selected.clone();
                            let candidates=review["candidates"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                            if !candidates.is_empty(){
                                let label=candidates.iter().find(|c|c["shipmentId"].as_str()==Some(selected.as_str()))
                                    .map(|c|format!("{} / {}행 / {}",c["filename"].as_str().unwrap_or(""),
                                        c["exportRow"],c["items"].as_str().unwrap_or("")))
                                    .unwrap_or_else(||"연결할 배송 건 선택".into());
                                let width=ui.available_width();
                                crate::dropdown::management_dropdown(ui,label.as_str(),width,!busy,|menu|{
                                    for candidate in candidates.iter().filter(|c|c["eligible"]==true){
                                        let id=candidate["shipmentId"].as_str().unwrap_or("");
                                        let label=format!("{} / {}행 / {} / {}",candidate["filename"].as_str().unwrap_or(""),
                                            candidate["exportRow"],candidate["items"].as_str().unwrap_or(""),id);
                                        crate::dropdown::management_dropdown_option(menu,&mut selected,id.to_owned(),&label);
                                    }
                                });
                                if selected!=original{
                                    let mut request=review.clone();request["selectedShipmentId"]=serde_json::json!(selected);
                                    action=Some(Action::ReviewReply(request));
                                }
                            }
                            let confirmed=review["confirmedText"].as_str().unwrap_or("");
                            if !confirmed.is_empty(){
                                ui.add(egui::Label::new(typography::body(confirmed)).wrap());
                            }
                            ui.horizontal(|row|{
                                if crate::button::action(row,"검토 닫기",theme::ButtonRole::Standard,!busy).clicked(){close_review=true;}
                                if crate::button::action(row,"회신 정정 승인",theme::ButtonRole::Primary,
                                    !busy&&writable&&selected==original&&!confirmed.is_empty()).clicked(){
                                    action=Some(Action::ApproveReply(review.clone()));
                                }
                            });
                            return;
                        }
                        if let Some(Some(warning))=&self.launch_warning{
                            ui.label(typography::body(warning));
                        }
                        if let Some(warnings)=&self.folder_warnings{
                            for warning in warnings{ui.add(egui::Label::new(typography::body(warning)).wrap());}
                        }
                        if self.items.is_empty()&&self.launch_warning.as_ref().is_none_or(|warning|warning.is_none())
                            &&self.folder_warnings.as_ref().is_none_or(Vec::is_empty){
                            crate::ui_primitives::management_body_state_inline(ui,if busy{"조회 중"}else{"알림이 없습니다."});
                        }
                        ui.vertical(|list|{
                            crate::ui_layout::apply_spacing_role(list,crate::ui_layout::SpacingRole::WorkflowDetail);
                            for n in &self.items{
                                let text=|k:&str|n[k].as_str().unwrap_or("");
                                crate::card::section_frame().show(list,|card|{
                                    let width=card.available_width();
                                    card.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
                                    // The record identity is not competing for the remaining
                                    // width after the read/delete controls.
                                    crate::card::record_heading(card,text("title"),text("at"));
                                    // Reserve a native action row instead of the remaining vertical workspace.
                                    // Retain right alignment and narrow wrapping.
                                    card.horizontal(|row|{row.with_layout(egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),|bar|{
                                            if n["archivePending"]==true{
                                                if crate::button::action(bar,"보관 재시도",theme::ButtonRole::Standard,!busy&&writable).clicked(){action=Some(Action::RetryImage(text("id").to_owned()));}
                                            }else if crate::button::action(bar,if local_view_only{"숨기기"}else{"삭제"},theme::ButtonRole::Standard,!busy&&can_mark).clicked(){action=Some(Action::Dismiss(Some(text("id").to_owned())));}
                                            if crate::button::action_with_min_width(bar,if n["read"]==true{"읽음 완료"}else{"읽음"},theme::ButtonRole::Standard,!busy&&can_mark&&n["read"]!=true,theme::NOTIFICATION_READ_ACTION_WIDTH).clicked(){action=Some(Action::Read(Some(text("id").to_owned())));}
                                    });});
                                    if n["applied"]!=true&&!text("replyId").is_empty()&&
                                        (text("title").contains("배송 건이 여러 개")||text("title").contains("충돌"))&&
                                        crate::button::action(card,"회신 배송 건 검토",theme::ButtonRole::Standard,!busy).clicked(){
                                        action=Some(Action::ReviewReply(serde_json::json!({
                                            "id":n["replyId"],"rowNumber":n["row"]
                                        })));
                                    }
                                    crate::card::preview_surface_frame().show(card,|detail|{
                                        let width=detail.available_width();
                                        detail.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
                                        detail.add(egui::Label::new(typography::body(text("detail"))).wrap());
                                    });
                                });
                            }
                        });
                    });
                });
            });
        if close{self.open=false;}
        if close||close_review{self.reply_review=None;}
        if let Some(action)=action{self.request(ctx,action);}
    }
}



#[cfg(test)]
mod shared_notification_center_screen_geometry_tests{
    use super::*;
    use crate::ui_test_support::{test_context,begin_component_geometry,finish_component_geometry,assert_component_roles};
    #[test]
    fn license_access_notification_read_and_hide_are_local_only(){
        let ctx=test_context();
        let mut center=Center::default();
        let original=vec![
            serde_json::json!({"id":"complete","read":false,"archivePending":false}),
            serde_json::json!({"id":"pending","read":false,"archivePending":true}),
        ];
        center.items=original.clone();
        crate::license_access::with_synthetic_gate(|set|{
            set(None);
            center.request(&ctx,Action::Read(None));
            assert!(center.items.iter().all(|n|n["read"]==true));
            center.request(&ctx,Action::Dismiss(None));
            assert_eq!(center.items.len(),1);
            assert_eq!(center.items[0]["id"],"pending");
            // A real later fetch restores the durable original values;
            // applying the local view preference still cannot hide a job.
            center.items=original.clone();
            center.apply_local_marks();
            assert_eq!(center.items.len(),1);
            assert_eq!(center.items[0]["id"],"pending");
            assert_eq!(center.items[0]["read"],true);
            assert_eq!(original[0]["read"],false);
            let mut renewed=original.clone();
            renewed[0]["archivePending"]=serde_json::json!(true);
            renewed[0]["title"]=serde_json::json!("보관 재시도 필요");
            center.items=renewed;
            center.apply_local_marks();
            assert_eq!(center.items.len(),2);
            assert_eq!(center.items[0]["read"],false,"a newly reactivated job must notify again");
            assert!(center.pending.is_none(),"no database or file worker was started");
        });
    }
    #[test]
    fn folder_check_ignores_unconfigured_and_does_not_create_paths(){
        assert!(folder_warning("보관함","").is_none());
        assert!(folder_warning("보관함","relative/folder").is_some());
        let missing=std::env::temp_dir().join(format!("bando-missing-{}",uuid::Uuid::new_v4()));
        assert!(folder_warning("보관함",&missing.to_string_lossy()).is_some());
        assert!(!missing.exists());
        assert!(folder_warning("보관함",&std::env::temp_dir().to_string_lossy()).is_none());
    }
    #[test]
    fn actual_notification_popup_keeps_rects_during_read_and_error_changes(){
        use crate::ui_test_support::assert_popup_transition_geometry;
        let ctx=test_context();
        let mut center=Center{open:true,..Default::default()};
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1280.0,800.0));
        center.items=vec![serde_json::json!({
            "id":"synthetic-notice","title":"검증 알림","detail":"합성 변경 내역",
            "at":"2026-11-27","read":false
        })];
        assert_popup_transition_geometry(&ctx,screen,4,|ctx,phase|{
            center.items[0]["read"]=serde_json::json!(phase==1);
            center.error=(phase==2).then(||"검증 오류".into());
            center.show(ctx,screen);
        });
        // The real popup has stabilized. Its record title and metadata
        // must each be rendered once; the detail and action rows are separate.
        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            center.show(ctx,screen);
        });
        let visible=|caption:&str|{
            let painted=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(painted.len(),1,"record caption must be rendered exactly once: {caption}");
            let (rect,clip)=painted[0];
            assert!(rect.is_positive()&&clip.expand(0.5).contains_rect(rect),"record caption must remain readable: {caption}");
            rect
        };
        let title=visible("검증 알림");
        let metadata=visible("2026-11-27");
        let detail=visible("합성 변경 내역");
        let read=visible(if center.items[0]["read"]==true{"읽음 완료"}else{"읽음"});
        let delete=visible("삭제");
        assert!(title.bottom()<=metadata.top()+1.0,"primary identity must precede metadata");
        for action in [read,delete]{
            assert!(metadata.bottom()<=action.top()+1.0,"actions must not compete with record identity");
            assert!(action.bottom()<=detail.top()+1.0,"body must remain below record actions");
        }
    }
    #[test]
    fn actual_center_uses_shared_popup_and_buttons_in_empty_unread_and_read_states(){
        let ctx=test_context();
        let mut center=Center{open:true,..Default::default()};
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1280.0,800.0));
        for read in [None,Some(false),Some(true),None]{
            center.items=read.map(|value|vec![serde_json::json!({
                "id":"synthetic-notice","title":"검증 알림","detail":"합성 변경 내역",
                "at":"2026-11-27","read":value
            })]).unwrap_or_default();
            for frame in 0..6{
                begin_component_geometry();
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},
                    |ctx|center.show(ctx,screen));
                let components=finish_component_geometry(screen);
                if frame==5{
                    assert_component_roles(&components,&["popup","button"]);
                    assert!(center.open);
                }
            }
        }
    }
}
