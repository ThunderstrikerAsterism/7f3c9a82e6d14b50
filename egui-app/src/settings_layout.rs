//! Settings composition and the shared address input/action role.
//! Business state and gateway calls stay in the consuming screens.
use crate::{theme,typography};
use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt as _};
use eframe::egui::{self,Align,Context,Layout,Ui,Vec2};

/// Width belongs to the page composition role, not the individual tab or card.
#[derive(Clone,Copy)]
pub(super) enum PageRole{Registry,Form}
pub(super) fn page_width<R>(ui:&mut Ui,role:PageRole,body:impl FnOnce(&mut Ui)->R)->R{
    ui.scope(|ui|{
        let maximum=match role{
            PageRole::Registry=>theme::SETTINGS_REGISTRY_MAX_WIDTH,
            PageRole::Form=>theme::SETTINGS_FORM_MAX_WIDTH,
        };
        let width=ui.available_width().min(maximum);
        ui.apply_shared_width(CardWidthPolicy::Bounded,width);
        body(ui)
    }).inner
}

/// A page stack inserts the common gap only when a real next card exists.
pub(super) struct CardStack<'a>{ui:&'a mut Ui,started:bool}
impl<'a> CardStack<'a>{
    pub(super) fn new(ui:&'a mut Ui)->Self{Self{ui,started:false}}
    pub(super) fn next(&mut self)->&mut Ui{
        if self.started{self.ui.add_space(theme::SETTINGS_CARD_STACK_GAP);}
        self.started=true;
        self.ui
    }
}
/// Shared frame and inner width, independent of card contents.
pub(super) fn card_surface<R>(ui:&mut Ui,body:impl FnOnce(&mut Ui)->R)->R{
    crate::card::measured_management_section_card(ui,|card|{
        let width=card.available_width();
        card.apply_shared_width(CardWidthPolicy::FillAvailable,width);
        body(card)
    }).inner
}

/// Last card action, after draft changes, using the card's existing inset.
pub(super) fn card_save_footer(card:&mut Ui,enabled:bool)->bool{
    // Existing settings card bodies use either explicit 0pt or native 8pt
    // vertical spacing. Add the semantic gap only when it is not present.
    if card.cursor().top()-card.min_rect().bottom()<0.5{card.add_space(theme::SETTINGS_FOOTER_GAP);}
    let width=card.available_width();
    let height=crate::button::action_style(theme::ButtonRole::Primary,enabled,false).0;
    let (_,clicked)=crate::ui_layout::fixed_row(card,Vec2::new(width,height),
        Layout::right_to_left(Align::Center),|actions|{
            let response=crate::button::action(actions,"설정 저장",theme::ButtonRole::Primary,enabled);
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("settings card save",response.rect,actions.clip_rect(),None);
            response.clicked()
        });
    clicked
}

/// Single heading geometry for plain and actionable settings cards.
pub(super) fn card_header(form:&mut Ui,title:&str,count:Option<usize>,add:Option<(&str,bool)>)->bool{
    crate::popup::modal_form_row_spacing(form);
    let width=form.available_width();
    let (rect,added)=crate::ui_layout::fixed_row(form,Vec2::new(width,theme::ACTION_STANDARD_HEIGHT),
        Layout::right_to_left(Align::Center),|header|{
            let added=add.is_some_and(|(label,enabled)|{
                let response=crate::button::action(header,label,theme::ButtonRole::Standard,enabled);
                #[cfg(test)]
                crate::ui_test_support::record_component_geometry("settings card header action",response.rect,header.clip_rect(),None);
                response.clicked()
            });
            header.with_layout(Layout::left_to_right(Align::Center),|heading|{
                crate::settings_help::card_heading(heading,title,count);
            });
            added
        });
    // Mirror the frame inset below the centered header row. The cursor
    // already includes the form's row spacing; the body keeps its usual gap.
    let frame_inset=theme::SECTION_PADDING+theme::FRAME_STROKE_WIDTH;
    let top_gap=(rect.bottom()+frame_inset-form.cursor().top()).max(0.0);
    let (_strip,_rule)=crate::ui_primitives::section_divider_with_top_gap(form,top_gap);
    #[cfg(test)]
    {
        crate::ui_test_support::record_component_geometry("settings card header",rect,form.clip_rect(),None);
        crate::ui_test_support::record_component_geometry("settings card header rule",_rule,form.clip_rect(),None);
    }
    added
}

/// Modal rows must consume the owner grid. Non-modal pages retain their
/// existing wide field role.
#[derive(Clone,Copy)]
pub(crate) enum FieldRow{Editor,WidePage}
impl FieldRow{
    pub(super) fn render<'a,R>(self,ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,minimum_control_width:f32,control:impl FnOnce(&mut Ui)->R)->R{
        match self{
            Self::Editor=>crate::popup::modal_grid_row(ui,label,control),
            Self::WidePage=>crate::popup::measured_labeled_row(ui,label,minimum_control_width,control),
        }
    }
}

fn directory_field_width(ui:&Ui)->f32{
    ui.available_width().min(theme::SETTINGS_ACCOUNT_PICKER_MAX_WIDTH)
}

/// Text roles own the native control, hint and existing width policy.
#[derive(Clone,Copy)]
pub(crate) enum FormTextRole{Full,Identity,Date,Operator,ContactText,FullPhone,SubBusinessNumber,ClientName}
pub(crate) fn form_text_controls<'a>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,row:FieldRow,role:FormTextRole,value:&mut String,required:bool)->egui::Response{
    row.render(ui,label,60.0,|line|{
        let preferred=match role{
            FormTextRole::Full|FormTextRole::FullPhone=>f32::INFINITY,
            FormTextRole::Identity|FormTextRole::Date|FormTextRole::SubBusinessNumber=>theme::SETTINGS_BUSINESS_IDENTITY_FIELD_WIDTH,
            FormTextRole::ClientName=>theme::SETTINGS_CLIENT_NAME_FIELD_WIDTH,
            FormTextRole::Operator=>theme::SETTINGS_OPERATOR_FIELD_WIDTH,
            FormTextRole::ContactText=>theme::RECIPIENT_MOBILE_INPUT_WIDTH,
        };
        let width=preferred.min(line.available_width());
        match role{
            FormTextRole::Date=>crate::input::fixed_hyphen_field(line,value,width,crate::input::FixedHyphenPattern::CalendarDate,required),
            FormTextRole::FullPhone=>crate::input::phone_field(line,value,width,None),
            FormTextRole::SubBusinessNumber=>crate::input::flexible_text_field_with_required(line,value,width,"해당 시 입력",required),
            _=>crate::input::flexible_text_field_with_required(line,value,width,"",required),
        }
    })
}

#[derive(Clone,Copy)]
pub(crate) enum FormSelectionRole{Full,Directory}
/// Consumers supply option data, never a replacement renderer.
pub(crate) fn form_selection_controls<'a,'label>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'label>>,row:FieldRow,role:FormSelectionRole,
    caption:impl Into<crate::dropdown::DropdownCaption<'a>>,selected:&mut String,
    options:impl IntoIterator<Item=(String,String)>)->bool{
    row.render(ui,label,60.0,|line|{
        let width=match role{
            FormSelectionRole::Full=>line.available_width(),
            FormSelectionRole::Directory=>directory_field_width(line),
        };
        let mut chosen=false;
        crate::dropdown::management_dropdown(line,caption,width,true,|menu|{
            for (id,label) in options{
                chosen|=crate::dropdown::management_dropdown_option(menu,selected,id,&label).clicked();
            }
        });
        chosen
    })
}

pub(super) fn form_money_sentence_controls<'a>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,
    value:&mut String,suffix:egui::RichText)->egui::Response{
    let label=label.into();
    ui.horizontal_wrapped(|line|{
        let width=typography::field_label_galley(line,label.caption()).size().x
            +if label.has_required_gutter(){theme::SPACE_12}else{0.0};
        crate::ui_primitives::form_field_label_sized(line,label,width);
        let response=crate::input::money_field_with_unit(line,value,true,"원",6.0);
        line.label(suffix);
        response
    }).inner
}
pub(super) fn readonly_row(ui:&mut Ui,label:&str,value:&str){
    crate::popup::modal_grid_row(ui,label,|line|{
        let text=if value.is_empty(){typography::caption("미확인")}else{typography::body(value)};
        line.add(crate::ui_primitives::truncated_label(text));
    });
}

#[derive(Clone,Copy)]
enum InputAction{AddressSearch,BusinessLookup,Manage}
impl InputAction{
    fn caption(self)->&'static str{
        match self{Self::AddressSearch=>"주소 검색",Self::BusinessLookup=>"조회",Self::Manage=>"관리"}
    }
    fn button_width(self,ui:&Ui)->f32{
        self.button_width_at(ui.ctx(),ui.style())
    }
    fn button_width_at(self,ctx:&Context,style:&egui::Style)->f32{
        crate::button::registry_action_width_at(ctx,style,self.caption(),
            theme::ButtonRole::Standard,theme::SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH)
    }
    fn enabled(self)->bool{
        match self{Self::AddressSearch=>cfg!(windows),Self::BusinessLookup|Self::Manage=>true}
    }
}

// Single-line settings status uses metadata text, not a 42pt registry row.
// Reserve the same slot even when no message is displayed.
const FORM_STATUS_LINE_HEIGHT:f32=theme::SPACE_24;
const ADDRESS_INPUT_MIN_WIDTH:f32=60.0;
const TRANSFER_CHOICE_MIN_PANE_WIDTH:f32=214.0;

/// Shared measured input/action composition with narrow-width fallback.
fn input_action_controls<'a>(
    ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,row:FieldRow,preferred_input:f32,action:InputAction,
    input:impl FnOnce(&mut Ui,f32)->egui::Response,
)->(egui::Response,egui::Response){
    let button_width=action.button_width(ui);
    row.render(ui,label,button_width,|line|{
        let stacked=input_action_is_stacked(line.available_width(),button_width);
        let draw=|slot:&mut Ui,stacked:bool|{
            let available=slot.available_width();
            let input_width=if stacked{available}else{available-button_width-theme::SPACE_8};
            let field=input(slot,preferred_input.min(input_width.max(1.0)));
            let button=crate::button::action_with_min_width(slot,action.caption(),
                theme::ButtonRole::Standard,action.enabled(),button_width);
            (field,button)
        };
        if stacked{
            line.with_layout(Layout::top_down(Align::Min),|column|draw(column,true)).inner
        }else{draw(line,false)}
    })
}

/// Registry selector with the existing measured adjacent management action.
pub(super) fn managed_directory_controls<'a>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,caption:&str,selected:&mut String,
    options:impl IntoIterator<Item=(String,String)>)->bool{
    input_action_controls(ui,label,FieldRow::Editor,theme::SETTINGS_ACCOUNT_PICKER_MAX_WIDTH,InputAction::Manage,|slot,width|{
        crate::dropdown::management_dropdown(slot,caption,width,true,|menu|{
            for (id,label) in options{crate::dropdown::management_dropdown_option(menu,selected,id,&label);}
        })
    }).1.clicked()
}
/// One sentence layout owns the common height, text baseline and spacing.
pub(super) fn selection_sentence<'a,R>(ui:&mut Ui,prefix:impl Into<crate::dropdown::SentencePrefix<'a>>,suffix:&str,picker:impl FnOnce(&mut Ui)->R)->R{
    ui.horizontal_wrapped(|line|{
        line.set_row_height(theme::ACTION_STANDARD_HEIGHT.max(line.spacing().interact_size.y));
        inline_selection_sentence(line,prefix.into(),suffix,picker)
    }).inner
}

fn inline_selection_sentence<R>(line:&mut Ui,prefix:crate::dropdown::SentencePrefix<'_>,suffix:&str,picker:impl FnOnce(&mut Ui)->R)->R{
    if !prefix.text().is_empty(){crate::dropdown::management_sentence_text(line,prefix);}
    let result=picker(line);
    if !suffix.is_empty(){crate::dropdown::management_sentence_text(line,suffix);}
    result
}

pub(super) fn address_search_controls(
    ui:&mut Ui,label:&str,row:FieldRow,value:&mut dyn egui::TextBuffer,required:bool,
)->(bool,bool){
    let (field,button)=input_action_controls(ui,label,row,f32::INFINITY,InputAction::AddressSearch,
        |slot,width|crate::input::flexible_text_field_with_required(slot,value,width,"",required));
    (field.changed(),button.clicked())
}

pub(crate) fn address_detail(ui:&mut Ui,row:FieldRow,data:&mut serde_json::Value,parts:Option<&mut crate::address_search_popup::AddressParts>){
    let mut empty=String::new();
    let enabled=parts.is_some();
    let mut parts=parts;
    let value=parts.as_deref_mut().map(|p|&mut p.detail).unwrap_or(&mut empty);
    let changed=ui.add_enabled_ui(enabled,|ui|
        form_text_controls(ui,"상세주소",row,FormTextRole::Full,value,false)).inner.changed();
    if changed{if let Some(p)=parts{p.apply_detail(data);}}
}

/// An immutable TextBuffer still allows selection and copying.
pub(crate) fn address_value<'a>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,row:FieldRow,mut value:&str){
    row.render(ui,label,60.0,|line|{
        let width=line.available_width();
        crate::input::flexible_text_field(line,&mut value,width,"")
    });
}

/// Postal-code search owns its shorter input budget; it is not a full address.
pub(super) fn postcode_search_controls(ui:&mut Ui,row:FieldRow,value:&mut dyn egui::TextBuffer)->(bool,bool){
    let (field,button)=input_action_controls(ui,"우편번호",row,theme::SETTINGS_SENDER_POSTCODE_WIDTH,
        InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field(slot,value,width,""));
    (field.changed(),button.clicked())
}

pub(super) fn business_lookup_controls(
    ui:&mut Ui,number:&mut String,editable:bool,required:bool,
)->egui::Response{
    input_action_controls(ui,"사업자등록번호",FieldRow::Editor,theme::SETTINGS_BUSINESS_IDENTITY_FIELD_WIDTH,
        InputAction::BusinessLookup,|line,width|{
            line.add_enabled_ui(editable,|line|
                crate::input::fixed_hyphen_field(line,number,width,crate::input::FixedHyphenPattern::BusinessNumber,required)).inner
        }).1
}

// Present the common options in reading order without changing the order
// stored in existing policies or used to pick an implicit non-parcel method.
const FULFILLMENT_DISPLAY_ORDER:[usize;5]=[0,3,2,1,4];

pub(super) fn fulfillment_display_selection(selected:[bool;5])->impl Iterator<Item=(&'static str,bool)>{
    fulfillment_display_labels().into_iter().zip(FULFILLMENT_DISPLAY_ORDER.map(|index|selected[index]))
}

fn fulfillment_display_labels()->[&'static str;5]{
    FULFILLMENT_DISPLAY_ORDER.map(|index|bando_data_access::DISPATCH_FULFILLMENT_METHODS[index].1)
}

/// Capability choices share the existing modal label, responsive pair and
/// checkbox owners. A narrow viewport falls back to one column.
pub(super) fn fulfillment_choices<'a>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,selected:&mut [bool;5]){
    let labels=fulfillment_display_labels();
    let mut display_selected=FULFILLMENT_DISPLAY_ORDER.map(|index|selected[index]);
    crate::popup::modal_grid_row(ui,label,|line|{
        crate::checkbox::compact_choice_group(line,"dispatch-fulfillment",&mut display_selected,&labels,true);
    });
    for (index,checked) in FULFILLMENT_DISPLAY_ORDER.into_iter().zip(display_selected){
        selected[index]=checked;
    }
}

// Both directory and channel editors render the same five native choices.
fn fulfillment_choice_height(ctx:&Context,value_width:f32)->f32{
    let labels=fulfillment_display_labels();
    crate::checkbox::compact_choice_layout(ctx,&ctx.style(),value_width,&labels).2
        .max(theme::INPUT_HEIGHT)
}

/// The dispatch form has a finite maximum: three field rows, all five
/// fulfillment choices, all three management commands in edit mode, and
/// one reserved status row. Values, validation, and permissions cannot
/// shrink or grow the window. Narrow widths include the responsive fallback
/// before the window height is chosen.
pub(super) fn dispatch_editor_body_height(ctx:&Context,area:egui::Rect,width:f32,editing:bool)->f32{
    crate::popup::maximum_fixed_form_body_height(area,width,FORM_STATUS_LINE_HEIGHT,|body_width|{
        let (value_width,address_width,_)=measured_editor_value_widths(ctx,body_width,"dispatch-editor-body");
        let checkbox_height=fulfillment_choice_height(ctx,value_width);
        let address_height=theme::INPUT_HEIGHT+input_action_extra_height(value_width,address_width);
        [
            (6,4.0*theme::INPUT_HEIGHT+address_height+checkbox_height),
            if editing{(3,3.0*theme::INPUT_HEIGHT)}else{(0,0.0)},
        ]
    })
}

/// Reserve the maximum branch from the same measured value/action widths.
fn input_action_extra_height(value_width:f32,button_width:f32)->f32{
    if input_action_is_stacked(value_width,button_width){
        // The native Standard button inherits the form row's 36pt
        // interaction minimum even though its role minimum is 34pt.
        theme::ACTION_STANDARD_HEIGHT.max(theme::INPUT_HEIGHT)+theme::SPACING
    }else{0.0}
}
fn field_rows(count:usize)->(usize,f32){(count,count as f32*theme::INPUT_HEIGHT)}
fn detail_rows(editing:bool,count:usize)->(usize,f32){
    field_rows(if editing{count}else{0})
}

pub(super) fn business_editor_body_height(ctx:&Context,area:egui::Rect,width:f32,editing:bool)->f32{
    crate::popup::maximum_fixed_form_body_height(area,width,FORM_STATUS_LINE_HEIGHT,|body_width|{
        let (value_width,address_width,lookup_width)=measured_editor_value_widths(ctx,body_width,"business-editor-body");
        let lookup_extra=input_action_extra_height(value_width,lookup_width);
        let address_extra=input_action_extra_height(value_width,address_width);
        [
            (9,9.0*theme::INPUT_HEIGHT+lookup_extra),
            // Email, subsidiary number, optional heading, address, industry,
            // category; reserve the fully expanded branch plus its lookup.
            (7,7.0*theme::INPUT_HEIGHT+address_extra),
            field_rows(2), // account and potentially visible legacy catalog
            detail_rows(editing,2),
        ]
    })
}

pub(super) const CHANNEL_LOCATION_ROWS:usize=5;
pub(super) const CHANNEL_LOCATION_HEADINGS:[&str;3]=["사용","출고지","상품 인계 방식"];
// The list reserves the native scrollbar gutter; captions keep measured minima.
pub(super) fn channel_location_columns(ui:&Ui)->crate::table::RegistryColumns<3>{
    let viewport=ui.available_rect_before_wrap().intersect(ui.clip_rect()).width();
    let rail=crate::scrollbar::management_table_scroll_style().allocated_width();
    let budget=viewport-rail-2.0*theme::SPACE_8;
    let mut base=CHANNEL_LOCATION_HEADINGS.map(|text|typography::management_table_header_galley(ui,text).size().x.ceil()+theme::SPACE_12);
    let surplus=(budget-base.iter().sum::<f32>()).max(0.0);
    base[1]+=surplus*0.40;
    base[2]+=surplus*0.60;
    crate::table::RegistryColumns::balanced_text(base,2).left_text_headings()
}
const CHANNEL_LOCATION_LIST_HEIGHT:f32=CHANNEL_LOCATION_ROWS as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT
    +theme::MANAGEMENT_TABLE_HEADER_HEIGHT+theme::SPACE_12;

pub(super) fn channel_editor_body_height(ctx:&Context,area:egui::Rect,width:f32,editing:bool,current:bool)->f32{
    let budget=|tab:usize|crate::popup::maximum_fixed_form_body_height(area,width,
        FORM_STATUS_LINE_HEIGHT+if current{crate::button::management_tabs_height()+crate::popup::MODAL_NAVIGATION_TAB_BODY_GAP}else{0.0},|body_width|{
        let (value_width,_,_)=measured_editor_value_widths(ctx,body_width,"channel-editor-body");
        let manage_width=InputAction::Manage.button_width_at(ctx,&ctx.style());
        let managed=(2,2.0*(theme::INPUT_HEIGHT+input_action_extra_height(value_width,manage_width)));
        let narrow=body_width<450.0;
        match tab{
            0 if editing=>[field_rows(if narrow{15}else{11}),field_rows(4),detail_rows(editing,3),(0,0.0)],
            0=>[field_rows(if narrow{14}else{6}),field_rows(1),detail_rows(editing,2),(0,0.0)],
            1=>[(1,CHANNEL_LOCATION_LIST_HEIGHT),managed,field_rows(2),(0,0.0)],
            2=>[field_rows(2),(7,7.0*theme::INPUT_HEIGHT+2.0*theme::SPACE_8+4.0*theme::SPACE_12),(0,0.0),(0,0.0)],
            3=>[field_rows(3),(0,0.0),(0,0.0),(0,0.0)],
            _=>[field_rows(3),field_rows(4),managed,detail_rows(editing,2)],
        }
    });
    if current{budget(0).max(budget(1)).max(budget(2)).max(budget(3))}else{budget(4)}
}

// Shared maximum layout of the seven sender fields in edit and transfer.
fn sender_field_sections(ctx:&Context,body_width:f32,preferred:f32)->[(usize,f32);3]{
    let (minimum,address_width,_)=editor_control_widths(ctx,&ctx.style());
    let (_,value_width)=crate::popup::measured_form_grid_geometry(body_width,minimum,preferred);
    [field_rows(2),(3,3.0*theme::INPUT_HEIGHT+input_action_extra_height(value_width,address_width)),field_rows(2)]
}
pub(super) fn sender_editor_body_height(ctx:&Context,area:egui::Rect,width:f32,editing:bool)->f32{
    crate::popup::maximum_fixed_form_body_height(area,width,FORM_STATUS_LINE_HEIGHT,|body_width|{
        let [identity,address,contact]=sender_field_sections(ctx,body_width,editor_label_width(ctx,"sender-editor-body"));
        [identity,address,contact,
            detail_rows(editing,3)]
    })
}

/// Both the grid owner and command renderer reserve the same native caption floor.
fn detail_action_min(ui:&Ui)->f32{
    detail_action_min_at(ui.ctx(),ui.style())
}
fn detail_action_min_at(ctx:&Context,style:&egui::Style)->f32{
    [
        ("연결 정보 이전",theme::ButtonRole::Standard),
        ("일시 중지",theme::ButtonRole::Standard),
        ("사용 재개",theme::ButtonRole::Standard),
        ("삭제",theme::ButtonRole::Danger),
    ].into_iter().map(|(caption,role)|crate::button::registry_action_width_at(ctx,style,caption,role,0.0))
        .fold(0.0,f32::max)
}
fn editor_control_min(ui:&Ui)->f32{
    editor_control_widths(ui.ctx(),ui.style()).0
}

/// One measurement of each caption for a layout budget; keep the two
/// action widths for the corresponding responsive branches.
fn editor_control_widths(ctx:&Context,style:&egui::Style)->(f32,f32,f32){
    let address=InputAction::AddressSearch.button_width_at(ctx,style);
    let lookup=InputAction::BusinessLookup.button_width_at(ctx,style);
    let minimum=detail_action_min_at(ctx,style).max(address).max(lookup);
    (minimum,address,lookup)
}
fn input_action_is_stacked(value_width:f32,button_width:f32)->bool{
    value_width<ADDRESS_INPUT_MIN_WIDTH+theme::SPACE_8+button_width
}

/// Closed detail commands; the caller supplies permission reasons only.
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum DetailAction{Transfer,Toggle,Delete}
pub(crate) fn detail_actions(ui:&mut Ui,active:bool,transfer_reason:Option<Option<&str>>,
    toggle_reason:Option<&str>,delete_reason:Option<&str>)->Option<DetailAction>{
    // Measure both state captions so pausing or resuming cannot shift any
    // label or button. All commands share the same preferred width and floor.
    let action_min=detail_action_min(ui);
    let mut selected=None;
    for (action,label,caption,role,reason) in [
        (DetailAction::Transfer,"업무 연결","연결 정보 이전",theme::ButtonRole::Standard,transfer_reason.flatten()),
        (DetailAction::Toggle,"운영 관리",if active{"일시 중지"}else{"사용 재개"},theme::ButtonRole::Standard,toggle_reason),
        (DetailAction::Delete,"등록 관리","삭제",theme::ButtonRole::Danger,delete_reason),
    ]{
        if action==DetailAction::Transfer&&transfer_reason.is_none(){continue;}
        let response=crate::popup::modal_grid_row(ui,label,|line|{
            let width=line.available_width().min(theme::SETTINGS_DETAIL_ACTION_WIDTH).max(action_min);
            crate::button::action_with_min_width(line,caption,role,reason.is_none(),width)
        });
        if response.clicked(){selected=Some(action);}
        else if let Some(reason)=reason{let _=response.on_disabled_hover_text(reason);}
    }
    selected
}

fn editor_form_labels(id:&str)->&'static [&'static str]{
    let labels:&[&str]=match id{
        "dispatch-editor-body"=>&["입출고지 명칭","기본주소","상세주소","출고 처리 방식","기본 송하인","상품 인계 방식"],
        "business-editor-body"=>&["사업자등록번호","상호명","대표자","개업일자","사업자 유형",
            "사업자 분류","사업자 상태","과세 유형","등록정보 확인","이메일","종사업장번호",
            "사업장 주소","상세주소","업태","종목","기본 입금 계좌","기존 상품군"],
        "channel-editor-body"=>&["판매 경로 명칭","연결 사업자","거래 유형","플랫폼",
            "기타 플랫폼","접수창 표시","적용 가격표","입금 계좌","기본 추천 입금 계좌",
            "택배 무료배송 정책","기존 금액별 운임 정책","업무 정책"],
        "sender-editor-body"=>&["송하인 이름","관리용 별칭","우편번호","기본주소","상세주소","전화번호","휴대폰 번호"],
        "amount-tariff-body"=>&["정책명","무료배송 기준","기본 배송비"],
        _=>unreachable!("unregistered editor label set: {id}"),
    };
    labels
}
fn editor_label_width(ctx:&Context,id:&str)->f32{
    crate::popup::measured_form_label_width(ctx,editor_form_labels(id).iter().copied()
        .chain(["운영 관리","등록 관리","업무 연결"]),true)
}

fn measured_editor_value_widths(ctx:&Context,body_width:f32,id:&str)->(f32,f32,f32){
    let (minimum,address,lookup)=editor_control_widths(ctx,&ctx.style());
    let (_,value)=crate::popup::measured_form_grid_geometry(body_width,minimum,editor_label_width(ctx,id));
    (value,address,lookup)
}

/// Only the section stack is available to the editor callback. Validation
/// returns borrowed status data, not another raw layout callback.
pub(crate) fn editor_sections<'a,S>(
    workspace:&mut crate::popup::ModalEditorWorkspace<'_>,id:&str,height:f32,
    enabled:bool,status_enabled:bool,state:&'a mut S,
    draw:impl FnOnce(&mut crate::popup::ModalSectionStack<'_>,&'a mut S)->(Option<&'a str>,egui::Color32),
){
    workspace.fixed_form_region(id,height,|body|{
        let content_width=body.available_width();
        let (status,ink)=body.add_enabled_ui(enabled,|form|{
            let minimum=editor_control_min(form);
            let preferred=editor_label_width(form.ctx(),id);
            crate::popup::measured_form_grid(form,preferred,minimum,|form|
                crate::popup::modal_section_stack(form,|sections|draw(sections,state)))
        }).inner;
        let paint_status=|slot:&mut Ui|{
            let _rect=crate::ui_layout::fixed_status_slot(slot,content_width,FORM_STATUS_LINE_HEIGHT,status,status,ink);
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("settings editor status",_rect,slot.clip_rect(),None);
        };
        if !status_enabled{body.add_enabled_ui(false,paint_status);}
        else{paint_status(body);}
    });
}

#[derive(Clone,Copy)]
pub(super) enum TransferRole{Account,Dispatch,Sender}
impl TransferRole{
    fn dialog(self)->(&'static str,&'static str,&'static str,&'static str,&'static str){
        match self{
            Self::Account=>("계좌 이전","account-transfer-backdrop","account-transfer","account-transfer-body","이전 적용"),
            Self::Dispatch=>("입출고지 이전","dispatch-transfer-backdrop","dispatch-transfer","dispatch-transfer-body","이전 적용"),
            Self::Sender=>("송하인 이전","sender-transfer-backdrop","sender-transfer","sender-transfer-body","이전 적용"),
        }
    }
    fn mode_labels(self)->Option<[&'static str;2]>{
        match self{
            Self::Account=>Some(["등록된 계좌 선택","신규 계좌 등록"]),
            Self::Sender=>Some(["등록된 송하인 선택","신규 송하인 등록"]),
            Self::Dispatch=>None,
        }
    }
    fn sections(self)->(&'static str,&'static str,&'static str,&'static str,&'static str){
        match self{
            Self::Account=>("선택한 기존 계좌","다음 연결 정보를 이전합니다.","account-transfer-selection-total","기존 입금 안내 및 과거 거래 기록은 변경되지 않습니다.","변경할 계좌"),
            Self::Dispatch=>("선택한 기존 입출고지","다음 연결 정보를 이전합니다.","dispatch-transfer-selection-total","기존 주문, 출력 및 과거 업무 기록은 유지됩니다.","변경할 입출고지"),
            Self::Sender=>("선택한 기존 송하인","다음 연결 정보를 이전합니다.","sender-transfer-selection-total","변경 내용을 확인한 후 설정을 저장하세요.","변경할 송하인"),
        }
    }
}

// The three transfer roles share chrome, not a common arbitrary height.
// Reserve the maximum target branch (including duplicate selection and
// status), independently of the currently selected registration tab.
fn transfer_label_width(ctx:&Context,role:TransferRole)->f32{
    let labels:&[&str]=match role{
        TransferRole::Account=>&["등록된 계좌","은행명","계좌번호","예금주"],
        TransferRole::Dispatch=>&["입출고지"],
        TransferRole::Sender=>&["등록된 송하인"],
    };
    let extra=if matches!(role,TransferRole::Sender){editor_form_labels("sender-editor-body")}else{&[]};
    crate::popup::measured_form_label_width(ctx,labels.iter().chain(extra).copied(),true)
}

fn transfer_body_height(ctx:&Context,area:egui::Rect,width:f32,role:TransferRole)->f32{
    let error_height=if matches!(role,TransferRole::Sender){theme::MANAGEMENT_COMPACT_ROW_HEIGHT}else{FORM_STATUS_LINE_HEIGHT};
    crate::popup::maximum_fixed_form_body_height(area,width,error_height,|body_width|{
        let field=theme::INPUT_HEIGHT;
        let gap=theme::SPACING;
        let status=theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
        let tabs=transfer_mode_tabs_height(ctx,body_width,role);
        // The framed three-option group uses two columns only when both
        // panes keep their approved minimum width. Five options are vertical.
        let choice_rows=if matches!(role,TransferRole::Dispatch){5}
            else if crate::ui_layout::geometry::pair_fits(body_width-2.0*theme::SPACE_12,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24){2}else{3};
        let choice_height=field+choice_rows as f32*field+2.0*theme::SPACE_12+status;
        let (target,[identity,address,contact])=match role{
            TransferRole::Dispatch=>(field_rows(1),[(0,0.0);3]),
            TransferRole::Account=>((6,tabs+4.0*field+status),[(0,0.0);3]),
            // Reserve the largest branch: mode tabs followed by the same
            // three peer sections as the sender editor. Status is reserved
            // outside the stack, not as a nested or phantom section.
            TransferRole::Sender=>((1,tabs),sender_field_sections(ctx,body_width,transfer_label_width(ctx,role))),
        };
        [(1,2.0*field+gap),(3,choice_height),target,identity,address,contact]
    })
}

fn transfer_mode_tabs_height(ctx:&Context,width:f32,role:TransferRole)->f32{
    role.mode_labels().map_or(0.0,|labels|
        crate::button::management_pair_tabs_height_at(ctx,&ctx.style(),width,labels))
}

pub(super) fn transfer_mode_tabs(ui:&mut Ui,role:TransferRole,new_mode:bool)->Option<usize>{
    let [existing,new]=role.mode_labels().expect("transfer role has registration modes");
    crate::button::management_subtabs(ui,&[(existing,!new_mode,true),(new,new_mode,true)])
}

pub(super) fn transfer_dialog<R>(ctx:&Context,area:egui::Rect,role:TransferRole,busy:bool,
    render:impl FnOnce(&mut Ui)->Option<R>,
)->(bool,Option<R>){
    let width=crate::popup::modal_bounded_content_width(area.width(),560.0);
    let height=transfer_body_height(ctx,area,width,role);
    let mut cancel=false;
    let mut apply=None;
    let (title,backdrop,window,body,apply_label)=role.dialog();
    crate::popup::modal_backdrop(ctx,backdrop,false);
    let close=crate::popup::fixed_form_editor_window(ctx,title,window,area,width,height,!busy,|workspace|{
                apply=workspace.fixed_form_region(body,height,|form|{
                    let minimum=editor_control_min(form);
                    crate::popup::measured_form_grid(form,transfer_label_width(ctx,role),minimum,render)
                });
                workspace.footer(|left|{
                    if crate::button::action(left,"취소",theme::ButtonRole::Standard,!busy).clicked(){cancel=true;}
                },|right|{
                    if !crate::button::action(right,apply_label,theme::ButtonRole::Primary,!busy&&apply.is_some()).clicked(){apply=None;}
                });
            });
    cancel|=close;
    (cancel,apply)
}

pub(super) fn transfer_form<R>(body:&mut Ui,enabled:bool,
    draw:impl FnOnce(&mut crate::popup::ModalSectionStack<'_>)->R
)->R{
    body.add_enabled_ui(enabled,|form|crate::popup::modal_section_stack(form,draw)).inner
}

pub(super) fn transfer_summary(form:&mut crate::popup::ModalSectionStack<'_>,role:TransferRole,identity:&str,number:&str){
    form.section(role.sections().0,|content|{
        let width=content.available_width();
        crate::ui_layout::fixed_row(content,Vec2::new(width,2.0*theme::INPUT_HEIGHT+theme::SPACING),
            Layout::top_down(Align::Min),|slot|{
                crate::card::section_frame().show(slot,|summary|{
                    let width=summary.available_width();
                    summary.apply_shared_width(CardWidthPolicy::FillAvailable,width);
                    summary.spacing_mut().item_spacing.y=theme::SPACE_4;
                    summary.add(crate::ui_primitives::truncated_label(typography::body(identity)));
                    summary.add(crate::ui_primitives::truncated_label(typography::section_heading(number)));
                });
            });
    });
}

pub(super) fn transfer_choices<const N:usize>(form:&mut crate::popup::ModalSectionStack<'_>,role:TransferRole,counts:[usize;N],selected:&mut [bool;N],labels:[&str;N]){
    let (_,title,total_id,note,_)=role.sections();
    form.section(title,|content|{
        let all_available=counts.iter().any(|n|*n>0);
        let mut all=all_available&&counts.iter().zip(*selected).all(|(n,s)|*n==0||s);
        crate::ui_layout::fixed_row_with_deferred_trailing(content,total_id,selected,
            |toolbar,selected|{
                if crate::checkbox::checkbox(toolbar,&mut all,"전체 선택",all_available).changed(){
                    *selected=counts.map(|n|all&&n>0);
                }
            },
            |content,selected|{
                let draw=|ui:&mut Ui,selected:&mut [bool;N],i:usize,label:&str|{
                    let width=ui.available_width();
                    crate::ui_layout::fixed_row(ui,Vec2::new(width,theme::INPUT_HEIGHT),
                        Layout::left_to_right(Align::Center),|row|{
                            row.add_enabled_ui(counts[i]>0,|choice|{
                                crate::checkbox::checkbox(choice,&mut selected[i],label,true);
                            });
                            row.with_layout(Layout::right_to_left(Align::Center),|quantity|{
                                quantity.add_enabled_ui(counts[i]>0,|value|{
                                    value.label(typography::body(&format!("{}개",counts[i])));
                                });
                            });
                        });
                };
                theme::role_surface_frame(theme::SurfaceRole::RaisedInset,theme::VisualState::Normal,theme::SECTION_RADIUS)
                    .inner_margin(theme::SPACE_12 as i8).stroke(egui::Stroke::NONE)
                    .show(content,|group|{
                        let width=group.available_width();
                        group.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
                        group.spacing_mut().item_spacing.y=0.0;
                        if N==3{
                            crate::popup::modal_body_pair_with_gap(group,selected,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24,
                                |left,selected|{
                                    draw(left,selected,0,labels[0]);
                                    draw(left,selected,2,labels[2]);
                                },
                                |right,selected|{
                                    draw(right,selected,1,labels[1]);
                                });
                        }else{
                            for (i,label) in labels.iter().enumerate(){draw(group,selected,i,label);}
                        }
                    });
            },
            |result,selected|{
                let total:usize=counts.iter().zip(*selected).filter(|(_,s)|*s).map(|(n,_)|*n).sum();
                result.label(typography::body("선택됨"));
                result.label(typography::subsection_heading(&format!("{total}개")));
            });
        content.label(typography::caption(note));
    });
}

pub(super) fn transfer_target<R>(form:&mut crate::popup::ModalSectionStack<'_>,role:TransferRole,draw:impl FnOnce(&mut Ui)->R)->R{
    form.section(role.sections().4,draw)
}

pub(super) fn transfer_status(ui:&mut Ui,status:&str,state:theme::TextState){
    // A potentially long database-derived caption must not grow the
    // maximum form budget. Keep the full message accessible by tooltip.
    let width=ui.available_width();
    crate::ui_layout::fixed_row(ui,Vec2::new(width,theme::MANAGEMENT_COMPACT_ROW_HEIGHT),
        Layout::top_down(Align::Min),|slot|{
            let response=slot.add(crate::ui_primitives::label_for_explicit_tooltip(typography::caption_with_state(status,state)));
            let overflow=crate::ui_primitives::text_exceeds_rect(response.rect.size(),response.rect.intersect(slot.clip_rect()));
            crate::ui_primitives::overflow_tooltip(response,overflow,status);
        });
}

pub(super) fn transfer_error(body:&mut Ui,error:Option<&str>,busy:bool){
    let width=body.available_width();
    let message=error.or(if busy{Some("처리 중…")}else{None});
    if message.is_some_and(|text|!text.trim().is_empty()){
        crate::ui_layout::fixed_status_slot(body,width,FORM_STATUS_LINE_HEIGHT,message,message,
            if error.is_some(){theme::message_ink(theme::MessageInkRole::Danger)}
            else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)});
    }
}


#[cfg(test)]
mod maximum_settings_form_height_tests{
    use super::*;
    #[test]
    fn measured_editor_width_budget_reuses_native_caption_minima(){
        let ctx=Context::default();
        crate::typography::install(&ctx);
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            let style=ctx.style();
            let (minimum,address,lookup)=editor_control_widths(ctx,&style);
            for body_width in [240.0,300.0,380.0,520.0,560.0]{
                let (value,measured_address,measured_lookup)=measured_editor_value_widths(ctx,body_width,"business-editor-body");
                assert_eq!(measured_address,address);
                assert_eq!(measured_lookup,lookup);
                assert_eq!(value,crate::popup::measured_form_grid_geometry(body_width,minimum,editor_label_width(ctx,"business-editor-body")).1);
                for button_width in [address,lookup]{
                    let extra=input_action_extra_height(value,button_width);
                    assert_eq!(extra,if input_action_is_stacked(value,button_width){
                        44.0 // independent native row minimum (36) plus gap (8)
                    }else{0.0});
                }
            }
            let threshold=2.0*TRANSFER_CHOICE_MIN_PANE_WIDTH+theme::SPACE_24;
            assert!(!crate::ui_layout::geometry::pair_fits(threshold-0.5,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24));
            assert!(crate::ui_layout::geometry::pair_fits(threshold,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24));
        });
    }
    #[test]
    fn finite_editors_reserve_maximum_branches_and_only_workspace_caps_height(){
        let ctx=Context::default();
        crate::typography::install(&ctx);
        let _=ctx.run(egui::RawInput::default(),|ctx|{
        let tall=egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,1500.0));
        let short=egui::Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,550.0));
        // Independent arithmetic: title 23 + field 36 + title gap 8,
        // sibling gap 8 + status 24. No arbitrary safety margin.
        assert_eq!(crate::popup::maximum_fixed_form_body_height(tall,560.0,24.0,|_|[(1,36.0)]),99.0);
        assert_eq!(crate::popup::maximum_fixed_form_body_height(tall,560.0,0.0,|_|[(1,36.0)]),67.0);
        assert_eq!(crate::popup::maximum_fixed_form_body_height(tall,560.0,24.0,|_|[(0,0.0)]),24.0);
        // Exercise both legacy and current channel geometry without dropping the
        // existing edit/create, short-height and narrow-width expectations.
        let legacy_channel=|ctx:&Context,area:egui::Rect,width:f32,editing:bool|channel_editor_body_height(ctx,area,width,editing,false);
        let current_channel=|ctx:&Context,area:egui::Rect,width:f32,editing:bool|channel_editor_body_height(ctx,area,width,editing,true);
        let heights:[fn(&Context,egui::Rect,f32,bool)->f32;5]=[
            dispatch_editor_body_height,business_editor_body_height,legacy_channel,current_channel,sender_editor_body_height];
        for (index,height) in heights.into_iter().enumerate(){
            let create=height(ctx,tall,560.0,false);
            let edit=height(ctx,tall,560.0,true);
            if index==3{
                // Shipping now budgets the tallest body regardless of
                // whether Basic has the existing-record actions.
                assert_eq!(edit,create,"current channel shares the same tab viewport");
            }else{
                assert!(edit>create,"editor {index} must reserve its extra actions");
            }
            assert!(height(ctx,short,560.0,true)<edit);
            assert!(height(ctx,tall,330.0,true)>=edit);
        }
        let dispatch=transfer_body_height(ctx,tall,560.0,TransferRole::Dispatch);
        let account=transfer_body_height(ctx,tall,560.0,TransferRole::Account);
        let sender=transfer_body_height(ctx,tall,560.0,TransferRole::Sender);
        assert!(dispatch<account&&account<sender);
        assert!(transfer_body_height(ctx,short,560.0,TransferRole::Sender)<sender);
        });
    }
}
