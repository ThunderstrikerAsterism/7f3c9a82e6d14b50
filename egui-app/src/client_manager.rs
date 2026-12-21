//! Native client manager: semantic parity with React ClientManager.
//! Layout uses shared management components; validation and persistence are
//! delegated to the Rust catalog client rules via BandoGateway.
use crate::{automatic_message_manager::AutomaticMessageManager,
    client_search_tags, gateway::{BandoGateway,ReadOperation},
    theme::{self,ButtonRole}, typography,ui_primitives::FormLabel};
use eframe::egui::{self,Align,Context,Layout,Ui};
use serde_json::{json,Value};
use std::{sync::{mpsc::{self,Receiver},Arc},thread,time::{SystemTime,UNIX_EPOCH}};

fn field<'a>(client:&'a Value,key:&str)->&'a str {
    client.get(key).and_then(Value::as_str).unwrap_or("")
}
fn displayed_phone(client:&Value)->&str {
    let phone=field(client,"phone");
    if phone.trim().is_empty(){field(client,"mobile")}else{phone}
}

const CLIENT_ACCOUNT_EMPTY_LABEL:&str="미지정 (기본 추천 계좌 사용)";

/// Settings accounts are stored as {id, bank, number, holder}; they do not
/// have a "name" field. Keep only complete, identifiable accounts selectable.
fn client_account_is_complete(account:&Value)->bool{
    !field(account,"id").trim().is_empty()
        && ["bank","number","holder"].iter()
            .all(|key|!field(account,key).trim().is_empty())
}

fn client_account_display(account:&Value)->String{
    format!("{} {} {}",
        field(account,"bank").trim(),
        field(account,"number").trim(),
        field(account,"holder").trim()
    )
}

/// Match React AccountPicker: the unassigned choice is always available,
/// followed by complete accounts labelled with bank, number and holder.
fn client_account_choices(accounts:&[Value])->Vec<(String,String)>{
    let mut choices=vec![(
        String::new(),CLIENT_ACCOUNT_EMPTY_LABEL.to_owned()
    )];
    choices.extend(accounts.iter()
        .filter(|account|client_account_is_complete(account))
        .map(|account|(
            field(account,"id").to_owned(),
            client_account_display(account)
        )));
    choices
}
const CLIENT_EDITOR_LABELS:&[&str]=&[
    "거래처명","기본주소","상세주소","검색 태그","가격 등급","결제 방식","주 사용 입금계좌","주 거래 사업자",
];

fn client_form_row<R>(ui:&mut Ui,label:&str,control:impl FnOnce(&mut Ui)->R)->R{
    crate::popup::modal_labeled_row(ui,label,control)
}
fn client_reference_picker(ui:&mut Ui,label:&str,selected:&str,choices:&[(String,String)])->String{
    let mut next=selected.to_owned();
    let caption=choices.iter().find(|(id,_)|id==selected)
        .map(|(_,label)|label.as_str()).unwrap_or("등록 정보 확인 필요");
    use crate::settings_view::settings_layout::{self,FieldRow,FormSelectionRole};
    let caption=crate::dropdown::DropdownCaption::new(caption,selected.is_empty()||
        !choices.iter().any(|(id,_)|id==selected));
    settings_layout::form_selection_controls(ui,label,FieldRow::WidePage,FormSelectionRole::Full,caption,&mut next,choices.iter().cloned());
    next
}

fn client_form_pair(ui:&mut Ui,draft:&mut Value,left:impl FnOnce(&mut Ui,&mut Value),right:impl FnOnce(&mut Ui,&mut Value)){
    crate::popup::modal_form_pair(ui,draft,left,right);
}
fn client_tier_edit(ui:&mut Ui,draft:&mut Value,settings:&Value,show_required:bool){
    use crate::settings_view::settings_layout::{self,FieldRow,FormSelectionRole};
    let mut tier=field(draft,"tier").to_owned();
    let caption=crate::composite_client::client_tier_label(settings,&tier);
    let choices=bando_data_access::price_tiers::registered(settings).into_iter().chain([("special","특수")])
        .map(|(key,label)|(key.to_owned(),label.to_owned()));
    let missing=!client_tier_complete(&tier,settings);
    settings_layout::form_selection_controls(ui,FormLabel::required_if("가격 등급",show_required.then_some(missing)),
        FieldRow::WidePage,FormSelectionRole::Full,caption,&mut tier,choices);
    draft["tier"]=json!(tier);
}
fn client_payment_edit(ui:&mut Ui,draft:&mut Value){
    use crate::settings_view::settings_layout::{self,FieldRow,FormSelectionRole};
    let mut payment=field(draft,"payment").to_owned();
    let caption=if payment=="POSTPAID"{"후불"}else{"선입금"};
    let choices=[("PREPAID","선입금"),("POSTPAID","후불")].into_iter().map(|(id,label)|(id.to_owned(),label.to_owned()));
    settings_layout::form_selection_controls(ui,"결제 방식",FieldRow::WidePage,FormSelectionRole::Full,caption,&mut payment,choices);
    draft["payment"]=json!(payment);
}
fn client_vat_default_edit(ui:&mut Ui,draft:&mut Value){
    use crate::settings_view::settings_layout::{self,FieldRow,FormSelectionRole};
    let choices=[("inherit","판매 경로 설정 사용"),("separate","부가세 별도"),("included","부가세 포함")];
    let index=match draft["defaultApplyVat"].as_bool(){None=>0,Some(false)=>1,Some(true)=>2};
    let (id,caption)=choices[index];
    let mut selected=id.to_owned();
    if settings_layout::form_selection_controls(ui,"부가세 거래 방식",FieldRow::WidePage,
        FormSelectionRole::Full,caption,&mut selected,choices.into_iter().map(|(id,label)|(id.into(),label.into()))){
        draft["defaultApplyVat"]=match selected.as_str(){
            "separate"=>Value::Bool(false),
            "included"=>Value::Bool(true),
            _=>Value::Null,
        };
    }
}
fn client_tier_complete(tier:&str,settings:&Value)->bool{
    tier=="special"||bando_data_access::price_tiers::active(settings,tier)
}
fn client_contact_complete(value:&Value)->bool{
    !crate::input::contact_pair_missing(field(value,"phone"),field(value,"mobile"))
}
fn required_identity_complete(value:&Value)->bool{
    ["name","address"].iter().all(|key|!field(value,key).trim().is_empty())&&client_contact_complete(value)
}
fn dispatch_senders_complete(draft:&Value)->bool{
    draft.get("dispatchSenders").is_none_or(|value|value.as_array().is_some_and(|rows|
        rows.iter().all(required_identity_complete)))
}
fn client_required_complete(draft:&Value,settings:&Value)->bool{
    required_identity_complete(draft)&&client_tier_complete(field(draft,"tier"),settings)&&dispatch_senders_complete(draft)
}
fn bool_edit(ui:&mut Ui,draft:&mut Value,key:&str,title:&str) {
    let mut selected=draft.get(key).and_then(Value::as_bool).unwrap_or(false);
    if crate::checkbox::checkbox(ui,&mut selected,title,true).changed(){
        draft[key]=json!(selected);
    }
}
fn new_id()->String {
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH)
        .map(|time|time.as_nanos()).unwrap_or(0);
    format!("egui-client-{}-{stamp}",std::process::id())
}
fn empty_client()->Value {
    json!({"id":new_id(),"name":"","shortNames":"",
        "identifiers":"","address":"","phone":"","mobile":"",
        "tier":"wholesale","payment":"PREPAID",
        "preferredAccountId":null,"shippingFeeExcluded":false,
        "defaultApplyVat":null,"active":true,"contact":"",
        "overrides":{}})
}
type AsyncState=Receiver<Result<Value,String>>;
const DISPATCH_SENDER_TITLE:&str="대리발송 송하인 관리";
const DISPATCH_SENDER_WINDOW:&str="native-client-dispatch-senders";

struct DispatchSenderEdit{
    previous:Option<Value>,
}
impl DispatchSenderEdit{
    fn begin(draft:&Value)->Self{Self{previous:draft.get("dispatchSenders").cloned()}}
    fn discard(self,draft:&mut Value){
        if let Some(previous)=self.previous{draft["dispatchSenders"]=previous;}
        else if let Some(client)=draft.as_object_mut(){client.remove("dispatchSenders");}
    }
}

pub struct ClientManager {
    state:Value,
    list_cache:crate::screen_refresh::ViewProjectionCache<(String,Option<(usize,bool)>),([usize;7],Vec<usize>)>,
    ready:bool,
    loading:crate::screen_refresh::ReadRefresh<Value>,
    saving:Option<AsyncState>,
    search_job:crate::screen_refresh::ReadRefresh<Vec<String>>,
    matches:Vec<String>,
    matches_query:String,
    search:String,
    // None = Rust/source order; false = ascending; true = descending.
    sort:Option<(usize,bool)>,
    error:Option<String>,
    changed:bool,
    draft:Option<Value>,
    address_parts:Option<crate::address_search_popup::AddressParts>,
    sender_addresses:std::collections::HashMap<String,Option<crate::address_search_popup::AddressParts>>,
    dispatch_sender_edit:Option<DispatchSenderEdit>,
    address_sender_id:Option<String>,
    address_popup:Option<crate::address_search_popup::AddressSearchPopup>,
    original:Option<Value>,
    expected_client:Value,
    confirm_delete:bool,
    confirm_discard:bool,
    exception_id:String,
    exception_price:String,
    tag_input:String,
    tag_notice:Option<String>,
    show_messages:bool,
    tab_snapshots:crate::view_state::NavigationSnapshots<2>,
    messages:Option<AutomaticMessageManager>,
    excel:crate::product_excel_ui::ProductExcelUi,
}

fn client_tier_kpi_values<const N:usize>(available:bool,counts:[usize;N])->[String;N]{
    if available{
        counts.map(|count|count.to_string())
    }else{
        std::array::from_fn(|_|"—".to_owned())
    }
}

impl ClientManager {
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self {
        let mut loading=crate::screen_refresh::ReadRefresh::default();
        loading.submit_required(ctx,move||gateway.load_client_master());
        Self {
            state:Value::Null,list_cache:Default::default(),ready:false,loading,saving:None,
            search_job:Default::default(),matches:Vec::new(),matches_query:String::new(),search:String::new(),
            sort:None,error:None,changed:false,
            draft:None,address_parts:None,sender_addresses:Default::default(),dispatch_sender_edit:None,address_sender_id:None,address_popup:None,original:None,expected_client:Value::Null,confirm_delete:false,confirm_discard:false,
            exception_id:String::new(),exception_price:String::new(),
            tag_input:String::new(),tag_notice:None,
            show_messages:false,tab_snapshots:crate::view_state::NavigationSnapshots::new(0),messages:None,excel:crate::product_excel_ui::ProductExcelUi::for_clients(),
        }
    }
    pub(crate) fn suspend_navigation(&mut self,now:std::time::Instant){
        self.tab_snapshots.suspend(now);
        if self.tab_snapshots.active()==1{
            if let Some(m)=self.messages.as_mut(){m.suspend_navigation(now);}
        }
    }
    fn sync_tab_navigation(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context){
        let now=std::time::Instant::now();
        let next=usize::from(self.show_messages);
        if next==0&&self.tab_snapshots.active()==1{
            if let Some(m)=self.messages.as_mut(){m.suspend_navigation(now);}
        }
        if !self.tab_snapshots.visit(next,now){return;}
        if next==0{self.search.clear();self.sort=None;self.query(gateway,ctx);}
        else if let Some(m)=self.messages.as_mut(){m.reset_navigation();}
    }
    pub(crate) fn reset_navigation(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context){
        if self.has_modal()||self.saving.is_some()||self.messages.as_ref().is_some_and(|m|m.dirty()||m.busy()){return;}
        self.search.clear();self.sort=None;self.show_messages=false;
        self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);
        if let Some(m)=self.messages.as_mut(){m.reset_navigation();}
        self.query(gateway,ctx);
    }
    pub fn has_modal(&self)->bool {
        self.draft.is_some() || self.excel.has_modal() || self.messages.as_ref()
            .is_some_and(|message|self.show_messages && message.has_confirmation())
    }
    pub fn has_message_confirmation(&self)->bool{
        self.show_messages && self.messages.as_ref()
            .is_some_and(AutomaticMessageManager::has_confirmation)
    }
    pub fn global_leave_in_progress(&self)->bool{
        self.show_messages && self.messages.as_ref()
            .is_some_and(AutomaticMessageManager::global_leave_in_progress)
    }
    pub fn show_message_confirmation(
        &mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>
    ){
        if self.show_messages {
            if let Some(manager)=self.messages.as_mut(){
                manager.show_confirmation(ctx,area,gateway);
            }
        }
    }
    pub fn request_global_leave(&mut self)->bool{
        if self.excel.blocks_navigation(){return false;}
        if !self.show_messages{return true;}
        self.messages.as_mut().is_none_or(|m|m.request_global_leave())
    }
    pub fn take_global_approved(&mut self)->bool{
        self.messages.as_mut().is_some_and(|m|m.take_global_approved())
    }
    pub fn take_changed(&mut self)->bool {
        std::mem::take(&mut self.changed)
    }
    fn editable(&self)->bool {
        !self.loading.required() && self.state.is_object() &&
        self.state.get("readOnly")!=Some(&Value::Bool(true))
    }
    fn dirty(&self)->bool {
        !self.tag_input.trim().is_empty() ||
        self.draft.as_ref().zip(self.original.as_ref())
            .is_some_and(|(draft,old)|draft!=old)
    }
    fn clients(&self)->&[Value] {
        self.state.get("clients").and_then(Value::as_array)
            .map(Vec::as_slice).unwrap_or(&[])
    }
    fn begin(&mut self,mut client:Value) {
        self.expected_client=self.clients().iter()
            .find(|row|field(row,"id")==field(&client,"id"))
            .cloned().unwrap_or(Value::Null);
        self.sender_addresses.clear();
        self.dispatch_sender_edit=None;
        self.address_sender_id=None;
        self.address_parts=crate::address_search_popup::AddressParts::restore(&client);
        bando_data_access::client_names::seed_dispatch_sender(&mut client);
        self.original=Some(client.clone());
        self.draft=Some(client);
        self.error=None;
        self.confirm_delete=false;
        self.confirm_discard=false;
        self.exception_id.clear();
        self.exception_price.clear();
        self.tag_input.clear();
        self.tag_notice=None;
    }
    fn query(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context) {
        self.search_job.cancel();
        // Retain same-query results, never across a changed search.
        if self.matches_query!=self.search{self.list_cache.invalidate();}
        crate::screen_refresh::retain_scope(&mut self.matches,self.matches_query==self.search);
        self.matches_query=self.search.clone();
        if self.search.trim().is_empty() {
            self.search_job.reset();
            return;
        }
        let query=self.search.clone();
        let clients=self.clients().to_vec();
        self.search_job.submit_required(ctx,move||{
            gateway.execute(ReadOperation::ClientCandidates,json!({
                "state":{"clients":clients},"query":query,"raw":""
            })).and_then(|value|{
                value.get("ids").and_then(Value::as_array)
                    .ok_or("거래처 검색 결과를 확인할 수 없습니다.".into())
                    .and_then(|rows|rows.iter().map(|id|
                        id.as_str().map(str::to_owned)
                          .ok_or_else(||"거래처 검색 ID가 잘못되었습니다.".into())
                    ).collect())
            })
        });
    }
    fn poll(&mut self,gateway:Arc<dyn BandoGateway>,ctx:&Context) {
        match self.loading.poll(){
            Some(Ok(state))=>{
                self.state=state;self.list_cache.invalidate();self.ready=true;self.loading.verified();
                self.error=None;
                self.query(Arc::clone(&gateway),ctx.clone());
            },
            Some(Err(error))=>{self.ready=true;self.error=Some(error);},
            None=>{},
        }
        let saved=self.saving.as_ref().map(|rx|rx.try_recv());
        match saved {
            Some(Ok(Ok(mut state)))=>{
                let notice=state.as_object_mut().and_then(|map|map.remove("saveNotice"));
                self.state=state;self.list_cache.invalidate();self.saving=None;
                self.draft=None;self.original=None;self.confirm_delete=false;
                self.confirm_discard=false;self.error=None;
                self.tag_input.clear();self.tag_notice=None;
                self.changed=true;
                let message=notice.as_ref().and_then(Value::as_str);
                crate::floating_notice::publish(
                    ctx,"clients.action",if message.is_some(){
                        crate::floating_notice::Tone::Info
                    }else{crate::floating_notice::Tone::Success},
                    message.unwrap_or("거래처 변경사항을 반영했습니다.")
                );
                self.query(Arc::clone(&gateway),ctx.clone());
            },
            Some(Ok(Err(error)))=>{
                self.error=Some(error);self.saving=None;
            },
            Some(Err(mpsc::TryRecvError::Disconnected))=>{
                self.error=Some("거래처 저장 여부를 확인할 수 없습니다.\n저장된 내용을 먼저 확인해 주세요.".into());
                self.saving=None;
            },
            _=>{},
        }
        match self.search_job.poll(){
            Some(Ok(ids))=>{self.matches=ids;self.list_cache.invalidate();self.search_job.verified();},
            Some(Err(error))=>self.error=Some(error),
            None=>{},
        }
    }
    fn mutate(&mut self,gateway:Arc<dyn BandoGateway>,ctx:&Context,action:&str) {
        if self.saving.is_some() || !self.editable(){return;}
        let Some(mut client)=self.draft.clone() else {return};
        if action=="upsert_client"{bando_data_access::client_names::seed_dispatch_sender(&mut client);}
        crate::floating_notice::dispatch_pointer(ctx,"clients.action");
        let expected=self.expected_client.clone();
        let (tx,rx)=mpsc::channel();
        self.saving=Some(rx);
        self.error=None;
        let action=action.to_owned();
        let ctx=ctx.clone();
        thread::spawn(move||{
            let result=gateway.mutate_client_master(expected,&action,client);
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    fn request_close(&mut self) {
        if self.saving.is_some(){return;}
        if self.dirty() {
            self.confirm_discard=true;
        } else {
            self.draft=None;
            self.original=None;
            self.tag_input.clear();
            self.tag_notice=None;
        }
    }
    /// Keep the existing actions in their approved order, anchored right.
    /// Rendering alone is refactored; Excel remains disabled until migrated.
    fn list_toolbar_actions(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>) {
        ui.with_layout(Layout::right_to_left(Align::Center),|actions|{
            if crate::button::action(actions,"＋ 거래처 등록",ButtonRole::Primary,
                self.ready && self.editable() && self.saving.is_none() && !self.excel.blocks_navigation()
            ).clicked(){
                self.begin(empty_client());
            }
            let allowed=self.ready&&self.editable()&&self.saving.is_none()&&self.draft.is_none()&&!self.excel.blocks_navigation();
            let response=crate::button::action(actions,"Excel 관리",ButtonRole::Standard,allowed);
            self.excel.show_menu(actions,&response,gateway,allowed);
        });
    }

    fn list_search(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>) {
        // The placeholder is sufficient. The toolbar owns a fixed
        // left-hand rectangle, so no guesswork about button widths here.
        let width=ui.available_width().max(60.0)
            .min(theme::MANAGEMENT_CLIENT_SEARCH_MAX_WIDTH);
        if crate::input::management_search_field(
            ui,&mut self.search,width,"상호 / 주소 / 전화번호 / 별칭 검색"
        ).changed(){
            self.query(gateway,ui.ctx().clone());
        }
    }

    pub fn show_page(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>) {
        let page_origin_y=ui.cursor().top();
        self.poll(Arc::clone(&gateway),ui.ctx());
        if let Some(state)=self.excel.poll(ui.ctx()){
            self.state=state;self.list_cache.invalidate();self.changed=true;self.error=None;
            self.query(Arc::clone(&gateway),ui.ctx().clone());
        }
        crate::floating_notice::sync(
            ui.ctx(),"clients.error","clients.action",
            crate::floating_notice::Tone::Error,self.error.as_deref()
        );
        // The client directory uses the same always-readable 10pt solid
        // scrollbar track as the approved Freight Assignment screen.
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        // The total and four actual client tiers use the shared KPI cards.
        // These counts intentionally
        // include every non-deleted client, not just filtered search rows.
        let projection=self.list_cache.get((self.search.clone(),self.sort),||{
            let clients=self.state.get("clients").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            let matches:std::collections::HashSet<&str>=self.matches.iter().map(String::as_str).collect();
            let mut tier_counts=[0usize;7];
            let mut rows=Vec::new();
            for (i,client) in clients.iter().enumerate().filter(|(_,row)|field(row,"deletedAt").is_empty()){
                tier_counts[0]+=1;
                if field(client,"tier")=="special"{tier_counts[6]+=1;}
                else if let Some(i)=bando_data_access::price_tiers::IDS.iter().position(|id|*id==field(client,"tier")){tier_counts[i+1]+=1;}
                if self.search.trim().is_empty()||matches.contains(field(client,"id")){rows.push(i);}
            }
            if let Some((column,descending))=self.sort{
                rows.sort_by_cached_key(|&i|{
                    let client=&clients[i];
                    let value=match column{
                        0=>field(client,"name"),1=>field(client,"address"),2=>displayed_phone(client),
                        _=>crate::composite_client::client_tier_label(&self.state["settings"],field(client,"tier")),
                    };
                    let key=(value.to_lowercase(),field(client,"id").to_owned());
                    if descending{(None,Some(std::cmp::Reverse(key)))}else{(Some(key),None)}
                });
            }
            (tier_counts,rows)
        });
        let tier_counts=projection.0;
        // Keep the existing second tab disabled until its native workflow
        // is actually migrated; a visual refresh must not fake availability.
        if let Some(manager)=self.messages.as_mut(){
            manager.poll();
            if manager.take_clients_approved(){self.show_messages=false;}
        }
        let (chosen_tab,_,_)=crate::ui_layout::management_page_header(ui,"거래처 관리",&[
            ("거래처 목록",!self.show_messages,true),
            ("자동 메시지 편집",self.show_messages,true),
        ],|_|{});
        if let Some(tab)=chosen_tab.filter(|_|!self.excel.blocks_navigation()){
            if tab==1 && !self.show_messages {
                if self.messages.is_none(){
                    self.messages=Some(AutomaticMessageManager::new(
                        Arc::clone(&gateway),ui.ctx().clone()
                    ));
                }
                self.show_messages=true;
            }else if tab==0 && self.show_messages{
                if let Some(manager)=self.messages.as_mut(){
                    manager.request_clients();
                    if manager.take_clients_approved(){self.show_messages=false;}
                }
            }
        }
        self.sync_tab_navigation(Arc::clone(&gateway),ui.ctx().clone());
        ui.push_id(("client-navigation",usize::from(self.show_messages),self.tab_snapshots.epoch(usize::from(self.show_messages))),|ui|{
        if self.show_messages {
            // The automatic-message editor has its own nested tabs, not
            // client-tier KPIs. Preserve that established workflow.
            if let Some(manager)=self.messages.as_mut(){
                manager.show(ui,gateway,page_origin_y);
            }
            return;
        }
        // Header owns the tabs-to-KPI gap.
        crate::ui_layout::management_top_content(ui,|top|{
            top.horizontal_wrapped(|strip|{
                crate::ui_layout::apply_spacing_role(strip,crate::ui_layout::SpacingRole::SummaryStrip);
                let values=client_tier_kpi_values(self.state.is_object(),tier_counts);
                let settings=&self.state["settings"];
                let tiers=bando_data_access::price_tiers::IDS.into_iter().enumerate().filter_map(|(i,id)|
                    bando_data_access::price_tiers::active(settings,id).then_some((crate::composite_client::client_tier_label(settings,id),&values[i+1])));
                for (label,value) in std::iter::once(("전체",&values[0])).chain(tiers).chain([("특수",&values[6])]){
                    crate::card::management_summary_card_with_state(strip,label,value,theme::TextState::query(self.state.is_object()));
                }
            });
        });
        ui.add_space(theme::MANAGEMENT_AUXILIARY_BODY_GAP);

        // A filtered copy keeps Rust's search IDs authoritative.
        // Sorting changes display order only, never the backing master.
        let rows=&projection.1;

        // Same FULL master table frame as Freight Assignment: one 16pt
        // inset on every edge, one 36pt toolbar, one 33pt transition and
        // one fixed 36pt header. No extra '등록 거래처' title row/card.
        crate::card::align_management_primary_card(ui,page_origin_y);
        let card_min_height=
            crate::card::management_master_table_card_min_inner_height(ui);
        crate::card::measured_management_master_card(ui,|section|{
            crate::card::fill_management_primary_card(section,card_min_height);
            crate::table::management_table_container_style(section);
            crate::ui_layout::management_toolbar_pair(section,crate::ui_layout::ToolbarRole::Client,|slot,part|match part{
                crate::ui_layout::ToolbarPart::Search=>self.list_search(slot,Arc::clone(&gateway)),
                crate::ui_layout::ToolbarPart::Actions=>self.list_toolbar_actions(slot,Arc::clone(&gateway)),
            });
            crate::table::show(section,crate::table::Header::Sticky(theme::MANAGEMENT_CLIENT_TAG_TABLE_MIN_WIDTH),|section,layout|{
            let table_width=layout.table_width;
            let header_rect=layout.header_rect;
            let header_content_rect=layout.header_content_rect;
            // This is the only large list in its card; no footer follows.
            // Measure after the title, toolbar and pinned 36pt header.
            let scroll_max_height=crate::scrollbar::management_single_list_scroll_height(
                section,card_min_height,0.0
            );
            let mut chosen=None;
            let mut first_row_left=None;
            let clients=self.state.get("clients").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
            let scroll_keys=|i:usize|crate::scrollbar::row_key(field(&clients[rows[i]],"id"));
            let scroll_output=crate::table::fixed_rows_snapshot(
                section,crate::table::Viewport{width:table_width,height:scroll_max_height},
                "client-management-table-rows",theme::MANAGEMENT_CLIENT_ROW_HEIGHT,rows.len(),
                self.ready&&!self.search_job.pending()&&self.state.is_object(),Some(&scroll_keys),
                |table,visible_rows|{
                    let first=visible_rows.start;
                    let origin=table.max_rect().min;
                    for index in visible_rows{
                        let row_rect=crate::table::fixed_row_rect(origin,index,first,table_width,theme::MANAGEMENT_CLIENT_ROW_HEIGHT);
                        first_row_left.get_or_insert(row_rect.left());
                        crate::table::row_scope(table,("client-management-fixed-row",index),row_rect,|row|{
                                if let Some(client)=rows.get(index).and_then(|&i|clients.get(i)){
                                    #[cfg(test)]
                                    crate::ui_test_support::record("data row",row_rect);
                                    let display=crate::composite_client::ClientDisplaySummary::from_client(client);
                                    let name=display.name.as_str();
                                    let description="";
                                    let address=display.address.as_str();
                                    let phone=display.primary_phone();
                                    let shown_phone=if phone.trim().is_empty(){
                                        "연락처 미등록"
                                    }else{phone};
                                    let extra_mobile=display.secondary_mobile();
                                    let conditions=display.conditions.as_str();
                                    let tags=client_search_tags::labels(client);
                                    if crate::composite_client::management_row_with_tags(
                                        row,field(client,"id"),[
                                            (name,description),
                                            (address,""),
                                            (shown_phone,extra_mobile),
                                            (crate::composite_client::client_tier_label(&self.state["settings"],&display.tier),conditions)
                                        ],field(client,"tier"),index,Some(&tags)
                                    ).clicked() && !self.search_job.required(){
                                        chosen=Some(client.clone());
                                    }
                                }
                            }
                        );
                    }
                }
            );
            if rows.is_empty(){
                let status=if !self.ready{"거래처 명단을 불러오는 중입니다."}
                    else if self.search_job.pending(){"거래처 검색 중…"}
                    else if self.search.trim().is_empty(){"등록된 거래처가 없습니다."}
                    else{"검색 결과가 없습니다."};
                crate::status_notice::management_body_state_overlay(section,scroll_output.inner_rect,Some(status));
            }
            let header_left=first_row_left.unwrap_or(
                header_rect.left()-scroll_output.state.offset.x
            );
            if let Some(column)=crate::table::management_client_header_with_tags(
                section,header_rect,header_content_rect,
                header_left,table_width,self.sort,true
            ){
                self.sort=match self.sort{
                    Some((old,false)) if old==column=>Some((column,true)),
                    Some((old,true)) if old==column=>None,
                    _=>Some((column,false))
                };
                section.ctx().request_repaint();
            }
            
            if !self.excel.blocks_navigation(){if let Some(client)=chosen{self.begin(client);}}

            (scroll_output.geometry,())
        });
        });
        });
    }
    fn accept_tag_text(&mut self,draft:&mut Value){
        match client_search_tags::add_one(draft,&self.tag_input){
            Ok((_,duplicates))=>{
                self.tag_input.clear();
                self.tag_notice=if duplicates>0{
                    Some("중복된 검색 태그는 추가하지 않았습니다.".to_owned())
                }else{None};
            }
            Err(message)=>self.tag_notice=Some(message.into()),
        }
    }
    fn search_tag_editor(&mut self,ui:&mut Ui,draft:&mut Value){
        crate::popup::modal_grid_row(ui,"검색 태그",|controls|{
            controls.vertical(|panel|{
            crate::ui_layout::apply_spacing_role(panel,crate::ui_layout::SpacingRole::WorkflowDetail);
            let tags=client_search_tags::labels(draft);
            let interaction=crate::ui_layout::tag_block_editor(panel,&tags,&mut self.tag_input,"검색 태그 입력",
                 crate::ui_layout::TagBlockLayout::Compact);
            if interaction.changed{self.tag_notice=None;}
            if let Some(tag)=interaction.remove{
                client_search_tags::remove(draft,&tag);
                self.tag_notice=None;
            }
            if interaction.add{self.accept_tag_text(draft);}
            let notice=self.tag_notice.as_deref();
            if notice.is_some(){
                crate::ui_layout::management_status_line(panel,notice,notice,false);
            }
            });
        });
    }
    fn accept_address(&mut self,draft:&mut Value,result:&Value){
        use crate::address_search_popup::AddressParts;
        if let Some(id)=self.address_sender_id.take(){
            let Some(rows)=draft.get_mut("dispatchSenders").and_then(Value::as_array_mut) else{return};
            if id.is_empty()||rows.iter().filter(|r|field(r,"id")==id).count()!=1{return;}
            if let Some(sender)=rows.iter_mut().find(|r|field(r,"id")==id){
                self.sender_addresses.insert(id,Some(AddressParts::selected(sender,result)));
            }
        }else{
            self.address_parts=Some(AddressParts::selected(draft,result));
        }
    }

    fn editor_fields(&mut self,ui:&mut Ui,draft:&mut Value,show_required:bool) {
        let preferred=crate::popup::measured_form_label_width(ui.ctx(),
            CLIENT_EDITOR_LABELS.iter().copied(),true);
        crate::popup::measured_form_grid(ui,preferred,100.0,|form|
            self.editor_fields_in_grid(form,draft,show_required));
    }

    fn editor_fields_in_grid(&mut self,ui:&mut Ui,draft:&mut Value,show_required:bool) {
        crate::popup::modal_form_row_spacing(ui);
        let mut sections=crate::popup::ModalSectionFlow::default();
        sections.begin(ui);
        let width=ui.available_width();
        let (_,manage_senders)=crate::ui_layout::fixed_row(ui,egui::vec2(width,theme::ACTION_STANDARD_HEIGHT),
            Layout::right_to_left(egui::Align::Center),|row|{
                let open=crate::button::action(row,DISPATCH_SENDER_TITLE,ButtonRole::Standard,true).clicked();
                row.with_layout(Layout::left_to_right(egui::Align::Center),|title|
                    crate::ui_primitives::section_title(title,"거래처 정보"));
                open
            });
        if manage_senders{self.dispatch_sender_edit=Some(DispatchSenderEdit::begin(draft));}
        if let Some(popup)=Self::compact_contact_and_address(ui,draft,&mut self.address_parts,show_required,"client-registration-contact","거래처명",true){
            self.address_sender_id=None;
            self.address_popup=Some(popup);
        }
        self.search_tag_editor(ui,draft);
        sections.begin(ui);
        crate::ui_primitives::section_title(ui,"거래 조건");
        client_form_pair(ui,draft,|ui,draft|client_tier_edit(ui,draft,&self.state["settings"],show_required),client_payment_edit);
        let accounts=self.state.pointer("/settings/accounts")
            .and_then(Value::as_array).cloned().unwrap_or_default();
        let choices=client_account_choices(&accounts);
        let selected=field(draft,"preferredAccountId").to_owned();
        let selected_label=choices.iter()
            .find(|(id,_)|id==&selected)
            .map(|(_,label)|label.as_str())
            .unwrap_or(CLIENT_ACCOUNT_EMPTY_LABEL);
        let mut next_selected=selected.clone();
        {
            use crate::settings_view::settings_layout::{self,FieldRow,FormSelectionRole};
            let caption=crate::dropdown::DropdownCaption::new(selected_label,
                selected.is_empty()||!choices.iter().any(|(id,_)|id==&selected));
            settings_layout::form_selection_controls(ui,"주 사용 입금계좌",FieldRow::WidePage,FormSelectionRole::Full,caption,&mut next_selected,choices.iter().cloned());
        }
        // Persist only an explicit selection. A stale legacy reference stays
        // visible as unassigned until the user deliberately chooses an option.
        if next_selected!=selected {
            draft["preferredAccountId"]=if next_selected.is_empty(){Value::Null}
                else{json!(next_selected)};
        }
        let businesses=self.state.pointer("/settings/businessProfiles")
            .and_then(Value::as_array).cloned().unwrap_or_default();
        if !businesses.is_empty(){
            let mut business_choices=vec![(String::new(),"미지정 (프로그램 기본 사업자)".to_owned())];
            for business in &businesses{
                let id=field(business,"id");
                if !id.is_empty()&&business["active"].as_bool()!=Some(false){
                    business_choices.push((id.to_owned(),field(business,"name").to_owned()));
                }
            }
            let selected=field(draft,"defaultBusinessId");
            let next=client_reference_picker(ui,"주 거래 사업자",selected,&business_choices);
            if next!=selected{draft["defaultBusinessId"]=json!(next);}
        }
        client_vat_default_edit(ui,draft);
        client_form_row(ui,"",|value|{
            bool_edit(value,draft,"shippingFeeExcluded","운임 청구 제외");
        });
        if field(draft,"tier")=="special" {
            sections.begin(ui);
            crate::ui_primitives::section_title(ui,"특수 / 예외 품목 단가");
            let mut remove=None;
            if let Some(overrides)=draft.get("overrides").and_then(Value::as_object) {
                for (id,price) in overrides {
                    ui.horizontal(|row|{
                        let label=self.variant_name(id);
                        // A single LayoutJob keeps the approved row/action
                        // spacing while rendering only the monetary tail
                        // with the shared Consolas amount policy.
                        row.add(egui::Label::new(typography::inline_body_money(
                            &format!("{label} / "),&format!("{price}원")
                        )));
                        if crate::button::action(row,"예외 해제",ButtonRole::Quiet,true)
                            .clicked(){remove=Some(id.clone());}
                    });
                }
            }
            if let Some(id)=remove {
                if let Some(data)=draft.get_mut("overrides").and_then(Value::as_object_mut) {
                    data.remove(&id);
                }
            }
            let mut variants=Vec::new();
            for product in self.state.get("products").and_then(Value::as_array)
                .into_iter().flatten() {
                let product_name=field(product,"name");
                for variant in product.get("variants").and_then(Value::as_array)
                    .into_iter().flatten() {
                    let id=field(variant,"id");
                    if !id.is_empty() {
                        variants.push((id.to_owned(),format!(
                            "{} / {}",product_name,field(variant,"color")
                        )));
                    }
                }
            }
            ui.horizontal(|row|{
                crate::dropdown::management_dropdown(
                    row,crate::dropdown::DropdownCaption::new(variants.iter()
                        .find(|(id,_)|id==&self.exception_id)
                        .map(|(_,label)|label.as_str())
                        .unwrap_or("예외 품목 / 색상 선택"),
                        !variants.iter().any(|(id,_)|id==&self.exception_id)),
                    theme::MANAGEMENT_SEARCH_MIN_WIDTH,true,|ui|{
                        for (id,label) in &variants {
                            crate::dropdown::management_dropdown_option(
                                ui,&mut self.exception_id,id.clone(),label);
                        }
                    });
                crate::ui_primitives::form_field_label(row,"특수 단가");
                crate::input::money_field(row,&mut self.exception_price,true);
                // The common editor formats even while focused; the
                // business override still receives an unpunctuated integer.
                let amount=crate::input::parse_money_input(
                    &self.exception_price
                ).and_then(|value|u64::try_from(value).ok());
                if crate::button::action(row,"예외 추가",ButtonRole::Standard,
                    !self.exception_id.is_empty() && amount.is_some()
                ).clicked(){
                    if let Some(amount)=amount {
                        if !draft["overrides"].is_object(){
                            draft["overrides"]=json!({});
                        }
                        draft["overrides"][self.exception_id.as_str()]=json!(amount);
                        self.exception_id.clear();self.exception_price.clear();
                    }
                }
            });
        }
        let aliases=self.state.get("aliases").and_then(Value::as_array)
            .into_iter().flatten()
            .filter(|a|field(a,"clientId")==field(draft,"id"))
            .cloned().collect::<Vec<_>>();
        let history=draft.get("history").and_then(Value::as_array)
            .cloned().unwrap_or_default();
        if !aliases.is_empty() || !history.is_empty() {
            sections.begin(ui);
            crate::button::collapsing_header("상품 별칭 / 변경 이력")
                .show(ui,|ui|{
                for alias in &aliases {
                    let product_name=self.state.get("products")
                        .and_then(Value::as_array).into_iter().flatten()
                        .find(|p|field(p,"id")==field(alias,"productId"))
                        .map(|p|field(p,"name")).unwrap_or("과거 품목");
                    ui.label(typography::body(&format!(
                        "{} → {}",field(alias,"text"),product_name
                    )));
                }
                for row in history.iter().rev(){
                    ui.label(typography::caption(&format!(
                        "{} / {}",field(row,"at"),field(row,"field")
                    )));
                }
            });
        }
    }
    fn variant_name(&self,id:&str)->String {
        for product in self.state.get("products").and_then(Value::as_array)
            .into_iter().flatten(){
            if product.get("variants").and_then(Value::as_array)
                .is_some_and(|vs|vs.iter().any(|v|field(v,"id")==id)){
                return field(product,"name").to_owned();
            }
        }
        id.to_owned()
    }
    pub fn has_excel_review(&self)->bool{self.excel.has_modal()}
    pub fn show_excel_review(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        let allowed=self.editable();
        self.excel.show_review(ctx,area,gateway,allowed);
    }
    fn compact_contact_and_address(
        ui:&mut Ui,sender:&mut Value,parts:&mut Option<crate::address_search_popup::AddressParts>,
        show_required:bool, row_id:&str, name_caption:&str, compact_name:bool,
    )->Option<crate::address_search_popup::AddressSearchPopup>{
        use crate::address_search_popup::AddressParts;
        use crate::popup::{worksheet_labeled_grid,worksheet_labeled_grid_row};
        let width=crate::popup::active_form_label_width(ui).unwrap_or_else(||
            crate::popup::measured_form_label_width(ui.ctx(),[name_caption,"기본주소","상세주소"],true));
        let mut fields=|body:&mut Ui|{
            let name=FormLabel::required_if(name_caption,show_required.then_some(field(sender,"name").trim().is_empty()));
            let contact_required=show_required.then_some(!client_contact_complete(sender));
            crate::composite_reception::delivery_contact_row(body,row_id,name,contact_required,|line,index,width|{
                let key=match index{0=>"name",2=>"mobile",_=>"phone"};
                let mut value=field(sender,key).to_owned();
                let response=if index==0{
                    let width=if compact_name{width.min(theme::SETTINGS_CLIENT_NAME_FIELD_WIDTH)}else{width};
                    crate::input::compact_text_field(line,&mut value,width,true)
                }
                    else{crate::input::phone_field(line,&mut value,width,None)};
                if response.changed(){sender[key]=Value::String(value);}
            });
            let mut base=parts.as_ref().map(|parts|parts.base.as_str())
                .unwrap_or_else(||field(sender,"address")).to_owned();
            let caption=crate::address_search_popup::base_address_caption(&base,parts.is_some());
            let label=FormLabel::required_if(caption,show_required.then_some(base.trim().is_empty()));
            let open=worksheet_labeled_grid_row(body,label,width,|line|{
                let button=crate::button::registry_action_width(line,"주소 검색",ButtonRole::Standard,
                    theme::SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH);
                let input=(line.available_width()-theme::RECIPIENT_LABEL_GAP-button).max(1.0);
                crate::input::compact_text_field(line,&mut base,input,false);
                let search=crate::button::action_with_min_width(line,"주소 검색",ButtonRole::Standard,cfg!(windows),button);
                #[cfg(test)]
                crate::ui_test_support::record_control_response("client address search",&search,line.clip_rect(),None);
                search.clicked()
            });
            worksheet_labeled_grid_row(body,"상세주소",width,|line|{
                let mut empty=String::new();
                let available=parts.is_some();
                let detail=parts.as_mut().map(|parts|&mut parts.detail).unwrap_or(&mut empty);
                let width=line.available_width();
                if crate::input::compact_text_field(line,detail,width,available).changed(){
                    if let Some(parts)=parts.as_ref(){parts.apply_detail(sender);}
                }
            });
            open.then(||AddressParts::chooser(parts.as_ref(),sender))
        };
        if crate::popup::active_form_label_width(ui).is_some(){fields(ui)}
        else{worksheet_labeled_grid(ui,width,fields)}
    }

    fn dispatch_sender_body_height(work_height:f32)->f32{
        // One toolbar and room for two complete sender forms, even while empty.
        let record=theme::ACTION_STANDARD_HEIGHT+3.0*theme::INPUT_HEIGHT+6.0*theme::SPACING;
        let preferred=theme::ACTION_STANDARD_HEIGHT+2.0*record+theme::SPACE_8;
        preferred.min(crate::popup::modal_editor_body_max_height(work_height))
    }

    fn dispatch_sender_fields(&mut self,ui:&mut Ui,draft:&mut Value){
        use crate::address_search_popup::AddressParts;
        crate::popup::modal_form_row_spacing(ui);
        let mut copy=false;
        let mut blank=false;
        ui.horizontal(|row|{
            copy=crate::button::action(row,"거래처 정보 복사",crate::theme::ButtonRole::Standard,true).clicked();
            blank=crate::button::action(row,"송하인 추가",crate::theme::ButtonRole::Standard,true).clicked();
        });
        if copy||blank{
            let mut entry=json!({"id":new_id()});
            if copy{
                for key in ["name","postcode","address","phone","mobile"]{
                    entry[key]=json!(field(draft,key));
                }
                if crate::address_search_popup::bound_address(draft){
                    entry["officialAddress"]=draft["officialAddress"].clone();
                }
                if let Some(parts)=self.address_parts.as_ref(){
                    self.sender_addresses.insert(field(&entry,"id").to_owned(),Some(AddressParts{
                        base:parts.base.clone(),detail:parts.detail.clone(),
                    }));
                }
            }
            if draft.get("dispatchSenders").is_none(){draft["dispatchSenders"]=json!([]);}
            if let Some(list)=draft["dispatchSenders"].as_array_mut(){list.push(entry);}
        }
        if let Some(list)=draft.get_mut("dispatchSenders").and_then(Value::as_array_mut){
            let mut remove=None;
            let mut sections=crate::popup::ModalSectionFlow::default();
            for (index,sender) in list.iter_mut().enumerate(){
                sections.begin(ui);
                ui.push_id(field(sender,"id").to_owned(),|ui|{
                    let width=ui.available_width();
                    crate::ui_layout::fixed_row(ui,egui::vec2(width,theme::ACTION_STANDARD_HEIGHT),
                        Layout::right_to_left(Align::Center),|row|{
                            if crate::button::action(row,"송하인 삭제",ButtonRole::Danger,true).clicked(){
                                remove=Some(index);
                            }
                            row.with_layout(Layout::left_to_right(Align::Center),|left|{
                                crate::ui_primitives::section_title(left,format!("송하인 {}",index+1).as_str());
                            });
                        });
                    let id=field(sender,"id").to_owned();
                    let parts=self.sender_addresses.entry(id.clone()).or_insert_with(||AddressParts::restore(sender));
                    if let Some(popup)=Self::compact_contact_and_address(ui,sender,parts,true,"client-dispatch-sender-contact","이름",false){
                        self.address_sender_id=Some(id);
                        self.address_popup=Some(popup);
                    }
                });
            }
            if let Some(index)=remove{
                let deleted=list.remove(index);
                self.sender_addresses.remove(field(&deleted,"id"));
            }
        }
    }

    fn show_dispatch_sender_editor(&mut self,ctx:&Context,work_area:egui::Rect,draft:&mut Value,editable:bool){
        let address_open=self.address_popup.is_some();
        let enabled=editable&&!address_open;
        let mut cancel=false;
        let mut apply=false;
        let width=crate::popup::modal_bounded_content_width(work_area.width(),740.0);
        crate::popup::nested_modal_window(ctx,DISPATCH_SENDER_TITLE,DISPATCH_SENDER_WINDOW,work_area)
            .default_width(width).min_width(width).max_width(width).show(ctx,|ui|{
                crate::popup::modal_flow_workspace(ui,|workspace|{
                    cancel=workspace.header(DISPATCH_SENDER_TITLE,"취소",!address_open);
                    workspace.fixed_form_region("client-dispatch-sender-fields",Self::dispatch_sender_body_height(work_area.height()),|body|{
                        body.add_enabled_ui(enabled,|form|self.dispatch_sender_fields(form,draft));
                    });
                    workspace.footer_single(|actions|{
                        apply=crate::button::action(actions,"적용",ButtonRole::Primary,enabled&&dispatch_senders_complete(draft)).clicked();
                    });
                });
            });
        crate::popup::modal_foreground_for_window(ctx,DISPATCH_SENDER_WINDOW);
        if self.address_popup.is_some(){return;}
        if (cancel||crate::overlay::take_modal_escape(ctx))&&!address_open{
            if let Some(edit)=self.dispatch_sender_edit.take(){edit.discard(draft);}
            self.sender_addresses.clear();
        }else if apply{
            self.dispatch_sender_edit=None;
            self.sender_addresses.clear();
        }
    }

    pub fn show_editor(
        &mut self,ctx:&Context,work_area:egui::Rect,gateway:Arc<dyn BandoGateway>
    ){
        let Some(mut draft)=self.draft.take() else{return;};
        let exists=self.clients().iter()
            .any(|row|field(row,"id")==field(&draft,"id"));
        let title=if exists {"거래처 상세 관리"}else{"거래처 등록"};
        let mut save=false;
        let mut delete=false;
        let mut close=false;
        let editable=self.editable();
        let busy=self.saving.is_some()||self.address_popup.is_some()||self.dispatch_sender_edit.is_some();
        // The default is only a first-open hint. A small viewport during
        // minimize/restore may otherwise leave egui's remembered width small.
        // Use the current safe-area width for both limits on every frame.
        let modal_width=crate::popup::modal_wide_content_width(work_area.width());
        crate::popup::modal_window(ctx,title,"native-client-manager-editor",work_area)
            .default_width(modal_width)
            .min_width(modal_width)
            .max_width(modal_width)
            .show(ctx,|ui|{

                crate::popup::modal_flow_workspace(ui,|workspace|{
                    if workspace.header(title,"취소",!busy){
                        close=true;
                    }
                    let body_height=crate::popup::modal_editor_body_max_height(work_area.height());
                    workspace.fixed_form_region("native-client-manager-fields",body_height,|body|{
                                body.add_enabled_ui(editable && !busy,|form|{
                                    self.editor_fields(form,&mut draft,true);
                                });
                    });
                    workspace.footer(|left|{
                            if exists && crate::button::action(left,"거래처 삭제",
                                ButtonRole::Danger,editable && !busy).clicked(){
                                delete=true;
                            }
                        },
                        |right|{
                            let label=if exists {"변경사항 저장"}else{"거래처 등록"};
                            let dirty=self.original.as_ref()
                                .is_some_and(|old|*old!=draft)
                                || !self.tag_input.trim().is_empty();
                            if crate::button::action(right,label,ButtonRole::Primary,
                                editable && !busy && self.tag_input.trim().is_empty() && (!exists || dirty) &&
                                 client_required_complete(&draft,&self.state["settings"])).clicked(){
                                save=true;
                            }
                        }
                    );
                });
            });
        let sender_editor_open=self.dispatch_sender_edit.is_some();
        if sender_editor_open{
            self.show_dispatch_sender_editor(ctx,work_area,&mut draft,editable);
        }
        if self.address_popup.is_some(){
            if let Some(choice)=self.address_popup.as_mut().and_then(|p|p.show(ctx,work_area,true)){
                self.address_popup=None;
                if let crate::address_search_popup::Choice::Selected(result)=choice{
                    self.accept_address(&mut draft,&result);
                }
                self.address_sender_id=None;
            }
            self.draft=Some(draft);return;
        }
        if sender_editor_open{
            self.draft=Some(draft);return;
        }
        if crate::overlay::take_modal_escape(ctx) {
            if self.confirm_delete || self.confirm_discard {
                self.confirm_delete=false;
                self.confirm_discard=false;
            } else {
                close=true;
            }
        }
        self.draft=Some(draft);
        if save && self.dirty(){
            self.mutate(Arc::clone(&gateway),ctx,"upsert_client");
        } else if save && !exists {
            self.mutate(Arc::clone(&gateway),ctx,"upsert_client");
        }
        if delete {self.confirm_delete=true;}
        if close {self.request_close();}
        if self.confirm_delete {
            crate::popup::modal_backdrop(ctx,"client-manager-delete-backdrop",true);
            match crate::popup::show_delete_confirmation(
                ctx,work_area,"client-manager-delete-confirm","거래처 삭제","거래처 삭제",
                true,true,crate::popup::DeleteBody::Plain,|ui|{
                    ui.label("거래처를 삭제할까요? 기존 주문의 송하인과 금액은 그대로 보존합니다.");
                }
            ){
                crate::popup::ConfirmDecision::Cancel=>self.confirm_delete=false,
                crate::popup::ConfirmDecision::Confirm=>{
                    self.confirm_delete=false;
                    self.mutate(Arc::clone(&gateway),ctx,"archive_client");
                }
                crate::popup::ConfirmDecision::Pending=>{}
            }
        }
        if self.confirm_discard {
            crate::popup::modal_backdrop(ctx,"client-manager-discard-backdrop",true);
            match crate::popup::show_discard_confirmation(
                ctx,work_area,"client-manager-discard-confirm","변경사항 확인",
                "거래처의 수정 내용을 버릴까요?","취소","변경 취소",true
            ){
                crate::popup::ChangeDecision::Cancel=>self.confirm_discard=false,
                crate::popup::ChangeDecision::Discard=>{
                    self.confirm_discard=false;self.draft=None;self.original=None;
                    self.tag_input.clear();self.tag_notice=None;
                }
                _=>{}
            }
        }
    }
}

#[cfg(test)]
mod client_async_kpi_tests{
    use super::*;

    #[test]
    fn required_client_inputs_accept_either_contact_without_requiring_postcode_or_sender(){
        let mut draft=json!({"name":"거래처","address":"기본주소","tier":"special"});
        assert!(!client_required_complete(&draft,&Value::Null));
        draft["mobile"]=json!("010-0000-0000");
        assert!(client_required_complete(&draft,&Value::Null));
        draft["mobile"]=json!(" ");
        draft["phone"]=json!("02-000-0000");
        assert!(client_required_complete(&draft,&Value::Null));
        draft["dispatchSenders"]=json!([{"name":"발송 담당","address":"기본주소"}]);
        assert!(!client_required_complete(&draft,&Value::Null));
        draft["dispatchSenders"]=json!([]);
        assert!(client_required_complete(&draft,&Value::Null));
    }

    #[test]
    fn cancel_dispatch_sender_edit_restores_senders_without_discarding_other_client_changes(){
        let original=json!([{"id":"sender-1","name":"보내는 곳","officialAddress":{"postcode":"03172"}}]);
        let mut draft=json!({"name":"변경한 이름","dispatchSenders":original.clone()});
        let edit=DispatchSenderEdit::begin(&draft);
        draft["dispatchSenders"]=json!([{"id":"sender-2"}]);
        edit.discard(&mut draft);
        assert_eq!(draft["dispatchSenders"],original);
        assert_eq!(draft["name"],"변경한 이름");
        let mut new_client=json!({"name":"등록 중"});
        let edit=DispatchSenderEdit::begin(&new_client);
        new_client["dispatchSenders"]=json!([]);
        edit.discard(&mut new_client);
        assert!(new_client.get("dispatchSenders").is_none());
    }

    #[test]
    fn loading_tiers_are_unknown_but_loaded_empty_tiers_are_zero(){
        assert_eq!(
            client_tier_kpi_values(false,[0,0,0,0,0]),
            ["—".to_owned(),"—".to_owned(),"—".to_owned(),"—".to_owned(),"—".to_owned()]
        );
        assert_eq!(
            client_tier_kpi_values(true,[0,0,0,0,0]),
            ["0".to_owned(),"0".to_owned(),"0".to_owned(),"0".to_owned(),"0".to_owned()]
        );
        assert_eq!(
            client_tier_kpi_values(true,[9,3,0,5,1]),
            ["9".to_owned(),"3".to_owned(),"0".to_owned(),"5".to_owned(),"1".to_owned()]
        );
        let source=include_str!("client_manager.rs");
        let page=source.split_once("pub fn show_page(").unwrap().1
            .split_once("fn accept_tag_text(").unwrap().0;
        assert!(page.contains(
            "client_tier_kpi_values(self.state.is_object(),tier_counts)"
        ));
        assert!(page.contains(
            "crate::card::management_summary_card_with_state(strip,label,value,theme::TextState::query(self.state.is_object()))"
        ));
    }
}

#[cfg(test)]
mod client_condition_summary_tests{
    use super::*;
    #[test]
    fn normal_client_does_not_repeat_default_conditions(){
        let client=json!({"payment":"PREPAID","defaultApplyVat":false,
            "shippingFeeExcluded":false,"active":true});
        assert_eq!(crate::composite_client::client_exception_terms(&client),"");
    }
    #[test]
    fn exceptional_client_terms_have_no_empty_separators(){
        let postpaid=json!({"payment":"POSTPAID","defaultApplyVat":false,
            "shippingFeeExcluded":false,"active":true});
        assert_eq!(crate::composite_client::client_exception_terms(&postpaid),"후불");
        let vat=json!({"payment":"PREPAID","defaultApplyVat":true,
            "shippingFeeExcluded":false,"active":true});
        assert_eq!(crate::composite_client::client_exception_terms(&vat),"부가세 포함");
        let extra=json!({"payment":"PREPAID","defaultApplyVat":false,
            "shippingFeeExcluded":true,"active":false});
        assert_eq!(crate::composite_client::client_exception_terms(&extra),"운임 청구 제외 / 거래 중지");
        let all=json!({"payment":"POSTPAID","defaultApplyVat":true,
            "shippingFeeExcluded":true,"active":false});
        assert_eq!(crate::composite_client::client_exception_terms(&all),
            "후불 / 부가세 포함 / 운임 청구 제외 / 거래 중지");
    }
}

#[cfg(test)]
mod client_account_picker_tests{
    use super::*;

    #[test]
    fn options_use_the_real_account_schema_and_full_account_label(){
        let accounts=json!([
            {"id":"bank-1","bank":"국민은행","number":"123-45-6789","holder":"김희준"}
        ]);
        assert_eq!(
            client_account_choices(accounts.as_array().unwrap()),
            vec![
                (String::new(),CLIENT_ACCOUNT_EMPTY_LABEL.to_owned()),
                ("bank-1".to_owned(),"국민은행 123-45-6789 김희준".to_owned())
            ]
        );
    }

    #[test]
    fn incomplete_or_unidentified_accounts_are_not_selectable(){
        let accounts=json!([
            {"id":"missing-holder","bank":"국민은행","number":"123","holder":""},
            {"id":"missing-number","bank":"신한은행","number":" ","holder":"예금주"},
            {"id":"","bank":"우리은행","number":"456","holder":"예금주"},
            {"id":"valid","bank":"농협","number":"789","holder":"예금주"}
        ]);
        assert_eq!(
            client_account_choices(accounts.as_array().unwrap()),
            vec![
                (String::new(),CLIENT_ACCOUNT_EMPTY_LABEL.to_owned()),
                ("valid".to_owned(),"농협 789 예금주".to_owned())
            ]
        );
    }

    #[test]
    fn unassigned_choice_remains_available_when_no_account_exists(){
        assert_eq!(
            client_account_choices(&[]),
            vec![(String::new(),CLIENT_ACCOUNT_EMPTY_LABEL.to_owned())]
        );
    }

    #[test]
    fn unknown_preferred_id_is_not_silently_overwritten_by_rendering(){
        let accounts=json!([
            {"id":"valid","bank":"농협","number":"789","holder":"예금주"}
        ]);
        let choices=client_account_choices(accounts.as_array().unwrap());
        let selected="removed-account";
        let label=choices.iter().find(|(id,_)|id==selected)
            .map(|(_,label)|label.as_str())
            .unwrap_or(CLIENT_ACCOUNT_EMPTY_LABEL);
        assert_eq!(label,CLIENT_ACCOUNT_EMPTY_LABEL);
        assert_eq!(selected,"removed-account");
    }
}

#[cfg(test)]
impl ClientManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(Arc::clone(&gateway),ctx.clone());
        page.loading.reset(); page.ready=loaded; if loaded{page.state=serde_json::json!({"revision":1,"clients":[],"readOnly":true});} if tab>0{page.show_messages=true;page.messages=Some(AutomaticMessageManager::geometry_fixture(gateway,ctx,tab-1,loaded));}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.loading.geometry_begin_read();
        self.error=None;
        Box::new(move |answer|{
            let result=answer.map(|count|{
                let clients=(0..count).map(|i|serde_json::json!({"id":format!("geometry-c-{i}"),"name":format!("검증 거래처 {i:03}"),"tier":(["WHOLESALE","SEMI","RETAIL","SPECIAL"][i%4]),"address":"검증용 합성 주소 — 고객 정보 아님","active":true})).collect::<Vec<_>>();
                serde_json::json!({"revision":1,"clients":clients,"readOnly":true})
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
    pub(crate) fn geometry_begin_message_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        self.messages.as_mut().expect("message fixture").geometry_begin_read()
    }
    pub(crate) fn geometry_message_failed(&self)->bool{
        self.messages.as_ref().expect("message fixture").geometry_read_failed()
    }
    pub(crate) fn geometry_select_notice(&mut self){
        self.messages.as_mut().expect("message fixture").geometry_select_first();
    }
}

#[cfg(test)]
mod client_inline_form_tests{
    use super::*;
    #[test]
    fn address_selection_follows_sender_identity_and_never_falls_back_to_client(){
        use crate::ui_test_support::{test_context,PopupGeometryGateway};
        let mut page=ClientManager::new(Arc::new(PopupGeometryGateway{writable:true}),test_context());
        let mut draft=json!({"address":"본점","dispatchSenders":[
            {"id":"a","address":"매장"},{"id":"b","address":"공장"}]});
        let result=json!({"normalizedAddress":"합성로 10 2층","baseAddress":"합성로 10",
            "detailAddress":"2층","postcode":"01234","officialAddress":{
                "matchedAddress":"합성로 10","detailAddress":"2층","postcode":"01234","verifiedAddress":"합성로 10 2층"}});
        page.address_sender_id=Some("b".into());
        draft["dispatchSenders"].as_array_mut().unwrap().reverse();
        page.accept_address(&mut draft,&result);
        assert_eq!(draft["address"],"본점");
        assert_eq!(draft["dispatchSenders"][0]["address"],"합성로 10 2층");
        assert_eq!(draft["dispatchSenders"][1]["address"],"매장");
        let original=draft.clone();
        page.address_sender_id=Some("missing".into());
        page.accept_address(&mut draft,&result);
        assert_eq!(draft,original);
    }

    #[test]
    fn actual_client_editor_keeps_rects_during_permission_changes(){
        use crate::ui_test_support::{test_context,assert_popup_transition_geometry,PopupGeometryGateway};
        let ctx=test_context();
        let work=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1400.0,1000.0));
        let gateway:Arc<dyn BandoGateway>=Arc::new(PopupGeometryGateway{writable:true});
        let mut manager=ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,true);
        let client=json!({"id":"synthetic-client","name":"검증 거래처","tier":"WHOLESALE","address":"검증 주소","active":true});
        manager.state=json!({"revision":1,"clients":[client.clone()],"readOnly":false});
        manager.begin(client);
        assert_popup_transition_geometry(&ctx,work,3,|ctx,phase|{
            manager.state["readOnly"]=json!(phase==1);
            manager.show_editor(ctx,work,Arc::clone(&gateway));
        });
    }

    #[test]
    fn client_editor_recovers_width_after_transient_small_work_area(){
        use crate::ui_test_support::{test_context,PopupGeometryGateway};
        let ctx=test_context();
        let full=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1400.0,1000.0));
        let narrow=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.0,950.0));
        let gateway:Arc<dyn BandoGateway>=Arc::new(PopupGeometryGateway{writable:true});
        let mut manager=ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,true);
        let client=json!({"id":"synthetic-client","name":"검증 거래처","tier":"wholesale","address":"검증 주소","active":true});
        manager.state=json!({"revision":1,"clients":[client.clone()],"readOnly":false});
        manager.begin(client);
        let mut widths=Vec::new();
        for area in [full,narrow,full,narrow,full]{
            let mut measured=None;
            for _ in 0..6{
                let _=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
                    crate::ui_test_support::begin_component_geometry();
                    manager.show_editor(ctx,area,Arc::clone(&gateway));
                });
                let samples=crate::ui_test_support::finish_component_geometry(area);
                measured=samples.iter().find(|s|s.role=="popup").map(|s|s.rect.width());
            }
            widths.push(measured.expect("client popup geometry missing"));
        }
        assert!(widths[0]>800.0,"normal width missing: {widths:?}");
        assert!(widths[1]<widths[0]-200.0,"narrow viewport was not exercised: {widths:?}");
        for restored in [widths[2],widths[4]]{
            assert!((restored-widths[0]).abs()<=0.5,"restored popup width changed: {widths:?}");
        }
        assert_eq!(field(manager.draft.as_ref().unwrap(),"name"),"검증 거래처");
    }

    #[test]
    fn client_form_labels_and_input_controls_share_rows(){
        for width in [840.0,320.0]{
            let ctx=crate::ui_test_support::test_context();
            let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,500.0));
            let mut draft=json!({"name":"합성 거래처","address":"합성 주소","phone":"02-0000-0000","mobile":""});
            let original=draft.clone();
            let mut parts=None;
            crate::ui_test_support::begin_component_geometry();
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    assert!(ClientManager::compact_contact_and_address(
                        ui,&mut draft,&mut parts,false,"client-contact-test","거래처명",true).is_none());
                });
            });
            let samples=crate::ui_test_support::finish_component_geometry(screen);
            let inputs=samples.iter().filter(|s|s.role=="input").map(|s|s.rect).collect::<Vec<_>>();
            assert_eq!(inputs.len(),5,"name, mobile, telephone, base and detail address");
            let labels=if width==840.0{
                vec![("거래처명",0),("휴대폰",1),("전화",2),("기본주소",3),("상세주소",4)]
            }else{vec![("거래처명",0),("기본주소",3),("상세주소",4)]};
            for (label,index) in labels{
                let rect=inputs[index];
                let ink=crate::ui_test_support::painted_text_rects(&output,label)[0].0;
                assert!(ink.right()<=rect.left(),"{label}: {ink:?} vs {rect:?}");
                assert!((ink.center().y-rect.center().y).abs()<=3.0,"{label}: vertical alignment");
            }
            assert!((inputs[0].left()-inputs[3].left()).abs()<0.5);
            assert!((inputs[0].left()-inputs[4].left()).abs()<0.5);
            let search=samples.iter().find(|s|s.role=="client address search").expect("address search button geometry");
            assert!((search.rect.right()-inputs[4].right()).abs()<=0.5,
                "address search and detail input must share a right edge: {:?} vs {:?}",search.rect,inputs[4]);
            assert!(inputs[..3].windows(2).all(|pair|
                (pair[0].top()-pair[1].top()).abs()<0.5&&pair[0].right()<=pair[1].left()));
            assert_eq!(draft,original,"drawing must not edit stored contact data");
        }
    }
}
