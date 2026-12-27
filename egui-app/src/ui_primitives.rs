//! Low-level UI primitives independent of composite screens and controls.
use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt,SharedUiClipExt as _};
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use eframe::egui::{self,Align,Color32,Layout,Rect,Response,Sense,Stroke,Ui,UiBuilder,Vec2};

use crate::{theme,typography};

/// The lowest-level explicit vertical gap rule, also used by card layout.
pub(crate) fn apply_explicit_vertical_spacing(ui:&mut Ui){
    ui.spacing_mut().item_spacing.y=0.0;
}


 
/// Shared state caption for content-sized lists and menus with no reserved body.
/// Fixed viewports use management_body_state_overlay instead.
pub fn management_body_state_inline(ui:&mut Ui,caption:&str){
    ui.label(typography::caption(caption));
}

/// Draw an error within an existing body rectangle without advancing its
/// layout cursor. The full translated text is also available on hover when
/// the visible rectangle is too short to contain the wrapped text.
pub fn text_exceeds_rect(size:Vec2,rect:Rect)->bool{
    size.x>rect.width()+0.5 || size.y>rect.height()+0.5
}

/// One eligibility rule for all explicit overflow tooltips.
fn overflow_tooltip_needed(overflow:bool,full:&str)->bool{
    overflow&&!full.trim().is_empty()
}

/// Labels with only native elision feedback use the native owner; labels
/// with explicit full text/overflow feedback MUST turn the native owner off.
/// Both paths keep identical label sizing, painting and interaction.
pub fn truncated_label(text:impl Into<egui::WidgetText>)->egui::Label{
    egui::Label::new(text).truncate()
}

/// Shared read-only form value: 16pt control ink centered on the same
/// 36pt row as the label/editor. Use the existing galley wrap and overflow
/// policy so mixed Korean/Latin values fit without screen-specific offsets.
pub(crate) fn form_value(ui:&mut Ui,text:&str)->Response{
    let state=if ui.is_enabled(){theme::TextState::Normal}else{theme::TextState::Disabled};
    let ink=theme::text_ink(theme::TextRole::Value,state);
    let full=typography::management_control_text_galley(ui,text,ink);
    let needed=full.size().x.max(full.mesh_bounds.right());
    let width=needed.min(ui.available_width()).max(1.0);
    let (rect,response)=ui.shared_allocate_exact_size(Vec2::new(width,theme::INPUT_HEIGHT),Sense::hover());
    let overflow=needed>rect.width();
    let shown=if overflow{
        let mut job=(*full.job).clone();
        job.wrap.max_width=rect.width();
        job.wrap.max_rows=1;
        job.wrap.break_anywhere=true;
        ui.fonts_mut(|fonts|fonts.layout_job(job))
    }else{full};
    let clip=rect.intersect(ui.clip_rect());
    if clip.is_positive(){
        let pos=egui::pos2(rect.left(),rect.top()+typography::control_text_baseline_y(ui,rect.height(),&shown));
        ui.painter().with_shared_clip(clip).galley(pos,shown,ink);
    }
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Label,ui.is_enabled(),text));
    overflow_tooltip(response,overflow,text)
}
pub fn label_for_explicit_tooltip(text:impl Into<egui::WidgetText>)->egui::Label{
    egui::Label::new(text).show_tooltip_when_elided(false)
}
pub fn truncated_label_for_explicit_tooltip(text:impl Into<egui::WidgetText>)->egui::Label{
    label_for_explicit_tooltip(text).truncate()
}

/// Attach a tooltip to an existing interactive widget without changing its sense.
pub fn overflow_tooltip(response:Response,overflow:bool,full:&str)->Response{
    if overflow_tooltip_needed(overflow,full)
        && response.rect.width()>0.0 && response.rect.height()>0.0{
        if crate::overlay::tooltip_allowed(&response){response.on_hover_text(full)}else{response}
    }else{response}
}

/// Deliberately shortened text is also overflow, even if its ellipsis fits.
pub fn shortened_text_tooltip(response:Response,visible:&str,full:&str)->Response{
    overflow_tooltip(response,visible!=full,full)
}

/// Only create a hover widget for a nonempty, visible overflowing region.
/// Existing click responses should instead use overflow_tooltip.
pub fn overflow_region_tooltip(
    ui:&Ui,rect:Rect,id:egui::Id,overflow:bool,full:&str
){
    if !overflow_tooltip_needed(overflow,full){return;}
    let visible=rect.intersect(ui.clip_rect());
    if visible.width()<=0.0||visible.height()<=0.0{return;}
    overflow_tooltip(ui.interact(visible,id,Sense::hover()),overflow,full);
}

/// Compare the actual positioned text rectangle, including native elision.
pub fn positioned_text_overflow(text:Rect,visible:Rect,elided:bool)->bool{
    elided || !visible.expand(0.5).contains_rect(text)
}

/// One 10pt / 1.8pt-stroke chevron for selectors, date stepping and
/// expand/collapse affordances. Rotate this same vector for every screen.
/// Draw the TWO diagonal arms as ONE continuous path. Separate
/// line_segment() calls blend anti-aliased coverage twice at their shared
/// corner, making the arrow tip darker and giving inconsistent edge colors
/// on Windows / fractional DPI. A single path has one joined stroke.
#[derive(Clone,Copy)]
pub(crate) enum ManagementChevronDirection { Down, Left, Right }

pub(crate) fn paint_chevron_at_angle(
    painter:&egui::Painter,center:egui::Pos2,angle:f32,optical_raise:f32,
    ink:Color32
){
    paint_chevron_at_angle_scaled(painter,center,angle,optical_raise,ink,1.0);
}

/// Shared chevron geometry, scaled only for constrained half-height segments.
pub(crate) fn paint_chevron_at_angle_scaled(
    painter:&egui::Painter,center:egui::Pos2,angle:f32,optical_raise:f32,
    ink:Color32,scale:f32
){
    let half_span=5.0*scale;
    let depth=2.5*scale;
    let stroke=(1.8*scale).max(1.0);
    let (s,c)=angle.sin_cos();
    let rotated=|x:f32,y:f32|egui::pos2(
        center.x+x*c-y*s,
        center.y+x*s+y*c-optical_raise
    );
    let a=rotated(-depth,-half_span);
    let tip=rotated(depth,0.0);
    let b=rotated(-depth,half_span);
    // One tessellated stroke owns the corner, diagonal edges and caps.
    // Preserve the approved 10pt shape, rotation and 1.8pt thickness.
    painter.add(egui::Shape::line(
        vec![a,tip,b],Stroke::new(stroke,ink)
    ));
}

pub(crate) fn paint_management_chevron_with_color(
    painter:&egui::Painter,center:egui::Pos2,
    direction:ManagementChevronDirection,color:Color32
){
    let (angle,raise)=match direction {
        ManagementChevronDirection::Right=>(0.0,0.0),
        ManagementChevronDirection::Down=>(std::f32::consts::FRAC_PI_2,1.0),
        ManagementChevronDirection::Left=>(std::f32::consts::PI,0.0),
    };
    paint_chevron_at_angle(painter,center,angle,raise,color);
}

pub(crate) fn paint_management_chevron(
    painter:&egui::Painter,center:egui::Pos2,direction:ManagementChevronDirection
){
    paint_management_chevron_with_color(
        painter,center,direction,theme::icon_ink(theme::IconRole::Secondary,theme::VisualState::Normal)
    );
}

/// A single outer frame with zero-gap internal segments. Both the recipient
/// navigator and shipment-count editor use this exact date-selector surface.
pub(crate) fn date_navigation_segmented_surface<R>(
    ui:&mut Ui,id_salt:impl std::hash::Hash,size:Vec2,
    add_segments:impl FnOnce(&mut Ui,Rect)->R
)->(Rect,R){
    date_navigation_segmented_surface_with_state(ui,id_salt,size,None,add_segments,|_|crate::highlight::States::default())
}
/// A single outer outline chosen after the segment interaction is known.
/// The child never draws a second focus outline around the same surface.
pub(crate) fn date_navigation_segmented_surface_with_state<R>(
    ui:&mut Ui,id_salt:impl std::hash::Hash,size:Vec2,base_role:Option<crate::highlight::Role>,
    add_segments:impl FnOnce(&mut Ui,Rect)->R,
    state:impl FnOnce(&R)->crate::highlight::States
)->(Rect,R){
    segmented_surface(ui,id_salt,size,base_role,false,add_segments,state)
}

/// Joined reception controls paint their perimeter inside the same nominal
/// bounds as native option buttons. Calendar and quantity retain their inset.
pub(crate) fn joined_selector_surface<R>(
    ui:&mut Ui,id_salt:impl std::hash::Hash,width:f32,
    add_segments:impl FnOnce(&mut Ui,Rect)->R
)->(Rect,R){
    segmented_surface(ui,id_salt,Vec2::new(width,theme::JOINED_SELECTOR_OUTER_HEIGHT),None,
        true,add_segments,|_|crate::highlight::States::default())
}

fn segmented_surface<R>(
    ui:&mut Ui,id_salt:impl std::hash::Hash,size:Vec2,base_role:Option<crate::highlight::Role>,
    full_outline:bool,add_segments:impl FnOnce(&mut Ui,Rect)->R,
    state:impl FnOnce(&R)->crate::highlight::States
)->(Rect,R){
    let (outer,_)=ui.shared_allocate_exact_size(size,Sense::hover());
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("segmented frame",outer,ui.clip_rect(),None);
    let inner=outer.shrink(theme::FRAME_STROKE_WIDTH);
    if let Some(role)=base_role{
        crate::highlight::field_background(ui,outer,role,true);
    }else{
        ui.painter().rect_filled(outer,crate::highlight::Geometry::Control.corners(),theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill);
    }
    // The parent has already allocated the complete frame. A scoped UI
    // would advance its cursor again using the children's expanded bounds.
    let mut segments=navigation_segment_child(
        ui,id_salt,inner,Layout::left_to_right(Align::Center)
    );
    segments.apply_shared_width(CardWidthPolicy::Fixed,inner.width());
    crate::ui_layout::geometry::set_fixed_height(&mut segments,inner.height());
    segments.spacing_mut().item_spacing=Vec2::ZERO;
    let content=add_segments(&mut segments,inner);
    let stroke=crate::highlight::prioritized_stroke(
        Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Standard)),state(&content));
    // Both painters use inside strokes. Applying the date-only inset to
    // the reception pager made its visible outline shorter than the tabs.
    let outline=if full_outline{outer}else{crate::highlight::segment_outline_rect(outer)};
    crate::highlight::paint_parts(ui.painter(),outline,
        crate::highlight::Geometry::Control,None,Some(stroke));
    (outer,content)
}

/// One keyboard-focusable binary control with two adjacent, labelled hit zones.
/// A fixed segment gets its own child ID and clipped rectangle without
/// advancing the parent layout. The caller retains the appropriate layout.
pub(crate) fn navigation_segment_child(
    parent:&mut Ui,id:impl std::hash::Hash,rect:Rect,layout:Layout
)->Ui{
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let mut child=parent.new_child(UiBuilder::new().id_salt(id)
        .aligned_max_rect(rect).layout(layout));
    child.restrict_shared_clip(rect.intersect(parent.clip_rect()));
    child
}

/// Shared accent and typography owner. A settings card may append a
/// muted registered-row count; modal structural groups never carry one.
fn accented_title_content(row:&mut Ui,width:f32,title:&str,count:Option<usize>){
    let accent_width=3.0_f32.min(width);
    row.spacing_mut().item_spacing.x=10.0_f32.min((width-accent_width).max(0.0));
    let (accent,_)=row.shared_allocate_exact_size(Vec2::new(accent_width,theme::MODAL_SECTION_TITLE_HEIGHT),Sense::hover());
    let _label=row.add(truncated_label(typography::structural_section_heading(title)));
    row.painter().rect_filled(accent,0.0,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
    #[cfg(test)]
    {
        crate::ui_test_support::record_component_geometry("section title accent",accent,row.clip_rect(),None);
        crate::ui_test_support::record_component_geometry("section title text",_label.rect,row.clip_rect(),None);
    }
    if let Some(count)=count{
        let _count=row.add(truncated_label(typography::caption(&format!("{count}개"))));
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("settings registered count",_count.rect,row.clip_rect(),None);
    }
}

/// Structural subheading; the full-width row and inherited clip are unchanged.
pub(crate) fn section_title<'a>(ui:&mut Ui,title:impl Into<FormLabel<'a>>){
    let title=title.into();
    let width=ui.available_width().max(0.0);
    ui.shared_allocate_ui_with_layout(
        Vec2::new(width,theme::MODAL_SECTION_TITLE_HEIGHT),Layout::left_to_right(Align::Center),|row|{
            accented_title_content(row,width,title.text,None);
            if title.required==Some(true){
                let (rect,marker)=row.shared_allocate_exact_size(
                    Vec2::new(theme::SPACE_12,theme::MODAL_SECTION_TITLE_HEIGHT),Sense::hover());
                paint_required_star(row,rect);
                overflow_tooltip(marker,true,"필수 입력");
            }
        }
    );
}

/// Inline card title inside the existing 34pt settings heading row.
/// The caller reserves the trailing action before this content is laid out.
pub(crate) fn settings_card_title(ui:&mut Ui,title:&str,count:Option<usize>){
    let width=ui.available_width().max(0.0);
    accented_title_content(ui,width,title,count);
}

/// Structural section divider: one 12/1/12pt allocation, separate from row rules.
/// Ordinary vertical layouts already reserve item_spacing on both sides.
/// Count that spacing toward the 12pt clearance, not on top of it.
pub fn section_divider(ui:&mut Ui)->Rect{
    section_divider_geometry(ui).0
}

/// The allocated strip and visible rule for instrumentation or shared owners.
pub(crate) fn section_divider_geometry(ui:&mut Ui)->(Rect,Rect){
    let implicit=ui.spacing().item_spacing.y;
    debug_assert!(implicit>=0.0 && implicit<=theme::SECTION_DIVIDER_GAP);
    let gap=(theme::SECTION_DIVIDER_GAP-implicit).max(0.0);
    section_divider_with_top_gap(ui,gap)
}

/// The caller supplies the remaining top clearance after actual preceding
/// layout (including a zero-spacing table). The following widget uses the
/// current layout spacing, so subtract it only from the bottom allocation.
pub(crate) fn section_divider_with_top_gap(ui:&mut Ui,top_gap:f32)->(Rect,Rect){
    let implicit=ui.spacing().item_spacing.y;
    debug_assert!(implicit>=0.0 && implicit<=theme::SECTION_DIVIDER_GAP);
    let bottom_gap=(theme::SECTION_DIVIDER_GAP-implicit).max(0.0);
    allocate_section_divider(ui,top_gap,bottom_gap)
}

/// Symmetric section-header clearance, with explicit spacing owned by the caller.
pub(crate) fn section_divider_symmetric(ui:&mut Ui,gap:f32)->(Rect,Rect){
    debug_assert!(ui.spacing().item_spacing.y.abs()<0.01);
    allocate_section_divider(ui,gap,gap)
}

fn allocate_section_divider(ui:&mut Ui,top_gap:f32,bottom_gap:f32)->(Rect,Rect){
    let (strip,_)=ui.shared_allocate_exact_size(
        Vec2::new(ui.available_width(),top_gap+theme::SOFT_DIVIDER_WIDTH
            +bottom_gap),Sense::hover()
    );
    let rule=Rect::from_min_size(
        egui::pos2(strip.left(),strip.top()+top_gap),
        Vec2::new(strip.width(),theme::SOFT_DIVIDER_WIDTH)
    );
    theme::paint_soft_rule(ui.painter(),rule);
    (strip,rule)
}

/// A subtle separation between data belonging to the same record.
/// Sections themselves are framed by the caller.
pub fn soft_divider(ui: &mut Ui) {
    theme::soft_rule(ui);
}

/// A 36pt inline form label. Unlike natural-height ui.label(), the text is
/// measured and painted inside the SAME row height as its sibling TextEdit.
/// Optical adjustment comes from the typography layer, not each screen.
#[derive(Clone,Copy)]
pub(crate) struct FormLabel<'a>{text:&'a str,required:Option<bool>,required_hint:Option<&'a str>}
impl<'a> FormLabel<'a>{
    pub(crate) fn caption(self)->&'a str{self.text}
    pub(crate) fn has_required_gutter(self)->bool{self.required.is_some()}
    pub(crate) fn required(text:&'a str,missing:bool)->Self{Self{text,required:Some(missing),required_hint:None}}
    pub(crate) fn required_if(text:&'a str,missing:Option<bool>)->Self{Self{text,required:missing,required_hint:None}}
}
impl<'a> FormLabel<'a>{
    pub(crate) fn with_required_hint(mut self,hint:&'a str)->Self{self.required_hint=Some(hint);self}
}
impl<'a> From<&'a str> for FormLabel<'a>{
    fn from(text:&'a str)->Self{Self{text,required:None,required_hint:None}}
}

impl<'a> From<&'a String> for FormLabel<'a>{
    fn from(text:&'a String)->Self{text.as_str().into()}
}

pub(crate) fn paint_required_star(ui:&Ui,rect:Rect){
    let mut font=typography::field_label_galley(ui,"*").job.sections[0].format.font_id.clone();
    font.size=theme::REQUIRED_STAR_TEXT_SIZE;
    let painter=ui.painter().with_shared_clip(rect.intersect(ui.clip_rect()));
    let mut galley=painter.layout_no_wrap("*".into(),font.clone(),theme::required_star_ink());
    // A registry cell uses its existing text inset, not a separate star column.
    let available=(rect.width()-2.0).max(1.0);
    let glyph_width=galley.mesh_bounds.width();
    if glyph_width>available{
        font.size*=available/glyph_width;
        galley=painter.layout_no_wrap("*".into(),font,theme::required_star_ink());
    }
    // Center the visible asterisk, not the font's full line box.
    let origin=rect.center()-galley.mesh_bounds.center().to_vec2();
    painter.galley(origin,galley,theme::required_star_ink());
}

pub(crate) fn form_field_label_sized<'a>(ui:&mut Ui,label:impl Into<FormLabel<'a>>,width:f32)->Response {
    let label=label.into();
    let galley=typography::field_label_galley(ui,label.text);
    let width=width.max(1.0).min(ui.available_width().max(1.0));
    let (rect,response)=ui.shared_allocate_exact_size(
        Vec2::new(width,theme::INPUT_HEIGHT),Sense::hover()
    );
    // Right-align fitting captions. Overflow retains the readable prefix and
    // existing full-caption hover instead of painting through the column.
    let marked=label.required==Some(true);
    let gutter=if marked{theme::SPACE_12.min(rect.width())}else{0.0};
    let pos=egui::pos2((rect.right()-galley.size().x).max(rect.left()+gutter),
        rect.top()+typography::control_text_baseline_y(ui,rect.height(),&galley));
    let overflow=galley.size().x+gutter>rect.width()+0.5;
    ui.painter().with_shared_clip(rect.intersect(ui.clip_rect())).galley(pos,galley,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
    if marked{
        paint_required_star(ui,Rect::from_min_size(egui::pos2(pos.x-gutter,rect.top()),Vec2::new(gutter,rect.height())));
    }
    #[cfg(test)]
    crate::ui_test_support::record_control_response("form label",&response,ui.clip_rect(),None);
    if label.required==Some(true){
        if let Some(hint)=label.required_hint{overflow_tooltip(response,true,hint)}
        else{overflow_tooltip(response,true,&format!("{}: 필수 입력",label.text))}
    }
    else{overflow_tooltip(response,overflow,label.text)}
}
pub fn form_field_label(ui:&mut Ui,label:&str)->Response {
    let width=typography::field_label_galley(ui,label).size().x;
    form_field_label_sized(ui,label,width)
}

#[cfg(test)]
mod shared_hover_clip_tests{
    use super::*;
    #[test]
    fn highlight_preserves_parent_clip_without_tight_widget_scissor(){
        let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let widget=Rect::from_min_size(ui.min_rect().min,Vec2::splat(16.0));
                let painter=crate::highlight::painter(ui,widget).unwrap();
                assert_eq!(painter.clip_rect(),ui.clip_rect());
                assert_ne!(painter.clip_rect(),widget);
                assert!(crate::highlight::painter(ui,Rect::NOTHING).is_none());
            });
        });
    }
}



#[cfg(test)]
mod private_api_contract_overflow_tooltip_policy_rejects_blank_and_fitting_text {
    use super::*;

    #[test]
    fn overflow_tooltip_policy_rejects_blank_and_fitting_text(){
        assert!(!overflow_tooltip_needed(false,"상품명"));
        assert!(!overflow_tooltip_needed(true,""));
        assert!(!overflow_tooltip_needed(true,"  "));
        assert!(overflow_tooltip_needed(true,"상품명 전체"));
    }
}
