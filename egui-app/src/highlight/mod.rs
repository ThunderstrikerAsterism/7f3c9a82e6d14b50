//! Single paint policy for interaction highlights. Components own geometry and
//! hit testing; this module owns colors, strokes, paint order and clip safety.
use eframe::egui::{self,Color32,CornerRadius,Painter,Rect,Response,Stroke,Ui};
use crate::theme;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Role{
    Hover,LightHover,LinkedPreview,Selected,RequiredReview,RequiredInput,Focus,DropTarget,
    DropHovered,ReviewTint,RowHover,
}
/// Persistent semantic state takes priority over transient pointer feedback.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) struct States{
    pub required:bool,pub selected:bool,pub linked:bool,pub review:bool,
    pub focused:bool,pub hovered:bool,
}
impl States{
    pub(crate) fn resolve(self)->Option<Role>{
        if self.required{Some(Role::RequiredInput)}
        else if self.selected{Some(Role::Selected)}
        else if self.linked{Some(Role::LinkedPreview)}
        else if self.review{Some(Role::RequiredReview)}
        else if self.focused{Some(Role::Focus)}
        else if self.hovered{Some(Role::Hover)}
        else{None}
    }
}
/// An existing selection retains its established surface palette. A hover
/// never adds a second border or hides a persistent state.
/// Read-only and edit renderers share the same persistent error decision.
/// The editor owns the surface when a required cell is actively edited.
#[derive(Clone,Copy)]
pub(crate) struct FieldHighlights<const N:usize>{
    linked:[bool;N],required:[bool;N],editing:[bool;N],show_delivery_contact_requirement:bool,
}
impl<const N:usize> From<[bool;N]> for FieldHighlights<N>{
    fn from(linked:[bool;N])->Self{Self::new(linked,[false;N],[false;N])}
}
impl<const N:usize> FieldHighlights<N>{
    pub(crate) fn new(linked:[bool;N],required:[bool;N],editing:[bool;N])->Self{
        Self{linked,required,editing,show_delivery_contact_requirement:false}
    }
    // Item cells can retain an outer semantic cell and an inset editor.
    // Recipient editors occupy the same rectangle as the read-only field.
    pub(crate) fn editor_owns(self,index:usize)->bool{self.required[index]&&self.editing[index]}
    pub(crate) fn with_delivery_contact_requirement(mut self,show:bool)->Self{
        self.show_delivery_contact_requirement=show;
        self
    }
    pub(crate) fn shows_delivery_contact_requirement(self)->bool{self.show_delivery_contact_requirement}
    pub(crate) fn without_required(mut self,index:usize)->Self{
        self.required[index]=false;
        self
    }
    pub(crate) fn without_field_marks(mut self,index:usize)->Self{
        self.required[index]=false;
        self.linked[index]=false;
        self
    }
    pub(crate) fn states(self,index:usize,review:bool)->States{
        States{required:self.required[index],linked:self.linked[index],review,..Default::default()}
    }
    pub(crate) fn role(self,index:usize,review:bool)->Option<Role>{
        if self.editor_owns(index){return None;}
        self.states(index,review).resolve()
    }
    pub(crate) fn recipient_editor_owns(self,index:usize)->bool{self.editing[index]}
    pub(crate) fn recipient_read_role(self,index:usize,review:bool)->Option<Role>{
        if self.recipient_editor_owns(index){return None;}
        self.states(index,review).resolve()
    }
}
fn field_geometry(role:Role)->Geometry{
    if role==Role::LinkedPreview{Geometry::Source}else{Geometry::Control}
}
fn composite_opaque(t:Color32,rest:Color32)->Color32{
    let [r,g,b,a]=t.to_array();
    let inv=255-u16::from(a);
    let mix=|src:u8,dst:u8| (u16::from(src)+(u16::from(dst)*inv+127)/255).min(255) as u8;
    Color32::from_rgb(mix(r,rest.r()),mix(g,rest.g()),mix(b,rest.b()))
}
pub(crate) fn field_background(ui:&Ui,rect:Rect,role:Role,opaque:bool){
    let fill=palette(role).fill.map(|t|if opaque{composite_opaque(t,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill)}else{t});
    paint_parts(ui.painter(),rect,field_geometry(role),fill,None);
}
pub(crate) fn field_outline(ui:&Ui,rect:Rect,role:Role){
    paint_outline(ui.painter(),rect,field_geometry(role),role);
}
/// Form inputs share one perimeter. Only its ink changes between the
/// required and focused highlights; native caret and selection stay untouched.
pub(crate) fn form_input_frame(rect:Rect,fill:Color32,rest:Stroke,required:bool,focused:bool)->egui::Shape{
    let ink=if required{Some(theme::required_input_palette().border)}
        else if focused{Some(theme::border_ink(theme::BorderRole::Focus))}
        else{None};
    let stroke=ink.map_or(rest,|ink|Stroke::new(theme::INPUT_HIGHLIGHT_STROKE_WIDTH,ink));
    egui::Shape::Rect(egui::epaint::RectShape::new(
        rect,Geometry::Control.corners(),fill,stroke,egui::StrokeKind::Inside))
}
pub(crate) fn prioritized_stroke(rest:Stroke,states:States)->Stroke{
    states.resolve().and_then(|role|palette(role).stroke).unwrap_or(rest)
}
pub(crate) fn calendar_widget(ui:&mut Ui,selected:bool,today:bool,in_month:bool){
    let widgets=&mut ui.visuals_mut().widgets;
    let chosen_stroke=Stroke::new(theme::SELECTION_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Focus));
    let today_stroke=Stroke::new(theme::FRAME_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Standard));
    let cell_stroke=Stroke::new(theme::FRAME_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Divider));
    // Adjacent dates recede into the calendar popup instead of borrowing the app canvas hue.
    let cell_fill=theme::surface_palette(if in_month{theme::SurfaceRole::ModalSection}else{theme::SurfaceRole::Modal},theme::VisualState::Normal).fill;
    for (visual,hovered,focused) in [
        (&mut widgets.inactive,false,false),
        (&mut widgets.hovered,true,false),
        (&mut widgets.active,false,true),
        (&mut widgets.open,false,true),
    ]{
        let fill=if selected{theme::ReviewTone::Info.palette().0}else{cell_fill};
        let stroke=if selected{chosen_stroke}
            else if today{today_stroke}else{cell_stroke};
        let (fill,stroke)=if selected{(fill,stroke)}
            else{action_surface(fill,stroke,false,hovered,focused)};
        visual.bg_fill=fill;
        visual.weak_bg_fill=fill;
        visual.bg_stroke=stroke;
        visual.expansion=0.0;
    }
}
#[derive(Clone,Copy)]
pub(crate) struct Palette{
    pub fill:Option<Color32>,pub stroke:Option<Stroke>,pub ink:Option<Color32>,
}
pub(crate) fn palette(role:Role)->Palette{
    use Role::{
        Hover, LightHover, LinkedPreview, Selected, RequiredReview, RequiredInput, Focus,
        DropTarget, DropHovered, ReviewTint, RowHover,
    };
    let (fill,stroke,ink)=match role{
        Hover=>(Some(theme::hover_palette().overlay),Some(Stroke::new(theme::BUTTON_HOVER_BORDER_WIDTH,theme::border_ink(theme::BorderRole::Focus))),None),
        LightHover=>(Some(theme::hover_palette().light_fill),Some(Stroke::new(theme::BUTTON_HOVER_BORDER_WIDTH,theme::hover_palette().light_border)),Some(theme::primary_action_colors().1)),
        LinkedPreview=>(Some(theme::linked_preview_palette().fill),Some(Stroke::new(theme::LINKED_PREVIEW_BORDER_WIDTH,theme::linked_preview_palette().border)),Some(theme::linked_preview_palette().text)),
        Selected=>(Some(theme::selected_palette().fill),Some(Stroke::new(theme::SELECTION_STROKE_WIDTH,theme::selected_palette().border)),Some(theme::selected_palette().text)),
        RequiredReview=>(Some(theme::one_touch_palette().fill),Some(Stroke::new(theme::ONE_TOUCH_BORDER_WIDTH,theme::one_touch_palette().border)),Some(theme::one_touch_palette().text)),
        RequiredInput=>(Some(theme::required_input_palette().fill),Some(Stroke::new(theme::REQUIRED_INPUT_STROKE_WIDTH,theme::required_input_palette().border)),None),
        Focus=>(None,Some(Stroke::new(theme::BUTTON_HOVER_BORDER_WIDTH,theme::border_ink(theme::BorderRole::Focus))),None),
        DropTarget=>(Some(theme::drop_target_tint()),Some(Stroke::new(theme::MANUAL_ASSIGNMENT_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Focus))),None),
        DropHovered=>(Some(theme::hover_palette().overlay),Some(Stroke::new(theme::BUTTON_HOVER_BORDER_WIDTH,theme::border_ink(theme::BorderRole::Focus))),None),
        ReviewTint=>(Some(theme::one_touch_palette().tint),Some(Stroke::new(theme::ONE_TOUCH_BORDER_WIDTH,theme::one_touch_palette().border)),None),
        // Continuous table rows do not introduce a second border over grid rules.
        RowHover=>(Some(theme::hover_palette().row_fill),None,None),
    };
    Palette{fill,stroke,ink}
}
/// Closed set of approved shapes; callers cannot pass an arbitrary radius.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Geometry{
    Control,Navigation,Compact,Source,Shipment,TableRow,SortHeader,
    DateLeading,DateMiddle,DateTrailing,QuantityUp,QuantityDown,CountDecrease,CountIncrease,
}
impl Geometry{
    pub(crate) fn corners(self)->CornerRadius{
        let r=CONTROL_RADIUS.saturating_sub(theme::FRAME_STROKE_WIDTH as u8);
        let count=CONTROL_RADIUS.saturating_sub(2);
        match self{
            Self::Control=>CornerRadius::same(CONTROL_RADIUS),
            Self::Navigation=>CornerRadius::same(NAVIGATION_RADIUS),
            Self::Compact=>CornerRadius::same(COMPACT_RADIUS),
            Self::Source=>CornerRadius::same(SOURCE_RADIUS as u8),
            Self::Shipment=>CornerRadius::same(theme::ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS as u8),
            Self::TableRow|Self::DateMiddle=>CornerRadius::same(0),
            Self::SortHeader=>CornerRadius::same(2),
            Self::DateLeading=>CornerRadius{nw:r,sw:r,ne:0,se:0},
            Self::DateTrailing=>CornerRadius{nw:0,sw:0,ne:r,se:r},
            Self::QuantityUp=>CornerRadius{nw:3,sw:0,ne:0,se:0},
            Self::QuantityDown=>CornerRadius{nw:0,sw:3,ne:0,se:0},
            Self::CountDecrease=>CornerRadius{nw:count,sw:count,ne:0,se:0},
            Self::CountIncrease=>CornerRadius{nw:0,sw:0,ne:count,se:count},
        }
    }
}
pub(crate) fn button_geometry(role:theme::ButtonRole)->Geometry{
    use theme::ButtonRole::{
        Navigation, ActiveNavigation, ManagementTab, ActiveManagementTab, ActivePageTab, KakaoControl,
        ActiveKakaoControl,
    };
    match role{
        Navigation|ActiveNavigation|ManagementTab|ActiveManagementTab|ActivePageTab=>Geometry::Navigation,
        KakaoControl|ActiveKakaoControl=>Geometry::Compact,
        _=>Geometry::Control,
    }
}
pub(crate) fn item_cell_rect(rect:Rect)->Rect{
    rect.shrink2(egui::Vec2::splat(theme::SPACE_4))
}
pub(crate) fn segment_outline_rect(rect:Rect)->Rect{rect.shrink(0.5)}
pub(crate) fn separate_source_blocks(mut rect:Rect,left:bool,right:bool)->Rect{
    let trim=theme::SOURCE_BLOCK_HORIZONTAL_PADDING+theme::SOURCE_RECOGNIZED_BORDER_WIDTH
        +theme::SOURCE_BLOCK_ADJACENT_GAP*0.5;
    if left{rect.min.x+=trim;}
    if right{rect.max.x-=trim;}
    rect
}
pub(crate) fn focused_source_rect(rect:Rect)->Rect{
    rect.expand((theme::LINKED_PREVIEW_BORDER_WIDTH-theme::SOURCE_RECOGNIZED_BORDER_WIDTH).max(0.0))
}
pub(crate) fn fill_shape(rect:Rect,geometry:Geometry,fill:Color32)->egui::Shape{
    egui::Shape::rect_filled(rect,geometry.corners(),fill)
}
pub(crate) fn outline_shape(rect:Rect,geometry:Geometry,stroke:Stroke)->egui::Shape{
    egui::Shape::rect_stroke(rect,geometry.corners(),stroke,egui::StrokeKind::Inside)
}
#[cfg(test)]
pub(crate) fn painter(ui:&Ui,rect:Rect)->Option<Painter>{
    (rect.is_positive()&&rect.intersects(ui.clip_rect())).then(||ui.painter().clone())
}
pub(crate) fn paint_parts(painter:&Painter,rect:Rect,geometry:Geometry,fill:Option<Color32>,stroke:Option<Stroke>){
    if !rect.is_positive()||!rect.intersects(painter.clip_rect()){return;}
    if let Some(fill)=fill{painter.add(fill_shape(rect,geometry,fill));}
    if let Some(stroke)=stroke{painter.add(outline_shape(rect,geometry,stroke));}
}
pub(crate) fn paint(ui:&Ui,rect:Rect,geometry:Geometry,role:Role){
    let p=palette(role);
    paint_parts(ui.painter(),rect,geometry,p.fill,p.stroke);
}
pub(crate) fn paint_fill(painter:&Painter,rect:Rect,geometry:Geometry,role:Role){
    paint_parts(painter,rect,geometry,palette(role).fill,None);
}
pub(crate) fn paint_outline(painter:&Painter,rect:Rect,geometry:Geometry,role:Role){
    paint_parts(painter,rect,geometry,None,palette(role).stroke);
}
pub(crate) fn button_hover_palette(hovered:bool,focused:bool)->(Option<Color32>,Option<Stroke>){
    (if hovered{palette(Role::Hover).fill}else{None},
        if hovered||focused{palette(Role::Focus).stroke}else{None})
}
/// Segment highlights share a clipped parent with structural frame/divider
/// strokes. Reserve one frame-stroke clearance on every edge so neither
/// the parent's subsequent paint nor edge antialiasing cuts the perimeter.
/// The response and native glyph remain at their original logical bounds.
fn action_hover_rect(rect:Rect,geometry:Geometry)->Rect{
    match geometry{
        Geometry::DateLeading|Geometry::DateMiddle|Geometry::DateTrailing|
        Geometry::QuantityUp|Geometry::QuantityDown|
        Geometry::CountDecrease|Geometry::CountIncrease=>rect.shrink(theme::FRAME_STROKE_WIDTH),
        _=>rect,
    }
}
pub(crate) fn action_hover(ui:&Ui,response:&Response,geometry:Geometry,light:bool){
    if !response.hovered()&&!response.has_focus(){return;}
    let (fill,stroke)=if light{(None,palette(Role::LightHover).stroke)}
        else{button_hover_palette(response.hovered(),response.has_focus())};
    paint_parts(ui.painter(),action_hover_rect(response.rect,geometry),geometry,fill,stroke);
}
/// Common highlight geometry preserves each approved surface hierarchy.
/// A surface uses its own corners, never a second independent outline radius.
const VALUE_PADDING:f32=theme::SPACE_4;
pub(crate) const CONTROL_RADIUS:u8=theme::CONTROL_RADIUS;
const NAVIGATION_RADIUS:u8=4;
const COMPACT_RADIUS:u8=4;
pub(crate) const SOURCE_RADIUS:f32=theme::SOURCE_BLOCK_RADIUS;
pub(crate) fn value_rect(ink:Rect,slot:Rect)->Rect{
    ink.expand(VALUE_PADDING).intersect(slot)
}
pub(crate) fn source_block_rect(text_left:f32,text_right:f32,row_top:f32,row_height:f32)->Option<Rect>{
    if !text_left.is_finite() || !text_right.is_finite()
        || !row_top.is_finite() || !row_height.is_finite()
        || text_right<=text_left || row_height<=2.0*theme::SOURCE_BLOCK_ROW_INSET {
        return None;
    }
    let horizontal=theme::SOURCE_BLOCK_HORIZONTAL_PADDING+theme::SOURCE_RECOGNIZED_BORDER_WIDTH;
    Some(Rect::from_min_max(
        egui::pos2(text_left-horizontal,row_top+theme::SOURCE_BLOCK_ROW_INSET),
        egui::pos2(text_right+horizontal,row_top+row_height-theme::SOURCE_BLOCK_ROW_INSET)
    ))
}
/// Resolve a single fill/stroke pair. Focus and hover replace the resting
/// outline; they are never painted over it. Text is rendered afterwards.
fn action_surface(rest:Color32,rest_stroke:Stroke,light:bool,hovered:bool,focused:bool)->(Color32,Stroke){
    let role=if light{Role::LightHover}else{Role::Hover};
    let p=palette(role);
    let fill=if hovered{
        if light{p.fill.unwrap_or(rest)}else{p.fill.map(|t|composite_opaque(t,rest)).unwrap_or(rest)}
    }else{rest};
    let stroke=if hovered||focused{p.stroke.unwrap_or(rest_stroke)}else{rest_stroke};
    (fill,stroke)
}
/// The persistent state is selected before egui chooses its native frame.
pub(crate) struct ActionState{light:bool,persistent:Option<Role>}
impl From<bool> for ActionState{
    fn from(light:bool)->Self{Self{light,persistent:None}}
}
impl From<(bool,Option<Role>)> for ActionState{
    fn from((light,persistent):(bool,Option<Role>))->Self{Self{light,persistent}}
}
pub(crate) fn persistent_surface(rest:Color32,stroke:Stroke,role:Option<Role>)->(Color32,Stroke){
    if let Some(role)=role{
        let p=palette(role);
        (p.fill.map(|t|composite_opaque(t,rest)).unwrap_or(rest),p.stroke.unwrap_or(stroke))
    }else{(rest,stroke)}
}
pub(crate) fn freight_role(required:bool,review:bool)->Option<Role>{
    States{required,review,..Default::default()}.resolve().map(|role|
        if role==Role::RequiredReview{Role::ReviewTint}else{role})
}
/// The native Button owns its single frame; no custom highlight overlay.
pub(crate) fn action_widget(ui:&mut Ui,rest:Color32,stroke:Stroke,state:impl Into<ActionState>){
    let ActionState{light,persistent}=state.into();
    let widgets=&mut ui.visuals_mut().widgets;
    for (visual,hovered,focused) in [
        (&mut widgets.inactive,false,false),
        (&mut widgets.hovered,true,false),
        (&mut widgets.active,false,true),
        (&mut widgets.open,false,true),
    ]{
        let (fill,border)=if persistent.is_some(){persistent_surface(rest,stroke,persistent)}
            else{action_surface(rest,stroke,light,hovered,focused)};
        visual.bg_fill=fill;
        visual.weak_bg_fill=fill;
        visual.bg_stroke=border;
        visual.expansion=0.0;
    }
}
pub(crate) fn fixed_action_surface(ui:&Ui,response:&Response,geometry:Geometry,rest:Color32,stroke:Stroke,light:bool,interactive:bool){
    let (fill,border)=action_surface(rest,stroke,light,interactive&&response.hovered(),interactive&&response.has_focus());
    paint_parts(ui.painter(),response.rect,geometry,Some(fill),Some(border));
}
pub(crate) fn dropdown_options(ui:&mut Ui){
    let visuals=ui.visuals_mut();
    let selected=palette(Role::Selected);
    let hover=palette(Role::Hover);
    visuals.selection.bg_fill=selected.fill.unwrap_or(theme::management_option_fill(theme::ManagementOptionState::Selected));
    visuals.selection.stroke=Stroke::new(theme::SELECTION_STROKE_WIDTH,selected.ink.unwrap_or(theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)));
    // Opaque blue for native option backgrounds, not a tint over text.
    let fill=theme::management_option_fill(theme::ManagementOptionState::Hovered);
    visuals.widgets.hovered.bg_fill=fill;
    visuals.widgets.hovered.weak_bg_fill=fill;
    visuals.widgets.hovered.bg_stroke=hover.stroke.unwrap_or(Stroke::NONE);
    visuals.widgets.hovered.fg_stroke=Stroke::new(1.5_f32,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
    visuals.widgets.active.bg_fill=fill;
    visuals.widgets.active.weak_bg_fill=fill;
    // Keep the colored frame inside the row even on hover and keyboard focus.
    visuals.widgets.hovered.expansion=0.0;
    visuals.widgets.active.expansion=0.0;
}
pub(crate) fn checked_checkbox(ui:&mut Ui){
    let widgets=&mut ui.visuals_mut().widgets;
    use theme::VisualState;
    for (visual,state) in [
        (&mut widgets.inactive,VisualState::Selected),
        (&mut widgets.hovered,VisualState::Hovered),
        (&mut widgets.active,VisualState::Focused),
        (&mut widgets.open,VisualState::Selected),
    ]{
        if let Some(p)=theme::checkbox_palette(true,state){
            visual.bg_fill=p.fill;
            visual.weak_bg_fill=p.fill;
            visual.bg_stroke=p.outline;
            visual.fg_stroke=p.mark;
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn semantic_highlight_roles_keep_distinct_state_colors(){
        assert_eq!(palette(Role::Hover).stroke.unwrap().width,2.0);
        assert_eq!(palette(Role::RowHover).fill,Some(Color32::from_rgb(0x29,0x37,0x48)));
        assert_eq!(palette(Role::RowHover).stroke,None);
        assert_eq!(palette(Role::LightHover).fill,Some(theme::hover_palette().light_fill));
        assert_eq!(palette(Role::LightHover).ink,Some(theme::primary_action_colors().1));
        assert_eq!(palette(Role::DropHovered).fill,palette(Role::Hover).fill);
        assert_eq!(palette(Role::Selected).fill,Some(theme::selected_palette().fill));
        assert_eq!(palette(Role::RequiredInput).stroke.unwrap().color,Color32::from_rgb(199,107,107));
        assert_ne!(palette(Role::LinkedPreview).fill,palette(Role::RequiredReview).fill);
    }
    #[test]
    fn action_surface_replaces_instead_of_stacking_borders(){
        let rest=theme::primary_action_colors().0;
        let border=Stroke::new(1.0_f32,theme::border_ink(theme::BorderRole::Divider));
        assert_eq!(action_surface(rest,border,true,false,false),(rest,border));
        assert_eq!(action_surface(rest,border,true,true,false),(theme::hover_palette().light_fill,palette(Role::LightHover).stroke.unwrap()));
        assert_eq!(action_surface(rest,border,true,false,true),(rest,palette(Role::LightHover).stroke.unwrap()));
        assert_eq!(value_rect(Rect::from_min_max(egui::pos2(5.0,5.0),egui::pos2(10.0,10.0)),Rect::from_min_max(egui::pos2(3.0,3.0),egui::pos2(12.0,12.0))),Rect::from_min_max(egui::pos2(3.0,3.0),egui::pos2(12.0,12.0)));
    }
    #[test]
    fn priority_preserves_required_and_persistent_states(){
        let all=States{required:true,selected:true,linked:true,review:true,focused:true,hovered:true};
        assert_eq!(all.resolve(),Some(Role::RequiredInput));
        assert_eq!(States{required:false,..all}.resolve(),Some(Role::Selected));
        assert_eq!(States{required:false,selected:false,..all}.resolve(),Some(Role::LinkedPreview));
        assert_eq!(States{required:false,selected:false,linked:false,..all}.resolve(),Some(Role::RequiredReview));
        assert_eq!(States{focused:true,hovered:true,..States::default()}.resolve(),Some(Role::Focus));
        assert_eq!(States::default().resolve(),None);
        assert_eq!(prioritized_stroke(Stroke::NONE,all).color,Color32::from_rgb(199,107,107));
        let fields=FieldHighlights::new([true,true,false],[true,true,false],[false,true,false]);
        assert_eq!(fields.role(0,true),Some(Role::RequiredInput));
        assert_eq!(fields.role(1,true),None);
        assert!(fields.editor_owns(1));
        assert_eq!(fields.role(2,true),Some(Role::RequiredReview));
        assert_eq!(freight_role(true,true),Some(Role::RequiredInput));
        assert_eq!(freight_role(false,true),Some(Role::ReviewTint));
        assert_eq!(persistent_surface(theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill,Stroke::NONE,freight_role(true,true)).1.color,Color32::from_rgb(199,107,107));
    }
    #[test]
    fn common_painter_preserves_parent_clip(){
        let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let r=Rect::from_min_size(ui.min_rect().min,egui::Vec2::splat(16.0));
                assert_eq!(painter(ui,r).unwrap().clip_rect(),ui.clip_rect());
                assert!(painter(ui,Rect::NOTHING).is_none());
            });
        });
    }
}

#[cfg(test)]
#[path = "regression_tests.rs"]
mod rendered_geometry_tests;

#[cfg(test)]
#[test]
fn calendar_adjacent_days_match_the_popup_and_current_days_stay_raised(){
    use theme::{SurfaceRole,VisualState};
    let ctx=egui::Context::default();
    let _=ctx.run(egui::RawInput::default(),|ctx|{
        egui::CentralPanel::default().show(ctx,|ui|{
            calendar_widget(ui,false,false,false);
            assert_eq!(ui.visuals().widgets.inactive.bg_fill,
                theme::surface_palette(SurfaceRole::Modal,VisualState::Normal).fill);
            calendar_widget(ui,false,false,true);
            let day=theme::surface_palette(SurfaceRole::ModalSection,VisualState::Normal).fill;
            assert_eq!(ui.visuals().widgets.inactive.bg_fill,day);
            assert!(day.r()>theme::surface_palette(SurfaceRole::Modal,VisualState::Normal).fill.r());
            calendar_widget(ui,true,false,false);
            assert_eq!(ui.visuals().widgets.inactive.bg_fill,theme::ReviewTone::Info.palette().0);
        });
    });
}
