//! egui manual source assignment, powered ONLY by the existing Rust
//! apply_manual_classification reducer. No second classification algorithm.
//!
//! This first stage provides source-block ownership, row/item structure,
//! quantity validation and applying an unconfirmed preview. The chooser never
//! edits a confirmed order or directly writes the Tauri business database.

use crate::ui_layout::geometry::SharedAllocationExt as _;
use std::{sync::{Arc,mpsc::{self,Receiver}},thread,time::{SystemTime,UNIX_EPOCH},sync::atomic::{AtomicU64,Ordering}};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use eframe::egui::{self,Context};
use serde_json::{json,Value};
use crate::{
    cell_navigation::{self,CellNavigationCell,CellNavigationKey},
    gateway::{BandoGateway,ReadOperation,
        rules::{scope_manual_model_ids,scope_recognition_rows_for_order,scope_reception_edit_ids}},
    preview_store::WorkingReception,
    theme::{self,ButtonRole},
    typography,source_highlight,
    item_editor::{self,ItemEditor,ProductClickIntent},
};

fn text<'a>(value:&'a Value,key:&str)->&'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}
fn list<'a>(value:&'a Value,key:&str)->&'a [Value] {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}
fn unique_id()->String {
    static NEXT:AtomicU64=AtomicU64::new(0);
    let nanos=SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|d|d.as_nanos()).unwrap_or(0);
    format!("egui-manual-{}-{nanos}-{}",std::process::id(),
        NEXT.fetch_add(1,Ordering::Relaxed))
}
fn rule(gateway:&dyn BandoGateway,mut payload:Value)->Result<Value,String> {
    // Both the inline editor and manual worksheet use this boundary. Only
    // additional locations need directory data; the fixed legacy IDs do not.
    if text(&payload,"action")=="set_manual_delivery_option" &&
        payload.pointer("/state/settings").is_none_or(Value::is_null){
        let option=text(&payload["cell"],"field");
        let origin=match option{
            "dispatchOrigin"=>payload["value"].as_str().unwrap_or(""),
            "shippingCharge"|"shippingBaseCharge"=>list(&payload["model"],"rows").iter()
                .find(|row|text(row,"id")==text(&payload["cell"],"recipientId"))
                .map(|row|text(row,"dispatchOrigin")).unwrap_or(""),
            _=>""
        };
        if !text(&payload["order"],"salesChannelId").is_empty(){
            payload["state"]=gateway.load_business_state()?;
        }else if !origin.is_empty()&&!matches!(origin,"STORE"|"FACTORY"){
            let saved=gateway.load_settings()?;
            let settings=saved.get("settings").filter(|value|value.is_object())
                .ok_or("등록된 출고지 설정을 확인할 수 없습니다.")?;
            payload["state"]=json!({"settings":{"dispatchLocations":settings["dispatchLocations"]}});
        }
    }
    gateway.execute(ReadOperation::ManualClassification,payload)
}

// Only the private chooser-result paths call this helper. The native
// reducer still owns address changes, postcode parsing and edit approvals.
fn apply_address_detail(gateway:&dyn BandoGateway,mut payload:Value)->Result<Value,String>{
    let mut row=list(&payload["model"],"rows").iter().find(|r|r["id"]==payload["cell"]["recipientId"])
        .ok_or("수취인이 변경되었습니다.")?.clone();
    let mut parts=crate::address_search_popup::AddressParts::restore(&row).ok_or("기본주소를 먼저 검색하세요.")?;
    parts.detail=payload["value"].as_str().ok_or("상세주소를 확인하세요.")?.trim().to_owned();
    parts.apply_detail(&mut row);
    payload["cell"]["field"]=json!("address");
    let selection=json!({"normalizedAddress":row["address"],"postcode":row["postcode"],"officialAddress":row["officialAddress"]});
    apply_selected_address(gateway,payload,&selection)
}

fn apply_selected_address(gateway:&dyn BandoGateway,mut payload:Value,selection:&Value)->Result<Value,String>{
    let order=&payload["order"];
    if !order["confirmedAt"].is_null()||!order["deletedAt"].is_null()||
        order["pricesLocked"]==true||order["status"]=="EXPORTED"{
        return Err("확정된 주문은 주소를 수정할 수 없습니다.".into());
    }
    if payload["action"]!="set_manual_recipient_field"||payload["cell"]["field"]!="address"{
        return Err("주소를 입력할 대상이 바뀌었습니다. 주소를 다시 선택해 주세요.".into());
    }
    let rid=text(&payload["cell"],"recipientId").to_owned();
    let address=text(selection,"normalizedAddress");
    let code=text(selection,"postcode");
    let official=&selection["officialAddress"];
    if address.is_empty()||(!code.is_empty()&&
        (code.len()!=5||!code.bytes().all(|b|b.is_ascii_digit())||
         official["verifiedAddress"].as_str()!=Some(address)||official["postcode"].as_str()!=Some(code)))
        ||(code.is_empty()&&!official.is_null()){
        return Err("선택한 공식 주소 정보가 일치하지 않습니다.".into());
    }
    if code.is_empty(){
        // An explicit address-only selection must not inherit an old code,
        // even when the address spelling happens to be unchanged.
        let row=payload["model"]["rows"].as_array_mut().and_then(|rows|rows.iter_mut().find(|r|text(r,"id")==rid))
            .and_then(Value::as_object_mut).ok_or("주소 선택 대상 수취인이 없습니다.")?;
        for key in ["postcode","officialAddress","addressKind"]{row.remove(key);}
        payload["value"]=json!(address);
    }else{
        payload["value"]=json!(format!("[{code}] {address}"));
    }
    let mut result=rule(gateway,payload)?;
    let row=result["model"]["rows"].as_array_mut().and_then(|rows|rows.iter_mut().find(|r|text(r,"id")==rid))
        .ok_or("수정한 수취인 정보가 없습니다.")?;
    if text(row,"address")!=address||text(row,"postcode")!=code{
        return Err("선택한 주소를 적용할 수 없습니다. 주소를 다시 검색해 주세요.".into());
    }
    if !code.is_empty(){
        row["officialAddress"]=official.clone();
        row["addressKind"]=json!(if official["matchedAddress"]==official["roadAddress"]{"ROAD"}else{"LOT"});
        let assessment=crate::gateway::rules::execute("assess_delivery_address",json!({"value":address}))?;
        row["addressStatus"]=assessment["addressStatus"].clone();
    }
    Ok(result)
}

/// Current dealer-specific projection is authoritative for work; the first
/// recognition stays immutable for audit. Old drafts can use their original
/// evidence until a current projection exists.
pub(crate) fn current_recognition(row:&WorkingReception)->Option<&Value>{
    if row.analysis_raw.as_deref()!=Some(row.raw.as_str()){return None;}
    row.analysis_view.as_ref().and_then(|view|view.get("recognition"))
        .filter(|v|v["recipients"].is_array()&&v["candidates"].is_array())
        .or(row.analysis_evidence.as_ref())
}

/// A UI-only reconstruction of the native order shape for Rust manual rules.
/// Recipients and evidence are the ACTUAL Rust analysis, not local parsing.
pub fn native_order(
    gateway:&dyn BandoGateway, row:&WorkingReception, recognition:&Value
)->Result<Value,String> {
    if row.analysis_raw.as_deref()!=Some(row.raw.as_str()) ||
       !recognition.get("recipients").is_some_and(Value::is_array) {
        return Err("발주서 분석이 끝난 뒤 수동 분류를 진행하세요.".into());
    }
    let now=chrono::Utc::now().to_rfc3339();
    let initialized=gateway.execute(ReadOperation::NewReception,json!({
        "action":"new_reception","id":row.id,"clientId":row.client_id,
        "orderType":row.order_type,"now":now,"directShipment":row.order_type=="RETAIL"
    }))?;
    let mut order=initialized.get("order").filter(|v|v.is_object())
        .ok_or("발주서를 준비하지 못했습니다.")?.clone();
    order["raw"]=json!(row.raw);
    order["analysisRaw"]=json!(row.raw);
    row.attach_directory(&mut order);
    let mut candidates=recognition.get("candidates")
        .cloned().unwrap_or_else(||json!([]));
    let mut recipients=recognition.get("recipients")
        .cloned().unwrap_or_else(||json!([]));
    if let Some(saved)=row.manual_model.as_ref() {
        let mut model=saved.get("model").filter(|v|v.is_object())
            .cloned().ok_or("저장된 수동 분류 작업본이 올바르지 않습니다.")?;
        scope_manual_model_ids(&row.id,&mut model)?;
        recipients=model.get("rows").cloned().unwrap_or_else(||json!([]));
        order["manualClassification"]=json!({
            "blocks":model.get("blocks"),"assignments":model.get("assignments")
        });
    }
    let recipient_rows=recipients.as_array_mut()
        .ok_or("분석한 수취인 정보를 확인할 수 없습니다.")?;
    scope_recognition_rows_for_order(&row.id,recipient_rows,&mut candidates)?;
    order["analysisEvidence"]=candidates;
    order["recipients"]=recipients;
    order["senderReview"]=recognition["senderReview"].clone();
    crate::gateway::rules::install_document_review(&mut order,recognition);
    // The display rows can already contain employee edits. Preserve the
    // review contract captured from the same analysis BEFORE those edits.
    if recognition.pointer("/documentReview/schemaVersion").and_then(Value::as_i64)==Some(1){
        order["documentReview"]=recognition["documentReview"].clone();
    }
    if let Some(records)=row.manual_model.as_ref().and_then(|saved|saved.pointer("/model/documentReviewApprovals")).filter(|v|v.is_object()){
        order["documentReviewApprovals"]=records.clone();
    }
    Ok(order)
}

/// Build the same native order shell for a manually entered draft. No source
/// text, recognition result or evidence blocks are fabricated. The exact
/// same manual reducers and worksheet operate on the empty source model.
pub fn native_direct_order(
    gateway:&dyn BandoGateway,row:&WorkingReception
)->Result<Value,String>{
    if !row.raw.trim().is_empty(){
        return Err("원문이 있는 발주서는 직접 입력 모드로 열 수 없습니다.".into());
    }
    let now=chrono::Utc::now().to_rfc3339();
    let initialized=gateway.execute(ReadOperation::NewReception,json!({
        "action":"new_reception","id":row.id,"clientId":row.client_id,
        "orderType":row.order_type,"now":now,"directShipment":row.order_type=="RETAIL"
    }))?;
    let mut order=initialized.get("order").filter(|v|v.is_object())
        .ok_or("직접 입력을 시작하지 못했습니다.")?.clone();
    order["id"]=json!(row.id);
    order["raw"]=json!("");
    order["senderReview"]=Value::Null;
    order["orderType"]=json!(row.order_type);
    order["clientId"]=json!(row.client_id);
    order["recipients"]=json!([]);
    row.attach_directory(&mut order);
    if let Some(saved)=row.manual_model.as_ref().filter(|saved|
        text(saved,"mode")=="DIRECT"
    ){
        if saved.get("sourceRaw").and_then(Value::as_str)!=Some("") ||
            saved.get("orderType").and_then(Value::as_str)!=Some(row.order_type.as_str()) ||
            saved.get("clientId").and_then(Value::as_str)!=row.client_id.as_deref(){
            return Err("직접 입력 작업본과 접수 정보가 일치하지 않습니다.".into());
        }
        let mut model=saved.get("model").filter(|v|v.is_object()).cloned()
            .ok_or("저장된 직접 입력 작업본이 올바르지 않습니다.")?;
        scope_manual_model_ids(&row.id,&mut model)?;
        if !list(&model,"blocks").is_empty() ||
            model.get("assignments").and_then(Value::as_object)
                .is_none_or(|assignments|!assignments.is_empty()) ||
            saved.get("assignmentOrder").and_then(Value::as_array)
                .is_none_or(|keys|!keys.is_empty()){
            return Err("직접 입력 작업본에는 발주원문 블록이나 원문 배정이 존재할 수 없습니다.".into());
        }
        order["recipients"]=model.get("rows").cloned().unwrap_or_else(||json!([]));
        order["manualClassification"]=json!({
            "blocks":model.get("blocks").cloned().unwrap_or_else(||json!([])),
            "assignments":model.get("assignments").cloned().unwrap_or_else(||json!({}))
        });
    }
    if let Some(fields)=order.as_object_mut(){
        fields.remove("analysisRaw");
        fields.remove("analysisEvidence");
    }
    Ok(order)
}

/// Each decision is computed by native Rust off the egui frame and is
/// paired with both recipient ID and exact address to reject stale matches.
type RemoteRow=(String,String,Result<Value,String>);

#[derive(Clone)]
struct ManualHistoryFrame{
    model:Value,
    assignment_order:Vec<String>,
    remote_rows:Vec<RemoteRow>,
    view_quote:Option<Value>,
    selected_recipient:usize,
    selected_item:Option<String>,
    selected_field:String,
}

#[derive(Clone,Debug,PartialEq,Eq)]
struct ManualCellTarget{
    row:usize,
    item:Option<String>,
    field:String,
}

#[derive(Default)]
struct ManualAssignmentGesture{
    source:Option<String>,
    cell:Option<ManualCellTarget>,
    dragging:Option<String>,
    /// egui confirms a drag only after its native movement threshold.
    /// Until then the pointer press is a pending drag preview, not a drop.
    drag_moved:bool,
    drag_anchor_offset:Option<egui::Vec2>,
    drag_layout_width:f32,
}

impl ManualAssignmentGesture{
    fn clear(&mut self){*self=Self::default();}
    fn source_click(&mut self,id:String)->Option<(String,ManualCellTarget)>{
        if let Some(cell)=self.cell.take(){
            self.source=None;
            Some((id,cell))
        }else{
            if self.source.as_deref()==Some(id.as_str()){self.source=None;}
            else{self.source=Some(id);}
            None
        }
    }
    fn cell_click(&mut self,cell:ManualCellTarget)->Option<(String,ManualCellTarget)>{
        if let Some(source)=self.source.take(){
            self.cell=None;
            Some((source,cell))
        }else{
            self.cell=Some(cell);
            None
        }
    }
    fn start_drag(
        &mut self,id:String,anchor_offset:Option<egui::Vec2>,layout_width:f32
    ){
        // A press can still become a plain click. Preserve the selected
        // source/cell until egui confirms actual pointer movement.
        self.cancel_pending_drag();
        self.dragging=Some(id);
        self.drag_anchor_offset=anchor_offset;
        self.drag_layout_width=layout_width;
    }
    fn active_source(&self)->Option<&str>{
        self.dragging.as_deref().or(self.source.as_deref())
    }
    fn mark_drag_moved(&mut self){
        if self.dragging.is_some() && !self.drag_moved{
            // Only a confirmed drag supersedes the previous click selection.
            self.source=None;
            self.cell=None;
            self.drag_moved=true;
        }
    }
    fn cancel_pending_drag(&mut self){
        self.dragging=None;
        self.drag_moved=false;
        self.drag_anchor_offset=None;
        self.drag_layout_width=0.0;
    }
    fn finish_drag(&mut self,target:Option<ManualCellTarget>)->Option<(String,ManualCellTarget)>{
        let id=self.dragging.take()?;
        let moved=self.drag_moved;
        self.drag_moved=false;
        self.drag_anchor_offset=None;
        self.drag_layout_width=0.0;
        if moved{target.map(|cell|(id,cell))}else{None}
    }
}

fn manual_assignment_payload(
    model:&Value,id:&str,target:&ManualCellTarget
)->Result<Value,&'static str>{
    if model["assignments"].get(id).is_some(){
        return Err("이미 배정된 원문입니다. 먼저 연결을 해제하세요.");
    }
    list(model,"blocks").iter().find(|b|text(b,"id")==id)
        .ok_or("원문 블록을 확인하세요.")?;
    if !manual_assignment_target_supported(target){
        return Err("원문을 배정할 수 없는 입력 셀입니다.");
    }
    // A new product destination is UI-only. The native reducer receives a real
    // item ID only after the temporary model has created the row.
    if target.item.is_none() && target.field=="newProduct"{
        let row=list(model,"rows").get(target.row).ok_or("배송 건을 확인하세요.")?;
        let rid=text(row,"id");
        if rid.is_empty(){return Err("배송 건을 확인하세요.");}
        return Ok(json!({"id":id,"recipientId":rid}));
    }
    let row=list(model,"rows").get(target.row).ok_or("배송 건을 확인하세요.")?;
    let rid=text(row,"id");
    if rid.is_empty(){return Err("배송 건을 확인하세요.");}
    let mut cell=json!({"recipientId":rid,"field":target.field});
    if let Some(item)=target.item.as_ref(){
        if !list(row,"items").iter().any(|v|text(v,"id")==item){
            return Err("상품 셀을 확인하세요.");
        }
        cell["itemId"]=json!(item);
    }
    Ok(json!({"id":id,"cell":cell}))
}

/// Hit test uses the real shared cell Rect and viewport clip. The pointer may
/// be captured by the source during a drag, so Response::hovered is not used.
fn manual_assignment_drop_hit(ui:&egui::Ui,rect:egui::Rect,pointer:Option<egui::Pos2>)->bool{
    crate::drag_drop::pointer_hits(ui,rect,pointer)
}

fn manual_assignment_target_supported(target:&ManualCellTarget)->bool{
    if target.item.is_some(){["product","quantity"].contains(&target.field.as_str())}
    else{["name","mobile","phone","note","newProduct"].contains(&target.field.as_str())}
}

/// The original type is a recommendation, not an authorization rule.
fn manual_assignment_type_recommended(target:&ManualCellTarget,field:&str)->bool{
    if target.item.is_none() && target.field=="newProduct"{field=="product"}
    else{manual_cell_matches_source(target.item.is_some(),&target.field,field)}
}

fn manual_recommended_sources(model:&Value,target:&ManualCellTarget)
    ->std::collections::HashSet<String>{
    list(model,"blocks").iter().filter_map(|block|{
        let id=text(block,"id");
        (!id.is_empty() && manual_assignment_type_recommended(target,text(block,"field"))
            && manual_assignment_payload(model,id,target).is_ok()).then(||id.to_owned())
    }).collect()
}

/// Recommend only matching types while retaining every valid assignment path.
fn manual_assignment_recommendations(
    model:&Value,id:&str
)->Vec<ManualCellTarget>{
    let Some(block)=list(model,"blocks").iter().find(|block|text(block,"id")==id)
        else{return Vec::new()};
    let field=text(block,"field");
    manual_cell_targets(model).into_iter().filter(|target|
        manual_assignment_type_recommended(target,field)
            && manual_assignment_payload(model,id,target).is_ok()
    ).collect()
}

/// A translucent fill marks every valid destination; the stronger outline
/// marks only the cell currently under the pointer.
fn paint_manual_assignment_recommendation(
    ui:&egui::Ui,rect:egui::Rect,hovered:bool
){
    crate::drag_drop::paint_target(ui,rect,hovered);
}

/// Paint only the selected source evidence while preserving the original
/// document's glyph positions, wrapping, rounded block geometry and colors.
/// The pointer remains attached to the exact point grabbed by the user.
fn paint_manual_source_drag_preview(
    ctx:&Context,
    raw:&str,
    spans:&[source_highlight::LinkedSpan],
    source_id:&str,
    pointer:egui::Pos2,
    anchor_offset:egui::Vec2,
    layout_width:f32,
    selected_recipient:Option<&str>,
    active:Option<&source_highlight::LinkKey>,
){
    let Some(span)=spans.iter().find(|span|span.source_id.as_deref()==Some(source_id))
        else{return};
    let Some(value)=raw.get(span.start..span.end)
        else{return};
    if value.is_empty(){return;}

    // The source is unassigned when a drag can begin. Keep all surrounding
    // glyphs transparent but retain their advances so wrapping and the grabbed
    // block's position match the original source document exactly.
    let assigned_ids=std::collections::HashSet::new();
    let style=source_highlight::manual_source_block_style(span,active,&assigned_ids);
    let font=typography::reception_source_font();
    let mut job=egui::text::LayoutJob::default();
    job.wrap.max_width=layout_width.max(1.0);
    if span.start>0 {
        job.append(&raw[..span.start],0.0,egui::TextFormat{
            font_id:font.clone(),color:egui::Color32::TRANSPARENT,
            ..Default::default()
        });
    }
    job.append(value,0.0,egui::TextFormat{
        font_id:font.clone(),color:style.text,..Default::default()
    });
    if span.end<raw.len() {
        job.append(&raw[span.end..],0.0,egui::TextFormat{
            font_id:font,color:egui::Color32::TRANSPARENT,
            ..Default::default()
        });
    }
    let galley=ctx.fonts_mut(|fonts|fonts.layout_job(job));
    let Some(original_geometry)=source_highlight::manual_source_block_visual(
        raw,&galley,egui::Pos2::ZERO,spans,source_id,
        selected_recipient,active,&assigned_ids
    ) else{return};
    let Some(original_bounds)=original_geometry.rects.iter().copied()
        .reduce(|left,right|left.union(right)) else{return};

    let desired_block_min=pointer-anchor_offset;
    let translation=desired_block_min-original_bounds.min;
    let galley_pos=egui::Pos2::ZERO+translation;
    let Some(painter)=crate::drag_drop::preview_painter(ctx,
        crate::popup::modal_window_layer("bando-native-manual-classification"),true,
        egui::Id::new("manual-source-drag-preview")) else{return;};
    for rect in &original_geometry.rects {
        crate::highlight::paint_parts(&painter,rect.translate(translation),
            crate::highlight::Geometry::Source,Some(original_geometry.style.fill),None);
    }
    painter.galley(galley_pos,galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
    // Match the source document's paint order: glyphs first, then the outline.
    for rect in &original_geometry.rects {
        crate::highlight::paint_parts(&painter,rect.translate(translation),
            crate::highlight::Geometry::Source,None,Some(egui::Stroke::new(
                original_geometry.style.border_width,original_geometry.style.border)));
    }
}

fn item_quantity_pending(item:&Value)->bool{
    let has_product=item.get("productId").is_some_and(|value|!value.is_null()) ||
        !text(item,"name").trim().is_empty();
    let confirmed=item.get("quantityConfirmed").and_then(Value::as_bool)==Some(true);
    has_product && !confirmed
}

fn model_pending_quantity_count(model:&Value)->usize{
    list(model,"rows").iter().map(|row|
        list(row,"items").iter().filter(|item|item_quantity_pending(item)
            && !crate::gateway::rules::quantity_user_approved(row,item)).count()
    ).sum()
}

#[cfg(test)]
fn model_has_pending_quantity(model:&Value)->bool{
    model_pending_quantity_count(model)>0
}

fn push_manual_history(
    history:&mut Vec<ManualHistoryFrame>,frame:ManualHistoryFrame
){
    history.push(frame);
    if history.len()>100 {history.remove(0);}
}

fn manual_cell_targets(model:&Value)->Vec<ManualCellTarget>{
    let mut cells=Vec::new();
    for (row_index,row) in list(model,"rows").iter().enumerate(){
        for field in ["name","address","mobile","phone","note"]{
            cells.push(ManualCellTarget{
                row:row_index,item:None,field:field.into()
            });
        }
        cells.push(ManualCellTarget{row:row_index,item:None,field:"newProduct".into()});
        for item in list(row,"items"){
            let id=text(item,"id").to_owned();
            for field in ["product","quantity","unitPrice"]{
                cells.push(ManualCellTarget{
                    row:row_index,item:Some(id.clone()),field:field.into()
                });
            }
        }
    }
    cells
}

/// Rendered worksheet geometry. Source-assignment destinations are kept
/// separate: freight is keyboard-editable but is not a source drop target.
fn manual_worksheet_cells(model:&Value,freight_editable:bool)
    ->Vec<(ManualCellTarget,CellNavigationCell)>{
    let mut cells=Vec::new();
    for (shipment,row) in list(model,"rows").iter().enumerate(){
        let mut push=|item:Option<String>,field:&str,y:usize,x:usize|{
            let target=ManualCellTarget{row:shipment,item,field:field.into()};
            let order=cells.len();
            let enabled=true;
            cells.push((target,CellNavigationCell{
                id:order.to_string(),row:y,column:x,order,enabled
            }));
        };
        for field in cell_navigation::RECIPIENT_FIELDS{
            if field=="address"&&crate::address_search_popup::AddressParts::restore(row).is_none(){continue;}
            let (y,x)=cell_navigation::recipient_visual_position(field);
            push(None,field,y,x);
        }
        let items=list(row,"items");
        for (index,item) in items.iter().enumerate(){
            for (column,field) in ["product","quantity","unitPrice"].into_iter().enumerate(){
                push(Some(text(item,"id").to_owned()),field,4+index,column);
            }
        }
        if freight_editable && !crate::uses_item_origins(row) &&
            (text(row,"freightCode")!="020" || row["quickDelivery"]==true){
            push(None,"shippingCharge",4+items.len(),2);
        }
    }
    cells
}
#[cfg(test)]
#[test]
fn merchant_stage_blocks_manual_worksheet_freight_keyboard_but_keeps_recipient_fields(){
    let model=json!({"rows":[{"id":"r","freightCode":"010","items":[]}]});
    let freight=|allow|manual_worksheet_cells(&model,allow).iter().any(|(target,_)|target.field=="shippingCharge");
    for kind in ["AGENCY","DEALER"]{
        assert!(!freight(manual_freight_allowed(kind,None)));
        assert!(!freight(manual_freight_allowed(kind,Some(" "))));
        assert!(freight(manual_freight_allowed(kind,Some("client"))));
    }
    assert!(freight(manual_freight_allowed("RETAIL",None)));
    assert!(manual_worksheet_cells(&model,false).iter().any(|(target,_)|target.field=="note"));
}

fn manual_navigation_target(
    model:&Value,current:&ManualCellTarget,key:CellNavigationKey,freight_editable:bool
)->Option<ManualCellTarget>{
    let entries=manual_worksheet_cells(model,freight_editable);
    let (_,active)=entries.iter().find(|(target,_)|target==current)?;
    let cells=entries.iter().map(|(target,cell)|cell_navigation::ReceptionNavigationCell{
        cell,shipment:target.row,field:&target.field,has_item:target.item.is_some()
    }).collect::<Vec<_>>();
    let id=cell_navigation::resolve_reception_navigation(&cells,&active.id,key,true)?;
    entries.iter().find(|(_,cell)|cell.id==id).map(|(target,_)|target.clone())
}

fn manual_row_has_data(row:&Value,assignments:&Value)->bool{
    ["name","address","mobile","phone","note"].iter()
        .any(|field|!text(row,field).trim().is_empty()) ||
    list(row,"items").iter().any(|item|{
        ["name","raw"].iter().any(|field|!text(item,field).trim().is_empty()) ||
        ["productId","variantId","quantity","unitPrice","manualUnitPrice"]
            .iter().any(|field|item.get(*field).is_some_and(|value|!value.is_null()))
    }) ||
    text(row,"dispatchOrigin")=="STORE" ||
    text(row,"freightCode")=="020" ||
    row.get("shippingCharge").and_then(Value::as_i64).is_some_and(|amount|amount>0) ||
    row.get("remoteDelivery").is_some_and(|decision|
        decision.get("manual").and_then(Value::as_bool)==Some(true)
    ) ||
    assignments.as_object().is_some_and(|map|map.values().any(|cell|
        text(cell,"recipientId")==text(row,"id")
    ))
}

/// Keep the worksheet focused on one delivery at a time while retaining
/// every shipment in the Rust manual model. The selected index is clamped
/// defensively if an asynchronous resize completed in the previous frame.
fn visible_manual_shipment(selected:usize,total:usize)->Option<usize>{
    (total>0).then(||selected.min(total.saturating_sub(1)))
}

fn parse_manual_row_count(raw:&str)->Result<usize,String>{
    if raw.is_empty() || !raw.bytes().all(|byte|byte.is_ascii_digit()){
        return Err("배송 건수는 1~100 사이의 정수로 입력하세요.".into());
    }
    let count=raw.parse::<usize>()
        .map_err(|_|"배송 건수를 확인하세요.".to_owned())?;
    if !(1..=100).contains(&count){
        return Err("배송 건수는 1~100건입니다.".into());
    }
    Ok(count)
}

fn next_missing_recipient_cell(
    model:&Value,current_row:usize,current_field:&str
)->Option<ManualCellTarget>{
    let fields=["name","address","mobile"];
    let current_field_index=fields.iter().position(|field|*field==current_field)
        .unwrap_or(0);
    for (row_index,row) in list(model,"rows").iter().enumerate().skip(current_row){
        for (field_index,field) in fields.iter().enumerate(){
            if row_index==current_row && field_index<=current_field_index {continue;}
            if text(row,field).trim().is_empty(){
                return Some(ManualCellTarget{
                    row:row_index,item:None,field:(*field).to_owned()
                });
            }
        }
    }
    None
}

fn resolve_remote_rows(gateway:&dyn BandoGateway,model:&Value)->Vec<RemoteRow>{
    refresh_remote_rows(gateway,model,&Value::Null,&[])
}

fn reusable_remote_decision<'a>(previous_model:&Value,previous_rows:&'a [RemoteRow],
    row:&Value)->Option<&'a Value>{
    let id=text(row,"id");
    let previous=list(previous_model,"rows").iter()
        .find(|old|!id.is_empty() && text(old,"id")==id)?;
    // The native resolver also consumes a bound official locality.
    // Never reuse a decision after a change of evidence or override.
    if previous["remoteDelivery"]!=row["remoteDelivery"]
        ||previous["quickDelivery"]!=row["quickDelivery"]||previous["fulfillmentMethod"]!=row["fulfillmentMethod"]
        ||crate::gateway::rules::official_remote_locality(previous)!=crate::gateway::rules::official_remote_locality(row){return None;}
    remote_for(previous_rows,row)?.as_ref().ok()
}

fn refresh_remote_rows(gateway:&dyn BandoGateway,model:&Value,
    previous_model:&Value,previous_rows:&[RemoteRow])->Vec<RemoteRow>{
    list(model,"rows").iter().map(|row|{
        let id=text(row,"id").to_owned();
        let address=text(row,"address").to_owned();
        let decision=if address.trim().is_empty(){Ok(Value::Null)}
        else if let Some(cached)=reusable_remote_decision(previous_model,previous_rows,row){
            Ok(cached.clone())
        }else{gateway.execute(ReadOperation::ResolveRemoteDeliveryArea,json!({
            "recipient":row
        }))};
        (id,address,decision)
    }).collect()
}
fn remote_for<'a>(rows:&'a [RemoteRow],recipient:&Value)
    ->Option<&'a Result<Value,String>>
{
    let id=text(recipient,"id");
    let address=text(recipient,"address");
    rows.iter().find(|(key,source,_)|key==id && source==address)
        .map(|(_,_,decision)|decision)
}

pub(crate) fn project_dispatch_rows(rows:&mut Value,order:&Value){
    let Some(rows)=rows.as_array_mut()else{return;};
    let resolved_rows=list(order,"recipients");
    if resolved_rows.iter().any(|r|r["dispatchSplitFrom"].is_string()){
        let original=rows.clone();
        let split_sources=resolved_rows.iter().filter_map(|r|r["dispatchSplitFrom"].as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut projected=Vec::new();
        for resolved in resolved_rows{
            let id=text(resolved,"id");
            let previous=original.iter().find(|r|text(r,"id")==id);
            let source=text(resolved,"dispatchSplitFrom");
            let template=previous.or_else(||original.iter().find(|r|!source.is_empty()&&text(r,"id")==source));
            let Some(template)=template else{continue;};
            let mut row=template.clone();
            if split_sources.contains(id)||!source.is_empty(){
                row["id"]=resolved["id"].clone();
                if !source.is_empty(){row["dispatchSplitFrom"]=resolved["dispatchSplitFrom"].clone();}
                row["items"]=json!(list(resolved,"items").iter().map(|item|
                    list(template,"items").iter().find(|candidate|candidate["id"]==item["id"])
                        .unwrap_or(item).clone()).collect::<Vec<_>>());
                for key in ["shippingCharges","shippingCharge","actualFreight","fulfillmentMethod","quickDelivery"]{
                    if let Some(fields)=row.as_object_mut(){
                        if let Some(value)=resolved.get(key){fields.insert(key.into(),value.clone());}
                        else{fields.remove(key);}
                    }
                }
            }
            projected.push(row);
        }
        for old in original{
            if !projected.iter().any(|r|r["id"]==old["id"]){projected.push(old);}
        }
        *rows=projected;
    }
    for row in rows{
        let Some(resolved)=list(order,"recipients").iter().find(|r|text(r,"id")==text(row,"id"))else{continue;};
        // The native quote already normalized the actual direct handover
        // and its non-collect billing code. Project it even for a manual origin.
        if resolved["fulfillmentMethod"]=="DIRECT_HANDOVER"&&resolved["freightCode"]=="010"{
            for key in ["fulfillmentMethod","freightCode","quickDelivery","shippingCharges","shippingCharge"]{
                if let Some(fields)=row.as_object_mut(){
                    if let Some(value)=resolved.get(key){fields.insert(key.into(),value.clone());}
                    else{fields.remove(key);}
                }
            }
        }
        if text(resolved,"dispatchOriginSource")!="AUTO"&&text(row,"dispatchOriginSource")!="AUTO"{continue;}
        if let Some(fields)=row.as_object_mut(){
            for key in ["dispatchOrigin","dispatchOriginSource","shippingCharges","shippingCharge","actualFreight"]{
                if let Some(value)=resolved.get(key){fields.insert(key.into(),value.clone());}
                else{fields.remove(key);}
            }
        }
        if let Some(items)=row.get_mut("items").and_then(Value::as_array_mut){
            for item in items{
                if let Some(quoted)=list(resolved,"items").iter().find(|i|text(i,"id")==text(item,"id")){
                    item["origin"]=quoted["origin"].clone();
                }
            }
        }
    }
}
fn project_dispatch_model(model:&mut Value,order:&Value){
    // A newly split quote must not replace the worksheet's trusted source rows.
    let rows=list(model,"rows");
    if list(order,"recipients").iter().any(|r|
        r["dispatchSplitFrom"].is_string()&&!rows.iter().any(|old|old["id"]==r["id"])){
        return;
    }
    project_dispatch_rows(&mut model["rows"],order);
    let mut moved=std::collections::HashMap::new();
    for row in model["rows"].as_array().into_iter().flatten(){
        let Some(source)=row["dispatchSplitFrom"].as_str()else{continue;};
        for item in list(row,"items"){
            if let Some(item)=item["id"].as_str(){
                moved.insert((source.to_owned(),item.to_owned()),row["id"].clone());
            }
        }
    }
    if let Some(assignments)=model["assignments"].as_object_mut(){
        for assignment in assignments.values_mut(){
            if let Some(target)=moved.get(&(text(assignment,"recipientId").to_owned(),text(assignment,"itemId").to_owned())){
                assignment["recipientId"]=target.clone();
            }
        }
    }
}

// Read-only preview from the SAME native quote as the intake pane.
// No arithmetic or default tariff is calculated in the worksheet renderer.
fn manual_view_quote(
    gateway:&dyn BandoGateway,order:&Value,model:&mut Value,keys:&[String],
    client_id:Option<&str>,previous:Option<&Value>
)->Option<Value>{
    let id=client_id?;
    let preview=rule(gateway,json!({
        "action":"preview_manual","order":order,"model":&*model,"assignmentOrder":keys
    })).ok()?;
    let mut updated=preview.get("order")?.clone();
    let state=gateway.load_business_state().ok()?;
    let company=crate::gateway::rules::is_direct_shipment(&updated)
        .then(||crate::gateway::rules::reception_retail_party(&state,&updated)).transpose().ok()?;
    let client=if let Some(company)=company.as_ref(){company}
        else{list(&state,"clients").iter().find(|client|text(client,"id")==id)?};
    crate::gateway::rules::resolve_reception_sales_channel(&state,&mut updated,client).ok()?;
    crate::gateway::rules::resolve_reception_dispatch(&state,&mut updated).ok()?;
    project_dispatch_model(model,&updated);
    let updated=&updated;
    let inputs=price_input_snapshot(updated);
    let basis=crate::pricing_basis::snapshot(&state,client,updated);
    if let Some(previous)=previous.filter(|quote|
        quote.get("manualViewInput")==Some(&inputs) &&
        quote.get("manualViewBasis")==Some(&basis)
    ){
        project_dispatch_model(model,&previous["order"]);
        return Some(previous.clone());
    }
    let mut quote=gateway.calculate_reception_edit_quote(
        json!({"order":updated,"state":&state,"client":client})).ok()?;
    project_dispatch_model(model,&quote["order"]);
    quote["orderId"]=order["id"].clone();
    quote["manualViewInput"]=inputs;
    quote["manualViewBasis"]=basis;
    Some(quote)
}

enum Outcome {
    Initial { order:Value, model:Value, assignment_order:Vec<String>,
        remote_rows:Vec<RemoteRow>,view_quote:Option<Value> },
    Updated { model:Value, assignment_order:Vec<String>,
        remote_rows:Vec<RemoteRow>,view_quote:Option<Value> },
    Applied { order:Value, model:Value, assignment_order:Vec<String>,
        quote:Option<Value>,quote_error:Option<String> },
}
pub enum Event {
    Closed,
    Applied { order_id:String,raw:String,order_type:String,client_id:Option<String>,
        direct_input:bool,model:Value,assignment_order:Vec<String>,order:Value,
        audit_before:Value,quote:Option<Value>,quote_error:Option<String> },
}

/// A direct in-place edit from the reception pane. The visible cell owns
/// focus and typing; the Rust business reducer remains the only mutation
/// authority. No modal or UI-side price/quantity calculation is used.
#[derive(Clone,Debug)]
pub struct InlineRequest {
    pub recipient_id:String,
    pub item_id:Option<String>,
    pub field:String,
    pub value:Value,
}
/// Native pricing depends on these ordered line/recipient values and
/// shipment/VAT options, NOT on recipient name, phone, note or OCR source
/// assignment metadata. This is a comparison of Rust business inputs only;
/// no monetary arithmetic is performed in the UI.
fn price_input_snapshot(order:&Value)->Value{
    let root=|name:&str|order.get(name).cloned().unwrap_or(Value::Null);
    let recipients=list(order,"recipients").iter().map(|recipient|{
        let get=|name:&str|recipient.get(name).cloned().unwrap_or(Value::Null);
        let items=list(recipient,"items").iter().map(|item|{
            let item_get=|name:&str|item.get(name).cloned().unwrap_or(Value::Null);
            json!({
                "id":item_get("id"),"productId":item_get("productId"),
                "variantId":item_get("variantId"),"quantity":item_get("quantity"),
                "unitPrice":item_get("unitPrice"),
                "manualUnitPrice":item_get("manualUnitPrice"),
                "origin":item_get("origin"),"freightCode":item_get("freightCode"),
                "shippingGroupId":item_get("shippingGroupId")
            })
        }).collect::<Vec<_>>();
        json!({
            "id":get("id"),"address":get("address"),"deliverySender":get("deliverySender"),
            "officialLocality":crate::gateway::rules::official_remote_locality(recipient),
            "dispatchOrigin":get("dispatchOrigin"),"dispatchOriginSource":get("dispatchOriginSource"),
            "freightCode":get("freightCode"),
            "shippingCharges":get("shippingCharges"),
            "quickDelivery":get("quickDelivery"),"fulfillmentMethod":get("fulfillmentMethod"),
            "shippingCharge":get("shippingCharge"),
            "remoteDelivery":get("remoteDelivery"),
            "vatDefault":get("vatDefault"),
            "lineVatOverrides":get("lineVatOverrides"),
            "vatOverride":get("vatOverride"),
            "vatRateBps":get("vatRateBps"),
            "items":items
        })
    }).collect::<Vec<_>>();
    json!({
        "salesChannelId":root("salesChannelId"),"applyVat":root("applyVat"),
        "vatRateBps":root("vatRateBps"),
        "freightCode":root("freightCode"),
        "recipients":recipients
    })
}

/// Convert a previously calculated, complete native quote back to the
/// worker response shape. No rules are duplicated and no amounts changed.
/// Explicit edits that affect any pricing input always call native Rust.
fn reuse_native_quote(saved:Option<&Value>,updated:&Value)->Option<Value>{
    let saved=saved?;
    if !saved.get("authorityRevision").is_some_and(Value::is_u64) ||
       !saved.get("pendingRecipients").is_some_and(Value::is_array) ||
       !saved.get("freightLines").is_some_and(Value::is_array) ||
       !saved.get("linePrices").and_then(Value::as_array)
           .is_some_and(|lines|lines.iter().all(|row|row.get("amount").is_some())) {
        return None;
    }
    let mut order=updated.clone();
    order["shippingFee"]=saved.get("shippingFee").cloned().unwrap_or(Value::Null);
    order["shippingVersion"]=saved.get("shippingVersion").cloned().unwrap_or(Value::Null);
    Some(json!({
        "order":order,"authorityRevision":saved["authorityRevision"],
        "pricingBasis":saved.get("pricingBasis"),
        "totals":{
            "subtotal":saved.get("subtotal"),
            "vat":saved.get("vatAmount"),"total":saved.get("total"),
            "pendingRecipients":saved.get("pendingRecipients")
        },
        "linePrices":saved.get("linePrices"),
        "freightLines":saved.get("freightLines")
    }))
}

/// Compose the existing native reducers on a temporary model. No intermediate
/// blank row is published, and the original evidence stays unassigned on error.
fn assign_new_manual_product(
    gateway:&dyn BandoGateway,payload:&Value
)->Result<Value,String>{
    let rid=text(payload,"recipientId");
    let iid=text(payload,"itemId");
    let id=text(payload,"id");
    let model=&payload["model"];
    let row=list(model,"rows").iter().position(|row|text(row,"id")==rid)
        .ok_or("배송 건을 확인하세요.")?;
    if rid.is_empty() || iid.is_empty() ||
        list(model,"rows").iter().any(|row|list(row,"items").iter().any(|item|text(item,"id")==iid)){
        return Err("신규 품목을 확인하세요.".into());
    }
    let target=ManualCellTarget{row,item:None,field:"newProduct".into()};
    manual_assignment_payload(model,id,&target)?;
    let added=rule(gateway,json!({
        "action":"add_manual_item","model":model,"order":payload["order"],
        "assignmentOrder":payload["assignmentOrder"],"recipientId":rid,"itemId":iid
    }))?;
    let mut assign=payload.clone();
    assign["action"]=json!("assign_manual_block");
    assign["assignmentOrder"]=added["assignmentOrder"].clone();
    assign["model"]=added.get("model").filter(|model|model.is_object())
        .ok_or("신규 품목을 생성하지 못했습니다.")?.clone();
    assign["cell"]=json!({"recipientId":rid,"itemId":iid,"field":"product"});
    let result=rule(gateway,assign)?;
    let bound=&result["model"]["assignments"][id];
    if text(bound,"recipientId")!=rid || text(bound,"itemId")!=iid || text(bound,"field")!="product"{
        return Err("신규 품목과 원문을 연결하지 못했습니다.".into());
    }
    Ok(result)
}

fn unresolved_assigned_product_source(model:&Value,rid:&str,iid:&str)->Option<String>{
    let item=list(model,"rows").iter().find(|row|text(row,"id")==rid)
        .and_then(|row|list(row,"items").iter().find(|item|text(item,"id")==iid))?;
    if !text(item,"productId").is_empty() && !text(item,"variantId").is_empty(){
        return None;
    }
    model["assignments"].as_object()?.iter().find(|(_,cell)|
        text(cell,"recipientId")==rid && text(cell,"itemId")==iid
            && text(cell,"field")=="product")
        .map(|(id,_)|id.clone())
}

/// Resolve an ambiguous dropped product using the shared item editor without
/// losing its source ownership. Both native steps are committed as one outcome.
fn resolve_dropped_manual_product(
    gateway:&dyn BandoGateway,payload:&Value
)->Result<Value,String>{
    let id=text(payload,"id");
    let cell=&payload["cell"];
    let bound=&payload["model"]["assignments"][id];
    if id.is_empty() || text(bound,"recipientId")!=text(cell,"recipientId")
        || text(bound,"itemId")!=text(cell,"itemId") || text(bound,"field")!="product"
        || !payload["product"].is_object(){
        return Err("상품 원문 연결을 확인하세요.".into());
    }
    let released=rule(gateway,json!({
        "action":"release_manual_block","model":payload["model"],
        "order":payload["order"],"assignmentOrder":payload["assignmentOrder"],
        "id":id,"clear":false
    }))?;
    let mut assign=payload.clone();
    assign["action"]=json!("assign_manual_block");
    assign["model"]=released["model"].clone();
    assign["assignmentOrder"]=released["assignmentOrder"].clone();
    let result=rule(gateway,assign)?;
    let bound=&result["model"]["assignments"][id];
    if text(bound,"recipientId")!=text(cell,"recipientId")
        || text(bound,"itemId")!=text(cell,"itemId") || text(bound,"field")!="product"{
        return Err("상품 선택 후 원문 연결을 유지하지 못했습니다.".into());
    }
    Ok(result)
}

fn add_selected_manual_product(
    gateway:&dyn BandoGateway,order:&Value,payload:&Value,selection:&Value,
    recipient_id:&str,keys:&Value
)->Result<Value,String>{
        // Build the row only in the temporary native model. A failed catalog
        // lookup or confirmation never returns an empty row to the order.
        let pid=selection["productId"].as_str()
            .filter(|id|!id.is_empty()).ok_or("추가할 상품을 선택하세요.")?;
        let vid=selection["variantId"].as_str()
            .filter(|id|!id.is_empty()).ok_or("추가할 상품 옵션을 선택하세요.")?;
        let state=if std::env::var_os("BANDO_EGUI_BUSINESS_DB")
            .is_some_and(|value|!value.is_empty()){
            gateway.load_business_state()?
        }else{gateway.load_catalog()?};
        let product=state["products"].as_array().into_iter().flatten()
            .find(|product|text(product,"id")==pid)
            .ok_or("선택한 상품이 최신 상품 목록에 없습니다.")?;
        let variants=product["variants"].as_array()
            .ok_or("등록된 판매 구성이 없습니다.")?;
        if product["requiresOption"]==true || product["active"]==false
            || variants.len()!=1 || text(&variants[0],"id")!=vid{
            return Err("등록된 독립 판매 상품을 다시 선택하세요.".into());
        }
        let iid=payload["itemId"].clone();
        let added=rule(gateway,payload.clone())?;
        let cell=json!({"recipientId":recipient_id,"itemId":iid,"field":"product"});
        let selected=rule(gateway,json!({
            "action":"set_manual_product","order":order,"model":added["model"],
            "assignmentOrder":added.get("assignmentOrder").unwrap_or(keys),"cell":cell,"value":text(product,"name"),
            "product":product,"state":state,"preserveExistingQuantity":true
        }))?;
        let item=selected["model"]["rows"].as_array().into_iter().flatten()
            .find(|row|text(row,"id")==recipient_id)
            .and_then(|row|row["items"].as_array()).into_iter().flatten()
            .find(|item|item["id"]==iid)
            .ok_or("추가된 상품 행을 확인할 수 없습니다.")?;
        if text(item,"productId")!=pid || text(item,"variantId")!=vid{
            return Err("선택한 상품을 주문 품목으로 확정하지 못했습니다.".into());
        }
        let quantity_cell=json!({"recipientId":recipient_id,
            "itemId":iid,"field":"quantity"});
        let draft=rule(gateway,json!({
            "action":"set_manual_quantity_draft","model":selected["model"],
            "assignmentOrder":selected["assignmentOrder"],
            "cell":quantity_cell,"value":"1"
        }))?;
        rule(gateway,json!({
            "action":"confirm_manual_quantity","model":draft["model"],
            "cell":quantity_cell,"assignmentOrder":draft["assignmentOrder"]
        }))
}

// A reducer's model and ordered links form one snapshot. Model-only edits
// may reuse the input order, but an explicit empty order clears the last link.
fn updated_assignment_order(result:&Value,previous:&Value)->Result<Vec<String>,String>{
    let error="수동 분류 원문 연결 순서가 일치하지 않습니다.";
    let links=result["model"]["assignments"].as_object().ok_or(error)?;
    let ids=result.get("assignmentOrder").unwrap_or(previous).as_array().ok_or(error)?;
    let mut seen=std::collections::HashSet::new();
    if ids.len()!=links.len(){return Err(error.into());}
    let mut keys=Vec::with_capacity(ids.len());
    for id in ids{
        let key=id.as_str().ok_or(error)?;
        if !links.contains_key(key)||!seen.insert(key){return Err(error.into());}
        keys.push(key.to_owned());
    }
    Ok(keys)
}

// Missing legacy order is unambiguous only with zero or one binding.
pub(crate) fn restored_assignment_order(saved:&Value)->Result<Vec<String>,String>{
    if saved.get("assignmentOrder").is_some(){
        return updated_assignment_order(saved,&Value::Null);
    }
    let links=saved.pointer("/model/assignments").and_then(Value::as_object)
        .ok_or("저장된 원문 연결 정보를 확인할 수 없습니다.")?;
    if links.len()>1{
        return Err("원문 연결 순서가 누락되어 여러 연결의 순서를 복원할 수 없습니다.".into());
    }
    updated_assignment_order(saved,&json!(links.keys().collect::<Vec<_>>()))
}

pub(crate) const FREIGHT_NEEDS_CLIENT:&str="거래처를 선택한 뒤 운임을 입력하세요.";

pub(crate) fn manual_freight_allowed(order_type:&str,client_id:Option<&str>)->bool{
    order_type=="RETAIL" || client_id.is_some_and(|id|!id.trim().is_empty())
}

pub fn apply_inline(
    gateway:&dyn BandoGateway,source:&WorkingReception,change:&InlineRequest
)->Result<Event,String>{
    apply_inline_with_selection(gateway,source,change,None)
}

pub(crate) fn apply_inline_with_selection(
    gateway:&dyn BandoGateway,source:&WorkingReception,change:&InlineRequest,selection:Option<&Value>
)->Result<Event,String>{
    if change.field=="shippingCharge"&&!manual_freight_allowed(&source.order_type,source.client_id.as_deref()){
        return Err(FREIGHT_NEEDS_CLIENT.into());
    }
    // A visible legacy/initial recognition cell may still carry its
    // document-local ID. Normalize the request with the SAME native rule
    // as the worksheet, including top-level add/remove and approval targets.
    // Already scoped IDs and direct/manual UUIDs remain unchanged.
    let (recipient_id,item_id)=scope_reception_edit_ids(
        &source.id,&change.recipient_id,change.item_id.as_deref()
    );
    let change=&InlineRequest{recipient_id,item_id,
        field:change.field.clone(),value:change.value.clone()};
    let direct_input=source.raw.trim().is_empty() &&
        source.manual_model.as_ref().is_some_and(|saved|text(saved,"mode")=="DIRECT");
    let order=if direct_input{
        native_direct_order(gateway,source)?
    }else{
        let evidence=current_recognition(source)
            .ok_or("현재 발주서 분석 결과가 없습니다.")?;
        native_order(gateway,source,evidence)?
    };
    let initial;
    let snapshot=if let Some(saved)=source.manual_model.as_ref(){
        saved
    }else{
        initial=rule(gateway,json!({
            "action":"initial_manual","order":&order,"assignmentOrder":[]
        }))?;
        &initial
    };
    let keys=restored_assignment_order(snapshot)?;
    let mut model=snapshot.get("model").filter(|v|v.is_object()).cloned()
        .ok_or("수취인 편집 작업본이 없습니다.")?;
    scope_manual_model_ids(&source.id,&mut model)?;
    let mut audit_before=json!({"model":&model,"assignmentOrder":&keys});
    let mut cell=json!({"recipientId":change.recipient_id,"field":change.field});
    if let Some(item)=change.item_id.as_deref(){cell["itemId"]=json!(item);}
    let action=if change.item_id.is_some(){
        match change.field.as_str(){
            "quantity"=>"native_confirm_quantity",
            "approveOne"=>"native_approve_one",
            "cancelApproval"=>"native_cancel_approval",
            "unitPrice"=>"set_manual_unit_price",
            "product"=>"set_manual_product",
            "removeItem"=>"remove_manual_item",
            _=>return Err("지원하지 않는 품목 입력 항목입니다.".into())
        }
    }else{
        match change.field.as_str(){
            "validationApproval"|"cancelValidationApproval"|"requestCustomerInquiry"|"cancelCustomerInquiry"=>"native_validation_approval",
            "addressReview"=>"resolve_address_review",
            "name"|"address"|"mobile"|"phone"|"note"|"deliverySender"|"addressDetail"=>"set_manual_recipient_field",
            "shippingCharge"|"dispatchOrigin"|"freightCode"|
            "remoteDelivery"|"vatOverride"|"quickDelivery"|"fulfillmentMethod"|"lineVatIncluded"=>"set_manual_delivery_option",
            "vatSettings"=>"set_manual_vat_settings",
            "addItem"=>"add_manual_item",
            _=>return Err("지원하지 않는 수취인 입력 항목입니다.".into())
        }
    };
    let mut payload=json!({
        "action":action,"order":&order,"model":&model,
        "assignmentOrder":&keys,"cell":cell,"value":change.value
    });
    if action=="add_manual_item"{
        payload["recipientId"]=json!(change.recipient_id);
        payload["itemId"]=json!(unique_id());
    }
    if action=="remove_manual_item"{
        payload["recipientId"]=json!(change.recipient_id);
        payload["itemId"]=json!(change.item_id.as_deref()
            .ok_or("삭제할 품목을 확인하세요.")?);
    }
    if action=="set_manual_product"{
        // React's product dialog sends a verified catalog row rather than
        // free text. Rust owns the independent variant, pricing and model.
        // An existing row retains its confirmed quantity and original source.
        if let Some(product)=change.value.get("product").filter(|v|v.is_object()){
            let title=product.get("name").and_then(Value::as_str)
                .or_else(||product.get("code").and_then(Value::as_str))
                .filter(|name|!name.trim().is_empty())
                .ok_or("선택한 상품에 이름이 없습니다.")?.to_owned();
            payload["value"]=json!(title);
            payload["product"]=product.clone();
            payload["preserveExistingQuantity"]=json!(true);
        }
        // Follow the original native editor's catalog/recognition path.
        let state=if std::env::var_os("BANDO_EGUI_BUSINESS_DB")
            .is_some_and(|value|!value.is_empty()){
            gateway.load_business_state()?
        }else{gateway.load_catalog()?};
        if let Some(pid)=change.value["recommendedProductId"].as_str(){
            let vid=change.value["recommendedVariantId"].as_str().unwrap_or("");
            let product=state["products"].as_array().into_iter().flatten()
                .find(|p|text(p,"id")==pid).ok_or("추천 상품이 최신 상품 목록에 없습니다.")?;
            if !bando_data_access::recommendable_product(product) ||
                product["requiresOption"]==true ||
                !product["variants"].as_array().is_some_and(|v|
                    v.len()==1 && text(&v[0],"id")==vid && !vid.is_empty()){
                return Err("판매중인 독립 상품을 다시 선택하세요.".into());
            }
            if let Some(group)=change.value["representativeGroupId"].as_str(){
                // Reuse the exact recommendation read against the current
                // draft and catalog. A changed representative or candidate
                // relation must not silently become an ordinary selection.
                let item=model["rows"].as_array().into_iter().flatten()
                    .find(|row|text(row,"id")==change.recipient_id)
                    .and_then(|row|row["items"].as_array()).into_iter().flatten()
                    .find(|item|Some(text(item,"id"))==change.item_id.as_deref())
                    .ok_or("대표모델 추천 대상 품목을 확인하세요.")?;
                if text(&item["match"],"kind")!="CATEGORY"{
                    return Err("대표모델 추천 근거가 변경되었습니다.".into());
                }
                let current=gateway.execute(ReadOperation::ReviewProductRecommendations,json!({
                    "state":&state,"kind":"MODEL_CHOICE","text":text(item,"raw"),
                    "clientId":text(&order,"clientId"),"candidateIds":item["match"]["productIds"],
                    "color":text(item,"color"),"refreshRecognition":true
                }))?;
                if !current.as_array().into_iter().flatten().any(|candidate|
                    text(candidate,"representativeGroupId")==group &&
                    text(candidate,"productId")==pid && text(candidate,"variantId")==vid){
                    return Err("대표모델 추천 근거가 변경되었습니다.".into());
                }
            }
            payload["value"]=json!(text(product,"name"));
            payload["product"]=product.clone();
            payload["preserveExistingQuantity"]=json!(true);
            payload["recommendedProduct"]=json!(true);
        }
        payload["state"]=state;
        payload["candidateIds"]=json!((0..20).map(|_|unique_id()).collect::<Vec<_>>());
    }
    if action=="resolve_address_review"&&!change.value["candidate"].is_null(){
        let row=model["rows"].as_array().into_iter().flatten()
            .find(|row|text(row,"id")==change.recipient_id)
            .ok_or("주소 보정 대상 수취인이 없습니다.")?;
        payload["verifiedAddress"]=crate::address_service::verify_review_candidate(row,&change.value)?;
    }
    let response=if change.field=="addressDetail"{
        apply_address_detail(gateway,payload)?
    }else if let Some(selection)=selection{
        apply_selected_address(gateway,payload,selection)?
    }else if action=="add_manual_item"{
        add_selected_manual_product(gateway,&order,&payload,&change.value,
            &change.recipient_id,&json!(keys))?
    }else if action=="native_validation_approval"{
        let actor=gateway.load_settings().ok()
            .and_then(|settings|settings.pointer("/settings/operatorName")
                .and_then(Value::as_str).map(str::trim)
                .filter(|name|!name.is_empty()).map(str::to_owned))
            .unwrap_or_else(||"사용자".to_owned());
        let mut approval_request=json!({
            "action":match change.field.as_str(){"validationApproval"=>"approve_current_information",
                "cancelValidationApproval"=>"cancel_current_information",
                "requestCustomerInquiry"=>"request_customer_inquiry",_=>"cancel_customer_inquiry"},
            "order":&order,"recipientId":change.recipient_id,
            "issueId":change.value["issueId"],"approvalBasis":change.value["approvalBasis"],
            "inquiryBasis":change.value["inquiryBasis"],
            "actor":actor,"now":chrono::Utc::now().to_rfc3339()
        });
        if change.value["approvalBasis"]["kind"]=="SALE_STATUS"||
            change.value["inquiryBasis"]["kind"]=="SALE_STATUS"{
            approval_request["state"]=gateway.load_catalog()?;
        }
        let approved=gateway.execute(ReadOperation::ApplyIssueAction,approval_request)?;
        if change.recipient_id.is_empty(){
            model["documentReviewApprovals"]=approved["order"]["documentReviewApprovals"].clone();
            json!({"model":model})
        }else{
        let row=approved["order"]["recipients"].as_array().into_iter().flatten()
            .find(|r|text(r,"id")==change.recipient_id.as_str())
            .ok_or("승인한 배송 정보를 확인할 수 없습니다.")?;
        let target=model["rows"].as_array_mut().and_then(|rows|rows.iter_mut()
            .find(|r|text(r,"id")==change.recipient_id.as_str()))
            .ok_or("승인할 배송 정보를 찾을 수 없습니다.")?;
        target["validationApprovals"]=row["validationApprovals"].clone();
        target["customerInquiries"]=row["customerInquiries"].clone();
        json!({"model":model})
        }
    }else if action=="native_approve_one" || action=="native_cancel_approval"{
        let rid=change.recipient_id.as_str();
        let iid=change.item_id.as_deref()
            .ok_or("수량 승인 대상 품목이 없습니다.")?;
        let chosen=model["rows"].as_array_mut()
            .and_then(|rows|rows.iter_mut().find(|row|
                text(row,"id")==rid))
            .and_then(|row|row["items"].as_array_mut())
            .and_then(|items|items.iter_mut().find(|item|
                text(item,"id")==iid))
            .ok_or("수량 승인 대상이 최신 주문에 없습니다.")?;
        if action=="native_approve_one"{
            // The authoritative Rust issue predicate decides eligibility.
            // Copy its exact approved item (including quantityApproval)
            // into the native manual model; never emulate approval in UI.
            let actor=gateway.load_settings().ok()
                .and_then(|settings|settings.pointer("/settings/operatorName")
                    .and_then(Value::as_str).map(str::trim)
                    .filter(|name|!name.is_empty()).map(str::to_owned))
                .unwrap_or_else(||"사용자".to_owned());
            let approved=gateway.execute(ReadOperation::ApplyIssueAction,json!({
                "action":"approve_missing_quantity","order":&order,
                "recipientId":rid,"itemId":iid,
                "actor":actor,"now":chrono::Utc::now().to_rfc3339()
            }))?;
            let approved_item=approved["order"]["recipients"].as_array()
                .into_iter().flatten().find(|row|text(row,"id")==rid)
                .and_then(|row|row["items"].as_array())
                .into_iter().flatten().find(|item|text(item,"id")==iid)
                .ok_or("확정한 수량이 현재 품목과 일치하지 않습니다.")?;
            *chosen=approved_item.clone();
        }else{
            // React cancels the provisional decision by deleting only its
            // approval record; the existing quantity stays unconfirmed.
            if chosen.get("quantityApproval").is_none_or(Value::is_null){
                return Err("취소할 잠정 승인 기록이 없습니다.".into());
            }
            chosen.as_object_mut().ok_or("품목 형식이 올바르지 않습니다.")?
                .remove("quantityApproval");
        }
        json!({"model":model})
    }else if action=="native_confirm_quantity"{
        let first=rule(gateway,json!({
            "action":"set_manual_quantity_draft","model":model,"assignmentOrder":&keys,
            "cell":payload["cell"],"value":payload["value"]
        }))?;
        rule(gateway,json!({
            "action":"confirm_manual_quantity","model":first["model"],
            "cell":payload["cell"],"assignmentOrder":first["assignmentOrder"]
        }))?
    }else{
        rule(gateway,payload)?
    };
    let keys=updated_assignment_order(&response,&json!(keys))?;
    let mut next=response.get("model").filter(|v|v.is_object())
        .ok_or("수정한 내용을 확인할 수 없습니다.")?.clone();
    if selection.is_none()&&action=="set_manual_recipient_field"&&change.field=="address"{
        crate::address_service::enrich_manual_edits(&order,&model,&mut next);
    }
    model=next;
    let status=rule(gateway,json!({
        "action":"manual_quantity_status","model":&model
    }))?;
    if status["pending"]==true{
        // Editing the next cell must not silently commit a partly confirmed
        // quantity. The draft still lives only in the native edit projection.
        // Other existing quantity issues can be resolved one field at a time.
    }
    let applied=rule(gateway,json!({
        "action":"preview_manual","order":&order,"model":&model,
        "assignmentOrder":&keys
    }))?;
    let mut updated=applied.get("order").filter(|v|v.is_object())
        .ok_or("수정한 주문 정보를 확인할 수 없습니다.")?.clone();
    let (quote,quote_error)=if let Some(id)=source.client_id.as_deref(){
        let result=(||->Result<Value,String>{
            let state=gateway.load_business_state()?;
            let company=crate::gateway::rules::is_direct_shipment(&updated)
                .then(||crate::gateway::rules::reception_retail_party(&state,&updated)).transpose()?;
            let client=if let Some(company)=company.as_ref(){company}
                else{state["clients"].as_array().and_then(|clients|
                clients.iter().find(|client|client["id"].as_str()==Some(id))
            ).ok_or("거래처의 가격 기준이 없습니다.")?};
            let basis=crate::pricing_basis::snapshot(&state,client,&updated);
            // The native PRICE MASTER must also be unchanged. An unrelated
            // database revision does not alter this order-scoped dependency.
            if price_input_snapshot(&order)==price_input_snapshot(&updated) &&
               source.pricing_preview.as_ref().is_some_and(|saved|
                   saved.get("pricingBasis")==Some(&basis)) {
                if let Some(reused)=reuse_native_quote(
                    source.pricing_preview.as_ref(),&updated
                ){return Ok(reused);}
            }
            let mut projected=gateway.calculate_reception_edit_quote(
                json!({"order":&updated,"state":&state,"client":client})
            )?;
            projected["authorityRevision"]=state.get("revision").cloned()
                .unwrap_or(Value::Null);
            let quoted_basis=crate::pricing_basis::snapshot(
                &state,client,projected.get("order").unwrap_or(&updated)
            );
            projected["pricingBasis"]=quoted_basis;
            Ok(projected)
        })();
        match result{
            Ok(quote)=>(Some(quote),None),
            Err(error)=>(None,Some(format!("금액 재계산에 실패했습니다: {error}")))
        }
    }else{(None,None)};
    // Carry only the successful review action and its target alongside the
    // existing audit snapshot. A directory selection is not a raw binding.
    if action=="resolve_address_review"{
        audit_before["addressReviewAction"]=json!({
            "kind":if change.value["candidate"].is_null(){"KEEP_SOURCE"}else{"APPLY_CANDIDATE"},
            "recipientId":change.recipient_id
        });
    }
    if let Some(quoted)=quote.as_ref(){project_dispatch_model(&mut model,&quoted["order"]);project_dispatch_rows(&mut updated["recipients"],&quoted["order"]);}
    Ok(Event::Applied{
        order_id:source.id.clone(),raw:source.raw.clone(),
        order_type:source.order_type.clone(),client_id:source.client_id.clone(),
        direct_input,audit_before,
        model,assignment_order:keys,
        order:updated,quote,quote_error
    })
}

// Immutable display snapshot: one model copy per native edit/undo, not
// per render. The actual reducer and save payload continue to own self.model.
struct ManualRenderData{
    model:Value,
    spans:Vec<source_highlight::LinkedSpan>,
    assigned_ids:std::collections::HashSet<String>,
    pending_count:usize,
    recommendations:std::cell::RefCell<Option<(String,std::rc::Rc<Vec<ManualCellTarget>>)>>,
}
impl ManualRenderData{
    fn new(raw:&str,model:&Value)->Self{
        let assignments=model.get("assignments").unwrap_or(&Value::Null);
        let spans=source_highlight::collect_manual(raw,list(model,"rows"),list(model,"blocks"),assignments);
        let assigned_ids=assignments.as_object().map(|map|map.iter()
            .filter(|(_,cell)|cell.is_object()).map(|(id,_)|id.to_owned()).collect()).unwrap_or_default();
        Self{model:model.clone(),spans,assigned_ids,pending_count:model_pending_quantity_count(model),
            recommendations:std::cell::RefCell::new(None)}
    }
    fn recommendations(&self,source:&str)
        ->std::rc::Rc<Vec<ManualCellTarget>>{
        let mut cached=self.recommendations.borrow_mut();
        if let Some((id,rows))=cached.as_ref(){
            if id==source{return rows.clone();}
        }
        let rows=std::rc::Rc::new(manual_assignment_recommendations(&self.model,source));
        *cached=Some((source.to_owned(),rows.clone()));
        rows
    }
}
pub struct ManualWorkspace {
    pub order_id:String,
    direct_input:bool,
    raw:String,
    order_type:String,
    client_id:Option<String>,
    gateway:Arc<dyn BandoGateway>,
    base_order:Option<Value>,
    audit_before:Option<Value>,
    cached_quote:Option<Value>,
    model:Option<Value>,
    render_data:Option<std::rc::Rc<ManualRenderData>>,
    assignment_order:Vec<String>,
    remote_rows:Vec<RemoteRow>,
    view_quote:Option<Value>,
    selected_recipient:usize,
    selected_item:Option<String>,
    selected_field:String,
    assignment_gesture:ManualAssignmentGesture,
    edit_text:String,
    focus_editor:bool,
    active_editor_id:Option<egui::Id>,
    sender_panel:crate::delivery_information::SenderPanel,
    address_popup:Option<(String,String,crate::address_search_popup::AddressSearchPopup)>,
    editor_click_at:Option<egui::Pos2>,
    pending_click_at:Option<egui::Pos2>,
    row_count_text:String,
    shipment_navigation_highlight_until:Option<f64>,
    history:Vec<ManualHistoryFrame>,
    pending_select_after_apply:Option<ManualCellTarget>,
    advance_after_apply:Option<CellNavigationKey>,
    last_action:Option<String>,
    action_pending:bool,
    confirm_discard:bool,
    confirm_apply:bool,
    item_detail:Option<ItemEditor>,
    pending_item_detail:Option<(String,String)>,
    detail_write_pending:bool,
    add_product_picker:Option<(String,crate::product_manager::ProductManager)>,
    item_remove_confirmation:Option<(String,String)>,
    remove_recipient_pending:Option<String>,
    remove_recipient_target:Option<usize>,
    reset_pending:bool,
    receiver:Option<Receiver<Result<Outcome,String>>>,
    error:Option<String>,
    dirty:bool,
    applied:Option<(Value,Option<Value>,Option<String>)>,
}


/// Exact content-first geometry for the manual worksheet. The recipient card
/// uses four 36pt rows; the freight card keeps its established 340pt minimum.
/// Keeping this arithmetic beside the renderer prevents the modal from
/// reserving a full-screen body after the visible cards have ended.
fn manual_recipient_card_height()->f32{
    theme::RECEPTION_RECIPIENT_SECTION_HEIGHT
}

fn manual_workspace_header_height()->f32{
    crate::popup::modal_master_header_with_toolbar_height()
}

fn manual_workspace_columns_height()->f32{
    manual_recipient_card_height()
        +crate::ui_layout::RECEPTION_STACKED_CARD_GAP
        +theme::MANUAL_ITEMS_CARD_MIN_HEIGHT
}

fn manual_workspace_dialog_size(work_area:egui::Rect,direct_input:bool)->egui::Vec2{
    let max_width=if direct_input{theme::DIRECT_INPUT_DIALOG_MAX_WIDTH}else{theme::MANUAL_DIALOG_MAX_WIDTH};
    let width=(work_area.width()-theme::MANUAL_DIALOG_SIDE_GAP).min(max_width).max(0.0);
    // Status and shipment count sit below the shared title divider.
    // The card body begins one 12pt master gap below the toolbar.
    let body=manual_workspace_columns_height();
    let frame_chrome=2.0*(theme::MODAL_PANEL_PADDING_Y+theme::FRAME_STROKE_WIDTH);
    let fixed_chrome=frame_chrome+manual_workspace_header_height()
        +2.0*theme::MODAL_MASTER_WORKSPACE_GAP+theme::MODAL_FOOTER_HEIGHT;
    let height=(body+fixed_chrome).min(work_area.height()).max(1.0);
    egui::vec2(width,height)
}

fn manual_workspace_content_width(available_width:f32,reception_source_width:f32)->f32{
    available_width.max(
        reception_source_width.max(theme::MANUAL_SOURCE_MIN_WIDTH)
            +theme::MANUAL_SHEET_MIN_WIDTH+theme::MANUAL_COLUMN_GAP
    )
}

fn manual_workspace_content_width_for_mode(
    available_width:f32,reception_source_width:f32,direct_input:bool
)->f32{
    if direct_input{
        available_width.max(theme::MANUAL_SHEET_MIN_WIDTH)
    }else{
        manual_workspace_content_width(available_width,reception_source_width)
    }
}

/// Match Reception: an ancestor horizontal ScrollArea exists only when the
/// minimum workspace columns cannot fit. A full-width ScrollArea can leave a
/// long hover-only scrollbar even when the panels already fit the viewport.
fn manual_workspace_needs_horizontal_scroll(viewport_width:f32,content_width:f32)->bool{
    content_width>viewport_width+0.5
}

fn manual_source_panel_width(reception_source_width:f32,content_width:f32)->f32{
    let maximum=(content_width-theme::MANUAL_SHEET_MIN_WIDTH
        -theme::MANUAL_COLUMN_GAP).max(theme::MANUAL_SOURCE_MIN_WIDTH);
    reception_source_width.max(theme::MANUAL_SOURCE_MIN_WIDTH).min(maximum)
}

impl ManualWorkspace {
    pub fn new(source:WorkingReception,gateway:Arc<dyn BandoGateway>,ctx:Context)->Self {
        Self::build(source,gateway,ctx,false)
    }
    pub fn new_direct(source:WorkingReception,gateway:Arc<dyn BandoGateway>,ctx:Context)->Self {
        Self::build(source,gateway,ctx,true)
    }
    fn build(source:WorkingReception,gateway:Arc<dyn BandoGateway>,ctx:Context,direct_input:bool)->Self{
        let (tx,rx)=mpsc::channel();
        let row=source.clone();
        let service=Arc::clone(&gateway);
        thread::spawn(move||{
            let result=(||->Result<Outcome,String>{
                let (order,mut model,mut keys)=if direct_input{
                    let order=native_direct_order(service.as_ref(),&row)?;
                    let initial=rule(service.as_ref(),json!({
                        "action":"initial_manual","order":order,
                        "assignmentOrder":row.manual_model.as_ref()
                            .and_then(|saved|saved.get("assignmentOrder"))
                            .cloned().unwrap_or_else(||json!([]))
                    }))?;
                    let model=initial.get("model").filter(|v|v.is_object())
                        .ok_or("직접 입력을 준비하지 못했습니다.")?.clone();
                    let keys=initial.get("assignmentOrder").and_then(Value::as_array)
                        .ok_or("발주원문 분류 순서를 확인할 수 없습니다.")?.iter()
                        .map(|v|v.as_str().map(str::to_owned).ok_or("발주원문 분류 정보를 확인할 수 없습니다.".to_owned()))
                        .collect::<Result<Vec<_>,_>>()?;
                    (order,model,keys)
                }else{
                    let recognition=current_recognition(&row)
                        .ok_or("현재 발주서의 분석 결과가 없습니다.")?;
                    let order=native_order(service.as_ref(),&row,recognition)?;
                    let initial=rule(service.as_ref(),json!({
                        "action":"initial_manual","order":order,
                        "assignmentOrder":row.manual_model.as_ref()
                            .map(restored_assignment_order).transpose()?.unwrap_or_default()
                    }))?;
                    let model=initial.get("model").filter(|v|v.is_object())
                        .ok_or("수동 분류를 준비하지 못했습니다.")?.clone();
                    let keys=initial.get("assignmentOrder").and_then(Value::as_array)
                        .ok_or("발주원문 분류 순서를 확인할 수 없습니다.")?.iter()
                        .map(|v|v.as_str().map(str::to_owned).ok_or("발주원문 분류 정보를 확인할 수 없습니다.".to_owned()))
                        .collect::<Result<Vec<_>,_>>()?;
                    (order,model,keys)
                };
                // Only the user-opened editor creates a blank row when
                // recognition could not construct a shipment. Reuse the
                // same existing native resize operation as direct input.
                if list(&model,"rows").is_empty(){
                    let resized=rule(service.as_ref(),json!({
                        "action":"resize_manual_rows","model":model,"count":1,
                        "newRecipientIds":[unique_id()],"assignmentOrder":keys
                    }))?;
                    model=resized.get("model").filter(|v|v.is_object())
                        .ok_or("새 배송 건을 준비하지 못했습니다.")?.clone();
                    keys=resized.get("assignmentOrder").and_then(Value::as_array)
                        .ok_or("배송 정보의 순서를 확인할 수 없습니다.")?.iter()
                        .map(|v|v.as_str().map(str::to_owned).ok_or("발주원문 분류 정보를 확인할 수 없습니다.".to_owned()))
                        .collect::<Result<Vec<_>,_>>()?;
                }
                let remote_rows=resolve_remote_rows(service.as_ref(),&model);
                let view_quote=manual_view_quote(
                    service.as_ref(),&order,&mut model,&keys,row.client_id.as_deref(),None
                );
                Ok(Outcome::Initial{order,model,assignment_order:keys,remote_rows,view_quote})
            })();
            let _=tx.send(result);
            ctx.request_repaint();
        });
        Self {
            order_id:source.id,direct_input,raw:source.raw,order_type:source.order_type,
            client_id:source.client_id,gateway,base_order:None,audit_before:None,
            cached_quote:source.pricing_preview,model:None,render_data:None,
            assignment_order:Vec::new(),remote_rows:Vec::new(),view_quote:None,
            selected_recipient:0,selected_item:None,selected_field:"name".into(),
            assignment_gesture:ManualAssignmentGesture::default(),
            edit_text:String::new(),focus_editor:false,active_editor_id:None,address_popup:None,sender_panel:Default::default(),
            editor_click_at:None,pending_click_at:None,
            row_count_text:"1".into(),
            shipment_navigation_highlight_until:None,
            history:Vec::new(),pending_select_after_apply:None,
            advance_after_apply:None,last_action:None,action_pending:false,
            confirm_discard:false,confirm_apply:false,
            item_detail:None,pending_item_detail:None,detail_write_pending:false,
            add_product_picker:None,item_remove_confirmation:None,
            remove_recipient_pending:None,remove_recipient_target:None,reset_pending:false,
            receiver:Some(rx),error:None,dirty:false,applied:None,
        }
    }
    /// Open the existing native editor on the recipient currently selected
    /// in the main intake pane, not silently on the first shipment.
    pub fn focus_recipient(&mut self,index:usize){
        self.focus_cell(index,None,"name");
    }
    fn manual_freight_allowed(&self)->bool{
        manual_freight_allowed(&self.order_type,self.client_id.as_deref())
    }

    pub fn focus_cell(&mut self,index:usize,item:Option<String>,field:&str){
        if field=="shippingCharge"&&!self.manual_freight_allowed(){return;}
        // Called before the asynchronous native model is initialized. The
        // Initial outcome then loads this exact cell's current value.
        let same_cell=self.selected_recipient==index &&
            self.selected_item.as_ref()==item.as_ref() &&
            self.selected_field==field;
        if !same_cell {self.last_action=None;}
        self.selected_recipient=index;
        self.selected_item=item;
        self.selected_field=field.to_owned();
        self.focus_editor=true;
    }
    #[cfg(test)]
    pub(crate) fn assignment_test_snapshot(&self)->Value {
        json!({"busy":self.busy(),"error":self.error,"selected":self.selected_recipient,
            "source":self.assignment_gesture.active_source(),"model":self.model,
            "itemDetail":self.item_detail.is_some(),"focus":self.focus_editor})
    }
    fn busy(&self)->bool {self.receiver.is_some()}

    fn open_item_detail(&mut self,rid:&str,iid:&str,ctx:&Context){
        if self.busy() || self.nested_modal_window_id().is_some()
            || self.edit_text!=self.current_value(){return;}
        let Some(item)=self.model.as_ref().and_then(|model|
            list(model,"rows").iter().find(|row|text(row,"id")==rid)
        ).and_then(|row|list(row,"items").iter().find(|item|text(item,"id")==iid)).cloned()
        else{return;};
        let price=item.get("manualUnitPrice").and_then(Value::as_i64)
            .or_else(||self.view_quote.as_ref().and_then(|quote|crate::quoted_item_line(quote,iid))
                .and_then(|line|line["unitPrice"].as_i64()))
            .or_else(||item.get("unitPrice").and_then(Value::as_i64));
        self.assignment_gesture.clear();
        self.focus_editor=false;
        if let Some(id)=self.active_editor_id.take(){ctx.memory_mut(|m|m.surrender_focus(id));}
        self.item_detail=Some(ItemEditor::new(
            self.order_id.clone(),self.raw.clone(),rid.to_owned(),item,
            self.client_id.clone().unwrap_or_default(),price
        ).for_manual_draft());
        ctx.request_repaint();
    }

    fn product_dialog_open(&self)->bool{
        self.item_detail.is_some() || self.add_product_picker.is_some()
            || self.item_remove_confirmation.is_some()
    }

    pub(crate) fn address_search_open(&self)->bool{self.address_popup.is_some()||self.sender_panel.searching()}
    fn nested_modal_window_id(&self)->Option<&'static str>{
        if self.address_popup.is_some()||self.sender_panel.searching(){return Some("shared-address-search");}
        if let Some(detail)=self.item_detail.as_ref(){return Some(detail.top_window_id());}
        if self.add_product_picker.is_some(){return Some("manual-add-product-picker");}
        if self.item_remove_confirmation.is_some(){return Some("reception-item-delete-confirm");}
        nested_modal_id(
            self.product_dialog_open(),
            self.remove_recipient_pending.is_some(),
            self.reset_pending,
            self.confirm_apply,
            self.confirm_discard,
        )
    }

    fn poll(&mut self) {
        let received=self.receiver.as_ref().map(|r|r.try_recv());
        match received {
            Some(Ok(Ok(Outcome::Initial{
                order,model,assignment_order,remote_rows,view_quote
            })))=>{
                self.view_quote=view_quote;
                self.base_order=Some(order);
                self.audit_before=Some(json!({"model":&model,"assignmentOrder":&assignment_order}));
                self.remote_rows=remote_rows;
                let count=list(&model,"rows").len();
                self.row_count_text=count.to_string();
                self.selected_recipient=self.selected_recipient.min(count.saturating_sub(1));
                self.render_data=None;
                self.model=Some(model);
                self.assignment_order=assignment_order;
                self.receiver=None;
                self.edit_text=self.current_value();
                self.focus_editor=true;
            }
            Some(Ok(Ok(Outcome::Updated{
                model,assignment_order,remote_rows,view_quote
            })))=>{
                let advance_to_missing=self.last_action.as_deref()==Some("assign_manual_block")
                    && self.selected_item.is_none()
                    && ["name","address","mobile"].contains(&self.selected_field.as_str());
                if let Some(previous)=self.model.as_ref(){
                    push_manual_history(&mut self.history,ManualHistoryFrame{
                        model:previous.clone(),
                        assignment_order:self.assignment_order.clone(),
                        remote_rows:self.remote_rows.clone(),
                        view_quote:self.view_quote.clone(),
                        selected_recipient:self.selected_recipient,
                        selected_item:self.selected_item.clone(),
                        selected_field:self.selected_field.clone(),
                    });
                }
                self.remote_rows=remote_rows;
                self.view_quote=view_quote;
                self.render_data=None;
                self.model=Some(model);
                self.assignment_order=assignment_order;
                let count=self.model.as_ref().map(|m|list(m,"rows").len()).unwrap_or(0);
                self.row_count_text=count.to_string();
                self.selected_recipient=self.selected_recipient.min(count.saturating_sub(1));
                if self.last_action.as_deref()==Some("assign_new_manual_product"){
                    // The history snapshot above retains the previous selection.
                    self.selected_item=None;
                    self.selected_field="name".into();
                }
                if self.selected_item.as_ref().is_some_and(|id|
                    !self.model.as_ref().is_some_and(|m|
                        list(m,"rows").get(self.selected_recipient).is_some_and(|r|
                            list(r,"items").iter().any(|item|text(item,"id")==id)
                        )
                    )
                ){
                    self.selected_item=None;
                    self.selected_field="name".into();
                }
                self.dirty=true;
                self.error=None;
                self.receiver=None;
                self.action_pending=false;
                self.edit_text=self.current_value();
                if self.detail_write_pending{
                    self.detail_write_pending=false;
                    self.item_detail=None;
                }
                if let Some(target)=self.pending_select_after_apply.take(){
                    let click_at=self.pending_click_at.take();
                    let valid=self.model.as_ref().is_some_and(|model|
                        manual_worksheet_cells(model,self.manual_freight_allowed()).iter().any(|(cell,meta)|cell==&target && meta.enabled)
                    );
                    if valid {
                        self.select_cell(target.row,target.item,&target.field);
                        self.editor_click_at=click_at;
                        if self.last_action.as_deref()==Some("assign_new_manual_product"){
                            self.pending_item_detail=self.model.as_ref().and_then(|model|{
                                let row=list(model,"rows").get(self.selected_recipient)?;
                                let iid=self.selected_item.as_deref()?;
                                let item=list(row,"items").iter().find(|item|text(item,"id")==iid)?;
                                (text(item,"productId").is_empty() || text(item,"variantId").is_empty())
                                    .then(||(text(row,"id").to_owned(),iid.to_owned()))
                            });
                        }
                    }
                }else if let Some(navigation)=self.advance_after_apply.take(){
                    self.move_selection(navigation);
                }else if advance_to_missing {
                    if let Some(target)=self.model.as_ref().and_then(|model|
                        next_missing_recipient_cell(
                            model,self.selected_recipient,&self.selected_field
                        )
                    ){
                        self.select_cell(target.row,target.item,&target.field);
                    }
                }
            }
            Some(Ok(Ok(Outcome::Applied{
                order,model,assignment_order,quote,quote_error
            })))=>{
                self.render_data=None;
                self.model=Some(model);
                self.assignment_order=assignment_order;
                self.applied=Some((order,quote,quote_error));
                self.receiver=None;
            }
            Some(Ok(Err(error)))=>{
                if self.detail_write_pending{
                    if let Some(detail)=self.item_detail.as_mut(){detail.report_error(error.clone());}
                    self.detail_write_pending=false;
                }
                self.pending_item_detail=None;
                self.error=Some(error);
                if self.edit_text!=self.current_value(){self.focus_editor=true;}
                self.advance_after_apply=None;
                self.pending_select_after_apply=None;
                self.pending_click_at=None;
                if self.action_pending {self.last_action=None;}
                self.action_pending=false;
                self.receiver=None;
            }
            Some(Err(mpsc::TryRecvError::Disconnected))=>{
                self.error=Some("수동 분류가 중단됐습니다. 입력 내용을 확인해 주세요.".into());
                if self.detail_write_pending{
                    if let Some(detail)=self.item_detail.as_mut(){
                        detail.report_error("수동 분류가 중단됐습니다. 입력 내용을 확인해 주세요.".into());
                    }
                    self.detail_write_pending=false;
                }
                self.pending_item_detail=None;
                self.advance_after_apply=None;
                self.pending_select_after_apply=None;
                self.pending_click_at=None;
                if self.action_pending {self.last_action=None;}
                self.action_pending=false;
                self.receiver=None;
            }
            _=>{}
        }
    }
    fn select_cell(&mut self,row:usize,item:Option<String>,field:&str) {
        if field=="shippingCharge"&&!self.manual_freight_allowed(){return;}
        if self.edit_text!=self.current_value() {
            self.error=Some("입력 중인 내용을 먼저 반영하세요.".into());
            return;
        }
        if field=="address" && item.is_none() && self.model.as_ref()
            .and_then(|m|list(m,"rows").get(row)).and_then(crate::address_search_popup::AddressParts::restore).is_none(){
            self.focus_editor=false;
            self.active_editor_id=None;
            self.error=Some("확정된 주소는 주소 검색에서 변경하세요.".into());
            return;
        }
        self.selected_recipient=row;
        self.selected_item=item;
        self.selected_field=field.to_owned();
        self.edit_text=self.current_value();
        self.active_editor_id=None;
        self.editor_click_at=None;
        self.focus_editor=true;
    }

    fn undo(&mut self){
        if self.busy() || self.product_dialog_open() ||
            self.remove_recipient_pending.is_some() || self.reset_pending ||
            self.confirm_apply || self.confirm_discard {return;}
        if self.edit_text!=self.current_value(){
            self.edit_text=self.current_value();
            self.error=None;
            return;
        }
        let cancel_product=matches!(
            self.last_action.as_deref(),
            Some("set_manual_product"|"assign_manual_block")
        );
        let Some(frame)=self.history.pop() else {
            self.error=Some("되돌릴 수 있는 변경사항이 없습니다.".into());
            return;
        };
        self.render_data=None;
        self.model=Some(frame.model);
        self.assignment_order=frame.assignment_order;
        self.remote_rows=frame.remote_rows;
        self.view_quote=frame.view_quote;
        self.selected_recipient=frame.selected_recipient;
        self.selected_item=frame.selected_item;
        self.selected_field=if cancel_product{
            "product".into()
        }else{frame.selected_field};
        let count=self.model.as_ref().map(|model|list(model,"rows").len()).unwrap_or(0);
        self.selected_recipient=self.selected_recipient.min(count.saturating_sub(1));
        self.row_count_text=count.to_string();
        if self.selected_item.as_ref().is_some_and(|id|
            !self.model.as_ref().is_some_and(|model|
                list(model,"rows").get(self.selected_recipient).is_some_and(|row|
                    list(row,"items").iter().any(|item|text(item,"id")==id)
                )
            )
        ){
            self.selected_item=None;
            self.selected_field="name".into();
        }
        self.edit_text=self.current_value();
        self.dirty=true;
        self.error=None;
        self.focus_editor=true;
        self.last_action=None;
        self.action_pending=false;
    }

    fn move_selection(&mut self,navigation:CellNavigationKey){
        let Some(model)=self.model.as_ref() else{return};
        let current=ManualCellTarget{
            row:self.selected_recipient,item:self.selected_item.clone(),
            field:self.selected_field.clone()
        };
        let Some(target)=manual_navigation_target(
            model,&current,navigation,self.manual_freight_allowed()
        ) else{
            if navigation.commits_at_boundary(){
                self.active_editor_id=None;
                self.focus_editor=false;
            }
            return;
        };
        self.select_cell(target.row,target.item,&target.field);
    }

    fn current_value(&self)->String {
        let Some(model)=self.model.as_ref() else{return String::new()};
        let Some(row)=list(model,"rows").get(self.selected_recipient) else {
            return String::new();
        };
        if let Some(id)=&self.selected_item {
            let Some(item)=list(row,"items").iter().find(|v|text(v,"id")==id)
                else{return String::new()};
            return match self.selected_field.as_str(){
                "quantity"=>item.get("quantity").and_then(Value::as_i64)
                    .map(|n|n.to_string()).unwrap_or_default(),
                "unitPrice"=>item.get("manualUnitPrice")
                    .or_else(||item.get("unitPrice"))
                    .and_then(Value::as_i64)
                    .or_else(||self.view_quote.as_ref()
                        .and_then(|quote|crate::quoted_item_line(quote,id))
                        .and_then(|line|line["unitPrice"].as_i64()))
                    .map(crate::input::money_edit_text).unwrap_or_default(),
                _=>text(item,"name").to_owned()
            };
        }
        if self.selected_field=="shippingCharge"{
            return crate::quoted_billable_freight(self.view_quote.as_ref(),row)
                .map(crate::input::money_edit_text).unwrap_or_default();
        }
        if self.selected_field=="address" {return crate::address_search_popup::AddressParts::restore(row).map(|p|p.detail).unwrap_or_default();}
        text(row,&self.selected_field).to_owned()
    }

    // A selected assignment target is not necessarily an active editor.
    fn cell_editor_open(&self)->bool{
        self.focus_editor || self.active_editor_id.is_some()
    }

    /// Overlay the approved Reception TextEdit on the already allocated
    /// recipient/item/freight cell. Editing never changes row geometry.
    fn selected_cell_editor_on_rect(
        &mut self,ui:&mut egui::Ui,rect:egui::Rect,visible:egui::Rect,active:impl Into<crate::input::RecipientEditorState>,busy:bool
    )->(egui::Response,Option<CellNavigationKey>,bool){
        let slot=egui::Id::new(("manual-worksheet-editor",self.selected_recipient,
            self.selected_item.as_deref(),self.selected_field.as_str()));
        let navigation=if !self.focus_editor && self.active_editor_id.is_some() && !busy &&
            !self.confirm_apply && !self.confirm_discard &&
            !self.product_dialog_open() && self.remove_recipient_pending.is_none()
            && !self.reset_pending {
            cell_navigation::consume_worksheet_navigation_before_editor(ui.ctx(),slot)
        }else{None};
        let focus=self.focus_editor && !busy &&
            !self.confirm_apply && !self.confirm_discard &&
            !self.product_dialog_open() &&
            self.remove_recipient_pending.is_none() && !self.reset_pending;
        let click_at=if focus{self.editor_click_at.take()}else{None};
        let mut step_interaction=false;
        let response=if self.selected_item.is_none() {
            if self.selected_field=="shippingCharge" {
                crate::input::reception_freight_inline_cell_editor(
                    ui,rect,&mut self.edit_text,focus,click_at
                )
            }else{
                crate::input::reception_recipient_inline_cell_editor(
                    ui,rect,visible,&mut self.edit_text,focus,click_at,
                    matches!(self.selected_field.as_str(),"mobile"|"phone"),
                    active
                )
            }
        }else if matches!(self.selected_field.as_str(),"quantity"|"unitPrice"){
            let (input,step)=crate::input::reception_item_numeric_editor(
                ui,rect,&mut self.edit_text,focus,click_at,
                if self.selected_field=="quantity"{crate::input::ReceptionNumericCell::Quantity}
                else{crate::input::ReceptionNumericCell::Money}
            );
            step_interaction=step;
            input
        }else{
            crate::input::reception_inline_cell_editor(
                ui,rect,&mut self.edit_text,focus,click_at
            )
        };
        cell_navigation::remember_worksheet_editor(ui.ctx(),slot,response.id);
        self.active_editor_id=Some(response.id);
        if focus {
            ui.scroll_to_rect(rect,Some(egui::Align::Center));
            self.focus_editor=false;
        }
        // Preserve the assignment target while dismissing its editing
        // overlay. Blank-space clicks must end editing even if egui kept focus.
        let numeric=matches!(self.selected_field.as_str(),"quantity"|"unitPrice"|"shippingCharge");
        // Pointer-down is not a completed click. Starting a native save
        // before release would disable the destination hit target.
        let (pointer_down,outside)=ui.input(|input|(
            input.pointer.any_down(),
            input.pointer.any_released() &&
                input.pointer.interact_pos().is_some_and(|pos|!visible.contains(pos))));
        let blurred=if numeric{
            crate::input::reception_numeric_edit_finished(&response,step_interaction)
        }else{cell_navigation::worksheet_blur_finished(&response,false)};
        let finished=!focus && !busy && !pointer_down && navigation.is_none() && !step_interaction
            && (blurred || outside);
        if finished{
            ui.ctx().memory_mut(|memory|memory.surrender_focus(response.id));
            self.active_editor_id=None;
            self.focus_editor=false;
        }
        (response,navigation,finished)
    }

    fn queue_cell_navigation(
        &mut self,navigation:CellNavigationKey,
        submit_direct:&mut bool,navigate_now:&mut Option<CellNavigationKey>
    ){
        let current=ManualCellTarget{
            row:self.selected_recipient,item:self.selected_item.clone(),field:self.selected_field.clone()
        };
        // Unchanged empty quantities can remain pending while navigating.
        let has_target=self.model.as_ref().is_some_and(|model|
            manual_navigation_target(model,&current,navigation,self.manual_freight_allowed()).is_some());
        if !has_target && !navigation.commits_at_boundary(){return;}
        let needs_commit=self.edit_text!=self.current_value() ||
            (self.selected_field=="quantity" && navigation.commits_at_boundary()
                && self.edit_text.trim().parse::<i64>().is_ok_and(|q|q>0));
        if needs_commit{
            *submit_direct=true;
            self.pending_select_after_apply=None;
            self.pending_click_at=None;
            self.advance_after_apply=Some(navigation);
        }else{
            *navigate_now=Some(navigation);
        }
    }

    fn queue_cell_selection(
        &mut self,target:ManualCellTarget,click_at:Option<egui::Pos2>,submit_direct:&mut bool
    ){
        let same=self.cell_editor_open() && target.row==self.selected_recipient
            && target.item==self.selected_item && target.field==self.selected_field;
        match cell_navigation::cell_switch(same,self.edit_text!=self.current_value()){
            cell_navigation::CellSwitch::KeepCurrent=>{},
            cell_navigation::CellSwitch::CommitThenOpen=>{
                self.advance_after_apply=None;
                self.pending_select_after_apply=Some(target);
                self.pending_click_at=click_at;
                *submit_direct=true;
            },
            cell_navigation::CellSwitch::OpenNow=>{
                self.select_cell(target.row,target.item,&target.field);
                self.editor_click_at=click_at;
            }
        }
    }

    fn request_resize(&mut self,target:usize,ctx:&Context){
        let current=self.model.as_ref()
            .map(|model|list(model,"rows").len()).unwrap_or(0);
        if current==0{return;}
        if !(1..=100).contains(&target){
            self.row_count_text=current.to_string();
            self.error=Some("배송 건수는 1~100건입니다.".into());
            return;
        }
        if self.busy(){return;}
        if self.edit_text!=self.current_value(){
            self.row_count_text=current.to_string();
            self.error=Some("현재 셀의 입력을 먼저 확정하세요.".into());
            return;
        }
        if target==current{
            self.row_count_text=current.to_string();
            return;
        }
        if target>current{
            let new_recipient_ids=(0..target-current).map(|_|unique_id())
                .collect::<Vec<_>>();
            self.action("resize_manual_rows",json!({
                "count":target,"newRecipientIds":new_recipient_ids
            }),ctx);
            return;
        }
        let (last_id,populated)={
            let model=self.model.as_ref().expect("manual model exists");
            let rows=list(model,"rows");
            let assignments=model.get("assignments").unwrap_or(&Value::Null);
            (
                rows.last().map(|row|text(row,"id").to_owned()),
                rows[target..].iter().any(|row|manual_row_has_data(row,assignments))
            )
        };
        self.row_count_text=current.to_string();
        if populated{
            self.remove_recipient_pending=last_id;
            self.remove_recipient_target=Some(target);
        }else{
            self.action("resize_manual_rows",json!({
                "count":target,"newRecipientIds":[]
            }),ctx);
        }
    }

    fn action(&mut self,action:&str,extra:Value,ctx:&Context) {
        self.action_with_selection(action,extra,None,ctx);
    }
    fn action_with_selection(&mut self,action:&str,extra:Value,selection:Option<Value>,ctx:&Context) {
        if self.busy(){return;}
        self.assignment_gesture.clear();
        let Some(model)=self.model.clone() else{return};
        if selection.is_none() && extra["cell"]["field"]=="address"
            && matches!(action,"set_manual_recipient_field"|"assign_manual_block"|"release_manual_block"){
            self.error=Some("기본주소는 주소 검색에서 변경하세요.".into());
            return;
        }
        let order=self.base_order.clone().unwrap_or(Value::Null);
        let keys=self.assignment_order.clone();
        let service=Arc::clone(&self.gateway);
        let action=action.to_owned();
        let selected_client=self.client_id.clone();
        let previous_view_quote=self.view_quote.clone();
        let previous_remote_rows=self.remote_rows.clone();
        let (tx,rx)=mpsc::channel();
        self.receiver=Some(rx);
        self.error=None;
        self.last_action=Some(action.clone());
        self.action_pending=true;
        let ctx=ctx.clone();
        thread::spawn(move||{
            let result=(||->Result<Outcome,String>{
                let mut payload=json!({
                    "action":action.clone(),"model":model.clone(),
                    "assignmentOrder":keys.clone(),"order":order.clone()
                });
                if let Some(fields)=extra.as_object() {
                    for (key,value) in fields {
                        payload[key]=value.clone();
                    }
                }
                // Product recognition relies on the same native catalog and
                // customer pricing context as the main intake, not UI rules.
                if ["assign_manual_block","release_manual_block","set_manual_product",
                    "assign_new_manual_product","resolve_dropped_manual_product"]
                    .contains(&action.as_str()) {
                    // A real dealer-specific manual product decision must
                    // see the complete operational price tier and overrides.
                    // Never price from the read-only name search projection.
                    let state=if std::env::var_os("BANDO_EGUI_BUSINESS_DB")
                        .is_some_and(|value|!value.is_empty()) {
                        service.load_business_state()?
                    }else{
                        service.load_catalog()?
                    };
                    payload["state"]=state;
                    payload["candidateIds"]=json!((0..20).map(|_|unique_id()).collect::<Vec<_>>());
                }
                let result=if payload["cell"]["field"]=="addressDetail"{
                    apply_address_detail(service.as_ref(),payload)?
                }else if let Some(selection)=selection.as_ref(){
                    apply_selected_address(service.as_ref(),payload,selection)?
                }else if action=="assign_new_manual_product"{
                    assign_new_manual_product(service.as_ref(),&payload)?
                }else if action=="resolve_dropped_manual_product"{
                    resolve_dropped_manual_product(service.as_ref(),&payload)?
                }else if action=="add_selected_manual_product"{
                    payload["action"]=json!("add_manual_item");
                    let recipient_id=text(&extra,"recipientId");
                    add_selected_manual_product(service.as_ref(),&order,&payload,
                        &extra["selection"],recipient_id,&json!(keys))?
                }else if action=="native_confirm_quantity" {
                    let first=rule(service.as_ref(),json!({
                        "action":"set_manual_quantity_draft",
                        "model":&model,"cell":extra.get("cell"),"assignmentOrder":&keys,
                        "value":extra.get("value")
                    }))?;
                    rule(service.as_ref(),json!({
                        "action":"confirm_manual_quantity",
                        "model":first.get("model"),"cell":extra.get("cell"),
                        "assignmentOrder":first["assignmentOrder"]
                    }))?
                }else{
                    rule(service.as_ref(),payload)?
                };
                let mut next=result.get("model").filter(|v|v.is_object())
                    .ok_or("수동 분류 변경 내용을 확인할 수 없습니다.")?.clone();
                if selection.is_none()&&extra["cell"]["field"]!="addressDetail"&&extra["cell"]["field"]!="deliverySender"&&matches!(action.as_str(),"set_manual_recipient_field"|"assign_manual_block"|"release_manual_block"){
                    crate::address_service::enrich_manual_edits(&order,&model,&mut next);
                }
                let assignment_order=updated_assignment_order(&result,&json!(keys))?;
                let remote_rows=refresh_remote_rows(service.as_ref(),&next,&model,
                    &previous_remote_rows);
                let view_quote=manual_view_quote(service.as_ref(),&order,&mut next,
                    &assignment_order,selected_client.as_deref(),previous_view_quote.as_ref());
                Ok(Outcome::Updated{
                    model:next,assignment_order,remote_rows,view_quote
                })
            })();
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    fn apply(&mut self,ctx:&Context) {
        if self.busy(){return;}
        crate::floating_notice::dispatch_pointer(ctx,"reception.manual");
        let (Some(model),Some(order))=(self.model.clone(),self.base_order.clone())
            else{return};
        let cached_quote=self.cached_quote.clone();
        let keys=self.assignment_order.clone();
        let service=Arc::clone(&self.gateway);
        let selected_client=self.client_id.clone();
        let (tx,rx)=mpsc::channel();
        self.receiver=Some(rx);
        self.error=None;
        let ctx=ctx.clone();
        thread::spawn(move||{
            let result=(||->Result<Outcome,String>{
                let quantity=rule(service.as_ref(),json!({
                    "action":"manual_quantity_status","model":model.clone()
                }))?;
                if quantity.get("pending").and_then(Value::as_bool)==Some(true) {
                    return Err("수량이 확정되지 않은 상품의 수량을 확인하세요.".into());
                }
                let applied=rule(service.as_ref(),json!({
                    "action":"apply_manual","order":order.clone(),
                    "model":model.clone(),"assignmentOrder":keys.clone()
                }))?;
                let updated=applied.get("order").filter(|v|v.is_object())
                    .ok_or("수동 분류 적용 결과를 확인할 수 없습니다.")?.clone();
                let price_inputs_unchanged=
                    price_input_snapshot(&order)==price_input_snapshot(&updated);
                let mut order=updated;
                let (quote,quote_error)=if let Some(id)=selected_client.as_deref(){
                    let result=(||->Result<Value,String>{
                        let state=service.load_business_state()?;
                        let company=crate::gateway::rules::is_direct_shipment(&order)
                            .then(||crate::gateway::rules::reception_retail_party(&state,&order)).transpose()?;
                        let client=if let Some(company)=company.as_ref(){company}
                            else{state["clients"].as_array()
                            .and_then(|clients|clients.iter().find(|client|
                                client["id"].as_str()==Some(id)))
                            .ok_or("선택한 거래처의 단가 기준을 찾지 못했습니다.")?};
                        let basis=crate::pricing_basis::snapshot(&state,client,&order);
                        if price_inputs_unchanged &&
                           cached_quote.as_ref().is_some_and(|saved|
                               saved.get("pricingBasis")==Some(&basis)) {
                            if let Some(reused)=reuse_native_quote(
                                cached_quote.as_ref(),&order
                            ){return Ok(reused);}
                        }
                        let revision=state["revision"].as_u64()
                            .ok_or("최신 업무 정보를 확인할 수 없습니다.")?;
                        let mut quote=service.execute(
                            ReadOperation::CalculateReceptionQuote,
                            json!({"order":&order,"state":&state,"client":client})
                        )?;
                        quote["authorityRevision"]=json!(revision);
                        let quoted_basis=crate::pricing_basis::snapshot(
                            &state,client,quote.get("order").unwrap_or(&order)
                        );
                        quote["pricingBasis"]=quoted_basis;
                        Ok(quote)
                    })();
                    match result{
                        Ok(quote)=>(Some(quote),None),
                        Err(error)=>(None,Some(format!(
                            "금액 재계산에 실패했습니다: {error}"
                        )))
                    }
                }else{(None,None)};
                let mut model=model;
                if let Some(quoted)=quote.as_ref(){project_dispatch_model(&mut model,&quoted["order"]);project_dispatch_rows(&mut order["recipients"],&quoted["order"]);}
                Ok(Outcome::Applied{
                    order,model,assignment_order:keys,quote,quote_error
                })
            })();
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    pub fn show(
        &mut self,
        ctx:&Context,
        work_area:egui::Rect,
        reception_source_width:f32,
        link_hover:&mut source_highlight::HoverState,
        source_hover:&mut Option<source_highlight::LinkKey>,
    )->Option<Event> {
        let previous_shipment_count=self.model.as_ref().map(|model|list(model,"rows").len());
        self.poll();
        if !self.busy(){
            if let Some((rid,iid))=self.pending_item_detail.take(){
                self.open_item_detail(&rid,&iid,ctx);
            }
        }
        if self.busy() || self.nested_modal_window_id().is_some(){self.assignment_gesture.clear();}
        if self.nested_modal_window_id().is_none()
            && !crate::overlay::popup_blocks_shortcuts(ctx)
            && ctx.input(|input|input.modifiers.command && input.key_pressed(egui::Key::Z)){
            self.assignment_gesture.clear();
            self.undo();
        }
        // Observe accepted model changes, not a typed count or a pending request.
        // Initial load and unchanged counts must not trigger the one-shot feedback.
        let shipment_navigation_highlight=if !self.direct_input{
            let duration=crate::ui_effects::NAVIGATION_FEEDBACK_SECONDS;
            let count=self.model.as_ref().map(|model|list(model,"rows").len()).unwrap_or(0);
            let now=ctx.input(|input|input.time);
            if count<2 || previous_shipment_count.is_some_and(|previous|count<previous){
                self.shipment_navigation_highlight_until=None;
            }else if previous_shipment_count.is_some_and(|previous|count>previous){
                self.shipment_navigation_highlight_until=Some(now+duration);
            }
            crate::ui_effects::fade_out_quadratic(
                ctx,&mut self.shipment_navigation_highlight_until,now,duration
            )
        }else{0.0};
        if let Some((order,quote,quote_error))=self.applied.take() {
            if order.get("id").and_then(Value::as_str)!=Some(self.order_id.as_str()) ||
               order.get("raw").and_then(Value::as_str)!=Some(self.raw.as_str()) {
                self.error=Some("적용 결과의 발주서 ID나 원문이 일치하지 않습니다.".into());
            }else if let Some(model)=self.model.take() {
                return Some(Event::Applied {
                    order_id:self.order_id.clone(),raw:self.raw.clone(),
                    order_type:self.order_type.clone(),client_id:self.client_id.clone(),
                    direct_input:self.direct_input,model,
                    assignment_order:self.assignment_order.clone(),order,
                    audit_before:self.audit_before.take().unwrap_or(Value::Null),
                    quote,quote_error
                });
            }
        }
        let mut open=true;
        let escape_pressed=self.address_popup.is_none()&&!self.sender_panel.searching()&&crate::overlay::take_modal_escape(ctx);
        if escape_pressed && self.item_detail.is_some(){
            let busy=self.busy();
            if matches!(self.item_detail.as_mut().and_then(|detail|detail.escape(busy)),Some(item_editor::Event::Closed)){
                self.item_detail=None;
            }
        }else if escape_pressed &&
            (self.assignment_gesture.source.is_some() || self.assignment_gesture.dragging.is_some()){
            self.assignment_gesture.clear();
        }else if escape_pressed {
            match escape_action(
                self.busy(),
                self.product_dialog_open(),
                self.remove_recipient_pending.is_some(),
                self.reset_pending,
                self.confirm_apply,
                self.confirm_discard,
                self.edit_text!=self.current_value() || self.cell_editor_open(),
            ){
                EscapeAction::CloseProductSearch=>{
                    self.item_detail=None;
                    self.add_product_picker=None;
                    self.item_remove_confirmation=None;
                },
                EscapeAction::CancelShipmentRemoval=>{
                    self.remove_recipient_pending=None;
                    self.remove_recipient_target=None;
                    let count=self.model.as_ref().map(|model|
                        list(model,"rows").len()).unwrap_or(0);
                    self.row_count_text=count.to_string();
                }
                EscapeAction::CancelReset=>self.reset_pending=false,
                EscapeAction::CancelApply=>{
                    self.confirm_apply=false;
                    self.focus_editor=true;
                },
                EscapeAction::CancelDiscard=>self.confirm_discard=false,
                EscapeAction::RevertCell=>{
                    self.edit_text=self.current_value();
                    if let Some(id)=self.active_editor_id.take(){
                        ctx.memory_mut(|memory|memory.surrender_focus(id));
                    }
                    self.focus_editor=false;
                    self.error=None;
                }
                EscapeAction::RequestClose=>open=false,
                EscapeAction::Ignore=>{},
            }
        }
        if self.render_data.is_none(){
            self.render_data=self.model.as_ref().map(|model|
                std::rc::Rc::new(ManualRenderData::new(&self.raw,model)));
        }
        let render_data=self.render_data.clone();
        let spans=render_data.as_ref().map(|data|data.spans.as_slice()).unwrap_or(&[]);
        let selected_recipient_id=self.model.as_ref().and_then(|model|
            list(model,"rows").get(self.selected_recipient)
                .map(|row|text(row,"id").to_owned())
        );
        let active_link=link_hover.active_for(&self.order_id).cloned();
        let scroll_link=link_hover.scroll_to.clone();
        let mut hovered_source:Option<source_highlight::LinkKey>=None;
        let mut hovered_detail:Option<source_highlight::LinkKey>=None;
        let mut source_did_scroll=false;
        let mut navigate_now:Option<CellNavigationKey>=None;
        let mut chosen:Option<(String,Value)>=None;
        let mut address_search_target=None;
        let mut source_clicked=None;
        let mut clicked_target:Option<ManualCellTarget>=None;
        let mut drop_targets=crate::drag_drop::UniqueDropTarget::<ManualCellTarget>::new();
        let drag_pointer=ctx.input(|i|i.pointer.interact_pos());
        let drag_released=ctx.input(|i|i.pointer.button_released(egui::PointerButton::Primary));
        let mut apply=false;
        let mut submit_direct=false;
        let mut blur_commit=false;
        let mut lookup:Option<(String,String)>=None;
        let mut add_product:Option<String>=None;
        let mut remove_item:Option<(String,String)>=None;
        let workspace_title=if self.direct_input{"직접 입력"}else{"수동 분류"};
        crate::popup::modal_window(ctx,workspace_title,"bando-native-manual-classification",work_area)
            .fixed_size(manual_workspace_dialog_size(work_area,self.direct_input))
            .show(ctx,|ui|{
                crate::floating_notice::section(ctx,"reception.manual",ui.available_rect_before_wrap());

                crate::popup::modal_flow_workspace(ui,|workspace|{
                    // The status and shipment controls belong to the shared
                    // modal header, not to a separate row above the card body.
                    let header_busy=self.busy()||self.address_popup.is_some()||self.sender_panel.searching();
                    let header_has_model=self.model.is_some();
                    let (header_row_count,header_unassigned)=
                        self.model.as_ref().map(|model|{
                            let rows=list(model,"rows");
                            let assignments=model.get("assignments").unwrap_or(&Value::Null);
                            let unassigned=list(model,"blocks").iter()
                                .filter(|block|assignments.get(text(block,"id")).is_none())
                                .count();
                            (rows.len(),unassigned)
                        }).unwrap_or((0,0));
                    let mut count_resize_requested=false;
                    let (close_clicked,())=workspace.header_with_toolbar(
                        workspace_title,"닫기",
                        !header_busy&&!self.product_dialog_open()
                            &&self.remove_recipient_pending.is_none()
                            &&!self.reset_pending
                            &&!self.confirm_apply
                            &&!self.confirm_discard,
                        |status|{
                            crate::ui_layout::geometry::reserve_min_height(status,theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT);
                            crate::ui_layout::apply_spacing_role(status,crate::ui_layout::SpacingRole::Toolbar);
                            if self.direct_input{
                                status.label(typography::caption("직접 입력 / 발주 원문 없음"))
                            }else{
                                status.label(typography::caption(
                                    &format!("미배정 원문: {header_unassigned}개")
                                ))
                            };
                            status.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),|right|{
                                    crate::ui_primitives::form_field_label(right,"건");
                                    let current_count=header_row_count;
                                    let can_resize=header_has_model && !header_busy
                                        && self.edit_text==self.current_value();
                                    let count_control_id=
                                        right.make_persistent_id("manual-shipment-count");
                                    let count_control=crate::navigation::date_navigation_count_control(
                                        right,count_control_id,&mut self.row_count_text,
                                        current_count,can_resize,1,100
                                    );
                                    let minus_clicked=count_control.decrement_clicked;
                                    let plus_clicked=count_control.increment_clicked;
                                    let count_input=count_control.input;
                                    let filtered=self.row_count_text.chars()
                                        .filter(|ch|ch.is_ascii_digit()).take(3)
                                        .collect::<String>();
                                    if filtered!=self.row_count_text{
                                        self.row_count_text=filtered;
                                    }
                                    let count_commit=can_resize && ((
                                        count_input.lost_focus() &&
                                        self.row_count_text!=current_count.to_string()
                                    ) || (count_input.has_focus() && right.input(|input|
                                        input.key_pressed(egui::Key::Enter)
                                    )));
                                    if minus_clicked || plus_clicked || count_commit{
                                        let typed=self.row_count_text!=current_count.to_string();
                                        let requested=if typed{
                                            parse_manual_row_count(&self.row_count_text)
                                                .and_then(|entered|{
                                                    let adjusted=if minus_clicked{
                                                        entered.saturating_sub(1)
                                                    }else if plus_clicked{
                                                        entered.saturating_add(1)
                                                    }else{entered};
                                                    if (1..=100).contains(&adjusted){
                                                        Ok(adjusted)
                                                    }else{
                                                        Err("배송 건수는 1~100건입니다.".into())
                                                    }
                                                })
                                        }else if minus_clicked{
                                            Ok(current_count.saturating_sub(1))
                                        }else if plus_clicked{
                                            Ok(current_count.saturating_add(1))
                                        }else{
                                            parse_manual_row_count(&self.row_count_text)
                                        };
                                        match requested{
                                            Ok(count)=>self.request_resize(count,ctx),
                                            Err(error)=>{
                                                self.row_count_text=current_count.to_string();
                                                self.error=Some(error);
                                            }
                                        }
                                        count_resize_requested=self.busy() || self.remove_recipient_pending.is_some();
                                    }
                                    crate::ui_primitives::form_field_label(right,"배송 건수");
                                }
                            );
                        }
                    );
                    if close_clicked{open=false;}
                    // Real dialogs and unrelated mutations keep the existing
                    // disabled presentation. A short shipment resize locks the
                    // same input without fading the retained worksheet snapshot.
                    let modal_pending=self.address_popup.is_some()||self.sender_panel.searching()||self.product_dialog_open() ||
                        self.remove_recipient_pending.is_some() ||
                        self.reset_pending || self.confirm_apply || self.confirm_discard;
                    let resize_locked=!modal_pending && self.busy() && self.action_pending
                        && self.last_action.as_deref()==Some("resize_manual_rows");
                    if resize_locked{
                        workspace.lock_input_without_fade();
                    }else if self.busy() || modal_pending {
                        workspace.disable();
                    }
                    let (_,Some((busy,has_pending_quantity)))=workspace.body_region(|ui|
                        crate::ui_layout::fixed_row(ui,egui::vec2(ui.available_width(),
                            (ui.available_height().min(work_area.height())-crate::popup::modal_workspace_footer_reserve())
                                .max(1.0).min(manual_workspace_columns_height())),
                            egui::Layout::top_down(egui::Align::Min),|ui|{
                        let Some(data)=render_data.as_ref() else {return None};
                        let model=&data.model;
                        let quote_index=self.view_quote.as_ref().map(crate::indexed_quote);
                        let rows=list(model,"rows");
                        let visible_shipment=visible_manual_shipment(self.selected_recipient,rows.len());
                        let assignments=model.get("assignments").unwrap_or(&Value::Null);
                        let assigned_source_ids=&data.assigned_ids;
                        let busy=self.busy();
                        let mut drag_recommendations=self.assignment_gesture.active_source()
                            .map(|source|data.recommendations(source))
                            .unwrap_or_default();
                        let pending_quantity_count=data.pending_count;
                        let has_pending_quantity=pending_quantity_count>0;
                        // The status/count toolbar is part of the shared modal
                        // header. The body begins directly at the card workspace.
                        crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::DocumentBody);
                        // The source column matches Reception's live pane width.
                        // The right worksheet takes the remaining width; on narrow windows keep
                        // both minimum widths and scroll the workspace horizontally
                        // instead of letting one panel clip or move the footer.
                        let viewport_width=ui.available_width();
                        let content_width=manual_workspace_content_width_for_mode(
                            viewport_width,reception_source_width,self.direct_input
                        );
                        // Keep the worksheet at its natural one-recipient / one-item
                        // height. More items remain reachable through the existing
                        // nested vertical scroll area; the footer stays in the modal.
                        // The shared fixed body already owns the footer
                        // clearance; do not subtract it again in the child.
                        let content_height=ui.available_height().max(1.0);
                        let mut draw_columns=|outer:&mut egui::Ui|{
                            outer.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,content_width);
                            outer.horizontal(|ui|{
                            crate::ui_layout::apply_manual_workspace_spacing(ui,self.direct_input);
                            let width=content_width;
                            let height=content_height;
                            if !self.direct_input{
                                let source_width=manual_source_panel_width(
                                    reception_source_width,width
                                );
                                crate::ui_layout::workspace_pane(ui,source_width,height,false,|source_ui|{
                                    crate::card::reception_section_with_header(
                                        source_ui,"발주 원문",
                                        height,|_|{},|body|{
                                            // Use the same outer Reception card, title row,
                                            // divider, and shared symmetric 8pt vertical inset
                                            // as the intake source pane.
                                            crate::ui_layout::apply_spacing_role(body,crate::ui_layout::SpacingRole::DocumentBody);
                                            let available=crate::card::docked_section_body_height(height)
                                                .min(body.available_height().max(0.0));
                                            let (rect,_)=body.shared_allocate_exact_size(
                                                egui::vec2(body.available_width(),available),egui::Sense::hover()
                                            );
                                            let _=crate::card::reception_document_viewport(
                                                body,rect,"manual-source-document","manual-source-blocks",|ui|{
                                                let recommended_sources=if !busy && self.assignment_gesture.active_source().is_none(){
                                                    self.assignment_gesture.cell.as_ref().map(|target|
                                                        manual_recommended_sources(model,target)).unwrap_or_default()
                                                }else{std::collections::HashSet::new()};
                                                let interaction=crate::manual_source_view::source_document(
                                                    ui,&self.raw,&spans,&assigned_source_ids,
                                                    selected_recipient_id.as_deref(),active_link.as_ref(),
                                                    scroll_link.as_ref(),!busy,
                                                    self.assignment_gesture.active_source(),&recommended_sources
                                                );
                                                hovered_source=interaction.hovered;
                                                source_did_scroll=interaction.did_scroll;
                                                if let Some(id)=interaction.drag_started_block {
                                                    if assignments.get(&id).is_none(){
                                                        self.assignment_gesture.start_drag(
                                                            id.clone(),interaction.drag_anchor_offset,
                                                            interaction.drag_layout_width
                                                        );
                                                        // Recommend valid cells on the initial press frame,
                                                        // even while the pointer remains completely still.
                                                        drag_recommendations=data.recommendations(
                                                            &id
                                                        );
                                                    }
                                                }
                                                if interaction.drag_moved{
                                                    self.assignment_gesture.mark_drag_moved();
                                                }
                                                source_clicked=interaction.clicked_block;
                                            });
                                        },
                                    );
                                },
                            );
                            }

                            let sheet_width=ui.available_width();
                            crate::ui_layout::workspace_pane(ui,sheet_width,height,false,|sheet_ui|{
                                    // Share Reception's actual card renderer, field
                                    // geometry and product/freight controls. Do not
                                    // imitate their layout with a manual Grid.
                                    let panel_width=sheet_ui.available_width().max(
                                        theme::MANUAL_SHEET_MIN_WIDTH
                                    );
                                    sheet_ui.vertical(|panel|{
                                        panel.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,panel_width);
                                        crate::ui_layout::geometry::reserve_min_height(panel,height.max(0.0));
                                        crate::ui_layout::apply_spacing_role(panel,crate::ui_layout::SpacingRole::WorkflowDetail);
                                        if count_resize_requested && panel.is_enabled(){panel.disable();}
                                        let can_switch=!busy
                                            && !count_resize_requested;
                                        let can_mutate=can_switch &&
                                            self.edit_text==self.current_value();
                                        // The count control now lives in the fixed
                                        // toolbar; only the recipient/item cards scroll.
                                        let body_height=panel.available_height().max(1.0);
                                        crate::ui_layout::fixed_result_viewport(
                                            panel,"manual-reception-style-cards",body_height,|sheet|{
                                                // The shared stack gap is allocated explicitly below;
                                                // do not add egui's implicit item spacing too.
                                                crate::ui_layout::apply_spacing_role(sheet,crate::ui_layout::SpacingRole::DocumentBody);
                                                if let Some(index)=visible_shipment {
                                                    let row=&rows[index];
                                                    let rid=text(row,"id");
                                                    let mut next_recipient=None;
                                                    let navigation_feedback=(!self.direct_input).then_some(shipment_navigation_highlight);
                                                    crate::card::reception_section_with_header(
                                                        sheet,"배송 정보",0.0,
                                                        |header|{
                                                            let name=text(row,"name");
                                                            // Manual classification hides redundant single-delivery controls.
                                                            // Direct input keeps the existing shared navigator behavior.
                                                            next_recipient=
                                                                crate::navigation::reception_recipient_navigator_with_feedback(
                                                                    header,name,index,rows.len(),can_switch,
                                                                    navigation_feedback
                                                                );
                                                        },|fields|{
                                                            if crate::card::sender_tab(fields){
                                                                let enabled=can_mutate&&!self.cell_editor_open();
                                                                if let Some(value)=self.sender_panel.show(fields,&self.order_id,row,self.view_quote.as_ref(),enabled){
                                                                    chosen=Some(("set_manual_recipient_field".into(),json!({"cell":{"recipientId":rid,"field":"deliverySender"},"value":value})));
                                                                }
                                                                return;
                                                            }
                                                            // The five master inputs are
                                                            // one shared renderer. Only
                                                            // the selected field gets an
                                                            // overlaid native editor.
                                                            let mut name=text(row,"name").to_owned();
                                                            let mut address=text(row,"address").to_owned();
                                                            let mut mobile=text(row,"mobile").to_owned();
                                                            let mut phone=text(row,"phone").to_owned();
                                                            let mut note=text(row,"note").to_owned();
                                                            let recipient_keys=[
                                                                "name","address","mobile","phone","note"
                                                            ];
                                                            let active_fields=recipient_keys.map(|field|
                                                                source_highlight::is_active(
                                                                    active_link.as_ref(),
                                                                    &source_highlight::key(rid,rid,field)
                                                                )
                                                            );
                                                            let recipient_highlights=crate::highlight::FieldHighlights::new(
                                                                active_fields,[false;5],recipient_keys.map(|field|
                                                                    index==self.selected_recipient && self.selected_item.is_none()
                                                                    &&self.selected_field==field&&self.cell_editor_open())).with_delivery_contact_requirement(!busy&&!self.direct_input);
                                                            let (responses,search_clicked,base_hovered)=crate::composite_reception::reception_recipient_fields_with_search(
                                                                fields,&mut name,&mut address,
                                                                &mut mobile,&mut phone,&mut note,
                                                                recipient_highlights,Some((crate::delivery_information::split(row),cfg!(windows)&&!busy&&self.nested_modal_window_id().is_none()
                                                                    &&self.edit_text==self.current_value()&&!self.cell_editor_open()))
                                                            );
                                                            if search_clicked{address_search_target=Some((rid.to_owned(),address.clone(),row["officialAddress"].clone()));}
                                                            if base_hovered{hovered_detail=Some(source_highlight::key(rid,rid,"address"));}
                                                            for (field_index,(field,response)) in recipient_keys
                                                                .into_iter().zip(responses.into_iter()).enumerate(){
                                                                let target=ManualCellTarget{row:index,item:None,field:field.to_owned()};
                                                                let recommended=drag_recommendations.contains(&target);
                                                                let hovered=self.assignment_gesture.dragging.is_some()
                                                                    && manual_assignment_target_supported(&target)
                                                                    && manual_assignment_drop_hit(fields,response.interact_rect,drag_pointer);
                                                                if hovered{
                                                                    drop_targets.observe(target.clone());
                                                                }
                                                                let key=source_highlight::key(rid,rid,field);
                                                                let selected=index==self.selected_recipient &&
                                                                    self.selected_item.is_none() &&
                                                                    self.selected_field==field;
                                                                if selected && self.cell_editor_open() {
                                                                    let (editing,navigation,finished)=
                                                                        self.selected_cell_editor_on_rect(
                                                                            fields,response.rect,response.interact_rect,
                                                                            recipient_highlights.states(field_index,crate::one_touch::recipient(fields,field_index)),busy
                                                                        );
                                                                    if let Some(navigation)=navigation{
                                                                        self.queue_cell_navigation(
                                                                            navigation,&mut submit_direct,
                                                                            &mut navigate_now
                                                                        );
                                                                    }
                                                                    if finished && self.edit_text!=self.current_value(){
                                                                        submit_direct=true;
                                                                        blur_commit=true;
                                                                    }
                                                                    if editing.clicked(){clicked_target=Some(target.clone());}
                                                                    if editing.hovered(){hovered_detail=Some(key);}
                                                                }else{
                                                                    if response.hovered(){
                                                                        hovered_detail=Some(key.clone());
                                                                    }
                                                                    if response.clicked(){
                                                                        clicked_target=Some(target.clone());
                                                                        self.queue_cell_selection(target,response.interact_pointer_pos(),&mut submit_direct);
                                                                    }
                                                                }
                                                                if recommended{
                                                                    paint_manual_assignment_recommendation(fields,response.interact_rect,hovered);
                                                                }
                                                            }
                                                        }
                                                    );
                                                    if let Some(next)=next_recipient {
                                                        self.assignment_gesture.cell=None;
                                                        self.queue_cell_selection(
                                                            ManualCellTarget{
                                                                row:next,item:None,field:"name".into()
                                                            },None,&mut submit_direct
                                                        );
                                                    }
                                                    sheet.add_space(crate::ui_layout::RECEPTION_STACKED_CARD_GAP);
                                                    let mut header_add_item=false;
                                                    let quote=quote_index.as_deref();
                                                    let freight_vat=crate::indexed_freight_vat(quote,row);
                                                    let vat_editable=can_mutate&&self.edit_text==self.current_value();
                                                    let mut vat_change=None;
                                                    crate::card::reception_section_with_header(
                                                        sheet,"품목 및 운임",theme::MANUAL_ITEMS_CARD_MIN_HEIGHT,
                                                        |header|{
                                                            header_add_item=
                                                                crate::button::reception_item_header_action(
                                                                    header,false,can_mutate
                                                                ).clicked();
                                                            vat_change=manual_vat_menu(header,row,quote,freight_vat,vat_editable);
                                                        },|items_ui|{
                                                            crate::ui_layout::reception_worksheet_items_body(items_ui);
                                                            // The enclosing worksheet owns scrolling; this table has no additional rail.
                                                            let rail=crate::table::ReceptionInlineRail::new(items_ui,0.0);
                                                            crate::table::inline(items_ui,crate::table::InlineHeader::ReceptionMoney{
                                                                editable:true,rail:&rail,
                                                            },|items_ui|{
                                                            for item in list(row,"items"){
                                                                let item_id=text(item,"id");
                                                                let quantity=item.get("quantity")
                                                                    .and_then(Value::as_i64)
                                                                    .map(|n|format!("{n}개"))
                                                                    .unwrap_or_else(||"—".to_owned());
                                                                // Exactly the same native line amount as reception.
                                                                let money=quote.and_then(|quote|quote.item(item_id))
                                                                    .map(crate::reception_item_money).unwrap_or_default();
                                                                let product_key=source_highlight::key(
                                                                    rid,item_id,"product"
                                                                );
                                                                let quantity_key=source_highlight::key(
                                                                    rid,item_id,"quantity"
                                                                );
                                                                let price_key=source_highlight::key(
                                                                    rid,item_id,"unitPrice"
                                                                );
                                                                let keys=[
                                                                    product_key,quantity_key,price_key
                                                                ];
                                                                let active_fields=keys.clone().map(|key|
                                                                    source_highlight::is_active(
                                                                        active_link.as_ref(),&key
                                                                    )
                                                                );
                                                                let cells=crate::composite_reception::reception_item_money_row(
                                                                    items_ui,crate::reception_service::item_title_ref(item),
                                                                    &quantity,money,active_fields,can_switch,true,
                                                                );
                                                                if cells.remove_clicked && can_mutate{
                                                                    remove_item=Some((rid.to_owned(),item_id.to_owned()));
                                                                }
                                                                for (field,response,key) in [
                                                                    ("product",cells.product,&keys[0]),
                                                                    ("quantity",cells.quantity,&keys[1]),
                                                                    ("unitPrice",cells.amount,&keys[2])
                                                                ]{
                                                                    let target=ManualCellTarget{row:index,item:Some(item_id.to_owned()),field:field.to_owned()};
                                                                    let recommended=drag_recommendations.contains(&target);
                                                                    let hovered=self.assignment_gesture.dragging.is_some()
                                                                    && manual_assignment_target_supported(&target)
                                                                    && manual_assignment_drop_hit(items_ui,response.rect,drag_pointer);
                                                                    if hovered{
                                                                        drop_targets.observe(target.clone());
                                                                    }
                                                                    let selected=index==self.selected_recipient &&
                                                                        self.selected_item.as_deref()==Some(item_id) &&
                                                                        self.selected_field==field;
                                                                    let cell_rect=response.rect;
                                                                    #[cfg(test)]
                                                                    if index==0 && field=="quantity" {crate::ui_test_support::record("qa first manual quantity",cell_rect);}
                                                                    if selected&&field=="product"{
                                                                        crate::floating_notice::section(ctx,"reception.manual.product-guidance",cell_rect);
                                                                        crate::floating_notice::sync(ctx,"manual_product_guidance","reception.manual.product-guidance",
                                                                            crate::floating_notice::Tone::Info,Some(crate::review_panel::MODEL_RESOLUTION_GUIDANCE));
                                                                    }
                                                                    let interaction=if selected && field!="product" && self.cell_editor_open(){
                                                                        let (editing,navigation,finished)=
                                                                            self.selected_cell_editor_on_rect(
                                                                                items_ui,response.rect,response.rect,
                                                                                source_highlight::is_active(
                                                                                    active_link.as_ref(),key
                                                                                ),busy
                                                                            );
                                                                        if let Some(navigation)=navigation{
                                                                            self.queue_cell_navigation(
                                                                                navigation,&mut submit_direct,
                                                                                &mut navigate_now
                                                                            );
                                                                        }
                                                                        if finished && self.edit_text!=self.current_value(){
                                                                            submit_direct=true;
                                                                            blur_commit=true;
                                                                        }
                                                                        if editing.hovered(){
                                                                            hovered_detail=Some(key.clone());
                                                                        }
                                                                        editing
                                                                    }else{
                                                                        if response.hovered(){
                                                                            hovered_detail=Some(key.clone());
                                                                        }
                                                                        if field=="product"{
                                                                            let assignment_requested=self.assignment_gesture.source.is_some()
                                                                                || items_ui.input(|input|input.modifiers.shift);
                                                                            match item_editor::product_click_intent(response.clicked(),can_switch,assignment_requested){
                                                                                ProductClickIntent::OpenDetail=>{
                                                                                    lookup=Some((rid.to_owned(),item_id.to_owned()));
                                                                                }
                                                                                ProductClickIntent::SelectAssignmentTarget=>{
                                                                                    self.queue_cell_selection(target.clone(),response.interact_pointer_pos(),&mut submit_direct);
                                                                                    clicked_target=Some(target.clone());
                                                                                }
                                                                                ProductClickIntent::None=>{}
                                                                            }
                                                                        }else if response.clicked(){
                                                                            self.queue_cell_selection(target.clone(),response.interact_pointer_pos(),&mut submit_direct);
                                                                        }
                                                                        response
                                                                    };
                                                                    if field!="product" && interaction.clicked(){clicked_target=Some(target.clone());}
                                                                    // Keep the shared worksheet table. Product replacement
                                                                    // and removal target the actual clicked native item, not
                                                                    // a separate selection-dependent toolbar.
                                                                    let actions_enabled=can_mutate
                                                                        && self.edit_text==self.current_value()
                                                                        && !submit_direct;
                                                                    if actions_enabled {
                                                                        crate::overlay::show_context_menu(&interaction,|menu|{
                                                                            if crate::button::action(
                                                                                menu,"상품 상세 수정",ButtonRole::Standard,true
                                                                            ).clicked(){
                                                                                lookup=Some((rid.to_owned(),item_id.to_owned()));
                                                                                menu.close();
                                                                            }
                                                                            if field=="product" && crate::button::action(
                                                                                menu,"원문 배정 대상 선택",ButtonRole::Standard,true
                                                                            ).clicked(){
                                                                                self.queue_cell_selection(target.clone(),interaction.interact_pointer_pos(),&mut submit_direct);
                                                                                clicked_target=Some(target.clone());
                                                                                menu.close();
                                                                            }
                                                                            if crate::button::action(
                                                                                menu,"상품 제거",ButtonRole::Danger,true
                                                                            ).clicked(){
                                                                                remove_item=Some((rid.to_owned(),item_id.to_owned()));
                                                                                menu.close();
                                                                            }
                                                                        });
                                                                    }
                                                                    if recommended{
                                                                        paint_manual_assignment_recommendation(
                                                                            items_ui,cell_rect,hovered
                                                                        );
                                                                    }
                                                                }
                                                            }
                                                            // Click selection and dragging expose the same compatible destination.
                                                            let target=ManualCellTarget{row:index,item:None,field:"newProduct".into()};
                                                            if can_mutate && self.assignment_gesture.active_source().is_some(){
                                                                let recommended=drag_recommendations.contains(&target);
                                                                let response=items_ui.shared_add_sized(
                                                                    [items_ui.available_width(),theme::RECEPTION_ITEMS_ROW_HEIGHT],
                                                                    egui::Label::new(typography::body("신규 품목으로 분류"))
                                                                        .sense(egui::Sense::click())
                                                                ).on_hover_cursor(egui::CursorIcon::PointingHand);
                                                                #[cfg(test)]
                                                                crate::ui_test_support::record_control_response("manual new item target",&response,items_ui.clip_rect(),None);
                                                                let dragging=self.assignment_gesture.dragging.is_some();
                                                                let hovered=if dragging{
                                                                    manual_assignment_drop_hit(items_ui,response.rect,drag_pointer)
                                                                }else{response.hovered()};
                                                                if dragging && hovered{
                                                                    drop_targets.observe(target.clone());
                                                                }else if !dragging && response.clicked() &&
                                                                    self.assignment_gesture.source.is_some(){
                                                                    clicked_target=Some(target);
                                                                }
                                                                if recommended{
                                                                    paint_manual_assignment_recommendation(items_ui,response.rect,hovered);
                                                                }
                                                            }
                                                            let mut money=freight_vat.map(crate::composite_reception::ReceptionLineMoney::from_native)
                                                                .unwrap_or_default();
                                                            if freight_vat.is_none_or(|line|line.get("supplyAmount").is_none()){
                                                                money.supply=crate::indexed_billable_freight(quote,row);
                                                            }
                                                            let can_fee=self.manual_freight_allowed()&&!crate::uses_item_origins(row)
                                                                &&(text(row,"freightCode")!="020"||row["quickDelivery"]==true)
                                                                &&(!crate::indexed_freight_exempt(quote,row)||self.order_type=="RETAIL");
                                                            let editing=self.selected_item.is_none()&&self.selected_field=="shippingCharge"&&self.cell_editor_open();
                                                            let hit=crate::composite_reception::reception_freight_money_row(
                                                                items_ui,rid,money,can_mutate&&can_fee,editing,true);
                                                            if hit.clicked(){
                                                                self.queue_cell_selection(ManualCellTarget{row:index,item:None,field:"shippingCharge".into()},
                                                                    hit.interact_pointer_pos(),&mut submit_direct);
                                                            }
                                                            if editing&&can_fee{
                                                                let (_,navigation,finished)=self.selected_cell_editor_on_rect(items_ui,hit.rect,hit.rect,false,busy);
                                                                if finished&&self.edit_text!=self.current_value(){submit_direct=true;blur_commit=true;}
                                                                if let Some(navigation)=navigation{
                                                                    self.queue_cell_navigation(navigation,&mut submit_direct,&mut navigate_now);
                                                                }
                                                            }
                                                            });
                                                            crate::ui_layout::reception_items_to_freight_gap(items_ui);
                                                            let current_method=crate::indexed_fulfillment_method(quote_index.as_deref(),row);
                                                            let collect_visible=current_method!=Some("DIRECT_HANDOVER");
                                                            let code=if collect_visible&&text(row,"freightCode")=="020"{
                                                                "020"
                                                            }else{"010"};
                                                            let remote_result=remote_for(&self.remote_rows,row)
                                                                .cloned();
                                                            let remote_value=remote_result.as_ref()
                                                                .and_then(|result|result.as_ref().ok())
                                                                .filter(|value|value.is_object());
                                                            let remote=remote_value
                                                                .and_then(|value|value["checked"].as_bool())
                                                                .unwrap_or(false);
                                                            let parcel_controls=current_method.is_none_or(|method|method=="PARCEL");
                                                            let remote_ready=remote_value.is_some()&&parcel_controls;
                                                            crate::composite_reception::reception_carrier_grid(items_ui,|items_ui|{
                                                                let methods=crate::indexed_fulfillment_methods(quote_index.as_deref(),row)
                                                                    .zip(current_method).map(|(methods,current)|(methods,current,can_mutate));
                                                                let (collect_clicked,delivery)=crate::composite_reception::reception_carrier_controls(
                                                                    items_ui,collect_visible.then_some(code=="020"),collect_visible,can_mutate,
                                                                    crate::composite_reception::DeliveryOptions{
                                                                        quick:crate::indexed_quick_checkbox(quote_index.as_deref(),row,
                                                                            self.base_order.as_ref().is_some_and(|order|!text(order,"salesChannelId").is_empty()),can_mutate),
                                                                        methods,remote:parcel_controls.then_some((remote_ready.then_some(remote),can_mutate&&row["quickDelivery"]!=true)),
                                                                    }
                                                                );
                                                                if collect_clicked {
                                                                    chosen=Some(("set_manual_delivery_option".into(),
                                                                        json!({"cell":{
                                                                            "recipientId":rid,"field":"freightCode"
                                                                        },"value":if code=="020"{"010"}else{"020"}})
                                                                    ));
                                                                }
                                                                let origin=text(row,"dispatchOrigin");
                                                                let next_origin=crate::composite_reception::reception_item_origin_action_editable(
                                                                    items_ui,Some(origin),can_mutate,self.base_order.as_ref().and_then(|order|order["salesChannelId"].as_str()));
                                                                let crate::composite_reception::DeliveryChange{quick,method,remote_clicked:remote_changed}=delivery;
                                                                if remote_changed {
                                                                    chosen=Some(("set_manual_delivery_option".into(),
                                                                        json!({"cell":{"recipientId":rid,"field":"remoteDelivery"},"value":!remote})));
                                                                }
                                                                if let Some(method)=method{
                                                                    chosen=Some(("set_manual_delivery_option".into(),
                                                                        json!({"cell":{"recipientId":rid,"field":"fulfillmentMethod"},"value":method})));
                                                                }
                                                                if let Some(checked)=quick{
                                                                    chosen=Some(("set_manual_delivery_option".into(),
                                                                        json!({"cell":{"recipientId":rid,"field":"quickDelivery"},"value":checked})));
                                                                }
                                                                if let Some(next_origin)=next_origin{
                                                                    chosen=Some(("set_manual_delivery_option".into(),
                                                                        json!({"cell":{
                                                                            "recipientId":rid,"field":"dispatchOrigin"
                                                                        },"value":next_origin})
                                                                    ));
                                                                }
                                                            });
                                                        }
                                                    );
                                                    if header_add_item {
                                                        add_product=Some(rid.to_owned());
                                                    }
                                                    if let Some(value)=vat_change{
                                                        chosen=Some(("set_manual_delivery_option".into(),json!({
                                                            "cell":{"recipientId":rid,"field":"lineVatIncluded"},"value":value})));
                                                    }
                                                }
                                            });
                                    });
                                },
                            );
                                });
                        };
                        if manual_workspace_needs_horizontal_scroll(viewport_width,content_width){
                            crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Horizontal)
                                .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                                .id_salt("manual-columns-horizontal-scroll")
                                .max_height(content_height)
                                .auto_shrink([false,false])
                                .show(ui,&mut draw_columns);
                        }else{
                            // No ancestor ScrollArea at full width: preserve the
                            // fixed modal body height without creating a hover-only
                            // horizontal scrollbar over already-fitted columns.
                            crate::ui_layout::workspace_pane(ui,viewport_width,content_height,false,
                                |outer|draw_columns(outer));
                        }
                        Some((busy,has_pending_quantity))
                    })) else{return;};
                    let input_settled=self.edit_text==self.current_value();
                    workspace.footer(|left|{
                            // Reset is a destructive worksheet operation with its
                            // existing confirmation, not a toolbar filter.
                            let reset_button=if resize_locked{
                                crate::button::action_while_locked(left,"초기화",
                                    ButtonRole::Danger,input_settled)
                            }else{
                                crate::button::action(left,"초기화",ButtonRole::Danger,
                                    !busy && input_settled)
                            };
                            if reset_button.clicked(){
                                if input_settled {
                                    self.reset_pending=true;
                                }
                            }
                        },
                        |right|{
                            let eligible=input_settled && !has_pending_quantity;
                            let apply_button=if resize_locked{
                                crate::button::action_while_locked(right,"초안에 적용",
                                    ButtonRole::Primary,eligible)
                            }else{
                                crate::button::action(right,"초안에 적용",
                                    ButtonRole::Primary,!busy && eligible)
                            };
                            let apply_clicked=apply_button.clicked();
                            if apply_clicked{apply=true;}
                        }
                    );
                });
            });
        if let Some((rid,address,official))=address_search_target{
            self.address_popup=Some((rid,address.clone(),crate::address_search_popup::AddressSearchPopup::new(&address,None,&official)));
        }
        self.sender_panel.show_search(ctx,work_area,true);
        if let Some((rid,old,mut chooser))=self.address_popup.take(){
            let current=!self.busy()&&self.model.as_ref().is_some_and(|model|list(model,"rows").iter()
                .any(|row|text(row,"id")==rid&&text(row,"address")==old));
            if current{
                match chooser.show(ctx,work_area,true){
                    Some(crate::address_search_popup::Choice::Selected(result))=>{
                        self.action_with_selection("set_manual_recipient_field",json!({"cell":{"recipientId":rid,"field":"address"},
                            "value":result["normalizedAddress"]}),Some(result),ctx);
                    }
                    Some(crate::address_search_popup::Choice::Cancelled)=>{}
                    None=>self.address_popup=Some((rid,old,chooser)),
                }
            }
            return None;
        }
        if let Some(navigation)=navigate_now{
            self.assignment_gesture.clear();
            self.move_selection(navigation);
        }
        // Resolve all gestures after both panes have been drawn. Never bypass
        // the native assignment action or overwrite an uncommitted editor.
        let gesture_allowed=!self.busy() && self.nested_modal_window_id().is_none()
            && !submit_direct && self.edit_text==self.current_value()
            && chosen.is_none() && lookup.is_none() && add_product.is_none() && remove_item.is_none()
            && open && !apply;
        let drop_allowed=drop_targets.is_unique();
        let drop_target=drop_targets.finish();
        if gesture_allowed{
            let mut assignment=None;
            // A press without crossing egui's drag threshold is a click.
            // Clear its temporary drag preview first so source-click selection
            // keeps the existing two-click assignment behavior.
            if drag_released && self.assignment_gesture.dragging.is_some()
                && !self.assignment_gesture.drag_moved{
                self.assignment_gesture.cancel_pending_drag();
            }
            if drag_released && self.assignment_gesture.dragging.is_some(){
                assignment=self.assignment_gesture.finish_drag(drop_target);
            }else if let Some(id)=source_clicked{
                let assigned=self.model.as_ref().and_then(|m|m["assignments"].get(&id));
                if assigned.is_some(){
                    chosen=Some(("release_manual_block".into(),json!({"id":id,"clear":true})));
                    self.assignment_gesture.clear();
                }else{
                    assignment=self.assignment_gesture.source_click(id);
                }
            }else if let Some(target)=clicked_target{
                assignment=self.assignment_gesture.cell_click(target);
            }
            if let Some((id,target))=assignment{
                let payload=self.model.as_ref().ok_or("수동 분류 모델이 없습니다.")
                    .and_then(|m|manual_assignment_payload(m,&id,&target));
                match payload{
                    Ok(mut payload)=>{
                        if target.item.is_none() && target.field=="newProduct"{
                            let iid=unique_id();
                            payload["itemId"]=json!(iid);
                            self.pending_select_after_apply=Some(ManualCellTarget{
                                row:target.row,item:Some(iid),field:"quantity".into()
                            });
                            chosen=Some(("assign_new_manual_product".into(),payload));
                        }else{
                            self.select_cell(target.row,target.item,&target.field);
                            chosen=Some(("assign_manual_block".into(),payload));
                        }
                    }
                    Err(error)=>{
                        self.error=Some(error.into());
                        self.assignment_gesture.source=Some(id);
                    }
                }
            }
        }else if self.assignment_gesture.dragging.is_some() || drag_released{
            self.assignment_gesture.clear();
        }
        if self.assignment_gesture.dragging.is_some(){
            if !ctx.input(|input|input.pointer.primary_down()){
                self.assignment_gesture.clear();
            }else{
                crate::drag_drop::cursor(ctx,!self.assignment_gesture.drag_moved||drop_allowed);
                if let (Some(source_id),Some(pointer),Some(anchor_offset))=(
                    self.assignment_gesture.dragging.as_deref(),drag_pointer,
                    self.assignment_gesture.drag_anchor_offset
                ){
                    paint_manual_source_drag_preview(
                        ctx,&self.raw,&spans,source_id,pointer,anchor_offset,
                        self.assignment_gesture.drag_layout_width,
                        selected_recipient_id.as_deref(),active_link.as_ref()
                    );
                }
            }
        }
        if let Some(rid)=add_product{
            if !self.busy() && !self.product_dialog_open() && self.edit_text==self.current_value(){
                self.add_product_picker=Some((rid,crate::product_manager::ProductManager::new_selection(
                    Arc::clone(&self.gateway),ctx.clone(),self.client_id.clone().unwrap_or_default()
                )));
            }
        }
        if let Some(target)=remove_item{
            if !self.busy() && !self.product_dialog_open() && self.edit_text==self.current_value(){
                self.item_remove_confirmation=Some(target);
            }
        }
        if let Some((rid,manager))=self.add_product_picker.as_mut(){
            let (cancelled,product)=manager.show_selection_modal(ctx,work_area,"manual-add-product-picker");
            let rid=rid.clone();
            if cancelled{self.add_product_picker=None;}
            else if let Some(product)=product{
                self.add_product_picker=None;
                chosen=Some(("add_selected_manual_product".into(),json!({
                    "recipientId":rid,"itemId":unique_id(),"selection":product
                })));
            }
        }
        if let Some((rid,iid))=self.item_remove_confirmation.clone(){
            let item=self.model.as_ref().and_then(|model|list(model,"rows").iter()
                .find(|row|text(row,"id")==rid))
                .and_then(|row|list(row,"items").iter().find(|item|text(item,"id")==iid));
            if let Some(item)=item{
                let (cancel,remove)=crate::composite_reception::reception_item_delete_confirmation(
                    ctx,work_area,crate::reception_service::item_title_ref(item),None,self.busy()
                );
                if cancel || remove{self.item_remove_confirmation=None;}
                if remove && !cancel{
                    chosen=Some(("remove_manual_item".into(),json!({"recipientId":rid,"itemId":iid})));
                }
            }else{self.item_remove_confirmation=None;}
        }
        // Ordinary product clicks use the shared ItemEditor. Dirty numeric
        // input is committed first; only a successful native result opens it.
        if let Some((rid,iid))=lookup{
            if !self.busy() && self.nested_modal_window_id().is_none(){
                if self.edit_text!=self.current_value(){
                    self.pending_item_detail=Some((rid,iid));
                    submit_direct=true;
                }else{
                    self.open_item_detail(&rid,&iid,ctx);
                }
            }
        }
        let detail_busy=self.busy();
        let detail_event=self.item_detail.as_mut().and_then(|detail|
            detail.show(ctx,Arc::clone(&self.gateway),work_area,detail_busy)
        );
        match detail_event{
            Some(item_editor::Event::Closed)=>self.item_detail=None,
            Some(event) if !detail_busy=>{
                let target=self.item_detail.as_ref().and_then(|detail|
                    self.model.as_ref().and_then(|model|
                        list(model,"rows").iter().enumerate().find_map(|(index,row)|
                            if text(row,"id")==detail.recipient_id{
                                list(row,"items").iter().find(|item|text(item,"id")==detail.item_id)
                                    .map(|item|(index,detail.recipient_id.clone(),detail.item_id.clone(),item.clone()))
                            }else{None}
                        )
                    )
                );
                if let Some((index,rid,iid,item))=target{
                    match event{
                        item_editor::Event::Apply(product)=>{
                            let preserve=item.get("quantityConfirmed").and_then(Value::as_bool)==Some(true)
                                && item.get("quantity").and_then(Value::as_i64).is_some_and(|q|q>0);
                            let title=text(&product,"name").to_owned();
                            self.select_cell(index,Some(iid.clone()),"quantity");
                            self.detail_write_pending=true;
                            let dropped_source=self.model.as_ref().and_then(|model|
                                unresolved_assigned_product_source(model,&rid,&iid));
                            let mut payload=json!({
                                "cell":{"recipientId":rid,"itemId":iid,"field":"product"},
                                "value":title,"product":product,"preserveExistingQuantity":preserve
                            });
                            if let Some(id)=dropped_source{
                                payload["id"]=json!(id);
                                self.action("resolve_dropped_manual_product",payload,ctx);
                            }else{
                                self.action("set_manual_product",payload,ctx);
                            }
                        }
                        item_editor::Event::Remove=>{
                            self.detail_write_pending=true;
                            self.action("remove_manual_item",json!({"recipientId":rid,"itemId":iid}),ctx);
                        }
                        item_editor::Event::Closed=>{}
                    }
                }else{self.item_detail=None;}
            }
            _=>{}
        }

        if submit_direct {
            self.focus_editor=!blur_commit;
            let rid=self.model.as_ref().and_then(|m|list(m,"rows")
                .get(self.selected_recipient)).and_then(|r|r.get("id"))
                .and_then(Value::as_str).map(str::to_owned);
            if let Some(id)=rid {
                let mut cell=json!({"recipientId":id,"field":if self.selected_field=="address"{"addressDetail"}else{self.selected_field.as_str()}});
                if let Some(item)=self.selected_item.as_ref() {
                    cell["itemId"]=json!(item);
                }
                let mut value=json!(self.edit_text.clone());
                let action=if self.selected_field=="quantity" {
                    "native_confirm_quantity"
                }else if self.selected_field=="product"{
                    "set_manual_product"
                }else if self.selected_field=="unitPrice"{
                    let raw=self.edit_text.trim().replace(',',"");
                    if raw.is_empty(){
                        value=Value::Null;
                    }else if let Ok(price)=raw.parse::<i64>(){
                        value=json!(price);
                    }else{
                        self.error=Some("단가는 0 이상의 정수로 입력하세요.".into());
                        self.pending_select_after_apply=None;
                        self.pending_click_at=None;
                        self.advance_after_apply=None;
                        self.focus_editor=true;
                        return None;
                    }
                    "set_manual_unit_price"
                }else if self.selected_field=="shippingCharge"{
                    if !self.manual_freight_allowed(){
                        self.error=Some(FREIGHT_NEEDS_CLIENT.into());
                        self.pending_select_after_apply=None;
                        self.pending_click_at=None;
                        self.advance_after_apply=None;
                        self.active_editor_id=None;
                        self.focus_editor=false;
                        self.edit_text=self.current_value();
                        return None;
                    }
                    let collect=self.model.as_ref().and_then(|model|
                        list(model,"rows").get(self.selected_recipient)
                    ).is_some_and(|row|text(row,"freightCode")=="020" && row["quickDelivery"]!=true);
                    if collect {
                        self.error=Some("착불인 주문은 운임을 수정할 수 없습니다.".into());
                        self.pending_select_after_apply=None;
                        self.pending_click_at=None;
                        self.advance_after_apply=None;
                        self.focus_editor=true;
                        return None;
                    }
                    // The UI only parses an entered integer. The existing
                    // Rust rule is the sole authority for 2x normalization,
                    // COD and allowed base freight.
                    let raw=self.edit_text.trim().replace(',',"");
                    if raw.is_empty(){
                        value=Value::Null;
                    }else if let Ok(n)=raw.parse::<i64>(){
                        value=json!(n);
                    }else{
                        self.error=Some("운임은 0 이상의 정수로 입력하세요.".into());
                        self.pending_select_after_apply=None;
                        self.pending_click_at=None;
                        self.advance_after_apply=None;
                        self.focus_editor=true;
                        return None;
                    }
                    "set_manual_delivery_option"
                }else{
                    "set_manual_recipient_field"
                };
                chosen=Some((action.into(),json!({"cell":cell,"value":value})));
            }
        }
        if let Some((action,payload))=chosen {
            if self.edit_text!=self.current_value() && !submit_direct {
                self.error=Some("입력 중인 내용을 먼저 반영하세요.".into());
            }else{
                if action=="assign_manual_block" &&
                    self.selected_item.is_some() && self.selected_field=="product" {
                    self.select_cell(
                        self.selected_recipient,self.selected_item.clone(),"quantity"
                    );
                }
                if action=="set_manual_product" &&
                    self.selected_item.is_some() && self.selected_field=="product" {
                    self.select_cell(
                        self.selected_recipient,self.selected_item.clone(),"quantity"
                    );
                }
                self.action(&action,payload,ctx);
            }
        }
        // React already confirms truncation only when the final shipment
        // holds actual values or source assignments. No popup for empty rows.
        if let Some(target)=self.remove_recipient_pending.clone(){
            let mut confirm=false;
            let mut cancel=false;
            let current_count=self.model.as_ref().map(|model|
                list(model,"rows").len()).unwrap_or(0);
            let target_count=self.remove_recipient_target
                .unwrap_or_else(||current_count.saturating_sub(1));
            let removing_count=current_count.saturating_sub(target_count);
            let removal_message=if self.direct_input{
                format!("마지막 {removing_count}개 배송 건의 입력값을 제거할까요?")
            }else{
                format!("마지막 {removing_count}개 배송 건의 입력값과 원문 배정을 제거할까요?")
            };
            crate::popup::show_decision_window(ctx,"배송 건수 줄이기","manual-shipment-removal",work_area,|ui|{
                    crate::popup::decision_workspace(ui,|decision|{
                        cancel=decision.header("배송 건수 줄이기","취소",true
                        );
                        decision.body(|ui|{
                            ui.label(&removal_message);
                        });
                        decision.actions(|actions|{
                            if crate::button::action(actions,"확인",ButtonRole::Danger,true).clicked(){
                                confirm=true;
                            }
                        });
                    });
                });
            if cancel {
                self.remove_recipient_pending=None;
                self.remove_recipient_target=None;
                let count=self.model.as_ref().map(|model|
                    list(model,"rows").len()).unwrap_or(0);
                self.row_count_text=count.to_string();
            }
            if confirm {
                let count=self.model.as_ref().map(|model|
                    list(model,"rows").len()).unwrap_or(0);
                let target_count=self.remove_recipient_target
                    .unwrap_or_else(||count.saturating_sub(1));
                let unchanged=self.model.as_ref().and_then(|model|
                    list(model,"rows").last()
                ).is_some_and(|row|text(row,"id")==target);
                self.remove_recipient_pending=None;
                self.remove_recipient_target=None;
                if unchanged && target_count>=1 && target_count<count &&
                   !self.busy() && self.edit_text==self.current_value() {
                    self.action("resize_manual_rows",json!({
                        "count":target_count,"newRecipientIds":[]
                    }),ctx);
                }else{
                    self.error=Some("삭제 대상이 변경됐습니다. 현재 배송 목록을 확인하세요.".into());
                    self.row_count_text=count.to_string();
                }
            }
        }
        if self.reset_pending {
            let mut confirm=false;
            let mut cancel=false;
            let reset_title=if self.direct_input{"직접 입력 초기화"}else{"전체 초기화"};
            let reset_message=if self.direct_input{
                "입력한 배송 정보와 품목을 초기화할까요?"
            }else{
                "구성표와 배정을 초기화할까요? 최초 원문과 마스터는 보존됩니다."
            };
            crate::popup::show_decision_window(ctx,reset_title,"manual-reset-confirm",work_area,|ui|{
                    crate::popup::decision_workspace(ui,|decision|{
                        cancel=decision.header(reset_title,"취소",true
                        );
                        decision.body(|ui|{
                            ui.label(reset_message);
                        });
                        confirm=decision.actions(|actions|{
                                crate::button::action(
                                    actions,"확인",ButtonRole::Primary,true
                                ).clicked()
                            }
                        ).inner;
                    });
                });
            if cancel{self.reset_pending=false;}
            if confirm {
                self.reset_pending=false;
                self.action("reset_manual_rows",json!({
                    "recipientId":unique_id()
                }),ctx);
            }
        }
        if !open {
            // Dirty typed text is just as important as a completed Rust edit.
            // A parent close cannot destroy an active modal/async operation.
            if self.busy() || self.product_dialog_open() ||
               self.remove_recipient_pending.is_some() || self.reset_pending ||
               self.confirm_apply {
                return None;
            }
            if self.dirty || self.edit_text!=self.current_value() {
                self.confirm_discard=true;
            } else {
                return Some(Event::Closed);
            }
        }
        if self.confirm_discard {
            let discard_title=if self.direct_input{"직접 입력 나가기"}else{"수동 분류 나가기"};
            let decision=crate::popup::show_discard_confirmation(
                ctx,work_area,"manual-discard-prompt",discard_title,
                "초안에 반영하지 않은 변경사항이 있습니다. 변경사항을 버리고 닫을까요?",
                "계속 편집","변경사항 버리고 닫기",true
            );
            if decision==crate::popup::ChangeDecision::Discard{return Some(Event::Closed);}
            if decision==crate::popup::ChangeDecision::Cancel{self.confirm_discard=false;}
        }
        if apply {
            if self.edit_text!=self.current_value() {
                self.error=Some("아직 반영되지 않은 입력 내용이 있습니다.".into());
            }else{
                self.confirm_apply=true;
            }
        }
        if self.confirm_apply {
            let mut cancel=false;
            let mut proceed=false;
            let apply_title=if self.direct_input{"직접 입력 완료"}else{"수동 분류 완료"};
            let apply_message=if self.direct_input{
                "직접 입력한 배송 정보와 품목을 발주서에 반영할까요?"
            }else{
                "수동 분류 결과를 발주서에 반영할까요?"
            };
            crate::popup::show_decision_window(ctx,apply_title,"manual-completion-prompt",work_area,|ui|{
                crate::popup::decision_workspace(ui,|decision|{
                    cancel=decision.header(apply_title,"취소",true
                    );
                    decision.body(|ui|{
                        ui.label(apply_message);
                    });
                    decision.actions(|right|{
                        if crate::button::action(
                            right,"적용",ButtonRole::Primary,true
                        ).clicked(){proceed=true;}
                    });
                });
            });
            if cancel {
                self.confirm_apply=false;
                self.focus_editor=true;
            }
            if proceed {
                self.confirm_apply=false;
                self.apply(ctx);
            }
        }
        // Raise ONLY the actual nested dialog after it exists. The parent's
        // disabled state plus the main Middle backdrop already protect
        // background controls; avoid a pointer-blocking Foreground overlay.
        if let Some(window_id)=self.nested_modal_window_id(){
            crate::popup::modal_foreground_for_window(ctx,window_id);
        }
        let hovered=manual_hover_target(
            hovered_detail,hovered_source.clone(),&spans
        );
        link_hover.update_for(&self.order_id,hovered,ctx);
        *source_hover=hovered_source.filter(|key|
            spans.iter().any(|span|span.key==*key)
        );
        if source_did_scroll {link_hover.scroll_to=None;}
        // Keep only actual failures in the existing common notice channel.
        // Routine edit/quantity/remote states remain in their own controls.
        let error=self.error.as_deref().map(|error|
            crate::user_error::display("reception.manual",error).into_owned());
        let remote_error=self.model.as_ref().and_then(|model|{
            let rows=list(model,"rows");
            visible_manual_shipment(self.selected_recipient,rows.len())
                .and_then(|index|rows.get(index))
                .and_then(|row|remote_for(&self.remote_rows,row))
                .and_then(|result|result.as_ref().err())
                .map(|error|format!("도서/산간 판정 실패 / {}",
                    crate::user_error::display("reception.remote",error)))
        });
        if self.selected_field!="product" || self.selected_item.is_none(){
            crate::floating_notice::sync(ctx,"manual_product_guidance","reception.manual.product-guidance",
                crate::floating_notice::Tone::Info,None);
        }
        let quote_error=(self.model.is_some() && self.client_id.is_some()
            && self.view_quote.is_none() && !self.busy())
            .then_some("상품 금액과 운임을 확인할 수 없습니다.");
        let notice=[error.as_deref(),remote_error.as_deref(),quote_error]
            .into_iter().flatten().collect::<Vec<_>>().join("\n");
        crate::floating_notice::sync(ctx,"manual_workspace_error","reception.manual",
            crate::floating_notice::Tone::Error,(!notice.is_empty()).then_some(notice.as_str()));
        None
    }
}

fn manual_vat_menu(
    header:&mut egui::Ui,row:&Value,quote:Option<&crate::QuoteDisplayIndex>,freight:Option<&Value>,editable:bool,
)->Option<Value>{
    let freight=freight.and_then(crate::configured_line_vat);
    let items=list(row,"items").iter().filter_map(|item|{
        let id=item["id"].as_str()?;
        let included=crate::configured_line_vat(quote?.item(id)?)?;
        Some((id,crate::reception_service::item_title_ref(item),included))
    }).collect::<Vec<_>>();
    let has_choices=freight.is_some()||!items.is_empty();
    let button=crate::button::action(header,"부가세 관리",ButtonRole::Standard,editable&&has_choices);
    crate::overlay::show_menu(&button,Some(egui::RectAlign::BOTTOM_END),|ui|{
        let width=button.rect.width().max(220.0).min((ui.ctx().content_rect().width()-theme::SPACE_24).max(1.0));
        ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,width);
        let count=1+items.len()+usize::from(freight.is_some());
        let height=(count as f32*(theme::ACTION_STANDARD_HEIGHT+theme::SPACE_4)).min(280.0);
        let selected=crate::ui_layout::fixed_result_viewport(ui,"manual-vat-options",height,|ui|{
                let mut all=freight!=Some(false)&&items.iter().all(|(_,_,included)|*included);
                if crate::checkbox::checkbox(ui,&mut all,"전체 부가세 포함",true).changed(){
                    return Some(crate::reception_line_vat_value(
                        items.iter().map(|(id,_,_)|(*id).to_owned()).collect(),freight.is_some(),all));
                }
                for (id,name,mut included) in items.iter().copied(){
                    if ui.push_id(id,|ui|crate::checkbox::checkbox(ui,&mut included,name,true)).inner.changed(){
                        return Some(crate::reception_line_vat_value(vec![id.to_owned()],false,included));
                    }
                }
                if let Some(mut included)=freight{
                    if crate::checkbox::checkbox(ui,&mut included,"운임 부가세 포함",true).changed(){
                        return Some(crate::reception_line_vat_value(Vec::new(),true,included));
                    }
                }
                None
            }).1;
        if selected.is_some(){ui.close();}
        selected
    }).and_then(|popup|popup.inner)
}

/// Both the source document and destination cells resolve to the same
/// order-scoped LinkKey. Keep the shared 50/150ms HoverState as the single
/// owner of bidirectional highlight and source auto-scroll behavior.
fn manual_hover_target(
    hovered_detail:Option<source_highlight::LinkKey>,
    hovered_source:Option<source_highlight::LinkKey>,
    spans:&[source_highlight::LinkedSpan],
)->Option<source_highlight::LinkKey>{
    hovered_detail.or(hovered_source)
        .filter(|key|spans.iter().any(|span|span.key==*key))
}

#[cfg(test)]
mod manual_assignment_gesture_tests{
    use super::*;
    fn target()->ManualCellTarget{ManualCellTarget{row:0,item:None,field:"name".into()}}
    #[test]
    fn ambiguous_manual_drop_and_repeated_release_never_assign(){
        let mut gesture=ManualAssignmentGesture::default();
        let mut candidates=crate::drag_drop::UniqueDropTarget::new();
        candidates.observe(target());
        candidates.observe(ManualCellTarget{row:1,..target()});
        gesture.start_drag("block".into(),None,0.0);
        gesture.mark_drag_moved();
        assert!(gesture.finish_drag(candidates.finish()).is_none());
        assert!(gesture.finish_drag(Some(target())).is_none());
        gesture.start_drag("block".into(),None,0.0);
        assert!(gesture.finish_drag(Some(target())).is_none());
        gesture.start_drag("block".into(),None,0.0);
        gesture.mark_drag_moved();
        assert_eq!(gesture.finish_drag(Some(target())),Some(("block".into(),target())));
        assert!(gesture.finish_drag(Some(target())).is_none());
    }
    #[test]
    fn both_click_orders_and_drag_resolve_same_native_target(){
        let mut gesture=ManualAssignmentGesture::default();
        assert!(gesture.source_click("block".into()).is_none());
        assert_eq!(gesture.cell_click(target()),Some(("block".into(),target())));
        assert!(gesture.cell_click(target()).is_none());
        assert_eq!(gesture.source_click("block".into()),Some(("block".into(),target())));
        gesture.start_drag("block".into(),Some(egui::vec2(13.0,7.0)),320.0);
        assert_eq!(gesture.drag_anchor_offset,Some(egui::vec2(13.0,7.0)));
        assert_eq!(gesture.drag_layout_width,320.0);
        assert!(!gesture.drag_moved);
        gesture.mark_drag_moved();
        assert!(gesture.drag_moved);
        assert_eq!(gesture.finish_drag(Some(target())),Some(("block".into(),target())));
        gesture.start_drag("block".into(),None,0.0);
        assert!(!gesture.drag_moved);
        gesture.cancel_pending_drag();
        assert!(gesture.dragging.is_none());
        assert!(!gesture.drag_moved);
        assert!(gesture.drag_anchor_offset.is_none());
        assert_eq!(gesture.drag_layout_width,0.0);
    }
    #[test]
    fn holding_a_source_shows_a_pending_drag_but_release_without_movement_remains_a_click(){
        let mut gesture=ManualAssignmentGesture::default();
        gesture.start_drag("block".into(),None,0.0);
        assert_eq!(gesture.dragging.as_deref(),Some("block"));
        assert!(!gesture.drag_moved,
            "holding still must keep the gesture pending rather than dropping");
        gesture.cancel_pending_drag();
        assert!(gesture.source_click("block".into()).is_none());
        assert_eq!(gesture.cell_click(target()),Some(("block".into(),target())));
    }

    #[test]
    fn cell_first_click_survives_source_press_and_release(){
        let mut gesture=ManualAssignmentGesture::default();
        assert!(gesture.cell_click(target()).is_none());
        // Production source_document emits a drag-start candidate on press,
        // even when the user only intends to click the source.
        gesture.start_drag("block".into(),Some(egui::vec2(3.0,4.0)),320.0);
        assert_eq!(gesture.cell.as_ref(),Some(&target()));
        assert!(!gesture.drag_moved);
        gesture.cancel_pending_drag();
        let (id,cell)=gesture.source_click("block".into()).expect("cell-first assignment");
        let model=json!({"rows":[{"id":"r","items":[]}],
            "blocks":[{"id":"block","field":"name","text":"김가상"}],"assignments":{}});
        let payload=manual_assignment_payload(&model,&id,&cell).unwrap();
        let gateway=crate::gateway::LocalGateway;
        let result=rule(&gateway,json!({"action":"assign_manual_block",
            "model":model,"assignmentOrder":[],"id":payload["id"],"cell":payload["cell"]}))
            .expect("native cell-first assignment");
        assert_eq!(result["model"]["rows"][0]["name"],"김가상");
        assert_eq!(result["model"]["assignments"]["block"]["field"],"name");
        assert_eq!(result["assignmentOrder"],json!(["block"]));
        assert!(gesture.cell.is_none());
        assert!(gesture.source.is_none());
    }

    #[test]
    fn repeated_source_click_toggles_selection_after_pending_press(){
        let mut gesture=ManualAssignmentGesture::default();
        for expected in [Some("block"),None]{
            gesture.start_drag("block".into(),None,320.0);
            gesture.cancel_pending_drag();
            assert!(gesture.source_click("block".into()).is_none());
            assert_eq!(gesture.source.as_deref(),expected);
        }
    }

    #[test]
    fn confirmed_drag_supersedes_prior_click_selection_and_never_falls_back(){
        let mut gesture=ManualAssignmentGesture::default();
        let other=ManualCellTarget{row:1,..target()};
        assert!(gesture.cell_click(target()).is_none());
        gesture.start_drag("block".into(),None,320.0);
        assert_eq!(gesture.cell.as_ref(),Some(&target()));
        gesture.mark_drag_moved();
        assert!(gesture.cell.is_none());
        assert!(gesture.source.is_none());
        assert_eq!(gesture.finish_drag(Some(other.clone())),Some(("block".into(),other)));
        assert!(gesture.source_click("old".into()).is_none());
        gesture.start_drag("new".into(),None,320.0);
        assert_eq!(gesture.source.as_deref(),Some("old"));
        gesture.mark_drag_moved();
        assert!(gesture.source.is_none());
        assert!(gesture.finish_drag(None).is_none());
        assert!(gesture.cell.is_none());
        assert!(gesture.source.is_none());
    }

    #[test]
    fn all_gestures_allow_type_correction_but_reject_duplicate_assignment(){
        let model=json!({"rows":[{"id":"r","items":[{"id":"i"}]}],
            "blocks":[{"id":"block","field":"name"}],"assignments":{}});
        assert_eq!(manual_assignment_payload(&model,"block",&target()).unwrap(),
            json!({"id":"block","cell":{"recipientId":"r","field":"name"}}));
        let official=ManualCellTarget{row:0,item:None,field:"address".into()};
        assert!(manual_assignment_payload(&model,"block",&official).is_err());
        let wrong=ManualCellTarget{row:0,item:None,field:"note".into()};
        assert!(manual_assignment_payload(&model,"block",&wrong).is_ok());
        assert!(!manual_assignment_recommendations(&model,"block").contains(&wrong));
        let unsupported=ManualCellTarget{row:0,item:Some("i".into()),field:"unitPrice".into()};
        assert!(manual_assignment_payload(&model,"block",&unsupported).is_err());
        let mut assigned=model.clone();
        assigned["assignments"]["block"]=json!({"recipientId":"r","field":"name"});
        assert!(manual_assignment_payload(&assigned,"block",&target()).is_err());
    }

    #[test]
    fn new_product_drop_native_reducers_create_and_bind_one_row_then_resolve(){
        let gateway=crate::gateway::LocalGateway;
        let model=json!({"rows":[{"id":"r1","items":[]},{"id":"r2","items":[]}],
            "blocks":[{"id":"p","field":"product","text":"270"},
                {"id":"q","field":"quantity","text":"2개"}],"assignments":{}});
        let state=json!({"clients":[{"id":"c1","tier":"wholesale"}],"products":[],"aliases":[]});
        let order=json!({"clientId":"c1"});
        let mut payload=json!({"model":model,"order":order,"state":state,
            "assignmentOrder":[],"id":"p","recipientId":"r1","itemId":"i1"});
        let assigned=assign_new_manual_product(&gateway,&payload).expect("native product drop");
        assert_eq!(list(&assigned["model"]["rows"][0],"items").len(),1);
        assert!(list(&assigned["model"]["rows"][1],"items").is_empty());
        assert_eq!(assigned["model"]["rows"][0]["items"][0]["raw"],"270");
        assert_eq!(assigned["model"]["assignments"]["p"]["itemId"],"i1");
        assert_eq!(assigned["assignmentOrder"],json!(["p"]));
        assert_eq!(unresolved_assigned_product_source(&assigned["model"],"r1","i1").as_deref(),Some("p"));
        assert!(list(&model["rows"][0],"items").is_empty());
        payload["model"]=assigned["model"].clone();
        payload["assignmentOrder"]=assigned["assignmentOrder"].clone();
        assert!(assign_new_manual_product(&gateway,&payload).is_err());
        payload["cell"]=json!({"recipientId":"r1","itemId":"i1","field":"product"});
        payload["product"]=json!({"id":"p270","name":"BD 270","origin":"FACTORY",
            "variants":[{"id":"v270","color":"Black","wholesale":52000}],"requiresOption":false});
        let resolved=resolve_dropped_manual_product(&gateway,&payload).expect("resolve native product");
        assert_eq!(resolved["model"]["rows"][0]["items"][0]["productId"],"p270");
        assert_eq!(resolved["model"]["rows"][0]["items"][0]["raw"],"270");
        assert_eq!(resolved["model"]["assignments"]["p"]["itemId"],"i1");
        assert_eq!(resolved["assignmentOrder"],json!(["p"]));
        let quantified=rule(&gateway,json!({"action":"assign_manual_block",
            "model":resolved["model"],"assignmentOrder":resolved["assignmentOrder"],
            "id":"q","cell":{"recipientId":"r1","itemId":"i1","field":"quantity"}
        })).expect("assign quantity after product drop");
        assert_eq!(quantified["model"]["rows"][0]["items"][0]["quantity"],2);
        assert_eq!(quantified["model"]["rows"][0]["items"][0]["quantityConfirmed"],true);
        assert_eq!(quantified["assignmentOrder"],json!(["p","q"]));
    }

    #[test]
    fn product_drop_creates_a_destination_even_when_the_item_table_is_empty(){
        let mut model=json!({
            "rows":[{"id":"r1","items":[]},{"id":"r2","items":[{"id":"i2"}]}],
            "blocks":[{"id":"p","field":"product","text":"270"},
                {"id":"q","field":"quantity","text":"2개"}],"assignments":{}
        });
        let target=ManualCellTarget{row:0,item:None,field:"newProduct".into()};
        assert!(manual_assignment_recommendations(&model,"p").contains(&target));
        assert_eq!(manual_assignment_payload(&model,"p",&target).unwrap(),
            json!({"id":"p","recipientId":"r1"}));
        assert!(!manual_assignment_recommendations(&model,"q").contains(&target));
        assert!(manual_assignment_payload(&model,"q",&target).is_ok());
        assert!(manual_assignment_recommendations(&model,"p")
            .contains(&ManualCellTarget{row:1,item:None,field:"newProduct".into()}));
        model["assignments"]["p"]=json!({"recipientId":"r2","itemId":"i2","field":"product"});
        assert!(manual_assignment_payload(&model,"p",&target).is_err());
    }

    #[test]
    fn source_click_and_drag_offer_the_same_new_product_destination(){
        let model=json!({"rows":[{"id":"r","items":[]}],
            "blocks":[{"id":"p","field":"product","text":"270"},
                      {"id":"q","field":"quantity","text":"2개"}],"assignments":{}});
        let target=ManualCellTarget{row:0,item:None,field:"newProduct".into()};
        let mut gesture=ManualAssignmentGesture::default();
        assert!(gesture.source_click("p".into()).is_none());
        assert_eq!(gesture.active_source(),Some("p"));
        let clicked=manual_assignment_recommendations(&model,gesture.active_source().unwrap());
        assert!(clicked.contains(&target));
        let (id,cell)=gesture.cell_click(target.clone()).expect("new product click assignment");
        let click_payload=manual_assignment_payload(&model,&id,&cell).unwrap();
        gesture.start_drag("p".into(),None,320.0);
        gesture.mark_drag_moved();
        assert_eq!(gesture.active_source(),Some("p"));
        let dragged=manual_assignment_recommendations(&model,gesture.active_source().unwrap());
        assert_eq!(clicked,dragged);
        let (id,cell)=gesture.finish_drag(Some(target.clone())).unwrap();
        assert_eq!(manual_assignment_payload(&model,&id,&cell).unwrap(),click_payload);
        assert!(gesture.active_source().is_none());
        assert!(gesture.source_click("q".into()).is_none());
        assert!(!manual_assignment_recommendations(&model,gesture.active_source().unwrap())
            .contains(&target));
    }

    #[test]
    fn cell_first_recommends_only_unassigned_matching_sources(){
        let model=json!({"rows":[{"id":"r","items":[{"id":"i"}]}],
            "blocks":[{"id":"n1","field":"name"},{"id":"n2","field":"name"},
                {"id":"p","field":"product"},{"id":"q","field":"quantity"}],
            "assignments":{"n2":{"recipientId":"r","field":"name"}}});
        assert_eq!(manual_recommended_sources(&model,&target()),
            std::collections::HashSet::from(["n1".to_owned()]));
        let product=ManualCellTarget{row:0,item:Some("i".into()),field:"product".into()};
        assert_eq!(manual_recommended_sources(&model,&product),
            std::collections::HashSet::from(["p".to_owned()]));
        assert!(manual_assignment_payload(&model,"q",&product).is_ok());
        assert!(manual_assignment_payload(&model,"p",&target()).is_ok());
    }

    #[test]
    fn drag_recommends_every_compatible_cell_and_only_those_cells(){
        let model=json!({
            "rows":[
                {"id":"r1","items":[{"id":"i1"}]},
                {"id":"r2","items":[{"id":"i2"}]}
            ],
            "blocks":[
                {"id":"name","field":"name"},
                {"id":"product","field":"product"},
                {"id":"quantity","field":"quantity"}
            ],
            "assignments":{}
        });
        let names=manual_assignment_recommendations(&model,"name");
        assert_eq!(names.len(),2);
        assert!(names.iter().all(|cell|cell.field=="name" && cell.item.is_none()));
        assert!(names.contains(&ManualCellTarget{row:0,item:None,field:"name".into()}));
        assert!(names.contains(&ManualCellTarget{row:1,item:None,field:"name".into()}));

        let products=manual_assignment_recommendations(&model,"product");
        assert_eq!(products.len(),4);
        assert_eq!(products.iter().filter(|cell|cell.field=="product" && cell.item.is_some()).count(),2);
        assert_eq!(products.iter().filter(|cell|cell.field=="newProduct" && cell.item.is_none()).count(),2);
        let quantities=manual_assignment_recommendations(&model,"quantity");
        assert_eq!(quantities.len(),2);
        assert!(quantities.iter().all(|cell|cell.field=="quantity" && cell.item.is_some()));

        let wrong=ManualCellTarget{row:0,item:None,field:"address".into()};
        assert!(!names.contains(&wrong));

        let mut assigned=model.clone();
        assigned["assignments"]["name"]=json!({"recipientId":"r1","field":"name"});
        assert!(manual_assignment_recommendations(&assigned,"name").is_empty());
    }
}

fn manual_cell_matches_source(
    item_selected:bool,selected_field:&str,source_field:&str
)->bool{
    if item_selected {
        ["product","quantity"].contains(&source_field) &&
            selected_field==source_field
    }else{
        ["name","address","mobile","phone","note"].contains(&source_field) &&
            selected_field==source_field
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum EscapeAction {
    Ignore,
    CloseProductSearch,
    CancelShipmentRemoval,
    CancelReset,
    CancelApply,
    CancelDiscard,
    RevertCell,
    RequestClose,
}

fn escape_action(
    busy:bool,
    product_search:bool,
    remove_recipient:bool,
    reset:bool,
    apply_prompt:bool,
    discard:bool,
    cell_dirty:bool,
)->EscapeAction{
    if busy {EscapeAction::Ignore}
    else if product_search {EscapeAction::CloseProductSearch}
    else if remove_recipient {EscapeAction::CancelShipmentRemoval}
    else if reset {EscapeAction::CancelReset}
    else if apply_prompt {EscapeAction::CancelApply}
    else if discard {EscapeAction::CancelDiscard}
    else if cell_dirty {EscapeAction::RevertCell}
    else {EscapeAction::RequestClose}
}

fn nested_modal_id(
    product_search:bool,
    remove_recipient:bool,
    reset:bool,
    apply_prompt:bool,
    discard:bool,
)->Option<&'static str>{
    if product_search {Some("native-manual-product-search")}
    else if remove_recipient {Some("manual-shipment-removal")}
    else if reset {Some("manual-reset-confirm")}
    else if apply_prompt {Some("manual-completion-prompt")}
    else if discard {Some("manual-discard-prompt")}
    else {None}
}

#[cfg(test)]
mod manual_workspace_modal_routing_tests {
    use super::*;

    #[test]
    fn product_selection_requires_a_confirmed_quantity_before_it_is_complete(){
        assert!(item_quantity_pending(&json!({
            "productId":"p1","quantity":null,"quantityConfirmed":false
        })));
        assert!(item_quantity_pending(&json!({
            "name":"BD 709","quantity":0,"quantityConfirmed":false
        })));
        assert!(!item_quantity_pending(&json!({
            "quantity":2,"quantityConfirmed":true
        })));
        assert!(!item_quantity_pending(&json!({
            "productId":"p1","quantity":2,"quantityConfirmed":true
        })));
    }

    #[test]
    fn keyboard_cell_order_matches_the_manual_worksheet(){
        let model=json!({"rows":[
            {"id":"r1","items":[{"id":"i1"},{"id":"i2"}]},
            {"id":"r2","items":[{"id":"i3"}]}
        ]});
        let mut model=model;
        model["rows"][0]["address"]=json!("기본");
        model["rows"][0]["postcode"]=json!("01234");
        model["rows"][0]["officialAddress"]=json!({"matchedAddress":"기본","verifiedAddress":"기본","postcode":"01234"});
        let cells=manual_worksheet_cells(&model,true);
        let keys=cells.iter().map(|(cell,_)|(
            cell.row,cell.item.as_deref(),cell.field.as_str()
        )).collect::<Vec<_>>();
        assert_eq!(keys[0],(0,None,"name"));
        assert_eq!(keys[4],(0,None,"note"));
        assert_eq!(keys[5],(0,Some("i1"),"product"));
        assert_eq!(keys[6],(0,Some("i1"),"quantity"));
        assert_eq!(keys[7],(0,Some("i1"),"unitPrice"));
        assert_eq!(keys[10],(0,Some("i2"),"unitPrice"));
        assert_eq!(keys[11],(0,None,"shippingCharge"));
        assert_eq!(keys[12],(1,None,"name"));
    }

    #[test]
    fn arrows_move_to_visible_adjacent_cells_not_text_caret_positions(){
        let model=json!({"rows":[
            {"id":"r1","address":"기본","postcode":"01234","officialAddress":{"matchedAddress":"기본","verifiedAddress":"기본","postcode":"01234"},"items":[{"id":"i1"},{"id":"i2"},{"id":"i3"}]},
            {"id":"r2","items":[{"id":"j1"}]}
        ]});
        let recipient=ManualCellTarget{
            row:0,item:None,field:"address".into()
        };
        let product=ManualCellTarget{
            row:0,item:Some("i2".into()),field:"quantity".into()
        };
        let move_to=|from:&ManualCellTarget,key|
            manual_navigation_target(&model,from,key,true);
        assert_eq!(move_to(&recipient,CellNavigationKey::Down),
            Some(ManualCellTarget{field:"note".into(),..recipient.clone()}));
        assert_eq!(move_to(&recipient,CellNavigationKey::Up),
            Some(ManualCellTarget{field:"name".into(),..recipient.clone()}));
        let last_recipient_field=ManualCellTarget{
            row:0,item:None,field:"note".into()
        };
        assert_eq!(move_to(&last_recipient_field,CellNavigationKey::Down),
            Some(ManualCellTarget{row:0,item:Some("i1".into()),field:"product".into()}));
        assert_eq!(move_to(&product,CellNavigationKey::Up),
            Some(ManualCellTarget{item:Some("i1".into()),..product.clone()}));
        assert_eq!(move_to(&product,CellNavigationKey::Down),
            Some(ManualCellTarget{item:Some("i3".into()),..product.clone()}));
        assert_eq!(move_to(&product,CellNavigationKey::Left),
            Some(ManualCellTarget{field:"product".into(),..product.clone()}));
        assert_eq!(move_to(&product,CellNavigationKey::Right),
            Some(ManualCellTarget{field:"unitPrice".into(),..product.clone()}));
        assert_eq!(move_to(&recipient,CellNavigationKey::Left),None);
        let mobile=ManualCellTarget{
            row:0,item:None,field:"mobile".into()
        };
        let phone=ManualCellTarget{
            row:0,item:None,field:"phone".into()
        };
        assert_eq!(move_to(&mobile,CellNavigationKey::Right),Some(phone.clone()));
        assert_eq!(move_to(&phone,CellNavigationKey::Left),Some(mobile.clone()));
        assert_eq!(move_to(&phone,CellNavigationKey::Up),
            None);
        assert_eq!(move_to(&mobile,CellNavigationKey::Down),
            Some(recipient.clone()));
        assert_eq!(move_to(&last_recipient_field,CellNavigationKey::Up),
            Some(recipient.clone()));

        assert_eq!(move_to(&product,CellNavigationKey::Next),
            Some(ManualCellTarget{field:"unitPrice".into(),..product.clone()}));
        let first=ManualCellTarget{
            row:0,item:Some("i1".into()),field:"quantity".into()
        };
        assert_eq!(move_to(&first,CellNavigationKey::Up),Some(last_recipient_field.clone()));
        let last_price=ManualCellTarget{row:0,item:Some("i3".into()),field:"unitPrice".into()};
        let freight=ManualCellTarget{row:0,item:None,field:"shippingCharge".into()};
        let next_name=ManualCellTarget{row:1,item:None,field:"name".into()};
        assert_eq!(move_to(&last_price,CellNavigationKey::Down),Some(freight.clone()));
        assert_eq!(move_to(&last_price,CellNavigationKey::Next),Some(freight.clone()));
        assert_eq!(move_to(&freight,CellNavigationKey::Up),Some(last_price));
        assert_eq!(move_to(&freight,CellNavigationKey::Down),Some(next_name.clone()));
        assert_eq!(move_to(&next_name,CellNavigationKey::Up),Some(freight));
        let collect=json!({"rows":[{"id":"r1","items":[],"freightCode":"020"}]});
        assert_eq!(manual_navigation_target(&collect,&last_recipient_field,CellNavigationKey::Down,true),None);
        assert!(manual_navigation_target(&model,&product,CellNavigationKey::Down,true).is_some());
    }

    #[test]
    fn arrow_navigation_is_captured_before_text_edit_and_ime_is_respected(){
        let key_event=|key|egui::Event::Key{
            key,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers::NONE
        };
        let read=|events:&[egui::Event],ime:&mut bool|
            cell_navigation::worksheet_key_from_events(events,ime);
        let mut ime_active=false;
        let event=key_event(egui::Key::ArrowDown);
        assert_eq!(
            read(&[event.clone()],&mut ime_active)
                .map(|(_,_,navigation)|navigation),
            Some(CellNavigationKey::Down)
        );
        let ctx=egui::Context::default();
        let mut consumed=false;
        let _=ctx.run(egui::RawInput{
            events:vec![event],..Default::default()
        },|ctx|{
            let key=ctx.input(|input|
                read(
                    &input.events,&mut ime_active
                )
            );
            let (key,modifiers,navigation)=key.expect("raw arrow event before editor");
            assert_eq!(navigation,CellNavigationKey::Down);
            consumed=ctx.input_mut(|input|
                input.consume_key(modifiers,key)
            );
            assert!(!ctx.input(|input|input.key_pressed(egui::Key::ArrowDown)),
                "TextEdit must not receive the consumed arrow event");
        });
        assert!(consumed);
        assert_eq!(read(
            &[egui::Event::Ime(egui::ImeEvent::Preedit("한".into()))],
            &mut ime_active
        ),None);
        assert!(ime_active);
        assert_eq!(
            read(
                &[key_event(egui::Key::ArrowUp)],&mut ime_active
            ),None,"IME composition spans multiple frames"
        );
        assert_eq!(read(
            &[egui::Event::Ime(egui::ImeEvent::Commit("한".into()))],
            &mut ime_active
        ),None);
        assert!(!ime_active);
        assert!(read(
            &[key_event(egui::Key::ArrowUp)],&mut ime_active
        ).is_some());
    }

    #[test]
    fn shipment_count_input_accepts_only_whole_numbers_from_one_to_one_hundred(){
        assert_eq!(parse_manual_row_count("1"),Ok(1));
        assert_eq!(parse_manual_row_count("12"),Ok(12));
        assert_eq!(parse_manual_row_count("100"),Ok(100));
        assert!(parse_manual_row_count("").is_err());
        assert!(parse_manual_row_count("0").is_err());
        assert!(parse_manual_row_count("101").is_err());
        assert!(parse_manual_row_count("1.5").is_err());
        assert!(parse_manual_row_count("-2").is_err());
    }

    #[test]
    fn shipment_removal_detects_values_and_source_assignments_in_every_removed_row(){
        let assignments=json!({"block-1":{"recipientId":"r2"}});
        assert!(!manual_row_has_data(
            &json!({"id":"r1","items":[{}]}),&assignments
        ));
        assert!(manual_row_has_data(
            &json!({"id":"r2","items":[{}]}),&assignments
        ));
        assert!(manual_row_has_data(
            &json!({"id":"r3","address":"강원도 홍천군","items":[{}]}),
            &assignments
        ));
        assert!(manual_row_has_data(
            &json!({"id":"r4","dispatchOrigin":"STORE","freightCode":"010"}),
            &assignments
        ));
        assert!(manual_row_has_data(
            &json!({"id":"r5","freightCode":"020"}),
            &assignments
        ));
        assert!(manual_row_has_data(
            &json!({"id":"r6","remoteDelivery":{"manual":true,"checked":false}}),
            &assignments
        ));
    }

    #[test]
    fn source_assignment_moves_to_the_next_missing_required_recipient_field(){
        let model=json!({"rows":[
            {"id":"r1","name":"홍길동","address":"","mobile":"010"},
            {"id":"r2","name":"","address":"","mobile":""}
        ]});
        let next=next_missing_recipient_cell(&model,0,"name").unwrap();
        assert_eq!(next,ManualCellTarget{
            row:0,item:None,field:"address".into()
        });
    }

    #[test]
    fn manual_undo_history_is_bounded_and_keeps_the_latest_frames(){
        let mut history=Vec::new();
        for value in 0..101{
            push_manual_history(&mut history,ManualHistoryFrame{
                model:json!({"value":value}),
                assignment_order:Vec::new(),
                remote_rows:Vec::new(),
                view_quote:None,
                selected_recipient:0,
                selected_item:None,
                selected_field:"name".into(),
            });
        }
        assert_eq!(history.len(),100);
        assert_eq!(history.first().unwrap().model["value"],1);
        assert_eq!(history.last().unwrap().model["value"],100);
        assert_eq!(history.pop().unwrap().model["value"],100);
    }

    #[test]
    fn shipment_count_is_one_date_selector_segmented_control(){
        let manual=include_str!("manual_workspace.rs");
        let navigation=include_str!("navigation.rs");
        let count_row=manual.split("let current_count=header_row_count").nth(1).unwrap()
            .split("let count_commit=").next().unwrap();
        assert_eq!(
            count_row.matches("crate::navigation::date_navigation_count_control(").count(),1
        );
        assert!(!count_row.contains("date_navigation_step_button("));
        assert!(!count_row.contains("TextEdit::singleline("),
            "the count editor must live inside the shared segmented control");
        assert!(count_row.contains("count_control.decrement_clicked"));
        assert!(count_row.contains("count_control.increment_clicked"));
        assert!(count_row.contains("count_control.input"));
        let count_flow=manual.split("let current_count=header_row_count").nth(1).unwrap()
            .split("if count_resize_requested").next().unwrap();
        assert!(count_flow.contains("self.request_resize(count,ctx)"),
            "the native asynchronous resize flow must remain in place");

        let primitives=include_str!("ui_primitives.rs");
        let segmented=primitives.split("fn date_navigation_segmented_surface<R>(").nth(1)
            .expect("shared segmented surface must be owned by ui_primitives")
            .split("/// A fixed segment").next().unwrap();
        assert!(segmented.contains("rect_filled("));
        assert!(segmented.contains("highlight::prioritized_stroke("));
        assert_eq!(segmented.matches("highlight::paint_parts(").count(),1);
        assert!(segmented.contains("highlight::segment_outline_rect(outer)"));
        assert!(!segmented.contains("rect_stroke("));

        let control=navigation.split("pub fn date_navigation_count_control(").nth(1).unwrap()
            .split("/// Shared calendar navigation").next().unwrap();
        for token in [
            "date_navigation_segmented_surface(",
            "date_navigation_segment_button(",
            "management_date_text_field_impl(",
            "FRAME_STROKE_WIDTH",
            "MANAGEMENT_DATE_NAV_BUTTON_WIDTH",
            "theme::INPUT_HEIGHT"
        ]{
            assert!(control.contains(token),"missing segmented control detail: {token}");
        }
    }

    #[test]
    fn manual_scroll_surface_owns_quantity_and_freight_controls(){
        let source=include_str!("manual_workspace.rs");
        let layout=source.split("let body_height=panel.available_height()")
            .nth(1).expect("right card scroll height comes from the panel")
            .split("let input_settled=").next().unwrap();
        assert!(layout.contains("manual-reception-style-cards"),
            "all cards must be in the right independent scroll area");
        assert!(layout.contains("crate::ui_layout::fixed_result_viewport("),
            "the shared fixed viewport owns the right card scroll and body height");
        assert!(layout.contains("reception_freight_money_row(") && layout.contains("reception_carrier_controls("),
            "the price row and carrier selectors must both use the shared Reception components in the scroll");
        assert!(layout.contains("reception_item_origin_action_editable("),
            "dispatch origin must stay inside the product/freight card");
        assert!(layout.contains("self.selected_field==\"shippingCharge\""),
            "freight direct editing must remain accessible");
        let editor=source.split("fn selected_cell_editor_on_rect(").nth(1)
            .unwrap().split("fn queue_cell_navigation(").next().unwrap();
        assert!(editor.contains("ui.scroll_to_rect(rect,"),
            "focused cells must scroll into view");
    }

    #[test]
    fn manual_cards_reuse_the_real_reception_renderers(){
        // Stop at the first production/test boundary by its module name.
        // Avoid newline-sensitive matching: Windows may check out CRLF.
        let source=include_str!("manual_workspace.rs")
            .split("mod manual_assignment_gesture_tests{")
            .next().expect("production/test source boundary");
        let render=source.split("pub fn show(").nth(1).unwrap()
            .split("fn manual_hover_target(").next().unwrap();
        assert_eq!(render.matches("reception_section_with_header(").count(),3);
        for (ui,title) in [("source_ui","발주 원문"),("sheet","배송 정보"),("sheet","품목 및 운임")] {
            let compact=render.split_whitespace().collect::<String>();
            let call=format!("crate::card::reception_section_with_header({ui},\"{}\",",title.replace(' ',""));
            assert!(compact.contains(&call),"missing shared reception section: {title}");
        }
        for common in [
            "crate::composite_reception::reception_recipient_fields_with_search(",
            "crate::table::inline(",
            "reception_item_money_row(",
            "reception_item_header_action(",
            "reception_freight_money_row(",
            "reception_item_origin_action_editable(",
            "reception_recipient_navigator_with_feedback("
        ] {
            assert!(render.contains(common),"{common} is not reused");
        }
        // Compare the CURRENT intake master, not merely the presence of a
        // legacy helper that happens to share a lower-level painter.
        let intake=include_str!("main.rs");
        let shared_recipient=include_str!("composite_reception.rs");
        assert!(shared_recipient.contains("reception_recipient_fields_with_search(ui,name,address,mobile,phone,note,active,None).0"));
        assert!(shared_recipient.contains(")->([Response;5],bool,bool){"));
        assert!(render.contains("let (responses,search_clicked,base_hovered)=crate::composite_reception::reception_recipient_fields_with_search("));
        assert!(intake.contains("let (responses,search_clicked,base_hovered) = crate::composite_reception::reception_recipient_fields_with_search("));
        for shared in ["crate::table::InlineHeader::ReceptionMoney{","reception_item_money_row(",
            "reception_item_numeric_editor(","reception_freight_money_row(",
            "show_selection_modal("]{
            assert!(intake.contains(shared)&&source.contains(shared),
                "intake/manual editable contract drift: {shared}");
        }
        assert!(!render.contains("reception_items_header_with_amount_label("));
        assert!(!render.contains("reception_item_row_editable("));
        assert!(!render.contains("\"step_manual_quantity\""));
        assert!(render.contains("map(crate::indexed_quote)") &&
            intake.contains("map(indexed_quote)"));
        assert!(render.contains("quote.item(item_id)") &&
            intake.contains("quote.item(item_id)"));
        assert!(render.contains("crate::indexed_billable_freight(") &&
            intake.contains("indexed_billable_freight("));
        assert!(render.contains("field!=\"product\" && self.cell_editor_open()"));
        assert!(render.contains("item_editor::product_click_intent("));
        assert!(intake.contains("item_editor::product_click_intent("));
        assert!(source.contains("ItemEditor::new("));
        assert!(!render.contains("interaction.double_clicked()"));
        assert!(!source.contains("ProductSearch::new("));
        assert!(source.contains("crate::input::reception_numeric_edit_finished("));
        assert!(render.contains("self.focus_editor=!blur_commit"));
        assert!(render.contains("reception_item_delete_confirmation("));
        assert!(source.contains("add_selected_manual_product(service.as_ref()"));
        assert!(source.contains("ReadOperation::CalculateReceptionQuote"));
        assert!(!render.contains("manual_linked_table_cell("));
        assert!(!render.contains("manual_table_heading("));
        assert!(!render.contains("egui::Grid::new((\"manual-products\""));
        assert!(render.contains("selected_cell_editor_on_rect("),
            "direct edits must overlay the shared input cell");
        let navigator=render.split("let mut next_recipient=None;").nth(1).unwrap()
            .split("},|fields|{").next().unwrap();
        assert!(navigator.contains("reception_recipient_navigator_with_feedback("));
        let (feedback_setup,header)=navigator.split_once("|header|{").unwrap();
        assert!(feedback_setup.contains("let navigation_feedback=(!self.direct_input).then_some(shipment_navigation_highlight);"));
        assert!(header.contains("navigation_feedback"));
        assert!(!header.contains("self.direct_input"));
        assert!(navigator.contains("rows.len(),can_switch"));
        assert!(!navigator.contains("add_enabled_ui("),
            "only arrow segments may be disabled; the multi-delivery name and count stay visible");
    }

    #[test]
    fn manual_editor_keeps_one_delivery_visible_without_dropping_other_rows(){
        assert_eq!(visible_manual_shipment(0,0),None);
        assert_eq!(visible_manual_shipment(0,3),Some(0));
        assert_eq!(visible_manual_shipment(1,3),Some(1));
        assert_eq!(visible_manual_shipment(2,3),Some(2));
        assert_eq!(visible_manual_shipment(9,3),Some(2));
    }

    #[test]
    fn source_drag_feedback_starts_on_press_and_uses_a_cursor_following_preview(){
        let source_view=include_str!("manual_source_view.rs");
        let workspace=include_str!("manual_workspace.rs");
        assert!(source_view.contains("pointer.button_pressed(egui::PointerButton::Primary)"),
            "drag feedback must start on primary press");
        assert!(source_view.contains("crate::drag_drop::primary_dragged(&response)"),
            "actual drag classification must retain egui's native threshold");
        assert!(workspace.contains("interaction.drag_moved"));
        assert!(workspace.contains("drag_anchor_offset"));
        assert!(workspace.contains("pointer-anchor_offset"));
        assert!(workspace.contains("paint_manual_source_drag_preview("));
    }

    const PALETTE_RAW:&str="김준희 김준희 서울";

    fn palette_model(assignments:Value)->Value{
        json!({
            "rows":[{"id":"r1","name":"","items":[]},{"id":"r2","name":"","items":[]}],
            "blocks":[
                {"id":"source-a","start":0,"end":3,"text":"김준희","targetId":"r1","field":"name"},
                {"id":"source-b","start":4,"end":7,"text":"김준희","targetId":"r1","field":"name"},
                {"id":"source-c","start":8,"end":10,"text":"서울","targetId":"r1","field":"address"}
            ],
            "assignments":assignments
        })
    }

    fn assert_palette_source(data:&ManualRenderData,id:&str,owner:&str,field:&str,classified:bool){
        let span=data.spans.iter().find(|span|span.source_id.as_deref()==Some(id))
            .expect("exact native source ID must survive projection");
        assert_eq!(span.key,source_highlight::key(owner,owner,field));
        assert_eq!(data.assigned_ids.contains(id),classified);
        let style=source_highlight::manual_source_block_style(span,None,&data.assigned_ids);
        let (fill,ink,border)=if classified{
            (theme::source_block_palette(theme::SourceBlockRole::ManualClassified).fill,theme::source_block_palette(theme::SourceBlockRole::ManualClassified).text,
                theme::source_block_palette(theme::SourceBlockRole::ManualClassified).border)
        }else{
            (theme::source_block_palette(theme::SourceBlockRole::ManualUnassigned).fill,theme::source_block_palette(theme::SourceBlockRole::ManualUnassigned).text,
                theme::source_block_palette(theme::SourceBlockRole::ManualUnassigned).border)
        };
        assert_eq!((style.fill,style.text,style.border),(fill,ink,border));
    }

    #[test]
    fn manual_source_palette_reads_exact_native_assignment_ids(){
        let model=palette_model(json!({
            "source-a":{"recipientId":"r2","field":"name"},
            "source-b":null,"source-c":[],
            "not-an-object":"r2","also-not-an-object":true,"number":1
        }));
        let data=ManualRenderData::new(PALETTE_RAW,&model);
        assert_eq!(data.assigned_ids,std::collections::HashSet::from(["source-a".to_owned()]));
        assert_eq!(data.spans.len(),3);
        assert_palette_source(&data,"source-a","r2","name",true);
        assert_palette_source(&data,"source-b","r1","name",false);
        assert_palette_source(&data,"source-c","r1","address",false);

        // Even identical text linked to the same destination must not
        // cause another source block to be marked classified.
        let same_target=ManualRenderData::new(PALETTE_RAW,&palette_model(json!({
            "source-a":{"recipientId":"r1","field":"name"}
        })));
        assert_palette_source(&same_target,"source-a","r1","name",true);
        assert_palette_source(&same_target,"source-b","r1","name",false);
    }

    // No native worker or operational DB: deliver synthetic native outcomes
    // through the real receiver and render the actual workspace headlessly.
    fn palette_test_workspace()->ManualWorkspace{
        ManualWorkspace{
            order_id:"synthetic-palette-order".into(),direct_input:false,
            raw:PALETTE_RAW.into(),order_type:"".into(),
            client_id:None,gateway:Arc::new(crate::gateway::LocalGateway),base_order:None,audit_before:None,
            cached_quote:None,model:None,render_data:None,
            assignment_order:Vec::new(),remote_rows:Vec::new(),view_quote:None,
            selected_recipient:0,selected_item:None,selected_field:"name".into(),
            assignment_gesture:ManualAssignmentGesture::default(),
            edit_text:String::new(),focus_editor:false,active_editor_id:None,address_popup:None,sender_panel:Default::default(),
            editor_click_at:None,pending_click_at:None,
            row_count_text:"1".into(),
            shipment_navigation_highlight_until:None,
            history:Vec::new(),pending_select_after_apply:None,
            advance_after_apply:None,last_action:None,action_pending:false,
            confirm_discard:false,confirm_apply:false,
            item_detail:None,pending_item_detail:None,detail_write_pending:false,
            add_product_picker:None,item_remove_confirmation:None,
            remove_recipient_pending:None,remove_recipient_target:None,reset_pending:false,
            receiver:None,error:None,dirty:false,applied:None,
        }
    }

    fn deliver_palette_outcome(workspace:&mut ManualWorkspace,outcome:Outcome){
        let (tx,rx)=mpsc::channel();
        assert!(tx.send(Ok(outcome)).is_ok());
        workspace.receiver=Some(rx);
    }

    fn palette_frame(workspace:&mut ManualWorkspace,ctx:&Context)
        ->std::rc::Rc<ManualRenderData>{
        let area=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,1000.0));
        let mut hover=source_highlight::HoverState::default();
        let mut source_hover=None;
        let _=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
            assert!(workspace.show(ctx,area,360.0,&mut hover,&mut source_hover).is_none());
        });
        assert!(!workspace.busy(),"headless frame must not dispatch a business request");
        workspace.render_data.as_ref().expect("workspace must render its native model").clone()
    }

    #[test]
    fn direct_contact_labels_have_no_required_stars_in_the_entry_dialog(){
        let ctx=crate::ui_test_support::test_context();
        let mut workspace=palette_test_workspace();
        workspace.direct_input=true;
        workspace.raw.clear();
        deliver_palette_outcome(&mut workspace,Outcome::Initial{
            order:json!({}),model:json!({"rows":[{"id":"r1","phone":"","mobile":"","items":[]}],
                "blocks":[],"assignments":{}}),assignment_order:Vec::new(),
            remote_rows:Vec::new(),view_quote:None
        });
        let area=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let mut hover=source_highlight::HoverState::default();
        let mut source_hover=None;
        let mut frame=egui::FullOutput::default();
        for _ in 0..3{
            frame=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
                assert!(workspace.show(ctx,area,360.0,&mut hover,&mut source_hover).is_none());
            });
        }
        for caption in ["휴대폰","전화"]{
            assert!(!crate::ui_test_support::painted_text_rects(&frame,caption).is_empty());
        }
        assert!(crate::ui_test_support::painted_text_rects(&frame,"*").is_empty());
    }

    #[test]
    fn manual_source_palette_cache_reuses_frames_and_refreshes_after_assignment_release_and_undo(){
        let ctx=crate::ui_test_support::test_context();
        let mut workspace=palette_test_workspace();
        let empty=palette_model(json!({}));
        let assigned=palette_model(json!({"source-a":{"recipientId":"r2","field":"name"}}));
        deliver_palette_outcome(&mut workspace,Outcome::Initial{
            order:json!({}),model:empty.clone(),assignment_order:Vec::new(),
            remote_rows:Vec::new(),view_quote:None
        });
        let initial=palette_frame(&mut workspace,&ctx);
        assert_palette_source(&initial,"source-a","r1","name",false);
        assert!(std::rc::Rc::ptr_eq(&initial,&palette_frame(&mut workspace,&ctx)));

        deliver_palette_outcome(&mut workspace,Outcome::Updated{
            model:assigned,assignment_order:vec!["source-a".into()],
            remote_rows:Vec::new(),view_quote:None
        });
        let after_assign=palette_frame(&mut workspace,&ctx);
        assert!(!std::rc::Rc::ptr_eq(&initial,&after_assign));
        assert_palette_source(&after_assign,"source-a","r2","name",true);
        assert_palette_source(&after_assign,"source-b","r1","name",false);
        assert!(std::rc::Rc::ptr_eq(&after_assign,&palette_frame(&mut workspace,&ctx)));

        deliver_palette_outcome(&mut workspace,Outcome::Updated{
            model:empty,assignment_order:Vec::new(),remote_rows:Vec::new(),view_quote:None
        });
        let after_release=palette_frame(&mut workspace,&ctx);
        assert!(!std::rc::Rc::ptr_eq(&after_assign,&after_release));
        assert_palette_source(&after_release,"source-a","r1","name",false);

        workspace.undo();
        let undo_release=palette_frame(&mut workspace,&ctx);
        assert!(!std::rc::Rc::ptr_eq(&after_release,&undo_release));
        assert_palette_source(&undo_release,"source-a","r2","name",true);
        assert_eq!(workspace.assignment_order,vec!["source-a".to_owned()]);

        workspace.undo();
        let undo_assign=palette_frame(&mut workspace,&ctx);
        assert!(!std::rc::Rc::ptr_eq(&undo_release,&undo_assign));
        assert_palette_source(&undo_assign,"source-a","r1","name",false);
        assert_palette_source(&undo_assign,"source-b","r1","name",false);
        assert!(workspace.assignment_order.is_empty());
        // Held snapshots remain immutable through subsequent model updates.
        assert_palette_source(&after_assign,"source-a","r2","name",true);
    }

    #[test]
    fn manual_source_and_destination_hover_share_the_same_link_identity(){
        let key=source_highlight::key("recipient-1","item-1","product");
        let span=source_highlight::LinkedSpan{
            start:0,end:6,start_char:0,end_char:6,
            key:key.clone(),source_id:Some("0:6".into())
        };
        let spans=vec![span];
        assert_eq!(
            manual_hover_target(Some(key.clone()),None,&spans),
            Some(key.clone()),
            "hovering the destination cell must highlight and scroll to its source"
        );
        assert_eq!(
            manual_hover_target(None,Some(key.clone()),&spans),
            Some(key.clone()),
            "hovering the source block must highlight its destination cell"
        );
        let stale=source_highlight::key("recipient-old","item-1","product");
        assert_eq!(manual_hover_target(None,Some(stale),&spans),None);
    }

    #[test]
    fn source_block_assignment_requires_a_matching_cell_kind(){
        assert!(manual_cell_matches_source(false,"name","name"));
        assert!(manual_cell_matches_source(false,"address","address"));
        assert!(!manual_cell_matches_source(false,"unitPrice","product"));
        assert!(!manual_cell_matches_source(false,"name","quantity"));
        assert!(manual_cell_matches_source(true,"product","product"));
        assert!(manual_cell_matches_source(true,"quantity","quantity"));
        assert!(!manual_cell_matches_source(true,"product","name"));
    }

    #[test]
    fn every_nested_manual_dialog_uses_the_real_foreground_window(){
        assert_eq!(nested_modal_id(true,false,false,false,false),
            Some("native-manual-product-search"));
        assert_eq!(nested_modal_id(false,true,false,false,false),
            Some("manual-shipment-removal"));
        assert_eq!(nested_modal_id(false,false,true,false,false),
            Some("manual-reset-confirm"));
        assert_eq!(nested_modal_id(false,false,false,true,false),
            Some("manual-completion-prompt"));
        assert_eq!(nested_modal_id(false,false,false,false,true),
            Some("manual-discard-prompt"));
        assert_eq!(nested_modal_id(false,false,false,false,false),None);
        let source=include_str!("manual_workspace.rs");
        let render=source.split("pub fn show(").nth(1).unwrap()
            .split("fn manual_hover_target(").next().unwrap();
        assert!(render.contains("modal_foreground_for_window(ctx,window_id)"));
        assert!(!render.contains("modal_backdrop_for_window("));
        assert!(render.contains("if apply_clicked{apply=true;}"));
        assert!(render.contains("right,\"적용\",ButtonRole::Primary,true"));
        assert!(!render.contains("피드백 없이 진행"));
        assert!(!render.contains("AI 자동분류 개선"));
        assert!(render.contains("if proceed"));
        assert!(render.contains("self.confirm_apply=false;"));
        assert!(render.contains("self.apply(ctx);"),
            "the native apply action must be reached from the explicit proceed branch");
        assert!(!render.contains("초안 적용 후 주문 확인 필요"),
            "the generic order-confirmation hint must not occupy a header row");
        assert!(!render.contains("status_label.on_hover_text(&notice)"));
        assert!(render.contains("crate::floating_notice::sync(ctx,\"manual_workspace_error\""),
            "actual failures use the common notice instead of a hidden tooltip");
    }

    #[test]
    fn escape_closes_only_the_topmost_nested_prompt(){
        assert_eq!(escape_action(false,true,false,false,false,false,false),
            EscapeAction::CloseProductSearch);
        assert_eq!(escape_action(false,false,true,false,false,false,false),
            EscapeAction::CancelShipmentRemoval);
        assert_eq!(escape_action(false,false,false,true,false,false,false),
            EscapeAction::CancelReset);
        assert_eq!(escape_action(false,false,false,false,true,false,false),
            EscapeAction::CancelApply);
        assert_eq!(escape_action(false,false,false,false,false,true,false),
            EscapeAction::CancelDiscard);
    }

    #[test]
    fn escape_reverts_uncommitted_cell_before_requesting_workspace_close(){
        assert_eq!(escape_action(false,false,false,false,false,false,true),
            EscapeAction::RevertCell);
        assert_eq!(escape_action(false,false,false,false,false,false,false),
            EscapeAction::RequestClose);
        assert_eq!(escape_action(true,false,false,false,false,false,true),
            EscapeAction::Ignore);
    }

    #[test]
    fn pending_quantity_status_reports_the_exact_number_of_items(){
        let ready=json!({"rows":[{"items":[
            {"productId":"p1","quantity":2,"quantityConfirmed":true}
        ]}]});
        let pending=json!({"rows":[{"items":[
            {"productId":"p1","quantity":null,"quantityConfirmed":false},
            {"name":"BD 709","quantity":0,"quantityConfirmed":false},
            {"quantity":null}
        ]}]});
        assert_eq!(model_pending_quantity_count(&ready),0);
        assert_eq!(model_pending_quantity_count(&pending),2);
    }
}

#[cfg(test)]
mod manual_pending_interaction_tests {
    use super::*;

    #[test]
    fn pending_quantities_leave_other_shipments_and_items_available(){
        let model=json!({"rows":[
            {"id":"r1","items":[{"id":"i1","productId":"p1","quantity":null,"quantityConfirmed":false},
                {"id":"i2","productId":"p2","quantity":null,"quantityConfirmed":false}]},
            {"id":"r2","items":[]}],
            "blocks":[{"id":"p","field":"product"},{"id":"q","field":"quantity"},{"id":"n","field":"name"}],
            "assignments":{}});
        assert_eq!(model_pending_quantity_count(&model),2);
        assert!(manual_worksheet_cells(&model,true).iter().all(|(_,cell)|cell.enabled));
        for row in [0,1]{
            let target=ManualCellTarget{row,item:None,field:"newProduct".into()};
            assert!(manual_assignment_payload(&model,"p",&target).is_ok());
        }
        for item in ["i1","i2"]{
            let target=ManualCellTarget{row:0,item:Some(item.into()),field:"quantity".into()};
            assert!(manual_assignment_payload(&model,"q",&target).is_ok());
        }
        let other=ManualCellTarget{row:1,item:None,field:"name".into()};
        assert!(manual_assignment_payload(&model,"n",&other).is_ok());
        assert!(model_has_pending_quantity(&model));
    }

    #[test]
    fn any_unconfirmed_product_quantity_blocks_final_apply(){
        let ready=json!({"rows":[{"items":[
            {"productId":"p1","quantity":2,"quantityConfirmed":true}
        ]}]});
        let pending=json!({"rows":[{"items":[
            {"productId":"p1","quantity":null,"quantityConfirmed":false}
        ]}]});
        let empty=json!({"rows":[{"items":[{"quantity":null}]}]});
        assert!(!model_has_pending_quantity(&ready));
        assert!(model_has_pending_quantity(&pending));
        assert!(!model_has_pending_quantity(&empty));
    }
}

#[cfg(test)]
mod manual_remote_row_tests {
    use super::*;
    #[test]
    fn freight_edits_reuse_remote_decisions_but_address_override_and_error_do_not(){
        let old=json!({"id":"r1","address":"제주특별자치도 제주시 1"});
        let model=json!({"rows":[old.clone()]});
        let cached=json!({"checked":true});
        let rows=vec![("r1".to_owned(),text(&old,"address").to_owned(),Ok(cached.clone()))];
        let mut changed=old.clone();
        changed["shippingCharges"]=json!({"STORE":4000});
        assert_eq!(reusable_remote_decision(&model,&rows,&changed),Some(&cached));
        changed["remoteDelivery"]=json!({"checked":false,"manual":true});
        assert!(reusable_remote_decision(&model,&rows,&changed).is_none());
        changed=old.clone();
        changed["address"]=json!("서울특별시 1");
        assert!(reusable_remote_decision(&model,&rows,&changed).is_none());
        let failed=vec![("r1".to_owned(),text(&old,"address").to_owned(),Err("failed".to_owned()))];
        assert!(reusable_remote_decision(&model,&failed,&old).is_none());
    }
    #[test]
    fn decision_is_bound_to_both_recipient_and_exact_address(){
        let row=json!({"id":"r1","address":"제주특별자치도 제주시 1"});
        let reference=vec![("r1".to_owned(),"제주특별자치도 제주시 1".to_owned(),
            Ok(json!({"status":"auto","checked":true})))];
        let decision=remote_for(&reference,&row)
            .and_then(|result|result.as_ref().ok()).unwrap();
        assert_eq!(decision["checked"],true);
        assert!(remote_for(&reference,&json!({"id":"r1","address":"서울특별시 1"}))
            .is_none());
        assert!(remote_for(&reference,&json!({
            "id":"r2","address":"제주특별자치도 제주시 1"
        })).is_none());
    }
}

#[cfg(test)]
mod quote_reuse_tests {
    use super::*;

    fn sample()->Value {
        json!({
            "id":"draft","applyVat":false,
            "recipients":[{
                "id":"r1","name":"원본 이름","address":"서울특별시 중구",
                "mobile":"010-1234-5678","phone":"","note":"문 앞",
                "freightCode":"010","dispatchOrigin":"FACTORY",
                "shippingCharges":{"FACTORY":3000},
                "remoteDelivery":{"address":"서울특별시 중구",
                    "checked":false,"manual":false},
                "vatOverride":false,"vatRateBps":1000,
                "items":[{
                    "id":"i1","productId":"p1","variantId":"v1",
                    "quantity":2,"unitPrice":6000,"origin":"FACTORY"
                }]
            }]
        })
    }

    #[test]
    fn contact_edits_do_not_change_native_price_inputs(){
        let original=sample();
        for field in ["name","mobile","phone","note"]{
            let mut updated=original.clone();
            updated["recipients"][0][field]=json!("작업자 수정");
            assert_eq!(
                price_input_snapshot(&original),price_input_snapshot(&updated),
                "editing {field} must not refresh the invoice"
            );
        }
        let mut source_labels=original.clone();
        source_labels["recipients"][0]["sources"]=json!([{"field":"name"}]);
        assert_eq!(price_input_snapshot(&original),price_input_snapshot(&source_labels));
    }

    #[test]
    fn financial_changes_invalidate_the_prior_quote(){
        let original=sample();
        for (path,value) in [
            ("address",json!("제주특별자치도 제주시")),
            ("dispatchOrigin",json!("STORE")),
            ("freightCode",json!("020")),
            ("shippingCharges",json!({"FACTORY":4500})),
            ("remoteDelivery",json!({"checked":true,"manual":true})),
            ("lineVatOverrides",json!({"items":{"item":true},"freight":false})),
            ("vatOverride",json!(true)),
            ("vatRateBps",json!(2000)),
        ]{
            let mut updated=original.clone();
            updated["recipients"][0][path]=value;
            assert_ne!(price_input_snapshot(&original),
                price_input_snapshot(&updated),"{path}");
        }
        for (path,value) in [
            ("productId",json!("p2")),("variantId",json!("v2")),
            ("quantity",json!(3)),("unitPrice",json!(7300)),
            ("manualUnitPrice",json!(7200)),("origin",json!("STORE"))
        ]{
            let mut updated=original.clone();
            updated["recipients"][0]["items"][0][path]=value;
            assert_ne!(price_input_snapshot(&original),
                price_input_snapshot(&updated),"{path}");
        }
        let mut vat=original.clone();
        vat["applyVat"]=json!(true);
        assert_ne!(price_input_snapshot(&original),price_input_snapshot(&vat));
    }

    #[test]
    fn existing_complete_quote_is_reused_without_arithmetic(){
        let mut updated=sample();
        updated["recipients"][0]["note"]=json!("관리 메모만 수정됨");
        let saved=json!({
            "authorityRevision":9,"sourceRaw":"원문","orderId":"draft",
            "clientId":"c1","orderType":"AGENCY",
            "shippingFee":3000,"shippingVersion":2,
            "subtotal":12000,"vatAmount":0,"total":15000,
            "pendingRecipients":[],
            "linePrices":[{"itemId":"i1","amount":12000}],
            "freightLines":[{"recipientId":"r1","origin":"FACTORY",
                "appliedCharge":3000,"billableCharge":3000}]
        });
        let restored=reuse_native_quote(Some(&saved),&updated).unwrap();
        assert_eq!(restored["totals"]["total"],15000);
        assert_eq!(restored["totals"]["pendingRecipients"],json!([]));
        assert_eq!(restored["linePrices"],saved["linePrices"]);
        assert_eq!(restored["freightLines"],saved["freightLines"]);
        assert_eq!(restored["order"]["recipients"][0]["note"],
            "관리 메모만 수정됨");
        assert_eq!(restored["order"]["shippingFee"],3000);
    }

    #[test]
    fn legacy_incomplete_quote_requires_native_recalculation(){
        let order=sample();
        let stale=json!({
            "authorityRevision":1,"linePrices":[{"itemId":"i1"}],
            "freightLines":[]
        });
        assert!(reuse_native_quote(Some(&stale),&order).is_none());
        assert!(reuse_native_quote(None,&order).is_none());
    }
}


#[cfg(test)]
mod inline_recognition_identity_tests{
    use super::*;

    #[test]
    fn inline_product_changes_keep_reducer_link_order(){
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
        let product=json!({"id":"p","name":"BD SS-B / 스피커스탠드 케이스",
            "saleStatus":"판매중","categories":["music"],"origin":"FACTORY",
            "variants":[{"id":"v","color":"Black","wholesale":30000}]});
        let gateway=Fixture(json!({"products":[product],"clients":[],
            "categories":[{"id":"music","name":"스탠드"}]}));
        let raw="반도 SSB 가방 2EA\n반도 705 보면대 1EA".to_owned();
        let recognition=json!({"recipients":[
            {"id":"r","name":"테스트가","sources":[],"items":[{"id":"i","name":"반도 SSB 가방",
                "raw":"반도 SSB 가방 2EA","quantity":2,"quantityConfirmed":true,"issues":[],"sources":[]}]},
            {"id":"s","name":"테스트나","sources":[],"items":[{"id":"j","name":"반도 705 보면대",
                "raw":"반도 705 보면대 1EA","quantity":1,"quantityConfirmed":true,"issues":[],"sources":[]}]}
        ],"unassigned":[]});
        let saved=json!({"model":{"rows":recognition["recipients"],"blocks":[
            {"id":"a","text":"반도 SSB 가방","start":0,"end":9},
            {"id":"b","text":"2EA","start":10,"end":13},
            {"id":"z","text":"반도 705 보면대","start":14,"end":24}],
            "assignments":{"a":{"recipientId":"r","itemId":"i","field":"product"},
                "b":{"recipientId":"r","itemId":"i","field":"quantity"},
                "z":{"recipientId":"s","itemId":"j","field":"product"}}},
            "assignmentOrder":["z","a","b"]});
        let source=WorkingReception{
            id:"draft-identity".into(),raw:raw.clone(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some(raw),analysis_evidence:Some(recognition),
            analysis_view:None,client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,manual_model:Some(saved),
            folder_image_key:None,edit_history:Vec::new(),
        };
        for (field,value) in [
            ("product",json!({"recommendedProductId":"p","recommendedVariantId":"v"})),
            ("product",json!({"product":product})),("removeItem",Value::Null),
            ("quantity",json!("3"))
        ]{
            let event=apply_inline(&gateway,&source,&InlineRequest{recipient_id:"r".into(),
                item_id:Some("i".into()),field:field.into(),value}).expect("inline edit");
            let Event::Applied{model,order,assignment_order,audit_before,..}=event else{panic!()};
            assert_eq!(audit_before["assignmentOrder"],json!(["z","a","b"]));
            assert_eq!(order["recipients"][1]["items"][0]["id"],"j");
            assert_eq!(model["assignments"]["z"]["itemId"],"j");
            if field=="product"{
                assert_eq!(assignment_order,["z","b"]);
                assert_eq!(order["recipients"][0]["items"][0]["productId"],"p");
                assert_eq!(order["recipients"][0]["items"][0]["quantity"],2);
            }else if field=="removeItem"{
                assert_eq!(assignment_order,["z"]);
            }else{
                assert_eq!(assignment_order,["z","a","b"]);
                assert_eq!(order["recipients"][0]["items"][0]["quantity"],3);
            }
        }
    }

    #[test]
    fn updated_links_distinguish_empty_missing_and_invalid_order(){
        let previous=json!(["z","b"]);
        let mut result=json!({"model":{"assignments":{"z":{},"b":{}}}});
        assert_eq!(updated_assignment_order(&result,&previous).unwrap(),["z","b"]);
        for invalid in [json!(["z","z"]),json!(["z",1]),json!(["z","x"]),Value::Null]{
            result["assignmentOrder"]=invalid;
            assert!(updated_assignment_order(&result,&previous).is_err());
        }
        result["model"]["assignments"]=json!({});
        result["assignmentOrder"]=json!([]);
        assert!(updated_assignment_order(&result,&previous).unwrap().is_empty());
    }

    #[test]
    fn legacy_binding_order_never_guesses_or_repairs_explicit_corruption(){
        let mut saved=json!({"model":{"assignments":{}}});
        assert!(restored_assignment_order(&saved).unwrap().is_empty());
        saved["model"]["assignments"]["b"]=json!({});
        assert_eq!(restored_assignment_order(&saved).unwrap(),["b"]);
        saved["model"]["assignments"]["a"]=json!({});
        assert!(restored_assignment_order(&saved).is_err());
        for invalid in [json!([]),Value::Null,json!(["a","a"]),json!(["x","a"])]{
            saved["assignmentOrder"]=invalid;
            assert!(restored_assignment_order(&saved).is_err());
        }
        saved["assignmentOrder"]=json!(["b","a"]);
        assert_eq!(restored_assignment_order(&saved).unwrap(),["b","a"]);
    }

    #[test]
    fn delivery_sender_override_and_restore_leave_other_rows_alone(){
        let gateway=crate::gateway::LocalGateway;
        let initial=json!({"rows":[{"id":"a"},{"id":"b"}]});
        let mut request=json!({"order":{"id":"o"},"model":initial,"action":"set_manual_recipient_field",
            "cell":{"recipientId":"b","field":"deliverySender"},
            "value":{"name":"테스트 송하인","address":"세종대로 175 3층","phone":"02-000-0000"}});
        let changed=rule(&gateway,request.clone()).unwrap();
        assert_eq!(changed["model"]["rows"][0],initial["rows"][0]);
        assert_eq!(changed["model"]["rows"][1]["deliverySender"]["address"],"세종대로 175 3층");
        request["model"]=changed["model"].clone();
        request["value"]=Value::Null;
        assert_eq!(rule(&gateway,request.clone()).unwrap()["model"],initial);
        request["order"]["confirmedAt"]=json!("2026-12-17");
        assert!(rule(&gateway,request).is_err());
    }
    #[test]
    fn delivery_address_detail_updates_single_canonical_value(){
        let gateway=crate::gateway::LocalGateway;
        let mut model=json!({"rows":[{"id":"r","address":"세종대로 175 본관","postcode":"03172",
            "officialAddress":{"matchedAddress":"세종대로 175","roadAddress":"세종대로 175",
            "detailAddress":"본관","verifiedAddress":"세종대로 175 본관","postcode":"03172"}}]});
        for (detail,expected) in [(" 3층 ","세종대로 175 3층"),("3층","세종대로 175 3층"),("","세종대로 175")]{
            let updated=apply_address_detail(&gateway,json!({"order":{},"model":model,
                "action":"set_manual_recipient_field","cell":{"recipientId":"r","field":"addressDetail"},"value":detail})).unwrap();
            model=updated["model"].clone();
            let row=&model["rows"][0];
            assert_eq!(row["address"],expected);
            assert_eq!(row["officialAddress"]["verifiedAddress"],expected);
            assert_eq!(row["postcode"],"03172");
        }
    }
    #[test]
    fn inline_edit_persists_order_scoped_recipient_and_item_ids(){
        let gateway=crate::gateway::LocalGateway;
        let raw="김가상".to_owned();
        let recognition=json!({
            "recipients":[{"id":"recognition:recipient:0","name":"김가상",
                "address":"서울특별시 강남구 테헤란로 1","phone":"",
                "mobile":"010-1111-2222","note":"","sources":[],
                "items":[{"id":"recognition:item:0:0","raw":"709 1개",
                    "name":"709","quantity":1,"quantityConfirmed":true,
                    "productId":"p709","variantId":"v709","issues":[],
                    "sources":[]}]}],
            "candidates":[{"id":"candidate-1",
                "recipientId":"recognition:recipient:0",
                "itemId":"recognition:item:0:0"}],
            "unassigned":[]
        });
        let source=WorkingReception{
            id:"draft-identity".into(),raw:raw.clone(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:Some(raw),analysis_evidence:Some(recognition),
            analysis_view:None,client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,
            folder_image_key:None,edit_history:Vec::new(),
        };
        // Current dealer recognition must be used for the editor and
        // document review without rewriting the immutable first evidence.
        let mut current=source.clone();
        let first=current.analysis_evidence.clone();
        let mut latest=first.clone().unwrap();
        latest["recipients"][0]["name"]=json!("현재 분석");
        latest["materialStates"]=json!({"complete":true});
        latest["documentReview"]=json!({"schemaVersion":1,"complete":false,"materials":[]});
        current.analysis_view=Some(json!({"recognition":latest}));
        let evidence=current_recognition(&current).unwrap();
        let native=native_order(&gateway,&current,evidence).unwrap();
        assert_eq!(native["recipients"][0]["name"],"현재 분석");
        assert_eq!(native["documentReview"]["complete"],false);
        assert_eq!(current.analysis_evidence,first);
        // Initial recognition and old persisted display snapshots use the
        // provisional ID. Exercise both forms, not only the normalized one.
        for recipient_id in ["recognition:recipient:0","draft-identity:recognition:recipient:0"] {
        let event=apply_inline(&gateway,&source,&InlineRequest{
            recipient_id:recipient_id.into(),
            item_id:None,field:"note".into(),value:json!("작업자 메모")
        }).expect("inline cell edit");
        let Event::Applied{order,model,..}=event else{
            panic!("inline edit must return an applied model");
        };
        assert_eq!(order["recipients"][0]["id"],
            "draft-identity:recognition:recipient:0");
        assert_eq!(order["recipients"][0]["items"][0]["id"],
            "draft-identity:recognition:item:0:0");
        assert_eq!(model["rows"][0]["id"],
            "draft-identity:recognition:recipient:0");
        assert_eq!(model["rows"][0]["items"][0]["id"],
            "draft-identity:recognition:item:0:0");
        assert_eq!(order["analysisEvidence"][0]["recipientId"],
            "draft-identity:recognition:recipient:0");
        assert_eq!(order["analysisEvidence"][0]["itemId"],
            "draft-identity:recognition:item:0:0");
        assert_eq!(order["recipients"][0]["note"],"작업자 메모");
        let mut legacy=source.clone();
        // Legacy model IDs are normalized at the same boundary.
        let mut saved=model.clone();
        saved["rows"][0]["id"]=json!("recognition:recipient:0");
        saved["rows"][0]["items"][0]["id"]=json!("recognition:item:0:0");
        legacy.manual_model=Some(json!({"model":saved,"assignmentOrder":[]}));
        let edited=apply_inline(&gateway,&legacy,&InlineRequest{
            recipient_id:"recognition:recipient:0".into(),
            item_id:Some("recognition:item:0:0".into()),field:"quantity".into(),value:json!("3")
        }).expect("legacy quantity edit");
        let Event::Applied{order,..}=edited else{panic!("quantity edit");};
        assert_eq!(order["recipients"][0]["items"][0]["quantity"],3);
        let freight_request=InlineRequest{
            recipient_id:"recognition:recipient:0".into(),
            item_id:None,field:"shippingCharge".into(),value:json!(5000)
        };
        assert!(matches!(apply_inline(&gateway,&source,&freight_request),Err(message) if message==FREIGHT_NEEDS_CLIENT));
        let mut with_client=source.clone();
        with_client.client_id=Some("fixture-client".into());
        let freight=apply_inline(&gateway,&with_client,&freight_request).expect("provisional freight target");
        let Event::Applied{order,..}=freight else{panic!("freight edit");};
        assert_eq!(order["recipients"][0]["id"],"draft-identity:recognition:recipient:0");
        // Never guess another order's row, or silently choose the first.
        assert!(apply_inline(&gateway,&source,&InlineRequest{
            recipient_id:"another-order:recognition:recipient:0".into(),
            item_id:None,field:"note".into(),value:json!("wrong order")
        }).is_err());
        }
    }
}

#[cfg(test)]
mod direct_input_workspace_tests{
    use super::*;

    /// Exercise the native editor and the real preview SQLite autosave, not
    /// just a fabricated saved DIRECT model. The isolated child has no access
    /// to the caller's working or operating database.
    #[test]
    fn direct_input_editor_edits_reopen_through_sqlite_autosave(){
        const CHILD:&str="ASTERISM_SYNTHETIC_DIRECT_TEST_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","manual_workspace::direct_input_workspace_tests::direct_input_editor_edits_reopen_through_sqlite_autosave","--nocapture"])
                .env(CHILD,"1").env_remove("BANDO_EGUI_BUSINESS_DB")
                .env_remove("BANDO_EGUI_CLIENT_INDEX").env_remove("BANDO_EGUI_DEVELOPER_TEST")
                .env("BANDO_HUB_GATEWAY","local").output().unwrap();
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("DIRECT_AUTOSAVE_ROUNDTRIP_OK"));
            return;
        }
        assert_eq!(std::env::var(CHILD).unwrap(),"1");
        assert!(std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_none());
        let root=std::env::temp_dir().join(format!("asterism-direct-test-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(root.clone());
        std::env::set_var("LOCALAPPDATA",&root);
        std::env::set_var("APPDATA",&root);
        std::env::set_var("HOME",&root);
        let api:Arc<dyn BandoGateway>=Arc::new(crate::gateway::LocalGateway);
        let ctx=Context::default();
        let mut source=api.load_working_source().unwrap();
        let draft=|id:&str,raw:&str|WorkingReception{
            id:id.into(),raw:raw.into(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:None,analysis_evidence:None,analysis_view:None,
            client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None,business_id:None,sales_channel_id:None,
            pricing_preview:None,working_version:None,working_synced:false,
            manual_model:None,folder_image_key:None,edit_history:Vec::new(),
        };
        source.active_id=Some("direct-draft".into());
        source.raw=String::new();
        source.order_type="AGENCY".into();
        source.drafts=vec![draft("direct-draft",""),draft("other-draft","Other source")];
        source.revision=api.save_working_source(&source).unwrap();
        let wait=|editor:&mut ManualWorkspace|{
            let end=std::time::Instant::now()+std::time::Duration::from_secs(10);
            while editor.busy() && std::time::Instant::now()<end{
                editor.poll();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(!editor.busy(),"native editor worker timed out");
            assert!(editor.error.is_none(),"{:?}",editor.error);
        };
        let mut editor=ManualWorkspace::new_direct(source.drafts[0].clone(),api.clone(),ctx.clone());
        wait(&mut editor);
        assert_eq!(list(editor.model.as_ref().unwrap(),"rows").len(),1);
        editor.request_resize(2,&ctx);
        wait(&mut editor);
        let rows=list(editor.model.as_ref().unwrap(),"rows");
        assert_eq!(rows.len(),2);
        let a=text(&rows[0],"id").to_owned();
        let b=text(&rows[1],"id").to_owned();
        assert_ne!(a,b);
        for (rid,field,value) in [(&a,"name","QA recipient A"),(&b,"name","QA recipient B"),(&a,"note","QA memo A")]{
            editor.action("set_manual_recipient_field",json!({"cell":{"recipientId":rid,"field":field},"value":value}),&ctx);
            wait(&mut editor);
        }
        editor.apply(&ctx);
        wait(&mut editor);
        let (order,_,_)=editor.applied.take().expect("direct application");
        assert_eq!(order["recipients"][0]["name"],"QA recipient A");
        assert_eq!(order["recipients"][1]["name"],"QA recipient B");
        assert_eq!(order["recipients"][0]["note"],"QA memo A");
        // Same direct snapshot shape emitted by the main reception handler.
        let mut next=source.clone();
        next.drafts[0].manual_model=Some(json!({"mode":"DIRECT","sourceRaw":"","orderType":"AGENCY",
            "clientId":null,"model":editor.model.take().unwrap(),"assignmentOrder":editor.assignment_order}));
        let worker=crate::source_autosave::SourceAutosave::new(api.clone(),source.clone(),ctx.clone());
        worker.queue_with_feedback(next,Vec::new()).unwrap();
        drop(worker);
        let reopened=api.load_working_source().unwrap();
        assert!(reopened.revision>source.revision);
        assert_eq!(reopened.drafts[1].raw,"Other source");
        assert!(reopened.drafts[1].manual_model.is_none());
        let saved=&reopened.drafts[0];
        assert!(saved.analysis_raw.is_none()&&saved.analysis_evidence.is_none()&&saved.analysis_view.is_none());
        let display=crate::reception_service::ReceptionAnalysis::from_working_source(saved).unwrap();
        assert_eq!(display.recognition["recipients"][0]["name"],"QA recipient A");
        assert_eq!(display.recognition["recipients"][1]["name"],"QA recipient B");
        assert_eq!(display.recognition["recipients"][0]["note"],"QA memo A");
        assert!(display.source_recognition.is_none());
        let mut again=ManualWorkspace::new_direct(saved.clone(),api.clone(),ctx.clone());
        wait(&mut again);
        let rows=list(again.model.as_ref().unwrap(),"rows");
        assert_eq!(text(&rows[0],"id"),a);
        assert_eq!(text(&rows[1],"id"),b);
        assert_eq!(text(&rows[0],"note"),"QA memo A");
        assert!(list(again.model.as_ref().unwrap(),"blocks").is_empty());
        assert!(api.save_working_source(&source).is_err(),"stale snapshot must not erase the saved direct entry");
        assert_eq!(api.load_working_source().unwrap().drafts[0].manual_model,saved.manual_model);
        println!("DIRECT_AUTOSAVE_ROUNDTRIP_OK");
    }

    #[test]
    fn direct_input_has_one_initial_shipment_and_no_source_evidence(){
        let gateway=crate::gateway::LocalGateway;
        let row=WorkingReception{
            id:"direct-test".into(),raw:String::new(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:None,analysis_evidence:None,analysis_view:None,
            client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,manual_model:None,
            folder_image_key:None,edit_history:Vec::new(),
        };
        let order=native_direct_order(&gateway,&row).expect("direct order");
        assert_eq!(order["raw"],"");
        assert!(order.get("analysisEvidence").is_none());
        assert!(order.get("analysisRaw").is_none());
        let initial=rule(&gateway,json!({
            "action":"initial_manual","order":order,"assignmentOrder":[]
        })).expect("initial direct model");
        let resized=rule(&gateway,json!({
            "action":"resize_manual_rows","model":initial["model"],
            "count":1,"newRecipientIds":["direct-recipient"],
            "assignmentOrder":initial["assignmentOrder"]
        })).expect("one editable recipient");
        assert_eq!(list(&resized["model"],"rows").len(),1);
        assert_eq!(list(&resized["model"],"blocks").len(),0);
        assert_eq!(text(&resized["model"]["rows"][0],"id"),"direct-recipient");
    }

    #[test]
    fn direct_input_rejects_saved_source_blocks(){
        let gateway=crate::gateway::LocalGateway;
        let model=json!({"rows":[{"id":"r1","name":"x","items":[]}],
            "blocks":[{"id":"b1"}],"assignments":{}});
        let row=WorkingReception{
            id:"direct-invalid".into(),raw:String::new(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:None,analysis_evidence:None,analysis_view:None,
            client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,
            manual_model:Some(json!({"mode":"DIRECT","sourceRaw":"","orderType":"AGENCY",
                "clientId":null,"model":model,"assignmentOrder":[]})),
            folder_image_key:None,edit_history:Vec::new(),
        };
        assert!(native_direct_order(&gateway,&row).is_err());
    }

    #[test]
    fn direct_input_reopens_the_saved_manual_model_without_recreating_evidence(){
        let gateway=crate::gateway::LocalGateway;
        let model=json!({
            "rows":[{"id":"r1","name":"직접 입력 고객","address":"","phone":"",
                "mobile":"","note":"","items":[]}],
            "blocks":[],"assignments":{}
        });
        let row=WorkingReception{
            id:"direct-resume".into(),raw:String::new(),order_type:"AGENCY".into(),
            source_input_method:None,last_input_method:None,
            analysis_raw:None,analysis_evidence:None,analysis_view:None,
            client_match:None,chat_handle:None,chat_title:None,
            client_id:None,client_selection:None, business_id:None,sales_channel_id:None,pricing_preview:None,
            working_version:None,working_synced:false,
            manual_model:Some(json!({"mode":"DIRECT","sourceRaw":"",
                "orderType":"AGENCY","clientId":null,"model":model,
                "assignmentOrder":[]})),
            folder_image_key:None,edit_history:Vec::new(),
        };
        let order=native_direct_order(&gateway,&row).expect("restored direct order");
        assert_eq!(order["recipients"][0]["name"],"직접 입력 고객");
        assert_eq!(order["manualClassification"]["blocks"],json!([]));
        assert!(order.get("analysisEvidence").is_none());
    }

    #[test]
    fn direct_layout_uses_the_same_sheet_without_allocating_a_source_column(){
        assert_eq!(manual_workspace_content_width_for_mode(900.0,360.0,true),900.0);
        assert_eq!(manual_workspace_content_width_for_mode(900.0,360.0,false),
            manual_workspace_content_width(900.0,360.0));
    }
}

#[cfg(test)]
mod manual_workspace_layout_tests{
    use super::*;

    #[test]
    fn popup_height_tracks_the_visible_card_stack_and_fixed_modal_chrome(){
        assert_eq!(theme::RECEPTION_PANE_PADDING_Y,8.0);
        assert_eq!(manual_workspace_header_height(),109.0);
        // Shared section chrome includes the approved 8pt header and divider gaps.
        // Keep explicit geometry expectations independent of the budget helper.
        assert_eq!(theme::SECTION_DIVIDER_GAP,12.0);
        assert_eq!(theme::RECEPTION_PANE_PADDING_Y,8.0);
        assert_eq!(theme::RECEPTION_SECTION_DIVIDER_GAP,8.0);
        assert_eq!(manual_recipient_card_height(),235.0);
        assert_eq!(manual_workspace_columns_height(),591.0);
        assert_eq!(
            crate::card::docked_section_body_height(manual_recipient_card_height()),
            4.0*theme::INPUT_HEIGHT+3.0*theme::RECIPIENT_ROW_GAP
        );
        let work_area=egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1400.0,1000.0)
        );
        let size=manual_workspace_dialog_size(work_area,false);
        let direct=manual_workspace_dialog_size(work_area,true);
        assert_eq!(direct.x,theme::DIRECT_INPUT_DIALOG_MAX_WIDTH);
        assert_eq!(direct.y,size.y);
        assert_eq!(size.x,1364.0);
        assert_eq!(size.y,808.0);
        let short_area=egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1400.0,700.0)
        );
        assert_eq!(manual_workspace_dialog_size(short_area,false).y,700.0);
    }

    #[test]
    fn measured_recipient_card_height_matches_manual_workspace_budget(){
        let ctx=crate::ui_test_support::test_context();
        let mut height=0.0;
        for _ in 0..3 {
            let _=ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,egui::vec2(1200.0,900.0)
                )),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::DocumentBody);
                    let measured=ui.scope(|sheet|{
                        sheet.set_width(800.0);
                        crate::ui_layout::apply_spacing_role(sheet,crate::ui_layout::SpacingRole::DocumentBody);
                        crate::card::reception_section_with_header(
                            sheet,"배송 정보",0.0,
                            |header|{
                                let _=crate::navigation::reception_recipient_navigator(
                                    header,"테스트",0,1,true
                                );
                            },
                            |body|{
                                let mut name="테스트".to_owned();
                                let mut address="테스트 주소".to_owned();
                                let mut mobile=String::new();
                                let mut phone=String::new();
                                let mut note=String::new();
                                let _=crate::composite_reception::reception_recipient_fields(
                                    body,&mut name,&mut address,&mut mobile,
                                    &mut phone,&mut note,[false;5]
                                );
                            }
                        );
                    });
                    height=measured.response.rect.height();
                });
            });
        }
        assert!((height-manual_recipient_card_height()).abs()<=1.0,
            "recipient card measured {height:.2}pt, budget {:.2}pt",
            manual_recipient_card_height());
    }

    #[test]
    fn horizontal_scroll_is_created_only_when_minimum_columns_exceed_the_viewport(){
        let narrow=manual_workspace_content_width(700.0,theme::MANUAL_SOURCE_MIN_WIDTH);
        assert_eq!(narrow,theme::MANUAL_SOURCE_MIN_WIDTH+theme::MANUAL_SHEET_MIN_WIDTH+theme::MANUAL_COLUMN_GAP);
        assert!(theme::MANUAL_SHEET_MIN_WIDTH>=theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH+theme::RECEPTION_VAT_COLUMN_WIDTH);
        assert!(manual_workspace_needs_horizontal_scroll(700.0,narrow));

        // A half-point rounding tolerance matches the main Reception layout.
        assert!(!manual_workspace_needs_horizontal_scroll(900.0,900.5));
        assert!(manual_workspace_needs_horizontal_scroll(900.0,900.51));

        let fitted_manual=manual_workspace_content_width_for_mode(1_000.0,360.0,false);
        let fitted_direct=manual_workspace_content_width_for_mode(1_000.0,360.0,true);
        assert_eq!(fitted_manual,1_000.0);
        assert_eq!(fitted_direct,1_000.0);
        assert!(!manual_workspace_needs_horizontal_scroll(1_000.0,fitted_manual));
        assert!(!manual_workspace_needs_horizontal_scroll(1_000.0,fitted_direct));
    }

    #[test]
    fn source_panel_uses_reception_width_and_preserves_a_minimum_right_sheet(){
        let reception=crate::layout::LayoutState::default().widths(1600.0)[1];
        assert_eq!(manual_source_panel_width(reception,1200.0),reception);
        let narrow_content=manual_workspace_content_width(700.0,reception);
        assert_eq!(narrow_content,reception+
            theme::MANUAL_SHEET_MIN_WIDTH+theme::MANUAL_COLUMN_GAP);
        assert_eq!(manual_source_panel_width(reception,narrow_content),reception);
        assert_eq!(theme::MANUAL_SOURCE_MIN_WIDTH,crate::layout::MIN_WIDTHS[1]);
    }

    #[test]
    fn popup_columns_and_outer_chrome_have_one_explicit_geometry_owner(){
        let source=include_str!("manual_workspace.rs");
        let production=source.split("mod manual_assignment_gesture_tests{")
            .next().expect("production source boundary");
        let render=production.split("pub fn show(").nth(1).unwrap();
        assert!(render.contains("crate::card::reception_section_with_header("));
        let header_start=render.find("workspace.header_with_toolbar(")
            .expect("status/count controls belong to the shared modal header");
        let toolbar_start=render.find("let mut count_resize_requested=false;")
            .expect("header toolbar owns shipment-count state");
        let body_start=render.find("workspace.body_region(")
            .expect("card workspace follows the shared header");
        let columns_start=render.find("let mut draw_columns=")
            .expect("card columns are drawn inside the body");
        assert!(toolbar_start<header_start && header_start<body_start
            && body_start<columns_start);
        assert!(render[header_start..body_start]
            .contains("crate::navigation::date_navigation_count_control("));
        assert!(!render[body_start..]
            .contains("crate::navigation::date_navigation_count_control("));
        assert!(!render[body_start..columns_start]
            .contains("crate::ui_primitives::section_divider("));
        assert!(render[toolbar_start..body_start]
            .contains("crate::ui_layout::geometry::reserve_min_height(status,theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT)"));
        assert!(render.contains("crate::card::reception_document_viewport("));
        assert!(render.contains("body,rect,\"manual-source-document\",\"manual-source-blocks\""));
        assert!(!render.contains("crate::card::source_document_frame()"));
        assert!(!render.contains("crate::popup::modal_nested_role_frame(crate::popup::ModalNestedRole::Standard).show(source_ui"));
        assert!(render.contains("crate::card::docked_section_body_height(height)"));
        assert!(render.contains("crate::ui_layout::apply_spacing_role(sheet,crate::ui_layout::SpacingRole::DocumentBody);"));
        assert!(render.contains("crate::ui_layout::apply_manual_workspace_spacing(ui,self.direct_input);"));
        let shared_layout=include_str!("ui_layout.rs");
        let spacing=shared_layout.split("fn apply_manual_workspace_spacing(").nth(1).unwrap()
            .split("\n}").next().unwrap();
        assert!(spacing.contains("if direct_input{0.0}else{theme::MANUAL_COLUMN_GAP}"));
        assert!(render.contains("if !self.direct_input{"));
        assert!(render.contains("manual_workspace_content_width_for_mode("));
        assert!(render.contains("manual_workspace_needs_horizontal_scroll(viewport_width,content_width)"));
        assert!(render.contains(".scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)"));
        assert!(render.contains(".show(ui,&mut draw_columns)"));
        assert!(render.contains("|outer|draw_columns(outer)"));
        assert!(render.contains("manual_workspace_columns_height()"));
        assert!(render.contains(".fixed_size(manual_workspace_dialog_size(work_area,self.direct_input))"));
        let main=include_str!("main.rs");
        assert!(main.contains("self.layout.widths(content_width)[1]"));
        assert!(main.contains("editor.show("));
        assert!(main.contains("self.layout.widths(content_width)[1]"));
        assert!(main.contains("reception_source_width,hover,source"));
    }
}

#[cfg(test)]
mod manual_render_cache_tests{
    use super::*;
    #[test]
    fn manual_render_recommendations_reuse_only_same_input(){
        let model=json!({"rows":[],"blocks":[],"assignments":{}});
        let first=ManualRenderData::new("",&model);
        let a=first.recommendations("a");
        let b=first.recommendations("a");
        assert!(std::rc::Rc::ptr_eq(&a,&b));
        let c=first.recommendations("b");
        assert!(!std::rc::Rc::ptr_eq(&b,&c));
        let edited=ManualRenderData::new("",&model);
        assert!(!std::rc::Rc::ptr_eq(&c,&edited.recommendations("b")));
    }
}
