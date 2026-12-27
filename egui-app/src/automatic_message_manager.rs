//! Native "자동 메시지 편집": approved React behavior and freight UI roles.
//! The template labels/defaults below are DISPLAY metadata only, copied
//! from src/automatic-message-templates.ts. Validation, business message
//! generation, settings CAS and SQLite stay in the existing Rust services.
use crate::{gateway::{BandoGateway,ReadOperation},
    settings_help,theme::{self,ButtonRole},typography};
use eframe::egui::{self,Align,Context,Layout,Ui};
use serde_json::{json,Map,Value};
use std::{sync::{mpsc::{self,Receiver},Arc,OnceLock},thread};
use regex::Regex;
use crate::ui_layout::geometry::{SharedAllocationExt as _,UiWidthPolicyExt as _,CardWidthPolicy};

#[derive(Clone,Copy)]
struct TemplateDef {
    id:&'static str,
    label:&'static str,
    category:&'static str,
    description:&'static str,
    body:&'static str,
    variables:&'static [&'static str],
    required:&'static [&'static str],
    sample:&'static [(&'static str,&'static str)],
}
const TEMPLATES:&[TemplateDef]=&[
    TemplateDef{ id:"recipientName", label:"수취인 이름 누락",
        category:"확인 안내", description:"수취인 이름이 누락된 주문의 확인 문구",
        body:"받으실 분의 성함을 알려주세요.", variables:&[],
        required:&[],
        sample:&[] },
    TemplateDef{ id:"addressMissing", label:"배송지 주소 누락",
        category:"확인 안내", description:"배송지가 없는 발주서",
        body:"{수취인} 배송지 주소 확인 부탁드려요.", variables:&["수취인"],
        required:&["수취인"],
        sample:&[("수취인","김민수")] },
    TemplateDef{ id:"addressDetail", label:"상세주소 부족",
        category:"확인 안내", description:"기재된 주소가 불완전한 경우",
        body:"{수취인} 상세주소 확인 부탁드려요.", variables:&["수취인"],
        required:&["수취인"],
        sample:&[("수취인","김민수")] },
    TemplateDef{ id:"contactMissing", label:"수취인 연락처 누락",
        category:"확인 안내", description:"수취인 연락처가 없거나 올바르지 않을 때",
        body:"{수취인} 연락처 확인 부탁드려요.", variables:&["수취인"],
        required:&["수취인"],
        sample:&[("수취인","김민수")] },
    TemplateDef{ id:"quantityMissing", label:"주문 수량 확인",
        category:"확인 안내", description:"상품 수량이 확인되지 않은 경우",
        body:"{상품명} 수량을 확인 부탁드립니다.", variables:&["상품명"],
        required:&["상품명"],
        sample:&[("상품명","BD 709")] },
    TemplateDef{ id:"modelMissing", label:"상품 모델 확인",
        category:"확인 안내", description:"정확한 모델명이나 상품 선택이 필요한 경우",
        body:"{상품명}: 정확한 모델명을 확인해 주세요.", variables:&["상품명"],
        required:&["상품명"],
        sample:&[("상품명","보면대")] },
    TemplateDef{ id:"modelConfirm", label:"추천 상품 확인",
        category:"확인 안내", description:"제안한 상품이 맞는지 확인하는 안내 문구. 링크는 별도 자동 첨부",
        body:"{상품명} 상품으로 보내드리면 될까요?", variables:&["상품명"],
        required:&["상품명"],
        sample:&[("상품명","BD 709")] },
    TemplateDef{ id:"requestRecipient", label:"확인 항목 묶음",
        category:"확인 안내", description:"여러 누락 항목을 묶어 수취인에게 안내",
        body:"{번호}. {수취인}: {확인항목}", variables:&["번호","수취인","확인항목"],
        required:&["수취인","확인항목"],
        sample:&[("번호","1"),("수취인","김민수"),("확인항목","배송지 주소, 연락처")] },
    TemplateDef{ id:"requestClosing", label:"확인 요청 마무리",
        category:"확인 안내", description:"회신이 필요한 안내 메시지의 마무리",
        body:"위 내용 확인 부탁드립니다.", variables:&[],
        required:&[],
        sample:&[] },
    TemplateDef{ id:"colorDefault", label:"대표색상 통보",
        category:"색상 및 수량", description:"색상이 빠진 발주서에 직접 지정한 대표색상으로 안내",
        body:"{색상}으로 보내드릴게요.", variables:&["색상","상품명"],
        required:&["색상"],
        sample:&[("색상","블랙"),("상품명","BD 709")] },
    TemplateDef{ id:"modelRepresentative", label:"대표모델 선택 통보",
        category:"모델 및 옵션", description:"모호한 발주서에서 모델군의 대표 상품을 직접 선택한 경우에만 안내",
        body:"{상품명} 모델로 보내드릴게요.", variables:&["상품명"],
        required:&["상품명"],
        sample:&[("상품명","BD 709 / 블랙 / 타공 상판")] },
    TemplateDef{ id:"quantityOne", label:"수량 1개 잠정 안내",
        category:"색상 및 수량", description:"수량이 없고 1개로 안내한 경우",
        body:"{수취인} {상품명} 상품은 수량을 1개로 보내드리겠습니다.", variables:&["수취인","상품명"],
        required:&["수취인","상품명"],
        sample:&[("수취인","김민수"),("상품명","BD 709")] },
    TemplateDef{ id:"paymentGreeting", label:"입금 안내 인사말",
        category:"입금 안내", description:"명세서 안내문 첫머리",
        body:"안녕하세요.", variables:&[],
        required:&[],
        sample:&[] },
    TemplateDef{ id:"paymentItem", label:"상품별 금액 표시",
        category:"입금 안내", description:"상품명, 수량, 가격은 주문 자료로 채움",
        body:"{상품명} * {수량}개 : {금액}", variables:&["상품명","수량","금액"],
        required:&["상품명","수량","금액"],
        sample:&[("상품명","BD 709 (블랙)"),("수량","3"),("금액","90,000원")] },
    TemplateDef{ id:"paymentFreight", label:"운임 안내",
        category:"입금 안내", description:"운임은 배송 계산 결과로 채움",
        body:"운임 : {운임}", variables:&["운임"],
        required:&["운임"],
        sample:&[("운임","3,000원")] },
    TemplateDef{ id:"paymentQuickFreight", label:"퀵 운임 안내",
        category:"입금 안내", description:"직접 입력한 퀵 운임과 선불/착불 구분 표시",
        body:"퀵 운임 : {운임}", variables:&["운임"],
        required:&["운임"], sample:&[("운임","착불 (25,000원)")] },
    TemplateDef{ id:"paymentVat", label:"부가세 안내",
        category:"입금 안내", description:"부가세 포함 주문에서만 표시",
        body:"부가세 : {부가세}", variables:&["부가세"],
        required:&["부가세"],
        sample:&[("부가세","9,300원")] },
    TemplateDef{ id:"paymentTotal", label:"총 청구액 안내",
        category:"입금 안내", description:"정산 결과를 그대로 표시",
        body:"합계 : {합계} 입니다.", variables:&["합계"],
        required:&["합계"],
        sample:&[("합계","102,300원")] },
    TemplateDef{ id:"paymentAccount", label:"입금 계좌 안내",
        category:"입금 안내", description:"선택한 계좌 정보로 채움",
        body:"{은행명} {계좌번호} {예금주} 입니다.", variables:&["은행명","계좌번호","예금주"],
        required:&["은행명","계좌번호","예금주"],
        sample:&[("은행명","국민은행"),("계좌번호","000-0000-0000"),("예금주","반도")] },
    TemplateDef{ id:"optionsIntro", label:"주문 내용 확인 시작",
        category:"확인 안내", description:"상품 옵션 확인 안내문의 시작",
        body:"주문하신 내역 확인 부탁드립니다.", variables:&[],
        required:&[],
        sample:&[] },
    TemplateDef{ id:"optionsClosing", label:"주문 확인 마무리",
        category:"확인 안내", description:"상품 옵션 확인 안내문의 마무리",
        body:"주문 내용 확인 후 회신 부탁드립니다.", variables:&[],
        required:&[],
        sample:&[] },
];

#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Section { General, Provisional, Greeting }
#[derive(Clone)]
enum Destination {
    ClientList,
    GlobalPage,
    Subtab(Section),
    Template(usize),
    Product(String),
    Greeting(String),
}
type Saved=Receiver<Result<Value,String>>;

pub struct AutomaticMessageManager {
    pub section:Section,
    tab_snapshots:crate::view_state::NavigationSnapshots<3>,
    selected:usize,
    selected_product:String,
    selected_channel:String,
    product_search:String,
    settings:Value,
    products:Vec<Value>,
    product_cache:crate::screen_refresh::ViewProjectionCache<String,Vec<usize>>,
    loading:crate::screen_refresh::ReadRefresh<(Value,Value)>,
    saving:Option<Saved>,
    loaded:bool,
    base_templates:Map<String,Value>,
    draft_templates:Map<String,Value>,
    base_notices:Map<String,Value>,
    draft_notices:Map<String,Value>,
    draft_channels:Value,
    pending:Option<Destination>,
    after_save:Option<Destination>,
    clients_approved:bool,
    global_approved:bool,
    error:Option<String>,
    notice:Option<String>,
}
fn message_map(settings:&Value,key:&str)->Map<String,Value>{
    settings.get(key).and_then(Value::as_object).cloned().unwrap_or_default()
}
fn product_name(product:&Value)->&str{
    product.get("name").and_then(Value::as_str).unwrap_or("")
}
fn product_id(product:&Value)->&str{
    product.get("id").and_then(Value::as_str).unwrap_or("")
}
fn has_registered_product(product:&Value)->bool{
    !product_id(product).is_empty()
        && product["active"]!=Value::Bool(false)
        && crate::catalog_query_bridge::registered_product(product)
}
/// Presentation-only natural name order: React uses ko numeric collation.
/// Numeric model segments (BD 9 vs BD 10) are ordered by integer magnitude
/// without changing any catalog identity, match or pricing rule.
fn natural_name_cmp(a:&str,b:&str)->std::cmp::Ordering{
    use std::cmp::Ordering;
    let mut left=a.chars().peekable();
    let mut right=b.chars().peekable();
    loop {
        match (left.peek().copied(),right.peek().copied()){
            (None,None)=>return Ordering::Equal,
            (None,Some(_))=>return Ordering::Less,
            (Some(_),None)=>return Ordering::Greater,
            (Some(x),Some(y)) if x.is_ascii_digit()&&y.is_ascii_digit()=>{
                let mut a_num=String::new();
                let mut b_num=String::new();
                while left.peek().is_some_and(char::is_ascii_digit){
                    a_num.push(left.next().unwrap_or_default());
                }
                while right.peek().is_some_and(char::is_ascii_digit){
                    b_num.push(right.next().unwrap_or_default());
                }
                let a_sig=a_num.trim_start_matches('0');
                let b_sig=b_num.trim_start_matches('0');
                let cmp=a_sig.len().cmp(&b_sig.len())
                    .then_with(||a_sig.cmp(b_sig));
                if cmp!=Ordering::Equal{return cmp;}
            },
            (Some(x),Some(y))=>{
                left.next();right.next();
                let cmp=x.to_lowercase().cmp(y.to_lowercase());
                if cmp!=Ordering::Equal{return cmp;}
            }
        }
    }
}
fn preview_message(def:TemplateDef,body:&str)->String{
    static TOKENS:OnceLock<Regex>=OnceLock::new();
    let regex=TOKENS.get_or_init(||Regex::new(r"\{([^{}]+)\}").expect("literal"));
    regex.replace_all(body,|captured:&regex::Captures<'_>|{
        def.sample.iter().find(|(key,_)|*key==&captured[1])
            .map(|(_,value)|*value).unwrap_or("").to_owned()
    }).into_owned()
}
// Presentation model only. The saved format and Rust business validator
// continue to use the original string, including the existing braces.
#[derive(Clone,Debug,PartialEq,Eq)]
struct TemplateBlocks{
    text:Vec<String>,
    tokens:Vec<String>,
}
impl TemplateBlocks{
    fn parse(def:TemplateDef,body:&str)->Self{
        static TOKENS:OnceLock<Regex>=OnceLock::new();
        let regex=TOKENS.get_or_init(||Regex::new(r"\{([^{}]+)\}").expect("literal"));
        let mut result=Self{text:Vec::new(),tokens:Vec::new()};
        let mut offset=0;
        for matched in regex.captures_iter(body){
            let Some(full)=matched.get(0)else{continue;};
            let name=&matched[1];
            if !def.variables.contains(&name){continue;}
            result.text.push(body[offset..full.start()].to_owned());
            result.tokens.push(name.to_owned());
            offset=full.end();
        }
        result.text.push(body[offset..].to_owned());
        result
    }
    fn serialize(&self)->String{
        let mut body=String::new();
        for (index,text) in self.text.iter().enumerate(){
            body.push_str(text);
            if let Some(token)=self.tokens.get(index){
                body.push('{');body.push_str(token);body.push('}');
            }
        }
        body
    }
    fn move_token(&mut self,source:usize,mut segment:usize,mut character:usize)->bool{
        if source>=self.tokens.len()||segment>=self.text.len(){return false;}
        let before=self.serialize();
        let token=self.tokens.remove(source);
        let right=self.text.remove(source+1);
        let left_len=self.text[source].chars().count();
        if segment==source+1{segment=source;character+=left_len;}
        else if segment>source+1{segment-=1;}
        self.text[source].push_str(&right);
        let target=&mut self.text[segment];
        let byte=target.char_indices().nth(character).map(|(byte,_)|byte).unwrap_or(target.len());
        let suffix=target.split_off(byte);
        self.text.insert(segment+1,suffix);
        self.tokens.insert(segment,token);
        self.serialize()!=before
    }
    fn remove_optional(&mut self,def:TemplateDef,index:usize)->bool{
        let Some(name)=self.tokens.get(index)else{return false;};
        if def.required.contains(&name.as_str()){return false;}
        self.tokens.remove(index);
        let suffix=self.text.remove(index+1);
        self.text[index].push_str(&suffix);
        true
    }
    fn append_missing(&mut self,def:TemplateDef,name:&str)->bool{
        if !def.variables.contains(&name)||self.tokens.iter().any(|token|token==name){return false;}
        self.tokens.push(name.to_owned());
        self.text.push(String::new());
        true
    }
}

#[derive(Clone)]
struct MessageTokenDrag{
    template:&'static str,
    original:String,
    index:usize,
}
// Both native text and protected token editing use the same outer input
// frame and fixed inner viewport. Overflow belongs to the inner scroll,
// not to the surrounding detail layout.
// Equal content slots; short windows retain the existing outer editor scroll.
const MESSAGE_CONTENT_INNER_HEIGHT:f32=12.0*typography::FONT_BODY;

fn message_content_slot<R>(
    ui:&mut Ui,height:f32,id:impl std::hash::Hash,
    render:impl FnOnce(&mut Ui)->R
)->R{
    let width=ui.available_width();
    crate::ui_layout::fixed_row(ui,egui::vec2(width,height),
        Layout::top_down(Align::Min),|viewport|{
            crate::scrollbar::apply_management_scroll_role(viewport,crate::scrollbar::ManagementScrollRole::Standard);
            crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Vertical)
                .id_salt(id).max_height(height).auto_shrink([false,false])
                .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(viewport,render).inner
        }).1
}

fn message_editor_surface(
    ui:&mut Ui,width:f32,id:impl std::hash::Hash,
    render:impl FnOnce(&mut Ui)->(bool,bool)
)->bool{
    let editor=crate::input::template_editor_surface(ui,width,|surface|{
        message_content_slot(surface,MESSAGE_CONTENT_INNER_HEIGHT,id,render)
    });
    #[cfg(test)]
    crate::ui_test_support::record("message template editor",editor.response.rect);
    editor.inner
}

fn edit_plain_message(
    ui:&mut Ui,body:&mut String,enabled:bool,width:f32,id:&str,hint:Option<&str>
)->bool{
    // Keep the native input's existing hint and edit behavior; the shared
    // outer frame is sized by the same viewport as the protected editor.
    message_editor_surface(ui,width,("message-plain",id),|content|{
        let size=egui::vec2(content.available_width(),MESSAGE_CONTENT_INNER_HEIGHT);
        let response=crate::input::multiline_text_field_sized_with_hint(
            content,body,enabled,size,
            typography::input_control_font(),false,egui::Margin::ZERO,1,hint
        );
        (response.changed(),response.has_focus())
    })
}

fn message_metadata_row(ui:&mut Ui,text:Option<&str>,body:bool)->egui::Rect{
    let width=ui.available_width();
    let height=typography::METADATA_LINE_HEIGHT+if body{theme::SPACE_8}else{theme::SPACE_4};
    crate::ui_layout::fixed_row(ui,egui::vec2(width,height),
        Layout::left_to_right(Align::Center),|row|{
            if let Some(text)=text{
                let label=typography::form_control_label(text).color(theme::text_ink(
                    if body{theme::TextRole::Value}else{theme::TextRole::Metadata},theme::TextState::Normal));
                // Native elision tooltip preserves the full description at narrow widths.
                row.add(crate::ui_primitives::truncated_label(label));
            }
        }).0
}

fn edit_template_blocks(ui:&mut Ui,def:TemplateDef,body:&mut String,enabled:bool,width:f32)->bool{
    let original=body.clone();
    let mut blocks=TemplateBlocks::parse(def,&original);
    let state_id=ui.make_persistent_id(("message-template-block-generation",def.id));
    let generation=ui.ctx().data(|data|data.get_temp::<u64>(state_id)).unwrap_or(0);
    let mut moved=None;
    let mut remove=None;
    let mut structural=false;
    let mut focused=false;
    let changed=message_editor_surface(ui,width,("message-blocks",def.id),|surface|{
        let inner_width=surface.available_width();
        surface.horizontal_wrapped(|flow|{
            crate::ui_layout::apply_spacing_role(flow,crate::ui_layout::SpacingRole::CompactActions);
            for index in 0..blocks.text.len(){
                // An empty gap is a narrow insertion caret, never a full
                // empty input slot. Adjacent chip/text margins do not stack.
                let text=&mut blocks.text[index];
                let natural=text.split('\n').map(|line|flow.painter().layout_no_wrap(
                    line.to_owned(),typography::input_control_font(),
                    theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)
                ).size().x).fold(0.0_f32,f32::max);
                let segment_width=(natural+theme::SPACE_2).max(theme::SPACE_4).min(inner_width);
                let id=flow.make_persistent_id((def.id,generation,"segment",index));
                let output=crate::input::template_text_segment(flow,text,enabled,segment_width,id);
                focused|=output.response.has_focus();
                #[cfg(test)]
                crate::ui_test_support::record("message template text segment",output.response.rect);
                if let Some(pointer)=flow.input(|input|input.pointer.hover_pos()){
                    if crate::drag_drop::hover_payload::<MessageTokenDrag>(&output.response).is_some(){
                        let cursor=output.galley.cursor_from_pos(pointer-output.galley_pos);
                        let caret=output.galley.pos_from_cursor(cursor).translate(output.galley_pos.to_vec2());
                        if let Some(payload)=crate::drag_drop::drop_insertion_native::<MessageTokenDrag>(
                            flow,&output.response,enabled,caret,
                            |drag|drag.template==def.id&&drag.original==original&&drag.index<blocks.tokens.len()
                        ){
                            moved=Some((payload.index,index,cursor.index));
                        }
                    }
                }
                if let Some(name)=blocks.tokens.get(index){
                    let optional=!def.required.contains(&name.as_str());
                    let chip=crate::popup::TagChip::inline(flow,name,optional);
                    let (rect,_)=flow.shared_allocate_exact_size(chip.size(),egui::Sense::hover());
                    let label_rect=chip.paint(flow,rect,flow.clip_rect());
                    let label=flow.interact(label_rect,flow.make_persistent_id((def.id,generation,"token",index)),
                        crate::drag_drop::sense(enabled,true));
                    crate::drag_drop::start_native(flow,&label,enabled,||MessageTokenDrag{
                        template:def.id,original:original.clone(),index
                    });
                    // A token is atomic: hovering its left or right half
                    // selects the neighboring text boundary, never its interior.
                    if let Some(pointer)=flow.input(|input|input.pointer.hover_pos()){
                        let before=pointer.x<rect.center().x;
                        let x=if before{rect.left()}else{rect.right()};
                        let caret=egui::Rect::from_min_max(egui::pos2(x,rect.top()),egui::pos2(x,rect.bottom()));
                        if let Some(payload)=crate::drag_drop::drop_insertion_native::<MessageTokenDrag>(
                            flow,&label,enabled,caret,
                            |drag|drag.template==def.id&&drag.original==original&&drag.index<blocks.tokens.len()
                        ){
                            let (segment,character)=if before{(index,blocks.text[index].chars().count())}
                                else{(index+1,0)};
                            moved=Some((payload.index,segment,character));
                        }
                    }
                    #[cfg(test)]
                    {
                        crate::ui_test_support::record("message template variable block",label_rect);
                        crate::ui_test_support::record("message template chip",rect);
                    }
                    if optional{
                        let action=crate::button::remove_at_response(flow,chip.remove_rect(rect),
                            flow.make_persistent_id((def.id,generation,"remove-token",index)),enabled);
                        if action.clicked(){remove=Some(index);}
                    }
                }
            }
        });
        if let Some((source,segment,character))=moved{
            structural|=blocks.move_token(source,segment,character);
        }else if let Some(index)=remove{
            structural|=blocks.remove_optional(def,index);
        }
        // Missing-variable actions remain available inside the same
        // scrolling editor. They cannot push the preview down.
        if def.variables.iter().any(|name|!blocks.tokens.iter().any(|token|token==name)){
            surface.horizontal_wrapped(|actions|{
                crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::CompactActions);
                for name in def.variables{
                    if !blocks.tokens.iter().any(|token|token==name)
                        &&crate::button::action(actions,&format!("{name} 추가"),ButtonRole::Quiet,enabled).clicked(){
                        structural|=blocks.append_missing(def,name);
                    }
                }
            });
        }
        (enabled&&blocks.serialize()!=original,focused)
    });
    let next=blocks.serialize();
    // A pasted supported token becomes a block on the next frame. Reset
    // native segment undo/caret identity whenever the segmentation changes.
    structural|=TemplateBlocks::parse(def,&next).tokens!=TemplateBlocks::parse(def,&original).tokens;
    if structural{
        ui.ctx().data_mut(|data|data.insert_temp(state_id,generation.wrapping_add(1)));
        ui.ctx().request_repaint();
    }
    if changed{*body=next;true}else{false}
}

impl AutomaticMessageManager {
    pub fn new(gateway:Arc<dyn BandoGateway>,ctx:Context)->Self{
        let mut loading=crate::screen_refresh::ReadRefresh::default();
        loading.submit_required(ctx,move||{
            let settings=gateway.load_settings()?;
            let catalog=gateway.load_catalog()?;
            Ok((settings,catalog))
        });
        Self{
            section:Section::General,tab_snapshots:crate::view_state::NavigationSnapshots::new(0),selected:TEMPLATES.iter()
                .position(|def|def.id=="colorDefault").unwrap_or(0),
            selected_product:String::new(),selected_channel:String::new(),product_search:String::new(),
            settings:Value::Null,products:Vec::new(),product_cache:Default::default(),loading,
            saving:None,loaded:false,
            base_templates:Map::new(),draft_templates:Map::new(),
            base_notices:Map::new(),draft_notices:Map::new(),draft_channels:Value::Null,
            pending:None,after_save:None,
            clients_approved:false,global_approved:false,
            error:None,notice:None
        }
    }
    pub fn poll(&mut self){
        match self.loading.poll(){
            Some(Ok((settings,catalog)))=>{
                self.products=catalog["products"].as_array().cloned().unwrap_or_default();self.product_cache.invalidate();
                self.set_saved(settings);
                self.loading.verified();
                self.loaded=true;self.error=None;
            }
            Some(Err(message))=>self.error=Some(message),
            None=>{}
        }
        if let Some(rx)=self.saving.as_ref(){
            match rx.try_recv(){
                Ok(Ok(settings))=>{
                    self.set_saved(settings);
                    self.saving=None;self.error=None;
                    self.notice=Some("자동 메시지 설정을 저장했습니다.".into());
                    if let Some(destination)=self.after_save.take(){
                        self.apply_destination(destination);
                    }
                },
                Ok(Err(message))=>{
                    self.error=Some(message);self.saving=None;
                    self.after_save=None;
                    // The saved draft stays intact after validation/CAS errors.
                },
                Err(mpsc::TryRecvError::Disconnected)=>{
                    self.error=Some("자동 메시지 저장 여부를 확인할 수 없습니다.\n저장된 내용을 먼저 확인해 주세요.".into());
                    self.saving=None;self.after_save=None;
                },
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
    }
    fn set_saved(&mut self,settings:Value){
        let current=&settings["settings"];
        self.base_templates=message_map(current,"automaticMessageTemplates");
        self.draft_templates=self.base_templates.clone();
        self.base_notices=message_map(current,"provisionalProductNotices");
        {self.draft_notices=self.base_notices.clone();self.product_cache.invalidate();};
        self.draft_channels=current.get("salesChannels").cloned().unwrap_or(Value::Null);
        if !self.selected_channel.is_empty()&&!self.draft_channels.as_array().is_some_and(|rows|
            rows.iter().any(|row|row["id"].as_str()==Some(self.selected_channel.as_str()))){self.selected_channel.clear();}
        self.settings=settings;
    }
    fn template_value(map:&Map<String,Value>,def:TemplateDef)->String{
        map.get(def.id).and_then(Value::as_str)
            .unwrap_or(def.body).replace("{수취인}님","{수취인}")
    }
    pub(crate) fn suspend_navigation(&mut self,now:std::time::Instant){self.tab_snapshots.suspend(now);}
    fn sync_tab_navigation(&mut self){
        if !self.tab_snapshots.visit(self.section as usize,std::time::Instant::now()){return;}
        match self.section{
            Section::General=>self.selected=TEMPLATES.iter().position(|def|def.id=="colorDefault").unwrap_or(0),
            Section::Provisional=>{self.selected_product.clear();self.product_search.clear();}
            Section::Greeting=>self.selected_channel.clear(),
        }
    }
    pub(crate) fn reset_navigation(&mut self){
        if self.dirty()||self.busy(){return;}
        self.section=Section::General;self.tab_snapshots=crate::view_state::NavigationSnapshots::new(0);
        self.selected=TEMPLATES.iter().position(|def|def.id=="colorDefault").unwrap_or(0);
        self.selected_product.clear();self.product_search.clear();self.selected_channel.clear();
    }
    pub fn dirty(&self)->bool{
        if !self.loaded{return false;}
        match self.section{
            Section::General=>TEMPLATES.iter().copied().filter(|def|def.id!="paymentGreeting").any(|def|
                Self::template_value(&self.base_templates,def)
                    !=Self::template_value(&self.draft_templates,def)),
            Section::Provisional=>self.base_notices!=self.draft_notices,
            Section::Greeting=>self.base_templates.get("paymentGreeting")!=self.draft_templates.get("paymentGreeting")
                ||self.settings["settings"]["salesChannels"]!=self.draft_channels,
        }
    }
    pub fn busy(&self)->bool{self.saving.is_some() || self.loading.pending()}
    fn writable(&self)->bool{
        self.loaded && !self.loading.required() && self.settings["readOnly"]!=Value::Bool(true)
            && (self.settings["mode"].as_str()!=Some("business")
                ||self.settings["dataAvailable"]==Value::Bool(true))
    }
    fn request(&mut self,destination:Destination){
        if self.busy()||self.pending.is_some(){return;}
        if self.dirty(){self.pending=Some(destination);}
        else{self.apply_destination(destination);}
    }
    fn apply_destination(&mut self,destination:Destination){
        match destination{
            Destination::ClientList=>self.clients_approved=true,
            Destination::GlobalPage=>self.global_approved=true,
            Destination::Subtab(tab)=>self.section=tab,
            Destination::Template(index)=>self.selected=index,
            Destination::Product(id)=>self.selected_product=id,
            Destination::Greeting(id)=>self.selected_channel=id,
        }
        self.pending=None;self.error=None;
    }
    pub fn request_clients(&mut self){self.request(Destination::ClientList);}
    pub fn take_clients_approved(&mut self)->bool{
        std::mem::take(&mut self.clients_approved)
    }
    pub fn request_global_leave(&mut self)->bool{
        if !self.loaded || !self.dirty(){return true;}
        self.request(Destination::GlobalPage);
        false
    }
    pub fn take_global_approved(&mut self)->bool{
        std::mem::take(&mut self.global_approved)
    }
    pub fn has_confirmation(&self)->bool{self.pending.is_some()}
    pub fn global_leave_in_progress(&self)->bool{
        matches!(self.pending.as_ref(),Some(Destination::GlobalPage))
            ||matches!(self.after_save.as_ref(),Some(Destination::GlobalPage))
    }
    fn discard_active(&mut self){
        match self.section{
            Section::General=>self.draft_templates=self.base_templates.clone(),
            Section::Provisional=>{self.draft_notices=self.base_notices.clone();self.product_cache.invalidate();},
            Section::Greeting=>{
                self.draft_templates=self.base_templates.clone();
                self.draft_channels=self.settings["settings"]["salesChannels"].clone();
            },
        }
        self.error=None;
    }
    fn start_save(&mut self,gateway:Arc<dyn BandoGateway>,ctx:Context){
        if self.busy()||!self.dirty()||!self.writable(){return;}
        let mut changes=Map::new();
        match self.section{
            Section::General=>{
                let mut templates=self.draft_templates.clone();
                for body in templates.values_mut(){
                    if let Some(value)=body.as_str(){
                        *body=json!(value.replace("{수취인}님","{수취인}"));
                    }
                }
                changes.insert("automaticMessageTemplates".into(),Value::Object(templates));
            },
            Section::Provisional=>{
                changes.insert("provisionalProductNotices".into(),Value::Object(self.draft_notices.clone()));
            },
            Section::Greeting=>{
                if self.base_templates.get("paymentGreeting")!=self.draft_templates.get("paymentGreeting"){
                    changes.insert("automaticMessageTemplates".into(),Value::Object(self.draft_templates.clone()));
                }
                if self.settings["settings"]["salesChannels"]!=self.draft_channels{
                    changes.insert("salesChannels".into(),self.draft_channels.clone());
                }
            }
        }
        let expected:Map<String,Value>=changes.keys().map(|key|
            (key.clone(),self.settings["settings"].get(key).cloned().unwrap_or(Value::Null))
        ).collect();
        let business=self.settings["mode"]==Value::String("business".into());
        let keys=TEMPLATES.iter().filter(|def|self.draft_templates.contains_key(def.id))
            .map(|def|def.id).collect::<Vec<_>>();
        crate::floating_notice::dispatch_pointer(&ctx,"clients.automatic.message");
        let (tx,rx)=mpsc::channel();
        self.saving=Some(rx);self.error=None;self.notice=None;
        thread::spawn(move||{
            let result=(||{
                if let Some(draft)=changes.get("automaticMessageTemplates"){
                    gateway.execute(ReadOperation::ValidateAutomaticTemplates,json!({
                        "edits":draft,"orderedKeys":keys
                    }))?;
                }
                if let Some(draft)=changes.get("provisionalProductNotices"){
                    let catalog=gateway.load_catalog()?;
                    gateway.execute(ReadOperation::ValidateProvisionalProductNotices,json!({
                        "state":{"products":catalog["products"],
                            "settings":{"provisionalProductNotices":draft}},
                        "before":{"settings":{"provisionalProductNotices":expected.get("provisionalProductNotices")}}
                    }))?;
                }
                // The original React editor backs up BEFORE a real settings
                // transaction. Isolated preview settings never touch that DB.
                if business{gateway.settings_data("backup",None)?;}
                let saved=gateway.patch_settings(
                    Value::Object(changes.clone()),Value::Object(expected)
                )?;
                if changes.iter().any(|(field,draft)|saved["settings"].get(field)!=Some(draft)){
                    return Err("저장 후 자동 메시지 설정이 입력 내용과 다릅니다.".into());
                }
                Ok(saved)
            })();
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }
    fn provisional_visible(&mut self)->std::sync::Arc<Vec<usize>>{
        self.product_cache.get(self.product_search.clone(),||{
        let query=self.product_search.trim().to_lowercase();
        let mut visible=self.products.iter().enumerate()
            .filter(|(_,p)|has_registered_product(p))
            .filter(|(_,p)|{
                if query.is_empty(){
                    self.draft_notices.get(product_id(p))
                        .and_then(Value::as_str).is_some_and(|s|!s.is_empty())
                }else{
                    format!("{} {}",product_name(p),p["subtitle"].as_str().unwrap_or(""))
                        .to_lowercase().contains(&query)
                }
            }).map(|(i,_)|i).collect::<Vec<_>>();
        visible.sort_by(|&a,&b|{
            let (a,b)=(&self.products[a],&self.products[b]);
            let registered=|v:&Value|self.draft_notices.get(product_id(v))
                .and_then(Value::as_str).is_some_and(|s|!s.is_empty());
            registered(b).cmp(&registered(a))
                .then_with(||natural_name_cmp(product_name(a),product_name(b)))
        });
        visible.truncate(80);
        visible
        })
    }
    fn general_list(&mut self,ui:&mut Ui,target:&mut Option<Destination>,height:f32){
        ui.horizontal(|heading|{
            heading.label(typography::section_heading("상황별 자동 메시지"));
            settings_help::icon(heading,"상황별 자동 메시지");
        });
        crate::ui_primitives::section_divider(ui);
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        let list_height=crate::scrollbar::management_single_list_scroll_height(ui,height,0.0);
        crate::scrollbar::fixed_result_viewport(ui,"auto-template-types",list_height,|list|{
                crate::ui_layout::apply_spacing_role(list,crate::ui_layout::SpacingRole::ExplicitVertical);
                for (group,category) in ["확인 안내","색상 및 수량","모델 및 옵션","입금 안내"].into_iter().enumerate(){
                    if group>0{list.add_space(theme::SPACE_16);}
                    list.label(typography::section_heading(category));
                    list.add_space(theme::SPACE_4);
                    for (index,def) in TEMPLATES.iter().enumerate()
                        .filter(|(_,def)|def.category==category&&def.id!="paymentGreeting"){
                        if crate::composite_client::message_chooser_row(
                            list,def.label,"",index==self.selected
                        ).clicked(){
                            *target=Some(Destination::Template(index));
                        }
                    }
                }
            });
    }
    fn provisional_list(&mut self,ui:&mut Ui,target:&mut Option<Destination>,height:f32){
        ui.horizontal(|heading|{
            heading.label(typography::section_heading("상품별 안내문 등록"));
            settings_help::icon(heading,"상품별 안내문");
        });
        crate::ui_primitives::section_divider(ui);
        let width=ui.available_width();
        crate::input::management_search_field(ui,&mut self.product_search,width,"상품명 검색");
        ui.add_space(theme::SPACE_8);
        let visible=self.provisional_visible();
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        let list_height=crate::scrollbar::management_single_list_scroll_height(ui,height,0.0);
        crate::scrollbar::fixed_result_viewport(ui,"provisional-notice-products",list_height,|list|{
                crate::ui_layout::apply_spacing_role(list,crate::ui_layout::SpacingRole::ExplicitVertical);
                if visible.is_empty(){
                    crate::ui_primitives::management_body_state_inline(list,if self.product_search.trim().is_empty(){
                        "아직 등록된 안내문이 없습니다. 상품을 검색해 추가하세요."
                    }else{"검색 결과가 없습니다."});
                }
                for &index in visible.iter(){
                    let product=&self.products[index];
                    let id=product_id(product);
                    let caption=if self.draft_notices.contains_key(id){
                        "안내문 등록됨"
                    }else{"안내문 미등록"};
                    let choice=crate::composite_client::message_chooser_row(
                        list,product_name(product),caption,self.selected_product==id
                    );
                    #[cfg(test)]
                    crate::ui_test_support::record("notice product row",choice.rect);
                    if choice.clicked(){
                        *target=Some(Destination::Product(id.to_owned()));
                    }
                }
            });
    }
    fn general_editor(&mut self,ui:&mut Ui){
        let def=TEMPLATES[self.selected];
        let width=ui.available_width();
        let (header_rect,_)=crate::ui_layout::fixed_row(ui,egui::vec2(width,theme::SECTION_HEADER_HEIGHT),
            Layout::right_to_left(Align::Center),|heading|{
            let restore=crate::button::action(heading,"기본 문구 복원",ButtonRole::Standard,
                !self.busy() && self.draft_templates.contains_key(def.id));
            #[cfg(test)]
            crate::ui_test_support::record("message header action",restore.rect);
            if restore.clicked(){
                self.draft_templates.remove(def.id);
                self.error=None;
            }
            heading.with_layout(Layout::left_to_right(Align::Center),|title|{
                title.add(crate::ui_primitives::truncated_label(typography::section_heading(def.label)));
                settings_help::icon(title,"선택한 자동 메시지");
            });
        });
        #[cfg(test)]
        crate::ui_test_support::record("message editor header",header_rect);
        #[cfg(not(test))]
        let _=header_rect;
        let description=message_metadata_row(ui,Some(def.description),true);
        #[cfg(test)]
        crate::ui_test_support::record("message editor description",description);
        #[cfg(not(test))]
        let _=description;
        crate::ui_primitives::section_divider(ui);
        let mut content=Self::template_value(&self.draft_templates,def);
        let label=ui.label(typography::section_heading("안내 문구 편집"));
        #[cfg(test)]
        crate::ui_test_support::record("message editor label",label.rect);
        #[cfg(not(test))]
        let _=label;
        let width=ui.available_width();
        let changed=if def.variables.is_empty(){
            edit_plain_message(ui,&mut content,!self.busy(),width,def.id,None)
        }else{
            edit_template_blocks(ui,def,&mut content,!self.busy(),width)
        };
        if changed{
            self.draft_templates.insert(def.id.into(),json!(content.clone()));
            self.error=None;
        }
        let vars=if def.variables.is_empty(){"없음".into()}else{
            def.variables.join(", ")
        };
        let metadata=format!("자동 표시 항목: {vars}");
        message_metadata_row(ui,Some(&metadata),true);
        let guidance=if def.required.is_empty(){None}else{
            Some("필수 블록은 삭제할 수 없으며 드래그로 이동할 수 있습니다.")
        };
        message_metadata_row(ui,guidance,false);
        crate::ui_primitives::section_divider(ui);
        ui.label(typography::section_heading("메시지 미리보기"));
        let frame=crate::card::preview_surface_frame();
        let inner=(ui.available_width()-frame.total_margin().sum().x).max(1.0);
        let preview=frame.show(ui,|preview|{
            preview.apply_shared_width(CardWidthPolicy::Fixed,inner);
            message_content_slot(preview,MESSAGE_CONTENT_INNER_HEIGHT,("message-preview",def.id),|body|{
                body.label(typography::form_control_label(&preview_message(def,&content)));
            });
        });
        #[cfg(test)]
        crate::ui_test_support::record("message editor preview",preview.response.rect);
        #[cfg(not(test))]
        let _=preview;
    }
    fn provisional_editor(&mut self,ui:&mut Ui){
        let product=self.products.iter()
            .find(|p|product_id(p)==self.selected_product)
            .cloned();
        if let Some(product)=product{
            let id=product_id(&product);
            let mut content=self.draft_notices.get(id).and_then(Value::as_str)
                .unwrap_or("").to_owned();
            let width=ui.available_width();
            let (header_rect,_)=crate::ui_layout::fixed_row(ui,egui::vec2(width,theme::SECTION_HEADER_HEIGHT),
                Layout::right_to_left(Align::Center),|heading|{
                let remove=crate::button::action(heading,"안내문 삭제",ButtonRole::Standard,
                    !self.busy() && !content.is_empty());
                #[cfg(test)]
                crate::ui_test_support::record("message header action",remove.rect);
                if remove.clicked(){
                    self.draft_notices.remove(id);self.product_cache.invalidate();
                    content.clear();self.error=None;
                }
                heading.with_layout(Layout::left_to_right(Align::Center),|title|{
                    title.add(crate::ui_primitives::truncated_label(typography::section_heading(product_name(&product))));
                });
            });
            #[cfg(test)]
            crate::ui_test_support::record("message editor header",header_rect);
            #[cfg(not(test))]
            let _=header_rect;
            let description=message_metadata_row(ui,Some("잠정 선택 시 복사용 계좌안내에 추가할 문구"),true);
            #[cfg(test)]
            crate::ui_test_support::record("message editor description",description);
            #[cfg(not(test))]
            let _=description;
            crate::ui_primitives::section_divider(ui);
            let label=ui.label(typography::section_heading("안내 문구 편집"));
            #[cfg(test)]
            crate::ui_test_support::record("message editor label",label.rect);
            #[cfg(not(test))]
            let _=label;
            let width=ui.available_width();
            let changed=edit_plain_message(
                ui,&mut content,!self.busy(),width,id,
                Some("예: 709는 상판에 구멍이 있습니다. 구멍이 없는 제품은 709-1 모델을 확인해 주세요.")
            );
            if changed{
                if content.trim().is_empty(){self.draft_notices.remove(id);self.product_cache.invalidate();}
                else{self.draft_notices.insert(id.into(),json!(content.clone()));self.product_cache.invalidate();}
                self.error=None;
            }
            // Reserve the same metadata slots without inventing product variables.
            message_metadata_row(ui,None,true);
            message_metadata_row(ui,None,false);
            crate::ui_primitives::section_divider(ui);
            ui.label(typography::section_heading("계좌안내에 표시될 위치"));
            let frame=crate::card::preview_surface_frame();
            let inner=(ui.available_width()-frame.total_margin().sum().x).max(1.0);
            let preview=frame.show(ui,|preview|{
                    preview.apply_shared_width(CardWidthPolicy::Fixed,inner);
                    message_content_slot(preview,MESSAGE_CONTENT_INNER_HEIGHT,("provisional-preview",id),|body|{
                        for item in [
                            "상품명, 수량, 금액",
                            "운임 및 부가세",
                            "합계, 입금 계좌",
                        ]{body.label(typography::form_control_label(item));}
                        body.label(typography::form_control_label(if content.trim().is_empty(){
                            "이 상품에 등록된 안내문이 없습니다."
                        }else{content.trim()}));
                        body.label(typography::form_control_label("상품 링크 (추가한 경우에만)"));
                    });
                });
            #[cfg(test)]
            crate::ui_test_support::record("message editor preview",preview.response.rect);
            #[cfg(not(test))]
            let _=preview;
        }
    }
    fn greeting_list(&mut self,ui:&mut Ui,target:&mut Option<Destination>,height:f32){
        ui.label(typography::section_heading("판매 경로별 인사말"));
        crate::ui_primitives::section_divider(ui);
        crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
        let list_height=crate::scrollbar::management_single_list_scroll_height(ui,height,0.0);
        crate::scrollbar::fixed_result_viewport(ui,"automatic-greetings",list_height,|list|{
                crate::ui_layout::apply_spacing_role(list,crate::ui_layout::SpacingRole::ExplicitVertical);
                if crate::composite_client::message_chooser_row(
                    list,"공통 인사말","",self.selected_channel.is_empty()
                ).clicked(){*target=Some(Destination::Greeting(String::new()));}
                for row in self.draft_channels.as_array().into_iter().flatten(){
                    let Some(id)=row["id"].as_str().filter(|id|!id.is_empty())else{continue;};
                    let name=row["name"].as_str().unwrap_or(id);
                    let caption=if row["active"]==false{"사용 중지"}
                        else if row["greeting"].as_str().is_some_and(|v|!v.trim().is_empty()){"개별 설정"}
                        else{"기본 인사말 사용"};
                    if crate::composite_client::message_chooser_row(list,name,caption,self.selected_channel==id).clicked(){
                        *target=Some(Destination::Greeting(id.to_owned()));
                    }
                }
            });
    }
    fn greeting_editor(&mut self,ui:&mut Ui){
        let id=self.selected_channel.clone();
        let common=id.is_empty();
        let row_index=self.draft_channels.as_array().and_then(|rows|
            rows.iter().position(|row|row["id"].as_str()==Some(id.as_str())));
        let row=row_index.and_then(|index|self.draft_channels.get(index));
        if !common&&row.is_none(){
            crate::ui_primitives::management_body_state_inline(ui,"판매 경로를 선택하세요.");
            return;
        }
        let mut content=if common{
            self.draft_templates.get("paymentGreeting").and_then(Value::as_str).unwrap_or("").to_owned()
        }else{
            row.as_ref().and_then(|r|r["greeting"].as_str()).unwrap_or("").to_owned()
        };
        let title=if common{"공통 인사말"}else{row.as_ref().and_then(|r|r["name"].as_str()).unwrap_or(id.as_str())};
        let writable=self.writable()&&!self.busy();
        let width=ui.available_width();
        let mut restore=false;
        crate::ui_layout::fixed_row(ui,egui::vec2(width,theme::SECTION_HEADER_HEIGHT),
            Layout::right_to_left(Align::Center),|heading|{
                restore=crate::button::action(heading,"기본 문구 복원",ButtonRole::Standard,
                    writable&&!content.is_empty()).clicked();
                heading.with_layout(Layout::left_to_right(Align::Center),|left|{
                    left.add(crate::ui_primitives::truncated_label(typography::section_heading(title)));
                });
            });
        message_metadata_row(ui,Some(if common{"판매 경로에 전용 인사말이 없을 때 사용"}
            else{"선택한 판매 경로에서 사용할 인사말"}),true);
        crate::ui_primitives::section_divider(ui);
        ui.label(typography::section_heading("인사말 편집"));
        if restore{content.clear();}
        let editor_id=if common{"common-greeting"}else{id.as_str()};
        let changed=edit_plain_message(ui,&mut content,writable,width,editor_id,Some("비워두면 기본 인사말 사용"));
        if restore||changed{
            let empty=content.trim().is_empty();
            if common{
                if empty{self.draft_templates.remove("paymentGreeting");}
                else{self.draft_templates.insert("paymentGreeting".into(),json!(content));}
            }else if let Some(row)=row_index.and_then(|index|self.draft_channels.get_mut(index))
                .and_then(Value::as_object_mut){
                if empty{row.remove("greeting");}
                else{row.insert("greeting".into(),json!(content));}
            }
            self.error=None;
        }
        message_metadata_row(ui,Some("자동 표시 항목: 없음"),true);
        message_metadata_row(ui,None,false);
        crate::ui_primitives::section_divider(ui);
        ui.label(typography::section_heading("메시지 미리보기"));
        let row=row_index.and_then(|index|self.draft_channels.get(index));
        let common_text=self.draft_templates.get("paymentGreeting").and_then(Value::as_str);
        // Preview the selected registered channel, including retained disabled
        // channel text. Borrow the existing registry and draft values.
        let channel_text=row.and_then(|channel|channel["greeting"].as_str());
        let display_name=row.and_then(|channel|channel["customerDisplayName"].as_str());
        let preview=crate::gateway::format_automatic_greeting_for_display(
            channel_text,display_name,common_text,None);
        let frame=crate::card::preview_surface_frame();
        let inner=(ui.available_width()-frame.total_margin().sum().x).max(1.0);
        frame.show(ui,|surface|{
            surface.apply_shared_width(CardWidthPolicy::Fixed,inner);
            message_content_slot(surface,MESSAGE_CONTENT_INNER_HEIGHT,("greeting-preview",editor_id),|body|{
                body.label(typography::form_control_label(&preview));
            });
        });
    }
    pub fn show(&mut self,ui:&mut Ui,gateway:Arc<dyn BandoGateway>,_page_origin_y:f32){
        self.poll();
        self.sync_tab_navigation();
        crate::floating_notice::sync(
            ui.ctx(),"clients.auto.result","clients.automatic.message",
            crate::floating_notice::Tone::Success,self.notice.as_deref()
        );
        crate::floating_notice::sync(
            ui.ctx(),"clients.auto.error","clients.automatic.message",
            crate::floating_notice::Tone::Error,
            self.error.as_deref()
        );
        ui.push_id(("automatic-message-navigation",self.section as usize,self.tab_snapshots.epoch(self.section as usize)),|ui|{
        // Editors do not reserve the master table's missing KPI area.
        // The subtab and two independently scrolling panes share one card.
        let height=(ui.available_height()-theme::SPACE_8).max(1.0);
        let card_min_height=crate::card::management_card_min_height_for_insets(
            height,theme::SECTION_PADDING,theme::SECTION_PADDING
        );
        let mut target=None;
        let mut save=false;
        crate::card::measured_management_section_card(ui,|card|{
            crate::card::fill_management_primary_card(card,card_min_height);
            let width=card.available_width();
            crate::ui_layout::fixed_row(card,egui::vec2(width,card_min_height),
                Layout::top_down(Align::Min),|body|{
                    let tab=crate::button::management_subtabs(body,&[
                        ("상황별 공통 안내",self.section==Section::General,true),
                        ("잠정 상품 선택 안내",self.section==Section::Provisional,true),
                        ("인사말",self.section==Section::Greeting,true),
                    ]);
                    crate::ui_primitives::section_divider(body);
                    if !self.loaded{return;}
                    target=tab.map(|index|Destination::Subtab(
                        match index{0=>Section::General,1=>Section::Provisional,_=>Section::Greeting}
                    ));
                    let height=(card_min_height-(body.cursor().top()-body.min_rect().top())).max(1.0);
                    let width=body.available_width().max(1.0);
                    let gap=theme::SPACE_12;
                    let available=(width-2.0*gap-theme::SOFT_DIVIDER_WIDTH).max(2.0);
                    let left_width=(width*0.30).clamp(250.0,theme::FAMILY_LIST_WIDTH)
                        .min(available*0.4);
                    let right_width=(available-left_width).max(1.0);
                    body.horizontal(|panes|{
                        crate::ui_layout::apply_spacing_role(panes,crate::ui_layout::SpacingRole::SplitWorkspace);
                        crate::ui_layout::workspace_pane(panes,left_width,height,true,|list|{
                            let (pane_rect,_)=crate::ui_layout::fixed_row(list,egui::vec2(left_width,height),
                                Layout::top_down(Align::Min),|list|{
                                    match self.section{
                                        Section::General=>self.general_list(list,&mut target,height),
                                        Section::Provisional=>self.provisional_list(list,&mut target,height),
                                        Section::Greeting=>self.greeting_list(list,&mut target,height),
                                    }
                                });
                            #[cfg(test)]
                            crate::ui_test_support::record("message list pane",pane_rect);
                            #[cfg(not(test))]
                            let _=pane_rect;
                        });
                        let (rule,_)=panes.shared_allocate_exact_size(
                            egui::vec2(theme::SOFT_DIVIDER_WIDTH,height),egui::Sense::hover()
                        );
                        theme::paint_soft_rule(panes.painter(),rule);
                        crate::ui_layout::workspace_pane(panes,right_width,height,true,|editor|{
                            let (pane_rect,_)=crate::ui_layout::fixed_row(editor,egui::vec2(right_width,height),
                                Layout::top_down(Align::Min),|panel|{
                                    let width=panel.available_width();
                                    let viewport=(height-theme::INPUT_HEIGHT-theme::SECTION_DIVIDER_HEIGHT).max(1.0);
                                    let (fields_rect,_)=crate::ui_layout::fixed_row(panel,egui::vec2(width,viewport),
                                        Layout::top_down(Align::Min),|fields_host|{
                                            crate::scrollbar::apply_management_scroll_role(fields_host,crate::scrollbar::ManagementScrollRole::Standard);
                                            crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Vertical)
                                                .id_salt(("automatic-message-editor-fields",self.selected,self.selected_product.as_str(),self.selected_channel.as_str()))
                                                .max_height(viewport).auto_shrink([false,false])
                                                .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                                                .show(fields_host,|fields|{
                                                    crate::ui_layout::apply_spacing_role(fields,crate::ui_layout::SpacingRole::WorkflowDetail);
                                                    match self.section{
                                                        Section::General=>self.general_editor(fields),
                                                        Section::Provisional=>self.provisional_editor(fields),
                                                        Section::Greeting=>self.greeting_editor(fields),
                                                    }
                                                });
                                        });
                                    #[cfg(test)]
                                    crate::ui_test_support::record("message fields viewport",fields_rect);
                                    #[cfg(not(test))]
                                    let _=fields_rect;
                                    crate::ui_primitives::section_divider(panel);
                                    crate::ui_layout::fixed_row(panel,egui::vec2(width,theme::INPUT_HEIGHT),
                                        Layout::right_to_left(Align::Center),|right|{
                                            let action=crate::button::action(right,
                                                "변경사항 저장",
                                                ButtonRole::Primary,self.writable()&&!self.busy()
                                                    &&self.dirty());
                                            #[cfg(test)]
                                            crate::ui_test_support::record("message save button",action.rect);
                                            save=action.clicked();
                                        });
                                });
                            #[cfg(test)]
                            crate::ui_test_support::record("message editor pane",pane_rect);
                            #[cfg(not(test))]
                            let _=pane_rect;
                        });
                    });
                });
        });
        if save{self.start_save(Arc::clone(&gateway),ui.ctx().clone());}
        if let Some(destination)=target{
            let same=match &destination{
                Destination::Subtab(tab)=>self.section==*tab,
                Destination::Template(index)=>self.selected==*index,
                Destination::Product(id)=>self.selected_product==*id,
                Destination::Greeting(id)=>self.selected_channel==*id,
                _=>false
            };
            if !same{self.request(destination);}
        }
        });
    }
    pub fn show_confirmation(
        &mut self,ctx:&Context,area:egui::Rect,gateway:Arc<dyn BandoGateway>
    ){
        let Some(destination)=self.pending.clone()else{return;};
        crate::popup::modal_backdrop(ctx,"message-editor-leave-backdrop",false);
        let decision=crate::popup::show_save_confirmation(
            ctx,area,"message-editor-leave","저장하지 않은 변경사항",
            "자동 메시지 편집 변경사항을 저장할까요?","저장하고 이동",!self.busy(),self.writable()&&!self.busy()
        );
        let cancel=decision==crate::popup::ChangeDecision::Cancel;
        let discard=decision==crate::popup::ChangeDecision::Discard;
        let save=decision==crate::popup::ChangeDecision::Save;
        if cancel{self.pending=None;}
        else if discard{
            self.discard_active();
            self.apply_destination(destination);
        }else if save{
            self.pending=None;
            self.after_save=Some(destination);
            self.start_save(gateway,ctx.clone());
        }
    }
}

#[cfg(test)]
pub(crate) fn verify_message_editor_perimeters(){
    use egui::{Event,Modifiers,PointerButton,Rect};
    use crate::ui_test_support::{test_context,TRACE,assert_single_input_perimeter,assert_rect_geometry};
    for scale in [1.0,1.25,1.5,2.0]{
        for protected in [false,true]{
            let ctx=test_context();ctx.set_pixels_per_point(scale);
            let def=*TEMPLATES.iter().find(|def|def.id=="modelMissing").expect("protected fixture");
            let mut body=if protected{"{상품명}한글".to_owned()}else{"검증 안내문".to_owned()};
            let original=body.clone();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(800.0,400.0));
            let mut draw=|events:Vec<Event>,enabled:bool|{
                TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                let time=ctx.input(|input|input.time)+0.1;
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        if protected{edit_template_blocks(ui,def,&mut body,enabled,650.0);}
                        else{edit_plain_message(ui,&mut body,enabled,650.0,"hl-plain",None);}
                    });
                });
                let trace=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                let outer=trace.iter().find(|(role,_)|*role=="message template editor").expect("actual message editor").1;
                let point=if protected{trace.iter().filter(|(role,_)|*role=="message template text segment").last().expect("editable text segment").1.center()}
                    else{outer.min+egui::vec2(24.0,24.0)};
                (outer,point,output)
            };
            let _=draw(vec![],true);
            let normal=draw(vec![],true);
            let resting=egui::Stroke::new(1.0,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).border);
            let focus=egui::Stroke::new(2.0,theme::border_ink(theme::BorderRole::Focus));
            let check=|frame:&(Rect,egui::Pos2,egui::FullOutput),stroke|{
                assert_rect_geometry("message outer footprint",frame.0,normal.0,0.5);
                assert_eq!(assert_single_input_perimeter(&frame.2,normal.0,screen,screen,Some(stroke)),
                    egui::CornerRadius::same(theme::CONTROL_RADIUS));
            };
            check(&normal,resting);
            let p=normal.1;
            let press=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            let hovered=draw(vec![Event::PointerMoved(p)],true);check(&hovered,resting);
            draw(vec![press(p,true)],true);draw(vec![press(p,false)],true);
            let focused=draw(vec![],true);
            assert!(ctx.wants_keyboard_input(),"message native focus not exercised");
            check(&focused,focus);
            ctx.memory_mut(|memory|{if let Some(id)=memory.focused(){memory.surrender_focus(id);}});
            let blurred=draw(vec![Event::PointerGone],true);check(&blurred,resting);
            let disabled=draw(vec![],false);check(&disabled,resting);
            drop(draw);assert_eq!(body,original);
        }
    }
}

#[cfg(test)]
impl AutomaticMessageManager {
    pub(crate) fn geometry_fixture(gateway:Arc<dyn BandoGateway>,ctx:egui::Context,tab:usize,loaded:bool)->Self{
        let mut page=Self::new(gateway,ctx);
        page.loading.reset();page.section=if tab==0{Section::General}else{Section::Provisional};if loaded{page.set_saved(serde_json::json!({"settings":{}}));page.loaded=true;}
        page
    }

    pub(crate) fn geometry_begin_read(&mut self)->Box<dyn FnOnce(Result<usize,String>)>{
        let finish=self.loading.geometry_begin_read();
        self.error=None;
        Box::new(move |answer|{
            let result=answer.map(|count|{
                let products=(0..count).map(|i|serde_json::json!({"id":format!("geometry-p-{i}"),"name":format!("검증 상품 {i}"),"active":true})).collect::<Vec<_>>();
                let notices=(0..count).map(|i|(format!("geometry-p-{i}"),Value::String("검증 안내문: 줄바꿈과 긴 문장을 포함합니다.".repeat(5))))
                    .collect::<serde_json::Map<String,Value>>();
                (serde_json::json!({"settings":{"provisionalProductNotices":notices}}),
                 serde_json::json!({"products":products}))
            });
            finish(result);
        })
    }
    pub(crate) fn geometry_read_failed(&self)->bool{self.error.is_some()}
    pub(crate) fn geometry_select_first(&mut self){self.selected_product="geometry-p-0".into();}
}

#[cfg(test)]
mod message_template_block_tests{
    use super::*;
    fn def(id:&str)->TemplateDef{*TEMPLATES.iter().find(|def|def.id==id).unwrap()}
    #[test]
    fn both_message_tabs_keep_card_and_footer_bounds_for_all_templates(){
        use crate::ui_test_support::{test_context,PopupGeometryGateway,TRACE};
        for (screen,left) in [(egui::vec2(1920.0,1080.0),380.0),
                              (egui::vec2(1366.0,768.0),320.0),
                              (egui::vec2(1280.0,720.0),380.0)]{
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(PopupGeometryGateway{writable:true});
            let mut page=AutomaticMessageManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,true);
            let work=egui::Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-6.0,screen.y-6.0));
            let mut time=0.0;
            for index in 0..=TEMPLATES.len(){
                if index==TEMPLATES.len(){
                    page.section=Section::Provisional;
                    page.products=vec![json!({"id":"synthetic-message-product","name":"검증 상품: 긴 상품 제목","active":true})];
                    page.selected_product="synthetic-message-product".into();
                    page.draft_notices.insert(page.selected_product.clone(),json!("합성 안내 문구"));
                    page.base_notices=page.draft_notices.clone();
                }else{
                    page.selected=index;
                }
                let mut samples=Vec::new();
                for _ in 0..6{
                    time+=0.1;
                    TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    let _=ctx.run(egui::RawInput{
                        screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,screen)),
                        time:Some(time),..Default::default()
                    },|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            ui.scope_builder(egui::UiBuilder::new().max_rect(work)
                                .layout(Layout::top_down(Align::Min)),|ui|{
                                ui.set_clip_rect(work);
                                ui.set_width(work.width());
                                let origin=ui.cursor().top();
                                page.show(ui,Arc::clone(&gateway),origin);
                            });
                        });
                    });
                    samples=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                }
                let cards=samples.iter().filter(|(role,_)|*role=="section card").map(|(_,r)|*r).collect::<Vec<_>>();
                assert_eq!(cards.len(),1,"template {index}, screen {screen:?}");
                let list=samples.iter().find(|(role,_)|*role=="message list pane").unwrap().1;
                let editor=samples.iter().find(|(role,_)|*role=="message editor pane").unwrap().1;
                assert!(work.expand(1.0).contains_rect(cards[0])
                    &&cards[0].contains_rect(list)&&cards[0].contains_rect(editor),
                    "panes must fit the shared workspace: {list:?} {editor:?} vs {work:?}");
                assert!(list.right()<editor.left());
                assert!((list.top()-editor.top()).abs()<=1.0);
                assert!((list.bottom()-editor.bottom()).abs()<=1.0);
                let fields=samples.iter().find(|(role,_)|*role=="message fields viewport").unwrap().1;
                let save=samples.iter().find(|(role,_)|*role=="message save button").unwrap().1;
                assert!(editor.contains_rect(fields)&&editor.contains_rect(save),
                    "editor {index}: fields/footer overflow");
                assert!((fields.right()-save.right()).abs()<=1.0,
                    "footer not aligned to content right edge: {fields:?} {save:?}");
                assert!(save.top()>=fields.bottom(),"footer overlaps scroll viewport");
                let rect_for=|role:&str|samples.iter().find(|(name,_)|*name==role)
                    .unwrap_or_else(||panic!("missing {role} for template {index}")).1;
                let header_row=rect_for("message editor header");
                let label=rect_for("message editor label");
                let input=rect_for("message template editor");
                let preview=rect_for("message editor preview");
                assert!((header_row.height()-theme::SECTION_HEADER_HEIGHT).abs()<=1.0,
                    "header consumed vertical viewport: {header_row:?}");
                assert!((header_row.top()-fields.top()).abs()<=theme::SPACE_8,
                    "header must begin at the top: {header_row:?} vs {fields:?}");
                let description=rect_for("message editor description");
                assert!(description.top()>=header_row.bottom()-1.0
                    &&description.top()-header_row.bottom()<=theme::SPACE_12,
                    "header/description gap: {header_row:?} {description:?}");
                let after_header=description.bottom();
                assert!(label.top()>=after_header-1.0
                    &&label.top()-after_header<=theme::SECTION_DIVIDER_HEIGHT+2.0*theme::SPACE_12,
                    "description/label gap: {label:?} after {after_header}");
                assert!(input.top()>=label.bottom()-1.0
                    &&input.top()-label.bottom()<=theme::SPACE_12,
                    "label/input gap: {label:?} {input:?}");
                assert!(preview.top()>=input.bottom()-1.0,
                    "preview overlaps input: {input:?} {preview:?}");
                if screen.y>=1080.0{
                    assert!(fields.expand(1.0).contains_rect(preview),
                        "normal-height preview must be visible without scrolling: {preview:?} {fields:?}");
                }
                if let Some((_,header))=samples.iter().find(|(role,_)|*role=="message header action"){
                    assert!(editor.contains_rect(*header),"header action overflow {header:?}");
                    assert!(header.right()<=fields.right()+1.0);
                }
                if let Some((_,input))=samples.iter().find(|(role,_)|*role=="message template editor"){
                    assert!(input.left()>=fields.left()-1.0&&input.right()<=fields.right()+1.0,
                        "template field exceeds viewport: {input:?} vs {fields:?}");
                }
            }
        }
    }
    #[test]
    fn title_only_choice_has_no_status_line_and_keeps_shared_compact_height(){
        let ctx=crate::ui_test_support::test_context();
        let mut rects=None;
        let output=ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(600.0,400.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let single=crate::composite_client::message_chooser_row(ui,"상세주소 부족","",true);
                let with_status=crate::composite_client::message_chooser_row(ui,"검증 상품","안내문 등록됨",false);
                rects=Some((single.rect,with_status.rect));
            });
        });
        let (single,with_status)=rects.unwrap();
        assert!((single.height()-theme::ACTION_QUIET_HEIGHT).abs()<0.5);
        assert!((with_status.height()-single.height()).abs()<0.5);
        let labels=crate::ui_test_support::painted_text_rects(&output,"상세주소 부족");
        assert_eq!(labels.len(),1);
        let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(600.0,400.0));
        let glyphs=crate::ui_test_support::painted_labels(&output,screen);
        let single_text=glyphs.iter().find(|label|label.rect==labels[0].0).expect("title-only text");
        let combined_text=glyphs.iter().find(|label|label.text.contains("    ")).expect("combined title/status text");
        assert!((single_text.baseline-single.center().y-(combined_text.baseline-with_status.center().y)).abs()<=0.5);
        assert!(single.contains_rect(single_text.ink)&&with_status.contains_rect(combined_text.ink));
        assert!(crate::ui_test_support::painted_text_rects(&output,"기본 문구").is_empty());
        assert!(crate::ui_test_support::painted_text_rects(&output,"수정됨").is_empty());
        let combined=output.shapes.iter().find_map(|paint| match &paint.shape {
            egui::Shape::Text(text) if text.galley.text()=="검증 상품    안내문 등록됨"=>Some(text),
            _=>None,
        }).expect("title and status are painted together");
        assert_eq!(combined.galley.rows.len(),1);
    }
    #[test]
    fn every_template_and_existing_unicode_body_roundtrips_losslessly(){
        for template in TEMPLATES{
            assert_eq!(TemplateBlocks::parse(*template,template.body).serialize(),template.body);
        }
        let body="한글😀 {상품명}\n{상품명} / {미등록}";
        assert_eq!(TemplateBlocks::parse(def("modelMissing"),body).serialize(),body);
    }
    #[test]
    fn protected_tokens_move_at_unicode_carets_without_losing_text_or_occurrences(){
        let template=def("paymentItem");
        let mut blocks=TemplateBlocks::parse(template,"{상품명}한😀글{수량}개:{금액}");
        assert!(blocks.move_token(0,1,2));
        assert_eq!(blocks.serialize(),"한😀{상품명}글{수량}개:{금액}");
        assert!(blocks.move_token(2,0,0));
        assert_eq!(blocks.serialize(),"{금액}한😀{상품명}글{수량}개:");
        for index in 0..blocks.tokens.len(){assert!(!blocks.remove_optional(template,index));}
        assert_eq!(preview_message(template,&blocks.serialize()),"90,000원한😀BD 709 (블랙)글3개:");
        assert_eq!(TemplateBlocks::parse(template,&blocks.serialize()),blocks);
    }
    #[test]
    fn optional_tokens_are_removable_and_reinsertable_required_ones_are_not(){
        let template=def("colorDefault");
        let mut blocks=TemplateBlocks::parse(template,"{상품명}: {색상}");
        assert!(!blocks.remove_optional(template,1));
        assert!(blocks.remove_optional(template,0));
        assert_eq!(blocks.serialize(),": {색상}");
        assert!(blocks.append_missing(template,"상품명"));
        assert!(!blocks.append_missing(template,"색상"));
        assert!(!blocks.append_missing(template,"unknown"));
        assert_eq!(blocks.serialize(),": {색상}{상품명}");
    }
    #[test]
    fn rendered_editor_keeps_required_block_during_native_cut_and_drag(){
        use egui::{Event,Modifiers,PointerButton,Pos2,Rect,Vec2};
        let ctx=crate::ui_test_support::test_context();
        let template=def("modelMissing");
        let mut body="{상품명}한글".to_owned();
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(800.0,400.0));
        let mut draw=|events:Vec<Event>|{
            crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            let time=ctx.input(|input|input.time)+0.1;
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    edit_template_blocks(ui,template,&mut body,true,650.0);
                });
            });
            crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap())
        };
        let initial=draw(vec![]);
        let first_rect=|role:&str|initial.iter().find(|(name,_)|*name==role).unwrap().1;
        let editor=first_rect("message template editor");
        let chip=first_rect("message template chip");
        let empty=first_rect("message template text segment");
        assert!(empty.width()<=theme::SPACE_8,"empty insertion caret: {empty:?}");
        assert!(chip.left()-editor.left()<=theme::SPACE_12+2.0*theme::SPACE_4+2.0,
            "leading chip must not reserve a phantom text field: {chip:?} vs {editor:?}");
        assert!(editor.contains_rect(chip));
        let token=initial.iter().find(|(name,_)|*name=="message template variable block").unwrap().1.center();
        let text=initial.iter().filter(|(name,_)|*name=="message template text segment").last().unwrap().1;
        let target=egui::pos2(text.right()-2.0,text.center().y);
        let press=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
        draw(vec![Event::PointerMoved(token)]);
        draw(vec![press(token,true)]);
        draw(vec![Event::PointerMoved(token+egui::vec2(12.0,0.0))]);
        let hover=draw(vec![Event::PointerMoved(target)]);
        let caret=hover.iter().find(|(role,_)|*role=="message insertion caret").expect("text insertion caret on hover").1;
        assert!(caret.width()<=theme::SPACE_4,"caret must not be a filled block");
        assert!(caret.left()>=text.left()-theme::SPACE_4&&caret.right()<=text.right()+theme::SPACE_4);
        let outside=draw(vec![Event::PointerMoved(egui::pos2(790.0,390.0))]);
        assert!(!outside.iter().any(|(role,_)|*role=="message insertion caret"));
        draw(vec![Event::PointerMoved(target)]);
        draw(vec![Event::PointerMoved(target)]);
        draw(vec![press(target,false)]);
        let moved=draw(vec![]);
        let text=moved.iter().find(|(name,_)|*name=="message template text segment").unwrap().1.center();
        draw(vec![Event::PointerMoved(text)]);
        draw(vec![press(text,true)]);
        draw(vec![press(text,false)]);
        let modifiers=Modifiers{ctrl:true,command:true,..Modifiers::NONE};
        draw(vec![Event::Key{key:egui::Key::A,physical_key:None,pressed:true,repeat:false,modifiers}]);
        draw(vec![Event::Cut]);
        draw(vec![]);
        drop(draw);
        assert_eq!(body,"{상품명}","native drag must move token after text; cutting text cannot remove token");
    }
}
