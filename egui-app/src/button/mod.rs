//! Shared native button rendering and hover/focus policy.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use eframe::egui::{self,Color32,Rect,Response,Sense,Stroke,Ui,Vec2};
use crate::{theme,typography};
use crate::theme::{
    ButtonRole, ACTION_QUIET_HEIGHT, ACTION_STANDARD_HEIGHT, SPACE_4, SPACE_8,
};
use crate::ui_primitives::{ManagementChevronDirection,paint_management_chevron,paint_management_chevron_with_color,paint_chevron_at_angle_scaled};

/// Register the interaction, then delegate painting to the highlight owner.
pub(crate) fn paint_button_hover(ui:&Ui,response:&Response,geometry:crate::highlight::Geometry){
    crate::floating_notice::remember_response(ui.ctx(),response);
    crate::highlight::action_hover(ui,response,geometry,false);
}

/// Fixed-rectangle remove action for compact rows.
pub(crate) fn remove_at(ui:&Ui,hit:Rect,id:egui::Id,enabled:bool)->bool{
    remove_at_response(ui,hit,id,enabled).clicked()
}

/// The response form lets tag editors reuse the same vector glyph and hit
/// geometry as compact table rows, without a font baseline or nested button.
pub(crate) fn remove_at_response(ui:&Ui,hit:Rect,id:egui::Id,enabled:bool)->Response{
    let enabled=enabled && ui.is_enabled();
    let response=ui.interact(hit,id,if enabled{Sense::click()}else{Sense::hover()});
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("remove action",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("remove action",&response,ui.clip_rect(),None);
    let ink=theme::icon_ink(theme::IconRole::Secondary,theme::VisualState::enabled(enabled));
    if enabled{paint_button_hover(ui,&response,crate::highlight::Geometry::Control);}
    let center=hit.center();
    let stroke=Stroke::new(1.5_f32,ink);
    for sign in [-1.0_f32,1.0]{
        ui.painter().with_shared_clip(hit.intersect(ui.clip_rect())).line_segment([
            center+egui::vec2(-4.0,-4.0*sign),
            center+egui::vec2(4.0,4.0*sign)
        ],stroke);
    }
    response
}

/// Shared disclosure chevron, overflow tooltip and hover policy.
pub(crate) fn disclosure_at(
    ui:&Ui,hit:Rect,id:egui::Id,center:egui::Pos2,arrow_clip:Option<Rect>,
    open:bool,overflow:bool,full:&str,geometry:crate::highlight::Geometry
)->Response{
    let painter=ui.painter().with_shared_clip(arrow_clip.unwrap_or(ui.clip_rect()));
    paint_management_chevron(&painter,center,if open{
        ManagementChevronDirection::Down
    }else{ManagementChevronDirection::Right});
    let response=ui.interact(hit,id,Sense::click());
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("disclosure action",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("disclosure action",&response,ui.clip_rect(),None);
    let response=crate::ui_primitives::overflow_tooltip(response,overflow,full);
    paint_button_hover(ui,&response,geometry);
    response
}

/// A disclosure hint inside a larger selection surface. It has its own
/// tooltip/preview target, but no independent click, focus or hover paint.
pub(crate) fn disclosure_preview_at(
    ui:&Ui,hit:Rect,id:egui::Id,center:egui::Pos2,open:bool,overflow:bool,full:&str
)->Response{
    paint_management_chevron(ui.painter(),center,if open{
        ManagementChevronDirection::Down
    }else{ManagementChevronDirection::Right});
    crate::ui_primitives::overflow_tooltip(ui.interact(hit,id,Sense::hover()),overflow,full)
}

const NAVIGATION_PADDING_X: f32 = 12.0;

/// Reserve the larger native caption width for both selection states.
pub(crate) fn navigation_intrinsic_width(ui:&Ui,label:&str,role:ButtonRole)->f32{
    navigation_intrinsic_width_at(ui.ctx(),ui.style(),label,role)
}

fn navigation_intrinsic_width_at(ctx:&egui::Context,style:&egui::Style,label:&str,role:ButtonRole)->f32{
    [false,true].into_iter().map(|active|{
        let text=egui::WidgetText::from(typography::action_label(
            label,action_font_size(role),active,
            theme::text_ink(theme::TextRole::Heading,theme::TextState::Normal),
        ));
        let galley=text.into_galley_impl(ctx,style,egui::text::TextWrapping::no_max_width(),
            egui::TextStyle::Button.into(),egui::Align::Center);
        let padding=if style.visuals.button_frame{2.0*action_padding_x(role)}else{0.0};
        (galley.size().x+padding+2.0*style.spacing.icon_spacing).ceil()
    }).fold(0.0,f32::max)
}

pub(crate) fn main_navigation_strip_width(ui:&Ui,labels:&[&str])->f32{
    let margin=theme::navigation_strip_frame().inner_margin;
    labels.iter().map(|label|navigation_intrinsic_width(ui,label,ButtonRole::Navigation)).sum::<f32>()
        +f32::from(margin.left)+f32::from(margin.right)
}

pub(crate) fn action(ui: &mut Ui, label: &str, role: ButtonRole, enabled: bool) -> Response {
    action_with_min_width(ui, label, role, enabled, 0.0)
}

/// Shared fixed-minimum-width action, for select triggers that must match
/// the 34pt management controls rather than egui's shorter default ComboBox.
pub(crate) fn action_with_min_width(
    ui: &mut Ui, label: &str, role: ButtonRole, enabled: bool, min_width: f32,
) -> Response {
    action_with_palette(ui, label, role, enabled, min_width, false,None,None,None,None,None)
}

/// A file name must not expand its pane; retain the full name in the shared overflow tooltip.
/// Actions embedded in colored review cards retain their original role geometry
/// and hover behavior, but use the shared white action palette when enabled.
pub(crate) fn review_action(ui: &mut Ui, label: &str, role: ButtonRole, enabled: bool) -> Response {
    action_with_palette(ui, label, role, enabled, 0.0, true,None,None,None,None,None)
}

/// One visual role/state contract for standard widgets and fixed-rect actions.
/// Geometry and interaction remain owned by the respective components.
pub(crate) fn action_style(
    role:ButtonRole,enabled:bool,review_white:bool
)->(f32,Color32,Color32,Stroke){
    theme::button_visual(role,theme::VisualState::enabled(enabled),review_white)
}

/// Calendar and dropdown triggers share the common control surface, while
/// preserving their own semantic text and disabled behavior.
pub(crate) fn field_action_palette(enabled:bool,enabled_ink:Color32)
    ->(Color32,Color32,Stroke){
    theme::field_visual(theme::VisualState::enabled(enabled),enabled_ink)
}

pub(crate) fn action_with_emphasis(
    ui:&mut Ui,label:&str,role:ButtonRole,enabled:bool,emphasis:Option<crate::highlight::Role>
)->Response{
    action_with_palette(ui,label,role,enabled,0.0,false,emphasis,None,None,None,None)
}
/// An inert action retains its settled eligibility palette during a short
/// snapshot lock; native input and hover remain disabled even if miscalled.
pub(crate) fn action_while_locked(ui:&mut Ui,label:&str,role:ButtonRole,eligible:bool)->Response{
    action_with_palette(ui,label,role,false,0.0,false,None,Some(eligible),None,None,None)
}
fn action_font_size(role:ButtonRole)->f32 {
    match role {
        ButtonRole::Navigation | ButtonRole::ActiveNavigation => typography::FONT_MAIN_NAV,
        ButtonRole::ManagementTab | ButtonRole::ActiveManagementTab | ButtonRole::ActivePageTab =>
            typography::FONT_MANAGEMENT_TAB,
        ButtonRole::KakaoControl | ButtonRole::ActiveKakaoControl =>
            typography::FONT_METADATA,
        _ => typography::FONT_CONTROL,
    }
}
fn action_padding_x(role:ButtonRole)->f32 {
    match role {
        ButtonRole::Primary => 14.0,
        ButtonRole::Quiet => 8.0,
        ButtonRole::Navigation | ButtonRole::ActiveNavigation => NAVIGATION_PADDING_X,
        ButtonRole::ManagementTab | ButtonRole::ActiveManagementTab | ButtonRole::ActivePageTab => 12.0,
        ButtonRole::KakaoControl | ButtonRole::ActiveKakaoControl => 7.0,
        _ => 12.0,
    }
}
fn action_important(role:ButtonRole,active_subtab:bool)->bool {
    active_subtab || matches!(
        role,
        ButtonRole::Danger | ButtonRole::ActiveNavigation |
        ButtonRole::ActiveManagementTab | ButtonRole::ActivePageTab | ButtonRole::ActiveKakaoControl
    )
}

/// Intrinsic single-line budget for the native three-atom registry button.
/// egui 0.33.3 reserves two icon-spacing gaps and framed button padding.
/// Use the native galley rather than a character-count estimate. The rounded
/// minimum is also passed to the existing native renderer.
pub(crate) fn registry_action_width(ui:&Ui,label:&str,role:ButtonRole,minimum:f32)->f32{
    registry_action_width_at(ui.ctx(),ui.style(),label,role,minimum)
}

/// Same native caption budget before a window exists and inside its Ui.
pub(crate) fn registry_action_width_at(ctx:&egui::Context,style:&egui::Style,
    label:&str,role:ButtonRole,minimum:f32)->f32{
    assert!(matches!(role,ButtonRole::Standard|ButtonRole::Danger));
    let caption=egui::WidgetText::from(typography::action_label(label,
        action_font_size(role),action_important(role,false),Color32::PLACEHOLDER));
    let galley=caption.into_galley_impl(ctx,style,egui::text::TextWrapping::no_max_width(),
        egui::TextStyle::Button.into(),egui::Align::Center);
    (galley.size().x+2.0*action_padding_x(role)+2.0*style.spacing.icon_spacing)
        .max(minimum).ceil()
}

/// A standard navigation action with the end of its caption highlighted.
pub(crate) fn path_action(ui:&mut Ui,label:&str,current_start:usize,min_width:f32,enabled:bool)->Response{
    action_with_palette(ui,label,ButtonRole::Standard,enabled,min_width,false,None,None,None,None,
        Some(current_start))
}

fn action_with_palette(
    ui:&mut Ui,label:&str,role:ButtonRole,enabled:bool,min_width:f32,review_white:bool,
    emphasis:Option<crate::highlight::Role>,locked_visual:Option<bool>,
    segment:Option<crate::highlight::Geometry>,padding_override:Option<f32>,current_start:Option<usize>,
)->Response{
    let active_subtab=segment.is_some();
    let effective_enabled=enabled && ui.is_enabled();
    let visual_enabled=locked_visual.unwrap_or(effective_enabled);
    let (height,fill,color,stroke)=action_style(role,visual_enabled,review_white);
    let header_tab=active_subtab&&matches!(role,ButtonRole::ManagementTab|ButtonRole::ActiveManagementTab);
    let height=if header_tab{theme::SECTION_HEADER_HEIGHT-theme::SPACE_4}else{height};
    let color=if active_subtab && effective_enabled{
        theme::text_ink(theme::TextRole::Heading,theme::TextState::Normal)
    }else{color};
    let light_surface=effective_enabled&&fill==theme::primary_action_colors().0;
    let font_size=action_font_size(role);
    // Scoped spacing prevents one button role from changing the padding of
    // neighboring buttons, fields and navigation controls.
    let padding_x=padding_override.unwrap_or_else(||if header_tab{theme::SPACE_6}else{action_padding_x(role)});
    let geometry=segment.unwrap_or_else(||crate::highlight::button_geometry(role));
    // All light-filled actions (Primary and Emphasized) use regular-weight
    // captions app-wide. Selected tabs and destructive actions retain their
    // distinct typography; size, color, padding and behavior are unchanged.
    let important=action_important(role,active_subtab);
    // A scoped native button advances the outer cursor after rendering.
    // Preflight wrapping in the outer row, where the true remaining width
    // is known, before the scope can expand the parent's minimum extent.
    if ui.layout().is_horizontal()&&ui.layout().main_wrap(){
        let needed=navigation_intrinsic_width(ui,label,role).max(min_width);
        let remaining=ui.available_size_before_wrap().x;
        if needed>remaining&&remaining<ui.available_width(){
            ui.end_row();
        }
    }
    let response=ui.scope(|ui| {
        let padding_y = match role {
            _ if header_tab=>0.0,
            ButtonRole::KakaoControl | ButtonRole::ActiveKakaoControl => 2.0,
            ButtonRole::ManagementTab | ButtonRole::ActiveManagementTab | ButtonRole::ActivePageTab => 6.0,
            _ => 6.0,
        };
        ui.spacing_mut().button_padding = Vec2::new(padding_x, padding_y);
        // Native hitbox and text share a fixed font-role baseline; changing
        // the caption never moves the glyphs vertically.
        let caption_text=if let Some(start)=current_start.filter(|_|effective_enabled){
            let mut job=egui::text::LayoutJob::default();
            let font=typography::input_control_font();
            job.append(&label[..start],0.0,egui::TextFormat::simple(font.clone(),color));
            job.append(&label[start..],0.0,egui::TextFormat::simple(font,theme::category_ink(theme::CategoryInkRole::Current)));
            egui::WidgetText::from(job)
        }else{
            egui::WidgetText::from(typography::action_label(label,font_size,important,color))
        };
        let galley=caption_text.into_galley_impl(ui.ctx(),ui.style(),egui::text::TextWrapping::no_max_width(),
                egui::TextStyle::Button.into(),egui::Align::Center);
        let caption=egui::Id::new("action-caption");
        let mut button=egui::Button::new((
            egui::Atom::grow(),
            egui::Atom::custom(caption,galley.size()),
            egui::Atom::grow(),
        ))
            .corner_radius(geometry.corners())
            .min_size(Vec2::new(min_width, height));
        if effective_enabled{
            crate::highlight::action_widget(ui,fill,stroke,(light_surface,emphasis));
        }else{
            let (fill,stroke)=crate::highlight::persistent_surface(fill,stroke,emphasis);
            button=button.fill(fill).stroke(stroke);
        }
        ui.add_enabled_ui(enabled,|ui|{
            let layout=button.atom_ui(ui);
            if let Some(slot)=layout.rect(caption).filter(|_|galley.mesh_bounds.is_positive()){
                let pos=egui::pos2(slot.center().x-galley.size().x*0.5,
                    layout.response.rect.top()+typography::control_text_baseline_y(ui,layout.response.rect.height(),&galley));
                ui.painter().galley(pos,galley,color);
            }
            let response=layout.response;
            response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,effective_enabled,label));
            response
        }).inner
    }).inner;
    #[cfg(test)]
    crate::ui_test_support::record_control_response("button",&response,ui.clip_rect(),Some(height));
    if effective_enabled {
        crate::floating_notice::remember_response(ui.ctx(),&response);
    }
    response
}

/// Frameless Windows controls share a single 32pt hit area and precise
/// vector marks. Unicode "-", "□" and "×" had different font baselines.
#[derive(Clone, Copy)]
pub(crate) enum WindowControl {
    Minimize,
    Maximize,
    Close,
}

pub(crate) fn window_control(ui: &mut Ui, control: WindowControl) -> Response {
    let response = ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::ZERO;
        ui.add(
            egui::Button::new("")
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .min_size(Vec2::splat(ACTION_QUIET_HEIGHT))
        )
    }).inner;
    // Window chrome uses the same hover outline as every other actionable
    // control, without shifting the 32pt hit rectangle or painted glyph.
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("window action",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("window action",&response,ui.clip_rect(),None);
    paint_button_hover(ui,&response,crate::highlight::Geometry::Compact);
    let center = response.rect.center();
    let ink = theme::icon_ink(theme::IconRole::Interactive,theme::VisualState::pointer(true,response.hovered()));
    let line = Stroke::new(1.35_f32, ink);
    let painter = ui.painter();
    match control {
        WindowControl::Minimize => {
            painter.line_segment(
                [egui::pos2(center.x - 5.0, center.y),
                 egui::pos2(center.x + 5.0, center.y)], line
            );
        }
        WindowControl::Maximize => {
            let left = center.x - 5.0;
            let right = center.x + 5.0;
            let top = center.y - 5.0;
            let bottom = center.y + 5.0;
            for (a, b) in [
                (egui::pos2(left, top), egui::pos2(right, top)),
                (egui::pos2(right, top), egui::pos2(right, bottom)),
                (egui::pos2(right, bottom), egui::pos2(left, bottom)),
                (egui::pos2(left, bottom), egui::pos2(left, top)),
            ] {
                painter.line_segment([a, b], line);
            }
        }
        WindowControl::Close => {
            painter.line_segment(
                [egui::pos2(center.x - 5.0, center.y - 5.0),
                 egui::pos2(center.x + 5.0, center.y + 5.0)], line
            );
            painter.line_segment(
                [egui::pos2(center.x + 5.0, center.y - 5.0),
                 egui::pos2(center.x - 5.0, center.y + 5.0)], line
            );
        }
    }
    response
}

/// Fixed notification surface: bell and count own disjoint slots in all
/// unread states. The ordinary action renderer owns the frame and hover.
fn notification_button_slots(rect:Rect,count_width:f32)->(Rect,Rect){
    let bell=Rect::from_min_size(rect.min,Vec2::new(ACTION_STANDARD_HEIGHT,rect.height()));
    let count=Rect::from_min_max(
        egui::pos2(bell.right()+SPACE_4,rect.top()),
        egui::pos2((bell.right()+SPACE_4+count_width).min(rect.right()),rect.bottom())
    );
    (bell,count)
}
fn notification_count_galley(ui:&Ui)->std::sync::Arc<egui::Galley>{
    typography::client_table_metadata_galley(ui,"99+",theme::message_ink(theme::MessageInkRole::Error))
}

fn notification_intrinsic_width(count_width:f32)->f32{
    ACTION_STANDARD_HEIGHT+count_width+SPACE_8
}

/// The current right-aligned chrome: three window controls, the existing
/// compact spacing, the explicit gap and the full notification surface.
pub(crate) fn header_actions_min_width(ui:&Ui)->f32{
    3.0*ACTION_QUIET_HEIGHT+3.0*SPACE_4+SPACE_8
        +notification_intrinsic_width(notification_count_galley(ui).size().x)
}

pub(crate) fn notification_button(ui:&mut Ui,unread:usize)->Response{
    let max_count=notification_count_galley(ui);
    let width=notification_intrinsic_width(max_count.size().x);
    let response=action_with_min_width(ui,"",ButtonRole::Standard,true,width);
    let (bell,count)=notification_button_slots(response.rect,max_count.size().x);
    let center=bell.center();
    let ink=theme::icon_ink(theme::IconRole::Interactive,theme::VisualState::pointer(true,response.hovered()));
    let stroke=Stroke::new(1.55_f32,ink);
    let p=|x:f32,y:f32|center+egui::vec2(x,y);
    let painter=ui.painter();
    // Native vector bell, independent of platform emoji/font availability.
    painter.add(egui::Shape::line(vec![p(-7.0,4.0),p(-5.0,1.0),p(-5.0,-3.0),
        p(-3.5,-6.0),p(0.0,-7.5),p(3.5,-6.0),p(5.0,-3.0),
        p(5.0,1.0),p(7.0,4.0),p(-7.0,4.0)],stroke));
    painter.add(egui::Shape::line(vec![p(-2.0,6.0),p(0.0,7.5),p(2.0,6.0)],stroke));
    if unread>0{
        let label=if unread>99{"99+".to_owned()}else{unread.to_string()};
        let galley=typography::client_table_metadata_galley(ui,&label,theme::message_ink(theme::MessageInkRole::Error));
        let origin=count.center()-galley.size()/2.0;
        painter.with_shared_clip(count.intersect(ui.clip_rect())).galley(origin,galley,theme::message_ink(theme::MessageInkRole::Error));
    }
    response
}
#[cfg(test)]
mod notification_button_geometry_tests{
    use super::*;
    #[test]
    fn bell_and_maximum_badge_have_disjoint_fixed_slots(){
        let width=26.0;
        let rect=Rect::from_min_size(egui::Pos2::ZERO,
            Vec2::new(ACTION_STANDARD_HEIGHT+width+SPACE_8,ACTION_STANDARD_HEIGHT));
        let (bell,count)=notification_button_slots(rect,width);
        assert!(bell.right()<count.left());
        assert!(rect.contains_rect(bell)&&rect.contains_rect(count));
        assert_eq!(count.width(),width);
    }
}

/// Native navigation buttons retain their existing optional permission
/// scope. Fixed-rectangle step buttons deliberately use interact instead.
fn navigation_native_button(
    ui:&mut Ui,size:Vec2,button:egui::Button<'_>,enabled:Option<bool>
)->Response{
    let place=|slot:&mut Ui|slot.shared_add_sized(size,button);
    match enabled{
        Some(enabled)=>ui.add_enabled_ui(enabled,place).inner,
        None=>place(ui),
    }
}


/// Paint the more-actions glyph without depending on an ellipsis font.
fn paint_workflow_auxiliary_content(
    painter:&egui::Painter,center:egui::Pos2,ink:Color32
){
    for offset in [-theme::SPACE_4,0.0,theme::SPACE_4]{
        painter.circle_filled(center+Vec2::new(offset,0.0),1.0,ink);
    }
}

/// Fixed-size workflow actions share one renderer; callers retain workflow IDs
/// and business transitions. Stage controls keep hover when disabled because
/// they also open the existing order preview.
#[derive(Clone, Copy)]
pub(crate) enum WorkflowFixedAction<'a> {
    More,
    PreviousStage,
    Stage(&'a str),
}

pub(crate) fn workflow_fixed_action(
    ui:&mut Ui,id:egui::Id,rect:Rect,
    action:WorkflowFixedAction<'_>,enabled:bool
)->Response{
    let response=ui.interact(
        rect,id,if enabled{Sense::click()}else{Sense::hover()}
    );
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("workflow action",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("workflow action",&response,ui.clip_rect(),None);
    let stage=matches!(action,WorkflowFixedAction::Stage(_));
    let role=if stage{theme::ButtonRole::Emphasized}else{theme::ButtonRole::Standard};
    let (_,fill,ink,stroke)=crate::button::action_style(role,enabled,false);
    let light_surface=enabled&&fill==theme::primary_action_colors().0;
    let rest_stroke=if !stage || !enabled{stroke}else{Stroke::NONE};
    crate::highlight::fixed_action_surface(ui,&response,crate::highlight::Geometry::Navigation,fill,rest_stroke,light_surface,enabled||stage);
    let painter=ui.painter();
    match action{
        WorkflowFixedAction::More=>
            paint_workflow_auxiliary_content(painter,rect.center(),ink),
        WorkflowFixedAction::PreviousStage=>{
            let center=rect.center();
            let p=|x,y|center+Vec2::new(x,y);
            let stroke=Stroke::new(1.5,ink);
            painter.add(egui::Shape::line(vec![p(-2.0,-5.0),p(-6.0,-1.0),p(-2.0,3.0)],stroke));
            painter.add(egui::Shape::line(vec![p(-6.0,-1.0),p(1.5,-1.0),p(4.5,0.0),
                p(6.0,2.0),p(6.0,5.0)],stroke));
        }
        WorkflowFixedAction::Stage(text)=>{
            let galley=painter.layout_no_wrap(
                text.to_owned(),
                egui::FontId::proportional(typography::FONT_CONTROL),ink
            );
            painter.with_shared_clip(rect.shrink2(Vec2::new(theme::SPACE_8,0.0)))
                .galley(egui::Pos2::new(
                    rect.center().x-galley.size().x/2.0,
                    rect.center().y-galley.size().y/2.0
                ),galley,ink);
        }
    }
    if enabled || stage{
        crate::floating_notice::remember_response(ui.ctx(),&response);
    }
    response
}

/// Common management date group used by Order History and Excel History.
/// The shared component owns the outer 36pt frame, 34pt content clip,
/// asymmetric end caps, divider-safe hover geometry and arrow rendering.
/// Consumers own only the date value, callbacks and calendar popup.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ManagementDateSegmentEdge{Leading,Middle,Trailing}

fn management_date_segment_geometry(edge:ManagementDateSegmentEdge)->crate::highlight::Geometry{
    match edge{
        ManagementDateSegmentEdge::Leading=>crate::highlight::Geometry::DateLeading,
        ManagementDateSegmentEdge::Middle=>crate::highlight::Geometry::DateMiddle,
        ManagementDateSegmentEdge::Trailing=>crate::highlight::Geometry::DateTrailing,
    }
}
#[cfg(test)]
fn management_date_segment_corners(edge:ManagementDateSegmentEdge)->egui::CornerRadius{
    management_date_segment_geometry(edge).corners()
}

/// Keep the date segment's hit target, fill, asymmetric rounding and hover
/// tied to one component. The caller must not paint a second hover layer.
pub(crate) fn management_date_segment(
    ui:&mut Ui,label:&str,width:f32,edge:ManagementDateSegmentEdge
)->Response{
    let geometry=management_date_segment_geometry(edge);
    let corners=geometry.corners();
    let direction=match label {
        "‹"=>Some(ManagementChevronDirection::Left),
        "›"=>Some(ManagementChevronDirection::Right),
        _=>None
    };
    let display=if direction.is_some(){""}else{label};
    // The native button must fit the reserved 34pt segment, including
    // the calendar glyph's line box. The normal 8pt vertical padding
    // can make that button taller than the clipped segmented interior.
    let original_padding=ui.spacing().button_padding;
    ui.spacing_mut().button_padding=Vec2::new(theme::SPACE_4,theme::SPACE_6);
    let response=navigation_native_button(
        ui,Vec2::new(width,theme::ACTION_STANDARD_HEIGHT),
        egui::Button::new(typography::action_label(
            display,typography::FONT_DATE_TOOL_GLYPH,false,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)
        ))
            .fill(theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill)
            .stroke(Stroke::NONE)
            .corner_radius(corners),
        None
    );
    ui.spacing_mut().button_padding=original_padding;
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("date segment",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("date segment",&response,ui.clip_rect(),None);
    paint_button_hover(ui,&response,geometry);
    if let Some(direction)=direction{
        let painter=ui.painter().with_shared_clip(response.rect);
        paint_management_chevron(
            &painter,response.rect.center(),direction
        );
    }
    response
}

/// The single date-navigation surface used by calendar arrows and compact
/// count steppers. Geometry, border, fill, radius and hover treatment must not
/// drift between controls that share the date-picker visual language.
#[derive(Clone,Copy)]
pub(crate) enum DateNavigationSegmentGlyph{
    CountStep { increase: bool },
    Chevron(ManagementChevronDirection),
    CompactVerticalChevron { up: bool },
}

/// Count symbols are geometric strokes, not unrelated font glyphs.
/// Both horizontal bars have the same length and the same center line.
fn paint_count_step_symbol(painter:&egui::Painter,center:egui::Pos2,increase:bool,ink:Color32){
    let half=4.0;
    let stroke=Stroke::new(1.8_f32,ink);
    painter.line_segment(
        [center-egui::vec2(half,0.0),center+egui::vec2(half,0.0)],stroke
    );
    if increase{
        painter.line_segment(
            [center-egui::vec2(0.0,half),center+egui::vec2(0.0,half)],stroke
        );
    }
}

/// A borderless segment button; its parent owns the only outer border.
/// The horizontal navigator uses native allocation. The two compact
/// stepper forms share exact-rect hit testing and hover painting.
pub(crate) fn date_navigation_segment_button(
    ui:&mut Ui,width:f32,enabled:bool,
    glyph:DateNavigationSegmentGlyph
)->Response{
    date_navigation_segment_button_with_fill(ui,width,enabled,glyph,None)
}

pub(crate) fn date_navigation_segment_button_with_fill(
    ui:&mut Ui,width:f32,enabled:bool,
    glyph:DateNavigationSegmentGlyph,feedback_fill:Option<Color32>
)->Response{
    let enabled=enabled && ui.is_enabled();
    if let DateNavigationSegmentGlyph::Chevron(direction)=glyph{
        let height=ui.available_height();
        let normal_fill=theme::surface_palette(theme::SurfaceRole::NavigationSegment,theme::VisualState::enabled(enabled)).fill;
        // Disabled endpoints retain their established contrast and behavior.
        let fill=if enabled{feedback_fill.unwrap_or(normal_fill)}else{normal_fill};
        let spacing=ui.spacing().clone();
        // The joined control's inner height is smaller than the regular
        // button minimum. Let the pager segment keep its reserved bounds.
        ui.spacing_mut().interact_size.y=height;
        ui.spacing_mut().button_padding.y=0.0;
        let response=navigation_native_button(
            ui,Vec2::new(width,height),
            egui::Button::new("").fill(fill).stroke(Stroke::NONE).corner_radius(crate::highlight::Geometry::DateMiddle.corners()),
            Some(enabled)
        );
        *ui.spacing_mut()=spacing;
        #[cfg(test)]
        crate::ui_test_support::record_highlight_target("navigation segment",response.rect,ui.clip_rect());
        #[cfg(test)]
        crate::ui_test_support::record_control_response("navigation segment",&response,ui.clip_rect(),None);
        let ink=theme::icon_ink(theme::IconRole::Navigation,theme::VisualState::pointer(enabled,response.hovered()));
        if enabled{crate::button::paint_button_hover(ui,&response,crate::highlight::Geometry::DateMiddle);}
        let painter=ui.painter().with_shared_clip(response.rect);
        paint_management_chevron_with_color(&painter,response.rect.center(),direction,ink);
        return response;
    }
    // Preserve the established IDs, exact hit area and separate corner
    // geometry of the horizontal count and half-height vertical steppers.
    let rect=ui.max_rect().intersect(ui.clip_rect());
    let (id,geometry)=match glyph{
        DateNavigationSegmentGlyph::CompactVerticalChevron{up}=>(
            "compact-chevron",if up{crate::highlight::Geometry::QuantityUp}else{crate::highlight::Geometry::QuantityDown}
        ),
        DateNavigationSegmentGlyph::CountStep{increase}=>(
            "count-step",if increase{crate::highlight::Geometry::CountIncrease}else{crate::highlight::Geometry::CountDecrease}
        ),
        DateNavigationSegmentGlyph::Chevron(_)=>unreachable!("handled above"),
    };
    let corners=geometry.corners();
    let response=ui.interact(rect,ui.id().with(id),
        if enabled{Sense::click()}else{Sense::hover()});
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("step segment",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("step segment",&response,ui.clip_rect(),None);
    let painter=ui.painter().with_shared_clip(rect);
    let (fill,ink)=match glyph{
        DateNavigationSegmentGlyph::CompactVerticalChevron{..}=>{
            let ink=theme::icon_ink(theme::IconRole::Navigation,theme::VisualState::pointer(enabled,response.hovered()));
            (if enabled{None}else{Some(theme::surface_palette(theme::SurfaceRole::NavigationSegment,theme::VisualState::Disabled).fill)},ink)
        }
        DateNavigationSegmentGlyph::CountStep{..}=>{
            let (_,fill,ink,_)=crate::button::action_style(theme::ButtonRole::Standard,enabled,false);
            (Some(fill),ink)
        }
        DateNavigationSegmentGlyph::Chevron(_)=>unreachable!("handled above"),
    };
    if let Some(fill)=fill{painter.rect_filled(rect,corners,fill);}
    if enabled{paint_button_hover(ui,&response,geometry);}
    match glyph{
        DateNavigationSegmentGlyph::CompactVerticalChevron{up}=>{
            let angle=if up{-std::f32::consts::FRAC_PI_2}else{std::f32::consts::FRAC_PI_2};
            paint_chevron_at_angle_scaled(&painter,rect.center(),angle,0.0,ink,0.72);
        }
        DateNavigationSegmentGlyph::CountStep{increase}=>
            paint_count_step_symbol(&painter,rect.center(),increase,ink),
        DateNavigationSegmentGlyph::Chevron(_)=>unreachable!("handled above"),
    }
    response
}

/// Calendar cells use the shared action hover policy without changing grid geometry.
pub(crate) fn calendar_day(grid:&mut Ui,day:&str,size:Vec2,selected:bool,today:bool,in_month:bool,holiday:Option<&str>,ink:Color32)->Response{
    let response=grid.scope(|ui|{
        crate::highlight::calendar_widget(ui,selected,today,in_month);
        ui.spacing_mut().button_padding=Vec2::ZERO;
        let label=typography::calendar_day_label(day,today,holiday,ink,(size.x-12.0).max(1.0));
        let accessible_label=label.text.clone();
        let galley=ui.fonts_mut(|fonts|fonts.layout_job(label));
        let response=ui.shared_add_sized(size,
            egui::Button::new("").frame(true).corner_radius(crate::highlight::Geometry::TableRow.corners()));
        // Anchor every day number at the same top-center baseline.
        let origin=egui::pos2(response.rect.center().x-galley.rect.center().x,
            response.rect.top()+theme::SPACE_6-galley.rect.top());
        ui.painter().with_shared_clip(response.rect.shrink(theme::FRAME_STROKE_WIDTH))
            .galley(origin,galley,ink);
        response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,ui.is_enabled(),accessible_label.as_str()));
        response
    }).inner;
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("calendar day",response.rect,grid.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("calendar day",&response,grid.clip_rect(),None);
    if grid.is_enabled(){crate::floating_notice::remember_response(grid.ctx(),&response);}
    response
}

/// Shared bordered option, standalone or one half of a joined pair.
pub(crate) fn dispatch_origin(right:&mut Ui,label:&str,selected:bool,editable:bool,emphasis:Option<crate::highlight::Role>,left_segment:Option<bool>,min_width:f32)->Response{
    bordered_choice(right,label,selected,editable,emphasis,left_segment,min_width)
}

fn bordered_choice(
    right:&mut Ui,label:&str,selected:bool,editable:bool,emphasis:Option<crate::highlight::Role>,
    left_segment:Option<bool>,min_width:f32,
)->Response{
    let effective_enabled=editable&&right.is_enabled();
    let response=right.scope(|ui|{
        let fill=if selected{theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Selected).fill}else{theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill};
        let stroke=Stroke::new(theme::FRAME_STROKE_WIDTH,
            if selected{theme::border_ink(theme::BorderRole::Focus)}else{theme::border_ink(theme::BorderRole::Divider)});
        let mut corners=crate::highlight::Geometry::Control.corners();
        match left_segment {
            Some(true)=>{corners.ne=0;corners.se=0;}
            Some(false)=>{corners.nw=0;corners.sw=0;}
            None=>{}
        }
        let mut button=egui::Button::new(typography::joined_selector_label(
            label,
            if selected{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)}else{theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)}
        )) // The native small mode removes the inherited interact-size floor and
        // vertical padding; the explicit minimum remains the full 34pt.
         .small().min_size(Vec2::new(min_width,theme::JOINED_SELECTOR_OUTER_HEIGHT))
         .corner_radius(corners);
        if effective_enabled{crate::highlight::action_widget(ui,fill,stroke,(false,emphasis));}
        else{
            let (fill,stroke)=crate::highlight::persistent_surface(fill,stroke,emphasis);
            button=button.fill(fill).stroke(stroke);
            // A read-only selection still carries the active review signal.
            // Disable input, not the review frame's contrast.
            if emphasis.is_some(){ui.visuals_mut().disabled_alpha=1.0;}
        }
        ui.add_enabled(editable,button)
    }).inner;
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("dispatch origin",response.rect,right.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("dispatch origin",&response,right.clip_rect(),None);
    if effective_enabled{crate::floating_notice::remember_response(right.ctx(),&response);}
    response
}

#[cfg(test)]
mod shared_action_style_tests{
    use super::*;
    use crate::theme::{BUTTON_HOVER_BORDER_WIDTH, FRAME_STROKE_WIDTH, SOFT_DIVIDER_WIDTH};
    use crate::highlight::button_hover_palette;

    #[test]
    fn blue_pointer_hover_and_keyboard_focus_have_independent_paint(){
        let hover_border=Stroke::new(BUTTON_HOVER_BORDER_WIDTH,Color32::from_rgb(117,181,255));
        let focus_border=hover_border;
        assert_ne!(Color32::from_rgb(143,197,255),Color32::WHITE);
        assert_eq!(Color32::from_rgb(143,197,255),Color32::from_rgb(143,197,255));
        assert_eq!(button_hover_palette(false,false),(None,None));
        assert_eq!(button_hover_palette(true,false),(Some(Color32::from_rgba_unmultiplied_const(117,181,255,66)),Some(hover_border)));
        assert_eq!(button_hover_palette(false,true),(None,Some(focus_border)));
        assert_eq!(button_hover_palette(true,true),(Some(Color32::from_rgba_unmultiplied_const(117,181,255,66)),Some(focus_border)));
        let ctx=egui::Context::default();
        theme::install(&ctx);
        let style=ctx.style();
        assert_eq!(style.visuals.widgets.hovered.bg_fill,Color32::from_rgb(47,62,74));
        assert_eq!(style.visuals.widgets.hovered.weak_bg_fill,Color32::from_rgb(47,62,74));
        assert_eq!(style.visuals.widgets.hovered.bg_stroke,
            Stroke::new(BUTTON_HOVER_BORDER_WIDTH,Color32::from_rgb(117,181,255)));
        assert_eq!(style.visuals.widgets.hovered.expansion,0.0);
    }

    #[test]
    fn fixed_and_native_actions_use_the_same_standard_and_emphasized_palette(){
        let (_,fill,ink,stroke)=action_style(ButtonRole::Standard,true,false);
        assert_eq!((fill,ink,stroke),(Color32::from_rgb(44,44,46),Color32::from_gray(237),Stroke::new(FRAME_STROKE_WIDTH,Color32::from_rgb(85,83,91))));
        let (_,fill,ink,stroke)=action_style(ButtonRole::Emphasized,true,false);
        assert_eq!((fill,ink,stroke),(Color32::WHITE,Color32::from_gray(23),Stroke::NONE));
        for role in [ButtonRole::Standard,ButtonRole::Emphasized,ButtonRole::TableSecondary]{
            let (_,fill,ink,stroke)=action_style(role,false,false);
            assert_eq!((fill,ink,stroke),(Color32::from_rgb(26,26,28),Color32::from_gray(124),
                Stroke::new(FRAME_STROKE_WIDTH,Color32::from_rgb(59,57,65))));
        }
    }

    #[test]
    fn special_review_and_field_roles_retain_their_own_appearance(){
        let (_,fill,ink,stroke)=action_style(ButtonRole::Standard,true,true);
        assert_eq!((fill,ink,stroke),(Color32::WHITE,Color32::from_gray(23),Stroke::new(1.0_f32,Color32::from_rgb(85,83,91))));
        let (_,fill,ink,stroke)=action_style(ButtonRole::Standard,false,true);
        assert_eq!((fill,ink,stroke),(Color32::from_rgb(26,26,28),Color32::from_gray(124),Stroke::new(1.0_f32,Color32::from_rgb(85,83,91))));
        let (_,fill,ink,stroke)=action_style(ButtonRole::Ghost,false,false);
        assert_eq!((fill,ink,stroke),(Color32::TRANSPARENT,Color32::from_gray(124),Stroke::NONE));
        for ink in [Color32::from_gray(237),Color32::from_gray(185)]{
            assert_eq!(field_action_palette(true,ink),(Color32::from_rgb(44,44,46),ink,Stroke::new(SOFT_DIVIDER_WIDTH,Color32::from_rgb(85,83,91))));
            assert_eq!(field_action_palette(false,ink),(Color32::from_rgb(26,26,28),Color32::from_gray(124),
                Stroke::new(FRAME_STROKE_WIDTH,Color32::from_rgb(59,57,65))));
        }
    }
}

// Shared controls and presentation profiles.
/// A compact KakaoTalk identity mark, used only as a visual menu prefix.
/// The native Kakao HWND and order-matching logic remain unchanged.
pub(crate) fn kakao_menu_icon(ui:&mut Ui) -> Response {
    let side=theme::KAKAO_MENU_ICON_SIZE;
    let (rect,response)=ui.shared_allocate_exact_size(Vec2::splat(side),Sense::hover());
    let painter=ui.painter();
    painter.rect_filled(rect,4.0,theme::kakao_icon_ink(theme::KakaoIconPart::Background));
    let bubble=Rect::from_min_max(
        egui::pos2(rect.left()+3.6,rect.top()+4.7),
        egui::pos2(rect.right()-3.6,rect.bottom()-5.8),
    );
    painter.rect_filled(bubble,5.0,theme::kakao_icon_ink(theme::KakaoIconPart::Bubble));
    painter.add(egui::Shape::convex_polygon(vec![
        egui::pos2(rect.left()+6.0,rect.bottom()-6.5),
        egui::pos2(rect.left()+5.3,rect.bottom()-3.0),
        egui::pos2(rect.left()+9.2,rect.bottom()-6.3),
    ],theme::kakao_icon_ink(theme::KakaoIconPart::Bubble),Stroke::NONE));
    for dx in [-2.8,0.0,2.8] {
        painter.circle_filled(
            egui::pos2(rect.center().x+dx,rect.center().y-0.8),
            0.75,theme::kakao_icon_ink(theme::KakaoIconPart::Background)
        );
    }
    response
}

/// Conservative row budget for three standard actions of up to five
/// full-width glyphs each. Keep the shared font and horizontal padding
/// owned by the button module, not by the calling screen.
pub(crate) fn three_standard_actions_fit(ui:&Ui,width:f32)->bool{
    let minimum=3.0*(5.0*typography::FONT_CONTROL+26.0)
        +2.0*ui.spacing().item_spacing.x;
    width>=minimum
}

/// F: a single resting strip with native individual tab hit targets.
#[derive(Clone,Copy)]
enum NavigationStripKind{Main,Management,Page,Compact}

fn navigation_strip(ui:&mut Ui,labels:&[(&str,bool,bool)],kind:NavigationStripKind,wrap:bool)->Option<usize>{
    let mut pressed=None;
    theme::navigation_strip_frame().show(ui,|content|{
        let draw=|bar:&mut Ui|{
            bar.spacing_mut().item_spacing.x=0.0;
            for (index,(title,active,enabled)) in labels.iter().enumerate(){
                let role=match (kind,*active){
                    (NavigationStripKind::Main,false)=>ButtonRole::Navigation,
                    (NavigationStripKind::Main,true)=>ButtonRole::ActiveNavigation,
                    (NavigationStripKind::Page,true)=>ButtonRole::ActivePageTab,
                    (_,false)=>ButtonRole::ManagementTab,
                    (NavigationStripKind::Management|NavigationStripKind::Compact,true)=>ButtonRole::ActiveManagementTab,
                };
                let width=if wrap&&labels.len()>2&&matches!(kind,NavigationStripKind::Management){
                    navigation_intrinsic_width(bar,title,ButtonRole::ManagementTab)
                        .max(navigation_intrinsic_width(bar,title,ButtonRole::ActiveManagementTab))
                }else{navigation_intrinsic_width(bar,title,role)};
                let response=if matches!(kind,NavigationStripKind::Compact){
                    let padding=theme::SPACE_6;
                    action_with_palette(bar,title,role,*enabled,width-2.0*(action_padding_x(role)-padding),
                        false,None,None,None,Some(padding),None)
                }else{action_with_min_width(bar,title,role,*enabled,width)};
                if response.clicked(){
                    pressed=Some(index);
                }
            }
        };
        if wrap{content.horizontal_wrapped(draw);}else{content.horizontal(draw);}
    });
    pressed
}

pub(crate) fn main_navigation_tabs(ui:&mut Ui,labels:&[(&str,bool,bool)])->Option<usize>{
    // The horizontal header centers this exact footprint. Draw the frame
    // inside a top-down child so the inherited horizontal cross-axis
    // cannot expand its body toward the header's bottom edge.
    let role=ButtonRole::Navigation;
    let width=labels.iter().map(|(label,_,_)|navigation_intrinsic_width(ui,label,role)).sum::<f32>();
    let margin=theme::navigation_strip_frame().inner_margin;
    let size=Vec2::new(width+f32::from(margin.left)+f32::from(margin.right),
        theme::MAIN_NAVIGATION_STRIP_HEIGHT);
    crate::ui_layout::geometry::fixed_detached_row(ui,size,egui::Layout::top_down(egui::Align::Min),
        |slot|navigation_strip(slot,labels,NavigationStripKind::Main,false)).1
}

pub(crate) fn management_tabs_height()->f32{
    action_style(ButtonRole::ManagementTab,true,false).0+2.0*f32::from(theme::NAVIGATION_STRIP_INSET)
}

/// Measure the same native captions used by the wrapping management strip.
pub(crate) fn management_pair_tabs_height_at(ctx:&egui::Context,style:&egui::Style,width:f32,labels:[&str;2])->f32{
    let margin=theme::navigation_strip_frame().inner_margin;
    let required=labels.into_iter().map(|label|
        navigation_intrinsic_width_at(ctx,style,label,ButtonRole::ManagementTab)
            .max(navigation_intrinsic_width_at(ctx,style,label,ButtonRole::ActiveManagementTab)))
        .sum::<f32>()+f32::from(margin.left)+f32::from(margin.right);
    let single=management_tabs_height();
    if width<required{
        single+action_style(ButtonRole::ManagementTab,true,false).0+theme::SPACING
    }else{single}
}

pub(crate) fn management_tabs(ui:&mut Ui,labels:&[(&str,bool,bool)],reveal:Option<f32>) -> Option<usize> {
    if let (Some(progress),Some(first))=(reveal,labels.first()){
        // The original row height and final horizontal positions are
        // allocated once. Only the visible right edge moves.
        let tab_width=|(title,active,_):&(&str,bool,bool)|{
            let role=if *active{ButtonRole::ActiveManagementTab}else{ButtonRole::ManagementTab};
            navigation_intrinsic_width(ui,title,role)
        };
        let frame=theme::navigation_strip_frame();
        let margins=f32::from(frame.inner_margin.left)+f32::from(frame.inner_margin.right);
        let base=tab_width(first)+margins;
        let full=labels.iter().map(tab_width).sum::<f32>()+margins;
        let visible=base+(full-base)*progress.clamp(0.0,1.0);
        let size=Vec2::new(full,management_tabs_height());
        return crate::ui_layout::geometry::fixed_detached_row(ui,size,egui::Layout::top_down(egui::Align::Min),|slot|{
            let mut clip=slot.clip_rect();
            clip.max.x=clip.right().min(slot.max_rect().left()+visible);
            slot.restrict_shared_clip(clip);
            navigation_strip(slot,labels,NavigationStripKind::Management,false)
        }).1;
    }
    navigation_strip(ui,labels,NavigationStripKind::Management,labels.len()>2)
}

pub(crate) fn page_tabs(ui:&mut Ui,labels:&[(&str,bool,bool)])->Option<usize>{
    navigation_strip(ui,labels,NavigationStripKind::Page,false)
}

/// Joined choices use the same border, selected fill and seam as dispatch origins.
pub(crate) fn joined_choice_options(
    ui:&mut Ui,labels:&[(&str,bool,bool);2],min_width:f32,keyboard_toggle:bool
)->Option<usize>{
    joined_choice_row(ui,labels,min_width,keyboard_toggle)
}

/// Measure the same caption and padding that the native joined button paints.
pub(crate) fn joined_choice_segment_width(ui: &Ui, labels: [&str; 2], padding_x: f32) -> f32 {
    labels.into_iter().map(|label| {
        let caption = egui::WidgetText::from(typography::joined_selector_label(label, Color32::PLACEHOLDER));
        let galley = caption.into_galley_impl(ui.ctx(), ui.style(), egui::text::TextWrapping::no_max_width(),
            egui::TextStyle::Button.into(), egui::Align::Center);
        (galley.size().x + 2.0 * padding_x).ceil()
    }).fold(0.0, f32::max)
}

fn joined_choice_row(
    ui:&mut Ui,labels:&[(&str,bool,bool);2],min_width:f32,keyboard_toggle:bool
)->Option<usize>{
    let mut pressed=None;
    let group=ui.scope(|bar|{
        bar.spacing_mut().item_spacing.x=0.0;
        for (i,&(label,active,enabled)) in labels.iter().enumerate(){
            let option=bordered_choice(bar,label,active,enabled,None,Some(i==0),min_width);
            if option.clicked(){
                let pointer=option.clicked_by(egui::PointerButton::Primary);
                if pointer{option.request_focus();}
                pressed=if keyboard_toggle&&!pointer{labels.iter().position(|(_,active,enabled)|!*active&&*enabled)}else{Some(i)};
            }
        }
    });
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("segmented frame",group.response.rect,ui.clip_rect(),None);
    let _=group;
    pressed
}

pub(crate) fn delivery_tabs(ui:&mut Ui,labels:&[(&str,bool,bool);2])->Option<usize>{
    let narrow=ui.available_width()<theme::reception_delivery_tabs_compact_width();
    let labels=labels.map(|(title,active,enabled)|
        (if narrow{title.trim_end_matches(" 정보")}else{title},active,enabled));
    joined_choice_row(ui,&labels,42.0,false)
}

/// Keep the 16pt labels and one row; only the compact strip reduces padding.
pub(crate) fn intake_method_tabs(ui:&mut Ui,labels:&[(&str,bool,bool);4])->Option<usize>{
    let margin=theme::navigation_strip_frame().inner_margin;
    let needed=labels.iter().map(|(title,_,_)|
        navigation_intrinsic_width(ui,title,ButtonRole::ManagementTab)
            -2.0*(action_padding_x(ButtonRole::ManagementTab)-theme::SPACE_6)
    ).sum::<f32>()+f32::from(margin.left)+f32::from(margin.right);
    if ui.available_width()>=needed{
        navigation_strip(ui,labels,NavigationStripKind::Compact,false)
    }else{
        crate::scrollbar::single_strip_viewport(ui,"intake-method-tabs",|row|
            navigation_strip(row,labels,NavigationStripKind::Compact,false))
    }
}

pub(crate) fn management_subtabs(ui:&mut Ui,labels:&[(&str,bool,bool)])->Option<usize>{
    navigation_strip(ui,labels,NavigationStripKind::Management,true)
}

/// The add/rollback modes occupy exactly the same header action slot.
/// Never insert a pending-assignment action between the item and freight rows.
pub(crate) struct HeaderActionState{enabled:bool,required:bool}
impl From<bool> for HeaderActionState{
    fn from(enabled:bool)->Self{Self{enabled,required:false}}
}
impl From<(bool,bool)> for HeaderActionState{
    fn from((enabled,required):(bool,bool))->Self{Self{enabled,required}}
}
pub(crate) fn reception_item_header_action(ui:&mut Ui,rollback:bool,state:impl Into<HeaderActionState>)->Response{
    let HeaderActionState{enabled,required}=state.into();
    let role=theme::ButtonRole::Standard;
    let add="＋ 상품 추가";
    let cancel="선택 취소";
    let width=registry_action_width(ui,add,role,112.0).max(registry_action_width(ui,cancel,role,112.0));
    action_with_palette(
        ui,if rollback{cancel}else{add},
        role,enabled,width,false,
        required.then_some(crate::highlight::Role::RequiredInput),None,None,None,None
    )
}


/// Native CollapsingHeader keeps its original click/keyboard/state/indent
/// behavior; only its default filled triangle becomes the common line icon.
/// Rotate smoothly with egui's animated openness (0 = right, 1 = down).
pub(crate) fn collapsing_header(title:impl Into<egui::WidgetText>)->egui::CollapsingHeader{
    egui::CollapsingHeader::new(title).icon(paint_collapsing_header_icon)
}


fn paint_collapsing_header_icon(
    ui:&mut Ui,openness:f32,response:&Response
){
    let t=openness.clamp(0.0,1.0);
    crate::ui_primitives::paint_chevron_at_angle(
        ui.painter(),response.rect.center(),
        t*std::f32::consts::FRAC_PI_2,t,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)
    );
}

#[cfg(test)]
#[test]
fn management_tab_reveal_clips_a_stationary_row_without_moving_the_form(){
    use egui::{CentralPanel,RawInput,Shape};
    let labels=[("기본 정보",true,true),("판매 설정",false,false),("배송 설정",false,false)];
    let ctx=crate::ui_test_support::test_context();
    let frame=|visible_count:usize,reveal:Option<f32>|{
        let mut below=0.0;
        let out=ctx.run(RawInput::default(),|ctx|{
            CentralPanel::default().show(ctx,|ui|{
                let _=management_tabs(ui,&labels[..visible_count],reveal);
                below=ui.cursor().top();
            });
        });
        let mut base=None;
        let mut right=None;
        for clipped in out.shapes{
            if let Shape::Text(text)=clipped.shape{
                match text.galley.text(){
                    "기본 정보"=>base=Some(text.pos),
                    "배송 설정"=>right=Some((text.pos,clipped.clip_rect.right())),
                    _=>{}
                }
            }
        }
        (below,base.unwrap(),right)
    };
    let one=frame(1,None);
    let closed=frame(3,Some(0.0));
    let midway=frame(3,Some(0.75));
    let done=frame(3,None);
    for state in [closed,midway,done]{
        assert!((state.0-one.0).abs()<=0.5,"form moved vertically: {state:?} / {one:?}");
        assert!(state.1.distance(one.1)<=0.5,"basic tab moved: {state:?} / {one:?}");
    }
    let (_,mid_clip)=midway.2.expect("right tab paints into the reveal clip");
    let (final_right,final_clip)=done.2.expect("right tab paints in the full strip");
    assert!(mid_clip>midway.1.x&&mid_clip<final_clip);
    assert!(midway.2.unwrap().0.distance(final_right)<=0.5,"right tab moved as it was revealed");
}
#[cfg(test)]
mod regression_tests;
