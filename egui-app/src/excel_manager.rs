//! React WorkflowQueue's Excel management view, now native egui.
//! Export, sender validation, workflow state and file history remain owned by
//! the original Rust business core and Tauri's existing SQLite database.
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::{gateway::{BandoGateway,ReadOperation},order_history_manager,settings_help,theme,typography};
use chrono::{DateTime,FixedOffset,NaiveDate,Utc};
use eframe::egui::{self,Align,Align2,Rect,Sense,Ui,Vec2};
use serde_json::{json,Value};
use std::{collections::{BTreeSet,BTreeMap},sync::{mpsc::{self,Receiver,TryRecvError},Arc}};

const HEIGHT:f32=theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
const HEADER:f32=theme::MANAGEMENT_TABLE_HEADER_HEIGHT;
const GAP:f32=theme::FREIGHT_ASSIGNMENT_COL_GAP;
const QUEUE:[f32;4]=[48.0,212.0,536.0+GAP,178.0];
// Date, agency, exported items and file actions. The long products column
// expands into spare width while keeping the other columns readable.
const HISTORY:[f32;4]=[176.0,210.0,485.0,292.0];
fn text<'a>(v:&'a Value,key:&str)->&'a str{
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
fn rows(v:&Value)->&[Value]{v.as_array().map(Vec::as_slice).unwrap_or(&[])}
fn find<'a>(array:&'a Value,id:&str)->Option<&'a Value>{
    rows(array).iter().find(|v|text(v,"id")==id)
}
fn management_delivery_summary(state:&Value,order:&Value)->String{
    let (mut parcel,mut quick)=(0,0);
    let mut handover=std::collections::BTreeMap::<&str,usize>::new();
    for ship in rows(&state["workflow"]["shipments"]).iter().filter(|s|
        text(s,"orderId")==text(order,"id")&&s["legacyArchived"]!=true){
        if ship["fulfillmentSnapshot"].is_object(){
            let method=text(&ship["fulfillmentSnapshot"],"method");
            let label=bando_data_access::native_rules::sales_channel_policy::fulfillment_label(method).unwrap_or("상품 인계");
            *handover.entry(label).or_default()+=1;
        }else if ship["quickSnapshot"]["recipient"]["quickDelivery"]==true ||
            find(&order["recipients"],text(ship,"recipientId")).is_some_and(|r|r["quickDelivery"]==true){
            quick+=1;
        }else{parcel+=1;}
    }
    if !handover.is_empty(){
        let mut labels=handover.into_iter().map(|(label,count)|format!("{label} {count}건")).collect::<Vec<_>>();
        if parcel>0{labels.push(format!("택배 {parcel}건"));}
        if quick>0{labels.push(format!("퀵 배송 {quick}건"));}
        return labels.join(", ");
    }
    match (parcel,quick){
        (0,q) if q>0=>format!("퀵 배송 {q}건"),
        (p,0)=>format!("택배 {p}건"),
        (p,q)=>format!("택배 {p}건, 퀵 배송 {q}건")
    }
}
fn management_permissions(writable:bool,quick_sent:bool,has_queue:bool,quick_pending:bool)->(bool,bool){
    // Store parcel dispatch is shipment-scoped; restoring reception is order-scoped.
    (writable&&has_queue,writable&&!quick_sent&&(has_queue||quick_pending))
}
fn datetime(raw:&str)->String{
    if let Ok(dt)=DateTime::parse_from_rfc3339(raw){
        return dt.with_timezone(&FixedOffset::east_opt(9*3600).unwrap())
            .format("%Y-%m-%d %H:%M").to_string()
    }
    raw.to_owned()
}
fn amount(v:&Value)->String{
    v.as_i64().map(crate::display_format::display_won)
        .unwrap_or_else(||"확인 필요".to_owned())
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Tab{Factory,Store,History}
impl Tab{
    const ALL:[Tab;3]=[Self::Factory,Self::Store,Self::History];
    fn origin(self)->&'static str{
        match self{Self::Factory=>"FACTORY",Self::Store=>"STORE",Self::History=>""}
    }
    fn mode(self)->Option<&'static str>{
        match self{Self::Factory=>Some("REQUEST"),Self::Store=>Some("DIRECT"),Self::History=>None}
    }
}
fn origin_name(state:&Value,origin:&str)->String{
    bando_data_access::dispatch_location_label(&state["settings"],origin)
}
fn queue_origins(state:&Value,tab:Tab)->Vec<(String,String)>{
    let Some(mode)=tab.mode()else{return Vec::new();};
    let mut ids=Vec::new();
    // Keep the legacy preferred ordering, but not the legacy mode restriction.
    for id in [tab.origin(),if tab==Tab::Factory{"STORE"}else{"FACTORY"}]{
        if bando_data_access::dispatch_mode(state,id)==Some(mode)&&
            find(&state["settings"]["dispatchLocations"],id).is_none_or(|r|r["active"]!=false){
            ids.push(id.to_owned());
        }
    }
    if mode=="REQUEST"&&rows(&state["queue"]).iter().any(Value::is_string)&&!ids.iter().any(|id|id=="FACTORY"){
        ids.push("FACTORY".to_owned());
    }
    // A retired or reconfigured location remains selectable for its
    // outstanding frozen queue, regardless of the current registry mode.
    for location in rows(&state["settings"]["dispatchLocations"]){
        let id=text(location,"id");
        if !id.is_empty()&&text(location,"mode")==mode&&location["active"]!=false&&!ids.iter().any(|x|x==id){
            ids.push(id.to_owned());
        }
    }
    for q in rows(&state["workflow"]["queue"]){
        let id=text(q,"origin");
        if !id.is_empty()&&text(q,"status")=="QUEUED"&&
            bando_data_access::queue_dispatch_mode(q)==Some(mode)&&!ids.iter().any(|x|x==id){
            ids.push(id.to_owned());
        }
    }
    let labels=ids.iter().map(|id|origin_name(state,id)).collect::<Vec<_>>();
    ids.into_iter().enumerate().map(|(i,id)|{
        let name=&labels[i];
        let label=if labels.iter().filter(|other|*other==name).count()>1{
            format!("{name} ({id})")
        }else{name.clone()};
        (id,label)
    }).collect()
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Direction{Up,Down}
#[derive(Clone,Copy,PartialEq,Eq)]
struct Sort{column:usize,direction:Direction}
impl Sort{
    fn next(previous:Option<Self>,column:usize)->Option<Self>{
        match previous{
            Some(Self{column:c,direction:Direction::Up}) if c==column=>
                Some(Self{column,direction:Direction::Down}),
            Some(Self{column:c,direction:Direction::Down}) if c==column=>None,
            _=>Some(Self{column,direction:Direction::Up}),
        }
    }
}
#[derive(Clone)]
struct QueueRow{
    queue:Value,order:Value,shipment:Value,recipient:Value,client:Value,
    legacy:bool
}
impl QueueRow{
    fn id(&self)->&str{text(&self.queue,"id")}
    fn order_id(&self)->&str{text(&self.order,"id")}
    fn customer(&self)->String{
        if text(&self.order,"orderType")=="RETAIL"{
            crate::gateway::rules::retail_order_display_name(&self.order).into()
        }else{
            let name=text(&self.client,"displayName");
            if !name.is_empty(){name.to_owned()}
            else if !text(&self.client,"name").is_empty(){
                text(&self.client,"name").to_owned()
            }else{"거래처 확인 필요".into()}
        }
    }
    fn recipient_summary(&self)->String{
        let title=text(&self.recipient,"name");
        let items=rows(&self.recipient["items"]).iter().map(|item|
            format!("{} × {}",text(item,"name"),
                item["quantity"].as_i64().unwrap_or(0))
        ).collect::<Vec<_>>().join(" / ");
        if items.is_empty(){title.to_owned()}else{format!("{title} / {items}")}
    }
}
fn records(state:&Value,reads:&Value,origin:&str,mode:Option<&str>,search:&str)->Vec<QueueRow>{
    queue_records(state,reads,origin,mode,search,false)
}
fn queue_records(state:&Value,reads:&Value,origin:&str,mode:Option<&str>,search:&str,include_exported:bool)->Vec<QueueRow>{
    let mut result=Vec::new();
    let query=search.to_lowercase();
    for q in rows(&state["workflow"]["queue"]){
        if (!origin.is_empty()&&text(q,"origin")!=origin)||
            !(text(q,"status")=="QUEUED"||(include_exported&&matches!(text(q,"status"),"EXPORTED"|"STORE_SENT")))||
            mode.is_some_and(|mode|bando_data_access::queue_dispatch_mode(q)!=Some(mode)){continue}
        let Some(ship)=find(&state["workflow"]["shipments"],text(q,"shipmentId")) else {continue};
        let Some(order)=find(&state["orders"],text(ship,"orderId")) else {continue};
        let Some(original)=find(&order["recipients"],text(ship,"recipientId")) else {continue};
        let recipient=q.get("snapshot").and_then(|s|s.get("recipient"))
            .filter(|value|value.is_object()).unwrap_or(original);
        if recipient["quickDelivery"]==true || original["quickDelivery"]==true{continue;}
        let client=rows(&reads["shipments"]).iter()
            .find(|r|text(r,"shipmentId")==text(ship,"id"))
            .and_then(|r|r.get("client")).cloned().unwrap_or(Value::Null);
        let entry=QueueRow{
            queue:q.clone(),shipment:ship.clone(),order:order.clone(),
            recipient:recipient.clone(),client,legacy:false
        };
        if format!("{} {} {}",entry.customer(),entry.recipient_summary(),
            text(&order,"raw")).to_lowercase().contains(&query){
            result.push(entry);
        }
    }
    if origin=="FACTORY"&&mode!=Some("DIRECT"){
        for old in rows(&state["queue"]){
            let Some(id)=old.as_str() else {continue};
            if rows(&state["workflow"]["queue"]).iter().any(|q|
                find(&state["workflow"]["shipments"],text(q,"shipmentId"))
                    .is_some_and(|ship|text(ship,"orderId")==id)){continue}
            let Some(order)=find(&state["orders"],id) else{continue};
            let customer=if text(order,"orderType")=="RETAIL"{crate::gateway::rules::retail_order_display_name(order)}else{text(&order["clientSnapshot"],"name")};
            if !format!("{} {}",customer,text(order,"raw")).to_lowercase().contains(&query){
                continue
            }
            result.push(QueueRow{
                queue:json!({"id":id}),order:order.clone(),
                shipment:Value::Null,
                recipient:json!({"name":rows(&order["recipients"]).iter()
                    .map(|r|text(r,"name")).collect::<Vec<_>>().join(", ")}),
                client:order["clientSnapshot"].clone(),legacy:true
            });
        }
    }
    result
}
/// Never reconstruct exported products from today's editable order fields:
/// the XLSX ledger stores the exact frozen recipient snapshot for each row.
#[derive(Clone)]
struct HistoryRow{
    export:Value,
    clients:String,
    products:String,
}
/// The Excel archive opens on the current Seoul calendar day, with an
/// inclusive start/end range. "전체 날짜" can still clear both values.
fn default_export_date_range(today:NaiveDate)->(String,String){
    let day=today.format("%Y-%m-%d").to_string();
    (day.clone(),day)
}
fn export_day(raw:&str)->String{
    if let Ok(dt)=DateTime::parse_from_rfc3339(raw){
        return dt.with_timezone(&FixedOffset::east_opt(9*3600).unwrap())
            .format("%Y-%m-%d").to_string();
    }
    raw.get(..10).filter(|day|
        NaiveDate::parse_from_str(day,"%Y-%m-%d").is_ok()
    ).unwrap_or("").to_owned()
}
fn apply_valid_export_date_range(
    from:&mut String,to:&mut String,from_input:&str,to_input:&str
)->bool {
    if order_history_manager::date_range_error(from_input,to_input).is_some(){
        return false;
    }
    let changed=from.as_str()!=from_input||to.as_str()!=to_input;
    if changed{
        *from=from_input.to_owned();
        *to=to_input.to_owned();
    }
    changed
}
fn export_date_matches(raw:&str,from:&str,to:&str)->bool{
    if from.is_empty()&&to.is_empty(){return true;}
    let day=export_day(raw);
    !day.is_empty()&&(from.is_empty()||day.as_str()>=from)
        &&(to.is_empty()||day.as_str()<=to)
}
fn history_projection(state:&Value,export:&Value)->HistoryRow{
    let mut clients=Vec::<String>::new();
    for order_id in rows(&export["orderIds"]).iter().filter_map(Value::as_str){
        let Some(order)=find(&state["orders"],order_id) else{continue};
        let snapshot=&order["confirmationSnapshot"]["client"];
        let client=if snapshot.is_object(){snapshot}
            else{&order["clientSnapshot"]};
        let name=if text(order,"orderType")=="RETAIL"{
            crate::gateway::rules::retail_order_display_name(order)
        }else if !text(client,"displayName").is_empty(){
            text(client,"displayName")
        }else{text(client,"name")};
        if !name.is_empty() && !clients.iter().any(|x|x==name){
            clients.push(name.to_owned());
        }
    }
    // Old ledger records may not have orderIds. Do not invent a party name.
    let clients=if clients.is_empty(){"거래처 기록 없음".to_owned()}
        else{clients.join(" / ")};
    let mut product_lines=Vec::new();
    for queued in rows(&export["snapshots"]){
        for item in rows(&queued["snapshot"]["recipient"]["items"]){
            let name=text(item,"name").trim();
            if name.is_empty(){continue;}
            let qty=item["quantity"].as_i64().map(|v|v.to_string())
                .unwrap_or_else(||"수량 미확인".to_owned());
            product_lines.push(format!("◆ {name} × {qty}"));
        }
    }
    let products=if product_lines.is_empty(){
        "출력 당시 상품 기록 없음".to_owned()
    }else{product_lines.join("  ")};
    HistoryRow{export:export.clone(),clients,products}
}
fn export_history(
    state:&Value,query:&str,from:&str,to:&str
)->Vec<HistoryRow>{
    let query=query.trim().to_lowercase();
    let mut result=rows(&state["exports"]).iter()
        .filter(|e|export_date_matches(text(e,"at"),from,to))
        .map(|e|history_projection(state,e))
        .filter(|e|{
            let haystack=format!("{} {} {}",text(&e.export,"filename"),
                e.clients,e.products).to_lowercase();
            haystack.contains(&query)
        }).collect::<Vec<_>>();
    result.reverse();
    result
}
fn cmp_queues(a:&QueueRow,b:&QueueRow,column:usize)->std::cmp::Ordering{
    match column{
        1=>a.customer().cmp(&b.customer()),
        2=>a.recipient_summary().cmp(&b.recipient_summary()),
        3=>a.queue["snapshot"]["total"].as_i64()
            .cmp(&b.queue["snapshot"]["total"].as_i64()),
        _=>std::cmp::Ordering::Equal
    }
}
fn cmp_history(a:&HistoryRow,b:&HistoryRow,column:usize)->std::cmp::Ordering{
    match column{
        0=>text(&a.export,"at").cmp(text(&b.export,"at")),
        1=>a.clients.cmp(&b.clients),
        2=>a.products.cmp(&b.products),
        _=>std::cmp::Ordering::Equal
    }
}
fn sort_queue(lines:&mut [QueueRow],sort:Option<Sort>){
    if let Some(sort)=sort{
        lines.sort_by(|a,b|{
            let cmp=cmp_queues(a,b,sort.column);
            if sort.direction==Direction::Down{cmp.reverse()}else{cmp}
        });
    }
}
fn sort_history(lines:&mut [HistoryRow],sort:Option<Sort>){
    if let Some(sort)=sort{
        lines.sort_by(|a,b|{
            let cmp=cmp_history(a,b,sort.column);
            if sort.direction==Direction::Down{cmp.reverse()}else{cmp}
        });
    }
}

/// Each Excel tab shows one table at a time. Loading and empty-state text
/// belongs to the scrollable table BODY, not the search-to-header transition.
/// Queue management is an independent modal and never changes table height.
#[derive(Clone,Copy)]
enum ExcelTableHeightPolicy {
    FillCard { card_min_height:f32 },
}

/// D-type current table state, deliberately distinct from A/B/C action notices.
/// A failed load is reported through FloatingNotice, never as "0 results".
fn table_state_message(
    tab:Tab, query:&str, count:usize, loading:bool, failed:bool,
)->Option<&'static str>{
    if count>0 {return None;}
    if loading {return Some("Excel 자료를 확인 중입니다.");}
    if failed {return None;}
    match tab {
        Tab::History => Some(if query.is_empty(){
            "Excel 작성 이력이 없습니다."
        }else{"검색 조건에 맞는 Excel 작성 이력이 없습니다."}),
        Tab::Factory | Tab::Store => Some(if query.is_empty(){
            "발송 대기 건이 없습니다."
        }else{"검색 조건에 맞는 발송 대기 건이 없습니다."}),
    }
}
/// Pure visible-body geometry. Scrollbar allocation is excluded on the right,
/// and all painting clips to the card rather than creating layout rows.
fn table_state_body_rect(body:Rect,clip:Rect)->Option<Rect>{
    let visible=body.intersect(clip);
    if visible.width()>0.0&&visible.height()>0.0 {Some(visible)}
    else{None}
}

fn table<const N:usize>(
    ui:&mut Ui,id:&str,titles:[&str;N],base:[f32;N],
    align:[Align2;N],stretch:usize,rows:usize,
    ready:bool,scroll_keys:&dyn Fn(usize)->Option<egui::Id>,
    height_policy:ExcelTableHeightPolicy,
    sort:&mut Option<Sort>,sort_enabled:[bool;N],
    header_selection:Option<(bool,bool)>,
    empty_message:Option<&str>,
    mut render:impl FnMut(&mut Ui,[Rect;N],usize)
)->Option<bool>{
    let old_gap=ui.spacing().item_spacing.y;
    crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::ExplicitVertical);
    let minimum=base.iter().sum::<f32>()+(N-1) as f32*GAP;
    // The toolbar and 36pt header always share the two-master 16+1+4
    // transition. No status or error line may change their coordinates.
    crate::table::show(ui,crate::table::Header::Sticky(minimum),|ui,layout|{
    let width=layout.table_width;
    let widths=theme::management_single_stretch_columns(base,width,GAP,stretch);
    let header=layout.header_rect;
    let header_content=layout.header_content_rect;
    let scroll_max_height=match height_policy {
        ExcelTableHeightPolicy::FillCard{card_min_height}=>
            crate::scrollbar::management_single_list_scroll_height(
                ui,card_min_height,0.0
            ),
    };
    // No 36pt empty-state footer: the caption is painted inside the body.
    let mut left=None;
    let output=crate::table::fixed_rows_snapshot(
                ui,crate::table::Viewport{width:width,height:scroll_max_height},
                id,HEIGHT,rows,ready,Some(scroll_keys),
                |body,range|{
            let first=range.start;
            let origin=body.max_rect().min;
            for index in range{
                let r=crate::table::fixed_row_rect(origin,index,first,width,HEIGHT);
                #[cfg(test)]
                crate::ui_test_support::record("data row",r);
                left.get_or_insert(r.left());
                crate::table::fixed_row(body,(id,index),r,index,&widths,GAP,crate::table::RowTone::Alternating,|row,cols|{
                        render(row,cols,index);
                    
                });
            }
        });
    crate::table::restore_management_table_spacing(ui,old_gap);
    let left=left.unwrap_or(header.left()-output.state.offset.x);
    let heads=crate::table::management_table_cells(egui::pos2(left,header.top()),&widths,HEADER,GAP);
    let (header_text_rect,_)=crate::table::header_columns(ui,header,header_content,&heads,GAP,|ui,header_text_rect|{
    let mut clicked=None;
    for (i,title) in titles.iter().enumerate(){
        let h=heads[i];
        let title=if i==0&&header_selection.is_some(){""}else{title};
        let label=typography::management_table_header_galley(ui,title);
        let arrow=if sort_enabled[i]{
            let (glyph,color)=match (*sort).filter(|s|s.column==i)
                .map(|s|s.direction){
                Some(Direction::Up)=>("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                Some(Direction::Down)=>("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                None=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal))
            };
            Some((typography::management_table_header_galley(ui,glyph),color))
        }else{None};
        let alignment=crate::table::heading_alignment(align[i],theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,theme::SPACE_8);
        crate::table::heading(ui,h,header_text_rect,h.intersect(header_text_rect),alignment,label,arrow);
        if sort_enabled[i]{
            let hit=h.intersect(header_text_rect);
            if hit.width()>0.0&&hit.height()>0.0{
                if crate::table::sort_clicked(ui,hit,(id,"sort",i)){
                    clicked=Some(Sort::next(*sort,i));
                }
            }
        }
    }
    if let Some(next)=clicked{*sort=next;}
    // Paint the very same column separators as the data rows.
    
    
                ()
            });
    
    if let Some((all,enabled))=header_selection{
        let mut checked=all;
        if crate::checkbox::management_table_checkbox(
            ui,heads[0],header_text_rect,&mut checked,enabled,
            (id,"select-all")
        ).changed(){
            return (output.geometry,Some(checked));
        }
    }
    if let Some(message)=empty_message.filter(|_|rows==0){
        // D-type status lives in the visible body without reserving even 1pt.
        // Center inside the DATA viewport (scrollbar gutter excluded), like
        // Order History, and clip to the actual master card.
        if let Some(visible)=table_state_body_rect(
            output.geometry.data_rect(layout),ui.clip_rect()
        ){
            crate::status_notice::management_body_state_overlay(ui,visible,Some(message));
        }
    }

            (output.geometry,None)
        })
}
#[derive(Default)]
struct Snapshot{state:Value,shipments:Value}
pub struct ExcelManager{
    gateway:Arc<dyn BandoGateway>,
    refresh_job:crate::screen_refresh::ReadRefresh<Snapshot>,
    result:Option<Snapshot>,
    queue_cache:crate::screen_refresh::ViewProjectionCache<(Tab,String,String,Option<Sort>),(Vec<QueueRow>,BTreeSet<String>)>,
    history_cache:crate::screen_refresh::ViewProjectionCache<(String,String,String,Option<Sort>),Vec<HistoryRow>>,
    operation:Option<Receiver<Result<Value,String>>>,
    operation_name:Option<String>,
    error:Option<String>,
    notice:Option<String>,
    tab:Tab,
    queue_origin:String,
    tab_snapshots:crate::view_state::NavigationSnapshots<3>,
    tab_filters:[(String,Option<Sort>,BTreeSet<String>);3],
    query:String,
    selected:BTreeSet<String>,
    sort_queue:Option<Sort>,
    sort_history:Option<Sort>,
    export_from:String,
    export_to:String,
    export_from_input:String,
    export_to_input:String,
    export_from_month:NaiveDate,
    export_to_month:NaiveDate,
    managed_order:Option<String>,
    direct_draft:Option<(String,String,String)>,
    confirm_delete:bool,
    restored_order:Option<crate::workflow_board_ui::Selection>,
    management_changed:bool,
    reply_refresh_pending:bool,
}
impl ExcelManager{
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:egui::Context)->Self{
        let today=Utc::now().with_timezone(
            &FixedOffset::east_opt(9*3600).expect("Seoul offset")
        ).date_naive();
        let (export_from,export_to)=default_export_date_range(today);
        let mut manager=Self{
            gateway,refresh_job:Default::default(),result:None,queue_cache:Default::default(),history_cache:Default::default(),operation:None,operation_name:None,
            error:None,notice:None,tab:Tab::Factory,queue_origin:String::new(),
            tab_snapshots:crate::view_state::NavigationSnapshots::new(0),tab_filters:Default::default(),
            query:String::new(),selected:BTreeSet::new(),
            sort_queue:None,sort_history:None,
            export_from:export_from.clone(),export_to:export_to.clone(),
            export_from_input:export_from,export_to_input:export_to,
            export_from_month:crate::navigation::calendar_month_start(today),
            export_to_month:crate::navigation::calendar_month_start(today),
            managed_order:None,direct_draft:None,confirm_delete:false,restored_order:None,management_changed:false,
            reply_refresh_pending:false,
        };
        manager.refresh(ctx);manager
    }
    pub(crate) fn suspend_navigation(&mut self,now:std::time::Instant){self.tab_snapshots.suspend(now);}
    fn selected_origin(&self)->&str{
        if self.queue_origin.is_empty()&&self.result.is_none(){self.tab.origin()}else{&self.queue_origin}
    }
    fn sync_tab_navigation(&mut self){
        let next=self.tab as usize;
        let previous=self.tab_snapshots.active();
        if next!=previous{
            let mut current=(std::mem::take(&mut self.query),self.sort_queue.take(),std::mem::take(&mut self.selected));
            crate::view_state::exchange_tab(&mut self.tab_filters,&mut current,previous,next);
            (self.query,self.sort_queue,self.selected)=current;
            // Preserve the restored selection when the preferred origin is
            // still valid. The visible choices reconcile a changed mode below.
            self.queue_origin=self.tab.origin().to_owned();
            // An actual-freight edit panel is not a read-only navigation snapshot.
            self.managed_order=None;self.confirm_delete=false;
        }
        if !self.tab_snapshots.visit(next,std::time::Instant::now()){return;}
        self.queue_origin.clear();
        self.query.clear();self.sort_queue=None;self.selected.clear();self.managed_order=None;self.confirm_delete=false;
        if self.tab==Tab::History{
            let today=Utc::now().with_timezone(&FixedOffset::east_opt(9*3600).expect("Seoul offset")).date_naive();
            let (from,to)=default_export_date_range(today);
            self.export_from=from.clone();self.export_to=to.clone();
            self.export_from_input=from;self.export_to_input=to;
            self.export_from_month=crate::navigation::calendar_month_start(today);
            self.export_to_month=self.export_from_month;self.sort_history=None;
        }
    }
    pub(crate) fn reset_navigation(&mut self){
        if self.operation.is_some(){return;}
        // Unsaved freight inputs are not a navigation snapshot.
        let today=Utc::now().with_timezone(&FixedOffset::east_opt(9*3600).expect("Seoul offset")).date_naive();
        let (from,to)=default_export_date_range(today);
        self.queue_origin.clear();
        self.tab=Tab::Factory;self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);self.tab_filters=Default::default();
        self.query.clear();self.selected.clear();self.sort_queue=None;self.sort_history=None;
        self.managed_order=None;self.confirm_delete=false;
        self.export_from=from.clone();self.export_to=to.clone();
        self.export_from_input=from;self.export_to_input=to;
        self.export_from_month=crate::navigation::calendar_month_start(today);
        self.export_to_month=self.export_from_month;
    }
    pub(crate) fn open_history_management(&mut self,id:String,ctx:egui::Context){
        if self.operation.is_some(){return;}
        self.managed_order=Some(id);self.direct_draft=None;self.confirm_delete=false;self.error=None;
        self.refresh(ctx);
    }
    pub(crate) fn take_management_changed(&mut self)->bool{std::mem::take(&mut self.management_changed)}
    pub(crate) fn take_restored_order(&mut self)->Option<crate::workflow_board_ui::Selection>{
        self.restored_order.take()
    }
    pub fn request_reply_refresh(&mut self){self.reply_refresh_pending=true;}
    pub fn refresh(&mut self,ctx:egui::Context){
        if self.operation.is_some(){return}
        // Any read started after the notification satisfies the pending
        // inbox refresh, including the existing page-entry read.
        self.reply_refresh_pending=false;
        self.error=None;
        let gateway=Arc::clone(&self.gateway);
        self.refresh_job.submit_required(ctx,move||{
            let state=gateway.load_business_state()?;
            let shipments=gateway.execute(ReadOperation::ReadShipments,json!({"state":&state}))?;
            Ok(Snapshot{state,shipments})
        });
    }
    pub fn poll(&mut self,ctx:&egui::Context){
        match self.refresh_job.poll(){
            Some(Ok(value))=>{
                self.refresh_job.publish(&mut self.result,value);
                self.queue_cache.invalidate();self.history_cache.invalidate();
                self.error=None;
            }
            Some(Err(message))=>self.error=Some(message),
            None=>{}
        }
        let write=self.operation.as_ref().map(Receiver::try_recv);
        match write{
            Some(Ok(Ok(result)))=>{
                self.operation=None;
                let operation=self.operation_name.take().unwrap_or_default();
                if operation=="workflow"{
                    let action=text(&result,"action");
                    if action=="restore_queued_order"{
                        if let Some(ship)=find(&result["state"]["workflow"]["shipments"],text(&result,"shipmentId")){
                            self.restored_order=Some(crate::workflow_board_ui::Selection{
                                group_id:text(ship,"groupId").to_owned(),order_id:text(ship,"orderId").to_owned(),
                                shipment_id:text(ship,"id").to_owned()
                            });
                        }
                    }
                    self.managed_order=None;self.direct_draft=None;self.confirm_delete=false;self.management_changed=true;
                    self.notice=Some(match action{
                        "restore_queued_order"=>"접수 화면으로 되돌렸습니다.",
                        "delete_queued_order"|"delete_history_order"=>"주문 및 해당 입금 내역을 삭제했습니다.",
                        "mark_store_sent"=>"직접 발송을 확인했습니다.",
                        "record_direct_dispatch"=>"운송장번호와 발생 운임을 저장했습니다.",
                        "complete_delivery" if find(&result["state"]["workflow"]["shipments"],text(&result,"shipmentId"))
                            .is_some_and(|s|s["fulfillmentSnapshot"].is_object())=>"상품 인계 완료 기록을 저장했습니다.",
                        "complete_delivery"=>"배송 완료 및 운임 검증을 기록했습니다.",
                        "record_actual_freight"=>"발생 운임을 저장했습니다.",
                        _=>"Excel 관리 변경사항을 저장했습니다.",
                    }.into());
                    self.queue_cache.invalidate();self.history_cache.invalidate();
                    self.result=Some(Snapshot{
                        state:result["state"].clone(),
                        shipments:result["shipmentReads"].clone()
                    });
                    self.refresh_job.verified();
                    // The list reconciles only IDs that actually left the queue.
                }else if operation=="export"{
                    let count=result["count"].as_u64().unwrap_or(0);
                    let origin=text(&result,"origin");
                    self.notice=Some(format!(
                        "{} {}건 Excel 저장과 출력 이력을 기록했습니다.",
                        format!("{} 발송",origin_name(&result["state"],origin)),count
                    ));
                    self.selected.clear();
                    if result["folderWarning"]==true{
                        self.notice=Some(
                            "엑셀 파일은 저장했지만 폴더를 열 수 없습니다.\n엑셀 작성 이력에서 파일을 열어 주세요.".into()
                        );
                    }
                    // A committed export must not be reported as failed due to a later read.
                    self.refresh_job.cancel();
                    if result.get("shipmentReads").is_some() && result["state"]["revision"].as_u64().is_some(){
                        self.queue_cache.invalidate();self.history_cache.invalidate();
                    self.result=Some(Snapshot{
                            state:result["state"].clone(),
                            shipments:result["shipmentReads"].clone()
                        });
                        self.refresh_job.verified();
                    }else{
                        self.refresh_job.require();
                        self.reply_refresh_pending=true;
                        // A follow-up read will refresh the list. Do not
                        // replace the completed export with a raw read error.
                        self.error=None;
                    }
                    if result["folderOpened"]==true{
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                }else{
                    self.notice=Some("엑셀 작업을 마쳤습니다.".into());
                }
            },
            Some(Ok(Err(error)))=>{
                self.error=Some(error);self.operation=None;
                self.operation_name=None;
            },
            Some(Err(TryRecvError::Disconnected))=>{
                self.error=Some("엑셀 작업 결과를 확인할 수 없습니다.\n다시 실행하기 전에 처리 내역을 확인해 주세요.".into());
                self.operation=None;self.operation_name=None;
            },
            _=>{}
        }
    }
    fn task(&mut self,action:&str,ctx:egui::Context,
        work:impl FnOnce(Arc<dyn BandoGateway>)->Result<Value,String>+Send+'static){
        if self.operation.is_some()||self.refresh_job.pending()||
            (self.refresh_job.required()&&!matches!(action,"file"|"folder")){return}
        crate::floating_notice::dispatch_pointer(&ctx,"excel.action");
        let (sender,receiver)=mpsc::channel();
        self.operation=Some(receiver);self.operation_name=Some(action.into());
        self.error=None;self.notice=None;
        let gateway=Arc::clone(&self.gateway);
        std::thread::spawn(move||{
            let result=work(gateway);
            let _=sender.send(result);
            ctx.request_repaint();
        });
    }
    fn start_export(&mut self,ctx:egui::Context,origin:String,ids:Vec<String>){
        self.task("export",ctx,move|g|{
            let mut result=g.export_excel(&origin,&ids)?;
            // A failed follow-up read cannot undo a committed file and history.
            match g.execute(ReadOperation::ReadShipments,json!({"state":&result["state"]})){
                Ok(projection)=>result["shipmentReads"]=projection,
                Err(_)=>result["projectionError"]=json!(true),
            }
            // Both origins open the recorded output directory.
            // Keep the app visible if the folder could not be opened.
            let opened=result["exportId"].as_str()
                .is_some_and(|export_id|g.open_excel_folder(Some(export_id),None).is_ok());
            if opened{result["folderOpened"]=json!(true);}
            else{result["folderWarning"]=json!(true);}
            Ok(result)
        });
    }
    fn queue_projection(&mut self)->std::sync::Arc<(Vec<QueueRow>,BTreeSet<String>)>{
        let origin=self.selected_origin().to_owned();
        self.queue_cache.get((self.tab,origin.clone(),self.query.clone(),self.sort_queue),||{
            let mut queued=if self.tab==Tab::History||origin.is_empty(){Vec::new()}
            else if let Some(snapshot)=self.result.as_ref(){
                records(&snapshot.state,&snapshot.shipments,&origin,self.tab.mode(),&self.query)
            }else{Vec::new()};
            sort_queue(&mut queued,self.sort_queue);
            let visible=queued.iter().filter(|r|!r.legacy).map(|r|r.id().to_owned()).collect();
            (queued,visible)
        })
    }
    /// Read-only order summary; each recipient's items are counted once, not
    /// once per factory/store queue row.
    fn management_items(order:&Value)->Vec<(String,i64)>{
        let mut items=BTreeMap::<(String,String,String,String,String),i64>::new();
        for recipient in rows(&order["recipients"]){
            for item in rows(&recipient["items"]){
                let key=(text(item,"name").to_owned(),text(item,"productId").to_owned(),
                    text(item,"variantId").to_owned(),text(item,"color").to_owned(),text(item,"option").to_owned());
                let qty=item["quantity"].as_i64().unwrap_or(0);
                let current=items.entry(key).or_default();
                *current=current.saturating_add(qty);
            }
        }
        items.into_iter().map(|((name,_,_,_,_),qty)|(name,qty)).collect()
    }
    // Match the existing ten-slot account worksheet: placeholders are
    // presentation only, and additional real rows scroll within the table.
    fn management_items_table(ui:&mut Ui,order_key:&str,items:&[(String,i64)])->Rect{
        const VISIBLE_ROWS:usize=10;
        crate::table::registry_table_min_rows(
            ui,("excel-manage-items",order_key),["품목","수량"],
            crate::table::RegistryColumns::balanced_text([160.0,84.0],1),
            VISIBLE_ROWS,items.len(),|_|false,|row,cells,i,_|{
                let (name,qty)=&items[i];
                crate::table::management_data_cell(row,cells[0],name,typography::ManagementTableCellRole::ProductName,
                            Align2::LEFT_CENTER,("excel-table-cell",i),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                crate::table::management_data_cell(row,cells[1],&format!("{qty}개"),typography::ManagementTableCellRole::Text,
                            Align2::RIGHT_CENTER,("excel-table-cell",(i,1)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
            })
    }
    fn start_order_management(&mut self,ctx:&egui::Context,entry:&QueueRow,action:&str){
        let Some(revision)=self.result.as_ref().and_then(|s|s.state["revision"].as_u64())else{return;};
        let action=action.to_owned();
        let shipment=text(&entry.shipment,"id").to_owned();
        let queue=entry.id().to_owned();
        let origin=text(&entry.queue,"origin").to_owned();
        self.task("workflow",ctx.clone(),move|gateway|
            gateway.mutate_excel_workflow(revision,&action,&shipment,&queue,&origin,Value::Null));
    }
    pub(crate) fn show_manage_modal(&mut self,ctx:&egui::Context,work_area:Rect){
        let Some(id)=self.managed_order.clone()else{return;};
        let Some(snapshot)=self.result.as_ref()else{return;};
        let state=&snapshot.state;
        let Some(order)=find(&state["orders"],&id).filter(|o|o["deletedAt"].is_null()||text(o,"deletedAt").is_empty())else{
            crate::view_state::retain_target(&mut self.managed_order,|_|false,!self.refresh_job.required());
            if self.managed_order.is_none(){self.confirm_delete=false;}
            return;
        };
        let order_entries=records(state,&snapshot.shipments,"",None,"").into_iter()
            .filter(|r|r.order_id()==id&&!r.legacy).collect::<Vec<_>>();
        let entry=order_entries.iter().find(|r|bando_data_access::queue_dispatch_mode(&r.queue)==Some("DIRECT"))
            .or_else(||order_entries.first());
        let exported_entries=queue_records(state,&snapshot.shipments,"",None,"",true).into_iter()
            .filter(|r|r.order_id()==id&&!r.legacy&&matches!(text(&r.queue,"status"),"EXPORTED"|"STORE_SENT")).collect::<Vec<_>>();
        let direct_entries=order_entries.iter().chain(exported_entries.iter()).filter(|r|
            text(&r.queue,"status")!="STORE_SENT"&&bando_data_access::queue_dispatch_mode(&r.queue)==Some("DIRECT")).collect::<Vec<_>>();
        let sent_entries=exported_entries.iter().filter(|r|text(&r.queue,"status")=="STORE_SENT"&&
            bando_data_access::queue_dispatch_mode(&r.queue)==Some("DIRECT")&&r.shipment["delivery"].is_null()).collect::<Vec<_>>();
        let customer=entry.map(QueueRow::customer).unwrap_or_else(||{
            if text(order,"orderType")=="RETAIL"{crate::gateway::rules::retail_order_display_name(order).to_owned()}
            else{let name=text(&order["clientSnapshot"],"name");if name.is_empty(){"거래처 확인 필요".into()}else{name.into()}}
        });
        let delivery_summary=management_delivery_summary(state,order);
        let items=Self::management_items(order);
        let busy=self.operation.is_some();
        let writable=!busy&&!self.refresh_job.pending()&&!self.refresh_job.required()&&self.gateway.excel_write_enabled();
        let quick_pending=rows(&state["workflow"]["shipments"]).iter().find(|s|
            text(s,"orderId")==id && s["transferred"]==true && s["legacyArchived"]!=true &&
            s["quickSnapshot"].is_object() && text(s,"quickDriverPhone").is_empty());
        let quick_sent=rows(&state["workflow"]["shipments"]).iter().any(|s|text(s,"orderId")==id && s["legacyArchived"]!=true && !text(s,"quickDriverPhone").is_empty());
        let handover_ships=rows(&state["workflow"]["shipments"]).iter().filter(|s|
            text(s,"orderId")==id&&s["transferred"]==true&&s["legacyArchived"]!=true&&s["fulfillmentSnapshot"].is_object())
            .collect::<Vec<_>>();
        let handover_pending=handover_ships.iter().copied().find(|s|s["delivery"].is_null());
        let handover_done=handover_ships.iter().any(|s|s["delivery"].is_object());
        let (_parcel_writable,restore_writable)=management_permissions(writable,quick_sent||handover_done,entry.is_some(),quick_pending.is_some()||handover_pending.is_some());
        let ship_ids=rows(&state["workflow"]["shipments"]).iter().filter(|s|text(s,"orderId")==id)
            .map(|s|text(s,"id")).collect::<BTreeSet<_>>();
        let has_tracking=rows(&state["workflow"]["shipments"]).iter().any(|s|ship_ids.contains(text(s,"id"))&&
            s["tracking"].as_object().is_some_and(|m|m.values().any(|v|v.as_str().is_some_and(|v|!v.is_empty()))));
        let has_payment=order["paid"]==true||rows(&state["workflow"]["payments"]).iter().any(|p|
            rows(&p["allocations"]).iter().any(|a|ship_ids.contains(text(a,"shipmentId"))))||
            rows(&state["workflow"]["confirmations"]).iter().any(|c|rows(&c["shipmentIds"]).iter().any(|v|v.as_str().is_some_and(|id|ship_ids.contains(id))));
        let has_export= text(order,"status")=="EXPORTED"||rows(&state["workflow"]["queue"]).iter().any(|q|
            ship_ids.contains(text(q,"shipmentId"))&&matches!(text(q,"status"),"EXPORTED"|"STORE_SENT"));
        let retail=text(order,"orderType")=="RETAIL";
        let mut action=None;
        let mut direct_entry=None;
        let mut logistics=None;
        let mut complete=None;
        let mut handover_complete=None;
        let mut handover_cost=None;
        let mut draft=self.direct_draft.clone();
        let mut close=false;
        crate::popup::modal_backdrop(ctx,"excel-order-management-backdrop",false);
        if self.confirm_delete{
            let decision=crate::popup::show_delete_confirmation(
                ctx,work_area,"excel-queued-order-delete","주문 삭제","주문 삭제",
                !busy,writable,crate::popup::DeleteBody::Plain,|ui|{
                    ui.label(typography::dialog_body(&format!("{} / {}",customer,delivery_summary)));
                    ui.label(typography::dialog_body("주문 및 배송 정보가 폐기되며 판매량과 일일 결산에서 제외됩니다."));
                    if has_tracking{ui.label(typography::dialog_body("등록된 운송장 번호가 폐기됩니다."));}
                    if quick_sent{ui.label(typography::dialog_body("등록된 기사 연락처가 폐기됩니다. 퀵 발송 취소는 직접 처리해 주세요."));}
                    if has_payment{ui.label(typography::dialog_body("해당 주문의 입금 내역이 폐기됩니다. 입금액 환불은 직접 처리해 주세요."));}
                    if has_export||has_tracking{
                        ui.label(typography::dialog_body("작성된 발송 및 취합 Excel에서 해당 주문 행을 삭제합니다."));
                        ui.label(typography::dialog_body("열려 있거나 변경된 파일은 정리가 지연될 수 있습니다. 택배 발송 취소는 직접 처리해 주세요."));
                    }
                    ui.label(typography::dialog_body("삭제한 주문은 복구할 수 없습니다."));
                });
            if decision==crate::popup::ConfirmDecision::Cancel{self.confirm_delete=false;self.error=None;}
            if decision==crate::popup::ConfirmDecision::Confirm{action=Some("delete_history_order");}
        }else{
            let mut request_delete=false;
            let width=crate::popup::modal_bounded_content_width(work_area.width(),560.0);
            if crate::popup::modal_window(ctx,"주문 상세","excel-order-management",work_area)
                .default_width(width).min_width(width).max_width(width).show(ctx,|ui|{
                    crate::popup::modal_flow_workspace(ui,|workspace|{
                        close=workspace.header("주문 상세","닫기",!busy);
                        workspace.body_region(|ui|crate::ui_layout::fixed_result_viewport(ui,"excel-order-management-body",
                            crate::popup::modal_editor_body_max_height(work_area.height()),|ui|{
                            ui.horizontal(|summary|{
                                summary.label(typography::section_heading(&customer));
                                summary.with_layout(egui::Layout::right_to_left(Align::Center),|right|{
                                    right.label(typography::dialog_body(&delivery_summary));
                                });
                            });
                            crate::ui_primitives::section_divider(ui);
                            Self::management_items_table(ui,&id,&items);
                            // The registry table has not reserved a trailing form gap.
                            let _=crate::ui_primitives::section_divider_with_top_gap(
                                ui,theme::SECTION_DIVIDER_GAP
                            );
                            if entry.is_none()&&quick_pending.is_none()&&handover_pending.is_none(){ui.label(typography::dialog_body("현재 주문 상태에서는 접수 화면으로 되돌릴 수 없습니다."));}
                            let width=ui.available_width();
                            for ship in &handover_ships{
                                let sid=text(ship,"id");
                                let name=find(&order["recipients"],text(ship,"recipientId")).map(|r|text(r,"name")).unwrap_or("");
                                let method=text(&ship["fulfillmentSnapshot"],"method");
                                let label=bando_data_access::native_rules::sales_channel_policy::fulfillment_label(method).unwrap_or("상품 인계");
                                if let Some(modes)=ship["fulfillmentSnapshot"]["dispatchModes"].as_object(){
                                    for (origin,mode) in modes{
                                        let key=format!("handover:{sid}:{origin}");
                                        let actual=ship["actualFreight"][origin].as_i64();
                                        ui.push_id(&key,|ui|{
                                            if mode=="REQUEST"&&ship["delivery"].is_null(){
                                                let request=rows(&snapshot.shipments["shipments"]).iter()
                                                    .find(|read|text(read,"shipmentId")==sid)
                                                    .and_then(|read|read["handoverRequests"][origin].as_str());
                                                if crate::button::action_with_min_width(ui,&format!("{} 출고 요청 복사",origin_name(state,origin)),
                                                    theme::ButtonRole::Standard,request.is_some(),width).clicked(){
                                                    if let Some(request)=request{
                                                        crate::floating_notice::copy_text(ui.ctx(),"clipboard.copy","출고 요청",Ok(request.to_owned()));
                                                    }
                                                }
                                            }
                                            let mode=if mode=="REQUEST"{"출고 요청"}else{"직접 처리"};
                                            let caption=format!("{name} / {} ({mode}) 발생 운임: {}",origin_name(state,origin),
                                                actual.map(crate::display_format::display_won).unwrap_or_else(||"미확인".into()));
                                            if crate::button::action_with_min_width(ui,&caption,theme::ButtonRole::Standard,writable,width).clicked(){
                                                draft=Some((key.clone(),String::new(),actual.map(|n|n.to_string()).unwrap_or_default()));
                                            }
                                            if let Some((_,_,actual))=draft.as_mut().filter(|(k,_,_)|k==&key){
                                                ui.label(typography::caption("발생 운임 (원)"));
                                                crate::input::compact_text_field(ui,actual,width,writable);
                                                let value=actual.trim().parse::<i64>().ok().filter(|v|*v>=0);
                                                if crate::button::action_with_min_width(ui,"발생 운임 저장",theme::ButtonRole::Primary,writable&&value.is_some(),width).clicked(){
                                                    handover_cost=Some((sid.to_owned(),origin.clone(),json!(value)));
                                                }
                                            }
                                        });
                                    }
                                }
                                if ship["delivery"].is_null(){
                                    ui.push_id(("handover-complete",sid),|ui|{
                                        if crate::button::action_with_min_width(ui,&format!("{name} / {label} 인계 완료 확인"),
                                            theme::ButtonRole::Standard,writable,width).clicked(){handover_complete=Some(sid.to_owned());}
                                    });
                                }else{ui.label(typography::caption(&format!("{name} / {label} 인계 완료")));}
                            }
                            for direct in &direct_entries{
                                let origin=text(&direct.queue,"origin");
                                let label=if origin=="STORE"&&direct_entries.len()==1{"매장 발송 확인".to_owned()}
                                    else{format!("{} / {} 발송 확인",origin_name(state,origin),text(&direct.recipient,"name"))};
                                ui.push_id(("direct-dispatch",direct.id()),|ui|{
                                    if crate::button::action_with_min_width(ui,&label,
                                        theme::ButtonRole::Standard,writable&&!quick_sent,width).clicked(){
                                        direct_entry=Some(*direct);
                                    }
                                });
                            }
                            for sent in &sent_entries{
                                let origin=text(&sent.queue,"origin");
                                let tracking=text(&sent.shipment["tracking"],origin);
                                let label=format!("{} / {} 송장 및 운임 입력",origin_name(state,origin),text(&sent.recipient,"name"));
                                ui.push_id(("direct-logistics",sent.id()),|ui|{
                                    if crate::button::action_with_min_width(ui,&label,theme::ButtonRole::Standard,writable,width).clicked(){
                                        let actual=rows(&snapshot.shipments["shipments"]).iter()
                                            .find(|read|text(read,"shipmentId")==text(&sent.shipment,"id"))
                                            .and_then(|read|crate::gateway::rules::manual_amount(&read["actualFreight"][origin]).ok().flatten());
                                        draft=Some((sent.id().to_owned(),tracking.to_owned(),actual.map(|n|n.to_string()).unwrap_or_default()));
                                    }
                                    if let Some((key,number,actual))=draft.as_mut().filter(|(key,_,_)|key==sent.id()){
                                        ui.label(typography::caption("운송장번호"));
                                        crate::input::compact_text_field(ui,number,width,writable&&tracking.is_empty());
                                        ui.label(typography::caption("발생 운임 (원)"));
                                        crate::input::compact_text_field(ui,actual,width,writable);
                                        let value=actual.trim().parse::<i64>().ok().filter(|v|*v>=0);
                                        if crate::button::action_with_min_width(ui,"송장 및 운임 저장",theme::ButtonRole::Primary,
                                            writable&&!number.trim().is_empty()&&value.is_some(),width).clicked(){
                                            logistics=Some((key.clone(),text(&sent.shipment,"id").to_owned(),origin.to_owned(),
                                                json!({"tracking":number,"actual":value})));
                                        }
                                    }
                                });
                            }
                            for ship in rows(&state["workflow"]["shipments"]).iter().filter(|s|
                                text(s,"orderId")==id&&s["transferred"]==true&&s["legacyArchived"]!=true&&
                                s["delivery"].is_null()&&s["quickSnapshot"].is_null()){
                                let sid=text(ship,"id");
                                let entries=rows(&state["workflow"]["queue"]).iter().filter(|q|
                                    text(q,"shipmentId")==sid&&text(q,"status")!="CANCELLED").collect::<Vec<_>>();
                                // External parcel requests use the Excel reply flow, not manual confirmation here.
                                if entries.is_empty()||entries.iter().any(|q| bando_data_access::queue_dispatch_mode(q)!=Some("DIRECT")){continue;}
                                let shipment_read=rows(&snapshot.shipments["shipments"]).iter()
                                    .find(|read|text(read,"shipmentId")==sid);
                                let ready=shipment_read.is_some_and(|read|entries.iter().all(|q|{
                                    let origin=text(q,"origin");
                                    let actual=crate::gateway::rules::manual_amount(&read["actualFreight"][origin]);
                                    let sent=match bando_data_access::queue_dispatch_mode(q){
                                        Some("DIRECT")=>text(q,"status")=="STORE_SENT",
                                        _=>false,
                                    };
                                    sent&&bando_data_access::native_rules::valid_tracking(text(&ship["tracking"],origin))
                                        &&matches!(actual,Ok(Some(_)))
                                }));
                                let name=find(&order["recipients"],text(ship,"recipientId")).map(|r|text(r,"name")).unwrap_or("");
                                ui.push_id(("complete-delivery",sid),|ui|{
                                    if crate::button::action_with_min_width(ui,&format!("{name} 배송 완료 / 운임 검증"),theme::ButtonRole::Standard,
                                        writable&&ready,width).clicked(){complete=Some(sid.to_owned());}
                                });
                            }
                        }));
                        workspace.footer(
                            |left|{
                                if crate::button::action(left,"주문 삭제",theme::ButtonRole::Danger,writable).clicked(){
                                    request_delete=true;
                                }
                            },
                            |right|{
                                if crate::button::action(right,"접수 화면으로 되돌리기",
                                    theme::ButtonRole::Standard,restore_writable&&(!retail ||
                                        order["directShipmentVersion"].as_i64()==Some(1))).clicked(){
                                    action=Some("restore_queued_order");
                                }
                            }
                        );
                    });
                }).is_some(){
                crate::popup::modal_foreground_for_window(ctx,"excel-order-management");
            }
            if request_delete{self.confirm_delete=true;self.error=None;}
        }
        self.direct_draft=if close{None}else{draft};
        if close{self.managed_order=None;self.confirm_delete=false;}
        if let Some((queue,shipment,origin,value))=logistics{
            if let Some(revision)=state["revision"].as_u64(){
                self.task("workflow",ctx.clone(),move|gateway|gateway.mutate_excel_workflow(
                    revision,"record_direct_dispatch",&shipment,&queue,&origin,value));
            }
        }else if let Some((shipment,origin,value))=handover_cost{
            if let Some(revision)=state["revision"].as_u64(){
                self.task("workflow",ctx.clone(),move|gateway|gateway.mutate_excel_workflow(
                    revision,"record_actual_freight",&shipment,"",&origin,value));
            }
        }else if let Some(shipment)=handover_complete{
            if let Some(revision)=state["revision"].as_u64(){
                self.task("workflow",ctx.clone(),move|gateway|gateway.mutate_excel_workflow(
                    revision,"complete_delivery",&shipment,"","",json!({"handoverConfirmed":true})));
            }
        }else if let Some(shipment)=complete{
            if let Some(revision)=state["revision"].as_u64(){
                self.task("workflow",ctx.clone(),move|gateway|gateway.mutate_excel_workflow(
                    revision,"complete_delivery",&shipment,"","",Value::Null));
            }
        }else if action==Some("delete_history_order"){
            if let Some(revision)=self.result.as_ref().and_then(|s|s.state["revision"].as_u64()){
                self.task("workflow",ctx.clone(),move|gateway|
                    gateway.mutate_excel_workflow(revision,"delete_history_order","","","",json!({"orderId":id})));
            }
        }else if let Some(direct)=direct_entry{self.start_order_management(ctx,direct,"mark_store_sent");}
        else if let (Some(action),Some(entry))=(action,entry){self.start_order_management(ctx,entry,action);}
        else if action==Some("restore_queued_order"){
            if let (Some(ship),Some(revision))=(quick_pending.or(handover_pending),state["revision"].as_u64()){
                let shipment=text(ship,"id").to_owned();
                self.task("workflow",ctx.clone(),move|gateway|gateway.mutate_excel_workflow(revision,"restore_queued_order",&shipment,"","",Value::Null));
            }
        }
        crate::floating_notice::sync(ctx,"excel.error","excel.action",crate::floating_notice::Tone::Error,self.error.as_deref());
    }
    pub fn show_page(&mut self,ui:&mut Ui){
        // Also consume worker results when this page is hosted independently.
        self.poll(ui.ctx());
        let page_origin_y=ui.cursor().top();
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        if self.reply_refresh_pending&&self.operation.is_none()&&!self.refresh_job.pending(){
            self.refresh(ui.ctx().clone());
        }
        crate::floating_notice::sync(
            ui.ctx(),"excel.result","excel.action",
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"excel.error","excel.action",
            crate::floating_notice::Tone::Error,self.error.as_deref()
        );
        let busy=self.operation.is_some()||self.refresh_job.pending();
        let writable_snapshot=!busy&&!self.refresh_job.required();
        let registry_state=self.result.as_ref().map(|r|&r.state).unwrap_or(&Value::Null);
        let request_origins=queue_origins(registry_state,Tab::Factory);
        let direct_origins=queue_origins(registry_state,Tab::Store);
        let has_requests=request_origins.len()!=1||request_origins[0].0!="FACTORY"||request_origins[0].1!="공장";
        let has_direct=direct_origins.len()!=1||direct_origins[0].0!="STORE"||direct_origins[0].1!="매장";
        let (next_tab,_,_)=crate::ui_layout::management_page_header(ui,"엑셀 관리",&[
            (if has_requests{"출고 요청 대기"}else{"공장 엑셀 대기"},self.tab==Tab::Factory,!busy),
            (if has_direct{"직접 출고 대기"}else{"매장 발송 대기"},self.tab==Tab::Store,!busy),
            ("엑셀 작성 이력",self.tab==Tab::History,!busy),
        ],|title|settings_help::icon(title,"발송 Excel 관리"));
        if let Some(next)=next_tab{
            let selected=Tab::ALL[next];
            if selected!=self.tab{
                self.tab=selected;
            }
        }
        self.sync_tab_navigation();
        if self.tab!=Tab::History{
            let choices=queue_origins(self.result.as_ref().map(|r|&r.state).unwrap_or(&Value::Null),self.tab);
            let mut selected=self.selected_origin().to_owned();
            if !choices.iter().any(|(id,_)|id==&selected){
                selected=choices.first().map(|(id,_)|id.clone()).unwrap_or_default();
            }
            if choices.len()>1||choices.first().is_some_and(|(id,label)|
                id!=self.tab.origin()||label!=if self.tab==Tab::Factory{"공장"}else{"매장"}){
                let caption=choices.iter().find(|(id,_)|id==&selected)
                    .map(|(_,label)|label.clone()).unwrap_or_default();
                crate::ui_layout::management_top_content(ui,|top|{
                    top.push_id("excel-dispatch-location",|top|{
                        crate::dropdown::management_dropdown(top,&caption[..],theme::MANAGEMENT_SEARCH_MIN_WIDTH,!busy,|menu|{
                            for (id,label) in &choices{
                                crate::dropdown::management_dropdown_option(menu,&mut selected,id.clone(),label);
                            }
                        });
                    });
                });
                ui.add_space(theme::MANAGEMENT_AUXILIARY_BODY_GAP);
            }
            if selected!=self.selected_origin(){
                self.selected.clear();
                self.managed_order=None;self.confirm_delete=false;
            }
            self.queue_origin=selected;
        }
        let origin=self.selected_origin().to_owned();
        ui.push_id(("excel-navigation",self.tab as usize,self.tab_snapshots.epoch(self.tab as usize),&origin),|ui|{
        let mut exported=None;
        let mut open_file=None;
        let mut open_daily=false;
        let mut copy_path=None;
        // Resolve the currently selectable queue BEFORE allocating the fixed
        // toolbar: its right-hand action caption and enabled state must use
        // the same visible selection as the table below.
        let mut queued=self.queue_projection();
        if self.tab!=Tab::History{
            let verified=self.result.is_some()&&!self.refresh_job.required();
            crate::view_state::retain_selection(&mut self.selected,&queued.1,verified);
        }
        crate::card::align_management_primary_card(ui,page_origin_y);
        // Exact same 16pt interior inset and frame as the approved master.
        let card_min_height=crate::card::management_master_table_card_min_inner_height(ui);
        crate::card::measured_management_master_card(ui,|section|{
            crate::card::fill_management_primary_card(section,card_min_height);
            // Allocate a true 36pt master toolbar. Search and trailing
            // actions use the SAME 16pt card interior width as the header.
            crate::table::management_table_container_style(section);
            let toolbar_width=section.available_width().max(1.0);
            let has_actions=self.tab!=Tab::History;
            let history_tab=self.tab==Tab::History;
            let history_range_width=crate::navigation::excel_export_date_controls_width(section);
            let history_one_row=history_tab&&toolbar_width>=
                theme::MANAGEMENT_SEARCH_MIN_WIDTH+theme::SPACE_12
                    +history_range_width;
            let history_compact=history_tab&&toolbar_width<history_range_width;
            let stacked=has_actions&&toolbar_width
                <theme::MANAGEMENT_SEARCH_MIN_WIDTH+theme::SPACE_12
                    +theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH;
            let toolbar_height=if history_tab{
                if history_one_row{theme::INPUT_HEIGHT}else{
                    theme::INPUT_HEIGHT+theme::SPACE_8+
                        if history_compact{
                            theme::INPUT_HEIGHT*2.0+theme::SPACE_8
                        }else{theme::INPUT_HEIGHT}
                }
            }else if stacked{
                theme::INPUT_HEIGHT*2.0+theme::SPACE_8
            }else{theme::INPUT_HEIGHT};
            let (toolbar_rect,_)=section.shared_allocate_exact_size(
                Vec2::new(toolbar_width,toolbar_height),Sense::hover()
            );
            let search_width=if history_tab{
                // The Order History reference uses a fixed 280pt search
                // control even when the date group wraps onto a new row.
                theme::MANAGEMENT_SEARCH_MIN_WIDTH.min(toolbar_width)
            }else if stacked{
                toolbar_width
            }else{
                (toolbar_width-theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH
                    -theme::SPACE_12).max(1.0)
            };
            let search_rect=Rect::from_min_size(
                toolbar_rect.min,Vec2::new(search_width,theme::INPUT_HEIGHT)
            );
            crate::ui_layout::management_toolbar_slot(section,"excel-master-search",
                search_rect,egui::Layout::left_to_right(Align::Center),true,false,|search|{
                    if crate::input::management_search_field(
                        search,&mut self.query,
                        theme::MANAGEMENT_SEARCH_MIN_WIDTH,
                        if history_tab{
                            "거래처 / 상품명 / 파일 검색"
                        }else{"거래처 / 수취인 / 상품 검색"}
                    ).changed(){
                        self.selected.clear();
                        // Rebuild rows in this SAME frame, so changing the
                        // query cannot leave an out-of-date table beneath
                        // the master toolbar until the next repaint.
                        if self.tab!=Tab::History{
                            queued=self.queue_projection();
                        }
                        search.ctx().request_repaint();
                    }
                }
            );
            if history_tab{
                // Use the exact date/calendar widgets from Order History.
                // The Excel archive has only one date basis: file creation.
                let date_height=if history_compact{
                    theme::INPUT_HEIGHT*2.0+theme::SPACE_8
                }else{theme::INPUT_HEIGHT};
                let dates_rect=crate::ui_layout::management_toolbar_trailing_rect(
                    toolbar_rect,history_range_width.min(toolbar_width),
                    if history_one_row{0.0}else{
                        theme::INPUT_HEIGHT+theme::SPACE_8
                    },date_height
                );
                crate::ui_layout::management_toolbar_slot(section,"excel-export-dates",
                    dates_rect,egui::Layout::left_to_right(Align::Center).with_main_align(Align::Max),
                    false,true,|dates|{
                        if crate::navigation::excel_export_date_controls(
                            dates,&mut self.export_from_input,
                            &mut self.export_to_input,
                            &mut self.export_from_month,&mut self.export_to_month,
                            history_compact
                        ){
                            crate::floating_notice::inherit_origin(dates.ctx(),"history.date","excel.history-dates");
                            apply_valid_export_date_range(
                                &mut self.export_from,&mut self.export_to,
                                &self.export_from_input,&self.export_to_input
                            );
                        }
                    }
                );
                let range_error=order_history_manager::date_range_error(
                    &self.export_from_input,&self.export_to_input
                );
                crate::floating_notice::sync(
                    section.ctx(),"excel.export-dates","excel.history-dates",
                    crate::floating_notice::Tone::Error,range_error
                );
            }else{
                // Closing the archive tab also closes any invalid-date
                // notice; it must not leak into factory/store queue tabs.
                crate::floating_notice::sync(
                    section.ctx(),"excel.export-dates","excel.history-dates",
                    crate::floating_notice::Tone::Error,None
                );
            }
            if has_actions{
                let actions_y=if stacked{
                    theme::INPUT_HEIGHT+theme::SPACE_8
                }else{0.0};
                let actions_rect=crate::ui_layout::management_toolbar_trailing_rect(
                    toolbar_rect,
                    theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH.min(toolbar_width),
                    actions_y,theme::INPUT_HEIGHT
                );
                crate::ui_layout::management_toolbar_slot(section,"excel-master-actions",
                    actions_rect,egui::Layout::right_to_left(Align::Center),true,false,|actions|{
                        if crate::button::action(actions,"폴더 열기",
                            theme::ButtonRole::Standard,!busy&&!origin.is_empty()).clicked(){
                            open_daily=true;
                        }
                        if crate::button::action(actions,
                            &format!("선택 {}건 {} Excel 작성",
                                self.selected.len(),
                                match origin.as_str(){"FACTORY"=>"공장","STORE"=>"매장",_=>"출고"}),
                            theme::ButtonRole::Primary,
                            !self.selected.is_empty()&&writable_snapshot
                                &&self.gateway.excel_write_enabled()
                        ).clicked(){
                            exported=Some(self.selected.iter().cloned()
                                .collect::<Vec<_>>());
                        }
                    }
                );
            }
            // One stable search-to-header transition for loading, empty,
            // populated and error states. Action notices float independently;
            // D-type loading/empty captions are drawn in the BODY below.
            let state=self.result.as_ref().map(|r|&r.state);
            if self.tab==Tab::History{
                let order_list=self.history_cache.get((self.query.clone(),self.export_from.clone(),self.export_to.clone(),self.sort_history),||{
                    let mut history=state.map(|s|{
                        export_history(s,&self.query,&self.export_from,&self.export_to)
                    }).unwrap_or_default();
                    sort_history(&mut history,self.sort_history);
                    history
                });
                let indexes=0..order_list.len();
                let empty_message=table_state_message(
                    self.tab,&self.query,order_list.len(),self.refresh_job.pending(),
                    self.error.is_some()
                );
                let scroll_keys=|i:usize|crate::scrollbar::row_key(text(&order_list[i].export,"id"));
                let _=table(section,"excel-history-table",
                    ["작성 일시","거래처","상품 목록","조회"],
                    HISTORY,[Align2::LEFT_CENTER,Align2::LEFT_CENTER,
                        Align2::LEFT_CENTER,Align2::CENTER_CENTER],
                    2,indexes.len(),state.is_some(),&scroll_keys,
                    ExcelTableHeightPolicy::FillCard{card_min_height},
                    &mut self.sort_history,
                    [true,true,true,false],None,empty_message,|row,cells,i|{
                        let entry=&order_list[i];
                        let id=text(&entry.export,"id");
                        crate::table::management_data_cell(row,cells[0],&datetime(text(&entry.export,"at")),typography::ManagementTableCellRole::Text,
                            Align2::LEFT_CENTER,("excel-table-cell",(id,0)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                        crate::table::management_data_cell(row,cells[1],&entry.clients,typography::ManagementTableCellRole::ClientName,
                            Align2::LEFT_CENTER,("excel-table-cell",(id,1)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                        crate::table::management_data_cell(row,cells[2],&entry.products,typography::ManagementTableCellRole::ProductName,
                            Align2::LEFT_CENTER,("excel-table-cell",(id,2)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                        crate::table::export_history_action_cell(row,("excel-history-actions",id),cells[3],|buttons|{
                                if !text(&entry.export,"savedPath").is_empty() {
                                    if crate::button::action(buttons,"파일 열기",
                                        theme::ButtonRole::TableSecondary,!busy).clicked(){
                                        open_file=Some(id.to_owned());
                                    }
                                    if crate::button::action(buttons,"경로 복사",
                                        theme::ButtonRole::TableSecondary,!busy).clicked(){
                                        copy_path=Some(text(&entry.export,"savedPath").to_owned());
                                    }
                                }
                            });
                    });
            }else{
                let visible=&queued.1;
                let all=!visible.is_empty()
                    &&self.selected.len()==visible.len();
                let records=&queued.0;
                // The Excel/export actions are now in the fixed search
                // toolbar. Do not reserve an obsolete bottom footer.
                let queue_height_policy=ExcelTableHeightPolicy::FillCard{card_min_height};
                let empty_message=table_state_message(
                    self.tab,&self.query,records.len(),self.refresh_job.pending(),
                    self.error.is_some()
                );
                let scroll_keys=|i:usize|crate::scrollbar::row_key(records[i].id());
                let toggle_all=table(section,"excel-queue-table",
                    ["선택","거래처 / 발주","수취인 / 배송 품목","금액"],
                    QUEUE,[Align2::CENTER_CENTER,Align2::LEFT_CENTER,
                        Align2::LEFT_CENTER,Align2::RIGHT_CENTER],
                    2,records.len(),state.is_some(),&scroll_keys,queue_height_policy,
                    &mut self.sort_queue,
                    [false,true,true,true],Some((all,!visible.is_empty())),
                    empty_message,|row,cells,index|{
                        let entry=&records[index];
                        let id=entry.id().to_owned();
                        let mut checked=self.selected.contains(&id);
                        let selectable=!entry.legacy;
                        let checked_response=crate::checkbox::management_table_checkbox(
                            row,cells[0],cells[0],&mut checked,selectable,
                            ("excel-queue-checkbox",id.clone())
                        );
                        if checked_response.changed() && selectable{
                            if checked{self.selected.insert(id.clone());}
                            else{self.selected.remove(&id);}
                        }
                        crate::table::management_data_cell(row,cells[1],&entry.customer(),typography::ManagementTableCellRole::ClientName,
                            Align2::LEFT_CENTER,("excel-table-cell",(id.clone(),1)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                        crate::table::management_data_cell(row,cells[2],&entry.recipient_summary(),typography::ManagementTableCellRole::Description,
                            Align2::LEFT_CENTER,("excel-table-cell",(id.clone(),2)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                        let price=if entry.legacy{"기존 확정 금액 유지".to_owned()}
                            else if text(&entry.order,"orderType")=="RETAIL"{
                                "결제 완료 주문".into()
                            }else{amount(&entry.queue["snapshot"]["total"])};
                        crate::table::management_data_cell(row,cells[3],&price,typography::ManagementTableCellRole::Money,
                            Align2::RIGHT_CENTER,("excel-table-cell",(id.clone(),3)),theme::TextState::Normal,crate::table::ManagementCellInset::LeadingSix);
                    }
                );
                if let Some(checked)=toggle_all{
                    if checked{self.selected=visible.clone();}
                    else{self.selected.clear();}
                }
            }
        });
        if let Some(id)=open_file{
            self.task("file",ui.ctx().clone(),move|g|{
                g.open_excel_file(&id)?;
                Ok(json!({}))
            });
        }
        if let Some(path)=copy_path{
            crate::floating_notice::copy_text(ui.ctx(),"clipboard.copy","Excel 저장 경로",Ok(path));
        }
        if open_daily{
            let origin=origin.clone();
            self.task("folder",ui.ctx().clone(),move|g|{
                g.open_excel_folder(None,Some(&origin))?;Ok(json!({}))
            });
        }
        if let Some(ids)=exported{
            self.start_export(ui.ctx().clone(),origin.clone(),ids);
        }
        crate::floating_notice::sync(
            ui.ctx(),"excel.result","excel.action",
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"excel.error","excel.action",
            crate::floating_notice::Tone::Error,self.error.as_deref()
        );
        });
    }
}

#[cfg(test)]
mod table_state_tests {
    use super::*;

    #[test]
    fn quick_dispatch_does_not_block_store_parcel_action(){
        assert_eq!(management_permissions(true,true,true,false),(true,false));
        assert_eq!(management_permissions(true,false,true,true),(true,true));
        assert_eq!(management_permissions(true,false,false,true),(false,true));
        assert_eq!(management_permissions(false,true,true,true),(false,false));
        let order=json!({"id":"o","recipients":[{"id":"r1","quickDelivery":true},{"id":"r2"}]});
        let state=json!({"workflow":{"shipments":[{"orderId":"o","recipientId":"r1"},{"orderId":"o","recipientId":"r2"},{"orderId":"o","recipientId":"r2","legacyArchived":true}]}});
        assert_eq!(management_delivery_summary(&state,&order),"택배 1건, 퀵 배송 1건");
    }
    #[test]
    fn history_management_omits_manual_factory_parcel_controls(){
        let source=include_str!("excel_manager.rs");
        let (_,rest)=source.split_once(concat!("    pub(crate) fn show_", "manage_modal")).expect("order management renderer");
        let (management,_)=rest.split_once(concat!("    pub fn show_", "page")).expect("end of order management");
        for action in ["request-handoff","reopen_unsent_export","mark_factory_delivered"] {
            assert!(!management.contains(action), "unexpected factory parcel control: {action}");
        }
        assert!(management.contains(r#"queue_dispatch_mode(q)!=Some("DIRECT")"#));
        assert!(management.contains("direct-dispatch"));
        assert!(management.contains("handover-complete"));
    }
    #[test]
    fn order_management_dialogs_render_body_at_sixteen_points(){
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1920.0,1080.0));
        for confirm_delete in [false,true]{
            let ctx=crate::ui_test_support::test_context();
            let mut manager=ExcelManager::geometry_fixture(
                Arc::new(crate::ui_test_support::PopupGeometryGateway{writable:true}),ctx.clone(),2,true);
            manager.result=Some(Snapshot{
                state:json!({
                    "orders":[{"id":"order","status":"EXPORTED","paid":true,
                        "clientSnapshot":{"name":"테스트상사"},
                        "recipients":[{"id":"recipient","items":[{"name":"첼로 스탠드","quantity":1}]}]}],
                    "workflow":{"shipments":[{"id":"shipment","orderId":"order","recipientId":"recipient"}]}
                }),
                shipments:json!({"shipments":[]}),
            });
            manager.managed_order=Some("order".into());
            manager.confirm_delete=confirm_delete;
            let expected:&[&str]=if confirm_delete{&[
                "테스트상사 / 택배 1건",
                "주문 및 배송 정보가 폐기되며 판매량과 일일 결산에서 제외됩니다.",
                "해당 주문의 입금 내역이 폐기됩니다. 입금액 환불은 직접 처리해 주세요.",
                "작성된 발송 및 취합 Excel에서 해당 주문 행을 삭제합니다.",
                "열려 있거나 변경된 파일은 정리가 지연될 수 있습니다. 택배 발송 취소는 직접 처리해 주세요.",
                "삭제한 주문은 복구할 수 없습니다.",
            ]}else{&["택배 1건","현재 주문 상태에서는 접수 화면으로 되돌릴 수 없습니다."]};
            let mut labels=Vec::new();
            for _ in 0..3{
                let output=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},
                    |ctx|manager.show_manage_modal(ctx,area));
                labels=crate::ui_test_support::painted_labels(&output,area);
            }
            for caption in expected{
                let label=labels.iter().find(|label|label.text==*caption)
                    .unwrap_or_else(||panic!("missing {caption}: {labels:?}"));
                assert_eq!(label.font.as_ref().map(|font|font.size),Some(16.0),"{caption}");
            }
            assert!(manager.operation.is_none(),"rendering must not dispatch an order mutation");
        }
    }

    #[test]
    fn order_management_items_reserve_ten_rows_in_scrollable_popup(){
        for count in [0,1,10,11,20]{
            let ctx=crate::ui_test_support::test_context();
            let items=(0..count).map(|i|(format!("검증 품목 {i}"),1)).collect::<Vec<_>>();
            for _ in 0..3{
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,900.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        crate::popup::modal_flow_workspace(ui,|workspace|{
                            workspace.header("주문 상세","닫기",true);
                            workspace.scroll_region("test-excel-manage-body",670.0,|body|{
                                let viewport=ExcelManager::management_items_table(body,"synthetic",&items);
                                assert!((viewport.height()-10.0*HEIGHT).abs()<=1.0,
                                    "count={count}, viewport={viewport:?}");
                            });
                            workspace.footer(|_|{},|_|{});
                        });
                    });
                });
            }
        }
    }

    #[test]
    fn shipment_exports_share_direct_execution_and_success_only_minimize(){
        let source=include_str!("excel_manager.rs");
        let start=source.find("if let Some(ids)=exported{").unwrap();
        let end=start+source[start..].find("if let Some((action,shipment_id").unwrap();
        let branch=&source[start..end];
        assert!(branch.contains("self.start_export(ui.ctx().clone(),origin.clone(),ids)"));
        assert!(!branch.contains("self.tab==Tab::Factory"));
        assert!(!source.contains(concat!("excel-export-", "confirm")));
        let start=source.find("fn start_export(").unwrap();
        let end=start+source[start..].find("/// Review only unresolved").unwrap();
        let worker=&source[start..end];
        assert!(worker.find("g.export_excel(").unwrap()<worker.find("g.open_excel_folder(").unwrap());
        assert!(worker.contains("if opened{result[\"folderOpened\"]=json!(true);}"));
        assert!(worker.contains("else{result[\"folderWarning\"]=json!(true);}"));
        assert!(worker.contains("Err(_)=>result[\"projectionError\"]=json!(true)"));
        assert!(!worker.contains("json!({\"state\":&result[\"state\"]}))?;"));
        let start=source.find("}else if operation==\"export\"{").unwrap();
        let end=start+source[start..].find("요청한 Excel 작업").unwrap();
        let completion=&source[start..end];
        let completion=completion.split_whitespace().collect::<String>();
        assert!(completion.contains("ifresult[\"folderOpened\"]==true{ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));"));
    }

    #[test]
    fn history_table_has_only_file_actions_and_no_related_order_panel() {
        // The archive lists files; it does not mutate or navigate orders.
        // Source-level guard is intentional: this regression was an inline
        // panel and mutable workflow action, not a data-contract change.
        let source=include_str!("excel_manager.rs");
        let start=source.find("let order_list=self.history_cache.get")
            .expect("history table must still exist");
        let end=start+source[start..]
            .find("let all=!visible.is_empty()")
            .expect("history branch must end before queue actions");
        let history=&source[start..end];
        assert!(history.contains("ExcelTableHeightPolicy::FillCard{card_min_height}"));
        assert!(history.contains("\"파일 열기\""));
        assert!(history.contains("\"경로 복사\""));
        for obsolete in [
            concat!("관련", " 주문"),
            concat!("주문", " 상세 보기"),
            concat!("공장 전달", " 확인"),
            concat!("전달 전 정정", " / 재출력"),
            concat!("매장 발송", " 확인"),
            concat!("history", "_detail"),
            concat!("pending", "_confirmation"),
            "LegacyForExpandedDetails",
        ] {
            assert!(!history.contains(obsolete),
                "Excel export history must not expose: {obsolete}");
        }
        assert!(!source.contains(concat!("struct Pending", "Confirmation")));
        assert!(!source.contains(concat!("self.pending", "_confirmation")));
        // Management is opened by order history, never by an Excel queue row.
        assert!(source.contains("pub(crate) fn show_manage_modal"));
        assert!(!source.contains(concat!("excel-queue-", "action")));
        assert!(!source.contains(concat!("ExcelTableHeightPolicy::","LegacyForExpandedDetails")));
        assert!(!source.contains(concat!("pub fn take_", "open_order")));
        assert!(!source.contains(concat!("action(buttons,\"", "상세", "\"")));
    }

    #[test]
    fn excel_history_defaults_to_today_for_both_date_fields(){
        let today=NaiveDate::from_ymd_opt(2026,11,22).unwrap();
        let (from,to)=default_export_date_range(today);
        assert_eq!(from,"2026-11-22");
        assert_eq!(to,"2026-11-22");
        assert!(export_date_matches("2026-11-22T12:30:00+09:00",&from,&to));
        assert!(!export_date_matches("2026-11-21T23:59:59+09:00",&from,&to));
        assert!(export_date_matches("2026-11-21T23:59:59+09:00","",""));
    }

    #[test]
    fn invalid_manual_date_does_not_replace_applied_search_range(){
        let mut from="2026-11-01".to_owned();
        let mut to="2026-11-20".to_owned();
        assert!(!apply_valid_export_date_range(
            &mut from,&mut to,"2026-11-","2026-11-20"
        ));
        assert_eq!(from,"2026-11-01");
        assert_eq!(to,"2026-11-20");
        assert!(!apply_valid_export_date_range(
            &mut from,&mut to,"2026-11-21","2026-11-20"
        ));
        assert_eq!(from,"2026-11-01");
        assert!(apply_valid_export_date_range(
            &mut from,&mut to,"2026-11-10","2026-11-20"
        ));
        assert_eq!(from,"2026-11-10");
        assert!(apply_valid_export_date_range(
            &mut from,&mut to,"",""
        ));
        assert!(from.is_empty()&&to.is_empty());
    }

    #[test]
    fn archive_filters_by_exported_korean_date_inclusive_and_all_dates(){
        let entry=json!({
            "id":"file1","at":"2026-11-21T16:30:00Z",
            "orderIds":["o1"],"filename":"공장.xlsx",
            "snapshots":[{"snapshot":{"recipient":{"items":[
                {"name":"709 보면대","quantity":2}
            ]}}}]
        });
        let state=json!({
            "exports":[entry],
            "orders":[{"id":"o1","clientSnapshot":{"name":"과거 거래처"}}]
        });
        // 16:30Z on Nov 21 is 01:30 on Nov 22 in Seoul.
        assert_eq!(export_day("2026-11-21T16:30:00Z"),"2026-11-22");
        assert_eq!(export_history(&state,"","2026-11-22","2026-11-22").len(),1);
        assert!(export_history(&state,"","2026-11-21","2026-11-21").is_empty());
        assert_eq!(export_history(&state,"","","").len(),1);
        assert_eq!(export_history(&state,"","2026-11-23","").len(),0);
        assert_eq!(export_history(&state,"","","2026-11-21").len(),0);
    }

    #[test]
    fn archive_shows_all_clients_and_the_immutable_exported_items(){
        let state=json!({
            "exports":[{"id":"e1","at":"2026-11-21T07:00:00+09:00",
                "filename":"출력_001.xlsx","savedPath":"C:/history/출력.xlsx",
                "orderIds":["o1","o2"],
                "snapshots":[
                    {"snapshot":{"recipient":{"items":[
                        {"name":"709 보면대","quantity":3},
                        {"name":"GT-1","quantity":1}
                    ]}}},
                    {"snapshot":{"recipient":{"items":[
                        {"name":"Desk TS","quantity":5}
                    ]}}}
                ]
            }],
            "orders":[
                {"id":"o1","clientSnapshot":{"name":"변경된 거래처"},
                    "confirmationSnapshot":{"client":{"name":"확정 당시 A"}},
                    "recipients":[{"items":[{"name":"수정 후 상품","quantity":99}]}]},
                {"id":"o2","clientSnapshot":{"name":"거래처 B"}}
            ]
        });
        let rows=export_history(&state,"","","");
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0].clients,"확정 당시 A / 거래처 B");
        let retail=json!({"orderType":"RETAIL","businessId":"b","businessName":"현재 이름",
            "confirmationSnapshot":{"data":{"businessName":"확정 사업자"},"client":{"name":"구 거래처"}}});
        assert_eq!(crate::gateway::rules::retail_order_display_name(&retail),"확정 사업자");
        assert_eq!(crate::gateway::rules::retail_order_display_name(&json!({"businessId":"b","clientSnapshot":{"name":"구 거래처"}})),"소매 주문");
        assert_eq!(crate::gateway::rules::retail_order_display_name(&json!({"clientSnapshot":{"name":"구 거래처"}})),"구 거래처");
        assert_eq!(rows[0].products,
            "◆ 709 보면대 × 3  ◆ GT-1 × 1  ◆ Desk TS × 5");
        assert!(!rows[0].products.contains("수정 후 상품"));
        assert_eq!(export_history(&state,"gt-1","","").len(),1);
        assert_eq!(export_history(&state,"거래처 b","","").len(),1);
        assert_eq!(export_history(&state,"출력_001","","").len(),1);
        assert!(export_history(&state,"없는 상품","","").is_empty());
    }

    #[test]
    fn archive_without_frozen_item_snapshots_does_not_invent_products(){
        let s=json!({
            "exports":[{"id":"old","at":"2026-10-01",
                "orderIds":["o1"],"snapshots":[],
                "filename":"이전 파일.xlsx"}],
            "orders":[{"id":"o1","clientSnapshot":{"name":"과거 거래처"},
                "recipients":[{"items":[{"name":"현재 주문 품목","quantity":42}]}]}]
        });
        let rows=export_history(&s,"","","");
        assert_eq!(rows[0].clients,"과거 거래처");
        assert_eq!(rows[0].products,"출력 당시 상품 기록 없음");
    }

    #[test]
    fn loading_empty_and_failed_states_never_create_an_inline_footer() {
        // The only output is content for the existing table-body painter.
        assert_eq!(
            table_state_message(Tab::Factory,"",0,true,false),
            Some("Excel 자료를 확인 중입니다.")
        );
        assert_eq!(
            table_state_message(Tab::Store,"악기",0,false,false),
            Some("검색 조건에 맞는 발송 대기 건이 없습니다.")
        );
        assert_eq!(
            table_state_message(Tab::History,"",0,false,false),
            Some("Excel 작성 이력이 없습니다.")
        );
        assert_eq!(
            table_state_message(Tab::History,"관리",0,false,false),
            Some("검색 조건에 맞는 Excel 작성 이력이 없습니다.")
        );
        assert_eq!(table_state_message(Tab::Factory,"",0,false,true),None);
        assert_eq!(table_state_message(Tab::History,"",0,false,true),None);
        assert_eq!(table_state_message(Tab::Factory,"",3,true,false),None);
        assert_eq!(table_state_message(Tab::History,"",3,false,false),None);
    }

    #[test]
    fn committed_export_projection_error_keeps_success_and_requests_refresh(){
        let ctx=egui::Context::default();
        struct NoReadGateway;
        impl BandoGateway for NoReadGateway{
            fn load_catalog(&self)->Result<Value,String>{Err("no catalog".into())}
            fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{Err("no source".into())}
            fn save_working_source(&self,_:&crate::preview_store::WorkingSource)->Result<u64,String>{Err("no write".into())}
            fn load_business_state(&self)->Result<Value,String>{Err("no business read".into())}
            fn execute(&self,_:ReadOperation,_:Value)->Result<Value,String>{Err("no rules".into())}
        }
        for origin in ["FACTORY","STORE"]{
            let mut manager=ExcelManager::geometry_fixture(Arc::new(NoReadGateway),ctx.clone(),0,true);
            let (sender,receiver)=mpsc::channel();
            manager.operation=Some(receiver);
            manager.operation_name=Some("export".into());
            sender.send(Ok(json!({"origin":origin,"count":1,"state":{"revision":8},
                "projectionError":"synthetic","folderOpened":true}))).unwrap();
            let _=ctx.run(Default::default(),|ctx|manager.poll(ctx));
            assert!(manager.operation.is_none());
            assert!(manager.notice.as_deref().unwrap().contains("Excel 저장과 출력 이력을 기록했습니다."));
            assert!(manager.result.is_some());
            assert!(manager.refresh_job.required());
            assert!(manager.reply_refresh_pending);
            assert!(manager.error.is_none(),"a later projection read does not override the committed export");
            let (sender,receiver)=mpsc::channel();
            manager.operation=Some(receiver);
            manager.operation_name=Some("export".into());
            sender.send(Ok(json!({"origin":origin,"count":1,"state":{"revision":9},
                "projectionError":"개인 경로: C:\\Users\\private","folderWarning":true}))).unwrap();
            let _=ctx.run(Default::default(),|ctx|manager.poll(ctx));
            let notice=manager.notice.as_deref().unwrap();
            assert_eq!(notice.lines().next(),Some("엑셀 파일은 저장했지만 폴더를 열 수 없습니다."));
            assert_eq!(notice,"엑셀 파일은 저장했지만 폴더를 열 수 없습니다.\n엑셀 작성 이력에서 파일을 열어 주세요.");
            assert!(!notice.contains("private"));
            assert!(manager.error.is_none());
            assert!(manager.refresh_job.required());
        }
    }

    #[test]
    fn empty_status_centers_inside_table_body_not_between_toolbar_and_header() {
        let track=Rect::from_min_size(
            egui::pos2(32.0,136.0),Vec2::new(590.0,400.0)
        );
        let clip=Rect::from_min_max(
            egui::pos2(16.0,30.0),egui::pos2(632.0,536.0)
        );
        let body=table_state_body_rect(track,clip)
            .expect("visible body");
        assert!((body.top()-136.0).abs()<0.01);
        assert!((body.right()-622.0).abs()<0.01);
        assert!((body.center().y-336.0).abs()<0.01);
        assert!(body.top()>100.0,"body caption cannot shift toolbar/header");
    }

    #[test]
    fn empty_status_is_clipped_inside_actual_card_and_can_be_absent() {
        let track=Rect::from_min_size(
            egui::pos2(32.0,136.0),Vec2::new(590.0,400.0)
        );
        let clipped=Rect::from_min_max(
            egui::pos2(32.0,150.0),egui::pos2(420.0,260.0)
        );
        let visible=table_state_body_rect(track,clipped)
            .expect("clipped body");
        assert_eq!(visible,clipped);
        let outside=Rect::from_min_max(
            egui::pos2(0.0,0.0),egui::pos2(10.0,10.0)
        );
        assert!(table_state_body_rect(track,outside).is_none());
    }
}

#[cfg(test)]
impl ExcelManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.refresh_job.reset();page.tab=Tab::ALL[tab];if loaded{page.result=Some(Snapshot{state:serde_json::json!({}),shipments:serde_json::json!([])});}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.refresh_job.geometry_begin_read();
        self.error=None;
        let origin=if self.tab==Tab::Store{"STORE"}else{"FACTORY"};
        if self.tab==Tab::History{self.export_from.clear();self.export_to.clear();self.export_from_input.clear();self.export_to_input.clear();}
        Box::new(move |answer|{
            let result=answer.map(|count|{
                let orders=(0..count).map(|i|json!({"id":format!("geometry-o-{i}"),"clientSnapshot":{"name":"검증 거래처"},"recipients":[{"id":format!("r-{i}"),"name":"합성 수취인","items":[{"name":"검증 상품","quantity":2}]}]})).collect::<Vec<_>>();
                let shipments=(0..count).map(|i|json!({"id":format!("geometry-s-{i}"),"orderId":format!("geometry-o-{i}"),"recipientId":format!("r-{i}")})).collect::<Vec<_>>();
                let queue=(0..count).map(|i|json!({"id":format!("geometry-q-{i}"),"shipmentId":format!("geometry-s-{i}"),"origin":origin,"status":"QUEUED"})).collect::<Vec<_>>();
                let exports=(0..count).map(|i|json!({"id":format!("geometry-export-{i}"),"at":"2026-11-24T09:00:00+09:00","filename":format!("검증-{i}.xlsx"),"orderIds":[format!("geometry-o-{i}")],"snapshots":[{"snapshot":{"recipient":{"items":[{"name":"검증 상품","quantity":2}]}}}]})).collect::<Vec<_>>();
                Snapshot{state:json!({"orders":orders,"exports":exports,"workflow":{"shipments":shipments,"queue":queue}}),shipments:json!({"shipments":[]})}
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
}
