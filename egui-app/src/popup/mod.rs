//! Modal presentation and geometry. Overlay owns window layers, input priority and lifetime.
use crate::ui_layout::geometry::{SharedUiClipExt as _,SharedPainterClipExt as _};
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use eframe::egui::{self,Align,Frame,Layout,Rect,Response,Sense,Ui,Vec2};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use crate::{theme,typography};
use crate::theme::{
    role_surface_frame, SurfaceRole, VisualState, CONTROL_RADIUS, MODAL_PANEL_PADDING_X,
    MODAL_PANEL_PADDING_Y, PANEL_RADIUS, SPACE_2, SPACE_8,
};
use crate::ui_primitives::{truncated_label,form_field_label_sized};
use crate::scrollbar::{scroll_area,ScrollAxes};

const MODAL_EDGE_ACTION_SHIFT: f32 = theme::SPACE_8;
// Keep the native 4pt outer rail margin and the 1pt frame stroke inside
// the 8pt edge gutter. The released frame padding belongs to the body only.
const FIXED_FORM_FRAME_RIGHT:f32=theme::SPACE_4-theme::FRAME_STROKE_WIDTH;
const MODAL_MASTER_TOOLBAR_RULE_GAP: f32 = theme::SPACE_12;
const MODAL_SECTION_RADIUS: u8 = theme::SECTION_RADIUS;
const MODAL_BACKDROP_ALPHA: u8 = 144;
const MODAL_NESTED_BACKDROP_ALPHA: u8 = 94;
pub(crate) fn modal_frame() -> Frame {
    role_surface_frame(SurfaceRole::Modal,VisualState::Normal,PANEL_RADIUS)
        .inner_margin(egui::Margin {
            left: MODAL_PANEL_PADDING_X as i8,
            right: MODAL_PANEL_PADDING_X as i8,
            top: MODAL_PANEL_PADDING_Y as i8,
            bottom: MODAL_PANEL_PADDING_Y as i8,
        })
}

/// Nested surface variants describe a content role, not a screen-specific
/// style override. All variants inherit identical fill, border and rounding.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum ModalNestedRole {
    Standard,
    CompactTag,
}

pub(crate) fn modal_nested_role_frame(role:ModalNestedRole)->Frame{
    let margin=match role{
        ModalNestedRole::Standard=>egui::Margin::same(SPACE_8 as i8),
        ModalNestedRole::CompactTag=>egui::Margin::symmetric(SPACE_8 as i8,SPACE_2 as i8),
    };
    role_surface_frame(SurfaceRole::Inset,VisualState::Normal,CONTROL_RADIUS).inner_margin(margin)
}

#[cfg(test)]
mod modal_nested_role_tests{
    use super::*;

    #[test]
    fn nested_roles_preserve_approved_margins_and_shared_surface(){
        let standard=modal_nested_role_frame(ModalNestedRole::Standard);
        for (role,x,y) in [
            (ModalNestedRole::Standard,8,8),
            (ModalNestedRole::CompactTag,8,2),
        ]{
            let frame=modal_nested_role_frame(role);
            assert_eq!(frame.inner_margin,egui::Margin::symmetric(x,y));
            assert_eq!(frame.fill,standard.fill);
            assert_eq!(frame.stroke,standard.stroke);
            assert_eq!(frame.corner_radius,standard.corner_radius);
        }
    }
}

/// OCR review uses the same KakaoTalk-excluded coordinate space as every
/// other modal. Its outer frame is sized and centered entirely inside the
/// approved work area, never the full viewport hidden behind the Kakao dock.
pub(crate) fn modal_ocr_review_rect(work_area:Rect)->Rect{
    let width=(work_area.width()*0.94).clamp(560.0,1480.0)
        .min(work_area.width().max(1.0));
    let height=(work_area.height()*0.88).clamp(450.0,960.0)
        .min(work_area.height().max(1.0));
    Rect::from_center_size(
        work_area.center(),Vec2::new(width,height)
    )
}

/// Size a fixed OCR master inside the common modal frame, not the entire
/// Window::fixed_size rectangle. Both frame margins and the border occupy
/// outer space. Using the outer height for content caused the window to grow
/// past its fixed bounds and clip the rounded bottom edge. Avoid the paint
/// clip for sizing: it may be empty during the first egui layout pass.
pub(crate) fn modal_master_content_from_ui(available:Rect,outer:Vec2)->Vec2{
    let frame_x=theme::MODAL_PANEL_PADDING_X
        +theme::FRAME_STROKE_WIDTH;
    let frame_y=theme::MODAL_PANEL_PADDING_Y
        +theme::FRAME_STROKE_WIDTH;
    let max_inner=Vec2::new(
        (outer.x-2.0*frame_x).max(0.0),
        (outer.y-2.0*frame_y).max(0.0)
    );
    Vec2::new(
        available.width().max(0.0).min(max_inner.x),
        available.height().max(0.0).min(max_inner.y)
    )
}

/// The OCR master is painted in a fixed overlay child. Its parent
/// reserves exactly the content rect once; independently positioned header,
/// image, editor and footer must NOT expand the enclosing Window's min_rect.
/// Using scope_builder directly on that parent caused the window to outgrow
/// fixed_size and lose its lower rounded frame to viewport clipping.
pub(crate) fn modal_master_overlay_ui(parent:&mut Ui,bounds:Rect,id:&'static str)->Ui{
    let bounds=crate::ui_layout::geometry::aligned_rect(bounds);
    let inherited_clip=parent.clip_rect();
    let mut overlay=parent.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .aligned_max_rect(bounds)
            .layout(Layout::top_down(Align::Min))
    );
    overlay.restrict_shared_clip(bounds.intersect(inherited_clip));
    overlay
}

/// A split OCR review needs room for fixed header, footer, toolbar, inset
/// and real image/text viewports. If the window is only in a sizing pass,
/// skip child construction instead of passing a negative size into egui.
pub(crate) fn modal_master_ocr_body_is_usable(body:Vec2)->bool{
    const EXTRA_PANE_HEIGHT:f32=2.0*theme::SPACE_12+4.0;
    let required_height=
        theme::MODAL_MASTER_DESCRIPTIVE_HEADER_HEIGHT
        +theme::MODAL_FOOTER_HEIGHT
        +2.0*theme::MODAL_MASTER_WORKSPACE_GAP
        +theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT
        +EXTRA_PANE_HEIGHT;
    body.x>=240.0 && body.y>=required_height
}
/// Wide modal inner width; reserve the frame and the safe-area gutter.
pub(crate) fn modal_wide_content_width(work_width:f32)->f32{
    modal_bounded_content_width(work_width,theme::MODAL_DEFAULT_MAX_WIDTH)
}

/// Width is computed from the current work area, not a remembered resize
/// result from a previous smaller viewport. Keep the frame inside the dock.
pub(crate) fn modal_bounded_content_width(work_width:f32,preferred:f32)->f32{
    let outer=2.0*(theme::MODAL_VIEWPORT_GUTTER+theme::MODAL_PANEL_PADDING_X
        +theme::FRAME_STROKE_WIDTH);
    preferred.min((work_width-outer).max(1.0))
}

/// Native modal geometry belongs here, not to individual screens.
/// `work_area` excludes the externally foregrounded KakaoTalk dock.
pub(crate) fn modal_window(
    ctx:&egui::Context,title:&str,id:&'static str,work_area:egui::Rect
) -> egui::Window<'static> {
    crate::overlay::window(ctx,typography::modal_title(title),egui::Id::new(id))
        .title_bar(false)
        .pivot(egui::Align2::CENTER_CENTER)
        // The caller already excluded navigation and KakaoTalk.
        .fixed_pos(work_area.center())
        // Keep both the pivot and the actual window within the SAME safe
        // rectangle. A second header offset pushed tall dialogs upward,
        // where their top edge could be clipped by the viewport.
        .constrain_to(work_area)
        .max_size(work_area.size())
        // All app dialogs are fixed at the approved Kakao-safe center.
        // Scrolling inside a dialog is allowed; dragging and edge-resizing
        // the dialog itself are not. Individual callers must not override it.
        .movable(false)
        .resizable(false)
        .collapsible(false)
        .frame(crate::popup::modal_frame())
}

/// Bounded flowing windows apply the same width to all native size constraints.
pub(crate) fn bounded_modal_window(
    ctx:&egui::Context,title:&str,id:&'static str,area:Rect,preferred:f32,
)->egui::Window<'static>{
    let width=modal_bounded_content_width(area.width(),preferred);
    modal_window(ctx,title,id,area).default_width(width).min_width(width).max_width(width)
}

/// Runtime-measured rects for the common editable modal stack.
/// These are actual egui allocation results, not inferred pixel offsets.
#[derive(Clone,Debug,Default)]
pub(crate) struct ModalEditorBodyGeometry {
    pub(crate) cards:Vec<Rect>,
    pub(crate) lower_section:Option<Rect>,
    pub(crate) divider:Option<Rect>,
    pub(crate) advanced_header:Option<Rect>,
}

#[derive(Clone,Debug,Default)]
pub(crate) struct ModalEditorGeometry {
    pub(crate) header:Option<Rect>,
    pub(crate) header_toolbar:Option<Rect>,
    pub(crate) body:Option<Rect>,
    pub(crate) viewport:Option<Rect>,
    pub(crate) scroll_offset_y:f32,
    pub(crate) footer:Option<Rect>,
    pub(crate) content:ModalEditorBodyGeometry,
}
impl ModalEditorGeometry {
    /// Actual boundary distances measured from allocated screen rects.
    /// The advanced divider contains the intentional 12pt on both sides.
    pub(crate) fn gaps(&self)->Vec<(&'static str,f32)>{
        let mut out=Vec::new();
        if let (Some(header),Some(card))=(self.header,self.content.cards.first()){
            out.push(("header_to_card",card.top()-header.bottom()));
        }
        let cards=&self.content.cards;
        if cards.len()>=2 && (cards[0].top()-cards[1].top()).abs()<1.0{
            out.push(("card_gap_1",cards[1].left()-cards[0].right()));
            if cards.len()>=3 && (cards[1].top()-cards[2].top()).abs()<1.0{
                out.push(("card_gap_2",cards[2].left()-cards[1].right()));
            }
        }
        if let Some(rule)=self.content.divider{
            if !self.content.cards.is_empty(){
                let mut bottom=self.content.cards.iter()
                    .map(Rect::bottom).fold(f32::NEG_INFINITY,f32::max);
                if let Some(section)=self.content.lower_section{
                    out.push(("cards_to_lower_section",section.top()-bottom));
                    bottom=section.bottom();
                }
                out.push(("card_to_rule",rule.top()
                    +theme::MODAL_MASTER_WORKSPACE_GAP-bottom));
            }
            if let Some(advanced)=self.content.advanced_header{
                out.push(("rule_to_advanced",advanced.top()
                    -(rule.top()+theme::MODAL_MASTER_WORKSPACE_GAP
                    +theme::SOFT_DIVIDER_WIDTH)));
            }
        }
        if let (Some(toolbar),Some(body))=(self.header_toolbar,self.body){
            out.push(("toolbar_to_body",body.top()-toolbar.bottom()));
        }
        if let (Some(body),Some(footer))=(self.body,self.footer){
            out.push(("body_to_footer",footer.top()-body.bottom()));
        }
        out
    }
    pub(crate) fn invalid_gaps(&self,one_pixel_tolerance:f32)->Vec<(&'static str,f32)>{
        self.gaps().into_iter()
            .filter(|(_,actual)|{
                (*actual-theme::MODAL_MASTER_WORKSPACE_GAP).abs()
                    >one_pixel_tolerance.max(0.5)
            }).collect()
    }
}

/// One owner for the popup's title, bounded scrolling workspace, and
/// fixed action footer. Individual editors supply only their contents.
/// All structural gaps are allocated ONCE at the owning level.
pub(crate) struct ModalEditorWorkspace<'a> {
    ui:&'a mut Ui,
    geometry:ModalEditorGeometry,
    right_chrome_reserve:f32,
}
impl ModalEditorWorkspace<'_> {
    pub(crate) fn header(&mut self,title:&str,close_label:&str,enabled:bool)->bool{
        let (header,_)=self.ui.shared_allocate_exact_size(
            Vec2::new(self.ui.available_width(),theme::MODAL_HEADER_HEIGHT),
            Sense::hover()
        );
        self.geometry.header=Some(header);
        modal_master_header_in_rect(self.ui,header,title,"",close_label,enabled)
    }

    /// Header variant for workspaces with a persistent status/action toolbar.
    /// The toolbar sits below the title divider; the body starts one
    /// master gap below the toolbar.
    pub(crate) fn header_with_toolbar<R>(
        &mut self,title:&str,close_label:&str,enabled:bool,
        toolbar:impl FnOnce(&mut Ui)->R,
    )->(bool,R){
        let header_height=modal_master_header_with_toolbar_height();
        let (header,_)=self.ui.shared_allocate_exact_size(
            Vec2::new(self.ui.available_width(),header_height),
            Sense::hover()
        );
        self.geometry.header=Some(header);
        let toolbar_rect=modal_master_header_toolbar_rect(header);
        self.geometry.header_toolbar=Some(toolbar_rect);
        modal_master_header_with_toolbar_in_rect(
            self.ui,header,title,close_label,enabled,toolbar
        )
    }

    /// Persistent status and trailing actions share the master toolbar.
    /// Consumers supply ordered captions and eligibility, not layout or style.
    pub(crate) fn header_with_status_actions(
        &mut self,title:&str,close_label:&str,enabled:bool,status:Option<&str>,
        actions:&[(&str,bool)],
    )->(bool,Option<usize>){
        self.header_with_toolbar(title,close_label,enabled,|toolbar|{
            toolbar.with_layout(Layout::right_to_left(Align::Center),|bar|{
                let mut selected=None;
                for (index,(caption,enabled)) in actions.iter().enumerate(){
                    if crate::button::action(bar,caption,theme::ButtonRole::Standard,*enabled).clicked(){
                        selected=Some(index);
                    }
                }
                bar.add(crate::ui_primitives::truncated_label(typography::caption(
                    status.filter(|value|!value.is_empty()).unwrap_or(" ")
                )));
                selected
            }).inner
        })
    }

    /// Fixed list viewport after a master toolbar; the owner reserves the
    /// additional header height once, independently of the number of rows.
    pub(crate) fn toolbar_list_region<R>(&mut self,id:&str,area_height:f32,contents:impl FnOnce(&mut Ui)->R)->R{
        self.toolbar_body_region(area_height,|host,height|
            crate::scrollbar::fixed_result_viewport(host,id,height,contents).1)
    }

    /// Pass the safe body budget to a table which owns its own viewport.
    /// Unlike the free-list region this never creates an outer ScrollArea.
    pub(crate) fn toolbar_body_region<R>(&mut self,area_height:f32,contents:impl FnOnce(&mut Ui,f32)->R)->R{
        let height=modal_body_height_budget(
            area_height-(modal_master_header_with_toolbar_height()-theme::MODAL_HEADER_HEIGHT),false);
        self.body_region(|host|contents(host,height))
    }

    pub(crate) fn disable(&mut self){self.ui.disable();}

    /// Lock interaction on a retained snapshot during a short native mutation.
    /// The local style prevents egui from dimming the entire worksheet tree.
    pub(crate) fn lock_input_without_fade(&mut self){
        self.ui.visuals_mut().disabled_alpha=1.0;
        self.ui.disable();
    }

    fn before_body(&mut self){
        let top=self.ui.cursor().top();
        let target=self.geometry.header.map(|r|r.bottom()).unwrap_or(top)
            +theme::MODAL_MASTER_WORKSPACE_GAP;
        self.ui.add_space((target-top).max(0.0));
    }

    /// Fixed dashboards and search/list workspaces keep their own inner scroll
    /// regions. Only the master owns the outer inset and structural gaps.
    pub(crate) fn body_region<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->R{
        self.before_body();
        let right=if self.right_chrome_reserve>0.0{0.0}else{theme::MODAL_MASTER_CONTENT_INSET};
        let body=modal_plain_body_region(self.ui,right,contents);
        self.geometry.body=Some(body.response.rect);
        body.inner
    }

    /// A viewer that already has the master framed body uses its own
    /// 12pt inset exactly once. Do not wrap it in a second body_region.
    pub(crate) fn framed_region<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->R{
        self.before_body();
        let region=self.ui.scope(|host|modal_master_body(host,contents));
        self.geometry.body=Some(region.response.rect);
        region.inner
    }

    /// Fixed-height input forms own the complete Standard rail budget.
    /// Lists and compound viewports retain body_region and their own roles.
    pub(crate) fn fixed_form_region<R>(&mut self,id:&str,height:f32,contents:impl FnOnce(&mut Ui)->R)->R{
        self.body_region(|host|crate::scrollbar::fixed_form_viewport(host,id,height,contents))
    }

    /// Existing naturally-sized scroll body for forms and viewers. Do not
    /// substitute this for a fixed input form.
    pub(crate) fn scroll_region<R>(&mut self,id:&str,max_height:f32,contents:impl FnOnce(&mut Ui)->R)->R{
        self.body_region(|host|{
            scroll_area(ScrollAxes::Vertical).id_salt(id)
                .max_height(max_height.max(1.0))
                .auto_shrink([false,true])
                .show(host,contents).inner
        })
    }

    fn before_footer(&mut self){
        let top=self.ui.cursor().top();
        let target=self.geometry.body.map(|r|r.bottom()).unwrap_or(top)
            +theme::MODAL_MASTER_WORKSPACE_GAP;
        self.ui.add_space((target-top).max(0.0));
    }

    pub(crate) fn footer_single<R>(&mut self,actions:impl FnOnce(&mut Ui)->R)->egui::InnerResponse<R>{
        self.before_footer();
        let (response,rect)=self.chrome(|ui|modal_action_row_measured(ui,actions));
        self.geometry.footer=Some(rect);
        response
    }

    #[cfg(test)]
    pub(crate) fn body<R>(
        &mut self,max_height:f32,
        contents:impl FnOnce(&mut Ui)->(R,ModalEditorBodyGeometry),
    )->R{
        self.editor_body_with_policy(max_height,false,contents)
    }

    pub(crate) fn fixed_body<R>(
        &mut self,height:f32,
        contents:impl FnOnce(&mut Ui)->(R,ModalEditorBodyGeometry),
    )->R{
        self.editor_body_with_policy(height,true,contents)
    }

    fn editor_body_with_policy<R>(
        &mut self,max_height:f32,fixed:bool,
        contents:impl FnOnce(&mut Ui)->(R,ModalEditorBodyGeometry),
    )->R{
        // Use the *allocated header rect*, not an assumed cursor position.
        // egui can leave the flow cursor inside the reserved header widget
        // area (11pt in the previous Windows Rect audit). Adding 16pt to
        // that cursor produced only 5pt between header and first card.
        let target_top=self.geometry.header
            .map(|rect|rect.bottom()+theme::MODAL_MASTER_WORKSPACE_GAP)
            .unwrap_or(self.ui.cursor().top()+theme::MODAL_MASTER_WORKSPACE_GAP);
        let cursor_top=self.ui.cursor().top();
        self.ui.add_space((target_top-cursor_top).max(0.0));
        let result=self.ui.scope(|host|{
            let scroll=scroll_area(ScrollAxes::Vertical)
                .id_salt("modal-editor-workspace-body")
                .max_height(max_height)
                .auto_shrink([false,!fixed])
                .show(host,|scroller|{
                    Frame::NONE.inner_margin(egui::Margin::symmetric(
                        theme::MODAL_MASTER_CONTENT_INSET as i8,0
                    )).show(scroller,|body|{
                        modal_master_controlled_spacing(body);
                        contents(body)
                    }).inner
                });
            (scroll.inner,scroll.inner_rect,scroll.state.offset.y)
        });
        self.geometry.body=Some(result.response.rect);
        let ((value,measured),viewport,scroll_offset)=result.inner;
        self.geometry.viewport=Some(viewport);
        self.geometry.scroll_offset_y=scroll_offset;
        self.geometry.content=measured;
        value
    }

    pub(crate) fn footer(
        &mut self,
        leading:impl FnOnce(&mut Ui),
        trailing:impl FnOnce(&mut Ui),
    ){
        self.before_footer();
        let rect=self.chrome(|ui|modal_action_row_split_measured(ui,leading,trailing));
        self.geometry.footer=Some(rect);
    }

    // Only the edge-form window lends its right frame padding to the body.
    // Header/footer retain their original chrome grid and interaction bounds.
    fn chrome<R>(&mut self,draw:impl FnOnce(&mut Ui)->R)->R{
        if self.right_chrome_reserve==0.0{return draw(self.ui);}
        let width=(self.ui.available_width()-self.right_chrome_reserve).max(1.0);
        self.ui.scope(|ui|{
            ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
            draw(ui)
        }).inner
    }
}

/// Same master owner for sequential forms, viewers and existing dashboard
/// bodies. No additional scrollbar is imposed on a split/list workspace.
pub(crate) fn modal_flow_workspace<R>(ui:&mut Ui,contents:impl FnOnce(&mut ModalEditorWorkspace<'_>)->R)->R{
    modal_flow_workspace_measured(ui,contents).0
}

pub(crate) fn modal_flow_workspace_measured<R>(
    ui:&mut Ui,contents:impl FnOnce(&mut ModalEditorWorkspace<'_>)->R,
)->(R,ModalEditorGeometry){
    ui.scope(|layout|{
        modal_master_controlled_spacing(layout);
        let mut owner=ModalEditorWorkspace{ui:layout,geometry:ModalEditorGeometry::default(),right_chrome_reserve:0.0};
        let value=contents(&mut owner);
        #[cfg(test)]
        for rect in [owner.geometry.header,owner.geometry.body,owner.geometry.footer].into_iter().flatten(){
            crate::ui_test_support::record_component_geometry("popup",rect,owner.ui.clip_rect(),None);
        }
        (value,owner.geometry)
    }).inner
}

pub(crate) fn modal_workspace_footer_reserve()->f32{
    theme::MODAL_FOOTER_HEIGHT+theme::MODAL_MASTER_WORKSPACE_GAP
}

pub(crate) fn modal_editor_workspace<R>(
    ui:&mut Ui,title:&str,close_label:&str,enabled:bool,
    contents:impl FnOnce(&mut ModalEditorWorkspace<'_>)->R,
)->(bool,R,ModalEditorGeometry){
    modal_editor_workspace_inner(ui,title,close_label,enabled,0.0,contents)
}

fn modal_editor_workspace_inner<R>(
    ui:&mut Ui,title:&str,close_label:&str,enabled:bool,right_chrome_reserve:f32,
    contents:impl FnOnce(&mut ModalEditorWorkspace<'_>)->R,
)->(bool,R,ModalEditorGeometry){
    modal_master_controlled_spacing(ui);
    let (header,_)=ui.shared_allocate_exact_size(
        Vec2::new((ui.available_width()-right_chrome_reserve).max(1.0),theme::MODAL_HEADER_HEIGHT),
        Sense::hover()
    );
    let close=modal_master_header_in_rect(
        ui,header,title,"",close_label,enabled
    );
    let mut owner=ModalEditorWorkspace{
        ui,geometry:ModalEditorGeometry{
            header:Some(header),..Default::default()
        },right_chrome_reserve,
    };
    let value=contents(&mut owner);
    #[cfg(test)]
    for rect in [owner.geometry.header,owner.geometry.body,owner.geometry.footer].into_iter().flatten(){
        crate::ui_test_support::record_component_geometry("popup",rect,owner.ui.clip_rect(),None);
    }
    (close,value,owner.geometry)
}

/// Fixed form window: spend the existing right-side padding on the native
/// scrollbar without changing outer window size, header or footer placement.
pub(crate) fn fixed_form_editor_window(
    ctx:&egui::Context,title:&str,id:&'static str,area:Rect,width:f32,height:f32,enabled:bool,
    contents:impl FnOnce(&mut ModalEditorWorkspace<'_>),
)->bool{
    let right_chrome_reserve=theme::MODAL_PANEL_PADDING_X-FIXED_FORM_FRAME_RIGHT;
    let content_width=width+right_chrome_reserve;
    let mut frame=modal_frame();
    frame.inner_margin.right=FIXED_FORM_FRAME_RIGHT as i8;
    let mut close=false;
    modal_window(ctx,title,id,area).frame(frame).fixed_size(Vec2::new(content_width,height+
        theme::MODAL_HEADER_HEIGHT+modal_workspace_footer_reserve()+theme::MODAL_MASTER_WORKSPACE_GAP))
        .show(ctx,|ui|{
            ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);
            let (closed,_,_)=modal_editor_workspace_inner(ui,title,"닫기",enabled,right_chrome_reserve,contents);
            close=closed;
        });
    close
}

/// Approved OCR modal geometry, now the default structural baseline for
/// future egui dialogs. Text length and local scrollbars never move these
/// three regions. Callers choose the appropriate popup size.
#[derive(Clone,Copy,Debug)]
pub(crate) struct ModalMasterLayout {
    pub(crate) header:Rect,
    pub(crate) workspace:Rect,
    footer:Rect,
}

fn modal_master_layout(
    bounds:Rect,header_height:f32,footer_height:f32,gap:f32
)->ModalMasterLayout {
    let h=bounds.height().max(0.0);
    let title_h=header_height.max(0.0).min(h);
    let actions_h=footer_height.max(0.0).min((h-title_h).max(0.0));
    let header=Rect::from_min_size(bounds.min,Vec2::new(bounds.width(),title_h));
    let footer=Rect::from_min_size(
        egui::pos2(bounds.left(),bounds.bottom()-actions_h),
        Vec2::new(bounds.width(),actions_h)
    );
    let gap=gap.max(0.0);
    let top=(header.bottom()+gap).min(footer.top());
    let bottom=(footer.top()-gap).max(top);
    let workspace=Rect::from_min_max(
        egui::pos2(bounds.left(),top),
        egui::pos2(bounds.right(),bottom)
    );
    ModalMasterLayout{header,workspace,footer}
}

/// A single continuous PANEL surface; toolbar and split are optional.
/// Returned lines are authoritative layout anchors for clipped contents.
/// NO nested cards, doubled strokes, or independent popup color palette.
#[derive(Clone,Copy,Debug)]
pub(crate) struct ModalMasterWorkspace {
    pub(crate) toolbar_bottom:f32,
    pub(crate) divider_x:Option<f32>,
}
/// One horizontal content grid for the modal title, toolbar, body, rules and footer.
/// The outer frame owns its own 12pt inset; this second inset is shared by every
/// visible child so the popup never has competing left/right alignment columns.
fn modal_master_content_rect(rect:Rect)->Rect {
    let inset=theme::MODAL_MASTER_CONTENT_INSET.min(rect.width().max(0.0)*0.5);
    Rect::from_min_max(
        egui::pos2(rect.left()+inset,rect.top()),
        egui::pos2(rect.right()-inset,rect.bottom())
    )
}
/// Balance footer actions against the outer frame padding and top rule
/// while keeping the same horizontal content edges.
fn modal_master_action_area(rect:Rect,action_height:f32)->Rect {
    let content=modal_master_content_rect(rect);
    let height=action_height.max(0.0).min(rect.height().max(0.0));
    let free=(rect.height()-height).max(0.0);
    let outer=theme::MODAL_PANEL_PADDING_Y+theme::FRAME_STROKE_WIDTH;
    let top=rect.top()+((free+outer+theme::SOFT_DIVIDER_WIDTH)*0.5).min(free);
    Rect::from_min_size(
        egui::pos2(content.left(),top),
        Vec2::new(content.width(),height)
    )
}

/// Paint only the single shared work-surface background. OCR paints its
/// two content panes after this step, then uses `finish` for crisp borders.
/// This order prevents rectangular pane fills from erasing rounded corners.
pub(crate) fn modal_master_workspace_background(
    ui:&Ui,rect:Rect,toolbar_height:f32,split_ratio:Option<f32>
)->ModalMasterWorkspace {
    let ppp=ui.ctx().pixels_per_point();
    let paint_rect=crate::ui_layout::pixel_paint::snap_paint_rect(rect,ppp);
    paint_rect.fill(ui.painter(),theme::CONTROL_RADIUS,theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill);
    modal_master_workspace_geometry(rect,toolbar_height,split_ratio)
}

/// Layout anchors stay in logical points, independent of device-pixel scale.
fn modal_master_workspace_geometry(rect:Rect,toolbar_height:f32,split_ratio:Option<f32>)->ModalMasterWorkspace {
    use egui::emath::GuiRounding as _;
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let toolbar_bottom=(rect.top()+toolbar_height.max(0.0)).min(rect.bottom()).round_ui();
    let divider_x=split_ratio.map(|share|{
        (rect.left()+rect.width()*share.clamp(0.0,1.0)).round_ui()
    });
    ModalMasterWorkspace{toolbar_bottom,divider_x}
}

/// Paint separators AFTER pane backgrounds and widgets, then redraw exactly
/// one outer outline as the final layer. Pixel-aligned rectangular hairlines
/// have flat endpoints; intersecting dividers therefore do not protrude into
/// the outer frame or leave doubled anti-aliased corner pixels.
pub(crate) fn modal_master_workspace_finish(
    ui:&Ui,rect:Rect,geometry:ModalMasterWorkspace
) {
    let ppp=ui.ctx().pixels_per_point().max(1.0);
    let rect=crate::ui_layout::pixel_paint::snap_paint_rect(rect,ppp);
    rect.finish_frame(ui.painter(),ppp,geometry.toolbar_bottom,geometry.divider_x,
        theme::SOFT_DIVIDER_WIDTH,theme::FRAME_STROKE_WIDTH,theme::CONTROL_RADIUS,
        theme::border_ink(theme::BorderRole::Divider));
}

/// Draw the shared title/close controls inside an already allocated title row.
/// Background and divider ownership stays with the enclosing header component.
fn modal_master_header_content_in_rect(
    ui:&mut Ui,rect:Rect,title:&str,description:&str,
    close_label:&str,enabled:bool,compact:bool
)->bool{
    let has_description=!description.trim().is_empty();
    let heading_top=if has_description {
        rect.top()+theme::SPACE_8
    }else{
        rect.top()+((rect.height()-theme::ACTION_STANDARD_HEIGHT)/2.0
            -MODAL_EDGE_ACTION_SHIFT).max(0.0)
    };
    let content=modal_master_content_rect(rect);
    let heading=Rect::from_min_size(
        egui::pos2(content.left(),heading_top),
        Vec2::new(content.width().max(1.0),theme::ACTION_STANDARD_HEIGHT)
    );
    let subtitle=Rect::from_min_size(
        egui::pos2(content.left(),heading.bottom()+theme::SPACE_4),
        Vec2::new(content.width(),20.0)
    );
    let heading=crate::ui_layout::geometry::aligned_rect(heading);
    let subtitle=crate::ui_layout::geometry::aligned_rect(subtitle);
    let heading_clip=heading.intersect(ui.clip_rect());
    // Reserve the real close-button hitbox first; a long heading may
    // truncate, but must never push the only exit outside the modal.
    let mut close_ui=ui.new_child(
        egui::UiBuilder::new().id_salt("modal-master-heading-close")
            .aligned_max_rect(heading)
            .layout(Layout::right_to_left(Align::Center))
    );
    close_ui.restrict_shared_clip(heading_clip);
    let response=crate::button::action(&mut close_ui,close_label,theme::ButtonRole::Standard,enabled);
    let close=response.clicked();
    let title_right=(response.rect.left()-theme::SPACE_8).max(heading.left());
    if title_right>heading.left(){
        let title_rect=crate::ui_layout::geometry::aligned_rect(Rect::from_min_max(heading.min,egui::pos2(title_right,heading.bottom())));
        let mut title_ui=ui.new_child(
            egui::UiBuilder::new().id_salt("modal-master-heading-title")
                .aligned_max_rect(title_rect)
                .layout(Layout::left_to_right(Align::Center))
        );
        title_ui.restrict_shared_clip(title_rect.intersect(heading_clip));
        let title=if compact{typography::section_heading(title)}else{typography::modal_title(title)};
        title_ui.add(truncated_label(title));
    }
    if has_description{
        let subtitle_clip=subtitle.intersect(ui.clip_rect());
        ui.scope_builder(
            egui::UiBuilder::new().id_salt("modal-master-description")
                .aligned_max_rect(subtitle),
            |details|{
                details.restrict_shared_clip(subtitle_clip);
                details.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,subtitle.width());
                details.add(truncated_label(typography::caption(description)))
                    ;
            },
        );
    }
    close
}

/// Canonical OCR-approved popup header, used for descriptive dialogs:
/// title and top-right Cancel/Close in the first row, optional explanation
/// in the second, ONE bottom divider. Height belongs to modal_master_layout.
/// Use an empty description for dialogs with no explanatory subtitle.
pub(crate) fn modal_master_header_in_rect(
    ui:&mut Ui,rect:Rect,title:&str,description:&str,
    close_label:&str,enabled:bool
)->bool {
    modal_master_header_with_size(ui,rect,title,description,close_label,enabled,false)
}

/// 16pt variant of the same master header, for compact review controls.
pub(crate) fn modal_master_compact_header_in_rect(ui:&mut Ui,rect:Rect,title:&str,close_label:&str,enabled:bool)->bool{
    modal_master_header_with_size(ui,rect,title,"",close_label,enabled,true)
}

fn modal_master_header_with_size(ui:&mut Ui,rect:Rect,title:&str,description:&str,close_label:&str,enabled:bool,compact:bool)->bool{
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    paint_modal_master_header_edge(ui,rect);
    modal_master_header_content_in_rect(
        ui,rect,title,description,close_label,enabled,compact
    )
}

fn paint_modal_master_header_edge(ui:&Ui,rect:Rect) {
    let ppp=ui.ctx().pixels_per_point().max(1.0);
    let paint_rect=crate::ui_layout::pixel_paint::snap_paint_rect(rect,ppp);
    // The modal frame owns the background continuously through this row.
    // A centered line at rect.bottom() is half clipped and can appear
    // darker at one end. Fill exactly one pixel-aligned INNER rule instead.
    paint_rect.edge_rule(theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,ppp,true).fill(
        ui.painter(),0.0,theme::border_ink(theme::BorderRole::Divider)
    );
}

/// Shared height budget for the title, divider and below-rule toolbar.
pub(crate) fn modal_master_header_with_toolbar_height()->f32{
    theme::MODAL_HEADER_HEIGHT
        +theme::SOFT_DIVIDER_WIDTH
        +MODAL_MASTER_TOOLBAR_RULE_GAP
        +theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT
}
/// Toolbar uses the same horizontal inset as the body, below the rule.
fn modal_master_header_toolbar_rect(rect:Rect)->Rect{
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let content=modal_master_content_rect(rect);
    let top=(rect.top()+theme::MODAL_HEADER_HEIGHT
        +theme::SOFT_DIVIDER_WIDTH+MODAL_MASTER_TOOLBAR_RULE_GAP)
        .min(rect.bottom());
    crate::ui_layout::geometry::aligned_rect(Rect::from_min_max(
        egui::pos2(content.left(),top),
        egui::pos2(content.right(),rect.bottom())
    ))
}

/// Common header: title/close, single divider, then the status/action row.
pub(crate) fn modal_master_header_with_toolbar_in_rect<R>(
    ui:&mut Ui,rect:Rect,title:&str,close_label:&str,enabled:bool,
    toolbar:impl FnOnce(&mut Ui)->R,
)->(bool,R){
    let ppp=ui.ctx().pixels_per_point().max(1.0);
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let paint_rect=crate::ui_layout::pixel_paint::snap_paint_rect(rect,ppp);
    // The modal frame owns the background continuously through this row.
    paint_rect.toolbar_rule(theme::MODAL_HEADER_HEIGHT,theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,ppp).fill(
        ui.painter(),0.0,theme::border_ink(theme::BorderRole::Divider)
    );
    let title_rect=Rect::from_min_size(
        rect.min,Vec2::new(rect.width(),theme::MODAL_HEADER_HEIGHT)
    );
    let close=modal_master_header_content_in_rect(
        ui,title_rect,title,"",close_label,enabled,false
    );
    let toolbar_rect=modal_master_header_toolbar_rect(rect);
    let mut toolbar_ui=ui.new_child(
        egui::UiBuilder::new().id_salt("modal-master-header-toolbar")
            .aligned_max_rect(toolbar_rect)
            .layout(Layout::left_to_right(Align::Center))
    );
    toolbar_ui.restrict_shared_clip(toolbar_rect.intersect(ui.clip_rect()));
    let result=toolbar(&mut toolbar_ui);
    (close,result)
}


/// A single physical-pixel aligned footer surface for both fixed OCR
/// dialogs and flow-based confirmations. Owning the rule in one place
/// prevents half-clipped line segments or doubled separator strokes.
fn paint_modal_master_footer_surface(ui:&Ui,rect:Rect) {
    let ppp=ui.ctx().pixels_per_point().max(1.0);
    let rect=crate::ui_layout::pixel_paint::snap_paint_rect(rect,ppp);
    // Keep the frame fill visible; only the separator belongs to the footer.
    rect.edge_rule(theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,ppp,false).fill(
        ui.painter(),0.0,theme::border_ink(theme::BorderRole::Divider)
    );
}

/// Review notices and their geometry belong to the modal, not the screen.
pub(crate) struct ModalMasterNotice {
    text:std::sync::Arc<egui::Galley>,
}
impl ModalMasterNotice {
    const PADDING:f32=theme::SPACE_8;

    pub(crate) fn new(ui:&Ui,master_width:f32,text:egui::RichText)->Self{
        let width=(master_width-2.0*theme::MODAL_MASTER_CONTENT_INSET).max(1.0);
        let text=egui::WidgetText::from(text)
            .into_galley(ui,Some(egui::TextWrapMode::Wrap),width,egui::TextStyle::Body);
        Self{text}
    }
    fn line_band_height(&self)->f32{
        let glyph_height=if self.text.mesh_bounds.is_positive(){self.text.mesh_bounds.height()}else{0.0};
        self.text.size().y.max(glyph_height).ceil()
    }
    pub(crate) fn reserve(&self)->f32{
        self.line_band_height()+2.0*Self::PADDING-theme::MODAL_MASTER_WORKSPACE_GAP
    }
    pub(crate) fn layout(&self,bounds:Rect)->ModalMasterLayout{
        modal_master_layout(bounds,theme::MODAL_HEADER_HEIGHT,
            theme::MODAL_FOOTER_HEIGHT+self.reserve(),theme::MODAL_MASTER_WORKSPACE_GAP)
    }
    fn rects(&self,layout:&ModalMasterLayout)->(Rect,Rect){
        let inset=theme::MODAL_MASTER_CONTENT_INSET;
        let top=layout.workspace.bottom()+Self::PADDING;
        let text=Rect::from_min_size(egui::pos2(layout.footer.left()+inset,top),
            egui::vec2((layout.footer.width()-2.0*inset).max(1.0),self.line_band_height()));
        let footer=Rect::from_min_max(egui::pos2(layout.footer.left(),text.bottom()+Self::PADDING),
            layout.footer.max);
        (text,footer)
    }
}

/// Canonical quiet modal footer: the shared owner positions the review notice,
/// upper divider and final action. The caller supplies content only.
pub(crate) fn modal_master_footer_in_rect(
    ui:&mut Ui,layout:&ModalMasterLayout,notice:&ModalMasterNotice,
    validation:Option<egui::RichText>,actions:impl FnOnce(&mut Ui)
) {
    let (text,rect)=notice.rects(layout);
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let ink=ui.visuals().text_color();
    // The font line box includes asymmetric ascender/descender space.
    // Center the actual glyphs vertically while preserving right alignment.
    let visible=notice.text.mesh_bounds;
    let glyph_center_y=if visible.is_positive(){visible.center().y}else{notice.text.size().y*0.5};
    let pos=egui::pos2(text.right()-notice.text.size().x,text.center().y-glyph_center_y);
    ui.painter().with_shared_clip(text).galley(pos,notice.text.clone(),ink);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("modal master footer notice",text,ui.clip_rect(),None);
    paint_modal_master_footer_surface(ui,rect);
    // Primary actions are 36pt, but standard actions are 34pt. The
    // shared footer must reserve the taller control's ACTUAL hit/paint
    // height; a 34pt clip sliced 2pt off the bottom of "적용".
    let action_height=theme::ACTION_PRIMARY_HEIGHT
        .max(theme::ACTION_STANDARD_HEIGHT);
    let content=crate::ui_layout::geometry::aligned_rect(modal_master_action_area(rect,action_height));
    let clip=content.intersect(ui.clip_rect());
    ui.scope_builder(
        egui::UiBuilder::new().id_salt("modal-master-actions")
            .aligned_max_rect(content)
            .layout(Layout::right_to_left(Align::Center)),
        |footer|{
            footer.restrict_shared_clip(clip);
            footer.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content.width());
            actions(footer);
            if let Some(validation)=validation{
                footer.with_layout(Layout::left_to_right(Align::Center),|remaining|{
                    remaining.add(egui::Label::new(validation).truncate());
                });
            }
        },
    );
}


/// Flow-layout sibling of modal_master_footer_in_rect for compact
/// confirmations. Shares the OCR master footer appearance and 36pt hitbox
/// while retaining egui's InnerResponse<R>, so existing confirmation state
/// machines (including .inner results) remain unchanged.
pub(crate) fn modal_action_row<R>(
    ui:&mut Ui,actions:impl FnOnce(&mut Ui)->R
)->egui::InnerResponse<R> {
    modal_action_row_measured(ui,actions).0
}

fn modal_action_row_measured<R>(
    ui:&mut Ui,actions:impl FnOnce(&mut Ui)->R
)->(egui::InnerResponse<R>,Rect) {
    let (rect,_)=ui.shared_allocate_exact_size(
        Vec2::new(ui.available_width(),theme::MODAL_FOOTER_HEIGHT),
        Sense::hover()
    );
    paint_modal_master_footer_surface(ui,rect);
    let action_height=theme::ACTION_PRIMARY_HEIGHT
        .max(theme::ACTION_STANDARD_HEIGHT);
    let area=crate::ui_layout::geometry::aligned_rect(modal_master_action_area(rect,action_height));
    let clip=area.intersect(ui.clip_rect());
    let response=ui.scope_builder(
        egui::UiBuilder::new().id_salt("modal-master-flow-actions")
            .aligned_max_rect(area)
            .layout(Layout::right_to_left(Align::Center)),
        |buttons|{
            buttons.restrict_shared_clip(clip);
            buttons.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,area.width());
            actions(buttons)
        }
    );
    (response,rect)
}

/// Maximum scrollable editor body height after reserving the OCR-master
/// header/footer and the native modal's fixed outer margins. Screen modules
/// must not independently subtract arbitrary offsets from the full work area:
/// doing so can push the final 58pt action row outside a short window.
pub(crate) fn modal_editor_body_max_height(work_area_height:f32)->f32 {
    modal_body_height_budget(work_area_height,true)
}

/// The same structural budget for every flowing modal. Viewers without
/// a footer do not reserve a phantom action row.
pub(crate) fn modal_body_height_budget(work_area_height:f32,has_footer:bool)->f32 {
    modal_available_body_height(work_area_height,has_footer)
        .min(theme::MANAGEMENT_MODAL_BODY_MAX_HEIGHT)
}

/// Full body allowance for a content table that can grow until it reaches
/// the actual work area. Headers and the action footer still use master geometry.
pub(crate) fn modal_available_body_height(work_area_height:f32,has_footer:bool)->f32{
    let fixed=2.0*theme::MODAL_PANEL_PADDING_Y
        +2.0*theme::FRAME_STROKE_WIDTH
        +theme::MODAL_HEADER_HEIGHT
        +theme::MODAL_MASTER_WORKSPACE_GAP
        +if has_footer {modal_workspace_footer_reserve()} else {0.0};
    (work_area_height-fixed).max(1.0)
}

/// Stable maximum-content policy for finite forms, not a fit-current-content
/// policy. Each section declares its maximum row count and combined row
/// heights at the actual width budget. Zero rows omit an unavailable section
/// (e.g. management commands in create mode). Include every possible status
/// row. Only the available work-area height can limit this reservation.
pub(crate) fn maximum_fixed_form_body_height<const N:usize>(
    area:Rect,width:f32,status_height:f32,
    sections:impl FnOnce(f32)->[(usize,f32);N],
)->f32{
    let host_width=width+theme::MODAL_PANEL_PADDING_X-FIXED_FORM_FRAME_RIGHT
        -theme::MODAL_MASTER_CONTENT_INSET;
    let body_width=crate::scrollbar::fixed_form_content_width(host_width);
    let mut required=status_height;
    let mut started=false;
    for (rows,combined_height) in sections(body_width){
        if rows==0{continue;}
        if started{required+=theme::SECTION_DIVIDER_HEIGHT;}
        started=true;
        required+=theme::MODAL_SECTION_TITLE_HEIGHT+combined_height+rows as f32*theme::SPACING;
    }
    // The form body uses normal row spacing between the section stack and
    // its sibling status slot. Section row counts do not include that gap.
    if started&&status_height>0.0{required+=theme::SPACING;}
    required.ceil().max(1.0).min(modal_available_body_height(area.height(),true))
}

fn modal_action_row_split_measured(
    ui:&mut Ui,
    leading:impl FnOnce(&mut Ui),
    trailing:impl FnOnce(&mut Ui),
)->Rect {
    modal_action_row_measured(ui,|footer|{
        footer.columns(2,|columns|{
            columns[0].with_layout(
                Layout::left_to_right(Align::Center),|left|leading(left)
            );
            columns[1].with_layout(
                Layout::right_to_left(Align::Center),|right|trailing(right)
            );
        });
    }).1
}

/// Row viewport for a compact modal table, after accounting for the
/// actual content already placed above it, shared table header and bottom inset.
pub(crate) fn modal_compact_table_height(
    body:&Ui,work_area_height:f32,body_top:f32,count:usize,preferred_rows:usize
)->f32{
    let consumed=(body.cursor().top()-body_top).max(0.0);
    let reserved=consumed+theme::MANAGEMENT_TABLE_HEADER_HEIGHT
        +2.0*theme::MODAL_SECTION_PADDING+theme::SPACING;
    let preferred=count.min(preferred_rows).max(1) as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    preferred.min((modal_body_height_budget(work_area_height,true)-reserved).max(1.0))
}

/// Standard vertical form groups: the caller supplies content, never
/// additional inter-section spacing. Each group occupies a single child scope.
pub(crate) struct ModalFormStack<'a>{ui:&'a mut Ui}
impl ModalFormStack<'_>{
    // No Deref, public raw UI field or setter for the stack geometry.
    pub(crate) fn compact_group<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->R{
        self.ui.scope(|group|{
            modal_form_row_spacing(group);
            contents(group)
        }).inner
    }
    pub(crate) fn section<R>(&mut self,title:&str,contents:impl FnOnce(&mut Ui)->R)->R{
        modal_master_body_section(self.ui,title,contents)
    }
    pub(crate) fn named_memo_field(
        &mut self,label:&str,value:&mut String,hint:&str,enabled:bool
    )->Response{
        modal_named_memo_field(self.ui,label,value,hint,enabled)
    }
}
pub(crate) fn modal_form_stack<R>(
    ui:&mut Ui,contents:impl FnOnce(&mut ModalFormStack<'_>)->R
)->R{
    ui.scope(|form|{
        form.spacing_mut().item_spacing.y=theme::MODAL_MASTER_WORKSPACE_GAP;
        contents(&mut ModalFormStack{ui:form})
    }).inner
}

/// A form flow adds one shared rule only between groups that actually draw.
/// The first group, including its optional heading/actions, has no rule.
#[derive(Default)]
pub(crate) struct ModalSectionFlow{
    started:bool,
}
impl ModalSectionFlow{
    fn advance(&mut self)->bool{
        std::mem::replace(&mut self.started,true)
    }
    fn rule(ui:&mut Ui)->Rect{
        crate::ui_primitives::section_divider_geometry(ui).1
    }
    pub(crate) fn begin(&mut self,ui:&mut Ui){
        if self.advance(){Self::rule(ui);}
    }
}

/// Continuous editor groups reuse the compact form owner. Their rule
/// belongs between actual groups, not below every heading.
pub(crate) fn interview_title(ui:&mut Ui,title:&str){
    ui.label(typography::interview_heading(title));
}

pub(crate) fn interview_multi_title(ui:&mut Ui,title:&str){
    ui.add_space(theme::SPACE_8);
    ui.horizontal_wrapped(|ui|{
        interview_title(ui,title);
        ui.label(typography::interview_hint("여러 개 선택 가능"));
    });
}
#[derive(Clone,Copy)]
struct InterviewReveal{frame:u64,height:f32,level:crate::ui_effects::EffectLevel,started:Option<f64>}

fn reveal_new_interview_panel(ui:&Ui,rect:egui::Rect,current:bool,allow_effect:bool)->f32{
    let id=ui.unique_id().with("interview-reveal");
    let frame=ui.ctx().cumulative_frame_nr();
    let now=ui.input(|input|input.time);
    let level=crate::ui_effects::level(ui.ctx());
    let duration=crate::ui_effects::question_reveal_seconds(level);
    let (previous_height,opacity)=ui.data_mut(|data|{
        let previous=data.get_temp::<InterviewReveal>(id)
            .filter(|previous|frame.saturating_sub(previous.frame)<=1);
        let mut started=if allow_effect&&current&&duration>0.0{
            match previous{
                None=>Some(now),
                Some(previous) if previous.level==level=>previous.started,
                _=>None,
            }
        }else{None};
        let t=started.map_or(1.0,|start|crate::ui_effects::progress(now,start,duration));
        if t>=1.0{started=None;}
        data.insert_temp(id,InterviewReveal{frame,height:rect.height(),level,started});
        (previous.map(|previous|previous.height),crate::ui_effects::ease_out_cubic(t))
    });
    if opacity<1.0{ui.ctx().request_repaint();}
    let viewport=ui.clip_rect();
    if current&&rect.height()>previous_height.unwrap_or(0.0)+1.0&&rect.bottom()>viewport.bottom(){
        let start=rect.top()+previous_height.unwrap_or(0.0);
        let y=start.clamp(rect.top(),rect.bottom());
        let target=egui::Rect::from_min_max(egui::pos2(rect.left(),y),egui::pos2(rect.right(),
            rect.bottom().min(y+(viewport.height()-theme::SPACE_24).max(1.0))));
        ui.scroll_to_rect(target,None);
    }
    opacity
}
#[cfg(test)]
#[test]
fn interview_reveal_changes_only_new_question_paint_and_respects_effect_level(){
    use crate::ui_effects::{self,EffectLevel};
    for level in EffectLevel::ALL{
        let ctx=egui::Context::default();
        ui_effects::set_level(&ctx,level);
        let draw=|time,show_new,allow_effect|{
            let mut rects=[egui::Rect::NOTHING;3];
            let mut opacity=[1.0;2];
            let _=ctx.run(egui::RawInput{
                time:Some(time),
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),
                ..Default::default()
            },|ctx|{
                egui::TopBottomPanel::bottom("interview-test-footer").show(ctx,|ui|{
                    rects[2]=ui.shared_allocate_space(egui::vec2(180.0,30.0)).1;
                });
                egui::CentralPanel::default().show(ctx,|ui|{
                    for (index,drawn) in [true,show_new].into_iter().enumerate(){
                        if drawn{
                            ui.push_id(index,|ui|{
                                let rect=ui.shared_allocate_space(egui::vec2(180.0,40.0)).1;
                                rects[index]=rect;
                                opacity[index]=reveal_new_interview_panel(ui,rect,index==1,allow_effect);
                            });
                        }
                    }
                });
            });
            (rects,opacity)
        };
        let _=draw(0.0,false,false);
        let before=draw(0.01,false,false);
        let first=draw(0.02,true,true);
        let during=draw(0.09,true,true);
        let done=draw(0.30,true,true);
        assert_eq!(before.0[0],first.0[0]);
        assert_eq!(before.0[2],first.0[2]);
        assert_eq!(first.0,done.0);
        assert_eq!(during.0,done.0);
        assert_eq!(first.1[0],1.0);
        if level==EffectLevel::Off{
            assert_eq!(first.1[1],1.0);
        }else{
            assert_eq!(first.1[1],0.0);
            assert!((0.0..1.0).contains(&during.1[1])&&during.1[1]>0.0);
        }
        assert_eq!(done.1[1],1.0);
        let _=draw(0.40,false,false);
        let _=draw(0.45,false,false);
        assert_eq!(draw(0.50,true,false).1[1],1.0,"opening another tab does not replay motion");
    }
}

pub(crate) const MODAL_NAVIGATION_TAB_BODY_GAP:f32=theme::SPACE_12+theme::SPACE_8;

pub(crate) struct ModalSectionStack<'a>{
    form:ModalFormStack<'a>,
    flow:ModalSectionFlow,
    content_width:f32,
    animate_new_question:bool,
}
impl ModalSectionStack<'_>{
    pub(crate) fn set_interview_reveal(&mut self,enabled:bool){
        self.animate_new_question=enabled;
    }
    pub(crate) fn interview_question<R>(&mut self,current:bool,contents:impl FnOnce(&mut Ui)->R)->R{
        if self.flow.advance(){self.form.ui.add_space(theme::SPACE_12);}
        let width=self.content_width;
        let animate=self.animate_new_question;
        self.form.compact_group(|group|crate::ui_effects::reveal_paint(group,|group|{
            let fill=theme::interview_question_fill(current);
            let panel=Frame::NONE.inner_margin(egui::Margin::symmetric(10,6))
                .corner_radius(MODAL_SECTION_RADIUS).fill(fill)
                .show(group,|body|{
                    body.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,(width-20.0).max(1.0));
                    contents(body)
                });
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry(
                "editor interview question",group.min_rect(),group.clip_rect(),None);
            let opacity=reveal_new_interview_panel(group,panel.response.rect,current,animate);
            (panel.inner,opacity)
        }))
    }
    pub(crate) fn interview_next(&mut self,enabled:bool,show_leading:bool,leading:impl FnOnce(&mut Ui))->bool{
        let opacity=crate::ui_effects::interview_action_opacity(self.form.ui,"interview-next-reveal",enabled&&self.form.ui.is_enabled());
        if (!enabled&&!show_leading)||!self.form.ui.is_enabled(){return false;}
        self.form.ui.add_space(theme::SPACE_8);
        self.form.ui.shared_allocate_ui_with_layout(egui::vec2(self.content_width,theme::ACTION_STANDARD_HEIGHT),Layout::left_to_right(Align::Center),|ui|{
            ui.columns(2,|columns|{
                if show_leading{
                    columns[0].with_layout(Layout::left_to_right(Align::Center),leading);
                }
                enabled&&columns[1].with_layout(Layout::right_to_left(Align::Center),|right|{
                    crate::ui_effects::reveal_paint(right,|right|(crate::button::action(right,"다음",theme::ButtonRole::Progression,true).clicked(),opacity))
                }).inner
            })
        }).inner
    }
    pub(crate) fn navigation_tabs(&mut self,labels:&[(&str,bool,bool)],reveal:Option<f32>)->Option<usize>{
        let tabs=self.form.ui.scope(|ui|crate::button::management_tabs(ui,labels,reveal));
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("modal navigation tabs",tabs.response.rect,self.form.ui.clip_rect(),None);
        self.form.ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP);
        tabs.inner
    }
    pub(crate) fn section<'a,R>(&mut self,title:impl Into<crate::ui_primitives::FormLabel<'a>>,contents:impl FnOnce(&mut Ui)->R)->R{
        let content_width=self.content_width;
        // The first group's native minimum must not become the next group's
        // width policy. A fresh child starts from the original form budget.
        // Keep its actual min rect and clip observable; do not hide overflow.
        if self.flow.advance(){
            let _rule=self.form.ui.scope(|divider|{
                divider.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);
                ModalSectionFlow::rule(divider)
            }).inner;
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry(
                "editor section boundary",_rule,self.form.ui.clip_rect(),None);
        }
        self.form.compact_group(|group|{
            group.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);
            crate::ui_primitives::section_title(group,title);
            let grid=modal_label_grid(group).expect("section requires grid");
            let previous=std::mem::take(&mut *grid.runs.lock().expect("form runs"));
            let result=contents(group);
            let runs=std::mem::replace(&mut *grid.runs.lock().expect("form runs"),previous);
            paint_modal_grid_dividers(group,&runs,theme::MODAL_FORM_GRID_GAP);
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry(
                "editor section group",group.min_rect(),group.clip_rect(),None);
            result
        })
    }
}

/// The caller supplies sections, never the underlying parent Ui.
const MODAL_LABEL_GRID_TAG:&str="asterism.modal.label_grid";
#[derive(Clone,Copy)]
struct ModalGridRun{
    bounds:Rect,
    clip:Rect,
    next_y:f32,
}
struct ModalGridContext{
    label_width:f32,
    gap:f32,
    // Capture the finite vertical form edge before any native row grows.
    right:f32,
    runs:std::sync::Mutex<Vec<ModalGridRun>>,
}
type ModalGrid=std::sync::Arc<ModalGridContext>;

fn modal_label_grid(ui:&Ui)->Option<ModalGrid>{
    ui.stack().iter().find_map(|node|node.tags().get_downcast::<ModalGrid>(MODAL_LABEL_GRID_TAG).cloned())
}

/// Measure the same galleys the native labels paint. Reserve a leading
/// star slot for the entire form so adding/removing a star never shifts a field.
pub(crate) fn measured_form_label_width<'a>(
    ctx:&egui::Context,labels:impl IntoIterator<Item=&'a str>,required_gutter:bool,
)->f32{
    let text=labels.into_iter().map(|label|typography::field_label_galley_at(ctx,label).size().x)
        .fold(0.0,f32::max).ceil();
    (text+if required_gutter{theme::SPACE_12}else{0.0}).max(1.0)
}

pub(crate) fn measured_form_grid_geometry(body_width:f32,minimum_control_width:f32,preferred:f32)->(f32,f32){
    let label_width=preferred.min((body_width-theme::MODAL_FORM_GRID_GAP-minimum_control_width).max(1.0));
    let value_width=(body_width-label_width-theme::MODAL_FORM_GRID_GAP).max(0.0);
    (label_width,value_width)
}

/// A measured owner can feed section-stack, compound worksheet and ordinary
/// form rows. Capture the form's left/right budget before laying out children.
pub(crate) fn measured_form_grid<R>(
    ui:&mut Ui,preferred:f32,minimum_control_width:f32,contents:impl FnOnce(&mut Ui)->R,
)->R{
    let viewport=ui.available_rect_before_wrap();
    let right=viewport.right().min(ui.clip_rect().right());
    let (label_width,_)=measured_form_grid_geometry(right-viewport.left(),minimum_control_width,preferred);
    let grid=std::sync::Arc::new(ModalGridContext{label_width,gap:theme::MODAL_FORM_GRID_GAP,right,runs:std::sync::Mutex::new(Vec::new())});
    let builder=egui::UiBuilder::new().ui_stack_info(
        egui::UiStackInfo::default().with_tag_value(MODAL_LABEL_GRID_TAG,grid.clone())
    );
    ui.scope_builder(builder,|form|{
        let result=contents(form);
        paint_modal_grid_dividers(form,&grid.runs.lock().expect("measured form runs"),theme::MODAL_FORM_GRID_GAP);
        result
    }).inner
}

pub(crate) fn active_form_label_width(ui:&Ui)->Option<f32>{
    modal_label_grid(ui).map(|grid|grid.label_width)
}

// Merge while recording. The prior native cursor, not an inferred gap,
// identifies uninterrupted flow; a changed child clip starts a new run.
fn record_modal_grid_run(grid:&ModalGrid,bounds:Rect,clip:Rect,start_y:f32,next_y:f32){
    let mut runs=grid.runs.lock().expect("form runs");
    if let Some(last)=runs.last_mut(){
        if (last.bounds.left()-bounds.left()).abs()<=0.5
            &&(last.next_y-start_y).abs()<=0.5
            &&last.clip==clip&&bounds.top()>=last.bounds.top(){
            last.bounds.max.y=last.bounds.bottom().max(bounds.bottom());
            last.next_y=next_y;
            return;
        }
    }
    runs.push(ModalGridRun{bounds,clip,next_y});
}

fn paint_modal_grid_dividers(ui:&Ui,runs:&[ModalGridRun],gap:f32){
    for run in runs{
        // Center the entire stroke between the label and the control.
        let x=run.bounds.left()+(gap-theme::SOFT_DIVIDER_WIDTH).max(0.0)*0.5;
        let rect=crate::ui_layout::geometry::aligned_rect(Rect::from_min_size(
            egui::pos2(x,run.bounds.top()),Vec2::new(theme::SOFT_DIVIDER_WIDTH,run.bounds.height())));
        let clip=run.clip.intersect(ui.clip_rect());
        if rect.intersect(clip).is_positive(){
            theme::paint_form_grid_divider(&ui.painter().with_shared_clip(clip),rect);
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("editor grid divider",rect,clip,None);
        }
    }
}

pub(crate) fn modal_section_stack<R>(
    ui:&mut Ui,contents:impl FnOnce(&mut ModalSectionStack<'_>)->R
)->R{
    let grid=modal_label_grid(ui).expect("modal section stack requires a measured form");
    ui.scope(|form|{
        modal_master_controlled_spacing(form);
        let bounds=form.available_rect_before_wrap();
        let right=grid.right;
        let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);
        let result=contents(&mut ModalSectionStack{form:ModalFormStack{ui:form},flow:ModalSectionFlow::default(),content_width,animate_new_question:false});
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry(
            "editor section stack",Rect::from_min_max(bounds.min,egui::pos2(bounds.right(),form.min_rect().bottom())),
            form.clip_rect(),None);
        result
    }).inner
}

/// Common compact form row rhythm; no screen-supplied numeric gap.
pub(crate) fn modal_form_row_spacing(ui:&mut Ui){
    ui.spacing_mut().item_spacing.y=theme::SPACING;
}

/// A framed table owns zero spacing through its bottom edge. Add the
/// standard form gap before the next control without moving the frame.
pub(crate) fn modal_framed_table_followup(ui:&mut Ui){
    ui.add_space(theme::SPACE_8);
}

/// Full-width compact label/input pair, used by dense record editors.
pub(crate) fn modal_compact_text_field(
    ui:&mut Ui,label:&str,value:&mut String,hint:&str
)->Response{
    modal_labeled_row(ui,label,|field|{
        let width=field.available_width();
        crate::input::flexible_text_field(field,value,width,hint)
    })
}

/// Identical label, spacing and input sizing for create/rename/memo forms.
pub(crate) fn modal_named_text_field(
    ui:&mut Ui,label:&str,value:&mut String,hint:&str,enabled:bool
)->Response{
    modal_labeled_row(ui,label,|field|{
        field.add_enabled_ui(enabled,|input|{
            let width=input.available_width().min(theme::MANAGEMENT_SEARCH_MIN_WIDTH);
            crate::input::flexible_text_field(input,value,width,hint)
        }).inner
    })
}

/// Long reference notes use the full shared form slot; names stay compact.
pub(crate) fn modal_named_memo_field(
    ui:&mut Ui,label:&str,value:&mut String,hint:&str,enabled:bool
)->Response{
    modal_labeled_row(ui,label,|field|field.add_enabled_ui(enabled,|input|{
        crate::input::flexible_text_field(input,value,input.available_width(),hint)
    }).inner)
}

/// A management menu exposes content roles, not its raw UI or style.
/// Native popup ownership and outside-click behavior stay in overlay.
#[derive(Clone,Copy)]
pub(crate) enum ManagementMenuRole{Workbook}
pub(crate) struct ManagementMenu<'a>{ui:&'a mut Ui}
impl ManagementMenu<'_>{
    /// Workbook actions keep the option-origin notification and native job
    /// callback before closing the menu, without exposing its raw UI.
    pub(crate) fn workbook_action(
        &mut self,label:&str,enabled:bool,run:impl FnOnce(&egui::Context)
    ){
        if crate::button::action(self.ui,label,theme::ButtonRole::Standard,enabled).clicked(){
            run(self.ui.ctx());
            self.ui.close();
        }
    }
}
pub(crate) fn show_management_menu<R>(
    owner:&Response,align:Option<egui::RectAlign>,role:ManagementMenuRole,
    content:impl FnOnce(&mut ManagementMenu<'_>)->R
)->Option<egui::InnerResponse<R>>{
    crate::overlay::show_menu(owner,align,|menu|{
        let (width,gap)=match role{
            ManagementMenuRole::Workbook=>(300.0_f32.min(
                (menu.ctx().content_rect().width()-theme::SPACE_24).max(1.0)
            ),theme::SPACE_4),
        };
        menu.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,width);
        menu.spacing_mut().item_spacing.y=gap;
        content(&mut ManagementMenu{ui:menu})
    })
}

/// Single plain-body inset for both decision and editor workspaces.
/// Keep the actual content edges equal to the title/footer content grid.
fn modal_plain_body_region<R>(
    ui:&mut Ui,right_inset:f32,contents:impl FnOnce(&mut Ui)->R
)->egui::InnerResponse<R>{
    let inset=theme::MODAL_MASTER_CONTENT_INSET;
    let width=(ui.available_width()-inset-right_inset).max(1.0);
    Frame::NONE.inner_margin(egui::Margin{left:inset as i8,right:right_inset as i8,top:0,bottom:0})
        .show(ui,|content|{
            content.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
            modal_form_row_spacing(content);
            contents(content)
        })
}

/// One framed content work surface for flow-based popup bodies. Use one
/// per dialog rather than wrapping every subsection in another card.
pub(crate) fn modal_master_body<R>(
    ui:&mut Ui,contents:impl FnOnce(&mut Ui)->R
)->R {
    let inset=theme::MODAL_SECTION_PADDING;
    let width=(ui.available_width()-2.0*inset
        -2.0*theme::FRAME_STROKE_WIDTH).max(1.0);
    theme::role_surface_frame(theme::SurfaceRole::Section,theme::VisualState::Normal,theme::CONTROL_RADIUS)
        .inner_margin(inset)
        .show(ui,|body|{
            body.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
            contents(body)
        }).inner
}

/// One divider directly below the section title in a boxed or table popup.
/// Its edges match the section body; reset native spacing to keep both gaps equal.
fn modal_section_heading(ui:&mut Ui,title:&str){
    ui.spacing_mut().item_spacing.y=0.0;
    crate::ui_primitives::section_title(ui,title);
    crate::ui_primitives::section_divider_symmetric(ui,theme::SECTION_DIVIDER_GAP);
}

/// A heading inside a framed master body or above a table.
pub(crate) fn modal_master_body_section<R>(
    ui:&mut Ui,title:&str,contents:impl FnOnce(&mut Ui)->R
)->R {
    ui.scope(|section|{
        modal_section_heading(section,title);
        section.scope(|body|{
            modal_form_row_spacing(body);
            contents(body)
        }).inner
    }).inner
}

/// One boxed section appearance for single and parallel modal sections.
fn modal_section_frame()->Frame{
    theme::role_surface_frame(theme::SurfaceRole::ModalSection,theme::VisualState::Normal,MODAL_SECTION_RADIUS)
        .inner_margin(theme::MODAL_SECTION_PADDING)
}

/// Exact outer card rectangle from the same canonical section renderer.
/// Do not estimate it from the inner body or content text size.
pub(crate) fn modal_section_measured<R>(
    ui:&mut Ui,title:&str,contents:impl FnOnce(&mut Ui)->R
)->egui::InnerResponse<R>{
    let inner_width=crate::card::inner_width_for_insets(ui.available_width(),
        theme::MODAL_SECTION_PADDING,theme::MODAL_SECTION_PADDING,
        theme::FRAME_STROKE_WIDTH,0.0,1.0);
    modal_section_frame().show(ui,|section|{
            section.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,inner_width);
            modal_section_heading(section,title);
            section.scope(|body|{
                modal_form_row_spacing(body);
                contents(body)
            }).inner
        })
}

/// Parallel modal cards use the same heading, frame and body spacing as
/// single sections. Height decisions belong to the common card owner.
pub(crate) fn modal_parallel_sections(
    ui:&mut Ui,sections:&[(&str,f32)],policy:crate::card::CardHeightPolicy,
    mut contents:impl FnMut(usize,&mut Ui),
)->Vec<Rect>{
    let widths:Vec<f32>=sections.iter().map(|(_,width)|*width).collect();
    crate::card::parallel_frames(
        ui,&widths,theme::MODAL_MASTER_WORKSPACE_GAP,
        modal_section_frame(),
        policy,|index,section|{
            modal_section_heading(section,sections[index].0);
            section.scope(|body|{
                modal_form_row_spacing(body);
                contents(index,body);
            });
        }
    )
}

/// Structural spacing for an explicitly managed modal workspace.
///
/// Eguis default item_spacing is additive to manual add_space() calls.
/// A controlled modal sets vertical spacing to zero, and structural gaps
/// are then allocated exactly once by the master components below.
/// Keep normal 8pt spacing inside the shared section field content.
pub(crate) fn modal_master_controlled_spacing(ui:&mut Ui){
    ui.spacing_mut().item_spacing.y=0.0;
}

/// A nested decision remains an interactive Foreground window.
/// Tooltip order is reserved for transient overlays and is not a reliable
/// interaction surface for modal actions in egui 0.33.
pub(crate) fn nested_modal_window(
    ctx:&egui::Context,title:&str,id:&'static str,work_area:egui::Rect
)->egui::Window<'static>{
    modal_window(ctx,title,id,work_area)
}

/// Shared decision layout. The owner allocates header, body and action
/// regions in sequence, so form edits are available to the footer immediately.
/// The caller supplies contents and actions, not outer padding or separators.
pub(crate) struct DecisionWorkspace<'a>{
    ui:&'a mut Ui,
    header_bottom:Option<f32>,
    body_bottom:Option<f32>,
}

impl DecisionWorkspace<'_>{
    pub(crate) fn header(&mut self,title:&str,cancel_label:&str,enabled:bool)->bool{
        let (rect,_)=self.ui.shared_allocate_exact_size(
            Vec2::new(self.ui.available_width(),theme::MODAL_HEADER_HEIGHT),
            Sense::hover()
        );
        self.header_bottom=Some(rect.bottom());
        modal_master_header_in_rect(self.ui,rect,title,"",cancel_label,enabled)
    }

    pub(crate) fn body<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->R{
        let top=self.ui.cursor().top();
        let target=self.header_bottom.unwrap_or(top)+theme::MODAL_MASTER_WORKSPACE_GAP;
        self.ui.add_space((target-top).max(0.0));
        let body=modal_plain_body_region(self.ui,theme::MODAL_MASTER_CONTENT_INSET,contents);
        self.body_bottom=Some(body.response.rect.bottom());
        body.inner
    }

    /// A framed decision owns one surface, instead of adding a framed
    /// master inside the already inset plain decision body.
    pub(crate) fn framed_body<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->R{
        let top=self.ui.cursor().top();
        let target=self.header_bottom.unwrap_or(top)+theme::MODAL_MASTER_WORKSPACE_GAP;
        self.ui.add_space((target-top).max(0.0));
        let region=self.ui.scope(|host|modal_master_body(host,contents));
        self.body_bottom=Some(region.response.rect.bottom());
        region.inner
    }

    fn before_actions(&mut self){
        let top=self.ui.cursor().top();
        let target=self.body_bottom.unwrap_or(top)+theme::MODAL_MASTER_WORKSPACE_GAP;
        self.ui.add_space((target-top).max(0.0));
    }

    pub(crate) fn actions<R>(&mut self,contents:impl FnOnce(&mut Ui)->R)->egui::InnerResponse<R>{
        self.before_actions();
        modal_action_row(self.ui,contents)
    }
}

pub(crate) fn decision_workspace<R>(
    ui:&mut Ui,contents:impl FnOnce(&mut DecisionWorkspace<'_>)->R
)->R{
    ui.scope(|layout|{
        modal_master_controlled_spacing(layout);
        contents(&mut DecisionWorkspace{
            ui:layout,header_bottom:None,body_bottom:None,
        })
    }).inner
}

/// Convenience entry point for simple decisions. Uses the same workspace
/// as interactive decision forms; never assembles a second layout.
pub(crate) fn decision_content<R>(
    ui:&mut Ui,title:&str,cancel_label:&str,enabled:bool,
    body:impl FnOnce(&mut Ui),actions:impl FnOnce(&mut Ui)->R
)->(bool,R){
    decision_workspace(ui,|decision|{
        let cancelled=decision.header(title,cancel_label,enabled);
        decision.body(body);
        (cancelled,decision.actions(actions).inner)
    })
}

fn decision_window(
    ctx:&egui::Context,title:&str,id:&'static str,work_area:egui::Rect
) -> egui::Window<'static> {
    let width=modal_bounded_content_width(work_area.width(),theme::MODAL_DECISION_MAX_WIDTH);
    nested_modal_window(ctx,title,id,work_area)
        // Decisions are short, blocking actions: show their controls
        // immediately rather than fading an input surface in over the parent.
        .fade_in(false)
        // Confirmation dialogs must size to their content. Enabling an outer
        // ScrollArea here makes egui greedily occupy the available height,
        // leaving a large blank panel below the final action button.
        // Large editors keep their own explicitly bounded body scroll areas.
        .resizable(false)
        .default_width(width)
        .min_width(width)
        .max_width(width)
}

/// Show a decision and establish the real window as the input boundary
/// only after egui has created its layer. This applies to nested and root
/// decisions alike, avoiding a full-screen dim swallowing button input.
pub(crate) fn show_decision_window<R>(
    ctx:&egui::Context,title:&str,id:&'static str,work_area:Rect,
    contents:impl FnOnce(&mut Ui)->R,
){
    if decision_window(ctx,title,id,work_area).show(ctx,contents).is_some(){
        modal_foreground_for_window(ctx,id);
    }
}

/// A simple confirmation is a UI event, never an authorization or write.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) enum ConfirmDecision{
    #[default]
    Pending,
    Cancel,
    Confirm,
}

fn confirmation_result(cancelled:bool,confirmed:bool)->ConfirmDecision{
    if cancelled{ConfirmDecision::Cancel}
    else if confirmed{ConfirmDecision::Confirm}
    else{ConfirmDecision::Pending}
}

pub(crate) fn show_name_confirmation_with_fields(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,
    label:&str,value:&mut String,hint:&str,action_label:&str,can_cancel:bool,enabled:bool,
    extra_labels:&[&str],fields:impl FnOnce(&mut Ui)
)->ConfirmDecision{
    let mut result=ConfirmDecision::Pending;
    show_decision_window(ctx,title,id,area,|ui|{
        decision_workspace(ui,|decision|{
            let cancelled=decision.header(title,"취소",can_cancel);
            decision.body(|body|{
                let preferred=measured_form_label_width(body.ctx(),std::iter::once(label).chain(extra_labels.iter().copied()),false);
                measured_form_grid(body,preferred,60.0,|body|{
                    modal_named_text_field(body,label,value,hint,enabled);
                    fields(body);
                });
            });
            let confirmed=decision.actions(|actions|
                crate::button::action(actions,action_label,theme::ButtonRole::Primary,
                    enabled&&!value.trim().is_empty()).clicked()
            ).inner;
            result=confirmation_result(cancelled,confirmed);
        });
    });
    result
}

/// Deletion details may be ordinary text or one framed affected-record list.
/// The caller supplies only the content and its existing permission checks.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum DeleteBody{Plain,Framed}

pub(crate) fn show_delete_confirmation(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,action_label:&str,
    can_cancel:bool,can_delete:bool,body_style:DeleteBody,body:impl FnOnce(&mut Ui)
)->ConfirmDecision{
    let mut result=ConfirmDecision::Pending;
    show_decision_window(ctx,title,id,area,|ui|{
        decision_workspace(ui,|decision|{
            let cancelled=decision.header(title,"취소",can_cancel);
            match body_style{
                DeleteBody::Plain=>decision.body(body),
                DeleteBody::Framed=>decision.framed_body(body),
            }
            let confirmed=decision.actions(|actions|
                crate::button::action(actions,action_label,theme::ButtonRole::Danger,
                    can_delete).clicked()
            ).inner;
            result=confirmation_result(cancelled,confirmed);
        });
    });
    result
}

/// UI-only result: callers own the actual save, discard and navigation.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) enum ChangeDecision{
    #[default]
    Pending,
    Cancel,
    Save,
    Discard,
}

/// One confirmation body for both save-or-discard and discard-only prompts.
/// Keep caller-specific wording, permission and busy state; never write data here.
fn show_change_confirmation(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,message:&str,
    cancel_label:&str,discard_label:&str,can_cancel:bool,enabled:bool,save:Option<(&str,bool)>
)->ChangeDecision{
    let mut result=ChangeDecision::Pending;
    show_decision_window(ctx,title,id,area,|ui|{
        // Use the safe-area content width, not the previous auto-sized window
        // width. The action slots must be present even after a narrow layout.
        let width=modal_wide_content_width(area.width()).min(theme::MODAL_DECISION_MAX_WIDTH);
        ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);
        // Make the real decision window the input owner before creating controls.
        modal_foreground_for_window(ctx,id);
        let (cancelled,action)=decision_content(ui,title,cancel_label,can_cancel,
            |body|{body.label(typography::body(message));},
            |actions|{
                let mut action=ChangeDecision::Pending;
                if let Some((label,can_save))=save{
                    // Independent slots prevent the first action from taking
                    // the entire right-to-left row and clipping the other.
                    actions.columns(2,|columns|{
                        columns[0].with_layout(Layout::left_to_right(Align::Center),|left|{
                            if crate::button::action(left,discard_label,theme::ButtonRole::Danger,enabled).clicked(){
                                action=ChangeDecision::Discard;
                            }
                        });
                        columns[1].with_layout(Layout::right_to_left(Align::Center),|right|{
                            if crate::button::action(right,label,theme::ButtonRole::Primary,enabled&&can_save).clicked(){
                                action=ChangeDecision::Save;
                            }
                        });
                    });
                }else if crate::button::action(actions,discard_label,theme::ButtonRole::Danger,enabled).clicked(){
                    action=ChangeDecision::Discard;
                }
                action
            }
        );
        result=if cancelled{ChangeDecision::Cancel}else{action};
    });
    // Escape is a non-destructive exit, never a save or discard.
    if result==ChangeDecision::Pending && can_cancel &&
        crate::overlay::modal_scope(ctx)==Some(modal_window_layer(id)) &&
        crate::overlay::take_modal_escape(ctx){
        result=ChangeDecision::Cancel;
    }
    result
}

pub(crate) fn show_save_confirmation(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,message:&str,
    save_label:&str,enabled:bool,can_save:bool
)->ChangeDecision{
    show_change_confirmation(ctx,area,id,title,message,"취소","저장 안 함",enabled,enabled,Some((save_label,can_save)))
}

/// Settings navigation can be cancelled even while a separate read or write
/// is pending. Save/discard keep their original mutation guards.
pub(crate) fn show_settings_save_confirmation(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,message:&str,
    save_label:&str,enabled:bool,can_save:bool
)->ChangeDecision{
    show_change_confirmation(ctx,area,id,title,message,"취소","저장 안 함",true,enabled,Some((save_label,can_save)))
}

pub(crate) fn show_discard_confirmation(
    ctx:&egui::Context,area:Rect,id:&'static str,title:&str,message:&str,
    cancel_label:&str,discard_label:&str,enabled:bool
)->ChangeDecision{
    show_change_confirmation(ctx,area,id,title,message,cancel_label,discard_label,enabled,enabled,None)
}

/// Draw the dim over the ENTIRE application viewport, including its header
/// and KakaoTalk reserved pane. Only the actual dialog remains centered in
/// the Kakao-safe work area; do not use that area to clip the backdrop.
/// Render before its dialog; nested confirmations draw one more dim layer.
pub(crate) fn modal_backdrop(
    ctx:&egui::Context,id:&'static str,nested:bool
) {
    let viewport=ctx.content_rect();
    let alpha=if nested {
        MODAL_NESTED_BACKDROP_ALPHA
    } else {
        MODAL_BACKDROP_ALPHA
    };
    let area=crate::overlay::area(egui::Id::new(id),crate::overlay::AreaRole::Backdrop{nested})
        .fixed_pos(viewport.min)
        .movable(false)
        // The backdrop cannot rise above the dialog after an outside click.
        .interactable(false)
        .sense(egui::Sense::hover());
    // The modal layer prevents background input; visual coverage is full-screen.
    let layer=area.layer();
    crate::overlay::activate_modal(ctx,layer,false);
    area.show(ctx,|ui|{
        let (rect,_)=ui.shared_allocate_exact_size(
            viewport.size(),egui::Sense::hover()
        );
        ui.painter().rect_filled(
            rect,0.0,theme::shadow_ink(alpha)
        );
    });
}

/// Layer occupied by the interactive nested decision window.
/// It intentionally shares Foreground order with its parent and backdrop;
/// explicit stacking below keeps the dialog above the full-screen dim Area.
pub(crate) fn modal_window_layer(id:&'static str)->egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground,egui::Id::new(id))
}

/// A child decision is rendered AFTER its disabled parent worksheet. Raise
/// only the real decision Window layer, and do so after Window::show created
/// it. An extra full-screen Foreground Area can intercept every button when
/// egui resolves previous-frame hit testing; the outer Middle backdrop and
/// disabled parent already block background input.
pub(crate) fn modal_foreground_for_window(
    ctx:&egui::Context,window_id:&'static str
){
    let dialog_layer=modal_window_layer(window_id);
    crate::overlay::activate_modal(ctx,dialog_layer,true);
}

/// Approved inline modal form: label and editor occupy ONE 36pt row.
/// The editor is responsible for its own minimum width and disabled state.
/// Reuse this for product, client and other management dialogs instead of
/// screen-specific vertical label/input stacks.
pub(crate) fn modal_labeled_row<'a,R>(
    ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,control:impl FnOnce(&mut Ui)->R
)->R{
    measured_labeled_row(ui,label,60.0,control)
}

pub(crate) fn measured_labeled_row<'a,R>(
    ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,minimum_control_width:f32,
    control:impl FnOnce(&mut Ui)->R
)->R{
    let label=label.into();
    let grid=modal_label_grid(ui);
    let label_width=if grid.is_none(){
        measured_form_label_width(ui.ctx(),[label.caption()],label.has_required_gutter())
            .min((ui.available_width()-theme::SPACE_12-minimum_control_width).max(1.0))
    }else{0.0};
    render_modal_labeled_row(ui,label,label_width,grid,control)
}

/// A grid-owned row cannot fall back to a local width.
pub(crate) fn modal_grid_row<'a,R>(
    ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,control:impl FnOnce(&mut Ui)->R
)->R{
    let grid=modal_label_grid(ui).expect("modal grid row requires section stack");
    let width=grid.label_width;
    render_modal_labeled_row(ui,label,width,Some(grid),control)
}

const WORKSHEET_LABEL_GRID_TAG:&str="asterism.worksheet.label_grid";

/// Size a compact worksheet column with the same font as its right-aligned
/// form labels. Limit custom captions so they cannot crowd out controls;
/// the row renderer already clips overflow and shows its full text on hover.
pub(crate) fn compact_worksheet_label_width<'a>(
    ui:&Ui,labels:impl IntoIterator<Item=&'a str>,max_width:f32
)->f32{
    (measured_form_label_width(ui.ctx(),labels,false)+theme::SPACE_4)
        .min(max_width.min(ui.available_width()/3.0).max(1.0))
}

/// A contiguous worksheet form owns its row spacing and label rule once.
pub(crate) fn worksheet_labeled_grid<R>(
    ui:&mut Ui,label_width:f32,contents:impl FnOnce(&mut Ui)->R
)->R{
    worksheet_labeled_grid_with_gap(ui,label_width,theme::MODAL_FORM_GRID_GAP,contents)
}
/// The main delivery divider and both inline contact dividers reserve
/// 6pt of clear space per side, exclusive of the rule's stroke.
const WORKSHEET_CONTACT_LABEL_GAP:f32=2.0*theme::SPACE_6+theme::SOFT_DIVIDER_WIDTH;

pub(crate) fn worksheet_contact_labeled_grid<R>(
    ui:&mut Ui,label_width:f32,contents:impl FnOnce(&mut Ui)->R
)->R{
    worksheet_labeled_grid_with_gap(ui,label_width,WORKSHEET_CONTACT_LABEL_GAP,contents)
}

fn worksheet_labeled_grid_with_gap<R>(
    ui:&mut Ui,label_width:f32,gap:f32,contents:impl FnOnce(&mut Ui)->R
)->R{
    let right=ui.available_rect_before_wrap().right().min(ui.clip_rect().right());
    let grid=std::sync::Arc::new(ModalGridContext{label_width,gap,right,runs:std::sync::Mutex::new(Vec::new())});
    let builder=egui::UiBuilder::new().ui_stack_info(
        egui::UiStackInfo::default().with_tag_value(WORKSHEET_LABEL_GRID_TAG,grid.clone())
    );
    ui.scope_builder(builder,|form|{
        modal_form_row_spacing(form);
        let result=contents(form);
        paint_modal_grid_dividers(form,&grid.runs.lock().expect("worksheet form runs"),grid.gap);
        result
    }).inner
}

fn worksheet_label_grid(ui:&Ui)->Option<ModalGrid>{
    ui.stack().iter().find_map(|node|
        node.tags().get_downcast::<ModalGrid>(WORKSHEET_LABEL_GRID_TAG).cloned()
            .or_else(||node.tags().get_downcast::<ModalGrid>(MODAL_LABEL_GRID_TAG).cloned())
    )
}

/// Use the same label and rule geometry when the row is rendered alone.
pub(crate) fn worksheet_labeled_grid_row<'a,R>(
    ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,label_width:f32,control:impl FnOnce(&mut Ui)->R
)->R{
    if let Some(grid)=worksheet_label_grid(ui){
        render_modal_labeled_row(ui,label,label_width,Some(grid),control)
    }else{
        worksheet_labeled_grid(ui,label_width,|form|{
            let grid=worksheet_label_grid(form).expect("worksheet row requires a grid");
            render_modal_labeled_row(form,label,label_width,Some(grid),control)
        })
    }
}

/// A secondary label/input pair in an already horizontal worksheet row.
/// Keep the shared form label and divider with the compact contact-row spacing.
pub(crate) fn worksheet_inline_labeled_width(label_width:f32,control_width:f32)->f32{
    label_width+WORKSHEET_CONTACT_LABEL_GAP+control_width
}

pub(crate) fn worksheet_inline_labeled_control<'a,R>(
    line:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,label_width:f32,control:impl FnOnce(&mut Ui)->R
)->R{
    let spacing=line.spacing().item_spacing.x;
    line.spacing_mut().item_spacing.x=WORKSHEET_CONTACT_LABEL_GAP;
    let rect=form_field_label_sized(line,label,label_width).rect;
    line.spacing_mut().item_spacing.x=spacing;
    let result=control(line);
    let bounds=Rect::from_min_max(rect.right_top(),rect.right_bottom());
    paint_modal_grid_dividers(line,&[ModalGridRun{bounds,clip:line.clip_rect(),next_y:rect.bottom()}],WORKSHEET_CONTACT_LABEL_GAP);
    result
}

fn render_modal_labeled_row<'a,R>(ui:&mut Ui,label:impl Into<crate::ui_primitives::FormLabel<'a>>,label_width:f32,grid:Option<ModalGrid>,
    control:impl FnOnce(&mut Ui)->R)->R{
    let start_y=ui.cursor().top();
    let owner_width=grid.as_ref().map(|grid|grid.label_width);
    let control_right=grid.as_ref().map(|grid|
        grid.right.min(ui.available_rect_before_wrap().right()).min(ui.clip_rect().right()));
    let row=ui.horizontal(|line|{
        // Limit the native row before allocation, not its response or paint.
        // Non-grid rows retain their original geometry and scrolling.
        if let Some(right)=control_right{
            let bounds=line.available_rect_before_wrap();
            if bounds.right()>right{
                line.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::UpperLimit,
                    (right-bounds.left()).max(1.0));
            }
        }
        line.spacing_mut().item_spacing.x=grid.as_ref().map_or(theme::SPACE_12,|grid|grid.gap);
        line.spacing_mut().interact_size.y=theme::INPUT_HEIGHT;
        let width=owner_width.unwrap_or_else(||label_width.min((line.available_width()-theme::SPACE_12-60.0).max(1.0)));
        let label_rect=form_field_label_sized(line,label,width).rect;
        line.spacing_mut().item_spacing.x=theme::SPACE_8;
        let result=control(line);
        (result,label_rect,line.clip_rect())
    });
    let (result,label_rect,clip)=row.inner;
    if let Some(grid)=grid{
        let x=label_rect.right();
        let bounds=Rect::from_min_max(egui::pos2(x,row.response.rect.top()),egui::pos2(x,row.response.rect.bottom()));
        record_modal_grid_run(&grid,bounds,clip,start_y,ui.cursor().top());
    }
    result
}


// Shared tag geometry and painting for editor and table.
mod tag;
pub(crate) use tag::{removable_tag_chip,TagChip};

#[cfg(test)]
mod regression_tests;

/// Plain, top-aligned modal panes share the master gap without adding
/// nested card frames. Fall back to a vertical flow only when neither
/// pane could keep its minimum working width.
pub(crate) fn modal_body_pair<S>(
    ui:&mut Ui,state:&mut S,minimum_pane_width:f32,
    left:impl FnOnce(&mut Ui,&mut S),right:impl FnOnce(&mut Ui,&mut S),
){
    modal_body_pair_with_gap(ui,state,minimum_pane_width,theme::MODAL_MASTER_WORKSPACE_GAP,left,right);
}

/// Same responsive modal pair, with an explicit shared spacing token for the gap.
pub(crate) fn modal_body_pair_with_gap<S>(
    ui:&mut Ui,state:&mut S,minimum_pane_width:f32,gap:f32,
    left:impl FnOnce(&mut Ui,&mut S),right:impl FnOnce(&mut Ui,&mut S),
){
    if crate::ui_layout::geometry::pair_fits(ui.available_width(),minimum_pane_width,gap){
        ui.scope(|pair|{
            pair.spacing_mut().item_spacing.x=gap;
            pair.columns(2,|cols|{
                left(&mut cols[0],state);
                right(&mut cols[1],state);
            });
        });
    }else{
        left(ui,state);
        right(ui,state);
    }
}

/// Keep labeled field pairs together when the viewport is too narrow for two columns.
pub(crate) fn modal_form_pair<S>(ui:&mut Ui,state:&mut S,
    left:impl FnOnce(&mut Ui,&mut S),right:impl FnOnce(&mut Ui,&mut S)){
    let label_width=active_form_label_width(ui).expect("form pair requires a measured form");
    let minimum=2.0*(label_width+theme::MODAL_FORM_GRID_GAP+100.0)+theme::SPACE_8;
    if ui.available_width()>=minimum{
        ui.columns(2,|cols|{left(&mut cols[0],state);right(&mut cols[1],state);});
    }else{
        left(ui,state);right(ui,state);
    }
}


#[cfg(test)]
mod measured_form_geometry_tests{
    use super::*;
    #[test]
    fn longest_label_controls_tab_alignment_and_star_does_not_shift_left_edge(){
        let ctx=egui::Context::default();
        crate::typography::install(&ctx);
        let mut previous:Option<f32>=None;
        for (caption,missing) in [("이름",true),("가장 긴 판매 경로 이름",false),("이름",false)]{
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let labels=["이름","가장 긴 판매 경로 이름","주소"];
                    let preferred=measured_form_label_width(ctx,labels,true);
                    let longest=typography::field_label_galley(ui,labels[1]).size().x;
                    assert_eq!(preferred,longest.ceil()+theme::SPACE_12);
                    for body_width in [120.0,240.0,560.0]{
                        let (label,value)=measured_form_grid_geometry(body_width,72.0,preferred);
                        assert!(label<=preferred && value>=72.0);
                        assert!((label+theme::MODAL_FORM_GRID_GAP+value-body_width).abs()<0.01);
                    }
                    let left=ui.available_rect_before_wrap().left();
                    let response=measured_form_grid(ui,preferred,72.0,|ui|{
                        let row=modal_grid_row(ui,crate::ui_primitives::FormLabel::required(caption,missing),|ui|
                            ui.shared_allocate_exact_size(Vec2::new(72.0,theme::INPUT_HEIGHT),Sense::hover()).1);
                        let tag=worksheet_labeled_grid_row(ui,"주소",128.0,|ui|
                            ui.shared_allocate_exact_size(Vec2::new(72.0,theme::INPUT_HEIGHT),Sense::hover()).1);
                        assert!((row.rect.left()-tag.rect.left()).abs()<=0.5);
                        row
                    });
                    let x=response.rect.left()-left;
                    assert!((x-preferred-theme::MODAL_FORM_GRID_GAP).abs()<=0.5);
                    if let Some(previous_x)=previous{assert!((x-previous_x).abs()<=0.5);}
                    previous=Some(x);
                });
            });
        }
    }
}
