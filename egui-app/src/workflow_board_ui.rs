//! The right-hand workflow board. Layout/hover/selection only; no business rules.
//! Native Rust provides groups, amounts, freight, stage and shipment identity.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use eframe::egui::{self, Id, Pos2, Rect, Ui, Vec2};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use std::time::{Duration,Instant};
use crate::{preview_store::WorkingReception, theme};
use std::collections::{HashMap,HashSet};
use crate::workflow_board::{BoardSnapshot, GroupRow, ShipmentRow};
use crate::composite_workflow::{workflow_widget_id,WorkflowShipmentTarget};


use crate::ui_effects::{ORDER_PREVIEW_ENTER as HOVER_ENTER,ORDER_PREVIEW_EXIT as HOVER_EXIT,
    ORDER_PREVIEW_ENTER as PENDING_ORDER_HOVER_ENTER,ORDER_PREVIEW_EXIT as PENDING_ORDER_HOVER_EXIT,
    DRAFT_RECIPIENT_HOVER,ORDER_ROW_ENTER,ORDER_ROW_EXIT};
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Selection {
    pub group_id:String,
    pub order_id:String,
    pub shipment_id:String,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct PendingTarget{
    pub order_id:String,
    pub recipient_id:Option<String>,
}
impl PendingTarget{
    fn order(id:&str)->Self{
        Self{order_id:id.into(),recipient_id:None}
    }
    fn recipient(id:&str,recipient:&str)->Self{
        Self{order_id:id.into(),recipient_id:(!recipient.is_empty()).then(||recipient.into())}
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
enum PreviewTrigger{
    ConfirmedTitle(String),
    ConfirmedStage(String),
    PendingStage(String),
}
impl PreviewTrigger{
    fn same_card(&self,other:&Self)->bool{
        match (self,other){
            (Self::ConfirmedTitle(a)|Self::ConfirmedStage(a),
                Self::ConfirmedTitle(b)|Self::ConfirmedStage(b))=>a==b,
            (Self::PendingStage(a),Self::PendingStage(b))=>a==b,
            _=>false,
        }
    }
}
#[derive(Default)]
pub struct BoardUi {
    pub selection:Option<Selection>,
    pub folded:Option<String>,
    stage_deadlines:HashMap<String,Instant>,
    // Canonical slot identity is unchanged when a draft becomes group:<id>.
    card_order:Vec<String>,
    normal_order:Vec<String>,
    preview_pending:Option<(PreviewTrigger,Instant)>,
    preview_active:Option<PreviewTrigger>,
    preview_leave:Option<Instant>,
    preview_rect:Option<Rect>,
    pub preview_shipment:Option<String>,
    row_pending:Option<(String,Instant)>,
    row_release:Option<Instant>,
    // Delayed hover navigation for an unconfirmed receipt, independent of
    // the blue workflow group/stage overlay and its selection state.
    pending_order_hover:Option<(PendingTarget,Instant)>,
    pending_visible:Option<PendingTarget>,
    pending_release:Option<Instant>,
    pending_stage_target:Option<PendingTarget>,
}
pub enum Event {
    SelectPending(String),
    ConfirmDraft(String),
    SelectPendingRecipient(PendingTarget),
    SelectShipment(Selection),
    ToggleGroup(String),
    TogglePending,
    ManageGroup(String),
    DeleteGroup(String),
    AdvanceGroup(String),
    UndoGroup(String),
    ManagePending(String),
    DeletePending(String),
}
const WORKFLOW_STAGE_COOLDOWN:Duration=Duration::from_secs(2);

impl BoardUi{
    pub(crate) fn start_stage_cooldown(&mut self,group_id:String,ctx:&egui::Context){
        self.start_stage_cooldown_at(group_id,Instant::now());
        ctx.request_repaint_after(WORKFLOW_STAGE_COOLDOWN);
    }
    fn start_stage_cooldown_at(&mut self,group_id:String,now:Instant){
        self.stage_deadlines.retain(|_,deadline|*deadline>now);
        self.stage_deadlines.insert(group_id,now+WORKFLOW_STAGE_COOLDOWN);
    }
    pub(crate) fn stage_ready_at(&self,group_id:&str,now:Instant)->bool{
        self.stage_deadlines.get(group_id).is_none_or(|deadline|now>=*deadline)
    }
    pub fn stop_preview(&mut self){
        self.preview_pending=None;
        self.preview_active=None;
        self.preview_leave=None;
        self.preview_rect=None;
        self.preview_shipment=None;
        self.row_pending=None;
        self.row_release=None;
        self.pending_order_hover=None;
        self.pending_visible=None;
        self.pending_release=None;
        self.pending_stage_target=None;
    }
    pub fn select(&mut self,selection:Selection){
        self.selection=Some(selection);
        self.folded=None;
        self.stop_preview();
    }
    pub fn active_preview(&self)->Option<&str>{
        match self.preview_active.as_ref()?{
            PreviewTrigger::ConfirmedTitle(id)|PreviewTrigger::ConfirmedStage(id)=>Some(id),
            PreviewTrigger::PendingStage(_)=>None,
        }
    }
    pub fn active_stage_preview(&self)->Option<&str>{
        match self.preview_active.as_ref()?{
            PreviewTrigger::ConfirmedStage(id)=>Some(id),
            _=>None,
        }
    }
    pub fn active_pending_stage(&self)->Option<&str>{
        match self.preview_active.as_ref()?{
            PreviewTrigger::PendingStage(id)=>Some(id),
            _=>None,
        }
    }
    pub(crate) fn card_position(&self,group:&str)->Option<usize>{
        self.card_order.iter().position(|id|id==group)
    }
    pub fn pending_preview(&self)->Option<&PendingTarget>{
        self.pending_stage_target.as_ref().or(self.pending_visible.as_ref())
    }
    fn update_row_hover(&mut self,incoming:Option<String>,ctx:&egui::Context){
        let now=Instant::now();
        if let Some(id)=incoming{
            self.row_release=None;
            if self.preview_shipment.as_deref()==Some(id.as_str()){
                self.row_pending=None;
            }else if self.row_pending.as_ref().is_some_and(|(pending,at)|
                pending==&id && now.duration_since(*at)>=ORDER_ROW_ENTER){
                self.preview_shipment=Some(id);
                self.row_pending=None;
                ctx.request_repaint();
            }else if self.row_pending.as_ref().is_some_and(|(pending,_)|pending==&id){
                ctx.request_repaint_after(ORDER_ROW_ENTER);
            }else{
                self.row_pending=Some((id,now));
                ctx.request_repaint_after(ORDER_ROW_ENTER);
            }
        }else{
            self.row_pending=None;
            if self.preview_shipment.is_some(){
                let end=*self.row_release.get_or_insert(now+ORDER_ROW_EXIT);
                if now>=end{self.preview_shipment=None;self.row_release=None;ctx.request_repaint();}
                else{ctx.request_repaint_after(ORDER_ROW_EXIT);}
            }
        }
    }
    /// Hover only affects the visible projection. Committed selection
    /// and its unsaved edit ownership remain unchanged.
    fn update_pending_order_hover(
        &mut self,incoming:Option<PendingTarget>,committed:Option<&PendingTarget>,
        ctx:&egui::Context
    ){
        self.update_pending_order_hover_at(incoming,committed,ctx,Instant::now());
    }
    // The injected clock verifies the separate card and recipient deadlines.
    fn update_pending_order_hover_at(
        &mut self,incoming:Option<PendingTarget>,committed:Option<&PendingTarget>,
        ctx:&egui::Context,now:Instant
    ){
        if let Some(candidate)=incoming{
            self.pending_release=None;
            if candidate.recipient_id.is_none() &&
                committed.is_some_and(|current|
                    current.order_id==candidate.order_id){
                // The selected ORDER HEADER must not replace its recipient.
                // The selected RECIPIENT ROW is different: hovering it must
                // still emit the transient source/detail highlight, without
                // committing any selection or changing the orange row state.
                self.pending_order_hover=None;
                if self.pending_visible.take().is_some(){ctx.request_repaint();}
                return;
            }
            if self.pending_visible.as_ref()==Some(&candidate){
                self.pending_order_hover=None;
                return;
            }
            if candidate.recipient_id.is_none() && self.pending_visible.as_ref()
                .is_some_and(|visible|visible.order_id==candidate.order_id){
                // Returning to this overlay's title likewise must not collapse it.
                self.pending_visible=Some(candidate);
                self.pending_order_hover=None;
                ctx.request_repaint();
                return;
            }
            // Clear stale row highlighting immediately, but keep the same
            // uncommitted card open while its new row waits out the entry delay.
            // Removing the order too would unmount the very row being hovered.
            if let Some(visible)=self.pending_visible.as_ref(){
                let keep_order=visible.order_id==candidate.order_id && candidate.recipient_id.is_some()
                    && !committed.is_some_and(|current|current.order_id==candidate.order_id);
                let next=keep_order.then(||PendingTarget::order(&visible.order_id));
                if self.pending_visible!=next{
                    self.pending_visible=next;
                    ctx.request_repaint();
                }
            }
            let delay=if candidate.recipient_id.is_some(){DRAFT_RECIPIENT_HOVER}
                else{PENDING_ORDER_HOVER_ENTER};
            match &self.pending_order_hover{
                Some((pending,at)) if pending==&candidate &&
                    now.duration_since(*at)>=delay=>{
                    self.pending_visible=Some(candidate);
                    self.pending_order_hover=None;
                    ctx.request_repaint();
                }
                Some((pending,at)) if pending==&candidate=>{
                    ctx.request_repaint_after(delay.saturating_sub(now.duration_since(*at)));
                }
                _=>{
                    self.pending_order_hover=Some((candidate,now));
                    ctx.request_repaint_after(delay);
                }
            }
        }else{
            self.pending_order_hover=None;
            if let Some(visible)=self.pending_visible.as_ref(){
                let row_only=visible.recipient_id.is_some() &&
                    committed.is_some_and(|current|current.order_id==visible.order_id);
                let delay=if row_only{DRAFT_RECIPIENT_HOVER}else{PENDING_ORDER_HOVER_EXIT};
                let until=*self.pending_release.get_or_insert(now+delay);
                if now>=until{
                    self.pending_visible=None;
                    self.pending_release=None;
                    ctx.request_repaint();
                }else{
                    ctx.request_repaint_after(until-now);
                }
            }
        }
    }

    /// Titles and stage buttons share the same overlay lifecycle, but
    /// only a stage trigger may activate one-touch guidance.
    fn update_hover(&mut self,incoming:Option<PreviewTrigger>,ctx:&egui::Context){
        self.update_hover_at(incoming,ctx,Instant::now());
    }
    fn update_hover_at(&mut self,incoming:Option<PreviewTrigger>,ctx:&egui::Context,now:Instant){
        let over_overlay=self.preview_rect
            .zip(ctx.input(|i|i.pointer.hover_pos()))
            .is_some_and(|(rect,pointer)|rect.contains(pointer));
        let incoming=incoming.or_else(||over_overlay.then(||self.preview_active.clone()).flatten());
        let still_owned=self.preview_active.as_ref().zip(incoming.as_ref())
            .is_some_and(|(active,target)|active.same_card(target));
        if still_owned{
            self.preview_leave=None;
        }else if self.preview_active.is_some(){
            // Other cards cannot keep the departed card open while their
            // own preview waits for a continuous hover.
            let until=*self.preview_leave.get_or_insert(now+HOVER_EXIT);
            if now>=until{
                self.preview_active=None;
                self.preview_leave=None;
                self.preview_rect=None;
                self.preview_shipment=None;
                self.row_pending=None;
                self.row_release=None;
                ctx.request_repaint();
            }else{
                ctx.request_repaint_after(until-now);
            }
        }
        if let Some(group)=incoming{
            if self.preview_active.as_ref()==Some(&group){
                self.preview_pending=None;
                return;
            }
            match &self.preview_pending {
                Some((pending,at)) if pending==&group &&
                    now.duration_since(*at)>=HOVER_ENTER=>{
                        self.preview_active=Some(group);
                        self.preview_pending=None;
                        self.preview_leave=None;
                        self.preview_shipment=None;
                        ctx.request_repaint();
                }
                Some((pending,at)) if pending==&group=>{
                    ctx.request_repaint_after(HOVER_ENTER.saturating_sub(now.duration_since(*at)));
                }
                _=>{
                    self.preview_pending=Some((group,now));
                    ctx.request_repaint_after(HOVER_ENTER);
                }
            }
        }else{
            self.preview_pending=None;
        }
    }
}
// An eligible collapsed pending card reserves its title hover for the
// recipient-list preview. The foreground clone restores the full-title
// overflow tooltip after expansion; selected/blocked cards retain it.
fn pending_title_tooltip_allowed(previews_allowed:bool,selected:bool,open:bool,in_preview:bool)->bool{
    !previews_allowed||selected||open||in_preview
}
fn stage_name(step:usize,notice:bool,stage4_action:Option<&str>)->&'static str{
    if notice && step>=2 {"계좌 재안내 완료"}
    else if step==4 {"처리완료"}
    else if step==3 && stage4_action==Some("POSTPAID"){"후불 출고 승인"}
    else if step==3 && stage4_action==Some("EXTERNAL"){"외부 결제 확인 완료"}
    else {["주문 확인 완료","운임 적용","계좌 안내 완료","입금 확인 완료"]
        [step.min(3)]}
}
/// Like order-history detail, keep each product independently visible.
#[cfg(test)]
fn shipment_line(
    ui:&mut Ui,name:&str,products:&[String],chosen:bool,previewed:bool
)->egui::Response{
    shipment_line_with_freight(ui,name,products,chosen,previewed,None,false)
}
fn shipment_line_with_freight(
    ui:&mut Ui,name:&str,products:&[String],chosen:bool,previewed:bool,freight:Option<&str>,freight_emphasis:bool
)->egui::Response{
    crate::composite_workflow::workflow_shipment_row(
        ui,name,products,
        chosen,previewed,freight,freight_emphasis
    )
}

fn row(
    ui:&mut Ui,ship:&ShipmentRow,chosen:bool,previewed:bool,freight_emphasis:bool
)->egui::Response{
    let name=if ship.recipient_name.is_empty(){
        "수취인 확인"
    }else{ship.recipient_name.as_str()};
    let freight={
        if ship.collect||ship.freight_exempt{
            crate::display_format::display_freight(None,ship.freight_exempt,ship.collect)
        }else{
        let values=crate::workflow_board::freight_origins(&ship.recipient).into_iter()
            .filter_map(|origin|ship.display_charges.get(origin))
            .map(|amount|crate::display_format::display_freight(*amount,false,false)).collect::<Vec<_>>();
        if values.is_empty(){"—".to_owned()}else{values.join(" / ")}
        }
    };
    shipment_line_with_freight(ui,name,&ship.products,chosen,previewed,Some(&freight),freight_emphasis)
}
fn group_frame(
    ui:&mut Ui,group:&GroupRow,selected:Option<&Selection>,
    open:bool,in_preview:bool,previewed_id:Option<&str>,writable:bool,stage_ready:bool,
    freight_stage_group:Option<&str>,linked_selection:Option<(&str,&str)>,
    trigger:&mut Option<PreviewTrigger>,hovered_row:&mut Option<String>,stage_emphasis:bool,
    previews_allowed:bool
)->Option<Event>{
    let mut event=None;
    let active=selected.is_some_and(|s|s.group_id==group.id);
    let card=crate::card::workflow_group_card(ui,active && !in_preview,in_preview,
        Some(("confirmed",&group.id)),|ui|{
        let (top,summary,bottom)=crate::composite_workflow::workflow_compact_rows(ui);
        use crate::composite_workflow::BundleAction;
        let can_undo=writable && (group.step>0 || group.shipments.iter().any(|s|s.recipient["_undoAvailable"]==true))
            && !group.transferred;
        let btn=crate::composite_workflow::workflow_header(
            ui,top,&group.id,&group.dealer_name,open || in_preview,in_preview,
            writable && !group.transferred,false,
            pending_title_tooltip_allowed(previews_allowed,active,open,in_preview)
        );
        if !active && btn.title.hovered(){
            *trigger=Some(PreviewTrigger::ConfirmedTitle(group.id.clone()));
        }
        event=btn.action.map(|action|match action{
            BundleAction::Manage=>Event::ManageGroup(group.id.clone()),
            BundleAction::Delete=>Event::DeleteGroup(group.id.clone()),
        });
        let vat=crate::workflow_board::shipment_vat_label(&group.shipments);
        crate::composite_workflow::workflow_summary(ui,summary,&group.id,group.shipments.len(),
            group.total,(vat!="부가세 별도").then_some(vat),in_preview,stage_emphasis && group.step>=3);
        let (advance_clicked,stage_hovered,undo_clicked)=crate::composite_workflow::workflow_action_line(
            ui,bottom,&group.id,Some(group.stage_validity),
            Some(if group.is_direct_shipment() && group.step>=2{"처리완료"}
                else{stage_name(group.step,group.needs_notice,group.shipments.first()
                    .and_then(|ship|ship.recipient["_stage4Action"].as_str()))}),
            stage_ready && (writable || freight_stage_group==Some(group.id.as_str())) &&
                !group.transferred,can_undo,in_preview
        );
        if advance_clicked{event=Some(Event::AdvanceGroup(group.id.clone()));}
        if undo_clicked{event=Some(Event::UndoGroup(group.id.clone()));}
        if stage_hovered{
            *trigger=Some(PreviewTrigger::ConfirmedStage(group.id.clone()));
        }
        crate::ui_effects::disclosure_body(ui,
            workflow_widget_id("workflow-group-disclosure",&group.id,false),open||in_preview,in_preview,|ui|{
            crate::composite_workflow::workflow_details(ui,|ui|{
            for ship in &group.shipments{
                // Orange means committed selection ONLY on the base card.
                // Blue means the temporarily hovered row ONLY in the clone.
                let chosen=!in_preview && selected.is_some_and(|s|s.shipment_id==ship.id);
                let previewed=(!chosen && linked_selection
                    ==Some((ship.order_id.as_str(),ship.recipient_id.as_str()))) ||
                    (in_preview && previewed_id==Some(ship.id.as_str()));
                let label=row(ui,ship,chosen,previewed,stage_emphasis && group.step==1);
                let response=crate::composite_workflow::workflow_shipment_hit(
                    ui,&label,WorkflowShipmentTarget::Confirmed{shipment_id:ship.id.as_str(),in_preview},
                    open||in_preview,chosen,previewed
                );
                if in_preview && response.hovered(){
                    *hovered_row=Some(ship.id.clone());
                }
                if (open||in_preview)&&response.clicked(){
                    event=Some(Event::SelectShipment(Selection{
                        group_id:group.id.clone(),order_id:ship.order_id.clone(),
                        shipment_id:ship.id.clone()
                    }));
                }
            }
            });
        });
    });
    if event.is_none() && crate::composite_workflow::workflow_card_background_clicked(
        &card.response,&group.id,in_preview
    ){
        event=if active{Some(Event::ToggleGroup(group.id.clone()))}
            else{group.shipments.first().map(|first|Event::SelectShipment(Selection{
                group_id:group.id.clone(),order_id:first.order_id.clone(),shipment_id:first.id.clone()
            }))};
    }
    event
}
/// A selected client ID is the source of truth. The automatic-match
/// projection may be cleared after a MANUAL native client change, so never
/// derive the card title solely from client_match.name. Name lookup is a
/// transient read-only directory projection and never affects billing.
fn pending_dealer_title<'a>(
    draft:&'a WorkingReception,names:&'a HashMap<String,String>,
    active_selection:Option<(&str,&'a str)>
)->&'a str{
    if draft.order_type=="RETAIL"{return "직접발송";}
    let Some(client_id)=draft.client_id.as_deref() else{
        return "미확인 거래처";
    };
    // For the active order prefer its already verified Rust analysis, which
    // is the same selected name rendered in the source document band.
    let verified_active=active_selection.and_then(|(id,name)|
        (id==client_id && !name.trim().is_empty()).then_some(name)
    );
    verified_active
        .or_else(||names.get(client_id).map(String::as_str))
        .or_else(||draft.client_match.as_ref().and_then(|matched|{
            (draft.analysis_raw.as_deref()==Some(draft.raw.as_str()) &&
                matched.get("clientId").and_then(serde_json::Value::as_str)
                    ==Some(client_id))
                .then(||matched.get("name").and_then(serde_json::Value::as_str))
                .flatten()
        }))
        .filter(|name|!name.trim().is_empty())
        .unwrap_or("거래처 이름 확인 필요")
}

/// A selected dealer is not enough to approve an order. The quote must belong
/// to this exact source/client and include the native quote structures. The
/// first stage does not require freight settlement; that is a later step.
fn pending_quote_ready(draft:&WorkingReception)->bool{
    let Some(client_id)=draft.client_id.as_deref()
        .filter(|id|draft.order_type=="RETAIL" || !id.trim().is_empty()) else{return false;};
    let source_ready=if draft.raw.trim().is_empty(){
        draft.manual_model.as_ref().is_some_and(|model|
            model.get("mode").and_then(serde_json::Value::as_str)==Some("DIRECT") &&
            model.get("sourceRaw").and_then(serde_json::Value::as_str)==Some("")
        )
    }else{
        draft.analysis_raw.as_deref()==Some(draft.raw.as_str()) &&
            draft.analysis_evidence.is_some()
    };
    let Some(quote)=draft.pricing_preview.as_ref() else{return false;};
    source_ready &&
        quote.get("orderId").and_then(serde_json::Value::as_str)==Some(draft.id.as_str()) &&
        quote.get("sourceRaw").and_then(serde_json::Value::as_str)==Some(draft.raw.as_str()) &&
        quote.get("orderType").and_then(serde_json::Value::as_str)==Some(draft.order_type.as_str()) &&
        quote.get("clientId").and_then(serde_json::Value::as_str)==Some(client_id) &&
        quote.get("authorityRevision").and_then(serde_json::Value::as_u64).is_some() &&
        quote.get("linePrices").and_then(serde_json::Value::as_array).is_some() &&
        quote.get("freightLines").and_then(serde_json::Value::as_array).is_some() &&
        quote.get("pendingRecipients").and_then(serde_json::Value::as_array).is_some()
}

/// Both pending read-only panes and workflow rows resolve recipient hover
/// from the same order-scoped link, never from matching display names.
pub fn visible_pending_recipient<'a>(
    order_id:&str,preview:Option<&'a PendingTarget>,
    linked_selection:Option<(&'a str,&'a str)>
)->Option<&'a str>{
    linked_selection.and_then(|(source_order,id)|
        (source_order==order_id).then_some(id)
    ).or_else(||preview.filter(|target|target.order_id==order_id)
        .and_then(|target|target.recipient_id.as_deref()))
}

/// Render the stable action label independently of calculation readiness.
fn pending_button_text(has_client:bool,retail:bool)->Option<&'static str>{
    if retail || has_client{Some("주문 확인 완료")}
    else{Some("거래처 확인")}
}

/// The total and VAT caption must both describe the same native priced order.
pub(crate) fn quote_vat_label(quote:Option<&serde_json::Value>)->Option<&'static str>{
    let quote=quote?;
    match quote["vatCoverage"].as_str(){
        Some("ALL")=>Some("부가세 포함"),
        Some("MIXED")=>Some("부가세 일부 포함"),
        Some("NONE")=>Some("부가세 별도"),
        // Older cached quotes may still have a positive VAT component; do
        // not present an absent or zero component as a decision to exclude it.
        _ if quote["vatAmount"].as_i64().is_some_and(|amount|amount>0)=>Some("부가세 포함"),
        _=>None,
    }
}

pub(crate) fn pending_recipients(draft:&WorkingReception)->&[serde_json::Value]{
    // A corrected/manual working receipt is the active view. The first
    // OCR recognition remains immutable audit evidence, not the display
    // source for recipient IDs or product quantities.
    if draft.raw.trim().is_empty() &&
        draft.manual_model.as_ref().is_some_and(|model|
            model.get("mode").and_then(serde_json::Value::as_str)==Some("DIRECT")
        ){
        draft.manual_model.as_ref()
            .and_then(|model|model.pointer("/model/rows"))
            .and_then(|value|value.as_array())
            .map(Vec::as_slice).unwrap_or(&[])
    }else if draft.analysis_raw.as_deref()==Some(draft.raw.as_str()){
        draft.manual_model.as_ref()
            .and_then(|model|model.pointer("/model/rows"))
            .and_then(|value|value.as_array())
            .or_else(||draft.analysis_view.as_ref()
                .and_then(|view|view.pointer("/recognition/recipients"))
                .and_then(|value|value.as_array()))
            .or_else(||draft.analysis_evidence.as_ref()
                .and_then(|value|value.get("recipients"))
                .and_then(|value|value.as_array()))
            .map(Vec::as_slice).unwrap_or(&[])
    }else{&[]}
}

fn pending_frame(
    ui:&mut Ui,draft:&WorkingReception,selected:bool,open:bool,in_preview:bool,
    writable:bool,dealer_name:&str,committed_recipient:Option<&str>,
    preview:Option<&PendingTarget>,linked_selection:Option<(&str,&str)>,
    hovered_pending:&mut Option<PendingTarget>,stage_trigger:&mut Option<PreviewTrigger>,
    previews_allowed:bool
)->Option<Event>{
    let mut event=None;
    let card=crate::card::workflow_group_card(ui,selected && !in_preview,in_preview,
        Some(("pending",&draft.id)),|ui|{
        let (top,summary,bottom)=crate::composite_workflow::workflow_compact_rows(ui);
        let has_client=draft.order_type=="RETAIL" || draft.client_id.as_deref()
            .is_some_and(|id|!id.trim().is_empty());
        let header=crate::composite_workflow::workflow_header(
            ui,top,&draft.id,dealer_name,open,in_preview,true,true,
            pending_title_tooltip_allowed(previews_allowed,selected,open,in_preview)
        );
        event=match header.action{
            Some(crate::composite_workflow::BundleAction::Manage)=>Some(Event::ManagePending(draft.id.clone())),
            Some(crate::composite_workflow::BundleAction::Delete)=>Some(Event::DeletePending(draft.id.clone())),
            _=>None,
        };
        if header.title.hovered() {
            *hovered_pending=Some(PendingTarget::order(&draft.id));
        }
        let recipients=pending_recipients(draft);
        let quote_ready=pending_quote_ready(draft);
        let quote=draft.pricing_preview.as_ref();
        let total=if quote_ready{
            quote.and_then(|value|value.get("total"))
                .and_then(serde_json::Value::as_i64)
        }else{None};
        let retail=draft.order_type=="RETAIL";
        let button_text=pending_button_text(has_client,retail);
        let vat=quote_vat_label(quote.filter(|_|quote_ready))
            .filter(|label|*label!="부가세 별도");
        // A valid selected-client quote exposes the explicit first stage even
        // when freight/total is pending. Rust blocks only the issues assigned
        // to this stage; freight and payment remain later workflow steps.
        crate::composite_workflow::workflow_summary(ui,summary,&draft.id,recipients.len(),total,vat,in_preview,false);
        let (confirm_clicked,stage_hovered,_)=crate::composite_workflow::workflow_action_line(
            ui,bottom,&draft.id,has_client.then_some([false;4]),button_text,quote_ready && writable,false,in_preview
        );
        if stage_hovered && quote_ready{
            *stage_trigger=Some(PreviewTrigger::PendingStage(draft.id.clone()));
            *hovered_pending=Some(PendingTarget::order(&draft.id));
        }
        if confirm_clicked{
            event=Some(Event::ConfirmDraft(draft.id.clone()));
        }
        crate::ui_effects::disclosure_body(ui,
            workflow_widget_id("workflow-pending-disclosure",&draft.id,false),open,in_preview,|ui|{
            crate::composite_workflow::workflow_details(ui,|ui|{
            if recipients.is_empty(){
                // Clipboard intake saves the source before asynchronous analysis.
                // The card and its hover clone only show status or structured results.
                let status=if draft.raw.trim().is_empty(){
                    "발주서를 입력해 주세요"
                }else if draft.analysis_raw.as_deref()==Some(draft.raw.as_str()) &&
                    draft.analysis_evidence.is_some(){
                    "분석된 수취인이 없습니다"
                }else{
                    "분석 결과 대기"
                };
                let response=crate::composite_workflow::workflow_shipment_row(
                    ui,"수취인 확인",&[status.to_owned()],
                    false,false,None,false
                );
                let action=crate::composite_workflow::workflow_shipment_hit(
                    ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index:0usize,in_preview},
                    open,false,false
                );
                if open&&action.hovered() {
                    *hovered_pending=Some(PendingTarget::order(&draft.id));
                }
                if open&&action.clicked(){
                    event=Some(Event::SelectPending(draft.id.clone()));
                }
            }else{
                for (index,recipient) in recipients.iter().enumerate(){
                    let name=recipient.get("name").and_then(|v|v.as_str())
                        .filter(|s|!s.is_empty()).unwrap_or("수취인 확인");
                    let products=recipient.get("items").and_then(|items|items.as_array())
                        .into_iter().flatten().map(crate::workflow_board::product_label)
                        .collect::<Vec<_>>();
                    let recipient_id=crate::gateway::rules::scope_reception_edit_ids(
                        &draft.id,recipient.get("id")
                            .and_then(|value|value.as_str()).unwrap_or(""),None).0;
                    let recipient_id=recipient_id.as_str();
                    let chosen=selected && !recipient_id.is_empty() &&
                        committed_recipient==Some(recipient_id);
                    let displayed=visible_pending_recipient(
                        &draft.id,preview,linked_selection
                    );
                    let previewed=displayed==Some(recipient_id)
                        && !recipient_id.is_empty() && !chosen;
                    let direct=quote_ready&&quote.and_then(|q|crate::quoted_freight_line(q,recipient_id,recipient["dispatchOrigin"].as_str()))
                        .is_some_and(|line|line["fulfillmentMethod"]=="DIRECT_HANDOVER");
                    let freight=if !direct&&recipient["freightCode"].as_str()==Some("020"){
                        "착불".to_owned()
                    }else if quote_ready{
                        let values=crate::workflow_board::freight_origins(recipient).into_iter().filter_map(|origin|
                            quote.and_then(|q|crate::quoted_freight_line(q,recipient_id,Some(origin)))
                                .map(|line|crate::display_format::display_freight(
                                    line.get("billableCharge").unwrap_or(&line["appliedCharge"]).as_i64(),
                                    matches!(line["billingReason"].as_str(),Some("EXEMPT"|"DIRECT_EXEMPT")),false)))
                            .collect::<Vec<_>>();
                        if values.is_empty(){"—".to_owned()}
                        else if values.iter().all(|v|v=="면제"){"면제".to_owned()}
                        else{values.join(" / ")}
                    }else{"—".to_owned()};
                    let response=shipment_line_with_freight(ui,name,&products,chosen,previewed,Some(&freight),false);
                    let action=crate::composite_workflow::workflow_shipment_hit(
                        ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index,in_preview},
                        open,chosen,previewed
                    );
                    if open&&action.hovered(){
                        *hovered_pending=Some(
                            PendingTarget::recipient(&draft.id,recipient_id)
                        );
                    }
                    if open&&action.clicked(){
                        event=Some(Event::SelectPendingRecipient(
                            PendingTarget::recipient(&draft.id,recipient_id)
                        ));
                    }
                }
            }
            });
        });
    });
    if event.is_none() && crate::composite_workflow::workflow_card_background_clicked(
        &card.response,&draft.id,in_preview
    ){
        event=Some(if selected{Event::TogglePending}else{Event::SelectPending(draft.id.clone())});
    }
    event
}
/// Render once in the existing fixed pane. The floating expansion uses an egui
/// foreground Area anchored to the card; it DOES NOT resize/reorder other cards.
fn compact_card_visible(top:f32,clip:Rect)->bool{
    // Keep one card of overscan on both sides of the viewport.
    let overscan=crate::composite_workflow::compact_card_height()+theme::WORKFLOW_CARD_GAP;
    top+crate::composite_workflow::compact_card_height()>=clip.top()-overscan && top<=clip.bottom()+overscan
}
fn reserve_compact_card(ui:&mut Ui){
    // Reserve the exact same width and height as workflow_card's compact
    // frame. No buttons, text shaping, recipient projection or hover tests.
    ui.shared_allocate_space(Vec2::new(ui.available_width(),crate::composite_workflow::compact_card_height()));
    ui.add_space(theme::WORKFLOW_CARD_GAP);
}

/// Keep confirmed backend tie order and append working drafts in their saved
/// array order (new working receipts are pushed onto that array).
fn ordinary_card_order<'a>(
    confirmed:impl IntoIterator<Item=(&'a str,&'a str)>,
    pending:impl IntoIterator<Item=&'a str>,
)->Vec<String>{
    let mut confirmed=confirmed.into_iter().collect::<Vec<_>>();
    confirmed.sort_by(|a,b|a.1.cmp(b.1));
    confirmed.into_iter().map(|(id,_)|id.to_owned())
        .chain(pending.into_iter().map(|id|format!("group:{id}"))).collect()
}

/// Keep the relative order of already-visible cards. Insert new keys at
/// their ordinary neighbors without moving the slot of a confirmed draft.
fn sync_card_order(order:&mut Vec<String>,normal:&[String]){
    if order.as_slice()==normal{return;}
    let valid:HashSet<&str>=normal.iter().map(String::as_str).collect();
    order.retain(|id|valid.contains(id.as_str()));
    let mut known:HashSet<String>=order.iter().cloned().collect();
    for (i,key) in normal.iter().enumerate(){
        if !known.insert(key.clone()){continue;}
        let next=normal[i+1..].iter().find_map(|id|order.iter().position(|s|s==id));
        order.insert(next.unwrap_or(order.len()),key.clone());
    }
}

fn preview_surface_contains(rect:Rect,clip:Rect,pointer:Option<Pos2>)->bool{
    let visible=rect.intersect(clip);
    visible.is_positive() && pointer.is_some_and(|pos|visible.contains(pos))
}

pub fn show(
    ui:&mut Ui,
    snapshot:Option<&BoardSnapshot>,
    drafts:&[WorkingReception],active_id:Option<&str>,
    client_names:&HashMap<String,String>,
    active_selected_client:Option<(&str,&str)>,
    state:&mut BoardUi,writable:bool,freight_stage_group:Option<&str>,
    allow_pending_hover_switch:bool,
    active_recipient_id:Option<&str>,linked_selection:Option<(&str,&str)>
)->Option<Event>{
    let stage_time=Instant::now();
    // Prevent implicit vertical item spacing from doubling the explicit
    // WORKFLOW_CARD_GAP between order bundles. This is scoped to the list
    // inside its own ScrollArea; workflow_card restores internal spacing.
    crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::ExplicitVertical);
    let previews_allowed=allow_pending_hover_switch
        && crate::overlay::background_preview_allowed(ui.ctx());
    if !previews_allowed{state.stop_preview();}
    let mut event=None;
    let mut trigger=None;
    let mut hovered_pending=None;
    let mut overlay=None;
    let mut pending_overlay=None;
    let selected=state.selection.clone();
    let current=selected.as_ref();
    let groups:HashMap<&str,&GroupRow>=snapshot.into_iter()
        .flat_map(|b|b.groups.iter()).map(|g|(g.id.as_str(),g)).collect();
    let confirmed:HashSet<&str>=groups.values().flat_map(|g|g.shipments.iter())
        .map(|s|s.order_id.as_str()).collect();
    let pending:HashMap<String,&WorkingReception>=drafts.iter()
        .filter(|d|!confirmed.contains(d.id.as_str()))
        .map(|d|(format!("group:{}",d.id),d)).collect();
    let normal=ordinary_card_order(
        snapshot.into_iter().flat_map(|b|b.groups.iter())
            .map(|g|(g.id.as_str(),g.created_at.as_str())),
        drafts.iter().filter(|d|!confirmed.contains(d.id.as_str())).map(|d|d.id.as_str()),
    );
    if state.normal_order!=normal{
        sync_card_order(&mut state.card_order,&normal);
        state.normal_order=normal;
    }
    let card_order=state.card_order.clone();
    for slot in &card_order{
        if let Some(&group)=groups.get(slot.as_str()){
            let selected=current.is_some_and(|s|s.group_id==group.id);
            let open=selected && state.folded.as_deref()!=Some(group.id.as_str());
            let width=ui.available_width();
            let pos=ui.cursor().min;
            // Expanded and hover-owned cards must retain their full geometry
            // and overlay anchor, even when scrolling past the viewport.
            if !open && state.active_preview()!=Some(group.id.as_str()) &&
                !compact_card_visible(pos.y,ui.clip_rect()){
                reserve_compact_card(ui);
                continue;
            }
            let mut ignored_row=None;
            if let Some(value)=group_frame(ui,group,current,open,false,None,
                writable,state.stage_ready_at(&group.id,stage_time),freight_stage_group,linked_selection,&mut trigger,&mut ignored_row,
                state.active_stage_preview()==Some(group.id.as_str()),previews_allowed){
                match value{
                    Event::ToggleGroup(id)=>{
                        state.folded=if open{Some(id)}else{None};
                        ui.ctx().request_repaint();
                    }
                    other=>event=Some(other),
                }
            }
            if state.active_preview()==Some(group.id.as_str()) && !open{
                overlay=Some((group,pos,width));
            }
            ui.add_space(theme::WORKFLOW_CARD_GAP);
            continue;
        }
        let Some(&draft)=pending.get(slot)else{continue;};
        let selected=state.selection.is_none() && active_id==Some(draft.id.as_str());
        let key=format!("pending:{}",draft.id);
        let open=selected && state.folded.as_deref()!=Some(key.as_str());
        let preview_owned=previews_allowed && !selected &&
            state.pending_visible.as_ref().is_some_and(|target|target.order_id==draft.id);
        if !open && !preview_owned && !compact_card_visible(ui.cursor().min.y,ui.clip_rect()){
            reserve_compact_card(ui);
            continue;
        }
        let name=pending_dealer_title(
            draft,client_names,
            if selected{active_selected_client}else{None}
        );
        if preview_owned{
            pending_overlay=Some((draft,name,ui.cursor().min,
                ui.available_width()));
        }
        if let Some(value)=pending_frame(
            ui,draft,selected,open,false,writable && state.stage_ready_at(&format!("group:{}",draft.id),stage_time),name,
            if selected{active_recipient_id}else{None},
            state.pending_visible.as_ref(),
            linked_selection,
            &mut hovered_pending,&mut trigger,previews_allowed
        ){
            match value{
                Event::TogglePending=>{
                    state.folded=if open{Some(key)}else{None};
                    ui.ctx().request_repaint();
                }
                other=>event=Some(other),
            }
        }
        ui.add_space(theme::WORKFLOW_CARD_GAP);
    }
    // The pending foreground clone uses the same card geometry without
    // changing list height. Every interactive ID differs from its base card.
    if let Some((draft,name,pos,width))=pending_overlay{
        let pane_clip=ui.clip_rect();
        let mut overlay_event=None;
        let mut overlay_hover=None;
        let mut overlay_trigger=None;
        let area=crate::overlay::area(Id::new(("pending-card-overlay",draft.id.clone())),crate::overlay::AreaRole::Preview)
            .fixed_pos(Pos2::new(pos.x,pos.y))
            .movable(false);
        let response=area.show(ui.ctx(),|overlay_ui|{
            overlay_ui.use_owner_pane_clip(pane_clip);
            overlay_ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,width);
            overlay_event=pending_frame(
                overlay_ui,draft,false,true,true,writable && state.stage_ready_at(&format!("group:{}",draft.id),stage_time),name,None,
                state.pending_visible.as_ref(),linked_selection,&mut overlay_hover,&mut overlay_trigger,previews_allowed
            );
        });
        if overlay_hover.is_some() || crate::composite_workflow::workflow_menu_open(ui.ctx(),&draft.id,true)
            || preview_surface_contains(response.response.rect,pane_clip,ui.ctx().input(|i|i.pointer.hover_pos())){
            // The foreground belongs to this order, including gaps between
            // rows. Do not let triggers from covered base cards steal it.
            hovered_pending=overlay_hover.or_else(||state.pending_visible.clone());
            trigger=overlay_trigger;
        }
        if let Some(value)=overlay_event{event=Some(value);}
    }
    // Hover changes display only. Only actual clicks emit SelectPending.
    if previews_allowed && event.is_none(){
        let committed=if state.selection.is_none(){
            active_id.map(|id|PendingTarget{
                order_id:id.to_owned(),
                recipient_id:active_recipient_id.map(str::to_owned)
            })
        }else{None};
        state.update_pending_order_hover(hovered_pending,committed.as_ref(),ui.ctx());
    }else{
        state.pending_order_hover=None;
        state.pending_visible=None;
        state.pending_release=None;
    }
    if let Some((group,pos,width))=overlay{
        let pane_clip=ui.clip_rect();
        let mut overlay_event=None;
        let mut hovered_row=None;
        let mut overlay_trigger=None;
        let area=crate::overlay::area(Id::new(("workflow-card-overlay",group.id.clone())),crate::overlay::AreaRole::Preview)
            .fixed_pos(Pos2::new(pos.x,pos.y))
            .movable(false);
        let response=area.show(ui.ctx(),|ui|{
            // The temporary card can grow downward, but must not bleed
            // over the source/details panes or the app header.
            ui.use_owner_pane_clip(pane_clip);
            ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,width);
            overlay_event=group_frame(
                ui,group,current,true,true,state.preview_shipment.as_deref(),
                writable,state.stage_ready_at(&group.id,stage_time),freight_stage_group,linked_selection,&mut overlay_trigger,&mut hovered_row,
                state.active_stage_preview()==Some(group.id.as_str()),previews_allowed
            );
        });
        state.preview_rect=Some(response.response.rect.intersect(pane_clip));
        if overlay_trigger.is_some() || hovered_row.is_some()
            || crate::composite_workflow::workflow_menu_open(ui.ctx(),&group.id,true)
            || preview_surface_contains(response.response.rect,pane_clip,ui.ctx().input(|i|i.pointer.hover_pos())){
            // An explicit title/stage action from this overlay can still
            // change mode; otherwise retain the current mode over its rows.
            trigger=overlay_trigger.or_else(||state.preview_active.clone());
        }
        state.update_row_hover(hovered_row,ui.ctx());
        if let Some(overlay_event)=overlay_event {
            if let Event::ToggleGroup(id)=overlay_event {
                state.folded=None;
                if let Some(first)=group.shipments.first(){
                    event=Some(Event::SelectShipment(Selection{
                        group_id:id,order_id:first.order_id.clone(),shipment_id:first.id.clone()
                    }));
                }
            }else {
                // The foreground card is fully usable: forwarding its
                // actions is safe because every widget ID includes
                // in_preview, avoiding cross-layer egui ID collisions.
                event=Some(overlay_event);
            }
        }
    }else{
        state.preview_rect=None;
        state.update_row_hover(None,ui.ctx());
    }
    if previews_allowed&&event.is_none(){state.update_hover(trigger,ui.ctx());}
    else{state.stop_preview();}
    state.pending_stage_target=state.active_pending_stage().map(PendingTarget::order);
    event
}

#[cfg(test)]
mod shipment_list_tests {
    use super::*;
    #[test]
    fn shipment_details_keep_quantities_right_aligned_and_freight_beside_recipient(){
        let ctx=egui::Context::default();
        crate::typography::install(&ctx);
        theme::install(&ctx);
        let mut sizes=Vec::new();
        let output=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(390.0);
                for (chosen,previewed) in [(false,false),(true,false),(false,true)]{
                    let response=shipment_line_with_freight(ui,"수취인", &[
                        "BD 709 × 4".into(),"BD Cart-10 × 2".into(),"BD Conductor × 1".into()
                    ],chosen,previewed,Some("10,000원"),false);
                    sizes.push(response.rect.size());
                }
            });
        });
        assert!(sizes.iter().all(|size|*size==sizes[0]));
        assert!(sizes[0].y>theme::ACTION_STANDARD_HEIGHT);
        let rects=|value:&str|output.shapes.iter().filter_map(|shape|match &shape.shape{
            egui::Shape::Text(t) if t.galley.text()==value=>
                Some(Rect::from_min_size(t.pos,t.galley.size())),
            _=>None
        }).collect::<Vec<_>>();
        let recipient=rects("수취인");
        let freight=rects("운임 10,000원");
        let product=rects("BD 709");
        let quantity_labels=["× 4","× 2","× 1"];
        let quantities=quantity_labels.map(rects);
        let mut rendered_quantities=0;
        for shape in &output.shapes{
            if let egui::Shape::Text(text)=&shape.shape{
                if !quantity_labels.contains(&text.galley.text()){continue;}
                rendered_quantities+=1;
                assert!(text.galley.job.sections.iter().all(|section|
                    section.format.font_id==egui::FontId::monospace(16.0)));
                let ink=text.galley.mesh_bounds.translate(text.pos.to_vec2());
                assert!(shape.clip_rect.expand(0.75).contains_rect(ink),
                    "quantity clipped: {ink:?} by {:?}",shape.clip_rect);
            }
        }
        assert_eq!(rendered_quantities,9);
        assert_eq!(recipient.len(),3);
        assert_eq!(freight.len(),3);
        assert_eq!(product.len(),3);
        for index in 0..3{
            assert!((recipient[index].center().y-freight[index].center().y).abs()<0.5);
            assert!(product[index].top()>recipient[index].bottom());
            for (qty,name) in quantities.iter().zip(["BD 709","BD Cart-10","BD Conductor"]){
                assert!((qty[index].right()-freight[index].right()).abs()<0.5);
                assert!(qty[index].left()-rects(name)[index].right()>=theme::SPACE_8,
                    "quantity and product name overlap");
            }
        }
    }
    #[test]
    fn workflow_stage_cooldown_ends_at_two_seconds_and_only_affects_the_same_order(){
        let now=Instant::now();
        let mut state=BoardUi::default();
        state.start_stage_cooldown_at("group:first".into(),now);
        let ready=|id,millis|state.stage_ready_at(id,now+Duration::from_millis(millis));
        assert!(!ready("group:first",0));
        assert!(!ready("group:first",1999));
        assert!(ready("group:first",2000));
        assert!(ready("group:second",0));
    }

    #[test]
    fn actual_workflow_card_rows_require_pointer_click_for_selection(){
        use crate::ui_test_support::{test_context,begin_component_geometry,finish_component_geometry};
        use serde_json::json;
        let group=GroupRow{
            id:"group-synthetic".into(),created_at:String::new(),dealer_name:"합성 거래처".into(),
            source_id:String::new(),source_number:None,dealer_id:String::new(),transferred:false,
            step:0,stage_validity:[false;4],needs_notice:false,total:Some(4_161_500),
            shipments:vec![ShipmentRow{
                id:"shipment-synthetic".into(),order_id:"order-synthetic".into(),recipient_id:"recipient-synthetic".into(),
                transferred:false,recipient_name:"합성 수취인".into(),completed_step:Some(0),paid:None,
                products:vec!["합성 상품 × 1".into()],source_raw:"합성 주문".into(),
                // Mixed line-level treatment can exist even for one shipment
                // whose recipient-level VAT flag is false.
                recipient:json!({"id":"recipient-synthetic","_vatCoverage":"MIXED","vatOverride":false}),
                remote:None,display_charges:HashMap::new(),
                freight_editing_blocked:false,freight_exempt:false,collect:false,shipment_count:1,order_total:None,
            }],
            automatic_text:None,copy_greeting:None,automatic_text_with_links:None,automatic_error:None,
            automatic_phase:None,automatic_signature:None,payment_copied:false,
            automatic_payment_issues:vec![],issues:vec![],
        };
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(800.0,650.0));
        // A locked stage is a real disabled control, even when there is a
        // freight edit that would normally leave the advance action available.
        for (in_preview,stage_ready,writable) in [
            (false,false,true),(true,false,true),(false,false,false),(false,true,true)
        ]{
            let ctx=test_context();
            let draw=|events|{
                let mut event=None;
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        event=group_frame(ui,&group,None,false,in_preview,None,writable,stage_ready,
                            Some(group.id.as_str()),None,&mut None,&mut None,false,true);
                    });
                });
                event
            };
            assert!(draw(vec![]).is_none());
            let stage=ctx.read_response(workflow_widget_id("workflow-stage-button",&group.id,in_preview)).unwrap();
            assert_eq!(stage.sense.senses_click(),stage_ready);
            let pos=stage.rect.center();
            let pointer=|pressed|egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE
            };
            assert!(draw(vec![egui::Event::PointerMoved(pos),pointer(true)]).is_none());
            let event=draw(vec![pointer(false)]);
            if stage_ready{
                assert!(matches!(event,Some(Event::AdvanceGroup(id)) if id==group.id));
            }else{
                assert!(event.is_none(),"disabled stage cannot dispatch or select the card");
            }
        }
        // Confirmed base/preview, pending analysis, analyzed recipient,
        // analysis pending in the hover clone, stale and zero-recipient results, empty.
        for case in 0..8{
            let ctx=test_context();
            crate::ui_effects::set_level(&ctx,crate::ui_effects::EffectLevel::Off);
            let mut draft=WorkingReception{
                id:"draft-synthetic".into(),raw:"합성 주문".into(),order_type:"AGENCY".into(),
                source_input_method:None,last_input_method:None,analysis_raw:None,
                analysis_evidence:None,analysis_view:None,client_match:None,chat_handle:None,chat_title:None,
                client_id:None,client_selection:None,business_id:None,sales_channel_id:None,
                pricing_preview:None,working_version:None,working_synced:false,manual_model:None,
                folder_image_key:None,edit_history:Vec::new(),
            };
            if case==3{
                draft.analysis_raw=Some(draft.raw.clone());
                draft.manual_model=Some(json!({"model":{"rows":[{"id":"recipient-synthetic","name":"합성 수취인","items":[]}]}}));
            }else if matches!(case,5|6){
                draft.analysis_raw=Some(if case==5{"이전 원문".to_owned()}else{draft.raw.clone()});
                draft.analysis_evidence=Some(json!({"recipients":[]}));
            }else if case==7{
                draft.raw.clear();
            }
            let draw=|events:Vec<egui::Event>|{
                let mut event=None;
                let mut hovered_pending=None;
                let mut hovered_row=None;
                begin_component_geometry();
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(390.0);
                        event=if case<2{
                            group_frame(ui,&group,None,true,case==1,None,true,true,None,None,
                                &mut None,&mut hovered_row,false,true)
                        }else{
                            pending_frame(ui,&draft,false,true,case==4,true,"합성 거래처",None,None,None,
                                &mut hovered_pending,&mut None,true)
                        };
                    });
                });
                if case<2{
                    let vat=crate::ui_test_support::painted_text_rects(&output,"부가세 일부 포함");
                    assert_eq!(vat.len(),1,"single mixed shipment must show its VAT label");
                    assert!(vat[0].1.expand(0.5).contains_rect(vat[0].0),"mixed VAT label clipped");
                }
                let expected=match case{
                    2|4|5=>Some("분석 결과 대기"),
                    3=>Some("합성 수취인"),
                    6=>Some("분석된 수취인이 없습니다"),
                    7=>Some("발주서를 입력해 주세요"),
                    _=>None,
                };
                if let Some(label)=expected{
                    use crate::ui_test_support::painted_text_rects;
                    assert!(!painted_text_rects(&output,label).is_empty(),"missing {label}: case {case}");
                    assert!(painted_text_rects(&output,"원문: 합성 주문").is_empty(),
                        "raw source leaked onto a card: case {case}");
                }
                let role=if case<2{"workflow shipment row"}else{"pending shipment row"};
                let samples=finish_component_geometry(screen);
                let card=samples.iter().find(|sample|sample.role=="workflow card").unwrap().rect;
                let rows=samples.iter().filter(|sample|sample.role==role).collect::<Vec<_>>();
                assert_eq!(rows.len(),1,"exactly one native shipment hit: case {case}");
                assert!(rows[0].rect.is_positive()&&rows[0].clip.expand(0.5).contains_rect(rows[0].rect),
                    "row must be fully reachable: case {case}");
                (event,rows[0].rect.center(),hovered_pending,hovered_row,card)
            };
            for _ in 0..4{assert!(draw(vec![]).0.is_none());}
            let (_,pos,_,_,card)=draw(vec![]);
            let (hover,_,pending,confirmed,_)=draw(vec![egui::Event::PointerMoved(pos)]);
            assert!(hover.is_none(),"hover cannot select: case {case}");
            if case==1{assert_eq!(confirmed.as_deref(),Some("shipment-synthetic"));}
            if case>=2 && case!=3{assert_eq!(pending,Some(PendingTarget::order(&draft.id)));}
            if case==3{
                let id=crate::gateway::rules::scope_reception_edit_ids(&draft.id,"recipient-synthetic",None).0;
                assert_eq!(pending,Some(PendingTarget::recipient(&draft.id,&id)));
            }
            let button=|pressed|egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE
            };
            assert!(draw(vec![button(true)]).0.is_none(),"pointer press alone cannot select");
            let (event,_,_,_,_)=draw(vec![button(false)]);
            match case{
                0|1=>assert!(matches!(event,Some(Event::SelectShipment(selection))
                    if selection.group_id==group.id&&selection.order_id=="order-synthetic"&&selection.shipment_id=="shipment-synthetic")),
                2|4..=7=>assert!(matches!(event,Some(Event::SelectPending(id)) if id==draft.id)),
                _=>{
                    let id=crate::gateway::rules::scope_reception_edit_ids(&draft.id,"recipient-synthetic",None).0;
                    assert!(matches!(event,Some(Event::SelectPendingRecipient(target))
                        if target==PendingTarget::recipient(&draft.id,&id)));
                }
            }
            assert!(draw(vec![]).0.is_none(),"selection must not repeat on the next frame");
            let id=if case<2{group.id.as_str()}else{draft.id.as_str()};
            let preview=case==1||case==4;
            let title=ctx.read_response(workflow_widget_id("workflow-header",id,preview)).unwrap().rect.center();
            let menu=ctx.read_response(workflow_widget_id("workflow-menu-button",id,preview)).unwrap().rect.center();
            let undo=ctx.read_response(workflow_widget_id("workflow-undo-button",id,preview)).unwrap().rect.center();
            for (pos,selects) in [
                (title,true),
                (egui::pos2(card.left()+18.0,card.top()+theme::WORKFLOW_TITLE_HEIGHT+12.0),true),
                (egui::pos2(card.right()-18.0,card.top()+theme::WORKFLOW_TITLE_HEIGHT+12.0),true),
                (egui::pos2(card.left()+1.0,card.center().y),true),
                (undo,false),
                (menu,false),
            ]{
                let mouse=|pressed|egui::Event::PointerButton{
                    pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE
                };
                assert!(draw(vec![egui::Event::PointerMoved(pos),mouse(true)]).0.is_none());
                let event=draw(vec![mouse(false)]).0;
                if selects && case<2{
                    assert!(matches!(event,Some(Event::SelectShipment(selection)) if selection.group_id==group.id),
                        "card click at {pos:?}, case {case}");
                }else if selects{
                    assert!(matches!(event,Some(Event::SelectPending(id)) if id==draft.id),
                        "card click at {pos:?}, case {case}");
                }else{
                    assert!(event.is_none(),"control must not select card at {pos:?}, case {case}");
                }
            }
        }
    }
    #[test]
    fn shipment_freight_highlight_has_even_padding_without_moving_the_row(){
        let ctx=crate::ui_test_support::test_context();
        let mut rows=Vec::new();
        let output=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(390.0);
                for emphasized in [false,true]{
                    let response=shipment_line_with_freight(
                        ui,"Recipient",&["Product".into()],false,false,Some("20,000\u{c6d0}"),emphasized);
                    rows.push(response.rect);
                }
            });
        });
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0].size(),rows[1].size());
        let freight=crate::ui_test_support::painted_text_rects(&output,"\u{c6b4}\u{c784} 20,000\u{c6d0}");
        assert_eq!(freight.len(),2);
        assert!(((freight[0].0.min-rows[0].min)-(freight[1].0.min-rows[1].min)).length()<=0.25);
        let outlines=output.shapes.iter().filter_map(|shape|match &shape.shape{
            egui::Shape::Rect(rect) if rect.stroke.color==theme::one_touch_palette().border
                && rect.stroke.width==theme::ONE_TOUCH_BORDER_WIDTH=>Some((rect.rect,shape.clip_rect)),
            _=>None
        }).collect::<Vec<_>>();
        assert_eq!(outlines.len(),1);
        let (frame,clip)=outlines[0];
        let ink=output.shapes.iter().filter_map(|paint|match &paint.shape{
            egui::Shape::Text(text) if text.galley.text()=="운임 20,000원"=>
                Some(text.galley.mesh_bounds.translate(text.pos.to_vec2())),
            _=>None,
        }).last().expect("highlighted freight glyph geometry");
        let tolerance=0.5/output.pixels_per_point;
        let upper=ink.top()-frame.top();
        let lower=frame.bottom()-ink.bottom();
        assert!((upper-lower).abs()<=tolerance,"unequal visible glyph padding: {upper} vs {lower}");
        assert!((upper-4.0).abs()<=tolerance,"highlight gap must be four points: {upper}");
        assert!(rows[1].contains_rect(frame));
        assert!(clip.contains_rect(frame));
    }

    #[test]
    fn plain_list_rows_keep_same_geometry_without_zebra_background(){
        let ctx=egui::Context::default();
        let mut measured=Vec::new();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(390.0);
                for (selected,preview) in [(false,false),(false,false),
                    (true,false),(false,true)]{
                    let response=shipment_line(
                        ui,"김준희",&["BD 709 / 블랙 × 4".into()],
                        selected,preview
                    );
                    measured.push(response.rect);
                }
            });
        });
        assert_eq!(measured.len(),4);
        for rect in &measured{
            assert_eq!(rect.width(),measured[0].width());
            assert_eq!(rect.height(),measured[0].height());
            assert!(rect.height()>=theme::ACTION_STANDARD_HEIGHT);
        }
        assert_eq!(theme::surface_palette(theme::SurfaceRole::WorkflowDetailRow,theme::VisualState::Normal).fill,theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill);
    }
}

#[cfg(test)]
mod pending_matching_tests {
    use super::*;

    #[test]
    fn pending_vat_label_uses_quote_coverage(){
        use serde_json::json;
        assert_eq!(pending_button_text(false,false),Some("거래처 확인"));
        assert_eq!(pending_button_text(true,false),Some("주문 확인 완료"));
        assert_eq!(pending_button_text(true,true),Some("주문 확인 완료"));
        assert_eq!(pending_button_text(false,true),Some("주문 확인 완료"));
        assert_eq!(quote_vat_label(None),None);
        assert_eq!(quote_vat_label(Some(&json!({"vatCoverage":"ALL","vatAmount":0}))),Some("부가세 포함"));
        assert_eq!(quote_vat_label(Some(&json!({"vatCoverage":"MIXED","vatAmount":7530}))),Some("부가세 일부 포함"));
        assert_eq!(quote_vat_label(Some(&json!({"vatCoverage":"NONE"}))),Some("부가세 별도"));
        assert_eq!(quote_vat_label(Some(&json!({"vatAmount":7530}))),Some("부가세 포함"));
        assert_eq!(quote_vat_label(Some(&json!({"vatAmount":0}))),None);
    }

    #[test]
    fn confirmed_payment_button_uses_native_action_and_reannounce_precedes_it(){
        assert_eq!(stage_name(3,false,Some("POSTPAID")),"후불 출고 승인");
        assert_eq!(stage_name(3,false,Some("EXTERNAL")),"외부 결제 확인 완료");
        assert_eq!(stage_name(3,false,None),"입금 확인 완료");
        assert_eq!(stage_name(3,true,Some("POSTPAID")),"계좌 재안내 완료");
        assert_eq!(stage_name(4,false,Some("POSTPAID")),"처리완료");
    }

    #[test]
    fn older_cards_come_first_and_new_or_promoted_receipts_keep_their_slots(){
        let older="2026-12-17T00:00:00Z";
        let later="2026-12-17T01:00:00Z";
        let loaded=[("group:later-a",later),("group:later-b",later),("group:older",older)];
        let mut order=Vec::new();
        sync_card_order(&mut order,&ordinary_card_order(loaded,["a","b"]));
        assert_eq!(order,vec!["group:older","group:later-a","group:later-b","group:a","group:b"]);
        let normal=ordinary_card_order(loaded,["a","b","new"]);
        sync_card_order(&mut order,&normal);
        assert_eq!(order.last().map(String::as_str),Some("group:new"));
        let promoted=ordinary_card_order(loaded.into_iter()
            .chain([("group:b","2026-12-17T02:00:00Z")]),["a","new"]);
        sync_card_order(&mut order,&promoted);
        assert_eq!(order,vec!["group:older","group:later-a","group:later-b","group:a","group:b","group:new"]);
    }

    #[test]
    fn confirmation_keeps_the_pending_card_slot(){
        let mut order=Vec::new();
        sync_card_order(&mut order,&["group:old".into(),"group:d2".into(),"group:d1".into()]);
        // d1 now belongs to the confirmed board, normally sorted ahead of d2.
        sync_card_order(&mut order,&["group:d1".into(),"group:old".into(),"group:d2".into()]);
        assert_eq!(order,vec!["group:old","group:d2","group:d1"]);
        sync_card_order(&mut order,&["group:d1".into(),"group:d2".into()]);
        assert_eq!(order,vec!["group:d2","group:d1"]);
    }

    #[test]
    fn pending_receipt_never_emits_a_fake_dealer_confirmation_action(){
        let ctx=crate::ui_test_support::test_context();
        let mut tapped=None;
        let draft=WorkingReception{
            id:"egui-pending-test".to_owned(),
            raw:"테스트 주문".to_owned(),
            order_type:"AGENCY".to_owned(),
            source_input_method:None,
            last_input_method:None,
            analysis_raw:None,
            analysis_evidence:None,
            analysis_view:None,
            client_match:None,
            chat_handle:None,
            chat_title:None,
            client_id:Some("verified-client".to_owned()),
            client_selection:Some("AUTO".to_owned()), business_id:None,sales_channel_id:None,
            pricing_preview:None,
            working_version:None,
            working_synced:false,
            manual_model:None,
            folder_image_key:None,edit_history:Vec::new()
        };
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let mut hovered=None;
                tapped=pending_frame(
                    ui,&draft,false,false,false,false,"확인된 거래처",None,None,
                    None,&mut hovered,&mut None,true
                );
            });
        });
        assert!(tapped.is_none());
        // Card and management dialog must never display stale recognition.
        let mut changed=draft.clone();
        changed.analysis_raw=Some("이전 원문".to_owned());
        changed.analysis_evidence=Some(serde_json::json!({"recipients":[{"name":"이전 수취인"}]}));
        assert!(pending_recipients(&changed).is_empty());
        changed.analysis_raw=Some(changed.raw.clone());
        changed.manual_model=Some(serde_json::json!({"model":{"rows":[{"name":"수정한 수취인"}]}}));
        assert_eq!(pending_recipients(&changed)[0]["name"].as_str(),Some("수정한 수취인"));
        changed.raw.clear();
        changed.manual_model=Some(serde_json::json!({"mode":"DIRECT","model":{"rows":[{"name":"직접 입력"}]}}));
        assert_eq!(pending_recipients(&changed)[0]["name"].as_str(),Some("직접 입력"));
    }

    #[test]
    fn selected_dealer_exposes_first_stage_without_waiting_for_freight_total(){
        let raw="테스트 주문";
        let mut draft=WorkingReception{
            id:"egui-pending-test".to_owned(),
            raw:raw.to_owned(),
            order_type:"AGENCY".to_owned(),
            source_input_method:None,
            last_input_method:None,
            analysis_raw:Some(raw.to_owned()),
            analysis_evidence:Some(serde_json::json!({"recipients":[{}]})),
            analysis_view:None,
            client_match:None,
            chat_handle:None,
            chat_title:None,
            client_id:Some("verified-client".to_owned()),
            client_selection:Some("MANUAL".to_owned()), business_id:None,sales_channel_id:None,
            pricing_preview:Some(serde_json::json!({
                "orderId":"egui-pending-test",
                "sourceRaw":raw,
                "orderType":"AGENCY",
                "clientId":"verified-client",
                "authorityRevision":7,
                "total":33000,
                "linePrices":[{"amount":30000}],
                "freightLines":[{"billableCharge":3000}],
                "pendingRecipients":[]
            })),
            working_version:None,
            working_synced:false,
            manual_model:None,
            folder_image_key:None,edit_history:Vec::new()
        };
        assert!(pending_quote_ready(&draft));
        draft.pricing_preview.as_mut().unwrap()["total"]=serde_json::Value::Null;
        draft.pricing_preview.as_mut().unwrap()["pendingRecipients"]=
            serde_json::json!([{"recipientId":"r1","freight":true}]);
        assert!(pending_quote_ready(&draft),
            "freight settlement is not a prerequisite for first-stage confirmation");

        draft.pricing_preview.as_mut().unwrap()["sourceRaw"]=
            serde_json::json!("다른 원문");
        assert!(!pending_quote_ready(&draft));
        draft.pricing_preview.as_mut().unwrap()["sourceRaw"]=serde_json::json!(raw);
        draft.pricing_preview.as_mut().unwrap()["clientId"]=
            serde_json::json!("another-client");
        assert!(!pending_quote_ready(&draft));
        draft.pricing_preview.as_mut().unwrap()["clientId"]=
            serde_json::json!("verified-client");
        draft.pricing_preview.as_mut().unwrap()["freightLines"]=serde_json::Value::Null;
        assert!(!pending_quote_ready(&draft));
    }
}

#[cfg(test)]
mod pending_hover_navigation_tests{
    use super::*;
    #[test]
    fn confirmed_title_and_stage_share_delay_but_only_stage_enables_guidance(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let start=Instant::now();
        let title=PreviewTrigger::ConfirmedTitle("group:a".into());
        let stage=PreviewTrigger::ConfirmedStage("group:a".into());
        board.update_hover_at(Some(title.clone()),&ctx,start);
        board.update_hover_at(Some(title.clone()),&ctx,start+HOVER_ENTER-Duration::from_millis(1));
        assert!(board.active_preview().is_none());
        board.update_hover_at(Some(title),&ctx,start+HOVER_ENTER);
        assert_eq!(board.active_preview(),Some("group:a"));
        assert!(board.active_stage_preview().is_none());
        let next=start+HOVER_ENTER+Duration::from_millis(1);
        board.update_hover_at(Some(stage.clone()),&ctx,next);
        board.update_hover_at(Some(stage),&ctx,next+HOVER_ENTER);
        assert_eq!(board.active_preview(),Some("group:a"));
        assert_eq!(board.active_stage_preview(),Some("group:a"));
        assert!(board.selection.is_none());
        let leave=next+HOVER_ENTER+Duration::from_millis(1);
        board.update_hover_at(None,&ctx,leave);
        board.update_hover_at(None,&ctx,leave+HOVER_EXIT);
        assert!(board.active_preview().is_none());
    }
    #[test]
    fn moving_from_pending_title_to_shipment_keeps_the_overlay_mounted(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let title=PendingTarget::order("hovered");
        let first=PendingTarget::recipient("hovered","a");
        let second=PendingTarget::recipient("hovered","b");
        let committed=PendingTarget::order("another");
        let start=Instant::now();
        board.update_pending_order_hover_at(Some(title.clone()),Some(&committed),&ctx,start);
        board.update_pending_order_hover_at(Some(title.clone()),Some(&committed),&ctx,
            start+PENDING_ORDER_HOVER_ENTER-Duration::from_millis(1));
        assert!(board.pending_preview().is_none());
        board.update_pending_order_hover_at(Some(title.clone()),Some(&committed),&ctx,start+PENDING_ORDER_HOVER_ENTER);
        let mut enter=start+PENDING_ORDER_HOVER_ENTER+Duration::from_millis(1);
        for target in [first,second]{
            for elapsed in [Duration::ZERO,DRAFT_RECIPIENT_HOVER-Duration::from_millis(1)]{
                board.update_pending_order_hover_at(Some(target.clone()),Some(&committed),&ctx,enter+elapsed);
                assert_eq!(board.pending_preview(),Some(&title),"the card survives entry; stale row highlight does not");
            }
            board.update_pending_order_hover_at(Some(target.clone()),Some(&committed),&ctx,enter+DRAFT_RECIPIENT_HOVER);
            assert_eq!(board.pending_preview(),Some(&target));
            enter+=DRAFT_RECIPIENT_HOVER+Duration::from_millis(1);
        }
        board.update_pending_order_hover_at(Some(title.clone()),Some(&committed),&ctx,enter);
        assert_eq!(board.pending_preview(),Some(&title),"moving back to the same title keeps the overlay");
        enter+=Duration::from_millis(1);
        board.update_pending_order_hover_at(None,Some(&committed),&ctx,enter);
        assert!(board.pending_preview().is_some());
        board.update_pending_order_hover_at(None,Some(&committed),&ctx,enter+PENDING_ORDER_HOVER_EXIT);
        assert!(board.pending_preview().is_none());
        assert!(board.selection.is_none());
    }

    #[test]
    fn preview_whitespace_only_owns_pointer_inside_its_clipped_surface(){
        let rect=Rect::from_min_max(Pos2::new(8.0,20.0),Pos2::new(300.0,280.0));
        let clip=Rect::from_min_max(Pos2::new(10.0,35.0),Pos2::new(260.0,250.0));
        assert!(preview_surface_contains(rect,clip,Some(Pos2::new(120.0,230.0))));
        assert!(!preview_surface_contains(rect,clip,Some(Pos2::new(120.0,260.0))));
        assert!(!preview_surface_contains(rect,clip,Some(Pos2::new(5.0,200.0))));
        assert!(!preview_surface_contains(rect,clip,None));
    }

    #[test]
    fn pending_title_overflow_tooltip_never_preempts_recipient_preview(){
        assert!(!pending_title_tooltip_allowed(true,false,false,false));
        assert!(pending_title_tooltip_allowed(true,false,true,true));
        assert!(pending_title_tooltip_allowed(true,true,false,false));
        assert!(pending_title_tooltip_allowed(false,false,false,false));
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let target=PendingTarget::order("long-title");
        let start=Instant::now();
        board.update_pending_order_hover_at(Some(target.clone()),None,&ctx,start);
        board.update_pending_order_hover_at(Some(target.clone()),None,&ctx,start+PENDING_ORDER_HOVER_ENTER);
        assert_eq!(board.pending_preview(),Some(&target));
        assert!(pending_title_tooltip_allowed(true,false,true,true));
        assert!(board.selection.is_none());
    }
    #[test]
    fn common_preview_resolver_prioritizes_scoped_evidence_without_cross_order_leak(){
        let preview=PendingTarget::recipient("order-a","r1");
        assert_eq!(visible_pending_recipient(
            "order-a",Some(&preview),Some(("order-a","r2"))
        ),Some("r2"));
        assert_eq!(visible_pending_recipient(
            "order-a",Some(&preview),Some(("order-b","r2"))
        ),Some("r1"));
        assert_eq!(visible_pending_recipient(
            "order-b",Some(&preview),Some(("order-a","r2"))
        ),None);
    }

    #[test]
    fn hover_previews_recipient_without_committing_and_restores_on_leave(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order","kim");
        let preview=PendingTarget::recipient("order","pyo");
        board.update_pending_order_hover(Some(preview.clone()),Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
        board.pending_order_hover=Some((
            preview.clone(),Instant::now()-Duration::from_millis(260)
        ));
        board.update_pending_order_hover(Some(preview.clone()),Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&preview));
        assert!(board.selection.is_none());
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&preview));
        board.pending_release=Some(Instant::now()-Duration::from_millis(1));
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
        assert_eq!(PENDING_ORDER_HOVER_ENTER,Duration::from_millis(400));
        assert_eq!(PENDING_ORDER_HOVER_EXIT,Duration::from_millis(150));
        assert_eq!(DRAFT_RECIPIENT_HOVER,Duration::from_millis(250));
        assert_eq!(ORDER_ROW_ENTER,Duration::from_millis(100));
        assert_eq!(ORDER_ROW_EXIT,Duration::from_millis(150));
    }
    #[test]
    fn leaving_card_and_overlay_expires_pending_preview_without_committing_selection(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let preview=PendingTarget::recipient("order-b","r2");
        board.pending_visible=Some(preview.clone());
        let start=Instant::now();
        board.update_pending_order_hover_at(None,None,&ctx,start);
        board.update_pending_order_hover_at(None,None,&ctx,start+PENDING_ORDER_HOVER_EXIT-Duration::from_millis(1));
        assert_eq!(board.pending_preview(),Some(&preview));
        board.update_pending_order_hover_at(None,None,&ctx,start+PENDING_ORDER_HOVER_EXIT);
        assert!(board.pending_preview().is_none());
        assert!(board.selection.is_none());
    }

    #[test]
    fn leaving_confirmed_card_expires_even_while_crossing_other_card_triggers(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        board.preview_active=Some(PreviewTrigger::ConfirmedTitle("old".into()));
        let start=Instant::now();
        let b=PreviewTrigger::ConfirmedTitle("b".into());
        let c=PreviewTrigger::ConfirmedStage("c".into());
        board.update_hover_at(Some(b),&ctx,start);
        board.update_hover_at(Some(c.clone()),&ctx,start+HOVER_EXIT-Duration::from_millis(1));
        assert_eq!(board.active_preview(),Some("old"));
        board.update_hover_at(Some(c.clone()),&ctx,start+HOVER_EXIT);
        assert!(board.active_preview().is_none());
        board.update_hover_at(Some(c),&ctx,start+HOVER_EXIT-Duration::from_millis(1)+HOVER_ENTER);
        assert_eq!(board.active_stage_preview(),Some("c"));
    }

    #[test]
    fn hovering_committed_recipient_still_projects_evidence_without_reselecting(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order-a","kim");
        let other=PendingTarget::recipient("order-a","pyo");
        // A different recipient has an ordinary temporary preview.
        board.pending_order_hover=Some((
            other.clone(),Instant::now()-DRAFT_RECIPIENT_HOVER
        ));
        board.update_pending_order_hover(Some(other.clone()),Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&other));
        // Returning to the selected row immediately clears Pyo's stale
        // preview, but waits the ordinary 250ms before highlighting Kim.
        board.update_pending_order_hover(Some(committed.clone()),Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
        assert_eq!(
            board.pending_order_hover.as_ref().map(|(target,_)|target),
            Some(&committed)
        );
        board.pending_order_hover=Some((
            committed.clone(),Instant::now()-DRAFT_RECIPIENT_HOVER
        ));
        board.update_pending_order_hover(Some(committed.clone()),Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&committed));
        assert!(board.selection.is_none(),
            "hover must never alter committed selection");
        // A selected recipient can still generate its source span highlight.
        assert_eq!(visible_pending_recipient(
            "order-a",board.pending_preview(),None
        ),Some("kim"));
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&committed));
        board.pending_release=Some(Instant::now()-Duration::from_millis(1));
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
    }

    #[test]
    fn crossing_from_other_recipient_to_selected_drops_stale_preview_immediately(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let selected=PendingTarget::recipient("order","kim");
        let other=PendingTarget::recipient("order","pyo");
        board.pending_visible=Some(other);
        // Kim is already selected, but still owns a real hover target.
        board.update_pending_order_hover(Some(selected.clone()),Some(&selected),&ctx);
        assert!(board.pending_preview().is_none(),
            "Pyo must stop highlighting as soon as Kim is under the pointer");
        assert_eq!(board.pending_order_hover.as_ref().map(|(target,_)|target),
            Some(&selected));
        board.pending_order_hover=Some((
            selected.clone(),Instant::now()-DRAFT_RECIPIENT_HOVER
        ));
        board.update_pending_order_hover(Some(selected.clone()),Some(&selected),&ctx);
        assert_eq!(board.pending_preview(),Some(&selected));
        // The selected recipient is an external committed target, not
        // changed by any of these transient board transitions.
        assert!(board.selection.is_none());
    }

    #[test]
    fn rapid_alternating_recipient_hover_never_activates_a_superseded_target(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order","kim");
        let other=PendingTarget::recipient("order","pyo");
        for i in 0..100{
            let incoming=if i%2==0{&committed}else{&other};
            board.update_pending_order_hover(Some((*incoming).clone()),Some(&committed),&ctx);
            assert!(board.pending_preview().is_none(),
                "fast mouse transitions should keep the original selection visible");
            assert_eq!(
                board.pending_order_hover.as_ref().map(|(target,_)|target),
                Some(incoming)
            );
        }
        // Only the stable final target is allowed to enter after 250ms.
        board.pending_order_hover=Some((
            other.clone(),Instant::now()-DRAFT_RECIPIENT_HOVER
        ));
        board.update_pending_order_hover(Some(other.clone()),Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&other));
        board.update_pending_order_hover(Some(committed.clone()),Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
        assert_eq!(board.pending_order_hover.as_ref().map(|(target,_)|target),
            Some(&committed));
    }

    #[test]
    fn brief_pointer_gap_preserves_preview_but_new_row_cancels_old_exit_grace(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order","kim");
        let other=PendingTarget::recipient("order","pyo");
        board.pending_visible=Some(other.clone());
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&other));
        assert!(board.pending_release.is_some());
        // Crossing to Kim clears Pyo and cancels its release timer.
        board.update_pending_order_hover(Some(committed.clone()),Some(&committed),&ctx);
        assert!(board.pending_preview().is_none());
        assert!(board.pending_release.is_none());
        assert_eq!(board.pending_order_hover.as_ref().map(|(target,_)|target),
            Some(&committed));
    }

    #[test]
    fn reentering_same_recipient_within_release_grace_does_not_flicker(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order","kim");
        let other=PendingTarget::recipient("order","pyo");
        board.pending_visible=Some(other.clone());
        board.update_pending_order_hover(None,Some(&committed),&ctx);
        assert!(board.pending_release.is_some());
        board.update_pending_order_hover(Some(other.clone()),Some(&committed),&ctx);
        assert_eq!(board.pending_preview(),Some(&other));
        assert!(board.pending_release.is_none());
        assert!(board.pending_order_hover.is_none());
    }

    #[test]
    fn same_recipient_id_in_another_order_never_inherits_hover_preview(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let first=PendingTarget::recipient("order-a","kim");
        let second=PendingTarget::recipient("order-b","kim");
        board.pending_visible=Some(first);
        board.update_pending_order_hover(Some(second.clone()),None,&ctx);
        assert!(board.pending_preview().is_none());
        assert_eq!(board.pending_order_hover.as_ref().map(|(target,_)|target),
            Some(&second));
        assert_eq!(visible_pending_recipient(
            "order-a",board.pending_preview(),None
        ),None);
    }

    #[test]
    fn draft_recipient_hover_keeps_its_250ms_boundary_independent_of_card_opening(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let selected=PendingTarget::recipient("order","kim");
        let other=PendingTarget::recipient("order","pyo");
        let t0=Instant::now();
        let tick=|ms|t0+Duration::from_millis(ms);

        board.update_pending_order_hover_at(
            Some(selected.clone()),Some(&selected),&ctx,tick(0));
        assert!(board.pending_preview().is_none());
        board.update_pending_order_hover_at(
            Some(other.clone()),Some(&selected),&ctx,tick(100));
        board.update_pending_order_hover_at(
            Some(selected.clone()),Some(&selected),&ctx,tick(200));
        board.update_pending_order_hover_at(
            Some(other.clone()),Some(&selected),&ctx,tick(240));
        board.update_pending_order_hover_at(
            Some(other.clone()),Some(&selected),&ctx,tick(489));
        assert!(board.pending_preview().is_none(),"249ms cannot activate Pyo");

        board.update_pending_order_hover_at(
            Some(other.clone()),Some(&selected),&ctx,tick(490));
        assert_eq!(board.pending_preview(),Some(&other));
        board.update_pending_order_hover_at(
            Some(selected.clone()),Some(&selected),&ctx,tick(500));
        assert!(board.pending_preview().is_none(),
            "entering Kim must instantly remove Pyo's blue highlight");
        board.update_pending_order_hover_at(
            Some(selected.clone()),Some(&selected),&ctx,tick(749));
        assert!(board.pending_preview().is_none(),"249ms cannot activate Kim");
        board.update_pending_order_hover_at(
            Some(selected.clone()),Some(&selected),&ctx,tick(750));
        assert_eq!(board.pending_preview(),Some(&selected));

        board.update_pending_order_hover_at(None,Some(&selected),&ctx,tick(760));
        board.update_pending_order_hover_at(None,Some(&selected),&ctx,tick(1009));
        assert_eq!(board.pending_preview(),Some(&selected),
            "a pointer gap shorter than 250ms retains the preview");
        board.update_pending_order_hover_at(None,Some(&selected),&ctx,tick(1010));
        assert!(board.pending_preview().is_none());
        assert_eq!(visible_pending_recipient(
            "order",board.pending_preview(),None
        ),None);
        assert!(board.selection.is_none(),
            "rapid hover cannot commit a different recipient");
    }

    #[test]
    fn hovered_header_keeps_selected_order_but_clears_other_preview(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let committed=PendingTarget::recipient("order-a","kim");
        board.pending_visible=Some(PendingTarget::recipient("order-a","pyo"));
        board.update_pending_order_hover(
            Some(PendingTarget::order("order-a")),Some(&committed),&ctx
        );
        assert!(board.pending_preview().is_none());
    }

    #[test]
    fn hovering_selected_order_header_does_not_replace_recipient(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        let selected=PendingTarget::recipient("order","kim");
        board.update_pending_order_hover(
            Some(PendingTarget::order("order")),Some(&selected),&ctx
        );
        assert!(board.pending_preview().is_none());
        assert!(board.pending_order_hover.is_none());
    }
    #[test]
    fn moving_to_another_recipient_restarts_the_timer(){
        let ctx=egui::Context::default();
        let mut board=BoardUi::default();
        board.update_pending_order_hover(
            Some(PendingTarget::recipient("order","kim")),None,&ctx
        );
        let new_target=PendingTarget::recipient("order","pyo");
        board.update_pending_order_hover(Some(new_target.clone()),None,&ctx);
        assert_eq!(board.pending_order_hover.as_ref().unwrap().0,new_target);
        assert!(board.pending_preview().is_none());
        board.stop_preview();
        assert!(board.pending_order_hover.is_none());
    }
}

#[cfg(test)]
mod widget_id_tests {
    use super::workflow_widget_id;

    #[test]
    fn foreground_preview_ids_never_reuse_base_card_ids() {
        for kind in [
            "workflow-header", "workflow-stage-button",
            "workflow-shipping", "workflow-money",
        ] {
            let base=workflow_widget_id(kind,"group-123",false);
            let preview=workflow_widget_id(kind,"group-123",true);
            assert_ne!(base,preview,"{kind} must be unique per layer");
            assert_ne!(base,workflow_widget_id(kind,"group-456",false));
        }
    }

    #[test]
    fn distinct_card_controls_never_reuse_each_others_ids() {
        let kinds=[
            "workflow-header", "workflow-stage-button",
            "workflow-shipping", "workflow-money",
        ];
        for (i,kind) in kinds.iter().enumerate() {
            for other in kinds.iter().skip(i+1) {
                assert_ne!(
                    workflow_widget_id(kind,"group-123",false),
                    workflow_widget_id(other,"group-123",false)
                );
            }
        }
    }
}

#[cfg(test)]
mod compact_virtualization_tests{
    use super::*;
    #[test]
    fn compact_placeholder_preserves_exact_card_scroll_extent(){
        let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::ExplicitVertical);
                let top=ui.cursor().min.y;
                crate::card::workflow_group_card(ui,false,false,None,|card|{crate::composite_workflow::workflow_compact_rows(card);});
                ui.add_space(theme::WORKFLOW_CARD_GAP);
                let rendered=ui.cursor().min.y-top;
                let next=ui.cursor().min.y;
                reserve_compact_card(ui);
                let placeholder=ui.cursor().min.y-next;
                assert!((rendered-placeholder).abs()<=0.5,"rendered {rendered}, placeholder {placeholder}");
            });
        });
    }
    #[test]
    fn compact_visibility_keeps_overscan_and_skips_distant_cards(){
        let clip=Rect::from_min_max(Pos2::new(0.0,1000.0),Pos2::new(400.0,1400.0));
        assert!(compact_card_visible(1000.0,clip));
        assert!(compact_card_visible(950.0,clip));
        assert!(compact_card_visible(1420.0,clip));
        assert!(!compact_card_visible(0.0,clip));
        assert!(!compact_card_visible(1700.0,clip));
    }
}
