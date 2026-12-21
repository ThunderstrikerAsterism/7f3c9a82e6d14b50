//! Shared card surfaces, measured layout and reusable card content profiles.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use eframe::egui::{self,Align,Color32,Frame,Layout,Rect,Stroke,Ui,UiBuilder,Vec2};
use crate::{theme,typography};
use crate::theme::{
    bordered_surface, role_surface_frame, surface_palette, ReviewTone, SurfaceRole,
    VisualState, CONTROL_RADIUS, FRAME_STROKE_WIDTH, FREIGHT_SUMMARY_PADDING_X,
    FREIGHT_SUMMARY_PADDING_Y, MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING,
    ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS, PANEL_RADIUS, RECEPTION_PANE_PADDING_Y,
    SECTION_PADDING, SECTION_RADIUS, SPACE_12, SPACE_4, SPACE_8, WORKFLOW_CARD_RADIUS,
    WORKFLOW_DETAIL_ROW_PADDING_X,
};
use crate::scrollbar::{scroll_area,ScrollAxes};
#[cfg(test)]
use crate::ui_test_support::record;
/// Height policy for reusable card groups. Content fitting is the default;
/// growing to a sibling or viewport is always an explicit choice.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) enum CardHeightPolicy {
    #[default]
    FitContent,
    MatchTallest,
    FillAvailable,
}
impl CardHeightPolicy {
    pub(crate) fn resolve(self,natural:f32,tallest:f32,available:f32)->f32{
        match self {
            Self::FitContent=>natural,
            Self::MatchTallest=>natural.max(tallest),
            Self::FillAvailable if available.is_finite()=>natural.max(available),
            Self::FillAvailable=>natural,
        }
    }
}

/// Single owner for vertical expansion of a card or its aligned content.
/// The target is a minimum, not a maximum: long content must never clip.
/// FitContent does not reserve unused vertical space.
pub(crate) fn apply_height_policy(ui:&mut Ui,policy:CardHeightPolicy,target:f32){
    let used=ui.min_rect();
    let natural=used.height();
    let height=policy.resolve(natural,target,target);
    if height>natural{
        // egui 0.33 Placer::set_min_height measures from the next widget
        // position, not the start of the used region. After rendering,
        // passing a total height there adds another full-height tail.
        // Expand to the absolute bottom instead; this never moves or
        // reruns the controls, and repeated applications are idempotent.
        let target=crate::ui_layout::geometry::aligned_rect(Rect::from_min_max(used.min,egui::pos2(used.right(),used.top()+height)));
        ui.expand_to_include_y(target.bottom());
    }
}

use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt};

/// Width arithmetic for the outer card, its horizontal frame insets and
/// optional scrollbar reservation. Preserve caller-approved minimum widths.
pub(crate) fn inner_width_for_insets(
    outer:f32,left:f32,right:f32,stroke:f32,reserve:f32,minimum:f32,
)->f32{
    (outer-left-right-2.0*stroke-reserve).max(minimum)
}
pub(crate) fn remaining_column_width(total:f32,occupied:f32,gap:f32)->f32{
    total-occupied-gap
}
pub(crate) fn fixed_and_remaining_columns(
    total:f32,fixed:f32,gap:f32,remaining_min:f32,
)->Option<(f32,f32)>{
    let remaining=remaining_column_width(total,fixed,gap);
    if remaining<remaining_min{return None;}
    Some((fixed,remaining))
}

/// Render each card once in an independent top-aligned, content-sized UI.
/// Finalize the shared frame only after all natural heights are known.
/// A zero-height soft layout bound prevents the scroll viewport or sibling
/// from becoming an accidental minimum; widgets may grow it as needed.
/// No previous-frame cache or second execution of interactive contents.
pub(crate) fn parallel_frames(
    ui:&mut Ui,widths:&[f32],gap:f32,frame:Frame,policy:CardHeightPolicy,
    mut contents:impl FnMut(usize,&mut Ui),
)->Vec<Rect>{
    if widths.is_empty(){return Vec::new();}
    let origin=ui.available_rect_before_wrap().min;
    let available=ui.available_height();
    let mut x=origin.x;
    let mut prepared=Vec::with_capacity(widths.len());
    for (index,&width) in widths.iter().enumerate(){
        let width=width.max(1.0);
        let rect=crate::ui_layout::geometry::aligned_rect(Rect::from_min_size(egui::pos2(x,origin.y),Vec2::new(width,0.0)));
        let mut column=ui.new_child(UiBuilder::new()
            .id_salt(("parallel-card",index))
            .aligned_max_rect(rect)
            .layout(Layout::top_down(Align::Min)));
        column.spacing_mut().item_spacing.y=0.0;
        column.apply_shared_width(CardWidthPolicy::Fixed,rect.width());
        let mut card=frame.clone().begin(&mut column);
        let inner_width=card.content_ui.available_width().max(1.0);
        card.content_ui.apply_shared_width(CardWidthPolicy::FillAvailable,inner_width);
        contents(index,&mut card.content_ui);
        let natural=card.content_ui.min_rect().height();
        prepared.push((column,card,natural));
        x+=width+gap;
    }
    let tallest=prepared.iter().map(|(_,_,height)|*height).fold(0.0_f32,f32::max);
    // The frame includes margins and stroke; the policy resolves body height.
    let mut rects=Vec::with_capacity(prepared.len());
    let mut bounds=Rect::NOTHING;
    for (mut column,mut card,natural) in prepared{
        let overhead=card.frame.total_margin().sum().y;
        let target=policy.resolve(natural,tallest,(available-overhead).max(0.0));
        apply_height_policy(&mut card.content_ui,policy,target);
        let rect=card.end(&mut column).rect;
        bounds=bounds.union(rect);
        rects.push(rect);
    }
    ui.advance_cursor_after_rect(bounds);
    rects
}

fn workflow_group_card_frame(selected:bool,preview:bool)->Frame{
    let palette=theme::workflow_card_palette(selected,preview);
    bordered_surface(palette.fill,palette.border,WORKFLOW_CARD_RADIUS).inner_margin(0)
}
pub(crate) fn workflow_shipment_row_frame(fill:Color32,chosen:bool)->Frame{
    // Keep the existing stroke width and inner margin in every state.
    bordered_surface(fill,surface_palette(SurfaceRole::WorkflowDetailRow,if chosen{VisualState::Selected}else{VisualState::Normal}).border,ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS as u8)
        .inner_margin(egui::Margin::symmetric(
            WORKFLOW_DETAIL_ROW_PADDING_X as i8,SPACE_4 as i8
        ))
}
pub(crate) fn settings_help_surface_frame()->Frame{
    role_surface_frame(SurfaceRole::Input,VisualState::Normal,CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(SPACE_12 as i8,SPACE_12 as i8))
}

/// Compact ancestor-path surface in the category explorer. Its stronger
/// BORDER outline is intentional; do not replace it with the softer modal
/// nested-frame stroke.
pub(crate) fn category_ancestor_frame()->Frame{
    role_surface_frame(SurfaceRole::Input,VisualState::Normal,CONTROL_RADIUS)
        .inner_margin(SPACE_8)
}

pub(crate) fn section_frame() -> Frame {
    role_surface_frame(SurfaceRole::Section,VisualState::Normal,SECTION_RADIUS).inner_margin(SECTION_PADDING)
}

/// Full-height master table cards keep the same 12pt interior clearance on
/// all four sides. Row rendering ends above the bottom inset; the scrollbar
/// rail is independent and remains visually centered in that inset rather
/// than touching the outer border. Only the two single-table masters use it.
pub(crate) fn management_master_table_frame()->Frame{
    section_frame().inner_margin(egui::Margin{
        left:SECTION_PADDING as i8,
        right:SECTION_PADDING as i8,
        top:SECTION_PADDING as i8,
        bottom:MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING as i8,
    })
}

/// Overview card keeps the shared frame identity with proportional padding.
/// Only the freight KPI's vertical inset differs from standard section cards.
pub(crate) fn freight_summary_frame() -> Frame {
    role_surface_frame(SurfaceRole::Summary,VisualState::Normal,PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(
            FREIGHT_SUMMARY_PADDING_X as i8, FREIGHT_SUMMARY_PADDING_Y as i8
        ))
}

pub(crate) fn review_issue_frame(tone: ReviewTone) -> Frame {
    let (background, border, _, _) = tone.review_card_palette();
    let frame = bordered_surface(background, border, CONTROL_RADIUS);
    match tone {
        ReviewTone::Action | ReviewTone::Info =>
            frame.inner_margin(egui::Margin::symmetric(14,13)),
        _ => frame.inner_margin(egui::Margin::same(SPACE_8 as i8)),
    }
}

/// Fill the available row width rather than sizing the notice to its text.
/// The frame owns its insets; the parent owns scrolling and clipping.
pub(crate) fn review_issue_card(ui: &mut Ui, tone: ReviewTone, add_contents: impl FnOnce(&mut Ui)) {
    review_issue_frame(tone).show(ui, |content| {
        let width=content.available_width().max(0.0);
        content.apply_shared_width(CardWidthPolicy::FillAvailable,width);
        add_contents(content);
    });
}

/// The candidate count describes the list; the non-interactive badge describes
/// the shipping address. Keep the two on one row when the review pane fits them.
pub(crate) fn review_address_candidate_heading(ui: &mut Ui, count: usize) {
    crate::ui_primitives::section_divider(ui);
    let count=format!("{count}건");
    let heading=|ui:&mut Ui|{
        ui.add(egui::Label::new(typography::subsection_heading("주소 후보")));
        ui.add(egui::Label::new(typography::caption(&count).color(theme::review_address_support_ink())));
    };
    let badge=|ui:&mut Ui|{
        let palette=theme::review_address_status_surface();
        bordered_surface(palette.fill,palette.border,5)
            .inner_margin(egui::Margin::symmetric(8,2)).show(ui,|content|{
                content.add(egui::Label::new(typography::caption("배송지 미확정")
                    .strong().color(ReviewTone::Action.review_card_palette().2)).wrap());
            });
    };
    if ui.available_width()>=216.0{
        ui.horizontal(|row|{
            heading(row);
            row.with_layout(Layout::right_to_left(Align::Center),badge);
        });
    }else{
        ui.horizontal_wrapped(heading);
        badge(ui);
    }
}

pub(crate) fn review_address_shared_lot(ui:&mut Ui, lot:&str){
    ui.add(egui::Label::new(typography::caption(&format!("공통 지번 {lot}"))
        .color(theme::review_address_support_ink())).wrap());
}

/// Address evidence stays visually separate from the main warning.
pub(crate) fn review_address_candidate(ui: &mut Ui, postcode:&str, title: &str, metadata: &str) {
    let palette=theme::review_address_candidate_surface();
    bordered_surface(palette.fill,palette.border,CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(9,6)).show(ui,|content|{
            let width=content.available_width().max(0.0);
            content.apply_shared_width(CardWidthPolicy::FillAvailable,width);
            if postcode.is_empty(){
                record_heading(content,title,metadata);
            }else{
                content.horizontal(|row|{
                    row.add(egui::Label::new(typography::caption(&format!("({postcode})"))
                        .color(theme::review_address_support_ink())));
                    row.add(egui::Label::new(typography::subsection_heading(title)).wrap());
                });
                if !metadata.is_empty(){
                    content.add(egui::Label::new(typography::caption(metadata)).wrap());
                }
            }
        });
}

pub(crate) fn review_address_lead(ui: &mut Ui, tone: ReviewTone, title: &str, reason: &str) {
    ui.add(egui::Label::new(typography::review_title(title,tone).size(20.0)).wrap());
    review_detail_line(ui,tone,reason);
}

/// A record identity must remain readable independently of its metadata
/// or actions. Both lines use the available content width and can wrap.
pub(crate) fn record_heading(ui:&mut Ui,title:&str,metadata:&str){
    ui.add(egui::Label::new(typography::subsection_heading(title)).wrap());
    if !metadata.is_empty(){ui.add(egui::Label::new(typography::caption(metadata)).wrap());}
}

/// The same title/detail hierarchy is used for all ordinary review messages.
/// Supplemental detail lines may follow when the business issue requires it.
pub(crate) fn review_message<'a>(ui:&mut Ui,tone:ReviewTone,title:&str,details:impl IntoIterator<Item=&'a str>){
    ui.add(egui::Label::new(typography::review_title(title,tone)).wrap());
    for detail in details{review_detail_line(ui,tone,detail);}
}
pub(crate) fn review_detail_line(ui:&mut Ui,tone:ReviewTone,detail:&str){
    ui.add(egui::Label::new(typography::review_detail(detail,tone)).wrap());
}

/// Unbordered preview surface for generated or copy-ready text. Keep the
/// INPUT fill and 12pt inset shared instead of rebuilding a local Frame.
pub(crate) fn preview_surface_frame()->Frame{
    // Match the editable message frame's normal geometry, but remain passive.
    theme::role_surface_frame(SurfaceRole::Input,VisualState::Normal,theme::CONTROL_RADIUS)
        .inner_margin(SPACE_12 as i8)
}

/// Reusable absolute-layout panel with a fixed title band and an
/// independently scrolling body. The caller supplies approved geometry and
/// stable IDs; clipping, frame paint, title placement and scroll ownership
/// remain identical across detail dashboards.
pub(crate) fn fixed_scroll_panel(
    ui:&mut Ui,
    rect:Rect,
    title:&str,
    heading_id:impl std::hash::Hash,
    scroll_id:impl std::hash::Hash,
    inset:Vec2,
    title_height:f32,
    title_to_body_gap:f32,
    body:impl FnOnce(&mut Ui),
){
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    if rect.width()<2.0||rect.height()<2.0{return;}
    ui.painter().rect(
        rect,theme::CONTROL_RADIUS as f32,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill,
        Stroke::new(theme::FRAME_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Divider)),
        egui::StrokeKind::Inside
    );
    let inner=rect.shrink2(inset);
    let parent_clip=ui.clip_rect();
    let title_rect=Rect::from_min_size(
        inner.min,Vec2::new(
            inner.width(),(title_height-title_to_body_gap).max(0.0)
        )
    );
    let scroll_rect=Rect::from_min_max(
        egui::pos2(inner.left(),inner.top()+title_height),inner.max
    );
    let title_rect=crate::ui_layout::geometry::aligned_rect(title_rect);
    let scroll_rect=crate::ui_layout::geometry::aligned_rect(scroll_rect);
    ui.scope_builder(UiBuilder::new()
        .id_salt(heading_id)
        .aligned_max_rect(title_rect)
        .layout(Layout::top_down(Align::Min)),|heading|{
            heading.restrict_shared_clip(title_rect.intersect(parent_clip));
            heading.label(typography::section_heading(title));
        });
    ui.scope_builder(UiBuilder::new()
        .id_salt(scroll_id)
        .aligned_max_rect(scroll_rect)
        .layout(Layout::top_down(Align::Min)),|content|{
            content.restrict_shared_clip(scroll_rect.intersect(parent_clip));
            content.apply_shared_width(CardWidthPolicy::Fixed,scroll_rect.width());
            content.spacing_mut().item_spacing.y=0.0;
            scroll_area(ScrollAxes::Vertical)
                .id_salt("fixed-scroll-panel")
                .max_height(scroll_rect.height().max(1.0))
                .auto_shrink([false,false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                )
                .show(content,|scroll|{
                    scroll.spacing_mut().item_spacing.y=theme::SPACE_4;
                    body(scroll);
                });
        });
}

/// Reserve a management page's approved primary-card footprint before its
/// asynchronous data source is ready. Its real content can replace this
/// placeholder without moving the top edge of the card or lower page slots.
pub(crate) fn management_pending_primary_card(ui:&mut Ui)->Rect{
    let min_height=management_master_table_card_min_inner_height(ui);
    measured_management_master_card(ui,|panel|{
        fill_management_primary_card(panel,min_height);
    }).response.rect
}

/// Shared numeric KPI card used by the two approved management masters
/// and any other page copying their heading / tabs / KPI hierarchy.
/// Keep the 228pt card, 28pt value, 13pt caption and insets in one place.
pub(crate) fn management_summary_card(ui:&mut Ui,label:&str,count:usize){
    management_summary_card_value(ui,label,&count.to_string());
}

/// The same KPI geometry with an explicit display value, including "—"
/// while data is pending. Never report a fabricated zero before a fetch.
pub(crate) fn management_summary_card_value(ui:&mut Ui,label:&str,value:&str){
    management_summary_card_with_state(ui,label,value,theme::TextState::Normal);
}

pub(crate) fn management_summary_card_with_state(ui:&mut Ui,label:&str,value:&str,state:theme::TextState){
    management_summary_card_with_role_and_state(ui,label,value,SummaryCardRole::Count,state);
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum SummaryCardRole{Count,Settlement}
/// Count and monetary summaries share geometry, typography and frame.
/// Settlement preserves its wider card and explicit amount clipping.
pub(crate) fn management_summary_card_with_role_and_state(
    ui:&mut Ui,label:&str,value:&str,role:SummaryCardRole,state:theme::TextState
){
    let ink=theme::text_ink(theme::TextRole::Value,state);
    let card_width=match role{
        SummaryCardRole::Count=>theme::FREIGHT_SUMMARY_CARD_WIDTH,
        SummaryCardRole::Settlement=>theme::SETTLEMENT_KPI_CARD_WIDTH,
    };
    ui.shared_allocate_ui_with_layout(
        egui::vec2(card_width,theme::FREIGHT_SUMMARY_CARD_HEIGHT),
        egui::Layout::top_down(egui::Align::Min),
        |slot|{
            slot.apply_shared_width(CardWidthPolicy::Fixed,card_width);
            crate::card::freight_summary_frame().show(slot,|cell|{
                cell.spacing_mut().item_spacing.y=0.0;
                let content_width=card_width-2.0*theme::FREIGHT_SUMMARY_PADDING_X
                    -2.0*theme::FRAME_STROKE_WIDTH;
                let (number_row,number_response)=cell.shared_allocate_exact_size(
                    egui::vec2(content_width,theme::FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT),
                    egui::Sense::hover()
                );
                cell.add_space(theme::FREIGHT_SUMMARY_TEXT_GAP);
                let (label_row,_)=cell.shared_allocate_exact_size(
                    egui::vec2(content_width,theme::FREIGHT_SUMMARY_LABEL_LINE_HEIGHT),
                    egui::Sense::hover()
                );
                let number=typography::freight_summary_large_number_galley_with_state(
                    cell,value,state
                );
                let caption=typography::freight_summary_small_label_galley(cell,label);
                let number_pos=egui::pos2(
                    number_row.center().x-number.size().x/2.0,
                    number_row.center().y-number.size().y/2.0);
                let label_pos=egui::pos2(
                    label_row.center().x-caption.size().x/2.0,
                    label_row.center().y-caption.size().y/2.0);
                if role==SummaryCardRole::Settlement{
                    let overflow=crate::ui_primitives::text_exceeds_rect(
                        number.size(),number_row.intersect(cell.clip_rect()));
                    cell.painter().with_shared_clip(number_row).galley(number_pos,number,ink);
                    cell.painter().with_shared_clip(label_row).galley(label_pos,caption,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
                    crate::ui_primitives::overflow_tooltip(number_response,overflow,value);
                }else{
                    cell.painter().galley(number_pos,number,ink);
                    cell.painter().galley(label_pos,caption,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
                }
            });
        }
    );
}

/// Capture the actual frame allocation without changing the layout.
pub(crate) fn measured_management_master_card<R>(ui:&mut Ui,body:impl FnOnce(&mut Ui)->R)->egui::InnerResponse<R>{
    let output=crate::card::management_master_table_frame().show(ui,body);
    #[cfg(test)]
    record("master card",output.response.rect);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("card",output.response.rect,ui.clip_rect(),None);
    output
}
pub(crate) fn measured_management_section_card<R>(ui:&mut Ui,body:impl FnOnce(&mut Ui)->R)->egui::InnerResponse<R>{
    let output=crate::card::section_frame().show(ui,body);
    #[cfg(test)]
    record("section card",output.response.rect);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("card",output.response.rect,ui.clip_rect(),None);
    output
}

/// Align the OUTER top border of a management page's principal card with
/// Freight > Shipping Group Assignment. Pages without four KPI cards leave
/// an intentional blank area. This is not table-cell padding or row geometry.
pub(crate) fn align_management_primary_card(ui: &mut Ui, page_origin_y: f32) {
    let target_top = page_origin_y
        + theme::management_primary_card_top_offset(ui.available_width());
    let remaining = target_top - ui.cursor().top();
    if remaining > 0.5 {
        ui.add_space(remaining);
    }
}

/// Expand one primary list card to the bottom of the management workspace
/// when its rows do not already require more room. Nested/multiple-card
/// pages must not use this: their own content needs ordinary scrolling.
pub(crate) fn management_primary_card_min_inner_height(ui: &Ui, vertical_inset: f32) -> f32 {
    management_card_min_height_for_insets(
        ui.available_height(),vertical_inset,vertical_inset
    )
}

/// Same OUTER card height regardless of whether its role uses a symmetric
/// inset or the single-master table's zero bottom inset.
pub(crate) fn management_card_min_height_for_insets(
    available_height:f32,top_inset:f32,bottom_inset:f32
)->f32{
    (available_height-top_inset-bottom_inset
        -2.0*theme::FRAME_STROKE_WIDTH).max(0.0)
}

/// Both master tables preserve 12pt padding on all four inner edges.
/// Compute their inner minimum from the matching frame insets without
/// changing the outer card bounds or the shared row/scroll viewport edge.
pub(crate) fn management_master_table_card_min_inner_height(ui:&Ui)->f32{
    management_card_min_height_for_insets(
        ui.available_height(),theme::SECTION_PADDING,
        theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING
    )
}
pub(crate) fn fill_management_primary_card(ui: &mut Ui, min_inner_height: f32) {
    let width=ui.available_width().max(1.0);
    ui.apply_shared_width(CardWidthPolicy::FillAvailable,width);
    apply_height_policy(ui,CardHeightPolicy::FillAvailable,min_inner_height);
}


/// Return reception panes to the Settings-inspired PANEL card tier.
/// No outer margin: the 6pt splitter hit area is the only reserved gutter.
/// Compensate the 1pt outline in inner margins on both vertical edges.
pub(crate) fn docked_pane_frame() -> Frame {
    section_frame()
        .inner_margin(egui::Margin {
            left: (SECTION_PADDING - FRAME_STROKE_WIDTH) as i8,
            right: (SECTION_PADDING - FRAME_STROKE_WIDTH) as i8,
            top: (RECEPTION_PANE_PADDING_Y - FRAME_STROKE_WIDTH) as i8,
            bottom: (RECEPTION_PANE_PADDING_Y - FRAME_STROKE_WIDTH) as i8,
        })
}


pub(crate) fn paint_shipment_detail_surface(ui:&Ui,block:Rect,fill:Color32,chosen:bool){
    let style=workflow_shipment_row_frame(fill,chosen);
    theme::paint_bordered_surface(ui.painter(),block,
        theme::ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS,style.fill,style.stroke.color);
}

// Shared controls and presentation profiles.
/// The actual content space in a fixed-height docked section. Reserve
/// exactly the existing top/bottom frame padding, title, divider and gaps.
/// Section widgets must not impose independent minimums that can spill
/// across the source/message splitter.
pub(crate) fn docked_section_body_height(section_height: f32) -> f32 {
    (section_height - theme::RECEPTION_SECTION_CHROME_HEIGHT).max(0.0)
}

/// The approved Reception card chrome is shared with the manual worksheet.
/// The same 16pt card heading, symmetric 8pt vertical inset and 8pt divider clearance
/// now render in both screens; business actions stay in their callers.
fn tab_id(ui:&Ui)->egui::Id{egui::Id::new(("delivery-information",ui.layer_id()))}
pub(crate) fn sender_tab(ui:&Ui)->bool{
    ui.data(|d|d.get_temp::<bool>(tab_id(ui))).unwrap_or_default()
}
pub(crate) fn reveal_recipient_tab(ui:&Ui){
    ui.data_mut(|data|data.insert_temp(tab_id(ui),false));
}
pub(crate) fn delivery_tabs(ui:&mut Ui){
    let sender=sender_tab(ui);
    let tabs=[("수취인 정보",!sender,true),("송하인 정보",sender,true)];
    if let Some(index)=crate::button::delivery_tabs(ui,&tabs){
        let id=tab_id(ui);
        ui.data_mut(|d|d.insert_temp(id,index==1));
    }
}

pub(crate) fn reception_section_with_header(
    ui:&mut Ui,title:&str,minimum_height:f32,
    header_right:impl FnOnce(&mut Ui),content:impl FnOnce(&mut Ui),
){
    reception_section_with_delivery_state(ui,title,minimum_height,title=="배송 정보",header_right,content)
}

/// Center painted ink, not the font's asymmetric line box. The card top
/// inset and the clearance after the row are symmetric, so the fixed row's
/// center is also the midpoint between the outer top and the rule.
fn reception_header_title(ui:&mut Ui,title:&str){
    let galley=egui::WidgetText::from(typography::section_heading(title))
        .into_galley(ui,Some(egui::TextWrapMode::Truncate),ui.available_width(),egui::TextStyle::Body);
    let (slot,response)=ui.shared_allocate_exact_size(
        Vec2::new(galley.size().x,theme::SECTION_HEADER_HEIGHT),egui::Sense::hover());
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Label,ui.is_enabled(),title));
    let _=crate::ui_primitives::overflow_tooltip(response,galley.elided,title);
    if galley.is_empty(){return;}
    let pos=egui::pos2(slot.left(),slot.center().y-galley.mesh_bounds.center().y);
    ui.painter().with_shared_clip(slot.intersect(ui.clip_rect()))
        .galley(pos,galley,theme::text_ink(theme::TextRole::Heading,theme::TextState::Normal));
}

pub(crate) fn reception_section_with_delivery_state(
    ui:&mut Ui,title:&str,minimum_height:f32,show_delivery_switch:bool,
    header_right:impl FnOnce(&mut Ui),content:impl FnOnce(&mut Ui),
){
    let width=ui.available_width();
    let _card=docked_pane_frame().show(ui,|ui|{
        let height_inset=2.0*theme::RECEPTION_PANE_PADDING_Y;
        let inner_width=inner_width_for_insets(width,theme::SECTION_PADDING,
            theme::SECTION_PADDING,0.0,0.0,60.0);
        ui.apply_shared_width(CardWidthPolicy::FillAvailable,inner_width);
        // Docked panes have an explicit viewport budget; zero requests a natural card.
        let policy=if minimum_height>0.0{CardHeightPolicy::FillAvailable}
            else{CardHeightPolicy::FitContent};
        apply_height_policy(ui,policy,(minimum_height-height_inset).max(0.0));
        let body_item_spacing=theme::SPACING;
        ui.spacing_mut().item_spacing.y=0.0;
        let _header=ui.shared_allocate_ui_with_layout(
            Vec2::new(ui.available_width(),theme::SECTION_HEADER_HEIGHT),
            Layout::left_to_right(Align::Center),|header|{
                crate::ui_layout::geometry::reserve_min_height(header,theme::SECTION_HEADER_HEIGHT);
                header.spacing_mut().item_spacing.x=theme::SPACE_8;
                reception_header_title(header,title);
                if show_delivery_switch{
                    // The header’s own horizontal spacing supplies the same 8pt
                    // on both sides of the rule. The rule does not add a gap
                    // above or below the header, or affect other cards.
                    let (rule,_)=header.shared_allocate_exact_size(
                        Vec2::new(theme::FRAME_STROKE_WIDTH,theme::SECTION_HEADER_HEIGHT-2.0*theme::SPACE_4),
                        egui::Sense::hover());
                    header.painter().rect_filled(rule,0.0,theme::border_ink(theme::BorderRole::Divider));
                    #[cfg(test)]
                    crate::ui_test_support::record("delivery header title separator",rule);
                    delivery_tabs(header);
                }
                header.with_layout(Layout::right_to_left(Align::Center),header_right);
            }
        );
        #[cfg(test)]
        crate::ui_test_support::record(reception_geometry_role(title,true),_header.response.rect);
        let (_transition,_divider)=crate::ui_primitives::section_divider_symmetric(ui,theme::RECEPTION_SECTION_DIVIDER_GAP);
        #[cfg(test)]
        crate::ui_test_support::record("source divider",_divider);
        let _body=ui.scope(|body|{
            body.spacing_mut().item_spacing.y=body_item_spacing;
            content(body);
        });
        #[cfg(test)]
        crate::ui_test_support::record("source body",_body.response.rect);
    });
    #[cfg(test)]
    crate::ui_test_support::record(reception_geometry_role(title,false),_card.response.rect);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("card",_card.response.rect,ui.clip_rect(),None);
}

#[cfg(test)]
fn reception_geometry_role(title:&str,header:bool)->&'static str{
    match (title,header){
        ("발주 원문",false)=>"source card",("발주 원문",true)=>"source header",
        ("복사용 자동 메시지",false)=>"message card",("복사용 자동 메시지",true)=>"message header",
        ("확인할 내용",false)=>"review card",("확인할 내용",true)=>"review header",
        ("배송 정보",false)=>"recipient card",("배송 정보",true)=>"recipient header",
        ("품목 및 운임",false)=>"items card",("품목 및 운임",true)=>"items header",
        ("발주서 합계",false)=>"total card",("발주서 합계",true)=>"total header",
        ("처리 중인 주문",false)=>"orders card",("처리 중인 주문",true)=>"orders header",
        (_,false)=>"other reception card",(_,true)=>"other reception header",
    }
}

/// The source editor and automatic-message canvas use the SAME surface
/// tokens. Painting a reserved rect avoids Frame::show shrinking an empty
/// message body and moving the fixed copy-action row.
fn paint_source_document_surface(ui: &Ui, rect: Rect) {
    let palette=theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal);
    theme::paint_bordered_surface(ui.painter(),rect,theme::CONTROL_RADIUS,palette.fill,palette.border);
}

/// One reserved document surface for draft, confirmed, hover, manual classification and message content.
/// The inside stroke occupies one point; the content starts four points beyond it.
pub(crate) fn reception_document_inner_rect(rect:Rect)->Option<Rect>{
    let inset=theme::SPACE_4+theme::FRAME_STROKE_WIDTH;
    if rect.width()<=2.0*inset || rect.height()<=2.0*inset{return None;}
    Some(rect.shrink(inset))
}

pub(crate) fn reception_document_viewport<R>(
    ui:&mut Ui,rect:Rect,canvas_id:impl std::hash::Hash,
    scroll_id:impl std::hash::Hash,content:impl FnOnce(&mut Ui)->R
)->Option<R>{
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    if rect.width()<=0.0 || rect.height()<=0.0{return None;}
    paint_source_document_surface(ui,rect);
    let inner=crate::ui_layout::geometry::aligned_rect(reception_document_inner_rect(rect)?);
    let clip=ui.clip_rect().intersect(inner);
    // All callers already reserve the document rectangle. A scope_builder
    // would report the inset child back to the parent and can change the
    // cursor used by the following footer. Keep scroll layout isolated.
    let mut canvas=ui.new_child(
        UiBuilder::new().id_salt(canvas_id).aligned_max_rect(inner)
            .layout(Layout::top_down(Align::Min))
    );
    canvas.restrict_shared_clip(clip);
    canvas.apply_shared_width(CardWidthPolicy::Fixed,inner.width());
    crate::ui_layout::geometry::set_fixed_height(&mut canvas,inner.height());
    Some(scroll_area(ScrollAxes::Vertical).id_salt(scroll_id)
        .max_height(inner.height()).auto_shrink([false,false])
        .show(&mut canvas,content).inner)
}

/// The 70pt client identification band is INFORMATION, not an editable
/// source document. Keep its exact reserved Rect and use the management
/// master's muted inner-row colors to establish a quieter visual tier.
pub(crate) fn paint_reception_client_summary_surface(ui:&Ui,rect:Rect){
    theme::paint_bordered_surface(ui.painter(),rect,theme::CONTROL_RADIUS,
        theme::surface_palette(theme::SurfaceRole::ReceptionClientSummary,theme::VisualState::Normal).fill,theme::surface_palette(theme::SurfaceRole::ReceptionClientSummary,theme::VisualState::Normal).border);
}

#[cfg(test)]
mod regression_tests;

pub(crate) fn workflow_group_card<R>(
    ui:&mut Ui,selected:bool,preview:bool,target:Option<(&str,&str)>,body:impl FnOnce(&mut Ui)->R
)->egui::InnerResponse<R>{
    let outer=ui.available_width();
    let frame=workflow_group_card_frame(selected,preview);
    let builder=target.map_or_else(UiBuilder::new,|key|
        UiBuilder::new().id_salt(("workflow-card-selection",key,preview)).sense(egui::Sense::click()));
    // Register behind the descendants, but encompass the entire painted frame.
    // The list has explicit card gaps, so this scope must not add item spacing.
    #[cfg(test)]
    let clip=ui.clip_rect();
    let response=ui.scope_builder(builder,|surface|{
        crate::ui_primitives::apply_explicit_vertical_spacing(surface);
        let framed=frame.show(surface,|card|{
            crate::ui_primitives::apply_explicit_vertical_spacing(card);
            let width=crate::card::inner_width_for_insets(outer,0.0,0.0,theme::SOFT_DIVIDER_WIDTH,0.0,0.0);
            card.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
            body(card)
        });
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("workflow card",framed.response.rect,clip,None);
        framed.inner
    });
    response
}

/// Divider inside the existing workflow card band, not an extra frame.
pub(crate) fn paint_workflow_band_divider(ui:&Ui,rect:Rect){
    ui.painter().with_shared_clip(rect.intersect(ui.clip_rect())).rect_filled(rect,0.0,theme::surface_palette(theme::SurfaceRole::WorkflowCard,theme::VisualState::Normal).border);
}

#[cfg(test)]
#[test]
fn reception_header_centers_rendered_ink_and_draws_one_rule(){
    fn collect(
        shape:&egui::Shape,title:&str,ink:&mut Vec<Rect>,rules:&mut Vec<Rect>,
    ){
        match shape{
            egui::Shape::Text(text) if text.galley.text()==title=>{
                ink.push(text.galley.mesh_bounds.translate(text.pos.to_vec2()));
            }
            egui::Shape::Rect(rule) if rule.fill==theme::border_ink(theme::BorderRole::Divider)
                &&(rule.rect.height()-theme::SOFT_DIVIDER_WIDTH).abs()<0.1
                &&rule.rect.width()>200.0=>rules.push(rule.rect),
            egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,title,ink,rules);},
            _=>{}
        }
    }
    for scale in [1.0,1.25,1.5]{
        for (title,show_tabs,show_action) in [
            ("발주 원문",false,true),("확인할 내용",false,false),
            ("배송 정보",true,true),("품목 및 운임",false,true),
            ("발주서 합계",false,true),("복사용 자동 메시지",false,false),
            ("처리 중인 주문",false,false),
        ]{
            let ctx=crate::ui_test_support::test_context();
            let mut input=egui::RawInput::default();
            input.viewports.get_mut(&input.viewport_id).unwrap().native_pixels_per_point=Some(scale);
            let mut outer=Rect::NOTHING;
            let out=ctx.run(input,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(615.0);
                    outer=ui.scope(|card|{
                        reception_section_with_delivery_state(card,title,0.0,show_tabs,|header|{
                            if show_action{
                                crate::button::action(header,"테스트",theme::ButtonRole::Standard,true);
                            }
                        },|body|{body.label("본문");});
                    }).response.rect;
                });
            });
            let mut ink=Vec::new();
            let mut rules=Vec::new();
            for shape in &out.shapes{collect(&shape.shape,title,&mut ink,&mut rules);}
            assert_eq!(ink.len(),1,"visible title at {scale}: {title}");
            assert_eq!(rules.len(),1,"one heading separator at {scale}: {title}");
            let above=ink[0].top()-outer.top();
            let below=rules[0].top()-ink[0].bottom();
            assert!((above-below).abs()<=1.0/scale,
                "optical clearance at {scale} for {title}: {above:.3}/{below:.3}");
        }
    }
}

#[cfg(test)]
#[test]
fn reception_joined_selectors_share_visible_height_and_caption_metrics_at_windows_scales(){
    use egui::{Pos2,Shape};
    fn collect<'a>(shape:&'a Shape,rects:&mut Vec<&'a egui::epaint::RectShape>,
        texts:&mut Vec<&'a egui::epaint::TextShape>){
        match shape{
            Shape::Rect(r) if r.stroke.width>0.0=>rects.push(r),
            Shape::Text(t)=>texts.push(t),
            Shape::Vec(shapes)=>for shape in shapes{collect(shape,rects,texts);},
            _=>{}
        }
    }
    for width in [480.0,615.0]{
        for scale in [1.0,1.25,1.5,2.0]{
            let ctx=crate::ui_test_support::test_context();
            crate::display_format::publish_dispatch_labels(&ctx,&serde_json::json!({"dispatchLocations":[
                {"id":"FACTORY","name":"공장","mode":"REQUEST"},
                {"id":"STORE","name":"매장","mode":"DIRECT"}
            ]}));
            let mut raw=egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width+20.0,600.0))),
                ..Default::default()
            };
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
            let output=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(width);
                    reception_section_with_delivery_state(ui,"배송 정보",0.0,true,|header|{
                        crate::navigation::reception_recipient_navigator(header,"공장",0,1,true);
                    },|body|{
                        crate::composite_reception::reception_item_origin_action_editable(body,Some("FACTORY"),true,None);
                    });
                });
            });
            let mut rects=Vec::new();
            let mut text=Vec::new();
            for shape in &output.shapes{collect(&shape.shape,&mut rects,&mut text);}
            let caption=|s:&str|text.iter().copied().find(|t|t.galley.text()==s)
                .unwrap_or_else(||panic!("missing {s} at {width}/{scale}"));
            let recipient=text.iter().copied().find(|t|t.galley.text().starts_with("수취인")).unwrap();
            let sender=text.iter().copied().find(|t|t.galley.text().starts_with("송하인")).unwrap();
            let factory=text.iter().copied().filter(|t|t.galley.text()=="공장").collect::<Vec<_>>();
            assert_eq!(factory.len(),2,"pager and dispatch must both show the fixture name");
            let frame=|t:&egui::epaint::TextShape|{
                let center=t.galley.rect.translate(t.pos.to_vec2()).center();
                rects.iter().filter(|r|r.rect.contains(center))
                    .min_by(|a,b|a.rect.area().total_cmp(&b.rect.area()))
                    .unwrap_or_else(||panic!("no visible outline for {:?}",t.galley.text())).rect
            };
            let pager=frame(caption("1/1"));
            assert!(pager.min.x>frame(sender).max.x);
            for t in [recipient,sender,factory[0],factory[1],caption("매장"),caption("1/1")]{
                let outer=frame(t);
                let tol=0.75/scale;
                assert!((outer.height()-theme::JOINED_SELECTOR_OUTER_HEIGHT).abs()<=tol,
                    "{:?} visual height: {} at {width}/{scale}",t.galley.text(),outer.height());
                assert!((outer.height()-pager.height()).abs()<=tol);
                let format=&t.galley.job.sections[0].format;
                assert_eq!(format.font_id.size,typography::FONT_JOINED_SELECTOR);
                assert_eq!(format.line_height,factory[0].galley.job.sections[0].format.line_height);
                let line=t.galley.rect.translate(t.pos.to_vec2());
                assert!((line.center().y-outer.center().y).abs()<=tol,
                    "{:?} line at {line:?}, outer {outer:?} at {width}/{scale}",t.galley.text());
            }
            let optical=|t:&egui::epaint::TextShape|{
                t.galley.mesh_bounds.translate(t.pos.to_vec2()).center().y-frame(t).center().y
            };
            assert!((optical(factory[0])-optical(factory[1])).abs()<=0.75/scale,
                "identical Hangul ink must have the same offset across selector controls");
        }
    }
}

#[cfg(test)]
#[test]
fn delivery_switch_hides_on_empty_and_selects_both_sides(){
    use egui::{Event,PointerButton,Modifiers,Pos2};
    let ctx=crate::ui_test_support::test_context();
    let frame=|visible:bool,click:Option<Pos2>|{
        let mut input=egui::RawInput::default();
        if let Some(pos)=click{
            input.events.push(Event::PointerMoved(pos));
            for pressed in [true,false]{
                input.events.push(Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE});
            }
        }
        let mut sender=false;
        let output=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(615.0);
                reception_section_with_delivery_state(ui,"배송 정보",0.0,visible,|_|{},|body|{
                    sender=sender_tab(body);
                });
            });
        });
        let mut positions=[None,None];
        for shape in output.shapes{
            if let egui::Shape::Text(text)=shape.shape{
                for (i,label) in ["수취인 정보","송하인 정보"].iter().enumerate(){
                    if text.galley.text()==*label{positions[i]=Some(text.pos+text.galley.size()*0.5);}
                }
            }
        }
        (positions,sender)
    };
    assert_eq!(frame(false,None).0,[None,None]);
    let (buttons,selected)=frame(true,None);
    assert!(!selected && buttons.iter().all(Option::is_some));
    assert!(frame(true,buttons[1]).1);
    assert_eq!(frame(false,None).0,[None,None]);
    frame(true,None);
    assert!(!frame(true,buttons[0]).1);
}
