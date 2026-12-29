//! React SettingsView + SettingsPanel native UI. Controls, field keys,
 //! section order, dirty-tab guard and CAS saves match the original React
 //! implementation. The shared theme/components own visual tokens.
use crate::{gateway::BandoGateway, settings_store, theme::{self,ButtonRole}, typography};
use crate::ui_primitives::FormLabel;
use eframe::egui::{self,Align,Context,Layout,Ui};
use serde_json::{json,Map,Value};
use std::{sync::{mpsc::{self,Receiver},Arc},thread};
#[path="account_fields.rs"]
mod account_fields;
#[path="settings_registry.rs"]
mod settings_registry;
#[path="settings_catalog.rs"]
mod settings_catalog;
#[path="settings_layout.rs"]
pub(crate) mod settings_layout;
use settings_layout::{FieldRow,FormTextRole,FormSelectionRole};
#[path="settings_vat.rs"]
mod settings_vat;

#[derive(Copy,Clone,Eq,PartialEq)]
pub enum SettingsTab { Basic, Catalog, Accounts, Senders, Channels, Files, System, Origins }
impl SettingsTab{
    // Display order follows the approved setup workflow; fixture indices retain their historical meaning.
    const DISPLAY_ORDER:[Self;8]=[Self::Basic,Self::Catalog,Self::Accounts,Self::Senders,Self::Origins,Self::Channels,Self::Files,Self::System];
    #[cfg(test)]
    const ALL:[Self;8]=[Self::Basic,Self::Catalog,Self::Accounts,Self::Senders,Self::Channels,Self::Files,Self::System,Self::Origins];
    fn page_role(self)->settings_layout::PageRole{
        match self{
            Self::Basic|Self::Files|Self::System=>settings_layout::PageRole::Form,
            Self::Accounts|Self::Origins|Self::Senders|Self::Catalog|Self::Channels=>settings_layout::PageRole::Registry,
        }
    }
    fn label(self)->&'static str {
        match self {
            Self::Basic=>"기본 설정",Self::Catalog=>"상품군 관리",Self::Accounts=>"계좌 관리",
            Self::Senders=>"송하인 관리",Self::Channels=>"판매 경로 관리",Self::Files=>"파일 관리",
            Self::System=>"시스템",Self::Origins=>"입출고지 관리"
        }
    }
}

#[derive(Clone,Copy,Eq,PartialEq)]
enum SaveKind{Regular,Scale}
type Pending=Receiver<Result<Value,String>>;
use crate::address_search_popup::{AddressParts,AddressSearchPopup,Choice};

enum SenderModalKind{Edit,LegacyEdit,Transfer{source:String,counts:[usize;3],selected:[bool;3],new_mode:bool,choice:String}}
struct SenderModal{
    kind:SenderModalKind,row:Value,notice:String,
}
impl SenderModal{
    fn edit(row:Value)->Self{Self{kind:SenderModalKind::Edit,row,notice:String::new()}}
    fn legacy_edit(row:Value)->Self{Self{kind:SenderModalKind::LegacyEdit,row,notice:String::new()}}
    fn transfer(source:String,counts:[usize;3])->Self{Self{
        kind:SenderModalKind::Transfer{source,counts,selected:counts.map(|n|n>0),new_mode:false,choice:String::new()},
        row:json!({}),notice:String::new(),
    }}
}
use bando_data_access::native_rules::sender_profile::{sender_identity,sender_address,legacy_sender_row,sender_complete};
fn sender_caption(row:&Value)->String{
    let alias=field(row,"alias");
    let name=field(row,"name");
    if alias.trim().is_empty(){name}else{format!("{name} ({alias})")}
}
struct DirectoryDetail{
    active:bool,current:bool,counts:[usize;3],
    delete_reason:Option<String>,toggle_reason:Option<String>,
    transfer_reason:Option<Option<&'static str>>,
}
impl DirectoryDetail{
    fn draw(&self,ui:&mut Ui,blocked:Option<&str>)->Option<settings_layout::DetailAction>{
        settings_layout::detail_actions(ui,self.active,
            self.transfer_reason.map(|reason|blocked.or(reason)),
            blocked.or(self.toggle_reason.as_deref()),blocked.or(self.delete_reason.as_deref()))
    }
}
struct AccountTransfer{
    source:String,revision:u64,counts:Option<[usize;3]>,selected:[bool;3],
    new_mode:bool,input:Value,choice:String,error:Option<String>,pending:Option<Pending>,
}

struct DispatchTransfer{
    source:String,revision:u64,counts:[usize;6],selected:[bool;5],choice:String,
}
struct ChannelModal{row:Value,opening_row:Option<Value>,confirm_discard:bool,#[cfg(test)] other_platform:bool,business_locked:bool,
    tab:usize,unlocked_tab:usize,last_rendered_tab:Option<usize>,vat_example:settings_vat::VatExampleDisclosure,parcel_freight_draft:Value,parcel_sender_draft:Option<String>,#[cfg(test)] tab_reveal_started:Option<f64>,
    amount_manager:Option<crate::freight_manager::FreightManager>,amount_management_open:bool,
    pending_direct_tariff:bool,intake_committed:bool,intake_kind:String,registration_committed:bool,
    product_vat:settings_vat::InterviewAnswers, freight_vat:settings_vat::InterviewAnswers,
    locations_committed:bool, default_location_answered:bool, free_parcel_answered:bool, free_parcel_minimum_confirmed:bool, account_answered:bool}
// Clock time belongs to the draft's availability transition, never the
// active tab. A fresh editor with all tabs available has no start time.
#[cfg(test)]
const CHANNEL_TAB_REVEAL_SECONDS:f64=0.5;
#[cfg(test)]
fn channel_tab_reveal_progress(started:f64,now:f64)->Option<f32>{
    let time=((now-started)/CHANNEL_TAB_REVEAL_SECONDS).clamp(0.0,1.0) as f32;
    (time<1.0).then(||1.0-(1.0-time).powi(3))
}
fn channel_current_policy(row:&Value)->bool{
    row["policy"]["version"].as_u64()==Some(bando_data_access::native_rules::sales_channel_policy::CURRENT_VERSION)
}
impl ChannelModal{
    fn has_unsaved_changes(&self)->bool{
        let Some(opening)=self.opening_row.as_ref()else{return false;};
        if self.parcel_sender_draft.as_deref().is_some_and(|id|!id.is_empty()&&opening["senderId"].as_str()!=Some(id)){return true;}
        if opening==&self.row{return false;}
        // An erased field and an initially absent empty field display the same draft.
        let comparable=|source:&Value|{
            let mut row=source.clone();
            for key in ["name","customerDisplayName","mallId","shopNo","onlineMallName"]{
                if field(&row,key).trim().is_empty(){
                    if let Some(object)=row.as_object_mut(){object.remove(key);}
                }
            }
            row
        };
        comparable(opening)!=comparable(&self.row)
    }
    fn from_row(row:Value,business_locked:bool)->Self{
        let pending=bando_data_access::native_rules::sales_channel_policy::pending_legacy_intake_route(&row)
            .or_else(||crate::business_state::bando_first_install_template(&row)).map(str::to_owned);
        #[cfg(test)]
        let platform=bando_data_access::sales_channel_platform_key(&row);
        #[cfg(test)]
        let other_platform=!platform.is_empty()&&!matches!(platform.as_str(),"b2b"|"kakao")&&
            !bando_data_access::CURRENT_PLATFORMS.iter().any(|(key,_)|*key==platform.as_str());
        let intake_committed=!interview_sources(&row).is_empty();
        let existing=row["id"].as_str().is_some_and(|id|!id.is_empty());
        let account_answered=existing||!field(&row,"accountId").is_empty();
        let parcel_sender_draft=row["senderId"].as_str().filter(|id|!id.trim().is_empty()).map(str::to_owned);
        let mut modal=Self{row,opening_row:None,confirm_discard:false,#[cfg(test)] other_platform,business_locked,
            tab:0,unlocked_tab:0,last_rendered_tab:None,vat_example:Default::default(),parcel_freight_draft:Value::Null,parcel_sender_draft,#[cfg(test)] tab_reveal_started:None,amount_manager:None,amount_management_open:false,
            pending_direct_tariff:pending.as_deref()==Some(bando_data_access::native_rules::sales_channel_policy::LEGACY_DIRECT_ROUTE),intake_committed,intake_kind:String::new(),registration_committed:existing,
            product_vat:settings_vat::InterviewAnswers::new(existing),
            freight_vat:settings_vat::InterviewAnswers::new(existing),
            locations_committed:existing,default_location_answered:existing,free_parcel_answered:existing,free_parcel_minimum_confirmed:existing,account_answered};
        if let Some(key)=pending{
            // Prepare the existing editor draft, not the stored row. Cancel
            // retains the unconfigured registration and its stable identity.
            let mut template=Self::new();
            template.prepare_legacy_intake_draft(&key);
            modal.row["policy"]=template.row["policy"].clone();
            if key=="AGENCY"{channel_set_transaction(&mut modal.row,"B2B");apply_channel_sender_choice(&mut modal.row,"client");}
            else if !field(&modal.row,"senderId").trim().is_empty(){
                let selected=format!("registered:{}",field(&modal.row,"senderId"));
                apply_channel_sender_choice(&mut modal.row,&selected);
            }
        }
        modal
    }
    fn from_registry_row(mut row:Value,business_locked:bool,settings:&Value)->Self{
        use bando_data_access::native_rules::sales_channel_policy::{pending_legacy_intake_route,LEGACY_DIRECT_ROUTE};
        // A sender may have been registered after the first upgrade.
        // Only an unconfigured migrated company-sender route may reuse it.
        if matches!(pending_legacy_intake_route(&row),Some("DEALER"|LEGACY_DIRECT_ROUTE))&&
            row.get("senderId").is_none_or(|v|v.is_null()||v.as_str().is_some_and(|id|id.trim().is_empty())){
            if let Some(id)=bando_data_access::native_rules::sender_profile::selectable_legacy_sender_id(settings){
                row["senderId"]=json!(id);
            }
        }
        let mut modal=Self::from_row(row,business_locked);
        modal.prepare_current_policy_draft();
        let locations=settings["dispatchLocations"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let _=bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods(&mut modal.row,locations);
        modal
    }
    fn apply_legacy_direct_tariff_default(&mut self,records:&Value){
        if !std::mem::take(&mut self.pending_direct_tariff){return;}
        use bando_data_access::native_rules::amount_freight::{selectable_amount_tariff,LEGACY_DIRECT_TARIFF_ID,LEGACY_DIRECT_TARIFF};
        if self.row["policy"]["transactionType"]!="B2C"||!channel_uses_parcel_policy(&self.row)||
            !self.row["policy"]["freight"].is_null(){return;}
        // The reserved identity and unchanged old rate are both required.
        // An edited, missing, inactive or ambiguous rate needs a selection.
        if selectable_amount_tariff(&json!({"amountTariffs":records}),LEGACY_DIRECT_TARIFF_ID)
            .is_ok_and(|tariff|tariff==Some(LEGACY_DIRECT_TARIFF)){
            self.row["policy"]["freight"]=json!({"kind":"REGISTERED_TARIFF","tariffId":LEGACY_DIRECT_TARIFF_ID});
        }
    }
    fn new_registration()->Self{
        let mut modal=Self::new();
        modal.row["active"]=json!(true);
        modal.row["showInReception"]=json!(true);
        modal
    }
    fn new()->Self{
        // New policies are registered inactive before explicit activation.
        // Transaction, price, fulfillment, sender and freight require explicit choices.
        Self::from_row(json!({"active":false,"showInReception":false,
            "policy":{"version":bando_data_access::native_rules::sales_channel_policy::CURRENT_VERSION,
                "transactionType":null,"fulfillmentMethod":null,"pricing":null,
                "sender":null,"freight":null,"vat":{"enabled":false,"rateBps":1000,"lineRules":{"itemInputIncluded":false,"freightInputIncluded":false,"itemDefaultIncluded":false,"freightDefaultIncluded":false,"chargeByTradeMode":true}}}}),false)
    }
    // Explicit draft only; preserve the stored identity and the existing CAS.
    fn can_prepare_current_policy_draft(&self)->bool{
        !self.business_locked&&self.row["active"]==false&&
            !field(&self.row,"id").trim().is_empty()&&self.row.get("policy").is_none()
    }
    fn prepare_current_policy_draft(&mut self){
        if !self.can_prepare_current_policy_draft(){return;}
        let template=Self::new();
        self.row["policy"]=template.row["policy"].clone();
        self.tab=0;
    }
    // Reuse the approved workflow for a migration or a fresh Bando preset.
    fn refresh_interview_sender(&mut self,kind:&str){
        interview_sender(&mut self.row,kind);
        if kind=="AGENCY"{self.parcel_sender_draft=None;return;}
        if !matches!(kind,"DEALER"|"RETAIL")||!channel_uses_parcel_policy(&self.row){return;}
        if let Some(id)=self.parcel_sender_draft.as_deref(){
            if id.is_empty(){
                self.row.as_object_mut().expect("channel row").remove("senderId");
            }else{
                self.row["senderId"]=json!(id);
            }
        }
    }
    fn prepare_legacy_intake_draft(&mut self,key:&str){
        use bando_data_access::native_rules::sales_channel_policy::current_legacy_template_policy;
        if let Ok(defaults)=current_legacy_template_policy(key).and_then(|policy|policy.to_value()){
            self.row["policy"]=defaults;
            // The editor selects a real sender and waits for an exact
            // registered direct tariff; template defaults alone are not proof.
            self.row["policy"]["sender"]=Value::Null;
            if self.row["policy"]["freight"]!="DELIVERY_GROUP"{self.row["policy"]["freight"]=Value::Null;}
        }
    }
}

const INTAKE_SOURCE_CHOICES: [(&str,&str);10] = [
    ("kakao","카카오톡"),("sms","문자"),("phone","전화"),("in_person","대면"),
    ("paper","종이 쪽지"),("email","이메일"),("order_document","발주서"),
    ("cafe24","카페24"),("smartstore","네이버 스마트스토어"),("coupang","쿠팡"),
];
const INTERVIEW_ROUTE_CHOICES: [(&str,&str,&str);3] = [
    ("DEALER","거래처가 주문하고, 상품은 거래처 주소로 납품합니다.","대리점 납품"),
    ("AGENCY","거래처가 주문하고 상품은 고객에게 보냅니다.","대리발송"),
    ("RETAIL","소비자가 주문하고, 소비자에게 상품을 보냅니다.","직접발송"),
];
fn interview_order_type(row:&Value)->String{
    if let Some(kind)=row["policy"]["orderType"].as_str(){return kind.to_owned();}
    match (row["policy"]["transactionType"].as_str(),row["policy"]["sender"].as_str()){
        (Some("B2C"),_)=>"RETAIL".into(),
        (Some("B2B"),Some("RECOGNIZED_CLIENT"))=>"AGENCY".into(),
        (Some("B2B"),_)=>"DEALER".into(),
        _=>String::new(),
    }
}
fn interview_sources(row:&Value)->Vec<String>{
    if let Some(sources)=row["intakeSources"].as_array(){
        return sources.iter().filter_map(Value::as_str).map(str::to_owned).collect();
    }
    let platform=bando_data_access::sales_channel_platform_key(row);
    match platform.as_str(){
        ""=>vec![],
        "b2b"=>vec!["order_document".into()],
        "offline"=>vec!["in_person".into()],
        key if INTAKE_SOURCE_CHOICES.iter().any(|(candidate,_)|*candidate==key)=>vec![platform],
        _=>vec!["other".into()],
    }
}
fn adopt_interview_sources(row:&mut Value){
    if row.get("intakeSources").is_some(){return;}
    let sources=interview_sources(row);
    if !sources.is_empty(){row["intakeSources"]=json!(sources);}
}
fn interview_name_suggestion(row:&Value)->String{
    let kind=interview_order_type(row);
    let Some((_,_,base))=INTERVIEW_ROUTE_CHOICES.iter().find(|(key,_,_)|*key==kind)else{return String::new();};
    let sources=interview_sources(row);
    if let [source]=sources.as_slice(){
        if let Some((_,label))=INTAKE_SOURCE_CHOICES.iter().find(|(key,_)|*key==source){
            return format!("{label} {base}");
        }
    }
    (*base).into()
}
fn interview_sender(row:&mut Value,kind:&str){
    if !channel_uses_parcel_policy(row){
        row["policy"]["sender"]=Value::Null;
        row.as_object_mut().expect("channel row").remove("senderId");
        return;
    }
    if kind=="AGENCY"{
        row["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
        row.as_object_mut().expect("channel row").remove("senderId");
    }else{
        row["policy"]["sender"]=json!("REGISTERED_SENDER");

    }
    if row["policy"]["freight"].is_null(){
        row["policy"]["freight"]=json!("DELIVERY_GROUP");
    }
}
#[cfg(test)]
#[test]
fn interview_agency_uses_recognized_sender_without_invalid_reference(){
    let settings=json!({"dispatchLocations":[{"id":"FACTORY","active":true,"fulfillmentMethods":["PARCEL"]}]});
    let mut row=ChannelModal::new().row;
    row["intakeSources"]=json!(["kakao","sms"]);
    row["policy"]["orderType"]=json!("AGENCY");
    row["policy"]["pricing"]=json!("MANUAL_QUOTE");
    channel_set_transaction(&mut row,"B2B");
    row["dispatchLocationIds"]=json!(["FACTORY"]);
    row["defaultDispatchLocationId"]=json!("FACTORY");
    row["senderId"]=json!("old-sender");
    bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods(
        &mut row,settings["dispatchLocations"].as_array().unwrap()).unwrap();
    interview_sender(&mut row,"AGENCY");
    assert_eq!(row["policy"]["sender"],"RECOGNIZED_CLIENT");
    assert!(row.get("senderId").is_none());
    bando_data_access::validate_channel_policy_refs(&settings,&row).unwrap();
}
fn interview_dropdown<'a>(ui:&mut Ui,id:&str,prefix:impl Into<crate::dropdown::SentencePrefix<'a>>,question:&str,selected:&mut String,choices:&[(String,String)],unavailable:Option<&str>){
    let prefix=prefix.into();
    let caption=choices.iter().find(|(key,_)|key==selected).map(|(_,name)|name.as_str()).unwrap_or(question);
    let width=choices.iter().map(|(_,text)|text.as_str()).chain(std::iter::once(question)).chain(unavailable).map(|text|
        typography::management_control_text_galley(ui,text,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)).size().x
    ).fold(0.0,f32::max)+2.0*theme::SPACE_24;
    let room=ui.available_width();
    let prefix_width=prefix.galley(ui,
        theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)).size().x;
    let wrap=prefix_width+ui.spacing().item_spacing.x+width>room;
    ui.push_id(id,|ui|{
        if wrap{crate::dropdown::management_sentence_text(ui,prefix);}
        settings_layout::selection_sentence(ui,if wrap{"".into()}else{prefix},"",|line|{
            let width=width.min(line.available_width());
            crate::dropdown::management_dropdown(line,caption,width,true,|menu|{
                let render_option=|ui:&mut Ui,value:&mut String,key:String,label:&str|{
                    crate::dropdown::management_dropdown_option(ui,value,key,label);
                };
                if let Some(label)=unavailable{
                    menu.add_enabled_ui(false,|disabled|{
                        let mut unused=String::new();
                        render_option(disabled,&mut unused,label.to_owned(),label);
                    });
                }
                for (key,name) in choices{
                    render_option(menu,selected,key.clone(),name);
                }
            });
        });
    });
}
const INTERVIEW_MALLS:[(&str,&str);4]=[
    ("cafe24","카페24 자사몰에서 받습니다."),
    ("smartstore","네이버 스마트스토어에서 받습니다."),
    ("coupang","쿠팡에서 받습니다."),
    ("online","다른 쇼핑몰에서 받습니다."),
];
const INTERVIEW_DIRECT_SOURCES:[(&str,&str);6]=[
    ("kakao","카카오톡으로 받습니다."),("sms","휴대전화 문자로 받습니다."),
    ("phone","전화로 받습니다."),("in_person","대면으로 받습니다."),
    ("paper","종이 발주서나 쪽지로 받습니다."),("email","이메일로 받습니다."),
];
fn interview_is_mall(key:&str)->bool{
    INTERVIEW_MALLS.iter().any(|(candidate,_)|*candidate==key)
}
fn interview_paper_source(key:&str)->bool{matches!(key,"paper"|"order_document")}
fn interview_intake_kind(sources:&[String])->&'static str{
    match sources.iter().filter(|key|interview_is_mall(key)).count(){
        0 if !sources.is_empty()=>"direct",
        1 if sources.len()==1=>"mall",
        _=>"",
    }
}
fn show_intake_kind(ui:&mut Ui,modal:&mut ChannelModal)->String{
    let mut selected=interview_sources(&modal.row);
    let inferred=interview_intake_kind(&selected);
    let mut kind=if modal.intake_kind.is_empty(){inferred.to_owned()}else{modal.intake_kind.clone()};
    let previous=kind.clone();
    let mall_placeholder="쇼핑몰 주문 내역에서 확인합니다. (미구현)";
    let prompt=if kind=="mall"{mall_placeholder}else{"어디에서 받나요?"};
    interview_dropdown(ui,"channel-intake-kind",crate::dropdown::SentencePrefix::Question("이 경로의 주문은"),prompt,&mut kind,
        &[("direct".into(),"거래처나 고객에게 직접 받습니다.".into())],Some(mall_placeholder));
    if kind!=previous{
        selected.retain(|key|interview_is_mall(key)==(kind=="mall"));
        if kind=="mall"&&selected.len()>1{selected.clear();}
        modal.intake_kind=kind.clone();
        if kind=="direct"{
            for key in ["mallId","shopNo","onlineMallName"]{modal.row.as_object_mut().expect("channel row").remove(key);}
        }
        modal.row["platform"]=json!(if kind=="mall"{selected.first().map(String::as_str).unwrap_or("")}else{"order_document"});
        modal.row["intakeSources"]=json!(selected);
        modal.intake_committed=false;
    }
    kind
}
fn show_intake_sources(ui:&mut Ui,modal:&mut ChannelModal,kind:&str){
    let mut selected=interview_sources(&modal.row);
    let mut changed=false;
    let mut mall_ready=false;
    let mut all=false;
    if kind=="direct"{
        crate::popup::interview_multi_title(ui,"어떤 방법으로 주문을 받나요?");
        let columns=if ui.available_width()>=350.0{2}else{1};
        for group in INTERVIEW_DIRECT_SOURCES.chunks(columns){
            ui.columns(columns,|columns|{
                for (column,(key,caption)) in columns.iter_mut().zip(group.iter().copied()){
                    let matches=|source:&str|source==key||key=="paper"&&interview_paper_source(source)||key=="in_person"&&source=="offline";
                    let mut checked=selected.iter().any(|source|matches(source));
                    if crate::checkbox::checkbox(column,&mut checked,caption,true).changed(){
                        changed=true;
                        if checked{selected.push(key.into());}else{selected.retain(|source|!matches(source));}
                    }
                }
            });
        }
        all=INTERVIEW_DIRECT_SOURCES.iter().all(|(key,_)|
            selected.iter().any(|source|source==key||*key=="paper"&&interview_paper_source(source)||*key=="in_person"&&source=="offline"));
    }else if kind=="mall"{
        let mut mall=selected.first().cloned().unwrap_or_default();
        let old=mall.clone();
        let malls=INTERVIEW_MALLS.map(|(key,label)|(key.to_owned(),label.to_owned()));
        interview_dropdown(ui,"channel-online-mall","온라인 주문은","어느 쇼핑몰에서 받나요?",&mut mall,&malls,None);
        if mall!=old{
            selected=vec![mall.clone()];
            for key in ["mallId","shopNo","onlineMallName"]{modal.row.as_object_mut().expect("channel row").remove(key);}
            changed=true;
        }
        if mall=="online"{
            let mut name=field(&modal.row,"onlineMallName");
            if settings_layout::form_text_controls(ui,"쇼핑몰 이름",FieldRow::Editor,FormTextRole::Full,&mut name,false).changed(){
                modal.row["onlineMallName"]=json!(name.trim());
                changed=true;
            }
        }
        if mall=="cafe24"{
            for (key,label) in [("mallId","카페24 쇼핑몰 ID"),("shopNo","카페24 멀티쇼핑몰 번호")]{
                let mut value=field(&modal.row,key);
                if settings_layout::form_text_controls(ui,label,FieldRow::Editor,FormTextRole::Full,&mut value,false).changed(){
                    modal.row[key]=json!(value.trim());
                    changed=true;
                }
            }
        }
        mall_ready=!mall.is_empty()&&(mall!="online"||!field(&modal.row,"onlineMallName").is_empty());
    }
    if changed{
        modal.row["platform"]=json!(if kind=="mall"{selected.first().map(String::as_str).unwrap_or("")}else{"order_document"});
        modal.row["intakeSources"]=json!(selected);
        modal.intake_committed=mall_ready||all;
    }
    if kind=="direct"{
        crate::ui_layout::interview_multiselect_footer(ui,"channel-intake-complete",&mut modal.intake_committed,!selected.is_empty());
    }
}
fn show_registration_methods(ui:&mut Ui,modal:&mut ChannelModal,editing:bool){
    let row=&mut modal.row;
    use bando_data_access::native_rules::sales_channel_policy::{INTERVIEW_REGISTRATION_METHODS,channel_allows_registration_method};
    let mut selected=INTERVIEW_REGISTRATION_METHODS.map(|method|
        (editing||row.get("registrationMethods").is_some())&&channel_allows_registration_method(row,method));
    let labels=["주문 내용을 복사하거나 화면을 캡처합니다.","주문 파일을 불러옵니다.","주문 내용을 직접 입력합니다."];
    let mut changed=false;
    for (checked,label) in selected.iter_mut().zip(labels){
        changed|=crate::checkbox::checkbox(ui,checked,label,true).changed();
    }
    if changed {
        adopt_interview_sources(row);
        row["registrationMethods"]=json!(INTERVIEW_REGISTRATION_METHODS.into_iter().zip(selected)
            .filter_map(|(method,checked)|checked.then_some(method)).collect::<Vec<_>>());
        modal.registration_committed=selected.iter().all(|checked|*checked);
    }
    if !editing{crate::ui_layout::interview_multiselect_footer(ui,"channel-registration-complete",&mut modal.registration_committed,selected.iter().any(|checked|*checked));}
}

fn show_interview_price(ui:&mut Ui,row:&mut Value,settings:&Value)->bool{
    let mut selected=if row["policy"]["pricing"].is_null(){String::new()}else{channel_price_selection(&row["policy"]["pricing"])};
    let before=selected.clone();
    let mut choices=channel_price_choices(settings);
    choices.push(("MANUAL_QUOTE".into(),"주문마다 견적을 내서 정합니다.".into()));
    // Existing CLIENT_TIER rows keep their pricing unless the operator changes it.
    let question=if before=="CLIENT_TIER"{"기존 거래처별 단가를 유지합니다."}else{"어떻게 정하나요?"};
    interview_dropdown(ui,"channel-price-interview","상품 가격은",question,&mut selected,&choices,None);
    let changed=selected!=before;
    if changed{
        let previous_special=row["policy"]["pricing"].get("respectClientSpecialPrices").cloned();
        row["policy"]["pricing"]=if let Some(id)=selected.strip_prefix("tier:"){
            let mut pricing=json!({"kind":"REGISTERED_TIER","tierId":id});
            if let Some(flag)=previous_special{
                pricing["respectClientSpecialPrices"]=flag;
            }
            pricing
        }else{json!(selected)};
    }
    changed
}
fn channel_order_ready(modal:&ChannelModal,editing:bool)->bool{
    !interview_order_type(&modal.row).is_empty()&&modal.intake_committed&&
        modal.row["registrationMethods"].as_array().is_some_and(|items|!items.is_empty())&&
        (editing||modal.registration_committed)
}
fn channel_price_ready(modal:&ChannelModal)->bool{
    let pricing=&modal.row["policy"]["pricing"];
    pricing=="MANUAL_QUOTE"||!pricing.is_null()&&modal.product_vat.ready()
}
fn channel_payment_ready(modal:&ChannelModal,parcel:bool)->bool{
    channel_price_ready(modal)&&(!parcel||(modal.freight_vat.ready()&&channel_free_parcel_ready(modal)))
}
fn retain_parcel_price_draft(modal:&mut ChannelModal,previous:Value){
    let parcel=channel_uses_parcel_policy(&modal.row);
    if !previous.is_null(){
        modal.parcel_freight_draft=previous;
    }
    if parcel&&modal.row["policy"]["freight"].is_null(){
        modal.row["policy"]["freight"]=modal.parcel_freight_draft.clone();
    }
}
fn selectable_interview_account(account:&Value)->bool{
    account["active"]!=false&&!field(account,"id").is_empty()&&account_complete(account)
}
fn show_interview_account(ui:&mut Ui,row:&mut Value,accounts:&[Value],answered:&mut bool){
    let id=field(row,"accountId");
    let mut choice=if !id.is_empty(){format!("account:{id}")}else if *answered{"per-order".into()}else{String::new()};
    let before=choice.clone();
    let mut choices=vec![("per-order".into(),"주문마다 정합니다.".into())];
    choices.extend(accounts.iter().filter(|account|selectable_interview_account(account))
        .map(|account|(format!("account:{}",field(account,"id")),format!("{} 계좌로 받습니다.",account_display(account)))));
    interview_dropdown(ui,"channel-account-interview","주문 대금은","어느 계좌로 받나요?",&mut choice,&choices,None);
    if choice!=before{
        *answered=true;
        row["accountId"]=json!(choice.strip_prefix("account:").unwrap_or_default());
    }
}
fn show_interview_customer_name(ui:&mut Ui,row:&mut Value){
    let mut customer=field(row,"customerDisplayName");
    let response=crate::input::flexible_text_field(ui,&mut customer,ui.available_width(),"예: 별무리상사");
    if response.changed(){row["customerDisplayName"]=json!(customer);}
}
fn show_interview_route_name(ui:&mut Ui,row:&mut Value){
    let suggestion=interview_name_suggestion(row);
    let mut name=field(row,"name");
    let required=name.trim().is_empty();
    let response=settings_layout::selection_sentence(ui,"이 판매 경로의 이름은","입니다.",|line|{
        let width=line.available_width();
        crate::input::flexible_text_field_with_required(line,&mut name,(width-60.0).max(40.0).min(280.0),&suggestion,required)
    });
    if response.changed(){row["name"]=json!(name);}
}
fn channel_set_transaction(row:&mut Value,selected:&str){
    row["policy"]["transactionType"]=json!(selected);
    if selected=="B2C"{

        if row["policy"]["pricing"]=="CLIENT_TIER"{row["policy"]["pricing"]=Value::Null;}
        if row["policy"]["sender"]=="RECOGNIZED_CLIENT"{
            row["policy"]["sender"]=Value::Null;
            row["senderId"]=json!("");
        }
    }
}
// Old RETAIL_PRICE values and the registered retail slot use the same
// calculation. Display one choice without rewriting an untouched policy.
fn channel_price_selection(pricing:&Value)->String{
    if pricing=="RETAIL_PRICE"{"tier:retail".into()}
    else{pricing.as_str().map(str::to_owned).unwrap_or_else(||format!("tier:{}",field(pricing,"tierId")))}
}
fn channel_price_choices(settings:&Value)->Vec<(String,String)>{
    bando_data_access::price_tiers::registered(settings).into_iter().map(|(id,label)|{
        let label=if matches!(id,"wholesale"|"retail"|"semi")&&!label.contains("가격표")&&!label.ends_with('가'){
            format!("{label} 가격표")
        }else{label.to_owned()};
        (format!("tier:{id}"),format!("{label}{} 따릅니다.",object_particle(&label)))
    }).collect()
}
#[cfg(test)]
fn channel_set_fulfillment(row:&mut Value,selected:&str){
    let selected=bando_data_access::DISPATCH_FULFILLMENT_METHODS.map(|(code,_)|
        code==bando_data_access::native_rules::sales_channel_policy::canonical_fulfillment(selected)||selected=="PARCEL_QUICK"&&matches!(code,"PARCEL"|"QUICK"));
    channel_set_fulfillments(row,selected);
}
#[cfg(test)]
fn channel_fulfillment_selection(row:&Value)->[bool;5]{
    let methods=bando_data_access::native_rules::sales_channel_policy::FulfillmentMethods::parse(&row["policy"]).ok();
    bando_data_access::DISPATCH_FULFILLMENT_METHODS.map(|(code,_)|methods.as_ref().is_some_and(|m|m.has_choice(code)))
}
#[cfg(test)]
fn channel_set_fulfillments(row:&mut Value,selected:[bool;5]){
    row["policy"].as_object_mut().unwrap().remove("fulfillmentMethod");
    row["policy"]["fulfillmentMethods"]=json!(bando_data_access::DISPATCH_FULFILLMENT_METHODS.iter()
        .zip(selected).filter_map(|((code,_),checked)|checked.then_some(*code)).collect::<Vec<_>>());
    if !channel_fulfillment_selection(row)[0]{
        row["policy"]["sender"]=Value::Null;
        row["policy"]["freight"]=Value::Null;
        row["senderId"]=json!("");
    }
}
#[cfg(test)]
#[test]
fn channel_discard_guard_only_detects_changes_in_the_editor_draft(){
    let mut new=ChannelModal::new_registration();
    new.opening_row=Some(new.row.clone());
    assert!(!new.has_unsaved_changes());
    new.tab=2;
    assert!(!new.has_unsaved_changes());
    new.row["customerDisplayName"]=json!("별무리상사");
    assert!(new.has_unsaved_changes());
    new.row["customerDisplayName"]=json!("");
    assert!(!new.has_unsaved_changes());
    channel_set_transaction(&mut new.row,"B2C");
    assert!(new.has_unsaved_changes());

    let mut edit=ChannelModal::from_row(json!({"id":"sales-channel","name":"기존 경로"}),false);
    edit.opening_row=Some(edit.row.clone());
    assert!(!edit.has_unsaved_changes());
    edit.row["name"]=json!("바뀐 경로");
    assert!(edit.has_unsaved_changes());
    edit.row["name"]=json!("기존 경로");
    assert!(!edit.has_unsaved_changes());
}
#[cfg(test)]
#[test]
fn channel_tab_reveal_uses_half_a_second_of_draft_time(){
    assert_eq!(ChannelModal::new().tab_reveal_started,None);
    let saved=json!({"id":"saved","policy":{"transactionType":"B2B"}});
    assert_eq!(ChannelModal::from_row(saved,false).tab_reveal_started,None);
    assert_eq!(channel_tab_reveal_progress(20.0,20.0),Some(0.0));
    let midpoint=channel_tab_reveal_progress(20.0,20.25).unwrap();
    assert!(midpoint>0.5&&midpoint<1.0);
    assert!(channel_tab_reveal_progress(20.0,20.49).unwrap()>midpoint);
    assert_eq!(channel_tab_reveal_progress(20.0,20.5),None);
}
#[cfg(test)]
#[test]
fn first_install_route_opens_a_template_without_overriding_an_operator_policy(){
    use bando_data_access::native_rules::sales_channel_policy::{LEGACY_TEMPLATES,LEGACY_DIRECT_ROUTE};
    for (key,name) in LEGACY_TEMPLATES{
        let pending=json!({
            "id":format!("{}{key}",crate::business_state::BANDO_FIRST_INSTALL_ROUTE_PREFIX),
            "name":name,"active":false,"showInReception":false,"platform":"諛쒖＜???묒닔"
        });
        let draft=ChannelModal::from_registry_row(pending.clone(),false,&json!({}));
        assert!(channel_current_policy(&draft.row),"settings editor must expose the template tabs");
        assert_eq!(draft.row["policy"]["transactionType"],if key==LEGACY_DIRECT_ROUTE{"B2C"}else{"B2B"});
        assert!(draft.row.get("businessId").is_none()&&field(&draft.row,"senderId").is_empty());
        let mut configured=draft.row.clone();
        configured["policy"]["fulfillmentMethods"]=json!(["DIRECT_HANDOVER"]);
        let reopened=ChannelModal::from_registry_row(configured.clone(),false,&json!({}));
        assert_eq!(reopened.row,configured,"reopen must not apply the initial template twice");
    }
}
#[cfg(test)]
#[test]
fn new_channel_editor_requires_explicit_policy_and_keeps_legacy_unchanged(){
    use bando_data_access::native_rules::sales_channel_policy::read_channel_policy;
    let mut modal=ChannelModal::new();
    assert_eq!(modal.row["active"],false);
    assert_eq!(modal.row["showInReception"],false);
    assert!(read_channel_policy(&modal.row).is_err());
    channel_set_transaction(&mut modal.row,"B2B");
    modal.row["policy"]["pricing"]=json!("CLIENT_TIER");
    channel_set_fulfillment(&mut modal.row,"PARCEL");
    apply_channel_sender_choice(&mut modal.row,"client");
    modal.row["policy"]["freight"]=json!("DELIVERY_GROUP");
    assert!(read_channel_policy(&modal.row).is_ok());
    channel_set_transaction(&mut modal.row,"B2C");
    assert!(modal.row["policy"]["pricing"].is_null());
    assert!(modal.row["policy"]["sender"].is_null());
    modal.row["policy"]["pricing"]=json!("RETAIL_PRICE");
    let before=modal.row.clone();
    let choices=channel_price_choices(&json!({}));
    assert_eq!(choices.iter().map(|(id,_)|id.as_str()).collect::<Vec<_>>(),
        vec!["tier:wholesale","tier:retail","tier:semi"]);
    assert_eq!(channel_price_selection(&modal.row["policy"]["pricing"]),"tier:retail");
    assert_eq!(channel_price_selection(&json!({"kind":"REGISTERED_TIER","tierId":"retail"})),"tier:retail");
    assert_eq!(modal.row,before);
    assert!(!channel_price_choices(&json!({})).iter().any(|(key,_)|key=="CLIENT_TIER"));
    channel_set_fulfillment(&mut modal.row,"PICKUP");
    assert!(modal.row["policy"]["freight"].is_null());
    assert!(read_channel_policy(&modal.row).is_ok());
    let legacy=json!({"id":"legacy","active":true,"platform":"offline"});
    assert_eq!(ChannelModal::from_row(legacy.clone(),false).row,legacy);
    let mut active=ChannelModal::from_row(legacy.clone(),false);
    active.prepare_current_policy_draft();
    assert_eq!(active.row,legacy);
    let existing=json!({"id":"legacy","name":"기존 판매","active":false,"platform":"B2B 접수",
        "businessId":"b","accountId":"a","defaultDispatchLocationId":"origin","senderId":"s","showInReception":true});
    let mut locked=ChannelModal::from_row(existing.clone(),true);
    locked.prepare_current_policy_draft();
    assert_eq!(locked.row,existing);
    let mut draft=ChannelModal::from_row(existing.clone(),false);
    assert!(draft.can_prepare_current_policy_draft());
    draft.prepare_current_policy_draft();
    assert!(channel_current_policy(&draft.row));
    let reopened=ChannelModal::from_registry_row(existing.clone(),false,&json!({}));
    assert_eq!(reopened.row,draft.row);
    assert_eq!(ChannelModal::from_registry_row(existing.clone(),true,&json!({})).row,existing);
    assert_eq!(draft.row["policy"]["vat"],ChannelModal::new().row["policy"]["vat"]);
    assert!(read_channel_policy(&draft.row).is_err());
    assert!(draft.row.get("legacyIntakeRoute").is_none());
    for (key,value) in existing.as_object().unwrap(){assert_eq!(&draft.row[key],value);}
    let mut configured=ChannelModal::from_row(
        bando_data_access::native_rules::sales_channel_policy::stage_legacy_channel(
            &json!({"id":"legacy","active":false,"platform":"B2B 접수"}),"AGENCY").unwrap(),false);
    let configured_before=configured.row.clone();
    configured.prepare_current_policy_draft();
    assert_eq!(configured.row,configured_before);
}
#[cfg(test)]
#[test]
fn migration_defaults_are_not_a_general_channel_setting(){
    use bando_data_access::native_rules::sales_channel_policy::{read_channel_policy,LEGACY_TEMPLATES};
    assert!(ChannelModal::new().row.get("legacyIntakeRoute").is_none());
    for (key,label) in LEGACY_TEMPLATES{
        let row=json!({"id":format!("legacy-intake:{key}"),"name":label,"active":false,
            "showInReception":true,"legacyIntakeRoute":key,"platform":"발주서 접수"});
        let mut modal=ChannelModal::from_row(row.clone(),false);
        let direct=key==crate::gateway::rules::sales_channel_policy::LEGACY_DIRECT_ROUTE;
        assert_eq!(modal.row["id"],row["id"]);
        assert_eq!(modal.row["name"],label);
        assert_eq!(modal.row["legacyIntakeRoute"],key);
        assert_eq!(modal.row["policy"]["transactionType"],if direct{"B2C"}else{"B2B"});
        if key=="DEALER"{assert_eq!(modal.row["policy"]["fulfillmentMethods"],json!(["PARCEL","QUICK","DIRECT_HANDOVER"]));}
        else{assert_eq!(modal.row["policy"]["fulfillmentMethod"],"PARCEL_QUICK");}
        assert_eq!(modal.row["policy"]["pricing"],if direct{"RETAIL_PRICE"}else{"CLIENT_TIER"});
        assert_eq!(modal.row["policy"]["vat"],if direct{json!({"enabled":true,"rateBps":0})}else{json!({"enabled":false,"rateBps":1000})});
        assert_eq!(modal.row["policy"]["freight"],if direct{Value::Null}else{json!("DELIVERY_GROUP")});
        assert_eq!(modal.row["policy"]["sender"],if key=="AGENCY"{json!("RECOGNIZED_CLIENT")}else{Value::Null});
        for field in ["businessId","accountId","defaultDispatchLocationId"]{
            assert!(modal.row.get(field).is_none());
        }
        assert!(field(&modal.row,"senderId").is_empty());
        assert_eq!(modal.row["active"],false);
        assert_eq!(modal.row["showInReception"],true);
        assert!(row.get("policy").is_none());
        channel_set_fulfillment(&mut modal.row,"PICKUP");
        assert!(read_channel_policy(&modal.row).is_ok());
        assert_eq!(modal.row["legacyIntakeRoute"],key);
        let changed=modal.row.clone();
        assert_eq!(ChannelModal::from_row(changed.clone(),false).row,changed);
    }
}
#[cfg(test)]
#[test]
fn migrated_legacy_row_opens_existing_current_editor_without_writing(){
    let row=json!({"id":"legacy-intake:DEALER","name":"대리점 납품","active":false,
        "legacyIntakeRoute":"DEALER","showInReception":true,"senderId":"sender:existing"});
    let modal=ChannelModal::from_row(row.clone(),false);
    assert_eq!(modal.row["id"],row["id"]);
    assert_eq!(modal.row["policy"]["transactionType"],"B2B");
    assert_eq!(modal.row["policy"]["fulfillmentMethods"],json!(["PARCEL","QUICK","DIRECT_HANDOVER"]));
    assert_eq!(modal.row["policy"]["sender"],"REGISTERED_SENDER");
    assert_eq!(modal.row["senderId"],"sender:existing");
    assert!(modal.row.get("businessId").is_none());
    assert!(row.get("policy").is_none());
    assert_eq!(modal.row["active"],false);
    // An explicitly imported shared sender is reusable after migration.
    let mut pending=row.clone();pending.as_object_mut().unwrap().remove("senderId");
    let draft=json!({"senderProfiles":[{"id":"s","legacyDefault":true,"active":true,
        "name":"합성 송하인","address":"가상로 1","phone":"02-1234-5678"}]});
    assert_eq!(ChannelModal::from_registry_row(pending.clone(),false,&draft).row["senderId"],"s");
    for missing in [Value::Null,json!(""),json!("   ")]{
        let mut empty=pending.clone();empty["senderId"]=missing;
        assert_eq!(ChannelModal::from_registry_row(empty,false,&draft).row["senderId"],"s");
    }
    assert_eq!(ChannelModal::from_registry_row(row.clone(),false,&draft).row["senderId"],"sender:existing");
    let mut ambiguous=draft.clone();
    ambiguous["senderProfiles"].as_array_mut().unwrap().push(json!({"id":"other","legacyDefault":true}));
    assert!(ChannelModal::from_registry_row(pending.clone(),false,&ambiguous).row["policy"]["sender"].is_null());
    let mut inactive=draft.clone();inactive["senderProfiles"][0]["active"]=json!(false);
    assert!(ChannelModal::from_registry_row(pending,false,&inactive).row["policy"]["sender"].is_null());

    let direct=json!({"id":"legacy-intake:DIRECT_SHIPMENT_V1","legacyIntakeRoute":"DIRECT_SHIPMENT_V1","active":false});
    let mut records=json!([{"id":"legacy-direct-amount","name":"기본 소매 운임","active":true,
        "current":{"version":"v1","freeThreshold":80000,"baseFee":3000}}]);
    let mut modal=ChannelModal::from_registry_row(direct.clone(),false,&draft);
    modal.apply_legacy_direct_tariff_default(&records);
    assert_eq!(modal.row["policy"]["freight"],json!({"kind":"REGISTERED_TARIFF","tariffId":"legacy-direct-amount"}));
    assert!(modal.row.get("businessId").is_none());
    assert!(direct.get("policy").is_none());
    modal.row["policy"]["freight"]=json!("DELIVERY_GROUP");
    modal.apply_legacy_direct_tariff_default(&records);
    assert_eq!(modal.row["policy"]["freight"],"DELIVERY_GROUP");
    let mut ordinary=ChannelModal::new();
    channel_set_transaction(&mut ordinary.row,"B2C");
    channel_set_fulfillment(&mut ordinary.row,"PARCEL_QUICK");
    ordinary.apply_legacy_direct_tariff_default(&records);
    assert!(ordinary.row["policy"]["freight"].is_null());
    records[0]["current"]["baseFee"]=json!(4000);
    let mut changed=ChannelModal::from_row(direct.clone(),false);
    changed.apply_legacy_direct_tariff_default(&records);
    assert!(changed.row["policy"]["freight"].is_null());
    records[0]["current"]["baseFee"]=json!(3000);records[0]["active"]=json!(false);
    let mut stopped=ChannelModal::from_row(direct,false);
    stopped.apply_legacy_direct_tariff_default(&records);
    assert!(stopped.row["policy"]["freight"].is_null());
}
fn channel_uses_parcel_policy(row:&Value)->bool{
    row["policy"]["version"].as_u64()==Some(bando_data_access::native_rules::sales_channel_policy::CURRENT_VERSION)
        &&bando_data_access::native_rules::sales_channel_policy::FulfillmentMethods::parse(&row["policy"]).is_ok_and(|m|m.has("PARCEL"))
}
fn channel_sender_choices(row:&Value,draft:&Value)->(Vec<(String,String)>,String){
    let mut choices=Vec::new();
    if row["policy"]["transactionType"]=="B2B"{choices.push(("client".into(),"주문 거래처".into()));}
    for sender in draft["senderProfiles"].as_array().into_iter().flatten(){
        let id=field(sender,"id");
        if !id.trim().is_empty()&&sender["active"]!=false&&sender_complete(sender){
            choices.push((format!("registered:{id}"),sender_caption(sender)));
        }
    }
    let selected=match row["policy"]["sender"].as_str(){
        Some("RECOGNIZED_CLIENT")=>"client".into(),
        Some("REGISTERED_SENDER")=>format!("registered:{}",field(row,"senderId")),
        _=>String::new(),
    };
    (choices,selected)
}
/// Before a new channel has chosen locations, collect a sender only when a
/// parcel-capable location is available, without modifying the saved policy.
fn channel_offers_interview_sender(modal:&ChannelModal,locations:&[Value])->bool{
    let row=&modal.row;
    if !matches!(interview_order_type(row).as_str(),"DEALER"|"RETAIL"){return false;}
    channel_uses_parcel_policy(row)||(
        field(row,"id").is_empty()&&!modal.locations_committed&&row.get("dispatchLocationIds").is_none()&&
        row["policy"]["fulfillmentMethod"].is_null()&&row["policy"]["fulfillmentMethods"].is_null()&&
        locations.iter().any(|location|location["active"]!=false&&
            bando_data_access::dispatch_supports_fulfillment(location,"PARCEL")))
}
fn channel_can_answer_intake(modal:&ChannelModal,locations:&[Value],editing:bool)->bool{
    editing||(!interview_order_type(&modal.row).is_empty()&&
        (!channel_offers_interview_sender(modal,locations)||modal.parcel_sender_draft.is_some()))
}
fn interview_sender_choices(row:&Value,draft:&Value,optional:bool)->Vec<(String,String)>{
    let (mut choices,_)=channel_sender_choices(row,draft);
    choices.retain(|(key,_)|key.starts_with("registered:"));
    for (_,caption) in &mut choices{
        let name=caption.split_once(" (").map_or(caption.as_str(),|(name,_)|name);
        let takes_euro=name.trim_end().chars().last().filter(|c|('가'..='힣').contains(c))
            .is_some_and(|c|!matches!((c as u32-'가' as u32)%28,0|8));
        let particle=if takes_euro{"으로"}else{"로"};
        *caption=format!("{caption}{particle} 미리 선택합니다.");
    }
    if optional{choices.insert(0,("per-order".into(),"매 주문마다 직접 선택합니다.".into()));}
    choices
}
fn show_interview_sender(ui:&mut Ui,modal:&mut ChannelModal,draft:&Value){
    let optional=field(&modal.row,"id").is_empty()||
        bando_data_access::native_rules::sales_channel_policy::uses_interview_intake(&modal.row);
    let choices=interview_sender_choices(&modal.row,draft,optional);
    let saved=field(&modal.row,"senderId");
    let mut selected=match modal.parcel_sender_draft.as_deref(){
        Some("")=>"per-order".into(),
        Some(id)=>format!("registered:{id}"),
        None if !saved.is_empty()=>format!("registered:{saved}"),
        None if optional&&!field(&modal.row,"id").is_empty()=>"per-order".into(),
        None=>String::new(),
    };
    let previous=selected.clone();
    interview_dropdown(ui,"channel-sender-interview",crate::dropdown::SentencePrefix::Question("택배 송장의 보내는 사람은"),
        "누구로 미리 선택할까요?",&mut selected,&choices,None);
    if previous!=selected{
        modal.parcel_sender_draft=Some(selected.strip_prefix("registered:").unwrap_or_default().to_owned());
        let kind=interview_order_type(&modal.row);
        modal.refresh_interview_sender(&kind);
        ui.ctx().request_repaint();
    }
}
fn apply_channel_sender_choice(row:&mut Value,selected:&str){
    if !channel_uses_parcel_policy(row){return;}
    if selected=="client"&&row["policy"]["transactionType"]=="B2B"{
        row["policy"]["sender"]=json!("RECOGNIZED_CLIENT");
        row["senderId"]=json!("");
    }else if let Some(id)=selected.strip_prefix("registered:").filter(|id|!id.is_empty()){
        row["policy"]["sender"]=json!("REGISTERED_SENDER");
        row["senderId"]=json!(id);
    }
}
#[cfg(test)]
#[test]
fn channel_sender_choice_preserves_parcel_scope_and_registered_identity(){
    let draft=json!({"senderProfiles":[
        {"id":"s","name":"송하인","address":"가상로 1","phone":"02-1234-5678","active":true},
        {"id":"inactive","name":"송하인","address":"가상로 2","phone":"02-1234-5678","active":false}]});
    let mut row=json!({"policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL","sender":"RECOGNIZED_CLIENT"}});
    let (choices,selected)=channel_sender_choices(&row,&draft);
    let mut examples=draft.clone();
    examples["senderProfiles"][0]["name"]=json!("반도스탠드");
    examples["senderProfiles"].as_array_mut().unwrap().push(
        json!({"id":"also","name":"별무리상점","alias":"매장","address":"중앙로 1","phone":"02-1234-5678","active":true}));
    let interview_choices=interview_sender_choices(&row,&examples,true);
    assert_eq!(interview_choices,vec![
        ("per-order".into(),"매 주문마다 직접 선택합니다.".into()),
        ("registered:s".into(),"반도스탠드로 미리 선택합니다.".into()),
        ("registered:also".into(),"별무리상점 (매장)으로 미리 선택합니다.".into()),
    ]);
    assert_eq!(interview_sender_choices(&row,&examples,false),interview_choices[1..]);
    assert_eq!(selected,"client");
    assert!(choices.iter().any(|(id,_)|id=="client"));
    assert!(choices.iter().any(|(id,_)|id=="registered:s"));
    assert!(!choices.iter().any(|(id,_)|id=="registered:inactive"));
    apply_channel_sender_choice(&mut row,"registered:s");
    assert_eq!(row["senderId"],"s");
    row["policy"]["transactionType"]=json!("B2C");
    assert!(!channel_sender_choices(&row,&draft).0.iter().any(|(id,_)|id=="client"));
    let before=row.clone();apply_channel_sender_choice(&mut row,"client");assert_eq!(row,before);
    row["policy"]["fulfillmentMethod"]=json!("PICKUP");
    let before=row.clone();apply_channel_sender_choice(&mut row,"registered:other");assert_eq!(row,before);
}
#[cfg(test)]
#[test]
fn step_one_parcel_sender_waits_for_selected_origin_without_losing_the_choice(){
    let locations=[
        json!({"id":"FACTORY","name":"Factory","active":true,"fulfillmentMethods":["PARCEL"]}),
        json!({"id":"STORE","name":"Store","active":true,"fulfillmentMethods":["QUICK"]}),
    ];
    let mut modal=ChannelModal::new_registration();
    modal.row["intakeSources"]=json!(["kakao"]);
    modal.row["policy"]["orderType"]=json!("DEALER");
    modal.row["policy"]["transactionType"]=json!("B2B");
    modal.row["policy"]["pricing"]=json!("CLIENT_TIER");
    assert!(channel_offers_interview_sender(&modal,&locations));
    assert!(!channel_offers_interview_sender(&modal,&locations[1..]));
    assert!(!channel_can_answer_intake(&modal,&locations,false),"new parcel route needs an explicit sender answer");
    assert!(channel_can_answer_intake(&modal,&locations[1..],false),"quick-only route must not wait for a parcel sender");
    modal.parcel_sender_draft=Some("chosen".into());
    assert!(channel_can_answer_intake(&modal,&locations,false));
    modal.refresh_interview_sender("DEALER");
    assert!(modal.row.get("senderId").is_none());
    let project=|modal:&mut ChannelModal,id:&str,kind:&str|{
        modal.row["dispatchLocationIds"]=json!([id]);
        modal.row["defaultDispatchLocationId"]=json!(id);
        bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods(&mut modal.row,&locations).unwrap();
        modal.refresh_interview_sender(kind);
    };
    project(&mut modal,"STORE","DEALER");
    assert!(!channel_offers_interview_sender(&modal,&locations));
    assert!(field(&modal.row,"senderId").is_empty());
    project(&mut modal,"FACTORY","DEALER");
    assert!(channel_offers_interview_sender(&modal,&locations));
    assert_eq!(modal.row["senderId"],"chosen");
    let settings=json!({"dispatchLocations":locations,"senderProfiles":[
        {"id":"another","name":"Other","address":"Other road","phone":"02-1111-2222","active":true},
        {"id":"chosen","name":"Chosen","address":"Chosen road","mobile":"010-1111-1111","active":true}
    ]});
    bando_data_access::validate_channel_policy_refs(&settings,&modal.row).unwrap();
    modal.parcel_sender_draft=Some(String::new());
    assert!(channel_can_answer_intake(&modal,&locations,false),"per-order is explicit even without a stored sender");
    modal.refresh_interview_sender("DEALER");
    assert!(modal.row.get("senderId").is_none());
    bando_data_access::validate_channel_policy_refs(&settings,&modal.row).unwrap();
    modal.parcel_sender_draft=Some("chosen".into());
    modal.row["policy"]["orderType"]=json!("AGENCY");
    modal.refresh_interview_sender("AGENCY");
    assert!(modal.parcel_sender_draft.is_none());
    assert!(!channel_offers_interview_sender(&modal,&locations));
    assert_eq!(modal.row["policy"]["sender"],"RECOGNIZED_CLIENT");
    assert!(modal.row.get("senderId").is_none());
    modal.row["policy"]["orderType"]=json!("RETAIL");
    modal.row["policy"]["transactionType"]=json!("B2C");
    modal.refresh_interview_sender("RETAIL");
    assert!(channel_offers_interview_sender(&modal,&locations));
    assert!(modal.row.get("senderId").is_none());
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum BusinessConfirmation{Unchecked,Stale,Matched,NotMatched}
impl BusinessConfirmation{
    fn from_row(row:&Value)->Self{
        let Some(evidence)=row["officialBusiness"].get("verification")else{return Self::Unchecked;};
        if !bando_data_access::business_verification_current(row){return Self::Stale;}
        match evidence["result"].as_str(){
            Some("matched")=>Self::Matched,
            Some("notMatched")=>Self::NotMatched,
            _=>Self::Stale,
        }
    }
    fn caption(self)->&'static str{
        match self{
            Self::Unchecked=>"미확인",Self::Stale=>"재확인 필요",
            Self::Matched=>"확인 완료",Self::NotMatched=>"등록정보 불일치",
        }
    }
}
struct BusinessModal{
    address_parts:Option<AddressParts>,
    row:Value,number_locked:bool,
    job:crate::latest_job::LatestJob<Value>,
    lookup:Option<crate::business_registration_service::Lookup>,
    lookup_error:Option<String>,
    notice_origin:Option<crate::floating_notice::Anchor>,
    mismatch_fields:Vec<String>,
    input_error_field:Option<&'static str>,
    // One-shot native header override: reset on a new dialog, reveal on an error.
    optional_open_override:Option<bool>,
    cancelled:Option<Arc<std::sync::atomic::AtomicBool>>,
    confirmation:BusinessConfirmation,
    number_key:String,
    classification:Option<(&'static str,&'static str)>,
    suggest_type:bool,
}
impl BusinessModal{
    #[cfg(test)]
    fn from_row(mut row:Value,number_locked:bool)->Self{
        let mut lookup_error=None;
        let had_verification=row["officialBusiness"].get("verification").is_some();
        if bando_data_access::business_official_error(&row).is_some(){
            // Keep a valid independent status if only the verification is stale.
            if !bando_data_access::business_verification_valid(&row,&row["officialBusiness"]["verification"]){
                if let Some(info)=row.get_mut("officialBusiness").and_then(Value::as_object_mut){info.remove("verification");}
            }
            if bando_data_access::business_official_error(&row).is_some(){
                if let Some(fields)=row.as_object_mut(){fields.remove("officialBusiness");}
            }
            lookup_error=Some("저장된 국세청 확인 정보가 현재 입력과 일치하지 않습니다. 다시 조회하세요.".into());
        }
        let number_key=bando_data_access::business_registration_key(&row);
        let classification=bando_data_access::business_number_classification(&number_key);
        let suggest_type=field(&row,"businessType").is_empty();
        let mut confirmation=BusinessConfirmation::from_row(&row);
        if had_verification&&confirmation==BusinessConfirmation::Unchecked{confirmation=BusinessConfirmation::Stale;}
        Self{address_parts:None,row,number_locked,job:Default::default(),lookup:None,lookup_error,
            notice_origin:None,mismatch_fields:Vec::new(),input_error_field:None,
            optional_open_override:Some(false),cancelled:None,
            confirmation,number_key,classification,suggest_type}
    }
    fn remove_verification(&mut self){
        if let Some(info)=self.row.get_mut("officialBusiness").and_then(Value::as_object_mut){
            info.remove("verification");
            if info.contains_key("status"){return;}
        }
        if let Some(row)=self.row.as_object_mut(){row.remove("officialBusiness");}
    }
    fn current_lookup(&self,lookup:&crate::business_registration_service::Lookup)->bool{
        use crate::business_registration_service::Lookup;
        match lookup{
            Lookup::Status(number)=>number==&self.number_key,
            Lookup::Verify(request)=>bando_data_access::business_verification_request(&self.row).as_ref().ok()==Some(request),
        }
    }
    fn stop_lookup(&mut self){
        if let Some(cancelled)=self.cancelled.take(){cancelled.store(true,std::sync::atomic::Ordering::Relaxed);}
        self.job.invalidate();self.lookup=None;self.notice_origin=None;
    }
    fn needs_attention(&self,key:&str)->bool{
        self.input_error_field==Some(key)||self.mismatch_fields.iter().any(|field|field==key)
    }
    fn reveal_optional_errors(&mut self,ctx:&Context){
        if ["address","industry","category"].iter().any(|key|self.needs_attention(key)){
            self.optional_open_override=Some(true);
            ctx.request_repaint();
        }
    }
    // Edits invalidate evidence and pending work; they never build a new API request.
    fn identity_changed(&mut self,ctx:&Context,number_edited:bool){
        crate::floating_notice::clear_source(ctx,"settings.business.lookup");
        crate::floating_notice::clear_source(ctx,"settings.business.apply");
        self.stop_lookup();
        self.input_error_field=None;
        self.mismatch_fields.clear();
        self.lookup_error=None;
        if self.confirmation!=BusinessConfirmation::Unchecked{
            self.confirmation=BusinessConfirmation::Stale;
        }
        if number_edited{
            let number=bando_data_access::business_registration_key(&self.row);
            if number!=self.number_key{
                if let Some(row)=self.row.as_object_mut(){row.remove("officialBusiness");}
                self.classification=bando_data_access::business_number_classification(&number);
                if self.suggest_type{
                    self.row["businessType"]=json!(self.classification.map(|(kind,_)|kind).unwrap_or(""));
                }
                self.number_key=number;
                return;
            }
        }
        self.remove_verification();
    }
    fn edit_identity(&mut self,ui:&mut Ui,key:&str,label:&str,role:FormTextRole){
        let before=self.row.get(key).cloned();
        let mut value=field(&self.row,key);
        let required=self.needs_attention(key);
        let label=if key=="name"{FormLabel::required(label,value.trim().is_empty())}else{label.into()};
        let response=settings_layout::form_text_controls(ui,label,FieldRow::Editor,role,&mut value,required);
        if response.changed()&&before.as_ref().and_then(Value::as_str).unwrap_or("")!=value.as_str(){
            self.row[key]=json!(value);
            self.identity_changed(ui.ctx(),false);
        }
    }
    fn lookup_notice(&self,ctx:&Context,tone:crate::floating_notice::Tone,message:impl Into<String>){
        crate::floating_notice::publish_from(ctx,"settings.business.lookup",tone,message,self.notice_origin.as_ref());
    }
    fn request_lookup(&mut self,ctx:&Context){
        use crate::floating_notice::{self,Tone};
        use crate::business_registration_service::Lookup;
        if self.job.pending(){
            floating_notice::publish(ctx,"settings.business.lookup",Tone::Info,"사업자 정보를 확인 중입니다.");
            return;
        }
        self.input_error_field=None;
        let lookup=match bando_data_access::business_verification_request(&self.row){
            Ok(request)=>Lookup::Verify(request),
            Err(_)=>{
                if let Some((field,error))=bando_data_access::business_lookup_input_error(&self.row){
                    self.input_error_field=Some(field);
                    self.reveal_optional_errors(ctx);
                    floating_notice::publish(ctx,"settings.business.lookup",Tone::Validation,error);
                    return;
                }
                let Some(number)=bando_data_access::business_lookup_number(&self.row)else{
                    self.input_error_field=Some("registrationNo");
                    floating_notice::publish(ctx,"settings.business.lookup",Tone::Validation,"사업자등록번호 10자리를 확인하세요.");
                    return;
                };
                Lookup::Status(number)
            }
        };
        if !crate::business_registration_service::key_available(){
            floating_notice::publish(ctx,"settings.business.lookup",Tone::Error,"국세청 정보를 조회할 수 없습니다. 잠시 후 다시 시도해 주세요.");
            return;
        }
        self.lookup_error=None;
        self.notice_origin=crate::floating_notice::capture_origin(ctx,"settings.business.lookup");
        self.lookup=Some(lookup.clone());
        let cancelled=Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancelled=Some(Arc::clone(&cancelled));
        self.job.submit(ctx.clone(),move||crate::business_registration_service::run(lookup,&cancelled));
    }
    fn poll(&mut self,ctx:&Context){
        let Some(result)=self.job.poll()else{return};
        self.cancelled=None;
        let Some(lookup)=self.lookup.take()else{return};
        if !self.current_lookup(&lookup){self.notice_origin=None;return;}
        use crate::floating_notice::Tone;
        match result{
            Err(error)=>self.lookup_notice(ctx,Tone::Error,error),
            Ok(info)=>{
                if info["registrationNo"].as_str()!=Some(self.number_key.as_str()){
                    self.lookup_notice(ctx,Tone::Error,"조회한 사업자가 다릅니다.\n사업자등록번호를 확인하고 다시 조회해 주세요.");
                    self.notice_origin=None;
                    return;
                }
                let mut next=self.row["officialBusiness"].clone();
                if !next.is_object(){next=json!({"registrationNo":self.number_key});}
                if let Some(status)=info.get("status"){
                    next["status"]=status.clone();
                    if status["result"]=="notFound"{
                        if let Some(fields)=next.as_object_mut(){fields.remove("verification");}
                    }
                }
                if let Some(verification)=info.get("verification"){next["verification"]=verification.clone();}
                let previous=self.row.get("officialBusiness").cloned();
                self.row["officialBusiness"]=next;
                if let Some(error)=bando_data_access::business_official_error(&self.row){
                    if let Some(previous)=previous{self.row["officialBusiness"]=previous;}
                    else if let Some(fields)=self.row.as_object_mut(){fields.remove("officialBusiness");}
                    self.lookup_notice(ctx,Tone::Error,error);
                }else{
                    self.lookup_error=None;
                    let confirmation=BusinessConfirmation::from_row(&self.row);
                    self.confirmation=if confirmation==BusinessConfirmation::Unchecked&&self.confirmation!=BusinessConfirmation::Unchecked{
                        BusinessConfirmation::Stale
                    }else{confirmation};
                    if let Some(result)=info["verification"]["result"].as_str(){
                        self.mismatch_fields=info["mismatchFields"].as_array().into_iter().flatten()
                            .filter_map(|v|v.as_str().map(str::to_owned)).collect();
                        self.reveal_optional_errors(ctx);
                        if result=="matched"{
                            self.lookup_notice(ctx,Tone::Success,"사업자 등록정보를 확인했습니다.");
                        }else if let Some(error)=info["diagnosticError"].as_str(){
                            let message=if self.mismatch_fields.is_empty(){
                                format!("등록정보 불일치. 항목별 확인 실패: {error}")
                            }else{format!("불일치 항목 {}개 확인. 일부 항목 미확인: {error}",self.mismatch_fields.len())};
                            self.lookup_notice(ctx,Tone::Error,message);
                        }else if self.mismatch_fields.iter().any(|field|field=="registrationNo"){
                            self.lookup_notice(ctx,Tone::Validation,"사업자등록번호, 대표자명, 개업일자를 함께 확인하세요.");
                        }else if !self.mismatch_fields.is_empty(){
                            self.lookup_notice(ctx,Tone::Validation,format!("{}개 항목을 확인하세요.",self.mismatch_fields.len()));
                        }else{
                            self.lookup_notice(ctx,Tone::Validation,"등록정보가 일치하지 않습니다. 입력값을 다시 확인하세요.");
                        }
                    }else if info["status"]["result"]=="notFound"{
                        self.mismatch_fields.clear();
                        self.lookup_notice(ctx,Tone::Validation,"국세청에 등록되지 않은 사업자등록번호입니다.");
                    }else{
                        self.lookup_notice(ctx,Tone::Info,"사업자 상태 조회 완료. 등록정보 확인에는 필수 정보 4개가 필요합니다.");
                    }
                }
            }
        }
        self.notice_origin=None;
        ctx.request_repaint();
    }
}
impl Drop for BusinessModal{
    fn drop(&mut self){
        if let Some(cancelled)=self.cancelled.take(){cancelled.store(true,std::sync::atomic::Ordering::Relaxed);}
    }
}
struct DispatchModal{
    address_parts:Option<AddressParts>,
    row:Value,mode_locked:bool,transfer:Option<DispatchTransfer>,pending:Option<Receiver<Result<Value,String>>>,error:Option<String>,
}
fn dispatch_name_key(row:&Value)->String{
    field(row,"name").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}
fn dispatch_duplicate(rows:&[Value],row:&Value)->bool{
    let name=dispatch_name_key(row);
    if rows.iter().any(|r|r["id"]==row["id"]&&dispatch_name_key(r)==name){return false;}
    rows.iter().any(|r|r["id"]!=row["id"]&&dispatch_name_key(r)==name)
}
fn dispatch_mode_label(row:&Value)->&'static str{
    if row["mode"]=="REQUEST"{"출고 요청"}else{"직접 출고"}
}
fn dispatch_fulfillment_selection(row:&Value)->[bool;5]{
    bando_data_access::DISPATCH_FULFILLMENT_METHODS.map(|(code,_)|
        bando_data_access::dispatch_supports_fulfillment(row,code))
}
fn dispatch_fulfillment_label(row:&Value)->String{
    if row.get("fulfillmentMethods").is_none(){return "미설정".into();}
    let selected=dispatch_fulfillment_selection(row);
    settings_layout::fulfillment_display_selection(selected)
        .filter_map(|(label,checked)|checked.then_some(label)).collect::<Vec<_>>().join(", ")
}
pub struct SettingsView{
    tab:SettingsTab,
    tab_snapshots:crate::view_state::NavigationSnapshots<8>,
    source:Value,
    draft:Value,
    loaded:bool,
    loading:crate::screen_refresh::ReadRefresh<Value>,
    saving:Option<(SaveKind,Pending)>,
    folder_picker:Option<(String,Receiver<Result<Option<String>,String>>)>,
    requested_tab:Option<SettingsTab>,
    switch_after_save:bool,
    reload_confirmation:bool,
    account_transfer:Option<AccountTransfer>,
    sender_modal:Option<SenderModal>,
    // Some while the channel-owned registry is open; keep its pending ID protected.
    dispatch_modal:Option<DispatchModal>,
    catalog_tab:settings_catalog::CatalogTab,
    business_modal:Option<BusinessModal>,
    channel_modal:Option<ChannelModal>,
    channel_delete:Option<Value>,
    dispatch_usage_job:crate::latest_job::LatestJob<(u64,Option<Value>,Value)>,
    dispatch_usage_revision:Option<u64>,
    dispatch_usage:Value,
    pub error:Option<String>,
    notice:Option<String>,
    address_popup:Option<AddressSearchPopup>,
    address_install_job:crate::latest_job::LatestJob<String>,
}

fn address_search_field_with_required(ui:&mut Ui,row:&mut Value,parts:&mut Option<AddressParts>,label:&str,required:bool)->bool{
    if parts.is_none(){*parts=AddressParts::restore(row);}
    let mut address=parts.as_ref().map(|p|p.base.as_str()).unwrap_or_else(||row["address"].as_str().unwrap_or(""));
    let (_,open)=settings_layout::address_search_controls(ui,label,FieldRow::Editor,&mut address,required);
    settings_layout::address_detail(ui,FieldRow::Editor,row,parts.as_mut());
    open
}
fn postcode_search_field(ui:&mut Ui,row:&mut Value,key:&str,row_role:FieldRow)->bool{
    let mut code=row[key].as_str().unwrap_or("");
    let (_,open)=settings_layout::postcode_search_controls(ui,row_role,&mut code);
    open
}
fn apply_sender_selection(row:&mut Value,result:&Value){
    row["address"]=result["baseAddress"].clone();
    row["detailAddress"]=result["detailAddress"].clone();
    row["postcode"]=result["postcode"].clone();
    let mut evidence=result["officialAddress"].clone();
    if evidence.is_object(){evidence["verifiedAddress"]=row["address"].clone();evidence["detailAddress"]=json!("");}
    row["officialAddress"]=evidence;
}
fn settings(state:&Value)->&Value{
    state.get("settings").unwrap_or(&Value::Null)
}
fn field(value:&Value,key:&str)->String{
    value.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}
fn canonical(key:&str,value:Option<&Value>)->Value{
    match key{
        "uiScale"=>json!(value.and_then(Value::as_u64).unwrap_or(100)),
        "senderOfficialAddress"=>value.filter(|v|v.is_object()).cloned().unwrap_or(Value::Null),
        "priceTiers"=>{
            let mut slots=value.cloned().unwrap_or_else(||bando_data_access::price_tiers::slots(&Value::Null));
            for row in slots.as_array_mut().into_iter().flatten(){
                if let Some(name)=row["name"].as_str().map(|name|name.trim().to_owned()){row["name"]=json!(name);}
            }
            slots
        },
        "dispatchLocations"=>value.filter(|v|v.is_array()).cloned().unwrap_or_else(||json!([
            {"id":"STORE","name":"매장","mode":"DIRECT","active":true},
            {"id":"FACTORY","name":"공장","mode":"REQUEST","active":true}
        ])),
        "accounts"|"businessProfiles"|"senderProfiles"|"salesChannels"=>value.filter(|v|v.is_array())
            .cloned().unwrap_or_else(||json!([])),
        _=>json!(value.and_then(Value::as_str).unwrap_or("")),
    }
}
/// Deferred ordering regression; the former editor is preserved in
/// commit 8262b2d6, not reachable from the current settings screen.
#[cfg(test)]
fn move_channel_row(rows:&mut [Value],id:&str,delta:isize)->bool{
    if !matches!(delta,-1|1){return false;}
    let Some(index)=rows.iter().position(|r|r["id"].as_str()==Some(id))else{return false;};
    let Some(target)=index.checked_add_signed(delta).filter(|i|*i<rows.len())else{return false;};
    rows.swap(index,target);
    true
}
const EDIT_KEYS:[&str;18]=[
    "uiScale","operatorName","senderName","senderAddress","senderPostcode",
    "senderPhone","senderMobile","senderOfficialAddress","accounts",
    "excelDirectory","factoryReplyDirectory","orderImageInboxDirectory",
    "businessProfiles","senderProfiles","salesChannels","defaultBusinessId","dispatchLocations","priceTiers"
];
fn diff(saved:&Value,edited:&Value,only_scale:bool)->(Value,Value){
    let mut changes=Map::new();
    let mut expected=Map::new();
    for key in EDIT_KEYS{
        if only_scale && key!="uiScale"{continue;}
        let before=canonical(key,saved.get(key));
        let after=canonical(key,edited.get(key));
        if before==after{continue;}
        changes.insert(key.to_owned(),after);
        expected.insert(key.to_owned(),saved.get(key).cloned().unwrap_or(Value::Null));
    }
    let legacy_fields=["senderName","senderAddress","senderPostcode","senderPhone","senderMobile","senderOfficialAddress"];
    if bando_data_access::legacy_sender(saved).is_none()&&
        ((changes.contains_key("senderProfiles")&&bando_data_access::legacy_sender(edited).is_some())||
         (bando_data_access::legacy_sender(edited).is_none()&&legacy_fields.iter().any(|key|changes.contains_key(*key)))){
        // Explicit correction checks the complete original scalar identity
        // and the registry together, even when only one field was edited.
        for key in legacy_fields.into_iter().chain(std::iter::once("senderProfiles")){
            changes.insert(key.into(),canonical(key,edited.get(key)));
            expected.insert(key.into(),saved.get(key).cloned().unwrap_or(Value::Null));
        }
    }
    if changes.contains_key("senderAddress")||changes.contains_key("senderPostcode")||changes.get("senderOfficialAddress").is_some_and(Value::is_object){
        for key in ["senderAddress","senderPostcode","senderOfficialAddress"]{
            changes.insert(key.to_owned(),canonical(key,edited.get(key)));
            expected.insert(key.to_owned(),saved.get(key).cloned().unwrap_or(Value::Null));
        }
    }
    (Value::Object(changes),Value::Object(expected))
}
fn changed(saved:&Value,edited:&Value)->bool{
    !diff(saved,edited,false).0.as_object().is_none_or(Map::is_empty)
}
/// Prepare an explicit, non-destructive import of populated legacy settings.
/// Blank factory defaults are not evidence of a registered company.
fn price_tier_name_complete(name:&str)->bool{
    let name=name.trim();
    !name.is_empty()&&name.chars().count()<=10&&name!="특수"&&!name.eq_ignore_ascii_case("special")
}
fn settings_required_complete(saved:&Value,draft:&Value)->bool{
    let saved_accounts=saved["accounts"].as_array().into_iter().flatten();
    let accounts_complete=draft["accounts"].as_array().into_iter().flatten().all(|account|
        account_complete(account)||saved_accounts.clone().any(|prior|prior==account));
    let tiers_complete=draft["priceTiers"]==saved["priceTiers"]||
        bando_data_access::price_tiers::slots(draft).as_array().into_iter().flatten().all(|row|
            row["active"]!=true||price_tier_name_complete(&field(row,"name")));
    accounts_complete&&tiers_complete
}
fn account_complete(account:&Value)->bool {
    ["bank","number","holder"].iter().all(|field|
        account.get(field).and_then(Value::as_str)
            .is_some_and(|value|!value.trim().is_empty())
    )
}
/// A Settings text field keeps the shared 36pt input style but not the
/// available width of an entire management card.
fn edit_input_width<'a>(
    ui:&mut Ui,draft:&mut Value,key:&str,label:impl Into<FormLabel<'a>>,role:FormTextRole,row_role:FieldRow
){
    let mut current=if key=="senderName"{
        canonical(key,draft.get(key)).as_str().unwrap_or("").to_owned()
    }else{field(draft,key)};
    let response=settings_layout::form_text_controls(ui,label,row_role,role,&mut current,false);
    if response.changed(){
        if key=="senderAddress"&&field(draft,key)!=current{
            draft["senderPostcode"]=json!("");
            draft["senderOfficialAddress"]=Value::Null;
        }else if key=="senderPostcode"&&field(draft,key)!=current{
            draft["senderOfficialAddress"]=Value::Null;
        }else if key=="address"&&field(draft,key)!=current&&draft.get("postcode").is_some(){
            draft["postcode"]=json!("");
            if let Some(object)=draft.as_object_mut(){object.remove("officialAddress");}
        }else if key=="postcode"&&field(draft,key)!=current{
            if let Some(object)=draft.as_object_mut(){object.remove("officialAddress");}
        }
        draft[key]=json!(current);
    }
}
fn account_table_columns()->[f32;4]{
    let [bank,number,holder]=theme::SETTINGS_ACCOUNT_FIELD_WIDTHS;
    [bank,number,holder,theme::SETTINGS_ACCOUNT_ACTION_COLUMN_WIDTH]
}

fn card_section(ui:&mut Ui,title:&str,body:impl FnOnce(&mut Ui)){
    settings_layout::card_header(ui,title,None,None);
    body(ui);
}
fn card(ui:&mut Ui,title:&str,body:impl FnOnce(&mut Ui)){
    settings_layout::card_surface(ui,|content|card_section(content,title,body));
}
fn account_display(account:&Value)->String{
    format!("{} {} {}",field(account,"bank"),field(account,"number"),field(account,"holder"))
}
fn directory_picker<'a>(ui:&mut Ui,row:&mut Value,key:&str,label:impl Into<FormLabel<'a>>,options:&[Value],account:bool,row_role:FieldRow){
    let mut selected=field(row,key);
    let display=|item:&Value|if account{account_display(item)}else{field(item,"name")};
    let preview=options.iter().find(|item|field(item,"id")==selected)
        .map(display).unwrap_or_else(||"미지정".to_owned());
    let caption=crate::dropdown::DropdownCaption::new(&preview,selected.is_empty());
    let choices=std::iter::once((String::new(),"미지정".to_owned())).chain(
        options.iter().filter(|item|item["active"].as_bool()!=Some(false)&&(!account||account_complete(item)))
            .map(|item|(field(item,"id"),display(item))));
    settings_layout::form_selection_controls(ui,label,row_role,FormSelectionRole::Directory,caption,&mut selected,choices);
    if field(row,key)!=selected{row[key]=json!(selected);}
}
fn object_particle(name:&str)->&'static str{
    if name.chars().last().is_some_and(|c| ('가'..='힣').contains(&c)&&(c as u32-'가' as u32)%28!=0){"을"}else{"를"}
}
fn channel_locations_ready(modal:&ChannelModal)->bool{
    modal.locations_committed&&modal.row["dispatchLocationIds"].as_array().is_some_and(|ids|
        !ids.is_empty()&&(ids.len()==1||modal.default_location_answered))
}
fn channel_free_parcel_ready(modal:&ChannelModal)->bool{
    let freight=&modal.row["policy"]["freight"];
    freight["kind"]=="REGISTERED_TARIFF"||modal.free_parcel_answered&&
        (freight["kind"]!="DELIVERY_GROUP_WITH_FREE_PARCEL"||modal.free_parcel_minimum_confirmed&&freight["minimum"].as_i64().is_some_and(|n|n>0))
}
fn channel_ready_through(modal:&ChannelModal,locations:&[Value])->usize{
    if !channel_can_answer_intake(modal,locations,false)||!channel_order_ready(modal,false){0}
    else if !channel_locations_ready(modal){1}
    else if !channel_payment_ready(modal,channel_uses_parcel_policy(&modal.row)){2}
    else{3}
}
fn channel_primary_location(included:&[String],previous:&str)->String{
    match included{
        [only]=>only.clone(),
        _ if included.iter().any(|id|id==previous)=>previous.to_owned(),
        _=>String::new(),
    }
}

fn channel_location_controls(ui:&mut Ui,row:&mut Value,locations:&[Value],
    committed:&mut bool,default_answered:&mut bool,editing:bool)->bool{
    use bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods;
    use typography::ManagementTableCellRole::Text;
    let previous=field(row,"defaultDispatchLocationId");
    let mut included=row["dispatchLocationIds"].as_array().map(|ids|ids.iter().filter_map(Value::as_str)
        .map(str::to_owned).collect::<Vec<_>>()).unwrap_or_else(||
        (!previous.is_empty()).then(||previous.clone()).into_iter().collect());
    let before=included.clone();
    let mut primary=previous.clone();
    let active=locations.iter().filter(|location|location["active"]!=false).collect::<Vec<_>>();
    let columns=settings_layout::channel_location_columns(ui);
    let mut change=None;
    crate::table::registry_table_framed_rows(ui,"channel-dispatch-locations",
        settings_layout::CHANNEL_LOCATION_HEADINGS,columns,settings_layout::CHANNEL_LOCATION_ROWS,
        active.len(),|index|crate::table::RowTone::SelectedIf(
            active[index]["id"].as_str().is_some_and(|id|included.iter().any(|old|old==id))),
        |row,[use_cell,name_cell,methods_cell],index,rect|{
            let location=active[index];
            let id=field(location,"id");
            let mut checked=included.contains(&id);
            let available=checked||bando_data_access::validate_dispatch_fulfillment(location,true).is_ok();
            if crate::checkbox::management_table_checkbox(row,use_cell,rect,&mut checked,available,(&id,"use")).changed(){
                change=Some((id.clone(),checked));
            }
            let name=field(location,"name");
            crate::table::registry_cell(row,name_cell,&name,Text,false,(&id,"name"));
            crate::table::registry_cell(row,methods_cell,&dispatch_fulfillment_label(location),Text,false,(&id,"methods"));
        });
    if let Some((id,checked))=change{
        if checked{included.push(id);}else{included.retain(|old|old!=&id);}
        primary=channel_primary_location(&included,&primary);
        if !editing{
            *committed=!active.is_empty()&&active.iter().filter(|location|bando_data_access::validate_dispatch_fulfillment(location,true).is_ok())
                .all(|location|included.contains(&field(location,"id")));
            *default_answered=false;
        }
    }
    if !editing{
        if *committed||!included.is_empty(){crate::popup::modal_framed_table_followup(ui);}
        crate::ui_layout::interview_multiselect_footer(ui,"channel-location-complete",committed,!included.is_empty());
    }
    if included==before && primary==previous{return false;}
    if included.len()>1&&primary.is_empty(){adopt_interview_sources(row);}
    row["dispatchLocationIds"]=json!(included);
    row["defaultDispatchLocationId"]=json!(primary);
    let _=project_channel_location_methods(row,locations);
    true
}

fn channel_offers_default_location(modal:&ChannelModal,editing:bool)->bool{
    (editing||modal.locations_committed)&&modal.row["dispatchLocationIds"].as_array().is_some_and(|ids|ids.len()>1)
}
fn show_channel_default_location(ui:&mut Ui,row:&mut Value,locations:&[Value],default_answered:&mut bool)->bool{
    let included=|id:&str|row["dispatchLocationIds"].as_array().is_some_and(|ids|ids.iter().any(|old|old.as_str()==Some(id)));
    let active=locations.iter().filter(|location|location["active"]!=false);
    let primary=field(row,"defaultDispatchLocationId");
    let choices=active.filter(|location|included(&field(location,"id")))
        .map(|location|{
            let name=field(location,"name");
            (field(location,"id"),format!("{name}{} 미리 선택합니다.",object_particle(&name)))
        }).chain(std::iter::once(("per-order".into(),"매 주문마다 출고지를 직접 선택합니다.".into()))).collect::<Vec<_>>();
    let mut answer=if *default_answered{if primary.is_empty(){"per-order".into()}else{primary.clone()}}else{String::new()};
    let old=answer.clone();
    interview_dropdown(ui,"channel-default-location","이 판매 경로로 새 주문을 등록할 때,","어느 출고지를 미리 선택해 둘까요?",&mut answer,&choices,None);
    if answer!=old{
        *default_answered=true;
        row["defaultDispatchLocationId"]=json!(if answer=="per-order"{String::new()}else{answer});
        if field(row,"defaultDispatchLocationId").is_empty(){adopt_interview_sources(row);}
        let _=bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods(row,locations);
        return primary!=field(row,"defaultDispatchLocationId");
    }
    false
}

#[cfg(test)]
#[test]
fn channel_primary_location_is_exclusive_and_only_uses_selected_origins(){
    let factory="factory".to_owned();
    let store="store".to_owned();
    assert_eq!(channel_primary_location(&[factory.clone(),store.clone()],&store),store);
    assert_eq!(channel_primary_location(&[factory.clone(),store.clone()],"removed"),"");
    assert_eq!(channel_primary_location(&[factory.clone()],&store),factory);
    assert_eq!(channel_primary_location(&[],&factory),"");
}

// Read the location groups only; a channel's customer charge policy is separate.
fn channel_freight_reference(row:&Value,locations:&[Value],shipping:Option<&Value>)->Vec<(String,String,bool)>{
    use bando_data_access::native_rules::sales_channel_policy::dispatch_supports_fulfillment;
    let primary=row["defaultDispatchLocationId"].as_str().unwrap_or_default();
    let selected=row["dispatchLocationIds"].as_array();
    let mut result=locations.iter().filter_map(|location|{
        let id=location["id"].as_str().filter(|id|!id.is_empty())?;
        if location["active"]==false||!selected.map_or(id==primary,|ids|ids.iter().any(|v|v.as_str()==Some(id))){
            return None;
        }
        let method=if !dispatch_supports_fulfillment(location,"PARCEL"){
            "택배 미사용".to_owned()
        }else{
            let count=shipping.and_then(|snapshot|snapshot["groups"].as_array()).map(|groups|
                groups.iter().filter(|group|group["deletedAt"].is_null()&&
                    bando_data_access::shipping_group_origin(group)==id).count());
            match count{
                Some(0)=>"배송그룹별 운임 (등록된 그룹 없음)".to_owned(),
                _=>"배송그룹별 운임".to_owned(),
            }
        };
        Some((field(location,"name"),method,id==primary))
    }).collect::<Vec<_>>();
    result.sort_by_key(|(_,_,primary)| !*primary);
    result
}

fn show_channel_free_parcel_controls(ui:&mut Ui,row:&mut Value,answered:&mut bool,minimum_confirmed:&mut bool){
    let freight=&mut row["policy"]["freight"];
    if freight.is_null(){*freight=json!("DELIVERY_GROUP");}
    let enabled=freight["kind"]=="DELIVERY_GROUP_WITH_FREE_PARCEL";
    let mut selected=if *answered{if enabled{"on"}else{"off"}}else{""}.to_owned();
    let previous=selected.clone();
    interview_dropdown(ui,"channel-free-parcel","택배로 보낼 때","상품 합계가 일정 금액 이상이면 택배비가 무료인가요?",&mut selected,
        &[("off".into(),"무료배송 조건이 없습니다.".into()),("on".into(),"상품 합계가 일정 금액 이상이면 택배비가 무료입니다.".into())],None);
    if selected!=previous{
        *answered=true;
        let next=selected=="on";
        if enabled!=next{
            *minimum_confirmed=false;
            *freight=if next{json!({"kind":"DELIVERY_GROUP_WITH_FREE_PARCEL","minimum":null})}
                else{json!("DELIVERY_GROUP")};
        }
    }
}
fn channel_asks_free_parcel_minimum(modal:&ChannelModal)->bool{
    modal.row["policy"]["freight"]["kind"]=="DELIVERY_GROUP_WITH_FREE_PARCEL"
}
fn show_channel_free_parcel_minimum(ui:&mut Ui,row:&mut Value,confirmed:&mut bool){
    let label=if row["policy"]["transactionType"]=="B2C"{"주문의 상품 합계가"}else{"상품 합계가"};
    let freight=&mut row["policy"]["freight"];
    crate::ui_effects::conditional_panel_row(ui,"channel-free-parcel-minimum",true,theme::INPUT_HEIGHT,|line|{
        let value=freight["minimum"].as_i64();
        let mut amount=value.map(crate::input::money_edit_text).unwrap_or_default();
        let response=settings_layout::form_money_sentence_controls(line,FormLabel::required(label,amount.is_empty()),
            &mut amount,typography::form_control_label("이상이면 고객에게 택배비를 청구하지 않습니다."));
        if response.changed(){
            *confirmed=false;
            freight["minimum"]=json!(crate::input::parse_money_input(&amount).filter(|amount|*amount>0));
        }
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("free parcel minimum",response.rect,line.clip_rect(),None);
        // The first digit is a draft, not consent to advance the interview.
        if response.lost_focus(){
            *confirmed=freight["minimum"].as_i64().is_some_and(|minimum|minimum>0);
        }
    });
}

fn show_channel_freight_reference(ui:&mut Ui,row:&Value,locations:&[Value],shipping:Option<&Value>){
    use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt};
    crate::popup::modal_form_row_spacing(ui);
    let trigger=ui.push_id(("channel-freight-reference",field(row,"id")),|ui|
        crate::button::action(ui,"출고지별 택배비 설정 보기",theme::ButtonRole::Standard,true)).inner;
    crate::overlay::show_menu(&trigger,None,|ui|{
            let width=(ui.ctx().content_rect().width()-theme::SPACE_24).clamp(1.0,700.0);
            ui.apply_shared_width(CardWidthPolicy::Fixed,width);
            let reference=channel_freight_reference(row,locations,shipping);
            if reference.is_empty(){
                settings_layout::readonly_row(ui, "출고지", "미지정");
                return;
            }
            use typography::ManagementTableCellRole::Text;
            let columns=crate::table::RegistryColumns::balanced_text([150.0,250.0],1).left_text_headings();
            crate::table::registry_table_framed_rows(ui,"channel-freight-reference-table",
                ["출고지","택배비 계산 방식"],columns,reference.len().clamp(1,4),reference.len(),
                |index|crate::table::RowTone::SelectedIf(reference[index].2),
                |row,[name_cell,method_cell],index,_|{
                    let (name,method,primary)=&reference[index];
                    let caption=if *primary{format!("{name} (주 사용)")}else{name.clone()};
                    crate::table::registry_cell(row,name_cell,&caption,Text,false,(index,"origin"));
                    crate::table::registry_cell(row,method_cell,method,Text,false,(index,"method"));
                });
        });
}

#[cfg(test)]
#[test]
fn channel_freight_reference_floats_without_moving_free_parcel_controls(){
    use crate::ui_test_support::{assert_rect_geometry,painted_text_rects,test_context};
    let ctx=test_context();
    let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
    let mut row=json!({"id":"fixture","defaultDispatchLocationId":"FACTORY","dispatchLocationIds":["FACTORY","STORE"],
        "policy":{"transactionType":"B2B","freight":"DELIVERY_GROUP"}});
    let locations=[json!({"id":"FACTORY","name":"공장","fulfillmentMethods":["PARCEL"]}),
        json!({"id":"STORE","name":"매장","fulfillmentMethods":["PARCEL"]})];
    let (mut answered,mut confirmed)=(true,false);
    let mut time=0.0;
    let mut draw=|events|{
        time+=0.05;
        ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                show_channel_freight_reference(ui,&row,&locations,None);
                show_channel_free_parcel_controls(ui,&mut row,&mut answered,&mut confirmed);
            });
        })
    };
    let initial=draw(vec![]);
    let caption="출고지별 택배비 설정 보기";
    let free="무료배송 조건이 없습니다.";
    let button=painted_text_rects(&initial,caption)[0].0.center();
    let click=|pos,pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
        pressed,modifiers:egui::Modifiers::NONE};
    assert!(painted_text_rects(&initial,"택배비 계산 방식").is_empty());
    let _=draw(vec![egui::Event::PointerMoved(button),click(button,true)]);
    let _=draw(vec![click(button,false)]);
    let shown=draw(vec![]);
    for label in [caption,free]{
        assert_rect_geometry(label,painted_text_rects(&initial,label)[0].0,
            painted_text_rects(&shown,label)[0].0,0.5);
    }
    for label in ["택배비 계산 방식","공장 (주 사용)","매장"]{
        assert!(!painted_text_rects(&shown,label).is_empty(),"{label}");
    }
    let outside=egui::pos2(1100.0,410.0);
    let _=draw(vec![egui::Event::PointerMoved(outside),click(outside,true)]);
    let _=draw(vec![click(outside,false)]);
    let closed=draw(vec![]);
    assert!(painted_text_rects(&closed,"택배비 계산 방식").is_empty());
    assert_rect_geometry(free,painted_text_rects(&initial,free)[0].0,
        painted_text_rects(&closed,free)[0].0,0.5);
    assert_eq!(row["policy"]["freight"],"DELIVERY_GROUP");
}

#[cfg(test)]
#[test]
fn channel_freight_reference_tracks_selection_and_actual_settings(){
    let locations=vec![
        json!({"id":"STORE","name":"매장","fulfillmentMethods":["PARCEL"]}),
        json!({"id":"FACTORY","name":"공장","fulfillmentMethods":["PARCEL"]}),
        json!({"id":"quick","name":"퀵","fulfillmentMethods":["QUICK"]}),
        json!({"id":"retired","name":"이전 공장","active":false,"fulfillmentMethods":["PARCEL"]}),
        json!({"id":"other","name":"별관","fulfillmentMethods":["PARCEL"]}),
    ];
    let shipping=json!({"groups":[{"id":"legacy"},{"id":"deleted","dispatchLocationId":"STORE","deletedAt":"old"}],
        "amountTariffs":[{"id":"named","name":"이전 금액별 정책"}]});
    let mut row=json!({"defaultDispatchLocationId":"FACTORY","dispatchLocationIds":["STORE","FACTORY","quick","retired"],
        "policy":{"freight":"DELIVERY_GROUP"}});
    let snapshot=row.clone();
    let reference=channel_freight_reference(&row,&locations,Some(&shipping));
    assert_eq!(row,snapshot);
    assert_eq!(reference.len(),3);
    assert_eq!(reference[0],("공장".to_owned(),"배송그룹별 운임".to_owned(),true));
    assert_eq!(reference[1].1,"배송그룹별 운임 (등록된 그룹 없음)");
    assert_eq!(reference[2].1,"택배 미사용");
    row["policy"]["freight"]=json!({"kind":"REGISTERED_TARIFF","tariffId":"named"});
    assert_eq!(channel_freight_reference(&row,&locations,Some(&shipping)),reference);
    row["dispatchLocationIds"]=json!([]);
    assert!(channel_freight_reference(&row,&locations,Some(&shipping)).is_empty());
    row.as_object_mut().unwrap().remove("dispatchLocationIds");
    assert_eq!(channel_freight_reference(&row,&locations,Some(&shipping)).len(),1);
}

fn settings_title_row(
    ui:&mut Ui,conflict:bool,restore_enabled:bool,labels:&[(&str,bool,bool)]
)->(bool,Option<egui::Rect>,egui::Rect,f32,Option<usize>){
    let mut restore=false;
    let mut restore_rect=None;
    let mut content_right=0.0;
    let (selected,title_rect,())=crate::ui_layout::management_page_header(ui,"설정",labels,|heading|{
        content_right=heading.max_rect().right();
        if conflict{
            heading.with_layout(Layout::right_to_left(Align::Center),|actions|{
                let response=crate::button::action(
                    actions,"저장된 설정 불러오기",ButtonRole::Standard,restore_enabled
                );
                restore_rect=Some(response.rect);
                restore=response.clicked();
            });
        }
    });
    (restore,restore_rect,title_rect,content_right,selected)
}

// This is the existing read-only directory lookup's revision-conflict result.
// Do not use it to retry a mutation or to swallow another lookup error.
const DIRECTORY_USAGE_STALE:&str="업무 정보가 변경되었습니다. 저장된 설정을 다시 불러오세요.";

fn load_directory_usage_with_refresh(
    revision:u64,load_settings:impl FnOnce()->Result<Value,String>,
    load_usage:impl Fn(u64)->Result<Value,String>,
)->Result<(u64,Option<Value>,Value),String>{
    match load_usage(revision){
        Ok(usage)=>Ok((revision,None,usage)),
        Err(error) if error==DIRECTORY_USAGE_STALE=>{
            let latest=load_settings()?;
            let next=latest["revision"].as_u64().ok_or(error)?;
            Ok((revision,Some(latest),load_usage(next)?))
        }
        Err(error)=>Err(error),
    }
}

impl SettingsView{
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut loading=crate::screen_refresh::ReadRefresh::default();
        loading.submit_required(ctx,move||gateway.load_settings());
        Self{
            tab:SettingsTab::Basic,tab_snapshots:crate::view_state::NavigationSnapshots::new(0),source:Value::Null,draft:Value::Null,
            loaded:false,loading,saving:None,
            folder_picker:None,requested_tab:None,switch_after_save:false,
            reload_confirmation:false,account_transfer:None,sender_modal:None,dispatch_modal:None,catalog_tab:Default::default(),business_modal:None,channel_modal:None,channel_delete:None,
            dispatch_usage_job:crate::latest_job::LatestJob::default(),dispatch_usage_revision:None,dispatch_usage:Value::Null,
            error:None,notice:None,address_popup:None,
            address_install_job:crate::latest_job::LatestJob::default()
        }
    }
    pub(crate) fn suspend_navigation(&mut self,now:std::time::Instant){
        self.tab_snapshots.suspend(now);
        self.catalog_tab.leave();
        // A reception edit can change explicit directory references without
        // changing the operating settings revision.
        self.dispatch_usage_job.invalidate();self.dispatch_usage_revision=None;self.dispatch_usage=Value::Null;
    }
    fn sync_tab_navigation(&mut self){
        self.tab_snapshots.visit(self.tab as usize,std::time::Instant::now());
    }
    pub(crate) fn reset_navigation(&mut self){
        if self.dirty()||self.busy(){return;}
        self.tab=SettingsTab::Basic;self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);
    }
    pub fn dirty(&self)->bool{
        self.loaded && changed(settings(&self.source),&self.draft)
    }
    pub fn busy(&self)->bool{
        self.loading.pending()||self.saving.is_some()||
            self.folder_picker.is_some()||self.address_popup.is_some()||self.account_transfer.is_some()||self.sender_modal.is_some()||self.dispatch_modal.is_some()||self.business_modal.is_some()||self.catalog_tab.active()||self.has_channel_modal()
    }
    pub fn read_only(&self)->bool {
        self.loading.required() || !crate::license_access::allowed() ||
            !self.source["writePathAvailable"].as_bool().unwrap_or_else(||
                !self.source.get("readOnly").and_then(Value::as_bool).unwrap_or(true))
    }
    pub fn discard(&mut self){
        self.draft=settings(&self.source).clone();
        self.address_popup=None;
        self.error=None;
        self.requested_tab=None;
        self.switch_after_save=false;
    }
    fn reload(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context){
        // Keep the previous view until the requested reload is verified.
        self.loading.submit_required(ctx,move||gateway.load_settings());
    }
    pub fn poll(&mut self,ctx:&Context){
        if self.catalog_tab.poll(){self.notice=Some("상품군을 저장했습니다.".into());}
        if let Some(result)=self.dispatch_usage_job.poll(){
            match result{
                Ok((revision,latest,usage))=>{
                    if self.source["revision"].as_u64()==Some(revision){
                        if let Some(latest)=latest{
                            // The worker may return after a new edit or modal opened.
                            // Never replace a draft (or silently rebase a pending save).
                            if !self.dirty()&&!self.busy()&&self.requested_tab.is_none(){
                                self.draft=settings(&latest).clone();
                                self.source=latest;
                                self.dispatch_usage_revision=self.source["revision"].as_u64();
                                self.dispatch_usage=usage;
                                self.apply_scale(ctx);
                            }
                        }else{
                            self.dispatch_usage=usage;
                        }
                    }
                }
                Err(error)=>{
                    self.dispatch_usage=Value::Null;
                    if error!=DIRECTORY_USAGE_STALE{
                        self.error=Some(error);
                    }
                }
            }
        }
        if let Some(Err(error))=self.address_install_job.poll(){
            crate::floating_notice::publish(ctx,"settings.action",crate::floating_notice::Tone::Error,error);
        }
        match self.loading.poll(){
            Some(Ok(state))=>{
                self.draft=settings(&state).clone();
                self.source=state;
                self.dispatch_usage_job.invalidate();self.dispatch_usage_revision=None;self.dispatch_usage=Value::Null;
                self.loading.verified();
                self.loaded=true;self.error=None;
                self.apply_scale(ctx);
            }
            Some(Err(error))=>{self.error=Some(error);self.loaded=true;}
            None=>{}
        }
        if let Some((kind,rx))=self.saving.as_ref(){
            match rx.try_recv(){
                Ok(Ok(mut state))=>{
                    let notice=state.as_object_mut().and_then(|map|map.remove("saveNotice"))
                        .and_then(|value|value.as_str().map(str::to_owned));
                    let was_scale=*kind==SaveKind::Scale;
                    // A scale-only save may run while unrelated draft fields
                    // are dirty. Keep those employee edits untouched.
                    if was_scale{
                        self.source=state;
                        self.draft["uiScale"]=settings(&self.source)["uiScale"].clone();
                    }else{
                        self.source=state;
                        self.draft=settings(&self.source).clone();
                    }
                    self.saving=None;self.error=None;
                    crate::display_format::publish_dispatch_labels(ctx,settings(&self.source));
                    self.notice=Some(notice.unwrap_or_else(||"설정을 저장했습니다.".into()));
                    self.apply_scale(ctx);
                    if self.switch_after_save{
                        if let Some(next)=self.requested_tab.take(){self.tab=next;}
                        self.switch_after_save=false;
                    }
                }
                Ok(Err(error))=>{
                    self.saving=None;self.error=Some(error);
                    self.switch_after_save=false;
                }
                Err(mpsc::TryRecvError::Disconnected)=>{
                    self.saving=None;
                    self.error=Some("설정 저장 여부를 확인할 수 없습니다.\n저장된 내용을 먼저 확인해 주세요.".into());
                    self.switch_after_save=false;
                }
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
        if let Some((key,rx))=self.folder_picker.as_ref(){
            match rx.try_recv(){
                Ok(Ok(selected))=>{
                    if let Some(path)=selected{self.draft[key]=json!(path);}
                    self.folder_picker=None;
                }
                Ok(Err(error))=>{
                    self.error=Some(error);
                    self.folder_picker=None;
                }
                Err(mpsc::TryRecvError::Disconnected)=>{
                    self.error=Some("폴더 선택을 완료하지 못했습니다.".into());
                    self.folder_picker=None;
                }
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
    }
    fn apply_scale(&self,ctx:&Context){
        if let Some(scale)=settings(&self.source).get("uiScale").and_then(Value::as_u64){
            if matches!(scale,90|100|110|125){
                ctx.set_zoom_factor(scale as f32/100.0);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn synthetic_race_toggle_channel(&mut self,gateway:Arc<dyn BandoGateway>,ctx:&Context,id:&str)->bool{
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(8);
        self.tab=SettingsTab::Channels;
        loop{
            let _=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|self.show_page(ui,Arc::clone(&gateway)));
            });
            if self.loaded&&!self.busy()&&self.dispatch_usage["revision"]==self.source["revision"]&&self.source["revision"].is_u64(){break;}
            assert!(std::time::Instant::now()<deadline,"settings usage load timeout");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let row=self.draft["salesChannels"].as_array().unwrap().iter().find(|row|row["id"]==id).unwrap().clone();
        let d=self.directory_detail(settings_registry::Role::Channel,&row);
        println!("RACE_UI active={} current={} toggle_allowed={} counts={}",d.active,d.current,d.toggle_reason.is_none(),self.dispatch_usage["channels"][id]);
        let applied=self.apply_directory_detail(settings_registry::Role::Channel,&row,settings_layout::DetailAction::Toggle);
        if !applied{return false;}
        self.save(Arc::clone(&gateway),ctx.clone());
        while self.busy(){
            self.poll(ctx);
            assert!(std::time::Instant::now()<deadline,"settings save timeout");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(self.error.is_none(),"settings save: {:?}",self.error);
        assert!(!self.dirty(),"settings save not committed");
        true
    }
    pub fn save(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context){
        self.save_keys(gateway,ctx,SaveKind::Regular);
    }
    fn save_keys(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context,kind:SaveKind){
        if !self.loaded || self.busy() || self.read_only(){return;}
        if kind==SaveKind::Regular&&!settings_required_complete(settings(&self.source),&self.draft){return;}
        let (changes,expected)=diff(
            settings(&self.source),&self.draft,kind==SaveKind::Scale
        );
        if changes.as_object().is_none_or(Map::is_empty){
            if self.switch_after_save{
                if let Some(tab)=self.requested_tab.take(){self.tab=tab;}
                self.switch_after_save=false;
            }
            return;
        }
        crate::floating_notice::dispatch_pointer(&ctx,"settings.action");
        let (tx,rx)=mpsc::channel();
        self.saving=Some((kind,rx));
        self.error=None;
        self.notice=None;
        thread::spawn(move||{
            let result=gateway.patch_settings(changes,expected);
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    pub fn request_tab(&mut self,next:SettingsTab){
        if self.tab==next || self.busy(){return;}
        if self.dirty(){self.requested_tab=Some(next);}
        else{self.tab=next;}
    }
    pub fn has_tab_confirmation(&self)->bool{
        self.requested_tab.is_some()
    }
    pub fn show_tab_confirmation(
        &mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>
    ){
        if self.requested_tab.is_none(){return;}
        crate::popup::modal_backdrop(ctx,"settings-tab-changes-backdrop",false);
        match crate::popup::show_settings_save_confirmation(
            ctx,area,"settings-tab-unsaved","저장하지 않은 변경사항",
            "현재 탭에서 수정한 설정이 있습니다. 변경사항을 저장할까요?",
            "저장하고 이동",!self.busy(),self.save_enabled()
        ){
            crate::popup::ChangeDecision::Cancel=>{
                self.requested_tab=None;
                self.switch_after_save=false;
            },
            crate::popup::ChangeDecision::Save=>{
                self.switch_after_save=true;
                self.save(gateway.clone(),ctx.clone());
            }
            crate::popup::ChangeDecision::Discard=>{
                self.draft=settings(&self.source).clone();
                if let Some(next)=self.requested_tab.take(){self.tab=next;}
            }
            crate::popup::ChangeDecision::Pending=>{}
        }
    }
    fn choose_folder(&mut self,key:&str,ctx:Context){
        if self.folder_picker.is_some()||self.saving.is_some()||self.read_only(){return;}
        crate::floating_notice::dispatch_pointer(&ctx,"settings.action");
        let key=key.to_owned();
        let (tx,rx)=mpsc::channel();
        self.folder_picker=Some((key.clone(),rx));
        thread::spawn(move||{
            #[cfg(target_os="windows")]
            let picked=(||->Result<Option<String>,String>{
                let Some(path)=rfd::FileDialog::new()
                    .set_title("폴더 선택").pick_folder() else{
                    return Ok(None);
                };
                let path=std::fs::canonicalize(&path)
                    .map_err(|_|"선택한 폴더에 접근할 수 없습니다.".to_owned())?;
                if !path.is_dir(){
                    return Err("파일이 아닌 폴더를 선택해야 합니다.".into());
                }
                if key=="excelDirectory"{
                    // The original Tauri choose_excel_directory creates
                    // these five top-level business folders when accepted.
                    for name in [
                        "공장 발송","매장 발송","공장 회신","상품 관리","거래처 관리"
                    ]{
                        let child=path.join(name);
                        std::fs::create_dir_all(&child)
                            .map_err(|e|format!("{name} 보관 폴더 생성 실패: {e}"))?;
                        let resolved=std::fs::canonicalize(&child)
                            .map_err(|_|"보관함 폴더를 확인할 수 없습니다.".to_owned())?;
                        if !resolved.starts_with(&path){
                            return Err("Excel 하위 폴더가 보관함 밖에 있습니다.".into());
                        }
                    }
                }
                Ok(Some(path.to_string_lossy().into_owned()))
            })();
            #[cfg(not(target_os="windows"))]
            let picked:Result<Option<String>,String>=Ok(None);
            let _=tx.send(picked);
            ctx.request_repaint();
        });
    }
    fn open_folder(&mut self,path:&str){
        if !std::path::Path::new(path).is_dir(){
            self.error=Some("보관함 폴더를 찾을 수 없습니다. 폴더를 다시 선택해 주세요.".into());
            return;
        }
        #[cfg(target_os="windows")]
        {
            if open::that(path).is_err(){
                self.error=Some("보관함 폴더를 열 수 없습니다. 폴더 위치와 접근 권한을 확인해 주세요.".into());
            }
        }
        #[cfg(not(target_os="windows"))]
        {self.error=Some("폴더 열기는 Windows 환경에서 사용할 수 있습니다.".into());}
    }
    pub fn show_page(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>){
        crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::ExplicitVertical);
        self.poll(ui.ctx());
        crate::floating_notice::sync(
            ui.ctx(),"settings.result","settings.action",
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"settings.error","settings.action",
            crate::floating_notice::Tone::Error,self.error.as_deref()
        );
        // Conflict recovery stays in the existing title bar instead of
        // inserting a row between tabs and content on an async error.
        let conflict=self.error.as_deref().is_some_and(|error|
            error.contains("다른 화면에서 바뀌었습니다")
                ||error.contains("다른 작업에서 변경된 설정")
                ||error.contains("설정 충돌")
        );
        let (reload,_,_,_,selected_tab)=settings_title_row(
            ui,conflict,!self.busy(),&SettingsTab::DISPLAY_ORDER.map(|tab|(tab.label(),self.tab==tab,true))
        );
        if reload{self.reload_confirmation=true;}
        if let Some(tab)=selected_tab {
            self.request_tab(SettingsTab::DISPLAY_ORDER[tab]);
        }
        if self.tab!=SettingsTab::Catalog{self.catalog_tab.leave();}
        self.sync_tab_navigation();
        ui.push_id(("settings-navigation",self.tab as usize,self.tab_snapshots.epoch(self.tab as usize)),|ui|{
        if !self.loaded || self.source.is_null(){
            crate::card::management_pending_primary_card(ui);
            return;
        }
        let editable=!self.read_only() && !self.busy();
        if self.tab==SettingsTab::Basic{
            self.show_basic(ui,editable,Arc::clone(&gateway));
        }else{
            let clicked=crate::ui_layout::management_scroll_page(ui,("settings-view",self.tab.label()),|scroll|{
                settings_layout::page_width(scroll,self.tab.page_role(),|scroll|{
                    match self.tab{
                        SettingsTab::Catalog=>{self.catalog_tab.show_catalog_registry(scroll,editable,Arc::clone(&gateway));false},
                        SettingsTab::Accounts=>self.show_accounts(scroll,editable,Arc::clone(&gateway)),
                        SettingsTab::Senders=>{
                            self.show_sender_registry(scroll,editable)
                        },
                        SettingsTab::Channels=>self.show_channel_registry(scroll,editable,Arc::clone(&gateway)),
                        SettingsTab::Files=>self.show_files(scroll,editable),
                        SettingsTab::System=>{self.show_system(scroll);false},
                        SettingsTab::Origins=>self.show_dispatch_locations(scroll,editable,Arc::clone(&gateway)),
                        SettingsTab::Basic=>unreachable!(),
                    }
                })
                });
            if clicked{self.save(gateway,ui.ctx().clone());}
        }
        });
    }
    pub(crate) fn save_enabled(&self)->bool{
        !self.read_only()&&!self.busy()&&self.dirty()&&settings_required_complete(settings(&self.source),&self.draft)
    }
    /// The last card owns the save action; the page scrolls normally.
    fn show_basic(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>){
        let clicked=crate::ui_layout::management_scroll_page(ui,"settings-basic-body",|body|{
            settings_layout::page_width(body,SettingsTab::Basic.page_role(),|body|
                self.show_basic_body(body,editable,Arc::clone(&gateway)))
        });
        if clicked{self.save(gateway,ui.ctx().clone());}
    }
    fn show_basic_body(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>)->bool{
        let mut stack=settings_layout::CardStack::new(ui);
        self.show_work_settings(&mut stack,editable,gateway);
        self.show_price_tiers(stack.next(),editable&&!self.busy()&&!self.read_only()&&self.source["mode"]=="business")
    }
    fn show_price_tiers(&mut self,ui:&mut Ui,editable:bool)->bool{
        let mut slots=bando_data_access::price_tiers::slots(&self.draft);
        let mut changed=false;
        settings_layout::card_surface(ui,|card|{
            let rows=slots.as_array_mut().expect("fixed price slots");
            let can_add=rows.iter().any(|row|row["active"]==false);
            let added=settings_layout::card_header(card,"가격 단계 관리",None,Some(("＋ 가격 단계 추가",editable&&can_add)));
            card.add_enabled_ui(editable,|form|{
                let delete_width=crate::button::registry_action_width(form,"삭제",ButtonRole::Danger,theme::SETTINGS_DISPATCH_ACTION_BUTTON_WIDTH);
                let captions=["기본 단계","추가 단계"];
                let preferred=crate::popup::measured_form_label_width(form.ctx(),captions,true);
                crate::popup::measured_form_grid(form,preferred,60.0+delete_width+theme::SPACE_8,|form|{
                for (index,row) in rows.iter_mut().enumerate(){
                    if row["active"]!=true{continue;}
                    form.push_id(("price-tier",index),|line|{
                        let label=captions[usize::from(index>=3)];
                        let name=field(row,"name");
                        let missing=!price_tier_name_complete(&name);
                        crate::popup::modal_grid_row(line,FormLabel::required(label,missing),|line|{
                            let width=theme::SETTINGS_PRICE_TIER_NAME_WIDTH.min(
                                (line.available_width()-delete_width-theme::SPACE_8).max(1.0));
                            let mut name=field(row,"name");
                            if crate::input::flexible_text_field(line,&mut name,width,"").changed(){
                                row["name"]=json!(name);changed=true;
                            }
                            if index>=3&&crate::button::action_with_min_width(line,"삭제",ButtonRole::Danger,true,delete_width).clicked(){
                                row["name"]=json!(bando_data_access::price_tiers::name(settings(&self.source),bando_data_access::price_tiers::IDS[index]));
                                row["active"]=json!(false);changed=true;
                            }
                        });
                    });
                }
                });
                if added{
                    if let Some(row)=rows.iter_mut().find(|row|row["active"]==false){
                        row["active"]=json!(true);changed=true;
                    }
                }
            });
            if changed{self.draft["priceTiers"]=slots;}
            settings_layout::card_save_footer(card,self.save_enabled())
        })
    }
    fn ensure_directory_usage(&mut self,ui:&Ui,gateway:Arc<dyn BandoGateway>)->Option<u64>{
        let revision=self.source["revision"].as_u64();
        if let Some(revision)=revision{
            if self.dispatch_usage_revision!=Some(revision){
                self.dispatch_usage_revision=Some(revision);self.dispatch_usage=Value::Null;
                let gateway=Arc::clone(&gateway);
                self.dispatch_usage_job.submit(ui.ctx().clone(),move||load_directory_usage_with_refresh(
                    revision,||gateway.load_settings(),|revision|gateway.dispatch_location_usage(revision)
                ));
            }
        }
        revision
    }
    fn show_dispatch_locations(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>)->bool{
        let _=self.ensure_directory_usage(ui,gateway);
        let rows=canonical("dispatchLocations",self.draft.get("dispatchLocations")).as_array().cloned().unwrap_or_default();
        let mut open=None;
        settings_registry::show(ui,settings_registry::Role::Dispatch,editable,rows.len(),|form,added|{
            if added{
                open=Some(DispatchModal{address_parts:None,row:json!({"mode":"DIRECT","active":true}),mode_locked:false,transfer:None,pending:None,error:None});
            }
            settings_registry::detail_rows(form,settings_registry::Role::Dispatch,"dispatch-registry",["입출고지 명칭","주소","출고 처리 방식","상품 인계 방식"],
                crate::table::RegistryColumns::balanced_text(theme::SETTINGS_DISPATCH_COLUMNS,4).left_text_headings(),
                rows.len(),editable,None,|row,cells,i,clicked,_|{
                    let location=&rows[i];let id=field(location,"id");
                    let active=location["active"]!=false;
                    let name=if active{field(location,"name")}else{format!("{} (일시 중지)",field(location,"name"))};
                    let address=field(location,"address");
                    let address=if address.trim().is_empty(){"—".into()}else{address};
                    let values=[name,address,dispatch_mode_label(location).into(),dispatch_fulfillment_label(location)];
                    for (j,value) in values.iter().enumerate(){
                        crate::table::registry_cell(row,cells[j],value,
                            if active{typography::ManagementTableCellRole::Text}else{typography::ManagementTableCellRole::Muted},false,(&id,j));
                    }
                    if clicked{
                        open=Some(DispatchModal{address_parts:None,row:location.clone(),mode_locked:false,transfer:None,pending:None,error:None});
                    }
                });
            if let Some(modal)=open{self.dispatch_modal=Some(modal);}
            Some(self.save_enabled())
        })
    }
    pub fn has_dispatch_modal(&self)->bool{self.dispatch_modal.is_some()}
    pub fn show_dispatch_modal(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        let Some(mut modal)=self.dispatch_modal.take()else{return;};
        if let Some(rx)=modal.pending.as_ref(){
            let result=match rx.try_recv(){
                Ok(result)=>Some(result),
                Err(mpsc::TryRecvError::Disconnected)=>Some(Err("작업 결과를 확인할 수 없습니다. 처리 내역을 먼저 확인해 주세요.".into())),
                Err(mpsc::TryRecvError::Empty)=>None,
            };
            if let Some(result)=result{
                modal.pending=None;
                match result{
                    Ok(state) if modal.transfer.is_some()=>{
                        self.source=state;self.draft=settings(&self.source).clone();
                        self.dispatch_usage_revision=None;self.error=None;self.notice=Some("입출고지 이전이 완료되었습니다.".into());
                        crate::display_format::publish_dispatch_labels(ctx,settings(&self.source));return;
                    }
                    Ok(_)=>modal.error=Some("입출고지 이전 결과를 확인하지 못했습니다.".into()),
                    Err(error)=>modal.error=Some(error),
                }
            }
        }
        let rows=canonical("dispatchLocations",self.draft.get("dispatchLocations")).as_array().cloned().unwrap_or_default();
        let allow_unconfigured=rows.iter().any(|row|
            row["id"]==modal.row["id"]&&row.get("fulfillmentMethods").is_none());
        let title=if modal.transfer.is_some(){"입출고지 이전"}else if field(&modal.row,"id").is_empty(){"입출고지 추가"}else{"입출고지 수정"};
        let busy=modal.pending.is_some()||self.address_popup.is_some();let mut cancel=false;let mut apply=false;let mut request=None;
        let original=rows.iter().find(|row|!field(&modal.row,"id").is_empty()&&row["id"]==modal.row["id"]);
        let can_manage=!self.read_only()&&!self.busy()&&!busy;
        let mut detail_action=None;
        let mut detail_transfer=None;
        if let Some(transfer)=modal.transfer.as_mut(){
            let role=settings_layout::TransferRole::Dispatch;
            let (closed,chosen)=settings_layout::transfer_dialog(ctx,area,role,busy,|body|{
                let result=settings_layout::transfer_form(body,!busy,|form|{
                    settings_layout::transfer_summary(form,role,&field(&modal.row,"address"),&field(&modal.row,"name"));
                    let counts=[transfer.counts[0],transfer.counts[1],transfer.counts[2],transfer.counts[4]];
                    let mut selections=[transfer.selected[0],transfer.selected[1],transfer.selected[2],transfer.selected[4]];
                    settings_layout::transfer_choices(form,role,counts,&mut selections,
                        ["상품별 출고지 지정","개별 운임","배송 그룹","판매 경로 기본 출고지"]);
                    transfer.selected=[selections[0],selections[1],selections[2],false,selections[3]];
                    settings_layout::transfer_target(form,role,|ui|{
                        let options=rows.iter().filter(|r|r["active"]!=false&&r["id"].as_str()!=Some(transfer.source.as_str())).collect::<Vec<_>>();
                        let caption=options.iter().find(|r|r["id"].as_str()==Some(transfer.choice.as_str()))
                            .map(|r|field(r,"name")).unwrap_or_else(||"입출고지 선택".into());
                        crate::popup::modal_grid_row(ui,"입출고지",|line|{
                            let width=line.available_width();
                            crate::dropdown::management_dropdown(line,&caption,width,!options.is_empty(),|menu|{
                                for row in &options{crate::dropdown::management_dropdown_option(menu,&mut transfer.choice,field(row,"id"),&field(row,"name"));}
                            });
                        });
                    });
                    if !transfer.choice.is_empty()&&transfer.selected.iter().any(|v|*v){
                        Some(json!({"revision":transfer.revision,"sourceId":transfer.source,"targetId":transfer.choice,
                            "counts":transfer.counts,"selected":transfer.selected}))
                    }else{None}
                });
                settings_layout::transfer_error(body,modal.error.as_deref(),busy);
                result
            });
            cancel=closed;apply=chosen.is_some();request=chosen;
        }else{
            let width=crate::popup::modal_bounded_content_width(area.width(),560.0);
            let height=settings_layout::dispatch_editor_body_height(ctx,area,width,original.is_some());
            crate::popup::modal_backdrop(ctx,"dispatch-editor-backdrop",false);
            let close=crate::popup::fixed_form_editor_window(ctx,title,"dispatch-editor",area,width,height,!busy,|workspace|{
                        settings_layout::editor_sections(workspace,"dispatch-editor-body",height,!busy,true,&mut modal,|sections,modal|{
                                    sections.section("입출고지 정보",|ui|{
                                        let mut name=field(&modal.row,"name");
                                        let response=crate::popup::modal_grid_row(ui,FormLabel::required("입출고지 명칭",name.trim().is_empty()),|line|{
                                            let width=line.available_width();
                                            crate::input::flexible_text_field(line,&mut name,width,"내부 사용자의 업무용 식별 명칭 (예: 매장1, 공장2, 창고)")
                                        });
                                        if response.changed(){modal.row["name"]=json!(name);modal.error=None;}
                                        let caption=crate::address_search_popup::base_address_caption(&field(&modal.row,"address"),modal.address_parts.is_some()||AddressParts::restore(&modal.row).is_some());
                                        if address_search_field_with_required(ui,&mut modal.row,&mut modal.address_parts,caption,false){
                                            self.address_popup=Some(AddressParts::chooser(modal.address_parts.as_ref(),&modal.row));
                                        }
                                        let mut mode=field(&modal.row,"mode");
                                        crate::popup::modal_grid_row(ui,FormLabel::required("출고 처리 방식",!matches!(mode.as_str(),"DIRECT"|"REQUEST")),|line|{
                                            let width=line.available_width().min(theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH);
                                            crate::dropdown::management_dropdown(line,dispatch_mode_label(&modal.row),width,!modal.mode_locked,|choices|{
                                                crate::dropdown::management_dropdown_option(choices,&mut mode,"DIRECT".into(),"직접 출고");
                                                crate::dropdown::management_dropdown_option(choices,&mut mode,"REQUEST".into(),"출고 요청");
                                            });
                                        });
                                        if mode!=field(&modal.row,"mode"){modal.row["mode"]=json!(mode);}
                                        let before=dispatch_fulfillment_selection(&modal.row);
                                        let mut selected=before;
                                        let label=if allow_unconfigured{"상품 인계 방식".into()}else{FormLabel::required("상품 인계 방식",!before.iter().any(|v|*v))};
                                        settings_layout::fulfillment_choices(ui,label,&mut selected);
                                        if selected!=before{
                                            if allow_unconfigured&&!selected.iter().any(|checked|*checked){
                                                if let Some(row)=modal.row.as_object_mut(){row.remove("fulfillmentMethods");}
                                            }else{
                                                modal.row["fulfillmentMethods"]=json!(bando_data_access::DISPATCH_FULFILLMENT_METHODS.iter()
                                                    .zip(selected).filter_map(|((code,_),checked)|checked.then_some(*code)).collect::<Vec<_>>());
                                            }
                                            modal.error=None;
                                        }
                                    });
                                    if let Some(original)=original{
                                        sections.section("상세 관리",|ui|{
                                            let id=field(original,"id");
                                            let legacy=matches!(id.as_str(),"STORE"|"FACTORY");
                                            let saved=canonical("dispatchLocations",settings(&self.source).get("dispatchLocations"));
                                            let persisted=saved.as_array().is_some_and(|r|r.iter().any(|r|r["id"].as_str()==Some(id.as_str())));
                                            let revision=self.source["revision"].as_u64();
                                            let ready=self.dispatch_usage["revision"].as_u64()==revision&&self.dispatch_usage["locations"].is_object();
                                            let counts:Option<[usize;6]>=if !persisted{Some([0;6])}else if ready{
                                                serde_json::from_value(self.dispatch_usage["locations"][&id].clone()).ok()
                                            }else{None};
                                            let channel_count=bando_data_access::channel_dispatch_reference_count(&self.draft,&id);
                                            let used=counts.is_none_or(|c|c.iter().any(|n|*n>0))||channel_count>0;
                                            let reason=if legacy{"기존 출고 방식에 연결된 출고지입니다.".to_owned()}else if let Some(c)=counts{
                                                let mut reasons=["상품","개별 운임","배송 그룹","기본 송하인"].into_iter().zip(c)
                                                    .filter_map(|(name,n)|(n>0).then(||format!("{name} {n}개에서 사용 중"))).collect::<Vec<_>>();
                                                if c[5]>0{reasons.push("기존 업무 기록에서 사용 중".into());}
                                                if channel_count>0{reasons.push(format!("판매 경로 {channel_count}개에서 사용 중"));}
                                                if used&&reasons.is_empty(){reasons.push("연결된 업무 정보에서 사용 중".into());}
                                                reasons.join("\n")
                                            }else{"입출고지 연결 정보 확인 중 또는 조회 실패".into()};
                                            let active=original["active"]!=false;
                                            let blocked=if !can_manage||self.address_popup.is_some(){Some("현재 설정을 변경할 수 없습니다.")}
                                                else if &modal.row!=original{Some("수정 내용을 적용한 후 실행하세요.")}
                                                else{None};
                                            let transfer_reason=blocked.or_else(||{
                                                if self.source["mode"]!="business"{Some("업무 DB에서만 입출고지를 이전할 수 있습니다.")}
                                                else if self.dirty(){Some("설정을 저장한 후 이전하세요.")}
                                                else if counts.is_none()||revision.is_none(){
                                                    Some(if self.dispatch_usage_job.pending(){"연결 정보를 확인하고 있습니다."}
                                                        else{"연결 정보를 확인하지 못했습니다. 설정을 다시 불러오세요."})
                                                }else if !counts.is_some_and(|c|c[..5].iter().any(|n|*n>0)){Some("이전할 연결 정보가 없습니다.")}
                                                else if !rows.iter().any(|r|r["id"]!=original["id"]&&r["active"]!=false){Some("이전할 다른 활성 입출고지가 없습니다.")}
                                                else{None}
                                            });
                                            let toggle_reason=blocked.or_else(||(legacy||(active&&used)).then_some(reason.as_str()));
                                            let delete_reason=blocked.or_else(||(legacy||used).then_some(reason.as_str()));
                                            detail_action=settings_layout::detail_actions(ui,active,Some(transfer_reason),toggle_reason,delete_reason);
                                            if detail_action==Some(settings_layout::DetailAction::Transfer){
                                                if let (Some(revision),Some(counts))=(revision,counts){
                                                    detail_transfer=Some(DispatchTransfer{source:id,revision,counts,
                                                        selected:std::array::from_fn(|i|counts[i]>0),choice:String::new()});
                                                }
                                            }
                                        });
                                    }
                            let duplicate=dispatch_duplicate(&rows,&modal.row);
                                let status=if busy{Some("처리 중…")}else if duplicate{Some("동일한 입출고지 명칭이 등록되어 있습니다.")}else{modal.error.as_deref()};
                                (status,theme::message_ink(theme::MessageInkRole::Danger))
                        });
                        workspace.footer(|left|{
                            if crate::button::action(left,"취소",ButtonRole::Standard,!busy).clicked(){cancel=true;}
                        },|right|{
                            let valid=!field(&modal.row,"name").trim().is_empty()&&matches!(modal.row["mode"].as_str(),Some("DIRECT"|"REQUEST"))&&
                                !dispatch_duplicate(&rows,&modal.row)&&
                                bando_data_access::validate_dispatch_fulfillment(&modal.row,!allow_unconfigured).is_ok();
                            apply=crate::button::action(right,"적용",ButtonRole::Primary,
                                valid&&!busy&&modal.pending.is_none()).clicked();
                        });
                    });
                    cancel|=close;
        }
        if self.address_popup.is_some(){
            if let Some(Choice::Selected(result))=self.take_address_choice(ctx,area,true){modal.address_parts=Some(AddressParts::selected(&mut modal.row,&result));modal.error=None;}
            self.dispatch_modal=Some(modal);return;
        }
        if cancel&&!busy&&modal.pending.is_none(){return;}
        if let Some(action)=detail_action{
            if can_manage&&!self.busy()&&!self.read_only()&&original.is_some_and(|row|row==&modal.row){
                match action{
                    settings_layout::DetailAction::Transfer=>{
                        if let Some(transfer)=detail_transfer{
                            modal.mode_locked=true;modal.transfer=Some(transfer);modal.error=None;
                            self.dispatch_modal=Some(modal);return;
                        }
                    }
                    settings_layout::DetailAction::Toggle|settings_layout::DetailAction::Delete=>{
                        if let Some(i)=rows.iter().position(|row|row["id"]==modal.row["id"]){
                            let mut next=rows;
                            if action==settings_layout::DetailAction::Delete{next.remove(i);}
                            else{let active=next[i]["active"]!=false;next[i]["active"]=json!(!active);}
                            self.draft["dispatchLocations"]=json!(next);return;
                        }
                    }
                }
            }
            self.dispatch_modal=Some(modal);return;
        }
        if apply&&!busy&&modal.pending.is_none(){
            if let Some(request)=request{
                let (tx,rx)=mpsc::channel();let ctx=ctx.clone();modal.pending=Some(rx);modal.error=None;
                thread::spawn(move||{let result=gateway.transfer_dispatch(request);let _=tx.send(result);ctx.request_repaint();});
            }else if modal.transfer.is_none(){
                let mut next=rows;
                let mut row=modal.row.clone();
                let mut id=field(&row,"id");
                row["name"]=json!(field(&row,"name").trim());
                if id.is_empty(){id=settings_store::new_account_id();row["id"]=json!(id);}
                if let Some(old)=next.iter_mut().find(|r|r["id"].as_str()==Some(id.as_str())){*old=row;}
                else{next.push(row);}
                let mut draft=self.draft.clone();draft["dispatchLocations"]=json!(next);
                match bando_data_access::validate_business_directory(&draft){
                    Ok(())=>{self.draft=draft;self.error=None;return;}
                    Err(error)=>{modal.error=Some(error);}
                }
            }
        }
        self.dispatch_modal=Some(modal);
    }

    // Re-evaluate existing registry permissions from the current draft and
    // revision-bound usage evidence; no action permission lives in a popup snapshot.
    fn directory_detail(&self,role:settings_registry::Role,row:&Value)->DirectoryDetail{
        use settings_registry::Role;
        let id=field(row,"id");
        let active=row["active"]!=false;
        let key=match role{Role::Business=>"businessProfiles",Role::Channel=>"salesChannels",Role::Sender=>"senderProfiles",_=>unreachable!()};
        let persisted=settings(&self.source)[key].as_array().into_iter().flatten().any(|r|r["id"]==row["id"]);
        let ready=self.source["revision"].as_u64().is_some_and(|revision|self.dispatch_usage["revision"].as_u64()==Some(revision));
        let (used,current,resume,reason,counts)=match role{
            Role::Business=>{
                let counts:Option<[usize;5]>=if !persisted{Some([0;5])}else if ready{
                    serde_json::from_value(self.dispatch_usage["businesses"][&id].clone()).ok()
                }else{None};
                let default=self.draft["defaultBusinessId"].as_str()==Some(id.as_str());
                let channel=self.draft["salesChannels"].as_array().into_iter().flatten()
                    .any(|r|r["businessId"].as_str()==Some(id.as_str()));
                let used=default||channel||counts.is_none_or(|c|c.iter().any(|n|*n>0));
                let current=default||channel||counts.is_none_or(|c|c[..4].iter().any(|n|*n>0));
                let reason=if let Some(c)=counts{
                    let mut reasons=Vec::new();
                    if default||c[0]>0{reasons.push("기본 사업자로 사용 중".to_owned());}
                    if channel||c[1]>0{reasons.push("판매 경로에서 사용 중".into());}
                    if c[2]>0{reasons.push(format!("거래처 {}개에서 사용 중",c[2]));}
                    if c[3]>0{reasons.push(format!("미확정 주문 {}건에서 사용 중",c[3]));}
                    if c[4]>0{reasons.push("상품군 또는 기존 업무 기록에서 사용 중".into());}
                    reasons.join("\n")
                }else{"사업자 연결 정보 확인 중 또는 조회 실패".to_owned()};
                (used,current,true,reason,[0;3])
            }
            Role::Channel=>{
                let counts:Option<[usize;4]>=if !persisted{Some([0;4])}else if ready{
                    serde_json::from_value(self.dispatch_usage["channels"][&id].clone()).ok()
                }else{None};
                let used=counts.is_none_or(|c|c[2]>0||c[3]>0);
                let current=counts.is_none_or(|c|c[0]>0);
                let reason=if let Some(c)=counts{
                    if c[2]>0{format!("처리 중인 주문 {}건이 있습니다. 주문을 완료하거나 삭제한 뒤 다시 시도하세요.",c[2])}
                    else if c[3]>0{"이 판매 경로를 사용하는 상품이 있습니다. 상품의 판매 경로를 변경한 뒤 다시 시도하세요.".to_owned()}
                    else{String::new()}
                }else{"판매 경로 연결 정보 확인 중 또는 조회 실패".to_owned()};
                let resume=channel_current_policy(row)||self.draft["businessProfiles"].as_array().into_iter().flatten()
                    .any(|r|r["id"]==row["businessId"]&&r["active"]!=false);
                (used,current,resume,reason,[0;3])
            }
            Role::Sender=>{
                let counts=bando_data_access::sender_reference_counts(&self.draft,&id);
                let legacy=row["legacyDefault"]==true;
                let used=counts.iter().any(|n|*n>0)||legacy;
                let reasons=["사업자","판매 경로","출고지"].into_iter().zip(counts)
                    .filter_map(|(label,n)|(n>0).then_some(label)).chain(legacy.then_some("기존 기본 송하인")).collect::<Vec<_>>();
                let reason=format!("{}에서 사용하는 송하인입니다. 연결을 변경한 후 삭제 또는 사용 중지하세요.",reasons.join(", "));
                (used,used,true,reason,counts)
            }
            _=>unreachable!()
        };
        DirectoryDetail{active,current,counts,
            delete_reason:used.then(||reason.clone()),
            toggle_reason:if active&&current{Some(reason)}else if !active&&!resume{
                Some("활성 사업자에 연결된 판매 경로만 사용 재개할 수 있습니다.".into())
            }else if role==Role::Channel&&channel_current_policy(row)&&!active{
                let mut candidate=row.clone();candidate["active"]=json!(true);
                let rows=self.draft["salesChannels"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                bando_data_access::sales_channel_error(&self.draft,rows,&candidate).map(str::to_owned)
                    .or_else(||bando_data_access::validate_channel_policy_refs(&self.draft,&candidate).err())
            }else{None},
            transfer_reason:(role==Role::Sender).then(||(!counts.iter().any(|n|*n>0)).then_some("이전할 사업자 또는 판매 경로 연결이 없습니다."))}
    }
    fn apply_directory_detail(&mut self,role:settings_registry::Role,original:&Value,action:settings_layout::DetailAction)->bool{
        use settings_registry::Role;
        use settings_layout::DetailAction;
        if self.read_only()||self.busy(){return false;}
        let key=match role{Role::Business=>"businessProfiles",Role::Channel=>"salesChannels",Role::Sender=>"senderProfiles",_=>return false};
        let Some(index)=self.draft[key].as_array().and_then(|rows|rows.iter().position(|row|row==original))else{return false;};
        let permissions=self.directory_detail(role,original);
        match action{
            DetailAction::Delete if permissions.delete_reason.is_none()=>{
                if let Some(rows)=self.draft[key].as_array_mut(){rows.remove(index);}else{return false;}
            }
            DetailAction::Toggle if permissions.toggle_reason.is_none()=>{
                self.draft[key][index]["active"]=json!(!permissions.active);
            }
            DetailAction::Transfer if role==Role::Sender&&permissions.transfer_reason==Some(None)=>{
                self.sender_modal=Some(SenderModal::transfer(field(original,"id"),permissions.counts));
            }
            _=>return false,
        }
        true
    }
    pub fn has_catalog_modal(&self)->bool{self.catalog_tab.active()}
    pub fn show_catalog_modal(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        self.catalog_tab.show_editor(ctx,area,gateway);
    }
    pub fn has_business_modal(&self)->bool{self.business_modal.is_some()}
    pub fn show_business_modal(&mut self,ctx:&Context,area:egui::Rect){
        let Some(mut modal)=self.business_modal.take()else{return;};
        let rows=self.draft["businessProfiles"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let original=self.draft["businessProfiles"].as_array().into_iter().flatten()
            .find(|row|!field(&modal.row,"id").is_empty()&&row["id"]==modal.row["id"]).cloned();
        let permissions=original.as_ref().map(|row|self.directory_detail(settings_registry::Role::Business,row));
        let manage_blocked=self.read_only()||self.busy();
        let mut detail_action=None;
        let legacy_catalogs=self.dispatch_usage["legacyCatalogs"].as_array().into_iter().flatten()
            .filter(|item|!rows.iter().any(|r|r["id"]!=modal.row["id"]&&r["legacyCatalogKey"]==item["id"]))
            .cloned().collect::<Vec<_>>();
        let catalog_locked=settings(&self.source)["businessProfiles"].as_array().into_iter().flatten()
            .any(|r|r["id"]==modal.row["id"]&&r.get("legacyCatalogKey").is_some());
        let title=if field(&modal.row,"id").is_empty(){"사업자 등록"}else{"사업자 수정"};
        let busy=self.address_popup.is_some();let mut cancel=false;let mut apply=false;
        let width=crate::popup::modal_bounded_content_width(area.width(),560.0);
        let height=settings_layout::business_editor_body_height(ctx,area,width,original.is_some());
        crate::popup::modal_backdrop(ctx,"business-editor-backdrop",false);
        let close=crate::popup::fixed_form_editor_window(ctx,title,"business-editor",area,width,height,!busy,|workspace|{
                    settings_layout::editor_sections(workspace,"business-editor-body",height,!busy,true,&mut modal,|sections,modal|{
                                sections.section("사업자 정보",|ui|{
                                    let mut number=field(&modal.row,"registrationNo");
                                    let original_number=number.clone();
                                    let lookup_action=settings_layout::business_lookup_controls(ui,&mut number,
                                        !modal.number_locked,modal.needs_attention("registrationNo"));
                                    let number_changed=!modal.number_locked&&number!=original_number;
                                    if number_changed{
                                        modal.row["registrationNo"]=json!(number);
                                        modal.identity_changed(ctx,true);
                                    }
                                    modal.edit_identity(ui,"name","상호명",FormTextRole::Full);
                                    modal.edit_identity(ui,"representative","대표자",FormTextRole::Identity);
                                    modal.edit_identity(ui,"openingDate","개업일자",FormTextRole::Date);
                                    let old=field(&modal.row,"businessType");let mut kind=old.clone();
                                    let choices=["","개인사업자","법인사업자","기타 사업자/단체"].into_iter()
                                        .map(|value|(value.to_owned(),(if value.is_empty(){"미지정"}else{value}).to_owned()));
                                    let chosen=settings_layout::form_selection_controls(ui,"사업자 유형",FieldRow::Editor,FormSelectionRole::Full,
                                        if old.is_empty(){"미지정"}else{old.as_str()},&mut kind,choices);
                                    if chosen||kind!=old{modal.suggest_type=false;modal.row["businessType"]=json!(kind);}
                                    settings_layout::readonly_row(ui,"사업자 분류",modal.classification.map(|(_,detail)|detail).unwrap_or("미분류"));
                                    let status=&modal.row["officialBusiness"]["status"];
                                    let state=match status["result"].as_str(){
                                        Some("notFound")=>"국세청에서 확인되지 않음".to_owned(),
                                        Some("found")=>{
                                            let name=field(status,"statusName");
                                            let date=field(status,"closedDate");
                                            if status["statusCode"]=="03"&&!date.is_empty(){format!("{name} ({date})")}else{name}
                                        }
                                        _=>"미조회".to_owned(),
                                    };
                                    settings_layout::readonly_row(ui,"사업자 상태",&state);
                                    let tax=field(status,"taxTypeName");
                                    settings_layout::readonly_row(ui,"과세 유형",if tax.is_empty(){"미조회"}else{tax.as_str()});
                                    crate::floating_notice::clicked(ctx,"settings.business.lookup",&lookup_action);
                                    if lookup_action.clicked(){modal.request_lookup(ctx);}
                                    let confirmation=if modal.job.pending(){"확인 중"}else{modal.confirmation.caption()};
                                    settings_layout::readonly_row(ui,"등록정보 확인",confirmation);
                                });
                                sections.section("추가 정보",|ui|{
                                    edit_input_width(ui,&mut modal.row,"email","이메일",FormTextRole::Full,FieldRow::Editor);
                                    let mut sub_number=field(&modal.row,"subBusinessNo");
                                    let response=settings_layout::form_text_controls(ui,"종사업장번호",FieldRow::Editor,FormTextRole::SubBusinessNumber,&mut sub_number,false);
                                    if response.changed(){modal.row["subBusinessNo"]=json!(sub_number);}
                                crate::button::collapsing_header("선택 정보")
                                    .id_salt("business-editor-optional")
                                    .default_open(false)
                                    .open(modal.optional_open_override.take())
                                    .show_unindented(ui,|ui|{
                                        crate::popup::modal_form_row_spacing(ui);
                                        let before=modal.row.get("address").cloned();
                                        let required=modal.needs_attention("address");
                                        let open=ui.add_enabled_ui(!modal.job.pending(),|ui|address_search_field_with_required(ui,&mut modal.row,&mut modal.address_parts,"사업장 주소",required)).inner;
                                        if modal.row.get("address")!=before.as_ref(){modal.identity_changed(ctx,false);}
                                        if open{
                                            self.address_popup=Some(AddressParts::chooser(modal.address_parts.as_ref(),&modal.row));
                                        }
                                        for (key,label) in [("industry","업태"),("category","종목")]{
                                            modal.edit_identity(ui,key,label,FormTextRole::Full);
                                        }
                                    });
                                });
                                sections.section("기본 업무 설정",|ui|{
                                    if !legacy_catalogs.is_empty(){
                                        ui.add_enabled_ui(!catalog_locked,|row|{
                                            directory_picker(row,&mut modal.row,"legacyCatalogKey","기존 상품군",&legacy_catalogs,false,FieldRow::Editor);
                                        });
                                        if field(&modal.row,"legacyCatalogKey").is_empty(){
                                            if let Some(fields)=modal.row.as_object_mut(){fields.remove("legacyCatalogKey");}
                                        }
                                    }
                                });
                            if let (Some(original),Some(permissions))=(original.as_ref(),permissions.as_ref()){
                                sections.section("상세 관리",|ui|{
                                    let blocked=manage_blocked||original!=&modal.row||modal.job.pending();
                                    detail_action=permissions.draw(ui,blocked.then_some("편집 내용을 적용하거나 취소한 후 실행하세요."));
                                });
                            }
                            let mismatch=modal.classification.is_some_and(|(kind,_)|{
                                let chosen=modal.row["businessType"].as_str().unwrap_or("");
                                !chosen.is_empty()&&chosen!=kind
                            });
                            let status=if busy{Some("처리 중…")}else if modal.job.pending(){Some("국세청 조회 중…")}
                                else{modal.lookup_error.as_deref()
                                    .or(mismatch.then_some("번호에 따른 분류와 선택한 사업자 유형이 다릅니다."))};
                            (status,theme::message_ink(theme::MessageInkRole::Danger))
                    });
                    workspace.footer(|left|{
                        if crate::button::action(left,"취소",ButtonRole::Standard,!busy).clicked(){cancel=true;}
                    },|right|{
                        let action=crate::button::action(right,"적용",ButtonRole::Primary,
                            !busy&&!field(&modal.row,"name").trim().is_empty());
                        crate::floating_notice::clicked(ctx,"settings.business.apply",&action);
                        apply=action.clicked();
                    });
                });
                cancel|=close;
        if self.address_popup.is_some(){
            if let Some(Choice::Selected(result))=self.take_address_choice(ctx,area,true){
                let before=modal.row.get("address").cloned();
                modal.address_parts=Some(AddressParts::selected(&mut modal.row,&result));
                if modal.row.get("address")!=before.as_ref(){modal.identity_changed(ctx,false);}
            }
            self.business_modal=Some(modal);return;
        }
        if cancel&&!busy{
            modal.stop_lookup();
            crate::floating_notice::clear_source(ctx,"settings.business.lookup");
            crate::floating_notice::clear_source(ctx,"settings.business.apply");
            return;
        }
        if let (Some(action),Some(original))=(detail_action,original.as_ref()){
            if !manage_blocked&&original==&modal.row&&self.apply_directory_detail(settings_registry::Role::Business,original,action){
                modal.stop_lookup();
                crate::floating_notice::clear_source(ctx,"settings.business.lookup");
                crate::floating_notice::clear_source(ctx,"settings.business.apply");
                return;
            }
        }
        if apply&&modal.job.pending(){
            crate::floating_notice::publish(ctx,"settings.business.apply",crate::floating_notice::Tone::Info,"사업자 정보를 확인 중입니다.");
            apply=false;
        }
        modal.poll(ctx);
        if apply&&!busy{
            let rows=self.draft["businessProfiles"].as_array().cloned().unwrap_or_default();
            let prior=rows.iter().find(|row|row["id"]==modal.row["id"]&&!field(row,"id").is_empty());
            let error=field(&modal.row,"name").trim().is_empty().then_some("상호명을 입력하세요.")
                .or_else(||bando_data_access::business_registration_error(&rows,&modal.row))
                .or_else(||bando_data_access::business_identity_format_error(&modal.row,prior))
                .or_else(||bando_data_access::business_official_error(&modal.row));
            if let Some(error)=error{
                // The optional rows can be hidden when a stored value fails the
                // apply-time format check. Reveal only the field causing this error.
                if let Some((field,reason))=bando_data_access::business_lookup_input_error(&modal.row){
                    if reason==error&&matches!(field,"address"|"industry"|"category"){
                        modal.input_error_field=Some(field);
                        modal.reveal_optional_errors(ctx);
                    }
                }
                crate::floating_notice::publish(ctx,"settings.business.apply",crate::floating_notice::Tone::Validation,error);
                self.business_modal=Some(modal);return;
            }
            let mut row=modal.row.clone();
            let mut id=field(&row,"id");
            row["name"]=json!(field(&row,"name").trim());
            if id.is_empty(){id=settings_store::new_account_id();row["id"]=json!(id);}
            let mut next=rows;
            if let Some(old)=next.iter_mut().find(|r|r["id"].as_str()==Some(id.as_str())){*old=row;}else{next.push(row);}
            let mut draft=self.draft.clone();draft["businessProfiles"]=json!(next);
            match bando_data_access::validate_business_directory(&draft){
                Ok(())=>{
                    self.draft=draft;self.error=None;
                    crate::floating_notice::clear_source(ctx,"settings.business.lookup");
                    crate::floating_notice::clear_source(ctx,"settings.business.apply");
                    return;
                }
                Err(error)=>crate::floating_notice::publish(ctx,"settings.business.apply",crate::floating_notice::Tone::Validation,error),
            }
        }
        self.business_modal=Some(modal);
    }
    fn channel_row_menu(ui:&mut Ui,slot:egui::Rect,id:&str,editable:bool,permissions:&DirectoryDetail)->Option<settings_layout::DetailAction>{
        if !slot.is_positive(){return None;}
        let width=crate::button::registry_action_width(ui,"관리",ButtonRole::Standard,0.0);
        let response=crate::table::registry_actions(ui,slot,width,|actions|
            actions.push_id(("channel-row-menu",id),|actions|
                crate::button::action_with_min_width(actions,"관리",ButtonRole::Standard,editable,width)).inner);
        #[cfg(test)]
        crate::ui_test_support::record_control_response("channel row menu",&response,ui.clip_rect(),None);
        if !editable{
            crate::overlay::dismiss_input_menu(ui.ctx(),crate::overlay::input_menu_id(&response));
            return None;
        }
        crate::overlay::show_menu(&response,Some(egui::RectAlign::BOTTOM_END),|ui|{
            let toggle=crate::button::action(ui,if permissions.active{"일시 중지"}else{"사용 재개"},
                ButtonRole::Standard,permissions.toggle_reason.is_none());
            let delete=crate::button::action(ui,"삭제",ButtonRole::Danger,permissions.delete_reason.is_none());
            let toggle=crate::ui_primitives::overflow_tooltip(toggle,permissions.toggle_reason.is_some(),
                permissions.toggle_reason.as_deref().unwrap_or(""));
            let delete=crate::ui_primitives::overflow_tooltip(delete,permissions.delete_reason.is_some(),
                permissions.delete_reason.as_deref().unwrap_or(""));
            let action=if toggle.clicked(){Some(settings_layout::DetailAction::Toggle)}
                else if delete.clicked(){Some(settings_layout::DetailAction::Delete)}else{None};
            if action.is_some(){ui.close();}
            action
        }).and_then(|menu|menu.inner)
    }
    fn show_channel_registry(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>)->bool{
        let _=self.ensure_directory_usage(ui,gateway);
        let rows=self.draft["salesChannels"].as_array().cloned().unwrap_or_default();
        let locations=canonical("dispatchLocations",self.draft.get("dispatchLocations"));
        let mut open=None;
        let mut action=None;
        settings_registry::show(ui,settings_registry::Role::Channel,editable,rows.len(),|form,added|{
                if added{
                    open=Some(ChannelModal::new_registration());
                }
            let [name_width,platform_width,business_width,origin_width]=theme::SETTINGS_CHANNEL_COLUMNS;
            settings_registry::detail_rows(form,settings_registry::Role::Channel,"channel-registry",
                ["판매 경로 명칭","주문을 받는 곳","거래 형태","기본 출고지",""],
                crate::table::RegistryColumns::balanced_text([name_width,platform_width,business_width,origin_width,0.0],4)
                    .left_text_headings(),
                rows.len(),editable,None,|ui,cells,i,clicked,trailing|{
                    let row=&rows[i];let id=field(row,"id");let active=row["active"]!=false;
                    let origin=locations.as_array().into_iter().flatten().find(|r|r["id"]==row["defaultDispatchLocationId"])
                        .map(|r|field(r,"name")).unwrap_or_else(||"미지정".into());
                    let name=if bando_data_access::native_rules::sales_channel_policy::pending_legacy_intake_route(row).is_some(){
                        format!("{} (이관 확인 필요)",field(row,"name"))
                    }else if crate::business_state::bando_first_install_template(row).is_some(){
                        format!("{} (설정 필요)",field(row,"name"))
                    }else if active{field(row,"name")}else{format!("{} (사용 중지)",field(row,"name"))};
                    let sources=row["intakeSources"].as_array().map(|sources|sources.iter().filter_map(Value::as_str)
                        .map(|key|INTAKE_SOURCE_CHOICES.iter().find(|(known,_)|*known==key).map(|(_,label)|*label).unwrap_or(
                            if key=="online"{"다른 온라인 판매처"}else{"그 밖의 곳"}))
                        .collect::<Vec<_>>().join(", "))
                        .unwrap_or_else(||field(row,"platform"));
                     let kind=interview_order_type(row);
                     let purpose=INTERVIEW_ROUTE_CHOICES.iter().find(|(key,_,_)|*key==kind).map(|(_,_,name)|*name).unwrap_or_default();
                     let values=[name,sources,purpose.to_owned(),origin];
                    for (j,value) in values.iter().enumerate(){
                        crate::table::registry_cell(ui,cells[j],value,
                            if active{typography::ManagementTableCellRole::Text}else{typography::ManagementTableCellRole::Muted},false,(&id,j));
                    }
                    if let Some(slot)=trailing{
                        let permissions=self.directory_detail(settings_registry::Role::Channel,row);
                        if let Some(choice)=Self::channel_row_menu(ui,slot,&id,editable,&permissions){
                            action=Some((i,choice));
                        }
                    }
                    if clicked{
                        let current=self.directory_detail(settings_registry::Role::Channel,row).current;
                        open=Some(ChannelModal::from_registry_row(row.clone(),current,&self.draft));
                    }
                });
            if let Some((index,choice))=action{
                match choice{
                    settings_layout::DetailAction::Delete=>self.channel_delete=Some(rows[index].clone()),
                    settings_layout::DetailAction::Toggle=>{
                        if self.apply_directory_detail(settings_registry::Role::Channel,&rows[index],choice){
                            self.error=None;
                        }
                    }
                    settings_layout::DetailAction::Transfer=>{}
                }
            }else if let Some(modal)=open{self.channel_modal=Some(modal);}
            Some(self.save_enabled())
        })
    }
    pub fn has_channel_modal(&self)->bool{self.channel_modal.is_some()||self.channel_delete.is_some()}
    fn show_channel_delete_confirmation(&mut self,ctx:&Context,area:egui::Rect){
        let Some(row)=self.channel_delete.take()else{return;};
        let current=self.draft["salesChannels"].as_array().is_some_and(|rows|rows.contains(&row));
        let can_delete=current&&!self.read_only()&&!self.busy()
            &&self.directory_detail(settings_registry::Role::Channel,&row).delete_reason.is_none();
        crate::popup::modal_backdrop(ctx,"channel-delete-backdrop",false);
        let decision=crate::popup::show_delete_confirmation(
            ctx,area,"channel-delete-confirmation","판매 경로 삭제","삭제",
            true,can_delete,crate::popup::DeleteBody::Plain,|body|{
                body.add(egui::Label::new(typography::body(&format!("‘{}’ 판매 경로를 삭제할까요?",field(&row,"name")))).wrap());
            });
        match decision{
            crate::popup::ConfirmDecision::Pending=>self.channel_delete=Some(row),
            crate::popup::ConfirmDecision::Confirm=>{
                if self.apply_directory_detail(settings_registry::Role::Channel,&row,settings_layout::DetailAction::Delete){
                    self.error=None;
                }
            }
            crate::popup::ConfirmDecision::Cancel=>{}
        }
    }
    pub fn show_channel_modal(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        if self.channel_delete.is_some(){self.show_channel_delete_confirmation(ctx,area);return;}
        let Some(mut modal)=self.channel_modal.take()else{return;};
        if channel_uses_parcel_policy(&modal.row)&&modal.amount_manager.is_none(){
            modal.amount_manager=Some(crate::freight_manager::FreightManager::new(Arc::clone(&gateway),ctx.clone()));
        }
        if modal.amount_management_open{
            // Persisted references are validated in Rust; these additional
            // draft references must survive until the parent is saved/cancelled.
            let protected=self.draft["salesChannels"].as_array().into_iter().flatten()
                .chain(std::iter::once(&modal.row)).filter_map(|r|r["policy"]["freight"]["tariffId"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            if let Some(manager)=modal.amount_manager.as_mut(){
                if manager.show_channel_amount_registry(ctx,area,&protected){modal.amount_management_open=false;}
            }
            self.channel_modal=Some(modal);
            return;
        }
        if let Some(manager)=modal.amount_manager.as_mut(){manager.poll_amount_policies(ctx);}
        if modal.pending_direct_tariff{
            if let Some(records)=modal.amount_manager.as_ref().and_then(|manager|manager.amount_policy_records()).cloned(){
                modal.apply_legacy_direct_tariff_default(&records);
                // Only the automatic default is part of the opening draft, not operator choices.
                if let Some(opening)=modal.opening_row.as_mut(){
                    opening["policy"]["freight"]=modal.row["policy"]["freight"].clone();
                }
            }
        }
        modal.opening_row.get_or_insert_with(||modal.row.clone());
        let rows=self.draft["salesChannels"].as_array().cloned().unwrap_or_default();
        let accounts=self.draft["accounts"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let locations=canonical("dispatchLocations",self.draft.get("dispatchLocations")).as_array().cloned().unwrap_or_default();
        let original=self.draft["salesChannels"].as_array().into_iter().flatten()
            .find(|row|!field(&modal.row,"id").is_empty()&&row["id"]==modal.row["id"]).cloned();
        let manage_blocked=self.read_only()||self.busy();
        let title=if field(&modal.row,"id").is_empty(){"판매 경로 등록"}else{"판매 경로 수정"};
        let mut cancel=false;let mut apply=false;
        let width=crate::popup::modal_bounded_content_width(area.width(),724.0);
        let height=settings_layout::channel_editor_body_height(ctx,area,width);
        crate::popup::modal_backdrop(ctx,"channel-editor-backdrop",false);
        let close=crate::popup::fixed_form_editor_window(ctx,title,"channel-editor",area,width,height,!modal.confirm_discard,|workspace|{
                    settings_layout::editor_sections(workspace,"channel-editor-body",height,true,true,&mut modal,|sections,modal|{

                            let before=modal.row.clone();
                            let editing=original.is_some();
                            let tabs=["1  주문 접수","2  출고지","3  가격 및 결제","4  이름 설정"];
                            let tabs=std::array::from_fn::<_,4,_>(|index|{
                                let selected=modal.tab==index;
                                (tabs[index],selected,editing||selected||index<=modal.unlocked_tab.min(channel_ready_through(modal,&locations)))
                            });
                            if let Some(tab)=sections.navigation_tabs(&tabs,None){modal.tab=tab;}
                            sections.set_interview_reveal(!editing&&modal.last_rendered_tab==Some(modal.tab));
                            modal.last_rendered_tab=Some(modal.tab);
                            if modal.tab==0{
                                sections.interview_question(!editing&&interview_order_type(&modal.row).is_empty(),|ui|{
                                    let mut kind=interview_order_type(&modal.row);
                                   let before=kind.clone();
                                    let choices=INTERVIEW_ROUTE_CHOICES.iter().map(|(key,label,_)|
                                        (key.to_string(),label.to_string())).collect::<Vec<_>>();
                                    interview_dropdown(ui,"channel-kind-interview",crate::dropdown::SentencePrefix::Question("이 판매 경로에서는"),"누구와 거래하나요?",&mut kind,&choices,None);
                                    if kind!=before{
                                        modal.pending_direct_tariff=false;
                                        if !channel_current_policy(&modal.row){modal.row["policy"]=ChannelModal::new().row["policy"].clone();}
                                        channel_set_transaction(&mut modal.row,if kind=="RETAIL"{"B2C"}else{"B2B"});
                                        modal.row["policy"]["orderType"]=json!(kind);
                                        adopt_interview_sources(&mut modal.row);
                                        modal.refresh_interview_sender(&kind);
                                    }
                                });
                                // Freeze the prerequisite before drawing its control, so a click
                                // cannot activate the sender and the next question in one frame.
                                let intake_available=channel_can_answer_intake(modal,&locations,editing);
                                if channel_offers_interview_sender(modal,&locations){
                                    sections.interview_question(!editing&&modal.parcel_sender_draft.is_none(),|ui|{
                                        show_interview_sender(ui,modal,&self.draft);
                                    });
                                }
                                if intake_available{
                                    let kind=sections.interview_question(!editing&&modal.intake_kind.is_empty(),|ui|show_intake_kind(ui,modal));
                                    if !kind.is_empty(){
                                        sections.interview_question(!editing&&!modal.intake_committed,|ui|{show_intake_sources(ui,modal,&kind);});
                                    }
                                    if modal.intake_committed{
                                        sections.interview_question(!editing&&!modal.registration_committed,|ui|{
                                            crate::popup::interview_multi_title(ui,"이 경로로 받은 주문은 어떻게 등록하나요?");
                                            show_registration_methods(ui,modal,editing);
                                        });
                                    }
                                }
                            }
                            let parcel_price=channel_uses_parcel_policy(&modal.row);
                            let has_account_question=accounts.iter().any(selectable_interview_account)||!field(&modal.row,"accountId").is_empty();
                            if modal.tab==2{
                                if channel_current_policy(&modal.row){
                                    sections.interview_question(!editing&&modal.row["policy"]["pricing"].is_null(),|ui|{
                                        if show_interview_price(ui,&mut modal.row,&self.draft)&&!editing{
                                            modal.product_vat=settings_vat::InterviewAnswers::new(false);
                                        }
                                    });
                                    if !modal.row["policy"]["pricing"].is_null()&&modal.row["policy"]["pricing"]!="MANUAL_QUOTE"{
                                        sections.interview_question(!editing&&!modal.product_vat.input_answered(),|ui|{
                                            settings_vat::interview_input(ui,&mut modal.row["policy"],&mut modal.vat_example,&mut modal.product_vat,false,editing);
                                        });
                                        if modal.product_vat.input_answered(){
                                            sections.interview_question(!editing&&!modal.product_vat.ready(),|ui|{
                                                settings_vat::interview_charge(ui,&mut modal.row["policy"],&mut modal.vat_example,&mut modal.product_vat,false);
                                            });
                                        }
                                    }
                                    if (editing||channel_price_ready(modal))&&parcel_price{
                                        sections.interview_question(!editing&&!modal.freight_vat.input_answered(),|ui|{
                                            settings_vat::interview_input(ui,&mut modal.row["policy"],&mut modal.vat_example,&mut modal.freight_vat,true,editing);
                                        });
                                        if modal.freight_vat.input_answered(){
                                            sections.interview_question(!editing&&!modal.freight_vat.ready(),|ui|{
                                                settings_vat::interview_charge(ui,&mut modal.row["policy"],&mut modal.vat_example,&mut modal.freight_vat,true);
                                                if editing&&modal.freight_vat.ready(){
                                                    show_channel_freight_reference(ui,&modal.row,&locations,
                                                        modal.amount_manager.as_ref().and_then(|manager|manager.channel_shipping_snapshot()));
                                                }
                                            });
                                        }
                                        if editing||modal.freight_vat.ready(){
                                            sections.interview_question(!editing&&!modal.free_parcel_answered,|ui|{
                                                // Existing fixed-price policies are not converted without an explicit change.
                                                if modal.row["policy"]["freight"]["kind"]=="REGISTERED_TARIFF"{
                                                    let records=modal.amount_manager.as_ref().and_then(|m|m.amount_policy_records());
                                                    let mut choices=vec![("group".to_owned(),"출고지 택배비 사용".to_owned())];
                                                    for record in records.and_then(Value::as_array).into_iter().flatten().filter(|r|r["active"]!=false){
                                                        choices.push((format!("tariff:{}",field(record,"id")),field(record,"name")));
                                                    }
                                                    let mut selected=if modal.row["policy"]["freight"]=="DELIVERY_GROUP"{"group".into()}
                                                        else{format!("tariff:{}",field(&modal.row["policy"]["freight"],"tariffId"))};
                                                    let caption=choices.iter().find(|(id,_)|id==&selected).map(|(_,name)|name.clone())
                                                        .unwrap_or_else(||"기존 정책 선택".into());
                                                    let previous=selected.clone();
                                                    let manage=settings_layout::managed_directory_controls(ui,FormLabel::required("기존 금액별 운임 정책", selected=="tariff:"||(records.is_some()&&!choices.iter().any(|(id,_)|id==&selected))),&caption,&mut selected,choices);
                                                    if selected!=previous{
                                                        modal.pending_direct_tariff=false;
                                                        if selected=="group"{modal.row["policy"]["freight"]=json!("DELIVERY_GROUP");}
                                                        else if let Some(id)=selected.strip_prefix("tariff:"){modal.row["policy"]["freight"]=json!({"kind":"REGISTERED_TARIFF","tariffId":id});}
                                                    }
                                                    if manage{modal.amount_management_open=true;}
                                                }else if !modal.pending_direct_tariff{
                                                    show_channel_free_parcel_controls(ui,&mut modal.row,&mut modal.free_parcel_answered,&mut modal.free_parcel_minimum_confirmed);
                                                }
                                            });
                                            if channel_asks_free_parcel_minimum(modal){
                                                sections.interview_question(!editing&&!channel_free_parcel_ready(modal),|ui|{
                                                    show_channel_free_parcel_minimum(ui,&mut modal.row,&mut modal.free_parcel_minimum_confirmed);
                                                });
                                            }
                                        }
                                    }
                                }
                                if (editing||channel_payment_ready(modal,parcel_price))&&has_account_question{
                                    sections.interview_question(!editing&&!modal.account_answered,|ui|{crate::popup::interview_title(ui,"입금 계좌");show_interview_account(ui,&mut modal.row,accounts,&mut modal.account_answered);});
                                }
                            }
                            if modal.tab==1{
                                if channel_current_policy(&modal.row){
                                    sections.interview_question(!editing&&!modal.locations_committed,|ui|{crate::popup::interview_title(ui,"상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)");
                                        let freight=modal.row["policy"]["freight"].clone();
                                        if channel_location_controls(ui,&mut modal.row,&locations,&mut modal.locations_committed,
                                            &mut modal.default_location_answered,editing){
                                            retain_parcel_price_draft(modal,freight);
                                            modal.pending_direct_tariff=false;
                                            let kind=interview_order_type(&modal.row);
                                            modal.refresh_interview_sender(&kind);
                                        }
                                    });
                                    if channel_offers_default_location(modal,editing){
                                        sections.interview_question(!editing&&!modal.default_location_answered,|ui|{
                                            let freight=modal.row["policy"]["freight"].clone();
                                            if show_channel_default_location(ui,&mut modal.row,&locations,&mut modal.default_location_answered){
                                                retain_parcel_price_draft(modal,freight);
                                                modal.pending_direct_tariff=false;
                                                let kind=interview_order_type(&modal.row);
                                                modal.refresh_interview_sender(&kind);
                                            }
                                        });
                                    }
                                }
                            }
                            if modal.tab==3{
                                if editing||channel_ready_through(modal,&locations)==3{
                                    let awaiting_customer_name=!editing&&field(&modal.row,"customerDisplayName").trim().is_empty();
                                    sections.interview_question(awaiting_customer_name,|ui|{
                                        crate::popup::interview_title(ui,"고객에게 보낼 메시지에 어떤 이름을 넣을까요?");
                                        show_interview_customer_name(ui,&mut modal.row);
                                    });
                                    if editing||!field(&modal.row,"customerDisplayName").trim().is_empty(){
                                        sections.interview_question(!editing&&field(&modal.row,"name").trim().is_empty(),|ui|{
                                            show_interview_route_name(ui,&mut modal.row);
                                        });
                                    }
                                }
                            }
                            if before!=modal.row{crate::floating_notice::clear_source(ctx,"settings.channel.apply");}
                            let show_preview=modal.tab==2&&channel_current_policy(&modal.row)&&channel_payment_ready(modal,parcel_price)
                                &&(!has_account_question||modal.account_answered)
                                &&(parcel_price||modal.product_vat.ready()&&modal.row["policy"]["pricing"]!="MANUAL_QUOTE");
                            let ready=!editing&&!manage_blocked&&modal.tab<channel_ready_through(modal,&locations);
                            if sections.interview_next(ready,show_preview,|ui|{
                                settings_vat::interview_preview(ui,&modal.row["policy"],&mut modal.vat_example,parcel_price);
                            }){
                                modal.tab+=1;
                                modal.unlocked_tab=modal.unlocked_tab.max(modal.tab);
                            }
                            (None,theme::message_ink(theme::MessageInkRole::Danger))
                    });
                    let editing=original.is_some();
                    workspace.footer(|left|{
                        if crate::button::action(left,"취소",ButtonRole::Standard,true).clicked(){cancel=true;}
                    },|right|{
                        let methods_ready=modal.row["registrationMethods"].as_array().is_some_and(|items|!items.is_empty());
                        let current=channel_current_policy(&modal.row);
                        let complete=!field(&modal.row,"name").trim().is_empty()&&
                            (editing||!field(&modal.row,"customerDisplayName").trim().is_empty())&&
                            (channel_ready_through(&modal,&locations)==3||editing&&(modal.intake_committed||modal.row.get("intakeSources").is_none())&&
                                (methods_ready||modal.row.get("registrationMethods").is_none()))&&
                            (!current||(editing||modal.row.get("dispatchLocationIds").is_some())&&
                                bando_data_access::validate_channel_policy_refs(&self.draft,&modal.row).is_ok());
                        let action=crate::button::action(right,"적용",ButtonRole::Primary,!manage_blocked&&(editing||modal.tab==3)&&complete);
                        crate::floating_notice::clicked(ctx,"settings.channel.apply",&action);
                        apply=action.clicked();
                    });
                });
                cancel|=close;
        if cancel{
            if !modal.has_unsaved_changes(){
                crate::floating_notice::clear_source(ctx,"settings.channel.apply");
                return;
            }
            modal.confirm_discard=true;
        }
        if modal.confirm_discard{
            crate::popup::modal_backdrop(ctx,"channel-discard-backdrop",true);
            match crate::popup::show_discard_confirmation(
                ctx,area,"channel-discard-confirm","적용하지 않은 변경사항",
                "판매 경로 변경사항을 적용하지 않고 닫을까요?","계속 수정","적용하지 않고 닫기",true
            ){
                crate::popup::ChangeDecision::Cancel=>modal.confirm_discard=false,
                crate::popup::ChangeDecision::Discard=>{
                    crate::floating_notice::clear_source(ctx,"settings.channel.apply");
                    return;
                }
                _=>{}
            }
            self.channel_modal=Some(modal);
            return;
        }
        if modal.amount_management_open{crate::floating_notice::clear_source(ctx,"settings.channel.apply");self.channel_modal=Some(modal);return;}
        if apply{
            let result=(||->Result<Value,String>{
                if let Some(error)=bando_data_access::sales_channel_error(&self.draft,&rows,&modal.row){
                    return Err(error.into());
                }
                if channel_current_policy(&modal.row){bando_data_access::validate_channel_policy_refs(&self.draft,&modal.row)?;}
                let mut row=modal.row.clone();let mut id=field(&row,"id");
                row["name"]=json!(field(&row,"name").trim());
                if id.is_empty(){
                    id=settings_store::new_account_id();
                    row["id"]=json!(id);
                }
                let mut next=rows;
                if let Some(old)=next.iter_mut().find(|r|r["id"].as_str()==Some(id.as_str())){*old=row;}else{next.push(row);}
                let mut draft=self.draft.clone();draft["salesChannels"]=json!(next);
                bando_data_access::validate_business_directory(&draft)?;
                Ok(draft)
            })();
            match result{
                Ok(draft)=>{self.draft=draft;self.error=None;crate::floating_notice::clear_source(ctx,"settings.channel.apply");return;}
                Err(error)=>crate::floating_notice::publish(ctx,"settings.channel.apply",crate::floating_notice::Tone::Validation,error),
            }
        }
        self.channel_modal=Some(modal);
    }
    fn show_work_settings(
        &mut self,stack:&mut settings_layout::CardStack<'_>,editable:bool,gateway:Arc<dyn BandoGateway>
    ){
        card(stack.next(),"프로그램 환경",|form|{
            form.add_enabled_ui(editable,|content|{
                let [scale,effect]=["전체 UI 크기","UI 이펙트 수준"];
                let preferred=crate::popup::measured_form_label_width(content.ctx(),[scale,effect],false);
                crate::popup::measured_form_grid(content,preferred,60.0,|content|{
                    self.scale_selector(content,scale,Arc::clone(&gateway));
                    self.effect_selector(content,effect);
                });
            });
        });
        card(stack.next(),"기본 업무 설정",|form|{
            form.add_enabled_ui(editable&&!self.busy()&&!self.read_only(),|content|{
                edit_input_width(content,&mut self.draft,"operatorName","작업자 이름",FormTextRole::Operator,FieldRow::WidePage);
            });
        });
    }
    fn sender_registry_view_rows(&self)->Vec<Value>{
        let mut rows=self.draft["senderProfiles"].as_array().cloned().unwrap_or_default();
        if bando_data_access::legacy_sender(&self.draft).is_none(){
            let legacy=legacy_sender_row(&self.draft);
            if ["address","postcode","phone","mobile"].iter().any(|key|!field(&legacy,key).trim().is_empty())
                ||(!field(&legacy,"name").trim().is_empty()&&field(&legacy,"name")!="반도스탠드")
                ||legacy["officialAddress"].is_object(){
                rows.push(legacy);
            }
        }
        rows
    }
    fn show_sender_registry(&mut self,ui:&mut Ui,editable:bool)->bool{
        let rows=self.sender_registry_view_rows();
        let mut open=None;
        settings_registry::show(ui,settings_registry::Role::Sender,editable,rows.len(),|form,added|{
                if added{
                    open=Some(SenderModal::edit(json!({"active":true})));
                }
            self.sender_registry_rows(form,&rows,editable,&mut open,None);
            if let Some(modal)=open{self.sender_modal=Some(modal);}
            Some(self.save_enabled())
        })
    }
    fn sender_registry_rows(&self,ui:&mut Ui,rows:&[Value],editable:bool,open:&mut Option<SenderModal>,body_budget:Option<f32>){
            settings_registry::detail_rows(ui,settings_registry::Role::Sender,"sender-registry",
                ["송하인","주소","연락처","상태"],
                crate::table::RegistryColumns::balanced_text(theme::SETTINGS_SENDER_COLUMNS,3).left_text_headings(),
                rows.len(),editable,body_budget,|row,cells,i,clicked,_|{
                    let sender=&rows[i];let id=field(sender,"id");
                    let active=sender["active"]!=false;
                    let contact=[field(sender,"phone"),field(sender,"mobile")].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" / ");
                    let legacy=id.is_empty();
                    let name=sender_caption(sender);
                    let values=[if legacy&&name.trim().is_empty(){"송하인 정보 확인 필요".into()}else{name},
                        sender_address(sender),contact,if legacy{"정보 확인 필요".into()}else if active{"사용 중".into()}else{"사용 중지".into()}];
                    for (j,value) in values.iter().enumerate(){
                        crate::table::registry_cell(row,cells[j],value,
                            if active{typography::ManagementTableCellRole::Text}else{typography::ManagementTableCellRole::Muted},j==3,(&id,j));
                    }
                    if clicked{*open=Some(if legacy{SenderModal::legacy_edit(sender.clone())}else{SenderModal::edit(sender.clone())});}
                });
    }
    pub fn has_sender_modal(&self)->bool{self.sender_modal.is_some()}
    fn sender_fields(&mut self,sections:&mut crate::popup::ModalSectionStack<'_>,row:&mut Value,legacy:bool){
        sections.section("기본 정보",|ui|{
            for (key,label) in [("name","송하인 이름"),("alias","관리용 별칭")]{
                if legacy&&key=="alias"{continue;}
                let label=if key=="name"{FormLabel::required(label,field(row,key).trim().is_empty())}else{label.into()};
                edit_input_width(ui,row,key,label,FormTextRole::Full,FieldRow::Editor);
            }
        });
        sections.section("주소 정보",|ui|{
            if postcode_search_field(ui,row,"postcode",FieldRow::Editor){
                let verified=crate::address_search_popup::bound_address(row);
                let detail=field(row,"detailAddress");
                self.address_popup=Some(AddressSearchPopup::new(&field(row,"address"),verified.then_some(detail.as_str()),&row["officialAddress"]));
            }
            let address=field(row,"address");
            let verified=crate::address_search_popup::bound_address(row);
            let caption=crate::address_search_popup::base_address_caption(&address,verified);
            let label=FormLabel::required(caption,address.trim().is_empty());
            settings_layout::address_value(ui,label,FieldRow::Editor,&address);
            ui.add_enabled_ui(verified,|ui|{
                edit_input_width(ui,row,"detailAddress","상세주소",FormTextRole::Full,FieldRow::Editor);
            });
        });
        let contact_missing=crate::input::contact_pair_missing(&field(row,"phone"),&field(row,"mobile"));
        sections.section("연락처 정보",|ui|{
            for (key,label) in [("phone","전화번호"),("mobile","휴대폰 번호")]{
                edit_input_width(ui,row,key,FormLabel::required(label,contact_missing),FormTextRole::ContactText,FieldRow::Editor);
            }
        });
    }
    pub fn show_sender_modal(&mut self,ctx:&Context,area:egui::Rect){
        let Some(mut modal)=self.sender_modal.take()else{return;};
        let rows=self.draft["senderProfiles"].as_array().cloned().unwrap_or_default();
        let busy=self.address_popup.is_some();
        let title=match &modal.kind{
            SenderModalKind::Edit=>if field(&modal.row,"id").is_empty(){"송하인 추가"}else{"송하인 수정"},
            SenderModalKind::LegacyEdit=>"송하인 수정",
            SenderModalKind::Transfer{..}=>"송하인 이전",
        };
        let original=self.draft["senderProfiles"].as_array().into_iter().flatten()
            .find(|row|!field(&modal.row,"id").is_empty()&&row["id"]==modal.row["id"]).cloned();
        let permissions=original.as_ref().map(|row|self.directory_detail(settings_registry::Role::Sender,row));
        let manage_blocked=self.read_only()||self.busy();
        let mut detail_action=None;
        let mut cancel=false;let mut apply=false;let mut target=None;
        if let SenderModalKind::Transfer{source,counts,selected,new_mode,choice}=&mut modal.kind{
            let role=settings_layout::TransferRole::Sender;
            let (closed,chosen)=settings_layout::transfer_dialog(ctx,area,role,busy,|body|{
                let mut transfer_notice=None;
                let result=settings_layout::transfer_form(body,!busy,|form|{
                    let original=rows.iter().find(|r|r["id"].as_str()==Some(source.as_str())).unwrap_or(&Value::Null);
                    settings_layout::transfer_summary(form,role,&sender_address(original),&sender_caption(original));
                    let mut enabled=[selected[0],selected[1]];
                    settings_layout::transfer_choices(form,role,[counts[0],counts[1]],&mut enabled,["사업자","판매 경로"]);
                    *selected=[enabled[0],enabled[1],false];
                    let target=settings_layout::transfer_target(form,role,|ui|{
                        if let Some(tab)=settings_layout::transfer_mode_tabs(ui,role,*new_mode){
                            if *new_mode!=(tab==1){*new_mode=tab==1;choice.clear();modal.row=json!({});modal.notice.clear();}
                        }
                        if !*new_mode{
                            let options:Vec<&Value>=rows.iter().filter(|r|r["id"].as_str()!=Some(source.as_str())&&r["active"]!=false&&sender_complete(r)).collect();
                            let caption=options.iter().find(|r|r["id"].as_str()==Some(choice.as_str()))
                                .map(|r|format!("{} / {}",sender_caption(r),sender_address(r))).unwrap_or_else(||"송하인 선택".into());
                            crate::popup::modal_grid_row(ui,"등록된 송하인",|line|{
                                let width=line.available_width();
                                crate::dropdown::management_dropdown(line,&caption,width,!options.is_empty(),|menu|{
                                    for row in &options{
                                        crate::dropdown::management_dropdown_option(menu,choice,field(row,"id"),
                                            &format!("{} / {}",sender_caption(row),sender_address(row)));
                                    }
                                });
                            });
                            let existing=options.iter().find(|r|r["id"].as_str()==Some(choice.as_str())).map(|r|(**r).clone());
                            modal.row=existing.clone().unwrap_or_else(||json!({}));
                            if options.is_empty(){
                                settings_layout::transfer_status(ui,"이전 가능한 등록 송하인이 없습니다.",theme::TextState::Normal);
                            }
                            existing
                        }else{None}
                    });
                    // The target group owns the choice of registration mode.
                    // New sender fields continue on the same outer section stack.
                    let target=if *new_mode{
                        let old=modal.row.clone();
                        self.sender_fields(form,&mut modal.row,false);
                        if old!=modal.row{modal.notice.clear();}
                        let identity=sender_identity(&modal.row);
                        let id=field(&modal.row,"id");
                        let duplicates:Vec<&Value>=rows.iter().filter(|r|r["id"].as_str()!=Some(id.as_str())&&sender_identity(r)==identity).collect();
                        let complete=sender_complete(&modal.row);
                        let (target,status,state)=if !complete{
                            (None,String::new(),theme::TextState::Normal)
                        }else if duplicates.iter().any(|r|r["id"].as_str()==Some(source.as_str())){
                            (None,"선택한 송하인과 동일합니다.".into(),theme::TextState::Error)
                        }else if duplicates.len()==1&&duplicates[0]["active"]!=false{
                            (Some(duplicates[0].clone()),"이미 등록된 송하인을 재사용합니다.".into(),theme::TextState::ActionRequired)
                        }else if duplicates.is_empty(){
                            (Some(modal.row.clone()),modal.notice.clone(),theme::TextState::Normal)
                        }else{
                            (None,"동일한 송하인이 여러 개이거나 사용 중지 상태입니다. 등록된 송하인을 직접 선택하세요.".into(),theme::TextState::ActionRequired)
                        };
                        if !status.is_empty(){transfer_notice=Some((status,state));}
                        target
                    }else{target};
                    target.filter(|_|selected.iter().any(|s|*s))
                });
                if let Some((status,state))=transfer_notice{
                    settings_layout::transfer_status(body,&status,state);
                }
                result
            });
            cancel=closed;apply=chosen.is_some();target=chosen;
        }else{
            let width=crate::popup::modal_bounded_content_width(area.width(),560.0);
            let height=settings_layout::sender_editor_body_height(ctx,area,width,original.is_some());
            crate::popup::modal_backdrop(ctx,"sender-editor-backdrop",false);
            let close=crate::popup::fixed_form_editor_window(ctx,title,"sender-editor",area,width,height,!busy,|workspace|{
                        settings_layout::editor_sections(workspace,"sender-editor-body",height,!busy,!busy,&mut modal,|sections,modal|{
                                        let old=modal.row.clone();
                                        let legacy=matches!(&modal.kind,SenderModalKind::LegacyEdit);
                                        self.sender_fields(sections,&mut modal.row,legacy);
                                        if old!=modal.row{modal.notice.clear();}
                                        let id=field(&modal.row,"id");
                            if let (Some(original),Some(permissions))=(original.as_ref(),permissions.as_ref()){
                                sections.section("상세 관리",|ui|{
                                    let blocked=manage_blocked||original!=&modal.row;
                                    detail_action=permissions.draw(ui,blocked.then_some("편집 내용을 적용하거나 취소한 후 실행하세요."));
                                });
                            }
                                        let identity=sender_identity(&modal.row);
                                        let duplicates:Vec<&Value>=rows.iter().filter(|r|r["id"].as_str()!=Some(id.as_str())&&sender_identity(r)==identity).collect();
                                        let complete=sender_complete(&modal.row);
                                        let (status,ink)=if !complete{
                                            (None,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal))
                                        }else if !duplicates.is_empty()&&!(legacy&&duplicates.len()==1&&duplicates[0]["active"]!=false){
                                            (Some("동일한 송하인이 이미 등록되어 있습니다. 기존 송하인을 사용하세요."),theme::message_ink(theme::MessageInkRole::Danger))
                                        }else if legacy&&!modal.notice.is_empty()&&self.error.as_deref()==Some(modal.notice.as_str()){
                                            (Some(modal.notice.as_str()),theme::message_ink(theme::MessageInkRole::Danger))
                                        }else if legacy&&duplicates.len()==1{
                                            (Some("동일한 등록 송하인을 사용합니다."),theme::text_ink(theme::TextRole::Value,theme::TextState::Normal))
                                        }else{
                                            ((!modal.notice.is_empty()).then_some(modal.notice.as_str()),theme::message_ink(theme::MessageInkRole::Success))
                                        };
                                        apply=complete&&(duplicates.is_empty()||(legacy&&duplicates.len()==1&&duplicates[0]["active"]!=false));
                                        (status,ink)
                        });
                        workspace.footer(|left|{
                            if crate::button::action(left,"취소",ButtonRole::Standard,!busy).clicked(){cancel=true;}
                        },|right|{
                            let enabled=apply&&!busy;
                            apply=crate::button::action(right,"적용",ButtonRole::Primary,enabled).clicked();
                        });
                    });
                    cancel|=close;
        }
        if self.address_popup.is_some(){
            if let Some(Choice::Selected(result))=self.take_address_choice(ctx,area,true){apply_sender_selection(&mut modal.row,&result);modal.notice="주소를 적용했습니다.".into();}
            self.sender_modal=Some(modal);return;
        }
        if cancel&&!busy{return;}
        if let (Some(action),Some(original))=(detail_action,original.as_ref()){
            if !manage_blocked&&original==&modal.row&&self.apply_directory_detail(settings_registry::Role::Sender,original,action){
                return;
            }
        }
        if apply&&!busy{
            if matches!(&modal.kind,SenderModalKind::LegacyEdit){
                match bando_data_access::prepare_legacy_sender_correction(&self.draft,&modal.row){
                    Ok(next)=>{self.draft=next;self.error=None;self.notice=Some("송하인 변경 내용을 확인하고 저장하세요.".into());}
                    Err(error)=>{self.error=Some(error.clone());modal.notice=error;self.sender_modal=Some(modal);}
                }
                return;
            }
            let mut next=self.draft.clone();
            let mut registry=rows;
            match modal.kind{
                SenderModalKind::LegacyEdit=>unreachable!(),
                SenderModalKind::Edit=>{
                    let mut row=modal.row.clone();
                    let mut id=field(&row,"id");
                    if id.is_empty(){id=settings_store::new_account_id();row["id"]=json!(id.clone());row["active"]=json!(true);}
                    if let Some(old)=registry.iter_mut().find(|r|r["id"].as_str()==Some(id.as_str())){*old=row;}
                    else{registry.push(row);}
                }
                SenderModalKind::Transfer{source,selected,..}=>{
                    let Some(mut row)=target else{return;};
                    let mut id=field(&row,"id");
                    if id.is_empty(){id=settings_store::new_account_id();row["id"]=json!(id.clone());row["active"]=json!(true);registry.push(row);}
                    for (i,key) in ["businessProfiles","salesChannels"].into_iter().enumerate(){
                        if selected[i]{
                            for item in next[key].as_array_mut().into_iter().flatten(){
                                if item["senderId"].as_str()==Some(source.as_str()){item["senderId"]=json!(id);}
                            }
                        }
                    }
                }
            }
            next["senderProfiles"]=json!(registry);
            match bando_data_access::validate_sender_transition(&self.draft,&next,&json!([]))
                .and_then(|_|bando_data_access::validate_business_directory(&next)){
                Ok(())=>{self.draft=next;self.error=None;self.notice=Some("송하인 변경 내용을 확인하고 저장하세요.".into());}
                Err(error)=>self.error=Some(error),
            }
            return;
        }
        self.sender_modal=Some(modal);
    }
    pub fn has_address_popup(&self)->bool{self.address_popup.is_some()}
    pub fn show_legacy_address_popup(&mut self,ctx:&Context,area:egui::Rect){
        if let Some(Choice::Selected(result))=self.take_address_choice(ctx,area,false){
            self.draft["senderAddress"]=result["normalizedAddress"].clone();
            self.draft["senderPostcode"]=result["postcode"].clone();
            self.draft["senderOfficialAddress"]=result["officialAddress"].clone();
            self.notice=Some("주소를 적용했습니다. 설정을 저장하세요.".into());
        }
    }
    fn take_address_choice(&mut self,ctx:&Context,area:egui::Rect,nested:bool)->Option<Choice>{
        let result=self.address_popup.as_mut()?.show(ctx,area,nested);
        if result.is_some(){self.address_popup=None;}
        result
    }
    fn scale_selector(&mut self,ui:&mut Ui,label:&str,gateway:Arc<dyn BandoGateway>){
        let mut scale=self.draft.get("uiScale").and_then(Value::as_u64)
            .unwrap_or(100);
        crate::popup::modal_labeled_row(ui,label,|line|{
        crate::dropdown::management_dropdown(
            line,&format!("{scale}%"),
            theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH.min(line.available_width()),
            !self.read_only()&&!self.busy(),|choices|{
                for candidate in [90u64,100,110,125]{
                    crate::dropdown::management_dropdown_option(
                        choices,&mut scale,candidate,&format!("{candidate}%")
                    );
                }
            }
        );
        });
        if self.draft.get("uiScale").and_then(Value::as_u64)!=Some(scale){
            self.draft["uiScale"]=json!(scale);
            // React persists only uiScale immediately. Unrelated edits
            // remain dirty, and the per-field CAS is preserved.
            self.save_keys(gateway,ui.ctx().clone(),SaveKind::Scale);
        }
    }
    fn effect_selector(&mut self,ui:&mut Ui,label:&str){
        use crate::ui_effects::{self,EffectLevel};
        let before=ui_effects::level(ui.ctx());
        let mut next=before;
        crate::popup::modal_labeled_row(ui,label,|line|{
            crate::dropdown::management_dropdown(line,before.label(),
                theme::MANAGEMENT_FILTER_DROPDOWN_WIDTH.min(line.available_width()),
                !self.read_only()&&!self.busy(),|choices|{
                    for candidate in EffectLevel::ALL{
                        crate::dropdown::management_dropdown_option(choices,&mut next,candidate,candidate.label());
                    }
                });
        });
        if before!=next{
            crate::floating_notice::dispatch_pointer(ui.ctx(),"settings.action");
            match crate::window_state::save_effect_level(next){
                Ok(())=>{
                    ui_effects::set_level(ui.ctx(),next);
                    crate::floating_notice::publish(ui.ctx(),"settings.action",
                        crate::floating_notice::Tone::Success,"화면 효과 설정을 저장했습니다.");
                }
                Err(error)=>crate::floating_notice::publish(ui.ctx(),"settings.action",
                    crate::floating_notice::Tone::Error,format!("화면 효과 설정을 저장하지 못했습니다.\n{error}")),
            }
        }
    }
    fn show_accounts(&mut self,ui:&mut Ui,editable:bool,gateway:Arc<dyn BandoGateway>)->bool{
        let count=self.draft["accounts"].as_array().map_or(0,Vec::len);
        settings_registry::show(ui,settings_registry::Role::Account,editable,count,|form,added|{
                let mut added_account=None;
                        if added{
                            let mut accounts=self.draft.get("accounts")
                                .and_then(Value::as_array).cloned().unwrap_or_default();
                            let id=settings_store::new_account_id();
                            accounts.push(json!({
                                "id":id,"bank":"","number":"","holder":""
                            }));
                            added_account=Some(id);
                            self.draft["accounts"]=json!(accounts);
                        }
                self.show_account_rows(form,Arc::clone(&gateway),added_account.as_deref(),editable);
                Some(self.save_enabled())
        })
    }
    /// One account per compact registry row. The common table owns the
    /// header, row height, clipping and both scroll axes.
    fn show_account_rows(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>,added_account:Option<&str>,editable:bool){
        let mut accounts=self.draft.get("accounts")
            .and_then(Value::as_array).cloned().unwrap_or_default();
        let deletion_reason=|id:&str|->Option<String>{
            let mut references=Vec::new();
            for (key,label) in [("salesChannels","판매 경로")]{
                if self.draft[key].as_array().is_some_and(|rows|
                    rows.iter().any(|row|row["accountId"].as_str()==Some(id))){
                    references.push(label);
                }
            }
            if self.source["usedAccounts"].as_array().is_some_and(|ids|
                ids.iter().any(|value|value.as_str()==Some(id))){
                references.push("거래처");
            }
            (!references.is_empty()).then(||format!(
                "{}에서 사용하는 계좌입니다. 해당 계좌 연결을 변경한 후 삭제하세요.",
                references.join(", ")
            ))
        };
        let mut delete=None;
        let mut transfer=None;
        let clean=!self.dirty();
        let count=accounts.len();
        let reveal=added_account.and_then(|id|accounts.iter().position(|account|account["id"].as_str()==Some(id)));
        let mut highlights=crate::table::RegistryInputHighlights::default();
        let account_viewport=settings_registry::rows(
            ui,settings_registry::Role::Account,"settings-bank-account-list",["은행명","계좌번호","예금주",""],
            crate::table::RegistryColumns::balanced_text(account_table_columns(),3).left_text_headings(),
            count,reveal,editable,|row,cells,index,_,action_row|{
                let account=&mut accounts[index];
                let id=field(account,"id");
                for (column,key) in ["bank","number","holder"].into_iter().enumerate(){
                    let mut current=field(account,key);
                    let bank=field(account,"bank");
                    let stored_number=settings(&self.source)["accounts"].as_array().into_iter().flatten()
                        .find(|stored|stored["id"].as_str()==Some(id.as_str()))
                        .and_then(|stored|stored["number"].as_str());
                    let response=account_fields::edit_registry_cell(row,&cells,column,(&id,key),&mut highlights,key,&bank,&mut current,stored_number,editable);
                    if key=="bank"&&added_account==Some(id.as_str())&&response.enabled(){
                        response.request_focus();
                        response.scroll_to_me(None);
                    }
                    if response.changed(){account[key]=json!(current);}
                }
                settings_registry::actions(row,action_row,|actions|{
                    let reason=deletion_reason(&id);
                    let response=actions.delete(reason.is_none());
                    if let Some(reason)=reason{
                        let _=response.on_disabled_hover_text(reason);
                    }else if response.clicked(){
                        delete=Some(index);
                    }
                    let linked=deletion_reason(&id).is_some();
                    let action=actions.transfer(linked&&clean);
                    if action.clicked(){transfer=Some(id.clone());}
                    else if !linked||!clean{let _=action.on_disabled_hover_text(if !clean{"계좌 설정을 저장한 후 이전하세요."}else{"이전할 계좌 연결이 없습니다."});}
                });
            });
        highlights.paint_registry_inputs(ui.ctx(),account_viewport);
        #[cfg(test)]
        crate::ui_test_support::record("account viewport",account_viewport);
        if let Some(index)=delete{
            let id=field(&accounts[index],"id");
            if let Some(reason)=deletion_reason(&id){
                self.error=Some(reason);
            }else{
                accounts.remove(index);
            }
        }
        self.draft["accounts"]=json!(accounts);
        if let Some(id)=transfer{
            if !self.dirty(){self.begin_account_transfer(id,gateway,ui.ctx().clone());}
            else{self.error=Some("계좌 설정을 저장한 후 이전하세요.".into());}
        }
    }

    fn begin_account_transfer(&mut self,source:String,gateway:Arc<dyn BandoGateway>,ctx:Context){
        let Some(revision)=self.source["revision"].as_u64() else{return;};
        let (tx,rx)=mpsc::channel();
        let id=source.clone();
        thread::spawn(move||{let result=gateway.preview_account_transfer(revision,&id);let _=tx.send(result);ctx.request_repaint();});
        self.account_transfer=Some(AccountTransfer{source,revision,counts:None,selected:[false;3],
            new_mode:false,input:json!({}),choice:String::new(),error:None,pending:Some(rx)});
    }
    pub fn has_account_transfer(&self)->bool{self.account_transfer.is_some()}
    pub fn show_account_transfer(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        let Some(mut transfer)=self.account_transfer.take() else{return;};
        if let Some(rx)=transfer.pending.as_ref(){
            let answer=match rx.try_recv(){
                Ok(result)=>Some(result),
                Err(mpsc::TryRecvError::Disconnected)=>Some(Err("계좌 이전 연결이 중단되었습니다.".into())),
                Err(mpsc::TryRecvError::Empty)=>None
            };
            if let Some(answer)=answer{
                transfer.pending=None;
                match answer{
                    Ok(result) if result.get("settings").is_some()=>{
                        self.source=result;self.draft=settings(&self.source).clone();
                        self.error=None;self.notice=Some("계좌 이전이 완료되었습니다.".into());
                        return;
                    }
                    Ok(result)=>{
                        match serde_json::from_value::<[usize;3]>(result["counts"].clone()){
                            Ok(counts)=>{transfer.counts=Some(counts);transfer.selected=counts.map(|n|n>0);}
                            Err(_)=>transfer.error=Some("이전 대상 수를 확인하지 못했습니다.".into()),
                        }
                    }
                    Err(error)=>transfer.error=Some(error),
                }
            }
        }
        let accounts=self.draft["accounts"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let source=accounts.iter().find(|a|a["id"].as_str()==Some(transfer.source.as_str())).unwrap_or(&Value::Null);
        let source_identity=bando_data_access::account_identity(source);
        let eligible=|a:&Value|a["id"].as_str()!=Some(transfer.source.as_str())&&account_complete(a)&&
            bando_data_access::account_identity(a).is_some_and(|key|Some(key)!=source_identity);
        let busy=transfer.pending.is_some();
        let role=settings_layout::TransferRole::Account;
        let (cancel,apply)=settings_layout::transfer_dialog(ctx,area,role,busy,|body|{
            let mut apply=None;
            settings_layout::transfer_form(body,!busy&&transfer.counts.is_some(),|form|{
                let number=field(source,"number");
                let identity=format!("{} / {}",field(source,"bank"),field(source,"holder"));
                settings_layout::transfer_summary(form,role,&identity,&number);
                let [_,routes,clients]=transfer.counts.unwrap_or([0;3]);
                let mut selected=[transfer.selected[1],transfer.selected[2]];
                settings_layout::transfer_choices(form,role,[routes,clients],&mut selected,["판매 경로 기본 계좌","거래처 추천 계좌"]);
                transfer.selected=[false,selected[0],selected[1]];
                let mut valid_new=false;
                let mut existing=None;
                settings_layout::transfer_target(form,role,|content|{
                    let mut focus_new_bank=false;
                    if let Some(tab)=settings_layout::transfer_mode_tabs(content,role,transfer.new_mode){
                        if transfer.new_mode!=(tab==1){
                            transfer.new_mode=tab==1;
                            focus_new_bank=transfer.new_mode;
                            transfer.choice.clear();transfer.input=json!({});transfer.error=None;
                        }
                    }
                    // The outer viewport reserves the modal height. Only
                    // actual controls/messages contribute to scroll extent.
                    let (new_ok,existing_account)=content.scope(|fields|{
                    crate::popup::modal_form_row_spacing(fields);
                    let old=transfer.input.clone();
                    if !transfer.new_mode{
                        transfer.input=accounts.iter().find(|a|a["id"].as_str()==Some(transfer.choice.as_str())).cloned().unwrap_or_else(||json!({}));
                    }
                    if transfer.new_mode{
                        for (key,label) in [("bank","은행명"),("number","계좌번호"),("holder","예금주")]{
                            let mut current=field(&transfer.input,key);
                            let bank=field(&transfer.input,"bank");
                            let response=crate::popup::modal_grid_row(fields,label,|line|{
                                let width=line.available_width();
                                account_fields::edit_form(line,key,&bank,&mut current,width)
                            });
                            // Request native focus once on entry, never on subsequent input frames.
                            if focus_new_bank&&key=="bank"&&response.enabled(){response.request_focus();}
                            if response.changed(){transfer.input[key]=json!(current);}
                        }
                    }
                    if transfer.new_mode&&old!=transfer.input{transfer.choice.clear();transfer.error=None;}
                let identity=bando_data_access::account_identity(&transfer.input);
                let matching:Vec<&Value>=if transfer.new_mode&&identity.is_some(){accounts.iter().filter(|a|bando_data_access::account_identity(a)==identity).collect()}else{Vec::new()};
                let self_match=transfer.new_mode&&identity.is_some()&&identity==source_identity;
                let complete=account_complete(&transfer.input)&&identity.is_some();
                let exact=matching.len()==1&&matching[0]["holder"].as_str().map(str::trim)==transfer.input["holder"].as_str().map(str::trim);
                let options:Vec<&Value>=if transfer.new_mode{matching.iter().copied().filter(|a|eligible(a)).collect()}else{accounts.iter().filter(|a|eligible(a)).collect()};
                let auto=transfer.new_mode&&complete&&!self_match&&exact;
                if auto{transfer.choice=field(matching[0],"id");}
                let selected_account=options.iter().find(|a|a["id"].as_str()==Some(transfer.choice.as_str())).copied();
                let caption=selected_account.map(account_display).unwrap_or_else(||"계좌 선택".into());
                // Existing mode: the selector is the only account display.
                // New mode: reveal it only for a duplicate requiring a decision.
                if !transfer.new_mode||(complete&&!self_match&&!matching.is_empty()&&!auto){
                crate::popup::modal_grid_row(fields,"등록된 계좌",|line|{
                    let width=line.available_width();
                    crate::dropdown::management_dropdown(line,&caption,width,!options.is_empty()&&!auto&&!self_match,|choices|{
                        for row in &options{
                            let id=field(row,"id");
                            let label=if matching.len()>1{format!("{} [{}]",account_display(row),id)}else{account_display(row)};
                            crate::dropdown::management_dropdown_option(choices,&mut transfer.choice,id,&label);
                        }
                    });
                });
                }
                let existing=options.iter().find(|a|a["id"].as_str()==Some(transfer.choice.as_str())).copied();
                let valid_new=transfer.new_mode&&complete&&!self_match&&matching.is_empty();
                let valid_existing=existing.is_some()&&!self_match&&(!transfer.new_mode||complete);
                let status=if self_match{"선택한 계좌와 동일한 계좌로 이전할 수 없습니다.".into()}
                    else if !transfer.new_mode{
                        if options.is_empty(){"이전 가능한 등록 계좌가 없습니다.".into()}
                        else{String::new()}
                    }
                    else if !complete{
                        if account_complete(&transfer.input)&&identity.is_none(){
                            "계좌번호는 숫자와 하이픈, 공백만 입력할 수 있습니다.".into()
                        }else{String::new()}
                    }
                    else if matching.is_empty(){"신규 계좌를 등록하고 연결 정보를 이전합니다.".into()}
                    else if auto{"이미 등록된 계좌입니다. 신규 등록 없이 사용합니다.".into()}
                    else if valid_existing{"선택한 등록 계좌로 연결 정보를 이전합니다.".into()}
                    else if matching.len()>1{"동일한 계좌가 여러 개 있습니다. 등록 계좌를 직접 선택하세요.".into()}
                    else{format!("등록된 예금주: {}. 등록된 계좌를 선택하거나 입력값을 수정하세요.",field(matching[0],"holder"))};
                // A message belongs to the visible form; absent
                // messages must not create invisible scrollable rows.
                if !status.is_empty(){
                    let state=if self_match||(transfer.new_mode&&account_complete(&transfer.input)&&identity.is_none()){theme::TextState::Error}
                        else if transfer.new_mode&&complete&&!matching.is_empty()&&(auto||!valid_existing){theme::TextState::ActionRequired}
                        else{theme::TextState::Normal};
                    settings_layout::transfer_status(fields,&status,state);
                }
                (valid_new,existing.filter(|_|valid_existing))
                    }).inner;
                    valid_new=new_ok;
                    existing=existing_account;
                });
                if (valid_new||existing.is_some())&&transfer.selected.iter().any(|v|*v){
                    let mut request=json!({"sourceId":transfer.source,"revision":transfer.revision,
                        "counts":transfer.counts,"selected":transfer.selected});
                    if let Some(existing)=existing{request["existingId"]=existing["id"].clone();}
                    else{request["newAccount"]=transfer.input.clone();}
                    apply=Some(request);
                }
            });
            settings_layout::transfer_error(body,transfer.error.as_deref(),busy);
            apply
        });
        if cancel&&!busy{return;}
        if let Some(mut request)=apply.filter(|_|!busy){
            if request["newAccount"].is_object(){request["newAccount"]["id"]=json!(settings_store::new_account_id());}
            let (tx,rx)=mpsc::channel();
            let ctx=ctx.clone();transfer.error=None;transfer.pending=Some(rx);
            thread::spawn(move||{let result=gateway.transfer_account(request);let _=tx.send(result);ctx.request_repaint();});
        }
        self.account_transfer=Some(transfer);
    }
    fn show_files(&mut self,ui:&mut Ui,editable:bool)->bool{
        let sections=[
            ("excelDirectory","Excel 보관함 위치",
              "설정되지 않음","보관함 폴더 선택"),
            ("factoryReplyDirectory","공장 회신 자동 수신 폴더",
              "미설정: 공장 회신 자동 수신 중지","수신 폴더 선택"),
            ("orderImageInboxDirectory","발주 이미지 자동 수신 폴더",
              "미설정: 이미지 폴더 자동 수신 중지","수신 폴더 선택"),
        ];
        let mut clicked=false;
        ui.scope(|ui|{
            let mut stack=settings_layout::CardStack::new(ui);
            for (index,(key,title,empty,button)) in sections.iter().enumerate(){
                stack.next().push_id(*key,|ui|{
                    card(ui,title,|area|{
                        let value=field(&self.draft,key);
                        let saved_path=field(settings(&self.source),key);
                        let draw_path=|slot:&mut Ui|{
                            let text=if value.is_empty(){typography::interview_hint(empty)}else{typography::form_control_label(&value)};
                            slot.add(crate::ui_primitives::truncated_label(text));
                        };
                        let mut draw_actions=|buttons:&mut Ui|{
                            if crate::button::action(
                                buttons,button,ButtonRole::Standard,
                                editable&&self.folder_picker.is_none()
                            ).clicked(){
                                self.choose_folder(key,buttons.ctx().clone());
                            }
                            // Opening the archive must use the persisted path.
                            if index==0 && !saved_path.is_empty(){
                                if crate::button::action(
                                    buttons,"보관함 열기",ButtonRole::Standard,true
                                ).clicked(){
                                    self.open_folder(&saved_path);
                                }
                            }else if index>0 && !value.is_empty(){
                                if crate::button::action(buttons,"자동 수신 중지",
                                    ButtonRole::Quiet,editable).clicked(){
                                    self.draft[*key]=json!("");
                                }
                            }
                        };
                        crate::ui_layout::management_toolbar_pair(area,crate::ui_layout::ToolbarRole::FilePath,|slot,part|match part{
                            crate::ui_layout::ToolbarPart::Search=>draw_path(slot),
                            crate::ui_layout::ToolbarPart::Actions=>draw_actions(slot),
                        });
                        if field(&self.draft,key)!=saved_path{
                            area.label(typography::caption("저장 전 변경"));
                            if index==0&&!saved_path.is_empty(){
                                area.label(typography::caption("보관함 열기는 저장된 경로를 사용합니다."));
                            }
                        }
                        if *key=="factoryReplyDirectory"&&!saved_path.is_empty(){
                            let mut paths=settings(&self.source)["dispatchLocations"].as_array().into_iter().flatten()
                                .filter(|location|field(location,"id")!="FACTORY"&&field(location,"mode")=="REQUEST"&&location["active"]!=false)
                                .filter_map(|location|{
                                    let (folder,_)=bando_data_access::excel_aggregate_jobs::reply_job_origin(&field(location,"id"))
                                        .and_then(|key|bando_data_access::excel_aggregate_jobs::reply_archive_parts(&key)).ok()?;
                                    Some((field(location,"name"),std::path::Path::new(&saved_path).join(folder)))
                                }).peekable();
                            if paths.peek().is_some(){
                                area.label(typography::subsection_heading("저장된 출고지별 회신 수신 경로"));
                                for (name,path) in paths{
                                    area.label(typography::body(&name));
                                    let display=path.to_string_lossy();
                                    area.add(crate::ui_primitives::truncated_label(typography::caption(display.as_ref())));
                                }
                            }
                        }
                        if index+1==sections.len(){
                            clicked=settings_layout::card_save_footer(area,self.save_enabled());
                        }
                    });
                });
            }
        });
        clicked
    }
    pub fn has_reload_confirmation(&self)->bool{
        self.reload_confirmation
    }
    pub fn show_reload_confirmation(
        &mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>
    ){
        if self.reload_confirmation{
            crate::popup::modal_backdrop(ctx,"settings-reload-backdrop",false);
            crate::popup::show_decision_window(ctx,"저장된 설정 불러오기","settings-reload-confirm",area,|ui|{
                crate::popup::decision_workspace(ui,|decision|{
                    if decision.header("저장된 설정 불러오기","취소",true
                    ){self.reload_confirmation=false;}
                    decision.body(|ui|{
                        ui.label(typography::body(
                            "입력 중인 설정을 닫고 저장된 설정을 다시 불러올까요?"
                        ));
                    });
                    decision.actions(|actions|{
                        if crate::button::action(
                            actions,"불러오기",ButtonRole::Primary,true
                        ).clicked(){
                            self.reload_confirmation=false;
                            self.reload(Arc::clone(&gateway),ctx.clone());
                        }
                    });
                });
            });
            return;
        }
    }
    fn show_system(&mut self,ui:&mut Ui){
        ui.scope(|ui|{
            let mut stack=settings_layout::CardStack::new(ui);
            settings_layout::card_surface(stack.next(),|area|{
                let updating=crate::address_service::syncing()||self.address_install_job.pending();
                let enabled=cfg!(windows)&&!updating;
                let status=crate::address_service::display_status();
                let action=if updating{"업데이트 확인 중"}else{"설치 및 업데이트"};
                let clicked=settings_layout::card_header(area,"주소 데이터 관리",None,Some((action,enabled)));
                area.label(typography::form_control_label(&status));
                area.label(typography::interview_hint("설치 후 매일 첫 실행 시 업데이트를 확인합니다."));
                if updating{area.ctx().request_repaint_after(std::time::Duration::from_millis(500));}
                if clicked{
                    crate::floating_notice::dispatch_pointer(area.ctx(),"settings.action");
                    self.address_install_job.submit(area.ctx().clone(),||crate::address_service::synchronize(true));
                }
            });
            settings_layout::card_surface(stack.next(),|area|{
                let (license_status,device_name,available)=crate::license_client::Panel::settings_summary(area.ctx());
                if settings_layout::card_header(area,"프로그램 정보",None,Some(("라이선스",available))){
                    crate::license_client::Panel::request_management(area.ctx());
                }
                let version=concat!("v",env!("CARGO_PKG_VERSION"));
                let build=option_env!("BANDO_BUILD_ID").unwrap_or("미지정");
                let items=[("현재 버전",version),("빌드 ID",build),("인증 상태",license_status),("장치 이름",device_name.as_deref().unwrap_or("-"))];
                let preferred=crate::popup::measured_form_label_width(area.ctx(),items.iter().map(|(label,_)|*label),false);
                crate::popup::measured_form_grid(area,preferred,60.0,|area|{
                    for (label,value) in items{
                        settings_layout::readonly_row(area,label,value);
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod management_async_layout_tests{
    #[test]
    fn directory_usage_reloads_settings_once_after_a_stale_read(){
        let loads=std::cell::Cell::new(0);
        let queries=std::cell::RefCell::new(Vec::new());
        let result=load_directory_usage_with_refresh(7,||{
            loads.set(loads.get()+1);
            Ok(json!({"revision":8,"settings":{}}))
        },|revision|{
            queries.borrow_mut().push(revision);
            if revision==7 {Err(DIRECTORY_USAGE_STALE.into())}
            else {Ok(json!({"revision":revision}))}
        }).unwrap();
        assert_eq!(loads.get(),1);
        assert_eq!(*queries.borrow(),vec![7,8]);
        assert_eq!(result.0,7);
        assert_eq!(result.1.unwrap()["revision"],8);
        assert_eq!(result.2["revision"],8);
    }

    #[test]
    fn directory_usage_does_not_loop_or_retry_an_unrelated_error(){
        let queries=std::cell::Cell::new(0);
        assert_eq!(load_directory_usage_with_refresh(7,||Ok(json!({"revision":8})),|_|{
            queries.set(queries.get()+1);
            Err(DIRECTORY_USAGE_STALE.into())
        }).unwrap_err(),DIRECTORY_USAGE_STALE);
        assert_eq!(queries.get(),2);
        assert_eq!(load_directory_usage_with_refresh(7,||panic!("unexpected reload"),|_|{
            Err("other failure".into())
        }).unwrap_err(),"other failure");
        let (_,latest,usage)=load_directory_usage_with_refresh(7,||panic!("unexpected reload"),
            |revision|Ok(json!({"revision":revision}))).unwrap();
        assert!(latest.is_none());
        assert_eq!(usage["revision"],7);
    }

    #[test]
    fn settings_tabs_show_catalog_and_prerequisites_before_sales_channels(){
        assert_eq!(super::SettingsTab::DISPLAY_ORDER.map(super::SettingsTab::label),
            ["기본 설정","상품군 관리","계좌 관리","송하인 관리","입출고지 관리","판매 경로 관리","파일 관리","시스템"]);
    }
    use super::*;

    #[test]
    fn missing_required_accounts_and_tier_names_block_saving_only_changed_settings(){
        let saved=json!({"accounts":[{"id":"legacy","bank":"","number":"","holder":""}]});
        let mut draft=saved.clone();
        assert!(settings_required_complete(&saved,&draft));
        draft["accounts"].as_array_mut().unwrap().push(json!({"id":"new","bank":"은행","number":"123","holder":" "}));
        assert!(!settings_required_complete(&saved,&draft));
        draft["accounts"][1]["holder"]=json!("예금주");
        assert!(settings_required_complete(&saved,&draft));
        draft["priceTiers"]=bando_data_access::price_tiers::slots(&saved);
        draft["priceTiers"][0]["name"]=json!("");
        assert!(!settings_required_complete(&saved,&draft));
        draft["priceTiers"][0]["name"]=json!("도매");
        assert!(settings_required_complete(&saved,&draft));
    }

    #[test]
    fn settings_account_row_budget_tracks_shared_geometry(){
        assert_eq!(settings_registry::VISIBLE_ROWS,10);
    }

    #[test]
    fn conflict_restore_action_stays_in_fixed_title_slot_without_moving_tabs(){
        fn measure(conflict:bool)->(f32,f32,f32,egui::Rect,Option<egui::Rect>,f32){
            let ctx=Context::default();
            crate::typography::install(&ctx);
            let mut measured=None;
            let mut raw=egui::RawInput::default();
            raw.screen_rect=Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,egui::Vec2::new(1280.0,720.0)
            ));
            let _=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(1248.0);
                    let (clicked,button,title,right,selected)=settings_title_row(
                        ui,conflict,true,&[("기본 설정",true,true),("파일 관리",false,true),("시스템",false,true)]
                    );
                    assert!(!clicked&&selected.is_none());
                    let title_bottom=title.bottom();
                    let tabs_top=title_bottom+theme::MANAGEMENT_TITLE_TAB_GAP;
                    let tabs_bottom=ui.cursor().top();
                    measured=Some((
                        title_bottom,tabs_top,tabs_bottom,title,button,right
                    ));
                });
            });
            measured.expect("settings title and tabs were rendered")
        }
        let source=include_str!("settings_view.rs");
        let page=source.split("pub fn show_page(").nth(1).unwrap()
            .split("if let Some(tab)=selected_tab").next().unwrap();
        assert!(page.contains("settings_title_row("));
        let normal=measure(false);
        let conflict=measure(true);
        let near=|a:f32,b:f32|(a-b).abs()<=0.5;
        assert!(near(normal.0,conflict.0),
            "conflict action changed the title row bottom");
        assert!(near(normal.1,conflict.1),
            "conflict action moved the settings tabs");
        assert!(near(normal.2,conflict.2),
            "conflict action changed the tab row height");
        assert!(near(normal.3.top(),conflict.3.top()));
        assert!(near(normal.3.bottom(),conflict.3.bottom()));
        assert!(near(conflict.3.height(),theme::ACTION_STANDARD_HEIGHT));
        let button=conflict.4.expect("conflict state must expose restore action");
        assert!(near(button.right(),conflict.5),
            "restore action is not aligned to the title content's right edge");
        assert!(near(button.height(),theme::ACTION_STANDARD_HEIGHT));
        assert!(near(button.center().y,conflict.3.center().y));
    }
}

#[cfg(test)]
impl SettingsView {
    #[cfg(windows)]
    pub(crate) fn geometry_show_system(&mut self,ui:&mut Ui){self.show_system(ui);}
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.loading.reset();page.tab=SettingsTab::ALL[tab];page.loaded=loaded;if loaded{page.source=serde_json::json!({"settings":{},"readOnly":true,"dataAvailable":false});page.draft=serde_json::json!({});if tab==1{page.catalog_tab.geometry_fixture(0);}}
        page
    }

    /// Populate the real registry routes without altering the empty/async
    /// fixtures or reading an operating database.
    pub(crate) fn geometry_registry_fixture(gateway:Arc<dyn BandoGateway>,ctx:Context,tab:usize,count:usize,read_only:bool)->Self{
        let mut page=Self::geometry_fixture(gateway,ctx,tab,true);
        let accounts=(0..count).map(|i|json!({"id":format!("account-{i}"),"bank":"국민은행",
            "number":format!("123456789{i:04}"),"holder":"합성 예금주"})).collect::<Vec<_>>();
        let businesses=(0..count).map(|i|json!({"id":format!("business-{i}"),"name":format!("합성 사업자 {i}"),
            "registrationNo":format!("123-45-{i:05}"),"representative":"합성 대표","active":i%2==0,
            "accountId":format!("account-{i}")})).collect::<Vec<_>>();
        let locations=(0..count).map(|i|json!({"id":format!("location-{i}"),"name":format!("합성 입출고지 {i}"),
            "address":if tab==7&&i==0{"서울 합성로 1 ".repeat(32)}else{"서울 합성로 1".into()},
            "mode":"DIRECT","active":i%2==0})).collect::<Vec<_>>();
        let senders=(0..count).map(|i|json!({"id":format!("sender-{i}"),"name":format!("합성 송하인 {i}"),
            "address":"서울 합성로 1","phone":"02-0000-0000","active":i%2==0})).collect::<Vec<_>>();
        let channels=(0..count).map(|i|json!({"id":format!("channel-{i}"),"name":format!("합성 판매 경로 {i}"),
            "platform":"offline","businessId":"business-0","defaultDispatchLocationId":"location-0","active":i%2==0})).collect::<Vec<_>>();
        page.draft=json!({"accounts":accounts,"businessProfiles":businesses,"dispatchLocations":locations,
            "senderProfiles":senders,"salesChannels":channels});
        page.source=json!({"settings":page.draft.clone(),"mode":"business","revision":1,
            "readOnly":read_only,"dataAvailable":true});
        if tab==1{page.catalog_tab.geometry_fixture(count);}
        // Keep the existing usage snapshot stable throughout geometry frames.
        page.dispatch_usage_revision=Some(1);
        let usage=|prefix:&str,n:usize|Value::Object((0..count).map(|i|
            (format!("{prefix}-{i}"),json!(vec![0usize;n]))).collect());
        page.dispatch_usage=json!({"revision":1,"locations":usage("location",6),
            "businesses":usage("business",5),"channels":usage("channel",4)});
        page
    }

    pub(crate) fn geometry_dispatch_fulfillment_registry_fixture(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut page=Self::geometry_registry_fixture(gateway,ctx,7,3,false);
        // Reverse persisted order to verify canonical labels. The long row
        // is inactive but editable. The third row remains legacy missing.
        page.draft["dispatchLocations"][0]["fulfillmentMethods"]=json!(["OTHER","PICKUP","QUICK","SELF_DELIVERY","CARGO","PARCEL"]);
        page.draft["dispatchLocations"][0]["active"]=json!(false);
        page.draft["dispatchLocations"][1]["fulfillmentMethods"]=json!(["PARCEL"]);
        page.draft["dispatchLocations"][1]["active"]=json!(true);
        page.source["settings"]=page.draft.clone();
        page
    }

    pub(crate) fn geometry_dispatch_fulfillment_fixture(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut page=Self::geometry_fixture(gateway,ctx,7,true);
        page.draft=json!({"dispatchLocations":canonical("dispatchLocations",None)});
        page.source=json!({"settings":page.draft.clone(),"mode":"business","revision":1,
            "readOnly":false,"dataAvailable":true});
        page
    }

    pub(crate) fn geometry_dispatch_fulfillment_state(&self)->(&Value,Option<&Value>){
        (&self.draft["dispatchLocations"][0],self.dispatch_modal.as_ref().map(|modal|&modal.row))
    }

    pub(crate) fn geometry_dispatch_detail_fixture(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut page=Self::geometry_registry_fixture(gateway,ctx,7,4,false);
        page.draft["dispatchLocations"][3]=canonical("dispatchLocations",None)[0].clone();
        page.source["settings"]=page.draft.clone();
        page.dispatch_usage["locations"]["location-0"]=json!([1,0,0,0,4,0]);
        page.dispatch_usage["locations"]["STORE"]=json!([0,0,0,0,0,0]);
        page
    }

    pub(crate) fn geometry_open_dispatch_detail(&mut self,index:usize){
        let row=self.draft["dispatchLocations"][index].clone();
        self.dispatch_modal=Some(DispatchModal{address_parts:None,row,mode_locked:false,transfer:None,pending:None,error:None});
    }

    pub(crate) fn geometry_dispatch_detail_state(&self)->(&Value,Option<&Value>,bool){
        (&self.draft["dispatchLocations"],self.dispatch_modal.as_ref().map(|modal|&modal.row),
            self.dispatch_modal.as_ref().is_some_and(|modal|modal.transfer.is_some()))
    }

    pub(crate) fn geometry_detail_registry_state(&self,tab:usize)->(&Value,Option<&Value>){
        match tab{
            1=>self.catalog_tab.geometry_state(),
            3=>(&self.draft["senderProfiles"],self.sender_modal.as_ref().map(|modal|&modal.row)),
            4=>(&self.draft["salesChannels"],self.channel_modal.as_ref().map(|modal|&modal.row)),
            7=>(&self.draft["dispatchLocations"],self.dispatch_modal.as_ref().map(|modal|&modal.row)),
            _=>unreachable!(),
        }
    }
    pub(crate) fn geometry_open_current_channel(&mut self,ready:bool){
        let mut modal=ChannelModal::new_registration();
        if ready{
            modal.row["name"]=json!("합성 신규 경로");
            modal.row["platform"]=json!("offline");
            modal.row["intakeSources"]=json!(["in_person"]);
            modal.row["registrationMethods"]=json!(["direct"]);
            modal.intake_committed=true;
            modal.registration_committed=true;
            modal.row["policy"]["orderType"]=json!("RETAIL");
            channel_set_transaction(&mut modal.row,"B2C");
            modal.row["policy"]["pricing"]=json!("RETAIL_PRICE");
            modal.product_vat=settings_vat::InterviewAnswers::new(true);
            modal.freight_vat=settings_vat::InterviewAnswers::new(true);
            modal.locations_committed=true;
            modal.default_location_answered=true;
            modal.free_parcel_answered=true;
            channel_set_fulfillment(&mut modal.row,"PICKUP");
        }
        // The real apply validator requires BOTH reserved legacy origins
        // and the existing channels' location-0 reference. Keep the fixture's
        // custom rows and add only the missing canonical origins.
        let locations=self.draft["dispatchLocations"].as_array_mut().expect("geometry locations");
        for location in canonical("dispatchLocations",None).as_array().unwrap(){
            if !locations.iter().any(|row|row["id"]==location["id"]){
                locations.push(location.clone());
            }
        }
        let parcel=locations.iter_mut().find(|r|r["id"]=="location-1").expect("second geometry location");
        parcel["name"]=json!("검증 공장");
        parcel["active"]=json!(true);
        parcel["fulfillmentMethods"]=json!(["PARCEL"]);
        if ready{
            locations[0]["name"]=json!("검증 매장");
            locations[0]["fulfillmentMethods"]=json!(["DIRECT_HANDOVER"]);
            modal.row["dispatchLocationIds"]=json!(["location-0"]);
            modal.row["defaultDispatchLocationId"]=json!("location-0");
            bando_data_access::native_rules::sales_channel_policy::project_channel_location_methods(&mut modal.row,locations).unwrap();
        }
        self.source["settings"]=self.draft.clone();
        bando_data_access::validate_business_directory(&self.draft)
            .expect("geometry fixture must satisfy the real directory validator before editing");
        if ready{
            bando_data_access::validate_channel_policy_refs(&self.draft,&modal.row)
                .expect("ready geometry channel must have valid policy references");
        }
        self.channel_modal=Some(modal);
    }
    pub(crate) fn geometry_select_channel_transaction(&mut self,kind:&str){
        let modal=self.channel_modal.as_mut().expect("open channel");
        channel_set_transaction(&mut modal.row,kind);
    }
    pub(crate) fn geometry_reopen_last_current_channel(&mut self){
        let row=self.draft["salesChannels"].as_array().and_then(|rows|rows.last())
            .expect("registered channel fixture").clone();
        self.channel_modal=Some(ChannelModal::from_row(row,false));
    }
    pub(crate) fn geometry_current_channel_state(&self)->(&Value,Option<(usize,&Value)>){
        (&self.draft["salesChannels"],self.channel_modal.as_ref().map(|modal|(modal.tab,&modal.row)))
    }
    pub(crate) fn geometry_open_sender_required(&mut self,phone:&str,mobile:&str){
        self.sender_modal=Some(SenderModal::edit(json!({"name":"검증 새 송하인","address":"검증로 2","phone":phone,"mobile":mobile})));
    }
    pub(crate) fn geometry_seed_default_sender(&mut self){
        let legacy=canonical("dispatchLocations",None);
        self.draft["dispatchLocations"].as_array_mut().unwrap().extend(legacy.as_array().unwrap().iter().cloned());
        self.draft["dispatchLocations"][0]["senderId"]=json!("sender-0");
        self.source["settings"]=self.draft.clone();
    }

    pub(crate) fn geometry_open_scroll_form(&mut self,kind:usize){
        match kind{
            0|7=>{
                self.dispatch_usage["legacyCatalogs"]=json!([{"id":"legacy-geometry-0","name":"합성 상품군"}]);
                let mut modal=BusinessModal::from_row(self.draft["businessProfiles"][0].clone(),false);
                if kind==0{modal.optional_open_override=Some(true);}
                self.business_modal=Some(modal);
            },
            1=>self.dispatch_modal=Some(DispatchModal{address_parts:None,row:self.draft["dispatchLocations"][0].clone(),mode_locked:false,transfer:None,pending:None,error:None}),
            2=>self.sender_modal=Some(SenderModal::edit(self.draft["senderProfiles"][0].clone())),
            3=>self.channel_modal=Some(ChannelModal::from_row(self.draft["salesChannels"][0].clone(),false)),
            4=>self.account_transfer=Some(AccountTransfer{source:"account-0".into(),revision:1,counts:Some([2,1,1]),
                selected:[true;3],new_mode:true,input:json!({}),choice:String::new(),error:None,pending:None}),
            5=>self.dispatch_modal=Some(DispatchModal{address_parts:None,row:self.draft["dispatchLocations"][0].clone(),mode_locked:false,
                transfer:Some(DispatchTransfer{source:"location-0".into(),revision:1,counts:[1,2,1,1,1,0],
                    selected:[true;5],choice:String::new()}),pending:None,error:None}),
            6=>self.sender_modal=Some(SenderModal{kind:SenderModalKind::Transfer{source:"sender-0".into(),
                counts:[1,2,1],selected:[true;3],new_mode:true,choice:String::new()},
                row:json!({}),notice:String::new()}),
            _=>unreachable!(),
        }
    }
    /// Exercise the maximum and compact branches without mutating persistent
    /// data or relying on synthetic pointer timing.
    pub(crate) fn geometry_maximum_form_variant(&mut self,kind:usize,expanded:bool){
        let message=expanded.then(||"합성 검증 상태".repeat(12));
        match kind{
            0=>{let modal=self.business_modal.as_mut().unwrap();
                modal.optional_open_override=Some(expanded);modal.lookup_error=message;}
            1|5=>{self.dispatch_modal.as_mut().unwrap().error=message;}
            2=>{self.sender_modal.as_mut().unwrap().notice=message.unwrap_or_default();}
            3=>{let modal=self.channel_modal.as_mut().unwrap();
                modal.other_platform=expanded;}
            4=>{
                let mut duplicate=self.draft["accounts"][1].clone();
                duplicate["holder"]=json!("합성 다른 예금주");
                let transfer=self.account_transfer.as_mut().unwrap();
                transfer.new_mode=expanded;transfer.choice.clear();
                transfer.input=if expanded{duplicate}else{json!({})};
                transfer.error=message;
            }
            6=>{let modal=self.sender_modal.as_mut().unwrap();
                if let SenderModalKind::Transfer{new_mode,choice,..}=&mut modal.kind{
                    *new_mode=expanded;choice.clear();modal.row=json!({});
                    modal.notice=message.unwrap_or_default();
                }else{panic!("sender transfer fixture");}
            }
            _=>unreachable!(),
        }
    }

    pub(crate) fn geometry_reveal_business_optional_error(&mut self,ctx:&Context){
        let modal=self.business_modal.as_mut().expect("business editor fixture");
        modal.input_error_field=Some("industry");
        modal.reveal_optional_errors(ctx);
    }
    pub(crate) fn geometry_draw_scroll_form(&mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>){
        self.show_business_modal(ctx,area);
        self.show_dispatch_modal(ctx,area,Arc::clone(&gateway));
        self.show_sender_modal(ctx,area);
        self.show_channel_modal(ctx,area,Arc::clone(&gateway));
        self.show_account_transfer(ctx,area,gateway);
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.loading.geometry_begin_read();
        self.error=None;
        Box::new(move |answer|{
            let result=answer.map(|count|{
                let accounts=(0..count).map(|i|json!({"id":format!("geometry-account-{i}"),
                    "bank":"합성 은행","number":format!("TEST-{i:04}"),"holder":"검증 전용"})).collect::<Vec<_>>();
                let folder=if count==0{String::new()}else{"C:/geometry-only/long-synthetic-path/not-a-real-directory".repeat(3)};
                json!({"settings":{"accounts":accounts,
                    "excelDirectory":folder.clone(),"factoryReplyDirectory":folder.clone(),
                    "orderImageInboxDirectory":folder},"readOnly":true,"dataAvailable":false})
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
}

#[cfg(test)]
#[test]
fn sales_channel_move_changes_only_registry_order(){
    let a=json!({"id":"a","active":true,"showInReception":true,"policy":{"version":2}});
    let b=json!({"id":"b","active":false,"showInReception":false});
    let c=json!({"id":"c","active":true,"showInReception":true});
    let mut rows=vec![a.clone(),b.clone(),c.clone()];
    assert!(!move_channel_row(&mut rows,"a",-1));
    assert!(move_channel_row(&mut rows,"c",-1));
    assert_eq!(rows,vec![a.clone(),c.clone(),b.clone()]);
    assert!(move_channel_row(&mut rows,"a",1));
    assert_eq!(rows,vec![c,a,b]);
    assert!(!move_channel_row(&mut rows,"missing",1));
}
