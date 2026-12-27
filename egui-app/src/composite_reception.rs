//! Shared reception forms, item and freight rows, actions and totals.
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use eframe::egui::{self,Align,Layout,Rect,Response,Sense,Stroke,Ui,Vec2};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use crate::{theme,typography};
use crate::input::{reception_recipient_text_edit,allocate_singleline_field,reception_recipient_value_hit,money_edit_text,reception_freight_money_readonly,money_unit_left,RECEPTION_MONEY_PENDING,RECEPTION_MONEY_UNIT_GAP};
use crate::table::paint_management_table_row_rule;
use crate::scrollbar::contact_row_viewport;
use crate::ui_layout::fixed_status_slot;
use crate::checkbox::checkbox;
use crate::dropdown::reception_cod_dropdown;
use crate::display_format::display_money_number;

/// Intake groups share the semantic subsection role and the same gap
/// before the first description or action. The returned heading anchors
/// any existing section-specific notification.
pub(crate) fn intake_heading(ui:&mut Ui,title:&str)->Response{
    let heading=ui.label(typography::subsection_heading(title));
    ui.add_space(theme::SPACE_8);
    heading
}

/// Regular metadata, not the emphasized status role. Native wrapping
/// allows narrow reception panes to grow within their own scroll area.
pub(crate) fn intake_description(ui:&mut Ui,message:&str)->Response{
    ui.add(egui::Label::new(typography::form_control_label(message).color(theme::text_ink(theme::TextRole::Label,theme::TextState::Normal))).wrap())
}

const OCR_REVIEW_CAUTION:&str="이미지 분석기는 글자를 잘못 읽을 수 있습니다. 적용 전에 반드시 원본 이미지와 대조하세요.";

pub(crate) fn ocr_review_caution_text()->egui::RichText{
    typography::form_control_label(OCR_REVIEW_CAUTION)
        .color(theme::text_ink(theme::TextRole::Label,theme::TextState::ActionRequired)).strong()
}

pub(crate) fn intake_ocr_caution(ui:&mut Ui){
    crate::card::review_issue_card(ui,theme::ReviewTone::Action,|content|{
        content.add(egui::Label::new(ocr_review_caution_text()).wrap());
    });
}

fn intake_intro(message:&str)->egui::RichText{
    typography::form_control_label(message).color(theme::text_ink(theme::TextRole::Label,theme::TextState::Normal))
}

/// Reserve the largest actual wrapped caption before drawing any tab.
/// Every intake mode therefore leaves the shared route row at the same y.
pub(crate) fn intake_description_slot(ui:&mut Ui,messages:&[&str],selected:usize){
    let width=ui.available_width().max(1.0);
    let height=messages.iter().filter(|message|!message.is_empty()).map(|message|{
        egui::WidgetText::from(intake_intro(message)).into_galley(
            ui,Some(egui::TextWrapMode::Wrap),width,egui::TextStyle::Body
        ).size().y
    }).fold(0.0,f32::max);
    crate::ui_layout::fixed_row(ui,Vec2::new(width,height),Layout::top_down(Align::Min),|slot|{
        if let Some(message)=messages.get(selected).filter(|message|!message.is_empty()){
            slot.add(egui::Label::new(intake_intro(message)).wrap());
        }
    });
}

pub(crate) fn reception_capture_shortcuts(ui:&mut Ui){
    fn key(ui:&mut Ui,text:Option<&str>){
        // Keep the face and bevel inside the existing passive keycap footprint.
        let frame=theme::role_surface_frame(theme::SurfaceRole::Input,theme::VisualState::Normal,theme::CONTROL_RADIUS)
            .inner_margin(egui::Margin::symmetric(theme::SPACE_8 as i8,theme::SPACE_4 as i8))
            .shadow(egui::epaint::Shadow{offset:[0,2],blur:0,spread:0,color:theme::shadow_ink(150)})
            .show(ui,|cap|{
                if let Some(text)=text{
                    cap.label(typography::form_control_label(text));
                    return;
                }
                let height=egui::WidgetText::from(typography::form_control_label("S"))
                    .into_galley(cap,None,f32::INFINITY,egui::TextStyle::Body).size().y;
                let (slot,_)=cap.shared_allocate_exact_size(Vec2::new(theme::SPACE_16,height),Sense::hover());
                let ink=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);
                let icon=Rect::from_center_size(slot.center(),Vec2::splat(14.0));
                for (x,y) in [(0.0,0.0),(8.0,0.0),(0.0,8.0),(8.0,8.0)]{
                    let pane=Rect::from_min_size(icon.min+Vec2::new(x,y),Vec2::splat(6.0));
                    cap.painter().rect_filled(pane,0.0,ink);
                    #[cfg(test)]
                    crate::ui_test_support::record_component_geometry("Windows key pane",pane,cap.clip_rect(),None);
                }
            });
        let bounds=frame.response.rect;
        let (light,edge)=theme::shortcut_keycap_bevel_inks();
        let at=|x,y|egui::pos2(x,y);
        let (l,r,t,b)=(bounds.left(),bounds.right(),bounds.top(),bounds.bottom());
        let edge_shape=[
            at(l+2.0,b-6.0),at(r-2.0,b-6.0),
            at(r-2.0,b-3.0),at(r-5.0,b-1.0),at(l+5.0,b-1.0),at(l+2.0,b-3.0),
        ];
        // The lower wall is opaque and the top rim catches one soft highlight.
        ui.painter().add(egui::Shape::convex_polygon(edge_shape.to_vec(),edge,Stroke::NONE));
        ui.painter().add(egui::Shape::line(vec![
            at(l+2.0,t+6.0),at(l+5.0,t+2.0),at(r-5.0,t+2.0),at(r-2.0,t+6.0),
        ],Stroke::new(theme::FRAME_STROKE_WIDTH,light)));
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("Shortcut keycap bevel",
            Rect::from_min_max(at(l+2.0,b-6.0),at(r-2.0,b-1.0)),ui.clip_rect(),None);
    }
    crate::scrollbar::single_strip_viewport(ui,"reception-capture-keys",|content|{
        let text_height=egui::WidgetText::from(typography::form_control_label("Print Screen"))
            .into_galley(content,None,f32::INFINITY,egui::TextStyle::Body).size().y;
        content.spacing_mut().interact_size.y=text_height+2.0*(theme::SPACE_4+theme::FRAME_STROKE_WIDTH);
        content.horizontal(|row|{
            row.spacing_mut().item_spacing.x=theme::SPACE_4;
            row.label(typography::form_control_label("단축키 :"));
            key(row,None);
            row.label(typography::form_control_label("+"));
            key(row,Some("Shift"));
            row.label(typography::form_control_label("+"));
            key(row,Some("S"));
            row.label(typography::form_control_label("또는"));
            key(row,Some("Print Screen"));
        });
        content.add_space(theme::SPACE_2);
    });
}

/// Draw BEFORE TextEdit renders its glyphs: egui's normal TextEdit background
/// is disabled only for linked fields, so the same fill/radius used by
/// source evidence and item cells remains visible without obscuring text.
fn reception_recipient_emphasis<'a>(
    ui:&Ui,value:&'a mut String,width:f32,phone:bool,
    role:Option<crate::highlight::Role>,editor_owns:bool
)->egui::TextEdit<'a>{
    use crate::highlight::Role;
    if let Some(role)=role{
        let rect=Rect::from_min_size(ui.cursor().min,Vec2::new(width,theme::INPUT_HEIGHT));
        crate::highlight::field_background(ui,rect,role,true);
    }
    let edit=reception_recipient_text_edit(ui,value,width,role==Some(Role::LinkedPreview),phone);
    if let Some(role)=role{
        let ink=crate::highlight::palette(role).ink.unwrap_or(theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
        edit.frame(false).text_color(ink)
    }else if editor_owns{edit.frame(false)}else{edit}
}

/// Both party tabs use the same contact order, column budget and label grid.
/// Reserve enough space for complete phone numbers before giving the remainder
/// to the name. On very narrow cards only the contact controls scroll.
pub(crate) fn delivery_contact_row<'a,R>(
    ui:&mut Ui,id:&str,label:impl Into<crate::ui_primitives::FormLabel<'a>>,contact_required:Option<bool>,mut control:impl FnMut(&mut Ui,usize,f32)->R,
)->[R;3]{
    use crate::popup::{worksheet_inline_labeled_control,worksheet_inline_labeled_width,worksheet_labeled_grid_row};
    worksheet_labeled_grid_row(ui,label,theme::RECIPIENT_LABEL_WIDTH,|line|{
        let number_width=theme::RECIPIENT_CONTACT_NUMBER_WIDTH;
        // Draft, confirmed and one-touch preview keep the same contact columns.
        let [mobile_width,phone_width]=["휴대폰","전화"].map(|caption|
            crate::popup::measured_form_label_width(line.ctx(),[caption],true));
        let contacts=worksheet_inline_labeled_width(mobile_width,number_width)
            +worksheet_inline_labeled_width(phone_width,number_width)
            +2.0*theme::RECIPIENT_PHONE_COLUMN_GAP;
        let width=line.available_width().max(contacts+theme::RECIPIENT_CONTACT_NAME_MIN_WIDTH);
        contact_row_viewport(line,id,|pane|{
            pane.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
            pane.horizontal(|line|{
                line.spacing_mut().item_spacing.x=theme::RECIPIENT_PHONE_COLUMN_GAP;
                let name=control(line,0,width-contacts);
                let contact_label=|caption|crate::ui_primitives::FormLabel::required(caption,contact_required==Some(true))
                    .with_required_hint("휴대폰 또는 전화 중 하나를 입력하세요.");
                let mobile=worksheet_inline_labeled_control(line,contact_label("휴대폰"),mobile_width,
                    |field|control(field,2,number_width));
                let phone=worksheet_inline_labeled_control(line,contact_label("전화"),phone_width,
                    |field|control(field,3,number_width));
                [name,mobile,phone]
            }).inner
        })
    })
}

fn delivery_party_label_width(ui:&Ui)->f32{
    crate::popup::measured_form_label_width(ui.ctx(),["이름","기본주소","상세주소","메시지","적용 기준"],false)
}

use serde_json::Value as Party;
pub(crate) fn sender_fields(ui:&mut Ui,value:&mut Party,base:&mut String,parts:&mut Option<String>,
    source:&str,editing:bool,editable:bool,parcel:bool,available:bool,custom:bool)
    ->(Option<Party>,bool,bool,bool){
        use crate::popup::{worksheet_contact_labeled_grid,worksheet_labeled_grid_row};
        let mut search=false;
        let mut save=None;
        let enabled=editing&&editable;
        let mut start=false;
        let mut discard=false;
        let w=delivery_party_label_width(ui);
        let gap=theme::RECIPIENT_LABEL_GAP;
        let contact_missing=||crate::input::contact_pair_missing(value["phone"].as_str().unwrap_or_default(),value["mobile"].as_str().unwrap_or_default());
        let required=parcel.then(||contact_missing()).filter(|_|enabled);
        worksheet_contact_labeled_grid(ui,w,|body|{
            delivery_contact_row(body,"sender-contact-row","이름",required,|line,index,width|{
                let key=match index{0=>"name",2=>"mobile",_=>"phone"};
                let mut text=value[key].as_str().unwrap_or_default().to_owned();
                let response=crate::input::reception_party_text_field(line,&mut text,width,enabled,matches!(index,2|3));
                if response.changed(){value[key]=Party::String(text);}
            });
            worksheet_labeled_grid_row(body,"기본주소",w,|line|{
                let bw=crate::button::registry_action_width(line,"주소 검색",theme::ButtonRole::Standard,
                    theme::SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH);
                crate::input::reception_party_text_field(line,base,(line.available_width()-gap-bw).max(1.0),false,false);
                if crate::button::action_with_min_width(line,"주소 검색",theme::ButtonRole::Standard,enabled&&cfg!(windows),bw).clicked(){
                    search=true;
                }
            });
            worksheet_labeled_grid_row(body,"상세주소",w,|line|{
                let mut empty=String::new();
                let has=parts.is_some();
                let detail=parts.as_mut().unwrap_or(&mut empty);
                crate::input::reception_party_text_field(line,detail,line.available_width(),enabled&&has,false);
            });
            worksheet_labeled_grid_row(body,"적용 기준",w,|line|{
                line.label(typography::form_control_label(if editing{"현재 건 수정"}else{source}));
                if editable&&parcel{
                    line.with_layout(Layout::right_to_left(Align::Center),|right|{
                        crate::ui_layout::apply_spacing_role(right,crate::ui_layout::SpacingRole::Toolbar);
                        if editing{
                            let valid=["name","address"].iter().all(|k|value[*k].as_str().is_some_and(|s|!s.trim().is_empty()))
                                &&!crate::input::contact_pair_missing(value["phone"].as_str().unwrap_or_default(),value["mobile"].as_str().unwrap_or_default());
                            if crate::button::action(right,"적용",theme::ButtonRole::Emphasized,enabled&&valid).clicked(){save=Some(value.clone());}
                            discard=crate::button::action(right,"취소",theme::ButtonRole::Standard,enabled).clicked();
                        }else{
                            start=crate::button::action(right,"수정",theme::ButtonRole::Standard,available).clicked();
                            if custom&&crate::button::action(right,"기본값 복원",theme::ButtonRole::Standard,true).clicked(){save=Some(Party::Null);}
                        }
                    });
                }
            });
        });
        (save,start,discard,search)
}

#[cfg(test)]
pub fn reception_recipient_fields(
    ui: &mut Ui,
    name: &mut String,
    address: &mut String,
    mobile: &mut String,
    phone: &mut String,
    note: &mut String,
    active: impl Into<crate::highlight::FieldHighlights<5>>,
) -> [Response; 5] {
    reception_recipient_fields_with_search(ui,name,address,mobile,phone,note,active,None).0
}

fn recipient_read_field(ui:&mut Ui,value:&mut String,width:f32,index:usize,
    active:crate::highlight::FieldHighlights<5>,
)->Response{
    let role=active.recipient_read_role(index,crate::one_touch::recipient(ui,index));
    let edit=reception_recipient_emphasis(ui,value,width,matches!(index,2|3),role,active.recipient_editor_owns(index));
    let display=allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit.interactive(false),None);
    let hit=reception_recipient_value_hit(ui,&display);
    if let Some(role)=role{crate::highlight::field_outline(ui,hit.rect,role);}
    hit
}

pub(crate) fn reception_recipient_fields_with_search(
    ui:&mut Ui,name:&mut String,address:&mut String,mobile:&mut String,phone:&mut String,note:&mut String,
    active:impl Into<crate::highlight::FieldHighlights<5>>,binding:Option<(Option<(String,String)>,bool)>,
)->([Response;5],bool,bool){
    use crate::popup::{worksheet_contact_labeled_grid,worksheet_labeled_grid_row};
    let (parts,enabled)=binding.unwrap_or_default();
    let (mut base,mut detail)=parts.unwrap_or_else(||(address.clone(),String::new()));
    let active=active.into();
    let contact_required=active.shows_delivery_contact_requirement().then(||crate::input::contact_pair_missing(phone,mobile));
    let mut search_clicked=false;
    let mut base_hovered=false;
    let label_width=delivery_party_label_width(ui);
    let responses=worksheet_contact_labeled_grid(ui,label_width,|fields|{
        let [name,mobile,phone]=delivery_contact_row(fields,"recipient-contact-row","이름",contact_required,|line,index,width|{
            let value=match index{0=>&mut *name,2=>&mut *mobile,_=>&mut *phone};
            let active=if matches!(index,2|3)&&contact_required==Some(true){active.without_required(index)}else{active};
            recipient_read_field(line,value,width,index,active)
        });
        worksheet_labeled_grid_row(fields,"기본주소",label_width,|line|{
            let button_width=crate::button::registry_action_width(line,"주소 검색",theme::ButtonRole::Standard,
                theme::SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH);
            let width=(line.available_width()-button_width-theme::RECIPIENT_LABEL_GAP).max(1.0);
            let review=crate::one_touch::recipient(line,1);
            let role=active.states(1,review).resolve();
            let base_field=if review{
                let edit=reception_recipient_emphasis(line,&mut base,width,false,role,false);
                allocate_singleline_field(line,Vec2::new(width,theme::INPUT_HEIGHT),edit.interactive(false),None)
            }else{
                crate::input::reception_party_text_field(line,&mut base,width,false,false)
            };
            // The base text is read-only, but still owns the source link.
            base_hovered=!base.trim().is_empty()&&base_field.contains_pointer();
            if let Some(role)=role{
                crate::highlight::field_outline(line,base_field.rect,role);
            }
            search_clicked=crate::button::action_with_min_width(line,"주소 검색",theme::ButtonRole::Standard,enabled,button_width).clicked();
        });
        let address=worksheet_labeled_grid_row(fields,"상세주소",label_width,|line|
            recipient_read_field(line,&mut detail,line.available_width().max(1.0),1,active.without_field_marks(1)));
        let note=worksheet_labeled_grid_row(fields,"메시지",label_width,|line|
            recipient_read_field(line,note,line.available_width().max(1.0),4,active));
        [name,address,mobile,phone,note]
    });
    #[cfg(test)]
    for (name,response) in ["recipient name","recipient address","recipient mobile","recipient phone","recipient note"].into_iter().zip(responses.iter()){
        crate::ui_test_support::record(name,response.rect);
    }
    crate::one_touch::reveal_target(ui,crate::one_touch::Stage::Review,responses[0].rect);
    (responses,search_clicked,base_hovered)
}

/// One shared action layout for preview and working states. Button clicks
/// return the requested Rust copy variant (false=unchanged, true=greeting);
/// the caller alone owns clipboard writes and workflow-safe enablement.
pub fn reception_message_copy_actions(ui:&mut Ui,enabled:bool)->Option<bool>{
    let mut greeting=None;
    let button=|actions:&mut Ui,label:&str|{
        let review=enabled && crate::one_touch::stage(actions)==crate::one_touch::Stage::PaymentCopy;
        let response=crate::button::action_with_emphasis(actions,label,theme::ButtonRole::Standard,enabled,
            crate::highlight::freight_role(false,review));
        response.clicked()
    };
    if ui.available_width()<280.0 {
        ui.with_layout(Layout::top_down(Align::Max),|actions|{
            actions.spacing_mut().item_spacing.y=theme::SPACE_8;
            if button(actions,"그대로 복사"){greeting=Some(false);}
            if button(actions,"인사말 포함 복사"){greeting=Some(true);}
        });
    }else{
        ui.with_layout(Layout::right_to_left(Align::Center),|actions|{
            actions.spacing_mut().item_spacing.x=theme::SPACE_8;
            if button(actions,"인사말 포함 복사"){greeting=Some(true);}
            if button(actions,"그대로 복사"){greeting=Some(false);}
        });
    }
    greeting
}

pub fn reception_item_delete_confirmation(
    ctx:&egui::Context,work_area:Rect,name:&str,error:Option<&str>,busy:bool
)->(bool,bool){
    let decision=crate::popup::show_delete_confirmation(
        ctx,work_area,"reception-item-delete-confirm","품목 삭제 확인","삭제",
        !busy,!busy,crate::popup::DeleteBody::Plain,|body|{
            body.add(egui::Label::new(typography::body(
                &format!("발주서에서 ‘{}’ 상품을 삭제할까요?",name)
            )).wrap());
            let width=body.available_width();
            fixed_status_slot(body,width,typography::METADATA_LINE_HEIGHT,
                error,error,theme::message_ink(theme::MessageInkRole::Danger));
        }
    );
    (decision==crate::popup::ConfirmDecision::Cancel,decision==crate::popup::ConfirmDecision::Confirm)
}

pub struct ReceptionItemCells {
    pub product: Response,
    pub quantity: Response,
    pub amount: Response,
    pub remove_clicked: bool,
    #[cfg(test)]
    pub vat_changed:Option<bool>,
}

/// Render one item row; editability and action-column allocation are independent.
#[cfg(test)]
pub fn reception_item_row(
    ui: &mut Ui, name: &str, quantity: &str, amount: &str,
    active: impl Into<crate::highlight::FieldHighlights<3>>,editable:bool,remove_slot:bool,
) -> ReceptionItemCells {
    reception_item_row_with_vat(ui,name,quantity,amount,active,editable,remove_slot,None)
}

#[cfg(test)]
#[derive(Clone,Copy)]
pub(crate) struct ReceptionLineVat<'a>{pub id:&'a str,pub included:Option<bool>,pub enabled:bool,pub charge:Option<i64>}

#[cfg(test)]
pub(crate) fn reception_item_row_with_vat(
    ui: &mut Ui, name: &str, quantity: &str, amount: &str,
    active: impl Into<crate::highlight::FieldHighlights<3>>,editable:bool,remove_slot:bool,
    vat:Option<ReceptionLineVat<'_>>,
) -> ReceptionItemCells {
    reception_item_row_inner(ui,name,Some(quantity),amount,active,editable,remove_slot,vat,None)
}

#[derive(Clone,Copy,Default)]
pub(crate) struct ReceptionLineMoney{
    pub supply:Option<i64>,pub vat:Option<i64>,pub charge:Option<i64>,
}
impl ReceptionLineMoney{
    pub(crate) fn from_native(line:&serde_json::Value)->Self{
        Self{supply:line["supplyAmount"].as_i64(),
            vat:line["displayVatAmount"].as_i64(),charge:line["chargeAmount"].as_i64()}
    }
}
pub(crate) fn reception_item_money_row(
    ui:&mut Ui,name:&str,quantity:&str,values:ReceptionLineMoney,
    active:impl Into<crate::highlight::FieldHighlights<3>>,editable:bool,remove_slot:bool,
)->ReceptionItemCells{
    let supply=values.supply.map(crate::display_format::display_won)
        .unwrap_or_else(||RECEPTION_MONEY_PENDING.to_owned());
    reception_item_row_inner(ui,name,Some(quantity),&supply,active,editable,remove_slot,#[cfg(test)] None,Some(values))
}
fn reception_item_row_inner(
    ui:&mut Ui,name:&str,quantity:Option<&str>,amount:&str,
    active:impl Into<crate::highlight::FieldHighlights<3>>,editable:bool,remove_slot:bool,
    #[cfg(test)] vat:Option<ReceptionLineVat<'_>>,money:Option<ReceptionLineMoney>,
)->ReceptionItemCells{
    let active=active.into();
    let with_amounts=money.is_some();
    #[cfg(test)]
    let with_amounts=with_amounts||vat.is_some();
    let geometry=crate::table::reception_item_row_layout(ui,remove_slot,with_amounts);
    let rect=geometry.rect;
    let cells=geometry.cells;
    let mut item_overflow=[false;3];
    let stage=crate::one_touch::stage(ui);
    let freight=quantity.is_none();
    let roles: [Option<crate::highlight::Role>;3]=std::array::from_fn(|index|{
        if freight && index==1{return None;}
        active.role(index,if freight{stage.freight()}else{stage.item(index)}).or_else(||
            (editable && ui.is_enabled() && !active.editor_owns(index)
                && ui.rect_contains_pointer(cells[index]))
                .then_some(crate::highlight::Role::Hover))
    });
    for (index,text) in [name,quantity.unwrap_or_default(),amount].into_iter().enumerate(){
        let role=roles[index];
        if let Some(role)=role{crate::highlight::field_background(ui,cells[index],role,false);}
        let ink=role.and_then(|role|crate::highlight::palette(role).ink);
        item_overflow[index]=crate::table::reception_item_value(ui,&geometry,index,text,ink);
    }
    // Preserve the five-source-field highlighting contract: these three
    // hover responses still map to the exact Rust product/quantity/price keys.
    // Use a distinct id for each column in each row. next_auto_id()
    // alone would not necessarily advance for manually painted cells.
    let row_id = (rect.top().to_bits(), rect.left().to_bits());
    let product=crate::table::editable_cell_hit(ui,cells[0],
        ui.make_persistent_id(("item-cell",row_id,0)),editable,
        egui::CursorIcon::PointingHand,item_overflow[0],name);
    let quantity=crate::table::editable_cell_hit(ui,cells[1],
        ui.make_persistent_id(("item-cell",row_id,1)),editable,
        egui::CursorIcon::Text,item_overflow[1],quantity.unwrap_or_default());
    let amount=crate::table::editable_cell_hit(ui,cells[2],
        ui.make_persistent_id(("item-cell",row_id,2)),editable,
        egui::CursorIcon::Text,item_overflow[2],amount);
    paint_management_table_row_rule(ui.painter(),rect);
    // The renderer owns both fill and border. Do not let reception page
    // branches independently paint an outline: pending board previews
    // otherwise receive blue fills without the matching blue stroke.
    for (role,response) in roles.into_iter().zip([&product,&quantity,&amount]){
        if let Some(role)=role{
            crate::highlight::field_outline(ui,response.rect,role);
        }
    }
    let mut remove_clicked=false;
    if let Some(hit)=geometry.remove_hit {
        remove_clicked=crate::button::remove_at(
            ui,hit,ui.make_persistent_id(("item-remove",row_id)),editable);
    }
    #[cfg(test)]
    for (name,response) in [("item product",&product),("item quantity",&quantity),("item amount",&amount)]{
        crate::ui_test_support::record(name,response.rect);
    }
    let mark_freight_amount=freight&&stage.freight();
    if let Some(cell)=geometry.charge{
        let charge=money.and_then(|line|line.charge);
        #[cfg(test)]
        let charge=charge.or_else(||vat.and_then(|line|line.charge));
        crate::table::reception_charge_value(ui,cell,charge,mark_freight_amount);
    }
    if let (Some(values),Some(cell))=(money,geometry.vat){
        crate::table::reception_charge_value(ui,cell,values.vat,mark_freight_amount);
    }
    #[cfg(test)]
    let vat_changed=vat.zip(geometry.vat).and_then(|(vat,cell)|{
        let mut included=vat.included?;
        crate::checkbox::management_table_checkbox(ui,cell,rect,&mut included,vat.enabled,("line-vat",vat.id))
            .changed().then_some(included)
    });
    ReceptionItemCells { product, quantity, amount, remove_clicked, #[cfg(test)] vat_changed }
}

/// Keep the freight price in the worksheet columns and leave carrier
/// options in the delivery form. Only the price cell can enter edit mode.
#[cfg(test)]
pub(crate) fn reception_freight_table_row(
    ui:&mut Ui,amount:Option<i64>,editable:bool,editing:bool,remove_slot:bool,
    vat:ReceptionLineVat<'_>,
)->(Response,Option<bool>){
    let amount=amount.map(crate::display_format::display_won)
        .unwrap_or_else(||RECEPTION_MONEY_PENDING.to_owned());
    let active=crate::highlight::FieldHighlights::new([false;3],[false;3],[false,false,editing]);
    let cells=reception_item_row_inner(ui,"운임",None,&amount,active,false,remove_slot,Some(vat),None);
    let hit=reception_freight_amount_hit(ui,cells.amount.rect,vat.id,editable,&amount);
    (hit,cells.vat_changed)
}

pub(crate) fn reception_freight_money_row(
    ui:&mut Ui,id:&str,values:ReceptionLineMoney,editable:bool,editing:bool,remove_slot:bool,
)->Response{
    reception_freight_money_row_with_requirement(ui,id,values,editable,editing,remove_slot,false)
}
pub(crate) fn reception_freight_money_row_with_requirement(
    ui:&mut Ui,id:&str,values:ReceptionLineMoney,editable:bool,editing:bool,remove_slot:bool,required:bool,
)->Response{
    let active=crate::highlight::FieldHighlights::new([false;3],[false,false,required],[false,false,editing]);
    let text=values.supply.map(crate::display_format::display_won)
        .unwrap_or_else(||RECEPTION_MONEY_PENDING.to_owned());
    let cells=reception_item_row_inner(ui,"운임",None,&text,active,false,remove_slot,#[cfg(test)] None,Some(values));
    reception_freight_amount_hit(ui,cells.amount.rect,id,editable,&text)
}

fn reception_freight_amount_hit(ui:&mut Ui,rect:Rect,id:&str,editable:bool,text:&str)->Response{
    let hit=crate::table::editable_cell_hit(ui,rect,
        ui.make_persistent_id(("reception-freight-table-edit",id)),editable,egui::CursorIcon::Text,false,text);
    crate::one_touch::reveal_target(ui,crate::one_touch::Stage::Freight,hit.rect);
    #[cfg(test)]
    {
        crate::ui_test_support::record("freight amount",hit.rect);
        crate::ui_test_support::record_control_response("freight value hit",&hit,ui.clip_rect(),None);
    }
    hit
}

const RECEPTION_CARRIER_LABEL:&str="운임 구분";
pub(crate) fn reception_carrier_grid<R>(ui:&mut Ui,contents:impl FnOnce(&mut Ui)->R)->R{
    reception_delivery_grid_with_freight_labels(ui,[RECEPTION_CARRIER_LABEL],contents)
}

pub(crate) fn reception_carrier_controls(
    ui:&mut Ui,collect:Option<bool>,visible:bool,editable:bool,options:DeliveryOptions<'_>,
)->(bool,DeliveryChange){
    if !visible{return (false,reception_delivery_options_only(ui,options));}
    let width=delivery_label_width(ui,[RECEPTION_CARRIER_LABEL]);
    let mut changed=false;
    let mut delivery=DeliveryChange::default();
    let mut fallback=false;
    crate::popup::worksheet_labeled_grid_row(ui,RECEPTION_CARRIER_LABEL,width,|line|{
        let review=crate::one_touch::stage(line).freight();
        changed=reception_cod_dropdown(line,collect,(editable,review)).0;
        let options_width=options.minimum_width(line);
        if options_width>0.0{
            fallback=line.available_size_before_wrap().x<options_width+theme::SPACE_16;
            if !fallback{delivery=right_aligned_delivery_options(line,options,options_width);}
        }
    });
    if fallback{delivery=reception_delivery_options_only(ui,options);}
    (changed,delivery)
}

/// Presentation-only freight amount supplied by native Rust. The region
/// checkbox is a real controlled egui checkbox whose value comes from the
/// engine's resolved remote-area state; the factory inquiry is a disabled stub.
pub struct ReceptionFreightEdit {
    pub amount_rect:Option<Rect>,
    pub amount_clicked:bool,
    pub amount_click_pos:Option<egui::Pos2>,
    pub collect_clicked:bool,
    pub delivery:DeliveryChange,
}

#[derive(Clone,Copy,Default)]
pub(crate) struct DeliveryOptions<'a>{
    pub quick:Option<(bool,bool)>,
    pub methods:Option<(&'a [serde_json::Value],&'a str,bool)>,
    pub remote:Option<(Option<bool>,bool)>,
}
fn parcel_quick_toggle(methods:&[serde_json::Value],current:&str)->Option<bool>{
    if methods.len()!=2 || !methods.iter().any(|method|method=="PARCEL")
        || !methods.iter().any(|method|method=="QUICK"){return None;}
    match current{"PARCEL"=>Some(false),"QUICK"=>Some(true),_=>None}
}
impl DeliveryOptions<'_>{
    fn quick_checkbox(self)->bool{
        self.methods.map_or(self.quick.is_some(),|(methods,current,_)|parcel_quick_toggle(methods,current).is_some())
    }

    fn reserves_remote_slot(self)->bool{
        self.remote.is_some() || self.quick_checkbox() || self.methods.is_some_and(|(methods,_,_)|methods.len()>1)
    }

    fn minimum_width(self,ui:&Ui)->f32{
        let checkbox=self.quick_checkbox();
        let primary=if checkbox{
            crate::checkbox::checkbox_inline_width(ui,"퀵 배송")
        }else if self.methods.is_some(){120.0}else{0.0};
        let remote_slot=self.reserves_remote_slot();
        primary+if remote_slot{crate::checkbox::checkbox_inline_width(ui,"도서/산간")}else{0.0}
            +if primary>0.0&&remote_slot{theme::SPACE_12}else{0.0}
    }
}
#[derive(Default)]
pub(crate) struct DeliveryChange{
    pub quick:Option<bool>,pub method:Option<String>,pub remote_clicked:bool,
}

const FREIGHT_LABEL:&str="운임";
const DISPATCH_ORIGIN_LABEL:&str="출고지";
// Only custom multi-origin captions need this much space. The standard form
// must not reserve it: size once from the shared label font, not from the pane.
const DELIVERY_LABEL_MAX_WIDTH:f32=84.0;

fn delivery_label_width<'a>(ui:&Ui,freight_labels:impl IntoIterator<Item=&'a str>)->f32{
    crate::popup::compact_worksheet_label_width(
        ui,[FREIGHT_LABEL,DISPATCH_ORIGIN_LABEL].into_iter().chain(freight_labels),
        DELIVERY_LABEL_MAX_WIDTH
    )
}

pub(crate) fn reception_delivery_grid_with_freight_labels<'a,R>(
    ui:&mut Ui,labels:impl IntoIterator<Item=&'a str>,contents:impl FnOnce(&mut Ui)->R
)->R{
    let width=delivery_label_width(ui,labels);
    crate::popup::worksheet_contact_labeled_grid(ui,width,contents)
}

/// Workflow freight rows have independent permissions: the amount can be
/// blocked for COD/waived shipments while the freight-code and locality
/// controls remain available until the shipment is transferred.
pub(crate) struct FreightRowState{exempt:bool,required:bool,editing:bool,editable_exempt:bool,quick:bool}
impl From<bool> for FreightRowState{
    fn from(exempt:bool)->Self{Self{exempt,required:false,editing:false,editable_exempt:false,quick:false}}
}
impl From<(bool,bool,bool)> for FreightRowState{
    fn from((exempt,required,editing):(bool,bool,bool))->Self{Self{exempt,required,editing,editable_exempt:false,quick:false}}
}
impl From<(bool,bool,bool,bool)> for FreightRowState{
    fn from((exempt,required,editing,editable_exempt):(bool,bool,bool,bool))->Self{
        Self{exempt,required,editing,editable_exempt,quick:false}
    }
}
impl From<(bool,bool,bool,bool,bool)> for FreightRowState{
    fn from((exempt,required,editing,editable_exempt,quick):(bool,bool,bool,bool,bool))->Self{
        Self{exempt,required,editing,editable_exempt,quick}
    }
}
pub fn reception_freight_row_controls(
    ui:&mut Ui,label:&str,amount:Option<i64>,collect:Option<bool>,
    amount_editable:bool,collect_visible:bool,collect_editable:bool,state:impl Into<FreightRowState>,
    options:DeliveryOptions<'_>,
)->ReceptionFreightEdit{
    let FreightRowState{exempt,required,editing,editable_exempt,quick}=state.into();
    let mut clicked=false;
    let mut amount_click_pos=None;
    let mut collect_clicked=false;
    let mut amount_rect=None;
    let mut delivery=DeliveryChange::default();
    let mut needs_option_line=false;
    let mut amount_text=amount
        .map(money_edit_text)
        .unwrap_or_else(||RECEPTION_MONEY_PENDING.to_owned());
    let label_width=delivery_label_width(ui,[label]);
    crate::popup::worksheet_labeled_grid_row(ui,label,label_width,|line|{
        line.scope(|compound|{
            compound.spacing_mut().item_spacing.x=0.0;
            let backing=collect_visible.then(||compound.painter().add(egui::Shape::Noop));
            let amount=compound.scope(|price|{
                // Prevent editing without greying out an already entered
                // amount. The disabled parent Ui was dimming valid freight.
                let role=crate::highlight::freight_role(required,crate::one_touch::stage(price).freight());
                let displayed=reception_freight_money_readonly(price,&mut amount_text,(exempt,role,editing,collect_visible));
                amount_rect=Some(displayed.rect);
                if amount_editable && (collect!=Some(true) || quick) && (!exempt || editable_exempt){
                    let hit=price.interact(
                        displayed.rect,
                        price.make_persistent_id(("edit-applied-freight",label)),
                        Sense::click()
                    );
                    #[cfg(test)]
                    crate::ui_test_support::record_control_response("freight value hit",&hit,price.clip_rect(),None);
                    if hit.hovered() {
                        price.ctx().set_cursor_icon(egui::CursorIcon::Text);
                    }
                    if hit.clicked(){
                        clicked=true;
                        amount_click_pos=hit.interact_pointer_pos();
                    }
                }
                displayed.rect
            }).inner;
            // Keep the slot even for methods without a carrier payment selector.
            let review=crate::one_touch::stage(compound).freight();
            let (changed,selector)=compound.scope_builder(
                if collect_visible{egui::UiBuilder::new()}else{egui::UiBuilder::new().invisible()},
                |slot|reception_cod_dropdown(slot,collect,(collect_visible&&collect_editable,review,collect_visible))
            ).inner;
            collect_clicked=collect_visible&&changed;
            if let Some(backing)=backing{
                let bounds=amount.union(selector.rect);
                let painter=compound.painter().with_shared_clip(bounds);
                let palette=theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal);
                let corners=crate::highlight::Geometry::Control.corners();
                painter.set(backing,egui::Shape::rect_filled(bounds,corners,palette.fill));
                painter.rect_stroke(bounds,corners,Stroke::new(theme::FRAME_STROKE_WIDTH,palette.border),egui::StrokeKind::Inside);
                painter.line_segment([egui::pos2(selector.rect.left(),bounds.top()+theme::SPACE_2),
                    egui::pos2(selector.rect.left(),bounds.bottom()-theme::SPACE_2)],
                    Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Divider)));
                #[cfg(test)]
                crate::ui_test_support::record("compound freight",bounds);
            }
        });
        let width=options.minimum_width(line);
        if width>0.0{
            needs_option_line=line.available_size_before_wrap().x<width+theme::SPACE_16;
            if !needs_option_line{delivery=right_aligned_delivery_options(line,options,width);}
        }
    });
    if needs_option_line{delivery=reception_delivery_options_only(ui,options);}
    if let Some(rect)=amount_rect{
        crate::one_touch::reveal_target(ui,crate::one_touch::Stage::Freight,rect);
    }
    #[cfg(test)]
    if let Some(rect)=amount_rect{crate::ui_test_support::record("freight amount",rect);}
    ReceptionFreightEdit {
        amount_rect,amount_clicked:clicked,amount_click_pos,
        collect_clicked,delivery,
    }
}


/// The ordinary inline row owns both freight and its options. On a genuinely
/// narrow pane keep the options reachable on an unlabeled continuation line.
pub(crate) fn reception_delivery_options_only(ui:&mut Ui,options:DeliveryOptions<'_>)->DeliveryChange{
    if options.minimum_width(ui)<=0.0{return DeliveryChange::default();}
    let label_width=delivery_label_width(ui,std::iter::empty());
    crate::popup::worksheet_labeled_grid_row(ui,"",label_width,|bar|{
        let width=options.minimum_width(bar);
        right_aligned_delivery_options(bar,options,width)
    })
}

fn right_aligned_delivery_options(bar:&mut Ui,options:DeliveryOptions<'_>,width:f32)->DeliveryChange{
    // Keep the tab/pointer order left-to-right, even as the pair is end-aligned.
    let row=bar.available_rect_before_wrap();
    let height=theme::INPUT_HEIGHT;
    let bounds=Rect::from_min_max(row.min,
        egui::pos2((row.right()-theme::SPACE_8).max(row.left()),row.top()+height));
    let slot=crate::ui_layout::management_toolbar_trailing_rect(bounds,width+theme::SPACE_2,0.0,height);
    crate::ui_layout::management_toolbar_slot(bar,"delivery-options",slot,Layout::left_to_right(Align::Center),
        false,false,|controls|{
            controls.spacing_mut().item_spacing.x=theme::SPACE_12;
            delivery_option_controls(controls,options)
        })
}

fn delivery_option_controls(bar:&mut Ui,options:DeliveryOptions<'_>)->DeliveryChange{
    let DeliveryOptions{quick,methods,remote}=options;
    let mut quick_change=None;
    let mut method_change=None;
    let remote_clicked=if remote.is_some(){
        remote_delivery_checkbox(bar,remote)
    }else{
        if options.reserves_remote_slot(){
            // Parcel-only controls may disappear without shifting the delivery selector.
            let width=crate::checkbox::checkbox_inline_width(bar,"도서/산간");
            bar.shared_allocate_exact_size(egui::vec2(width,1.0),egui::Sense::hover());
        }
        false
    };
    if let Some((methods,current,enabled))=methods{
        let mut selected=current.to_owned();
        let caption=bando_data_access::native_rules::sales_channel_policy::fulfillment_label(current).unwrap_or("인계 방식 선택");
        if let Some(mut checked)=parcel_quick_toggle(methods,current){
            let response=checkbox(bar,&mut checked,"퀵 배송",enabled);
            if response.changed(){method_change=Some(if checked{"QUICK"}else{"PARCEL"}.to_owned());}
            #[cfg(test)]
            crate::ui_test_support::record("quick option",response.rect);
        }else if methods.len()<=1{
            bar.label(typography::caption(caption));
        }else{
            let width=bar.available_width().min(115.0).max(1.0);
            let _trigger=crate::dropdown::management_dropdown(bar,caption,width,enabled,|menu|{
                for code in methods.iter().filter_map(|m|m.as_str()){
                    if let Some(label)=bando_data_access::native_rules::sales_channel_policy::fulfillment_label(code){
                        crate::dropdown::management_dropdown_option(menu,&mut selected,code.to_owned(),label);
                    }
                }
            });
            #[cfg(test)]
            crate::ui_test_support::record("delivery method",_trigger.rect);
            if selected!=current{method_change=Some(selected);}
        }
    }else if let Some((mut checked,enabled))=quick{
        let response=checkbox(bar,&mut checked,"퀵 배송",enabled);
        if response.changed(){quick_change=Some(checked);}
        #[cfg(test)]
        crate::ui_test_support::record("quick option",response.rect);
    }
    DeliveryChange{quick:quick_change,method:method_change,remote_clicked}
}

fn remote_delivery_checkbox(ui:&mut Ui,remote:Option<(Option<bool>,bool)>)->bool{
    let Some((checked,enabled))=remote else{return false;};
    let mut value=checked.unwrap_or(false);
    let response=checkbox(ui,&mut value,"도서/산간",enabled&&checked.is_some());
    #[cfg(test)]
    crate::ui_test_support::record("remote option",response.rect);
    response.changed()
}

pub fn reception_item_origin_action_editable(ui:&mut Ui,dispatch_origin:Option<&str>,editable:bool,
    sales_channel_id:Option<&str>)->Option<String>{
    let choices=crate::display_format::reception_dispatch_choices(ui.ctx(),sales_channel_id);
    let known=dispatch_origin.filter(|id|!id.is_empty());
    let caption=known.map(|id|crate::display_format::reception_dispatch_name(ui.ctx(),id));
    let selected_is_available=known.is_some_and(|id|choices.iter().any(|(choice,_)|choice==id));
    let historical=known.is_some()&&!selected_is_available;
    // Do not display a disallowed prior value as a current editable choice.
    let caption=caption.filter(|_|!editable||!historical||sales_channel_id.is_none());
    let mut selected=None;
    let label_width=delivery_label_width(ui,std::iter::empty());
    crate::popup::worksheet_labeled_grid_row(ui,DISPATCH_ORIGIN_LABEL,label_width,|row|{
        let button=|ui:&mut Ui,id:&str,label:&str,position:Option<bool>|{
            let active=known==Some(id);
            let review=active&&crate::one_touch::stage(ui).freight();
            let response=crate::button::dispatch_origin(ui,label,active,editable,crate::highlight::freight_role(false,review),position,42.0);
            #[cfg(test)]
            crate::ui_test_support::record("dispatch button",response.rect);
            response
        };
        let read_origin=|ui:&mut Ui,label:&str,selected:bool|{
            let emphasis=crate::highlight::freight_role(false,selected&&crate::one_touch::stage(ui).freight());
            let response=crate::ui_primitives::form_value(ui,label);
            if let Some(role)=emphasis{
                let bounds=crate::one_touch::value_rect(response.rect,ui.clip_rect());
                crate::highlight::field_outline(ui,bounds,role);
            }
            response
        };
        if choices.is_empty()||(!editable&&historical){
            let response=read_origin(row,caption.as_deref().unwrap_or("등록된 출고지 없음"),caption.is_some());
            #[cfg(test)]
            crate::ui_test_support::record("dispatch value",response.rect);
            let _=response;
        }else if choices.len()==1&&!historical{
            let (id,label)=&choices[0];
            if selected_is_available{
                let response=read_origin(row,label,true);
                #[cfg(test)]
                crate::ui_test_support::record("dispatch value",response.rect);
                let _=response;
            }else if button(row,id,label,None).clicked(){
                selected=Some(id.clone());
            }
        }else if choices.len()==2&&!historical{
            row.scope(|segments|{
                segments.spacing_mut().item_spacing.x=0.0;
                for (i,(id,label)) in choices.iter().enumerate(){
                    if button(segments,id,label,Some(i==0)).clicked(){selected=Some(id.clone());}
                }
            });
        }else{
            let mut next=known.unwrap_or_default().to_owned();
            let width=row.available_width().min(160.0).max(1.0);
            let emphasis=crate::highlight::freight_role(false,caption.is_some()&&crate::one_touch::stage(row).freight());
            let response=crate::dropdown::management_dropdown_with_emphasis(row,caption.as_deref().unwrap_or("출고지 선택"),width,editable,emphasis,|menu|{
                for (id,name) in &choices{
                    crate::dropdown::management_dropdown_option(menu,&mut next,id.clone(),name);
                }
            });
            #[cfg(test)]
            crate::ui_test_support::record("dispatch menu",response.rect);
            let _=response;
            if Some(next.as_str())!=known&&!next.is_empty(){selected=Some(next);}
        }
    });
    selected
}


#[cfg(test)]
mod delivery_layout_tests{
    use super::*;
    use crate::ui_test_support::{test_context,painted_text_rects,TRACE};
    use egui::{CentralPanel,PointerButton,Event,Modifiers,RawInput};
    use serde_json::json;

    #[test]
    fn intake_guidance_keeps_shared_route_alignment(){
        for width in [320.0,465.0]{
            let ctx=test_context();
            let mut baselines=Vec::new();
            for tab in 0..4{
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,360.0));
                let _=ctx.run(RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    CentralPanel::default().show(ctx,|ui|{
                        crate::ui_layout::apply_spacing_role(ui,crate::ui_layout::SpacingRole::DocumentBody);
                        intake_description_slot(ui,&crate::IntakeMethod::DESCRIPTIONS,tab);
                        baselines.push(ui.cursor().top());
                    });
                });
            }
            assert!(baselines.iter().all(|y|(*y-baselines[0]).abs()<0.5));
        }
    }

    #[test]
    fn linked_reception_item_preserves_native_baseline_inside_its_row_highlight(){
        use crate::highlight::{FieldHighlights,Role};
        for scale in [1.0,1.25,1.5]{
            let ctx=test_context();
            let label="BD 950 / 미니형 마이크 스탠드";
            let mut row_top=0.0;
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,650.0));
            let mut raw=RawInput{screen_rect:Some(screen),..Default::default()};
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
            let _=ctx.run(raw.clone(),|ctx|{CentralPanel::default().show(ctx,|_|{});});
            let output=ctx.run(raw.clone(),|ctx|{
                CentralPanel::default().show(ctx,|ui|{
                    row_top=ui.cursor().top();
                    reception_item_money_row(ui,label,"2개",ReceptionLineMoney::default(),
                        FieldHighlights::new([true,false,false],[false;3],[false;3]),false,true);
                });
            });
            let seek=crate::highlight::palette(Role::LinkedPreview).stroke.unwrap().color;
            let frame=output.shapes.iter().find_map(|shape|match &shape.shape{
                egui::Shape::Rect(rect) if rect.stroke.color==seek=>Some(rect.rect),_=>None
            }).expect("actual linked outline");
            let ink=output.shapes.iter().find_map(|shape|match &shape.shape{
                egui::Shape::Text(text) if text.galley.text()==label=>
                    Some(text.galley.mesh_bounds.translate(text.pos.to_vec2())),_=>None
            }).expect("actual product glyphs");
            let tolerance=0.5/output.pixels_per_point;
            assert!((frame.center().y-(row_top+theme::RECEPTION_ITEMS_ROW_HEIGHT/2.0)).abs()<=tolerance,
                "outline not centered in row at {scale}: {frame:?}");
            // The outline owns row-center; text owns the invariant native
            // read/edit baseline. Compare identical linked/unlinked text.
            assert!(screen.expand(tolerance).contains_rect(frame),"highlight exceeds the viewport at {scale}: {frame:?}");
            assert!(frame.contains_rect(ink));
            let plain=ctx.run(raw,|ctx|{
                CentralPanel::default().show(ctx,|ui|{
                    reception_item_money_row(ui,label,"2\u{ac1c}",ReceptionLineMoney::default(),
                        FieldHighlights::new([false;3],[false;3],[false;3]),false,true);
                });
            });
            let linked=crate::ui_test_support::painted_labels(&output,screen);
            let plain=crate::ui_test_support::painted_labels(&plain,screen);
            let a=linked.iter().find(|paint|paint.text==label).unwrap();
            let b=plain.iter().find(|paint|paint.text==label).unwrap();
            assert!((a.baseline-b.baseline).abs()<=tolerance,"highlight moved native baseline at {scale}");
        }
    }
    #[test]
    fn readonly_base_address_receives_and_publishes_source_hover(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(620.0,460.0));
        let frame=|pointer:Option<egui::Pos2>,linked:bool,required:bool|{
            let mut base_hovered=false;
            let mut detail=Rect::NOTHING;
            let drawn=ctx.run(RawInput{screen_rect:Some(screen),
                events:pointer.map(|p|vec![Event::PointerMoved(p)]).unwrap_or_default(),..Default::default()},|ctx|{
                CentralPanel::default().show(ctx,|ui|{
                    let active=crate::highlight::FieldHighlights::new(
                        [false,linked,false,false,false],[false,required,false,false,false],[false;5]);
                    let (responses,_,hovered)=reception_recipient_fields_with_search(
                        ui,&mut "수취인".into(),&mut "가상로 12".into(),&mut String::new(),
                        &mut String::new(),&mut String::new(),active,
                        Some((Some(("가상로 12".into(),String::new())),true)));
                    detail=responses[1].rect;
                    base_hovered=hovered;
                });
            });
            (drawn,detail,base_hovered)
        };
        let (initial,_,_)=frame(None,false,false);
        let base=painted_text_rects(&initial,"가상로 12")[0].0.center();
        for role in [crate::highlight::Role::LinkedPreview,crate::highlight::Role::RequiredInput]{
            let linked=role==crate::highlight::Role::LinkedPreview;
            let _=frame(Some(base),linked,!linked);
            let (drawn,detail,base_hovered)=frame(Some(base),linked,!linked);
            assert!(base_hovered,"a read-only base must identify the source link");
            let ink=crate::highlight::palette(role).stroke.unwrap().color;
            let bounds=drawn.shapes.iter().filter_map(|s|match &s.shape{
                egui::Shape::Rect(rect) if rect.stroke.color==ink=>Some(rect.rect),
                _=>None,
            }).collect::<Vec<_>>();
            assert!(bounds.iter().any(|rect|rect.contains(base)),"{role:?}: {bounds:?}");
            assert!(bounds.iter().all(|rect|!rect.contains(detail.center())),"empty detail is not the address target");
        }
    }
    #[test]
    fn review_marks_base_address_selected_origin_and_freight_amounts_but_not_quantity(){
        use crate::one_touch::Stage;
        use crate::highlight::Role;
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,680.0));
        let locations=json!([
            {"id":"FACTORY","name":"공장","mode":"REQUEST"},
            {"id":"STORE","name":"매장","mode":"DIRECT"},
            {"id":"EAST","name":"동부 창고","mode":"DIRECT"}
        ]);
        let render=|stage:Stage,count:usize|{
            crate::display_format::publish_dispatch_labels(&ctx,&json!({"dispatchLocations":&locations.as_array().unwrap()[..count]}));
            let mut quantities=Vec::new();
            let output=ctx.run(RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                crate::one_touch::set(ctx,stage,true);
                CentralPanel::default().show(ctx,|ui|{
                    TRACE.with(|t|*t.borrow_mut()=Some(Vec::new()));
                    reception_recipient_fields_with_search(ui,&mut "수취인".into(),&mut "가상로 12".into(),
                        &mut "010-1111-2222".into(),&mut "010-3333-4444".into(),&mut String::new(),[false;5],
                        Some((Some(("가상로 12".into(),"2층".into())),false)));
                    reception_item_origin_action_editable(ui,Some("FACTORY"),false,None);
                    reception_item_money_row(ui,"품목 테스트","2개",
                        ReceptionLineMoney{supply:Some(31_001),vat:Some(3_100),charge:Some(34_101)},[false;3],false,false);
                    reception_freight_money_row(ui,"recipient",ReceptionLineMoney{
                        supply:Some(12_001),vat:Some(1_200),charge:Some(13_201)
                    },false,false,false);
                    quantities=TRACE.with(|t|t.borrow_mut().take().unwrap()).into_iter()
                        .filter_map(|(name,rect)|(name=="item quantity").then_some(rect)).collect();
                });
            });
            (output,quantities)
        };
        fn collect_review_frames(shape:&egui::Shape,color:egui::Color32,clip:Rect,frames:&mut Vec<Rect>){
            match shape{
                egui::Shape::Rect(rect) if rect.stroke.width>0.0
                    && rect.stroke.color==color=>{
                    if rect.rect.intersects(clip){frames.push(rect.rect);}
                }
                egui::Shape::Vec(shapes)=>for shape in shapes{collect_review_frames(shape,color,clip,frames);},
                _=>{}
            }
        }
        let stroke=crate::highlight::palette(Role::RequiredReview).stroke.unwrap().color;
        for (stage,count) in [(Stage::Review,1),(Stage::Review,2),(Stage::Review,3),(Stage::Freight,2),(Stage::None,2)]{
            let (output,qty)=render(stage,count);
            let mut frames=Vec::new();
            for shape in &output.shapes{collect_review_frames(&shape.shape,stroke,shape.clip_rect,&mut frames);}
            let marked=|label:&str|{
                let pos=painted_text_rects(&output,label)[0].0.center();
                frames.iter().any(|frame|frame.contains(pos))
            };
            assert_eq!(qty.len(),2);
            assert_eq!(marked("가상로 12"),stage!=Stage::None,"{stage:?}");
            assert_eq!(marked("공장"),stage!=Stage::None,"selected origin, {stage:?}, {count} choices: {frames:?}");
            if count==2{assert!(!marked("매장"));}
            assert!(!frames.iter().any(|frame|frame.contains(qty[1].center())),"freight has no quantity");
            for label in ["12,001","1,200","13,201"]{
                assert_eq!(marked(label),stage!=Stage::None,"freight amount {label} in {stage:?}");
            }
            assert!(!marked("3,100")&&!marked("34,101"),"product cells keep their own review rules");
        }
    }

    #[test]
    fn reception_item_and_freight_money_use_identical_pending_glyphs(){
        use crate::ui_test_support::{painted_text_rects,test_context};
        for width in [595.0,760.0]{
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,460.0));
            let draw=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(width);
                    reception_item_money_row(ui,"set-item","3개",ReceptionLineMoney{
                        supply:Some(2_222),vat:Some(333),charge:Some(2_555)
                    },[false;3],false,true);
                    reception_item_money_row(ui,"waiting-item","3개",ReceptionLineMoney::default(),[false;3],false,true);
                    reception_freight_money_row(ui,"freight",ReceptionLineMoney::default(),false,false,true);
                });
            });
            let marks=painted_text_rects(&draw,RECEPTION_MONEY_PENDING);
            assert_eq!(marks.len(),6);
            let first=marks[0].0;
            let figures=["2,222","333","2,555"].map(|value|painted_text_rects(&draw,value)[0].0);
            for group in marks.chunks_exact(3){
                let mut group=group.to_vec();
                group.sort_by(|a,b|a.0.right().total_cmp(&b.0.right()));
                for ((rect,clip),figures) in group.iter().zip(figures){
                    assert_eq!(rect.size(),first.size());
                    assert_eq!(rect.center().y,group[0].0.center().y,"{group:?}");
                    assert_eq!(rect.right(),figures.right(),"{width}: {rect:?} vs {figures:?}");
                    assert!(clip.contains_rect(*rect),"{width}: {rect:?} vs {clip:?}");
                }
            }
        }
    }
    #[test]
    fn delivery_contacts_show_complete_numbers_with_shared_rules(){
        for width in [609.0,615.0,730.0,760.0]{
            let ctx=test_context();
            let mut field_sizes=None;
            for sender in [false,true]{
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,460.0));
                crate::ui_test_support::begin_component_geometry();
                let drawn=ctx.run(RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    CentralPanel::default().show(ctx,|ui|{
                        let mut name="팔렬고등학교".to_owned();
                        let mut mobile="010-1111-2222".to_owned();
                        let mut phone="010-3333-4444".to_owned();
                        let mut base="가상로 1".to_owned();
                        let mut detail=Some("2층".to_owned());
                        if sender{
                            let mut value=json!({"name":name,"mobile":mobile,"phone":phone,"address":base});
                            sender_fields(ui,&mut value,&mut base,&mut detail,"테스트",false,true,true,true,false);
                        }else{
                            reception_recipient_fields_with_search(
                                ui,&mut name,&mut base,&mut mobile,&mut phone,&mut "가상 메시지".into(),[false;5],
                                Some((Some(("가상로 1".into(),"2층".into())),true)));
                        }
                    });
                });
                let sizes=["팔렬고등학교","010-1111-2222","010-3333-4444","가상로 1","2층"].map(|text|
                    painted_text_rects(&drawn,text)[0].0.size());
                if let Some(expected)=field_sizes{
                    assert_eq!(sizes,expected,"sender and recipient field typography differ");
                }
                field_sizes=Some(sizes);
                let traced=crate::ui_test_support::finish_component_geometry(screen);
                let rules=traced.iter().filter(|x|x.role=="editor grid divider").map(|x|x.rect).collect::<Vec<_>>();
                let labels=traced.iter().filter(|x|x.role=="form label").map(|x|x.rect).collect::<Vec<_>>();
                assert_eq!(rules.len(),3,"{width} sender={sender}: {rules:?}");
                assert_eq!(labels.len(),6);
                let main=rules.iter().max_by(|a,b|a.height().total_cmp(&b.height())).unwrap();
                assert!(main.height()>theme::INPUT_HEIGHT*3.0);
                assert_eq!(rules.iter().filter(|r|(r.height()-theme::INPUT_HEIGHT).abs()<1.0).count(),2);
                // Check painted captions, not just their wider layout slots.
                for (caption,value) in [("이름","팔렬고등학교"),("기본주소","가상로 1"),
                    ("상세주소","2층"),("휴대폰","010-1111-2222"),("전화","010-3333-4444")]{
                    let caption=painted_text_rects(&drawn,caption)[0].0;
                    let ink=painted_text_rects(&drawn,value)[0].0.center();
                    let input=traced.iter().filter(|entry|entry.role=="input"&&entry.rect.contains(ink))
                        .min_by(|a,b|a.rect.area().total_cmp(&b.rect.area())).expect("delivery input").rect;
                    let rule=rules.iter().filter(|rule|rule.top()<=caption.center().y&&rule.bottom()>=caption.center().y
                        &&rule.left()>=caption.right()&&rule.right()<=input.left())
                        .max_by(|a,b|a.center().x.total_cmp(&b.center().x)).expect("delivery divider");
                    let before=rule.left()-caption.right();
                    let after=input.left()-rule.right();
                    assert!(before>=theme::SPACE_6-0.5&&after>=theme::SPACE_6-0.5&&(before-after).abs()<=1.0,
                        "{width} sender={sender}, {value}: {before:.2}pt left vs {after:.2}pt right");
                }
                for text in ["010-1111-2222","010-3333-4444"]{
                    let number=painted_text_rects(&drawn,text)[0].0.center();
                    let input=traced.iter().filter(|entry|entry.role=="input"&&entry.rect.contains(number))
                        .min_by(|a,b|a.rect.area().total_cmp(&b.rect.area())).expect("contact input").rect;
                    let rule=rules.iter().filter(|rule|(rule.height()-theme::INPUT_HEIGHT).abs()<1.0
                        &&rule.center().x<input.center().x)
                        .max_by(|a,b|a.center().x.total_cmp(&b.center().x)).expect("contact divider");
                    let contact_label=labels.iter().filter(|label|label.right()<=rule.left())
                        .max_by(|a,b|a.right().total_cmp(&b.right())).expect("contact caption");
                    let right_gap=input.left()-rule.right();
                    let left_gap=rule.left()-contact_label.right();
                    assert!(right_gap>=theme::SOFT_DIVIDER_WIDTH&&(right_gap-left_gap).abs()<=1.0,
                        "{width} sender={sender}, {text}: divider {rule:?}, input {input:?}, label {contact_label:?}");
                    let name_ink=painted_text_rects(&drawn,"팔렬고등학교")[0].0.center();
                    let name_input=traced.iter().filter(|entry|entry.role=="input"&&entry.rect.contains(name_ink))
                        .min_by(|a,b|a.rect.area().total_cmp(&b.rect.area())).expect("name input").rect;
                    assert!((name_input.left()-main.right()-right_gap).abs()<=1.0,
                        "{width} sender={sender}, name and phone divider gaps disagree");
                }
                for text in ["팔렬고등학교","010-1111-2222","010-3333-4444","휴대폰","전화","기본주소","상세주소",if sender{"적용 기준"}else{"메시지"}]{
                    let rects=painted_text_rects(&drawn,text);
                    assert!(rects.iter().any(|(r,clip)|r.left()>=clip.left()-0.5&&r.right()<=clip.right()+0.5),
                        "{text} is clipped at {width}, sender={sender}: {rects:?}");
                }
            }
        }
    }

    #[test]
    fn reception_contacts_fit_the_docked_width_without_moving_between_states(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1920.0,1080.0));
        let mut baseline=None;
        // The 1920px capture leaves about 511pt after the common label column.
        // Render the same shared fields with and without edit/validation rights.
        for editable in [false,true,false]{
            for _ in 0..2{
                let mut geometry=None;
                let drawn=ctx.run(RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    CentralPanel::default().show(ctx,|ui|{
                        let width=delivery_party_label_width(ui)+theme::MODAL_FORM_GRID_GAP+511.0;
                        ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
                        let right=ui.available_rect_before_wrap().right();
                        let (responses,_,_)=reception_recipient_fields_with_search(
                            ui,&mut "수취인".into(),&mut "가상로 1".into(),&mut "010-1111-2222".into(),
                            &mut "010-3333-4444".into(),&mut "배송 메시지".into(),
                            crate::highlight::FieldHighlights::from([false;5]).with_delivery_contact_requirement(editable),
                            Some((None,editable)));
                        let rects=responses.map(|r|r.rect);
                        assert!(rects[3].right()<=right+0.5,"전화 입력란이 가용 폭을 벗어남: {:?}, {right}",rects[3]);
                        geometry=Some(rects);
                    });
                });
                for text in ["010-1111-2222","010-3333-4444"]{
                    let rects=painted_text_rects(&drawn,text);
                    assert!(rects.iter().any(|(r,clip)|r.left()>=clip.left()-0.5&&r.right()<=clip.right()+0.5&&r.bottom()<=clip.bottom()+0.5),
                        "{text} is clipped: {rects:?}");
                }
                if let Some(expected)=baseline{assert_eq!(geometry,Some(expected));}
                baseline=geometry;
            }
        }
    }

    #[test]
    fn reception_vat_table_has_independent_product_freight_and_all_hits(){
        let ctx=test_context();
        let draw=|events:Vec<Event>|{
            let mut changes=(false, None, None);
            crate::ui_test_support::begin_component_geometry();
            let _=ctx.run(RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(598.0,280.0))),
                events,..Default::default()
            },|ctx|CentralPanel::default().show(ctx,|ui|{
                crate::ui_layout::reception_worksheet_items_body(ui);
                let mut all=false;
                crate::table::inline(ui,crate::table::InlineHeader::ReceptionVat{
                    editable:true,rail:None,all:Some(&mut all),enabled:true
                },|ui|{
                    changes.1=reception_item_row_with_vat(ui,"보면대","1개","3,000원",[false;3],true,true,
                        Some(ReceptionLineVat{id:"product",included:Some(false),enabled:true,charge:Some(3_300)})).vat_changed;
                    changes.2=reception_freight_table_row(ui,Some(3_300),true,false,true,
                        ReceptionLineVat{id:"freight",included:Some(false),enabled:true,charge:Some(3_300)}).1;
                });
                changes.0=all;
            }).inner);
            (changes,crate::ui_test_support::finish_component_geometry(Rect::EVERYTHING))
        };
        let (_,geometry)=draw(vec![]);
        let header=geometry.iter().find(|sample|sample.role=="reception charge header").unwrap().rect;
        let amounts=geometry.iter().filter(|sample|sample.role=="reception charge value").collect::<Vec<_>>();
        assert_eq!(amounts.len(),2);
        for amount in amounts{
            assert!((amount.rect.right()-header.right()).abs()<0.5);
            assert!(amount.rect.right()<=598.0);
        }
        let hits=geometry.iter().filter(|sample|sample.role=="checkbox")
            .map(|sample|sample.rect.center()).collect::<Vec<_>>();
        assert_eq!(hits.len(),3);
        assert!(hits.windows(2).all(|pair|pair[0].y<pair[1].y));
        assert!((hits[1].x-hits[2].x).abs()<0.5,"same VAT data column");
        for (i,expected) in [(0,(true,None,None)),(1,(false,Some(true),None)),(2,(false,None,Some(true)))]{
            let at=hits[i];
            let button=|pressed|Event::PointerButton{pos:at,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            let _=draw(vec![Event::PointerMoved(at),button(true)]);
            assert_eq!(draw(vec![button(false)]).0,expected);
        }
    }

    #[test]
    fn parcel_quick_checkbox_toggles_native_method_without_legacy_edit(){
        let two=[json!("QUICK"),json!("PARCEL")];
        assert_eq!(parcel_quick_toggle(&two,"PARCEL"),Some(false));
        assert_eq!(parcel_quick_toggle(&two,"QUICK"),Some(true));
        assert_eq!(parcel_quick_toggle(&two,"CARGO"),None);
        for choices in [vec![json!("PARCEL")],vec![json!("PARCEL"),json!("CARGO")],
            vec![json!("PARCEL"),json!("QUICK"),json!("CARGO")],vec![json!("QUICK"),json!("QUICK")]]{
            assert_eq!(parcel_quick_toggle(&choices,"PARCEL"),None);
        }
        for (current,target,enabled) in [("PARCEL",Some("QUICK"),true),("QUICK",Some("PARCEL"),true),("PARCEL",None,false)]{
            let ctx=test_context();
            let paint=|events:Vec<Event>|{
                let mut result=DeliveryChange::default();
                let mut samples=vec![];
                let _=ctx.run(RawInput{screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(590.0,250.0))),
                    events,..Default::default()},|ctx|{
                    CentralPanel::default().show(ctx,|ui|{
                        TRACE.with(|t|*t.borrow_mut()=Some(Vec::new()));
                        result=delivery_option_controls(ui,DeliveryOptions{quick:None,methods:Some((&two,current,enabled)),remote:None});
                        samples=TRACE.with(|t|t.borrow_mut().take().unwrap());
                    });
                });
                (result,samples)
            };
            let (_,samples)=paint(vec![]);
            let at=samples.iter().find(|s|s.0=="quick option").unwrap().1.center();
            let button=|pressed|Event::PointerButton{pos:at,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            let _=paint(vec![Event::PointerMoved(at),button(true)]);
            let (out,_)=paint(vec![button(false)]);
            assert_eq!(out.method.as_deref(),target);
            assert_eq!(out.quick,None);
        }
    }

    #[test]
    fn multi_method_dropdown_stays_right_when_remote_area_hides(){
        for width in [310.0,450.0,620.0]{
            let ctx=crate::ui_test_support::test_context();
            let methods=[serde_json::json!("PARCEL"),serde_json::json!("CARGO"),serde_json::json!("QUICK")];
            let paint=|current,remote|{
                crate::ui_test_support::TRACE.with(|t|*t.borrow_mut()=Some(Vec::new()));
                let _=ctx.run(egui::RawInput{screen_rect:Some(Rect::from_min_size(
                    egui::Pos2::ZERO,egui::vec2(width,380.0))),..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        reception_carrier_grid(ui,|ui|{
                            reception_carrier_controls(ui,Some(false),true,true,DeliveryOptions{
                                quick:None,methods:Some((&methods,current,true)),remote,
                            });
                        });
                    });
                });
                crate::ui_test_support::TRACE.with(|t|t.borrow_mut().take().unwrap())
            };
            let parcel=paint("PARCEL",Some((Some(false),true)));
            let dropdown=|rows:&[crate::ui_test_support::Sample]|rows.iter().find(|row|row.0=="delivery method").unwrap().1;
            let remote=parcel.iter().find(|row|row.0=="remote option").unwrap().1;
            let original=dropdown(&parcel);
            assert!(remote.right()<original.left());
            assert!((remote.center().y-original.center().y).abs()<1.0);
            for method in ["CARGO","QUICK","PARCEL"]{
                let remote=if method=="PARCEL"{Some((Some(false),true))}else{None};
                let samples=paint(method,remote);
                assert_eq!(samples.iter().any(|row|row.0=="remote option"),remote.is_some());
                assert_eq!(dropdown(&samples),original,"method {method}, line width {width}");
            }
        }
    }

    #[test]
    fn delivery_labels_share_a_grid_and_checkbox_states_are_independent(){
        for width in [310.0,420.0,590.0,760.0]{
            let ctx=test_context();
            let paint=|events:Vec<Event>,quick_on:bool|{
                let mut results=(None,None,None,false);
                let mut samples=vec![];
                let _=ctx.run(RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,520.0))),
                    events,..Default::default()
                },|ctx|{
                    CentralPanel::default().show(ctx,|ui|{
                        TRACE.with(|t|*t.borrow_mut()=Some(Vec::new()));
                        // Deliberately set a mismatched parent gap; the form owns its rhythm.
                        ui.spacing_mut().item_spacing.y=theme::SPACE_2;
                        results=reception_delivery_grid_with_freight_labels(ui,std::iter::empty(),|ui|{
                            let freight=reception_freight_row_controls(ui,"운임",Some(3000),Some(false),true,true,true,false,
                                DeliveryOptions{quick:Some((quick_on,true)),remote:(!quick_on).then_some((Some(false),true)),..Default::default()});
                            let origin=reception_item_origin_action_editable(ui,Some("FACTORY"),true,None);
                            (origin,freight.delivery.quick,freight.delivery.method,freight.delivery.remote_clicked)
                        });
                        samples=TRACE.with(|t|t.borrow_mut().take().unwrap());
                    });
                });
                (results,samples)
            };
            crate::ui_test_support::begin_component_geometry();
            let (_,samples)=paint(vec![],false);
            let geometry=crate::ui_test_support::finish_component_geometry(Rect::EVERYTHING);
            let rects=|role|geometry.iter().filter(|trace|trace.role==role).map(|trace|trace.rect).collect::<Vec<_>>();
            let dividers=rects("editor grid divider");
            let labels=rects("form label");
            assert_eq!(dividers.len(),1,"one continuous rule at width {width}");
            if width>=590.0{assert_eq!(labels.len(),2);}
            if width<=310.0{assert_eq!(labels.len(),3);}
            let spacing=theme::INPUT_HEIGHT+theme::SPACING;
            assert!(labels.windows(2).all(|pair|(pair[1].center().y-pair[0].center().y-spacing).abs()<1.0),
                "freight rows at {width}: {labels:?}; controls: {samples:?}");
            assert!((dividers[0].top()-labels[0].top()).abs()<1.0);
            assert!((dividers[0].bottom()-labels.last().unwrap().bottom()).abs()<1.0);
            let get=|name|samples.iter().find(|s|s.0==name).unwrap().1;
            let price=get("freight amount");
            let remote=get("remote option");
            let quick=get("quick option");
            let origin=get("dispatch button");
            let compound=get("compound freight");
            let dropdown=rects("dropdown");
            assert_eq!(dropdown.len(),1);
            assert_eq!(dropdown[0].height(),theme::ACTION_STANDARD_HEIGHT);
            assert_eq!(origin.height(),dropdown[0].height());
            assert!((price.right()-dropdown[0].left()).abs()<1.0,"amount must meet the selector");
            assert_eq!(compound,price.union(dropdown[0]));
            assert!((dropdown[0].top()-price.top()).abs()<=0.5&&(dropdown[0].bottom()-price.bottom()).abs()<=0.5,
                "joined amount and selector must share the same row height at {width}: {price:?} vs {:?}",dropdown[0]);
            if labels.len()==2{
                assert!((price.center().y-quick.center().y).abs()<1.0);
                assert!(quick.left()-compound.right()>=theme::SPACE_12);
            }else{
                assert!(price.bottom()<=quick.top());
            }
            assert!((width-quick.right()-2.0*theme::SPACE_8).abs()<4.0,
                "quick must align to the right inset at {width}: {quick:?}");
            let (_,quick_samples)=paint(vec![],true);
            let checked=quick_samples.iter().find(|s|s.0=="quick option").unwrap().1;
            assert!(!quick_samples.iter().any(|s|s.0=="remote option"));
            assert!((checked.center()-quick.center()).length()<0.5,
                "quick moved when its neighbor disappeared at {width}: {quick:?} => {checked:?}");
            assert!(dividers[0].right()<price.left());
            assert!((price.left()-origin.left()).abs()<1.0);
            assert!(remote.bottom()<=origin.top());
            assert!((remote.center().y-quick.center().y).abs()<1.0&&remote.right()<quick.left());
            let segments:Vec<_>=samples.iter().filter(|s|s.0=="dispatch button").map(|s|s.1).collect();
            assert_eq!(segments.len(),2);
            assert!((segments[0].right()-segments[1].left()).abs()<1.0);
            let _=paint(vec![],false);
            for (rect,change) in [(remote,(None,None,None,true)),(quick,(None,Some(true),None,false)),
                (segments[1],(Some("STORE".to_owned()),None,None,false))]{
                let pointer=|pressed|Event::PointerButton{pos:rect.center(),button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
                let _=paint(vec![Event::PointerMoved(rect.center()),pointer(true)],false);
                assert_eq!(paint(vec![pointer(false)],false).0,change);
            }
        }
    }

    #[test]
    fn freight_and_dispatch_captions_keep_left_gutter_compact(){
        use crate::ui_test_support::{painted_text_rects,begin_component_geometry,finish_component_geometry};
        for (width,labels) in [
            (590.0,vec!["운임"]),
            (760.0,vec!["공장 운임","매장 운임"]),
            (350.0,vec!["아주 길게 지정한 첫 번째 출고지의 운임","매장 운임"]),
        ]{
            let ctx=test_context();
            let mut column_width=0.0;
            let mut first_field=None;
            begin_component_geometry();
            let out=ctx.run(RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,580.0))),
                ..Default::default()
            },|ctx|{
                CentralPanel::default().show(ctx,|ui|{
                    column_width=delivery_label_width(ui,labels.iter().copied());
                    reception_delivery_grid_with_freight_labels(ui,labels.iter().copied(),|form|{
                        for &name in &labels{
                            let row=reception_freight_row_controls(form,name,Some(3000),Some(false),true,true,true,false,Default::default());
                            if first_field.is_none(){first_field=row.amount_rect;}
                        }
                        reception_item_origin_action_editable(form,Some("FACTORY"),true,None);
                    });
                });
            });
            let geometry=finish_component_geometry(Rect::EVERYTHING);
            let divider:Vec<_>=geometry.iter().filter(|trace|trace.role=="editor grid divider").collect();
            assert_eq!(divider.len(),1);
            let form_labels:Vec<_>=geometry.iter().filter(|trace|trace.role=="form label").collect();
            let left=form_labels[0].rect.left();
            assert!(form_labels.iter().all(|trace|
                (trace.rect.left()-left).abs()<1.0
                    && (trace.rect.right()+6.5-divider[0].rect.center().x).abs()<0.5
                    && (trace.rect.width()-column_width).abs()<1.0
            ),"width {column_width}, labels {form_labels:?}, divider {:?}",divider[0].rect);
            assert!(column_width<=DELIVERY_LABEL_MAX_WIDTH);
            let first_field=first_field.expect("actual freight field");
            assert!((first_field.left()-divider[0].rect.right()-6.0).abs()<0.5,
                "freight fields must use the same six-point divider clearance as delivery contact fields");
            let long_caption=labels[0];
            let [(ink,clip)]=painted_text_rects(&out,long_caption).try_into().expect("one painted freight caption");
            let ink:Rect=ink;
            let clip:Rect=clip;
            assert!(ink.left()-left<24.0,"freight caption must not drift right: {width}, {ink:?}, start {left}");
            assert!(clip.right()<=form_labels[0].rect.right()+1.0,"caption is clipped before inputs");
            if labels.len()==1{
                let dispatch=painted_text_rects(&out,DISPATCH_ORIGIN_LABEL);
                assert_eq!(dispatch.len(),1);
                assert!(dispatch[0].0.left()-left<12.0,"dispatch caption leaves too much blank space");
                assert!(column_width<56.0,"short labels must not reserve the multi-origin column");
            }
        }
    }

    #[test]
    fn reception_origin_selector_only_renders_the_active_channel_choices(){
        let ctx=test_context();
        crate::display_format::publish_dispatch_labels(&ctx,&json!({
            "dispatchLocations":[
                {"id":"STORE","name":"매장","mode":"DIRECT"},
                {"id":"FACTORY","name":"공장","mode":"REQUEST"},
                {"id":"CLOSED","name":"폐쇄 창고","mode":"DIRECT","active":false}
            ],
            "salesChannels":[
                {"id":"factory-only","dispatchLocationIds":["FACTORY","CLOSED"]},
                {"id":"store-only","dispatchLocationIds":["STORE"]},
                {"id":"empty","dispatchLocationIds":[]},
                {"id":"legacy"}
            ]
        }));
        let choices=|channel|crate::display_format::reception_dispatch_choices(&ctx,channel);
        assert_eq!(choices(Some("factory-only")),vec![("FACTORY".into(),"공장".into())]);
        assert_eq!(choices(Some("store-only")),vec![("STORE".into(),"매장".into())]);
        assert_eq!(choices(Some("legacy")),choices(None));
        assert!(choices(Some("empty")).is_empty());
        assert!(choices(Some("unknown")).is_empty());
        let render=|channel|ctx.run(Default::default(),|ctx|{
            CentralPanel::default().show(ctx,|ui|{
                reception_item_origin_action_editable(ui,None,true,Some(channel));
            });
        });
        let factory=render("factory-only");
        assert_eq!(painted_text_rects(&factory,"공장").len(),1);
        assert!(painted_text_rects(&factory,"매장").is_empty());
        assert!(painted_text_rects(&factory,"폐쇄 창고").is_empty());
        let store=render("store-only");
        assert_eq!(painted_text_rects(&store,"매장").len(),1);
        assert!(painted_text_rects(&store,"공장").is_empty());
    }

    #[test]
    fn active_origin_counts_and_retired_selection_use_the_appropriate_control(){
        let locations=json!([
            {"id":"STORE","name":"매장","mode":"DIRECT","active":false},
            {"id":"FACTORY","name":"공장","mode":"REQUEST"},
            {"id":"EAST","name":"동부 창고","mode":"DIRECT"},
            {"id":"WEST","name":"서부 창고","mode":"DIRECT"}
        ]);
        let check=|size:usize,id:Option<&str>,editable:bool,control:&str,label:&str,count:usize|{
            let ctx=test_context();
            crate::display_format::publish_dispatch_labels(&ctx,&json!({"dispatchLocations":&locations.as_array().unwrap()[..size]}));
            let mut samples=vec![];
            let output=ctx.run(Default::default(),|ctx|{
                CentralPanel::default().show(ctx,|ui|{
                    TRACE.with(|t|*t.borrow_mut()=Some(Vec::new()));
                    assert_eq!(reception_item_origin_action_editable(ui,id,editable,None),None);
                    samples=TRACE.with(|t|t.borrow_mut().take().unwrap());
                });
            });
            assert_eq!(samples.iter().filter(|s|s.0==control).count(),count);
            assert!(!painted_text_rects(&output,label).is_empty(),"{label}");
        };
        check(1,None,true,"dispatch value","등록된 출고지 없음",1);
        check(2,Some("FACTORY"),true,"dispatch value","공장",1);
        check(2,None,true,"dispatch button","공장",1);
        check(3,Some("EAST"),true,"dispatch button","동부 창고",2);
        check(4,Some("EAST"),true,"dispatch menu","동부 창고",1);
        check(4,Some("STORE"),false,"dispatch value","매장",1);
        check(3,Some("STORE"),true,"dispatch menu","매장",1);
    }
}

/// In the dedicated "발주서 합계" card, show the right-aligned total amount
/// and the second line of shipment count / VAT without a duplicate "총 주문"
/// caption or another border: the containing card owns its header and rule.
pub fn reception_total_footer(
    ui: &mut Ui, total: Option<i64>, count: Option<usize>, vat: &str,
) {
    let (rect, _response) = ui.shared_allocate_exact_size(
        Vec2::new(ui.available_width(), theme::RECEPTION_TOTAL_HEIGHT),
        Sense::hover(),
    );
    #[cfg(test)]
    crate::ui_test_support::record("order total footer",rect);
    let left = rect.left() + theme::SPACE_8;
    let right = rect.right() - theme::SPACE_8;
    let right_start = (right - 148.0).max(left + 50.0);
    let review=crate::one_touch::stage(ui)==crate::one_touch::Stage::Review;
    let value_color=if review{crate::theme::one_touch_palette().text}else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)};
    let amount = total.map(display_money_number)
        .unwrap_or_else(||RECEPTION_MONEY_PENDING.to_owned());
    let first_amount = Rect::from_min_max(
        egui::pos2(left-theme::SPACE_4,rect.top()),
        egui::pos2(right+theme::SPACE_4,rect.top()+30.0),
    );
    let font=typography::data_value_font(
        typography::DataValueKind::Money,
        typography::DataValueContext::ReceptionTotal
    );
    let painter=ui.painter().with_shared_clip(first_amount.intersect(ui.clip_rect()));
    let unit=painter.layout_no_wrap("원".to_owned(),font.clone(),value_color);
    let number=painter.layout_no_wrap(amount,font,value_color);
    // Preserve the fixed currency anchor and the shared number/unit gap.
    // The actual text and its measured surface share one vertical center.
    let center_y=first_amount.center().y;
    let unit_left=money_unit_left(right,0.0,unit.size().x);
    let unit_pos=egui::pos2(unit_left,center_y-unit.size().y/2.0);
    let number_pos=egui::pos2(unit_left-RECEPTION_MONEY_UNIT_GAP-number.size().x,
        center_y-number.size().y/2.0);
    let amount_ink=Rect::from_min_size(number_pos,number.size())
        .union(Rect::from_min_size(unit_pos,unit.size()));
    let amount_highlight=crate::one_touch::value_rect(amount_ink,first_amount);
    if review{crate::one_touch::background(ui,amount_highlight);}
    painter.galley(number_pos,number,value_color);
    painter.galley(unit_pos,unit,value_color);
    if review{crate::one_touch::outline(ui,amount_highlight);}

    // A missing shipment count is unknown, not zero. Only the value,
    // including the unit, participates in one-touch emphasis.
    let second_left = Rect::from_min_max(
        egui::pos2(left, rect.top() + 30.0),
        egui::pos2(right_start, rect.bottom()),
    );
    let metadata_font=egui::FontId::proportional(typography::FONT_METADATA);
    let count_painter=ui.painter().with_shared_clip(second_left.intersect(ui.clip_rect()));
    let center_y=second_left.center().y;
    if let Some(n)=count{
        let prefix=count_painter.layout_no_wrap("배송".to_owned(),metadata_font.clone(),theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
        let count_color=if review{crate::theme::one_touch_palette().text}else{theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)};
        let value=count_painter.layout_no_wrap(format!("{n}건"),metadata_font.clone(),count_color);
        let prefix_pos=egui::pos2(left,center_y-prefix.size().y/2.0);
        let value_pos=egui::pos2(left+prefix.size().x+theme::SPACE_8,center_y-value.size().y/2.0);
        let value_ink=Rect::from_min_size(value_pos,value.size());
        let count_highlight=crate::one_touch::value_rect(value_ink,second_left);
        if review{crate::one_touch::background(ui,count_highlight);}
        count_painter.galley(prefix_pos,prefix,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
        count_painter.galley(value_pos,value,count_color);
        if review{crate::one_touch::outline(ui,count_highlight);}
    }else{
        count_painter.text(egui::pos2(left,center_y),egui::Align2::LEFT_CENTER,
            "배송 건수 미확정",metadata_font.clone(),theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
    }
    let second_right = Rect::from_min_max(
        egui::pos2(right_start, rect.top() + 30.0),
        egui::pos2(right, rect.bottom()),
    );
    ui.painter().with_shared_clip(second_right.intersect(ui.clip_rect())).text(
        egui::pos2(right, second_right.center().y), egui::Align2::RIGHT_CENTER,
        vat, metadata_font, theme::text_ink(theme::TextRole::Label,theme::TextState::Normal),
    );
}
