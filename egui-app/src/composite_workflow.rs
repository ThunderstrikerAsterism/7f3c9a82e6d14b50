//! Shared workflow card and shipment detail presentation.
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::UiWidthPolicyExt as _;
use eframe::egui::{self,Color32,Id,Pos2,Rect,Response,Sense,Ui,Vec2};
use crate::{theme,typography};
use crate::ui_primitives::text_exceeds_rect;
use crate::card::paint_shipment_detail_surface;
use crate::table::{paint_table_galley,shipment_detail_product_galley};
const STEP_NAMES:[&str;4]=["주문 확인","운임 적용","계좌 안내","입금 확인"];

/// The base card and its foreground hover preview are both painted within
/// the same frame. Their interactive widgets MUST have different IDs:
/// reusing one ID in Background and Foreground panics in egui 0.33.
pub(crate) fn workflow_widget_id(kind:&'static str,order_id:&str,in_preview:bool)->Id{
    Id::new((kind,order_id,in_preview))
}

/// Reserve the common 6pt left and right inset for BOTH compact rows.
/// Their horizontal inset matches the 6pt vertical control clearance.
fn workflow_row_content(rect:Rect)->Rect{
    rect.shrink2(Vec2::new(theme::WORKFLOW_CARD_PADDING_X,0.0))
}
fn workflow_cell(x:f32,width:f32,row:Rect)->Rect{
    Rect::from_min_size(Pos2::new(x,row.top()),Vec2::new(width.max(0.0),row.height()))
}
/// The signal group and ALL four buttons use the exact same vertical inset.
/// Top and lower bands are both 42pt; a 30pt control is inset 6pt per side.
/// Avoid screen-local y-offsets which previously made the rows unbalanced.
fn workflow_control_rect(cell:Rect)->Rect{
    let inner=cell.shrink2(Vec2::new(0.0,theme::WORKFLOW_CONTROL_VERTICAL_INSET));
    debug_assert!((inner.height()-theme::WORKFLOW_AUX_CONTROL_HEIGHT).abs()<0.01);
    debug_assert!((theme::WORKFLOW_ACTION_ROW_HEIGHT-inner.height()).abs()<0.01);
    debug_assert!((theme::WORKFLOW_SIGNAL_BLOCK_HEIGHT-inner.height()).abs()<0.01);
    inner
}
/// Measure Hangul ellipsis inside the title slot without moving the menu.
fn workflow_title_fit(ui:&Ui,title:&str,width:f32)->String{
    if width<=0.0{return String::new();}
    if typography::workflow_dealer_galley(ui,title).size().x<=width{
        return title.to_owned();
    }
    let mut prefix=title.to_owned();
    while !prefix.is_empty(){
        prefix.pop();
        let proposal=format!("{prefix}…");
        if typography::workflow_dealer_galley(ui,&proposal).size().x<=width{
            return proposal;
        }
    }
    if typography::workflow_dealer_galley(ui,"…").size().x<=width{
        "…".to_owned()
    }else{String::new()}
}
/// Header, summary and action strip always reserve the same height, even
/// when the VAT line is empty. The closed card and its overlay share it.
pub(crate) fn workflow_compact_rows(ui:&mut Ui)->(Rect,Rect,Rect){
    let (card,_)=ui.shared_allocate_exact_size(
        Vec2::new(ui.available_width(),compact_band_height()),Sense::hover()
    );
    let top=Rect::from_min_size(card.min,Vec2::new(card.width(),theme::WORKFLOW_TITLE_HEIGHT));
    let summary=Rect::from_min_size(
        Pos2::new(card.left(),top.bottom()),Vec2::new(card.width(),theme::WORKFLOW_SUMMARY_HEIGHT));
    let divider=Rect::from_min_size(
        Pos2::new(card.left(),summary.bottom()),Vec2::new(card.width(),theme::WORKFLOW_BAND_DIVIDER_HEIGHT));
    let actions=Rect::from_min_size(
        Pos2::new(card.left(),divider.bottom()),Vec2::new(card.width(),theme::WORKFLOW_BOTTOM_HEIGHT));
    crate::card::paint_workflow_band_divider(ui,workflow_row_content(divider));
    (top,summary,actions)
}
fn compact_band_height()->f32{
    theme::WORKFLOW_TITLE_HEIGHT+theme::WORKFLOW_SUMMARY_HEIGHT+
        theme::WORKFLOW_BAND_DIVIDER_HEIGHT+theme::WORKFLOW_BOTTOM_HEIGHT
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum BundleAction{Manage,Delete}
pub(crate) struct HeaderActions {
    pub(crate) title: egui::Response,
    pub(crate) action: Option<BundleAction>,
}

fn workflow_menu_button_id(id:&str,in_preview:bool)->Id{
    workflow_widget_id("workflow-menu-button",id,in_preview)
}
pub(crate) fn workflow_menu_open(ctx:&egui::Context,id:&str,in_preview:bool)->bool{
    ctx.read_response(workflow_menu_button_id(id,in_preview)).is_some_and(|response|
        crate::overlay::input_menu_open(ctx,crate::overlay::input_menu_id(&response)))
}
fn workflow_menu(ui:&mut Ui,id:&str,rect:Rect,in_preview:bool,can_delete:bool,draft:bool)->Option<BundleAction>{
    let response=crate::button::workflow_fixed_action(
        ui,workflow_menu_button_id(id,in_preview),rect,
        crate::button::WorkflowFixedAction::More,true
    );
    let response=crate::ui_primitives::overflow_tooltip(response,true,"묶음 작업 더 보기");
    crate::overlay::show_menu(&response,Some(egui::RectAlign::BOTTOM_END),|ui|{
            ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,148.0);
            let standard=theme::ButtonRole::Standard;
            let action=if crate::button::action(ui,"묶음 관리",standard,true).clicked(){
                Some(BundleAction::Manage)
            }else if crate::button::action(ui,if draft{"발주서 삭제"}else{"묶음 삭제"},
                theme::ButtonRole::Danger,can_delete).clicked(){
                Some(BundleAction::Delete)
            }else{None};
            if action.is_some(){ui.close();}
            action
        }).and_then(|popup|popup.inner)
}

/// Before dealer confirmation all four slots have neutral outlines only.
/// Once the dealer is confirmed, the first pending order stage is active.
fn workflow_signal_palette(stages:Option<[bool;4]>,index:usize)->(egui::Color32,egui::Color32){
    use theme::WorkflowSignalRole;
    theme::workflow_signal_colors(match stages{
        None=>WorkflowSignalRole::Empty,
        Some([false,false,false,false]) if index!=0=>WorkflowSignalRole::Empty,
        Some(stages) if stages[index]=>WorkflowSignalRole::Done,
        Some(stages) if stages.iter().position(|done|!*done)==Some(index)=>WorkflowSignalRole::Current,
        _=>WorkflowSignalRole::Pending,
    })
}

pub(crate) fn workflow_header(
    ui:&mut Ui,row:Rect,id:&str,title:&str,open:bool,in_preview:bool,
    can_delete:bool,draft:bool,allow_title_tooltip:bool
)->HeaderActions{
    let content=workflow_row_content(row);
    let gap=theme::WORKFLOW_CARD_SLOT_GAP;
    let toggle=theme::WORKFLOW_TOGGLE_ICON_WIDTH;
    let menu_width=theme::WORKFLOW_MENU_WIDTH.min(content.width().max(0.0));
    let arrow=workflow_cell(content.left(),toggle,row);
    let menu=workflow_cell(content.right()-menu_width,menu_width,row);
    let title_rect=workflow_cell(arrow.right()+gap,menu.left()-arrow.right()-2.0*gap,row);

    let text_rect=Rect::from_min_max(
        Pos2::new(title_rect.left()+theme::WORKFLOW_TITLE_LEADING_INSET,title_rect.top()),
        Pos2::new((title_rect.right()-theme::WORKFLOW_TITLE_TRAILING_INSET).max(title_rect.left()+theme::WORKFLOW_TITLE_LEADING_INSET),
            title_rect.bottom()),
    );
    // Fit the actual allocated title slot; never limit by character count.
    // Full text is available only when the measured glyphs overflow.
    let title_ink_width=text_rect.width();
    let visible=workflow_title_fit(ui,title,title_ink_width);
    let galley=typography::workflow_dealer_galley(ui,&visible);
    ui.painter().with_shared_clip(text_rect).galley(
        Pos2::new(text_rect.left(),text_rect.center().y-galley.size().y/2.0),
        galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)
    );
    let title_response=crate::button::disclosure_preview_at(ui,arrow.union(title_rect),
        workflow_widget_id("workflow-header",id,in_preview),arrow.center(),open,
        allow_title_tooltip&&visible!=title,title);

    HeaderActions{
        title:title_response,
        action:workflow_menu(ui,id,workflow_control_rect(menu),in_preview,can_delete,draft),
    }
}

// Preserve the original four indicators, including their exact dimensions,
// independent completion states, and current / pending / empty colors.
fn workflow_signals(ui:&mut Ui,signal:Rect,stages:Option<[bool;4]>){
    let block=workflow_control_rect(signal);
    theme::paint_bordered_surface(ui.painter(),block,theme::WORKFLOW_SIGNAL_BLOCK_RADIUS,
        theme::surface_palette(theme::SurfaceRole::WorkflowSignalBlock,theme::VisualState::Normal).fill,theme::surface_palette(theme::SurfaceRole::WorkflowSignalBlock,theme::VisualState::Normal).border);
    let lamp_width=theme::WORKFLOW_SIGNAL_SIZE;
    let lamp_height=theme::WORKFLOW_SIGNAL_HEIGHT;
    let lamp_span=lamp_width*STEP_NAMES.len() as f32
        +theme::WORKFLOW_SIGNAL_GAP*(STEP_NAMES.len()-1) as f32;
    for index in 0..STEP_NAMES.len(){
        let center=Pos2::new(
            block.left()+(block.width()-lamp_span)/2.0+lamp_width/2.0
                +index as f32*(lamp_width+theme::WORKFLOW_SIGNAL_GAP),
            block.center().y
        );
        let lamp=Rect::from_center_size(center,Vec2::new(lamp_width,lamp_height));
        let (fill,border)=workflow_signal_palette(stages,index);
        theme::paint_bordered_surface(ui.painter(),lamp,theme::WORKFLOW_SIGNAL_RADIUS,fill,border);
    }
}
/// Compact one-touch button, 154×30pt at the 1080p reference, preserving
/// every stage label including "계좌 재안내 완료" without shrinking text.
/// This uses the shared Emphasized/disabled palette and 13pt action type,
/// but not egui's minimum text padding (which could enlarge the rectangle).
/// egui can replace a pending card's base widget with its foreground
/// hover-preview clone between pointer-down and pointer-up. The widget ID then
/// changes during one physical click, so Response::clicked() can lose it.
/// Recover that release only when it lands inside this exact control AND the
/// control's layer is the topmost layer at the pointer (never click through a
/// modal or another foreground window).
fn primary_release_inside(ui:&Ui,rect:Rect)->bool{
    let ctx=ui.ctx();
    let press_origin_id=Id::new("bando-workflow-primary-press-origin");
    let (pressed,released,clicked,origin,release_pos)=ctx.input(|input|{
        (
            input.pointer.button_pressed(egui::PointerButton::Primary),
            input.pointer.button_released(egui::PointerButton::Primary),
            input.pointer.button_clicked(egui::PointerButton::Primary),
            input.pointer.press_origin(),
            input.pointer.interact_pos()
        )
    });
    if pressed{
        ctx.data_mut(|data|data.insert_temp(press_origin_id,origin));
    }
    if !released{return false;}
    if !clicked{
        ctx.data_mut(|data|data.insert_temp(press_origin_id,None::<Pos2>));
        return false;
    }
    let Some(pos)=release_pos.filter(|pos|
        rect.contains(*pos) && ctx.layer_id_at(*pos)==Some(ui.layer_id())
    )else{return false;};
    let origin=ctx.data_mut(|data|{
        let origin=data.get_temp::<Option<Pos2>>(press_origin_id).flatten();
        data.insert_temp(press_origin_id,None::<Pos2>);
        origin
    });
    origin.is_some_and(|start|rect.contains(start)) && rect.contains(pos)
}
fn workflow_primary_at(
    ui:&mut Ui,id:&str,rect:Rect,text:&str,enabled:bool,in_preview:bool
)->(egui::Response,bool){
    let response=crate::button::workflow_fixed_action(
        ui,workflow_widget_id("workflow-stage-button",id,in_preview),rect,
        crate::button::WorkflowFixedAction::Stage(text),enabled
    );
    let clicked=enabled && (response.clicked() || primary_release_inside(ui,rect));
    (response,clicked)
}
/// The four passive signal lamps replace the numeric step caption.
pub(crate) fn workflow_action_line(
    ui:&mut Ui,lower:Rect,id:&str,stages:Option<[bool;4]>,
    button_text:Option<&str>,enabled:bool,can_undo:bool,in_preview:bool
)->(bool,bool,bool){
    let content=workflow_row_content(lower);
    let gap=theme::WORKFLOW_CARD_SLOT_GAP;
    let undo_width=theme::WORKFLOW_MENU_WIDTH.min(content.width().max(0.0));
    let undo=workflow_cell(content.right()-undo_width,undo_width,lower);
    let lamp_width=theme::WORKFLOW_SIGNAL_WIDTH.min((undo.left()-gap-content.left()).max(0.0));
    let signal=workflow_cell(content.left(),lamp_width,lower);
    let action_right=(undo.left()-gap).max(signal.right());
    let action_width=theme::WORKFLOW_CONTROL_WIDTH.min((action_right-signal.right()-gap).max(0.0));
    let action=workflow_cell(action_right-action_width,action_width,lower);
    workflow_signals(ui,signal,stages);
    let rect=workflow_control_rect(undo);
    let undo_response=crate::button::workflow_fixed_action(
        ui,workflow_widget_id("workflow-undo-button",id,in_preview),rect,
        crate::button::WorkflowFixedAction::PreviousStage,can_undo
    );
    undo_response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,can_undo,"이전 단계"));
    let undo_response=crate::ui_primitives::overflow_tooltip(undo_response,can_undo,"이전 단계");
    let undo_clicked=can_undo && (undo_response.clicked() || primary_release_inside(ui,rect));
    if undo_clicked{crate::floating_notice::action_rect(ui.ctx(),"reception.workflow",undo_response.rect);}
    if let Some(text)=button_text{
        let (response,clicked)=workflow_primary_at(
            ui,id,workflow_control_rect(action),text,enabled,in_preview
        );
        if clicked{crate::floating_notice::action_rect(ui.ctx(),"reception.workflow",response.rect);}
        (clicked,response.hovered(),undo_clicked)
    }else{(false,false,undo_clicked)}
}
/// Inactive action rectangles also belong to the controls, not the card surface.
pub(crate) fn workflow_card_background_clicked(card:&Response,id:&str,in_preview:bool)->bool{
    card.clicked() && !card.interact_pointer_pos().is_some_and(|pos|{
        ["workflow-menu-button","workflow-stage-button","workflow-undo-button"].into_iter().any(|kind|
            card.ctx.read_response(workflow_widget_id(kind,id,in_preview))
                .is_some_and(|control|control.rect.contains(pos)))
    })
}
pub(crate) fn workflow_summary(
    ui:&Ui,row:Rect,id:&str,shipments:usize,total:Option<i64>,vat:Option<&str>,
    in_preview:bool,payment_emphasis:bool
){
    let content=workflow_row_content(row);
    let ship_width=(content.width()*0.40).max(0.0);
    let shipping=workflow_cell(content.left(),ship_width,row);
    let price=workflow_cell(shipping.right(),(content.width()-ship_width).max(0.0),row);
    let shipping_text=format!("배송 {shipments}건");
    let amount=total.map(crate::display_format::display_won)
        .unwrap_or_else(||"금액 미확정".to_owned());
    workflow_compact_summary(ui,shipping,price,&shipping_text,&amount,
        vat,payment_emphasis,theme::TextState::value(total.is_some()),
        workflow_widget_id("workflow-shipping",id,in_preview),
        workflow_widget_id("workflow-money",id,in_preview));
}
/// Compact cards have an exact fixed extent, including the frame stroke.
pub(crate) fn compact_card_height()->f32{
    compact_band_height()+2.0*theme::SOFT_DIVIDER_WIDTH
}

/// Compact workflow money uses the shared semantic font and one-touch
/// geometry. The allocated price slot, rather than its text clip, bounds
/// the highlight so the currency suffix retains the same 4pt clearance.
fn workflow_compact_money(
    ui:&Ui,price:Rect,price_ink:Rect,bottom_y:f32,amount:&str,emphasis:bool,state:theme::TextState
)->bool{
    let color=if emphasis{crate::theme::one_touch_palette().text}else{theme::text_ink(theme::TextRole::Value,state)};
    let galley=ui.painter().layout_no_wrap(
        amount.to_owned(),typography::data_value_font(
            typography::DataValueKind::Money,typography::DataValueContext::CompactCard
        ),color
    );
    let pos=egui::pos2(price_ink.right()-galley.size().x,bottom_y-galley.size().y);
    let bounds=Rect::from_min_size(pos,galley.size());
    let highlight=crate::one_touch::value_rect(bounds,price);
    if emphasis{crate::one_touch::background(ui,highlight);}
    let clip=price_ink.intersect(ui.clip_rect());
    let clipped=text_exceeds_rect(galley.size(),clip);
    ui.painter().with_shared_clip(clip).galley(pos,galley,color);
    if emphasis{crate::one_touch::outline(ui,highlight);}
    clipped
}

/// Reserve the same top line for money and the same lower line for VAT.
fn workflow_compact_summary(ui:&Ui,shipping:Rect,price:Rect,shipping_text:&str,amount:&str,
    vat:Option<&str>,payment_emphasis:bool,state:theme::TextState,shipping_id:egui::Id,money_id:egui::Id){
    let bottom_y=price.top()+theme::WORKFLOW_SUMMARY_AMOUNT_BASELINE;

    let ship_galley=ui.painter().layout_no_wrap(
        shipping_text.to_owned(),
        egui::FontId::proportional(typography::WORKFLOW_VAT_FONT_SIZE),
        theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)
    );
    let shipping_clipped=crate::ui_primitives::text_exceeds_rect(ship_galley.size(),shipping.intersect(ui.clip_rect()));
    ui.painter().with_shared_clip(shipping).galley(
        egui::Pos2::new(shipping.left(),shipping.center().y-ship_galley.size().y/2.0),
        ship_galley,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)
    );
    crate::ui_primitives::overflow_region_tooltip(ui,shipping,
        shipping_id,shipping_clipped,shipping_text);

    // Keep the text clip and the highlight slot distinct; the common
    // renderer preserves the full currency padding within the price slot.
    let price_ink=price.shrink2(Vec2::new(theme::SPACE_4.min(price.width()/2.0),0.0));
    let money_clipped=workflow_compact_money(
        ui,price,price_ink,bottom_y,amount,payment_emphasis,state
    );
    if let Some(vat)=vat{
        let vat_galley=ui.painter().layout_no_wrap(
            vat.to_owned(),egui::FontId::proportional(typography::WORKFLOW_VAT_FONT_SIZE),
            theme::workflow_text_ink(theme::WorkflowTextRole::Vat)
        );
        ui.painter().with_shared_clip(price_ink).galley(
            egui::Pos2::new(price_ink.right()-vat_galley.size().x,bottom_y+theme::WORKFLOW_VAT_TOP_INSET),
            vat_galley,theme::workflow_text_ink(theme::WorkflowTextRole::Vat)
        );
    }
    crate::ui_primitives::overflow_region_tooltip(ui,price,
        money_id,money_clipped,amount);
}

/// Use the existing semantic numeric/body layout for shipment charges.
fn workflow_freight_text_job(text:&str,ink:Color32)->egui::text::LayoutJob{
    let mut parts=Vec::new();
    for (line_index,line) in text.split('\n').enumerate(){
        if line_index>0{parts.push(("\n",None));}
        for (index,part) in line.split(" / ").enumerate(){
            if index>0{parts.push((" / ",None));}
            if let Some(number)=part.strip_suffix("원"){
                parts.push((number,Some(typography::DataValueKind::Money)));
                parts.push(("원",None));
            }else{parts.push((part,None));}
        }
    }
    let mut job=typography::inline_body_values(&parts);
    for section in &mut job.sections{section.format.color=ink;}
    job
}

/// The expanded body is a shared list of shipment cards, not a fixed-column
/// table: products can use the full width below the recipient and freight.
pub(crate) fn workflow_details<R>(
    ui:&mut Ui,body:impl FnOnce(&mut Ui)->R
)->R{
    ui.add_space(theme::WORKFLOW_CARD_PADDING_Y);
    let result=ui.horizontal(|row|{
        crate::ui_layout::apply_spacing_role(row,crate::ui_layout::SpacingRole::ExplicitHorizontal);
        row.add_space(theme::WORKFLOW_CARD_PADDING_X);
        let width=(row.available_width()-theme::WORKFLOW_CARD_PADDING_X).max(0.0);
        row.vertical(|details|{
            details.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
            crate::ui_layout::apply_spacing_role(details,crate::ui_layout::SpacingRole::WorkflowDetail);
            body(details)
        }).inner
    }).inner;
    ui.add_space(theme::WORKFLOW_CARD_PADDING_Y);
    result
}
/// Native shipment rows share the SAME linked-preview fill, ink and inset
/// border as the source tokens, recipient values and item cells.
/// Orange remains reserved for an explicitly committed workflow selection.
/// The highlight is paint-only: no row height, width or scroll geometry changes.
fn shipment_row_fill(chosen:bool,previewed:bool)->egui::Color32{
    if chosen {
        // A confirmed choice must never be overwritten by a hover preview.
        theme::workflow_selected_row_fill()
    }else if previewed {
        theme::linked_preview_palette().fill
    }else {
        theme::surface_palette(theme::SurfaceRole::WorkflowDetailRow,theme::VisualState::Normal).fill
    }
}
/// Keep names and quantities separate without changing the projected item text.
fn workflow_product_parts(text:&str)->(&str,Option<&str>){
    match text.rsplit_once(" × "){
        Some((name,qty)) if qty=="?"||(!qty.is_empty()&&qty.bytes().all(|b|b.is_ascii_digit()))=>
            (name,Some(&text[name.len()+1..])),
        _=>(text,None),
    }
}

pub fn workflow_shipment_row(
    ui:&mut Ui,name:&str,products:&[String],chosen:bool,previewed:bool,freight:Option<&str>,freight_emphasis:bool
)->egui::Response{
    let fill=shipment_row_fill(chosen,previewed);
    let width=ui.available_width();
    let inset=theme::SPACE_8;
    let inner=(width-2.0*inset).max(0.0);
    let gap=theme::SPACE_8;
    let ink=if chosen{theme::workflow_text_ink(theme::WorkflowTextRole::SelectedRow)}
        else if previewed{theme::linked_preview_palette().text}else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)};
    let product_ink=if chosen{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)}else{ink};
    let freight_ink=if freight_emphasis{crate::theme::one_touch_palette().text}else{product_ink};
    let freight_text=format!("운임 {}",freight.unwrap_or("—"));
    let mut job=workflow_freight_text_job(&freight_text,freight_ink);
    job.wrap.max_width=inner*0.46;
    job.wrap.break_anywhere=true;
    let freight_galley=ui.fonts_mut(|fonts|fonts.layout_job(job));
    let name_width=(inner-freight_galley.size().x-gap).max(1.0);
    let name_galley=shipment_detail_product_galley(ui,name_width,name,ink);
    let head_height=name_galley.size().y.max(freight_galley.size().y);
    let fallback=["상품 확인".to_owned()];
    let products=if products.is_empty(){&fallback[..]}else{products};
    let mut entries=Vec::with_capacity(products.len());
    let mut entries_height=0.0;
    for item in products{
        let (label,qty)=workflow_product_parts(item);
        let quantity=qty.map(|q|ui.painter().layout_no_wrap(q.to_owned(),
            typography::data_value_font(
                typography::DataValueKind::Quantity,typography::DataValueContext::CompactCard),
            product_ink));
        let available=(inner-quantity.as_ref().map_or(0.0,|q|q.size().x+gap)).max(1.0);
        let label=shipment_detail_product_galley(ui,available,label,product_ink);
        let height=label.size().y.max(quantity.as_ref().map_or(0.0,|q|q.size().y));
        entries_height+=height;
        entries.push((label,quantity,height));
    }
    let header_spacing=2.0*theme::SPACE_4+theme::WORKFLOW_BAND_DIVIDER_HEIGHT;
    let (block,response)=ui.shared_allocate_exact_size(
        Vec2::new(width,2.0*inset+head_height+header_spacing+entries_height),Sense::hover()
    );
    if previewed && !chosen{
        crate::highlight::paint_parts(ui.painter(),block,crate::highlight::Geometry::Shipment,
            Some(fill),crate::highlight::palette(crate::highlight::Role::LinkedPreview).stroke);
    }else{
        paint_shipment_detail_surface(ui,block,fill,chosen);
    }
    let left=block.left()+inset;
    let right=block.right()-inset;
    let top=block.top()+inset;
    let header=Rect::from_min_max(Pos2::new(left,top),Pos2::new(right,top+head_height));
    let freight_x=right-freight_galley.size().x;
    let freight_slot=Rect::from_min_max(Pos2::new(freight_x-gap/2.0,top),header.max);
    let freight_bounds=Rect::from_min_size(
        Pos2::new(freight_x,header.center().y-freight_galley.size().y/2.0),freight_galley.size());
    // Preserve the text anchor, but hug the visible glyphs instead of the font's asymmetric line box.
    let ink_bounds=freight_galley.mesh_bounds.translate(freight_bounds.min.to_vec2());
    let freight_ink_bounds=if ink_bounds.is_positive(){ink_bounds}else{freight_bounds};
    let freight_highlight_slot=Rect::from_min_max(
        Pos2::new(freight_slot.left(),block.top()),
        Pos2::new(block.right(),header.bottom()+theme::SPACE_4));
    let highlight=crate::one_touch::value_rect(freight_ink_bounds,freight_highlight_slot);
    if freight_emphasis{crate::one_touch::background(ui,highlight);}
    paint_table_galley(ui,freight_slot,freight_x,freight_galley,freight_ink);
    if freight_emphasis{crate::one_touch::outline(ui,highlight);}
    paint_table_galley(ui,workflow_cell(left,name_width,header),left,name_galley,ink);

    let divider=Rect::from_min_size(Pos2::new(left,header.bottom()+theme::SPACE_4),
        Vec2::new(inner,theme::WORKFLOW_BAND_DIVIDER_HEIGHT));
    crate::card::paint_workflow_band_divider(ui,divider);
    let mut y=header.bottom()+header_spacing;
    for (label,qty,height) in entries{
        let line=Rect::from_min_size(Pos2::new(left,y),Vec2::new(inner,height));
        let label_width=inner-qty.as_ref().map_or(0.0,|g|g.size().x+gap);
        paint_table_galley(ui,workflow_cell(left,label_width,line),left,label,product_ink);
        if let Some(qty)=qty{
            let x=right-qty.size().x;
            paint_table_galley(ui,Rect::from_min_size(Pos2::new(x,y),qty.size()),x,qty,product_ink);
        }
        y+=height;
    }
    response
}

#[cfg(test)]
mod workflow_freight_typography_tests{
    use super::*;
    #[test]
    fn freight_uses_semantic_money_and_stable_layout_in_both_states(){
        let text="4,000원 / —";
        let regular=workflow_freight_text_job(text,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
        let emphasized=workflow_freight_text_job(text,crate::theme::one_touch_palette().text);
        assert_eq!(regular.text,text);
        assert_eq!(regular.sections.len(),emphasized.sections.len());
        let money=typography::data_value_font(typography::DataValueKind::Money,typography::DataValueContext::CompactCard);
        assert_eq!(regular.sections[0].format.font_id,money);
        assert_eq!(regular.sections[0].format.line_height,Some(22.0));
        assert_eq!(regular.sections[1].format.font_id.family,egui::FontFamily::Proportional);
        for (a,b) in regular.sections.iter().zip(&emphasized.sections){
            assert_eq!(a.byte_range,b.byte_range);
            assert_eq!(a.format.font_id,b.format.font_id);
            assert_eq!(a.format.line_height,b.format.line_height);
        }
        let cod=workflow_freight_text_job("착불",theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
        assert_eq!(cod.sections[0].format.font_id.family,egui::FontFamily::Proportional);
    }
}

/// Native row IDs retain the original confirmed and pending identities.
#[derive(Clone,Copy)]
pub(crate) enum WorkflowShipmentTarget<'a>{
    Confirmed{shipment_id:&'a str,in_preview:bool},
    Pending{draft_id:&'a str,index:usize,in_preview:bool},
}
/// Consume the actual painted row rectangle, not a screen-local estimate.
pub(crate) fn workflow_shipment_hit(
    ui:&mut Ui,row:&Response,target:WorkflowShipmentTarget<'_>,
    hover_enabled:bool,chosen:bool,previewed:bool
)->Response{
    let id=match target{
        WorkflowShipmentTarget::Confirmed{shipment_id,in_preview}=>
            Id::new(("workflow-shipment",shipment_id,in_preview)),
        WorkflowShipmentTarget::Pending{draft_id,index,in_preview}=>
            Id::new(("pending-reception-row",draft_id,index,in_preview)),
    };
    let response=ui.interact(row.rect,id,Sense::click());
    #[cfg(test)]
    crate::ui_test_support::record_control_response(
        match target{
            WorkflowShipmentTarget::Confirmed{..}=>"workflow shipment row",
            WorkflowShipmentTarget::Pending{..}=>"pending shipment row",
        },&response,ui.clip_rect(),None
    );
    if hover_enabled{workflow_shipment_hover(ui,&response,chosen,previewed);}
    response
}

/// Same state precedence in draft bundles and confirmed orders.
fn workflow_shipment_hover(ui:&Ui,response:&Response,chosen:bool,previewed:bool){
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("workflow shipment",response.rect,ui.clip_rect());
    if !chosen && !previewed{
        // The common hover painter already records the action origin.
        crate::button::paint_button_hover(ui,response,crate::highlight::Geometry::Control);
    }else{
        crate::floating_notice::remember_response(ui.ctx(),response);
    }
}

#[cfg(test)]
mod compact_card_rendering_tests{
    use super::*;

    #[test]
    fn workflow_details_start_with_the_shipment_not_a_spacer_or_caption(){
        use crate::ui_test_support::{painted_text_rects,test_context};
        let ctx=test_context();
        let mut inset=0.0;
        let output=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let top=ui.cursor().top();
                workflow_details(ui,|details|{
                    inset=details.cursor().top()-top;
                    details.label(typography::form_control_label("합성 수취인"));
                });
            });
        });
        assert!(painted_text_rects(&output,"수취인 및 품목").is_empty());
        assert_eq!(painted_text_rects(&output,"합성 수취인").len(),1);
        assert!((inset-theme::WORKFLOW_CARD_PADDING_Y).abs()<=0.5,"unexpected title slot: {inset}");
    }
    #[test]
    fn dealer_unconfirmed_is_empty_and_order_review_activates_first_lamp(){
        let empty=(egui::Color32::TRANSPARENT,egui::Color32::from_gray(124));
        let pending=(egui::Color32::from_gray(51),egui::Color32::from_gray(85));
        let current=(egui::Color32::from_rgb(233,154,53),egui::Color32::from_rgb(245,183,96));
        let done=(egui::Color32::from_rgb(73,166,106),egui::Color32::from_rgb(105,198,136));
        assert_eq!(empty.0,egui::Color32::TRANSPARENT);
        assert!(empty.1.r().saturating_sub(theme::surface_palette(theme::SurfaceRole::WorkflowSignalBlock,theme::VisualState::Normal).fill.r())>=80);
        for index in 0..STEP_NAMES.len(){
            assert_eq!(workflow_signal_palette(None,index),empty);
            assert_eq!(workflow_signal_palette(Some([false;4]),index),
                if index==0{current}else{empty});
            assert_eq!(workflow_signal_palette(Some([true,false,false,false]),index),
                if index==0{done}else if index==1{current}else{pending});
        }
    }

    #[test]
    fn independent_approved_stages_keep_their_green_lamps(){
        let done=(egui::Color32::from_rgb(73,166,106),egui::Color32::from_rgb(105,198,136));
        let current=(egui::Color32::from_rgb(233,154,53),egui::Color32::from_rgb(245,183,96));
        let stages=Some([false,false,true,true]);
        assert_eq!(workflow_signal_palette(stages,0),current);
        assert_eq!(workflow_signal_palette(stages,2),done);
        assert_eq!(workflow_signal_palette(stages,3),done);
    }

    #[test]
    fn primary_release_fallback_recovers_a_click_on_the_topmost_button_layer(){
        let ctx=egui::Context::default();
        let pos=Pos2::new(120.0,100.0);
        let rect=Rect::from_center_size(pos,Vec2::new(80.0,30.0));
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(400.0,300.0));
        let mut press=egui::RawInput::default();
        press.screen_rect=Some(screen);
        press.events=vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed:true,
                modifiers:egui::Modifiers::default()
            }
        ];
        let _=ctx.run(press,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let _=primary_release_inside(ui,rect);
            });
        });
        let mut release=egui::RawInput::default();
        release.screen_rect=Some(screen);
        release.events=vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed:false,
                modifiers:egui::Modifiers::default()
            }
        ];
        let mut detected=false;
        let _=ctx.run(release,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                detected=primary_release_inside(ui,rect);
            });
        });
        assert!(detected,"a primary-button release inside the active control layer must be recovered");
    }

    #[test]
    fn rendered_bundle_keeps_money_and_actions_at_same_coordinates_in_preview_and_all_vat_modes(){
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(600.0,400.0));
        for width in [310.0,394.0,480.0]{
            let mut baseline=None;
            for in_preview in [false,true]{
                for vat in [None,Some("부가세 포함"),Some("부가세 일부 포함")]{
                    let ctx=crate::ui_test_support::test_context();
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            ui.set_width(width);
                            let (top,summary,strip)=workflow_compact_rows(ui);
                            workflow_header(ui,top,"fixture","가상 거래처",true,in_preview,true,true,false);
                            workflow_summary(ui,summary,"fixture",1,Some(3_765_000),vat,in_preview,false);
                            workflow_action_line(ui,strip,"fixture",Some([false;4]),Some("주문 확인 완료"),true,true,in_preview);
                        });
                    });
                    let text=|label:&str|output.shapes.iter().find_map(|shape|match &shape.shape{
                        egui::Shape::Text(t) if t.galley.text()==label=>
                            Some((Rect::from_min_size(t.pos,t.galley.size()),shape.clip_rect)),
                        _=>None
                    }).expect("expected painted label");
                    let stage=ctx.read_response(workflow_widget_id("workflow-stage-button","fixture",in_preview)).unwrap().rect;
                    let undo=ctx.read_response(workflow_widget_id("workflow-undo-button","fixture",in_preview)).unwrap().rect;
                    assert_eq!(stage.center().y,undo.center().y);
                    assert_eq!(undo.left()-stage.right(),theme::WORKFLOW_CARD_SLOT_GAP);
                    let money=text("3,765,000원").0;
                    let action=text("주문 확인 완료").0;
                    let lamp=output.shapes.iter().find_map(|shape|match &shape.shape{
                        egui::Shape::Rect(r) if r.fill==workflow_signal_palette(Some([false;4]),0).0=>Some(r.rect),
                        _=>None
                    }).expect("first lamp is painted");
                    assert_eq!(lamp.size(),Vec2::new(theme::WORKFLOW_SIGNAL_SIZE,theme::WORKFLOW_SIGNAL_HEIGHT));
                    assert!(lamp.right()<action.left());
                    assert!((lamp.center().y-action.center().y).abs()<1.0);
                    assert!(money.bottom()<lamp.top());
                    if let Some(vat)=vat{
                        let (ink,clip)=text(vat);
                        assert!(clip.expand(0.5).contains_rect(ink));
                        assert!((ink.right()-money.right()).abs()<0.1&&ink.top()>money.bottom());
                    }
                    let geometry=(money,action,lamp);
                    if let Some(before)=baseline{assert_eq!(before,geometry);}
                    else{baseline=Some(geometry);}
                }
            }
        }
    }

    #[test]
    fn overflow_menu_keeps_management_and_delete_without_undo(){
        use egui::{Event,PointerButton,Modifiers};
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(600.0,400.0));
        for (preview,draft,delete,label,expected) in [
            (false,true,true,"묶음 관리",BundleAction::Manage),
            (true,true,true,"발주서 삭제",BundleAction::Delete),
            (true,false,true,"묶음 삭제",BundleAction::Delete),
        ]{
            let ctx=crate::ui_test_support::test_context();
            let draw=|events:Vec<Event>|{
                let mut action=None;
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(394.0);
                        let (top,_,_)=workflow_compact_rows(ui);
                        action=workflow_header(ui,top,"menu-fixture","가상 거래처",false,preview,delete,draft,false).action;
                    });
                });
                let labels=output.shapes.iter().filter_map(|shape|match &shape.shape{
                    egui::Shape::Text(t)=>Some((t.galley.text().to_owned(),t.pos+t.galley.size()/2.0)),
                    _=>None
                }).collect::<Vec<_>>();
                (action,labels)
            };
            let click=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            draw(vec![]);
            draw(vec![]);
            let more=ctx.read_response(workflow_menu_button_id("menu-fixture",preview))
                .expect("visible menu button").rect.center();
            draw(vec![Event::PointerMoved(more),click(more,true)]);
            assert_eq!(draw(vec![click(more,false)]).0,None);
            draw(vec![]);
            let (_,labels)=draw(vec![]);
            assert!(labels.iter().any(|(text,_)|text=="묶음 관리"));
            assert!(!labels.iter().any(|(text,_)|text=="이전 단계"));
            let item=labels.into_iter().find(|(text,_)|text==label).unwrap().1;
            draw(vec![Event::PointerMoved(item),click(item,true)]);
            assert_eq!(draw(vec![click(item,false)]).0,Some(expected));
        }
    }

    #[test]
    fn whole_card_click_selects_without_stealing_stage_or_disabled_undo(){
        use egui::{Event,PointerButton,Modifiers};
        let ctx=crate::ui_test_support::test_context();
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(600.0,400.0));
        let mut blank=Pos2::ZERO;
        let mut draw=|events:Vec<Event>|{
            let mut outcome=(false,false);
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(394.0);
                    let card=crate::card::workflow_group_card(ui,false,false,Some(("pending","surface")),|ui|{
                        let (_,summary,strip)=workflow_compact_rows(ui);
                        blank=summary.center();
                        workflow_action_line(ui,strip,"surface",Some([false;4]),Some("Confirm"),true,false,false).0
                    });
                    outcome=(workflow_card_background_clicked(&card.response,"surface",false),card.inner);
                });
            });
            (outcome,blank)
        };
        draw(vec![]);
        let (_,blank)=draw(vec![]);
        let stage=ctx.read_response(workflow_widget_id("workflow-stage-button","surface",false)).unwrap().rect.center();
        let undo=ctx.read_response(workflow_widget_id("workflow-undo-button","surface",false)).unwrap().rect.center();
        for (pos,expected) in [(blank,(true,false)),(stage,(false,true)),(undo,(false,false))]{
            let click=|pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            draw(vec![Event::PointerMoved(pos),click(true)]);
            assert_eq!(draw(vec![click(false)]).0,expected);
        }
    }

    #[test]
    fn undo_arrow_dispatches_only_when_enabled_in_card_and_preview(){
        use egui::{Event,PointerButton,Modifiers};
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(600.0,400.0));
        for (preview,enabled) in [(false,false),(false,true),(true,false),(true,true)]{
            let ctx=crate::ui_test_support::test_context();
            let draw=|events:Vec<Event>|{
                let mut action=(false,false,false);
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(310.0);
                        let (_,_,strip)=workflow_compact_rows(ui);
                        action=workflow_action_line(ui,strip,"undo-fixture",Some([true,false,false,false]),
                            Some("운임 적용 완료"),true,enabled,preview);
                    });
                });
                action
            };
            draw(vec![]);
            draw(vec![]);
            let pos=ctx.read_response(workflow_widget_id("workflow-undo-button","undo-fixture",preview))
                .unwrap().rect.center();
            let click=|pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            assert_eq!(draw(vec![Event::PointerMoved(pos),click(true)]),(false,false,false));
            assert_eq!(draw(vec![click(false)]),(false,false,enabled));
        }
    }

    #[test]
    fn compact_amount_hover_uses_common_padding_without_moving_text(){
        fn render(hover:bool,total:i64,vat:Option<&str>)->(Rect,Option<Rect>){
            let ctx=egui::Context::default();
            typography::install(&ctx);
            theme::install(&ctx);
            let output=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let (lower,_)=ui.shared_allocate_exact_size(
                        Vec2::new(420.0,theme::WORKFLOW_SUMMARY_HEIGHT),egui::Sense::hover());
                    workflow_summary(ui,lower,"synthetic",1,Some(total),vat,false,hover);
                });
            });
            let amount=crate::display_format::display_won(total);
            let ink=output.shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Text(t) if t.galley.text()==amount.as_str()=>
                    Some(Rect::from_min_size(t.pos,t.galley.size())),
                _=>None
            }).expect("visible compact amount");
            let frame=output.shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Rect(r) if r.stroke.color==theme::one_touch_palette().border
                    && r.stroke.width==theme::ONE_TOUCH_BORDER_WIDTH=>Some(r.rect),
                _=>None
            });
            (ink,frame)
        }
        for total in [3_000,3_775_000,12_345_678]{
            let (normal,none)=render(false,total,None);
            let (hover,frame)=render(true,total,Some("부가세 일부 포함"));
            assert!(none.is_none());
            assert_eq!(normal,hover);
            assert_eq!(frame.unwrap(),hover.expand(theme::SPACE_4));
        }
    }

}

#[cfg(test)]
mod linked_highlight_palette_tests {
    use super::*;
    #[test]
    fn preview_row_matches_linked_source_recipient_and_item_palette() {
        assert_eq!(shipment_row_fill(false,true),theme::linked_preview_palette().fill);
        assert_ne!(shipment_row_fill(true,true),theme::linked_preview_palette().fill);
        assert_eq!(shipment_row_fill(false,false),theme::surface_palette(theme::SurfaceRole::WorkflowDetailRow,theme::VisualState::Normal).fill);
        assert_eq!(crate::source_highlight::ACTIVE_BORDER_WIDTH,2.0);
    }

    #[test]
    fn shared_selection_palette_preserves_selection_geometry_and_white_buttons() {
        use egui::Color32;
        assert_eq!(theme::selected_palette().border,Color32::from_rgb(245,158,11));
        assert_eq!(crate::highlight::palette(crate::highlight::Role::Selected).stroke.unwrap().color,theme::selected_palette().border);
        let selected_card=theme::workflow_card_palette(true,false);
        let preview_card=theme::workflow_card_palette(false,true);
        assert_eq!(selected_card.border,theme::ReviewTone::Action.review_card_palette().1);
        assert_eq!(preview_card.border,theme::ReviewTone::Info.review_card_palette().1);
        assert_ne!(selected_card.fill,preview_card.fill);
        // The backdrop must stay darker than editable controls for visible separation.
        assert_ne!(theme::surface_palette(theme::SurfaceRole::WorkflowCard,theme::VisualState::Normal).fill,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill);
        assert_ne!(theme::surface_palette(theme::SurfaceRole::WorkflowCard,theme::VisualState::Normal).fill,theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill);
        assert_eq!(theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill,Color32::from_rgb(18,18,20));
        assert_eq!(theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill,Color32::from_rgb(22,22,24));
        assert_eq!(theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill,Color32::from_rgb(42,42,44));
        assert_eq!(theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Normal).fill,Color32::from_rgb(44,44,46));
        assert_eq!(shipment_row_fill(true,false),Color32::from_rgb(48,42,34));
        let selected=crate::card::workflow_shipment_row_frame(shipment_row_fill(true,false),true);
        let normal=crate::card::workflow_shipment_row_frame(shipment_row_fill(false,false),false);
        assert_eq!(selected.fill,Color32::from_rgb(48,42,34));
        assert_eq!(selected.stroke.color,Color32::TRANSPARENT);
        assert_eq!(normal.stroke.color,theme::border_ink(theme::BorderRole::Divider));
        assert_eq!(selected.stroke.width,normal.stroke.width);
        assert_eq!(selected.inner_margin,normal.inner_margin);
        assert_eq!(selected.corner_radius,normal.corner_radius);
        assert_eq!(theme::workflow_text_ink(theme::WorkflowTextRole::SelectedRow),Color32::from_rgb(244,214,162));
        assert_eq!(shipment_row_fill(true,true),shipment_row_fill(true,false));
        assert_eq!(theme::ReviewTone::Action.palette(),(
            theme::selected_palette().fill,Color32::from_rgb(245,158,11),
            Color32::from_rgb(255,228,188),Color32::from_rgb(217,188,152)
        ));
        assert_eq!(theme::source_block_palette(theme::SourceBlockRole::ManualUnassigned).fill,Color32::from_rgb(214,214,214));
        assert_eq!(theme::primary_action_colors().0,Color32::WHITE);
    }
}


#[cfg(test)]
mod shipment_hit_contract_tests{
    use super::*;
    #[test]
    fn native_hit_consumes_painted_row_and_preserves_distinct_ids(){
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let row=workflow_shipment_row(ui,"수취인",&["상품 × 1".to_owned()],false,false,Some("4,000원"),false);
                let confirmed=workflow_shipment_hit(ui,&row,WorkflowShipmentTarget::Confirmed{shipment_id:"same",in_preview:false},false,false,false);
                assert_eq!(confirmed.rect,row.rect);
                assert_eq!(confirmed.id,Id::new(("workflow-shipment","same",false)));
                let row=workflow_shipment_row(ui,"수취인",&["상품 × 1".to_owned()],true,true,Some("4,000원"),false);
                let pending=workflow_shipment_hit(ui,&row,WorkflowShipmentTarget::Pending{draft_id:"same",index:0,in_preview:true},false,true,true);
                assert_eq!(pending.rect,row.rect);
                assert_eq!(pending.id,Id::new(("pending-reception-row","same",0usize,true)));
                assert_ne!(confirmed.id,pending.id);
                assert_eq!(confirmed.rect.size(),pending.rect.size());
            });
        });
    }
}
