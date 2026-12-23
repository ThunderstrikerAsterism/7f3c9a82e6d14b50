//! Read-only order history. The authoritative history/status/pricing/tracking
//! decisions are all projected by existing native Rust rules::history::list_view.
//! The native egui view owns only date/search presentation, sort, expansion,
//! clipboard copy and virtualized fixed-height rows.
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use crate::{
    navigation::calendar_month_start as month_start,
    gateway::{BandoGateway, ReadOperation},
    settings_help, theme, typography,
};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use eframe::egui::{self, Align, Rect, Sense, Stroke, Ui, UiBuilder, Vec2};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::{mpsc::{self, Receiver, TryRecvError}, Arc},
};

use crate::table::{HistoryDetailSpacing as DetailSpacing,HISTORY_LOGISTICS_ACTION_WIDTH};

const ROW_HEIGHT: f32 = theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
const SHOW_ORDER_DETAIL_ACTION:bool=false;
// An expanded detail is a contiguous card + two-button group. Do not cap
// the card at 780/1140pt: that used to leave a huge empty strip to its right.
// Give the actions a fixed slot and allocate ALL remaining width to products.
// A native action's minimum width is not a maximum: the label, padding,
// atoms and frame must fit before the shared clipped boundary.
const HISTORY_ORDER_ACTION_WIDTH:f32=104.0;
const HISTORY_ORDER_COPY_WIDTH:f32=144.0;
const DELIVERY_COPY_VISIBLE_ROWS:f32=5.0;
const EXCEL_ITEM_MARKER: &str = "◆ ";
const HEADER_HEIGHT: f32 = theme::MANAGEMENT_TABLE_HEADER_HEIGHT;
const COL_GAP: f32 = theme::SPACE_8;
// Compact fixed-width metadata columns; the shipping / product column takes
// ALL remaining width (including when the main pane is resized).
// The action column holds the explicit detail and tracking-copy controls.
// Its additional 132pt comes from the payment-confirmation column.
// Reception date is YYYY-MM-DD; payment confirmation includes local time;
// status is one of four known values; invoice is at most 10M KRW.
// All seven approved widths and the 1242pt minimum are owned by theme.rs.
// Local names stay as aliases for the existing cell-layout helpers and tests.
#[cfg(test)]
const COLS: [f32;7] = theme::ORDER_HISTORY_MASTER_TABLE.base_columns;
const MIN_WIDTH: f32 = theme::ORDER_HISTORY_TABLE_MIN_WIDTH;
// Natural width of [date basis, previous, start date/calendar, end
// date/calendar, next, all dates]. The search stays outside this right slot.
// The group is measured from the real control sizes, not the previously
// over-reserved 940pt strip; this keeps all controls right-aligned.

const HISTORY_DATE_BASIS_WIDTH:f32=theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH;
const RANGE_CONTROLS_WIDTH:f32=704.0;
const RANGE_COMPACT_START_WIDTH:f32=390.0;
const RANGE_COMPACT_END_WIDTH:f32=350.0;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum HistoryDateBasis { Reception, Payment }
impl HistoryDateBasis {
    fn key(self)->&'static str{
        match self{Self::Reception=>"RECEPTION",Self::Payment=>"PAYMENT"}
    }
    fn label(self)->&'static str{
        match self{Self::Reception=>"접수일 기준",Self::Payment=>"입금일 기준"}
    }
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}
fn rows(row: &Value) -> &[Value] {
    row.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn won(value:&Value)->String {
    value.as_i64().map(crate::display_format::display_won)
        .unwrap_or_else(||"확인 필요".to_owned())
}
fn seoul_today()->String{
    Utc::now().with_timezone(&FixedOffset::east_opt(9*3600).expect("Seoul offset"))
        .format("%Y-%m-%d").to_string()
}
fn seoul_date(raw:&str)->String{
    if let Ok(parsed)=DateTime::parse_from_rfc3339(raw) {
        return parsed.with_timezone(&FixedOffset::east_opt(9*3600).unwrap())
            .format("%Y-%m-%d").to_string()
    }
    raw.get(..10).filter(|date|NaiveDate::parse_from_str(date,"%Y-%m-%d").is_ok())
        .unwrap_or("").to_owned()
}
fn approval_sort_key(approval:&Value)->String{
    let date=field(approval,"date");
    DateTime::parse_from_rfc3339(field(approval,"confirmedAt")).ok()
        .map(|stamp|stamp.with_timezone(&FixedOffset::east_opt(9*3600).unwrap())
            .format("%Y-%m-%d %H:%M:%S%.9f").to_string())
        .unwrap_or_else(||date.to_owned())
}
fn approval_label(approval:&Value)->&str{
    let datetime=field(approval,"dateTime");
    if !datetime.is_empty(){datetime}
    else{
        let date=field(approval,"date");
        if date.is_empty(){"미확인"}else{date}
    }
}
fn memo_last_updated_label(raw:&str)->String{
    DateTime::parse_from_rfc3339(raw).ok()
        .map(|stamp|stamp.with_timezone(&FixedOffset::east_opt(9*3600).unwrap())
            .format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(||"기록 없음".to_owned())
}
#[cfg(test)]
fn move_date(value:&str,step:i64)->String{
    crate::navigation::range_move_date(value,step)
}
fn model_label(raw:&str)->String{
    let name=raw.trim_start_matches("[가상]").trim_start();
    let remaining=name.strip_prefix("BD")
        .filter(|rest|rest.chars().next().is_some_and(|c|
            c.is_whitespace()||c.is_ascii_digit()));
    remaining.unwrap_or(name).trim_start().to_owned()
}
fn order_date(row:&Value)->String{
    let order=&row["order"];
    let raw=if field(order,"confirmedAt").is_empty(){
        field(order,"createdAt")
    }else{field(order,"confirmedAt")};
    seoul_date(raw)
}
fn order_client(row:&Value)->&str{
    if row["order"]["orderType"]=="RETAIL"{crate::gateway::rules::retail_order_display_name(&row["order"])}
    else{row["client"]["name"].as_str().unwrap_or("과거 거래처")}
}
fn display_client_name(name:&str)->String{
    name.chars().take(10).collect()
}
fn order_items_single_line(row:&Value)->String{
    let items=rows(&row["recipients"]).iter()
        .flat_map(|recipient|rows(&recipient["items"]).iter())
        .map(|item|format!("{EXCEL_ITEM_MARKER}{} × {}",
            model_label(field(item,"name")),
            item["quantity"].as_i64().map(|quantity|quantity.to_string())
                .unwrap_or_else(||"수량 미확인".to_owned())))
        .collect::<Vec<_>>();
    if items.is_empty(){"품목 없음".to_owned()}
    else{items.join("  ")}
}
fn tracking_metadata(state:&Value)->Value{
    Value::Array(rows(&state["workflow"]["shipments"]).iter().map(|ship|{
        let keys=ship["tracking"].as_object().map(|values|
            values.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        json!({"shipmentId":field(ship,"id"),"keys":keys})
    }).collect())
}
fn fetch(
    gateway:&dyn BandoGateway,query:&str,from:&str,to:&str,
    basis:HistoryDateBasis,scope:&crate::business_scope::SalesChannelScope
)->Result<HistorySnapshot,String>{
    let state=gateway.load_business_state()?;
    let value=gateway.execute(ReadOperation::ListOrderHistoryView,json!({
        "state":&state,"query":query,"dateFrom":from,"dateTo":to,
        "dateBasis":basis.key(),"businessScope":scope.payload(),
        "trackingOrder":tracking_metadata(&state)
    }))?;
    let Value::Array(entries)=value else{return Err("주문내역을 불러오지 못했습니다.".into());};
    let directory=crate::business_scope::directory(&state);
    Ok(HistorySnapshot{state,rows:entries,directory})
}

struct HistorySnapshot {
    state:Value,
    rows:Vec<Value>,
    directory:Value,
}

struct DeliveryCopyEntry {
    label:String,
    message:String,
    selected:bool,
}

struct MemoEditor {
    quick:bool,
    editing:bool,
    shipment_id:String,
    expected_revision:Option<u64>,
    original:String,
    draft:String,
    updated_at:String,
}
struct MemoSaveJob {
    shipment_id:String,
    receiver:Receiver<Result<Value,String>>,
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum SortColumn { Date, Client, Shipment, Status, Total, PaymentConfirmation }
#[derive(Clone,Copy,PartialEq,Eq)]
enum SortDirection { Asc, Desc }
#[derive(Clone,Copy,PartialEq,Eq)]
struct Sort { column:SortColumn,direction:SortDirection }
impl Sort {
    fn next(previous:Option<Self>,column:SortColumn)->Option<Self>{
        match previous {
            Some(Self{column:c,direction:SortDirection::Asc}) if c==column=>
                Some(Self{column,direction:SortDirection::Desc}),
            Some(Self{column:c,direction:SortDirection::Desc}) if c==column=>None,
            _=>Some(Self{column,direction:SortDirection::Asc}),
        }
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum HistoryLine {
    Order(usize),
    // One information block per ACTUAL shipment; None is a recipient
    // waiting for its first shipment. Both keep the one-line detail layout.
    Recipient(usize,usize,Option<usize>),
}

// Expanded order is an accordion: opening a different order closes the
// previous one; clicking the already-open order collapses it.
fn toggle_history_expansion(expanded:&mut BTreeSet<String>,order_id:&str){
    if expanded.len()==1 && expanded.contains(order_id){
        expanded.clear();
    }else{
        expanded.clear();
        expanded.insert(order_id.to_owned());
    }
}

// Determine tree endings from the actual flat display order. This remains
// correct when one recipient has several shipments or history is sorted.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum HistoryBranch { Root, Continue, Last }
fn history_branch(lines:&[HistoryLine],index:usize)->Option<HistoryBranch>{
    let current=*lines.get(index)?;
    let next=lines.get(index+1);
    match current {
        HistoryLine::Order(order)=>{
            matches!(next,Some(HistoryLine::Recipient(child,_,_)) if *child==order)
                .then_some(HistoryBranch::Root)
        },
        HistoryLine::Recipient(order,_,_)=>{
            if matches!(next,Some(HistoryLine::Recipient(child,_,_)) if *child==order) {
                Some(HistoryBranch::Continue)
            }else{Some(HistoryBranch::Last)}
        },
    }
}
fn history_detail_spacing(lines:&[HistoryLine],index:usize)->DetailSpacing{
    let Some(HistoryLine::Recipient(order,_,_))=lines.get(index) else{
        return DetailSpacing::symmetric();
    };
    let previous_same=matches!(
        index.checked_sub(1).and_then(|i|lines.get(i)),
        Some(HistoryLine::Recipient(other,_,_)) if other==order
    );
    let next_same=matches!(
        lines.get(index+1),
        Some(HistoryLine::Recipient(other,_,_)) if other==order
    );
    DetailSpacing::for_neighbors(previous_same,next_same)
}
fn paint_history_branch(ui:&Ui,row_rect:Rect,widths:&[f32;7],
    branch:HistoryBranch,spacing:DetailSpacing){
    let painter=ui.painter().with_shared_clip(row_rect.intersect(ui.clip_rect()));
    // The last 12pt of the reception-date cell is blank even when a
    // YYYY-MM-DD is present; do not displace the date or column divider.
    let geometry=crate::table::history_detail_geometry(row_rect,widths[0],spacing);
    let x=geometry.branch_x;
    let detail=geometry.block;
    let tip=detail.left();
    let center=if branch==HistoryBranch::Root{
        row_rect.center().y
    }else{
        detail.center().y
    };
    let stroke=Stroke::new(1.25_f32,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
    match branch{
        HistoryBranch::Root=>{
            painter.circle_filled(egui::pos2(x,center),2.0,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
            painter.line_segment([
                egui::pos2(x,center),egui::pos2(x,row_rect.bottom())],stroke);
        },
        HistoryBranch::Continue=>{
            painter.line_segment([
                egui::pos2(x,row_rect.top()),egui::pos2(x,row_rect.bottom())],stroke);
            painter.line_segment([
                egui::pos2(x,center),egui::pos2(tip,center)],stroke);
        },
        HistoryBranch::Last=>{
            painter.line_segment([
                egui::pos2(x,row_rect.top()),egui::pos2(x,center)],stroke);
            painter.line_segment([
                egui::pos2(x,center),egui::pos2(tip,center)],stroke);
        },
    }
}
fn display_lines(snapshot:&HistorySnapshot,expanded:&BTreeSet<String>,
    sorting:Option<Sort>)->Vec<HistoryLine>{
    let mut indices=(0..snapshot.rows.len()).collect::<Vec<_>>();
    if let Some(sort)=sorting {
        indices.sort_by_cached_key(|i|{
            let row=&snapshot.rows[*i];
            match sort.column {
                SortColumn::Date=>order_date(row),
                SortColumn::Client=>order_client(row).to_lowercase(),
                // This header now shows products, not recipient names.
                SortColumn::Shipment=>rows(&row["recipients"]).iter()
                    .flat_map(|recipient|rows(&recipient["items"]).iter())
                    .next()
                    .map(|item|model_label(field(item,"name")).to_lowercase())
                    .unwrap_or_default(),
                SortColumn::Status=>field(row,"status").to_owned(),
                SortColumn::Total=>row["total"].as_i64()
                    .map(|n|format!("{:020}",n.max(0)))
                    .unwrap_or_else(||"~".into()),
                // Chronological employee confirmation, not bank paidAt.
                SortColumn::PaymentConfirmation=>approval_sort_key(
                    &row["display"]["employeePaymentConfirmation"]
                ),
            }
        });
        if sort.direction==SortDirection::Desc{indices.reverse();}
        if sort.column==SortColumn::PaymentConfirmation{
            // An unconfirmed order must be last in BOTH sort directions.
            // Stable sort preserves the date order of confirmed entries.
            indices.sort_by_key(|i|field(
                &snapshot.rows[*i]["display"]["employeePaymentConfirmation"],
                "date"
            ).is_empty());
        }
    }
    let mut lines=Vec::new();
    for index in indices {
        let row=&snapshot.rows[index];
        lines.push(HistoryLine::Order(index));
        if !expanded.contains(field(&row["order"],"id")){continue}
        let shipments=rows(&snapshot.state["workflow"]["shipments"]);
        for (recipient_index,recipient) in rows(&row["recipients"]).iter().enumerate(){
            let recipient_id=field(recipient,"id");
            let mut found=false;
            for (shipment_index,shipment) in shipments.iter().enumerate(){
                if field(shipment,"orderId")==field(&row["order"],"id") &&
                   field(shipment,"recipientId")==recipient_id &&
                   shipment["legacyArchived"]!=true &&
                   !rows(&snapshot.state["workflow"]["groups"]).iter().any(|group|
                       field(group,"id")==field(shipment,"groupId") &&
                       !group["deletedAt"].is_null() &&
                       group["deletedAt"].as_str()!=Some("")
                   ) {
                    lines.push(HistoryLine::Recipient(
                        index,recipient_index,Some(shipment_index)
                    ));
                    found=true;
                }
            }
            if !found{
                // A confirmed recipient remains inspectable before export.
                lines.push(HistoryLine::Recipient(index,recipient_index,None));
            }
        }
    }
    lines
}


/// The header background and its bottom outline stay pinned to the
/// viewport, but its columns and vertical separators scroll together with
/// the body. Never derive the separators from the unscrolled header rect.
fn history_scrolled_header_row(
    header_viewport:Rect,scrolled_left:f32,table_width:f32
)->Rect{
    Rect::from_min_size(
        egui::pos2(scrolled_left,header_viewport.top()),
        Vec2::new(table_width,header_viewport.height())
    )
}
// One distinct product per line in EXPANDED shipment detail only.
// The parent order summary retains its compact single-line formatter.
fn history_items_multiline(items:&Value)->String{
    let products=rows(items).iter().map(|item|{
        format!("{EXCEL_ITEM_MARKER}{} × {}",
            field(item,"name"),
            item["quantity"].as_i64().map(|n|n.to_string())
                .unwrap_or_else(||"수량 미확인".to_owned()))
    }).collect::<Vec<_>>();
    if products.is_empty(){"상품 정보 없음".to_owned()}
    else{products.join("\n")}
}
fn history_recipient_products(row:&Value,recipient_index:usize)->String{
    history_items_multiline(&row["recipients"][recipient_index]["items"])
}
fn history_detail_products(snapshot:&HistorySnapshot,order_index:usize,
    recipient_index:usize,shipment_index:Option<usize>)->String{
    let row=&snapshot.rows[order_index];
    let shipment=shipment_index.and_then(|index|
        rows(&snapshot.state["workflow"]["shipments"]).get(index)
    );
    shipment.and_then(|ship|ship.get("recipientSnapshot"))
        .filter(|value|value.is_object())
        .and_then(|value|value.get("items"))
        .filter(|value|value.is_array())
        .map(history_items_multiline)
        .unwrap_or_else(||history_recipient_products(row,recipient_index))
}
fn history_line_height(ui:&Ui,line:HistoryLine,
    snapshot:&HistorySnapshot,widths:&[f32;7],spacing:DetailSpacing)->f32{
    let HistoryLine::Recipient(order_index,recipient_index,shipment_index)=line
        else {return ROW_HEIGHT};
    let product=history_detail_products(snapshot,order_index,recipient_index,
        shipment_index);
    let table_width=widths.iter().sum::<f32>()+COL_GAP*6.0;
    let placeholder=Rect::from_min_size(
        egui::pos2(0.0,0.0),Vec2::new(table_width,ROW_HEIGHT)
    );
    let product_cell=crate::table::history_detail_geometry(placeholder,widths[0],spacing).cells[1];
    let galley=crate::table::shipment_detail_product_galley(
        ui,product_cell.width(),&product,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)
    );
    // Only the inner text padding belongs to the card's content height.
    // Group spacing is accounted for independently, so first/middle/last
    // rows all have identical visible gaps even for multiline products.
    let block_height=crate::table::shipment_detail_block_height(galley.size().y);
    block_height+spacing.top+spacing.bottom
}
fn quick_phone_editor(ship:&Value,revision:Option<u64>)->MemoEditor{
    let stored=field(ship,"quickDriverPhone");
    let original=crate::input::formatted_phone_input(stored).unwrap_or_else(||stored.to_owned());
    MemoEditor{quick:true,editing:original.is_empty(),shipment_id:field(ship,"id").to_owned(),
        expected_revision:revision,draft:original.clone(),original,updated_at:field(ship,"quickDriverPhoneUpdatedAt").to_owned()}
}
fn is_quick_history_shipment(ship:&Value,row:&Value)->bool{
    ship["quickSnapshot"]["recipient"]["quickDelivery"]==true || row["quickDelivery"]==true
}
fn history_shipment_logistics(shipment:Option<&Value>)->(String,String){
    // A detail block belongs to exactly one shipment. Never merge freight or
    // tracking from two distinct shipments for the same recipient.
    let freight=shipment.into_iter()
        .flat_map(|s|s["actualFreight"].as_object().into_iter())
        .flat_map(|values|values.values())
        .filter_map(Value::as_i64).map(crate::display_format::display_won)
        .collect::<Vec<_>>();
    let tracking=shipment.into_iter()
        .flat_map(|s|s["tracking"].as_object().into_iter())
        .flat_map(|values|values.values())
        .filter_map(Value::as_str).filter(|value|!value.is_empty())
        .map(str::to_owned).collect::<Vec<_>>();
    (
        if freight.is_empty(){"운임 미확인".to_owned()}else{freight.join(" / ")},
        if tracking.is_empty(){"운송장 미확인".to_owned()}
        else{tracking.join(" / ")}
    )
}
fn draw_line(ui:&mut Ui,rect:Rect,line:HistoryLine,snapshot:&HistorySnapshot,
    expanded:&BTreeSet<String>,widths:&[f32;7],spacing:DetailSpacing,
    pending_toggle:&mut Option<String>,pending_memo:&mut Option<MemoEditor>,
    pending_detail:&mut Option<String>,pending_copy:&mut Option<Vec<DeliveryCopyEntry>>){
    let area=rect.intersect(ui.clip_rect());
    let order_index=match line{
        HistoryLine::Order(i)|HistoryLine::Recipient(i,_,_)=>i,
    };
    let row=&snapshot.rows[order_index];
    let id=field(&row["order"],"id");
    match line {
        HistoryLine::Order(_)=>{
            let columns=crate::table::management_table_cells(rect.min,widths,rect.height(),COL_GAP);
            // Both the data row and disclosure arrow expand recipients.
            // Only the explicit detail action opens the order popup.
            let data_rect=Rect::from_min_max(rect.left_top(),
                egui::pos2(columns[6].left(),rect.bottom())).intersect(area);
            if data_rect.is_positive() && ui.rect_contains_pointer(data_rect){
                crate::highlight::paint(ui,data_rect,crate::highlight::Geometry::TableRow,
                    crate::highlight::Role::RowHover);
            }
            crate::table::history_data_text(ui,columns[0],&order_date(row),typography::ManagementTableCellRole::Description);
            crate::table::history_data_text(ui,columns[1],&display_client_name(order_client(row)),
                typography::ManagementTableCellRole::ClientName);
            crate::table::history_data_tooltip(ui,columns[1],area,order_client(row),
                typography::ManagementTableCellRole::ClientName,
                ui.make_persistent_id(("history-client-name",id)),
                display_client_name(order_client(row))!=order_client(row));
            // Main list: ONLY product name × quantity, all items in one line.
            // The chevron and non-action data cells expand shipment blocks.
            let summary=order_items_single_line(row);
            // The order disclosure uses the same stroked chevron as
            // workflow cards, category trees, date arrows and dropdowns.
            // Keep the existing chevron center; its hit target is independent.
            let (summary_rect,disclosure,center)=crate::table::history_disclosure_geometry(columns[2],rect.bottom());
            crate::table::history_data_text(ui,summary_rect,&summary,typography::ManagementTableCellRole::ProductName);

            for (index,hit) in [
                Rect::from_min_max(rect.left_top(),egui::pos2(disclosure.left(),rect.bottom())),
                Rect::from_min_max(egui::pos2(disclosure.right(),rect.top()),
                    egui::pos2(columns[6].left(),rect.bottom()))
            ].into_iter().enumerate(){
                let hit=hit.intersect(area);
                if hit.is_positive() && crate::table::editable_cell_hit(ui,hit,
                    ui.make_persistent_id(("history-toggle-row",id,index)),true,
                    egui::CursorIcon::PointingHand,false,"").clicked(){
                    *pending_toggle=Some(id.to_owned());
                }
            }
            let arrow_hit=disclosure.intersect(area);
            if arrow_hit.is_positive(){
                let response=crate::button::disclosure_at(ui,arrow_hit,
                    ui.make_persistent_id(("order-history-toggle",id)),center,
                    Some(columns[2].intersect(area)),expanded.contains(id),
                    false,"",crate::highlight::Geometry::Control);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked(){
                    *pending_toggle=Some(id.to_owned());
                }
            }
            crate::table::history_data_tooltip(ui,summary_rect,area,&summary,
                typography::ManagementTableCellRole::ProductName,
                ui.make_persistent_id(("history-product-summary",id)),false);
            crate::table::history_center_text(ui,columns[3],field(row,"status"));
            let total=won(&row["total"]);
            let mut cautions=Vec::new();
            if field(&row["order"],"orderType")=="RETAIL" &&
                row["order"]["directShipmentVersion"].as_i64()!=Some(1){
                cautions.push("이전 방식의 소매 주문");
            }
            if row["display"]["paymentEvidenceMissing"]==true{
                cautions.push("기존 입금 표시 / 입금 기록 미확인");
            }
            let warning=cautions.join(" / ");
            crate::table::history_amount_cell(ui,columns[4],area,&total,
                theme::TextState::value(row["total"].as_i64().is_some()),&warning,
                ui.make_persistent_id(("history-billing-caution",id)));
            // Staff confirmation is NOT the bank transfer's paidAt date.
            // It comes from the Rust projection of workflow.confirmations.
            let approval=&row["display"]["employeePaymentConfirmation"];
            let approval_text=approval_label(approval);
            // Keep the entire confirmation date and time on one line.
            crate::table::history_center_text(ui,columns[5],approval_text);
            #[cfg(test)]
            crate::ui_test_support::record("history payment confirmation single line",columns[5]);
            crate::table::history_data_tooltip(ui,columns[5],area,approval_text,
                typography::ManagementTableCellRole::Status,ui.make_persistent_id(("history-payment-time",id)),false);
            // The native history projection owns each delivery's copy text.
            // Individual shipment actions stay independent.
            let copy_label="배송 정보 복사";
            let copy_ready=row["display"]["trackingCopyReady"]==true;
            // Two independent compact action slots; the data-row click
            // region ends before this cell.
            crate::table::history_order_action_cell(ui,("order-history-actions",id),
                columns[6],area,|actions|{
                    crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);
                    let management_width=HISTORY_ORDER_ACTION_WIDTH;
                    let copy_width=HISTORY_ORDER_COPY_WIDTH;
                    let detail=crate::button::action_with_min_width(actions,"주문 상세",
                        theme::ButtonRole::TableSecondary,true,management_width);
                    #[cfg(test)]
                    crate::ui_test_support::record("history order management action",detail.rect);
                    if detail.clicked(){*pending_detail=Some(id.to_owned());}
                    let copy=crate::button::action_with_min_width(actions,copy_label,
                        theme::ButtonRole::Standard,copy_ready,copy_width);
                    #[cfg(test)]
                    crate::ui_test_support::record("history order copy action",copy.rect);
                    if copy.clicked(){
                        *pending_copy=Some(rows(&row["display"]["trackingCopyEntries"]).iter().map(|entry|{
                            let message=field(entry,"message").to_owned();
                            DeliveryCopyEntry{label:field(entry,"label").to_owned(),
                                selected:!message.is_empty(),message}
                        }).collect());
                    }
                });
        },
        HistoryLine::Recipient(_,recipient_index,shipment_index)=>{
            let recipient=&row["recipients"][recipient_index];
            let geometry=crate::table::history_detail_geometry(rect,widths[0],spacing);
            let columns=geometry.cells;
            // The four fields belong to ONE shipment block and are independent
            // of the parent table's seven column locations.
            let shipment=shipment_index.and_then(|index|
                rows(&snapshot.state["workflow"]["shipments"]).get(index)
            );
            // A transferred shipment can preserve its original recipient
            // snapshot even if the current order recipient was later edited.
            let shipment_recipient=shipment
                .and_then(|s|s.get("recipientSnapshot"))
                .filter(|snapshot|snapshot.is_object());
            let display_recipient=shipment_recipient.unwrap_or(recipient);
            let recipient_name=field(display_recipient,"name");
            let name=if recipient_name.is_empty(){"수취인 미확인"}
                else{recipient_name};
            let products=history_detail_products(snapshot,order_index,
                recipient_index,shipment_index);
            let (freight,tracking)=history_shipment_logistics(shipment);
            let quick=shipment.is_some_and(|s|is_quick_history_shipment(s,recipient));
            let freight_label=if quick{
                let amount=shipment.and_then(|s|s["charges"].as_object())
                    .and_then(|m|m.values().try_fold(0_i64,|sum,v|sum.checked_add(v.as_i64()?)));
                let collect=field(display_recipient,"freightCode")=="020";
                match amount{
                    Some(n)=>format!("퀵 운임 {}{}",if collect{"착불 "}else{""},crate::display_format::display_won(n)),
                    None=>"퀵 운임 미확인".to_owned()
                }
            }else if freight=="운임 미확인"{freight.clone()}else{format!("운임 {freight}")};
            let handover=shipment.is_some_and(|s|s["fulfillmentSnapshot"].is_object());
            let tracking_label=if handover{
                if shipment.is_some_and(|s|s["delivery"].is_object()){"인계 완료".to_owned()}else{"인계 대기".to_owned()}
            }else if quick{
                let phone=shipment.map(|s|field(s,"quickDriverPhone")).unwrap_or("");
                if phone.is_empty(){"기사 미등록".into()}else{format!("기사 {phone}")}
            }else if tracking=="운송장 미확인"{tracking.clone()}else{format!("송장 {tracking}")};
            crate::table::history_data_text(ui,columns[0],name,typography::ManagementTableCellRole::ClientName);
            let products_overflow=crate::table::history_detail_product_text(ui,columns[1],&products);
            crate::table::history_data_text(ui,columns[2],&freight_label,typography::ManagementTableCellRole::Description);
            crate::table::history_data_text(ui,columns[3],&tracking_label,typography::ManagementTableCellRole::Description);
            crate::table::history_data_tooltip(ui,columns[0],area,name,
                typography::ManagementTableCellRole::ClientName,
                ui.make_persistent_id(("history-recipient",id,recipient_index,shipment_index)),false);
            crate::ui_primitives::overflow_region_tooltip(ui,columns[1].intersect(area),
                ui.make_persistent_id(("history-recipient-products",id,recipient_index,shipment_index)),
                products_overflow,&products);
            for (index,display) in [(2,&freight_label),(3,&tracking_label)]{
                crate::table::history_data_tooltip(ui,columns[index],area,display,
                    typography::ManagementTableCellRole::Description,
                    ui.make_persistent_id(("history-recipient-value",id,recipient_index,shipment_index,index)),false);
            }
            // Actions live OUTSIDE the compact shipment card. Both actions
            // target this one shipment; the order-level copy remains separate.
            let memo_text=shipment.map(|s|field(s,"managementMemo")).unwrap_or("");
            crate::table::history_shipment_action_cell(ui,
                ("history-shipment-actions",id,recipient_index,shipment_index),&geometry,area,|actions|{
                    crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);
                    let action_width=HISTORY_LOGISTICS_ACTION_WIDTH;
                    let memo_button=crate::button::action_with_min_width(actions,"사용자 메모",
                        theme::ButtonRole::TableSecondary,shipment.is_some(),action_width);
                    if memo_button.clicked(){
                        if let Some(ship)=shipment{
                            *pending_memo=Some(MemoEditor{
                                quick:false,editing:true,
                                shipment_id:field(ship,"id").to_owned(),
                                expected_revision:snapshot.state["revision"].as_u64(),
                                original:memo_text.to_owned(),
                                draft:memo_text.to_owned(),
                                updated_at:field(ship,"managementMemoUpdatedAt").to_owned(),
                            });
                        }
                    }
                    if !handover&&crate::button::action_with_min_width(actions,if quick{"기사 연락처"}else{"운송장 복사"},
                        theme::ButtonRole::Standard,
                        shipment.is_some_and(|s|if quick{s["transferred"]==true}else{tracking!="운송장 미확인"}),
                        action_width
                    ).clicked(){
                        if quick{if let Some(ship)=shipment{*pending_memo=Some(quick_phone_editor(ship,snapshot.state["revision"].as_u64()));}}
                        else{crate::floating_notice::copy_text(actions.ctx(),"clipboard.copy","운송장 번호",Ok(tracking.clone()));}
                    }
                });
        },
    }
}

fn valid_date_input(value:&str)->bool{
    value.is_empty()||NaiveDate::parse_from_str(value,"%Y-%m-%d")
        .is_ok_and(|day|day.format("%Y-%m-%d").to_string()==value)
}
pub(crate) fn date_range_error(from:&str,to:&str)->Option<&'static str>{
    if !valid_date_input(from)||!valid_date_input(to){
        return Some("검색 날짜는 YYYY-MM-DD 형식으로 입력하세요.");
    }
    if !from.is_empty()&&!to.is_empty()&&from>to{
        return Some("시작일은 종료일보다 늦을 수 없습니다.");
    }
    None
}
/// Reserve exactly one 36pt outer row. Frame::show combined with an
/// additional horizontal/with_layout child could grow the measured row by
/// 4pt on Windows and push it below the 36pt search field. Allocate the
/// outer rectangle ONCE, then draw four LTR controls in its 34pt interior.
/// This differs from the former broken Ui::put approach: the child Ui owns
/// one normal, sequential left-to-right layout; the parent cursor advances
/// only for its explicitly reserved 36pt rectangle.
/// Date-basis selection uses the same split-chevron trigger as the
/// Shipping Group Assignment selectors. The values and menu remain unchanged.
fn history_basis_dropdown(ui:&mut Ui,basis:&mut HistoryDateBasis)->bool{
    let previous=*basis;
    crate::dropdown::management_dropdown(
        ui,basis.label(),HISTORY_DATE_BASIS_WIDTH,true,|options|{
            crate::dropdown::management_dropdown_option(
                options,basis,HistoryDateBasis::Reception,"접수일 기준"
            );
            crate::dropdown::management_dropdown_option(
                options,basis,HistoryDateBasis::Payment,"입금일 기준"
            );
        }
    );
    *basis!=previous
}
/// Only the OUTER toolbar is anchored to the right. Its child controls
/// always render left-to-right; do not nest an RTL layout into date groups.
fn history_date_range_start(
    ui:&mut Ui,basis:&mut HistoryDateBasis,
    from:&mut String,to:&str,from_month:&mut NaiveDate
)->bool{
    let mut changed=history_basis_dropdown(ui,basis);
    let all_dates=from.is_empty()&&to.is_empty();
    changed|=crate::navigation::range_date_picker(
        ui,all_dates,from,from_month,"order-history-date-from-calendar"
    );
    changed
}
fn history_date_range_end(
    ui:&mut Ui,from:&mut String,to:&mut String,
    to_month:&mut NaiveDate
)->bool{
    // Fixed 36pt separator slot: the glyph is centered on both axes,
    // with the same external 8pt gaps as every other date control.
    crate::navigation::date_range_separator(ui);
    let all_dates=from.is_empty()&&to.is_empty();
    let mut changed=crate::navigation::range_date_picker(
        ui,all_dates,to,to_month,"order-history-date-to-calendar"
    );
    if crate::button::action(ui,"기간 전체",theme::ButtonRole::Standard,
        !from.is_empty()||!to.is_empty()).clicked(){
        from.clear();to.clear();changed=true;
    }
    changed
}
/// The date toolbar is drawn in a fixed LTR slot, positioned at the
/// right-hand data-column edge by the page. Compact mode reserves
/// two physical lines; it does not reverse the children in either line.
fn history_date_controls(
    ui:&mut Ui,basis:&mut HistoryDateBasis,
    from:&mut String,to:&mut String,
    from_month:&mut NaiveDate,to_month:&mut NaiveDate,
    compact:bool
)->bool{
    let mut changed=false;
    crate::navigation::apply_management_date_control_spacing(ui);
    if compact{
        let (first,second)=crate::navigation::compact_date_range_rows(ui,RANGE_COMPACT_START_WIDTH,RANGE_COMPACT_END_WIDTH);
        let first=crate::ui_layout::geometry::aligned_rect(first);
        let second=crate::ui_layout::geometry::aligned_rect(second);
        ui.scope_builder(UiBuilder::new()
            .id_salt("history-range-start-line")
            .aligned_max_rect(first)
            // Anchor the visible controls to the right, while preserving
            // their left-to-right order inside this compact row.
            .layout(egui::Layout::left_to_right(Align::Center)
                .with_main_align(Align::Max)),
            |line|{
                line.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,first.width());
                crate::ui_layout::geometry::set_fixed_height(line,first.height());
                crate::navigation::apply_management_date_control_spacing(line);
                changed|=history_date_range_start(
                    line,basis,from,to,from_month
                );
            });
        ui.scope_builder(UiBuilder::new()
            .id_salt("history-range-end-line")
            .aligned_max_rect(second)
            .layout(egui::Layout::left_to_right(Align::Center)
                .with_main_align(Align::Max)),
            |line|{
                line.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,second.width());
                crate::ui_layout::geometry::set_fixed_height(line,second.height());
                crate::navigation::apply_management_date_control_spacing(line);
                changed|=history_date_range_end(
                    line,from,to,to_month
                );
            });
    }else{
        changed|=history_date_range_start(ui,basis,from,to,from_month);
        changed|=history_date_range_end(ui,from,to,to_month);
    }
    if changed{
        if let Ok(day)=NaiveDate::parse_from_str(from,"%Y-%m-%d"){
            *from_month=month_start(day);
        }
        if let Ok(day)=NaiveDate::parse_from_str(to,"%Y-%m-%d"){
            *to_month=month_start(day);
        }
    }
    changed
}

pub struct OrderHistoryManager {
    gateway:Arc<dyn BandoGateway>,
    refresh_job:crate::screen_refresh::ReadRefresh<HistorySnapshot>,
    snapshot:Option<HistorySnapshot>,
    geometry_cache:crate::screen_refresh::ViewProjectionCache<(Option<Sort>,BTreeSet<String>,[u32;7],u32), (Vec<HistoryLine>,Vec<DetailSpacing>,Vec<f32>,Vec<f32>)>,
    error:Option<String>,
    query:String,
    business_scope:crate::business_scope::SalesChannelScope,
    business_directory:Value,
    date_basis:HistoryDateBasis,
    date_from:String,
    date_to:String,
    from_input:String,
    to_input:String,
    from_month:NaiveDate,
    to_month:NaiveDate,
    expanded:BTreeSet<String>,
    sort:Option<Sort>,
    detail_order_id:Option<String>,
    management_order_id:Option<String>,
    delivery_copy:Option<Vec<DeliveryCopyEntry>>,
    memo_editor:Option<MemoEditor>,
    memo_save_job:Option<MemoSaveJob>,
    memo_error:Option<String>,
}
impl OrderHistoryManager {
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:egui::Context)->Self{
        let today=seoul_today();
        let mut manager=Self {
            gateway,refresh_job:Default::default(),snapshot:None,geometry_cache:Default::default(),error:None,
            query:String::new(),business_scope:Default::default(),business_directory:Value::Null,
            date_basis:HistoryDateBasis::Reception,
            date_from:today.clone(),date_to:today.clone(),
            from_input:today.clone(),to_input:today.clone(),
            from_month:month_start(NaiveDate::parse_from_str(&today,"%Y-%m-%d")
                .expect("today in YYYY-MM-DD")),
            to_month:month_start(NaiveDate::parse_from_str(&today,"%Y-%m-%d")
                .expect("today in YYYY-MM-DD")),
            expanded:BTreeSet::new(),sort:None,
            detail_order_id:None,management_order_id:None,
            delivery_copy:None,memo_editor:None,memo_save_job:None,memo_error:None,
        };
        manager.refresh(ctx);
        manager
    }
    pub(crate) fn reset_navigation(&mut self,ctx:egui::Context){
        self.delivery_copy=None;
        if self.memo_editor.is_some()||self.memo_save_job.is_some(){return;}
        let today=seoul_today();
        self.query.clear();self.business_scope=Default::default();self.date_basis=HistoryDateBasis::Reception;
        self.date_from=today.clone();self.date_to=today.clone();
        self.from_input=today.clone();self.to_input=today.clone();
        self.from_month=month_start(NaiveDate::parse_from_str(&today,"%Y-%m-%d").expect("today in YYYY-MM-DD"));
        self.to_month=self.from_month;
        self.expanded.clear();self.sort=None;self.detail_order_id=None;self.management_order_id=None;
        self.snapshot=None;self.geometry_cache.invalidate(); // explicit navigation expiry resets the query
        self.refresh(ctx);
    }
    pub fn refresh(&mut self,ctx:egui::Context){
        self.error=None;
        // Same-query refresh keeps the last verified rows until replacement.
        let gateway=Arc::clone(&self.gateway);
        let query=self.query.clone();
        let from=self.date_from.clone();
        let to=self.date_to.clone();
        let basis=self.date_basis;
        let scope=self.business_scope.clone();
        self.refresh_job.submit_required(ctx,move||fetch(gateway.as_ref(),&query,&from,&to,basis,&scope));
    }
    fn poll(&mut self){
        match self.refresh_job.poll(){
            Some(Ok(mut snapshot))=>{
                self.business_directory=std::mem::take(&mut snapshot.directory);
                self.refresh_job.publish(&mut self.snapshot,snapshot);self.geometry_cache.invalidate();
                self.error=None;
            }
            Some(Err(error))=>self.error=Some(error),
            None=>{}
        }
    }
    fn poll_memo_save(&mut self,ctx:egui::Context){
        let result=self.memo_save_job.as_ref().map(|job|job.receiver.try_recv());
        let outcome=match result {
            Some(Ok(answer))=>Some(answer),
            Some(Err(TryRecvError::Disconnected))=>
                Some(Err("사용자 메모 저장 여부를 확인할 수 없습니다.\n저장된 내용을 먼저 확인해 주세요.".into())),
            _=>None
        };
        if let Some(answer)=outcome {
            if let Some(job)=self.memo_save_job.take(){
                if self.memo_editor.as_ref().is_some_and(|editor|
                    editor.shipment_id==job.shipment_id){
                    match answer {
                        Ok(result)=>{
                            if let Some(editor)=self.memo_editor.as_mut().filter(|e|e.quick){
                                editor.original=field(&result,"phone").to_owned();
                                editor.draft=editor.original.clone();editor.editing=false;
                                editor.expected_revision=result["revision"].as_u64();
                                editor.updated_at=field(&result,"updatedAt").to_owned();
                            }else{self.memo_editor=None;}
                            self.memo_error=None;
                            self.refresh(ctx);
                        },
                        Err(error)=>self.memo_error=Some(error),
                    }
                }
            }
        }
    }

    /// Order-level overview is an independent wide, read-only dashboard.
    /// This view does not duplicate workflow mutations or edit history.
    pub(crate) fn take_management_order(&mut self)->Option<String>{self.management_order_id.take()}
    pub fn show_order_detail_modal(&mut self,ctx:&egui::Context,work_area:Rect){
        let Some(id)=self.detail_order_id.as_deref() else{return};
        let Some(snapshot)=self.snapshot.as_ref() else{
            self.detail_order_id=None;
            return;
        };
        let Some(row)=snapshot.rows.iter().find(|row|
            field(&row["order"],"id")==id) else{
            self.detail_order_id=None;
            return;
        };
        let close=crate::order_history_detail::show(
            ctx,work_area,row,&snapshot.state
        );
        if close{self.detail_order_id=None;}
    }

    pub fn show_delivery_copy_modal(&mut self,ctx:&egui::Context,work_area:Rect){
        let Some(entries)=self.delivery_copy.as_mut()else{return;};
        let mut close=false;
        let mut copy=false;
        let mut preview=String::new();
        let width=crate::popup::modal_bounded_content_width(work_area.width(),520.0);
        crate::popup::modal_backdrop(ctx,"history-delivery-copy-backdrop",false);
        crate::popup::modal_window(ctx,"배송 정보 복사","history-delivery-copy",work_area)
            .default_width(width).min_width(width).max_width(width).show(ctx,|ui|{
                crate::popup::modal_flow_workspace(ui,|workspace|{
                    close=workspace.header("배송 정보 복사","닫기",true);
                    workspace.fixed_form_region("history-delivery-copy-body",
                        crate::popup::modal_editor_body_max_height(work_area.height()).min(440.0),|ui|{
                        let available=entries.iter().filter(|entry|!entry.message.is_empty()).count();
                        let mut all=available>0&&entries.iter().all(|entry|entry.message.is_empty()||entry.selected);
                        if crate::checkbox::checkbox(ui,&mut all,"전체 선택",available>0).changed(){
                            for entry in entries.iter_mut(){entry.selected=all&&!entry.message.is_empty();}
                        }
                        crate::ui_primitives::section_divider(ui);
                        let list_height=DELIVERY_COPY_VISIBLE_ROWS*theme::INPUT_HEIGHT;
                        crate::ui_layout::fixed_result_viewport(ui,"history-delivery-copy-list",list_height,|list|{
                            for (index,entry) in entries.iter_mut().enumerate(){
                                crate::checkbox::checkbox_list_row(list,("delivery-copy-entry",index),
                                    &mut entry.selected,&entry.label,!entry.message.is_empty(),theme::INPUT_HEIGHT);
                            }
                        });
                        let selected=entries.iter().filter(|entry|entry.selected&&!entry.message.is_empty()).collect::<Vec<_>>();
                        preview=selected.iter().map(|entry|entry.message.as_str()).collect::<Vec<_>>().join("\n");
                        ui.label(typography::caption(&format!("전체 {}건 / 선택 {}건",entries.len(),selected.len())));
                        crate::ui_primitives::section_divider(ui);
                        ui.label(typography::subsection_heading("복사 내용 미리보기"));
                        let line_height=egui::WidgetText::from(typography::body("가"))
                            .into_galley(ui,Some(egui::TextWrapMode::Extend),f32::INFINITY,egui::TextStyle::Body).size().y;
                        let preview_height=DELIVERY_COPY_VISIBLE_ROWS*line_height;
                        crate::card::preview_surface_frame().show(ui,|body|{
                            crate::ui_layout::fixed_result_viewport(body,"history-delivery-copy-preview",preview_height,|text|{
                                if preview.is_empty(){text.label(typography::caption("복사할 수하인을 선택하세요."));}
                                else{text.label(typography::body(&preview));}
                            });
                        });
                    });
                    workspace.footer_single(|bar|{
                        if crate::button::action(bar,"복사",theme::ButtonRole::Primary,!preview.is_empty()).clicked(){copy=true;}
                    });
                });
            });
        if copy&&!close&&!preview.is_empty(){
            if crate::floating_notice::copy_text(ctx,"clipboard.copy","배송 정보",Ok(preview)){
                self.delivery_copy=None;
            }
        }else if close{self.delivery_copy=None;}
    }

    pub fn show_memo_modal(&mut self,ctx:&egui::Context,work_area:Rect){
        if self.memo_editor.is_none(){return;}
        if self.memo_editor.as_ref().is_some_and(|e|e.quick){self.show_quick_phone_modal(ctx,work_area);return;}
        crate::popup::modal_backdrop(ctx,"history-memo-modal-backdrop",false);
        let busy=self.memo_save_job.is_some();
        let writable=self.gateway.shipment_memo_write_enabled() && !self.refresh_job.required() && self.error.is_none();
        let mut cancel=false;
        let mut save=false;
        crate::popup::bounded_modal_window(ctx,"사용자 메모","history-shipment-memo",work_area,520.0)
            .show(ctx,|ui|{

                crate::popup::modal_flow_workspace(ui,|workspace|{
                    cancel=workspace.header("사용자 메모","취소",!busy);
                    let Some(can_save)=workspace.fixed_form_region("history-memo-body",crate::popup::modal_editor_body_max_height(work_area.height()).min(380.0),|ui|{
                            if let Some(editor)=self.memo_editor.as_mut(){
                            ui.label(typography::caption(&format!(
                                "마지막 갱신: {}",
                                memo_last_updated_label(&editor.updated_at)
                            )));
                            // Use the full modal content width. The former nested
                            // enabled UI could shrink the TextEdit to a narrow slot.
                            // Twelve visible lines make this a real memo editor.
                            let editor_width=ui.available_width().max(1.0);
                            crate::input::multiline_text_field(
                                ui,&mut editor.draft,!busy,editor_width,12,
                                Some("업무 참고사항을 자유롭게 기록하세요.")
                            );
                            ui.label(typography::caption(&format!(
                                "{} / 2,000자",editor.draft.chars().count()
                            )));
                            let mut status_messages=Vec::new();
                            if !writable{
                                status_messages.push(
                                    "현재 사용자 메모를 저장할 수 없습니다.".to_owned()
                                );
                            }
                            if let Some(error)=self.memo_error.as_ref(){
                                status_messages.push(error.clone());
                            }
                            let status_text=status_messages.join(" / ");
                            let status=(!status_text.is_empty()).then_some(status_text.as_str());
                            crate::ui_layout::management_status_line(ui,status,status,self.memo_error.is_some());
                        Some(!busy && writable && editor.draft!=editor.original &&
                            editor.draft.chars().count()<=2_000 && editor.expected_revision.is_some())
                        }else{None}
                    }) else{return;};
                        workspace.footer_single(|bar|{
                            if crate::button::action(bar,"저장",theme::ButtonRole::Primary,
                                can_save).clicked(){
                                save=true;
                            }
                        });
                });
            });
        if cancel && !busy{
            self.memo_editor=None;
            self.memo_error=None;
        }
        if save && !busy && writable {
            if let Some(editor)=self.memo_editor.as_ref(){
                let (sender,receiver)=mpsc::channel();
                let gateway=Arc::clone(&self.gateway);
                let Some(revision)=editor.expected_revision else{return;};
                let shipment_id=editor.shipment_id.clone();
                let memo=editor.draft.clone();
                let wake=ctx.clone();
                std::thread::spawn(move||{
                    let result=gateway.save_shipment_management_memo(
                        revision,&shipment_id,&memo
                    );
                    let _=sender.send(result);
                    wake.request_repaint();
                });
                self.memo_save_job=Some(MemoSaveJob{
                    shipment_id:editor.shipment_id.clone(),receiver
                });
                self.memo_error=None;
            }
        }
    }

    fn show_quick_phone_modal(&mut self,ctx:&egui::Context,work_area:Rect){
        let busy=self.memo_save_job.is_some();
        let writable=self.gateway.shipment_memo_write_enabled()&&!self.refresh_job.required()&&self.error.is_none();
        let Some(editor)=self.memo_editor.as_mut()else{return;};
        let mut close=false;let mut save=false;
        let width=crate::popup::modal_bounded_content_width(work_area.width(),360.0);
        crate::popup::modal_backdrop(ctx,"history-quick-phone-backdrop",false);
        crate::popup::modal_window(ctx,"기사 연락처","history-quick-phone",work_area)
            .default_width(width).min_width(width).max_width(width).show(ctx,|ui|{
                crate::popup::modal_flow_workspace(ui,|workspace|{
                    close=workspace.header("기사 연락처","닫기",!busy);
                    workspace.fixed_form_region("history-quick-phone-body",theme::INPUT_HEIGHT,|ui|{
                        let enabled=editor.editing&&writable&&!busy;
                        let label=crate::ui_primitives::FormLabel::required_if("기사 연락처",enabled.then(||
                            !crate::order_history_memo::valid_quick_phone(&editor.draft)));
                        let input=crate::popup::measured_labeled_row(ui,label,80.0,|line|{
                            let width=line.available_width();
                            crate::input::phone_field(line,&mut editor.draft,width,Some(enabled))
                        });
                        crate::floating_notice::section(ui.ctx(),"history.quick-phone.save",input.rect);
                    });
                    workspace.footer_single(|bar|{
                        if crate::button::action(bar,"변경",theme::ButtonRole::Standard,writable&&!busy&&!editor.editing&&!editor.original.is_empty()).clicked(){editor.editing=true;}
                        if crate::button::action(bar,"복사",theme::ButtonRole::Standard,!busy&&!editor.original.is_empty()).clicked(){
                            crate::floating_notice::copy_text(bar.ctx(),"clipboard.copy","기사 연락처",Ok(editor.original.clone()));
                        }
                        let save_button=crate::button::action(bar,"저장",theme::ButtonRole::Primary,writable&&!busy&&editor.editing&&editor.draft!=editor.original&&editor.expected_revision.is_some()&&crate::order_history_memo::valid_quick_phone(&editor.draft));
                        crate::floating_notice::clicked(bar.ctx(),"history.quick-phone.save",&save_button);
                        if save_button.clicked(){save=true;}
                    });
                    crate::floating_notice::sync(ctx,"history.quick-phone.error","history.quick-phone.save",
                        crate::floating_notice::Tone::Error,if close||save{None}else{self.memo_error.as_deref()});
                });
            });
        if close&&!busy{self.memo_editor=None;self.memo_error=None;return;}
        if save&&!busy&&writable{
            let Some(revision)=editor.expected_revision else{return;};
            let shipment_id=editor.shipment_id.clone();
            let phone=editor.draft.clone();
            let (sender,receiver)=mpsc::channel();
            let gateway=Arc::clone(&self.gateway);let wake=ctx.clone();
            let target=shipment_id.clone();
            std::thread::spawn(move||{
                let _=sender.send(gateway.save_quick_driver_phone(revision,&target,&phone));
                wake.request_repaint();
            });
            self.memo_save_job=Some(MemoSaveJob{shipment_id,receiver});
            self.memo_error=None;
        }
    }

    pub fn show_page(&mut self,ui:&mut Ui){
        let page_origin_y=ui.cursor().top();
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        self.poll_memo_save(ui.ctx().clone());
        self.poll();
        let (_,_,scope_changed)=crate::ui_layout::management_page_header(ui,"주문 내역",&[],|heading|{
            settings_help::icon(heading,"주문 내역");
            self.business_scope.show(heading,&self.business_directory)
        });
        if scope_changed{
            self.snapshot=None;self.geometry_cache.invalidate();self.expanded.clear();
            self.refresh(ui.ctx().clone());
        }
        // No subtabs or KPIs: the approved common-card anchor owns the blank
        // area below this genuine title, without creating placeholder cards.
        let mut changed=false;
        crate::card::align_management_primary_card(ui,page_origin_y);
        // Same full-height single-table card as Freight Assignment:
        // preserve 12pt clearance on all four sides and keep both the
        // scrolling rows and the native rail within the inner card.
        let card_min_height=crate::card::management_master_table_card_min_inner_height(ui);
        crate::card::measured_management_master_card(ui,|section|{
            crate::card::fill_management_primary_card(section,card_min_height);
            // Use the identical zero-implicit-gap toolbar-to-header
            // allocator as Freight Assignment. Do not inject extra space
            // or move the header independently on either screen.
            let old_gap=crate::table::management_table_container_style(section);
            let full_width=section.available_width().max(1.0);
            // The search toolbar itself has NO scrollbar. Align its last
            // "전체 날짜" control to the card's 16pt inner right edge.
            // Only the table header/rows below reserve the 10pt rail.
            // The toolbar owns the complete card-inner width, including
            // the 10pt strip reserved only by the table below it.
            let toolbar_content_width=full_width;
            let one_row=toolbar_content_width>=
                theme::MANAGEMENT_SEARCH_MIN_WIDTH
                +theme::SPACE_12+RANGE_CONTROLS_WIDTH;
            let compact=toolbar_content_width<RANGE_CONTROLS_WIDTH;
            let date_height=if compact{
                theme::INPUT_HEIGHT*2.0+theme::SPACE_8
            }else{theme::INPUT_HEIGHT};
            let toolbar_height=if one_row{theme::INPUT_HEIGHT}
                else{theme::INPUT_HEIGHT+theme::SPACE_8+date_height};
            let (toolbar_rect,_)=section.shared_allocate_exact_size(
                Vec2::new(full_width,toolbar_height),Sense::hover()
            );
            let search_rect=Rect::from_min_size(
                toolbar_rect.min,
                Vec2::new(theme::MANAGEMENT_SEARCH_MIN_WIDTH
                    .min(toolbar_content_width),theme::INPUT_HEIGHT)
            );
            crate::ui_layout::management_toolbar_slot(section,"history-range-search",
                search_rect,egui::Layout::left_to_right(Align::Center),false,true,|search|{
                    if crate::input::management_search_field(
                        search,&mut self.query,search_rect.width(),
                        "거래처 / 주문 내용 검색"
                    ).changed(){changed=true;}
                });
            let date_rect=crate::ui_layout::management_toolbar_trailing_rect(
                toolbar_rect,RANGE_CONTROLS_WIDTH,
                if one_row{0.0}else{theme::INPUT_HEIGHT+theme::SPACE_8},
                if one_row{theme::INPUT_HEIGHT}else{date_height}
            );
            crate::ui_layout::management_toolbar_slot(section,"history-range-controls",
                date_rect,egui::Layout::left_to_right(Align::Center).with_main_align(Align::Max),
                false,true,|dates|{
                    changed|=history_date_controls(
                        dates,&mut self.date_basis,
                        &mut self.from_input,&mut self.to_input,
                        &mut self.from_month,&mut self.to_month,compact
                    );
                });
            if changed{
                crate::floating_notice::dispatch_pointer(section.ctx(),"history.query");
            }
            if changed && date_range_error(
                &self.from_input,&self.to_input
            ).is_none(){
                self.date_from=self.from_input.clone();
                self.date_to=self.to_input.clone();
                self.snapshot=None;self.geometry_cache.invalidate(); // do not display rows for a different search/date
                self.refresh(section.ctx().clone());
            }
            // Same measured transition as Freight > Shipping Group
            // Assignment: symmetric toolbar breathing room, divider and header come from
            // ONE shared allocator instead of a separate add_space call.
            // Only empty/loading state is painted inside the table body;
            // validation and request failures use the shared floating overlay.
            crate::floating_notice::section(
                section.ctx(),"history.query",toolbar_rect
            );
            crate::table::show(section,crate::table::Header::Sticky(MIN_WIDTH),|section,table_header|{
            let table_width=table_header.table_width;
            let head_rect=table_header.header_rect;
            let header_content_rect=table_header.header_content_rect;
            // Fixed columns retain their approved widths; the central
            // master spec directs all spare space to the shipment/product
            // column and leaves expandable detail rows variable-height.
            let widths=theme::ORDER_HISTORY_MASTER_TABLE.widths_for(table_width);
            let headings=["접수일","거래처","상품 목록","관리 상태",
                "청구 합계","입금 확인 일시","처리"];
            let mut header_origin=None;
            let mut pending_toggle=None;
            let mut pending_memo=None;
            let mut pending_detail=None;
            let mut pending_copy=None;
            let snapshot=self.snapshot.as_ref();
            let geometry=self.geometry_cache.get(
                (self.sort,self.expanded.clone(),widths.map(f32::to_bits),section.ctx().pixels_per_point().to_bits()),||{
                let lines=snapshot.map(|data|display_lines(data,&self.expanded,self.sort)).unwrap_or_default();
                let spacings=(0..lines.len()).map(|i|history_detail_spacing(&lines,i)).collect::<Vec<_>>();
                let heights=if let Some(data)=snapshot{
                    lines.iter().zip(&spacings).map(|(line,spacing)|
                        history_line_height(section,*line,data,&widths,*spacing)).collect::<Vec<_>>()
                }else{Vec::new()};
                let mut offsets=Vec::with_capacity(heights.len()+1);
                offsets.push(0.0_f32);
                for height in &heights{offsets.push(offsets.last().copied().unwrap_or(0.0)+height);}
                (lines,spacings,heights,offsets)
            });
            let (lines,detail_spacings,line_heights,offsets)=geometry.as_ref();
            let validation=date_range_error(
                &self.from_input,&self.to_input
            );
            crate::floating_notice::sync(
                section.ctx(),"history.date.validation","history.date",
                crate::floating_notice::Tone::Validation,validation
            );
            crate::floating_notice::sync(
                section.ctx(),"history.query.error","history.query",
                crate::floating_notice::Tone::Error,self.error.as_deref()
            );
            // Empty, loading and no-result states remain in the table body.
            // Input/server errors are floating notices anchored to the toolbar.
            let notice=if self.refresh_job.pending() && snapshot.is_none(){
                Some("주문 이력을 확인 중입니다.")
            }else if snapshot.is_some_and(|data|data.rows.is_empty()){
                Some(if self.query.is_empty()
                    && self.date_from.is_empty()&&self.date_to.is_empty()
                    && self.date_basis==HistoryDateBasis::Reception{
                    "저장된 주문이 없습니다."
                }else{"조건에 맞는 주문이 없습니다."})
            }else{None};
            // Keep the body 16pt above the card's lower border. Only the
            // rail extends 4pt into the inset, leaving 12pt below it;
            // the scroll viewport and the displayed data rows are unchanged.
            let scroll_max_height=crate::scrollbar::management_single_list_scroll_height(
                section,card_min_height,0.0
            );
            // Mixed fixed parent rows and auto-height shipment details need
            // prefix offsets. A fixed-height virtual grid would clip wrapped
            // products and could paint the next shipment on top.
            // Freight reference: header, rows and the right-hand 10pt rail
            // use one measured data width. An unconditional two-axis
            // ScrollArea exposed a bottom scrollbar even at desktop widths.
            // Only allow horizontal scrolling if the viewport is actually
            // narrower than the seven-column minimum.
            let scroll_keys=|index:usize|{
                let data=snapshot?;
                match lines[index]{
                    HistoryLine::Order(i)=>Some(egui::Id::new(("order",field(&data.rows[i]["order"],"id")))),
                    HistoryLine::Recipient(i,j,k)=>{
                        let order=&data.rows[i];
                        let recipient=rows(&order["recipients"]).get(j).map(|r|field(r,"id")).unwrap_or("");
                        let shipment=k.and_then(|i|rows(&data.state["workflow"]["shipments"]).get(i))
                            .map(|r|field(r,"id")).unwrap_or("");
                        Some(egui::Id::new(("recipient",field(&order["order"],"id"),recipient,shipment)))
                    }
                }
            };
            let output=crate::table::variable_rows_snapshot(
                section,crate::table::Viewport{width:table_width,height:scroll_max_height},
                "order-history-table-rows","history-variable-rows",&offsets,snapshot.is_some(),Some(&scroll_keys),|visible,origin,range|{
                            for line_index in range {
                                let line=lines[line_index];
                                let spacing=detail_spacings[line_index];
                                let row_rect=Rect::from_min_size(
                                    egui::pos2(origin.x,origin.y+offsets[line_index]),
                                    Vec2::new(table_width,line_heights[line_index])
                                );
                                #[cfg(test)]
                                crate::ui_test_support::record("data row",row_rect);
                                #[cfg(test)]
                                if matches!(line,HistoryLine::Recipient(_,_,_)){
                                    crate::ui_test_support::record("history detail row",row_rect);
                                }
                                header_origin.get_or_insert(row_rect.left());
                                let detail=match line{
                                    HistoryLine::Order(_)=>None,
                                    HistoryLine::Recipient(_,_,_)=>Some(crate::table::history_detail_geometry(row_rect,widths[0],spacing).block),
                                };
                                crate::table::history_row(visible,("history-variable-row",line_index),
                                    row_rect,line_index,&widths,COL_GAP,detail,|row_ui|{
                                        if let Some(snapshot)=snapshot {
                                            draw_line(row_ui,row_rect,line,snapshot,
                                                &self.expanded,&widths,spacing,
                                                &mut pending_toggle,&mut pending_memo,
                                                &mut pending_detail,&mut pending_copy);
                                        }
                                    },|row_ui|{
                                        if snapshot.is_some() {
                                            if let Some(branch)=history_branch(&lines,line_index){
                                                paint_history_branch(
                                                    row_ui,row_rect,&widths,branch,spacing
                                                );
                                            }
                                        }
                                    });
                            }
                });
            if notice.is_some(){
                let notice_rect=output.geometry.data_rect(table_header);
                crate::status_notice::management_body_state_overlay(section,notice_rect,notice);
            }
            #[cfg(test)]
            crate::ui_test_support::record("row viewport",output.inner_rect);
            let left=header_origin.unwrap_or(head_rect.left()-output.state.offset.x);
            let scrolled_header=history_scrolled_header_row(
                head_rect,left,table_width
            );
            let header_cells=crate::table::management_table_cells(scrolled_header.min,&widths,HEADER_HEIGHT,COL_GAP);
            crate::table::header_columns(section,head_rect,header_content_rect,&header_cells,COL_GAP,|section,header_text_rect|{
            // Header labels AND column separators must use the same
            // horizontally scrolled origin as the data rows. The viewport
            // background, bottom outline and scrollbar rail remain fixed.
            // Freight centers headings in the 34pt area above its
            // INSIDE-the-header 2pt outline, excluding the right rail.
            let mut next_sort=None;
            for (index,title) in headings.iter().enumerate(){
                let sort_col=match index{
                    0=>Some(SortColumn::Date),1=>Some(SortColumn::Client),
                    2=>Some(SortColumn::Shipment),3=>Some(SortColumn::Status),
                    4=>Some(SortColumn::Total),
                    5=>Some(SortColumn::PaymentConfirmation),_=>None,
                };
                let cell=header_cells[index].intersect(header_text_rect);
                let indicator=sort_col.map(|column|{
                    match self.sort.filter(|state|state.column==column)
                        .map(|s|s.direction){
                        Some(SortDirection::Asc)=>"▲",
                        Some(SortDirection::Desc)=>"▼",
                        None=>"↕",
                    }
                });
                let heading=if let Some(mark)=indicator{
                    format!("{title} {mark}")
                }else{(*title).into()};
                let label=typography::management_table_header_galley(section,&heading);
                let alignment=if index==4{crate::table::HeadingAlign::Right{inset:theme::SPACE_8,min_left:Some(theme::SPACE_8)}}
                    else if matches!(index,3|5|6){crate::table::HeadingAlign::Center{min_left:Some(6.0)}}
                    else{crate::table::HeadingAlign::Left(6.0)};
                crate::table::heading(section,header_cells[index],header_text_rect,cell,alignment,label,None);
                if let Some(column)=sort_col {
                    if crate::table::sort_clicked(section,cell,("order-history-sort",index)){
                        next_sort=Some(Sort::next(self.sort,column));
                    }
                }
            }
            
            if let Some(sort)=next_sort {self.sort=sort;}
            
                ()
            });
            
            crate::table::restore_management_table_style(section,old_gap);
            if let Some(order_id)=pending_toggle {
                toggle_history_expansion(&mut self.expanded,&order_id);
            }
            if let Some(editor)=pending_memo.filter(|_|!self.refresh_job.required()&&self.error.is_none()) {
                self.memo_editor=Some(editor);
                self.memo_error=None;
            }
            if let Some(entries)=pending_copy{self.delivery_copy=Some(entries);}
            if let Some(order_id)=pending_detail {
                if SHOW_ORDER_DETAIL_ACTION{self.detail_order_id=Some(order_id);}
                else{self.management_order_id=Some(order_id);}
            }

            (output.geometry,())
        });
        });
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use crate::navigation::{calendar_dates,shift_calendar_month};
    /// Use the actual history Save gateway and the same refresh projection
    /// with an isolated child process; never bind the caller's live database.
    #[test]
    fn shipment_management_memo_roundtrip_is_scoped_and_private(){
        const CHILD:&str="ASTERISM_SYNTHETIC_MEMO_TEST_CHILD";
        if std::env::var_os(CHILD).is_none(){
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","order_history_manager::tests::shipment_management_memo_roundtrip_is_scoped_and_private","--nocapture"])
                .env(CHILD,"1").env_remove("BANDO_EGUI_BUSINESS_DB")
                .env_remove("BANDO_EGUI_CLIENT_INDEX").env_remove("BANDO_EGUI_DEVELOPER_TEST")
                .env("BANDO_HUB_GATEWAY","local").output().unwrap();
            assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("MEMO_GATEWAY_ROUNDTRIP_OK"));
            return;
        }
        assert_eq!(std::env::var(CHILD).unwrap(),"1");
        assert!(std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_none());
        let root=std::env::temp_dir().join(format!("asterism-memo-test-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(root.clone());
        let path=root.join("synthetic.sqlite");
        let mut conn=rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("test_workspace_schema.sql")).unwrap();
        let client=json!({"id":"c","name":"QA client","tier":"wholesale","payment":"POSTPAID","overrides":{}});
        let recipient=|id:&str,phone:&str|json!({"id":id,"name":id,"address":"QA address","phone":phone,
            "quickDelivery":true,"freightCode":"010","shippingCharges":{"FACTORY":25000},
            "items":[{"id":format!("item:{id}"),"origin":"FACTORY","quantity":1,"unitPrice":10000}]});
        let a=recipient("recipient-a","010-0000-0001");
        let b=recipient("recipient-b","010-0000-0002");
        let shipment=|id:&str,recipient:&Value,phone:&str|json!({"id":id,"sourceId":"src","groupId":"g","orderId":"o",
            "recipientId":recipient["id"],"step":4,"transferred":true,
            "charges":{"FACTORY":25000},"quickSnapshot":{"recipient":recipient,"freightCode":"010","shipping":25000,"total":35000},
            "quickDriverPhone":phone,"tracking":{},"actualFreight":{}});
        let mut state=json!({"revision":7,"products":[],"clients":[client.clone()],"aliases":[],"queue":[],"exports":[],"factoryReplies":[],
            "settings":{"accounts":[]},"orders":[{"id":"o","clientId":"c","clientSnapshot":client,"orderType":"AGENCY","raw":"QA order",
                "createdAt":"2026-12-03T00:00:00Z","confirmedAt":"2026-12-03T00:00:00Z","recipients":[a,b]}],
            "workflow":{"sources":[{"id":"src","orderId":"o"}],"groups":[{"id":"g","sourceId":"src","dealerId":"c"}],
                "shipments":[shipment("s1",&a,"010-0000-0011"),shipment("s2",&b,"010-0000-0022")],
                "queue":[],"events":[],"payments":[],"confirmations":[],"deliveries":[],"changeRequests":[]}});
        let tx=conn.transaction().unwrap();
        bando_data_access::store_v2_relational(&tx,&state).unwrap();
        tx.execute("INSERT INTO order_index(id,client_id,created_at,confirmed_at,status) VALUES ('o','c','2026-12-03T00:00:00Z','2026-12-03T00:00:00Z','REVIEW')",[]).unwrap();
        for key in ["products","clients","orders"]{state.as_object_mut().unwrap().remove(key);}
        tx.execute("INSERT INTO app_state VALUES(1,?1)",[state.to_string()]).unwrap();
        tx.commit().unwrap();
        drop(conn);
        // The child runs this single test only; no process-global binding
        // is modified in the main test runner, even under parallel CI.
        std::env::set_var("APPDATA",&root);
        std::env::set_var("BANDO_EGUI_BUSINESS_DB",&path);
        let api=crate::gateway::LocalGateway;
        let read=||fetch(&api,"","2026-12-03","2026-12-03",HistoryDateBasis::Reception,
            &crate::business_scope::SalesChannelScope::default()).unwrap();
        let before=read();
        assert_eq!(before.rows.len(),1);
        assert_eq!(before.state["revision"],7);
        let copy=before.rows[0]["display"].clone();
        assert_eq!(copy["trackingCopyReady"],true);
        assert!(api.shipment_memo_write_enabled());
        let first=api.save_shipment_management_memo(7,"s1","  QA internal note  ").unwrap();
        assert_eq!(first["memo"],"QA internal note");
        assert_eq!(first["revision"],8);
        assert!(!first["updatedAt"].as_str().unwrap().is_empty());
        let check=|expected:&str,revision:u64,updated_at:&Value|{
            let history=read(); // refresh opens SQLite on every call
            assert_eq!(history.state["revision"],revision);
            let ship=&history.state["workflow"]["shipments"][0];
            assert_eq!(ship["id"],"s1");
            assert_eq!(ship["managementMemo"],expected);
            assert_eq!(ship["managementMemoUpdatedAt"],*updated_at);
            assert_eq!(history.state["workflow"]["shipments"][1],before.state["workflow"]["shipments"][1]);
            let mut original=ship.clone();original.as_object_mut().unwrap().remove("managementMemo");
            original.as_object_mut().unwrap().remove("managementMemoUpdatedAt");
            assert_eq!(original,before.state["workflow"]["shipments"][0]);
            assert_eq!(history.state["orders"],before.state["orders"]);
            for key in ["payments","confirmations","deliveries","queue","events"]{
                assert_eq!(history.state["workflow"][key],before.state["workflow"][key]);
            }
            assert_eq!(history.rows[0]["display"],copy,"employee memo must not change customer copy data");
        };
        check("QA internal note",8,&first["updatedAt"]);
        assert!(api.save_shipment_management_memo(7,"s1","stale editor").is_err());
        assert!(api.save_shipment_management_memo(8,"unknown","wrong shipment").is_err());
        assert!(api.save_shipment_management_memo(8,"s1",&"x".repeat(2001)).is_err());
        check("QA internal note",8,&first["updatedAt"]);
        let same=api.save_shipment_management_memo(8,"s1","QA internal note").unwrap();
        assert_eq!((same["revision"].as_u64(),same["updatedAt"].clone()),(Some(8),first["updatedAt"].clone()));
        let changed=api.save_shipment_management_memo(8,"s1","QA replacement").unwrap();
        check("QA replacement",9,&changed["updatedAt"]);
        let cleared=api.save_shipment_management_memo(9,"s1","").unwrap();
        check("",10,&cleared["updatedAt"]);
        println!("MEMO_GATEWAY_ROUNDTRIP_OK");
    }
    #[test]
    fn expanded_order_groups_two_recipients_and_preserves_full_delivery_details(){
        let snapshot=HistorySnapshot{
            directory:Value::Null,
            state:json!({"workflow":{"shipments":[
                {"id":"s1","orderId":"o1","recipientId":"r1",
                 "tracking":{"parcel":"123456789"},
                 "actualFreight":{"parcel":3500}}
            ]}}),
            rows:vec![json!({
                "order":{"id":"o1"},
                "recipients":[
                    {"id":"r1","name":"수취인 가","address":"광주",
                     "items":[{"id":"i1","name":"BD 709 / 블랙","quantity":4},
                              {"id":"i2","name":"뮤직 트레이","quantity":1}]},
                    {"id":"r2","name":"수취인 나","address":"담양",
                     "items":[{"id":"i3","name":"BD 803","quantity":2}]}
                ],
                "billing":{"subtotal":268000,"shipping":9000,"vat":0},
                "total":277000
            })]
        };
        let mut expanded=BTreeSet::new();
        assert_eq!(display_lines(&snapshot,&expanded,None),vec![
            HistoryLine::Order(0)
        ]);
        expanded.insert("o1".to_owned());
        // The parent owns billed total and employee approval. Detail
        // rows use one block per actual shipment (or an unshipped recipient).
        let expanded_lines=display_lines(&snapshot,&expanded,None);
        assert_eq!(expanded_lines,vec![
            HistoryLine::Order(0),
            HistoryLine::Recipient(0,0,Some(0)),
            HistoryLine::Recipient(0,1,None)
        ]);
        assert_eq!(history_branch(&expanded_lines,0),Some(HistoryBranch::Root));
        assert_eq!(history_branch(&expanded_lines,1),Some(HistoryBranch::Continue));
        assert_eq!(history_branch(&expanded_lines,2),Some(HistoryBranch::Last));
        assert_eq!(history_recipient_products(&snapshot.rows[0],0),
            "◆ BD 709 / 블랙 × 4\n◆ 뮤직 트레이 × 1");
        assert_eq!(history_shipment_logistics(
            rows(&snapshot.state["workflow"]["shipments"]).first()
        ),("3,500원".to_owned(),"123456789".to_owned()));
        assert_eq!(history_shipment_logistics(None),
            ("운임 미확인".to_owned(),"운송장 미확인".to_owned()));
        // Multiple shipments for one recipient now occupy TWO individual
        // one-line blocks; values cannot be merged across shipment IDs.
        let mut multiple=HistorySnapshot{
            directory:Value::Null,
            state:snapshot.state.clone(),rows:snapshot.rows.clone()
        };
        multiple.state["workflow"]["shipments"].as_array_mut().unwrap().push(
            json!({"id":"s2","orderId":"o1","recipientId":"r1",
                "tracking":{"parcel":"987654321"},
                "actualFreight":{"parcel":2500}})
        );
        let split_lines=display_lines(&multiple,&expanded,None);
        assert_eq!(split_lines,vec![
            HistoryLine::Order(0),
            HistoryLine::Recipient(0,0,Some(0)),
            HistoryLine::Recipient(0,0,Some(1)),
            HistoryLine::Recipient(0,1,None)
        ]);
        assert_eq!(history_branch(&split_lines,2),Some(HistoryBranch::Continue));
        assert_eq!(history_branch(&split_lines,3),Some(HistoryBranch::Last));
        assert_eq!(history_shipment_logistics(
            rows(&multiple.state["workflow"]["shipments"]).get(1)
        ),("2,500원".into(),"987654321".into()));
        multiple.state["workflow"]["shipments"][1]["recipientSnapshot"]=json!({
            "id":"r1","name":"과거 수취인","address":"과거 주소",
            "items":[{"name":"709 검정","quantity":1}]
        });
        let original=multiple.state["workflow"]["shipments"][1]
            ["recipientSnapshot"]["items"].clone();
        assert_eq!(history_items_multiline(&original),"◆ 709 검정 × 1");
        let detailed_items=json!([
            {"name":"BD 708-1 / 블랙 / 비타공 상판","quantity":30},
            {"name":"Conductor / 지휘자 보면대","quantity":1},
            {"name":"Cart-10 / 보면대카트","quantity":2}
        ]);
        assert_eq!(history_items_multiline(&detailed_items),
            "◆ BD 708-1 / 블랙 / 비타공 상판 × 30\n◆ Conductor / 지휘자 보면대 × 1\n◆ Cart-10 / 보면대카트 × 2");
        assert!(!order_items_single_line(&json!({"recipients":[{"items":detailed_items}]}))
            .contains('\n'));
    }
    #[test]
    fn detail_products_and_actions_share_edges_and_vertical_alignment(){
        // All horizontal space except two controls and deliberate spacers
        // goes to the card, regardless of the text width.
        let mut prior_product_width=0.0;
        let spacing=DetailSpacing {
            top:theme::SPACE_8,bottom:theme::SPACE_8
        };
        for width in [MIN_WIDTH,1600.0,2100.0] {
            let row=Rect::from_min_size(
                egui::pos2(20.0,70.0),
                Vec2::new(width,theme::ACTION_STANDARD_HEIGHT+spacing.top+spacing.bottom)
            );
            let geometry=crate::table::history_detail_geometry(row,COLS[0],spacing);
            let block=geometry.block;
            let actions=geometry.actions;
            let branch_x=row.left()+COLS[0]-theme::SPACE_12;
            assert_eq!(block.left(),branch_x+theme::SPACE_8);
            assert_eq!(block.height(),theme::ACTION_STANDARD_HEIGHT);
            assert_eq!(block.top()-row.top(),theme::SPACE_8);
            assert_eq!(row.bottom()-block.bottom(),theme::SPACE_8);
            assert_eq!(actions.height(),theme::ACTION_STANDARD_HEIGHT);
            assert!((block.top()-actions.top()).abs()<0.01);
            assert!((block.right()+theme::SPACE_8-actions.left()).abs()<0.01);
            assert!((actions.width()-236.0).abs()<0.01);
            assert!((row.right()-actions.right()-theme::SPACE_12).abs()<0.01);
            let cells=geometry.cells;
            assert!(cells[0].left()>block.left());
            assert!(cells[3].right()<block.right());
            assert!(cells[1].width()>prior_product_width);
            prior_product_width=cells[1].width();
            for pair in cells.windows(2) {
                assert!((pair[1].left()-pair[0].right()-theme::SPACE_8).abs()<0.01);
            }
        }
        // A multiline card keeps the same external spacing; actions remain
        // vertically centered even when card and row heights increase.
        let tall=Rect::from_min_size(
            egui::pos2(20.0,70.0),Vec2::new(MIN_WIDTH,102.0)
        );
        let geometry=crate::table::history_detail_geometry(tall,COLS[0],spacing);
        let block=geometry.block;
        let actions=geometry.actions;
        assert_eq!(block.height(),102.0-2.0*theme::SPACE_8);
        assert_eq!(actions.height(),theme::ACTION_STANDARD_HEIGHT);
        assert_eq!(block.center().y,actions.center().y);
    }
    #[test]
    fn expanded_group_uses_equal_8pt_top_between_and_bottom_gaps(){
        let lines=vec![
            HistoryLine::Order(0),
            HistoryLine::Recipient(0,0,Some(0)),
            HistoryLine::Recipient(0,1,Some(1)),
            HistoryLine::Order(1),
            HistoryLine::Recipient(1,0,None),
            HistoryLine::Order(2),
        ];
        let first=history_detail_spacing(&lines,1);
        let last=history_detail_spacing(&lines,2);
        let single=history_detail_spacing(&lines,4);
        assert_eq!((first.top,first.bottom),
            (theme::SPACE_8,theme::SPACE_8/2.0));
        assert_eq!((last.top,last.bottom),
            (theme::SPACE_8/2.0,theme::SPACE_8));
        assert_eq!((single.top,single.bottom),
            (theme::SPACE_8,theme::SPACE_8));

        let parent_bottom=42.0;
        let first_row=Rect::from_min_size(
            egui::pos2(0.0,parent_bottom),
            Vec2::new(MIN_WIDTH,theme::ACTION_STANDARD_HEIGHT+first.top+first.bottom)
        );
        let first_card=crate::table::history_detail_geometry(first_row,COLS[0],first).block;
        let last_row=Rect::from_min_size(
            egui::pos2(0.0,first_row.bottom()),
            Vec2::new(MIN_WIDTH,theme::ACTION_STANDARD_HEIGHT+last.top+last.bottom)
        );
        let last_card=crate::table::history_detail_geometry(last_row,COLS[0],last).block;
        assert_eq!(first_card.top()-parent_bottom,theme::SPACE_8);
        assert_eq!(last_card.top()-first_card.bottom(),theme::SPACE_8);
        assert_eq!(last_row.bottom()-last_card.bottom(),theme::SPACE_8);
        // One-card group is padded equally on BOTH outside edges.
        let single_row=Rect::from_min_size(
            egui::pos2(0.0,0.0),
            Vec2::new(MIN_WIDTH,theme::ACTION_STANDARD_HEIGHT+single.top+single.bottom)
        );
        let single_card=crate::table::history_detail_geometry(single_row,COLS[0],single).block;
        assert_eq!(single_card.top()-single_row.top(),theme::SPACE_8);
        assert_eq!(single_row.bottom()-single_card.bottom(),theme::SPACE_8);
    }
    #[test]
    fn horizontal_scroll_translates_header_text_and_separators_together(){
        // Background/header bottom outline remain at this viewport, but
        // table cells, their captions, sort hit areas, and vertical dividers
        // must all follow the body scroll offset.
        let viewport=Rect::from_min_size(
            egui::pos2(40.0,100.0),Vec2::new(820.0,HEADER_HEIGHT)
        );
        let mut previous:Option<(f32,f32)>=None;
        for offset in [0.0,12.0,106.0,240.0] {
            let row=history_scrolled_header_row(
                viewport,viewport.left()-offset,MIN_WIDTH
            );
            let text_cells=crate::table::management_table_cells(row.min,&COLS,HEADER_HEIGHT,COL_GAP);
            let divider_cells=crate::table::management_table_cells(row.min,&COLS,HEADER_HEIGHT,COL_GAP);
            assert_eq!(row.top(),viewport.top());
            assert_eq!(row.height(),viewport.height());
            assert_eq!(row.width(),MIN_WIDTH);
            assert!((text_cells[0].left()-(viewport.left()-offset)).abs()<0.01);
            for index in 0..6{
                // Both column consumers get the SAME scrolled row rect.
                let divider=divider_cells[index].right()+COL_GAP/2.0;
                let heading_boundary=text_cells[index].right()+COL_GAP/2.0;
                assert!((divider-heading_boundary).abs()<0.01);
            }
            if let Some((last_offset,last_edge))=previous {
                let edge=divider_cells[0].right()+COL_GAP/2.0;
                assert!((edge-last_edge+(offset-last_offset)).abs()<0.01);
            }
            previous=Some((offset,divider_cells[0].right()+COL_GAP/2.0));
        }
    }
    #[test]
    fn order_row_and_detail_button_route_to_distinct_actions(){
        use egui::{Event,Modifiers,PointerButton,Pos2};
        let ctx=crate::ui_test_support::test_context();
        let snapshot=HistorySnapshot{
            directory:Value::Null,
            state:json!({"workflow":{"shipments":[]}}),
            rows:vec![json!({"order":{"id":"o1","createdAt":"2026-12-02T09:00:00+09:00"},
                "client":{"name":"합성 거래처"},"recipients":[],
                "display":{"trackingMessage":"synthetic-tracking","trackingCopyLabel":"배송 정보 복사","trackingCopyReady":true,"trackingCopyEntries":[{"label":"합성 수취인 택배배송 123","message":"합성 수취인 123"}],"employeePaymentConfirmation":{"dateTime":"2026-12-02 09:00"}},
                "total":10000,"status":"처리 중"})]
        };
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(1500.0,400.0));
        let rect=Rect::from_min_size(egui::pos2(20.0,20.0),Vec2::new(MIN_WIDTH,ROW_HEIGHT));
        let mut expanded=BTreeSet::new();
        let mut time=0.0;
        let mut draw=|events:Vec<Event>|{
            let mut toggle=None;
            let mut memo=None;
            let mut detail=None;
            let mut pending_copy=None;
            time+=0.1;
            crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::table::history_row(ui,"synthetic-history-row",rect,0,&COLS,COL_GAP,None,|row|{
                        draw_line(row,rect,HistoryLine::Order(0),&snapshot,&expanded,&COLS,
                            DetailSpacing::symmetric(),&mut toggle,&mut memo,&mut detail,&mut pending_copy);
                    },|_|{});
                });
            });
            if let Some(id)=toggle.as_deref(){toggle_history_expansion(&mut expanded,id);}
            let trace=crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap());
            (toggle,detail,trace,expanded.contains("o1"),output)
        };
        let (_,_,initial,_,output)=draw(vec![]);
        let detail=initial.iter().find(|(role,_)|*role=="history order management action").unwrap().1;
        let copy=initial.iter().find(|(role,_)|*role=="history order copy action").unwrap().1;
        let columns=crate::table::management_table_cells(rect.min,&COLS,ROW_HEIGHT,COL_GAP);
        assert!(columns[6].contains_rect(detail)&&columns[6].contains_rect(copy));
        assert!(detail.right()<=copy.left());
        for (label,button) in [("주문 상세",detail),("배송 정보 복사",copy)]{
            assert!(crate::ui_test_support::painted_text_rects(&output,label).iter()
                .any(|(ink,clip)|button.contains_rect(*ink)&&clip.contains_rect(*ink)),
                "{label} caption is clipped in {button:?}");
        }
        assert!(detail.width()<copy.width());
        assert!((detail.width()-HISTORY_ORDER_ACTION_WIDTH).abs()<=1.0);
        assert!((copy.width()-HISTORY_ORDER_COPY_WIDTH).abs()<=1.0);
        assert!(initial.iter().any(|(role,rect)|*role=="history payment confirmation single line"&&*rect==columns[5]));
        let press=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
        for pos in [columns[1].center(),columns[2].center()]{
            draw(vec![Event::PointerMoved(pos)]);
            draw(vec![press(pos,true)]);
            let result=draw(vec![press(pos,false)]);
            assert_eq!(result.0.as_deref(),Some("o1"));
            assert!(result.1.is_none());
        }
        let pos=detail.center();
        draw(vec![Event::PointerMoved(pos)]);
        draw(vec![press(pos,true)]);
        let result=draw(vec![press(pos,false)]);
        assert!(result.0.is_none());
        assert_eq!(result.1.as_deref(),Some("o1"));
        assert!(!result.3);
    }
    #[test]
    fn expanding_another_order_closes_the_previous_one(){
        let mut expanded=BTreeSet::new();
        toggle_history_expansion(&mut expanded,"o1");
        assert_eq!(expanded.iter().map(String::as_str).collect::<Vec<_>>(),vec!["o1"]);
        toggle_history_expansion(&mut expanded,"o2");
        assert_eq!(expanded.iter().map(String::as_str).collect::<Vec<_>>(),vec!["o2"]);
        toggle_history_expansion(&mut expanded,"o2");
        assert!(expanded.is_empty());
        toggle_history_expansion(&mut expanded,"o3");
        assert_eq!(expanded.len(),1);
        assert!(expanded.contains("o3"));
    }
    #[test]
    fn employee_approval_column_sorts_by_confirmation_date_and_keeps_unknown_last(){
        let snapshot=HistorySnapshot{
            directory:Value::Null,
            state:json!({"workflow":{"shipments":[]}}),
            rows:vec![
                json!({"order":{"id":"a"},
                    "display":{"employeePaymentConfirmation":{"date":"2026-11-21"}}}),
                json!({"order":{"id":"b"},
                    "display":{"employeePaymentConfirmation":null}}),
                json!({"order":{"id":"c"},
                    "display":{"employeePaymentConfirmation":{"date":"2026-11-19"}}}),
                json!({"order":{"id":"d"},
                    "display":{"employeePaymentConfirmation":{"date":"2026-11-20"}}})
            ]
        };
        let expanded=BTreeSet::new();
        let order=|direction|display_lines(
            &snapshot,&expanded,Some(Sort{
                column:SortColumn::PaymentConfirmation,direction
            })
        ).into_iter().filter_map(|line|{
            if let HistoryLine::Order(index)=line{Some(index)}else{None}
        }).collect::<Vec<_>>();
        assert_eq!(order(SortDirection::Asc),vec![2,3,0,1]);
        assert_eq!(order(SortDirection::Desc),vec![0,3,2,1]);

        let first=Sort::next(None,SortColumn::PaymentConfirmation).unwrap();
        assert!(first.direction==SortDirection::Asc);
        let second=Sort::next(Some(first),SortColumn::PaymentConfirmation).unwrap();
        assert!(second.direction==SortDirection::Desc);
        assert!(Sort::next(Some(second),SortColumn::PaymentConfirmation).is_none());
    }

    #[test]
    fn approval_time_preserves_legacy_date_and_orders_same_day_confirmations(){
        let earlier=json!({"date":"2026-11-27","confirmedAt":"2026-11-27T01:30:00Z","dateTime":"2026-11-27 10:30"});
        let later=json!({"date":"2026-11-27","confirmedAt":"2026-11-27T14:00:00+09:00","dateTime":"2026-11-27 14:00"});
        assert!(approval_sort_key(&earlier)<approval_sort_key(&later));
        assert_eq!(approval_label(&earlier),"2026-11-27 10:30");
        assert_eq!(approval_label(&json!({"date":"2026-11-27"})),"2026-11-27");
        assert_eq!(approval_label(&Value::Null),"미확인");
        // Reserve both native action widths, inter-button gap, cell
        // insets so the longest action is visible at the shared 16pt size.
        assert_eq!(COLS[2]+COLS[5]+COLS[6],704.0);
        assert_eq!(COLS[2],204.0);
        assert_eq!(COLS[5],224.0);
        assert_eq!(COLS[6],276.0);
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let label=approval_label(&earlier);
                let galley=typography::management_table_cell_galley(ui,label,typography::ManagementTableCellRole::Status);
                assert!(galley.size().x+2.0*theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET<=COLS[5]);
                assert!(galley.size().y<=ROW_HEIGHT);
            });
        });
    }

    #[test]
    fn seoul_date_move_and_read_only_projection_labels(){
        assert_eq!(seoul_date("2026-11-19T16:00:00Z"),"2026-11-20");
        assert_eq!(memo_last_updated_label("2026-11-20T16:30:00+00:00"),
            "2026-11-21 01:30");
        assert_eq!(memo_last_updated_label(""),"기록 없음");
        assert_eq!(move_date("2026-11-01",-1),"2026-10-31");
        assert_eq!(HistoryDateBasis::Reception.key(),"RECEPTION");
        assert_eq!(HistoryDateBasis::Payment.label(),"입금일 기준");
        assert!(date_range_error("2026-11-01","2026-11-30").is_none());
        assert!(date_range_error("2026-11-30","2026-11-01").is_some());
        assert!(date_range_error("2026-02-30","").is_some());
        assert!(date_range_error("","2026-11-30").is_none());
        let mut from="2026-11-20".to_owned();
        let to="2026-11-22".to_owned();
        from=move_date(&from,-1);
        assert_eq!((&*from,&*to),("2026-11-19","2026-11-22"));
        from=move_date(&from,1);
        assert_eq!((&*from,&*to),("2026-11-20","2026-11-22"));
        assert_eq!(display_client_name("가나다라마바사아자차카타"),"가나다라마바사아자차");
        assert_eq!(display_client_name("짧은상호"),"짧은상호");
        assert_eq!(COLS.iter().sum::<f32>()+COL_GAP*6.0,MIN_WIDTH);
        let sample=json!({"recipients":[
            {"items":[{"name":"BD 709","quantity":2},{"name":"Desk TS","quantity":1}]},
            {"items":[{"name":"GT","quantity":3}]}
        ]});
        assert_eq!(order_items_single_line(&sample),
            "◆ 709 × 2  ◆ Desk TS × 1  ◆ GT × 3");
        assert_eq!(model_label("BD 709 / 블랙"),"709 / 블랙");
        assert_eq!(won(&Value::Null),"확인 필요");
        let leap=NaiveDate::from_ymd_opt(2024,2,1).unwrap();
        let days=calendar_dates(leap);
        assert_eq!(days.len(),42);
        assert_eq!(days.iter().filter(|d|d.is_some()).count(),29);
        assert_eq!(days[10],Some(leap));
        assert_eq!(shift_calendar_month(leap,12),
            NaiveDate::from_ymd_opt(2025,2,1).unwrap());
        assert_eq!(shift_calendar_month(leap,-2),
            NaiveDate::from_ymd_opt(2023,12,1).unwrap());
        let snapshot=HistorySnapshot{directory:Value::Null,state:json!({"workflow":{"shipments":[]}}),rows:vec![
            json!({"order":{"id":"o1"},"recipients":[{"id":"r1","items":[
                {"id":"i1","name":"BD 709"}]}],"status":"처리 중"})
        ]};
        let mut expanded=BTreeSet::new();
        assert_eq!(display_lines(&snapshot,&expanded,None).len(),1);
        expanded.insert("o1".into());
        assert_eq!(display_lines(&snapshot,&expanded,None).len(),2);
    }
}

#[cfg(test)]
impl OrderHistoryManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,_tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.refresh_job.reset(); if loaded{page.snapshot=Some(HistorySnapshot{directory:Value::Null,state:serde_json::json!({}),rows:Vec::new()});}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.refresh_job.geometry_begin_read();
        self.error=None;
        Box::new(move |answer|{
            let result=answer.map(|count|{
                HistorySnapshot{directory:Value::Null,state:json!({"workflow":{"shipments":[]}}),rows:(0..count).map(|i|json!({"order":{"id":format!("geometry-o-{i}"),"createdAt":"2026-11-24T08:00:00+09:00"},"client":{"name":format!("검증 거래처 {i:03}")},"recipients":[{"id":format!("r-{i}"),"name":"합성 수취인","items":[{"id":format!("i-{i}"),"name":"BD 709 긴 품목명 검증","quantity":2},{"id":format!("j-{i}"),"name":"Desk TS 옵션 검증","quantity":1}]}],"total":123456,"status":"처리 중"})).collect()}
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_seed_toolbar(&mut self){
        self.business_directory=json!({"salesChannels":[{"id":"fixture","name":"검사 경로"}]});
    }

    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
    pub(crate) fn geometry_expand_first(&mut self){self.expanded.insert("geometry-o-0".into());}
}
