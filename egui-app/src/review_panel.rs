//! Staff review: the same Rust issue projection consumed by React StaffChecks.
//! No local validation or approval decisions. Each input has a source-bound
//! background request; older results cannot replace a changed order or edit.
use std::sync::Arc;
use eframe::egui::{self,Ui};
use serde_json::{json,Value};
use crate::{
    gateway::{BandoGateway,ReadOperation},
    manual_workspace,
    preview_store::WorkingReception,
    reception_service::ReceptionAnalysis,
    theme::{ButtonRole,ReviewTone},typography,
};

#[path="review_notice.rs"]
pub(crate) mod notice;
pub(crate) use notice::{
    issue_tone,workflow_review_text,issue_instruction,pricing_registration_hint,
    show_validation_approval_action,validation_approval_request,
    show_inquiry_action,inquiry_request,INQUIRY_GUIDANCE,MODEL_RESOLUTION_GUIDANCE,
};
use notice::{model_resolution_kind,unidentified_product_caption,inherited_message_groups,
    review_caption,PRODUCT_ACTION,INQUIRY_WAIT,navigation_caption};

fn text<'a>(row:&'a Value,key:&str)->&'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}
/// The summary lives in the header, leaving the entire body for the empty state.
fn review_empty_overlay_rect(body:egui::Rect)->Option<egui::Rect>{
    (body.is_positive() && body.height()>=typography::METADATA_LINE_HEIGHT)
        .then_some(body)
}
fn remote_notice(analysis:&ReceptionAnalysis,selected_recipient:usize)->Option<&Value>{
    analysis.reference.get(selected_recipient)
        .and_then(|row|row.remote.as_ref()).filter(|decision|
            ["auto","review"].contains(&text(decision,"status")))
}
#[derive(Clone,Debug,PartialEq)]
struct ReviewKey {
    id:String,raw:String,order_type:String,client_id:Option<String>,
    recipients:Value,client_match:Value,price:Option<Value>,client_selection:Option<String>,
    document_review:Option<(Value,Value,Value)>,
    review_evidence:Value,
    business_revision:Option<u64>,
    directory:(Option<String>,Option<String>),
}
impl ReviewKey {
    // Compare the actual borrowed inputs before allocating any owned key.
    // This also catches edits in place and restored snapshots with reused IDs.
    fn matches(&self,source:&WorkingReception,analysis:&ReceptionAnalysis)->bool{
        self.directory.0==source.business_id&&self.directory.1==source.sales_channel_id&&
        self.id==source.id && self.raw==source.raw &&
        self.order_type==source.order_type && self.client_id==source.client_id &&
        &self.recipients==analysis.recognition.get("recipients").unwrap_or(&Value::Null) &&
        &self.client_match==source.client_match.as_ref().unwrap_or(&analysis.client_match) &&
        self.price.as_ref()==source.pricing_preview.as_ref() && self.client_selection==source.client_selection &&
        self.review_evidence==analysis.recognition["documentReview"] &&
        match (&self.document_review,source.manual_model.as_ref().and_then(|v|v.get("model"))){
            (None,None)=>true,
            (Some((blocks,assignments,approvals)),Some(model))=>blocks==&model["blocks"]&&
                assignments==&model["assignments"]&&approvals==&model["documentReviewApprovals"],
            _=>false
        }
    }
}

#[derive(Clone,Copy)]
enum ReviewListRow {
    Issue(usize),
    Dispatch,
    Sender,
    Remote,
    Inherited(usize),
}
pub(crate) fn review_issue_key(issue:&Value)->egui::Id{
    let issue_id=text(issue,"issueId");
    if !issue_id.is_empty(){
        return egui::Id::new(("review-issue-id",issue_id));
    }
    egui::Id::new(("review-issue-fields",text(issue,"orderId"),text(issue,"recipientId"),
        text(issue,"itemId"),text(issue,"kind"),text(issue,"linkKey"),text(issue,"resolutionSource")))
}
pub(crate) fn distinct_review_keys(keys:impl IntoIterator<Item=egui::Id>)->Vec<egui::Id>{
    let mut seen=std::collections::HashMap::new();
    keys.into_iter().map(|key|{
        let count=seen.entry(key).or_insert(0usize);
        let unique=key.with(*count);
        *count+=1;
        unique
    }).collect()
}

// A review update may remove a row entirely. Keep only its paint during the
// transition, never its old controls or an executable issue snapshot.
const REVIEW_MOVE_SECONDS:f64=0.60;
const REVIEW_EXIT_SECONDS:f64=0.45;
const REVIEW_ENTER_SECONDS:f64=0.54;
#[derive(Clone)]
struct ReviewCardPaint {
    top:f32,
    shapes:std::sync::Arc<[egui::epaint::ClippedShape]>,
}
#[derive(Clone,Default)]
pub(crate) struct ReviewListHistory {
    scope:Option<egui::Id>,
    origin_x:f32,
    width:f32,
    scale:u32,
    keys:Vec<egui::Id>,
    cards:std::collections::HashMap<egui::Id,ReviewCardPaint>,
    motion:Option<ReviewListTransition>,
}
#[derive(Clone)]
struct ReviewListTransition {
    started:f64,
    previous_keys:Vec<egui::Id>,
    previous:std::collections::HashMap<egui::Id,ReviewCardPaint>,
}
pub(crate) struct ReviewListFrame {
    scope:egui::Id,
    origin_x:f32,
    width:f32,
    scale:u32,
    origin:f32,
    keys:Vec<egui::Id>,
    cards:std::collections::HashMap<egui::Id,ReviewCardPaint>,
    motion:Option<ReviewListTransition>,
    elapsed:f64,
}
impl ReviewListFrame {
    pub(crate) fn begin(ui:&Ui,history:&std::cell::RefCell<ReviewListHistory>,scope:egui::Id,
        keys:Vec<egui::Id>,enabled:bool,verified:bool)->Option<Self>{
        // Hover previews neither animate nor disturb the live pane's history.
        if !enabled{return None;}
        // Keep captured paint and per-frame copying bounded in unusually long lists.
        if keys.len()>64 || !crate::ui_effects::full_motion(ui.ctx()){
            history.replace(ReviewListHistory::default());
            return None;
        }
        if !verified {return None;}
        let width=ui.available_width();
        let scale=crate::ui_effects::cached_paint_scale_key(ui);
        let origin=ui.cursor().min.y;
        let origin_x=ui.cursor().min.x;
        let now=ui.input(|i|i.time);
        let old=history.take();
        let mut motion=(old.scope==Some(scope)&&(old.width-width).abs()<=1.0&&old.scale==scale
            &&(old.origin_x-origin_x).abs()<=1.0)
            .then(||{
                if old.keys!=keys{
                    Some(ReviewListTransition{started:now,previous_keys:old.keys,previous:old.cards})
                }else{old.motion}
            }).flatten();
        let elapsed=motion.as_ref().map_or(REVIEW_MOVE_SECONDS,|m|(now-m.started).max(0.0));
        if elapsed>=REVIEW_MOVE_SECONDS{motion=None;}else{ui.ctx().request_repaint();}
        Some(Self{scope,origin_x,width,scale,origin,keys,cards:Default::default(),motion,elapsed})
    }
    pub(crate) fn row(frame:Option<&mut Self>,ui:&mut Ui,key:egui::Id,draw:impl FnOnce(&mut Ui,bool)){
        let Some(frame)=frame else{
            ui.push_id(key,|ui|draw(ui,true));
            return;
        };
        let ctx=ui.ctx().clone();
        let layer=ui.layer_id();
        let local_top=ui.cursor().min.y-frame.origin;
        let clip=ui.clip_rect();
        let start=ctx.graphics_mut(|g|g.entry(layer).next_idx());
        let (delta,alpha)=frame.motion.as_ref().map_or((0.0,1.0),|motion|{
            if let Some(old)=motion.previous.get(&key){
                let remaining=1.0-review_ease(frame.elapsed,REVIEW_MOVE_SECONDS);
                ((old.top-local_top)*remaining,1.0)
            }else{
                let enter=review_ease(frame.elapsed,REVIEW_ENTER_SECONDS);
                (6.0*(1.0-enter),enter)
            }
        });
        // Only visibly displaced/entering cards are noninteractive. A stable
        // card and the panel header remain usable throughout nearby motion.
        let still=delta.abs()<=0.5&&alpha>=0.99;
        ui.push_id(key,|ui|{
            if !still{
                let opacity=ui.opacity();
                ui.disable();
                ui.set_opacity(opacity);
            }
            draw(ui,still);
        });
        if delta.abs()>0.0 || alpha<1.0{
            ctx.graphics_mut(|g|{
                let list=g.entry(layer);
                let end=list.next_idx();
                for index in start.0..end.0{
                    list.mutate_shape(egui::layers::ShapeIdx(index),|entry|{
                        let shift=egui::vec2(0.0,delta);
                        entry.clip_rect=entry.clip_rect.translate(shift).intersect(clip);
                        entry.shape.translate(shift);
                        crate::ui_effects::fade_paint_shape(&mut entry.shape,alpha);
                    });
                }
            });
        }
        // Capture what is actually visible, so a second accepted update can
        // start from the displayed positions even if this motion is unfinished.
        let shapes=ctx.graphics(|g|{
            g.get(layer).filter(|list|list.next_idx().0.saturating_sub(start.0)<=128)
                .map(|list|list.all_entries().skip(start.0)
                .filter(|entry|entry.clip_rect.intersect(clip).is_positive())
                .map(|entry|{
                    let mut entry=entry.clone();
                    let shift=egui::vec2(0.0,-frame.origin);
                    entry.shape.translate(shift);
                    entry.clip_rect=entry.clip_rect.translate(shift);
                    entry
                }).collect::<Vec<_>>().into())
                .unwrap_or_else(||Vec::new().into())
        });
        frame.cards.insert(key,ReviewCardPaint{top:local_top+delta,shapes});
    }
    pub(crate) fn finish(self,ui:&Ui,history:&std::cell::RefCell<ReviewListHistory>){
        if let Some(motion)=self.motion.as_ref().filter(|_|self.elapsed<REVIEW_EXIT_SECONDS){
            let clip=ui.clip_rect();
            let exit=review_ease(self.elapsed,REVIEW_EXIT_SECONDS);
            let offset=egui::vec2(0.0,self.origin-6.0*exit);
            let alpha=1.0-exit;
            ui.ctx().graphics_mut(|g|{
                let list=g.entry(ui.layer_id());
                for key in &motion.previous_keys{
                    if self.cards.contains_key(key){continue;}
                    let Some(old)=motion.previous.get(key)else{continue;};
                    for entry in old.shapes.iter(){
                        let clipped=entry.clip_rect.translate(offset).intersect(clip);
                        if !clipped.is_positive(){continue;}
                        let mut shape=entry.shape.clone();
                        shape.translate(offset);
                        crate::ui_effects::fade_paint_shape(&mut shape,alpha);
                        list.add(clipped,shape);
                    }
                }
            });
        }
        history.replace(ReviewListHistory{
            scope:Some(self.scope),origin_x:self.origin_x,width:self.width,scale:self.scale,keys:self.keys,
            cards:self.cards,motion:self.motion,
        });
    }
}
fn review_ease(elapsed:f64,duration:f64)->f32{
    crate::ui_effects::ease_out_cubic(crate::ui_effects::progress(elapsed,0.0,duration))
}
#[derive(Default)]
pub struct ReviewPanel {
    key:Option<ReviewKey>,
    pending:crate::screen_refresh::ReadRefresh<(Vec<Value>,Result<(String,String),String>,Option<Vec<Value>>)>,
    dispatch_senders:Option<Vec<Value>>,
    dispatch_choice:Option<Value>,
    dispatch_choice_stale:bool,
    draft_message:Option<Result<(String,String),String>>,
    issues:Vec<Value>,
    action_indices:Vec<usize>,
    fact_indices:Vec<usize>,
    inherited_indices:Vec<usize>,
    list_motion:std::cell::RefCell<ReviewListHistory>,
    ready:bool,
    error:Option<String>,
}
#[derive(Debug)]
pub enum Action {
    ToggleSender,
    SelectDispatchSender(String),
    ClearDispatchSenderChoice,
    OpenAliases(String),
    Navigate{kind:String,recipient_id:String,item_id:Option<String>,
        link_key:Option<String>},
    ChooseClient(String),
    ChooseSalesDirectory{business_id:String,sales_channel_id:Option<String>},
    ChooseRecommendedProduct{recipient_id:String,item_id:String,product_id:String,variant_id:String,representative_group_id:Option<String>},
    OpenFreightRate(Value),
    Candidate{recipient_id:String,field:String,value:String},
    AddressReview{recipient_id:String,request:Value},
    ApproveOne{recipient_id:String,item_id:String},
    CancelApproval{recipient_id:String,item_id:String},
    ValidationApproval{recipient_id:String,request:Value,cancel:bool},
    CustomerInquiry{recipient_id:String,request:Value,cancel:bool},
}
fn find_dispatch_candidate<'a>(list:&'a [Value],id:&str)->Option<&'a Value>{
    if id.trim().is_empty(){return None;}
    let mut matches=list.iter().filter(|entry|text(entry,"id")==id);
    let first=matches.next()?;
    matches.next().is_none().then_some(first)
}
impl ReviewPanel {
    pub fn clear(&mut self){*self=Self::default();}
    fn dispatch_choices_for(&self,source:&WorkingReception)->Option<&[Value]>{
        let key=self.key.as_ref()?;
        if !self.ready()||key.id!=source.id||key.raw!=source.raw||key.client_id!=source.client_id||
            key.order_type!=source.order_type||key.directory.0!=source.business_id||
            key.directory.1!=source.sales_channel_id{return None;}
        self.dispatch_senders.as_deref()
    }
    pub fn dispatch_candidate_for(&self,source:&WorkingReception,id:&str)->Option<Value>{
        find_dispatch_candidate(self.dispatch_choices_for(source)?,id).cloned()
    }
    pub fn restore_dispatch_choice(&mut self,source:&WorkingReception,remembered:Option<&Value>){
        let Some(list)=self.dispatch_choices_for(source)else{
            self.dispatch_choice=None;
            self.dispatch_choice_stale=false;
            return;
        };
        self.dispatch_choice=remembered.and_then(|saved|
            find_dispatch_candidate(list,text(saved,"id")).filter(|current|*current==saved)).cloned();
        self.dispatch_choice_stale=remembered.is_some()&&self.dispatch_choice.is_none();
    }
    pub fn can_clear_dispatch_choice(&self,source:&WorkingReception)->bool{
        self.dispatch_choice_stale&&self.dispatch_choices_for(source).is_some_and(|list|list.is_empty())
    }
    fn replace_issues(&mut self,issues:Vec<Value>){
        self.action_indices.clear();
        self.fact_indices.clear();
        self.inherited_indices.clear();
        let specific_addresses=issues.iter().filter(|issue|
            text(issue,"kind")=="ADDRESS_REVIEW"&&issue["inquiryBasis"].is_object())
            .map(|issue|text(issue,"recipientId")).collect::<std::collections::HashSet<_>>();
        for (index,issue) in issues.iter().enumerate(){
            // Keep the native issue for input validation; show one review
            // card per unresolved address rather than two competing prompts.
            if text(issue,"severity")!="INFO"&&text(issue,"kind")=="ADDRESS"
                &&!issue["canCancelInquiry"].as_bool().unwrap_or(false)
                &&specific_addresses.contains(text(issue,"recipientId")){continue;}
            if text(issue,"severity")!="INFO"{self.action_indices.push(index);}
            else if text(issue,"kind")=="APPLIED" &&
                text(issue,"resolutionSource")=="코어" &&
                text(issue,"title")=="공통 상품 자동 적용"{
                self.inherited_indices.push(index);
            }else{self.fact_indices.push(index);}
        }
        self.issues=issues;
    }
    pub fn refresh(
        &mut self,ctx:&egui::Context,gateway:Arc<dyn BandoGateway>,
        source:Option<&WorkingReception>,analysis:Option<&ReceptionAnalysis>,business_revision:Option<u64>,
    ){
        self.refresh_inner(ctx,gateway,source,analysis,business_revision,true);
    }
    pub fn refresh_preview(&mut self,ctx:&egui::Context,gateway:Arc<dyn BandoGateway>,
        source:Option<&WorkingReception>,analysis:Option<&ReceptionAnalysis>,business_revision:Option<u64>){
        self.refresh_inner(ctx,gateway,source,analysis,business_revision,false);
    }
    fn applicable_to(source:&WorkingReception)->bool{
        (source.raw.trim().is_empty() && source.manual_model.as_ref()
            .is_some_and(|saved|text(saved,"mode")=="DIRECT"))
        || (source.analysis_raw.as_deref()==Some(source.raw.as_str())&&source.analysis_evidence.is_some())
    }
    /// A view may first publish when its review is ready, failed, or does
    /// not apply. Do not accept a result for a former draft/revision.
    pub(crate) fn settled_for(&self,source:&WorkingReception,analysis:&ReceptionAnalysis,
        business_revision:Option<u64>)->bool{
        !Self::applicable_to(source)||
            ((self.ready()||self.error.is_some())&&self.key.as_ref().is_some_and(|key|
                key.matches(source,analysis)&&key.business_revision==business_revision))
    }
    fn refresh_inner(
        &mut self,ctx:&egui::Context,gateway:Arc<dyn BandoGateway>,
        source:Option<&WorkingReception>,analysis:Option<&ReceptionAnalysis>,business_revision:Option<u64>,render_message:bool,
    ){
        let (Some(source),Some(analysis))=(source,analysis) else {
            self.clear();return;
        };
        let direct=source.raw.trim().is_empty() && source.manual_model.as_ref()
            .is_some_and(|saved|text(saved,"mode")=="DIRECT");
        if !Self::applicable_to(source){
            self.clear();return;
        }
        if !self.key.as_ref().is_some_and(|key|key.matches(source,analysis)&&key.business_revision==business_revision){
        let key=ReviewKey{
            id:source.id.clone(),raw:source.raw.clone(),
            order_type:source.order_type.clone(),client_id:source.client_id.clone(),
            recipients:analysis.recognition.get("recipients").cloned().unwrap_or(Value::Null),
            client_match:source.client_match.clone().unwrap_or_else(||analysis.client_match.clone()),
            price:source.pricing_preview.clone(),client_selection:source.client_selection.clone(),business_revision,
            directory:(source.business_id.clone(),source.sales_channel_id.clone()),
            review_evidence:analysis.recognition["documentReview"].clone(),
            document_review:source.manual_model.as_ref().and_then(|v|v.get("model")).map(|v|
                (v["blocks"].clone(),v["assignments"].clone(),v["documentReviewApprovals"].clone())),
        };
            let same_source=self.key.as_ref().is_some_and(|last|
                last.id==key.id && last.raw==key.raw);
            if !same_source{self.replace_issues(Vec::new());}
            if !self.key.as_ref().is_some_and(|last|same_source&&last.order_type==key.order_type&&
                last.client_id==key.client_id&&last.directory==key.directory){
                self.dispatch_choice=None;
            }
            self.dispatch_senders=None;
            self.error=None;
            self.ready=false;
            self.key=Some(key.clone());
            let saved=source.clone();
            let recommendation_evidence=analysis.recognition.get("recommendationTextEvidence").cloned();
            let recognition_context=analysis.recognition.get("recognitionContext").cloned();
            let matched_name=analysis.matched_client_name.clone();
            self.draft_message=None;
            self.pending.submit_required(ctx.clone(),move||->Result<(Vec<Value>,Result<(String,String),String>,Option<Vec<Value>>),String>{
                    let mut order=if direct{
                        manual_workspace::native_direct_order(gateway.as_ref(),&saved)?
                    }else{
                        let evidence=manual_workspace::current_recognition(&saved)
                            .ok_or("현재 발주서 분석 결과를 확인할 수 없습니다.")?;
                        manual_workspace::native_order(gateway.as_ref(),&saved,evidence)?
                    };
                    order["recipients"]=key.recipients;
                    order["clientMatch"]=key.client_match;
                    // The actual employee choice supersedes advisory evidence.
                    if saved.client_selection.as_deref()==Some("MANUAL"){
                        order["clientMatch"]=json!({"source":"MANUAL","clientId":saved.client_id});
                    }else if let Some(name)=matched_name.filter(|name|!name.trim().is_empty()){
                        if order["clientMatch"].is_object() &&
                            text(&order["clientMatch"],"clientId")==saved.client_id.as_deref().unwrap_or(""){
                            order["clientMatch"]["clientName"]=json!(name);
                        }
                    }
                    // Prices were already calculated by Rust for this exact
                    // draft/source/client. Reuse only exact item IDs and never
                    // overwrite an employee-entered manual unit price.
                    if let Some(quote)=key.price.as_ref().filter(|quote|
                        text(quote,"sourceRaw")==key.raw
                            &&text(quote,"orderId")==key.id
                            &&quote.get("clientId").and_then(Value::as_str)
                                ==key.client_id.as_deref()
                    ){
                        let lines=quote.get("linePrices").and_then(Value::as_array);
                        if let (Some(lines),Some(recipients))=(
                            lines,order.get_mut("recipients").and_then(Value::as_array_mut)
                        ){
                            for recipient in recipients {
                                if let Some(items)=recipient.get_mut("items")
                                    .and_then(Value::as_array_mut){
                                    for item in items {
                                        if item.get("manualUnitPrice").is_some_and(|v|!v.is_null()){
                                            continue;
                                        }
                                        if let Some(line)=lines.iter().find(|line|
                                            line.get("itemId")==item.get("id")){
                                            if let Some(price)=line.get("unitPrice").filter(|v|v.is_i64()){
                                                item["unitPrice"]=price.clone();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let mut request=json!({"order":&order});
                    // Sale status requires the live catalog; do not infer it
                    // from a previously recognized product label.
                    match gateway.load_reception_review_catalog(saved.client_id.as_deref()){
                        Ok(catalog)=>request["state"]=catalog,
                        Err(error) if gateway.workflow_write_enabled()=>return Err(error),
                        Err(_)=>{} // Preserve isolated recognition-only review.
                    }
                    let target_catalog=gateway.shipping_write_enabled()
                        .then(||notice::freight_target_catalog(&request["state"],&order));
                    let channel=request["state"]["settings"]["salesChannels"].as_array().into_iter().flatten()
                        .find(|c|saved.sales_channel_id.as_deref()==c["id"].as_str());
                    use crate::gateway::rules::sales_channel_policy::{ChannelPolicy,SenderPolicy,read_location_channel_policy};
                    let current=channel.and_then(|row|match read_location_channel_policy(&request["state"]["settings"],row).ok().flatten(){
                        Some(ChannelPolicy::Current(policy))=>Some(policy),_=>None,
                    });
                    let uses_client=current.as_ref().map_or(saved.order_type=="AGENCY",|policy|
                        policy.sender==Some(SenderPolicy::RecognizedClient));
                    let parcel=order["recipients"].as_array().into_iter().flatten().any(|row|
                        row["senderId"].as_str().is_none_or(str::is_empty)&&
                        order["senderId"].as_str().is_none_or(str::is_empty)&&
                        current.as_ref().map_or_else(
                            ||row["quickDelivery"]!=true&&row["fulfillmentMethod"].as_str().is_none_or(|m|m=="PARCEL"),
                            |policy|policy.fulfillment_methods.actual(row).is_ok_and(|method|method=="PARCEL"),
                        ));
                    let choices=if saved.client_id.is_some()&&uses_client&&parcel{
                        let registered=request["state"]["clients"].as_array().into_iter().flatten()
                            .find(|c|saved.client_id.as_deref().is_some_and(|id|c["id"].as_str()==Some(id)))
                            .and_then(|c|c["dispatchSenders"].as_array()).cloned();
                        if current.is_some(){Some(registered.unwrap_or_default())}else{registered}
                    }else{None};
                    let response_catalog=request["state"]["settings"]["dispatchLocations"].clone();
                    let response=gateway.execute(ReadOperation::OrderIssuesWithActions,request)?;
                    let mut issues=response.get("issues").and_then(Value::as_array)
                        .cloned().ok_or("확인할 내용을 불러오지 못했습니다.")?;
                    append_dispatch_split_notices(&order,&response_catalog,&mut issues);
                    attach_product_recommendations(gateway.as_ref(),&order,&mut issues,
                        recommendation_evidence.as_ref(),recognition_context.as_ref());
                    let message=if render_message{(||->Result<(String,String),String>{
                        let settings=gateway.load_settings()?;
                        // The greeting and body must belong to the same existing
                        // review revision. A newer DB revision triggers refresh
                        // through the existing metadata clock, not another copy-time read.
                        if settings["mode"]=="business"&&key.business_revision.is_some_and(|revision|
                            settings["revision"].as_u64()!=Some(revision)){
                            return Err("자동 메시지 설정이 변경되었습니다. 최신 내용을 확인하세요.".into());
                        }
                        let fields=settings.get("settings").filter(|v|v.is_object())
                            .ok_or("자동 메시지 설정을 확인할 수 없습니다.")?;
                        let rendered=gateway.execute(ReadOperation::RenderAutomaticRequest,json!({
                            "settings":fields,"order":&order,"issues":&issues,"step":0
                        }))?;
                        let body=rendered["requestText"].as_str().map(str::to_owned)
                            .ok_or("문의 메시지 생성 결과를 확인할 수 없습니다.")?;
                        let mut directory=json!({});
                        if saved.order_type=="RETAIL"{
                            directory["orderType"]=json!("RETAIL");
                            directory["directShipmentVersion"]=json!(1);
                            saved.attach_directory(&mut directory);
                            let decision=crate::gateway::rules::resolve_reception_sales_channel(
                                &settings,&mut directory,&Value::Null)?;
                            if !matches!(decision["status"].as_str(),Some("AUTO"|"MANUAL")){
                                // An obsolete explicit selection must not
                                // supply a channel greeting after rejection.
                                directory.as_object_mut().ok_or("판매 경로 형식 오류")?.clear();
                            }
                        }else{
                            saved.attach_effective_directory(&mut directory);
                        }
                        let greeting=crate::gateway::resolve_automatic_greeting(&settings,&directory,&Value::Null);
                        Ok((body,greeting))
                    })()}else{Ok((String::new(),String::new()))};
                    if let Some(target_catalog)=target_catalog.as_ref(){
                        for issue in &mut issues{
                            if text(issue,"kind")!="FREIGHT"{continue;}
                            let rid=text(issue,"recipientId");
                            if let Some(recipient)=order["recipients"].as_array().and_then(|rows|
                                rows.iter().find(|row|text(row,"id")==rid)){
                                let targets=notice::freight_rate_targets(target_catalog,recipient,&[],
                                    issue["itemId"].as_str().filter(|id|!id.is_empty()));
                                issue["freightRateTargets"]=json!(targets);
                            }
                        }
                    }
                    Ok((issues,message,choices))
            });
        }
        match self.pending.poll(){
            Some(Ok((items,message,choices)))=>{
                self.dispatch_choice=None;
                self.dispatch_choice_stale=false;
                self.dispatch_senders=choices;
                self.replace_issues(items);self.draft_message=Some(message);
                self.pending.verified();self.ready=true;self.error=None;
            }
            Some(Err(error))=>{
                // A failed projection cannot authorize an action against old issues.
                self.ready=false;self.error=Some(error);
            }
            None=>{}
        }
    }
    pub fn show_preview(&self,ui:&mut Ui,source:&WorkingReception,
        analysis:&ReceptionAnalysis,selected_recipient:usize){
        // Never paint an old source's results or a false empty-success
        // state. A separate panel instance owns this advisory query.
        if self.key.as_ref().is_some_and(|key|key.matches(source,analysis))&&
            (self.ready()||self.error.is_some()){
            let _=self.show_with_client_actions(ui,analysis,selected_recipient,false,false,None,false);
        }else{
            crate::status_notice::management_body_state_overlay(ui,
                ui.available_rect_before_wrap(),Some("확인할 내용을 조회 중입니다."));
        }
    }
    pub fn ready(&self)->bool{self.ready && !self.pending.required() && self.error.is_none()}
    pub(crate) fn ready_for(&self,source:&WorkingReception,analysis:&ReceptionAnalysis)->bool{
        self.ready()&&self.key.as_ref().is_some_and(|key|key.matches(source,analysis))
    }
    pub(crate) fn issue_requires_assignment(&self,recipient_id:&str)->bool{
        self.issues.iter().any(|issue|text(issue,"kind")=="ITEM"&&
            text(issue,"recipientId")==recipient_id&&issue["internalReviewFirst"]==true)
    }
    pub(crate) fn client_candidate_allowed(&self,analysis:&ReceptionAnalysis,id:&str)->bool{
        !id.is_empty()&&(client_review_candidates(analysis).iter().any(|c|
            text(c,"clientId")==id&&!text(c,"name").is_empty()) ||
            self.issues.iter().any(|issue|text(issue,"kind")=="CLIENT_MATCH_CONFLICT"&&
                text(issue,"severity")!="INFO"&&text(issue,"selectedClientId")==id))
    }
    pub(crate) fn directory_choice_allowed(&self,business:&str,channel:Option<&str>,revision:Option<u64>)->bool{
        self.ready()&&self.key.as_ref().is_some_and(|key|key.business_revision==revision)&&
            !business.is_empty()&&self.issues.iter().any(|issue|
                text(issue,"kind")=="SALES_DIRECTORY"&&issue["directoryChoices"].as_array()
                    .into_iter().flatten().any(|choice|
                        text(choice,"businessId")==business&&choice["salesChannelId"].as_str()==channel))
    }
    pub fn draft_message(&self,source:&WorkingReception,analysis:&ReceptionAnalysis,revision:Option<u64>)
        ->Option<&Result<(String,String),String>>{
        if !self.ready() || !self.key.as_ref().is_some_and(|key|
            key.matches(source,analysis)&&key.business_revision==revision){return None;}
        self.draft_message.as_ref()
    }
    /// None means the exact current native projection is not ready.
    pub fn input_targets(&self,source:&WorkingReception,
        analysis:&ReceptionAnalysis,error:Option<&str>)->Option<Vec<(String,Option<String>,&'static str,String)>>{
        if !self.ready() || !self.key.as_ref().is_some_and(|key|key.matches(source,analysis)){
            return None;
        }
        let recipients=analysis.recognition.get("recipients")
            .and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        Some(ordered_input_targets(recipients,&self.issues,error))
    }
    pub fn refresh_failed(&self)->bool{self.error.is_some()}
    /// The same authoritative issue snapshot drives persistent field accents
    /// independently of the single pending focus/balloon.
    pub fn required_fields(&self,source:&WorkingReception,analysis:&ReceptionAnalysis,recipient:&str)->RequiredFields{
        if !self.ready() || !self.key.as_ref().is_some_and(|key|key.matches(source,analysis)){
            return RequiredFields::default();
        }
        RequiredFields::from_issues(&self.issues,&source.id,recipient)
    }
    pub fn show_header_summary(&self,ui:&mut Ui,analysis:&ReceptionAnalysis,
        selected_recipient:usize){
        if self.error.is_some() || (self.pending.pending() && self.issues.is_empty()){
            return;
        }
        let info_count=self.fact_indices.len()+self.inherited_indices.len()
            +usize::from(remote_notice(analysis,selected_recipient).is_some());
        ui.add(crate::ui_primitives::truncated_label(typography::caption(&format!(
            "조치 {}건 / 안내 {}건",self.action_indices.len(),info_count
        ))));
    }
    /// Keep model resolution outside the scrolling issue body.
    pub fn show_model_shortcut(&self,ui:&mut Ui,analysis:&ReceptionAnalysis,
        selected_recipient:usize,enabled:bool)->(bool,Option<Action>){
        let rid=analysis.recognition.get("recipients").and_then(Value::as_array)
            .and_then(|rows|rows.get(selected_recipient)).map(|row|text(row,"id")).unwrap_or("");
        let Some(issue)=preferred_model_issue(&self.issues,&self.action_indices,rid) else{return (false,None);};
        let clicked=crate::button::review_action(ui,PRODUCT_ACTION,ButtonRole::Standard,
            self.ready()&&enabled&&notice::review_item_context(issue,&analysis.recognition).is_some()).clicked();
        (true,clicked.then(||model_navigation(issue)))
    }
    /// A client action may be queued while an unrelated delivery edit commits.
    /// Other issue actions still require the ordinary edit admission policy.
    pub fn show_with_client_actions(&self,ui:&mut Ui,analysis:&ReceptionAnalysis,
                selected_recipient:usize,enabled:bool,client_enabled:bool,
                sender_blocker:Option<&str>,animate:bool)->Option<Action>{
        let mut selected=None;
        let interactive=self.ready() && enabled;
        let client_interactive=self.ready() && client_enabled;
        let freight_editable=self.key.as_ref().is_some_and(|key|
            crate::manual_workspace::manual_freight_allowed(&key.order_type,key.client_id.as_deref()));
        if let Some(error)=self.error.as_deref(){
            crate::status_notice::body_error_overlay(ui,ui.available_rect_before_wrap(),
                "reception.review",error);
            return None;
        }
        if self.pending.pending() && self.issues.is_empty(){
            if let Some(viewport)=review_empty_overlay_rect(ui.available_rect_before_wrap().intersect(ui.clip_rect())){
                crate::status_notice::management_body_state_overlay(
                    ui,viewport,Some("확인할 내용을 조회 중입니다.")
                );
            }
            return None;
        }
        let remote=remote_notice(analysis,selected_recipient);
        let body=ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let sender=analysis.recognition.get("senderReview").filter(|r|
            r["spans"].as_array().is_some_and(|a|!a.is_empty()));
        let groups=inherited_message_groups(&self.issues,&self.inherited_indices,&analysis.recognition);
        let mut rows=Vec::new();
        if self.dispatch_senders.is_some(){rows.push(ReviewListRow::Dispatch);}
        rows.extend(self.action_indices.iter().copied().map(ReviewListRow::Issue));
        if sender.is_some(){rows.push(ReviewListRow::Sender);}
        if remote.is_some(){rows.push(ReviewListRow::Remote);}
        rows.extend((0..groups.len()).map(ReviewListRow::Inherited));
        rows.extend(self.fact_indices.iter().copied().map(ReviewListRow::Issue));
        rows.sort_by_key(|row|match *row{
            ReviewListRow::Issue(index)=>notice::review_sort_key(&self.issues[index]),
            _=>true,
        });
        let keys=distinct_review_keys(rows.iter().map(|row|match *row{
            ReviewListRow::Issue(index)=>review_issue_key(&self.issues[index]),
            ReviewListRow::Dispatch=>egui::Id::new("review-dispatch-senders"),
            ReviewListRow::Sender=>egui::Id::new("review-source-sender"),
            ReviewListRow::Remote=>egui::Id::new(("review-remote",selected_recipient)),
            ReviewListRow::Inherited(index)=>egui::Id::new((
                "review-inherited",review_issue_key(&self.issues[groups[index].1[0]]))),
        }));
        let scope=self.key.as_ref().map(|key|egui::Id::new((&key.id,&key.raw)));
        let mut motion=scope.and_then(|scope|ReviewListFrame::begin(
            ui,&self.list_motion,scope,keys.clone(),animate,self.ready()));
        if rows.is_empty() && !motion.as_ref().is_some_and(|frame|frame.motion.is_some()){
            if let Some(viewport)=review_empty_overlay_rect(body){
                crate::status_notice::management_body_state_overlay(
                    ui,viewport,Some("확인할 내용 없음")
                );
            }
        }
        for (row,key) in rows.into_iter().zip(keys){
            ReviewListFrame::row(motion.as_mut(),ui,key,|ui,still|{
                let row_interactive=interactive&&still;
                match row {
                ReviewListRow::Issue(index)=>{
                    let issue=&self.issues[index];
                    let kind=text(issue,"kind");
                    let is_client=kind=="CLIENT" || kind.starts_with("CLIENT_MATCH_");
                    issue_card(ui,issue,analysis,if is_client{client_interactive&&still}else{row_interactive},
                        freight_editable,&mut selected);
                },
                ReviewListRow::Dispatch=>{
                    let Some(list)=self.dispatch_senders.as_ref() else{return;};
            let tone=ReviewTone::Info;
            crate::card::review_issue_card(ui,tone,|content|{
                let hint=if self.dispatch_choice_stale{
                    Some("이전에 선택한 송하인 정보가 바뀌었습니다.")
                }else{match list.len(){
                    0=>Some("등록 송하인이 없습니다. 발주서 또는 거래처의 송하인 정보를 확인하세요."),
                    1=>None,
                    _=>Some("발주서에 명시된 송하인이 없으면 이번 발주에 사용할 등록 송하인을 선택하세요."),
                }};
                crate::card::review_message(content,tone,"대리발송 송하인",hint);
                if self.dispatch_choice_stale&&list.is_empty()&&crate::button::review_action(
                    content,"이전 송하인 선택 해제",ButtonRole::Standard,row_interactive
                ).clicked(){
                    selected=Some(Action::ClearDispatchSenderChoice);
                }
                for entry in list{
                    let contact=if text(entry,"phone").is_empty(){text(entry,"mobile")}else{text(entry,"phone")};
                    crate::card::review_detail_line(content,tone,&format!("{} / {} / {}",text(entry,"name"),contact,text(entry,"address")));
                    if list.len()>1||self.dispatch_choice_stale{
                        let picked=self.dispatch_choice.as_ref()==Some(entry);
                        if crate::button::review_action(content,if picked{"선택됨"}else{"이 송하인 사용"},
                            ButtonRole::Standard,row_interactive&&!picked&&!text(entry,"id").is_empty()).clicked(){
                            selected=Some(Action::SelectDispatchSender(text(entry,"id").to_owned()));
                        }
                    }
                }
            });
                },
                ReviewListRow::Sender=>{
                    let Some(sender)=sender else{return;};
            let released=sender["released"]==true;
            let tone=ReviewTone::Info;
            crate::card::review_issue_card(ui,tone,|content|{
                crate::card::review_message(content,tone,if released{"송하인 분류 해제"}else{"송하인 분류"},[if released{"다음 정보의 송하인 분류를 해제했습니다."}else{"다음 정보를 송하인으로 분류했습니다."}]);
                if !released&&sender["orderType"]=="AGENCY"{
                    let dispatch=&sender["dispatch"];
                    let detail=if dispatch["status"]=="ambiguous"{
                        Some("발주서에서 여러 송하인을 인식했습니다. 서로 다른 송하인의 정보는 합치지 않았습니다. 사용할 송하인을 확인해 주세요.")
                    }else if dispatch["status"]=="explicit"&&dispatch["sameDealer"]!=true{
                        Some("발주서에 기재된 송하인과 등록 거래처가 다릅니다. 사용할 택배 송하인을 확인하세요.")
                    }else{None};
                    if let Some(detail)=detail{
                        crate::card::review_detail_line(content,tone,detail);
                    }
                }
                for line in sender["lines"].as_array().into_iter().flatten().filter_map(Value::as_str){
                    crate::card::review_detail_line(content,tone,line);
                }
                content.horizontal(|buttons|{
                    if crate::button::review_action(buttons,
                        if released{"송하인으로 다시 분류"}else{"송하인 정보가 아님"},
                        ButtonRole::Standard,row_interactive&&sender_blocker.is_none()).clicked(){
                        selected=Some(Action::ToggleSender);
                    }
                });
                if let Some(reason)=sender_blocker{
                    crate::card::review_detail_line(content,tone,reason);
                }
            });
                },
                ReviewListRow::Remote=>{
                    let Some(remote)=remote else{return;};
            // Locality uncertainty remains a blue advisory per reception
            // policy; the user chooses the checkbox, not a new stage gate.
            let tone=ReviewTone::Info;
            crate::card::review_issue_card(ui,tone,|content|{
                    crate::card::review_message(content,tone,if text(remote,"status")=="auto"{"도서/산간 지역 자동 판정"}else{"도서/산간 지역 확인 필요"},[if text(remote,"status")=="auto" {
                            "배송주소가 도서/산간 지역으로 확인되었습니다. 도서/산간 체크 상태를 확인해 주세요."
                        }else{
                            "배송주소가 도서/산간 지역에 해당하는지 판단하지 못했습니다. 해당하는 경우 도서/산간을 체크해 주세요."
                        }]);
                });
                },
                ReviewListRow::Inherited(index)=>{
                    let (caption,indices)=&groups[index];
            crate::card::review_issue_card(ui,ReviewTone::Info,|content|{
                crate::button::collapsing_header(typography::review_title(caption,ReviewTone::Info)).show(content,|details|{
                    for &index in indices {
                        issue_card(details,&self.issues[index],analysis,row_interactive,freight_editable,&mut selected);
                    }
                });
            });
                }
                }
            });
        }
        if let Some(frame)=motion{frame.finish(ui,&self.list_motion);}
        selected
    }
}
/// Paint targets only; no new validation or approval criteria.
#[derive(Default)]
pub struct RequiredFields {
    fields:std::collections::HashSet<(String,String)>,
}
impl RequiredFields {
    pub fn from_issues(issues:&[Value],order:&str,recipient:&str)->Self{
        let mut result=Self::default();
        if recipient.is_empty(){return result;}
        for issue in issues{
            if text(issue,"severity")!="ACTION" || text(issue,"recipientId")!=recipient
                || (!text(issue,"orderId").is_empty() && text(issue,"orderId")!=order){continue;}
            let item=text(issue,"itemId");
            let owner=if item.is_empty(){recipient}else{item};
            let linked=text(issue,"linkKey").rsplit_once(':');
            let field=match (text(issue,"kind"),item.is_empty(),linked){
                ("NAME",true,Some((id,"name"))) if id==owner=>"name",
                ("ADDRESS",true,Some((id,"address"))) if id==owner=>"address",
                ("CONTACT",true,Some((id,"mobile"))) if id==owner=>"mobile",
                ("CONTACT",true,Some((id,"phone"))) if id==owner=>"phone",
                ("QUANTITY_MISSING"|"QUANTITY_INVALID",false,Some((id,"quantity"))) if id==owner=>"quantity",
                ("PRICE",false,Some((id,"price"|"unitPrice"))) if id==owner=>"price",
                ("MODEL"|"MODEL_CHOICE"|"ALIAS_CONFLICT"|"CATEGORY_CONFLICT"|"QUANTITY_LINK",false,Some((id,"product"))) if id==owner=>"product",
                ("ITEM",true,Some((id,"product"))) if id==owner=>"addItem",
                _=>continue,
            };
            result.fields.insert((owner.to_owned(),field.to_owned()));
        }
        result
    }
    pub fn contains(&self,owner:&str,field:&str)->bool{
        self.fields.iter().any(|(id,key)|id==owner && key==field)
    }
}
/// The native stage and resolution are authoritative; UI only routes exact
/// existing cells. Do not turn product/customer/account decisions into inputs.
fn ordered_input_targets(recipients:&[Value],issues:&[Value],error:Option<&str>)
    ->Vec<(String,Option<String>,&'static str,String)>{
    let mut result:Vec<(String,Option<String>,&'static str,String)>=Vec::new();
    for recipient in recipients{
        let rid=text(recipient,"id");
        if rid.is_empty(){continue;}
        let items=recipient["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let start=result.len();
        for issue in issues{
            if text(issue,"recipientId")!=rid || text(issue,"severity")!="ACTION"
                || issue["blockingStage"].as_i64()!=Some(1){continue;}
            let item=issue.get("itemId").and_then(Value::as_str).filter(|v|!v.is_empty());
            let Some((owner,field))=text(issue,"linkKey").rsplit_once(':')else{continue;};
            if owner!=item.unwrap_or(rid) || item.is_some_and(|id|
                !items.iter().any(|row|text(row,"id")==id)){continue;}
            let field=match (text(issue,"kind"),item.is_some(),field){
                ("NAME",false,"name")=>"name",
                ("ADDRESS",false,"address")=>"address",
                ("CONTACT",false,"mobile")=>"mobile",
                ("CONTACT",false,"phone")=>"phone",
                ("QUANTITY_MISSING"|"QUANTITY_INVALID",true,"quantity")=>"quantity",
                ("PRICE",true,"unitPrice"|"price")=>"unitPrice",
                _=>continue,
            };
            let title=text(issue,"title");
            let detail=text(issue,"detail");
            let name=text(recipient,"name");
            let prefix=if name.is_empty(){"수취인"}else{name};
            if error.is_some_and(|e|!failure_matches_issue(e,prefix,title,detail)){continue;}
            if !result.iter().any(|(r,i,f,_)|r==rid && i.as_deref()==item && *f==field){
                result.push((rid.to_owned(),item.map(str::to_owned),field,
                    if title.is_empty(){detail.to_owned()}else{title.to_owned()}));
            }
        }
        result[start..].sort_by_key(|(_,item,field,_)|{
            match *field{
                "name"=>(0,0),"address"=>(0,1),"mobile"=>(0,2),"phone"=>(0,3),
                _=>(1+item.as_deref().and_then(|id|items.iter().position(|row|text(row,"id")==id))
                    .unwrap_or(0),usize::from(*field=="unitPrice")),
            }
        });
    }
    result
}
/// Compare complete native message lines, never a loose substring of an
/// unrelated technical error or a differently named recipient's issue.
fn failure_matches_issue(error:&str,name:&str,title:&str,detail:&str)->bool{
    let normalize=|s:&str|s.trim().trim_end_matches('.').trim_end().replace(" / ",": ");
    let title=normalize(title);
    let detail=normalize(detail);
    let named=normalize(&format!("{name}: {title}"));
    error.lines().map(normalize).any(|line|
        (!title.is_empty()&&(line==title||line==named)) ||
        (!detail.is_empty()&&line==detail))
}
/// Visual mapping only. The native severity and action routing remain authoritative.
fn preferred_model_issue<'a>(issues:&'a [Value],indices:&[usize],rid:&str)->Option<&'a Value>{
    let candidates=||indices.iter().filter_map(|i|issues.get(*i)).filter(|issue|
        model_resolution_kind(text(issue,"kind"))&&!text(issue,"recipientId").is_empty()
        && !text(issue,"itemId").is_empty());
    candidates().find(|issue|text(issue,"recipientId")==rid).or_else(||candidates().next())
}
fn model_navigation(issue:&Value)->Action{
    Action::Navigate{kind:text(issue,"kind").to_owned(),
        recipient_id:text(issue,"recipientId").to_owned(),
        item_id:issue.get("itemId").and_then(Value::as_str).map(str::to_owned),
        link_key:issue.get("linkKey").and_then(Value::as_str).map(str::to_owned)}
}
fn client_review_candidates(analysis:&ReceptionAnalysis)->&[Value]{
    analysis.client_match.get("candidates").and_then(Value::as_array)
        .filter(|rows|!rows.is_empty()).map(Vec::as_slice).unwrap_or(&analysis.client_candidates)
}
fn recommendation_issue(issue:&Value)->bool{
    text(issue,"severity")!="INFO" &&
    matches!(text(issue,"kind"),"MODEL"|"MODEL_CHOICE"|"ALIAS_CONFLICT"|"CATEGORY_CONFLICT") &&
    !text(issue,"recipientId").is_empty() && !text(issue,"itemId").is_empty()
}
// Called only on the existing source-bound background review refresh.
// The recommendation-only operational projection supplies order evidence.
// Isolated preview has no operating ledger; a failed read is not a seed fallback.
fn attach_product_recommendations(gateway:&dyn BandoGateway,order:&Value,issues:&mut [Value],prepared:Option<&Value>,recognition_context:Option<&Value>){
    if !issues.iter().any(recommendation_issue){return;}
    let mut requests=Vec::new();
    let mut indexes=Vec::new();
    for (index,issue) in issues.iter().enumerate().filter(|(_,issue)|recommendation_issue(issue)){
        let rid=text(issue,"recipientId");
        let iid=text(issue,"itemId");
        let Some(item)=order["recipients"].as_array().into_iter().flatten()
            .find(|row|text(row,"id")==rid).and_then(|row|row["items"].as_array())
            .into_iter().flatten().find(|item|text(item,"id")==iid)else{continue;};
        let raw=text(item,"raw");
        if raw.trim().is_empty(){continue;}
        requests.push(json!({"kind":text(issue,"kind"),"text":raw,
            "candidateIds":item["match"]["productIds"],"matchKind":item["match"]["kind"],
            "color":text(item,"color"),
            "textEvidence":prepared.and_then(|e|e.get(raw)),
            "recognitionContext":recognition_context,"refreshRecognition":true}));
        indexes.push(index);
    }
    if requests.is_empty(){return;}
    match gateway.review_product_recommendations(text(order,"clientId"),requests){
        Ok(value) if value.as_array().is_some_and(|rows|rows.len()==indexes.len()&&rows.iter().all(Value::is_array))=>{
            for (index,result) in indexes.into_iter().zip(value.as_array().unwrap()){
                issues[index]["productRecommendations"]=result.clone();
            }
        }
        _=>for index in indexes{issues[index]["productRecommendationUnavailable"]=json!(true);}
    }
}
fn append_dispatch_split_notices(order:&Value,locations:&Value,issues:&mut Vec<Value>){
    let recipients=order["recipients"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let settings=json!({"dispatchLocations":locations});
    let mut sources=std::collections::HashSet::new();
    for sibling in recipients{
        let source=text(sibling,"dispatchSplitFrom");
        if source.is_empty()||!sources.insert(source){continue;}
        let group=recipients.iter().filter(|row|text(row,"id")==source||text(row,"dispatchSplitFrom")==source)
            .collect::<Vec<_>>();
        let mut origins=Vec::new();
        for row in &group{
            let id=text(row,"dispatchOrigin");
            if !id.is_empty()&&!origins.contains(&id){origins.push(id);}
        }
        if origins.len()<2{continue;}
        let names=origins.iter().map(|id|crate::display_format::dispatch_location_label(&settings,id))
            .collect::<Vec<_>>().join(", ");
        issues.push(json!({"kind":"DISPATCH_SPLIT","severity":"INFO","orderId":order["id"],"recipientId":source,
            "title":"출고지별 배송 분리","detail":format!("상품 출고지가 달라 배송 {}건으로 나눴습니다. 출고지: {names}",group.len())}));
    }
}

#[test]
fn split_delivery_notice_shows_the_actual_origins_only_once(){
    let locations=json!([{"id":"STORE","name":"매장"},{"id":"FACTORY","name":"공장"}]);
    let mut order=json!({"id":"draft","recipients":[{"id":"r","dispatchOrigin":"STORE"}]});
    let mut issues=Vec::new();
    append_dispatch_split_notices(&order,&locations,&mut issues);
    assert!(issues.is_empty());
    order["recipients"].as_array_mut().unwrap().push(json!({"id":"r:dispatch:FACTORY","dispatchOrigin":"FACTORY","dispatchSplitFrom":"r"}));
    append_dispatch_split_notices(&order,&locations,&mut issues);
    assert_eq!(issues.len(),1);
    let (title,lines)=notice::review_card_message(&issues[0],&Value::Null).unwrap();
    assert_eq!(title,"출고지별 배송 분리");
    assert_eq!(lines,vec!["상품 출고지가 달라 배송 2건으로 나눴습니다. 출고지: 매장, 공장"]);
}

fn original_address_query(review:&Value)->String{
    let address=review["sourceAddressSpan"].as_str().unwrap_or_else(||text(review,"sourceAddress")).trim();
    let postcode=text(review,"sourcePostcode");
    if !postcode.is_empty()&&!address.contains(postcode){format!("({postcode}) {address}")}
    else{address.to_owned()}
}
fn address_advisory_summary(review:&Value)->(&'static str,&'static str){
    if review["incompleteBuildingAddress"]==true{
        return match review["suggestions"].as_array().map(Vec::len).unwrap_or(0){
            1=>("후보 주소가 맞는지 다시 확인해 주세요.",
                "건물은 찾았지만 발주서에 적힌 주소가 맞는지는 확인이 필요합니다."),
            2.. =>("후보 주소 중 어느 곳이 맞는지 확인해 주세요.",
                "건물 이름과 지역으로 찾은 주소가 여러 곳입니다."),
            _ if review["directoryAvailable"]!=true=>
                ("도로명과 건물번호 또는 지번을 다시 확인해 주세요.","공식 주소 자료를 조회하지 못했습니다."),
            _=>("도로명과 건물번호 또는 지번을 다시 확인해 주세요.",
                "지역과 건물 이름으로 찾아봤지만 주소 후보를 찾지 못했습니다."),
        };
    }
    if review["kind"]=="AMBIGUOUS_ADDRESS"{
        ("도로명과 건물번호 또는 지번을 다시 확인해 주세요.","일치하는 공식 주소가 여러 곳입니다.")
    }else{
        ("도로명과 건물번호 또는 지번을 다시 확인해 주세요.","입력한 주소와 일치하는 공식 기본주소를 확인하지 못했습니다.")
    }
}
fn address_advisory_card(ui:&mut Ui,tone:ReviewTone,issue:&Value,review:&Value,
    enabled:bool,selected:&mut Option<Action>){
    let rid=text(issue,"recipientId");
    let (title,reason)=address_advisory_summary(review);
    crate::card::review_address_lead(ui,tone,title,reason);
    let original=original_address_query(review);
    let search=crate::address_search::original_search_url(&original);
    ui.horizontal_wrapped(|buttons|{
        if crate::button::action(buttons,"원문 주소로 검색",ButtonRole::Standard,enabled&&search.is_some())
            .clicked(){
            if let Some(url)=search{buttons.ctx().open_url(egui::OpenUrl::new_tab(url.to_string()));}
        }
        if let Some(cancel)=show_inquiry_action(buttons,issue,enabled){
            *selected=Some(Action::CustomerInquiry{recipient_id:rid.to_owned(),request:inquiry_request(issue),cancel});
        }
    });
    crate::ui_primitives::section_divider(ui);
    crate::button::collapsing_header("주소 분석 보기")
        .id_salt(("address-advisory",text(issue,"orderId"),rid,&original))
        .default_open(false).show(ui,|details|{
            crate::card::review_detail_line(details,tone,&format!("원문 주소: {original}"));
            if review["incompleteBuildingAddress"]==true{
                crate::card::review_detail_line(details,tone,"도로명주소: 도로명과 건물번호가 없습니다.");
                crate::card::review_detail_line(details,tone,"지번주소: 번지(지번)가 없습니다.");
                if let Some(suggestions)=review["suggestions"].as_array().filter(|list|!list.is_empty()){
                    crate::card::review_address_candidate_heading(details,suggestions.len());
                    let shared_lot=text(&suggestions[0],"jibun");
                    let display_shared_lot=suggestions.len()>1 && !shared_lot.is_empty()
                        && suggestions.iter().all(|entry|text(entry,"jibun")==shared_lot);
                    for candidate in suggestions{
                        let road=text(candidate,"road");
                        let lot=text(candidate,"jibun");
                        let postcode=text(candidate,"postcode");
                        let lot_line=if display_shared_lot || lot.is_empty(){String::new()}else{format!("지번 {lot}")};
                        crate::card::review_address_candidate(details,postcode,road,&lot_line);
                    }
                    if display_shared_lot{
                        crate::card::review_address_shared_lot(details,shared_lot);
                    }
                }
            }
        });
}
fn issue_card(
    ui:&mut Ui,issue:&Value,analysis:&ReceptionAnalysis,
    enabled:bool,freight_editable:bool,selected:&mut Option<Action>,
){
    let kind=text(issue,"kind");
    let rid=text(issue,"recipientId");
    let iid=issue.get("itemId").and_then(Value::as_str);
    let title=text(issue,"title");
    let detail=text(issue,"detail");
    let severity=text(issue,"severity");
    let link_key=issue.get("linkKey").and_then(Value::as_str);
    let tone=issue_tone(issue);
    let product_caption=unidentified_product_caption(issue,&analysis.recognition);
    let caption=review_caption(issue,&analysis.recognition);
    let presentation=notice::review_card_message(issue,&analysis.recognition);
    crate::card::review_issue_card(ui,tone,|cell|{
            if kind=="ADDRESS_REVIEW"{
                let Some(row)=analysis.recognition["recipients"].as_array().into_iter().flatten()
                    .find(|row|text(row,"id")==rid)else{return;};
                let review=&row["addressReview"];
                let review_kind=text(review,"kind");
                if !matches!(review_kind,"NEAR_ADDRESS"|"AMBIGUOUS_ADDRESS"|"POSTCODE_CONFLICT"|"BASE_UNVERIFIED"|"POSTCODE_SOURCE_CONFLICT")
                    ||review["sourceAddress"]!=row["address"]||
                    text(review,"sourcePostcode")!=text(row,"postcode"){return;}
                if matches!(review_kind,"BASE_UNVERIFIED"|"AMBIGUOUS_ADDRESS"){
                    address_advisory_card(cell,tone,issue,review,enabled,selected);
                    return;
                }
                crate::card::review_message(cell,tone,title,[format!("{} / 원문 주소: {}",text(row,"name"),text(review,"sourceAddress")).as_str()]);
                if review_kind=="POSTCODE_CONFLICT"{
                    crate::card::review_detail_line(cell,tone,&format!("기존 우편번호: {} / 공식 우편번호: {}",text(review,"sourcePostcode"),text(review,"officialPostcode")));
                }else if review_kind=="POSTCODE_SOURCE_CONFLICT"{
                    let codes=review["sourcePostcodes"].as_array().into_iter().flatten()
                        .filter_map(Value::as_str).collect::<Vec<_>>().join(" / ");
                    crate::card::review_detail_line(cell,tone,&format!("인식된 우편번호: {codes}"));
                    crate::card::review_detail_line(cell,tone,"원문을 확인하고 주소 입력란에서 수정하세요.");
                }
                for candidate in review["candidates"].as_array().into_iter().flatten(){
                    if !matches!(review_kind,"NEAR_ADDRESS"|"POSTCODE_CONFLICT"){break;}
                    let address=text(candidate,"address");
                    let postcode=text(candidate,"postcode");
                    if address.is_empty()||postcode.is_empty(){continue;}
                    crate::card::review_detail_line(cell,tone,&format!("{address} ({postcode})"));
                    let action_label=if review_kind=="POSTCODE_CONFLICT"{"공식 우편번호 적용"}else{"보정 적용"};
                    if crate::button::review_action(cell,action_label,ButtonRole::Standard,enabled).clicked(){
                        *selected=Some(Action::AddressReview{recipient_id:rid.to_owned(),
                            request:json!({"review":review,"candidate":candidate})});
                    }
                }
                if crate::button::review_action(cell,"원본 유지",ButtonRole::Quiet,enabled).clicked(){
                    *selected=Some(Action::AddressReview{recipient_id:rid.to_owned(),
                        request:json!({"review":review,"candidate":Value::Null})});
                }
                return;
            }
            if text(issue,"resolution")=="USER_APPROVED"{
                if let Some((heading,lines))=presentation.as_ref(){
                    crate::card::review_message(cell,tone,heading,lines.iter().map(String::as_str));
                }else{
                    crate::card::review_message(cell,tone,detail,[]);
                }
                if let Some(cancel)=show_validation_approval_action(cell,issue,enabled){
                    *selected=Some(Action::ValidationApproval{recipient_id:rid.to_owned(),
                        request:validation_approval_request(issue),cancel});
                }
                return;
            }
            if kind=="CLIENT_MATCH_EVIDENCE" && severity=="INFO"{
                if let Some((heading,lines))=presentation.as_ref(){
                    crate::card::review_message(cell,tone,heading,lines.iter().map(String::as_str));
                }else{
                    crate::card::review_message(cell,tone,title,[]);
                }
                return;
            }
            let model_action=model_resolution_kind(kind)&&severity!="INFO"&&
                notice::review_item_context(issue,&analysis.recognition).is_some();
            if let Some((heading,lines))=presentation.as_ref(){
                crate::card::review_message(cell,tone,heading,lines.iter().map(String::as_str));
            }else{
                crate::card::review_message(cell,tone,product_caption.as_deref().unwrap_or(caption.as_ref()),[]);
                if product_caption.is_none()&&!detail.is_empty()&&detail!=title{
                    let shown=if caption.as_ref()!=title{
                        detail.strip_suffix(title).and_then(|prefix|prefix.strip_suffix(" / ")).unwrap_or(detail)
                    }else{detail};
                    if !shown.is_empty(){
                        crate::card::review_detail_line(cell,tone,shown);
                    }
                }
                if let Some(instruction)=issue_instruction(issue){
                    crate::card::review_detail_line(cell,tone,instruction);
                }
            }
            if issue["inquiryRequested"]==true{
                crate::card::review_detail_line(cell,tone,INQUIRY_WAIT);
                crate::card::review_detail_line(cell,tone,INQUIRY_GUIDANCE);
            }else if text(issue,"resolution")=="PENDING_CUSTOMER" {
                crate::card::review_detail_line(cell,tone,"거래처 확인 필요");
            }
            if kind=="QUANTITY_MISSING"
                &&text(issue,"resolution")=="PROVISIONALLY_APPROVED"{
                crate::card::review_detail_line(cell,tone,"복사용 메시지에 1개 발송 예정 안내가 포함됩니다.");
            }
            let is_client=kind=="CLIENT" || kind.starts_with("CLIENT_MATCH_");
            let is_candidate=kind.starts_with("CANDIDATE_");
            let recipient=analysis.recognition.get("recipients")
                .and_then(Value::as_array)
                .and_then(|rows|rows.iter().find(|row|text(row,"id")==rid));
            if issue["productRecommendationUnavailable"]==true{
                crate::card::review_detail_line(cell,tone,"추천 상품을 조회할 수 없습니다.");
            }
            // Keep all actions in one wrapping row, regardless of issue tone.
            crate::ui_layout::wrapped_actions(cell,|buttons|{
                if kind=="SALES_DIRECTORY"{
                    for choice in issue["directoryChoices"].as_array().into_iter().flatten(){
                        let id=text(choice,"businessId");
                        let name=text(choice,"label");
                        if !id.is_empty()&&!name.is_empty()&&crate::button::review_action(
                            buttons,name,ButtonRole::Quiet,enabled).clicked(){
                            *selected=Some(Action::ChooseSalesDirectory{business_id:id.to_owned(),
                                sales_channel_id:choice["salesChannelId"].as_str().map(str::to_owned)});
                        }
                    }
                    return;
                }
                // Sale status is first communicated to the dealer, then changed if agreed.
                if kind=="SALE_STATUS"{
                    if let Some(cancel)=show_inquiry_action(buttons,issue,enabled){
                        *selected=Some(Action::CustomerInquiry{recipient_id:rid.to_owned(),request:inquiry_request(issue),cancel});
                    }
                }
                if let Some(query)=notice::alias_review_query(issue,&analysis.recognition){
                    if crate::button::review_action(buttons,"별칭 관리",ButtonRole::Standard,enabled).clicked(){
                        *selected=Some(Action::OpenAliases(query));
                    }
                }
                if model_action && crate::button::review_action(
                    buttons,PRODUCT_ACTION,ButtonRole::Standard,enabled
                ).clicked(){
                    *selected=Some(model_navigation(issue));
                }
                if recommendation_issue(issue)&&notice::review_item_context(issue,&analysis.recognition).is_some(){
                    for candidate in issue["productRecommendations"].as_array().into_iter().flatten(){
                        let pid=text(candidate,"productId");
                        let vid=text(candidate,"variantId");
                        let name=text(candidate,"name");
                        let color=text(candidate,"color");
                        if pid.is_empty()||vid.is_empty()||name.is_empty(){continue;}
                        let group=candidate["representativeGroupId"].as_str()
                            .filter(|id|!id.is_empty());
                        let prefix=if group.is_some(){"대표모델 추천"}else{"추천"};
                        let label=if color.is_empty(){format!("{prefix}: {name}")}
                            else{format!("{prefix}: {name} ({color})")};
                        if crate::button::review_action(buttons,&label,ButtonRole::Quiet,enabled).clicked(){
                            *selected=Some(Action::ChooseRecommendedProduct{
                                recipient_id:rid.to_owned(),item_id:iid.unwrap_or("").to_owned(),
                                product_id:pid.to_owned(),variant_id:vid.to_owned(),
                                representative_group_id:group.map(str::to_owned)
                            });
                        }
                    }
                }
                if kind=="CLIENT_MATCH_CONFLICT" && severity!="INFO"{
                    if let Some(id)=issue.get("selectedClientId").and_then(Value::as_str).filter(|id|!id.is_empty()){
                        if crate::button::review_action(buttons,"현재 거래처 승인",ButtonRole::Standard,enabled).clicked(){
                            *selected=Some(Action::ChooseClient(id.to_owned()));
                        }
                    }
                }
                if is_client && severity!="INFO"{
                    // React uses the current native match's candidate list,
                    // falling back to directory candidates for a missing match.
                    for candidate in client_review_candidates(analysis) {
                        let id=text(candidate,"clientId");
                        let name=text(candidate,"name");
                        if !id.is_empty() && !name.is_empty()
                            &&crate::button::review_action(buttons,name,ButtonRole::Quiet,enabled).clicked(){
                            *selected=Some(Action::ChooseClient(id.to_owned()));
                        }
                    }
                }
                let address_action_first=matches!(kind,"ADDRESS"|"CANDIDATE_address");
                if address_action_first{
                if let Some(cancel)=show_validation_approval_action(buttons,issue,enabled){
                    *selected=Some(Action::ValidationApproval{recipient_id:rid.to_owned(),
                        request:validation_approval_request(issue),cancel});
                }
                }
                if is_candidate {
                    let field=kind.trim_start_matches("CANDIDATE_");
                    if ["name","address","phone","mobile"].contains(&field){
                        for candidate in recipient.into_iter()
                            .flat_map(|row|row.get("candidates").and_then(Value::as_array))
                            .flatten().filter(|candidate|text(candidate,"field")==field)
                        {
                            let label=text(candidate,"label");
                            let value=text(candidate,"value");
                            if !value.is_empty() &&crate::button::review_action(
                                buttons,if label.is_empty(){value}else{label},
                                ButtonRole::Quiet,enabled
                            ).clicked(){
                                *selected=Some(Action::Candidate{
                                    recipient_id:rid.to_owned(),
                                    field:field.to_owned(),value:value.to_owned(),
                                });
                            }
                        }
                    }
                }
                if kind=="QUANTITY_MISSING"{
                    if let Some(item_id)=iid {
                        if crate::button::review_action(
                            buttons,"1개로 잠정 처리",ButtonRole::Standard,
                            enabled && issue["canApproveOne"]==true&&notice::review_item_context(issue,&analysis.recognition).is_some()
                        ).clicked(){
                            *selected=Some(Action::ApproveOne{
                                recipient_id:rid.to_owned(),item_id:item_id.to_owned()
                            });
                        }
                    }
                }
                if kind=="QUANTITY_MISSING"
                    &&text(issue,"resolution")=="PROVISIONALLY_APPROVED" {
                    if let Some(item_id)=iid {
                        if crate::button::review_action(
                            buttons,"잠정 처리 취소",ButtonRole::Standard,enabled&&notice::review_item_context(issue,&analysis.recognition).is_some()
                        ).clicked(){
                            *selected=Some(Action::CancelApproval{
                                recipient_id:rid.to_owned(),item_id:item_id.to_owned()
                            });
                        }
                    }
                }
                if !model_action{
                    if let Some(caption)=navigation_caption(issue,&analysis.recognition){
                        if crate::button::review_action(buttons,caption,ButtonRole::Standard,enabled).clicked(){
                            *selected=Some(Action::Navigate{
                                kind:kind.to_owned(),recipient_id:rid.to_owned(),
                                item_id:iid.map(str::to_owned),
                                link_key:link_key.map(str::to_owned)
                            });
                        }
                    }
                }
                if let Some(target)=notice::show_freight_rate_actions(buttons,issue,enabled){
                    *selected=Some(Action::OpenFreightRate(target));
                }
                if !address_action_first{
                if let Some(cancel)=show_validation_approval_action(buttons,issue,enabled){
                    *selected=Some(Action::ValidationApproval{recipient_id:rid.to_owned(),
                        request:validation_approval_request(issue),cancel});
                }
                }
                if kind!="SALE_STATUS"{
                    if let Some(cancel)=show_inquiry_action(buttons,issue,enabled){
                        *selected=Some(Action::CustomerInquiry{recipient_id:rid.to_owned(),
                            request:inquiry_request(issue),cancel});
                    }
                }
            });
            // Keep the immediate action ahead of the secondary reference
            // guidance so a narrow panel does not hide the input button.
            if severity!="INFO"{
                let waiting_for_client=kind=="FREIGHT"&&!freight_editable;
                if waiting_for_client||notice::has_freight_rate_targets(issue){
                    let hint=if waiting_for_client{"거래처를 확정하면 운임을 직접 입력할 수 있습니다."}
                        else{"운임 기준을 등록하거나 이번 배송 건의 운임을 직접 입력하세요."};
                    crate::card::review_detail_line(cell,tone,hint);
                }else if let Some(hint)=pricing_registration_hint(kind){
                    crate::card::review_detail_line(cell,tone,hint);
                }
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_advisory_promotes_action_and_keeps_analysis_collapsed(){
        let review=json!({"incompleteBuildingAddress":true,"directoryAvailable":true,
            "sourceAddress":"경기도 가람시 솔빛동 한빛아파트 401동 502호 &a=b",
            "sourcePostcode":"12345","suggestions":[{"road":"경기도 가람시 솔빛로 170"}]});
        let original=original_address_query(&review);
        let url=crate::address_search::original_search_url(&original).unwrap();
        assert_eq!(url.host_str(),Some("search.naver.com"));
        assert_eq!(url.query_pairs().collect::<Vec<_>>(),vec![("query".into(),original.clone().into())]);
        assert!(crate::address_search::original_search_url("가상 주소\n전화번호").is_none());
        let ctx=crate::ui_test_support::test_context();
        let mut action=None;
        let issue=json!({"issueId":"o:r:ADDRESS_REVIEW","orderId":"o","recipientId":"r","inquiryBasis":{},
            "canRequestInquiry":true});
        let mut paint=|events:Vec<egui::Event>|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(650.0,400.0))),
            events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
            address_advisory_card(ui,ReviewTone::Action,&issue,&review,true,&mut action);
        });});
        let output=paint(vec![]);
        let rects=|label|crate::ui_test_support::painted_text_rects(&output,label);
        let top=rects("후보 주소가 맞는지 다시 확인해 주세요.")[0].0;
        let button=rects("거래처에 문의")[0].0;
        assert!(top.bottom()<button.top());
        assert!(rects("경기도 가람시 솔빛로 170").is_empty());
        let search=rects("원문 주소로 검색")[0].0.center();
        let pointer_at=|pos,pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
            pressed,modifiers:egui::Modifiers::NONE};
        let _=paint(vec![egui::Event::PointerMoved(search),pointer_at(search,true)]);
        let opened=paint(vec![pointer_at(search,false)]);
        let requests=opened.platform_output.commands.iter().filter_map(|cmd|match cmd{
            egui::OutputCommand::OpenUrl(request)=>Some(request),_=>None
        }).collect::<Vec<_>>();
        assert_eq!(requests.len(),1);
        assert!(requests[0].new_tab);
        assert_eq!(requests[0].url,url.to_string());
        let pos=button.center();
        let _=paint(vec![egui::Event::PointerMoved(pos),pointer_at(pos,true)]);
        let _=paint(vec![pointer_at(pos,false)]);
        assert!(matches!(action,Some(Action::CustomerInquiry{recipient_id,cancel:false,..}) if recipient_id=="r"));
    }
    #[test]
    fn expanded_address_advisory_paints_distinct_candidates_and_one_shared_lot(){
        let review=json!({"incompleteBuildingAddress":true,"sourceAddress":"Original address",
            "suggestions":[{"road":"Candidate road 168","postcode":"12345","jibun":"Shared lot 694"},
                           {"road":"Candidate road 170","postcode":"12345","jibun":"Shared lot 694"}]});
        let issue=json!({"issueId":"o:r:ADDRESS_REVIEW","orderId":"o","recipientId":"r","canRequestInquiry":true});
        for width in [290.0,600.0]{
            let ctx=crate::ui_test_support::test_context();
            let paint=|time,events|ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,540.0))),
                time:Some(time),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
                use crate::card::review_issue_card;
                review_issue_card(ui,ReviewTone::Action,|ui|{
                    address_advisory_card(ui,ReviewTone::Action,&issue,&review,true,&mut None);
                });
            });});
            let output=paint(0.0,vec![]);
            let disclosure=crate::ui_test_support::painted_text_rects(&output,"주소 분석 보기")[0].0;
            let pos=disclosure.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE};
            paint(0.1,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            paint(0.2,vec![pointer(false)]);
            let output=paint(1.0,vec![]);
            let rect=|label:&str|{
                let rows=crate::ui_test_support::painted_text_rects(&output,label);
                assert_eq!(rows.len(),1,"{label} at width {width}");
                let (ink,clip)=rows[0];
                assert!(ink.right()<=clip.right()+1.0,"{label} is clipped");
                ink
            };
            let title=rect("주소 후보");
            let count=rect("2건");
            let badge=rect("배송지 미확정");
            let first=rect("Candidate road 168");
            let second=rect("Candidate road 170");
            assert!(rect("지번주소: 번지(지번)가 없습니다.").bottom()<title.top());
            assert!(title.right()<count.left() && count.right()<badge.left());
            assert!((title.center().y-badge.center().y).abs()<2.0);
            assert!(badge.bottom()<first.top());
            let mut postcodes=crate::ui_test_support::painted_text_rects(&output,"(12345)");
            assert_eq!(postcodes.len(),2);
            postcodes.sort_by(|a,b|a.0.top().total_cmp(&b.0.top()));
            for ((postal,clip),road) in postcodes.into_iter().zip([first,second]){
                assert!(postal.right()<=clip.right()+1.0);
                assert!(postal.left()<=road.left()+1.0 && postal.top()<=road.top()+2.0);
                if width>=600.0{
                    assert!(postal.right()<road.left(),"{postal:?} vs {road:?}");
                }
            }
            assert!(first.bottom()<second.top());
            assert!(second.bottom()<rect("공통 지번 Shared lot 694").top());
        }
    }

    #[test]
    fn recommendation_button_dispatches_exact_ids_and_reducer_rechecks_sale(){
        struct Fixture(Value);
        impl BandoGateway for Fixture{
            fn load_catalog(&self)->Result<Value,String>{Ok(self.0.clone())}
            fn load_business_state(&self)->Result<Value,String>{Ok(self.0.clone())}
            fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{Err("unused".into())}
            fn save_working_source(&self,_:&crate::preview_store::WorkingSource)->Result<u64,String>{Err("unused".into())}
            fn execute(&self,op:ReadOperation,payload:Value)->Result<Value,String>{
                crate::gateway::LocalGateway.execute(op,payload)
            }
        }
        let product=json!({"id":"p","name":"BD 709 / 보면대","saleStatus":"판매중",
            "origin":"FACTORY","variants":[{"id":"v","color":"Black","wholesale":30000}]});
        let mut product=product;
        product["categories"]=json!(["music"]);
        let state=json!({"categories":[{"id":"music","name":"보면대"}],"products":[product,{"id":"out","name":"BD 708 / 보면대","categories":["music"],
            "saleStatus":"품절","variants":[{"id":"v2"}]}],
            "clients":[{"id":"c","tier":"wholesale"}]});
        let fixture=Fixture(state.clone());
        let item=json!({"id":"i","name":"보면대","raw":"보면대 3개","quantity":3,
            "quantityConfirmed":true,"sources":[{"field":"product","text":"보면대","start":0,"end":3}],
            "match":{"kind":"CATEGORY","productIds":[]}});
        let order=json!({"id":"o","raw":"보면대 3개","clientId":"c",
            "recipients":[{"id":"r","items":[item]}]});
        let mut issues=vec![json!({"kind":"MODEL_CHOICE","severity":"ACTION","recipientId":"r","itemId":"i"})];
        attach_product_recommendations(&fixture,&order,&mut issues,None,None);
        assert_eq!(issues[0]["productRecommendations"].as_array().unwrap().len(),1);
        let analysis=ReceptionAnalysis{
            recognition:order.clone(),source_recognition:None,reference:Vec::new(),client_match:json!({}),
            client_candidates:Vec::new(),matched_client_name:None,chosen_client_name:None,
            directory_count:0,linked_spans:Vec::new()
        };
        let ctx=crate::ui_test_support::test_context();
        let mut selected=None;
        let mut paint=|events:Vec<egui::Event>|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(650.0,400.0))),
            events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
            issue_card(ui,&issues[0],&analysis,true,true,&mut selected);
        });});
        let output=paint(vec![]);
        let rects=crate::ui_test_support::painted_text_rects(&output,"추천: BD 709 / 보면대 (Black)");
        assert_eq!(rects.len(),1);
        let pos=rects[0].0.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
            pressed,modifiers:egui::Modifiers::NONE};
        let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=paint(vec![pointer(false)]);
        drop(paint);
        let Some(Action::ChooseRecommendedProduct{recipient_id,item_id,product_id,variant_id,representative_group_id})=selected else{
            panic!("recommendation button must emit its exact selection");
        };
        assert_eq!((&*recipient_id,&*item_id,&*product_id,&*variant_id),("r","i","p","v"));
        assert!(representative_group_id.is_none());
        let chosen=state["products"][0].clone();
        let mut payload=json!({"action":"set_manual_product","order":order,
            "model":{"rows":order["recipients"],"blocks":[],"assignments":{}},
            "state":state,"cell":{"recipientId":recipient_id,"itemId":item_id,"field":"product"},
            "value":chosen["name"],"product":chosen,"recommendedProduct":true,
            "preserveExistingQuantity":true,"assignmentOrder":[]});
        let applied=fixture.execute(ReadOperation::ManualClassification,payload.clone()).unwrap();
        let item=&applied["model"]["rows"][0]["items"][0];
        assert_eq!(item["productId"],product_id);
        assert_eq!(item["variantId"],variant_id);
        assert_eq!(item["quantity"],3);
        assert_eq!(item["raw"],"보면대 3개");
        assert_eq!(item["quantityConfirmed"],true);
        payload["state"]["products"][0]["saleStatus"]=json!("품절");
        assert!(fixture.execute(ReadOperation::ManualClassification,payload).is_err());
    }
    #[test]
    fn client_match_review_conflict_click_reprices_and_reopens(){
        // The native gateway uses process-wide isolated DB binding. No live
        // database or KakaoTalk session is required for two explicit raw senders.
        const CHILD:&str="ASTERISM_SYNTHETIC_CLIENT_CONFLICT_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-client-conflict-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::client_match_review_conflict_click_reprices_and_reopens","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("CLIENT_CONFLICT_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n주문처: 가상베타상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-98765 2개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let at=chrono::Utc::now().to_rfc3339();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
            "product":{"id":"","code":"GT-98765","name":"GT-98765 / 합성 기타 스탠드","subtitle":"","category":"",
                "categories":[],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                "saleStatus":"판매중","saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["source"],"CONFLICT");
        assert!(analysis.client_match["clientId"].is_null());
        assert_eq!(analysis.client_candidates.len(),2);
        let single=raw.replace("주문처: 가상베타상사\n","");
        let unambiguous=crate::reception_service::analyze_raw(gateway.as_ref(),&single,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(unambiguous.client_match["source"],"RAW_EXPLICIT");
        assert_eq!(unambiguous.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="client-conflict-qa-draft";
        analysis.scope_display(id,raw).unwrap();
        let draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let mut other=draft.clone();other.id="other-qa-order".into();other.raw="다른 주문".into();
        other.analysis_raw=None;other.analysis_evidence=None;other.analysis_view=None;other.client_match=None;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft.clone(),other.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);
        app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());
        app.client_names.insert(b.into(),"가상베타상사".into());
        app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("review projection did not complete");
        };
        refresh(&mut app);
        let paint=|app:&crate::BandoEgui,events,selected:&mut Option<Action>|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),
            events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
            *selected=app.review_panel.show_with_client_actions(ui,app.analysis.as_ref().unwrap(),0,true,true,None,false);
        });});
        let click=|app:&crate::BandoEgui,label:&str|{
            let mut selected=None;
            let output=paint(app,vec![],&mut selected);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"거래처 정보 불일치").len(),1);
            assert!(crate::ui_test_support::painted_text_rects(&output,"거래처 미확정").is_empty());
            assert!(crate::ui_test_support::painted_text_rects(&output,"현재 거래처 승인").is_empty());
            let buttons=crate::ui_test_support::painted_text_rects(&output,label);
            assert_eq!(buttons.len(),1,"visible button {label}");
            let pos=buttons[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(app,vec![egui::Event::PointerMoved(pos),pointer(true)],&mut selected);
            let _=paint(app,vec![pointer(false)],&mut selected);
            selected.expect("button action")
        };
        // Both real raw candidates lead to their precise IDs; arbitrary
        // unlisted IDs and stale review actions cannot start native pricing.
        let stale=click(&app,"가상베타상사");
        assert!(matches!(&stale,Action::ChooseClient(value) if value==b));
        app.active_id=Some(other.id.clone());
        app.handle_review_action(stale,&ctx);
        assert!(app.client_change.is_none());
        assert!(app.drafts[1].client_id.is_none());
        app.active_id=Some(id.into());
        app.handle_review_action(Action::ChooseClient("missing-client".into()),&ctx);
        assert!(app.client_change.is_none());
        assert!(app.drafts[0].client_id.is_none());
        let choose=click(&app,"거래처 선택");
        assert!(matches!(&choose,Action::Navigate{kind,recipient_id,..} if kind=="CLIENT_MATCH_CONFLICT"&&recipient_id.is_empty()));
        app.handle_review_action(choose,&ctx);
        assert!(app.client_chooser.is_some());
        app.client_chooser=None; // leave chooser without selecting a client
        assert!(app.drafts[0].client_id.is_none());
        let alternate=crate::native_order_change::prepare(gateway.as_ref(),&draft,b).unwrap();
        let alt=alternate.pricing_preview.unwrap();
        assert_eq!(alt["linePrices"][0]["unitPrice"],3000);
        let choose=click(&app,"가상알파상사");
        assert!(matches!(&choose,Action::ChooseClient(value) if value==a));
        app.handle_review_action(choose,&ctx);
        assert!(app.client_change.is_some());
        let deadline=Instant::now()+Duration::from_secs(8);
        while app.client_change.is_some()&&Instant::now()<deadline{
            app.poll_client_change(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.client_change.is_none());
        assert_eq!(app.drafts[0].client_id.as_deref(),Some(a),"{:?}",app.source_save_error);
        assert_eq!(app.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        let quote=app.drafts[0].pricing_preview.as_ref().unwrap();
        assert_eq!(quote["linePrices"][0]["unitPrice"],1000);
        assert_eq!(quote["linePrices"][0]["quantity"],2);
        refresh(&mut app);
        let output=paint(&app,vec![],&mut None);
        assert!(crate::ui_test_support::painted_text_rects(&output,"거래처 정보 불일치").is_empty());
        assert!(crate::ui_test_support::painted_text_rects(&output,"거래처 미확정").is_empty());
        let deadline=Instant::now()+Duration::from_secs(8);
        while app.remote_recheck.is_some()&&Instant::now()<deadline{
            app.poll_remote_recheck(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(app.source_autosave.take());
        let saved=gateway.load_working_source().unwrap();
        assert_eq!(saved.drafts[0].client_id.as_deref(),Some(a));
        assert_eq!(saved.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        assert_eq!(saved.drafts[0].pricing_preview.as_ref().unwrap()["linePrices"][0]["unitPrice"],1000);
        assert_eq!(saved.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(saved.drafts[1].raw,other.raw);
        assert!(saved.drafts[1].client_id.is_none());
        assert_eq!(gateway.load_business_state().unwrap(),state,"review edits are not confirmed orders");
        app.drafts=saved.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);
        let output=paint(&app,vec![],&mut None);
        assert!(crate::ui_test_support::painted_text_rects(&output,"거래처 정보 불일치").is_empty());
        println!("CLIENT_CONFLICT_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn review_quantity_and_model_actions_share_one_row_below_guidance(){
        let analysis=ReceptionAnalysis{
            recognition:json!({"recipients":[{"id":"r","name":"검증 수취인",
                "items":[{"id":"i","name":"검증 상품"}]}]}),
            source_recognition:None,reference:Vec::new(),client_match:json!({}),client_candidates:Vec::new(),
            matched_client_name:None,chosen_client_name:None,directory_count:0,
            linked_spans:Vec::new(),
        };
        for (issue,labels) in [
            (json!({"kind":"QUANTITY_MISSING","severity":"ACTION","recipientId":"r","itemId":"i",
                "canApproveOne":true,"canRequestInquiry":true}),
                vec!["1개로 잠정 처리","수량 입력","거래처에 문의"]),
            (json!({"kind":"QUANTITY_MISSING","severity":"INFO","recipientId":"r","itemId":"i",
                "resolution":"PROVISIONALLY_APPROVED"}),
                vec!["1개로 잠정 처리","잠정 처리 취소","수량 수정"]),
            (json!({"kind":"MODEL_CHOICE","severity":"ACTION","recipientId":"r","itemId":"i",
                "canRequestInquiry":true}),vec!["상품 선택","거래처에 문의"]),
        ]{
            let ctx=crate::ui_test_support::test_context();
            let mut selected=None;
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(650.0,400.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    issue_card(ui,&issue,&analysis,true,true,&mut selected);
                });
            });
            assert!(selected.is_none());
            let rects=labels.iter().map(|label|{
                let painted=crate::ui_test_support::painted_text_rects(&output,label);
                assert_eq!(painted.len(),1,"expected one rendered action: {label}");
                painted[0].0
            }).collect::<Vec<_>>();
            for pair in rects.windows(2){
                assert!((pair[0].center().y-pair[1].center().y).abs()<=0.5,
                    "actions must share one row: {labels:?}");
                assert!(pair[0].right()<=pair[1].left());
            }
            assert!(crate::ui_test_support::painted_text_rects(&output,MODEL_RESOLUTION_GUIDANCE).is_empty());
        }
    }

    #[test]
    fn missing_quantity_review_raw_click_approve_cancel_and_correct(){
        const CHILD:&str="ASTERISM_SYNTHETIC_QUANTITY_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-quantity-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","review_panel::tests::missing_quantity_review_raw_click_approve_cancel_and_correct","--nocapture"])
                .env(CHILD,"1").env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root)
                .env_remove("BANDO_EGUI_BUSINESS_DB").env_remove("BANDO_EGUI_CLIENT_INDEX")
                .env_remove("BANDO_EGUI_DEVELOPER_TEST").env("BANDO_HUB_GATEWAY","local")
                .output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("QUANTITY_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        struct Catalog(Value);
        impl BandoGateway for Catalog{
            fn load_catalog(&self)->Result<Value,String>{Ok(self.0.clone())}
            fn load_business_state(&self)->Result<Value,String>{Ok(self.0.clone())}
            fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{
                crate::gateway::LocalGateway.load_working_source()
            }
            fn save_working_source(&self,source:&crate::preview_store::WorkingSource)->Result<u64,String>{
                crate::gateway::LocalGateway.save_working_source(source)
            }
            fn execute(&self,op:ReadOperation,payload:Value)->Result<Value,String>{
                crate::gateway::LocalGateway.execute(op,payload)
            }
        }
        let gateway=Catalog(json!({"products":[
            {"id":"pgt","code":"GT-1","name":"GT-1 / 기타 스탠드","category":"기타",
             "origin":"FACTORY","active":true,"variants":[{"id":"vgt","color":"Black"}]}
        ],"aliases":[],"clients":[]}));
        let raw="수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-1 블랙";
        let analyze=|text:&str|crate::reception_service::analyze_raw(&gateway,text,json!([]),None,None,"AGENCY").unwrap();
        let mut analysis=analyze(raw);
        let mut source=WorkingReception{
            id:"quantity-review-draft".into(),raw:raw.into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,analysis_raw:Some(raw.into()),
            analysis_evidence:Some(analysis.recognition.clone()),analysis_view:None,
            client_match:Some(analysis.client_match.clone()),chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:None,sales_channel_id:None,pricing_preview:None,working_version:None,
            working_synced:false,manual_model:None,folder_image_key:None,edit_history:Vec::new()
        };
        let native=|source:&WorkingReception|manual_workspace::native_order(&gateway,source,
            manual_workspace::current_recognition(source).unwrap()).unwrap();
        let project=|order:&Value|gateway.execute(ReadOperation::OrderIssuesWithActions,
            json!({"order":order,"state":gateway.0})).unwrap()["issues"].as_array().unwrap().clone();
        let missing=|order:&Value|project(order).into_iter().find(|i|i["kind"]=="QUANTITY_MISSING");
        let request_text=|order:&Value|gateway.execute(ReadOperation::RenderAutomaticRequest,
            json!({"settings":{},"order":order,"step":0,"issues":project(order)}))
            .unwrap()["requestText"].as_str().unwrap().to_owned();
        let mut order=native(&source);
        let rid=text(&order["recipients"][0],"id").to_owned();
        let iid=text(&order["recipients"][0]["items"][0],"id").to_owned();
        assert_eq!(order["recipients"][0]["items"][0]["productId"],"pgt");
        assert!(order["recipients"][0]["items"][0]["quantity"].is_null());
        let issue=missing(&order).expect("raw missing quantity creates actual review");
        assert_eq!(issue["severity"],"ACTION");
        assert_eq!(issue["canApproveOne"],true,"synthetic item: {}",order["recipients"][0]["items"][0]);
        assert_eq!(issue["recipientId"],rid);
        assert_eq!(issue["itemId"],iid);
        assert!(request_text(&order).contains("수량을 확인 부탁드립니다."));
        let complete=analyze(&format!("{raw} 3개"));
        let mut normal=source.clone();
        normal.raw=format!("{raw} 3개");
        normal.analysis_raw=Some(normal.raw.clone());
        normal.analysis_evidence=Some(complete.recognition);
        normal.client_match=Some(complete.client_match);
        assert!(missing(&native(&normal)).is_none(),"explicit quantity must not warn");
        analysis.recognition=order.clone();

        let click=|issue:&Value,analysis:&ReceptionAnalysis,label:&str|{
            let ctx=crate::ui_test_support::test_context();
            let mut action=None;
            let mut paint=|events|ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),
                events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
                issue_card(ui,issue,analysis,true,true,&mut action);
            });});
            let shown=paint(vec![]);
            if issue["kind"]=="QUANTITY_MISSING"{
                let heading=if issue["resolution"]=="PROVISIONALLY_APPROVED"{"상품 수량 잠정 적용"}else{"상품 수량 누락"};
                assert_eq!(crate::ui_test_support::painted_text_rects(&shown,heading).len(),1);
            }
            let rects=crate::ui_test_support::painted_text_rects(&shown,label);
            assert_eq!(rects.len(),1,"{label}");
            let pos=rects[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);
            drop(paint);
            action.expect("visible enabled review button")
        };
        let apply=|source:&mut WorkingReception,field:&str,value:Value|{
            let event=manual_workspace::apply_inline(&gateway,source,&manual_workspace::InlineRequest{
                recipient_id:rid.clone(),item_id:(!field.ends_with("CustomerInquiry")).then(||iid.clone()),field:field.into(),value}).unwrap();
            let manual_workspace::Event::Applied{model,assignment_order,order,..}=event else{panic!("inline action")};
            source.manual_model=Some(json!({"sourceRaw":source.raw,"orderType":source.order_type,
                "clientId":source.client_id,"model":model,"assignmentOrder":assignment_order}));
            order
        };
        assert!(matches!(click(&issue,&analysis,"수량 입력"),Action::Navigate{kind,recipient_id,item_id,..}
            if kind=="QUANTITY_MISSING"&&recipient_id==rid&&item_id.as_deref()==Some(iid.as_str())));
        let Action::CustomerInquiry{recipient_id,request,cancel:false}=click(&issue,&analysis,"거래처에 문의") else{panic!("inquiry action")};
        assert_eq!(recipient_id,rid);
        order=apply(&mut source,"requestCustomerInquiry",request);
        let requested=missing(&order).unwrap();
        assert_eq!(requested["canCancelInquiry"],true);
        assert_eq!(requested["severity"],"ACTION");
        assert!(request_text(&order).contains("수량을 확인 부탁드립니다."));
        analysis.recognition=order.clone();
        let Action::CustomerInquiry{recipient_id,request,cancel:true}=click(&requested,&analysis,"문의 취소") else{panic!("cancel inquiry action")};
        assert_eq!(recipient_id,rid);
        order=apply(&mut source,"cancelCustomerInquiry",request);
        let issue=missing(&order).unwrap();
        assert_eq!(issue["canRequestInquiry"],true);
        assert_eq!(issue["canCancelInquiry"],false);
        analysis.recognition=order.clone();
        assert!(matches!(click(&issue,&analysis,"1개로 잠정 처리"),Action::ApproveOne{recipient_id,item_id}
            if recipient_id==rid&&item_id==iid));
        order=apply(&mut source,"approveOne",Value::Null);
        assert_eq!(order["recipients"][0]["items"][0]["quantity"],1);
        assert_eq!(order["recipients"][0]["items"][0]["quantityConfirmed"],false);
        assert_eq!(order["recipients"][0]["items"][0]["quantityApproval"]["quantity"],1);
        let mut stored=gateway.load_working_source().unwrap();
        stored.active_id=Some(source.id.clone());
        stored.raw=raw.into();stored.order_type="AGENCY".into();
        normal.id="other-quantity-draft".into();
        stored.drafts=vec![source.clone(),normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let mut reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[1].manual_model,normal.manual_model);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        source=reopened.drafts.remove(0);
        order=native(&source);
        let approved=missing(&order).expect("provisional review remains an informational fact");
        assert_eq!(approved["severity"],"INFO");
        assert_eq!(approved["resolution"],"PROVISIONALLY_APPROVED");
        assert!(!request_text(&order).contains("수량을 확인 부탁드립니다."));
        analysis.recognition=order.clone();
        assert!(matches!(click(&approved,&analysis,"수량 수정"),Action::Navigate{recipient_id,item_id,..}
            if recipient_id==rid&&item_id.as_deref()==Some(iid.as_str())));
        assert!(matches!(click(&approved,&analysis,"잠정 처리 취소"),Action::CancelApproval{recipient_id,item_id}
            if recipient_id==rid&&item_id==iid));
        order=apply(&mut source,"cancelApproval",Value::Null);
        assert!(order["recipients"][0]["items"][0]["quantityApproval"].is_null());
        let unresolved=project(&order).into_iter().find(|i|i["kind"]=="QUANTITY_LINK"||i["kind"]=="QUANTITY_MISSING").expect("cancelled approval must block again");
        assert_eq!(unresolved["severity"],"ACTION");
        let caption=if unresolved["kind"]=="QUANTITY_LINK"{"수량 분류"}else{"수량 입력"};
        analysis.recognition=order.clone();
        assert!(matches!(click(&unresolved,&analysis,caption),Action::Navigate{recipient_id,item_id,..}
            if recipient_id==rid&&item_id.as_deref()==Some(iid.as_str())));
        order=apply(&mut source,"quantity",json!("3"));
        assert_eq!(order["recipients"][0]["items"][0]["quantity"],3);
        assert_eq!(order["recipients"][0]["items"][0]["quantityConfirmed"],true);
        assert!(missing(&order).is_none());
        assert!(!request_text(&order).contains("수량을 확인 부탁드립니다."));
        assert!(gateway.execute(ReadOperation::ApplyIssueAction,json!({"action":"approve_missing_quantity",
            "order":order,"recipientId":rid,"itemId":iid,"now":"2026-12-24T00:00:00Z","actor":"QA"})).is_err());
        println!("QUANTITY_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn confirmed_product_captions_retain_reason_and_exact_identity(){
        let recognition=json!({"recipients":[{"id":"r","name":"가상 수취인",
            "items":[{"id":"i","name":"709"}]}]});
        let mut issue=json!({"kind":"MODEL","severity":"ACTION","recipientId":"r","itemId":"i",
            "title":"미등록 상품입니다."});
        assert_eq!(workflow_review_text(&issue,"가상 수취인 / 709",&recognition),
            "가상 수취인 \"709\" 제품 선택 필요");
        issue["title"]=json!("등록된 상품과 옵션을 확인하세요");
        assert_eq!(workflow_review_text(&issue,"가상 수취인 / 709",&recognition),
            "가상 수취인 / 709 — 상품 및 옵션 연결 오류");
        issue["kind"]=json!("PRICE");
        issue["title"]=json!("판매가를 등록하세요");
        assert_eq!(workflow_review_text(&issue,"가상 수취인 / 709",&recognition),
            "가상 수취인 / 709 — 판매가 미등록");
    }
    #[test]
    fn unified_calculation_card_keeps_scope_and_requires_real_resolution(){
        let issue=json!({"kind":"CHARGE_CALCULATION","severity":"ACTION","detail":"가상 거래처 입금 청구액 확인 필요",
            "calculationTargets":[{"name":"가상 수취인 01"},{"name":"가상 수취인 02"}]});
        assert_eq!(workflow_review_text(&issue,text(&issue,"detail"),&Value::Null),
            "청구액 계산 불가 (배송 2건)\n가상 수취인 01, 가상 수취인 02");
        assert_eq!(issue_tone(&issue),ReviewTone::Action);
        assert!(issue_instruction(&issue).unwrap().contains("부가세"));
        assert_ne!(issue["canApproveCurrent"],true);
        let unknown=json!({"kind":"CHARGE_CALCULATION","severity":"ACTION","detail":"가상 거래처 입금 청구액 확인 필요"});
        assert!(workflow_review_text(&unknown,text(&unknown,"detail"),&Value::Null).contains("가상 거래처"));
    }
    #[test]
    fn routine_stage_notices_stay_visible_blue_without_changing_native_blockers(){
        for detail in ["가상 수취인: 운임 적용 필요","가상 수취인: 계좌 안내 완료 필요",
            "가상 거래처 입금 청구 90,000원"]{
            let issue=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":detail});
            assert_eq!(issue_tone(&issue),ReviewTone::Info);
            assert_eq!(issue["severity"],"ACTION");
            assert_eq!(workflow_review_text(&issue,detail,&Value::Null),detail);
            assert!(issue_instruction(&issue).is_some());
        }
        for detail in ["가상 수취인: 청구액 미확정","가상 거래처 입금 청구액 확인 필요",
            "가상 수취인: 입금 부족","가상 거래처 입금 청구 오류"]{
            let issue=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":detail});
            assert_eq!(issue_tone(&issue),ReviewTone::Action);
        }
        for kind in ["FREIGHT","ACCOUNT","NOTICE"]{
            assert_eq!(issue_tone(&json!({"kind":kind,"severity":"ACTION"})),ReviewTone::Action);
        }
        assert_eq!(issue_tone(&json!({"kind":"STAGE_BLOCKER","severity":"ERROR",
            "detail":"가상 수취인: 운임 적용 필요"})),ReviewTone::Error);
    }
    #[test]
    fn workflow_review_projection_keeps_original_data_and_approved_state(){
        let issue=json!({"kind":"ACCOUNT","severity":"ACTION","title":"입금 계좌를 등록 / 선택하세요"});
        assert_eq!(workflow_review_text(&issue,"입금 계좌를 등록 / 선택하세요",&json!({})),"입금 계좌 확인 필요");
        assert_eq!(issue["title"],"입금 계좌를 등록 / 선택하세요");
        let origin=json!({"kind":"ORIGIN","severity":"ACTION","title":"발송지를 확인하세요"});
        assert_eq!(workflow_review_text(&origin,"가상 수취인 / 발송지를 확인하세요",&json!({})),"가상 수취인 / 출고지 미확정");
        let approved=json!({"kind":"NOTICE","severity":"INFO","resolution":"USER_APPROVED"});
        assert!(issue_instruction(&approved).is_none());
        assert_eq!(workflow_review_text(&approved,"변경된 금액 / 계좌 재안내 사용자 승인",&json!({})),"변경된 금액 / 계좌 재안내 사용자 승인");
        let unapproved=json!({"kind":"SALE_STATUS","severity":"ACTION"});
        assert!(!issue_instruction(&unapproved).unwrap().contains("현재 정보 승인"));
        let stage=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":"수취인: 청구액 미확정"});
        assert!(issue_instruction(&stage).unwrap().contains("청구액을 확정"));
        let unknown=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":"다른 오류"});
        assert!(issue_instruction(&unknown).is_none());
        for (detail,expected) in [
            ("가상 거래처 입금 청구 12,000원","미입금 금액"),
            ("가상 거래처 입금 청구액 확인 필요","기존 입금 내역"),
            ("가상 수취인: 입금 부족","부족한 금액"),
        ]{
            let issue=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":detail});
            assert!(issue_instruction(&issue).unwrap().contains(expected));
            assert_eq!(workflow_review_text(&issue,detail,&Value::Null),detail);
        }
        let unrelated=json!({"kind":"STAGE_BLOCKER","severity":"ACTION","detail":"가상 거래처 입금 청구 오류"});
        assert!(issue_instruction(&unrelated).is_none());
    }
    #[test]
    fn recovered_review_labels_keep_native_issue_identity_and_approval(){
        for (kind,old,expected) in [
            ("CLIENT","거래처를 선택하면 단가가 적용됩니다","거래처 선택 필요"),
            ("CLIENT_MATCH_CONFLICT","발주처 매칭 충돌","거래처 정보 불일치"),
            ("CLIENT_MATCH_ERROR","거래처 자동 매칭 오류","거래처 자동선택 실패"),
            ("RECIPIENT","수취인과 상품을 추가하세요","수취인 정보 없음"),
            ("NAME","수취인 이름을 확인하세요","수취인명 누락"),
            ("CONTACT","연락처가 없습니다","연락처 누락"),
            ("QUANTITY_MISSING","상품에 귀속된 수량을 확정하세요.","수량 미기재"),
            ("QUANTITY_INVALID","수량을 확인하세요","수량 오류"),
            ("PRICE","판매가를 등록하세요","판매가 미등록"),
            ("FREIGHT","배송 운임을 확인하세요","운임 미확정"),
        ]{
            let issue=json!({"kind":kind,"title":old,"canApproveCurrent":false});
            assert_eq!(review_caption(&issue,&json!({})).as_ref(),expected);
            assert_eq!(issue["title"],old);
            assert_eq!(issue["canApproveCurrent"],false);
        }
        let address=json!({"kind":"ADDRESS","recipientId":"r","title":"상세 배송주소가 부족합니다"});
        let recognition=json!({"recipients":[{"id":"r","address":""}]});
        assert_eq!(review_caption(&address,&recognition).as_ref(),"배송주소 누락");
        assert_eq!(review_caption(&address,&json!({})).as_ref(),"기본주소 확인 필요");
        let quantity=json!({"kind":"QUANTITY_MISSING","resolution":"PROVISIONALLY_APPROVED"});
        assert_eq!(review_caption(&quantity,&json!({})).as_ref(),"수량 잠정 처리 완료");
        let phone=json!({"kind":"CONTACT","title":"휴대폰 번호가 6자리입니다."});
        assert_eq!(review_caption(&phone,&json!({})).as_ref(),"휴대폰 번호가 6자리입니다.");
    }
    #[test]
    fn unidentified_product_caption_names_recipient_and_product(){
        let recognition=json!({"recipients":[{"id":"r","name":"가상 수취인","items":[{"id":"i","name":"709"}]}]});
        let issue=json!({"kind":"MODEL","severity":"ACTION","recipientId":"r","itemId":"i"});
        assert_eq!(unidentified_product_caption(&issue,&recognition).as_deref(),
            Some("가상 수취인 \"709\" 제품 선택 필요"));
        assert!(unidentified_product_caption(&issue,&json!({})).is_none());
    }
    #[test]
    fn inherited_caption_counts_distinct_deliveries_and_preserves_issue_indices(){
        let recognition=json!({"recipients":[
            {"id":"a","items":[{"id":"i1","name":"709 / 보면대","match":{"term":"보면대"}},
                {"id":"i2","name":"709 / 보면대","match":{"term":"보면대"}}]},
            {"id":"b","items":[{"id":"i3","name":"709 / 보면대","match":{"term":"보면대"}}]},
            {"id":"c","items":[{"id":"i4","name":"709 / 보면대","match":{"term":"보면대"}},
                {"id":"i5","name":"710 / 보면대","match":{"term":"보면대"}}]}
        ]});
        let issues=vec![json!({"recipientId":"a","itemId":"i1"}),
            json!({"recipientId":"a","itemId":"i2"}),json!({"recipientId":"b","itemId":"i3"}),
            json!({"recipientId":"c","itemId":"i4"}),json!({"recipientId":"c","itemId":"i5"})];
        let groups=inherited_message_groups(&issues,&[0,1,2,3,4],&recognition);
        assert_eq!(groups,vec![("'보면대'를 709로 잠정 적용 (배송 3건)".into(),vec![0,1,2,3]),
            ("'보면대'를 710으로 잠정 적용 (배송 1건)".into(),vec![4])]);
    }
    #[test]
    fn fixed_model_shortcut_prefers_visible_recipient_and_requires_item_identity(){
        let issues=vec![
            json!({"kind":"PRICE","recipientId":"r2","itemId":"p"}),
            json!({"kind":"MODEL","recipientId":"r1","itemId":"i1"}),
            json!({"kind":"MODEL_CHOICE","recipientId":"r2","itemId":"i2"}),
            json!({"kind":"MODEL","recipientId":"r3"})
        ];
        let indices=[0,1,2,3];
        assert_eq!(text(preferred_model_issue(&issues,&indices,"r2").unwrap(),"itemId"),"i2");
        assert_eq!(text(preferred_model_issue(&issues,&indices,"r3").unwrap(),"itemId"),"i1");
        assert!(preferred_model_issue(&issues,&[0,3],"r3").is_none());
        assert!(matches!(model_navigation(&issues[2]),Action::Navigate{recipient_id,item_id,..}
            if recipient_id=="r2"&&item_id.as_deref()==Some("i2")));
    }
    #[test]
    fn registration_guidance_names_the_management_path_and_keeps_manual_input(){
        let price=pricing_registration_hint("PRICE").unwrap();
        assert!(price.contains("상품 관리")&&price.contains("거래처 등급별 판매가")&&price.contains("단가를 직접 입력"));
        let freight=pricing_registration_hint("FREIGHT").unwrap();
        assert!(freight.contains("운임 관리")&&freight.contains("수량별 운임")&&freight.contains("운임을 직접 입력"));
        for kind in ["MODEL","CLIENT","QUANTITY_MISSING","NOTICE","ACCOUNT"]{
            assert!(pricing_registration_hint(kind).is_none());
        }
    }
    #[test]
    fn missing_contact_review_click_inquire_cancel_enter_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_CONTACT_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-contact-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::missing_contact_review_click_inquire_cancel_enter_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("CONTACT_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\nGT-98765 2개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let at=chrono::Utc::now().to_rfc3339();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
            "product":{"id":"","code":"GT-98765","name":"GT-98765 / 합성 기타 스탠드","subtitle":"","category":"",
                "categories":[],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                "saleStatus":"판매중","saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="contact-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        assert!(analysis.recognition["recipients"][0]["phone"].as_str().unwrap_or("").is_empty());
        assert!(analysis.recognition["recipients"][0]["mobile"].as_str().unwrap_or("").is_empty());
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        assert!(!rid.is_empty());
        let normal_raw=raw.replace("GT-98765 2개","010-1234-5678\nGT-98765 2개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="contact-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let other_order=manual_workspace::native_order(gateway.as_ref(),&normal,manual_workspace::current_recognition(&normal).unwrap()).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":other_order,"state":state})).unwrap();
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="CONTACT"));
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());
        app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native contact review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("contact review projection timed out");
        };
        let contacts=|app:&crate::BandoEgui|app.review_panel.issues.iter().filter(|i|i["kind"]=="CONTACT").cloned().collect::<Vec<_>>();
        let click=|app:&crate::BandoEgui,label:&str,enabled:bool|{
            let items=contacts(app);assert_eq!(items.len(),1);
            let issue=&items[0];assert_eq!(issue["recipientId"],rid);
            let click_ctx=crate::ui_test_support::test_context();
            let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let shown=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&shown,"연락처 누락").len(),1);
            let buttons=crate::ui_test_support::painted_text_rects(&shown,label);
            assert_eq!(buttons.len(),1,"contact action {label}");
            let pos=buttons[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);
            drop(paint);
            selected
        };
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"contact action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
            refresh(app);
        };
        refresh(&mut app);
        assert_eq!(contacts(&app)[0]["severity"],"ACTION");
        assert_ne!(contacts(&app)[0]["canApproveCurrent"],true);
        assert!(click(&app,"연락처 입력",false).is_none());
        let stale=click(&app,"연락처 입력",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.inline_editor.is_none()&&app.inline_change.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let inquiry=click(&app,"거래처에 문의",true).unwrap();
        assert!(matches!(&inquiry,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(inquiry,&ctx);
        assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(contacts(&app)[0]["canCancelInquiry"],true);
        let cancel=click(&app,"문의 취소",true).unwrap();
        assert!(matches!(&cancel,Action::CustomerInquiry{recipient_id,cancel:true,..} if recipient_id==&rid));
        app.handle_review_action(cancel,&ctx);settle(&mut app);
        assert_eq!(contacts(&app)[0]["canRequestInquiry"],true);
        let enter=click(&app,"연락처 입력",true).unwrap();
        assert!(matches!(&enter,Action::Navigate{kind,recipient_id,link_key,..} if kind=="CONTACT"&&recipient_id==&rid&&link_key.as_deref().is_some_and(|key|key.ends_with(":mobile"))));
        app.handle_review_action(enter,&ctx);
        let editor=app.inline_editor.as_mut().expect("review must open real mobile input");
        assert_eq!(editor.target.recipient_id,rid);assert_eq!(editor.target.field,"mobile");
        editor.text="010-1234-5678".into();
        app.submit_inline_edit(&ctx);
        assert!(app.inline_change.is_some());settle(&mut app);
        assert!(contacts(&app).is_empty(),"valid contact must resolve original warning");
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);assert!(contacts(&app).is_empty(),"reopened warning must stay resolved");
        assert_eq!(text(&app.analysis.as_ref().unwrap().recognition["recipients"][0],"mobile"),"010-1234-5678");
        assert_eq!(gateway.load_business_state().unwrap(),state,"unconfirmed review edits must not mutate operating facts");
        println!("CONTACT_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn missing_name_review_click_inquire_cancel_enter_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_NAME_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-name-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::missing_name_review_click_inquire_cancel_enter_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("NAME_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-98765 2개\n\n주소: 경기도 성남시 분당구 불정로 6\n010-2345-6789\nGT-98765 3개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let at=chrono::Utc::now().to_rfc3339();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
            "product":{"id":"","code":"GT-98765","name":"GT-98765 / 합성 기타 스탠드","subtitle":"","category":"",
                "categories":[],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                "saleStatus":"판매중","saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="name-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rows=analysis.recognition["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2,"raw must retain the separate delivery rows");
        assert_eq!(rows[0]["name"],"김가상");assert_eq!(rows[0]["items"][0]["quantity"],2);
        assert_eq!(rows[1]["name"],"");assert_eq!(rows[1]["mobile"],"010-2345-6789");assert_eq!(rows[1]["items"][0]["quantity"],3);
        let original_named=rows[0].clone();let original_unnamed=rows[1].clone();
        let rid=text(&rows[1],"id").to_owned();
        assert!(!rid.is_empty());
        let normal_raw=raw.replace("\n\n주소: 경기도","\n\n수취인: 박가상\n주소: 경기도");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="name-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let other_order=manual_workspace::native_order(gateway.as_ref(),&normal,manual_workspace::current_recognition(&normal).unwrap()).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":other_order,"state":state})).unwrap();
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="NAME"));
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());
        app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native name review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("name review projection timed out");
        };
        let names=|app:&crate::BandoEgui|app.review_panel.issues.iter().filter(|i|i["kind"]=="NAME").cloned().collect::<Vec<_>>();
        let request_text=|app:&crate::BandoEgui|app.review_panel.draft_message(&app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev)).expect("exact request projection").as_ref().expect("native request rendered").0.clone();
        let notice="수취인 이름 누락 확인 부탁드립니다.";
        let click=|app:&crate::BandoEgui,label:&str,enabled:bool|{
            let items=names(app);assert_eq!(items.len(),1);
            let issue=&items[0];assert_eq!(issue["recipientId"],rid);
            let click_ctx=crate::ui_test_support::test_context();
            let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let shown=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&shown,"수취인명 누락").len(),1);
            let buttons=crate::ui_test_support::painted_text_rects(&shown,label);
            assert_eq!(buttons.len(),1,"name action {label}");
            let pos=buttons[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);
            drop(paint);
            selected
        };
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"name action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
            refresh(app);
        };
        refresh(&mut app);
        assert_eq!(names(&app)[0]["severity"],"ACTION");
        assert_ne!(names(&app)[0]["canApproveCurrent"],true);
        // Genuine missing fields are already included in the approved automatic request.
        assert_eq!(request_text(&app).matches(notice).count(),1);
        assert!(click(&app,"수취인명 입력",false).is_none());
        let stale=click(&app,"수취인명 입력",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.inline_editor.is_none()&&app.inline_change.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let inquiry=click(&app,"거래처에 문의",true).unwrap();
        assert!(matches!(&inquiry,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(inquiry,&ctx);
        assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(names(&app)[0]["canCancelInquiry"],true);
        assert_eq!(request_text(&app).matches(notice).count(),1);
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        app.drafts=reopened.drafts.clone();
        app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert_eq!(names(&app)[0]["canCancelInquiry"],true);
        assert_eq!(request_text(&app).matches(notice).count(),1);
        let cancel=click(&app,"문의 취소",true).unwrap();
        assert!(matches!(&cancel,Action::CustomerInquiry{recipient_id,cancel:true,..} if recipient_id==&rid));
        app.handle_review_action(cancel,&ctx);settle(&mut app);
        assert_eq!(names(&app)[0]["canRequestInquiry"],true);
        // Cancel clears the explicit inquiry state, not the still-missing customer field.
        assert_ne!(names(&app)[0]["inquiryRequested"],true);
        assert_eq!(request_text(&app).matches(notice).count(),1);
        let enter=click(&app,"수취인명 입력",true).unwrap();
        assert!(matches!(&enter,Action::Navigate{kind,recipient_id,link_key,..} if kind=="NAME"&&recipient_id==&rid&&link_key.as_deref().is_some_and(|key|key.ends_with(":name"))));
        app.handle_review_action(enter,&ctx);
        let editor=app.inline_editor.as_mut().expect("review must open real name input");
        assert_eq!(editor.target.recipient_id,rid);assert_eq!(editor.target.field,"name");
        editor.text="박가상".into();
        app.submit_inline_edit(&ctx);
        assert!(app.inline_change.is_some());settle(&mut app);
        assert!(names(&app).is_empty(),"valid name must resolve original warning");
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);assert!(names(&app).is_empty(),"reopened warning must stay resolved");
        assert!(!request_text(&app).contains(notice),"resolved field must leave the request");
        let final_rows=app.analysis.as_ref().unwrap().recognition["recipients"].as_array().unwrap();
        assert_eq!(final_rows[1]["name"],"박가상");assert_eq!(final_rows[1]["mobile"],original_unnamed["mobile"]);assert_eq!(final_rows[1]["address"],original_unnamed["address"]);assert_eq!(final_rows[1]["items"],original_unnamed["items"]);
        assert_eq!(final_rows[0]["name"],original_named["name"]);assert_eq!(final_rows[0]["address"],original_named["address"]);assert_eq!(final_rows[0]["mobile"],original_named["mobile"]);assert_eq!(final_rows[0]["items"],original_named["items"]);
        assert_eq!(gateway.load_business_state().unwrap(),state,"unconfirmed review edits must not mutate operating facts");
        println!("NAME_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn model_choice_review_recommendation_from_raw_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_MODEL_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-model-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::model_choice_review_recommendation_from_raw_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("MODEL_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n가상분류스탠드 3개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","품절")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let selling=state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98765").unwrap();
        let pid=text(selling,"id").to_owned();let vid=text(&selling["variants"][0],"id").to_owned();
        let product_label=format!("추천: {}",text(selling,"name"));
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="model-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        let original_item=analysis.recognition["recipients"][0]["items"][0].clone();
        let iid=text(&original_item,"id").to_owned();
        assert_eq!(original_item["match"]["kind"],"CATEGORY","raw item: {original_item}");
        assert_eq!(original_item["quantity"],3);
        assert!(text(&original_item,"productId").is_empty());
        let normal_raw=raw.replace("가상분류스탠드 3개","GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="model-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let other_order=manual_workspace::native_order(gateway.as_ref(),&normal,manual_workspace::current_recognition(&normal).unwrap()).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":other_order,"state":state})).unwrap();
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|matches!(text(i,"kind"),"MODEL_CHOICE"|"MODEL")));
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native model review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("model review projection timed out");
        };
        let models=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|matches!(text(i,"kind"),"MODEL_CHOICE"|"MODEL")).cloned().collect::<Vec<_>>();
        refresh(&mut app);
        let issues=models(&app);assert_eq!(issues.len(),1);
        let issue=&issues[0];assert_eq!(issue["kind"],"MODEL_CHOICE");assert_eq!(issue["severity"],"ACTION");
        assert_eq!(issue["recipientId"],rid);assert_eq!(issue["itemId"],iid);
        let candidates=issue["productRecommendations"].as_array().expect("real assigned catalog recommendations");
        assert_eq!(candidates.len(),1,"{candidates:?}");
        assert_eq!(candidates[0]["productId"],pid);assert_eq!(candidates[0]["variantId"],vid);
        let click=|app:&crate::BandoEgui,enabled:bool|{
            let issues=models(app);let issue=&issues[0];
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 모델 선택 필요").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,&product_label);
            assert_eq!(labels.len(),1,"candidate button {product_label}");
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        assert!(click(&app,false).is_none());
        let stale=click(&app,true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.inline_change.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let chosen=click(&app,true).unwrap();
        assert!(matches!(&chosen,Action::ChooseRecommendedProduct{recipient_id,item_id,product_id,variant_id,..}
            if recipient_id==&rid&&item_id==&iid&&product_id==&pid&&variant_id==&vid));
        app.handle_review_action(chosen,&ctx);
        assert!(app.inline_change.is_some());
        let deadline=Instant::now()+Duration::from_secs(8);
        loop{
            app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
            if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
            assert!(Instant::now()<deadline,"model action timed out");std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        refresh(&mut app);assert!(models(&app).is_empty(),"selected registered model must resolve warning");
        let item=&app.analysis.as_ref().unwrap().recognition["recipients"][0]["items"][0];
        assert_eq!(item["productId"],pid);assert_eq!(item["variantId"],vid);
        assert_eq!(item["quantity"],3);assert_eq!(item["raw"],original_item["raw"]);
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);assert!(models(&app).is_empty(),"reopened warning must stay resolved");
        let item=&app.analysis.as_ref().unwrap().recognition["recipients"][0]["items"][0];
        assert_eq!(item["productId"],pid);assert_eq!(item["variantId"],vid);assert_eq!(item["quantity"],3);
        assert_eq!(gateway.load_business_state().unwrap(),state,"unconfirmed review must not mutate operating facts");
        println!("MODEL_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn missing_price_review_raw_click_edit_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_PRICE_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-price-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::missing_price_review_raw_click_edit_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("PRICE_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-98766 3개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":if code=="GT-98766"{Value::Null}else{json!(1000)},"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let selling=state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98766").unwrap();
        let pid=text(selling,"id").to_owned();let vid=text(&selling["variants"][0],"id").to_owned();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="price-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        let original_item=analysis.recognition["recipients"][0]["items"][0].clone();
        let iid=text(&original_item,"id").to_owned();
        assert_eq!(original_item["productId"],pid,"raw item: {original_item}");
        assert_eq!(original_item["variantId"],vid);
        assert_eq!(original_item["quantity"],3);
        let normal_raw=raw.replace("GT-98766 3개","GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="price-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        // The native automatic client-selection worker supplies initial prices.
        // Unpriced raw recognition alone is not a normal pricing comparison.
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let other_order=prepared.order.unwrap();
        let normal_quote=prepared.pricing_preview.unwrap();
        assert_eq!(normal_quote["linePrices"][0]["unitPrice"],1000);
        normal.pricing_preview=Some(normal_quote);
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":other_order,"state":state})).unwrap();
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&draft,a).unwrap();
        let missing_quote=prepared.pricing_preview.unwrap();
        assert!(missing_quote["linePrices"][0]["unitPrice"].is_null());
        draft.pricing_preview=Some(missing_quote);
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="PRICE"));
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native price review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("price review projection timed out");
        };


        let prices=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|i["kind"]=="PRICE").cloned().collect::<Vec<_>>();
        let click=|app:&crate::BandoEgui,enabled:bool|{
            let issues=prices(app);assert_eq!(issues.len(),1);
            let issue=&issues[0];assert_eq!(issue["recipientId"],rid);assert_eq!(issue["itemId"],iid);
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 단가 미등록").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,"단가 입력");
            assert_eq!(labels.len(),1);
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"price edit timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
            refresh(app);
        };
        refresh(&mut app);
        assert_eq!(prices(&app)[0]["severity"],"ACTION");
        assert!(click(&app,false).is_none());
        let stale=click(&app,true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.inline_editor.is_none()&&app.inline_change.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let enter=click(&app,true).unwrap();
        assert!(matches!(&enter,Action::Navigate{kind,recipient_id,item_id,..} if kind=="PRICE"&&recipient_id==&rid&&item_id.as_deref()==Some(iid.as_str())));
        app.handle_review_action(enter,&ctx);
        let editor=app.inline_editor.as_mut().expect("price warning must open actual editor");
        assert_eq!(editor.target.recipient_id,rid);assert_eq!(editor.target.item_id.as_deref(),Some(iid.as_str()));
        assert_eq!(editor.target.field,"unitPrice");
        editor.text="-1".into();app.submit_inline_edit(&ctx);
        assert!(app.inline_change.is_none());assert!(app.inline_editor.is_some());
        assert!(app.source_save_error.is_some());assert_eq!(prices(&app).len(),1);
        app.inline_editor.as_mut().unwrap().text="2,400".into();
        app.submit_inline_edit(&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert!(prices(&app).is_empty(),"valid price must resolve original warning");
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);assert!(prices(&app).is_empty(),"reopened price warning must stay resolved");
        let item=&app.analysis.as_ref().unwrap().recognition["recipients"][0]["items"][0];
        assert_eq!(item["productId"],pid);assert_eq!(item["variantId"],vid);assert_eq!(item["quantity"],3);
        let quote=app.drafts[0].pricing_preview.as_ref().expect("manual price edit must persist quote");
        let line=quote["linePrices"].as_array().unwrap().iter().find(|line|line["itemId"]==iid).unwrap();
        assert_eq!(line["unitPrice"],2400);assert_eq!(line["amount"],7200);
        assert_eq!(gateway.load_business_state().unwrap(),state,"manual order price cannot mutate master prices");
        println!("PRICE_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn missing_item_review_raw_picker_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_ITEM_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-item-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::missing_item_review_raw_picker_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("ITEM_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let selling=state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98766").unwrap();
        let pid=text(selling,"id").to_owned();let vid=text(&selling["variants"][0],"id").to_owned();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="item-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        assert!(analysis.recognition["recipients"][0]["items"].as_array().unwrap().is_empty(),
            "raw delivery without a product: {}",analysis.recognition);
        let normal_raw=format!("{raw}GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="item-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":prepared.order.unwrap(),"state":state})).unwrap();
        normal.pricing_preview=prepared.pricing_preview;
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="ITEM"));
        draft.pricing_preview=crate::native_order_change::prepare(gateway.as_ref(),&draft,a).unwrap().pricing_preview;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"합성악기상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native item review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("item review projection timed out");
        };
        let items=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|i["kind"]=="ITEM").cloned().collect::<Vec<_>>();
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let click=|app:&crate::BandoEgui,caption:&str,enabled:bool|{
            let issues=items(app);assert_eq!(issues.len(),1,"{issues:?}");
            let issue=&issues[0];assert_eq!(issue["recipientId"],rid);assert_eq!(issue["severity"],"ACTION");
            assert_ne!(issue["internalReviewFirst"],true,"missing product must be distinct from an unassigned source");
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(window),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 정보 누락").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(labels.len(),1);
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        refresh(&mut app);
        assert!(click(&app,"상품 추가",false).is_none());
        let stale=click(&app,"상품 추가",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.product_picker.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"item action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);refresh(app);
        };
        assert!(click(&app,"거래처에 문의",false).is_none());
        let inquiry=click(&app,"거래처에 문의",true).unwrap();
        assert!(matches!(&inquiry,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(inquiry,&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(items(&app)[0]["canCancelInquiry"],true);
        let cancel=click(&app,"문의 취소",true).unwrap();
        assert!(matches!(&cancel,Action::CustomerInquiry{recipient_id,cancel:true,..} if recipient_id==&rid));
        app.handle_review_action(cancel,&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(items(&app)[0]["canRequestInquiry"],true);
        let enter=click(&app,"상품 추가",true).unwrap();
        assert!(matches!(&enter,Action::Navigate{kind,recipient_id,item_id,..} if kind=="ITEM"&&recipient_id==&rid&&item_id.is_none()));
        app.handle_review_action(enter,&ctx);
        assert!(app.product_picker.as_ref().is_some_and(|(order,source,row,_)|order==id&&source==raw&&row==&rid));
        // Paint the actual selection dialog until its asynchronous catalog has loaded.
        let paint=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|app.show_product_picker(ctx,window));
        let expected=crate::management_queries::query_manual_products(gateway.as_ref(),None,"GT-98766",a,"","").unwrap();
        assert!(expected.products.iter().any(|p|p["id"]==pid),"native picker search did not return product: {:?}",expected.products);
        let _=paint(&mut app,vec![]);
        let _=paint(&mut app,vec![]);
        let _=paint(&mut app,vec![egui::Event::Text("GT-98766".into())]);
        fn labels(shape:&egui::Shape,out:&mut Vec<String>){
            match shape{
                egui::Shape::Text(t)=>out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(shapes)=>for shape in shapes{labels(shape,out);},
                _=>{}
            }
        }
        let deadline=Instant::now()+Duration::from_secs(8);
        let pos=loop{
            let output=paint(&mut app,vec![]);
            let rects=crate::ui_test_support::painted_text_rects(&output,text(selling,"name"));
            if rects.len()==1 {break rects[0].0.center();}
            if Instant::now()>=deadline{
                let mut seen=Vec::new();for shape in &output.shapes{labels(&shape.shape,&mut seen);}
                panic!("catalog item not painted: target {:?}, visible {seen:?}",text(selling,"name"));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=paint(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=paint(&mut app,vec![pointer(false)]);
        assert!(app.product_picker.is_none(),"click must select actual registered product");
        assert!(app.inline_change.is_some(),"selection must dispatch native addItem reducer");
        settle(&mut app);assert!(items(&app).is_empty(),"added product must resolve missing item");
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        refresh(&mut app);assert!(items(&app).is_empty(),"reopened item warning must stay resolved");
        let added=&app.analysis.as_ref().unwrap().recognition["recipients"][0]["items"];
        assert_eq!(added.as_array().unwrap().len(),1);
        assert_eq!(added[0]["productId"],pid);assert_eq!(added[0]["variantId"],vid);
        assert_eq!(added[0]["quantity"],1);
        assert_eq!(gateway.load_business_state().unwrap(),state,"adding an unconfirmed item cannot mutate master data");
        println!("ITEM_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn item_review_replaced_source_distinguishes_material_state(){
        const CHILD:&str="ASTERISM_SYNTHETIC_ITEM_REPLACEMENT_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-item-replacement-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::item_review_replaced_source_distinguishes_material_state","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("ITEM_REPLACEMENT_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="item-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        assert!(analysis.recognition["recipients"][0]["items"].as_array().unwrap().is_empty(),
            "raw delivery without a product: {}",analysis.recognition);
        let normal_raw=format!("{raw}GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="item-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":prepared.order.unwrap(),"state":state})).unwrap();
        normal.pricing_preview=prepared.pricing_preview;
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="ITEM"));
        draft.pricing_preview=crate::native_order_change::prepare(gateway.as_ref(),&draft,a).unwrap().pricing_preview;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"합성악기상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native item review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("item review projection timed out");
        };
        let items=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|i["kind"]=="ITEM").cloned().collect::<Vec<_>>();
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let click=|app:&crate::BandoEgui,caption:&str,enabled:bool|{
            let issues=items(app);assert_eq!(issues.len(),1,"{issues:?}");
            let issue=&issues[0];assert_eq!(issue["recipientId"],rid);assert_eq!(issue["severity"],"ACTION");
            assert_ne!(issue["internalReviewFirst"],true,"missing product must be distinct from an unassigned source");
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(window),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 정보 누락").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(labels.len(),1);
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        refresh(&mut app);
        assert!(click(&app,"상품 추가",false).is_none());
        let stale=click(&app,"상품 추가",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.product_picker.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"item action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);refresh(app);
        };
        assert!(click(&app,"거래처에 문의",false).is_none());
        let inquiry=click(&app,"거래처에 문의",true).unwrap();
        assert!(matches!(&inquiry,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(inquiry,&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(items(&app)[0]["canCancelInquiry"],true);

        let request_text=|app:&crate::BandoEgui|app.review_panel.draft_message(
            &app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev))
            .expect("current request projection").as_ref().expect("native request rendered").0.clone();
        assert_eq!(items(&app)[0]["materialState"],"MISSING");
        let old_message=request_text(&app);
        assert!(!old_message.is_empty());

        // A product written before two separated recipient blocks remains
        // unassigned. The second recipient has its own confirmed product.
        // Fix the verified input: a parser regression must not select another fixture.
        let peer="수취인: 이가상\n주소: 경기도 고양시 일산동구 중앙로 100\n010-2222-3333\n";
        let new_raw=format!("GT-98766 3개\n\n{raw}\n{peer}GT-98765 3개");
        let expected_recipient="김가상";
        let observed=crate::reception_service::analyze_raw(
            gateway.as_ref(),&new_raw,json!([]),None,None,"DEALER").unwrap();
        let rows=observed.recognition["recipients"].as_array().unwrap();
        assert_eq!(rows.len(),2);
        let target=rows.iter().find(|r|r["name"]==expected_recipient).unwrap();
        assert_eq!(target["sourceMaterialStates"]["product"],"UNASSIGNED");
        assert!(target["items"].as_array().unwrap().is_empty());
        let other=rows.iter().find(|r|r["name"]=="이가상").unwrap();
        assert_eq!(other["sourceMaterialStates"]["product"],"CONFIRMED");
        assert_eq!(other["items"][0]["quantity"],3);
        // The approved replacement calls the ordinary intake and autosave path.
        app.pending_replace=Some(crate::PendingReplace{
            text:new_raw.clone(),order_type:crate::OrderType::Dealer,chat:None,
            input_method:"TEXT_PASTE",clipboard_sequence:None,ocr_original:None,
            ocr_learning_used:false,ocr_model_suggestion:None,
        });
        assert!(app.approve_pending_replace(&ctx));
        assert_eq!(app.drafts[0].raw,new_raw);
        assert!(app.drafts[0].analysis_evidence.is_none());
        assert!(app.drafts[0].manual_model.is_none(),"approved source replacement invalidates old manual edits");
        app.start_source_analysis(ctx.clone());
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{
            app.poll_source_analysis(&ctx);app.poll_auto_client_change();app.poll_remote_recheck(&ctx);
            app.poll_source_saves(&ctx);
            if !app.analysis_pending&&app.auto_client_change.is_none()&&app.remote_recheck.is_none(){break;}
            assert!(Instant::now()<deadline,"native source analysis timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.analysis_error.is_none(),"{:?}",app.analysis_error);
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        refresh(&mut app);
        let new_rid=text(app.analysis.as_ref().unwrap().recognition["recipients"].as_array().unwrap().iter()
            .find(|r|r["name"]==expected_recipient).expect("same named recipient"),"id").to_owned();
        let issue_for=|app:&crate::BandoEgui|items(app).into_iter().find(|i|i["recipientId"]==new_rid)
            .expect("recipient's ITEM issue");
        assert_eq!(items(&app).len(),1,"confirmed sibling must not inherit ITEM warning");
        let issue=issue_for(&app);
        assert_eq!(issue["materialState"],"UNASSIGNED");
        assert_eq!(issue["internalReviewFirst"],true);
        assert_eq!(issue["canRequestInquiry"],true,"old inquiry cannot silently move to replacement raw");
        assert_ne!(issue["inquiryRequested"],true);
        let base=request_text(&app);
        let select=|app:&crate::BandoEgui,caption:&str|{
            let issue=issue_for(app);
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(window),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,&issue,app.analysis.as_ref().unwrap(),true,true,&mut selected));});
            let output=paint(vec![]);
            let labels=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(labels.len(),1,"new source action {caption}");
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected.expect("native new review action")
        };
        let action=select(&app,"거래처에 문의");
        app.handle_review_action(action,&ctx);settle(&mut app);
        assert_eq!(issue_for(&app)["canCancelInquiry"],true);
        assert_ne!(request_text(&app),base,"explicit inquiry must change native copy output");
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].raw,new_raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts.clone();app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert_eq!(issue_for(&app)["canCancelInquiry"],true);
        let action=select(&app,"문의 취소");
        app.handle_review_action(action,&ctx);settle(&mut app);
        assert_eq!(issue_for(&app)["canRequestInquiry"],true);
        assert_eq!(request_text(&app),base);
        let action=select(&app,"직접 분류");
        app.handle_review_action(action,&ctx);
        assert!(app.manual_workspace.is_some(),"unassigned source opens manual classification, not add-product dialog");
        assert!(app.product_picker.is_none());
        assert_eq!(gateway.load_business_state().unwrap(),state,"reviewing replacement source cannot mutate master data");
        println!("ITEM_REPLACEMENT_ROUNDTRIP_OK");
    }

    #[test]
    #[ignore = "diagnostic: manual customer selection after source replacement requires product-policy review"]
    fn item_review_manual_client_replacement_diagnostic(){
        const CHILD:&str="ASTERISM_SYNTHETIC_MANUAL_CLIENT_REPLACEMENT_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-manual-client-replacement-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::item_review_manual_client_replacement_diagnostic","--ignored","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("MANUAL_CLIENT_REPLACEMENT_DIAGNOSTIC_OK"));
            println!("{}",String::from_utf8_lossy(&result.stdout));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="item-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        assert!(analysis.recognition["recipients"][0]["items"].as_array().unwrap().is_empty(),
            "raw delivery without a product: {}",analysis.recognition);
        let normal_raw=format!("{raw}GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="item-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        normal.client_id=Some(a.into());normal.client_selection=Some("AUTO".into());
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":prepared.order.unwrap(),"state":state})).unwrap();
        normal.pricing_preview=prepared.pricing_preview;
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="ITEM"));
        draft.pricing_preview=None;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.client_names.insert(b.into(),"가상베타상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native item review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("item review projection timed out");
        };
        let items=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|i["kind"]=="ITEM").cloned().collect::<Vec<_>>();
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let click=|app:&crate::BandoEgui,caption:&str,enabled:bool|{
            let issues=items(app);assert_eq!(issues.len(),1,"{issues:?}");
            let issue=&issues[0];assert_eq!(issue["recipientId"],rid);assert_eq!(issue["severity"],"ACTION");
            assert_ne!(issue["internalReviewFirst"],true,"missing product must be distinct from an unassigned source");
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(window),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 정보 누락").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(labels.len(),1);
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        // Select A through the ordinary rendered chooser, not a preset MANUAL fixture.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_some());
        let chooser_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|app.show_client_chooser(ctx,window));
        let deadline=Instant::now()+Duration::from_secs(8);
        let pos=loop{
            let out=chooser_frame(&mut app,vec![]);
            let rows=crate::ui_test_support::painted_text_rects(&out,"가상알파상사");
            if rows.len()==1{break rows[0].0.center();}
            assert!(Instant::now()<deadline,"manual chooser A not rendered");
            std::thread::sleep(Duration::from_millis(10));
        };
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=chooser_frame(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=chooser_frame(&mut app,vec![pointer(false)]);
        assert!(app.client_chooser.is_none(),"verified chooser selection dismisses modal");
        assert!(app.client_change.is_some(),"chooser click starts native worker");
        let deadline=Instant::now()+Duration::from_secs(15);
        while app.client_change.is_some(){
            app.poll_client_change(&ctx);app.poll_source_saves(&ctx);
            assert!(Instant::now()<deadline,"manual client worker timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.drafts[0].client_id.as_deref(),Some(a));
        assert_eq!(app.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        assert!(app.drafts[0].pricing_preview.is_some());
        refresh(&mut app);
        assert!(click(&app,"상품 추가",false).is_none());
        let stale=click(&app,"상품 추가",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.product_picker.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"item action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);refresh(app);
        };
        assert!(click(&app,"거래처에 문의",false).is_none());
        let inquiry=click(&app,"거래처에 문의",true).unwrap();
        assert!(matches!(&inquiry,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(inquiry,&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(items(&app)[0]["canCancelInquiry"],true);

        let request_text=|app:&crate::BandoEgui|app.review_panel.draft_message(
            &app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev))
            .expect("current request projection").as_ref().expect("native request rendered").0.clone();
        assert_eq!(items(&app)[0]["materialState"],"MISSING");
        let old_message=request_text(&app);
        assert!(!old_message.is_empty());

        // A second explicit dealer is written into a genuinely different raw
        // order. A normal recipient and a separate draft are controls.
        let peer="수취인: 이가상\n주소: 경기도 고양시 일산동구 중앙로 100\n010-2222-3333\n";
        let new_raw=format!("{}\n{peer}GT-98765 3개",raw.replace("가상알파상사","가상베타상사"));
        let independent=crate::reception_service::analyze_raw(gateway.as_ref(),&new_raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(independent.client_match["clientId"],b,"independent raw B is unambiguous");
        assert_eq!(independent.recognition["recipients"].as_array().unwrap().len(),2);
        app.pending_replace=Some(crate::PendingReplace{
            text:new_raw.clone(),order_type:crate::OrderType::Dealer,chat:None,
            input_method:"TEXT_PASTE",clipboard_sequence:None,ocr_original:None,
            ocr_learning_used:false,ocr_model_suggestion:None,
        });
        assert!(app.approve_pending_replace(&ctx));
        assert_eq!(app.drafts[0].raw,new_raw);
        assert!(app.drafts[0].analysis_evidence.is_none());
        assert!(app.drafts[0].manual_model.is_none());
        app.start_source_analysis(ctx.clone());
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{
            app.poll_source_analysis(&ctx);app.poll_auto_client_change();app.poll_client_change(&ctx);
            app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
            if !app.analysis_pending&&app.auto_client_change.is_none()&&app.client_change.is_none()&&app.remote_recheck.is_none(){break;}
            assert!(Instant::now()<deadline,"replacement analysis timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.analysis_error.is_none(),"{:?}",app.analysis_error);
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        refresh(&mut app);
        let analysis=app.analysis.as_ref().unwrap();
        let new_rid=text(analysis.recognition["recipients"].as_array().unwrap().iter()
            .find(|r|r["name"]=="김가상").unwrap(),"id").to_owned();
        let other=analysis.recognition["recipients"].as_array().unwrap().iter().find(|r|r["name"]=="이가상").unwrap();
        assert_eq!(other["items"][0]["quantity"],3);
        println!("MANUAL_CLIENT_REPLACEMENT_STATE independent={} selected={:?} selection={:?} match={} chosen={:?} price_present={}",
            independent.client_match,app.drafts[0].client_id,app.drafts[0].client_selection,analysis.client_match,
            analysis.chosen_client_name,app.drafts[0].pricing_preview.is_some());
        println!("MANUAL_CLIENT_REPLACEMENT_QUOTE {}",app.drafts[0].pricing_preview.as_ref().unwrap());
        println!("MANUAL_CLIENT_REPLACEMENT_ISSUES {}",json!(app.review_panel.issues.iter().map(|i|json!({"kind":i["kind"],"severity":i["severity"],"title":i["title"],"recipientId":i["recipientId"]})).collect::<Vec<_>>()));
        let issue_for=|app:&crate::BandoEgui|items(app).into_iter().find(|i|i["recipientId"]==new_rid).expect("new ITEM issue");
        assert_eq!(items(&app).len(),1);
        assert_eq!(issue_for(&app)["canRequestInquiry"],true,"old inquiry cannot carry across changed raw");
        assert_ne!(issue_for(&app)["inquiryRequested"],true);
        let select=|app:&crate::BandoEgui,caption:&str|{
            let issue=issue_for(app);
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(window),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,&issue,app.analysis.as_ref().unwrap(),true,true,&mut selected));});
            let output=paint(vec![]);
            let labels=crate::ui_test_support::painted_text_rects(&output,caption);
            assert_eq!(labels.len(),1,"replacement action {caption}");
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected.expect("native new review action")
        };
        let action=select(&app,"거래처에 문의");
        app.handle_review_action(action,&ctx);settle(&mut app);
        assert_eq!(issue_for(&app)["canCancelInquiry"],true);
        let message=app.review_panel.draft_message(&app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev))
            .unwrap().as_ref().unwrap().clone();
        println!("MANUAL_CLIENT_REPLACEMENT_COPY body={:?} greeting={:?}",message.0,message.1);
        let selected=app.drafts[0].client_id.clone();let mode=app.drafts[0].client_selection.clone();
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].raw,new_raw);
        assert_eq!(reopened.drafts[0].client_id,selected);
        assert_eq!(reopened.drafts[0].client_selection,mode);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert_eq!(reopened.drafts[1].client_id,normal.client_id);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts.clone();app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert_eq!(issue_for(&app)["canCancelInquiry"],true);
        assert_eq!(app.review_panel.draft_message(&app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev))
            .unwrap().as_ref().unwrap(),&message);
        assert_eq!(gateway.load_business_state().unwrap(),state,"replacement inquiry cannot mutate master data");
        println!("MANUAL_CLIENT_REPLACEMENT_DIAGNOSTIC_OK");
    }

    #[test]
    fn item_review_unassigned_native_assignment_roundtrip(){
        const CHILD:&str="ASTERISM_SYNTHETIC_UNASSIGNED_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-unassigned-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::item_review_unassigned_native_assignment_roundtrip","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("UNASSIGNED_NATIVE_ASSIGNMENT_ROUNDTRIP_OK"));
            println!("{}",String::from_utf8_lossy(&result.stdout));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="item-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        assert!(analysis.recognition["recipients"][0]["items"].as_array().unwrap().is_empty(),
            "raw delivery without a product: {}",analysis.recognition);
        let normal_raw=format!("{raw}GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="item-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        normal.client_id=Some(a.into());normal.client_selection=Some("AUTO".into());
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":prepared.order.unwrap(),"state":state})).unwrap();
        normal.pricing_preview=prepared.pricing_preview;
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="ITEM"));
        draft.pricing_preview=None;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.client_names.insert(b.into(),"가상베타상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        // Select A through the ordinary rendered chooser, not a preset MANUAL fixture.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_some());
        let chooser_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|app.show_client_chooser(ctx,window));
        let deadline=Instant::now()+Duration::from_secs(8);
        let pos=loop{
            let out=chooser_frame(&mut app,vec![]);
            let rows=crate::ui_test_support::painted_text_rects(&out,"가상알파상사");
            if rows.len()==1{break rows[0].0.center();}
            assert!(Instant::now()<deadline,"manual chooser A not rendered");
            std::thread::sleep(Duration::from_millis(10));
        };
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=chooser_frame(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=chooser_frame(&mut app,vec![pointer(false)]);
        assert!(app.client_chooser.is_none(),"verified chooser selection dismisses modal");
        assert!(app.client_change.is_some(),"chooser click starts native worker");
        let deadline=Instant::now()+Duration::from_secs(15);
        while app.client_change.is_some(){
            app.poll_client_change(&ctx);app.poll_source_saves(&ctx);
            assert!(Instant::now()<deadline,"manual client worker timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.drafts[0].client_id.as_deref(),Some(a));
        assert_eq!(app.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        assert!(app.drafts[0].pricing_preview.is_some());
        let original=app.drafts[0].clone();
        let prior_id=original.id.clone();
        let prior_quote=original.pricing_preview.clone();
        let prior_evidence=original.analysis_evidence.clone();
        assert_eq!(original.client_id.as_deref(),Some(a));
        assert!(prior_quote.is_some());
        app.business_directory=state.clone();
        app.reception_metadata_ready=true;
        app.intake_method=crate::IntakeMethod::Clipboard;
        app.source_editing=true;
        app.clipboard_monitor.set_synthetic_kind(crate::clipboard_intake::ClipboardKind::Text);
        let source_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|app.source_section(ui,540.0));});
        let click_source=|app:&mut crate::BandoEgui,label:&str|{
            let _=source_frame(app,vec![]);
            let out=source_frame(app,vec![]);
            let matches=crate::ui_test_support::painted_text_rects(&out,label);
            assert_eq!(matches.len(),1,"source button {label:?}");
            let pos=matches[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=source_frame(app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=source_frame(app,vec![pointer(false)]);
        };
        let route=crate::intake_routes_for(&state,crate::IntakeMethod::Clipboard).into_iter()
            .find(|r|r.directory.1=="channel:qa").expect("saved clipboard registration route");
        assert_eq!(route.kind,crate::OrderType::Dealer);
        // Actual header click, then actual saved channel intake button.
        click_source(&mut app,"+ 새 주문");
        let new_id=app.active_id.clone().expect("new reception");
        assert_ne!(new_id,prior_id);
        assert_eq!(app.drafts.len(),3);
        assert!(app.raw_source.is_empty());
        let fresh=app.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert!(fresh.client_id.is_none()&&fresh.client_selection.is_none()&&fresh.pricing_preview.is_none());
        assert!(!app.direct_source_entry);
        let (tx,rx)=std::sync::mpsc::channel();
        app.synthetic_intake_receiver=Some(rx);
        click_source(&mut app,&route.label);
        assert!(app.clipboard_busy,"ordinary channel click starts acquisition");
        assert!(app.synthetic_intake_receiver.is_none());
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        assert_eq!(app.drafts.len(),3,"the blank receipt is reused only for this intake");
        assert_eq!(app.drafts.iter().find(|d|d.id==new_id).unwrap().sales_channel_id.as_deref(),Some("channel:qa"));
        // SourceIntake owns the pending acquisition. Manual client and switching
        // are denied before worker delivery, even if a stale click arrives.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_none());
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        app.select_reception(&prior_id,&ctx);
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;

        let new_raw=format!("GT-98766 3개\n\n{}\n수취인: 이가상\n주소: 경기도 고양시 일산동구 중앙로 100\n010-2222-3333\nGT-98765 2개",raw.replace("가상알파상사","가상베타상사"));
        let independent=crate::reception_service::analyze_raw(gateway.as_ref(),&new_raw,json!([]),None,None,"DEALER").unwrap();
        let recips=independent.recognition["recipients"].as_array().unwrap();
        assert_eq!(recips.len(),2);
        assert_eq!(recips[0]["sourceMaterialStates"]["product"],"UNASSIGNED");
        assert_eq!(recips[1]["sourceMaterialStates"]["product"],"CONFIRMED");
        tx.send((route.kind,Ok(crate::ClipboardReceipt::Text{text:new_raw.clone(),sequence:None}))).unwrap();
        app.poll_clipboard_intake(&ctx);
        assert!(!app.clipboard_busy&&app.pending_replace.is_none());
        assert_eq!(app.raw_source,new_raw);
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        app.start_source_analysis(ctx.clone());
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(20);
            loop{
                app.poll_source_analysis(&ctx);app.poll_auto_client_change();app.poll_client_change(&ctx);
                app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if !app.analysis_pending&&app.auto_client_change.is_none()&&app.client_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"analysis timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(app.analysis_error.is_none(),"{:?}",app.analysis_error);
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        };
        settle(&mut app);
        let rid=text(&app.analysis.as_ref().unwrap().recognition["recipients"][0],"id").to_owned();
        let sibling=app.analysis.as_ref().unwrap().recognition["recipients"][1].clone();
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(10);
            loop{
                let row=app.drafts.iter().find(|d|d.id==new_id).unwrap();
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(row),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(row,app.analysis.as_ref().unwrap()){break;}
                assert!(!app.review_panel.refresh_failed(),"review failed");
                assert!(Instant::now()<deadline,"review timeout");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        refresh(&mut app);
        let issues=app.review_panel.issues.iter().filter(|i|i["kind"]=="ITEM").cloned().collect::<Vec<_>>();
        assert_eq!(issues.len(),1,"{issues:?}");
        assert_eq!(issues[0]["recipientId"],rid);
        assert_eq!(issues[0]["materialState"],"UNASSIGNED");
        assert_eq!(issues[0]["internalReviewFirst"],true);
        let issue=issues[0].clone();
        let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
        let mut paint=|events|click_ctx.run(egui::RawInput{screen_rect:Some(window),events,..Default::default()},
            |c|{egui::CentralPanel::default().show(c,|ui|issue_card(ui,&issue,app.analysis.as_ref().unwrap(),true,true,&mut selected));});
        let out=paint(vec![]);
        let labels=crate::ui_test_support::painted_text_rects(&out,"직접 분류");
        assert_eq!(labels.len(),1);
        let pos=labels[0].0.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=paint(vec![pointer(false)]);drop(paint);
        app.handle_review_action(selected.expect("native review manual classification"),&ctx);
        assert!(app.manual_workspace.is_some());
        assert!(app.product_picker.is_none());
        let frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{screen_rect:Some(window),events,..Default::default()},
            |c|app.show_manual_workspace(c,window));
        // Glyph hit from the actually painted document; the immutable text is not a fixture UI.
        fn glyph_pos(shape:&egui::Shape,raw:&str,index:usize)->Option<egui::Pos2>{
            match shape{
                egui::Shape::Text(t) if t.galley.text()==raw=>{
                    let row=t.galley.rows.first()?;
                    let glyph=row.row.glyphs.get(index)?;
                    Some(t.pos+row.pos.to_vec2()+egui::vec2(glyph.pos.x+glyph.advance_width*0.5,row.row.size.y*0.5))
                }
                egui::Shape::Vec(shapes)=>shapes.iter().find_map(|s|glyph_pos(s,raw,index)),
                _=>None
            }
        }
        let wait_glyph=|app:&mut crate::BandoEgui,index:usize|{
            let deadline=Instant::now()+Duration::from_secs(10);
            loop{
                let out=frame(app,vec![]);
                if let Some(p)=out.shapes.iter().find_map(|s|glyph_pos(&s.shape,&new_raw,index)){return p;}
                assert!(Instant::now()<deadline,"raw glyph not rendered");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let click_at=|app:&mut crate::BandoEgui,pos:egui::Pos2|{
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=frame(app,vec![egui::Event::PointerMoved(pos)]);
            let _=frame(app,vec![pointer(true)]);
            let _=frame(app,vec![pointer(false)]);
        };
        let wait_label=|app:&mut crate::BandoEgui,label:&str|{
            let deadline=Instant::now()+Duration::from_secs(10);
            loop{
                let out=frame(app,vec![]);
                let labels=crate::ui_test_support::painted_text_rects(&out,label);
                let visible=labels.iter().filter(|(r,c)|c.contains(r.center())).collect::<Vec<_>>();
                if visible.len()==1{return visible[0].0.center();}
                assert!(Instant::now()<deadline,"label missing/ambiguous: {label}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let _=wait_glyph(&mut app,2);
        for _ in 0..5{let _=frame(&mut app,vec![]);}
        let pos=wait_glyph(&mut app,2);
        click_at(&mut app,pos);
        assert_eq!(app.manual_workspace.as_ref().unwrap().assignment_test_snapshot()["source"],"0:8");
        let dest=wait_label(&mut app,"신규 품목으로 분류");
        click_at(&mut app,dest);
        let wait_model=|app:&mut crate::BandoEgui,block:&str|{
            let deadline=Instant::now()+Duration::from_secs(10);
            loop{
                let _=frame(app,vec![]);
                let snap=app.manual_workspace.as_ref().unwrap().assignment_test_snapshot();
                if snap["busy"]==false&&snap["model"]["assignments"].get(block).is_some(){return snap;}
                assert!(Instant::now()<deadline,"assignment not committed {block}: {snap}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let assigned=wait_model(&mut app,"0:8");
        println!("native bound product: {}",assigned["model"]["rows"][0]["items"]);
        assert_eq!(assigned["itemDetail"],false,"unique registered model must resolve without additional choice");
        let _=wait_glyph(&mut app,9);
        for _ in 0..5{let _=frame(&mut app,vec![]);}
        let pos=wait_glyph(&mut app,9);click_at(&mut app,pos);
        let deadline=Instant::now()+Duration::from_secs(10);
        let quantity_target=loop{
            crate::ui_test_support::TRACE.with(|t|*t.borrow_mut()=Some(vec![]));
            let _=frame(&mut app,vec![]);
            let samples=crate::ui_test_support::TRACE.with(|t|t.borrow_mut().take().unwrap());
            let matches=samples.iter().filter(|(k,_)|*k=="qa first manual quantity").collect::<Vec<_>>();
            if matches.len()==1{break matches[0].1.center();}
            assert!(Instant::now()<deadline,"quantity control not rendered");
            std::thread::sleep(Duration::from_millis(10));
        };
        click_at(&mut app,quantity_target);
        let confirmed=wait_model(&mut app,"9:11");
        assert_eq!(confirmed["model"]["rows"][0]["items"][0]["quantity"],3);
        assert_eq!(confirmed["model"]["rows"][0]["items"][0]["quantityConfirmed"],true);
        println!("UNASSIGNED_ASSIGNMENT_NATIVE_TARGET_CLICKED product and quantity");
        // The rendered ordinary modal applies through the app-owned native worker and autosave.
        let apply=wait_label(&mut app,"초안에 적용");click_at(&mut app,apply);
        let confirm=wait_label(&mut app,"적용");click_at(&mut app,confirm);
        let deadline=Instant::now()+Duration::from_secs(15);
        while app.manual_workspace.is_some(){
            let _=frame(&mut app,vec![]);
            assert!(Instant::now()<deadline,"apply did not close native workspace");
            std::thread::sleep(Duration::from_millis(10));
        }
        settle(&mut app);refresh(&mut app);
        assert!(!app.review_panel.issues.iter().any(|i|i["kind"]=="ITEM"&&i["recipientId"]==rid),"remaining ITEM: {:?}",app.review_panel.issues);
        let current=app.analysis.as_ref().unwrap().recognition["recipients"].as_array().unwrap();
        assert_eq!(current[0]["items"].as_array().unwrap().len(),1);
        // Manual export adds the exact source-range IDs to existing source links.
        // Normalize only these redundant IDs; compare every other sibling item field.
        let mut actual_sibling=current[1]["items"].clone();
        for item in actual_sibling.as_array_mut().unwrap(){
            for link in item["sources"].as_array_mut().unwrap(){
                let expected_id=format!("{}:{}",link["start"],link["end"]);
                assert_eq!(link["id"],expected_id);
                link.as_object_mut().unwrap().remove("id");
            }
        }
        assert_eq!(actual_sibling,sibling["items"]);
        assert_eq!(current[0]["items"][0]["productId"],state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98766").unwrap()["id"]);
        assert_eq!(current[0]["items"][0]["quantity"],3);
        let target=app.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert_eq!(target.raw,new_raw);
        assert!(target.manual_model.is_some());
        let manual=target.manual_model.clone();
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        let saved=reopened.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert_eq!(saved.manual_model,manual);
        assert_eq!(saved.raw,new_raw);
        let old=reopened.drafts.iter().find(|d|d.id==prior_id).unwrap();
        assert_eq!(old.raw,original.raw);
        assert_eq!(old.client_selection.as_deref(),Some("MANUAL"));
        assert_eq!(old.pricing_preview,prior_quote);
        assert_eq!(old.analysis_evidence,prior_evidence);
        assert_eq!(reopened.drafts.iter().find(|d|d.id==normal.id).unwrap().raw,normal.raw);
        assert_eq!(gateway.load_business_state().unwrap(),state);
        app.drafts=reopened.drafts.clone();
        app.analysis=ReceptionAnalysis::from_working_source(saved);
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert!(!app.review_panel.issues.iter().any(|i|i["kind"]=="ITEM"&&i["recipientId"]==rid));
        println!("UNASSIGNED_NATIVE_ASSIGNMENT_ROUNDTRIP_OK");
    }

    #[test]
    fn linked_sales_directory_deactivation_rejected_after_raw_intake(){
        const CHILD:&str="ASTERISM_SYNTHETIC_DIRECTORY_REVIEW_CHILD";
        if let Some(probe)=std::env::var_os("ASTERISM_DIRECTORY_LOCK_PROBE"){
            let result=crate::preview_store::PreviewStore::directory_admission();
            if probe=="held"{
                assert_eq!(result.unwrap_err(),crate::preview_store::DIRECTORY_ADMISSION_BUSY,
                    "second window must fail specifically because the admission is occupied");
            }else{
                assert!(result.is_ok(),"second window can acquire the same admission after release: {:?}",result.err());
            }
            println!("DIRECTORY_LOCK_PROBE_OK");
            return;
        }
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-directory-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::linked_sales_directory_deactivation_rejected_after_raw_intake","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("DIRECTORY_LINKED_DEACTIVATION_REJECT_OK"));
            println!("{}",String::from_utf8_lossy(&result.stdout));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();

        let raw=format!("{raw}GT-98765 3개");
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.business_directory=state.clone();app.reception_metadata_ready=true;
        app.reception_metadata_revision=Some(rev);
        app.intake_method=crate::IntakeMethod::Clipboard;app.source_editing=true;
        app.clipboard_monitor.set_synthetic_kind(crate::clipboard_intake::ClipboardKind::Text);
        let stored=gateway.load_working_source().unwrap();
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let source_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|app.source_section(ui,540.0));});
        let click_source=|app:&mut crate::BandoEgui,label:&str|{
            let _=source_frame(app,vec![]);
            let out=source_frame(app,vec![]);
            let matches=crate::ui_test_support::painted_text_rects(&out,label);
            assert_eq!(matches.len(),1,"source button {label:?}");
            let pos=matches[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=source_frame(app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=source_frame(app,vec![pointer(false)]);
        };
        let route=crate::intake_routes_for(&state,crate::IntakeMethod::Clipboard).into_iter()
            .find(|r|r.directory.1=="channel:qa").unwrap();
        click_source(&mut app,"+ 새 주문");
        assert!(app.active_id.is_some());
        assert!(!app.source_editing);
        let (tx,rx)=std::sync::mpsc::channel();
        app.synthetic_intake_receiver=Some(rx);
        click_source(&mut app,&route.label);
        assert!(app.clipboard_busy,"actual intake button must acquire");
        let id=app.active_id.clone().unwrap();
        tx.send((route.kind,Ok(crate::ClipboardReceipt::Text{text:raw.clone(),sequence:None}))).unwrap();
        app.poll_clipboard_intake(&ctx);app.start_source_analysis(ctx.clone());
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{
            app.poll_source_analysis(&ctx);app.poll_auto_client_change();app.poll_client_change(&ctx);
            app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
            if !app.analysis_pending&&app.auto_client_change.is_none()&&app.client_change.is_none()&&app.remote_recheck.is_none(){break;}
            assert!(Instant::now()<deadline,"analysis timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.analysis_error.is_none(),"{:?}",app.analysis_error);
        let before=app.drafts.iter().find(|d|d.id==id).unwrap().clone();
        assert_eq!(before.client_id.as_deref(),Some(a));
        assert_eq!(before.sales_channel_id.as_deref(),Some("channel:qa"));
        assert_eq!(before.pricing_preview.as_ref().unwrap()["linePrices"][0]["unitPrice"],1000);
        let refresh=|app:&mut crate::BandoEgui,revision:u64|{
            let deadline=Instant::now()+Duration::from_secs(10);
            loop{
                let row=app.drafts.iter().find(|d|d.id==id).unwrap();
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(row),app.analysis.as_ref(),Some(revision));
                if app.review_panel.settled_for(row,app.analysis.as_ref().unwrap(),Some(revision)){break;}
                assert!(Instant::now()<deadline,"review refresh timeout");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(app.review_panel.ready(),"review not ready");
        };
        let directory_count=|app:&crate::BandoEgui|app.review_panel.issues.iter().filter(|i|i["kind"]=="SALES_DIRECTORY").count();
        refresh(&mut app,rev);assert_eq!(directory_count(&app),0);

        let deadline=Instant::now()+Duration::from_secs(8);
        while !root.join("save-entered").exists(){
            assert!(Instant::now()<deadline,"worker barrier not reached");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gateway.load_working_source().unwrap().drafts.iter().all(|row|row.sales_channel_id.as_deref()!=Some("channel:qa")));
        let nav=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{screen_rect:Some(window),events,..Default::default()},|ctx|app.top_bar(ctx));
        let _=nav(&mut app,vec![]);
        let out=nav(&mut app,vec![]);
        let labels=crate::ui_test_support::painted_text_rects(&out,crate::Page::Settings.label());
        assert_eq!(labels.len(),1,"Settings nav target");
        let pos=labels[0].0.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=nav(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=nav(&mut app,vec![pointer(false)]);
        assert!(app.page==crate::Page::Settings,"actual Settings navigation");
        let mut view=crate::settings_view::SettingsView::new(Arc::clone(&gateway),ctx.clone());
        assert!(!view.synthetic_race_toggle_channel(Arc::clone(&gateway),&ctx,"channel:qa"),"pending route must disable actual menu action");
        let reject_pending=||{
            let state=gateway.load_business_state().unwrap();
            let mut channels=state["settings"]["salesChannels"].clone();
            channels.as_array_mut().unwrap().iter_mut().find(|c|c["id"]=="channel:qa").unwrap()["active"]=json!(false);
            assert!(gateway.patch_settings(json!({"salesChannels":channels}),json!({"salesChannels":state["settings"]["salesChannels"]})).is_err());
            assert_eq!(gateway.load_business_state().unwrap(),state);
        };
        reject_pending();
        let snapshot=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"operatorName":"SYNTHETIC"}),
            json!({"operatorName":snapshot["settings"]["operatorName"]})).expect("unrelated setting cannot be blocked");
        // Force a single real worker error while the source is still pending.
        std::fs::write(root.join("save-fail"),b"1").unwrap();
        std::fs::write(root.join("save-release"),b"1").unwrap();
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{
            if let Some(crate::source_autosave::SaveStatus::Failed(e))=app.source_autosave.as_ref().unwrap().try_status(){
                assert_eq!(e,"synthetic source storage failure");break;
            }
            assert!(Instant::now()<deadline,"expected worker failure");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gateway.load_working_source().unwrap().drafts.iter().all(|row|row.sales_channel_id.as_deref()!=Some("channel:qa")));
        reject_pending();
        std::fs::write(root.join("save-release"),b"1").unwrap();
        assert!(app.source_autosave.as_ref().unwrap().flush());
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{
            if let Some(crate::source_autosave::SaveStatus::FlushFinished(result))=app.source_autosave.as_ref().unwrap().try_status(){result.unwrap();break;}
            assert!(Instant::now()<deadline,"source flush did not acknowledge");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gateway.load_working_source().unwrap().drafts.iter().any(|row|row.sales_channel_id.as_deref()==Some("channel:qa")));
        println!("DIRECTORY_PENDING_UI_GUARD delay=true failed=true unrelated_allowed=true ack=true");

        // Real settings writer refuses disabling an in-use sales route; there is
        // therefore no user-reachable INVALID_SELECTION warning in this path.
        let active_state=gateway.load_business_state().unwrap();
        let mut channels=active_state["settings"]["salesChannels"].clone();
        channels.as_array_mut().unwrap().iter_mut().find(|c|c["id"]=="channel:qa").unwrap()["active"]=json!(false);
        let error=gateway.patch_settings(json!({"salesChannels":channels}),
            json!({"salesChannels":active_state["settings"]["salesChannels"]})).expect_err("working receipt owns route");
        assert_eq!(error,"연결된 주문 또는 기존 업무 기록이 있습니다.");
        let after=gateway.load_business_state().unwrap();
        assert_eq!(after,active_state,"rejected setting must not mutate native state");
        assert!(crate::intake_routes_for(&after,crate::IntakeMethod::Clipboard).iter().any(|r|r.directory.1=="channel:qa"));
        refresh(&mut app,after["revision"].as_u64().unwrap());
        assert_eq!(directory_count(&app),0,"rejected settings change cannot create a directory review warning");
        drop(app.source_autosave.take());
        let saved=gateway.load_working_source().unwrap();
        let saved_row=saved.drafts.iter().find(|d|d.id==id).unwrap();
        assert_eq!(saved_row.raw,before.raw);
        assert_eq!(saved_row.sales_channel_id,before.sales_channel_id);
        assert_eq!(saved_row.business_id,before.business_id);
        assert_eq!(saved_row.analysis_evidence,before.analysis_evidence);
        assert_eq!(saved_row.client_id,before.client_id);
        // The canonical cache strips the transient live sender projection only.
        let mut expected=before.pricing_preview.clone().unwrap();
        let lines=expected["freightLines"].as_array_mut().unwrap();
        assert!(lines.iter().any(|line|line.get("senderPreview").is_some()));
        for line in lines{line.as_object_mut().unwrap().remove("senderPreview");}
        assert_eq!(saved_row.pricing_preview.as_ref(),Some(&expected));
        assert!(crate::restored_sender_quote_needs_refresh(saved_row,&expected));
        app.drafts=saved.drafts.clone();
        app.analysis=ReceptionAnalysis::from_working_source(saved_row);
        refresh(&mut app,after["revision"].as_u64().unwrap());
        assert_eq!(directory_count(&app),0);
        // Simulate another window which observed the route before it was
        // disabled. First remove the only unconfirmed local source and wait
        // for the durable acknowledgment; then settings may deactivate it.
        let mut stale=gateway.load_working_source().unwrap();
        let mut empty=stale.clone();
        empty.drafts.clear();empty.active_id=None;empty.raw.clear();
        let clear_revision=gateway.save_working_source(&empty).unwrap();
        let state=gateway.load_business_state().unwrap();
        let mut channels=state["settings"]["salesChannels"].clone();
        channels.as_array_mut().unwrap().iter_mut().find(|c|c["id"]=="channel:qa").unwrap()["active"]=json!(false);
        gateway.patch_settings(json!({"salesChannels":channels}),json!({"salesChannels":state["settings"]["salesChannels"]})).expect("after deletion ack route can be disabled");
        stale.revision=clear_revision;
        assert_eq!(gateway.save_working_source(&stale).unwrap_err(),crate::preview_store::DIRECTORY_SELECTION_CHANGED);
        assert!(gateway.load_working_source().unwrap().drafts.is_empty());
        // The OS admission lock must be exclusive in another real process.
        let lock=crate::preview_store::PreviewStore::directory_admission().unwrap();
        let result=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","review_panel::tests::linked_sales_directory_deactivation_rejected_after_raw_intake","--nocapture"])
            .env("ASTERISM_DIRECTORY_LOCK_PROBE","held").output().unwrap();
        assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stdout));
        assert!(String::from_utf8_lossy(&result.stdout).contains("DIRECTORY_LOCK_PROBE_OK"));
        drop(lock);
        let free=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","review_panel::tests::linked_sales_directory_deactivation_rejected_after_raw_intake","--nocapture"])
            .env("ASTERISM_DIRECTORY_LOCK_PROBE","free").output().unwrap();
        assert!(free.status.success(),"{}",String::from_utf8_lossy(&free.stdout));
        assert!(String::from_utf8_lossy(&free.stdout).contains("DIRECTORY_LOCK_PROBE_OK"));
        let state=gateway.load_business_state().unwrap();
        let mut channels=state["settings"]["salesChannels"].clone();
        channels.as_array_mut().unwrap().iter_mut().find(|c|c["id"]=="channel:qa").unwrap()["active"]=json!(true);
        gateway.patch_settings(json!({"salesChannels":channels}),json!({"salesChannels":state["settings"]["salesChannels"]})).unwrap();
        gateway.save_working_source(&stale).expect("reactivated route allows ordinary source save");
        println!("DIRECTORY_CROSS_WINDOW stale_denied=true lock_child=true clear_ack=true active_save=true");
        println!("DIRECTORY_LINKED_DEACTIVATION_REJECT_OK");
    }

    #[test]
    fn item_review_new_intake_preserves_existing_manual_client(){
        const CHILD:&str="ASTERISM_SYNTHETIC_NEW_INTAKE_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-new-intake-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::item_review_new_intake_preserves_existing_manual_client","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("NEW_INTAKE_MANUAL_CLIENT_OK"));
            println!("{}",String::from_utf8_lossy(&result.stdout));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\n";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","판매중")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="item-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let mut draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:None,client_selection:None,
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        assert!(analysis.recognition["recipients"][0]["items"].as_array().unwrap().is_empty(),
            "raw delivery without a product: {}",analysis.recognition);
        let normal_raw=format!("{raw}GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="item-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        normal.client_id=Some(a.into());normal.client_selection=Some("AUTO".into());
        let prepared=crate::native_order_change::prepare(gateway.as_ref(),&normal,a).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":prepared.order.unwrap(),"state":state})).unwrap();
        normal.pricing_preview=prepared.pricing_preview;
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="ITEM"));
        draft.pricing_preview=None;
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.client_names.insert(b.into(),"가상베타상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let window=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        // Select A through the ordinary rendered chooser, not a preset MANUAL fixture.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_some());
        let chooser_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|app.show_client_chooser(ctx,window));
        let deadline=Instant::now()+Duration::from_secs(8);
        let pos=loop{
            let out=chooser_frame(&mut app,vec![]);
            let rows=crate::ui_test_support::painted_text_rects(&out,"가상알파상사");
            if rows.len()==1{break rows[0].0.center();}
            assert!(Instant::now()<deadline,"manual chooser A not rendered");
            std::thread::sleep(Duration::from_millis(10));
        };
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=chooser_frame(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=chooser_frame(&mut app,vec![pointer(false)]);
        assert!(app.client_chooser.is_none(),"verified chooser selection dismisses modal");
        assert!(app.client_change.is_some(),"chooser click starts native worker");
        let deadline=Instant::now()+Duration::from_secs(15);
        while app.client_change.is_some(){
            app.poll_client_change(&ctx);app.poll_source_saves(&ctx);
            assert!(Instant::now()<deadline,"manual client worker timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.drafts[0].client_id.as_deref(),Some(a));
        assert_eq!(app.drafts[0].client_selection.as_deref(),Some("MANUAL"));
        assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        assert!(app.drafts[0].pricing_preview.is_some());
        let original=app.drafts[0].clone();
        let prior_id=original.id.clone();
        let prior_quote=original.pricing_preview.clone();
        let prior_evidence=original.analysis_evidence.clone();
        assert_eq!(original.client_id.as_deref(),Some(a));
        assert!(prior_quote.is_some());
        app.business_directory=state.clone();
        app.reception_metadata_ready=true;
        app.intake_method=crate::IntakeMethod::Clipboard;
        app.source_editing=true;
        app.clipboard_monitor.set_synthetic_kind(crate::clipboard_intake::ClipboardKind::Text);
        let source_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|app.source_section(ui,540.0));});
        let click_source=|app:&mut crate::BandoEgui,label:&str|{
            let _=source_frame(app,vec![]);
            let out=source_frame(app,vec![]);
            let matches=crate::ui_test_support::painted_text_rects(&out,label);
            assert_eq!(matches.len(),1,"source button {label:?}");
            let pos=matches[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=source_frame(app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=source_frame(app,vec![pointer(false)]);
        };
        let route=crate::intake_routes_for(&state,crate::IntakeMethod::Clipboard).into_iter()
            .find(|r|r.directory.1=="channel:qa").expect("saved clipboard registration route");
        assert_eq!(route.kind,crate::OrderType::Dealer);
        // Actual header click, then actual saved channel intake button.
        click_source(&mut app,"+ 새 주문");
        let new_id=app.active_id.clone().expect("new reception");
        assert_ne!(new_id,prior_id);
        assert_eq!(app.drafts.len(),3);
        assert!(app.raw_source.is_empty());
        let fresh=app.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert!(fresh.client_id.is_none()&&fresh.client_selection.is_none()&&fresh.pricing_preview.is_none());
        assert!(!app.direct_source_entry);
        let (tx,rx)=std::sync::mpsc::channel();
        app.synthetic_intake_receiver=Some(rx);
        click_source(&mut app,&route.label);
        assert!(app.clipboard_busy,"ordinary channel click starts acquisition");
        assert!(app.synthetic_intake_receiver.is_none());
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        assert_eq!(app.drafts.len(),3,"the blank receipt is reused only for this intake");
        assert_eq!(app.drafts.iter().find(|d|d.id==new_id).unwrap().sales_channel_id.as_deref(),Some("channel:qa"));
        // SourceIntake owns the pending acquisition. Manual client and switching
        // are denied before worker delivery, even if a stale click arrives.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_none());
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        app.select_reception(&prior_id,&ctx);
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        let new_raw=format!("{}GT-98765 3개",raw.replace("가상알파상사","가상베타상사"));
        let independent=crate::reception_service::analyze_raw(gateway.as_ref(),&new_raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(independent.client_match["clientId"],b);
        tx.send((route.kind,Ok(crate::ClipboardReceipt::Text{text:new_raw.clone(),sequence:None}))).unwrap();
        app.poll_clipboard_intake(&ctx);
        assert!(!app.clipboard_busy&&app.pending_replace.is_none());
        assert_eq!(app.raw_source,new_raw);
        assert_eq!(app.active_id.as_deref(),Some(new_id.as_str()));
        app.start_source_analysis(ctx.clone());
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(20);
            loop{
                app.poll_source_analysis(&ctx);app.poll_auto_client_change();app.poll_client_change(&ctx);
                app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if !app.analysis_pending&&app.auto_client_change.is_none()&&app.client_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"new intake analysis timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(app.analysis_error.is_none(),"{:?}",app.analysis_error);
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
        };
        settle(&mut app);
        let new=app.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert_eq!(new.client_id.as_deref(),Some(b));
        assert_eq!(new.client_selection.as_deref(),Some("AUTO"));
        assert_eq!(new.pricing_preview.as_ref().unwrap()["linePrices"][0]["unitPrice"],3000);
        assert_eq!(new.pricing_preview.as_ref().unwrap()["linePrices"][0]["quantity"],3);
        assert_eq!(new.source_input_method.as_deref(),Some("TEXT_PASTE"));
        let old=app.drafts.iter().find(|d|d.id==prior_id).unwrap();
        assert_eq!(old.raw,original.raw);
        assert_eq!(old.client_id.as_deref(),Some(a));
        assert_eq!(old.client_selection.as_deref(),Some("MANUAL"));
        assert_eq!(old.pricing_preview,prior_quote);
        assert_eq!(old.analysis_evidence,prior_evidence);
        assert!(app.pending_replace.is_none());
        // Imported B text has no mutable entry. The direct mode is a structured
        // manual workspace, not a raw editor, as verified through the route below.
        assert!(!app.direct_source_entry);
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        let saved_a=reopened.drafts.iter().find(|d|d.id==prior_id).unwrap();
        let saved_b=reopened.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert_eq!(saved_a.client_id.as_deref(),Some(a));
        assert_eq!(saved_a.client_selection.as_deref(),Some("MANUAL"));
        assert_eq!(saved_a.raw,original.raw);
        assert_eq!(saved_a.pricing_preview,prior_quote);
        assert_eq!(saved_b.raw,new_raw);
        assert_eq!(saved_b.client_id.as_deref(),Some(b));
        assert_eq!(saved_b.pricing_preview.as_ref().unwrap()["linePrices"][0]["unitPrice"],3000);
        assert_eq!(saved_b.pricing_preview.as_ref().unwrap()["linePrices"][0]["quantity"],3);
        assert_eq!(reopened.drafts.iter().find(|d|d.id==normal.id).unwrap().raw,normal.raw);
        assert_eq!(gateway.load_business_state().unwrap(),state,"no confirmed order or catalog mutation");
        println!("NEW_INTAKE_MANUAL_CLIENT_TEXT_OK A=MANUAL B=AUTO B_unit=3000 B_qty=3 separate_drafts=3");
        app.drafts=reopened.drafts.clone();
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));

        // Actual capture tab and route, with only OS capture/OCR output delayed.
        // The native capture route prepares the draft on receipt, unlike text.
        click_source(&mut app,"+ 새 주문");
        let capture_id=app.active_id.clone().unwrap();
        assert_ne!(capture_id,new_id);
        assert!(app.raw_source.is_empty());
        click_source(&mut app,crate::IntakeMethod::LABELS[crate::IntakeMethod::Capture.index()]);
        assert_eq!(app.intake_method,crate::IntakeMethod::Capture);
        let capture_route=crate::intake_routes_for(&state,crate::IntakeMethod::Capture).into_iter()
            .find(|r|r.directory.1=="channel:qa").unwrap();
        let (tx,rx)=std::sync::mpsc::channel();
        app.synthetic_intake_receiver=Some(rx);
        click_source(&mut app,&capture_route.label);
        assert!(app.clipboard_busy&&app.ocr_processing);
        assert_eq!(app.capture_route.as_ref(),Some(&capture_route));
        assert_eq!(app.active_id.as_deref(),Some(capture_id.as_str()));
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_none());
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        app.select_reception(&new_id,&ctx);
        assert_eq!(app.active_id.as_deref(),Some(capture_id.as_str()));
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        let capture_raw=format!("{raw}GT-98765 2개");
        tx.send((capture_route.kind,Ok(crate::ClipboardReceipt::Ocr{
            text:capture_raw.clone(),image:crate::clipboard_intake::ClipboardImage{width:4,height:4,rgba:vec![255;64]},sequence:None,
        }))).unwrap();
        app.poll_clipboard_intake(&ctx);
        assert!(!app.clipboard_busy&&!app.ocr_processing);
        assert!(app.ocr_review.is_some()&&app.pending_replace.is_none());
        assert_eq!(app.active_id.as_deref(),Some(capture_id.as_str()));
        assert!(app.raw_source.is_empty(),"OCR result awaits actual employee apply");
        // SourceReview owns the state while the pending review is rendered.
        app.open_client_chooser(&ctx);
        assert!(app.client_chooser.is_none()&&app.source_save_error.is_some());
        app.source_save_error=None;
        app.select_reception(&prior_id,&ctx);
        assert_eq!(app.active_id.as_deref(),Some(capture_id.as_str()));
        assert!(app.source_save_error.is_some());
        app.source_save_error=None;
        let ocr_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(window),events,..Default::default()
        },|ctx|app.show_ocr_review(ctx,window));
        let mut out=ocr_frame(&mut app,vec![]);
        for _ in 0..3{out=ocr_frame(&mut app,vec![]);}
        let apply=crate::ui_test_support::painted_text_rects(&out,"적용");
        assert_eq!(apply.len(),1,"real OCR apply button");
        let pos=apply[0].0.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        let _=ocr_frame(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        let _=ocr_frame(&mut app,vec![pointer(false)]);
        assert!(app.ocr_review.is_none()&&app.pending_replace.is_none());
        assert_eq!(app.raw_source,capture_raw);
        assert_eq!(app.active_id.as_deref(),Some(capture_id.as_str()));
        app.start_source_analysis(ctx.clone());settle(&mut app);
        let captured=app.drafts.iter().find(|d|d.id==capture_id).unwrap();
        assert_eq!(captured.client_id.as_deref(),Some(a));
        assert_eq!(captured.client_selection.as_deref(),Some("AUTO"));
        assert_eq!(captured.pricing_preview.as_ref().unwrap()["linePrices"][0]["unitPrice"],1000);
        assert_eq!(captured.pricing_preview.as_ref().unwrap()["linePrices"][0]["quantity"],2);
        assert_eq!(captured.source_input_method.as_deref(),Some("OCR"));
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts.len(),4);
        let old=reopened.drafts.iter().find(|d|d.id==prior_id).unwrap();
        assert_eq!(old.client_selection.as_deref(),Some("MANUAL"));
        assert_eq!(old.pricing_preview,prior_quote);
        assert_eq!(old.raw,original.raw);
        let text_b=reopened.drafts.iter().find(|d|d.id==new_id).unwrap();
        assert_eq!(text_b.client_id.as_deref(),Some(b));
        assert_eq!(text_b.raw,new_raw);
        let capture_a=reopened.drafts.iter().find(|d|d.id==capture_id).unwrap();
        assert_eq!(capture_a.client_id.as_deref(),Some(a));
        assert_eq!(capture_a.raw,capture_raw);
        assert_eq!(capture_a.source_input_method.as_deref(),Some("OCR"));
        println!("NEW_INTAKE_CAPTURE_OK separate_drafts=4 OCR_A_unit=1000 qty=2");
        // Current direct input route opens a structured workspace; there is
        // no user-facing raw-edit mode to trigger the hypothetical focus race.
        app.drafts=reopened.drafts.clone();
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));
        click_source(&mut app,"+ 새 주문");
        let direct_id=app.active_id.clone().unwrap();
        click_source(&mut app,crate::IntakeMethod::LABELS[crate::IntakeMethod::Direct.index()]);
        let direct_route=crate::intake_routes_for(&state,crate::IntakeMethod::Direct).into_iter()
            .find(|r|r.directory.1=="channel:qa").unwrap();
        click_source(&mut app,&direct_route.label);
        assert_eq!(app.active_id.as_deref(),Some(direct_id.as_str()));
        assert!(app.manual_workspace.is_some());
        assert!(!app.direct_source_entry&&app.raw_source.is_empty());
        println!("NEW_INTAKE_MANUAL_CLIENT_OK direct_structured_workspace=true raw_mutable=false");
    }

    #[test]
    fn sale_status_review_inquiry_copy_approval_cancel_and_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_SALE_REVIEW_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-sale-review-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::sale_status_review_inquiry_copy_approval_cancel_and_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("SALE_STATUS_REVIEW_ROUNDTRIP_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Duration,Instant};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        let raw="발주처: 가상알파상사\n수취인: 김가상\n주소: 서울특별시 마포구 월드컵로 20\n010-1234-5678\nGT-98766 3개";
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","품절")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let selling=state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98766").unwrap();
        let pid=text(selling,"id").to_owned();let vid=text(&selling["variants"][0],"id").to_owned();
        let rev=state["revision"].as_u64().unwrap();
        let mut analysis=crate::reception_service::analyze_raw(gateway.as_ref(),raw,json!([]),None,None,"DEALER").unwrap();
        assert_eq!(analysis.client_match["clientId"],a);
        let evidence=analysis.source_recognition.clone().unwrap_or_else(||analysis.recognition.clone());
        let id="sale-review-qa";
        analysis.scope_display(id,raw).unwrap();
        let draft=WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"DEALER".into(),
            source_input_method:Some("TEXT_PASTE".into()),last_input_method:Some("TEXT_PASTE".into()),
            analysis_raw:Some(raw.into()),analysis_evidence:Some(evidence.clone()),
            analysis_view:Some(analysis.cached_view()),client_match:Some(analysis.client_match.clone()),
            chat_handle:None,chat_title:None,client_id:Some(a.into()),client_selection:Some("AUTO".into()),
            business_id:Some("business:qa".into()),sales_channel_id:Some("channel:qa".into()),pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,folder_image_key:None,edit_history:vec![],
        };
        let rid=text(&analysis.recognition["recipients"][0],"id").to_owned();
        let original_item=analysis.recognition["recipients"][0]["items"][0].clone();
        let iid=text(&original_item,"id").to_owned();
        assert_eq!(original_item["productId"],pid,"raw item: {original_item}");
        assert_eq!(original_item["variantId"],vid);
        assert_eq!(original_item["quantity"],3);
        let normal_raw=raw.replace("GT-98766 3개","GT-98765 3개");
        let normal_analysis=crate::reception_service::analyze_raw(gateway.as_ref(),&normal_raw,json!([]),None,None,"DEALER").unwrap();
        let mut normal=draft.clone();normal.id="sale-normal-sibling".into();normal.raw=normal_raw.clone();
        normal.analysis_raw=Some(normal_raw);normal.analysis_evidence=Some(normal_analysis.recognition);
        normal.analysis_view=None;normal.manual_model=None;
        let other_order=manual_workspace::native_order(gateway.as_ref(),&normal,manual_workspace::current_recognition(&normal).unwrap()).unwrap();
        let normal_issues=gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":other_order,"state":state})).unwrap();
        assert!(!normal_issues["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="SALE_STATUS"));
        let mut stored=gateway.load_working_source().unwrap();
        stored.raw=raw.into();stored.order_type="DEALER".into();stored.active_id=Some(id.into());
        stored.drafts=vec![draft,normal.clone()];
        stored.revision=gateway.save_working_source(&stored).unwrap();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();
        app.gateway=Arc::clone(&gateway);app.page=crate::Page::Reception;
        app.active_id=Some(id.into());app.raw_source=raw.into();app.order_type=crate::OrderType::Dealer;
        app.drafts=stored.drafts.clone();app.analysis=Some(analysis);
        app.client_names.insert(a.into(),"가상알파상사".into());app.reception_metadata_revision=Some(rev);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),stored,ctx.clone()));
        let refresh=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            while Instant::now()<deadline{
                app.review_panel.refresh(&ctx,Arc::clone(&app.gateway),Some(&app.drafts[0]),app.analysis.as_ref(),Some(rev));
                if app.review_panel.ready_for(&app.drafts[0],app.analysis.as_ref().unwrap()){return;}
                assert!(!app.review_panel.refresh_failed(),"native sale status review projection failed");
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("sale status review projection timed out");
        };

        let sale_issues=|app:&crate::BandoEgui|app.review_panel.issues.iter()
            .filter(|i|i["kind"]=="SALE_STATUS").cloned().collect::<Vec<_>>();
        let request_text=|app:&crate::BandoEgui|app.review_panel.draft_message(
            &app.drafts[0],app.analysis.as_ref().unwrap(),Some(rev))
            .expect("exact current request projection").as_ref().expect("native request rendered").0.clone();
        let click=|app:&crate::BandoEgui,label:&str,enabled:bool|{
            let issues=sale_issues(app);assert_eq!(issues.len(),1);
            let issue=&issues[0];assert_eq!(issue["recipientId"],rid);assert_eq!(issue["itemId"],iid);
            let click_ctx=crate::ui_test_support::test_context();let mut selected=None;
            let mut paint=|events|click_ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|issue_card(ui,issue,app.analysis.as_ref().unwrap(),enabled,true,&mut selected));});
            let output=paint(vec![]);
            let heading=if issue["resolution"]=="USER_APPROVED"{
                format!("김가상 — {} 판매 상태 승인 완료",text(&original_item,"name"))
            }else{"품절 상품".to_owned()};
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,&heading).len(),1,"sale status heading {label}: {heading}");
            let labels=crate::ui_test_support::painted_text_rects(&output,label);
            assert_eq!(labels.len(),1,"sale status action {label}");
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);drop(paint);selected
        };
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{
                app.poll_inline_change(&ctx);app.poll_remote_recheck(&ctx);app.poll_source_saves(&ctx);
                if app.inline_change.is_none()&&app.remote_recheck.is_none(){break;}
                assert!(Instant::now()<deadline,"sale status action timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.source_save_error.is_none(),"{:?}",app.source_save_error);
            refresh(app);
        };
        refresh(&mut app);
        let issue=sale_issues(&app);assert_eq!(issue.len(),1);
        assert_eq!(issue[0]["severity"],"ACTION");assert_eq!(issue[0]["canRequestInquiry"],true);
        assert_eq!(issue[0]["inquiryBasis"]["evidence"],"품절");
        assert_eq!(issue[0]["canApproveCurrent"],true);
        let notice="현재 품절 상태입니다. 주문 변경 여부를 확인 부탁드립니다.";
        assert!(!request_text(&app).contains(notice));
        assert!(click(&app,"품절 안내",false).is_none());
        let stale=click(&app,"품절 안내",true).unwrap();
        app.active_id=Some(normal.id.clone());app.handle_review_action(stale,&ctx);
        assert!(app.inline_change.is_none());
        app.active_id=Some(id.into());app.source_save_error=None;
        let action=click(&app,"품절 안내",true).unwrap();
        assert!(matches!(&action,Action::CustomerInquiry{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(action,&ctx);assert!(app.inline_change.is_some());settle(&mut app);
        assert_eq!(sale_issues(&app)[0]["canCancelInquiry"],true);
        assert_eq!(sale_issues(&app)[0]["severity"],"ACTION");
        assert_eq!(request_text(&app).matches(notice).count(),1);
        assert!(request_text(&app).contains("GT-98766"));
        // The pending inquiry and its copyable body survive actual persistence.
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);
        assert_eq!(reopened.drafts[1].raw,normal.raw);
        assert!(reopened.drafts[1].manual_model.is_none());
        app.drafts=reopened.drafts.clone();app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        app.source_autosave=Some(crate::source_autosave::SourceAutosave::new(Arc::clone(&gateway),reopened,ctx.clone()));
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert_eq!(sale_issues(&app)[0]["canCancelInquiry"],true);
        assert_eq!(request_text(&app).matches(notice).count(),1);
        let cancel=click(&app,"문의 취소",true).unwrap();
        assert!(matches!(&cancel,Action::CustomerInquiry{recipient_id,cancel:true,..} if recipient_id==&rid));
        app.handle_review_action(cancel,&ctx);settle(&mut app);
        assert_eq!(sale_issues(&app)[0]["canRequestInquiry"],true);
        assert!(!request_text(&app).contains(notice));
        // Approval is independent of the inquiry; the existing catalog is not changed.
        let approve=click(&app,"현재 상품 승인",true).unwrap();
        assert!(matches!(&approve,Action::ValidationApproval{recipient_id,cancel:false,..} if recipient_id==&rid));
        app.handle_review_action(approve,&ctx);settle(&mut app);
        assert_eq!(sale_issues(&app)[0]["severity"],"INFO");
        assert_eq!(sale_issues(&app)[0]["resolution"],"USER_APPROVED");
        assert!(!request_text(&app).contains(notice));
        let cancel=click(&app,"승인 취소",true).unwrap();
        assert!(matches!(&cancel,Action::ValidationApproval{recipient_id,cancel:true,..} if recipient_id==&rid));
        app.handle_review_action(cancel,&ctx);settle(&mut app);
        assert_eq!(sale_issues(&app)[0]["severity"],"ACTION");
        assert_eq!(sale_issues(&app)[0]["canRequestInquiry"],true);
        let change=click(&app,"상품 변경",true).unwrap();
        assert!(matches!(&change,Action::Navigate{kind,recipient_id,item_id,..} if kind=="SALE_STATUS"&&recipient_id==&rid&&item_id.as_deref()==Some(iid.as_str())));
        app.handle_review_action(change,&ctx);
        let editor=app.item_editor.as_mut().expect("warning opens real product search");
        assert!(editor.is_same_target(id,raw,&rid,&iid));
        assert_eq!(editor.top_window_id(),"native-manual-product-search");
        assert!(editor.escape(false).is_none());
        assert_eq!(editor.top_window_id(),"reception-item-detail");
        app.item_editor=None;
        drop(app.source_autosave.take());
        let reopened=gateway.load_working_source().unwrap();
        assert_eq!(reopened.drafts[0].analysis_evidence.as_ref(),Some(&evidence));
        assert_eq!(reopened.drafts[0].raw,raw);assert_eq!(reopened.drafts[1].raw,normal.raw);
        app.drafts=reopened.drafts;app.analysis=ReceptionAnalysis::from_working_source(&app.drafts[0]);
        app.review_panel=ReviewPanel::default();refresh(&mut app);
        assert_eq!(sale_issues(&app)[0]["severity"],"ACTION");
        assert_eq!(sale_issues(&app)[0]["canRequestInquiry"],true);
        assert!(!request_text(&app).contains(notice));
        let item=&app.analysis.as_ref().unwrap().recognition["recipients"][0]["items"][0];
        assert_eq!(item["productId"],pid);assert_eq!(item["variantId"],vid);assert_eq!(item["quantity"],3);
        assert_eq!(gateway.load_business_state().unwrap(),state,"inquiry/approval/cancel cannot mutate catalog or operating facts");
        println!("SALE_STATUS_REVIEW_ROUNDTRIP_OK");
    }

    #[test]
    fn qa_copy_message_r018_actual_button_gateway_reopen(){
        const CHILD:&str="ASTERISM_SYNTHETIC_COPY_QA_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let root=std::env::temp_dir().join(format!("asterism-qa-copy-message-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut child=std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact","review_panel::tests::qa_copy_message_r018_actual_button_gateway_reopen","--nocapture"])
                .env(CHILD,&root).env("LOCALAPPDATA",&root).env("APPDATA",&root).env("HOME",&root);
            for (name,_) in std::env::vars_os(){
                let key=name.to_string_lossy().to_ascii_uppercase();
                if key.starts_with("BANDO_EGUI_")||key.starts_with("BANDO_HUB_"){child.env_remove(name);}
            }
            let result=child.output().unwrap();
            let _=std::fs::remove_dir_all(&root);
            println!("{}",String::from_utf8_lossy(&result.stdout));
            assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("QA_COPY_R018_OK"));
            return;
        }
        use crate::gateway::LocalGateway;
        use std::time::{Instant,Duration};
        let root=std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let db=root.join("synthetic.sqlite");
        crate::business_state::initialize_synthetic_review_db(&db).unwrap();
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&db);
        let gateway:Arc<dyn BandoGateway>=Arc::new(LocalGateway);
        assert!(gateway.workflow_write_enabled());
        let a="client-qa-alpha";let b="client-qa-beta";
        for (id,name,tier) in [(a,"가상알파상사","wholesale"),(b,"가상베타상사","retail")]{
            gateway.mutate_client_master(Value::Null,"upsert_client",json!({
                "id":id,"name":name,"shortNames":"","identifiers":"","address":"서울특별시 마포구 월드컵로 20",
                "phone":"02-0000-0000","mobile":"","tier":tier,"payment":"PREPAID",
                "preferredAccountId":null,"shippingFeeExcluded":false,"defaultApplyVat":false,
                "active":true,"contact":"","overrides":{}
            })).unwrap();
        }
        let before=gateway.load_business_state().unwrap();
        let settings=&before["settings"];
        let sender=json!({"id":"sender:qa","name":"합성 송하인","active":true,"address":"서울특별시 마포구 월드컵로 20","phone":"02-0000-0000"});
        let account=json!({"id":"account:qa","bank":"가상은행","holder":"가상 계좌","number":"123-456"});
        let business=json!({"id":"business:qa","name":"합성 사업자","active":true});
        let mut channel=json!({"id":"channel:qa","name":"합성 판매경로","platform":"발주서 접수",
            "businessId":"business:qa","active":false,"accountId":"account:qa",
            "showInReception":true,"defaultDispatchLocationId":"FACTORY","senderId":"sender:qa",
            "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL",
                "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                "vat":{"enabled":false,"rateBps":1000}}});
        gateway.patch_settings(json!({"accounts":[account],"senderProfiles":[sender],"businessProfiles":[business],
            "salesChannels":[channel],"dispatchLocations":[
                {"id":"STORE","name":"매장","active":true,"mode":"DIRECT","fulfillmentMethods":["PARCEL"]},
                {"id":"FACTORY","name":"공장","active":true,"mode":"REQUEST","fulfillmentMethods":["PARCEL"]}]}),
            json!({"accounts":settings["accounts"],"senderProfiles":settings["senderProfiles"],
                "businessProfiles":settings["businessProfiles"],"salesChannels":settings["salesChannels"],
                "dispatchLocations":settings["dispatchLocations"]})).unwrap();
        channel["active"]=json!(true);
        let before=gateway.load_business_state().unwrap();
        gateway.patch_settings(json!({"salesChannels":[channel]}),
            json!({"salesChannels":before["settings"]["salesChannels"]})).unwrap();
        let state=gateway.load_business_state().unwrap();
        gateway.mutate_product(state["revision"].as_u64().unwrap(),"change_category",json!({
            "categoryId":"","name":"가상분류스탠드","parentId":"catalog-root:BANDOSTAND","transfer":false
        })).unwrap();
        let state=gateway.load_business_state().unwrap();
        let cid=text(state["categories"].as_array().unwrap().iter().find(|c|c["name"]=="가상분류스탠드").unwrap(),"id").to_owned();
        let at=chrono::Utc::now().to_rfc3339();
        for (code,name,sale) in [("GT-98765","GT-98765 / 합성 가상분류스탠드","판매중"),("GT-98766","GT-98766 / 합성 가상분류스탠드","품절")]{
            let state=gateway.load_business_state().unwrap();
            gateway.mutate_product(state["revision"].as_u64().unwrap(),"upsert_product",json!({"expectedEntity":null,
                "product":{"id":"","code":code,"name":name,"subtitle":"","category":"가상분류스탠드",
                    "categories":[cid],"catalog":"BANDOSTAND","origin":"FACTORY","defaultColor":"","active":true,
                    "saleStatus":sale,"saleUnit":true,"colorStatus":"NOT_REQUIRED","createdAt":at,"updatedAt":at,
                    "variants":[{"id":"","color":"","option":"","wholesale":1000,"semi":1500,"retail":3000,"url":"","source":"MANUAL"}]}})).unwrap();
        }
        let state=gateway.load_business_state().unwrap();
        let client=state["clients"].as_array().unwrap().iter().find(|c|c["id"]==a).unwrap().clone();
        let product=state["products"].as_array().unwrap().iter().find(|p|p["code"]=="GT-98765").unwrap();
        let id="qa-copy-r018-order";
        let group="group:qa-copy-r018-order";
        let draft=json!({"id":id,"businessId":"business:qa","salesChannelId":"channel:qa",
            "salesChannelSelection":"MANUAL","receptionVersion":1,"clientId":client["id"],
            "orderType":"DEALER","raw":"SYNTHETIC QA COPY GT-98765 1","createdAt":at,"updatedAt":at,
            "confirmedAt":null,"status":"REVIEW","recipients":[{
                "id":"qa-copy-r018-recipient","name":"Synthetic QA recipient",
                "address":"\u{C11C}\u{C6B8}\u{D2B9}\u{BCC4}\u{C2DC} \u{B9C8}\u{D3EC}\u{AD6C} \u{C6D4}\u{B4DC}\u{CEF5}\u{B85C} 20, 4\u{CE35}",
                "addressStatus":"COMPLETE","phone":"010-0000-0000","mobile":"","note":"",
                "freightCode":"010","dispatchOrigin":"FACTORY","shippingCharges":{"FACTORY":3000},
                "vatDefault":false,"vatOverride":false,"items":[{
                    "id":"qa-copy-r018-item","productId":product["id"],"variantId":product["variants"][0]["id"],
                    "name":product["name"],"color":product["variants"][0]["color"],"quantity":1,
                    "quantityConfirmed":true,"unitPrice":2000,"manualUnitPrice":2000,"origin":"FACTORY"
                }]
            }],"applyVat":false,"freightCode":"010","shippingFee":0,"shippingVersion":null,
            "vatAmount":null,"pricesLocked":false,"clientSnapshot":null,"senderSnapshot":null,
            "receipt":null,"confirmationSnapshot":null,"rawCorrections":[]});
        let quote=gateway.execute(ReadOperation::CalculateReceptionQuote,json!({"state":state,"order":draft,"client":client})).unwrap();
        assert_eq!(quote["totals"]["total"],5000);
        let mutate=|action:&str,args:Value|{
            let rev=gateway.load_business_state().unwrap()["revision"].as_u64().unwrap();
            gateway.mutate_workflow(rev,action,args).unwrap_or_else(|e|panic!("{action}: {e}"));
            gateway.load_business_state().unwrap()
        };
        let confirmed=mutate("advance_group",json!({"groupId":group,"draft":quote["order"]}));
        let ship=confirmed["workflow"]["shipments"].as_array().unwrap().iter()
            .find(|s|s["groupId"]==group).unwrap()["id"].as_str().unwrap().to_owned();
        mutate("set_shipment_freight",json!({"groupId":group,"shipmentId":ship,"origin":"FACTORY","value":3000}));
        let billed=mutate("advance_group",json!({"groupId":group}));
        let target=|board:&crate::workflow_board::BoardSnapshot|board.groups.iter().position(|g|g.id==group).unwrap();
        let board=crate::workflow_board::load(gateway.as_ref()).unwrap();
        let g=&board.groups[target(&board)];
        assert_eq!(g.step,2);assert_eq!(g.automatic_phase.as_deref(),Some("payment"));
        assert!(!g.payment_copied);assert!(g.automatic_payment_issues.is_empty());
        let expected_text=g.automatic_text.clone().unwrap();
        let signature=g.automatic_signature.clone().unwrap();
        assert!(expected_text.contains("5,000"));
        let events=billed["workflow"]["events"].as_array().unwrap().len();
        let ctx=crate::ui_test_support::test_context();
        let mut app=crate::BandoEgui::default();app.gateway=Arc::clone(&gateway);
        app.page=crate::Page::Reception;
        app.workflow_snapshot=Some(Arc::new(board));app.workflow_read.verified();
        app.workflow_ui.select(crate::workflow_board_ui::Selection{
            group_id:group.into(),order_id:id.into(),shipment_id:ship.clone()});
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1100.0,900.0));
        let copy_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(screen),events,..Default::default()},|ctx|{
            crate::overlay::begin_frame(ctx);
            egui::CentralPanel::default().show(ctx,|ui|app.message_section(ui,550.0));
        });
        let copy_click=|app:&mut crate::BandoEgui|{
            let mut out=copy_frame(app,vec![]);
            for _ in 0..2{out=copy_frame(app,vec![]);}
            let label="\u{ADF8}\u{B300}\u{B85C} \u{BCF5}\u{C0AC}";
            let matches=crate::ui_test_support::painted_text_rects(&out,label);
            assert_eq!(matches.len(),1,"real message copy button");
            let pos=matches[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            copy_frame(app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            copy_frame(app,vec![pointer(false)]);
        };
        let settle=|app:&mut crate::BandoEgui|{
            let deadline=Instant::now()+Duration::from_secs(12);
            loop{
                app.poll_workflow_action(&ctx);app.poll_workflow_board(&ctx);
                if app.workflow_action.is_none()&&(!app.workflow_read.required()||app.workflow_error.is_some()){break;}
                assert!(Instant::now()<deadline,"actual workflow write/read timeout");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let refresh=|app:&mut crate::BandoEgui|{
            app.workflow_snapshot=Some(Arc::new(crate::workflow_board::load(gateway.as_ref()).unwrap()));
            app.workflow_read.verified();app.workflow_error=None;app.workflow_read_error=None;
        };
        crate::floating_notice::qa_set_copy_writer(false);
        copy_click(&mut app);
        assert_eq!(crate::floating_notice::qa_copy_payloads(),vec![expected_text.clone()]);
        assert!(app.workflow_action.is_none());
        assert_eq!(gateway.load_business_state().unwrap(),billed);
        println!("QA_COPY_R018 failed clipboard: no audit/no revision/no stage mutation");
        let mut stale=(*app.workflow_snapshot.as_ref().unwrap().as_ref()).clone();
        let i=target(&stale);stale.groups[i].automatic_signature=Some("stale-synthetic-signature".into());
        app.workflow_snapshot=Some(Arc::new(stale));
        crate::floating_notice::qa_set_copy_writer(true);
        copy_click(&mut app);
        assert_eq!(crate::floating_notice::qa_copy_payloads(),vec![expected_text.clone()]);
        assert!(app.workflow_action.is_some(),"successful clipboard must dispatch native audit");
        settle(&mut app);
        assert!(app.workflow_error.is_some(),"stale displayed signature must be rejected by real gateway");
        assert_eq!(gateway.load_business_state().unwrap(),billed);
        println!("QA_COPY_R018 stale signature: clipboard boundary success, native commit rejected");
        refresh(&mut app);
        crate::floating_notice::qa_set_copy_writer(true);
        copy_click(&mut app);
        assert_eq!(crate::floating_notice::qa_copy_payloads(),vec![expected_text.clone()]);
        assert!(app.workflow_action.is_some(),"successful copy must dispatch record_message_copy");
        settle(&mut app);
        assert!(app.workflow_error.is_none(),"{:?}",app.workflow_error);
        let copied=gateway.load_business_state().unwrap();
        assert_eq!(copied["revision"].as_u64().unwrap(),billed["revision"].as_u64().unwrap()+1);
        assert_eq!(copied["orders"],billed["orders"],"copy cannot alter the order");
        assert_eq!(copied["workflow"]["shipments"],billed["workflow"]["shipments"],"copy cannot advance a stage");
        let audit=copied["workflow"]["events"].as_array().unwrap();
        assert_eq!(audit.len(),events+1);
        let event=audit.last().unwrap();
        assert_eq!(event["groupId"],group);assert_eq!(event["after"]["type"],"PAYMENT");
        assert_eq!(event["after"]["signature"],signature);assert_eq!(event["after"]["billing"]["total"],5000);
        assert!(event["after"]["token"].as_str().is_some_and(|s|!s.is_empty()));
        let actual=app.workflow_snapshot.as_ref().unwrap();
        assert!(actual.groups[target(actual)].payment_copied);assert_eq!(actual.groups[target(actual)].step,2);
        assert_eq!(actual.revision,copied["revision"].as_u64());
        println!("QA_COPY_R018 UI copy success: real SQLite rev={}, exactly one audit, payment_copied=true step2",copied["revision"]);
        let reopened=crate::workflow_board::load(gateway.as_ref()).unwrap();
        assert!(reopened.groups[target(&reopened)].payment_copied);
        assert_eq!(reopened.groups[target(&reopened)].step,2);
        app.workflow_snapshot=Some(Arc::new(reopened));app.workflow_read.verified();
        let orders_frame=|app:&mut crate::BandoEgui,events|ctx.run(egui::RawInput{
            screen_rect:Some(screen),events,..Default::default()},|ctx|{
            crate::overlay::begin_frame(ctx);
            egui::CentralPanel::default().show(ctx,|ui|app.orders_pane(ui));
        });
        let mut out=orders_frame(&mut app,vec![]);
        for _ in 0..3{out=orders_frame(&mut app,vec![]);}
        let labels=crate::ui_test_support::painted_text_rects(&out,"\u{ACC4}\u{C88C} \u{C548}\u{B0B4} \u{C644}\u{B8CC}");
        assert_eq!(labels.len(),1,"existing confirmed stage button");
        let pos=labels[0].0.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        orders_frame(&mut app,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        orders_frame(&mut app,vec![pointer(false)]);
        assert!(app.workflow_action.is_some(),"existing stage button should advance after valid copy");
        assert!(app.workflow_dialog.is_none(),"must not open alternative-delivery confirmation after valid copy");
        settle(&mut app);
        assert!(app.workflow_error.is_none(),"{:?}",app.workflow_error);
        let after=gateway.load_business_state().unwrap();
        assert_eq!(after["revision"].as_u64().unwrap(),copied["revision"].as_u64().unwrap()+1);
        let final_board=crate::workflow_board::load(gateway.as_ref()).unwrap();
        assert_eq!(final_board.groups[target(&final_board)].step,3);
        assert!(final_board.groups[target(&final_board)].payment_copied);
        assert_eq!(after["products"],billed["products"]);assert_eq!(after["clients"],billed["clients"]);
        println!("QA_COPY_R018_OK rev={} step3 audit+reopen+native stage button",after["revision"]);
    }

    #[test]
    fn missing_price_review_routes_the_exact_unit_price_editor(){
        // Use the native issue generator rather than creating the UI card's
        // kind and target by hand. The shared product command integration
        // independently exercises real tariff registration and repricing.
        let gateway=crate::gateway::LocalGateway;
        let order=json!({"id":"o","orderType":"AGENCY","clientId":"test-client",
            "recipients":[{"id":"r","name":"합성 수취인","items":[{"id":"i","name":"p1",
                "productId":"p1","variantId":"p1-v","quantity":2,"quantityConfirmed":true,"unitPrice":null}]},
                {"id":"other","name":"다른 수취인","items":[{"id":"other-item","name":"p2",
                    "productId":"p2","variantId":"p2-v","quantity":1,"quantityConfirmed":true,"unitPrice":1000}]}]});
        let issues=|order:&Value|gateway.execute(ReadOperation::OrderIssuesWithActions,json!({"order":order})).unwrap();
        let result=issues(&order);
        let entries=result["issues"].as_array().unwrap().iter().filter(|i|i["kind"]=="PRICE").collect::<Vec<_>>();
        assert_eq!(entries.len(),1);
        let issue=entries[0];
        assert_eq!(issue["recipientId"],"r");assert_eq!(issue["itemId"],"i");
        assert_eq!(notice::confirmed_input_field(issue),Some("unitPrice"));
        let analysis=ReceptionAnalysis{recognition:order.clone(),source_recognition:None,
            reference:Vec::new(),client_match:json!({}),client_candidates:Vec::new(),
            matched_client_name:None,chosen_client_name:None,directory_count:0,linked_spans:Vec::new()};
        for enabled in [false,true]{
            let ctx=crate::ui_test_support::test_context();
            let mut selected=None;
            let mut paint=|events:Vec<egui::Event>|ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),
                events,..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
                issue_card(ui,issue,&analysis,enabled,true,&mut selected);
            });});
            let output=paint(vec![]);
            assert_eq!(crate::ui_test_support::painted_text_rects(&output,"상품 단가 미등록").len(),1);
            let labels=crate::ui_test_support::painted_text_rects(&output,"단가 입력");
            assert_eq!(labels.len(),1);
            let pos=labels[0].0.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                pressed,modifiers:egui::Modifiers::NONE};
            let _=paint(vec![egui::Event::PointerMoved(pos),pointer(true)]);
            let _=paint(vec![pointer(false)]);
            drop(paint);
            if !enabled{assert!(selected.is_none());continue;}
            let Some(Action::Navigate{kind,recipient_id,item_id,link_key})=selected else{panic!("price input action missing")};
            assert_eq!(kind,"PRICE");assert_eq!(recipient_id,"r");assert_eq!(item_id.as_deref(),Some("i"));
            assert_eq!(link_key.as_deref(),issue["linkKey"].as_str());
        }
        let mut resolved=order.clone();
        resolved["recipients"][0]["items"][0]["unitPrice"]=json!(2400);
        assert!(!issues(&resolved)["issues"].as_array().unwrap().iter().any(|i|i["kind"]=="PRICE"));
        assert_eq!(order["recipients"][1],resolved["recipients"][1]);
    }

    #[test]
    fn required_fields_preserve_all_actionable_cells_and_exact_recipient_identity(){
        let issue=|r:&str,i:&str,k:&str,f:&str,severity:&str|json!({
            "orderId":"o","recipientId":r,"itemId":i,"kind":k,"severity":severity,
            "linkKey":format!("{}:{f}",if i.is_empty(){r}else{i})
        });
        let issues=vec![issue("r","","NAME","name","ACTION"),
            issue("r","","CONTACT","mobile","ACTION"),
            issue("r","i","QUANTITY_MISSING","quantity","ACTION"),
            issue("r","i","PRICE","price","ACTION"),
            issue("r","i","MODEL","product","INFO"),
            issue("other","","ADDRESS","address","ACTION")];
        let fields=RequiredFields::from_issues(&issues,"o","r");
        for (id,field) in [("r","name"),("r","mobile"),("i","quantity"),("i","price")]{
            assert!(fields.contains(id,field));
        }
        assert!(!fields.contains("r","address")&&!fields.contains("r","phone"));
        assert!(!fields.contains("i","product"));
        assert!(!RequiredFields::from_issues(&issues,"different","r").contains("r","name"));
    }
    #[test]
    fn ordered_guidance_excludes_wrong_stage_and_noncell_issues(){
        let recipients=vec![json!({"id":"a","name":"A","items":[{"id":"i"}]}),
            json!({"id":"b","name":"B","items":[]})];
        let issue=|rid:&str,item:Option<&str>,kind:&str,field:&str,stage:i64|json!({
            "recipientId":rid,"itemId":item,"kind":kind,"linkKey":format!("{}:{field}",item.unwrap_or(rid)),
            "blockingStage":stage,"severity":"ACTION","title":kind
        });
        let issues=vec![issue("b",None,"NAME","name",1),
            issue("a",Some("i"),"QUANTITY_MISSING","quantity",1),
            issue("a",None,"ADDRESS","address",1),
            issue("a",None,"CONTACT","mobile",2),
            issue("a",Some("i"),"MODEL","product",1)];
        let targets=ordered_input_targets(&recipients,&issues,None);
        assert_eq!(targets.iter().map(|(r,_,f,_)|(r.as_str(),*f)).collect::<Vec<_>>(),
            vec![("a","address"),("a","quantity"),("b","name")]);
        assert_eq!(ordered_input_targets(&recipients,&issues,Some("A: ADDRESS")).len(),1);
        assert!(ordered_input_targets(&recipients,&issues,Some("database failure")).is_empty());
    }
    #[test]
    fn input_failure_matching_rejects_unrelated_recipient_and_technical_error(){
        assert!(failure_matches_issue("김씨: 수량을 입력하세요.","김씨","수량을 입력하세요","김씨 / 수량을 입력하세요"));
        assert!(!failure_matches_issue("박씨: 수량을 입력하세요","김씨","수량을 입력하세요","김씨 / 수량을 입력하세요"));
        assert!(!failure_matches_issue("저장 실패: 수량을 입력하세요","김씨","수량을 입력하세요","김씨 / 수량을 입력하세요"));
    }
    #[test]
    fn empty_review_caption_uses_full_body_center_without_count_reservation(){
        let body=egui::Rect::from_min_size(egui::pos2(26.0,76.0),egui::vec2(580.0,152.0));
        assert_eq!(review_empty_overlay_rect(body),Some(body));
        let short=egui::Rect::from_min_size(body.min,egui::vec2(580.0,60.0));
        assert_eq!(review_empty_overlay_rect(short),Some(short));
        let tiny=egui::Rect::from_min_size(body.min,egui::vec2(580.0,1.0));
        assert!(review_empty_overlay_rect(tiny).is_none());
    }
    #[test]
    fn empty_review_caption_keeps_the_shared_overlay_and_metadata_font(){
        let source=include_str!("review_panel.rs").split("#[cfg(test)]").next().unwrap();
        assert!(source.contains("management_body_state_overlay("));
        let shared=include_str!("status_notice/mod.rs").split("fn management_body_state_overlay(")
            .nth(1).unwrap().split("fn body_error_overlay(").next().unwrap();
        assert!(shared.contains("egui::FontId::proportional(typography::FONT_METADATA)"));
        assert!(shared.contains("egui::Align2::CENTER_CENTER"));
        assert!(shared.contains("theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)"));
    }
    #[test]
    fn review_tones_follow_native_severity_without_changing_actions(){
        assert_eq!(issue_tone(&json!({"severity":"ACTION"})),ReviewTone::Action);
        assert_eq!(issue_tone(&json!({"severity":"INFO","resolution":"AUTO_APPLIED"})),ReviewTone::Info);
        assert_eq!(issue_tone(&json!({"severity":"INFO","resolution":"PROVISIONALLY_APPROVED"})),ReviewTone::Info);
        assert_eq!(issue_tone(&json!({"severity":"INFO","resolution":"RESOLVED"})),ReviewTone::Complete);
        assert_eq!(issue_tone(&json!({"severity":"ACTION","kind":"CLIENT_MATCH_ERROR"})),ReviewTone::Error);
    }
    #[test]
    fn review_visual_priority_keeps_blockers_ahead_of_blue_advice_in_source_order(){
        let mut issues=[
            json!({"kind":"SALES_DIRECTORY","severity":"ACTION","issueId":"directory"}),
            json!({"kind":"PRICE","severity":"ACTION","issueId":"price"}),
            json!({"kind":"OTHER","severity":"INFO","issueId":"advice"}),
            json!({"kind":"NAME","severity":"ERROR","issueId":"name"}),
        ];
        issues.sort_by_key(notice::review_sort_key);
        assert_eq!(issues.iter().map(|issue|text(issue,"issueId")).collect::<Vec<_>>(),
            vec!["price","name","directory","advice"]);
        assert_eq!(issues[2]["severity"],"ACTION");
    }

    #[test]
    fn review_render_paints_action_cards_before_sender_and_advisories(){
        let mut panel=ReviewPanel::default();
        panel.dispatch_senders=Some(Vec::new());
        panel.replace_issues(vec![
            json!({"kind":"SALES_DIRECTORY","severity":"ACTION","title":"Blue directory"}),
            json!({"kind":"FIXTURE_ACTION","severity":"ACTION","title":"Orange first"}),
            json!({"kind":"FIXTURE_INFO","severity":"INFO","title":"Blue advisory"}),
            json!({"kind":"FIXTURE_ACTION","severity":"ACTION","title":"Orange second"}),
        ]);
        let analysis=ReceptionAnalysis{
            recognition:json!({"recipients":[]}),
            source_recognition:None,reference:Vec::new(),client_match:json!({}),client_candidates:Vec::new(),
            matched_client_name:None,chosen_client_name:None,directory_count:0,
            linked_spans:Vec::new(),
        };
        let ctx=crate::ui_test_support::test_context();
        let output=ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(650.0,600.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                assert!(panel.show_with_client_actions(ui,&analysis,0,false,false,None,true).is_none());
            });
        });
        let ordered=["Orange first","Orange second","대리발송 송하인","Blue directory","Blue advisory"].map(|label|{
            let painted=crate::ui_test_support::painted_text_rects(&output,label);
            assert_eq!(painted.len(),1,"expected one card with title {label}");
            painted[0].0.top()
        });
        assert!(ordered.windows(2).all(|pair|pair[0]<pair[1]),"{ordered:?}");
    }

    fn frame_for_review_motion(ctx:&egui::Context,history:&std::cell::RefCell<ReviewListHistory>,
        source:&str,labels:&[&str],time:f64,animate:bool
    )->(egui::FullOutput,Vec<bool>){
        let mut available=Vec::new();
        let output=ctx.run(egui::RawInput{
            time:Some(time),
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,400.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let keys=labels.iter().map(egui::Id::new).collect::<Vec<_>>();
                let mut motion=ReviewListFrame::begin(ui,history,egui::Id::new(source),keys.clone(),animate,true);
                for (&label,key) in labels.iter().zip(keys){
                    ReviewListFrame::row(motion.as_mut(),ui,key,|ui,still|{
                        available.push(still);
                        ui.label(label);
                        ui.add_space(26.0);
                    });
                }
                if let Some(frame)=motion{frame.finish(ui,history);}
            });
        });
        (output,available)
    }
    fn single_review_y(output:&egui::FullOutput,text:&str)->f32{
        let rows=crate::ui_test_support::painted_text_rects(output,text);
        assert_eq!(rows.len(),1,"expected one painted card: {text}");
        rows[0].0.top()
    }
    #[test]
    fn review_motion_uses_separate_exit_and_move_clocks_and_leaves_stationary_actions_available(){
        let ctx=crate::ui_test_support::test_context();
        let history=Default::default();
        let (before,enabled)=frame_for_review_motion(
            &ctx,&history,"order A",&["Removed","Stationary","Moving"],0.0,true);
        assert_eq!(enabled,[true,true,true]);
        let (first,enabled)=frame_for_review_motion(
            &ctx,&history,"order A",&["Moving","Stationary","Entering"],0.1,true);
        assert_eq!(enabled,[false,true,false]);
        assert_eq!(single_review_y(&first,"Moving"),single_review_y(&before,"Moving"));
        assert_eq!(single_review_y(&first,"Removed"),single_review_y(&before,"Removed"));
        assert!(crate::ui_test_support::painted_text_rects(&first,"Entering").is_empty());

        let (hover,_)=frame_for_review_motion(&ctx,&history,"preview only",&["Preview"],0.30,false);
        assert!(crate::ui_test_support::painted_text_rects(&hover,"Removed").is_empty());
        let (during,_)=frame_for_review_motion(
            &ctx,&history,"order A",&["Moving","Stationary","Entering"],0.39,true);
        assert_eq!(crate::ui_test_support::painted_text_rects(&during,"Removed").len(),1);
        let (after_exit,_)=frame_for_review_motion(
            &ctx,&history,"order A",&["Moving","Stationary","Entering"],0.57,true);
        assert!(crate::ui_test_support::painted_text_rects(&after_exit,"Removed").is_empty());

        let (settled,enabled)=frame_for_review_motion(
            &ctx,&history,"order A",&["Moving","Stationary","Entering"],0.71,true);
        assert_eq!(enabled,[true,true,true]);
        assert!(single_review_y(&after_exit,"Moving")>single_review_y(&settled,"Moving")+0.1);
        assert_eq!(single_review_y(&settled,"Stationary"),single_review_y(&before,"Stationary"));
    }
    #[test]
    fn review_motion_scopes_snapshots_to_current_source_and_honors_disabled_effects(){
        let ctx=crate::ui_test_support::test_context();
        let history=Default::default();
        frame_for_review_motion(&ctx,&history,"first order",&["Old card"],0.0,true);
        let (different,enabled)=frame_for_review_motion(&ctx,&history,"other order",&["Live card"],0.1,true);
        assert_eq!(enabled,[true]);
        assert!(crate::ui_test_support::painted_text_rects(&different,"Old card").is_empty());
        for (i,level) in [crate::ui_effects::EffectLevel::Off,crate::ui_effects::EffectLevel::Simple]
            .into_iter().enumerate()
        {
            crate::ui_effects::set_level(&ctx,level);
            let time=0.2+i as f64;
            let (off,enabled)=frame_for_review_motion(&ctx,&history,"other order",&["Reduced"],time,true);
            assert_eq!(enabled,[true]);
            assert!(crate::ui_test_support::painted_text_rects(&off,"Live card").is_empty());
            crate::ui_effects::set_level(&ctx,crate::ui_effects::EffectLevel::Normal);
            let (back,enabled)=frame_for_review_motion(&ctx,&history,"other order",&["Live card"],time+0.1,true);
            assert_eq!(enabled,[true]);
            assert!(crate::ui_test_support::painted_text_rects(&back,"Reduced").is_empty());
        }
    }
    #[test]
    fn sender_choice_is_resolved_by_unique_id_not_display_position(){
        let a=json!({"id":"a","name":"First","address":"A Street"});
        let b=json!({"id":"b","name":"Second","address":"B Street"});
        assert_eq!(find_dispatch_candidate(&[a.clone(),b.clone()],"b"),Some(&b));
        assert_eq!(find_dispatch_candidate(&[b.clone(),a.clone()],"b"),Some(&b));
        assert!(find_dispatch_candidate(&[b.clone(),b],"b").is_none());
        assert!(find_dispatch_candidate(&[a],"").is_none());
    }

    #[test]
    fn review_display_partition_is_rebuilt_on_replacement_and_clear(){
        let mut panel=ReviewPanel::default();
        panel.replace_issues(vec![json!({"severity":"ACTION"}),json!({"severity":"INFO"}),
            json!({"severity":"INFO","kind":"APPLIED","resolutionSource":"코어","title":"공통 상품 자동 적용"})]);
        assert_eq!(panel.action_indices,vec![0]);
        assert_eq!(panel.fact_indices,vec![1]);
        assert_eq!(panel.inherited_indices,vec![2]);
        panel.replace_issues(vec![json!({"severity":"INFO"})]);
        assert!(panel.action_indices.is_empty() && panel.inherited_indices.is_empty());
        assert_eq!(panel.fact_indices,vec![0]);
        panel.clear();
        assert!(panel.fact_indices.is_empty());
    }
    #[test]
    fn same_source_receipt_key_changes_after_user_edit(){
        let first=ReviewKey{
            id:"a".into(),raw:"원문".into(),order_type:"AGENCY".into(),
            client_id:Some("c1".into()),
            recipients:json!([{"id":"r1","name":"원본"}]),
            client_match:Value::Null,price:None,client_selection:None,document_review:None,
            review_evidence:Value::Null,business_revision:Some(17),directory:(None,None)
        };
        let mut changed=first.clone();
        changed.recipients[0]["name"]=json!("수정");
        assert_ne!(first,changed);
        changed=first.clone();
        changed.client_id=Some("c2".into());
        assert_ne!(first,changed);
        changed=first.clone();
        changed.business_revision=Some(18);
        assert_ne!(first,changed);
    }
}
